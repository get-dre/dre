//! Loading a DRE project directory into a resolved, validated project.
//!
//! Every YAML file in the project is parsed and classified by its shape, not its name. Report
//! config merges by report name from anywhere, then resolves with one precedence rule:
//! Binding > report YAML > folder config (deepest wins) > project defaults > built-in defaults.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde::Serialize;
use serde_json::Value;
use serde_json::{Map as JsonMap, Value as Json};

/// A map as read from YAML (or merged from several files).
type Mapping = JsonMap<String, Json>;

use crate::codes::Code;
use crate::dates::{WeekNumbering, WeekStart};
use crate::diag::Diagnostics;
use crate::formats::{Files, Format};
use crate::lookups::{self, DEFAULT_INLINE_MAX_ROWS, LOOKUPS_DIR, Lookup};
use crate::packages::{self, DispatchOrder, Package};

/// Names DRE puts in every Jinja context; a package can't take one.
const RESERVED_NAMES: &[&str] = &[
    "run",
    "var",
    "env_var",
    "run_query",
    "columns",
    "ref",
    "lookup",
    "dispatch",
    "target",
    "profile",
    "date",
    "datetime",
    "date_range",
    "month_of",
    "quarter_of",
    "year_of",
    "week_of",
    "period",
    "raise_error",
    "source",
    "connection",
    "destination",
];
use crate::config;
use crate::config::de::{self, Loose};
use crate::config::project::ProjectFile;
use crate::config::report::{Output as OutputConfig, QueryItem, ReportFile, SetEntry, SetItem};
use crate::profiles::{LOCAL_TYPE, Profiles, Role};
use crate::yaml::YamlFile;
use crate::{constraints, options, preflight, schedule, selector, sqlsplit};

use outputs::builtin_output;
pub use outputs::{
    find_template, layer_outputs, merge_output, output_label, resolve_template, template_sheets,
};
use plugins::Usage;
use reports::BindingBase;
use schedules::is_timing_registry;
use sets::is_set_registry;

mod discover;
mod extends;
mod outputs;
mod plugins;
mod project_file;
mod reports;
mod schedules;
mod scope;
mod sets;
mod sources;
mod templates;

pub const PROJECT_FILE: &str = "dre_project.yml";
pub const REPORTS_DIR: &str = "reports";
pub const MACROS_DIR: &str = "macros";
pub use crate::plugins::DEPS_DIR;
pub use dre_template::LOGS_DIR;
pub use dre_template::TARGET_DIR;
pub const DEFAULT_RUN_QUERY_MAX_ROWS: u64 = 10_000;

pub const REPORT_KEYS: &[&str] = &[
    "name",
    "description",
    "meta",
    "tags",
    "queries",
    "output",
    "profile",
    "sets",
    "default_set",
    "schedule",
    "vars",
    "var_schema",
    "timezone",
    "locale",
    "extends",
    "set",
    "schedules",
];
/// The report keys a report that uses `extends:` may set beside it.
pub const EXTENDS_KEYS: &[&str] = &[
    "name",
    "description",
    "meta",
    "tags",
    "extends",
    "set",
    "vars",
    "queries",
    "output",
    "schedules",
];
/// Declares the project's plugin packages, only in root dependencies.yml.
const PLUGINS_KEY: &str = "plugins";
pub const PLUGIN_KEYS: &[&str] = &[PLUGINS_KEY];
/// Where plugins were declared before packages; now an error pointing at `plugins:`. (`sources:`
/// is the dbt-style table declarations now; a list of plugin names there gets the same hint.)
const OLD_PLUGIN_KEYS: &[&str] = &["destinations", "formats"];
/// dbt-style source declarations, in any project YAML file.
pub const SOURCES_KEY: &str = "sources";
pub const PROJECT_KEYS: &[&str] = &[
    "name",
    "meta",
    "default_profile",
    "default_output",
    "format_options",
    "default_set",
    "vars",
    "run_query_max_rows",
    "lookup_inline_max_rows",
    "flags",
    "dispatch",
    "mask_secrets",
    "mask_row_values",
    "allow_unmanaged",
    "timezone",
    "locale",
    "week_start",
    "week_numbering",
    "reports",
    SOURCES_KEY,
    crate::target::KEY,
];
/// Keys of a schedules.yml entry besides its timing (`schedule::SCHEDULE_KEYS`).
pub const SCHEDULE_ENTRY_KEYS: &[&str] = &[
    "name", "select", "report", "set", "vars", "timezone", "enabled", "timing",
];
/// The timings file's name. Other YAML files of timings are recognised by their shape.
pub const TIMINGS_FILE: &str = "timings.yml";
pub const FOLDER_CONFIG_KEYS: &[&str] = &[
    "+meta",
    "+tags",
    "+output",
    "+profile",
    "+schedule",
    "+vars",
    "+timezone",
    "+locale",
];
pub const SET_ENTRY_KEYS: &[&str] = &[
    "name",
    "profile",
    "vars",
    "exclude",
    "queries",
    "tab_names",
    "output",
    "schedule",
    "locale",
];
pub const QUERY_ENTRY_KEYS: &[&str] = &[
    "query",
    "profile",
    "tab",
    "tab_name",
    "anchor",
    "header",
    "columns",
    "autofit",
    "style",
    "on_empty",
    "secret_columns",
    "data_tests",
    "where",
    "group_by",
    "measures",
    "sort",
    "limit",
];
/// The keys of a destination entry core reads; every other key is the plugin's.
pub const DESTINATION_KEYS: &[&str] = &["profile", "path", "attach", "hold", "rate", "burst", "zip"];
pub const OUTPUT_SHARED_KEYS: &[&str] = &[
    "name",
    "format",
    "queries",
    "when",
    "destination",
    "template",
    "extension",
    "on_empty",
    "for_each",
    "file_name",
];
/// Keys of one `output.template.bindings` entry.
pub const TEMPLATE_BINDING_KEYS: &[&str] = &[
    "sheet",
    "query",
    "result_index",
    "anchor",
    "header",
    "columns",
    "cell",
    "value",
    "column",
];
/// Keys of a `plugins:` entry written as a map.
pub const PLUGIN_ENTRY_KEYS: &[&str] = &["name", "version", "github", "local", "registry"];

// ---------------------------------------------------------------------------------------------
// The resolved project: the stable contract every later consumer uses.
// ---------------------------------------------------------------------------------------------

/// A loaded project. Its data is private: commands ask it questions ([`Project::select`],
/// [`Project::bindings`], [`Project::schedule`], [`Project::parse_errors`], ...), so the loader
/// can change how it builds them without touching every command.
#[derive(Debug, Clone)]
pub struct Project {
    name: String,
    meta: JsonMap<String, Json>,
    root: PathBuf,
    /// The folder DRE writes its generated files to (compiled SQL, run outputs, schema
    /// snapshots, `run_results.json`, the manifest): `target/` in the root by default.
    target_dir: PathBuf,
    /// Where the target path was set, for messages.
    target_source: crate::target::Source,
    /// The run's target (environment): `--target`, `DRE_TARGET`, else `dev`; `target.name` in
    /// templates. Each profile's entry is [`crate::profiles::Profiles::target_of`].
    target_name: String,
    /// Where `target_name` came from.
    target_from: crate::profiles::TargetSource,
    default_profile: Option<String>,
    /// Its line in dre_project.yml, for messages.
    default_profile_line: Option<usize>,
    default_set: Option<String>,
    vars: JsonMap<String, Json>,
    /// How many runs of each Binding to keep in `target/run/` (the current one always stays).
    keep_runs: usize,
    /// `flags: run_timeout`: how long a run may take (off when unset).
    run_timeout: Option<std::time::Duration>,
    /// `format_options:`: per format, defaults under every output of that format.
    format_options: BTreeMap<String, JsonMap<String, Json>>,
    /// Sorted by name.
    reports: Vec<Report>,
    sets: BTreeMap<String, SetDef>,
    /// The declared plugin packages.
    plugins: Vec<PluginRequirement>,
    /// Every plugin the project uses, checked against the declared packages once they're
    /// installed ([`crate::plugins::check_uses`]).
    plugin_uses: Vec<PluginUse>,
    /// Some package's declarations conflict, so it's missing from `plugins`.
    plugins_incomplete: bool,
    schedules: Vec<ScheduleEntry>,
    /// Named timings from timings.yml, which schedules use with `timing:`.
    timings: BTreeMap<String, Timing>,
    /// What every renderer reads: macros, `ref()` targets, packages, `dispatch:`, limits.
    templates: crate::render::ProjectTemplates,
    /// Mask `DRE_SECRET_*` values in logs and records (default true).
    mask_secrets: bool,
    /// Mask per-row destination values from `each.*` in logs and records (default true).
    mask_row_values: bool,
    /// The project's default `timezone:` (IANA name); runs default to UTC without one.
    timezone: Option<String>,
    /// The project's `locale:` for the number filters; `en` without one.
    locale: Option<String>,
    /// `week_start:` and `week_numbering:`, for the calendar functions.
    week_start: WeekStart,
    week_numbering: WeekNumbering,
    /// Every folder under `reports/`, as path segments.
    folders: Vec<Vec<String>>,
    /// The project's own files, relative to the root with forward slashes, sorted: every YAML
    /// file (not a root `profiles.yml`) and everything under `reports/`, `macros/` and
    /// `lookups/`.
    files: Vec<PathBuf>,
    /// Templates the load's parse pass couldn't render, by report: they make the report invalid
    /// in the manifest. Its own run, compile or validate reports them.
    parse_errors: BTreeMap<String, Vec<crate::Diagnostic>>,
    project_errors: Vec<crate::run_results::ProjectError>,
    loaded_selection: Option<BTreeSet<String>>,
    /// What the load's parse pass rendered with: the target, `--var`, the run date and timezone.
    inputs: crate::parse::Inputs,
    /// Declared sources (dbt's `sources:`), by name.
    sources: BTreeMap<String, SourceDef>,
    profiles: Profiles,
    /// Every setting and where its value came from.
    settings: crate::settings::Settings,
}

/// The project as a whole: its name, folders and settings.
impl Project {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `meta:` in dre_project.yml.
    pub fn meta(&self) -> &JsonMap<String, Json> {
        &self.meta
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The folder DRE writes its generated files to: `target/` in the root by default.
    pub fn target_dir(&self) -> &Path {
        &self.target_dir
    }

    /// Where the target path was set, for messages.
    pub fn target_source(&self) -> crate::target::Source {
        self.target_source
    }

    /// The run's target and where it came from.
    pub fn run_target(&self) -> crate::profiles::RunTarget {
        crate::profiles::RunTarget {
            name: self.target_name.clone(),
            from: self.target_from,
        }
    }

    /// The run's target name: `target.name` in templates.
    pub fn target_name(&self) -> &str {
        &self.target_name
    }

    pub fn default_profile(&self) -> Option<&str> {
        self.default_profile.as_deref()
    }

    pub fn default_set(&self) -> Option<&str> {
        self.default_set.as_deref()
    }

    /// The project's `vars:`.
    pub fn vars(&self) -> &JsonMap<String, Json> {
        &self.vars
    }

    /// The project's `timezone:`.
    pub fn timezone(&self) -> Option<&str> {
        self.timezone.as_deref()
    }

    /// The project's calendar (`week_start:`, `week_numbering:`) in `timezone`, else UTC.
    pub fn calendar(&self, timezone: Option<&str>) -> crate::dates::Calendar {
        crate::dates::Calendar {
            tz: timezone
                .and_then(|t| crate::dates::parse_tz(t).ok())
                .unwrap_or(chrono_tz::Tz::UTC),
            week_start: self.week_start,
            numbering: self.week_numbering,
        }
    }

    /// How many runs of each Binding to keep in the target folder.
    pub fn keep_runs(&self) -> usize {
        self.keep_runs
    }

    /// `flags: run_timeout`.
    pub fn run_timeout(&self) -> Option<std::time::Duration> {
        self.run_timeout
    }

    pub fn mask_secrets(&self) -> bool {
        self.mask_secrets
    }

    pub fn mask_row_values(&self) -> bool {
        self.mask_row_values
    }

    /// `format_options:`, by format.
    pub fn format_options(&self) -> &BTreeMap<String, JsonMap<String, Json>> {
        &self.format_options
    }

    /// Every setting and where its value came from.
    pub fn settings(&self) -> &crate::settings::Settings {
        &self.settings
    }

    /// What the load's parse pass rendered with.
    pub fn inputs(&self) -> &crate::parse::Inputs {
        &self.inputs
    }

    /// The project's own files, relative to the root, sorted.
    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    /// Every folder under `reports/`, as path segments.
    pub fn folders(&self) -> &[Vec<String>] {
        &self.folders
    }

    pub fn profiles(&self) -> &Profiles {
        &self.profiles
    }

    /// What every renderer of this project reads.
    pub fn templates(&self) -> &crate::render::ProjectTemplates {
        &self.templates
    }

    /// The project's macro packages.
    pub fn packages(&self) -> &[Package] {
        &self.templates.packages
    }
}

/// Reports, Sets and Bindings.
impl Project {
    /// Every report, sorted by name.
    pub fn reports(&self) -> &[Report] {
        &self.reports
    }

    pub fn report(&self, name: &str) -> Option<&Report> {
        self.reports.iter().find(|r| r.name == name)
    }

    /// The reports a selection picks (`daily tag:regulatory`, `finance.monthly`,
    /// `source:erp`), in project order, each once.
    pub fn select(&self, selection: &str) -> Result<Vec<&Report>, selector::SelectorError> {
        selector::resolve(self, selection)
    }

    /// Every declared Binding of the reports a selection picks, in project order.
    pub fn bindings(&self, selection: &str) -> Result<Vec<(&Report, &Binding)>, selector::SelectorError> {
        Ok(self
            .select(selection)?
            .into_iter()
            .flat_map(|r| r.bindings.iter().map(move |b| (r, b)))
            .collect())
    }

    /// The `sets.yml` entry named `name`.
    pub fn set(&self, name: &str) -> Option<&SetDef> {
        self.sets.get(name)
    }

    /// Declared sources (dbt's `sources:`), by name.
    pub fn sources(&self) -> &BTreeMap<String, SourceDef> {
        &self.sources
    }

    pub fn source(&self, name: &str) -> Option<&SourceDef> {
        self.sources.get(name)
    }
}

/// Schedules.
impl Project {
    /// Every `schedules.yml` entry, in declared order.
    pub fn schedules(&self) -> &[ScheduleEntry] {
        &self.schedules
    }

    pub fn schedule(&self, name: &str) -> Option<&ScheduleEntry> {
        self.schedules.iter().find(|e| e.name == name)
    }

    /// Every Binding the schedule `name` runs, in project order.
    pub fn scheduled_bindings(&self, name: &str) -> Vec<(&Report, &Binding)> {
        self.reports
            .iter()
            .flat_map(|r| {
                r.bindings
                    .iter()
                    .filter(|b| b.schedules.iter().any(|s| s == name))
                    .map(move |b| (r, b))
            })
            .collect()
    }
}

/// Plugins and diagnostics.
impl Project {
    /// The declared plugin packages.
    pub fn plugins(&self) -> &[PluginRequirement] {
        &self.plugins
    }

    /// Every plugin the project uses, with where.
    pub fn plugin_uses(&self) -> &[PluginUse] {
        &self.plugin_uses
    }

    /// Whether some package's declarations conflict, so it's missing from [`Project::plugins`].
    pub fn plugins_incomplete(&self) -> bool {
        self.plugins_incomplete
    }

    /// The templates the load's parse pass couldn't render for `report`.
    pub fn parse_errors(&self, report: &str) -> &[crate::Diagnostic] {
        self.parse_errors.get(report).map_or(&[], Vec::as_slice)
    }

    /// Errors discovered in reports outside this load's selection, one per report.
    pub fn project_errors(&self) -> &[crate::run_results::ProjectError] {
        &self.project_errors
    }

    /// Every report's parse errors, by report name.
    pub fn all_parse_errors(&self) -> impl Iterator<Item = &crate::Diagnostic> {
        self.parse_errors.values().flatten()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "JsonMap::is_empty")]
    pub meta: JsonMap<String, Json>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub meta_layers: Vec<MetaLayer>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub var_schema: crate::variables::Definitions,
    pub managed: bool,
    /// The defining YAML (managed) or `.sql` (unmanaged), relative to the root.
    pub file: PathBuf,
    /// Folder under `reports/` holding `file`, as path segments.
    pub folder: Vec<String>,
    pub tags: Vec<String>,
    pub queries: Vec<QueryEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_set: Option<String>,
    /// The report's `timezone:`, else its folder config's `+timezone`, else the project's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    /// Whether the report declares `sets:` (a Binding per Set) or runs as a single Binding.
    pub has_sets: bool,
    /// The reports it builds on (`extends:`), in order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extends: Vec<String>,
    /// It uses `extends:` and only overlay keys, so it adds no logic of its own.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub built_from_verified: bool,
    pub bindings: Vec<Binding>,
    /// Report-level resolution with no Set applied: the starting point for an ad hoc `--set`.
    #[serde(skip)]
    pub base: Binding,
}

impl Report {
    pub fn binding(&self, set: &str) -> Option<&Binding> {
        self.bindings.iter().find(|b| b.set.as_deref() == Some(set))
    }
}

/// An unmerged metadata layer. Consumers own its semantics and can explain its origin.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct MetaLayer {
    pub file: String,
    pub key: String,
    pub meta: JsonMap<String, Json>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QueryEntry {
    pub query: String,
    /// The `.sql` file, relative to the root.
    pub path: PathBuf,
    /// The query's own connection (`profile:` on its entry), as written: it may hold Jinja.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Whether this query's result becomes a tab (a sheet, or a file for single-table formats).
    /// One .sql file makes at most one tab: its last statement's result. `tab: false` runs the
    /// file only for its effects (temp views, `SET`s) and discards any result.
    #[serde(skip_serializing_if = "is_true")]
    pub tab: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header: Option<bool>,
    /// xlsx: per result column, how to show it (`{format: "#,##0.00"}`).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub columns: BTreeMap<String, ColumnOptions>,
    /// xlsx: size this tab's columns from their content, over the output's `autofit`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub autofit: Option<bool>,
    /// xlsx: how this tab looks, over the output's `style`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<dre_protocol::style::SheetStyle>,
    /// `on_empty:`: what to do when this query returns no rows; `None`: the output decides.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_empty: Option<crate::no_data::OnEmpty>,
    /// `secret_columns:`: columns whose values are masked wherever DRE reports.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub secret_columns: Vec<String>,
    /// Resolved data checks, in declaration order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub data_tests: Vec<crate::data_tests::DataTest>,
    /// A query an `extends:` report takes from its base: what it changes about the base's SQL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overlay: Option<crate::overlay::Overlay>,
}

fn is_true(b: &bool) -> bool {
    *b
}

/// The message for a `tab_name` list: one .sql file makes one tab.
fn one_tab_per_file(name: &str) -> String {
    format!(
        "`tab_name` of `{name}` is a list, but one .sql file makes one tab; put each tab's query in its own .sql file and list each in `queries:`"
    )
}

/// A Report paired with a Set (or the report's single default Binding): everything a run needs.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Binding {
    /// The Set name; `None` for a report without `sets:`.
    pub set: Option<String>,
    /// The inherited connection (Set, report, folder `+profile`, `default_profile`), as
    /// written: it may hold Jinja. A query's own `profile:` or a source's overrides it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Fully merged vars: project < folders < report < Set registry < inline Binding.
    pub vars: JsonMap<String, Json>,
    pub queries: Vec<QueryEntry>,
    /// The `locale:` for the number filters: Set, report, folder `+locale`, project; `None`: `en`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// The Binding's outputs, in declared order (`output:` as a list, or one map). Each formats
    /// its own subset of `queries` from the same run.
    pub outputs: Vec<Output>,
    /// Names of every `schedules.yml` entry that runs this Binding.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub schedules: Vec<String>,
    /// The parse pass for the load's inputs: each query's connection and sources. `None` until
    /// the project is loaded, and for an ad hoc Binding.
    #[serde(skip)]
    pub parsed: Option<std::sync::Arc<crate::parse::ParsedBinding>>,
    /// Where the inherited `profile` is written, for messages about its value.
    #[serde(skip)]
    pub profile_at: Option<ProfileAt>,
}

/// Where a `profile:` value is written: its file, line and key, as messages name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileAt {
    pub file: PathBuf,
    pub line: Option<usize>,
    /// E.g. "`default_profile`", "`+profile` of folder `finance`".
    pub key: String,
}

impl Binding {
    /// Directory name for this Binding under `target/`.
    pub fn dir_name(&self) -> &str {
        self.set.as_deref().unwrap_or("default")
    }

    /// Every output's destinations, in order.
    pub fn destinations(&self) -> impl Iterator<Item = &Destination> {
        self.outputs.iter().flat_map(|o| o.destinations.iter())
    }

    /// Every output's destinations, each with its key: how the parse pass's rendered profiles
    /// (`ParsedBinding::destination`) are found again.
    pub fn keyed_destinations(&self) -> impl Iterator<Item = (DestinationKey, &Destination)> {
        self.outputs.iter().enumerate().flat_map(|(output, o)| {
            o.destinations
                .iter()
                .enumerate()
                .map(move |(entry, d)| (DestinationKey { output, entry }, d))
        })
    }

    /// The output named `name`.
    pub fn output(&self, name: &str) -> Option<&Output> {
        self.outputs.iter().find(|o| o.name.as_deref() == Some(name))
    }
}

/// Whether a template reads `each.*`.
pub fn mentions_each(src: &str) -> bool {
    preflight::Scan::new(src).paths("each").next().is_some()
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Output {
    /// `name:`, so other outputs can refer to it; the default file name when set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub format: String,
    /// File and template contract supplied by the selected format plugin.
    #[serde(skip)]
    pub format_properties: Option<dre_protocol::msg::FormatProperties>,
    /// `queries:`: which of the Binding's queries this output formats; `None`: all of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queries: Option<Vec<String>>,
    /// `when:`: a Jinja expression; the output is skipped when it's false.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// Format options: every key except the shared ones ([`OUTPUT_SHARED_KEYS`]).
    pub options: JsonMap<String, Json>,
    /// Where the output is delivered, in order. Empty: it stays in `target/`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub destinations: Vec<Destination>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<Template>,
    /// `extension:` replaces the format's file extension in the default file name
    /// (`<report>.<extension>`); `Some("")` means no extension. `None`: the format's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extension: Option<String>,
    /// `on_empty:`: what to do when every query returns no rows; `None`: `continue`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_empty: Option<crate::no_data::OnEmpty>,
    /// `for_each:`: one copy of the output per row of a driver query.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub for_each: Option<ForEach>,
    /// `file_name:` (Jinja, may use `each.*`): a per-row output's file name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
}

/// `for_each:` on an output.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ForEach {
    /// The driver query.
    pub query: String,
    /// The key column(s).
    pub key: Vec<String>,
    /// Rows at once; `None`: the default (4) or `--row-concurrency`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub concurrency: Option<usize>,
    pub on_row_error: RowErrors,
    pub on_orphan_rows: OrphanRows,
    pub keep_results: bool,
    /// `None`: the project's `mask_row_values`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mask_row_values: Option<bool>,
}

/// The default `for_each.concurrency`.
pub const DEFAULT_ROW_CONCURRENCY: usize = 4;

/// `for_each.on_row_error`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RowErrors {
    /// Record a failed row and carry on; the run ends failed.
    #[default]
    Continue,
    /// Render every row first; deliver only if all rendered.
    Fail,
}

/// `for_each.on_orphan_rows`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum OrphanRows {
    #[default]
    Warn,
    Fail,
}

impl Output {
    /// Whether this output makes a section (a tab, a file, `results.<query>`) of `query`: it
    /// formats it, and it isn't the output's `for_each` driver.
    pub fn sections(&self, query: &str) -> bool {
        self.feeds(query) && self.for_each.as_ref().is_none_or(|f| f.query != query)
    }

    /// Whether this output formats `query`'s result.
    pub fn feeds(&self, query: &str) -> bool {
        self.queries.as_ref().is_none_or(|q| q.iter().any(|n| n == query))
    }

    /// Its files' names, from the format catalog.
    pub fn files(&self) -> Files<'_> {
        Files::of(self)
    }

    pub fn is_message(&self) -> bool {
        Format::new(&self.format).is_message()
    }

    /// How messages name it: "output `x`", or "output 2" when unnamed.
    pub fn label(&self, index: usize) -> String {
        output_label(self.name.as_deref(), index)
    }
}

/// A destination entry's place in its Binding: its output's index, and its own among that
/// output's destinations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DestinationKey {
    pub output: usize,
    pub entry: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Destination {
    pub profile: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Plugin options: every key other than `profile`, `path` and `attach`, passed to the plugin
    /// after rendering.
    #[serde(skip_serializing_if = "JsonMap::is_empty")]
    pub options: JsonMap<String, Json>,
    /// `attach:` on a message output's entry: other outputs whose files go with the message.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attach: Vec<String>,
    /// `hold: true`: delivered later, by `dre release`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hold: bool,
    /// `rate:` (and `burst:`): core paces deliveries to this destination.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate: Option<crate::rate::Rate>,
    /// `zip:`: deliver one zip of the output's (and attached outputs') files.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub zip: Option<crate::zip_pack::ZipSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Template {
    pub file: String,
    pub bindings: Vec<TemplateBinding>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TemplateBinding {
    pub sheet: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub columns: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cell: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SetDef {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    pub vars: JsonMap<String, Json>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// Where it's declared, for messages.
    #[serde(skip)]
    pub file: PathBuf,
    #[serde(skip)]
    pub line: Option<usize>,
}

/// A dbt-style source: tables in one schema of one system.
#[derive(Debug, Clone, Serialize)]
pub struct SourceDef {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// As written; `database`, `schema`, `profile` and table `identifier`s may hold Jinja.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// DRE's addition: the connection the source lives on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    pub quoting: QuotingDef,
    pub tags: Vec<String>,
    pub meta: JsonMap<String, Json>,
    pub tables: Vec<SourceTableDef>,
    /// Where it's declared, for messages.
    #[serde(skip)]
    pub file: PathBuf,
    #[serde(skip)]
    pub line: Option<usize>,
}

impl SourceDef {
    pub fn table(&self, name: &str) -> Option<&SourceTableDef> {
        self.tables.iter().find(|t| t.name == name)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceTableDef {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The table's own `quoting`, over the source's.
    pub quoting: QuotingDef,
    pub tags: Vec<String>,
    pub meta: JsonMap<String, Json>,
    pub columns: Vec<SourceColumn>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceColumn {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_type: Option<String>,
}

/// `quoting:` as written: an unset part inherits (table from source), else isn't quoted.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct QuotingDef {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub database: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identifier: Option<bool>,
}

impl QuotingDef {
    /// `self` over `under`, unset parts false.
    pub fn over(&self, under: &QuotingDef) -> crate::render::Quoting {
        crate::render::Quoting {
            database: self.database.or(under.database).unwrap_or(false),
            schema: self.schema.or(under.schema).unwrap_or(false),
            identifier: self.identifier.or(under.identifier).unwrap_or(false),
        }
    }
}

/// Source keys DRE reads.
pub const SOURCE_KEYS: &[&str] = &[
    "name",
    "description",
    "database",
    "schema",
    "quoting",
    "tags",
    "meta",
    "tables",
    "profile",
];
pub const SOURCE_TABLE_KEYS: &[&str] = &[
    "name",
    "identifier",
    "description",
    "quoting",
    "tags",
    "meta",
    "columns",
];
pub const SOURCE_COLUMN_KEYS: &[&str] = &["name", "description", "data_type"];
/// dbt source keys DRE accepts but doesn't use yet.
pub const DBT_SOURCE_KEYS: &[&str] = &[
    "loader",
    "loaded_at_field",
    "loaded_at_query",
    "config",
    "overrides",
    "freshness",
    "docs",
];
pub const DBT_SOURCE_TABLE_KEYS: &[&str] = &[
    "loaded_at_field",
    "loaded_at_query",
    "tests",
    "data_tests",
    "freshness",
    "external",
    "config",
    "docs",
];
pub const DBT_SOURCE_COLUMN_KEYS: &[&str] = &[
    "meta",
    "tags",
    "quote",
    "tests",
    "data_tests",
    "constraints",
    "config",
    "docs",
    "granularity",
];

/// A plugin's kind; the same type the protocol uses.
pub use dre_protocol::Kind as PluginKind;
pub use dre_protocol::PluginId;
pub use dre_protocol::msg::ColumnOptions;

/// A declared plugin package.
#[derive(Debug, Clone, Serialize)]
pub struct PluginRequirement {
    /// The package's name.
    pub name: String,
    /// The intersection of every declared constraint.
    pub version: String,
    /// Files declaring it, relative to the root.
    pub declared_in: Vec<PathBuf>,
    /// Where it's installed from.
    #[serde(skip_serializing_if = "PluginSource::is_default")]
    pub source: PluginSource,
}

/// A plugin the project uses: a profile's `type:` or an output's `format:`.
#[derive(Debug, Clone, Serialize)]
pub struct PluginUse {
    pub plugin: PluginId,
    pub file: Option<PathBuf>,
    pub line: Option<usize>,
    /// What uses it, for messages: "`type: s3` used by destination profile `reports`".
    pub what: String,
}

/// Where a plugin comes from: `dependencies.yml`'s `registry:`, `github:` or `local:`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSource {
    /// The default registry (`DRE_REGISTRY_URL`, else DRE's own).
    #[default]
    Default,
    /// Another registry index: a URL or a file path.
    Registry(String),
    /// The GitHub Releases of `owner/repo`.
    Github(String),
    /// An executable on disk, relative to the project root. Used in place, never installed.
    Local(String),
}

impl PluginSource {
    pub fn is_default(&self) -> bool {
        *self == PluginSource::Default
    }

    /// How `dre.lock` records it; `None` for the default registry.
    pub fn lock_key(&self) -> Option<String> {
        match self {
            PluginSource::Default => None,
            PluginSource::Registry(u) => Some(format!("registry:{u}")),
            PluginSource::Github(r) => Some(format!("github:{r}")),
            PluginSource::Local(p) => Some(format!("local:{p}")),
        }
    }
}

impl PluginRequirement {
    pub fn req(&self) -> semver::VersionReq {
        semver::VersionReq::parse(&self.version).unwrap_or(semver::VersionReq::STAR)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ScheduleEntry {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub select: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set: Option<String>,
    /// The resolved timing: `cron`/`every`/`rrule`, `starting`, `at`, `except`, `also`.
    pub schedule: JsonMap<String, Json>,
    /// The `timings.yml` entry the timing comes from, when it's a shared one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<String>,
    /// `enabled: false` pauses the schedule: it keeps its name but never fires.
    pub enabled: bool,
    /// Layered into `var()` when run with `--schedule <name>`, above the Binding's own vars.
    #[serde(skip_serializing_if = "JsonMap::is_empty")]
    pub vars: JsonMap<String, Json>,
    /// The run's timezone under `--schedule <name>`, above the report's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    /// Line in its schedules.yml, for messages.
    #[serde(skip)]
    pub location: (PathBuf, Option<usize>),
}

/// A timings.yml entry: a timing any schedule can use by name.
#[derive(Debug, Clone, Serialize)]
pub struct Timing {
    /// `cron`/`every`/`rrule`, `starting`, `at`, `except`, `also`.
    pub schedule: JsonMap<String, Json>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    /// Line in its timings.yml, for messages.
    #[serde(skip)]
    pub location: (PathBuf, Option<usize>),
}

// ---------------------------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct LoadOptions {
    /// `--profiles-dir`; falls back to `DRE_PROFILES_DIR`, the project directory, then `~/.dre`.
    pub profiles_dir: Option<PathBuf>,
    /// `--target`, above `DRE_TARGET`: the run's target, and every profile's entry.
    pub target: Option<String>,
    /// `DRE_RUN_DATE`, `DRE_RUN_AT` and `--timezone`/`DRE_TIMEZONE`: the parse pass renders
    /// `run.*` as the run will.
    pub date: Option<chrono::NaiveDate>,
    pub scheduled_at: Option<chrono::DateTime<chrono::Utc>>,
    pub timezone: Option<String>,
    /// `--var name=value`, the top of every `var()` chain.
    pub vars: BTreeMap<String, String>,
    /// `--target-path`, above `DRE_TARGET_PATH` and `target_path:`.
    pub target_path: Option<String>,
    /// The settings the command line resolved (the run's timezone, date and scheduled
    /// instant); the load adds the project's.
    pub settings: crate::settings::Settings,
    /// Parse and check the selected reports (`-s` syntax), retaining discovery metadata so
    /// selectors and schedules resolve. Cheap diagnostics elsewhere go to `project_errors`;
    /// database and plugin option checks remain scoped. `None`: check everything.
    pub select: Option<String>,
    /// Scope a run to the reports named by this schedule, intersected with `select`.
    pub schedule: Option<String>,
}

/// [`load_with`] in an empty context: no environment variables (no `DRE_*` setting, no
/// `env_var()` value) and plugins run as child processes.
pub fn load(root: &Path, opts: &LoadOptions) -> (Option<Project>, Diagnostics) {
    load_with(root, opts, &crate::Context::empty())
}

/// Parse and validate the project at `root` in `ctx` (its environment and secrets). Returns the
/// resolved project when it could be built at all, plus every diagnostic found along the way.
pub fn load_with(root: &Path, opts: &LoadOptions, ctx: &crate::Context) -> (Option<Project>, Diagnostics) {
    let (parsed, diagnostics) = parse_with(root, opts, ctx);
    let Some(project) = parsed else {
        return (None, diagnostics);
    };
    resolve_formats(&project, opts, ctx)
}

/// Resolve installed format plugins after parsing declarations and installing their packages.
/// Recheck output semantics before returning a project for manifests, compilation or execution.
pub fn resolve_formats(
    project: &Project,
    opts: &LoadOptions,
    ctx: &crate::Context,
) -> (Option<Project>, Diagnostics) {
    let mut metadata_diags = Diagnostics::default();
    let properties = format_properties(ctx, project, &mut metadata_diags);
    let (project, mut diagnostics) = load_formats(project.root(), opts, ctx, properties);
    for diagnostic in metadata_diags.sorted() {
        diagnostics.push(diagnostic.clone());
    }
    (project, diagnostics)
}

/// Parse project declarations without asking format plugins for their properties.
pub fn parse_with(root: &Path, opts: &LoadOptions, ctx: &crate::Context) -> (Option<Project>, Diagnostics) {
    load_formats(root, opts, ctx, BTreeMap::new())
}

fn load_formats(
    root: &Path,
    opts: &LoadOptions,
    ctx: &crate::Context,
    properties: BTreeMap<String, dre_protocol::msg::FormatProperties>,
) -> (Option<Project>, Diagnostics) {
    let mut l = Loader {
        ctx: ctx.clone(),
        root: root.to_path_buf(),
        target: crate::target::TargetPath::default_for(root),
        target_inside: Some(PathBuf::from(TARGET_DIR)),
        opts: opts.clone(),
        diags: Diagnostics::default(),
        format_options: Mapping::new(),
        format_properties: properties,
        allow_unmanaged: false,
        default_output: None,
        scope: None,
        report_owners: BTreeMap::new(),
        report_candidates: Vec::new(),
        global_files: BTreeSet::new(),
        schedule_select: None,
        other_errors: BTreeMap::new(),
    };
    let project = l.run();
    (project, l.diags)
}

fn format_properties(
    ctx: &crate::Context,
    project: &Project,
    diags: &mut Diagnostics,
) -> BTreeMap<String, dre_protocol::msg::FormatProperties> {
    let names: BTreeSet<&str> = project
        .reports
        .iter()
        .filter(|r| in_scope(&project.loaded_selection, &r.name))
        .flat_map(|r| &r.bindings)
        .flat_map(|b| &b.outputs)
        .filter(|o| !o.is_message())
        .map(|o| o.format.as_str())
        .collect();
    let mut properties = BTreeMap::new();
    for name in names {
        let result = (|| -> Result<_, String> {
            let located = crate::plugin_host::find_plugin(ctx, project, PluginKind::Format, name)
                .map_err(|e| e.to_string())?;
            let mut plugin = ctx
                .host()
                .start(&located, std::sync::Arc::new(|_, _| {}), Some(project.root()))
                .map_err(|e| e.to_string())?;
            let description = plugin.describe().map_err(|e| e.to_string());
            plugin.close();
            let properties = description?
                .format_properties
                .ok_or_else(|| "describe reply has no format_properties; update the plugin".to_string())?;
            if properties
                .extension
                .contains(['/', '\\', '.', ':', '<', '>', '"', '|', '?', '*'])
                || properties
                    .extension
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(
                    "format_properties.extension must contain no dot, path separator, whitespace, control character or reserved filename character".into(),
                );
            }
            Ok(properties)
        })();
        match result {
            Ok(value) => { properties.insert(name.to_string(), value); }
            Err(error) => diags.warning(Code::OptionsUnchecked, None, None,
                format!("format `{name}` properties unavailable: {error}; file predictions and format checks omitted")),
        }
    }
    properties
}

struct Loader {
    /// The command's environment and secrets.
    ctx: crate::Context,
    root: PathBuf,
    /// The resolved target folder.
    target: crate::target::TargetPath,
    /// The target folder relative to the root, when it's inside the project: discovery skips it.
    target_inside: Option<PathBuf>,
    opts: LoadOptions,
    diags: Diagnostics,
    /// `format_options:` from the project file: per format, defaults under every output of it.
    format_options: Mapping,
    format_properties: BTreeMap<String, dre_protocol::msg::FormatProperties>,
    /// `allow_unmanaged:` from the project file: a `.sql` file no YAML lists may run.
    allow_unmanaged: bool,
    /// `default_output:` from the project file: the output every report starts from, over the
    /// built-in one.
    default_output: Option<OutputConfig>,
    /// The reports [`LoadOptions::select`] picked; `None`: every report.
    scope: Option<BTreeSet<String>>,
    /// Report fragments remain attributable even when resolution fails.
    report_owners: BTreeMap<PathBuf, BTreeSet<String>>,
    report_candidates: Vec<scope::ReportIdentity>,
    /// Files with project-wide declarations cannot be treated as report-local.
    global_files: BTreeSet<PathBuf>,
    schedule_select: Option<String>,
    other_errors: BTreeMap<String, crate::run_results::ProjectError>,
}

/// One report YAML fragment, before merging.
struct Fragment {
    file: Rc<YamlFile>,
    name: String,
    explicit_name: bool,
    folder: Vec<String>,
    map: Mapping,
    /// The keys DRE reads with typed config.
    typed: ReportFile,
}

/// The line of a top-level key in a YAML file.
fn key_line(yf: &YamlFile, key: &str) -> Option<usize> {
    yf.node.entry(key).map(|(k, _)| k.line).filter(|l| *l > 0)
}

/// Folder-level config from `reports:` in `dre_project.yml`.
#[derive(Default, Clone)]
struct FolderCfg {
    meta: Option<MetaLayer>,
    tags: Vec<String>,
    output: Option<OutputConfig>,
    profile: Option<(String, Option<usize>)>,
    vars: Option<Mapping>,
    timezone: Option<String>,
    locale: Option<String>,
}

struct Discovered {
    yaml: Vec<PathBuf>,
    /// `.sql` under `reports/`, relative paths.
    sql: Vec<PathBuf>,
    macros: Vec<PathBuf>,
    /// Files under `lookups/`, relative paths.
    lookups: Vec<PathBuf>,
    folders: Vec<Vec<String>>,
    /// Every project source file, relative: see [`Project::sources`].
    sources: Vec<PathBuf>,
}

impl Loader {
    /// A `--var` whose name no project file mentions can't be read by `var()`: a typo that would
    /// quietly fall back to the template's default.
    fn warn_unused_vars(&mut self, files: &[PathBuf]) {
        let mut unseen: BTreeSet<&String> = self.opts.vars.keys().collect();
        for f in files {
            if unseen.is_empty() {
                break;
            }
            if let Ok(text) = std::fs::read_to_string(self.root.join(f)) {
                unseen.retain(|name| !text.contains(name.as_str()));
            }
        }
        for name in unseen {
            self.diags.warning(
                Code::UnusedVar,
                None,
                None,
                format!("--var {name}: no project file mentions `{name}`, so no `var()` reads it; check the spelling"),
            );
        }
    }

    /// Resolve [`LoadOptions::select`] into the reports later checks cover.
    fn limit_to_selection(&mut self, project: &Project) {
        let catalog = self
            .report_candidates
            .iter()
            .any(|c| project.report(&c.name).is_none())
            .then(|| self.selection_catalog(project));
        let catalog = catalog.as_ref().unwrap_or(project);
        let mut scope: Option<BTreeSet<String>> = None;
        for selection in self.opts.select.iter().chain(self.schedule_select.iter()) {
            match catalog.select(selection) {
                Ok(reports) => {
                    let selected: BTreeSet<String> = reports.into_iter().map(|r| r.name.clone()).collect();
                    scope = Some(match scope {
                        Some(previous) => previous.intersection(&selected).cloned().collect(),
                        None => selected,
                    });
                }
                Err(e) => {
                    self.diags.error(Code::InvalidSelector, None, None, e.to_string());
                    scope = Some(BTreeSet::new());
                }
            }
        }
        self.scope = scope;
    }

    /// Which reports the load checks: [`in_scope`] says whether one is.
    fn scope(&self) -> Option<BTreeSet<String>> {
        self.scope.clone()
    }

    fn rel(&self, p: &Path) -> PathBuf {
        crate::slash_relative(&self.root, p)
    }

    fn run(&mut self) -> Option<Project> {
        let pfile = self.root.join(PROJECT_FILE);
        if !pfile.is_file() {
            self.diags.error(
                Code::ProjectFileMissing,
                Some(PathBuf::from(PROJECT_FILE)),
                None,
                format!(
                    "no {PROJECT_FILE} found in {}",
                    crate::slash(&self.root).display()
                ),
            );
            return None;
        }
        let pyaml = Rc::new(YamlFile::load(
            &pfile,
            PathBuf::from(PROJECT_FILE),
            &mut self.diags,
        )?);
        let mut pfile_typed = match de::from_node::<Loose<ProjectFile>>(&pyaml.node) {
            Ok(Loose::Ok(p)) => p,
            Ok(Loose::Bad(_)) => {
                self.diags.error(
                    Code::InvalidProject,
                    Some(pyaml.display.clone()),
                    None,
                    format!("{PROJECT_FILE} must be a map"),
                );
                return None;
            }
            Err(e) => {
                self.diags.error(
                    Code::InvalidProject,
                    Some(pyaml.display.clone()),
                    e.line,
                    e.message,
                );
                return None;
            }
        };
        let target_line = pfile_typed.target_path.as_ref().and_then(de::Located::line);
        let project_target = match &pfile_typed.target_path {
            None => None,
            Some(de::Located {
                value: Loose::Ok(t), ..
            }) => Some(t.as_str()),
            Some(_) => {
                self.diags.error(
                    Code::InvalidField,
                    Some(PathBuf::from(PROJECT_FILE)),
                    target_line,
                    "`target_path` must be a path",
                );
                return None;
            }
        };
        match crate::target::resolve(
            &self.root,
            self.opts.target_path.as_deref(),
            project_target,
            self.ctx.env(),
        ) {
            Ok(t) => {
                self.target_inside = crate::target::inside(&self.root, &t.dir);
                // Databricks Workspace files don't reliably keep a rename: run folders' `current`
                // pointer and atomic writes need a Volume (or local disk).
                if crate::slash(&t.dir).to_string_lossy().starts_with("/Workspace/") {
                    let from_file = self.opts.target_path.is_none()
                        && self.ctx.env().setting(crate::target::ENV).is_none();
                    self.diags.warning(
                        Code::TargetPathOnWorkspace,
                        from_file.then(|| PathBuf::from(PROJECT_FILE)),
                        from_file.then_some(target_line).flatten(),
                        format!(
                            "the target path {} is in Databricks Workspace files, which don't reliably keep DRE's atomic writes and run pointer; use a Volume (`/Volumes/<catalog>/<schema>/<volume>/...`) or local disk",
                            t.dir.display()
                        ),
                    );
                }
                self.target = t;
            }
            Err(e) => {
                let from_file =
                    self.opts.target_path.is_none() && self.ctx.env().setting(crate::target::ENV).is_none();
                self.diags.error(
                    Code::InvalidTargetPath,
                    from_file.then(|| PathBuf::from(PROJECT_FILE)),
                    from_file.then_some(target_line).flatten(),
                    e,
                );
                return None;
            }
        }
        let folders_cfg = pfile_typed.reports.take();
        // A `default_output` that isn't a map is left out, as if it weren't there.
        self.default_output = match pfile_typed.default_output.take() {
            Some(Loose::Ok(o)) => Some(o),
            _ => None,
        };
        let default_profile_line = pfile_typed.default_profile.as_ref().and_then(de::Located::line);
        let mut project = self.parse_project_file(&pyaml, pfile_typed)?;

        let found = self.discover();
        project.folders = found.folders.clone();
        project.templates.macros = found.macros.clone();
        project.files = found.sources.clone();
        self.warn_unused_vars(&found.sources);
        let declared = packages::declared(&self.root, &mut self.diags);
        project.templates.packages = packages::resolve(&self.root, &declared, &mut self.diags);
        self.check_macro_namespaces(&project);

        let (profiles_dir, found_by) = crate::profiles::locate(
            self.opts.profiles_dir.as_deref(),
            Some(&self.root),
            self.ctx.env(),
        );
        project.profiles = Profiles::load(&profiles_dir, found_by, self.ctx.secrets(), &mut self.diags);
        project.profiles.run = project.run_target();
        self.record_settings(&mut project);

        // Folder config needs the folder list to warn about folders that don't exist.
        let folder_cfg = self.parse_folder_config(&pyaml.display, folders_cfg, &project.folders);
        let mut used = Usage::default();
        if let Some(p) = &project.default_profile {
            used.connection(p, Some(pyaml.display.clone()), default_profile_line);
        }
        for cfg in folder_cfg.values() {
            if let Some((p, line)) = &cfg.profile {
                used.connection(p, Some(pyaml.display.clone()), *line);
            }
        }

        // Classify every YAML file by shape.
        let mut fragments = Vec::new();
        let mut plugin_decls: Vec<(Rc<YamlFile>, Mapping)> = Vec::new();
        let mut set_files = Vec::new();
        let mut schedule_files = Vec::new();
        let mut timing_files = Vec::new();
        let mut source_decls: Vec<Rc<YamlFile>> = Vec::new();
        plugin_decls.push((pyaml.clone(), pick(&pyaml.value, PLUGIN_KEYS)));
        if pyaml.value.get(SOURCES_KEY).is_some() {
            source_decls.push(pyaml.clone());
        }
        for path in &found.yaml {
            let display = self.rel(path);
            let Some(yf) = YamlFile::load(path, display.clone(), &mut self.diags) else {
                self.record_unreadable_report(&display);
                continue;
            };
            let yf = Rc::new(yf);
            if yf.value.get(SOURCES_KEY).is_some() {
                source_decls.push(yf.clone());
            }
            self.classify(
                &yf,
                &mut fragments,
                &mut plugin_decls,
                &mut set_files,
                &mut schedule_files,
                &mut timing_files,
            );
        }

        project.sources = self.parse_sources(&source_decls);
        project.sets = self.parse_sets(&set_files);
        let sql_index = self.index_sql(&found.sql);
        project.templates.sql = sql_index
            .iter()
            .filter_map(|(name, paths)| match paths.as_slice() {
                [path] => Some((name.clone(), path.clone())),
                _ => None,
            })
            .collect();
        // Queries resolve by bare basename; whatever no report YAML references is unmanaged.
        let mut referenced: BTreeSet<String> = fragments
            .iter()
            .filter_map(|f| f.map.get("queries").and_then(Value::as_array))
            .flatten()
            .filter_map(entry_name)
            .collect();
        project.templates.lookups = lookups::discover(&self.root, &found.lookups, &mut self.diags);
        for (name, l) in &project.templates.lookups {
            if let Some(sql) = sql_index.get(name) {
                self.diags.error(
                    Code::DuplicateRefName,
                    Some(l.file.clone()),
                    None,
                    format!(
                        "lookup `{name}` has the same name as {}; `ref()` names must be unique",
                        sql[0].display()
                    ),
                );
            }
            if let Err(e) = lookups::read(&self.root, l) {
                self.diags
                    .error(Code::InvalidLookup, Some(l.file.clone()), None, e);
            }
        }
        // A file used through `ref()` is shared SQL, not an unmanaged report.
        referenced.extend(self.check_refs(&found.sql, &found.macros, &sql_index, &project.templates.lookups));
        let mut reports = self.merge_reports(fragments);
        let report_schedules = self.take_report_schedules(&mut reports);

        let mut built = Vec::new();
        let mut extending = Vec::new();
        for r in reports.iter_mut() {
            if r.extends() {
                extending.push(r);
                continue;
            }
            let queries = self.resolve_queries(r, &sql_index, &mut referenced);
            built.push((queries, r));
        }
        let mut resolved: Vec<Report> = Vec::new();
        for (queries, raw) in built {
            if let Some(rep) = self.resolve_managed(raw, queries, &project, &folder_cfg, &mut used, None) {
                resolved.push(rep);
            }
        }
        // A report that uses `extends:` builds on reports resolved above: a base can't extend.
        let mut extended = Vec::new();
        let chained: BTreeSet<String> = extending.iter().map(|r| r.name.clone()).collect();
        let files = extends::SqlFiles {
            index: &sql_index,
            macros: &found.macros,
        };
        for raw in extending {
            let Some((queries, inherit)) = self.resolve_extends(raw, &resolved, &chained, &files, &mut used)
            else {
                continue;
            };
            if let Some(rep) =
                self.resolve_managed(raw, queries, &project, &folder_cfg, &mut used, Some(inherit))
            {
                extended.push(rep);
            }
        }
        resolved.extend(extended);
        let managed_names: BTreeMap<String, PathBuf> = resolved
            .iter()
            .map(|r| (r.name.clone(), r.file.clone()))
            .collect();
        for (name, path) in &sql_index {
            let [path] = path.as_slice() else {
                continue;
            };
            if referenced.contains(name) {
                continue;
            }
            if let Some(other) = managed_names.get(name) {
                self.diags.error(
                    Code::DuplicateReportName,
                    Some(path.clone()),
                    None,
                    format!(
                        "unmanaged report `{name}` has the same name as the report declared in {}; report names must be unique project-wide",
                        other.display()
                    ),
                );
                continue;
            }
            // A leftover query must never run or deliver by accident: unmanaged reports are opt-in.
            if !self.allow_unmanaged {
                self.diags.error(
                    Code::UnmanagedReport,
                    Some(path.clone()),
                    None,
                    format!(
                        "`{name}.sql` isn't listed in any report's `queries:`, so it would run as an unmanaged report; list it in a report YAML, delete it, or set `allow_unmanaged: true` in dre_project.yml to run such files for quick tests"
                    ),
                );
                continue;
            }
            resolved.push(self.resolve_unmanaged(name, path, &project, &folder_cfg, &mut used));
        }
        resolved.sort_by(|a, b| a.name.cmp(&b.name));
        project.reports = resolved;
        self.schedule_select = scope::schedule_selection(&schedule_files, self.opts.schedule.as_deref())
            .or_else(|| schedules::owner(&report_schedules, self.opts.schedule.as_deref()));
        let defer_scope =
            scope::needs_parse(self.opts.select.as_deref()) || scope::schedules_need_parse(&schedule_files);
        if !defer_scope {
            self.limit_to_selection(&project);
        }

        // Source selectors need parsed dependencies first. Other selections preserve the
        // pre-flight's more precise diagnostics before parsing their Bindings.
        if defer_scope {
            self.parse_pass(&mut project, &mut used);
            self.limit_to_selection(&project);
            self.preflight(&project, &used);
        } else {
            self.preflight(&project, &used);
            self.parse_pass(&mut project, &mut used);
        }
        if self.scope.is_some() {
            // Cheap profile/declaration checks still discover errors in other reports. Plugin
            // option validation and runtime use checks below receive only the selected uses.
            let mut all_used = Usage::for_selection(&project, &None);
            all_used.include_project_wide(&used);
            self.check_profiles(&project, &all_used);
            self.check_plugins(&plugin_decls, &mut project, &all_used);
            crate::plugins::check_uses(&project, self.ctx.env(), &mut self.diags);
            used = Usage::for_selection(&project, &self.scope);
            self.check_plugins(&plugin_decls, &mut project, &used);
        } else {
            self.check_profiles(&project, &used);
            self.check_plugins(&plugin_decls, &mut project, &used);
        }
        let broken_timings;
        (project.timings, broken_timings) = self.parse_timings(&timing_files);
        // Broken report definitions retain their identities for schedule membership. This
        // catalog is never executed; selecting that report still keeps its own errors fatal.
        let unbuilt_reports: BTreeSet<String> = self
            .report_candidates
            .iter()
            .filter(|candidate| self.scope.is_some() && project.report(&candidate.name).is_none())
            .map(|candidate| candidate.name.clone())
            .collect();
        let schedule_catalog = (!unbuilt_reports.is_empty()).then(|| self.selection_catalog(&project));
        project.schedules = self.parse_schedules(
            &schedule_files,
            report_schedules,
            schedule_catalog.as_ref().unwrap_or(&project),
            &broken_timings,
            &unbuilt_reports,
        );
        self.apply_schedules(&mut project);
        self.check_template_files(&project);
        self.partition_report_errors(&mut project);
        project.loaded_selection = self.scope.clone();

        Some(project)
    }
}

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

/// Where an inherited `profile` comes from when the report sets none: the deepest folder's
/// `+profile`, else `default_profile`.
fn inherited_profile_at(layers: &[&FolderCfg], project: &Project) -> Option<ProfileAt> {
    if let Some((_, line)) = layers.iter().rev().find_map(|l| l.profile.as_ref()) {
        return Some(ProfileAt {
            file: PathBuf::from(PROJECT_FILE),
            line: *line,
            key: "`+profile`".into(),
        });
    }
    project.default_profile.as_ref().map(|_| ProfileAt {
        file: PathBuf::from(PROJECT_FILE),
        line: project.default_profile_line,
        key: "`default_profile`".into(),
    })
}

fn metadata_layers(project: &Project, folders: &[&FolderCfg]) -> Vec<MetaLayer> {
    let mut layers = Vec::new();
    if !project.meta.is_empty() {
        layers.push(MetaLayer {
            file: PROJECT_FILE.into(),
            key: "meta".into(),
            meta: project.meta.clone(),
        });
    }
    layers.extend(folders.iter().filter_map(|f| f.meta.clone()));
    layers
}

fn folder_layers<'a>(folders: &'a BTreeMap<Vec<String>, FolderCfg>, folder: &[String]) -> Vec<&'a FolderCfg> {
    (0..=folder.len())
        .filter_map(|n| folders.get(folder.get(..n)?))
        .collect()
}

fn folder_segments(rel: &Path) -> Vec<String> {
    rel.components()
        .skip(1)
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect()
}

pub fn dotted(path: &[String]) -> String {
    path.join(".")
}

fn pick(v: &Value, keys: &[&str]) -> Mapping {
    v.as_object()
        .map(|m| {
            m.iter()
                .filter(|(k, _)| is_one_of(k, keys))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// Every string inside a JSON value (the templated values of a destination option).
fn json_strings(v: &Json) -> Vec<String> {
    match v {
        Json::String(s) => vec![s.clone()],
        Json::Array(a) => a.iter().flat_map(json_strings).collect(),
        Json::Object(o) => o.values().flat_map(json_strings).collect(),
        _ => Vec::new(),
    }
}

fn is_one_of(k: &str, keys: &[&str]) -> bool {
    keys.contains(&k)
}

/// The query a `queries:` item names, if it names one.
fn query_item_name(item: &QueryItem) -> Option<&str> {
    match &item.value {
        Loose::Ok(de::OneOf::A(s)) => Some(s),
        Loose::Ok(de::OneOf::B(e)) => e.query.as_ref().and_then(Loose::ok).map(String::as_str),
        Loose::Bad(_) => None,
    }
}

fn entry_name(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Object(m) => m.get("query").and_then(Value::as_str).map(str::to_string),
        _ => None,
    }
}

fn dedup(v: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    v.retain(|t| seen.insert(t.clone()));
}

/// Letters, digits and `_`, not starting with a digit.
fn is_identifier(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(|c: char| c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether the load checks `report`: it's in the selection, or there's none.
fn in_scope(scope: &Option<BTreeSet<String>>, report: &str) -> bool {
    scope.as_ref().is_none_or(|s| s.contains(report))
}

/// A loader over `root` with default options, for the concern modules' unit tests.
#[cfg(test)]
fn test_loader(root: &Path) -> Loader {
    Loader {
        ctx: crate::Context::empty(),
        root: root.to_path_buf(),
        target: crate::target::TargetPath::default_for(root),
        target_inside: Some(PathBuf::from(TARGET_DIR)),
        opts: LoadOptions::default(),
        diags: Diagnostics::default(),
        format_options: Mapping::new(),
        format_properties: BTreeMap::new(),
        allow_unmanaged: false,
        default_output: None,
        scope: None,
        report_owners: BTreeMap::new(),
        report_candidates: Vec::new(),
        global_files: BTreeSet::new(),
        schedule_select: None,
        other_errors: BTreeMap::new(),
    }
}

/// An in-memory YAML file, as discovery hands it to a concern module.
#[cfg(test)]
fn test_yaml(display: &str, text: &str) -> Rc<YamlFile> {
    let mut diags = Diagnostics::default();
    let yf =
        YamlFile::parse(text.to_string(), PathBuf::from(display), &mut diags).expect("the test YAML parses");
    Rc::new(yf)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project written to a temp folder: `(path, contents)` pairs.
    fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("a temp dir");
        for (path, text) in files {
            let p = dir.path().join(path);
            std::fs::create_dir_all(p.parent().expect("a file has a parent")).expect("mkdir");
            std::fs::write(p, text).expect("write");
        }
        dir
    }

    const FILES: &[(&str, &str)] = &[
        (
            "dre_project.yml",
            "name: acme\ntimezone: Australia/Sydney\nweek_start: sunday\n",
        ),
        ("sets.yml", "a: {vars: {region: AU}}\nb: {vars: {region: NZ}}\n"),
        (
            "reports/finance/monthly/monthly.yml",
            "queries: [monthly]\nsets: [a, b]\ntags: [regulatory]\n",
        ),
        (
            "reports/finance/monthly/monthly.sql",
            "select '{{ var('region') }}' as r\n",
        ),
        ("reports/ops/daily/daily.yml", "queries: [daily]\n"),
        (
            "reports/ops/daily/daily.sql",
            "select '{{ var('missing') }}' as x\n",
        ),
        (
            "schedules.yml",
            "- {name: nightly, report: monthly, set: a, cron: '0 2 * * *'}\n",
        ),
    ];

    fn codes(diags: &Diagnostics) -> Vec<String> {
        diags
            .iter()
            .map(|d| format!("{} {}", d.code, d.message))
            .collect()
    }

    #[test]
    fn destination_burst_keeps_supported_values_and_rejects_overflow() {
        for (burst, valid) in [
            (1_u64, true),
            (u32::MAX as u64, true),
            (4294967297, false),
            (4294967296, false),
        ] {
            let yaml = format!(
                "queries: [daily]\noutput:\n  format: csv\n  destination: {{profile: local, path: out.csv, rate: 10/second, burst: {burst}}}\n"
            );
            let dir = project(&[
                ("dre_project.yml", "name: burst_test\n"),
                ("reports/daily/daily.yml", &yaml),
                ("reports/daily/daily.sql", "select 1 as n"),
            ]);
            let (loaded, diags) = load(dir.path(), &LoadOptions::default());
            let errors = codes(&diags);
            assert_eq!(
                !errors.iter().any(|e| e.contains("`burst`")),
                valid,
                "burst {burst}: {errors:?}"
            );
            if valid {
                let report = loaded.expect("supported burst loads");
                assert_eq!(
                    report.reports()[0].bindings[0].outputs[0].destinations[0]
                        .rate
                        .as_ref()
                        .unwrap()
                        .burst,
                    burst
                );
            } else {
                assert!(
                    errors
                        .iter()
                        .any(|e| e.contains("`burst` must be at most 4294967295")),
                    "{errors:?}"
                );
            }
        }
    }

    #[test]
    fn reports_come_sorted_and_answer_by_name() {
        let dir = project(FILES);
        let (p, _) = load(dir.path(), &LoadOptions::default());
        let p = p.expect("the project loads");
        let names: Vec<&str> = p.reports().iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["daily", "monthly"]);
        assert_eq!(p.name(), "acme");
        assert_eq!(p.report("monthly").map(|r| r.bindings.len()), Some(2));
        assert!(p.report("nope").is_none());
        assert_eq!(
            p.set("a").map(|s| s.vars["region"].clone()),
            Some(Json::from("AU"))
        );
    }

    #[test]
    fn a_selection_picks_reports_and_their_bindings() {
        let dir = project(FILES);
        let p = load(dir.path(), &LoadOptions::default()).0.expect("loads");
        let picked: Vec<&str> = p
            .select("tag:regulatory")
            .expect("resolves")
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(picked, vec!["monthly"]);
        let bindings: Vec<(&str, Option<&str>)> = p
            .bindings("finance daily")
            .expect("resolves")
            .into_iter()
            .map(|(r, b)| (r.name.as_str(), b.set.as_deref()))
            .collect();
        assert_eq!(
            bindings,
            vec![("daily", None), ("monthly", Some("a")), ("monthly", Some("b"))]
        );
        assert!(p.select("nothing_called_this").is_err());
    }

    #[test]
    fn schedules_answer_by_name_with_the_bindings_they_run() {
        let dir = project(FILES);
        let p = load(dir.path(), &LoadOptions::default()).0.expect("loads");
        assert!(p.schedule("nightly").is_some());
        assert!(p.schedule("weekly").is_none());
        let runs: Vec<(&str, Option<&str>)> = p
            .scheduled_bindings("nightly")
            .into_iter()
            .map(|(r, b)| (r.name.as_str(), b.set.as_deref()))
            .collect();
        assert_eq!(runs, vec![("monthly", Some("a"))]);
    }

    #[test]
    fn the_calendar_keeps_the_projects_week_in_any_timezone() {
        let dir = project(FILES);
        let p = load(dir.path(), &LoadOptions::default()).0.expect("loads");
        assert_eq!(p.timezone(), Some("Australia/Sydney"));
        let c = p.calendar(Some("Europe/Paris"));
        assert_eq!(c.tz, chrono_tz::Europe::Paris);
        assert_eq!(c.week_start, WeekStart::Sunday);
        assert_eq!(p.calendar(Some("Not/AZone")).tz, chrono_tz::Tz::UTC);
    }

    #[test]
    fn a_load_checks_every_report_by_default() {
        let dir = project(FILES);
        let (_, diags) = load(dir.path(), &LoadOptions::default());
        assert!(
            codes(&diags)
                .iter()
                .any(|c| c.starts_with("unresolved-var") && c.contains("var('missing')")),
            "{:?}",
            codes(&diags)
        );
    }

    #[test]
    fn a_load_limited_to_a_selection_checks_only_those_reports() {
        let dir = project(FILES);
        let opts = LoadOptions {
            select: Some("monthly".into()),
            ..LoadOptions::default()
        };
        let (p, diags) = load(dir.path(), &opts);
        let p = p.expect("loads");
        assert!(
            !codes(&diags).iter().any(|c| c.starts_with("unresolved-var")),
            "{:?}",
            codes(&diags)
        );
        // Every report is still there, so selectors and schedules resolve.
        assert_eq!(p.reports().len(), 2);
        assert!(
            p.report("monthly")
                .is_some_and(|r| r.bindings.iter().all(|b| b.parsed.is_some()))
        );
        assert!(
            p.report("daily")
                .is_some_and(|r| r.bindings.iter().all(|b| b.parsed.is_none()))
        );
    }

    #[test]
    fn a_scoped_load_isolates_an_unrelated_malformed_report() {
        let dir = project(&[
            ("dre_project.yml", "name: scoped\ndefault_profile: db\n"),
            ("dependencies.yml", "plugins: [duckdb, csv]\n"),
            (
                "profiles.yml",
                "connections:\n  db:\n    targets:\n      dev: {type: duckdb}\n",
            ),
            ("reports/good/good.yml", "queries: [good]\n"),
            ("reports/good/good.sql", "select 1"),
            ("reports/bad/bad.yml", "queries: [\n"),
        ]);
        let (_, diags) = load(
            dir.path(),
            &LoadOptions {
                select: Some("good".into()),
                ..LoadOptions::default()
            },
        );
        assert!(!diags.has_errors(), "{:?}", codes(&diags));
    }

    #[test]
    fn a_folder_selection_keeps_errors_from_reports_that_cannot_be_built() {
        let dir = project(&[
            ("dre_project.yml", "name: scoped\ndefault_profile: db\n"),
            ("dependencies.yml", "plugins: [duckdb, csv]\n"),
            (
                "profiles.yml",
                "connections:\n  db:\n    targets:\n      dev: {type: duckdb}\n",
            ),
            ("reports/finance/good/good.yml", "queries: [good]\n"),
            ("reports/finance/good/good.sql", "select 1"),
            ("reports/finance/bad/bad.yml", "queries: [\n"),
        ]);
        let (_, diags) = load(
            dir.path(),
            &LoadOptions {
                select: Some("finance".into()),
                ..LoadOptions::default()
            },
        );
        assert!(
            diags.iter().any(|d| d.code == Code::YamlSyntax),
            "{:?}",
            codes(&diags)
        );
    }

    #[test]
    fn a_removed_population_cap_names_the_migration() {
        let dir = project(&[
            ("dre_project.yml", "name: scoped\ndefault_profile: db\n"),
            (
                "profiles.yml",
                "connections:\n  db:\n    targets:\n      dev: {type: duckdb}\n",
            ),
            ("dependencies.yml", "plugins: [duckdb, csv]\n"),
            (
                "reports/letters/letters.yml",
                "queries: [driver, data]\noutput:\n  for_each: {query: driver, key: id, max_population_rows: 5}\n",
            ),
            ("reports/letters/driver.sql", "select 1 as id"),
            ("reports/letters/data.sql", "select 1 as id"),
        ]);
        let (_, diags) = load(dir.path(), &LoadOptions::default());
        assert!(
            diags.iter().any(|d| d.code == Code::InvalidOutputOption
                && d.message.contains("max_population_rows")
                && d.message.contains("removed")
                && d.message.contains("stream")),
            "{:?}",
            codes(&diags)
        );
    }

    #[test]
    fn a_selection_that_resolves_to_nothing_is_an_error() {
        let dir = project(FILES);
        let opts = LoadOptions {
            select: Some("nothing_called_this".into()),
            ..LoadOptions::default()
        };
        let (_, diags) = load(dir.path(), &opts);
        assert!(
            codes(&diags).iter().any(|c| c.starts_with("invalid-selector")),
            "{:?}",
            codes(&diags)
        );
    }

    #[test]
    fn a_report_whose_template_fails_to_parse_has_parse_errors() {
        let mut files = FILES.to_vec();
        files.push(("reports/ops/broken/broken.yml", "queries: [broken]\n"));
        files.push((
            "reports/ops/broken/broken.sql",
            "select {{ 1 | no_such_filter }}\n",
        ));
        let dir = project(&files);
        let p = load(dir.path(), &LoadOptions::default()).0.expect("loads");
        assert!(p.parse_errors("monthly").is_empty());
        assert!(!p.parse_errors("broken").is_empty());
        assert_eq!(p.all_parse_errors().count(), p.parse_errors("broken").len());
    }

    #[test]
    fn a_misspelt_variable_declaration_key_is_an_error() {
        for typo in ["allowd: [EU]", "patern: '^E'", "max_lenght: 2"] {
            let mut files = FILES.to_vec();
            let yml =
                format!("queries: [monthly]\nvar_schema:\n  region: {{type: string, default: EU, {typo}}}\n");
            files[2].1 = &yml;
            let dir = project(&files);
            let (_, diags) = load(dir.path(), &LoadOptions::default());
            let key = typo.split(':').next().expect("a key");
            assert!(
                diags
                    .iter()
                    .any(|d| d.code == Code::InvalidField && d.message.contains(key)),
                "{typo}: {:?}",
                codes(&diags)
            );
        }
        let mut files = FILES.to_vec();
        files[2].1 = "queries: [monthly]\nvar_schema:\n  region: {type: string, default: EU, allowed: [EU], pattern: 'E[A-Z]', max_length: 2}\n";
        let dir = project(&files);
        let (_, diags) = load(dir.path(), &LoadOptions::default());
        assert!(
            !diags.iter().any(|d| d.code == Code::InvalidField),
            "{:?}",
            codes(&diags)
        );
    }

    #[test]
    fn a_set_that_is_not_a_map_is_an_error() {
        for set in ["eu: [{vars: {region: EU}}]", "eu: EU"] {
            let mut files = FILES.to_vec();
            let sets = format!("{set}\nb: {{vars: {{region: NZ}}}}\n");
            files[1].1 = &sets;
            files[2].1 = "queries: [monthly]\nsets: [eu, b]\n";
            let dir = project(&files);
            let (_, diags) = load(dir.path(), &LoadOptions::default());
            assert!(
                diags
                    .iter()
                    .any(|d| d.code == Code::InvalidField && d.message.contains("Set `eu` must be a map")),
                "{set}: {:?}",
                codes(&diags)
            );
        }
        for set in ["eu:", "eu: {}"] {
            let mut files = FILES.to_vec();
            let sets = format!("{set}\nb: {{vars: {{region: NZ}}}}\n");
            files[1].1 = &sets;
            files[2].1 = "queries: [monthly]\nsets: [eu, b]\nvars: {region: ALL}\n";
            let dir = project(&files);
            let (_, diags) = load(dir.path(), &LoadOptions::default());
            assert!(
                !diags.iter().any(|d| d.code == Code::InvalidField),
                "{set}: {:?}",
                codes(&diags)
            );
        }
    }

    #[test]
    fn no_project_file_is_an_error() {
        let dir = project(&[("reports/x.sql", "select 1")]);
        let (p, diags) = load(dir.path(), &LoadOptions::default());
        assert!(p.is_none());
        assert!(
            codes(&diags)[0].starts_with("project-file-missing"),
            "{:?}",
            codes(&diags)
        );
    }
}
