//! `extends:`: a report built on another report's queries, with overlays, end to end on DuckDB.

mod common;

use common::{DUCK_PROFILES, TestProject};

const SALES: &str = "\
select * from (values
  ('EMEA', 'e1', 'i1', 10.5, date '2026-07-03'),
  ('UK',   'e1', 'i2',  4.5, date '2026-08-10'),
  ('UK',   'e2', 'i3',  2.0, date '2026-10-01'),
  ('APAC', 'e2', 'i4',  7.0, date '2026-09-01')
) as t(region, entity, invoice_id, revenue, posted)
where revenue >= {{ var('min_revenue') }}
";

/// The base: `month_end`, with a Set, a var, a format and a total on `revenue`, and two queries.
fn project(extra: &[(&str, &str)]) -> TestProject {
    let mut files = vec![
        ("dre_project.yml", "name: acme\ndefault_profile: warehouse\n"),
        ("dependencies.yml", "plugins:\n  - duckdb\n  - csv\n  - xlsx\n"),
        (
            "reports/finance/month_end/month_end.yml",
            "queries:\n\
             \x20 - query: sales\n\
             \x20   tab_name: Sales\n\
             \x20   columns: {revenue: {format: \"#,##0.00\", total: sum}}\n\
             \x20 - entities\n\
             vars: {min_revenue: 0}\n\
             sets:\n\
             \x20 - {name: all}\n\
             \x20 - {name: big, vars: {min_revenue: 5}}\n\
             default_set: all\n\
             output: {format: xlsx, destination: {profile: local, path: base_out/me.xlsx}}\n",
        ),
        ("reports/finance/month_end/sales.sql", SALES),
        (
            "reports/finance/month_end/entities.sql",
            "select 'e1' as entity union all select 'e2'\n",
        ),
    ];
    files.extend_from_slice(extra);
    TestProject::new(&files, DUCK_PROFILES)
}

fn report(yaml: &str) -> (&'static str, String) {
    ("reports/self/mine/mine.yml", yaml.to_string())
}

fn with(yaml: &str) -> TestProject {
    let (path, body) = report(yaml);
    project(&[(path, &body)])
}

#[test]
fn a_filter_picks_renames_and_sorts_the_base_query() {
    let p = with(
        "extends: month_end\n\
         queries:\n\
         \x20 - query: sales\n\
         \x20   where:\n\
         \x20     - {column: region, op: in, value: [EMEA, UK]}\n\
         \x20     - {column: posted, op: between, value: [\"2026-07-01\", \"2026-09-30\"]}\n\
         \x20   columns: {entity: {}, revenue: {name: Revenue}}\n\
         \x20   sort: [{column: revenue, desc: true}]\n\
         output: {format: csv}\n",
    );
    p.dre("run", &["mine"]).ok();
    assert_eq!(
        p.read("target/run/mine/default/mine.csv"),
        "entity,Revenue\r\ne1,10.5\r\ne1,4.5\r\n"
    );
    // Only the listed query runs, and the base's output and destination aren't inherited.
    assert!(!p.path("base_out/me.xlsx").exists());
    let compiled = p.read("target/compiled/mine/default/sales.sql");
    assert!(compiled.contains("\"region\" in ('EMEA', 'UK')"), "{compiled}");
}

#[test]
fn group_by_and_measures_drop_other_columns_and_vars_pick_the_base_set() {
    let p = with(
        "extends: month_end\n\
         set: big\n\
         queries:\n\
         \x20 - query: sales\n\
         \x20   group_by: [entity]\n\
         \x20   measures: {revenue: sum, invoices: {column: invoice_id, fn: count}}\n\
         \x20   sort: [entity]\n\
         output: {format: csv}\n",
    );
    p.dre("run", &["mine"]).ok();
    // Set `big` reads min_revenue 5: only the 10.5 and 7.0 rows.
    assert_eq!(
        p.read("target/run/mine/default/mine.csv"),
        "entity,revenue,invoices\r\ne1,10.5,1\r\ne2,7.0,1\r\n"
    );
    // `vars:` over the Set's.
    p.write(
        "reports/self/mine/mine.yml",
        "extends: month_end\nset: big\nvars: {min_revenue: 0}\nqueries:\n  - {query: sales, group_by: [entity], measures: {revenue: sum}, sort: [entity]}\noutput: {format: csv}\n",
    );
    p.dre("run", &["mine", "--accept-schema-change"]).ok();
    assert_eq!(
        p.read("target/run/mine/default/mine.csv"),
        "entity,revenue\r\ne1,15.0\r\ne2,9.0\r\n"
    );
}

#[test]
fn a_bundle_reads_several_bases_each_with_its_own_vars() {
    let p = project(&[
        (
            "reports/finance/aging/aging.yml",
            "queries: [ages]\nvars: {as_of: '2026-01-01'}\noutput: {format: csv}\n",
        ),
        (
            "reports/finance/aging/ages.sql",
            "select '{{ var('as_of') }}' as as_of, {{ var('min_revenue', 0) }} as m\n",
        ),
        (
            "reports/self/mine/mine.yml",
            "vars: {min_revenue: 5}\n\
             extends:\n\
             \x20 - {report: month_end, as: me}\n\
             \x20 - {report: aging, as: ar, vars: {as_of: '2026-09-30'}}\n\
             queries:\n\
             \x20 - {query: me.sales, where: [{column: region, op: \"=\", value: EMEA}], columns: {revenue: {}}}\n\
             \x20 - {query: ar.ages, tab_name: Aging}\n\
             output: {format: csv}\n",
        ),
    ]);
    p.dre("run", &["mine"]).ok();
    assert_eq!(
        p.read("target/run/mine/default/mine_Sales.csv"),
        "revenue\r\n10.5\r\n"
    );
    assert_eq!(
        p.read("target/run/mine/default/mine_Aging.csv"),
        "as_of,m\r\n2026-09-30,5\r\n"
    );
}

#[test]
fn validate_rejects_chains_unread_vars_unknown_queries_and_a_missing_output() {
    let p = project(&[
        (
            "reports/self/mine/mine.yml",
            "extends: month_end\nvars: {nope: 1}\nqueries: [sales, missing]\n",
        ),
        (
            "reports/self/chain/chain.yml",
            "extends: mine\nqueries: [sales]\noutput: {format: csv}\n",
        ),
        (
            "reports/self/lost/lost.yml",
            "extends: nowhere\nset: x\nqueries: [sales]\noutput: {format: csv}\nprofile: warehouse\n",
        ),
    ]);
    p.dre("validate", &[])
        .failed()
        .says("report `chain`: `extends: mine` names a report that itself uses `extends:`")
        .says("report `mine`: var `nope` isn't one report `month_end` reads")
        .says("report `mine`: query `missing` isn't one of report `month_end`'s queries")
        .says("report `mine` needs its own `output:`")
        .says("report `lost`: `extends: nowhere` doesn't name a report")
        .says("report `lost`: `profile` can't be used with `extends:`");
}

#[test]
fn an_unknown_column_fails_the_check_and_the_run() {
    let p = with(
        "extends: month_end\nqueries:\n  - {query: sales, where: [{column: country, op: '=', value: UK}]}\noutput: {format: csv}\n",
    );
    p.dre("validate", &["--live"])
        .failed()
        .says("query `sales` of report `month_end` doesn't return `country`");
    p.dre("run", &["mine"]).failed().says("doesn't return `country`");
}

#[test]
fn overlay_keys_need_extends() {
    let p = project(&[
        (
            "reports/self/plain/plain.yml",
            "queries: [{query: q, limit: 3}]\n",
        ),
        ("reports/self/plain/q.sql", "select 1 as n\n"),
    ]);
    p.dre("validate", &[])
        .failed()
        .says("`limit` of query `q` only works in a report that uses `extends:`");
}

#[test]
fn the_manifest_lists_the_bases_and_marks_built_from_verified() {
    let p = with(
        "extends: month_end\nqueries:\n  - {query: sales, columns: {revenue: {total: sum}}}\noutput: {format: csv}\n",
    );
    p.dre("validate", &[]).ok();
    let m = p.json("target/manifest.json");
    let mine = &m["reports"]["mine"];
    assert_eq!(mine["depends_on"]["reports"], serde_json::json!(["month_end"]));
    assert_eq!(mine["built_from_verified"], true);
    assert!(m["reports"]["month_end"].get("built_from_verified").is_none());
    // The base's format is inherited under the overlay's own settings.
    assert_eq!(
        mine["queries"][0]["columns"]["revenue"],
        serde_json::json!({"format": "#,##0.00", "total": "sum"})
    );

    // A key outside the overlay list (a formula) makes it custom.
    p.write(
        "reports/self/mine/mine.yml",
        "extends: month_end\nqueries:\n  - {query: sales, columns: {revenue: {formula: '={revenue}*2'}}}\noutput: {format: csv}\n",
    );
    p.dre("validate", &[]).ok();
    let m = p.json("target/manifest.json");
    assert!(m["reports"]["mine"].get("built_from_verified").is_none());
}

#[test]
fn the_base_setup_queries_still_run_first() {
    let p = project(&[
        (
            "reports/finance/staged/staged.yml",
            "queries: [{query: stage, tab: false}, staged_rows]\noutput: {format: csv}\n",
        ),
        (
            "reports/finance/staged/stage.sql",
            "create temp table staging as select range as n from range(5)\n",
        ),
        (
            "reports/finance/staged/staged_rows.sql",
            "select n from staging\n",
        ),
        (
            "reports/self/mine/mine.yml",
            "extends: staged\nqueries: [{query: staged_rows, sort: [{column: n, desc: true}], limit: 2}]\noutput: {format: csv}\n",
        ),
    ]);
    p.dre("run", &["mine"]).ok();
    assert_eq!(p.read("target/run/mine/default/mine.csv"), "n\r\n4\r\n3\r\n");
}

#[test]
fn every_kind_of_condition_and_aggregate_runs_on_duckdb() {
    let p = with(
        "extends: month_end\n\
         queries:\n\
         \x20 - query: sales\n\
         \x20   where:\n\
         \x20     - {column: region, op: not_in, value: [APAC]}\n\
         \x20     - {column: region, op: '!=', value: \"it's\"}\n\
         \x20     - {column: revenue, op: '>', value: 3}\n\
         \x20     - {column: revenue, op: '<=', value: 10.5}\n\
         \x20     - {column: invoice_id, op: not_null}\n\
         \x20     - {column: entity, op: contains, value: '1'}\n\
         \x20   group_by: [entity]\n\
         \x20   measures:\n\
         \x20     lo: {column: revenue, fn: min}\n\
         \x20     hi: {column: revenue, fn: max}\n\
         \x20     mean: {column: revenue, fn: avg}\n\
         \x20     rows: {fn: count}\n\
         output: {format: csv}\n",
    );
    p.dre("run", &["mine"]).ok();
    assert_eq!(
        p.read("target/run/mine/default/mine.csv"),
        "entity,lo,hi,mean,rows\r\ne1,4.5,10.5,7.5,2\r\n"
    );
}

#[test]
fn a_var_the_base_reads_through_ref_or_a_macro_can_be_set() {
    let p = project(&[
        (
            "reports/other/refd/refd.yml",
            "queries: [r]\noutput: {format: csv}\n",
        ),
        (
            "reports/other/refd/r.sql",
            "select * from ({{ ref('shared_q') }}) t, (select {{ pick() }} as m) u\n",
        ),
        (
            "reports/other/refd/shared_q.sql",
            "select {{ var('n', 1) }} as n\n",
        ),
        (
            "macros/pick.sql",
            "{% macro pick() %}{{ var('m', 1) }}{% endmacro %}\n",
        ),
        (
            "reports/self/mine/mine.yml",
            "extends: refd\nvars: {n: 2, m: 3}\nqueries: [r]\noutput: {format: csv}\n",
        ),
    ]);
    p.dre("run", &["mine"]).ok();
    assert_eq!(p.read("target/run/mine/default/mine.csv"), "n,m\r\n2,3\r\n");
}

/// `mine` builds on `month_end`; both have a report-level `schedules:`, and schedules.yml has
/// one more entry for `mine`.
fn scheduled() -> TestProject {
    project(&[
        (
            "reports/finance/month_end/month_end_schedules.yml",
            "name: month_end\nschedules:\n  - {name: base_monthly, set: big, cron: \"0 6 1 * *\"}\n",
        ),
        (
            "reports/self/mine/mine.yml",
            "extends: month_end\n\
             queries: [{query: sales, columns: {entity: {}, revenue: {}}}]\n\
             output: {format: csv}\n\
             schedules:\n\
             \x20 - {name: mine_big, cron: \"0 7 * * *\", vars: {min_revenue: 5}}\n",
        ),
        (
            "schedules.yml",
            "- {name: mine_weekly, report: mine, cron: \"0 7 * * 1\"}\n",
        ),
    ])
}

#[test]
fn report_level_schedules_are_listed_like_schedules_yml_entries_and_never_inherited() {
    let p = scheduled();
    p.dre("validate", &[]).ok();
    let m = p.json("target/manifest.json");
    let s = &m["schedules"];
    assert_eq!(
        s["mine_big"],
        serde_json::json!({
            "name": "mine_big",
            "report": "mine",
            "schedule": {"cron": "0 7 * * *"},
            "enabled": true,
            "vars": {"min_revenue": 5},
            "bindings": [{"report": "mine", "set": null}]
        })
    );
    // A schedules.yml entry for the same report is kept and listed on its own.
    assert_eq!(
        s["mine_weekly"]["bindings"],
        serde_json::json!([{"report": "mine", "set": null}])
    );
    // The base's schedule runs the base only: `extends:` never inherits it.
    assert_eq!(
        s["base_monthly"]["bindings"],
        serde_json::json!([{"report": "month_end", "set": "big"}])
    );
    assert_eq!(
        m["reports"]["mine"]["bindings"][0]["schedules"],
        serde_json::json!(["mine_weekly", "mine_big"])
    );

    let r = p.dre("schedule", &["ls", "--output", "json"]);
    r.ok();
    let d: serde_json::Value = serde_json::from_str(&r.stdout).unwrap();
    for name in ["mine_big", "mine_weekly", "base_monthly"] {
        assert!(d["schedules"].get(name).is_some(), "{name}: {}", r.stdout);
    }
    assert_eq!(
        d["schedules"]["mine_big"]["vars"],
        serde_json::json!({"min_revenue": 5})
    );
}

#[test]
fn run_schedule_runs_a_report_level_schedule_with_its_vars() {
    let p = scheduled();
    p.dre("run", &["--schedule", "mine_big"]).ok();
    assert_eq!(
        p.read("target/run/mine/default/mine.csv"),
        "entity,revenue\r\ne1,10.5\r\ne2,7.0\r\n"
    );
    assert!(!p.path("base_out/me.xlsx").exists());
}

#[test]
fn a_report_level_schedule_names_no_target_and_shares_the_name_space() {
    let p = scheduled();
    p.write(
        "reports/self/mine/mine.yml",
        "extends: month_end\nqueries: [sales]\noutput: {format: csv}\n\
         schedules:\n\
         \x20 - {name: mine_weekly, cron: \"0 7 * * *\"}\n\
         \x20 - {name: other, report: month_end, cron: \"0 7 * * *\"}\n",
    );
    p.dre("validate", &[])
        .failed()
        .says("schedule `mine_weekly` is already declared")
        .says("a report's `schedules:` entry runs that report");
}
