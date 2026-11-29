---
title: "Build on another report with extends:"
description: "Reuse a reviewed report's queries with extends: filter, group, pick, rename, sort and limit them, give the result its own output, and bundle several reports into one."
section: build-reports
position: 12
---

# Build on another report with `extends:`

A team has a reviewed month-end report. Someone needs only EMEA, grouped by entity, as their own
workbook. Instead of copying the SQL, their report **extends** the reviewed one: it names it,
lists the queries it wants, and says what to change about each. The SQL stays in one place, so
a fix to the base reaches every report built on it.

```yaml
# reports/self_serve/emea_month_end/emea_month_end.yml
extends: month_end                 # the base report
set: emea                          # optional: one of the base's Sets
vars: {period: 2026-Q3}            # optional: only vars the base reads
queries:                           # only the queries listed here are kept
  - query: sales
    tab_name: Sales
    where:                         # every condition must hold (AND)
      - {column: region, op: in, value: [EMEA, UK]}
      - {column: posted, op: between, value: ["2026-07-01", "2026-09-30"]}
    group_by: [entity, account]
    measures:
      revenue: sum                 # sum | count | min | max | avg of that column
      invoices: {column: invoice_id, fn: count}
    columns:                       # pick, order, rename, format, total
      entity: {}
      account: {}
      revenue: {name: Revenue EUR, format: "#,##0.00", total: sum}
    sort: [{column: revenue, desc: true}]
    limit: 100
output:                            # required: never taken from the base
  format: xlsx
  destination: {profile: sharepoint_finance, path: "/Finance/EMEA.xlsx"}
```

## What the report takes from its base

- **Taken:** the queries it lists (their SQL, connection and `secret_columns`), each query's
  column formats and totals (`columns:` in the base), its tab name, and the base's vars (with the
  Set's, when `set:` picks one). The base's setup queries (`tab: false`) run first, so temp
  tables the listed queries read still exist.
- **Never taken:** the base's `output:`, destinations and schedules. The report says where its
  result goes with its own `output:`, and schedules it with its own `schedules:` or in
  `schedules.yml`, like any report ([Schedules](schedules.md#schedules-in-the-reports-yaml)).
- Queries the report doesn't list are dropped.

Beside `extends:`, a report sets only `queries`, `output`, `schedules`, `vars`, `set`, and the metadata keys
`name`, `description`, `meta` and `tags`. A base can't itself use `extends:`: there are no chains.
To build on a report that extends another, build on the report it extends.

## Changing a query

Each `queries:` entry names one of the base's queries and may change it with these keys:

| Key | What it does |
|---|---|
| `where` | Keeps the rows where every condition holds: `{column, op, value}`. |
| `group_by` | Groups the rows by these columns. Every other column is dropped, except `measures`. |
| `measures` | Aggregates: `revenue: sum` sums the column `revenue`; `{column, fn}` names another column; `{fn: count}` counts rows. |
| `columns` | Picks the columns kept, in order. `name:` renames one; `format:` and `total:` work as in any report. |
| `sort` | Orders the rows: a column name, or `{column, desc: true}`. |
| `limit` | Keeps at most this many rows. |
| `tab_name` | The tab's name. Default: the base's. |

The operators of `where` are `=`, `!=`, `<`, `<=`, `>`, `>=`, `in` and `not_in` (a list of
values), `between` (two values), `is_null` and `not_null` (no value), and `contains` (a string).
There's no `or`: the conditions are all ANDed.

DRE doesn't edit the base's SQL. It wraps it:

```sql
select "entity", "account", "revenue" as "Revenue EUR" from (
select "entity", "account", sum("revenue") as "revenue", count("invoice_id") as "invoices" from (
<the base query, as rendered>
) as base
where "region" in ('EMEA', 'UK')
  and "posted" between '2026-07-01' and '2026-09-30'
group by "entity", "account"
) as overlay
order by "revenue" desc
limit 100
```

Column names are quoted with the source plugin's identifier quote, and values are written as the
plugin's literals: nothing from the YAML reaches the SQL as written. `dre compile` writes the
wrapped SQL to `target/compiled/`. The `contains` operator uses `position(... in ...)`, which
BigQuery doesn't have.

Other query keys (`anchor`, `header`, `autofit`, `style`, `on_empty`, `secret_columns`,
`data_tests`) work as in any report. `profile` and `tab` can't be set: the base decides them.

## Bundles: several bases in one report

`extends:` also takes a list. Each base gets an alias with `as:`, and its queries are named
`<as>.<query>`. Each query has its own overlay. Queries from different bases aren't joined.

```yaml
vars: {period: 2026-09}            # every base that reads it
extends:
  - {report: month_end, as: me, set: emea}
  - {report: ar_aging,  as: ar, vars: {as_of: 2026-09-30}}
queries:
  - {query: me.sales, tab_name: Sales, where: [{column: region, op: "=", value: EMEA}]}
  - {query: ar.aging, tab_name: Aging}
output: {format: xlsx, destination: {profile: sharepoint_finance, path: "/Finance/Pack.xlsx"}}
```

Each base's queries run with that base's vars, then the top-level `vars:` it reads, then its own
`vars:`. Each runs on its base's connection.

## Checks

`dre validate` stops when:

- `extends:` names a report that doesn't exist (`unknown-report`), or one that itself uses
  `extends:` (`extends-chain`);
- `set:` isn't one of the base's Sets, or the base has Sets, no `default_set` and no `set:`
  (`unknown-set`);
- a var in `vars:` isn't one the base reads (`unread-var`): one in its vars, `var_schema` or the
  project's, or one its SQL reads with `var('name')`;
- a query isn't one of the base's (`unknown-query`);
- the report has no `output:` (`missing-output`);
- `columns` or `sort` names a column the grouping drops, or a key has the wrong shape.

Which columns the base query returns is known only from the database. A run, and
`dre validate --live`, reads them first (the base wrapped in `where 1 = 0`) and stops with
`unknown-column` when an overlay names one that isn't there.

## In the manifest

`manifest.json` lists the reports a report builds on in `depends_on.reports`, so "what depends on
this report" has an answer. A report that uses `extends:` and only the overlay keys above (no
data tests or column formulas) is marked `"built_from_verified": true`: it adds no
logic of its own beyond filtering and shaping a reviewed report.

<!-- docs-nav: generated by .github/scripts/docs_sections.py from docs/sections.json -->

---

**Previous:** [Moving from SAS, SSRS or Crystal](moving-from-ssrs-or-crystal.md) · **Next:** [Connections and targets](connections.md)
