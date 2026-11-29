//! `extends:`: a report built on other reports' queries, with overlays (docs/extends.md).
//!
//! The report takes its bases' queries, column formats, totals and vars, never their output,
//! destinations or schedules. Only the queries it lists are kept (with the base's setup queries,
//! `tab: false`, that they may need). A base can't itself use `extends:`.

use super::reports::{Inherit, Names, OneBase, RawReport};
use super::*;
use crate::overlay::Overlay;

/// One base of an `extends:` report, as written.
struct BaseRef {
    report: String,
    /// A bundle's alias: its queries are `<as>.<query>`. `None` for a single base.
    alias: Option<String>,
    set: Option<String>,
    vars: Mapping,
}

/// A base, resolved.
struct Base<'a> {
    written: BaseRef,
    report: &'a Report,
    binding: &'a Binding,
    /// The vars its SQL or YAML reads.
    reads: BTreeSet<String>,
}

/// The queries a report that uses `extends:` lists, each over its base's, and whether one uses a
/// key outside the overlay list.
struct Listed {
    /// Each query with the index of its base in `bases`.
    queries: Vec<(usize, QueryEntry)>,
    custom: bool,
}

/// The SQL a base's queries can read vars from besides their own files.
pub(super) struct SqlFiles<'a> {
    /// `.sql` files under `reports/` by name, for following `ref()`.
    pub(super) index: &'a BTreeMap<String, Vec<PathBuf>>,
    pub(super) macros: &'a [PathBuf],
}

impl Loader {
    /// Resolve the bases and queries of `r`, a report that uses `extends:`. `reports` are the
    /// resolved reports that don't; `extending` the names of those that do.
    pub(super) fn resolve_extends(
        &mut self,
        r: &RawReport,
        reports: &[Report],
        extending: &BTreeSet<String>,
        files: &SqlFiles,
        used: &mut Usage,
    ) -> Option<(Vec<QueryEntry>, Inherit)> {
        self.check_extends_keys(r);
        let (file, line) = key_at(r, "extends");
        let refs = self.base_refs(r, &file, line)?;
        let bundle = refs.iter().any(|b| b.alias.is_some());
        let (mut bases, ok) = self.resolve_bases(&r.name, refs, reports, extending, &file, line);
        for b in &mut bases {
            b.reads = self.vars_read(b.report, b.binding, files);
        }
        self.check_and_share_vars(r, &mut bases, bundle, &file, line);
        if !ok || bases.is_empty() {
            return None;
        }
        let listed = self.listed_queries(r, &bases, bundle)?;
        let queries = with_setup_queries(&bases, listed.queries, bundle);
        for b in bases.iter().filter(|_| bundle) {
            if let Some(p) = &b.binding.profile {
                used.connection(p, None, None);
            }
        }
        let one = match bases.as_slice() {
            [b] if !bundle => Some(OneBase {
                vars: b.binding.vars.clone(),
                profile: b.binding.profile.clone(),
                profile_at: b.binding.profile_at.clone(),
            }),
            _ => None,
        };
        let mut names: Vec<String> = Vec::new();
        for b in &bases {
            if !names.contains(&b.report.name) {
                names.push(b.report.name.clone());
            }
        }
        Some((
            queries,
            Inherit {
                one,
                extends: names,
                built_from_verified: !listed.custom,
            },
        ))
    }

    /// Beside `extends:`, only the overlay and metadata keys, and an own `output:`.
    fn check_extends_keys(&mut self, r: &RawReport) {
        let name = &r.name;
        for k in r.keys.keys().filter(|k| !EXTENDS_KEYS.contains(&k.as_str())) {
            let (f, l) = key_at(r, k);
            self.diags.error(
                Code::InvalidField,
                Some(f),
                l,
                format!(
                    "report `{name}`: `{k}` can't be used with `extends:`; beside it a report sets only {}",
                    EXTENDS_KEYS
                        .iter()
                        .map(|k| format!("`{k}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
        }
        if !r.keys.contains_key("output") {
            let (file, line) = key_at(r, "extends");
            self.diags.error(
                Code::MissingOutput,
                Some(file),
                line,
                format!("report `{name}` needs its own `output:`; a report that uses `extends:` never takes its base's output, destinations or schedules"),
            );
        }
    }

    /// Find each base report and the Binding it builds on. The flag is false when one isn't
    /// found.
    fn resolve_bases<'a>(
        &mut self,
        name: &str,
        refs: Vec<BaseRef>,
        reports: &'a [Report],
        extending: &BTreeSet<String>,
        file: &Path,
        line: Option<usize>,
    ) -> (Vec<Base<'a>>, bool) {
        let mut ok = true;
        let mut bases = Vec::new();
        for b in refs {
            let Some(report) = reports.iter().find(|x| x.name == b.report) else {
                let (code, why) = if extending.contains(&b.report) {
                    (
                        Code::ExtendsChain,
                        "names a report that itself uses `extends:`; build on the report it extends instead",
                    )
                } else {
                    (Code::UnknownReport, "doesn't name a report")
                };
                self.diags.error(
                    code,
                    Some(file.to_path_buf()),
                    line,
                    format!("report `{name}`: `extends: {}` {why}", b.report),
                );
                ok = false;
                continue;
            };
            let set = b.set.clone().or_else(|| report.default_set.clone());
            let binding = match (report.has_sets, &set) {
                (false, None) => report.bindings.first(),
                (true, Some(s)) => report.binding(s),
                (false, Some(_)) | (true, None) => None,
            };
            let Some(binding) = binding else {
                let why = match (report.has_sets, &set) {
                    (false, _) => "has no Sets, so `set:` can't pick one".to_string(),
                    (true, None) => "has Sets and no `default_set`; pick one with `set:`".to_string(),
                    (true, Some(s)) => format!("has no Set `{s}`"),
                };
                self.diags.error(
                    Code::UnknownSet,
                    Some(file.to_path_buf()),
                    line,
                    format!("report `{name}`: report `{}` {why}", b.report),
                );
                ok = false;
                continue;
            };
            bases.push(Base {
                written: b,
                report,
                binding,
                reads: BTreeSet::new(),
            });
        }
        (bases, ok)
    }

    /// The vars a base Binding's SQL or YAML reads: its own, its query files', the files they
    /// `ref()`, and any macro's (a macro may be called from any of them).
    fn vars_read(&self, report: &Report, binding: &Binding, files: &SqlFiles) -> BTreeSet<String> {
        let mut reads: BTreeSet<String> = binding.vars.keys().cloned().collect();
        reads.extend(report.var_schema.keys().cloned());
        let mut todo: Vec<&PathBuf> = binding.queries.iter().map(|q| &q.path).collect();
        todo.extend(files.macros);
        let mut seen = BTreeSet::new();
        while let Some(path) = todo.pop() {
            if !seen.insert(path) {
                continue;
            }
            let Ok(sql) = std::fs::read_to_string(self.root.join(path)) else {
                continue;
            };
            let scan = preflight::Scan::new(&sql);
            reads.extend(
                scan.calls()
                    .iter()
                    .filter(|c| c.func == "var")
                    .map(|c| c.name.clone()),
            );
            todo.extend(scan.refs().filter_map(|r| files.index.get(r)).flatten());
        }
        reads
    }

    /// Vars may only set what a base reads. A bundle's top-level vars go to each base that reads
    /// them, under that base's own.
    fn check_and_share_vars(
        &mut self,
        r: &RawReport,
        bases: &mut [Base],
        bundle: bool,
        file: &Path,
        line: Option<usize>,
    ) {
        let name = &r.name;
        let own_vars = r
            .typed
            .vars
            .as_ref()
            .and_then(|v| v.value.ok())
            .cloned()
            .unwrap_or_default();
        let (vfile, vline) = key_at(r, "vars");
        for k in own_vars.keys() {
            if !bases.is_empty() && !bases.iter().any(|b| b.reads.contains(k)) {
                let whose = match &*bases {
                    [one] => format!("report `{}`", one.report.name),
                    _ => "any of its bases".to_string(),
                };
                self.diags.error(
                    Code::UnreadVar,
                    Some(vfile.clone()),
                    vline,
                    format!("report `{name}`: var `{k}` isn't one {whose} reads"),
                );
            }
        }
        for b in bases {
            for k in b.written.vars.keys().filter(|k| !b.reads.contains(*k)) {
                self.diags.error(
                    Code::UnreadVar,
                    Some(file.to_path_buf()),
                    line,
                    format!(
                        "report `{name}`: var `{k}` isn't one report `{}` reads",
                        b.report.name
                    ),
                );
            }
            if bundle {
                let mut vars: Mapping = own_vars
                    .iter()
                    .filter(|(k, _)| b.reads.contains(*k))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                vars.extend(std::mem::take(&mut b.written.vars));
                b.written.vars = vars;
            }
        }
    }

    /// Each `queries:` entry, found among its base's queries and merged over it. `None` when
    /// the list is missing or empty.
    fn listed_queries(&mut self, r: &RawReport, bases: &[Base], bundle: bool) -> Option<Listed> {
        let name = &r.name;
        let (qfile, _) = key_at(r, "queries");
        let items = match r.typed.queries.as_ref().map(|q| &q.value) {
            Some(Loose::Ok(items)) if !items.is_empty() => items,
            _ => {
                self.diags.error(
                    Code::MissingQueries,
                    Some(qfile),
                    None,
                    format!("report `{name}` needs a non-empty `queries:` list of its base's queries"),
                );
                return None;
            }
        };
        let mut listed = Listed {
            queries: Vec::new(),
            custom: false,
        };
        for item in items {
            let Some(own) = self.query_entry(name, item, &qfile, Names::BaseQueries) else {
                continue;
            };
            listed.custom |= uses_custom_keys(item);
            let (index, base_query) = match own.query.split_once('.') {
                Some((alias, q)) if bundle => match bases
                    .iter()
                    .position(|b| b.written.alias.as_deref() == Some(alias))
                {
                    Some(i) => (i, q.to_string()),
                    None => {
                        self.diags.error(
                            Code::UnknownQuery,
                            Some(qfile.clone()),
                            item.line(),
                            format!(
                                "report `{name}`: query `{}` names no base `as: {alias}`",
                                own.query
                            ),
                        );
                        continue;
                    }
                },
                _ if bundle => {
                    self.diags.error(
                        Code::UnknownQuery,
                        Some(qfile.clone()),
                        item.line(),
                        format!(
                            "report `{name}`: query `{}` must be `<as>.<query>`, naming one of the bases",
                            own.query
                        ),
                    );
                    continue;
                }
                _ => (0, own.query.clone()),
            };
            let b = &bases[index];
            let Some(from) = b.binding.queries.iter().find(|q| q.query == base_query && q.tab) else {
                let set = b
                    .binding
                    .set
                    .as_ref()
                    .map(|s| format!(" (Set `{s}`)"))
                    .unwrap_or_default();
                self.diags.error(
                    Code::UnknownQuery,
                    Some(qfile.clone()),
                    item.line(),
                    format!(
                        "report `{name}`: query `{base_query}` isn't one of report `{}`'s queries{set}",
                        b.report.name
                    ),
                );
                continue;
            };
            listed.queries.push((index, merge(own, from, b, bundle)));
        }
        Some(listed)
    }

    /// `extends:` as written: a report's name, or a bundle's list.
    fn base_refs(&mut self, r: &RawReport, file: &Path, line: Option<usize>) -> Option<Vec<BaseRef>> {
        let name = &r.name;
        let value = &r.typed.extends.as_ref()?.value;
        let set = match r.typed.set.as_ref().map(|s| &s.value) {
            None => None,
            Some(Loose::Ok(s)) => Some(s.clone()),
            Some(Loose::Bad(_)) => {
                self.diags.error(
                    Code::InvalidField,
                    Some(file.to_path_buf()),
                    line,
                    format!("report `{name}`: `set` must be a Set's name"),
                );
                return None;
            }
        };
        let mut fail = |msg: String| {
            self.diags.error(
                Code::InvalidField,
                Some(file.to_path_buf()),
                line,
                format!("report `{name}`: {msg}"),
            );
            None
        };
        match value {
            Json::String(s) if !s.trim().is_empty() => Some(vec![BaseRef {
                report: s.clone(),
                alias: None,
                set,
                vars: Mapping::new(),
            }]),
            Json::Array(items) if !items.is_empty() => {
                if set.is_some() {
                    return fail("with several bases in `extends:`, give each its own `set:`".into());
                }
                let mut out: Vec<BaseRef> = Vec::new();
                for item in items {
                    let Some(m) = item.as_object() else {
                        return fail("each `extends:` entry is `{report, as}`".into());
                    };
                    if let Some(k) = m
                        .keys()
                        .find(|k| !["report", "as", "set", "vars"].contains(&k.as_str()))
                    {
                        return fail(format!(
                            "unknown key `{k}` in `extends:`; an entry has `report`, `as`, `set` and `vars`"
                        ));
                    }
                    let report = m
                        .get("report")
                        .and_then(Json::as_str)
                        .filter(|s| !s.trim().is_empty());
                    let alias = m.get("as").and_then(Json::as_str).filter(|a| is_alias(a));
                    let (Some(report), Some(alias)) = (report, alias) else {
                        return fail("each `extends:` entry needs `report:` and an `as:` alias (letters, digits and `_`)".into());
                    };
                    if out.iter().any(|b| b.alias.as_deref() == Some(alias)) {
                        return fail(format!("two bases in `extends:` are `as: {alias}`"));
                    }
                    let set = match m.get("set") {
                        None => None,
                        Some(Json::String(s)) => Some(s.clone()),
                        Some(_) => return fail(format!("`set` of `{alias}` must be a Set's name")),
                    };
                    let vars = match m.get("vars") {
                        None => Mapping::new(),
                        Some(Json::Object(v)) => v.clone(),
                        Some(_) => return fail(format!("`vars` of `{alias}` must be a map")),
                    };
                    out.push(BaseRef {
                        report: report.to_string(),
                        alias: Some(alias.to_string()),
                        set,
                        vars,
                    });
                }
                Some(out)
            }
            _ => fail("`extends` takes a report's name, or a list of `{report, as}`".into()),
        }
    }
}

/// Where key `k` of `r` is written: its fragment and line (the report's file when it isn't).
fn key_at(r: &RawReport, k: &str) -> (PathBuf, Option<usize>) {
    (
        r.keys.get(k).unwrap_or(&r.file).display.clone(),
        r.lines.get(k).copied().flatten(),
    )
}

/// The listed queries, after the setup queries (`tab: false`) of each base they use, in that
/// base's order.
fn with_setup_queries(bases: &[Base], listed: Vec<(usize, QueryEntry)>, bundle: bool) -> Vec<QueryEntry> {
    let mut queries = Vec::new();
    for (i, b) in bases.iter().enumerate() {
        if !listed.iter().any(|(at, _)| *at == i) {
            continue;
        }
        for q in b.binding.queries.iter().filter(|q| !q.tab) {
            let own = QueryEntry {
                query: q.query.clone(),
                overlay: Some(Overlay::default()),
                ..q.clone()
            };
            queries.push(merge(own, q, b, bundle));
        }
    }
    queries.extend(listed.into_iter().map(|(_, q)| q));
    queries
}

fn is_alias(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether a `queries:` entry uses a key outside the overlay list, which makes the report custom
/// rather than built from verified: data tests or a column formula. Layout keys (anchor, style,
/// ...) only shape the result, as `output:` does.
fn uses_custom_keys(item: &QueryItem) -> bool {
    let Loose::Ok(de::OneOf::B(m)) = &item.value else {
        return false;
    };
    let formula = m
        .columns
        .as_ref()
        .and_then(Json::as_object)
        .is_some_and(|c| c.values().any(|v| v.get("formula").is_some()));
    formula || m.data_tests.is_some()
}

/// A base query with the report's own entry `own` over it.
fn merge(own: QueryEntry, from: &QueryEntry, b: &Base, bundle: bool) -> QueryEntry {
    let mut overlay = own.overlay.unwrap_or_default();
    overlay.base = b.report.name.clone();
    overlay.base_query = from.query.clone();
    if bundle {
        let mut vars = b.binding.vars.clone();
        vars.extend(b.written.vars.clone());
        overlay.vars = Some(vars);
        overlay.profile = b.binding.profile.clone();
    }
    let query = match &b.written.alias {
        Some(a) => format!("{a}.{}", from.query),
        None => from.query.clone(),
    };
    let tab_name = own
        .tab_name
        .or_else(|| from.tab_name.clone())
        .or_else(|| (bundle && from.tab).then(|| from.query.clone()));
    let columns = merged_columns(&overlay, &own.columns, &from.columns);
    let mut secret_columns = from.secret_columns.clone();
    secret_columns.extend(
        own.secret_columns
            .iter()
            .filter(|c| !from.secret_columns.contains(c))
            .cloned(),
    );
    QueryEntry {
        query,
        path: from.path.clone(),
        profile: from.profile.clone(),
        tab: from.tab,
        tab_name,
        anchor: own.anchor,
        header: own.header,
        columns,
        autofit: own.autofit,
        style: own.style,
        on_empty: own.on_empty,
        secret_columns,
        data_tests: own.data_tests,
        overlay: Some(overlay),
    }
}

/// The result's column settings: the base's for each column kept, under the report's own, keyed
/// by the column's name in the result.
fn merged_columns(
    o: &Overlay,
    own: &BTreeMap<String, ColumnOptions>,
    base: &BTreeMap<String, ColumnOptions>,
) -> BTreeMap<String, ColumnOptions> {
    let over = |c: &str| {
        let b = base.get(c).cloned().unwrap_or_default();
        let Some(m) = own.get(c) else { return b };
        ColumnOptions {
            format: m.format.clone().or(b.format),
            formula: m.formula.clone().or(b.formula),
            total: m.total.clone().or(b.total),
            width: m.width.or(b.width),
            style: m.style.clone().or(b.style),
        }
    };
    let kept: Vec<(String, String)> = if !o.columns.is_empty() {
        o.columns
            .iter()
            .map(|p| (p.column.clone(), p.output().to_string()))
            .collect()
    } else if let Some(cols) = o.grouped_columns() {
        cols.into_iter().map(|c| (c.to_string(), c.to_string())).collect()
    } else {
        base.keys()
            .chain(own.keys())
            .map(|c| (c.clone(), c.clone()))
            .collect()
    };
    kept.into_iter()
        .map(|(from, to)| (to, over(&from)))
        .filter(|(_, opts)| *opts != ColumnOptions::default())
        .collect()
}
