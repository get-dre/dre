//! The render stage: each query's SQL into `target/compiled/` and its statements, and each
//! destination's path and options. Compiling (`dre compile`, `validate`, `--dry-run`) stops here,
//! with what the Binding would do.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map as JsonMap, Value as Json};

use super::session::masked_sql_summary;
use super::{
    BindingPlan, BindingRun, Fail, PlannedDestination, PlannedOutput, PlannedQuery, RenderedDest, Statement,
    rel,
};
use crate::codes::Code;
use crate::engine::Level;
use crate::profiles::{Entry, Role};
use crate::project::QueryEntry;
use crate::render::{Connections, RenderError, Renderer};
use crate::sqlsplit::{self, StatementKind};
use std::sync::atomic::Ordering;

impl BindingRun<'_> {
    /// Compile: render everything and say what the Binding would do. A render that failed
    /// because a template queried the database is `compile-needs-run`: only a run can check it.
    pub(super) fn compile(&mut self, per_connection: &BTreeMap<String, usize>) -> Result<(), Fail> {
        self.render_all(per_connection).map_err(|e| {
            if self.query_failed.load(Ordering::SeqCst) {
                Fail::new(Code::CompileNeedsRun, e.message)
            } else {
                e
            }
        })?;
        let plan = self.plan();
        self.ui.compiled(&plan);
        Ok(())
    }

    /// Render every query, then every destination, before anything runs: compiling, checking,
    /// and an unmanaged report, whose statements must all read before any runs.
    pub(super) fn render_all(
        &mut self,
        per_connection: &BTreeMap<String, usize>,
    ) -> Result<Vec<Statement>, Fail> {
        let mut statements = Vec::new();
        // Reported after the unmanaged-report check, which matters more.
        let mut two_tabs: Option<String> = None;
        let queries = self.b.queries.clone();
        for (query_index, q) in queries.iter().enumerate() {
            let conn = self.connection_of(&q.query)?;
            let renderer = self.query_renderer(&conn, q)?;
            statements.extend(self.render_query(&renderer, q, query_index, &conn, &mut two_tabs)?);
        }
        self.render_destinations().map_err(|e| e.or(Code::RenderFailed))?;
        for r in self.renderers.values() {
            for w in r.take_warnings() {
                self.ui.warn(&w);
            }
        }
        if !self.report.managed {
            self.check_unmanaged(&statements, per_connection)?;
        }
        match two_tabs {
            Some(e) => Err(e.into()),
            None => Ok(statements),
        }
    }

    /// An unmanaged report: every rendered statement must only read (or create temp objects),
    /// and its sessions open read-only unless it does.
    fn check_unmanaged(
        &self,
        statements: &[Statement],
        per_connection: &BTreeMap<String, usize>,
    ) -> Result<(), Fail> {
        if let Some(bad) = statements.iter().find(|s| !s.kind.is_read_only_safe()) {
            return Err(format!(
                "{}:{}: unmanaged report `{}` may only run SELECT/WITH or CREATE [OR REPLACE] TEMP|TEMPORARY TABLE|VIEW, but found `{}`; nothing was run — rewrite the statement, or give the report a YAML to declare it",
                bad.file.display(),
                bad.line,
                self.report.name,
                masked_sql_summary(self.ctx.secrets(), &bad.text, 60, bad.sensitive)
            ).into());
        }
        let pool = self.pool.clone().expect("the pool is made before rendering");
        for conn in per_connection.keys() {
            let session = pool.session(conn)?;
            let creates_temp = statements
                .iter()
                .any(|s| &s.connection == conn && s.kind == StatementKind::TempCreate)
                || session.lock().unwrap().loaded;
            session.lock().unwrap().want_read_only(!creates_temp);
        }
        Ok(())
    }

    /// Render one query file into its statements, writing it to `target/compiled/`.
    pub(super) fn render_query(
        &mut self,
        renderer: &Renderer,
        q: &QueryEntry,
        query_index: usize,
        connection: &str,
        two_tabs: &mut Option<String>,
    ) -> Result<Vec<Statement>, Fail> {
        let mut out = Vec::new();
        let src = std::fs::read_to_string(self.project.root().join(&q.path))
            .map_err(|e| format!("{}: {e}", q.path.display()))?;
        let _ = renderer.take_sources();
        let sql = renderer
            .render(&q.path, &src)
            .map_err(|e: RenderError| e.to_string())?;
        let (sql, base_sql) = match q.overlay.as_ref().filter(|o| q.tab && !o.is_noop()) {
            Some(o) => self.wrap(o, &sql, connection)?,
            None => (sql, None),
        };
        // The manifest's `depends_on` and the query's connection come from the parse pass, so
        // a `source()` it couldn't see would make both wrong.
        let known = self
            .parsed
            .query(&q.query)
            .map(|p| p.sources.clone())
            .unwrap_or_default();
        if let Some((s, t)) = renderer
            .take_sources()
            .into_iter()
            .find(|(s, t)| !known.contains(&format!("{s}.{t}")))
        {
            return Err(format!(
                "{}: `source('{s}', '{t}')` was reached while rendering `{}`, but the parse pass didn't find it. The parse pass renders without data (`run_query()` returns no rows, `connection.*` nothing), so it can't see a `source()` that depends on them; call it where it's reached either way",
                q.path.display(),
                q.query
            ).into());
        }
        let sensitive = self.ctx.secrets().contains_secret(&sql);
        std::fs::write(
            self.compiled_dir.join(format!("{}.sql", q.query)),
            self.ctx.secrets().mask(&sql).as_bytes(),
        )
        .map_err(|e| e.to_string())?;
        // Hash the exact rendered SQL before masking display artifacts. Integrations can
        // identify executed SQL without receiving any secret embedded in it.
        let hash = crate::checksum::sha256_hex(sql.as_bytes());
        std::fs::write(self.compiled_dir.join(format!("{}.sha256", q.query)), hash)
            .map_err(|e| e.to_string())?;
        self.ui
            .step(Level::Debug, "Rendered", &q.path.display().to_string(), None);
        // 2. Split. One file makes at most one tab, from its last statement, so any earlier
        // SELECT would be lost: that's an error, not a guess.
        let backslash = self
            .pool
            .as_ref()
            .is_some_and(|pool| pool.backslash_escapes(connection));
        let parts = sqlsplit::split_with(&sql, backslash);
        if self.stages.tests && !q.data_tests.is_empty() && parts.is_empty() {
            return Err(Fail::new(
                Code::DataTestError,
                format!(
                    "{}: query `{}` has attached data tests but no executable statements; add a result-producing statement for local tests or preparation SQL for source tests",
                    q.path.display(),
                    q.query
                ),
            ));
        }
        if q.tab && parts.is_empty() {
            return Err(format!(
                "{}: `{}` makes a tab but has no statements; add a query, or `tab: false` if it's meant to be empty",
                q.path.display(),
                q.query
            ).into());
        }
        let n = parts.len();
        for (i, st) in parts.into_iter().enumerate() {
            let body = sqlsplit::strip_leading_comments(&st.text);
            let line = st.line + st.text[..st.text.len() - body.len()].matches('\n').count();
            let kind = sqlsplit::classify(&st.text);
            let last = i + 1 == n;
            if q.tab && !last && kind == StatementKind::Read && two_tabs.is_none() {
                *two_tabs = Some(format!(
                    "{}:{line}: `{}` has more than one SELECT, but one .sql file makes one tab (from its last statement); put each tab's query in its own .sql file and list each in `queries:`",
                    q.path.display(),
                    q.query
                ));
            }
            out.push(Statement {
                last,
                query: q.query.clone(),
                query_index,
                connection: connection.to_string(),
                file: q.path.clone(),
                line,
                kind,
                text: st.text,
                sensitive,
                tab: q.tab && last,
                base_sql: if last { base_sql.clone() } else { None },
            });
        }
        Ok(out)
    }

    /// An `extends:` query's SQL: its last statement wrapped in the overlay, with the source's
    /// identifier quote and string literals. Also returns that statement as the base wrote it.
    fn wrap(
        &self,
        o: &crate::overlay::Overlay,
        sql: &str,
        connection: &str,
    ) -> Result<(String, Option<String>), Fail> {
        let pool = self.pool.clone().expect("the pool is made before rendering");
        let backslash = pool.backslash_escapes(connection);
        let mut parts = sqlsplit::split_with(sql, backslash);
        let Some(last) = parts.pop() else {
            return Ok((sql.to_string(), None));
        };
        let kind = pool.kind(connection)?;
        let quote = pool
            .connections
            .identifier_quote(&kind)?
            .unwrap_or_else(|| "\"".into());
        let style =
            crate::lookups::StringLiteral::from_describe(pool.connections.string_literal(&kind)?.as_deref())?;
        let base = sqlsplit::strip_leading_comments(&last.text).to_string();
        let mut out: Vec<String> = parts.into_iter().map(|p| p.text).collect();
        out.push(o.sql(&base, &quote, style));
        Ok((out.join(";\n"), Some(base)))
    }

    /// Each destination's rendered `profile`, `path` and options; `destination.*` is that
    /// destination while its values render.
    pub(super) fn render_destinations(&mut self) -> Result<(), Fail> {
        if !self.stages.destinations {
            return Ok(());
        }
        if self.b.destinations().next().is_none() {
            return Ok(());
        }
        let renderer = self.renderer(None)?;
        let connections = self
            .pool
            .as_ref()
            .expect("the pool is made before rendering")
            .connections
            .clone();
        for (key, d) in self.b.keyed_destinations() {
            let oi = key.output;
            // A per-row output's destinations are rendered for each row, with its `each`.
            if self.b.outputs[oi].for_each.is_some() {
                continue;
            }
            let profile = self
                .parsed
                .destination(key)
                .map(str::to_string)
                .ok_or_else(|| format!("destination `{}` has no profile", d.profile))?;
            // Nothing is delivered, so there's no path or options to render.
            if matches!(
                self.project.profiles().entry(Role::Destination, &profile),
                Entry::Nowhere
            ) {
                self.outs[oi].dests.push(RenderedDest {
                    profile,
                    path: None,
                    options: JsonMap::new(),
                    attach: Vec::new(),
                    hold: d.hold,
                    rate: self.opts.rate.or(d.rate),
                    zip: None,
                    zip_file: None,
                });
                continue;
            }
            renderer.set_destination(connections.profile(&profile, Some("destination")).ok());
            let rendered = (|| {
                let path = match &d.path {
                    Some(p) => Some(
                        renderer
                            .render_value(&self.report.file, p, minijinja::Value::UNDEFINED)
                            .map_err(|e| format!("output path: {e}"))?,
                    ),
                    None => None,
                };
                let mut options = JsonMap::new();
                for (k, v) in &d.options {
                    // A component list reads `results`: it renders after the queries.
                    if crate::components::is_list(v) {
                        options.insert(k.clone(), v.clone());
                        continue;
                    }
                    let v = render_json(&renderer, &self.report.file, v)
                        .map_err(|e| format!("destination `{profile}` option `{k}`: {e}"))?;
                    options.insert(k.clone(), v);
                }
                let zip = match &d.zip {
                    Some(z) => Some(crate::zip_pack::ZipSpec {
                        password: match &z.password {
                            Some(pw) => Some(
                                renderer
                                    .render_value(&self.report.file, pw, minijinja::Value::UNDEFINED)
                                    .map_err(|e| format!("destination `{profile}` `zip.password`: {e}"))?,
                            ),
                            None => None,
                        },
                        encryption: z.encryption,
                    }),
                    None => None,
                };
                Ok::<_, Fail>(RenderedDest {
                    profile: profile.clone(),
                    path,
                    options,
                    attach: d.attach.clone(),
                    hold: d.hold,
                    rate: self.opts.rate.or(d.rate),
                    zip,
                    zip_file: None,
                })
            })();
            renderer.set_destination(None);
            self.outs[oi].dests.push(rendered?);
        }
        Ok(())
    }

    /// What a real run of this Binding would use and produce, for `dre compile` and `validate`.
    fn plan(&mut self) -> BindingPlan {
        let compiled = self
            .b
            .queries
            .iter()
            .map(|q| {
                rel(
                    self.project.root(),
                    &self.compiled_dir.join(format!("{}.sql", q.query)),
                )
            })
            .collect();
        let mut outputs = Vec::new();
        for oi in 0..self.outs.len() {
            if !crate::formats::Format::of(&self.b.outputs[oi]).known() {
                continue;
            }
            let file = self.file_names(oi);
            let o = &self.b.outputs[oi];
            let destinations = self.outs[oi]
                .dests
                .iter()
                .map(|d| {
                    let out = self.project.profiles().target(Role::Destination, &d.profile);
                    PlannedDestination {
                        profile: d.profile.clone(),
                        kind: out.map(|o| o.kind.clone()),
                        target: Some(self.project.profiles().target_of(Role::Destination, &d.profile)),
                        path: d.path.clone(),
                        delivers: out.is_some(),
                    }
                })
                .collect();
            outputs.push(PlannedOutput {
                name: o.name.clone(),
                format: o.format.clone(),
                output: rel(self.project.root(), &self.run_dir.join(file)),
                destinations,
            });
        }
        let pool = self.pool.clone().expect("the pool is made before rendering");
        let queries = self
            .parsed
            .queries
            .iter()
            .map(|q| {
                let connection = q.connection.clone().unwrap_or_default();
                PlannedQuery {
                    query: q.query.clone(),
                    kind: pool.kind(&connection).unwrap_or_default(),
                    target: self.project.profiles().target_of(Role::Connection, &connection),
                    connection,
                    sources: q.sources.clone(),
                }
            })
            .collect();
        BindingPlan {
            report: self.report.name.clone(),
            set: self.b.set.clone(),
            compiled,
            profile: self.parsed.inherited.clone(),
            queries,
            target: self.target.clone(),
            outputs,
            schedules: self.b.schedules.clone(),
        }
    }
}

/// Render every string inside a destination option value.
pub(super) fn render_json(renderer: &Renderer, file: &Path, v: &Json) -> Result<Json, RenderError> {
    Ok(match v {
        Json::String(s) => Json::String(renderer.render_value(file, s, minijinja::Value::UNDEFINED)?),
        Json::Array(a) => Json::Array(
            a.iter()
                .map(|v| render_json(renderer, file, v))
                .collect::<Result<_, _>>()?,
        ),
        Json::Object(o) => Json::Object(
            o.iter()
                .map(|(k, v)| Ok((k.clone(), render_json(renderer, file, v)?)))
                .collect::<Result<_, RenderError>>()?,
        ),
        other => other.clone(),
    })
}
