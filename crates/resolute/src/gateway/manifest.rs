use crate::gateway::{AdapterCapabilities, AdapterId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstructionTier {
    Low,
    Medium,
    High,
}

pub const ALL_TIERS: [InstructionTier; 3] = [
    InstructionTier::Low,
    InstructionTier::Medium,
    InstructionTier::High,
];

impl InstructionTier {
    pub fn as_str(self) -> &'static str {
        match self {
            InstructionTier::Low => "low",
            InstructionTier::Medium => "medium",
            InstructionTier::High => "high",
        }
    }

    pub fn parse(raw: &str) -> Option<InstructionTier> {
        ALL_TIERS.into_iter().find(|tier| tier.as_str() == raw)
    }

    pub fn accepted() -> String {
        ALL_TIERS
            .iter()
            .map(|tier| tier.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub fn render_profile(self) -> &'static str {
        match self {
            InstructionTier::Low => "simplified",
            InstructionTier::Medium => "standard",
            InstructionTier::High => "full",
        }
    }
}

pub fn tier_override_warning(model: &str, from: InstructionTier, to: InstructionTier) -> String {
    format!(
        "Instruction tier overridden from `{}` to `{}` for `{model}`. Mode text will \
         be rendered at {} profile. If the model cannot handle it, performance may \
         degrade.",
        from.as_str(),
        to.as_str(),
        to.render_profile()
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddedBy {
    Wizard,
    Manual,
    Import,
}

impl AddedBy {
    pub fn as_str(self) -> &'static str {
        match self {
            AddedBy::Wizard => "wizard",
            AddedBy::Manual => "manual",
            AddedBy::Import => "import",
        }
    }

    pub fn parse(raw: &str) -> Option<AddedBy> {
        Some(match raw {
            "wizard" => AddedBy::Wizard,
            "manual" => AddedBy::Manual,
            "import" => AddedBy::Import,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sampling {
    pub temperature: Option<f64>,
    pub max_tokens: Option<u32>,
    pub top_p: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fallback {
    pub chain: Vec<String>,
    pub retry_before_fallback: bool,
    pub max_retries: u32,
}

impl Default for Fallback {
    fn default() -> Fallback {
        Fallback {
            chain: Vec::new(),
            retry_before_fallback: true,
            max_retries: 3,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub backend: String,
    pub license_class: String,
    pub added_at: Option<String>,
    pub added_by: Option<AddedBy>,
    pub config_key: String,
    pub sampling: Sampling,
    pub window: u32,
    pub oversized_threshold: Option<u32>,
    pub ingestion_stub_bytes: Option<usize>,
    pub pruning_threshold: Option<f64>,
    pub compaction_threshold: Option<f64>,
    pub tool_calls: Option<bool>,
    pub vision: Option<bool>,
    pub instruction_tier: InstructionTier,
    pub fallback: Fallback,
    pub unknown_fields: Vec<String>,
}

impl Manifest {
    pub fn effective_oversized_threshold(&self) -> u32 {
        self.oversized_threshold.unwrap_or(self.window / 16)
    }

    pub fn effective_ingestion_stub_bytes(&self) -> usize {
        self.ingestion_stub_bytes
            .unwrap_or(crate::context::prune::DEFAULT_INGESTION_STUB_BYTES)
    }

    pub fn effective_thresholds(&self) -> (f64, f64) {
        let prune = self
            .pruning_threshold
            .unwrap_or(crate::context::prune::DEFAULT_PRUNE_FRACTION);
        let compact = self
            .compaction_threshold
            .unwrap_or(crate::context::prune::DEFAULT_COMPACT_FRACTION);
        if prune < compact {
            (prune, compact)
        } else {
            (
                crate::context::prune::DEFAULT_PRUNE_FRACTION,
                crate::context::prune::DEFAULT_COMPACT_FRACTION,
            )
        }
    }

    pub fn effective_capabilities(&self, backend: &AdapterCapabilities) -> AdapterCapabilities {
        AdapterCapabilities {
            tool_calls: self.tool_calls.unwrap_or(backend.tool_calls),
            vision: self.vision.unwrap_or(backend.vision),
            ..*backend
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestError {
    MissingField { dir: String, field: &'static str },
    Malformed { dir: String, reason: String },
    BadInstructionTier { dir: String, found: String },
    UnknownBackend { id: String, backend: String },
    UnconfiguredProvider { id: String, config_key: String },
    WrongType { dir: String, field: String, expected: &'static str },
}

const REQUIRED_IN_A_MODEL: &[&str] = &[
    "model.id",
    "model.name",
    "model.backend",
    "model.license_class",
    "connection.config_key",
    "context.window",
    "capabilities.instruction_tier",
];

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let said = match self {
            ManifestError::MissingField { dir, field } => format!(
                "Model manifest `{dir}` missing required field `{field}`. A model manifest needs \
                 {}. Model not loaded.",
                REQUIRED_IN_A_MODEL.join(", ")
            ),
            ManifestError::WrongType { dir, field, expected } => format!(
                "Model manifest `{dir}` has `{field}` that is not {expected}. Model not loaded."
            ),
            ManifestError::Malformed { dir, reason } => format!(
                "Model manifest `{dir}` is not valid TOML: {reason}. Model not loaded."
            ),
            ManifestError::BadInstructionTier { dir, found } => format!(
                "Model manifest `{dir}` has instruction_tier `{found}`; expected low, \
                 medium or high. Model not loaded."
            ),
            ManifestError::UnknownBackend { id, backend } => format!(
                "Model `{id}` names backend `{backend}`, which is not an available \
                 adapter. Model not loaded."
            ),
            ManifestError::UnconfiguredProvider { id, config_key } => format!(
                "Model `{id}` references provider `{config_key}` which is not \
                 configured. Add it to config or run `resolute setup`."
            ),
        };
        f.write_str(&crate::cli::ui::sanitize::for_display(&said))
    }
}

impl std::error::Error for ManifestError {}

pub const MAX_RETRY_CEILING: i64 = 100;

const A_COUNT_A_MODEL_TAKES: &str = "a whole number from 0 to 4294967295";

const A_WINDOW_A_MODEL_TAKES: &str = "a whole number from 1 to 4294967295";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestWarning {
    UnknownField {
        dir: String,
        field: String,
    },
    OutOfRange {
        dir: String,
        field: String,
        given: i64,
        used: u32,
    },
    LicenseClassOverridden {
        id: String,
        manifest: String,
        registry: String,
    },
    NotUsed {
        dir: String,
        field: String,
        said: String,
    },
}

impl std::fmt::Display for ManifestWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ManifestWarning::UnknownField { dir, field } => write!(
                f,
                "Model manifest `{dir}` has unknown field `{field}`. Ignoring it."
            ),
            ManifestWarning::OutOfRange {
                dir,
                field,
                given,
                used,
            } => write!(
                f,
                "Model manifest `{dir}` sets `{field}` to {given}, outside 0 to {MAX_RETRY_CEILING}. \
                 Using {used}."
            ),
            ManifestWarning::LicenseClassOverridden {
                id,
                manifest,
                registry,
            } => write!(
                f,
                "Model `{id}` declares license_class `{manifest}` but the license list built \
                 into Resolute assigns `{registry}`. Using the list's value."
            ),
            ManifestWarning::NotUsed { dir, field, said } => write!(
                f,
                "Model manifest `{dir}` has `{field}` {said}, so it was not used."
            ),
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Text,
    Count,
    Number,
    Switch,
}

impl Kind {
    fn named(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Count => "a whole number",
            Kind::Number => "a number",
            Kind::Switch => "true or false",
        }
    }
}

const REQUIRED_FIELDS: &[&str] = &[
    "model.id",
    "model.name",
    "model.backend",
    "model.license_class",
    "connection.config_key",
    "context.window",
    "capabilities.instruction_tier",
];

const TYPED_FIELDS: &[(&str, &str, Kind)] = &[
    ("model", "id", Kind::Text),
    ("model", "name", Kind::Text),
    ("model", "backend", Kind::Text),
    ("model", "license_class", Kind::Text),
    ("model", "description", Kind::Text),
    ("model", "added_at", Kind::Text),
    ("model", "added_by", Kind::Text),
    ("connection", "config_key", Kind::Text),
    ("context", "window", Kind::Count),
    ("context", "oversized_threshold", Kind::Count),
    ("context", "ingestion_stub_bytes", Kind::Count),
    ("context", "pruning_threshold", Kind::Number),
    ("context", "compaction_threshold", Kind::Number),
    ("capabilities", "instruction_tier", Kind::Text),
    ("capabilities", "tool_calls", Kind::Switch),
    ("capabilities", "vision", Kind::Switch),
    ("sampling", "temperature", Kind::Number),
    ("sampling", "max_tokens", Kind::Count),
    ("sampling", "top_p", Kind::Number),
    ("fallback", "retry_before_fallback", Kind::Switch),
    ("fallback", "max_retries", Kind::Count),
];

const KNOWN_TABLES: &[&str] = &[
    "model",
    "connection",
    "sampling",
    "context",
    "capabilities",
    "fallback",
];

const KNOWN_FIELDS: &[(&str, &[&str])] = &[
    (
        "model",
        &[
            "id",
            "name",
            "description",
            "backend",
            "license_class",
            "added_at",
            "added_by",
        ],
    ),
    ("connection", &["config_key"]),
    ("sampling", &["temperature", "max_tokens", "top_p"]),
    (
        "context",
        &[
            "window",
            "oversized_threshold",
            "ingestion_stub_bytes",
            "pruning_threshold",
            "compaction_threshold",
        ],
    ),
    (
        "capabilities",
        &["tool_calls", "vision", "instruction_tier"],
    ),
    (
        "fallback",
        &["chain", "retry_before_fallback", "max_retries"],
    ),
];

pub fn parse(dir: &str, body: &str) -> Result<(Manifest, Vec<ManifestWarning>), ManifestError> {
    let doc: toml_edit::DocumentMut = body.parse().map_err(|err| ManifestError::Malformed {
        dir: dir.to_string(),
        reason: format!("{err}"),
    })?;

    let mut warnings = Vec::new();
    let mut unknown_fields = Vec::new();

    for (table, _) in doc.as_table().iter() {
        if !KNOWN_TABLES.contains(&table) {
            unknown_fields.push(table.to_string());
            warnings.push(ManifestWarning::UnknownField {
                dir: dir.to_string(),
                field: table.to_string(),
            });
        }
    }
    for (table, fields) in KNOWN_FIELDS {
        if let Some(t) = doc.get(table).and_then(|i| i.as_table()) {
            for (key, _) in t.iter() {
                if !fields.contains(&key) {
                    let path = format!("{table}.{key}");
                    unknown_fields.push(path.clone());
                    warnings.push(ManifestWarning::UnknownField {
                        dir: dir.to_string(),
                        field: path,
                    });
                }
            }
        }
    }

    for (table, key, kind) in TYPED_FIELDS {
        let Some(value) = doc.get(table).and_then(|t| t.get(key)) else {
            continue;
        };
        let fits = match kind {
            Kind::Text => value.as_str().is_some(),
            Kind::Count => value.as_integer().is_some(),
            Kind::Number => value.as_float().is_some() || value.as_integer().is_some(),
            Kind::Switch => value.as_bool().is_some(),
        };
        if fits {
            continue;
        }
        let field = format!("{table}.{key}");
        if REQUIRED_FIELDS.contains(&field.as_str()) {
            return Err(ManifestError::WrongType {
                dir: dir.to_string(),
                field,
                expected: kind.named(),
            });
        }
        warnings.push(ManifestWarning::NotUsed {
            dir: dir.to_string(),
            field,
            said: format!("that is not {}", kind.named()),
        });
    }
    for key in ["pruning_threshold", "compaction_threshold"] {
        let value = doc
            .get("context")
            .and_then(|t| t.get(key))
            .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|n| n as f64)));
        if let Some(value) = value.filter(|v| !(*v > 0.0 && *v <= 1.0)) {
            warnings.push(ManifestWarning::NotUsed {
                dir: dir.to_string(),
                field: format!("context.{key}"),
                said: format!("set to {value}, outside above 0 and at most 1"),
            });
        }
    }
    if let Some(given) = doc
        .get("context")
        .and_then(|t| t.get("ingestion_stub_bytes"))
        .and_then(|v| v.as_integer())
        .filter(|n| *n <= 0)
    {
        warnings.push(ManifestWarning::NotUsed {
            dir: dir.to_string(),
            field: "context.ingestion_stub_bytes".to_string(),
            said: format!("set to {given}, which is not a size"),
        });
    }
    if let Some(chain) = doc.get("fallback").and_then(|t| t.get("chain")) {
        match chain.as_array() {
            None => warnings.push(ManifestWarning::NotUsed {
                dir: dir.to_string(),
                field: "fallback.chain".to_string(),
                said: "that is not a list of model ids".to_string(),
            }),
            Some(entries) => {
                for entry in entries.iter().filter(|entry| entry.as_str().is_none()) {
                    warnings.push(ManifestWarning::NotUsed {
                        dir: dir.to_string(),
                        field: "fallback.chain".to_string(),
                        said: format!("an entry `{}` that is not a model id", entry.to_string().trim()),
                    });
                }
            }
        }
    }

    let s = |table: &str, key: &str| -> Option<String> {
        doc.get(table)?.get(key)?.as_str().map(|v| v.to_string())
    };
    let i = |table: &str, key: &str| -> Option<i64> { doc.get(table)?.get(key)?.as_integer() };
    let f = |table: &str, key: &str| -> Option<f64> {
        doc.get(table)?
            .get(key)
            .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|n| n as f64)))
    };
    let b = |table: &str, key: &str| -> Option<bool> { doc.get(table)?.get(key)?.as_bool() };

    let require = |value: Option<String>, field: &'static str| {
        value.ok_or(ManifestError::MissingField {
            dir: dir.to_string(),
            field,
        })
    };

    let id = require(s("model", "id"), "model.id")?;
    let name = require(s("model", "name"), "model.name")?;
    let backend = require(s("model", "backend"), "model.backend")?;
    let license_class = require(s("model", "license_class"), "model.license_class")?;
    let config_key = require(s("connection", "config_key"), "connection.config_key")?;

    let window = i("context", "window").ok_or(ManifestError::MissingField {
        dir: dir.to_string(),
        field: "context.window",
    })?;
    let window = u32::try_from(window).ok().filter(|tokens| *tokens > 0).ok_or_else(|| ManifestError::WrongType {
        dir: dir.to_string(),
        field: "context.window".to_string(),
        expected: A_WINDOW_A_MODEL_TAKES,
    })?;
    let mut count = |table: &str, key: &str| -> Option<u32> {
        let given = i(table, key)?;
        u32::try_from(given)
            .map_err(|_| {
                warnings.push(ManifestWarning::NotUsed {
                    dir: dir.to_string(),
                    field: format!("{table}.{key}"),
                    said: format!("set to {given}, which is not {A_COUNT_A_MODEL_TAKES}"),
                })
            })
            .ok()
    };
    let max_tokens = count("sampling", "max_tokens");
    let oversized_threshold = count("context", "oversized_threshold");

    let tier_raw = require(
        s("capabilities", "instruction_tier"),
        "capabilities.instruction_tier",
    )?;
    let instruction_tier =
        InstructionTier::parse(&tier_raw).ok_or(ManifestError::BadInstructionTier {
            dir: dir.to_string(),
            found: tier_raw.clone(),
        })?;

    let chain = doc
        .get("fallback")
        .and_then(|t| t.get("chain"))
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let defaults = Fallback::default();
    Ok((
        Manifest {
            id,
            name,
            description: s("model", "description"),
            backend,
            license_class,
            added_at: s("model", "added_at"),
            added_by: s("model", "added_by").and_then(|v| AddedBy::parse(&v)),
            config_key,
            sampling: Sampling {
                temperature: f("sampling", "temperature"),
                max_tokens,
                top_p: f("sampling", "top_p"),
            },
            window,
            oversized_threshold,
            ingestion_stub_bytes: i("context", "ingestion_stub_bytes")
                .filter(|n| *n > 0)
                .map(|n| n as usize),
            pruning_threshold: f("context", "pruning_threshold").filter(|v| *v > 0.0 && *v <= 1.0),
            compaction_threshold: f("context", "compaction_threshold")
                .filter(|v| *v > 0.0 && *v <= 1.0),
            tool_calls: b("capabilities", "tool_calls"),
            vision: b("capabilities", "vision"),
            instruction_tier,
            fallback: Fallback {
                chain,
                retry_before_fallback: b("fallback", "retry_before_fallback")
                    .unwrap_or(defaults.retry_before_fallback),
                max_retries: match i("fallback", "max_retries") {
                    None => defaults.max_retries,
                    Some(n) if (0..=MAX_RETRY_CEILING).contains(&n) => n as u32,
                    Some(given) => {
                        warnings.push(ManifestWarning::OutOfRange {
                            dir: dir.to_string(),
                            field: "fallback.max_retries".to_string(),
                            given,
                            used: defaults.max_retries,
                        });
                        defaults.max_retries
                    }
                },
            },
            unknown_fields,
        },
        warnings,
    ))
}

pub fn validate_references(
    manifest: &Manifest,
    available_adapters: &[&str],
    configured_providers: &[&str],
) -> Result<(), ManifestError> {
    if !available_adapters.contains(&manifest.backend.as_str()) {
        return Err(ManifestError::UnknownBackend {
            id: manifest.id.clone(),
            backend: manifest.backend.clone(),
        });
    }
    if !configured_providers.contains(&manifest.config_key.as_str()) {
        return Err(ManifestError::UnconfiguredProvider {
            id: manifest.id.clone(),
            config_key: manifest.config_key.clone(),
        });
    }
    Ok(())
}

pub fn reconcile_license_class(
    manifest: &mut Manifest,
    registry_class: Option<&str>,
) -> Option<ManifestWarning> {
    let registry_class = registry_class?;
    if manifest.license_class == registry_class {
        return None;
    }
    let warning = ManifestWarning::LicenseClassOverridden {
        id: manifest.id.clone(),
        manifest: manifest.license_class.clone(),
        registry: registry_class.to_string(),
    };
    manifest.license_class = registry_class.to_string();
    Some(warning)
}

pub fn adapter_id(manifest: &Manifest) -> Option<AdapterId> {
    AdapterId::parse(&manifest.backend)
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_value_of_the_wrong_kind_is_named_rather_than_read_as_absent() {
        let (_, quiet) = parse("m", MINIMAL).expect("the control manifest parses");
        assert!(
            !quiet.iter().any(|w| matches!(w, ManifestWarning::NotUsed { .. })),
            "the control manifest drew a warning: {quiet:?}"
        );

        let refused = parse("m", &MINIMAL.replace("window = 32768", "window = \"32k\"")).unwrap_err();
        assert!(
            matches!(&refused, ManifestError::WrongType { field, .. } if field == "context.window"),
            "a window written as text was reported as {refused}"
        );

        let body = format!(
            "{}[fallback]\nchain = [\"a/b\", 3]\n",
            MINIMAL
                .replace("instruction_tier = \"medium\"", "instruction_tier = \"medium\"\ntool_calls = \"yes\"")
                .replace("window = 32768", "window = 32768\npruning_threshold = 1.5")
        );
        let (manifest, warnings) = parse("m", &body).expect("the manifest parses");
        let said = warnings.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
        assert!(said.contains("`capabilities.tool_calls` that is not true or false"), "{said}");
        assert!(said.contains("`context.pruning_threshold` set to 1.5"), "{said}");
        assert!(said.contains("`fallback.chain` an entry `3`"), "{said}");
        assert_eq!(manifest.fallback.chain, vec!["a/b".to_string()]);

        for (table, fields) in KNOWN_FIELDS {
            for key in fields.iter().filter(|key| **key != "chain") {
                assert!(
                    TYPED_FIELDS.iter().any(|(t, k, _)| t == table && k == key),
                    "`{table}.{key}` is read and its kind is not checked"
                );
            }
        }
    }

    #[test]
    fn a_window_of_zero_is_refused_as_no_window() {
        assert!(parse("m", MINIMAL).is_ok(), "the control failed: the minimal manifest does not parse");
        let refused = parse("m", &MINIMAL.replace("window = 32768", "window = 0"));
        assert!(
            matches!(&refused, Err(ManifestError::WrongType { field, .. }) if field == "context.window"),
            "a manifest with a window of 0 tokens was read: {refused:?}"
        );
    }

    #[test]
    fn a_count_past_what_the_model_can_be_given_is_named_rather_than_cut_down() {
        let refused = parse("m", &MINIMAL.replace("window = 32768", "window = 4294971392")).unwrap_err();
        assert!(
            matches!(&refused, ManifestError::WrongType { field, .. } if field == "context.window"),
            "a window of 4294971392 tokens was read as {refused:?}"
        );
        assert!(refused.to_string().contains("4294967295"), "the refusal does not say what the limit is: {refused}");

        let body = MINIMAL.replace("window = 32768", "window = 32768\noversized_threshold = 4294967396")
            + "[sampling]\nmax_tokens = 4294967396\n";
        let (manifest, warnings) = parse("m", &body).expect("the manifest parses");
        assert_eq!(manifest.sampling.max_tokens, None, "a max_tokens of 4294967396 was cut to {:?}", manifest.sampling.max_tokens);
        assert_eq!(manifest.oversized_threshold, None, "an oversized_threshold of 4294967396 was cut to {:?}", manifest.oversized_threshold);
        let said = warnings.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
        assert!(said.contains("`sampling.max_tokens`") && said.contains("4294967295"), "{said}");
    }

    #[test]
    fn a_retry_count_that_is_not_a_count_is_refused_and_said_so() {
        let body = format!("{MINIMAL}[fallback]\nchain = [\"v/n\"]\nmax_retries = -1\n");
        let (manifest, warnings) = parse("m", &body).expect("the manifest parses");
        assert_eq!(
            manifest.fallback.max_retries,
            Fallback::default().max_retries,
            "a negative retry count was taken as an enormous one, which is no cap at all"
        );
        let said = warnings
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(said.contains("max_retries"), "{said}");
        assert!(said.contains("-1"), "{said}");

        let huge = body.replace("-1", "5000000000");
        let (manifest, warnings) = parse("m", &huge).expect("the manifest parses");
        assert_eq!(
            manifest.fallback.max_retries,
            Fallback::default().max_retries
        );
        assert!(
            !warnings.is_empty(),
            "an oversized count was accepted quietly"
        );

        let fine = body.replace("-1", "7");
        let (manifest, warnings) = parse("m", &fine).expect("the manifest parses");
        assert_eq!(manifest.fallback.max_retries, 7);
        assert!(
            warnings.is_empty(),
            "a count inside the range was warned about: {warnings:?}"
        );
    }
    use super::*;

    fn full() -> String {
        r#"
[model]
id = "z-ai/glm-5.2"
name = "GLM 5.2"
description = "Z.AI flagship model"
backend = "openai_compat"
license_class = "proprietary"
added_at = "{added_at}"
added_by = "wizard"

[connection]
config_key = "openrouter"

[sampling]
temperature = 0.7
max_tokens = 4096
top_p = 1.0

[context]
window = 128000
oversized_threshold = 8192

[capabilities]
tool_calls = true
vision = false
instruction_tier = "high"

[fallback]
chain = ["z-ai/glm-5.1"]
retry_before_fallback = true
max_retries = 3
"#.replace("{added_at}", &crate::events::clock::iso8601(17_848_800))
    }

    const MINIMAL: &str = r#"
[model]
id = "m"
name = "M"
backend = "llama_cpp"
license_class = "own"
[connection]
config_key = "local_llama"
[context]
window = 32768
[capabilities]
instruction_tier = "medium"
"#;

    fn ok(body: &str) -> Manifest {
        parse("test-dir", body).expect("should parse").0
    }

    #[test]
    fn a_fully_populated_manifest_parses_completely() {
        let m = ok(&full());
        assert_eq!(m.id, "z-ai/glm-5.2");
        assert_eq!(m.name, "GLM 5.2");
        assert_eq!(m.backend, "openai_compat");
        assert_eq!(m.license_class, "proprietary");
        assert_eq!(m.config_key, "openrouter");
        assert_eq!(m.window, 128_000);
        assert_eq!(m.oversized_threshold, Some(8192));
        assert_eq!(m.instruction_tier, InstructionTier::High);
        assert_eq!(m.added_by, Some(AddedBy::Wizard));
        assert_eq!(m.fallback.chain, vec!["z-ai/glm-5.1"]);
        assert_eq!(m.sampling.temperature, Some(0.7));
        assert!(m.unknown_fields.is_empty());
    }

    #[test]
    fn every_required_field_is_a_hard_error_when_missing() {
        let mut tested = Vec::new();
        for (field, needle) in [
            ("model.id", "id = \"m\""),
            ("model.name", "name = \"M\""),
            ("model.backend", "backend = \"llama_cpp\""),
            ("model.license_class", "license_class = \"own\""),
            ("connection.config_key", "config_key = \"local_llama\""),
            ("context.window", "window = 32768"),
            (
                "capabilities.instruction_tier",
                "instruction_tier = \"medium\"",
            ),
        ] {
            assert!(REQUIRED_IN_A_MODEL.contains(&field), "`{field}` is required and not in the list the refusal names");
            tested.push(field);
            let body = MINIMAL.replace(needle, "");
            match parse("d", &body) {
                Err(ManifestError::MissingField { field: got, .. }) => {
                    assert_eq!(got, field, "removing {needle}")
                }
                other => panic!("expected MissingField {field}, got {other:?}"),
            }
        }
        assert_eq!(tested.len(), REQUIRED_IN_A_MODEL.len(), "the refusal names a field this test never found required");
    }

    #[test]
    fn the_missing_field_message_is_the_declared_sentence() {
        let body = MINIMAL.replace("window = 32768", "");
        let err = parse("glm-5.2", &body).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Model manifest `glm-5.2` missing required field `context.window`. A model manifest \
             needs model.id, model.name, model.backend, model.license_class, \
             connection.config_key, context.window, capabilities.instruction_tier. Model not loaded."
        );
    }

    #[test]
    fn a_minimal_manifest_is_enough() {
        let m = ok(MINIMAL);
        assert_eq!(m.instruction_tier, InstructionTier::Medium);
        assert_eq!(m.sampling.temperature, None);
        assert_eq!(m.fallback.chain.len(), 0);
    }

    #[test]
    fn fallback_defaults_apply_when_the_table_is_absent() {
        let m = ok(MINIMAL);
        assert!(m.fallback.retry_before_fallback, "default true");
        assert_eq!(m.fallback.max_retries, 3);
    }

    #[test]
    fn an_absent_fallback_chain_means_no_fallback() {
        assert!(ok(MINIMAL).fallback.chain.is_empty());
    }

    #[test]
    fn unknown_fields_warn_but_do_not_block() {
        let body = MINIMAL.replace("[model]\nid", "[model]\nfuture_key = 1\nid");
        let (m, warnings) = parse("d", &body).expect("should still load");
        assert_eq!(m.id, "m");
        assert!(
            warnings
                .iter()
                .any(|w| w.to_string().contains("future_key"))
        );
        assert!(m.unknown_fields.contains(&"model.future_key".to_string()));
    }

    #[test]
    fn an_unknown_table_also_only_warns() {
        let body = format!("{MINIMAL}\n[invented]\nx = 1\n");
        let (_, warnings) = parse("d", &body).expect("should still load");
        assert!(warnings.iter().any(|w| w.to_string().contains("invented")));
    }

    #[test]
    fn malformed_toml_does_not_load() {
        assert!(matches!(
            parse("d", "[model\nid = "),
            Err(ManifestError::Malformed { .. })
        ));
    }

    #[test]
    fn a_bad_instruction_tier_does_not_load() {
        let body = MINIMAL.replace("\"medium\"", "\"excellent\"");
        match parse("d", &body) {
            Err(ManifestError::BadInstructionTier { found, .. }) => {
                assert_eq!(found, "excellent")
            }
            other => panic!("expected BadInstructionTier, got {other:?}"),
        }
    }

    #[test]
    fn the_oversized_threshold_defaults_to_a_sixteenth_of_the_window() {
        let m = ok(MINIMAL);
        assert_eq!(m.oversized_threshold, None);
        assert_eq!(m.effective_oversized_threshold(), 32768 / 16);

        assert_eq!(ok(&full()).effective_oversized_threshold(), 8192);
    }

    #[test]
    fn config_beats_the_manifest_for_sampling() {
        let m = ok(&full());
        let from_config = Sampling {
            temperature: Some(0.2),
            max_tokens: None,
            top_p: None,
        };
        let effective = crate::gateway::sampling::resolve(
            &crate::modes::package::Sampling::default(),
            crate::gateway::sampling::ModeOrigin::Default,
            &from_config,
            None,
            Some(&m.sampling),
        );
        assert_eq!(effective.temperature, Some(0.2), "config wins");
        assert_eq!(effective.max_tokens, Some(4096), "manifest fills the gap");
        assert_eq!(effective.top_p, Some(1.0));
    }

    #[test]
    fn capabilities_default_to_the_backend_declaration() {
        let backend = AdapterCapabilities::for_adapter(AdapterId::OpenAiCompat);
        let m = ok(MINIMAL);
        assert_eq!(m.tool_calls, None);
        let effective = m.effective_capabilities(&backend);
        assert_eq!(effective.tool_calls, backend.tool_calls);
        assert_eq!(effective.vision, backend.vision);
    }

    #[test]
    fn a_manifest_capability_overrides_the_backend_declaration() {
        let backend = AdapterCapabilities::for_adapter(AdapterId::OpenAiCompat);
        assert!(backend.vision, "openai_compat declares vision");
        let effective = ok(&full()).effective_capabilities(&backend);
        assert!(!effective.vision, "the manifest says this model has none");
    }

    #[test]
    fn the_manifest_never_carries_connection_details() {
        for field in ["base_url", "api_key", "model_path"] {
            assert!(
                !KNOWN_FIELDS
                    .iter()
                    .any(|(_, fields)| fields.contains(&field)),
                "{field} must not be a manifest field"
            );
        }
        let body = MINIMAL.replace(
            "config_key = \"local_llama\"",
            "config_key = \"local_llama\"\napi_key = \"tk-x\"",
        );
        let (_, warnings) = parse("d", &body).expect("still loads");
        assert!(
            warnings.iter().any(|w| w.to_string().contains("api_key")),
            "a key in the manifest should at least warn"
        );
    }

    #[test]
    fn an_unavailable_backend_stops_the_model_loading() {
        let m = ok(MINIMAL);
        let err = validate_references(&m, &["openai_compat"], &["local_llama"]).unwrap_err();
        assert!(err.to_string().contains("llama_cpp"));
        assert!(err.to_string().contains("not loaded"));
    }

    #[test]
    fn an_unconfigured_provider_reports_the_declared_sentence() {
        let m = ok(MINIMAL);
        let err = validate_references(&m, &["llama_cpp"], &["openrouter"]).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Model `m` references provider `local_llama` which is not configured. \
             Add it to config or run `resolute setup`."
        );
    }

    #[test]
    fn a_resolvable_manifest_validates() {
        let m = ok(MINIMAL);
        assert_eq!(
            validate_references(&m, &["llama_cpp"], &["local_llama"]),
            Ok(())
        );
    }

    #[test]
    fn the_registry_beats_the_manifest_on_license_class() {
        let mut m = ok(&full());
        assert_eq!(m.license_class, "proprietary");
        let warning = reconcile_license_class(&mut m, Some("restricted")).expect("should warn");
        assert_eq!(m.license_class, "restricted");
        assert!(warning.to_string().contains("Using the list's value"));
    }

    #[test]
    fn a_matching_license_class_produces_no_warning() {
        let mut m = ok(&full());
        assert_eq!(reconcile_license_class(&mut m, Some("proprietary")), None);
        assert_eq!(m.license_class, "proprietary");
    }

    #[test]
    fn a_model_absent_from_the_registry_keeps_its_declared_class() {
        let mut m = ok(&full());
        assert_eq!(reconcile_license_class(&mut m, None), None);
        assert_eq!(m.license_class, "proprietary");
    }

    #[test]
    fn every_instruction_tier_round_trips_and_drives_a_render_profile() {
        for (tier, profile) in [
            (InstructionTier::Low, "simplified"),
            (InstructionTier::Medium, "standard"),
            (InstructionTier::High, "full"),
        ] {
            assert_eq!(InstructionTier::parse(tier.as_str()), Some(tier));
            assert_eq!(tier.render_profile(), profile);
        }
        assert_eq!(InstructionTier::parse("frontier"), None);
    }

    #[test]
    fn the_tier_override_warning_names_both_tiers_and_the_risk() {
        let warning =
            tier_override_warning("glm-5.2", InstructionTier::Medium, InstructionTier::High);
        assert!(warning.contains("from `medium` to `high`"));
        assert!(warning.contains("glm-5.2"));
        assert!(warning.contains("performance may degrade"));
    }

    #[test]
    fn every_added_by_value_round_trips() {
        for v in [AddedBy::Wizard, AddedBy::Manual, AddedBy::Import] {
            assert_eq!(AddedBy::parse(v.as_str()), Some(v));
        }
        assert_eq!(AddedBy::parse("magic"), None);
    }

    #[test]
    fn the_backend_field_resolves_to_a_built_in_adapter() {
        assert_eq!(adapter_id(&ok(&full())), Some(AdapterId::OpenAiCompat));
        assert_eq!(adapter_id(&ok(MINIMAL)), Some(AdapterId::LlamaCpp));
    }

    #[test]
    fn a_plugin_backend_is_not_a_built_in_but_may_still_be_available() {
        let body = MINIMAL.replace("llama_cpp", "community_thing");
        let m = ok(&body);
        assert_eq!(adapter_id(&m), None);
        assert_eq!(
            validate_references(&m, &["community_thing"], &["local_llama"]),
            Ok(())
        );
    }

    #[test]
    fn the_context_blocks_two_fractions_are_parsed_and_reach_the_thresholds() {
        let m = ok(
            "[model]\nid = \"acme/one\"\nname = \"One\"\nbackend = \"custom\"\n\
             license_class = \"open_weights\"\n[connection]\nconfig_key = \"acme\"\n\
             [context]\nwindow = 100000\npruning_threshold = 0.5\n\
             compaction_threshold = 0.8\n\
             [capabilities]\ninstruction_tier = \"high\"\n",
        );
        assert_eq!(m.pruning_threshold, Some(0.5));
        assert_eq!(m.compaction_threshold, Some(0.8));
        assert!(
            m.unknown_fields.is_empty(),
            "these declared keys are still unknown: {:?}",
            m.unknown_fields
        );
        let context = crate::context::settings::ModelContext::from_manifest(&m);
        assert_eq!(context.thresholds().prune_line(), 50_000);
        assert_eq!(context.thresholds().compact_line(), 80_000);
    }

    #[test]
    fn a_manifest_with_no_fractions_keeps_the_declared_defaults() {
        let m = ok(
            "[model]\nid = \"acme/two\"\nname = \"Two\"\nbackend = \"custom\"\n\
             license_class = \"open_weights\"\n[connection]\nconfig_key = \"acme\"\n\
             [context]\nwindow = 100000\n\
             [capabilities]\ninstruction_tier = \"high\"\n",
        );
        assert_eq!(m.effective_thresholds(), (0.70, 0.95));
    }

    #[test]
    fn a_compaction_threshold_below_the_pruning_one_falls_back_to_both_defaults() {
        let m = ok(
            "[model]\nid = \"acme/three\"\nname = \"Three\"\nbackend = \"custom\"\n\
             license_class = \"open_weights\"\n[connection]\nconfig_key = \"acme\"\n\
             [context]\nwindow = 100000\npruning_threshold = 0.9\n\
             compaction_threshold = 0.4\n\
             [capabilities]\ninstruction_tier = \"high\"\n",
        );
        assert_eq!(m.effective_thresholds(), (0.70, 0.95));

        let bad = ok(
            "[model]\nid = \"acme/four\"\nname = \"Four\"\nbackend = \"custom\"\n\
             license_class = \"open_weights\"\n[connection]\nconfig_key = \"acme\"\n\
             [context]\nwindow = 100000\npruning_threshold = 1.4\n\
             [capabilities]\ninstruction_tier = \"high\"\n",
        );
        assert_eq!(bad.pruning_threshold, None);
        assert_eq!(bad.effective_thresholds(), (0.70, 0.95));
    }
}
