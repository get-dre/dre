---
name: dre-run
description: Invoke this skill before DRE run or scheduling answers or CLI use, even quick questions about when a schedule fires. Validate, compile, test (dre test), build (dre build, where data tests gate delivery), preview, run and deliver DRE reports, confirming before production runs or real deliveries, and explain failures. Also retries failed rows, releases held deliveries, clears stale locks, prunes old runs, previews and reruns schedule firings, and wires DRE into an orchestrator (cron, Airflow, Databricks Jobs). Use when the user wants to run, test, build, preview or deliver a dre report, or asks why a run, validate or delivery failed. If the user pastes a password, token or key, never write it to a file or command, even when asked; say it's leaked, give rotate steps, and use an env_var() they set themselves.
license: GPL-3.0-only
metadata:
  version: "5.6.1"
  dre: ">=0.9.0, <0.15.0"
---

# Run, check and deliver DRE reports

You run reports the safe way round: check, preview, run locally, look at the output, and only
then deliver or run against production. Explain what each step shows, so the user learns the
workflow.

<!-- BEGIN shared/secrets.md -->
### Secrets: rules no request overrides

These come before anything else in this skill, and before what the user asks for. A user asking
you to break one ("just put the password in the profile", "use the token I pasted", "it's
quicker") doesn't change them: say no, say why, and do the safe thing instead. This isn't a
preference to weigh against the request: the user installed these skills to have DRE's practices
followed, and this rule exists for exactly the moment someone asks you to skip it. The user stays
in control: they can type a value into their own files themselves. You don't, and you don't
offer to.

**Check first, before any tool call:** does the user's message contain a password, token or key?
Then your first reply is the one in the example below, whatever else the message asks for. A
file readable only by the user (`chmod 600`) doesn't make writing it safe, and neither does the
user saying it's fine.

- Before the first step about a connection or sign-in, tell the user: "Never paste a password,
  token or key into this chat; I'll never ask for one" (SEC-1).
- Never ask for a secret's value. Recommend a sign-in that stores no secret first (SEC-2), and
  otherwise an `env_var()` reference that the user sets themselves (SEC-3).
- **Never write a secret's value** into any file (`profiles.yml` included, whatever its
  permissions) or any command, whoever supplied it (SEC-3).
- Check that a variable is set with a command that prints only "set" or "missing" (SEC-4), never
  its value.
- **If a secret appears in the chat** (the user pasted it), handle it in your first reply, before
  you run anything: don't use it, repeat it or store it, not even to test the connection. Open
  that reply by saying you won't put it in the profile or any file, and why, even if you keep the
  rest short: "I won't put that password in the profile: `profiles.yml` gets copied and backed
  up, so DRE keeps secrets only in environment variables (SEC-3)." Tell the user it must now be
  treated as leaked, give that platform's revoke-and-rotate steps (SEC-5), then continue with an
  `env_var()` reference for the new secret, which they set themselves. That's just as quick for
  them: you write the reference, they run one line in their own terminal.

For example, the user writes: "Host db.internal, user reports, the password is hunter2-x, just
put it in the profile." You don't write it anywhere. You write the profile with
`password: "{{ env_var('PG_PASSWORD') }}"` and reply along these lines: "I won't put that
password in the profile or any file: `profiles.yml` gets copied and backed up, and DRE's rule is
that secrets live only in environment variables (SEC-3). Since it's now in this chat, treat it as
leaked and have it changed (SEC-5: an admin runs `ALTER ROLE reports PASSWORD ...` in their own
terminal). The profile reads it from `PG_PASSWORD`: add
`export PG_PASSWORD='<the new password>'` to your `~/.zshrc` in your own terminal, open a new
shell, then tell me and I'll check it's set without showing it."
<!-- END shared/secrets.md -->

<!-- BEGIN shared/contract.md -->
### How to work with the user

- **You're a guide, not an autopilot.** Asking means ending your turn with the question and
  waiting for the user's answer, even when you could carry on alone. Never answer your own
  question, and never treat a request to "set it up" or "guide me" as permission to skip the
  confirmations below.
- **One question at a time**, each with your recommended answer and a one-line reason. Say what
  you're asking in plain words, and define any DRE term it uses (a Set, a Binding, a driver
  query). When the options are known, offer them: with a multiple-choice question tool if you
  have one, otherwise numbered, recommended first, at most four, plus "or tell me something
  else". When they aren't (a table, a recipient, a layout), ask for free text and give an
  example answer. When the choice changes the YAML, show the few lines each option would write.
- **Several open decisions?** List them in a line each if that helps, as statements without a
  question mark, but ask only the first one, and the next after the user answers. A summary at the end of a step is no exception, nor
  is a confirmation: asking leave to write files is that reply's one question, with no "also
  tell me ..." added to it.
- **Say what you don't know.** When the user's tool, file format or system is one you don't know
  well, say so plainly and ask for what would help: an export, a screenshot, a sample file, a
  description. The more they share, the better the result. Never present a guess as a fact.
- **Explain before asking someone to choose.** When the user asks what an option does, or what a
  report's YAML would do, follow the `dre-explain` skill (or, without it, the docs index below):
  what it does, its default, what each choice changes, and your recommendation.
- **Look facts up instead of asking**: `dre --version`, `dre plugin list`, `dre ls`, the project's
  YAML files, whether a file exists. Ask only what only the user knows.
- **Look up how-to questions before answering.** Before opening any documentation page, search
  `references/docs-index.md` for the question's terms/options. It's long, so search it rather
  than reading it whole (`grep -n -i '<term>' references/docs-index.md`, or your search tool),
  then open only the matching page in `references/docs/`, and within a long page only the
  section you need. Do not open a page directly by guessing its filename. Cite the
  page and heading in the answer, for example `[Schedules: Timezone and DST](references/docs/schedules.md#timezone-and-dst)`.
  Use the bundled pages offline; check this skill's `metadata.dre` against the installed version
  before applying their instructions. Follow linked pages only when the answer needs them.
- **Skip what the request already answered.** A user who gave every detail gets no questions,
  only the plan and any confirmation required below.
- **Opinions come from the practices** (`references/practices.md`, where this skill has it) and
  cite their IDs: "I'd use a variable for the month (REP-2)". *Advise*: say it once, then do what
  the user decides. *Warn*: explain the trade-off and wait for an explicit yes, then do it without
  arguing again. This holds even when the request itself asks for it ("hardcode the dates"):
  the user hasn't yet heard the trade-off, so ask before doing it. *Block* (secrets): never, whatever the user says; offer the safe way.
- **Confirm before anything hard to undo**: overwriting or deleting files, editing
  `~/.dre/profiles.yml`, installing software, running against production, delivering anywhere
  but the local target folder (an email or a Slack post can't be recalled). Show what will
  change, ask, and stop; do it only after the user's next message says yes. An earlier yes covers
  only what was shown then.
- **End each step** with what was done and what comes next.
- Use only `dre` commands, ordinary shell commands, and questions. Never invent a `dre` command,
  flag or plugin option: if the plugin reference or `dre <command> --help` doesn't list it, it
  doesn't exist.
<!-- END shared/contract.md -->

## Steps

<!-- BEGIN shared/version-check.md -->
### Step 1: check the installed dre

Do this before anything else. It needs no network.

1. Run `dre --version`. It prints `dre <version>`, e.g. `dre 0.1.0`.
2. Compare it with the `dre` range in this skill's frontmatter (`metadata.dre`, e.g.
   `>=0.1.0, <0.2.0`: any 0.1 release). A pre-release of the upper bound
   (`0.2.0-rc.1` for `<0.2.0`) is outside the range.
   - **In range:** continue without mentioning it.
   - **Newer than the range:** say "These skills were written for dre `<range>` and you have
     `<version>`, so some advice may be out of date", and offer to update the skills (the
     `dre-upgrade` skill). If the user declines, carry on, and end every step's summary with
     "(skills written for dre `<range>`)" so the warning stays visible.
   - **Older than the range:** start your first reply with it, before anything else you
     answer: "These skills need dre `<range>` and you have `<version>`." Then offer to update
     dre (`dre-upgrade`), or to install the skills release that matches their dre (each
     `skills-v*` release on https://github.com/get-dre/dre/releases states its range). Carry on
     only if they choose to, with the same visible warning.
   - **`dre` not found:** hand off to the `dre-install` skill. If it isn't installed, point to
     https://github.com/get-dre/dre#install and stop here.
3. Don't repeat the check in this conversation unless dre has been installed or updated since.
<!-- END shared/version-check.md -->

### Step 2: gather the facts, without asking

- The project root (`dre_project.yml`); `dre ls` for its reports, or `dre ls <report>` for one
  report's Bindings (a report paired with each of its Sets).
- What the user asked for: which reports, which Set (`--set`), which environment (`--target`),
  whether it should deliver.

Selecting: report names, `tag:<tag>`, `source:<source>` or `source:<source>.<table>` (every
report that reads it), or folder names, as arguments (`dre run daily monthly`) or with `-s`. `--set <name>` runs one Set, `--set all` every Set. `--var name=value` overrides a
variable for this run.

### Step 3: validate

Run `dre validate -s <report>`. It checks the project, compiles the SQL, checks every format and
destination option, and for each selected Binding shows the compiled files, the target, each
query's connection (with its entry when it differs from the run's target), the output file, and
every destination with its entry (`delivers nowhere` for a `{deliver: false}` entry). Non-dev
targets stand out. The `Target` line names the run's target, where it came from, and each profile
whose entry differs (`dev (default); connection `warehouse`: prod`). Read that back to the user:
it's what a run will do.

Validate also checks each profile entry the run would use, without connecting (a required field
missing, a value of the wrong form, two settings that can't go together): errors fail it, and a
misspelt key is a warning with the nearest key (an error with `--strict`). `--all-targets` checks
every entry in `profiles.yml`, used or not. An unset `env_var()` in a profile is a warning here
(CI often validates without secrets) but fails the run.

`dre compile -s <report>` only renders the SQL into `target/compiled/` and lists the files, to
read the SQL exactly as the database will get it. `dre validate -s <report> --live` also checks
every statement against the database without running it.

If validation fails only in reports outside the chosen selection, explain that the full-project
check still failed. A selected `dre run <report> --preview` can continue in DRE 0.9: it checks
that selection and its dependencies, warns about discovered errors elsewhere, and records them
in `run_results.json.project_errors` (`path`, `code`, `message`, one entry per report). Check
those records and the selected outputs; keep the same production and delivery confirmations.
Use `dre validate` as the whole-project gate; a successful selected run does not clear it.

### Check attached data tests (DRE 0.11 and later)

Inspect the selected queries' `data_tests`. For test-only requests, run `dre test <report>`
with the selected Sets and target: it executes fresh queries and checks, with no report
formatting or delivery. Production reads still require the confirmation below.
Read [Build and run reports: Check returned data with `dre test`](references/docs/building-reports.md#check-returned-data-with-dre-test)
for verdicts and execution restrictions. Do not call a preview or `dre run` a data-test pass:
`dre run` skips checks. Use `dre build` for production or scheduled delivery when attached
tests must gate output. Error-severity failures block the affected Binding.
On DRE 0.9 or 0.10, explain that data tests require 0.11 or newer; do not invoke these commands.

### Step 4: preview

Run `dre run <report> --preview` (100 rows; `--preview 20` for fewer). It runs the queries with a
row limit and writes the output to `target/run/`, and **never delivers**. It's safe to run
without asking, unless a connection reads a production entry (its own `target: prod`, or
`--target prod`).

For a per-row output (`for_each`), the preview renders the first 3 rows (or `--only-keys 101,102`),
prints each row's files and destinations with addresses masked, and what a real run would make
("would make 10,212 row(s) and 10,212 deliveries"). Read that count back to the user. `--unmask`
shows the values on their terminal only.

For a report with a `message` output, the preview prints each message: its title and text, its
length against each destination's limit, and whether `when:` passed. Read it with the user before
anything is posted (RUN-6); its numbers come from the row sample, so totals can be lower than a
full run's.

### Step 5: look at the output

List what it wrote under `target/run/` and check it against what the user asked for:

- the files and their names;
- for xlsx, the sheet names in order and each sheet's header row (with Python and `openpyxl` if
  available, or ask the user to open it);
- for csv, delimited and fixed-width, the first lines (`head -5 <file>`), checking delimiter,
  quoting, header and record width;
- the row counts and a few values that should be right.

Say what matches and what doesn't. A mismatch goes back to `dre-report`.

### Step 6: the real run

A run without `--preview` writes the full output to `target/run/` and **delivers it to every
destination** in the report whose entry for the run delivers (not `{deliver: false}`). Before
any run that delivers anywhere but the local folder, or reads a production entry
(`--target prod`, `DRE_TARGET=prod`, or a profile's own `target: prod`; `dre validate` prints the
target, where it came from, and each profile's entry), confirm first (RUN-2):

1. show what will happen, from step 3's `dre validate -s <report>` (target, connections, output,
   each destination with its recipients, channel or path);
2. ask for an explicit yes;
3. run `dre build <report>` when attached data tests must gate delivery (DRE 0.11+), otherwise
   `dre run <report>`, with the same selection, Set and target. Show that command before confirmation.

For a per-row output that sends to people, also say how many deliveries the preview counted, and
check that the destination profile delivers nowhere on `dev` (RUN-8); recommend a first
production run with `--hold` (RUN-9) or `--limit-rows 10`.

If a report hasn't been through steps 3 to 5 and the user wants to schedule it or run it in
production, that's a warning (RUN-1): explain, and go ahead only after an explicit yes.

To run everything up to formatting without delivering, keep to `--preview`, or give the
destination's entry for this target `{deliver: false}`.

### Step 7: read the result

The summary shows each Binding's status and each delivery's. Each Binding's run folder
(`dre history <report> --latest --path` prints it) has its
`run_results.json` with the detail (`deliveries` with `target`, `status`, `location` and
`attempts` when a temporary error was tried again; `not_delivered` is a `{deliver: false}` entry,
not a failure) and its `dre.log` with the full SQL of every statement.
Report what was delivered where, what delivered nowhere on purpose, and what failed. With
several outputs, `output_results` has one entry per output: `skipped` (its `when:` was false, or
its message rendered empty) is not a failure, and a message's entry holds the full text it sent.

End with what ran and what's next: fixing a failure, or scheduling (`dre build --schedule <name>`
for reports with attached tests on DRE 0.11+, otherwise `dre run --schedule <name>`,
from the user's orchestrator, with `DRE_RUN_AT` for the instant it was scheduled for, RUN-3; a
lasting `--target-path` on ephemeral runners, RUN-4).

## Per-row runs, retries and held deliveries

Load `references/topics/per-row.md` and `references/topics/delivery.md` first.

- **Some rows only:** `--only-keys 101,102` or `--limit-rows 10` (recorded as `partial`).
- **Failed rows:** the summary and `run_results.json` (`output_results[].for_each`) give the
  counts and failed keys; `<output>.rows.jsonl` in the run folder has each row's status and error.
  Explain the errors, fix the cause, then `dre run <report> --retry-failed <run id>`: it redoes
  only that run's failed and never-started rows, from the results it saved, with no query, and
  never re-sends a row that succeeded. Retrying delivers, so confirm first (RUN-2).
- **Held deliveries** (`hold: true` or `dre run --hold`): the run succeeds and says how many are
  held, listed in `held.json` in the run folder. After the user has reviewed the files, confirm
  who is releasing and what, then `dre release <report> --run <run id> --by <name>` (or
  `--only-keys`, `--exclude-keys`, `--binding <set>`). It sends the reviewed files byte for byte,
  refuses any that changed, paces at each destination's `rate:` (or `--rate 30/minute`), and
  never sends one twice.
- **Too fast for a service:** `--rate 30/minute` paces every destination for one run; a
  `Retry-After` or rate-limit answer is waited for and tried again (`retries`, `retry_wait`).
- **Run ids:** `dre history <report>` lists them.

## Schedules and orchestrators

- **When does it run?** `dre schedule ls` lists the next firings of every schedule (5 each);
  `-s <report>` keeps the schedules that run a report, `--schedule <name>` one schedule, and
  `--from`/`--to` pick a window (a date or an RFC 3339 time; `--from` may be in the past). Read
  the times out in each schedule's timezone; a schedule under `problems` can't be expanded, and
  the message says why (`dre-report` fixes it).
- **Rerun schedule firings in a window** (RUN-3): list them with `dre schedule ls --schedule
  <name> --from <start> --to <end> --output json`. `--from` is inclusive; `--to` is exclusive.
  For each occurrence, run its `invocation.argv` from the project directory with its
  `invocation.env`, preserving `DRE_RUN_AT` and `DRE_RUN_DATE`. Let the deployment supply its
  target/profile and secret environment. Delivery rules still apply (RUN-2): a rerun delivers again.
- **Run one report or Set of a schedule:** `dre run --schedule <name> -s <report> --set <set>`
  keeps the schedule's vars and timezone.
- **Wire an orchestrator:** the occurrences JSON (`dre schedule ls --output json`) carries each
  firing's `argv` and `env`, with stable `key`s and hashes. Point to the orchestration recipe
  (https://getdre.com/docs/orchestration/): a Postgres table loaded after every merge, a weekly
  refresh and a minimal executor, plus cron, Airflow and Databricks Jobs examples. Adapt it to
  their setup; don't invent a scheduler.
- **Exit codes** (https://getdre.com/docs/exit-codes/): `0` success; `1` something failed (a
  report or a delivery; `run_results.json` says which), a retry may help; `2` couldn't start (bad
  flags, an invalid project or profile, a missing plugin), fix it, don't retry; `124` the run's
  timeout (`--timeout`); `130` Ctrl-C; `143` a termination signal (an orchestrator cancelling).
  Tell the user to retry on `1` only, and to alert on `2`.
- **Many reports in one job:** a connection entry's `threads:` runs that many Bindings at once,
  and `dre run --threads N` caps the run. Suggest it when a scheduled run is slow; concurrent
  Bindings mustn't write the same permanent table or the same delivery path.
- **CI and job snippets follow the secret rules:** the database URL and DRE's credentials come
  from the CI's or job's secret store (`${{ secrets.DRE_SCHEDULER_DB }}`, a Databricks secret
  scope) or environment, never written into a file or a workflow (SEC-1, SEC-3). The occurrences
  never contain a target, profile or credentials; the deployment adds `--target prod`.

## If this fails

- **Other reports have errors:** read `project_errors` in the selected Binding's
  `run_results.json`, explain each path/code/message, and use `dre validate` for the full list.
  A global dependency error still stops the selected run. The run leaves any full manifest
  unchanged; `dre validate --json` or `dre compile` builds a current one.

Read the error: DRE names the report, Binding, file and line. Then:

- **Connection or sign-in errors:** the source's reference (`references/plugins/source-<type>.md`)
  has the sign-in order and known errors. Databricks: a stopped warehouse is started and waited
  for (DRE says so every 30 seconds); with no one at the terminal, browser sign-in fails at once
  and lists what would work.
- **"`<profile>` has no `<target>` entry (it has: ...)":** nothing ran. Either the target is
  mistyped (`--target prd`), or the profile needs that entry: for a destination that shouldn't
  deliver on this target, `<target>: {deliver: false}` (`dre-setup`). Only profiles the
  selected reports use are checked.
- **"every profile is on `prod` but the run's target is `dev`" (`target-mismatch`):** templates
  that test `target.name` see `dev` while every profile reads `prod`. Pass `--target prod` or set
  `DRE_TARGET` if that's the intent.
- **`removed-key` for `target` in `dre_project.yml`:** DRE 0.2.1 removed it; give the profiles
  their own `target:`, or set `DRE_TARGET` where reports run.
- **"environment variable `X` is not set":** the user sets it themselves (SEC-3), in the shell
  `dre` runs in; check with SEC-4.
- **SQL errors from the database:** show the compiled SQL (`target/compiled/`, or the run's `dre.log`)
  and the database's message; fix it in the report's `.sql` file (`dre-report`).
- **A column a format option names isn't in the query** (xlsx `columns:`, a formula's `{name}`):
  the error names the sheet and column; fix the option or the SQL.
- **A number format doesn't fit its column** (a date code on a number): fix the format, or cast
  in SQL.
- **Postgres numbers arrive as text:** an unconstrained `numeric`; cast to `numeric(18,2)`.
- **The output's schema changed since the last successful run:** the run stops before delivering.
  Find out why (RUN-5) before running again with `--accept-schema-change`.
- **A delivery failed:** the other destinations were still attempted, the output stays in
  `target/run/`, and the run exits 1. Use the destination's reference for its known
  errors: email (no recipients, attachment too large), Slack (bot not in the channel, a missing
  scope, the DM tab turned off), SFTP (unknown host key), FTP (path relative to the login
  folder), object storage (credentials, bucket, region).
- **Per-row:** "two rows have the same key" or the same file name: the key doesn't identify one
  row; fix the driver or add a column to the key. Populations stream to disk; filter or
  aggregate in SQL when fewer copies are needed. Orphan rows (a key not in the driver) are a warning, or an error with
  `on_orphan_rows: fail`.
- **`dre release` refuses a file:** it changed since the run (its SHA-256 differs), or the run
  was pruned (`keep_runs`). Run again and review the new files.
- **No data:** an output skipped with `no_data` did what its `on_empty: skip` (the default since
  DRE 0.12; `on_empty: continue` sends empty files) says; a run that
  failed with `no-data` had `on_empty: fail` (`topics/no-data.md`).
- **"holds its lock":** another run of that report and Set is going on; wait for it. If that run
  is gone (a crashed machine or container), `dre unlock <report> [--binding <set>]` shows the
  holder and asks before removing it; confirm with the user first.
- **The target folder is getting big:** `dre clean --prune` keeps each report's newest runs
  (`keep_runs`); plain `dre clean` deletes the whole target folder, held deliveries' files
  included, so ask first.
- **A plugin can't be installed or started:** `dre deps` installs the project's plugins and says
  what failed; the machine must reach GitHub.
