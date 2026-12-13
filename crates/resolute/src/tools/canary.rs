mod host;
pub(crate) mod effects;
pub mod actions;
pub mod sample;
pub mod state;

pub const WHAT_EVERY_SESSION_IS_TOLD: &str = "Canaries: how you keep watch on work you are not looking at. Anything you start in \
     the background (Bash with background, Spawn with wait: false, Orchestrate run) needs its canary in the same call: \
     `\"canary\": {\"expected_sec\": <seconds>, \"remind_after_sec\": <seconds>, \"watch\": [<conditions>]}`, saying how long it \
     should take, when to remind you if it is still running, and anything else to watch, such as `disk_full=95` (for process/job targets this measures only the host root filesystem /, not project, session scratch or container tmpfs; use a project-directory canary for that filesystem) or the machine's \
     own state (`cpu_temperature_above=<degrees>`, `gpu_temperature_above=<degrees>`, `system_load_above=<load>`, \
     `free_memory_below=<MiB>`, `free_disk_below=<bytes>`). Add what to do when a condition fires: ` => tell_owner`, \
     ` => ask_owner`, ` => pause` or ` => stop` (telling you is the default, and a pause or stop acts only on this job, with the \
     permission stopping it yourself would need). A reading the machine cannot make never fires. You are told when the job ends \
     either way. For example, a job that should take about an hour and must not overheat the machine: \
     {\"expected_sec\": 3600, \"remind_after_sec\": 4200, \"watch\": [\"disk_full=95\", \"cpu_temperature_above=90 => pause\"]}. Resolute starts no background work \
     without a canary and asks you for one at once; a command still running after 5 minutes is moved to the background and you are \
     asked then, and one still without a canary at the end of your next turn is stopped. To watch a log file, put it in the project: Canary reads the host view and cannot watch Bash's private /tmp. To watch that project file or a URL, create a \
     canary with the Canary tool; its rules include error_pattern, no_output_for_sec and http_error. An alert, a completion, or \
     Resolute stopping a canary wakes you with the report as your next input, even when nobody is watching; routine samples do not. \
     Say what happened, what you did about it, and what you need from the owner. The owner sees every alert too. A canary on a job \
     watches only jobs your own session started. The manual explains canaries under \"Canaries: keeping watch on background work\".";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetricCategory {
    Host,
    Process,
    File,
    Throughput,
    NetworkHealth,
    Directory,
}

impl MetricCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            MetricCategory::Host => "Host",
            MetricCategory::Process => "Process",
            MetricCategory::File => "File",
            MetricCategory::Throughput => "Throughput",
            MetricCategory::NetworkHealth => "Network/Health",
            MetricCategory::Directory => "Directory",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetricTy {
    Bool,
    Int,
    Float,
    Enum,
    Context,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metric {
    pub name: &'static str,
    pub category: MetricCategory,
    pub ty: MetricTy,
    pub describe: &'static str,
}

pub static METRICS: &[Metric] = &[
    Metric { name: "cpu_temperature_c", category: MetricCategory::Host, ty: MetricTy::Float, describe: "host cpu temperature c" },
    Metric { name: "gpu_temperature_c", category: MetricCategory::Host, ty: MetricTy::Float, describe: "host gpu temperature c" },
    Metric { name: "system_load", category: MetricCategory::Host, ty: MetricTy::Float, describe: "host system load" },
    Metric { name: "free_memory_mb", category: MetricCategory::Host, ty: MetricTy::Float, describe: "host free memory mb" },
    Metric { name: "free_disk_bytes", category: MetricCategory::Host, ty: MetricTy::Float, describe: "host free disk bytes" },

    Metric {
        name: "alive",
        category: MetricCategory::Process,
        ty: MetricTy::Bool,
        describe: "process running",
    },
    Metric {
        name: "exit_code",
        category: MetricCategory::Process,
        ty: MetricTy::Int,
        describe: "exit code when complete",
    },
    Metric {
        name: "cpu_percent",
        category: MetricCategory::Process,
        ty: MetricTy::Float,
        describe: "CPU usage",
    },
    Metric {
        name: "memory_mb",
        category: MetricCategory::Process,
        ty: MetricTy::Float,
        describe: "memory usage",
    },
    Metric {
        name: "runtime_sec",
        category: MetricCategory::Process,
        ty: MetricTy::Int,
        describe: "seconds since process start",
    },
    Metric {
        name: "size_bytes",
        category: MetricCategory::File,
        ty: MetricTy::Int,
        describe: "file size",
    },
    Metric {
        name: "size_delta",
        category: MetricCategory::File,
        ty: MetricTy::Int,
        describe: "bytes changed since last check",
    },
    Metric {
        name: "line_count",
        category: MetricCategory::File,
        ty: MetricTy::Int,
        describe: "total lines in file",
    },
    Metric {
        name: "pattern_count",
        category: MetricCategory::File,
        ty: MetricTy::Int,
        describe: "lines matching regex",
    },
    Metric {
        name: "last_modified_sec",
        category: MetricCategory::File,
        ty: MetricTy::Int,
        describe: "seconds since last modification",
    },
    Metric {
        name: "tail_lines",
        category: MetricCategory::File,
        ty: MetricTy::Context,
        describe: "last N lines for context",
    },
    Metric {
        name: "rate",
        category: MetricCategory::Throughput,
        ty: MetricTy::Float,
        describe: "pattern_count per interval",
    },
    Metric {
        name: "rolling_avg_rate",
        category: MetricCategory::Throughput,
        ty: MetricTy::Float,
        describe: "average rate over last N checks",
    },
    Metric {
        name: "rate_trend",
        category: MetricCategory::Throughput,
        ty: MetricTy::Enum,
        describe: "increasing / decreasing / stable",
    },
    Metric {
        name: "progress_percent",
        category: MetricCategory::Throughput,
        ty: MetricTy::Float,
        describe: "items_complete / declared_total * 100",
    },
    Metric {
        name: "eta_sec",
        category: MetricCategory::Throughput,
        ty: MetricTy::Int,
        describe: "estimated seconds to completion",
    },
    Metric {
        name: "items_complete",
        category: MetricCategory::Throughput,
        ty: MetricTy::Int,
        describe: "extracted count of completed items",
    },
    Metric {
        name: "items_remaining",
        category: MetricCategory::Throughput,
        ty: MetricTy::Int,
        describe: "declared_total minus items_complete",
    },
    Metric {
        name: "http_status",
        category: MetricCategory::NetworkHealth,
        ty: MetricTy::Int,
        describe: "HTTP response code",
    },
    Metric {
        name: "http_latency_ms",
        category: MetricCategory::NetworkHealth,
        ty: MetricTy::Int,
        describe: "response time",
    },
    Metric {
        name: "connection_state",
        category: MetricCategory::NetworkHealth,
        ty: MetricTy::Enum,
        describe: "connected / disconnected / error",
    },
    Metric {
        name: "rate_limit_remaining",
        category: MetricCategory::NetworkHealth,
        ty: MetricTy::Int,
        describe: "from rate limit headers if present",
    },
    Metric {
        name: "file_count",
        category: MetricCategory::Directory,
        ty: MetricTy::Int,
        describe: "number of files",
    },
    Metric {
        name: "dir_size_bytes",
        category: MetricCategory::Directory,
        ty: MetricTy::Int,
        describe: "total directory size",
    },
    Metric {
        name: "newest_file_age_sec",
        category: MetricCategory::Directory,
        ty: MetricTy::Int,
        describe: "seconds since newest file modified",
    },
];

pub fn metric(name: &str) -> Option<&'static Metric> {
    METRICS.iter().find(|m| m.name == name)
}

impl Metric {
    pub fn target_type(&self) -> &'static str {
        match self.category {
            MetricCategory::Host => "host",
            MetricCategory::Process => "process",
            MetricCategory::File | MetricCategory::Throughput => "file",
            MetricCategory::NetworkHealth => "http",
            MetricCategory::Directory => "directory",
        }
    }

    pub fn needs_pattern(&self) -> bool {
        matches!(
            self.name,
            "pattern_count"
                | "rate"
                | "rolling_avg_rate"
                | "rate_trend"
                | "items_complete"
                | "items_remaining"
                | "progress_percent"
                | "eta_sec"
        )
    }

    pub fn needs_total(&self) -> bool {
        matches!(
            self.name,
            "progress_percent" | "items_remaining" | "eta_sec"
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertCategory {
    StateChange,
    Throughput,
    Pattern,
    Health,
    Resource,
    Completion,
}

impl AlertCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            AlertCategory::StateChange => "State Change",
            AlertCategory::Throughput => "Throughput",
            AlertCategory::Pattern => "Pattern",
            AlertCategory::Health => "Health",
            AlertCategory::Resource => "Resource",
            AlertCategory::Completion => "Completion",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Alert {
    pub name: &'static str,
    pub category: AlertCategory,
    pub describe: &'static str,
}

pub static ALERTS: &[Alert] = &[
    Alert { name: "cpu_temperature_above", category: AlertCategory::Resource, describe: "host cpu temperature above" },
    Alert { name: "gpu_temperature_above", category: AlertCategory::Resource, describe: "host gpu temperature above" },
    Alert { name: "system_load_above", category: AlertCategory::Resource, describe: "host system load above" },
    Alert { name: "free_memory_below", category: AlertCategory::Resource, describe: "host free memory below" },
    Alert { name: "free_disk_below", category: AlertCategory::Resource, describe: "host free disk below" },

    Alert {
        name: "process_dead",
        category: AlertCategory::StateChange,
        describe: "process terminated",
    },
    Alert {
        name: "runtime_over",
        category: AlertCategory::StateChange,
        describe: "process running for N seconds or more",
    },
    Alert {
        name: "no_output_for_sec",
        category: AlertCategory::StateChange,
        describe: "no new output for N seconds",
    },
    Alert {
        name: "file_deleted",
        category: AlertCategory::StateChange,
        describe: "target file removed",
    },
    Alert {
        name: "file_stalled",
        category: AlertCategory::StateChange,
        describe: "file size unchanged for N checks",
    },
    Alert {
        name: "rate_below",
        category: AlertCategory::Throughput,
        describe: "rate fell below threshold",
    },
    Alert {
        name: "rate_zero",
        category: AlertCategory::Throughput,
        describe: "rate hit zero",
    },
    Alert {
        name: "rate_above",
        category: AlertCategory::Throughput,
        describe: "rate exceeded threshold (unexpected surge)",
    },
    Alert {
        name: "progress_stalled",
        category: AlertCategory::Throughput,
        describe: "progress_percent unchanged for N checks",
    },
    Alert {
        name: "eta_exceeded",
        category: AlertCategory::Throughput,
        describe: "elapsed exceeded estimated completion",
    },
    Alert {
        name: "pattern_found",
        category: AlertCategory::Pattern,
        describe: "regex appeared in output",
    },
    Alert {
        name: "pattern_absent_too_long",
        category: AlertCategory::Pattern,
        describe: "expected pattern missing for N checks",
    },
    Alert {
        name: "error_pattern",
        category: AlertCategory::Pattern,
        describe: "regex matching error indicators (agent declares pattern)",
    },
    Alert {
        name: "http_error",
        category: AlertCategory::Health,
        describe: "HTTP status >= 400",
    },
    Alert {
        name: "http_latency_high",
        category: AlertCategory::Health,
        describe: "latency exceeded threshold",
    },
    Alert {
        name: "connection_lost",
        category: AlertCategory::Health,
        describe: "connection state changed to disconnected",
    },
    Alert {
        name: "rate_limit_hit",
        category: AlertCategory::Health,
        describe: "rate limit remaining hit zero",
    },
    Alert {
        name: "disk_full",
        category: AlertCategory::Resource,
        describe: "measured filesystem usage exceeded threshold; process/job/http targets use host root /, file/directory targets use their own filesystem",
    },
    Alert {
        name: "dir_oversized",
        category: AlertCategory::Resource,
        describe: "directory size exceeded limit",
    },
    Alert {
        name: "completion_reached",
        category: AlertCategory::Completion,
        describe: "items_complete >= declared_total",
    },
    Alert {
        name: "target_gone",
        category: AlertCategory::Completion,
        describe: "target process completed and file stopped growing",
    },
];

pub fn alert(name: &str) -> Option<&'static Alert> {
    ALERTS.iter().find(|a| a.name == name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Param {
    None,
    Number,
    Pattern,
    OptionalNumber,
}

impl Alert {
    pub fn param(&self) -> Param {
        match self.name {
            "no_output_for_sec"
            | "runtime_over"
            | "file_stalled"
            | "rate_below"
            | "rate_above"
            | "progress_stalled"
            | "pattern_absent_too_long"
            | "http_latency_high"
            | "disk_full"
            | "dir_oversized"
            | "cpu_temperature_above" | "gpu_temperature_above" | "system_load_above"
            | "free_memory_below" | "free_disk_below" => Param::Number,
            "error_pattern" => Param::Pattern,
            _ => Param::None,
        }
    }

    pub fn uses_extract_pattern(&self) -> bool {
        matches!(self.name, "pattern_found" | "pattern_absent_too_long")
    }

    pub fn fires_on(&self) -> &'static [&'static str] {
        match self.name {
            "process_dead" | "runtime_over" => &["process", "job"],
            "no_output_for_sec" | "file_stalled" => &["file", "directory"],
            "file_deleted"
            | "rate_below"
            | "rate_zero"
            | "rate_above"
            | "progress_stalled"
            | "eta_exceeded"
            | "pattern_found"
            | "pattern_absent_too_long"
            | "error_pattern"
            | "completion_reached" => &["file"],
            "http_error" | "http_latency_high" | "connection_lost" | "rate_limit_hit" => &["http"],
            "dir_oversized" => &["directory"],
            _ => TARGET_TYPES,
        }
    }
}

impl Completion {
    pub fn met_on(&self) -> &'static [&'static str] {
        match self.name {
            "process_exit" => &["process", "job"],
            "items_reached" | "pattern_found" => &["file"],
            "file_stalled" => &["file", "directory"],
            _ => TARGET_TYPES,
        }
    }
}

pub const NEVER_OFFERED_EXIT_ALERT: &str = "process_error";

fn never_decides(what: &str, name: &str, on: &[&str], target_type: &str) -> Option<String> {
    if target_type.is_empty() || on.contains(&target_type) {
        return None;
    }
    Some(match on {
        [] => format!(
            "{what} `{name}` can never be met: the exit code of a process this daemon did \
             not start is not readable, so it is not known whether the process failed. Watch \
             `process_dead`, or have the job write its result to a file and watch that."
        ),
        _ => format!(
            "{what} `{name}` is decided on a target of type `{}` and this canary watches a \
             `{target_type}`, where it would never be met or would be met by a value that \
             is not measured.",
            on.join("` or `")
        ),
    })
}

fn pattern_refused(what: &str, condition: &Condition) -> Option<String> {
    let pattern = condition.pattern.as_deref()?;
    regex::Regex::new(pattern).err().map(|err| {
        format!(
            "{what} `{}` carries `{pattern}`, which is not a valid regex, so it could never \
             match: {err}",
            condition.name
        )
    })
}

impl Completion {
    pub fn param(&self) -> Param {
        match self.name {
            "process_exit" => Param::OptionalNumber,
            "items_reached" => Param::Number,
            "pattern_found" => Param::Pattern,
            "file_stalled" => Param::Number,
            _ => Param::None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Condition {
    pub name: String,
    pub number: Option<f64>,
    pub pattern: Option<String>,
    pub then: String,
}

impl Condition {
    pub fn bare(raw: &str) -> &str {
        let raw = raw.rsplit_once(" => ").map_or(raw, |(condition, _)| condition);
        raw.split_once('=').map_or(raw, |(name, _)| name).trim()
    }

    fn parse(raw: &str, param: Param, what: &str) -> Result<Condition, String> {
        let (name, value) = match raw.split_once('=') {
            Some((name, value)) => (name.trim(), Some(value)),
            None => (raw.trim(), None),
        };
        let name = name.to_string();
        let value = value.filter(|v| !v.trim().is_empty());

        match (param, value) {
            (Param::None, None) => Ok(Condition {
                name,
                then: "tell_ai".into(),
                number: None,
                pattern: None,
            }),
            (Param::None, Some(_)) => Err(format!(
                "{what} `{name}` takes no value; write it on its own."
            )),
            (Param::Number | Param::OptionalNumber, Some(value)) => {
                let number = value.trim().parse::<f64>().map_err(|_| {
                    format!(
                        "{what} `{name}` needs a number; `{}` is not one.",
                        value.trim()
                    )
                })?;
                if !number.is_finite() {
                    return Err(format!(
                        "{what} `{name}` needs a finite number; `{}` is not one. \
                         Every comparison against it would answer the same way \
                         whatever is measured, so the watcher could never fire, \
                         or could never stop firing.",
                        value.trim()
                    ));
                }
                Ok(Condition {
                    name,
                    then: "tell_ai".into(),
                    number: Some(number),
                    pattern: None,
                })
            }
            (Param::OptionalNumber, None) => Ok(Condition {
                name,
                then: "tell_ai".into(),
                number: None,
                pattern: None,
            }),
            (Param::Number, None) => Err(format!(
                "{what} `{name}` needs a value: write `{name}=<number>`. It is not \
                 given a default, because a threshold nobody chose is a watcher \
                 that fires on a number nobody meant."
            )),
            (Param::Pattern, Some(value)) => Ok(Condition {
                name,
                then: "tell_ai".into(),
                number: None,
                pattern: Some(value.to_string()),
            }),
            (Param::Pattern, None) => Err(format!(
                "{what} `{name}` needs a regex: write `{name}=<regex>`."
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AlertSpec(pub Condition);

impl AlertSpec {
    pub fn parse(raw: &str) -> Result<AlertSpec, String> {
        let (raw, then) = raw.rsplit_once(" => ").unwrap_or((raw, "tell_ai"));
        if !["tell_ai", "tell_owner", "ask_owner", "pause", "stop"].contains(&then.trim()) {
            return Err("Canary: choose tell_ai, tell_owner, ask_owner, pause or stop. See the manual section \"Host measurements and actions\".".into());
        }
        let name = Condition::bare(raw);
        let declared = alert(name).ok_or_else(|| format!("`{name}` is not an alert condition."))?;
        let mut parsed = Condition::parse(raw, declared.param(), "alert condition")?;
        parsed.then = then.trim().to_string();
        let longest = actions::LONGEST_JOB_SEC as f64;
        if name == "runtime_over" && parsed.number.is_some_and(|seconds| !(0.0..=longest).contains(&seconds)) {
            return Err(format!(
                "alert condition `runtime_over` is a number of seconds from 0 to {longest} (7 days)."
            ));
        }
        Ok(AlertSpec(parsed))
    }

    pub fn name(&self) -> &str {
        &self.0.name
    }

    pub fn declared(&self) -> &'static Alert {
        alert(&self.0.name).expect("parsed from the enumeration")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CompletionSpec(pub Condition);

impl CompletionSpec {
    pub fn parse(raw: &str) -> Result<CompletionSpec, String> {
        let name = Condition::bare(raw);
        let declared =
            completion(name).ok_or_else(|| format!("`{name}` is not a completion criterion."))?;
        Ok(CompletionSpec(Condition::parse(
            raw,
            declared.param(),
            "completion criterion",
        )?))
    }

    pub fn name(&self) -> &str {
        &self.0.name
    }

    pub fn declared(&self) -> &'static Completion {
        completion(&self.0.name).expect("parsed from the enumeration")
    }
}

pub fn declared_total(criteria: &[CompletionSpec]) -> Option<f64> {
    criteria
        .iter()
        .find(|c| c.name() == "items_reached")
        .and_then(|c| c.0.number)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Completion {
    pub name: &'static str,
    pub describe: &'static str,
    pub weak: bool,
}

pub static COMPLETION_CRITERIA: &[Completion] = &[
    Completion {
        name: "process_exit",
        describe: "target process exits",
        weak: false,
    },
    Completion {
        name: "items_reached",
        describe: "items_complete >= declared_total",
        weak: false,
    },
    Completion {
        name: "pattern_found",
        describe: "completion regex appears in output",
        weak: false,
    },
    Completion {
        name: "file_stalled",
        describe: "file unchanged for N checks",
        weak: true,
    },
];

pub fn completion(name: &str) -> Option<&'static Completion> {
    COMPLETION_CRITERIA.iter().find(|c| c.name == name)
}

pub static ACTIONS: &[&str] = &["create", "list", "poll", "kill", "update", "clear"];

pub static TARGET_TYPES: &[&str] = &["process", "file", "directory", "http", "job"];

pub static REPORT_TO: &[&str] = &["session"];
pub const REPORT_TO_DEFAULT: &str = "session";

pub static CUSTOM_METRIC_SOURCES: &[&str] = &["file", "process", "directory", "http"];

pub static CUSTOM_METRIC_AGGREGATIONS: &[&str] =
    &["count", "rate", "last", "sum", "avg", "max", "min"];

pub static CUSTOM_ALERT_OPERATORS: &[&str] = &["lt", "gt", "eq", "neq", "changed"];

pub static EVENTS: &[&str] = &[
    "canary_report",
    "canary_alert",
    "canary_complete",
    "canary_killed",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomMetric {
    pub name: String,
    pub source: String,
    pub target: String,
    pub pattern: Option<String>,
    pub aggregation: String,
    pub window: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CustomAlert {
    pub name: String,
    pub metric: String,
    pub operator: String,
    pub threshold: f64,
    pub consecutive: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionError {
    UnknownSource(String),
    UnknownAggregation(String),
    UnknownOperator(String),
    UnknownMetric(String),
    ShadowsBaseMetric(String),
}

impl std::fmt::Display for ExtensionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExtensionError::UnknownSource(s) => write!(
                f,
                "custom_metric source '{s}' is not one of: {}",
                CUSTOM_METRIC_SOURCES.join(", ")
            ),
            ExtensionError::UnknownAggregation(s) => write!(
                f,
                "custom_metric aggregation '{s}' is not one of: {}",
                CUSTOM_METRIC_AGGREGATIONS.join(", ")
            ),
            ExtensionError::UnknownOperator(s) => write!(
                f,
                "custom_alert operator '{s}' is not one of: {}",
                CUSTOM_ALERT_OPERATORS.join(", ")
            ),
            ExtensionError::UnknownMetric(s) => write!(
                f,
                "custom_alert watches '{s}', which is neither a base metric nor a defined \
                 custom_metric"
            ),
            ExtensionError::ShadowsBaseMetric(s) => {
                write!(f, "custom_metric '{s}' redefines a base metric name")
            }
        }
    }
}

impl CustomMetric {
    pub fn validate(&self) -> Result<(), ExtensionError> {
        if metric(&self.name).is_some() {
            return Err(ExtensionError::ShadowsBaseMetric(self.name.clone()));
        }
        if !CUSTOM_METRIC_SOURCES.contains(&self.source.as_str()) {
            return Err(ExtensionError::UnknownSource(self.source.clone()));
        }
        if !CUSTOM_METRIC_AGGREGATIONS.contains(&self.aggregation.as_str()) {
            return Err(ExtensionError::UnknownAggregation(self.aggregation.clone()));
        }
        Ok(())
    }
}

impl CustomAlert {
    pub fn validate(&self, custom: &[CustomMetric]) -> Result<(), ExtensionError> {
        if !CUSTOM_ALERT_OPERATORS.contains(&self.operator.as_str()) {
            return Err(ExtensionError::UnknownOperator(self.operator.clone()));
        }
        let known = metric(&self.metric).is_some() || custom.iter().any(|m| m.name == self.metric);
        if !known {
            return Err(ExtensionError::UnknownMetric(self.metric.clone()));
        }
        Ok(())
    }
}

pub const PER_AGENT_LIMIT: u32 = 10;

pub const PER_DAEMON_LIMIT: u32 = 50;

pub const MIN_INTERVAL_SEC: u32 = 5;

pub const WEAK_COMPLETION_WARNING: &str = "Weak completion criteria. Consider declaring process_exit or items_reached for reliable \
     completion detection.";

pub fn weak_completion_warning(target_type: &str) -> &'static str {
    match target_type {
        "process" => "Weak completion criteria. Consider declaring process_exit for reliable completion \
             detection.",
        "file" => "Weak completion criteria. Consider declaring items_reached or pattern_found for \
             reliable completion detection.",
        "directory" => "Weak completion criteria. file_stalled is the only criterion decided on a \
             directory, so this canary completes when the directory stops changing, which is not \
             always when the job has ended.",
        _ => WEAK_COMPLETION_WARNING,
    }
}

pub const RUNS_UNTIL_KILLED_WARNING: &str = "No completion criterion is decided on an http target, so this canary does not complete on \
     its own: it runs until it is killed.";

pub const CLEAN_ORPHANED_COMMAND: &str = "resolute canary clean --orphaned";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CreateVerdict {
    Ok,
    OkWithWarning(&'static str),
    TooManyForAgent {
        active: u32,
        limit: u32,
    },
    TooManyForDaemon {
        active: u32,
        limit: u32,
    },
    IntervalTooShort {
        requested: u32,
        minimum: u32,
    },
    NoCompletionCriteria,
    UnknownCompletionCriterion(String),
    UnknownMetric(String),
    UnknownAlert(String),
    MalformedCondition(String),
    WrongTargetType {
        metric: String,
        needs: &'static str,
        got: String,
    },
    NoExtractPattern(String),
    NoDeclaredTotal(String),
    NeverDecides(String),
}

impl std::fmt::Display for CreateVerdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CreateVerdict::Ok => write!(f, "ok"),
            CreateVerdict::OkWithWarning(warning) => write!(f, "{warning}"),
            CreateVerdict::TooManyForAgent { active, limit } => write!(
                f,
                "this session already has {active} active \
                 canaries and the limit is {limit}. Kill one before creating another."
            ),
            CreateVerdict::TooManyForDaemon { active, limit } => write!(
                f,
                "the daemon already has {active} active canaries and the limit is {limit}."
            ),
            CreateVerdict::IntervalTooShort { requested, minimum } => write!(
                f,
                "interval_sec {requested} is below the {minimum}s floor; there is no \
                 sub-second polling."
            ),
            CreateVerdict::NoCompletionCriteria => write!(
                f,
                "declare at least one completion criterion, or the canary never finishes \
                 and never surfaces you. One of: {}.",
                COMPLETION_CRITERIA
                    .iter()
                    .map(|c| c.name)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            CreateVerdict::UnknownCompletionCriterion(name) => write!(
                f,
                "`{name}` is not a completion criterion. Use one of: {}.",
                COMPLETION_CRITERIA
                    .iter()
                    .map(|c| c.name)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            CreateVerdict::UnknownMetric(name) => {
                write!(f, "`{name}` is not a metric in the menu.")
            }
            CreateVerdict::UnknownAlert(name) => {
                write!(f, "`{name}` is not an alert condition.")
            }
            CreateVerdict::MalformedCondition(why) | CreateVerdict::NeverDecides(why) => {
                write!(f, "{why}")
            }
            CreateVerdict::WrongTargetType { metric, needs, got } => write!(
                f,
                "metric `{metric}` is computed against a target of type `{needs}` and this \
                 canary watches a `{got}`. It would report nothing on every check."
            ),
            CreateVerdict::NoExtractPattern(name) => write!(
                f,
                "metric `{name}` counts occurrences of a pattern, so this canary needs an \
                 `extract_pattern`."
            ),
            CreateVerdict::NoDeclaredTotal(name) => write!(
                f,
                "metric `{name}` divides by a declared total. Declare the completion \
                 criterion `items_reached=<total>`."
            ),
        }
    }
}

impl CreateVerdict {
    pub fn accepted(&self) -> bool {
        matches!(self, CreateVerdict::Ok | CreateVerdict::OkWithWarning(_))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Declaration {
    pub interval_sec: u32,
    pub metrics: Vec<String>,
    pub alert_conditions: Vec<String>,
    pub completion_criteria: Vec<String>,
    pub target_type: String,
    pub extract_pattern: Option<String>,
}

pub fn check_create(
    declaration: &Declaration,
    active_for_agent: u32,
    active_for_daemon: u32,
    per_agent_limit: u32,
    per_daemon_limit: u32,
    min_interval_sec: u32,
) -> CreateVerdict {
    if active_for_agent >= per_agent_limit {
        return CreateVerdict::TooManyForAgent {
            active: active_for_agent,
            limit: per_agent_limit,
        };
    }
    if active_for_daemon >= per_daemon_limit {
        return CreateVerdict::TooManyForDaemon {
            active: active_for_daemon,
            limit: per_daemon_limit,
        };
    }
    if declaration.interval_sec < min_interval_sec {
        return CreateVerdict::IntervalTooShort {
            requested: declaration.interval_sec,
            minimum: min_interval_sec,
        };
    }

    for name in &declaration.alert_conditions {
        if Condition::bare(name) == NEVER_OFFERED_EXIT_ALERT {
            return CreateVerdict::NeverDecides(
                never_decides("alert condition", NEVER_OFFERED_EXIT_ALERT, &[], "any").unwrap_or_default(),
            );
        }
        if alert(Condition::bare(name)).is_none() {
            return CreateVerdict::UnknownAlert(Condition::bare(name).to_string());
        }
    }
    let alerts = match declaration
        .alert_conditions
        .iter()
        .map(|raw| AlertSpec::parse(raw))
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(alerts) => alerts,
        Err(why) => return CreateVerdict::MalformedCondition(why),
    };

    if declaration.completion_criteria.is_empty() {
        return CreateVerdict::NoCompletionCriteria;
    }
    for name in &declaration.completion_criteria {
        if completion(Condition::bare(name)).is_none() {
            return CreateVerdict::UnknownCompletionCriterion(Condition::bare(name).to_string());
        }
    }
    let criteria = match declaration
        .completion_criteria
        .iter()
        .map(|raw| CompletionSpec::parse(raw))
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(criteria) => criteria,
        Err(why) => return CreateVerdict::MalformedCondition(why),
    };

    let target_type = declaration.target_type.as_str();
    for spec in &alerts {
        if matches!(spec.0.then.as_str(), "ask_owner" | "pause" | "stop") && target_type != "job" {
            return CreateVerdict::NeverDecides("Ask, pause and stop rules control only the creating session's own background job. Choose its job target. See the manual section \"Host measurements and actions\".".into());
        }
        let declared = spec.declared();
        let refused = never_decides("alert condition", declared.name, declared.fires_on(), target_type);
        if let Some(why) = refused.or_else(|| pattern_refused("alert condition", &spec.0)) {
            return CreateVerdict::NeverDecides(why);
        }
    }
    let can_complete = target_type.is_empty()
        || COMPLETION_CRITERIA.iter().any(|c| c.met_on().contains(&target_type));
    for spec in &criteria {
        let declared = spec.declared();
        let mismatch = match can_complete {
            true => never_decides("completion criterion", declared.name, declared.met_on(), target_type),
            false => None,
        };
        if let Some(why) = mismatch.or_else(|| pattern_refused("completion criterion", &spec.0)) {
            return CreateVerdict::NeverDecides(why);
        }
        if declared.name == "process_exit" && spec.0.number.is_some() {
            return CreateVerdict::NeverDecides(
                "completion criterion `process_exit` takes no exit code here: the exit code of \
                 a process this daemon did not start is not readable, so the canary would \
                 complete on any exit, a failure included. Write `process_exit` on its own."
                    .to_string(),
            );
        }
    }

    let total = declared_total(&criteria);
    for name in &declaration.metrics {
        let Some(declared) = metric(name) else {
            return CreateVerdict::UnknownMetric(name.clone());
        };
        if !declaration.target_type.is_empty() && declared.category != MetricCategory::Host && declared.target_type() != declaration.target_type
        {
            return CreateVerdict::WrongTargetType {
                metric: name.clone(),
                needs: declared.target_type(),
                got: declaration.target_type.clone(),
            };
        }
        if declared.needs_pattern() && declaration.extract_pattern.is_none() {
            return CreateVerdict::NoExtractPattern(name.clone());
        }
        if declared.needs_total() && total.is_none() {
            return CreateVerdict::NoDeclaredTotal(name.clone());
        }
    }

    for spec in &alerts {
        if spec.declared().uses_extract_pattern() && declaration.extract_pattern.is_none() {
            return CreateVerdict::NoExtractPattern(spec.name().to_string());
        }
    }

    if !can_complete {
        return CreateVerdict::OkWithWarning(RUNS_UNTIL_KILLED_WARNING);
    }

    let only_weak = criteria.iter().all(|c| c.declared().weak);
    if only_weak {
        return CreateVerdict::OkWithWarning(weak_completion_warning(target_type));
    }

    CreateVerdict::Ok
}

pub fn canary_dir(layout: &crate::storage::Layout, canary_id: &str) -> std::path::PathBuf {
    layout.canaries().join(canary_id)
}

pub fn state_file(layout: &crate::storage::Layout, canary_id: &str) -> std::path::PathBuf {
    canary_dir(layout, canary_id).join("state.json")
}

pub fn reports_file(layout: &crate::storage::Layout, canary_id: &str) -> std::path::PathBuf {
    canary_dir(layout, canary_id).join("reports.jsonl")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn declaration(completion: &[&str]) -> Declaration {
        Declaration {
            interval_sec: MIN_INTERVAL_SEC,
            metrics: vec!["alive".into()],
            alert_conditions: vec!["process_dead".into()],
            completion_criteria: completion.iter().map(|s| s.to_string()).collect(),
            target_type: "process".into(),
            extract_pattern: None,
        }
    }

    fn check(d: &Declaration) -> CreateVerdict {
        check_create(d, 0, 0, PER_AGENT_LIMIT, PER_DAEMON_LIMIT, MIN_INTERVAL_SEC)
    }

    #[test]
    fn a_condition_that_could_never_decide_is_refused_at_create() {
        let with = |target_type: &str, alerts: &[&str], completion: &[&str]| {
            check(&Declaration {
                interval_sec: MIN_INTERVAL_SEC,
                metrics: Vec::new(),
                alert_conditions: alerts.iter().map(|s| s.to_string()).collect(),
                completion_criteria: completion.iter().map(|s| s.to_string()).collect(),
                target_type: target_type.into(),
                extract_pattern: Some("done".into()),
            })
        };
        for (target_type, alerts, completion, says) in [
            ("process", &["no_output_for_sec=60"][..], &["process_exit"][..], "`no_output_for_sec` is decided on a target of type `file` or `directory`"),
            ("process", &["rate_zero"][..], &["process_exit"][..], "`rate_zero` is decided on a target of type `file`"),
            ("file", &["http_error"][..], &["file_stalled=3"][..], "`http_error` is decided on a target of type `http`"),
            ("process", &["process_error"][..], &["process_exit"][..], "`process_error` can never be met"),
            ("file", &[][..], &["process_exit"][..], "`process_exit` is decided on a target of type `process`"),
            ("process", &[][..], &["process_exit=0"][..], "`process_exit` takes no exit code here"),
            ("file", &["error_pattern=Traceback ("][..], &["file_stalled=3"][..], "`Traceback (`, which is not a valid regex"),
            ("file", &[][..], &["pattern_found=done ["][..], "`done [`, which is not a valid regex"),
        ] {
            let verdict = with(target_type, alerts, completion);
            assert!(
                matches!(verdict, CreateVerdict::NeverDecides(_)) && verdict.to_string().contains(says),
                "{alerts:?} / {completion:?} on a {target_type} canary was not refused as one that never decides: {verdict}"
            );
        }
        for (target_type, alerts, completion) in [
            ("process", &["process_dead", "disk_full=90", "target_gone"][..], &["process_exit"][..]),
            ("file", &["no_output_for_sec=60", "rate_zero", "error_pattern=Traceback", "pattern_absent_too_long=3"][..], &["items_reached=10", "pattern_found=done"][..]),
            ("directory", &["no_output_for_sec=60", "dir_oversized=100"][..], &["file_stalled=3"][..]),
            ("http", &["http_error", "connection_lost"][..], &["file_stalled=3"][..]),
        ] {
            let verdict = with(target_type, alerts, completion);
            assert!(!matches!(verdict, CreateVerdict::NeverDecides(_)), "the control failed: {alerts:?} / {completion:?} on a {target_type} canary was refused: {verdict}");
        }
        assert_eq!(with("http", &["http_error"], &["file_stalled=3"]), CreateVerdict::OkWithWarning(RUNS_UNTIL_KILLED_WARNING));
        assert!(alert("process_error").is_none(), "an alert that can never fire is still offered in the menu");
    }

    #[test]
    fn the_metric_menu_is_thirty_across_six_categories() {
        assert_eq!(METRICS.len(), 30);

        let count = |c: MetricCategory| METRICS.iter().filter(|m| m.category == c).count();
        let per_category = [
            (MetricCategory::Host, 5),
            (MetricCategory::Process, 5),
            (MetricCategory::File, 6),
            (MetricCategory::Throughput, 7),
            (MetricCategory::NetworkHealth, 4),
            (MetricCategory::Directory, 3),
        ];
        for (category, expected) in per_category {
            assert_eq!(count(category), expected, "{category:?}");
        }
        assert_eq!(
            per_category.iter().map(|(_, n)| n).sum::<usize>(),
            METRICS.len()
        );
    }

    #[test]
    fn the_alert_enumeration_is_twenty_six_across_six_categories() {
        assert_eq!(ALERTS.len(), 26);

        let count = |c: AlertCategory| ALERTS.iter().filter(|a| a.category == c).count();
        let per_category = [
            (AlertCategory::StateChange, 5),
            (AlertCategory::Throughput, 5),
            (AlertCategory::Pattern, 3),
            (AlertCategory::Health, 4),
            (AlertCategory::Resource, 7),
            (AlertCategory::Completion, 2),
        ];
        for (category, expected) in per_category {
            assert_eq!(count(category), expected, "{category:?}");
        }
        assert_eq!(
            per_category.iter().map(|(_, n)| n).sum::<usize>(),
            ALERTS.len()
        );
    }

    #[test]
    fn no_metric_or_alert_name_is_repeated() {
        let names: BTreeSet<&str> = METRICS.iter().map(|m| m.name).collect();
        assert_eq!(names.len(), METRICS.len());
        let names: BTreeSet<&str> = ALERTS.iter().map(|a| a.name).collect();
        assert_eq!(names.len(), ALERTS.len());
    }

    #[test]
    fn tail_lines_is_context_not_a_computed_metric() {
        assert_eq!(metric("tail_lines").unwrap().ty, MetricTy::Context);
        assert_eq!(
            METRICS.iter().filter(|m| m.ty == MetricTy::Context).count(),
            1,
            "it is the only one"
        );
    }

    #[test]
    fn the_completion_criteria_are_four_with_one_marked_weak() {
        assert_eq!(COMPLETION_CRITERIA.len(), 4);
        assert!(completion("file_stalled").unwrap().weak);
        for name in ["process_exit", "items_reached", "pattern_found"] {
            assert!(!completion(name).unwrap().weak, "{name}");
        }
    }

    #[test]
    fn pattern_found_and_file_stalled_are_both_alerts_and_completion_criteria() {
        for name in ["pattern_found", "file_stalled"] {
            assert!(alert(name).is_some(), "{name} is an alert");
            assert!(
                completion(name).is_some(),
                "{name} is a completion criterion"
            );
        }
        assert!(alert("process_exit").is_none(), "not an alert");
        assert!(completion("process_dead").is_none(), "not a criterion");
    }

    #[test]
    fn the_limits_are_the_declared_numbers() {
        assert_eq!(PER_AGENT_LIMIT, 10);
        assert_eq!(PER_DAEMON_LIMIT, 50);
        assert_eq!(MIN_INTERVAL_SEC, 5);
    }

    #[test]
    fn an_agent_at_its_ceiling_cannot_create_another() {
        let d = declaration(&["process_exit"]);
        let v = check_create(
            &d,
            10,
            0,
            PER_AGENT_LIMIT,
            PER_DAEMON_LIMIT,
            MIN_INTERVAL_SEC,
        );
        assert_eq!(
            v,
            CreateVerdict::TooManyForAgent {
                active: 10,
                limit: 10
            }
        );
        assert!(!v.accepted());
    }

    #[test]
    fn the_daemon_ceiling_holds_even_when_the_agent_has_room() {
        let d = declaration(&["process_exit"]);
        let v = check_create(
            &d,
            0,
            50,
            PER_AGENT_LIMIT,
            PER_DAEMON_LIMIT,
            MIN_INTERVAL_SEC,
        );
        assert_eq!(
            v,
            CreateVerdict::TooManyForDaemon {
                active: 50,
                limit: 50
            }
        );
    }

    #[test]
    fn there_is_no_sub_second_polling() {
        let mut d = declaration(&["process_exit"]);
        d.interval_sec = 1;
        assert_eq!(
            check(&d),
            CreateVerdict::IntervalTooShort {
                requested: 1,
                minimum: 5
            }
        );
        d.interval_sec = MIN_INTERVAL_SEC;
        assert!(check(&d).accepted());
    }

    #[test]
    fn a_canary_must_declare_how_it_ends() {
        let d = declaration(&[]);
        assert_eq!(check(&d), CreateVerdict::NoCompletionCriteria);
    }

    #[test]
    fn the_weak_criterion_alone_is_accepted_but_said_out_loud() {
        let mut d = declaration(&["file_stalled=3"]);
        (d.target_type, d.metrics, d.alert_conditions) = ("file".into(), Vec::new(), Vec::new());
        let v = check(&d);
        assert_eq!(v, CreateVerdict::OkWithWarning(weak_completion_warning("file")));
        assert!(v.accepted(), "a warning is not a refusal");
        assert!(WEAK_COMPLETION_WARNING.contains("process_exit"));
        assert!(WEAK_COMPLETION_WARNING.contains("items_reached"));
        for target_type in ["process", "file", "directory"] {
            let suggested: Vec<&str> = COMPLETION_CRITERIA
                .iter()
                .filter(|c| weak_completion_warning(target_type).contains(c.name))
                .map(|c| c.name)
                .collect();
            assert!(!suggested.is_empty(), "the {target_type} warning names nothing");
            for name in suggested {
                let criterion = completion(name).unwrap();
                assert!(criterion.met_on().contains(&target_type), "the warning for a {target_type} canary suggests `{name}`, which is refused on one");
            }
        }
    }

    #[test]
    fn the_weak_criterion_alongside_a_strong_one_warns_about_nothing() {
        let mut d = declaration(&["file_stalled=3", "items_reached=10"]);
        (d.target_type, d.metrics, d.alert_conditions) = ("file".into(), Vec::new(), Vec::new());
        let v = check(&d);
        assert_eq!(v, CreateVerdict::Ok);
    }

    #[test]
    fn a_metric_or_alert_outside_the_menu_is_refused() {
        let mut d = declaration(&["process_exit"]);
        d.metrics = vec!["vibes".into()];
        assert_eq!(check(&d), CreateVerdict::UnknownMetric("vibes".into()));

        let mut d = declaration(&["process_exit"]);
        d.alert_conditions = vec!["it_feels_wrong".into()];
        assert_eq!(
            check(&d),
            CreateVerdict::UnknownAlert("it_feels_wrong".into())
        );

        let d = declaration(&["eventually"]);
        assert_eq!(
            check(&d),
            CreateVerdict::UnknownCompletionCriterion("eventually".into())
        );
    }

    #[test]
    fn a_full_agent_is_told_it_is_full_not_sent_to_fix_a_typo() {
        let mut d = declaration(&["process_exit"]);
        d.metrics = vec!["vibes".into()];
        let v = check_create(
            &d,
            10,
            0,
            PER_AGENT_LIMIT,
            PER_DAEMON_LIMIT,
            MIN_INTERVAL_SEC,
        );
        assert!(matches!(v, CreateVerdict::TooManyForAgent { .. }));
    }

    fn custom_metric() -> CustomMetric {
        CustomMetric {
            name: "documents_processed".into(),
            source: "file".into(),
            target: "/path/to/output.log".into(),
            pattern: Some(r"Document \d+ complete".into()),
            aggregation: "count".into(),
            window: Some(10),
        }
    }

    fn custom_alert() -> CustomAlert {
        CustomAlert {
            name: "throughput_collapse".into(),
            metric: "rate".into(),
            operator: "lt".into(),
            threshold: 5.0,
            consecutive: Some(3),
        }
    }

    #[test]
    fn the_shipped_metric_examples_validate() {
        custom_metric()
            .validate()
            .expect("the [[custom_metric]] example");
        custom_alert()
            .validate(&[custom_metric()])
            .expect("the [[custom_alert]] example");
    }

    #[test]
    fn an_alert_can_watch_a_custom_metric() {
        let mut a = custom_alert();
        a.metric = "documents_processed".into();
        a.validate(&[custom_metric()]).expect("a custom metric");
    }

    #[test]
    fn an_alert_on_a_metric_nobody_computes_is_refused() {
        let mut a = custom_alert();
        a.metric = "documents_processed".into();
        assert_eq!(
            a.validate(&[]),
            Err(ExtensionError::UnknownMetric("documents_processed".into()))
        );
    }

    #[test]
    fn a_custom_metric_cannot_shadow_a_base_one() {
        let mut m = custom_metric();
        m.name = "rate".into();
        assert_eq!(
            m.validate(),
            Err(ExtensionError::ShadowsBaseMetric("rate".into()))
        );
    }

    #[test]
    fn the_extension_fields_are_closed_vocabularies() {
        let mut m = custom_metric();
        m.source = "shell".into();
        assert_eq!(
            m.validate(),
            Err(ExtensionError::UnknownSource("shell".into()))
        );

        let mut m = custom_metric();
        m.aggregation = "eval".into();
        assert_eq!(
            m.validate(),
            Err(ExtensionError::UnknownAggregation("eval".into()))
        );

        let mut a = custom_alert();
        a.operator = "matches".into();
        assert_eq!(
            a.validate(&[custom_metric()]),
            Err(ExtensionError::UnknownOperator("matches".into()))
        );
    }

    #[test]
    fn every_refusal_says_what_would_have_been_valid() {
        let m = CustomMetric {
            source: "shell".into(),
            ..custom_metric()
        };
        let message = m.validate().unwrap_err().to_string();
        for valid in CUSTOM_METRIC_SOURCES {
            assert!(message.contains(valid), "{message}");
        }
    }

    #[test]
    fn the_action_and_target_vocabularies_are_the_declared_lists() {
        assert_eq!(
            ACTIONS,
            &["create", "list", "poll", "kill", "update", "clear"]
        );
        assert_eq!(TARGET_TYPES, &["process", "file", "directory", "http", "job"]);
        assert_eq!(REPORT_TO, &["session"]);
        assert_eq!(REPORT_TO_DEFAULT, "session");
        assert!(REPORT_TO.contains(&REPORT_TO_DEFAULT));
    }

    #[test]
    fn every_canary_action_has_a_declared_action_class() {
        for action in ACTIONS {
            assert!(
                crate::tools::action_class("Canary", Some(action)).is_some(),
                "{action}"
            );
        }
    }

    #[test]
    fn the_four_lifecycle_events_are_in_the_event_schema() {
        for name in EVENTS {
            assert!(
                crate::events::lookup(name).is_some(),
                "{name} missing from the event schema"
            );
        }
    }

    #[test]
    fn a_canary_lives_under_the_declared_tools_directory() {
        let layout = crate::storage::Layout::at(std::path::Path::new("/tmp/resolute-test"));
        let dir = canary_dir(&layout, "c-0001");
        assert!(dir.ends_with("tools/canary/c-0001"), "{}", dir.display());
        assert!(state_file(&layout, "c-0001").ends_with("state.json"));
        assert!(reports_file(&layout, "c-0001").ends_with("reports.jsonl"));
    }

    #[test]
    fn the_operator_backstop_is_named() {
        assert_eq!(CLEAN_ORPHANED_COMMAND, "resolute canary clean --orphaned");
    }
}

#[cfg(test)]
mod finite_threshold_tests {
    use super::*;

    const NOT_A_NUMBER: &[&str] = &["nan", "NaN", "inf", "-inf", "infinity"];

    #[test]
    fn a_threshold_that_is_not_a_finite_number_is_refused_where_it_is_written() {
        for spelling in NOT_A_NUMBER {
            let refused = AlertSpec::parse(&format!("rate_below={spelling}"))
                .expect_err("a threshold every comparison answers the same way was taken");
            assert!(
                refused.contains("finite"),
                "the refusal does not say a threshold has to be a finite number: \
                 {refused}"
            );
            assert!(
                refused.contains(spelling),
                "the refusal does not name what was written: {refused}"
            );
        }
    }

    #[test]
    fn a_threshold_that_is_a_number_is_taken() {
        let taken = AlertSpec::parse("rate_below=0.5").expect("a real threshold is refused");
        assert_eq!(taken.0.number, Some(0.5));
    }
}

pub(crate) fn alert_detail(payload: &serde_json::Map<String, serde_json::Value>) -> String {
    let text = |key: &str| payload.get(key).and_then(serde_json::Value::as_str).unwrap_or_default();
    let value = text("alert_value");
    let threshold = text("threshold");
    let threshold = threshold.rsplit_once('=').map_or(threshold, |(_, number)| number);
    let mut detail = match text("alert") {
        "cannot_be_sampled" | "may_arrive_again" => value.to_string(),
        alert => {
            let description = self::alert(alert).map_or(alert, |known| known.describe);
            let number = if threshold.is_empty() { "the configured number of" } else { threshold };
            let mut parts = vec![description.replace("N ", &format!("{number} "))];
            if !threshold.is_empty() { parts.push(format!("set threshold {threshold}")); }
            if !value.is_empty() { parts.push(value.to_string()); }
            parts.join("; ")
        }
    };
    if !text("fired_at").is_empty() { detail.push_str(&format!("; fired at {}", text("fired_at"))); }
    if !value.contains("runtime_sec=") && let Some(runtime) = payload.get("runtime_sec").and_then(serde_json::Value::as_u64) {
        detail.push_str(&format!("; runtime_sec={runtime} then"));
    }
    if !text("action_note").is_empty() { detail.push_str(&format!("\nAction: {}", text("action_note"))); }
    detail
}
