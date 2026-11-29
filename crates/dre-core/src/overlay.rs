//! Overlays: what a report that `extends:` another changes about one of the base's queries.
//!
//! The base query's rendered SQL is wrapped, never edited: `select <columns> from (<base>) as
//! base where ... group by ...`, with sort and limit outside. Columns are quoted with the source
//! plugin's identifier quote and filter values are spelled as its literals, so no text from the
//! YAML reaches the SQL as written.

use serde::Serialize;
use serde_json::{Map as JsonMap, Value as Json};

use crate::lookups::{Cell, StringLiteral};

/// An overlay on one base query, parsed from its `queries:` entry.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Overlay {
    /// The base report.
    pub base: String,
    /// The base query's name in the base report.
    pub base_query: String,
    /// A bundle's base: the vars its queries render with, over the Binding's. `None`: the
    /// Binding's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vars: Option<JsonMap<String, Json>>,
    /// A bundle's base: its inherited connection, as written. `None`: the Binding's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<Filter>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub group_by: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub measures: Vec<Measure>,
    /// `columns:` in order: the column kept and its new name, if renamed. Empty: every column.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<Pick>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sort: Vec<SortKey>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}

/// One `where:` condition.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Filter {
    pub column: String,
    pub op: Op,
    /// The values: none for `is_null`/`not_null`, two for `between`, one or more for `in`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<Json>,
}

/// A `where:` operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Op {
    #[serde(rename = "=")]
    Eq,
    #[serde(rename = "!=")]
    Ne,
    #[serde(rename = "<")]
    Lt,
    #[serde(rename = "<=")]
    Le,
    #[serde(rename = ">")]
    Gt,
    #[serde(rename = ">=")]
    Ge,
    #[serde(rename = "in")]
    In,
    #[serde(rename = "not_in")]
    NotIn,
    #[serde(rename = "between")]
    Between,
    #[serde(rename = "is_null")]
    IsNull,
    #[serde(rename = "not_null")]
    NotNull,
    #[serde(rename = "contains")]
    Contains,
}

impl Op {
    const ALL: &[(&str, Op)] = &[
        ("=", Op::Eq),
        ("!=", Op::Ne),
        ("<", Op::Lt),
        ("<=", Op::Le),
        (">", Op::Gt),
        (">=", Op::Ge),
        ("in", Op::In),
        ("not_in", Op::NotIn),
        ("between", Op::Between),
        ("is_null", Op::IsNull),
        ("not_null", Op::NotNull),
        ("contains", Op::Contains),
    ];

    fn parse(s: &str) -> Option<Op> {
        Op::ALL.iter().find(|(n, _)| *n == s).map(|(_, op)| *op)
    }

    fn names() -> String {
        Op::ALL
            .iter()
            .map(|(n, _)| format!("`{n}`"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// One `measures:` entry: `fn(column) as name`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Measure {
    pub name: String,
    pub func: String,
    /// `None`: `count(*)`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<String>,
}

const MEASURE_FUNCS: &[&str] = &["sum", "count", "min", "max", "avg"];

/// One `columns:` entry of an overlay: the column kept, renamed to `name` if given.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Pick {
    pub column: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Pick {
    /// The column's name in the result.
    pub fn output(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.column)
    }
}

/// One `sort:` key.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SortKey {
    pub column: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub desc: bool,
}

/// An overlay's own keys, as written in its `queries:` entry.
#[derive(Default)]
pub struct Written<'a> {
    pub filters: Option<&'a Json>,
    pub group_by: Option<&'a Json>,
    pub measures: Option<&'a Json>,
    pub columns: Option<&'a Json>,
    pub sort: Option<&'a Json>,
    pub limit: Option<&'a Json>,
}

impl Overlay {
    /// Read an entry's overlay keys into `self`; each problem is one message.
    pub fn read(&mut self, w: &Written) -> Vec<String> {
        let mut errors = Vec::new();
        if let Some(v) = w.filters {
            match v.as_array() {
                Some(items) => {
                    for item in items {
                        match filter(item) {
                            Ok(f) => self.filters.push(f),
                            Err(e) => errors.push(format!("`where`: {e}")),
                        }
                    }
                }
                None => errors.push("`where` must be a list of `{column, op, value}`".into()),
            }
        }
        if let Some(v) = w.group_by {
            match strings(v) {
                Some(s) => self.group_by = s,
                None => errors.push("`group_by` must be a list of column names".into()),
            }
        }
        if let Some(v) = w.measures {
            match v.as_object() {
                Some(m) => {
                    for (name, spec) in m {
                        match measure(name, spec) {
                            Ok(m) => self.measures.push(m),
                            Err(e) => errors.push(format!("`measures`: `{name}`: {e}")),
                        }
                    }
                }
                None => errors.push("`measures` must map a name to `sum`, `count`, `min`, `max` or `avg`, or to `{column, fn}`".into()),
            }
        }
        if let Some(v) = w.columns
            && let Some(m) = v.as_object()
        {
            for (column, spec) in m {
                let name = match spec.get("name") {
                    None => None,
                    Some(Json::String(s)) if !s.trim().is_empty() => Some(s.clone()),
                    Some(_) => {
                        errors.push(format!(
                            "`columns`: `name` of `{column}` must be a non-empty string"
                        ));
                        None
                    }
                };
                self.columns.push(Pick {
                    column: column.clone(),
                    name,
                });
            }
        }
        if let Some(v) = w.sort {
            match v.as_array() {
                Some(items) => {
                    for item in items {
                        match sort_key(item) {
                            Some(k) => self.sort.push(k),
                            None => {
                                errors.push("`sort` entries are a column name or `{column, desc}`".into())
                            }
                        }
                    }
                }
                None => errors.push("`sort` must be a list".into()),
            }
        }
        if let Some(v) = w.limit {
            match v.as_u64() {
                Some(n) if n > 0 => self.limit = Some(n),
                _ => errors.push("`limit` must be a whole number above 0".into()),
            }
        }
        errors.extend(self.check_shape());
        errors
    }

    /// Whether the overlay changes nothing about the base query's SQL.
    pub fn is_noop(&self) -> bool {
        self.filters.is_empty()
            && !self.grouped()
            && self.columns.is_empty()
            && self.sort.is_empty()
            && self.limit.is_none()
    }

    /// Whether the overlay groups rows.
    fn grouped(&self) -> bool {
        !self.group_by.is_empty() || !self.measures.is_empty()
    }

    /// The columns the filter and grouping stage returns, when the overlay decides them: the
    /// `group_by` columns, then the measures. `None`: the base query's.
    pub(crate) fn grouped_columns(&self) -> Option<Vec<&str>> {
        self.grouped().then(|| {
            self.group_by
                .iter()
                .map(String::as_str)
                .chain(self.measures.iter().map(|m| m.name.as_str()))
                .collect()
        })
    }

    /// The checks that need no database: `columns:` and `sort:` name grouped columns, and output
    /// names are unique.
    fn check_shape(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if let Some(cols) = self.grouped_columns() {
            for c in self
                .columns
                .iter()
                .map(|p| &p.column)
                .chain(self.sort.iter().map(|s| &s.column))
            {
                if !cols.contains(&c.as_str()) {
                    errors.push(format!(
                        "column `{c}` isn't one the grouping returns ({}): with `group_by` or `measures`, other columns are dropped",
                        cols.join(", ")
                    ));
                }
            }
        }
        if let Some(cols) = self.grouped_columns() {
            for (i, c) in cols.iter().enumerate() {
                if cols[..i].contains(c) {
                    errors.push(format!("`group_by` and `measures` name `{c}` twice"));
                }
            }
        }
        let mut seen = Vec::new();
        for n in self.columns.iter().map(Pick::output) {
            if seen.contains(&n) {
                errors.push(format!("`columns`: two columns would be named `{n}`"));
            }
            seen.push(n);
        }
        errors
    }

    /// The base query's columns that the overlay reads, for checking against what it returns.
    pub fn check_columns(&self, base: &[String]) -> Result<(), String> {
        let has = |c: &str| base.iter().any(|b| b == c);
        let mut missing: Vec<&str> = Vec::new();
        let reads = self
            .filters
            .iter()
            .map(|f| f.column.as_str())
            .chain(self.group_by.iter().map(String::as_str))
            .chain(self.measures.iter().filter_map(|m| m.column.as_deref()));
        let after = if self.grouped() {
            Vec::new()
        } else {
            self.columns
                .iter()
                .map(|p| p.column.as_str())
                .chain(self.sort.iter().map(|s| s.column.as_str()))
                .collect()
        };
        for c in reads.chain(after) {
            if !has(c) && !missing.contains(&c) {
                missing.push(c);
            }
        }
        if missing.is_empty() {
            return Ok(());
        }
        let names = |v: &[&str]| v.iter().map(|c| format!("`{c}`")).collect::<Vec<_>>().join(", ");
        Err(format!(
            "query `{}` of report `{}` doesn't return {} (it returns {})",
            self.base_query,
            self.base,
            names(&missing),
            names(&base.iter().map(String::as_str).collect::<Vec<_>>())
        ))
    }

    /// The SQL that reads the base query's `base` SQL through the overlay. `quote` is the
    /// source's identifier quote, `style` how it spells string literals.
    pub fn sql(&self, base: &str, quote: &str, style: StringLiteral) -> String {
        let id = |name: &str| {
            format!(
                "{quote}{}{quote}",
                name.replace(quote, &format!("{quote}{quote}"))
            )
        };
        let inner_select = if self.grouped() {
            self.group_by
                .iter()
                .map(|g| id(g))
                .chain(self.measures.iter().map(|m| {
                    let arg = m.column.as_deref().map_or_else(|| "*".to_string(), id);
                    format!("{}({arg}) as {}", m.func, id(&m.name))
                }))
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            "*".to_string()
        };
        let mut sql = format!("select {inner_select} from (\n{}\n) as base", base.trim_end());
        if !self.filters.is_empty() {
            let conds: Vec<String> = self
                .filters
                .iter()
                .map(|f| condition(f, &id(&f.column), style))
                .collect();
            sql.push_str(&format!("\nwhere {}", conds.join("\n  and ")));
        }
        if !self.group_by.is_empty() {
            let cols: Vec<String> = self.group_by.iter().map(|g| id(g)).collect();
            sql.push_str(&format!("\ngroup by {}", cols.join(", ")));
        }
        if self.columns.is_empty() && self.sort.is_empty() && self.limit.is_none() {
            return sql;
        }
        let outer_select = if self.columns.is_empty() {
            "*".to_string()
        } else {
            self.columns
                .iter()
                .map(|p| match &p.name {
                    Some(n) => format!("{} as {}", id(&p.column), id(n)),
                    None => id(&p.column),
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut out = format!("select {outer_select} from (\n{sql}\n) as overlay");
        if !self.sort.is_empty() {
            let keys: Vec<String> = self
                .sort
                .iter()
                .map(|s| format!("{}{}", id(&s.column), if s.desc { " desc" } else { "" }))
                .collect();
            out.push_str(&format!("\norder by {}", keys.join(", ")));
        }
        if let Some(n) = self.limit {
            out.push_str(&format!("\nlimit {n}"));
        }
        out
    }
}

fn condition(f: &Filter, col: &str, style: StringLiteral) -> String {
    let lit = |v: &Json| crate::lookups::literal(&cell(v), style);
    let list = || f.values.iter().map(lit).collect::<Vec<_>>().join(", ");
    match f.op {
        Op::Eq => format!("{col} = {}", lit(&f.values[0])),
        Op::Ne => format!("{col} <> {}", lit(&f.values[0])),
        Op::Lt => format!("{col} < {}", lit(&f.values[0])),
        Op::Le => format!("{col} <= {}", lit(&f.values[0])),
        Op::Gt => format!("{col} > {}", lit(&f.values[0])),
        Op::Ge => format!("{col} >= {}", lit(&f.values[0])),
        Op::In => format!("{col} in ({})", list()),
        Op::NotIn => format!("{col} not in ({})", list()),
        Op::Between => format!("{col} between {} and {}", lit(&f.values[0]), lit(&f.values[1])),
        Op::IsNull => format!("{col} is null"),
        Op::NotNull => format!("{col} is not null"),
        Op::Contains => format!("position({} in {col}) > 0", lit(&f.values[0])),
    }
}

/// A filter value as a literal's cell; `filter()` let only scalars through.
fn cell(v: &Json) -> Cell {
    match v {
        Json::String(s) => Cell::Text(s.clone()),
        Json::Bool(b) => Cell::Bool(*b),
        Json::Number(n) => match n.as_i64() {
            Some(i) => Cell::Int(i),
            None => Cell::Num(n.as_f64().unwrap_or_default()),
        },
        _ => Cell::Null,
    }
}

fn scalar(v: &Json) -> bool {
    matches!(v, Json::String(_) | Json::Bool(_) | Json::Number(_))
}

fn filter(item: &Json) -> Result<Filter, String> {
    let Some(m) = item.as_object() else {
        return Err("each condition is a map `{column, op, value}`".into());
    };
    if let Some(k) = m
        .keys()
        .find(|k| !["column", "op", "value"].contains(&k.as_str()))
    {
        return Err(format!(
            "unknown key `{k}`; a condition has `column`, `op` and `value`"
        ));
    }
    let column = match m.get("column") {
        Some(Json::String(s)) if !s.is_empty() => s.clone(),
        _ => return Err("a condition needs a `column:` name".into()),
    };
    let op = match m.get("op").and_then(Json::as_str) {
        Some(s) => {
            Op::parse(s).ok_or_else(|| format!("`{column}`: unknown op `{s}`; use one of {}", Op::names()))?
        }
        None => {
            return Err(format!(
                "`{column}`: a condition needs an `op:`, one of {}",
                Op::names()
            ));
        }
    };
    let value = m.get("value");
    let values = match (op, value) {
        (Op::IsNull | Op::NotNull, None | Some(Json::Null)) => Vec::new(),
        (Op::IsNull | Op::NotNull, Some(_)) => {
            return Err(format!("`{column}`: `is_null` and `not_null` take no `value`"));
        }
        (Op::In | Op::NotIn, Some(Json::Array(a))) if !a.is_empty() && a.iter().all(scalar) => a.clone(),
        (Op::In | Op::NotIn, _) => {
            return Err(format!(
                "`{column}`: `in` and `not_in` take a non-empty list of values"
            ));
        }
        (Op::Between, Some(Json::Array(a))) if a.len() == 2 && a.iter().all(scalar) => a.clone(),
        (Op::Between, _) => return Err(format!("`{column}`: `between` takes a list of two values")),
        (Op::Contains, Some(Json::String(s))) => vec![Json::String(s.clone())],
        (Op::Contains, _) => return Err(format!("`{column}`: `contains` takes a string")),
        (_, Some(v)) if scalar(v) => vec![v.clone()],
        _ => {
            return Err(format!(
                "`{column}`: this op takes one value (a string, number or boolean); use `is_null` for null"
            ));
        }
    };
    Ok(Filter { column, op, values })
}

fn strings(v: &Json) -> Option<Vec<String>> {
    v.as_array()?
        .iter()
        .map(|s| s.as_str().filter(|s| !s.is_empty()).map(str::to_string))
        .collect()
}

fn measure(name: &str, spec: &Json) -> Result<Measure, String> {
    let (func, column) = match spec {
        Json::String(f) => (f.as_str(), Some(name.to_string())),
        Json::Object(m) => {
            if let Some(k) = m.keys().find(|k| !["column", "fn"].contains(&k.as_str())) {
                return Err(format!("unknown key `{k}`; a measure has `column` and `fn`"));
            }
            let func = m
                .get("fn")
                .and_then(Json::as_str)
                .ok_or("a measure map needs `fn:`")?;
            let column = match m.get("column") {
                None => None,
                Some(Json::String(c)) if !c.is_empty() => Some(c.clone()),
                Some(_) => return Err("`column` must be a column name".into()),
            };
            (func, column)
        }
        _ => return Err("use a function name or `{column, fn}`".into()),
    };
    if !MEASURE_FUNCS.contains(&func) {
        return Err(format!(
            "unknown function `{func}`; use one of sum, count, min, max, avg"
        ));
    }
    if column.is_none() && func != "count" {
        return Err(format!("`{func}` needs a `column:`"));
    }
    Ok(Measure {
        name: name.to_string(),
        func: func.to_string(),
        column,
    })
}

fn sort_key(item: &Json) -> Option<SortKey> {
    match item {
        Json::String(c) if !c.is_empty() => Some(SortKey {
            column: c.clone(),
            desc: false,
        }),
        Json::Object(m) if m.keys().all(|k| k == "column" || k == "desc") => Some(SortKey {
            column: m.get("column")?.as_str().filter(|c| !c.is_empty())?.to_string(),
            desc: match m.get("desc") {
                None => false,
                Some(Json::Bool(b)) => *b,
                Some(_) => return None,
            },
        }),
        _ => None,
    }
}

/// The vars one of a bundle's queries renders with: its base's, then the run's own on top (a
/// schedule's), where they differ from the Binding's.
pub fn query_vars(
    base: &JsonMap<String, Json>,
    binding: &JsonMap<String, Json>,
    run: &JsonMap<String, Json>,
) -> JsonMap<String, Json> {
    let mut vars = base.clone();
    for (k, v) in run {
        if binding.get(k) != Some(v) {
            vars.insert(k.clone(), v.clone());
        }
    }
    vars
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn overlay(v: Json) -> Result<Overlay, Vec<String>> {
        let mut o = Overlay {
            base: "month_end".into(),
            base_query: "sales".into(),
            ..Overlay::default()
        };
        let w = Written {
            filters: v.get("where"),
            group_by: v.get("group_by"),
            measures: v.get("measures"),
            columns: v.get("columns"),
            sort: v.get("sort"),
            limit: v.get("limit"),
        };
        let errors = o.read(&w);
        if errors.is_empty() { Ok(o) } else { Err(errors) }
    }

    #[test]
    fn filters_quote_identifiers_and_spell_values_as_literals() {
        let o = overlay(json!({"where": [
            {"column": "region", "op": "in", "value": ["EMEA", "it's"]},
            {"column": "posted", "op": "between", "value": ["2026-07-01", "2026-09-30"]},
            {"column": "a\"b", "op": "!=", "value": 3},
            {"column": "note", "op": "is_null"}
        ]}))
        .unwrap();
        assert_eq!(
            o.sql("select 1", "\"", StringLiteral::Chr),
            "select * from (\nselect 1\n) as base\nwhere \"region\" in ('EMEA', ('it' || chr(39) || 's'))\n  and \"posted\" between '2026-07-01' and '2026-09-30'\n  and \"a\"\"b\" <> 3\n  and \"note\" is null"
        );
        let o = overlay(json!({"where": [{"column": "n", "op": "contains", "value": "x'"}]})).unwrap();
        assert_eq!(
            o.sql("select 1 -- trailing comment", "`", StringLiteral::Backslash),
            "select * from (\nselect 1 -- trailing comment\n) as base\nwhere position('x\\'' in `n`) > 0"
        );
    }

    #[test]
    fn grouping_keeps_the_group_columns_and_measures_then_renames_sorts_and_limits() {
        let o = overlay(json!({
            "group_by": ["entity"],
            "measures": {"revenue": "sum", "invoices": {"column": "invoice_id", "fn": "count"}, "rows": {"fn": "count"}},
            "columns": {"entity": {}, "revenue": {"name": "Revenue EUR", "format": "#,##0.00"}},
            "sort": [{"column": "revenue", "desc": true}, "entity"],
            "limit": 10
        }))
        .unwrap();
        assert_eq!(
            o.sql("select * from t", "\"", StringLiteral::Chr),
            "select \"entity\", \"revenue\" as \"Revenue EUR\" from (\nselect \"entity\", sum(\"revenue\") as \"revenue\", count(\"invoice_id\") as \"invoices\", count(*) as \"rows\" from (\nselect * from t\n) as base\ngroup by \"entity\"\n) as overlay\norder by \"revenue\" desc, \"entity\"\nlimit 10"
        );
    }

    #[test]
    fn bad_shapes_and_columns_the_grouping_drops_are_errors() {
        let errors = overlay(json!({
            "where": [{"column": "a", "op": "like", "value": "x"}, {"column": "b", "op": "between", "value": [1]}, {"column": "c", "op": "=", "value": null}],
            "measures": {"m": "median", "n": {"fn": "sum"}},
            "group_by": ["g"],
            "columns": {"other": {}},
            "limit": 0
        }))
        .unwrap_err();
        let all = errors.join("\n");
        for want in [
            "unknown op `like`",
            "`between` takes a list of two values",
            "use `is_null` for null",
            "unknown function `median`",
            "`sum` needs a `column:`",
            "`limit` must be a whole number above 0",
            "column `other` isn't one the grouping returns (g)",
        ] {
            assert!(all.contains(want), "missing {want:?} in {all}");
        }
    }

    #[test]
    fn a_measure_named_like_a_group_column_is_an_error() {
        let errors = overlay(json!({"group_by": ["a"], "measures": {"a": "sum"}})).unwrap_err();
        assert_eq!(errors, vec!["`group_by` and `measures` name `a` twice"]);
    }

    #[test]
    fn columns_are_checked_against_what_the_base_returns() {
        let o = overlay(
            json!({"where": [{"column": "region", "op": "=", "value": "UK"}], "columns": {"amount": {}}}),
        )
        .unwrap();
        let base = vec!["region".to_string(), "revenue".to_string()];
        assert_eq!(
            o.check_columns(&base).unwrap_err(),
            "query `sales` of report `month_end` doesn't return `amount` (it returns `region`, `revenue`)"
        );
        let ok = overlay(json!({"columns": {"revenue": {"name": "R"}}})).unwrap();
        assert!(ok.check_columns(&base).is_ok());
    }
}
