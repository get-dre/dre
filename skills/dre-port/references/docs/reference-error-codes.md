---
title: "Error codes reference"
description: "Every error code DRE reports, grouped by usage, config, plugins, connections, queries and delivery, with what each one means and how to fix it."
section: reference
position: 12
---

# Error codes reference

<!-- Generated from crates/dre-core/src/codes.rs. Edit the registry, not this page. -->

Every problem DRE reports has a code: `error[unknown-key]: ...` in the console, `code` in `--log-format json` events, `dre validate --json` and `run_results.json`. `dre explain <code>` prints the explanation below. A plugin's own codes are namespaced by the plugin (`sftp/host-key-mismatch`) and documented with it. Codes are stable: one is never reused for something else.

Each code has a kind, which decides `dre`'s exit code and whether trying again can help.

## Usage: how the command was called

### ambiguous-selector

A bare selector picks different reports as a report, tag or folder.

A bare name is read as a report name, a tag and a folder name; when those pick different reports DRE refuses rather than guess. Write the one you mean: `report:<name>`, `tag:<tag>` or `folder:<dotted path>`.

### invalid-selector

A selector can't be resolved.

The selector (`-s`, `--set`, `--schedule`) doesn't resolve to Bindings to run. The message says why; `dre ls` lists what exists.

### project-file-missing

There's no dre_project.yml.

DRE looks for `dre_project.yml` in `--project-dir` (default: the current folder). Run the command from the project root, pass `--project-dir`, or create a project with `dre new`.

### retry-failed

`--retry-failed` can't redo that run.

`dre run --retry-failed <run id>` redoes a run's failed and never-started rows from the query results it saved in its run folder. The run must still be in the target path (`keep_runs` prunes older runs; `dre history` lists them) with its `results/` folder. A run whose per-row outputs have `keep_results: false` saved none, and a retry of it runs the queries again. A retry is refused when a per-row output's destinations (their profiles, paths or order) changed since that run, because it matches each by its place: run the report again instead.

### selector-matches-nothing

A selector or schedule matches no report.

The selector (`-s`, a schedule's `select:` or `report:`) names no report, folder, tag or Set. `dre ls` lists what exists.

### unknown-source

A selector names a source that doesn't exist.

`source:<name>` selects reports using that source; the name must be declared under `sources:`.

### unused-var

A `--var` name appears nowhere in the project.

No project file mentions the name, so nothing can read it with `var()`: usually a typo (`--var regoin=EU`), and the run uses the template's default instead. A warning; check the spelling.

## Config: the project's files

### compile-failed

A report doesn't compile.

`dre compile` or `validate` couldn't render a Binding's SQL. The message has the cause.

### compile-needs-run

A report can only be checked by running it.

The report queries the database while rendering (`run_query()`, `columns()`), so `validate` can't compile it offline. `dre run` (or `validate --live`) checks it.

### conflicting-declaration

Two fragments of a report set the same key.

A report may be split over several YAML files, but each key is set in one of them only. Remove the key from one file.

### conflicting-packages

A macro package is declared twice with different revisions.

Declare each package once, at one revision.

### conflicting-plugin-constraints

Two declarations of a plugin allow no common version.

Repeated declarations in dependencies.yml must have constraints some version satisfies. Align them.

### conflicting-plugin-sources

A plugin is declared with two sources.

Every declaration of a package must agree on where it comes from (`github:`, `local:`, `registry:`).

### connection-conflict

A query would need two connections.

A query uses sources (or a `profile:`) on different connections, but one query runs on one connection. Split it, or move the tables to one system.

### duplicate-lookup

Two lookups have the same name.

Lookups are named after their file, without the extension; two files with one name are ambiguous.

### duplicate-output

Two outputs would have the same name or file.

Outputs of one report need unique `name:`s, and two unnamed outputs of one format would write the same file. Give each output a `name:`.

### duplicate-package

Two macro packages have the same name.

Macros are called through the package's name, so names are unique.

### duplicate-ref-name

A lookup and a .sql file have the same name.

`ref()` names are shared by `.sql` files and lookups, so they must be unique. Rename one.

### duplicate-report-name

Two reports have the same name.

Report names are unique across the project: a report's name is its folder's (or its `name:`), and an unmanaged report is named after its `.sql` file. Rename one of them.

### duplicate-schedule-name

Two schedules have the same name.

Schedule names are unique across the project.

### duplicate-set

A Set is declared or listed twice.

Set names are unique in `sets.yml` files, and a report lists each Set once.

### duplicate-source

Two sources have the same name.

Source names are unique across the project's YAML files.

### duplicate-source-column

A table declares a column twice.

Column names are unique within a table, compared case-insensitively.

### duplicate-source-table

A source declares a table twice.

Table names are unique within a source.

### duplicate-sql-name

Two .sql files have the same name.

Queries are found by file name across `reports/`, so two `.sql` files with one name are ambiguous. Rename one.

### duplicate-timing-name

Two timings have the same name.

Timing names are unique across the project.

### exclude-and-queries

A Set uses both `exclude:` and `queries:`.

A Set either leaves queries out (`exclude:`) or replaces them (`queries:`), not both.

### extends-chain

`extends:` names a report that itself uses `extends:`.

A report can build on a report that has its own queries, never on one that uses `extends:`: there are no chains. Build on the report it extends, or copy it.

### for-each-failed

A per-row output can't be split by its key.

Before anything renders, a `for_each` output's driver must give one row per key (no duplicates), every query of the output must have the key columns, the rows' file names must differ, and with `on_orphan_rows: fail` no row may have a key missing from the driver. The message says which. Nothing was written or delivered.

### invalid-cell

A cell reference isn't valid.

Cells are written like `A1` or `AB12`.

### invalid-component

A component name is wrong.

A `component:` entry in a destination option must name a `.json` file inside the project or an installed package: a file name, a path from the project root, or `<package>/<file>.json`. A bare name that matches several files must be given as a path.

### invalid-connection-setting

A profile entry's connection setting is wrong.

The entry's plugin checked its settings without connecting: a required field is missing, a value has the wrong form or isn't one of the allowed values, or two settings can't go together. The message names the setting; fix it in `profiles.yml`.

### invalid-destination-option

A destination option is wrong.

An `output.destination` entry has a bad value for one of its options (`attach:` naming no output, a plugin's option of the wrong type). The message names the option.

### invalid-field

A key has a value of the wrong type or shape.

The value doesn't fit the key: a string where a list is expected, a number out of range, an unknown choice, an unknown key inside a `var_schema` declaration (`allowd:` for `allowed:`), or a Set in `sets.yml` that isn't a map. The message says what the key takes.

### invalid-folder-config

Folder config under `reports:` has the wrong shape.

Each folder under `reports:` in dre_project.yml is a map: `+` keys are settings, other keys are subfolders.

### invalid-locale

A locale isn't one the number filters know.

`locale:` takes a tag such as `en`, `de-DE` or `fr`; the message lists what's known.

### invalid-lookup

A lookup or its config is wrong.

A lookup is a csv, xlsx, xls, json or jsonl file under `lookups/` (or a `.yml` of rows), with an optional `<name>.yml` config of `columns`, `sheet` and `load`. `sheet` is a sheet name, so quote one that looks like a number (`'2026'`). The message names the problem.

### invalid-output-option

An output option is wrong.

A shared output key (`template`, `extension`, ...) or a format's option has a bad value, or applies to another format, or two tabs of one file-per-tab output would write the same file name. The message names the option.

### invalid-package

A macro package is broken.

The package's folder or manifest couldn't be read. The message has the reason.

### invalid-packages

`packages:` is wrong.

`packages:` (in dependencies.yml) is a list of macro packages, each with `git:` and `revision:`, or `local:`.

### invalid-plugin-declaration

A `plugins:` entry is wrong.

Each entry is a package name, `name: "<version>"`, or a map with `name:` and one of `github:`, `local:`, `registry:`.

### invalid-profile

A profile in profiles.yml is wrong.

Each profile has `targets:`, a map of entries with a `type:` (or `{deliver: false}` for a destination), and optionally `target:`, the entry it uses by default.

### invalid-profile-value

A value that chooses a connection uses something only a connection has.

`profile:` and `default_profile` are rendered before any connection is open, so they can't use `connection.*`, `run_query()` or `columns()`.

### invalid-profiles

profiles.yml has the wrong shape.

profiles.yml is a map with `connections:` and/or `destinations:`, each a map of profiles. See the profiles.yml reference.

### invalid-project

dre_project.yml has the wrong shape.

`dre_project.yml` must be a map of keys (`name:`, `default_profile:`, ...). See the dre_project.yml reference.

### invalid-query-name

A query is named with a path or extension.

`queries:` entries are bare `.sql` file names without folders or the extension: `orders`, not `reports/sales/orders.sql`.

### invalid-report

A report file has the wrong shape.

A report YAML file must be a map of report keys (`queries:`, `output:`, ...). See the report reference.

### invalid-schedule

A schedule is wrong.

Each schedules.yml entry has a `name`, `report:` (optionally `set:`) or `select:`, and a timing: `timing:` naming one in timings.yml, or its own `cron`, `every` or `rrule`.

### invalid-source

A source declaration is wrong.

`sources:` is dbt's format: a list of sources, each with a `name:` and `tables:`, optionally `database`, `schema`, `profile`, `quoting`, `tags`, `meta`. See the sources reference.

### invalid-target-path

The target path isn't usable.

The target path (`--target-path`, `DRE_TARGET_PATH` or `target_path:`) must be a local or mounted folder outside the project's sources, not a URL. To copy outputs to object storage, deliver them with a destination.

### invalid-template

An xlsx template binding is wrong.

`output.template` needs a `file:`, and each binding a `sheet:` with either a table block (`query`, optional `anchor`, `columns`) or a single cell (`cell` with `value`, or `query` + `column`).

### invalid-timezone

A timezone isn't a known IANA name.

`timezone:` takes an IANA name such as `Australia/Sydney` or `UTC`, not an offset or abbreviation.

### invalid-timing

A timing in timings.yml is wrong.

Each timing is a map with exactly one of `cron`, `every` or `rrule`, and optionally `starting`, `at`, `except`, `also` and `timezone`.

### invalid-version-constraint

A plugin's version constraint doesn't parse.

Constraints are semver requirements such as `1.2.0`, `>=1.0` or `^1`.

### jinja-syntax

A template doesn't compile.

A Jinja template in SQL or YAML has a syntax error: an unclosed `{{` or `{%`, an unknown tag. The message has the line.

### misplaced-packages

`packages:` is in the wrong file.

Macro packages are declared in dependencies.yml at the project root.

### missing-component

A component file doesn't exist.

A `component:` entry names a `.json` file that isn't in the project or any installed package. A bare name is looked for next to the report's YAML, up to the project root, anywhere in the project, then by name in the installed packages. Run `dre deps` if it comes from a package.

### missing-field

A required key is missing.

The file leaves out a key it needs, e.g. `name:` in dre_project.yml, or the name of a report outside a report folder.

### missing-output

A report that uses `extends:` has no `output:`.

`extends:` never takes the base's output, destinations or schedules, so the report says where its result goes with its own `output:`.

### missing-queries

A report has no queries.

A managed report needs a `queries:` list naming `.sql` files under `reports/`. A YAML file that only configures a report must name one that declares `queries:`. `queries: []` makes a report with only `message` outputs: a file output needs at least one query.

### missing-target-entry

A profile has no entry for the run's target.

Each profile the run uses picks an entry by `--target`, else `DRE_TARGET`, else its own `target:`, else `dev`. Add that entry to the profile's `targets:`, or choose another target. A destination can deliver nowhere on a target with `{deliver: false}`.

### missing-template

A template file doesn't exist.

`output.template.file` names a file that isn't in the project. Paths are relative to the project root.

### moved-plugin-declaration

Plugins are declared under an old key.

Plugin packages are declared under `plugins:` in dependencies.yml, not `destinations:`, `formats:` or a list of names under `sources:`.

### no-connection

A query has no connection.

Nothing gives the query a connection: give it `profile:`, use a source with a `profile:`, or give the report one (`profile:` on the report or Set, a folder's `+profile`, or `default_profile` in dre_project.yml).

### no-result-set

A query that makes a tab returned no result set.

The query's last statement returned no rows to write (it created a view, set a variable). If it only prepares data for later queries, give it `tab: false` in the YAML.

### other-report-errors

Reports outside the run's selection have errors.

The selected reports can run. Errors discovered in other reports are recorded in `run_results.json` under `project_errors`, one entry per report. Run `dre validate` for the full project check; project-wide dependency errors still stop a run.

### package-missing

A macro package isn't there.

A local package's folder doesn't exist, or a git package isn't installed; run `dre deps`.

### package-name-clash

A macro package's name is already taken.

Package names are Jinja variables, so one can't share a name with a DRE function, a project macro or the project itself.

### parse-failed

A query doesn't render.

Rendering a query without a database failed: a macro error, a bad `source()` or `ref()`, a function used where it can't run. The message has the cause.

### profile-and-sets

A report sets both `profile:` and `sets:`.

With Sets, each Set chooses its connection; give the report one or the other.

### profiles-missing

The project uses profiles but there's no profiles.yml.

DRE looks for profiles.yml in `--profiles-dir`, `DRE_PROFILES_DIR`, the project directory, then `~/.dre`. Create one with `dre init`, or point DRE at yours.

### ref-cycle

`ref()` calls go round in a circle.

Shared SQL files `ref()` each other in a loop. The message shows the cycle; break it.

### removed-key

A key that was removed.

The key belonged to an older DRE. The message says what replaces it.

### removed-template-name

A template uses a name that was removed.

The function or variable was renamed in an earlier release; the message says what to use.

### render-failed

A template failed to render during the run.

A destination, message or `when:` template failed to render with the run's results. The message has the cause.

### schedule-moved

A schedule is set where schedules are no longer written.

Schedules moved from report and folder YAML (`schedule:`, `+schedule`) to schedules.yml, as named entries.

### schedule-needs-anchor

A timing needs a start date.

`every`, and an rrule with `INTERVAL` above 1, a `COUNT` or a day taken from its start, need `starting:` to know which days to fire on.

### schedule-no-time

A timing has no time of day.

An `every` or `rrule` timing without `at:` (or `BYHOUR`) fires at midnight. Add `at:` to fire at another time.

### schedule-path-clash

Two schedules of one Binding deliver to the same path.

With the same vars and date, two schedules would write the same file and one would overwrite the other. Give them different vars, or a path that tells them apart.

### schedule-seconds

A cron expression has seconds.

DRE's cron expressions have five fields (minute to weekday); a sixth field of seconds isn't supported.

### schedule-timezone-mismatch

A schedule fires in another timezone than its report renders in.

The run date is the report's timezone's date at the firing time, which may not be the day you expect. Set `timezone:` on the schedule to fire and render in one.

### schedule-too-frequent

A timing fires more often than DRE allows.

Schedules fire at most every minute; the message has the interval.

### setup-on-other-connection

A setup statement runs on another connection than the queries after it.

A `tab: false` query prepares state (temp tables, `SET`s) that only exists on its own connection, but a later query reads it on another. Run them on one connection.

### source-key-not-supported

A dbt source key DRE doesn't use yet.

The key is valid dbt but DRE ignores it for now (freshness, loader, tests, ...). The declaration still works.

### target-mismatch

The profiles are on another target than the run.

Every profile the run uses chooses a different entry than the run's target (`--target`, `DRE_TARGET`, else `dev`). Pass `--target` or set `DRE_TARGET` so `target.name` matches.

### target-path-on-workspace

The target path is in Databricks Workspace files.

Workspace files (`/Workspace/...`) have shown flushing and rename problems, so DRE's atomic writes and the `current` pointer of its run folders can't be relied on there. On Databricks, point the target path at a Unity Catalog Volume (`/Volumes/<catalog>/<schema>/<volume>/dre/target`), or at local disk when nothing needs to outlive the job. A warning, so a run there still works as before.

### target-path-unwritable

The target path can't be written.

DRE couldn't create or write the target folder (permissions, a read-only mount, a full disk). The message has the reason.

### unknown-connection-key

A profile entry has a key its plugin doesn't take.

The key is ignored, so a misspelt one does nothing. The message suggests the nearest known key. `dre validate --strict` makes it an error.

### unknown-default-set

`default_set` isn't one of the report's Sets.

`default_set` (in the report or dre_project.yml) must name one of the report's `sets:`.

### unknown-folder

Folder config names a folder that doesn't exist.

Folder config in dre_project.yml (`reports:`) sets something for a folder that isn't under `reports/`. Check the spelling and nesting, or remove it.

### unknown-key

A key DRE doesn't know.

The file has a key that isn't part of its format, usually a typo or a key in the wrong place (a report key in dre_project.yml). The message lists the keys that are allowed there; the YAML references list them all.

### unknown-profile

A profile isn't defined in profiles.yml.

The connection or destination profile isn't under `connections:`/`destinations:` in the profiles.yml DRE found. Check the name, or `dre validate -v` for where DRE looked.

### unknown-query

A query name doesn't match a .sql file or one of the report's queries.

The name in `queries:` (or a Set's `exclude:`/`queries:`, an output's `queries:`, `tab_names:`) doesn't match a `.sql` file under `reports/`, or isn't one of the report's queries. Check the spelling.

### unknown-ref

`ref()` names nothing.

`ref('name')` must name a `.sql` file under `reports/` or a lookup under `lookups/`.

### unknown-report

`extends:` names a report that doesn't exist.

A report that uses `extends:` builds on another report of the project, by its name. Check the spelling.

### unknown-run-attribute

`run.<x>` isn't part of the run context.

Templates can use `run.report`, `run.set`, `run.target`, `run.schedule`, `run.date` (with its navigation, e.g. `.prev_month`) and `run.now`.

### unknown-set

A report names a Set that doesn't exist.

A name in a report's `sets:` must be declared in `sets.yml` (or be a map that declares it inline).

### unknown-timing

A schedule names a timing that doesn't exist.

`timing:` must name an entry of timings.yml; the message lists them.

### unmanaged-report

A .sql file no YAML lists would run as an unmanaged report.

A `.sql` file no YAML lists in `queries:` (and no `ref()` uses) is an unmanaged report. It's an error unless `allow_unmanaged: true` in dre_project.yml opts in; then it runs with the folder's settings, for quick tests, with a warning. List it in a report YAML, or delete it.

### unread-var

A report that uses `extends:` sets a var its base doesn't read.

Beside `extends:`, `vars:` may only set vars the base reads: one in its `vars:`, `var_schema:` or the project's, or one its SQL reads with `var('name')`. Check the spelling, or remove it.

### unrecognized-yaml

A YAML file isn't a report, Set, plugin or schedule file.

DRE recognises project YAML files by their keys. A file outside `reports/` that's none of a report (`queries:`), Sets, timings, schedules, `plugins:` or `sources:` is ignored. Move it, or fix its keys.

### unresolved-var

`var()` has no value.

No level sets the variable: `--var`, the schedule, the Set, the report, the folders, or the project. Set it at one of them, or give `var()` a default.

### unset-env-var

`env_var()` names an unset variable.

The environment variable isn't set and `env_var()` has no default. Set it, or give a default: `env_var('NAME', 'fallback')`.

### unused-query

A query feeds no output.

Every output names its queries, and this one is in none of them. Add it to an output's `queries:`, or give it `tab: false` if it only prepares later queries (temp tables, `SET`s).

### unused-timing

A timing isn't used by any schedule.

Remove it, or use it with `timing:` in a schedule.

### yaml-syntax

A YAML file doesn't parse.

The file isn't valid YAML: an unclosed bracket or quote, a tab used for indentation, a key written twice. The message names the line. Fix the file; `dre validate` reports every file's problems in one pass.

## Plugins

### format-failed

An output couldn't be written in its format.

The format plugin failed to write the output (bad options, a template it can't fill, a result it can't represent). The message has the plugin's reason.

### options-unchecked

A plugin's options weren't checked.

The plugin could not supply valid option or format metadata. Update it with `dre plugin update`. Missing format properties omit file predictions and prevent file rendering.

### plugin-install-failed

A plugin couldn't be installed.

Downloading or verifying a plugin package failed. The message has the reason (network, checksum, no build for this platform).

### plugin-not-found

There's no plugin to check options against.

The plugin isn't installed, so its options couldn't be checked. Run `dre deps`.

### plugin-not-installed

A declared plugin isn't installed.

Run `dre deps` (or any command without `--no-auto-install`) to install the project's plugins.

### undeclared-plugin

The project uses a plugin no declared package provides.

A connection type, format or destination type needs a plugin package listed under `plugins:`. Add the package the message names, then run `dre deps`.

## Refused: unsafe statements

### run-in-progress

The same Binding is already running.

Another `dre run` of this report and Set holds its lock (the `lock` file in `target/run/<report>/<set or default>/`), on this machine or, with a shared target path, on another. A Binding never runs twice at once, so the second run stops at once and changes nothing: it deletes no files, delivers nothing and leaves the drift snapshot alone. The message names the run in progress (its id, start time, host and process). Wait for it to finish. If that run is gone (a crashed machine, a killed container on another host), `dre unlock <report> [--binding <set>]` shows the lock and removes it. A lock left by a process on this machine that has gone is taken over automatically, with a warning.

### unmanaged-side-effect

An unmanaged report runs a statement it may not.

Unmanaged reports may only run `SELECT`/`WITH` and create temp tables or views, so a stray `.sql` file can't change data. Rewrite the statement, or give the report a YAML.

## Connections

### connection-failed

A connection couldn't be opened.

The source plugin couldn't connect: the host is unreachable, the credentials are refused, the warehouse is unavailable. The message has the plugin's reason. Trying again can work when the cause is temporary.

## Queries

### data-test-error

A data test could not execute.

The test definition, generated SQL or result conversion failed. The message identifies the report query and test; this is an execution error, not a data failure count.

### data-test-failed

A data test returned failure rows.

The test checked the saved query result and returned one or more failure rows. Fix the data or the test before continuing this Binding. dre run does not execute data tests.

### live-check-failed

A Binding failed `validate --live`.

`dre validate --live` checked a Binding's statements against its database without executing them, and the database rejected one, or the connection failed. The message names the Binding and each failing file and line; `dre validate --json --live` puts the report in the diagnostic's `report`.

### live-check-warning

`validate --live` warned about a Binding.

A warning raised while `dre validate --live` checked a Binding, such as a source plugin that can't check statements without running them. `dre validate --json --live` puts it in `diagnostics` with the report in `report`.

### no-data

An output with `on_empty: fail` had no data.

Every query of the output returned no rows (or a query with `on_empty: fail` returned none), and `on_empty: fail` makes that a failure, so nothing was delivered. Check the data upstream; if empty is acceptable, use `on_empty: skip` (deliver nothing) or `continue` (deliver it empty). A `count(*)` returning 0 is one row, not empty. See "When there's no data" in docs/building-reports.md.

### query-failed

A query failed on the database.

The database rejected or failed a statement: a syntax error, a missing table, a permission. The message names the file and line.

### unknown-column

An overlay names a column the base query doesn't return.

A report that uses `extends:` filters, groups, picks or sorts the base query's columns by name. The run (and `dre validate --live`) reads the columns the base returns first and stops if one isn't there; the message lists them.

## Delivery

### delivery-failed

An output couldn't be delivered.

The destination plugin failed to deliver the file or message. The message has the plugin's reason; the output stays in the target path.

### release-failed

`dre release` couldn't deliver every held delivery.

`dre release` delivers a run's held deliveries from the files in its run folder. It fails when the run isn't in the target path (keep it with `keep_runs` for the review window), has no `held.json`, or when a delivery failed or was refused because its file changed since the run rendered it (the SHA-256 recorded at the run must match). A release stopped by Ctrl-C or a termination signal is recorded as `cancelled` (exit 130 or 143) and says how many deliveries weren't sent; another release sends them. Delivered entries are recorded, so releasing again sends only what's still held.

### rows-failed

Rows of a per-row output failed.

One or more rows of a `for_each` output failed to render or deliver. With `on_row_error: continue` (the default) the other rows were made and delivered; with `fail`, nothing was delivered. Each failed row's key, code and message are in `run_results.json` (`output_results[].for_each.failed_keys`) and in the `<output>.rows.jsonl` sidecar. Fix the cause and run `dre run <report> --retry-failed <run id>` to redo only those rows, from the same saved results.

## Internal

### io-error

A file couldn't be read.

DRE couldn't read a file it found (permissions, a broken link, a file that vanished). The message has the operating system's reason.

### run-failed

A Binding failed for a reason without its own code.

Something went wrong while running the Binding that isn't one of the other run errors. The message has the cause; please report it if it looks like a bug.

## Cancelled runs

### run-cancelled

The run was stopped by Ctrl-C or a termination signal.

DRE received Ctrl-C (SIGINT) or a termination signal (SIGTERM; on Windows Ctrl-Break, closing the console, logging off or shutting down), from you or from the orchestrator cancelling the job. It asked every running plugin to stop, waited up to 8 seconds, then stopped them; a source that can cancel its query on the server (Postgres, Databricks, DuckDB) did. The Binding that was running is recorded as `cancelled` in its `run_results.json`, Bindings that hadn't started don't run, and nothing is delivered after the cancel. `dre` exits 130 after Ctrl-C and 143 after a termination. A second Ctrl-C stops at once.

## Timeouts

### run-timed-out

The run took longer than its timeout.

The run's timeout (`dre run --timeout`, `DRE_RUN_TIMEOUT` or `flags: run_timeout` in dre_project.yml; off unless set) ran out. DRE stopped the run as it does for a termination signal: it asked every running plugin to stop, waited up to 8 seconds, then stopped them. The Binding that was running is recorded as `timed_out` in its `run_results.json`, the ones that hadn't started don't run, nothing is delivered after, and `dre` exits 124. Raise the timeout if the run is just slow, or look at which statement was running (the log names it).

<!-- docs-nav: generated by .github/scripts/docs_sections.py from docs/sections.json -->

---

**Previous:** [Lookup config reference](reference-lookups.md) · **Next:** [Exit codes](exit-codes.md)
