use toml_edit::{Document, Item};

use crate::context::fragments::{Fragment, Trigger};

pub const MANIFEST_FILE: &str = crate::contribution::FILE;

pub static REASONING_EFFORTS: &[&str] = &["low", "medium", "high", "max"];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sampling {
    pub temperature: Option<f64>,
    pub reasoning_effort: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModePolicy {
    pub enforce_gates: Vec<String>,
    pub nudge_gates: Vec<String>,
    pub failure_recovery: bool,
    pub plan_approval: bool,
    pub per_turn_budget: Option<u32>,
    pub max_turns: Option<u32>,
}

impl Default for ModePolicy {
    fn default() -> ModePolicy {
        ModePolicy {
            enforce_gates: Vec::new(),
            nudge_gates: Vec::new(),
            failure_recovery: true,
            plan_approval: false,
            per_turn_budget: None,
            max_turns: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModePackage {
    pub name: String,
    pub version: String,
    pub summary: String,
    pub license: String,
    pub layer_full: String,
    pub layer_compact: Option<String>,
    pub sampling: Sampling,
    pub policy: ModePolicy,
    pub conflicts: Vec<String>,
    pub classifier: crate::sandbox::classifier::ModePolicy,
    pub context_management: crate::context::settings::ModeOverride,
    pub fallback: crate::gateway::fallback::ModeOverride,
    pub fragments: Vec<Fragment>,
    pub touched_fields: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackageError {
    BadName {
        name: String,
        why: &'static str,
    },
    MissingField {
        dir: String,
        field: String,
    },
    UnknownTrigger {
        dir: String,
        trigger: String,
    },
    BadValue {
        dir: String,
        field: String,
        found: String,
        allowed: &'static str,
    },
    Syntax {
        dir: String,
        detail: String,
    },
    IncompleteTouchedFields {
        name: String,
        missing: Vec<String>,
    },
    UndeclaredFieldNotSet {
        name: String,
        field: String,
    },
    MissingLayerFile {
        dir: String,
        field: &'static str,
        file: String,
    },
    LayerFileUnread {
        dir: String,
        field: &'static str,
        file: String,
        why: String,
    },
}

const REQUIRED_IN_A_MODE: &[&str] = &[
    "mode.name",
    "mode.version",
    "mode.summary",
    "mode.license",
    "layers.full",
    "policy.enforce_gates",
];

const REQUIRED_IN_A_FRAGMENT: &[&str] = &["trigger", "text"];

impl std::fmt::Display for PackageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let said = match self {
            PackageError::BadName { name, why } => format!(
                "Mode name `{name}` is not usable: {why}. Mode not loaded."
            ),
            PackageError::MissingField { dir, field } => {
                let needs = match field.strip_prefix("fragment.") {
                    Some(_) => format!("Every fragment entry needs {}.", REQUIRED_IN_A_FRAGMENT.join(", ")),
                    None => format!("A mode manifest needs {}.", REQUIRED_IN_A_MODE.join(", ")),
                };
                format!(
                    "Mode `{dir}` manifest missing required field `{field}`. {needs} Mode not loaded."
                )
            }
            PackageError::UnknownTrigger { dir, trigger } => format!(
                "Mode `{dir}` declares fragment trigger `{trigger}`, which the daemon does not \
                 implement. Mode not loaded."
            ),
            PackageError::BadValue {
                dir,
                field,
                found,
                allowed,
            } => format!(
                "Mode `{dir}` field `{field}` is `{found}`; expected one of: {allowed}. Mode \
                 not loaded."
            ),
            PackageError::Syntax { dir, detail } => {
                format!(
                    "Mode `{dir}` manifest is not valid TOML: {detail}. Mode not loaded."
                )
            }
            PackageError::IncompleteTouchedFields { name, missing } => format!(
                "Mode `{name}` sets `{}` but does not declare it in touched_fields. Add it.",
                missing.first().map(String::as_str).unwrap_or("")
            ),
            PackageError::UndeclaredFieldNotSet { name, field } => format!(
                "Mode `{name}` declares `{field}` in touched_fields but does not set it. Fix \
                 the declaration."
            ),
            PackageError::MissingLayerFile { dir, field, file } => format!(
                "Mode `{dir}` layer `{field}` names `{file}`, which is not in the package. \
                 Mode not loaded."
            ),
            PackageError::LayerFileUnread { dir, field, file, why } => format!(
                "Mode `{dir}` layer `{field}` names `{file}`, which {why}. Mode not loaded."
            ),
        };
        f.write_str(&crate::cli::ui::sanitize::for_display(&said))
    }
}

pub fn resolve_layer(
    dir: &std::path::Path,
    name: &str,
    field: &'static str,
    value: &str,
) -> Result<String, PackageError> {
    let trimmed = value.trim();
    if !trimmed.ends_with(".md") {
        return Ok(value.to_string());
    }
    let unread = |why: String| PackageError::LayerFileUnread {
        dir: name.to_string(),
        field,
        file: trimmed.to_string(),
        why,
    };
    if trimmed.contains('/') || trimmed.contains(std::path::MAIN_SEPARATOR) {
        return Err(unread(
            "is a path; a layer is named by a file name at the top of the package, with no folder".to_string(),
        ));
    }
    std::fs::read_to_string(dir.join(trimmed)).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => PackageError::MissingLayerFile {
            dir: name.to_string(),
            field,
            file: trimmed.to_string(),
        },
        _ => unread(format!("could not be read ({err})")),
    })
}

pub fn resolve_layers(
    package: &mut ModePackage,
    dir: &std::path::Path,
) -> Result<(), PackageError> {
    let name = package.name.clone();
    package.layer_full = resolve_layer(dir, &name, "full", &package.layer_full)?;
    if let Some(compact) = package.layer_compact.clone() {
        package.layer_compact = Some(resolve_layer(dir, &name, "compact", &compact)?);
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loaded {
    pub warnings: Vec<String>,
}

pub fn nudge_without_fragments_warning(name: &str) -> String {
    format!("Mode `{name}` declares nudge_gates but defines no fragments. Nudges will not fire.")
}

fn forbidden_layer_overrides(doc: &Document<&str>, name: &str) -> Vec<String> {
    let Some(table) = doc.get("classifier").and_then(Item::as_table_like) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, value) in table.iter() {
        let Some(rest) = key.strip_prefix("disable_") else {
            continue;
        };
        let Some(layer) =
            crate::sandbox::classifier::Layer::parse(rest.strip_suffix("_layer").unwrap_or(rest))
        else {
            continue;
        };
        if value.as_bool() == Some(true) && !layer.disableable_by_mode() {
            out.push(format!(
                "Mode `{name}` asks to disable {}, which no mode may disable, so it stays \
                 on. Remove `{key}` from the mode's `[classifier]` block, or run the \
                 command yourself at your own shell.",
                layer.describe()
            ));
        }
    }
    out
}

fn removed_allowlist_narrowing(doc: &Document<&str>, name: &str) -> Vec<String> {
    let mut declared: Vec<String> = doc
        .get("classifier")
        .and_then(Item::as_table_like)
        .map(|table| {
            table
                .iter()
                .map(|(key, _)| key.to_string())
                .filter(|key| key.contains("allowlist") && key != "disable_allowlist")
                .collect()
        })
        .unwrap_or_default();
    declared.extend(["bash_allowlist", "allowlist"].into_iter().filter(|key| doc.get(key).is_some()).map(str::to_string));
    declared
        .into_iter()
        .map(|key| {
            format!(
                "Mode `{name}` declares `{key}`, a narrowing of the Bash allowlist. That setting was \
                 removed from modes and does nothing, so the allowlist is unchanged. Remove `{key}` \
                 from the mode's manifest. To have every command put to you while the mode is active, \
                 set `disable_allowlist = true` in its `[classifier]` block; to shrink the list itself, \
                 set `[bash_allowlist] commands` in your own configuration."
            )
        })
        .collect()
}

pub static EXCLUSIVE_FIELDS: &[&str] = &["temperature", "reasoning_effort", "per_turn_budget", "max_turns"];

fn str_at(doc: &Document<&str>, table: &str, key: &str) -> Option<String> {
    doc.get(table)?.get(key)?.as_str().map(str::to_string)
}

fn collect_strings(array: &toml_edit::Array) -> Vec<String> {
    array
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

fn flat_array(doc: &Document<&str>, key: &str) -> Option<Vec<String>> {
    doc.get(key).and_then(Item::as_array).map(collect_strings)
}

fn strings(doc: &Document<&str>, table: &str, key: &str) -> Vec<String> {
    doc.get(table)
        .and_then(|t| t.get(key))
        .and_then(Item::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

pub fn load(dir: &str, text: &str) -> Result<(ModePackage, Loaded), PackageError> {
    let doc = Document::parse(text).map_err(|err| PackageError::Syntax {
        dir: dir.to_string(),
        detail: err.to_string().lines().next().unwrap_or("").to_string(),
    })?;

    let required = |table: &str, key: &str| -> Result<String, PackageError> {
        str_at(&doc, table, key).ok_or_else(|| PackageError::MissingField {
            dir: dir.to_string(),
            field: format!("{table}.{key}"),
        })
    };

    let name = required("mode", "name")?;
    if name.eq_ignore_ascii_case(crate::session::chosen::REBEL_MODE) {
        return Err(PackageError::BadName {
            name,
            why: "this name is reserved for Rebel Mode; the operator must rename the package in mode.name and use that distinct name",
        });
    }
    crate::skills::manifest::check_name(&name).map_err(|why| PackageError::BadName {
        name: name.clone(),
        why,
    })?;
    let version = required("mode", "version")?;
    let summary = required("mode", "summary")?;
    let license = required("mode", "license")?;
    let layer_full = required("layers", "full")?;

    if doc
        .get("policy")
        .and_then(|t| t.get("enforce_gates"))
        .and_then(Item::as_array)
        .is_none()
    {
        return Err(PackageError::MissingField {
            dir: dir.to_string(),
            field: "policy.enforce_gates".into(),
        });
    }

    let temperature = match doc
        .get("sampling")
        .and_then(|t| t.get("temperature"))
        .and_then(|item| item.as_float().or_else(|| item.as_integer().map(|n| n as f64)))
    {
        Some(held) if !held.is_finite() => {
            return Err(PackageError::BadValue {
                dir: dir.to_string(),
                field: "sampling.temperature".into(),
                found: held.to_string(),
                allowed: "a finite number",
            });
        }
        held => held,
    };

    let reasoning_effort = match str_at(&doc, "sampling", "reasoning_effort") {
        None => None,
        Some(raw) => Some(
            REASONING_EFFORTS
                .iter()
                .find(|e| **e == raw)
                .copied()
                .ok_or_else(|| PackageError::BadValue {
                    dir: dir.to_string(),
                    field: "sampling.reasoning_effort".into(),
                    found: raw,
                    allowed: "low, medium, high, max",
                })?,
        ),
    };

    let mut fragments = Vec::new();
    if let Some(entries) = doc.get("fragment").and_then(Item::as_array_of_tables) {
        for entry in entries {
            let Some(raw) = entry.get("trigger").and_then(Item::as_str) else {
                return Err(PackageError::MissingField {
                    dir: dir.to_string(),
                    field: "fragment.trigger".into(),
                });
            };
            let trigger = Trigger::parse(raw).ok_or_else(|| PackageError::UnknownTrigger {
                dir: dir.to_string(),
                trigger: raw.to_string(),
            })?;
            let Some(text) = entry.get("text").and_then(Item::as_str) else {
                return Err(PackageError::MissingField {
                    dir: dir.to_string(),
                    field: "fragment.text".into(),
                });
            };
            fragments.push(Fragment {
                trigger,
                text: text.to_string(),
                threshold: entry
                    .get("threshold")
                    .and_then(Item::as_integer)
                    .map(|n| n.max(0) as u32),
                cooldown_turns: entry
                    .get("cooldown_turns")
                    .and_then(Item::as_integer)
                    .map(|n| n.max(0) as u32),
                compact_text: None,
            });
        }
    }

    let mut compact_texts: Vec<(Trigger, String)> = Vec::new();
    if let Some(entries) = doc.get("fragment").and_then(Item::as_array_of_tables) {
        for entry in entries {
            let Some(nested) = entry.get("compact").and_then(Item::as_array_of_tables) else {
                continue;
            };
            for compact in nested {
                let (Some(raw), Some(text)) = (
                    compact.get("trigger").and_then(Item::as_str),
                    compact.get("text").and_then(Item::as_str),
                ) else {
                    continue;
                };
                if let Some(trigger) = Trigger::parse(raw) {
                    compact_texts.push((trigger, text.to_string()));
                }
            }
        }
    }
    for (trigger, text) in compact_texts {
        if let Some(fragment) = fragments.iter_mut().find(|f| f.trigger == trigger) {
            fragment.compact_text = Some(text);
        }
    }

    let policy = ModePolicy {
        enforce_gates: strings(&doc, "policy", "enforce_gates"),
        nudge_gates: strings(&doc, "policy", "nudge_gates"),
        failure_recovery: doc
            .get("policy")
            .and_then(|t| t.get("failure_recovery"))
            .and_then(Item::as_bool)
            .unwrap_or(true),
        plan_approval: doc
            .get("policy")
            .and_then(|t| t.get("plan_approval"))
            .and_then(Item::as_bool)
            .unwrap_or(false),
        per_turn_budget: policy_count(&doc, dir, "per_turn_budget", 0)?,
        max_turns: policy_count(&doc, dir, "max_turns", 1)?,
    };

    let conflicts: Vec<String> = match doc.get("conflicts") {
        Some(item) if item.is_table() => item
            .as_table()
            .map(|table| {
                table.iter().map(|(key, _)| key.to_string()).collect()
            })
            .unwrap_or_default(),
        Some(item) => item.as_array().map(collect_strings).unwrap_or_default(),
        None => Vec::new(),
    };

    let fallback = match doc.get("fallback").and_then(Item::as_table) {
        None => crate::gateway::fallback::ModeOverride::None,
        Some(table) => {
            let raw = table
                .get("mode")
                .and_then(Item::as_str)
                .unwrap_or_default()
                .to_string();
            let chain = strings(&doc, "fallback", "chain");
            match raw.as_str() {
                "disable" => crate::gateway::fallback::ModeOverride::Disabled,
                "restrict" => crate::gateway::fallback::ModeOverride::Restrict(chain),
                "replace" => crate::gateway::fallback::ModeOverride::Replace(chain),
                _ => {
                    return Err(PackageError::BadValue {
                        dir: dir.to_string(),
                        field: "fallback.mode".into(),
                        found: raw,
                        allowed: "replace, restrict, disable",
                    });
                }
            }
        }
    };

    let classifier_flag = |key: &str| {
        doc.get("classifier")
            .and_then(|t| t.get(key))
            .and_then(Item::as_bool)
            .unwrap_or(false)
    };
    let classifier = crate::sandbox::classifier::ModePolicy {
        disable_model_layer: classifier_flag("disable_model_layer"),
        force_prompt_unmatched: classifier_flag("force_prompt_unmatched"),
        trust_read_verdicts: classifier_flag("trust_read_verdicts"),
        disable_allowlist: classifier_flag("disable_allowlist"),
    };

    let context_int = |key: &str| {
        doc.get("context_management")
            .and_then(|t| t.get(key))
            .and_then(Item::as_integer)
            .map(|n| n.max(0))
    };
    let context_management = crate::context::settings::ModeOverride {
        enabled: doc
            .get("context_management")
            .and_then(|t| t.get("enabled"))
            .and_then(Item::as_bool),
        force_prune_turns: context_int("force_prune_turns").map(|n| n as u32),
        pin_budget: context_int("pin_budget").map(|n| n as usize),
        pin_share: context_int("pin_share").map(|n| n.min(100) as u32),
        retrieval_budget: context_int("retrieval_budget").map(|n| n as u32),
    };

    let mut warnings = Vec::new();
    if !policy.nudge_gates.is_empty() && fragments.is_empty() {
        warnings.push(nudge_without_fragments_warning(&name));
    }
    warnings.extend(forbidden_layer_overrides(&doc, &name));
    warnings.extend(removed_allowlist_narrowing(&doc, &name));

    let package = ModePackage {
        name,
        version,
        summary,
        license,
        layer_full,
        layer_compact: str_at(&doc, "layers", "compact"),
        sampling: Sampling {
            temperature,
            reasoning_effort,
        },
        policy,
        conflicts,
        classifier,
        context_management,
        fallback,
        fragments,
        touched_fields: flat_array(&doc, "touched_fields")
            .or_else(|| {
                doc.get("mode")
                    .and_then(|t| t.get("touched_fields"))
                    .and_then(Item::as_array)
                    .map(collect_strings)
            })
            .unwrap_or_default(),
    };

    Ok((package, Loaded { warnings }))
}

impl ModePackage {
    pub fn exclusive_fields_set(&self) -> Vec<&'static str> {
        let mut set = Vec::new();
        if self.sampling.temperature.is_some() {
            set.push("temperature");
        }
        if self.sampling.reasoning_effort.is_some() {
            set.push("reasoning_effort");
        }
        if self.policy.per_turn_budget.is_some() {
            set.push("per_turn_budget");
        }
        if self.policy.max_turns.is_some() {
            set.push("max_turns");
        }
        set
    }

    pub fn check_touched_fields(&self, first_party: bool) -> Result<(), PackageError> {
        if first_party {
            return self.check_declarations_are_set();
        }
        let missing: Vec<String> = self
            .exclusive_fields_set()
            .into_iter()
            .filter(|f| !self.touched_fields.iter().any(|t| t == f))
            .map(str::to_string)
            .collect();
        if !missing.is_empty() {
            return Err(PackageError::IncompleteTouchedFields {
                name: self.name.clone(),
                missing,
            });
        }
        self.check_declarations_are_set()
    }

    pub fn check_declarations_are_set(&self) -> Result<(), PackageError> {
        for declared in &self.touched_fields {
            if !self.exclusive_fields_set().iter().any(|f| f == declared) {
                return Err(PackageError::UndeclaredFieldNotSet {
                    name: self.name.clone(),
                    field: declared.clone(),
                });
            }
        }
        Ok(())
    }
}

fn policy_count(
    doc: &Document<&str>,
    dir: &str,
    field: &str,
    least: i64,
) -> Result<Option<u32>, PackageError> {
    let Some(item) = doc.get("policy").and_then(|t| t.get(field)) else {
        return Ok(None);
    };
    match item.as_integer() {
        Some(n) if (least..=i64::from(u32::MAX)).contains(&n) => Ok(Some(n as u32)),
        _ => Err(PackageError::BadValue {
            dir: dir.to_string(),
            field: format!("policy.{field}"),
            found: item.to_string().trim().to_string(),
            allowed: match least {
                0 => "a whole number, 0 or more",
                _ => "a whole number, 1 or more; leave it out for no limit",
            },
        }),
    }
}

pub fn conflict_message(target: &str, conflicting: &str) -> String {
    format!(
        "Mode `{target}` conflicts with active mode `{conflicting}`. Turn \
         `{conflicting}` off first with `/mode off {conflicting}`."
    )
}

pub fn check_activation<'a>(
    target: &ModePackage,
    active: &'a [ModePackage],
) -> Result<(), &'a ModePackage> {
    for other in active {
        let target_objects = target.conflicts.contains(&other.name);
        let other_objects = other.conflicts.contains(&target.name);
        if target_objects || other_objects {
            return Err(other);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal() -> &'static str {
        r#"
[mode]
name = "deep-reasoning"
version = "1.0.0"
summary = "Four-gate execution discipline"
license = "AGPL-3.0"

[layers]
full = "deep-reasoning-full.md"

[policy]
enforce_gates = ["SCOPE", "VERIFY"]
"#
    }

    #[test]
    fn a_missing_mode_field_names_every_field_a_mode_needs_and_the_list_is_the_parsers() {
        load("deep-reasoning", minimal()).expect("the control failed: a manifest with exactly the listed fields did not load");
        for field in REQUIRED_IN_A_MODE {
            let (table, key) = field.split_once('.').unwrap();
            let section = minimal().find(&format!("[{table}]")).unwrap();
            let line = minimal()[section..].lines().find(|line| line.starts_with(&format!("{key} = "))).unwrap();
            let without = format!("{}{}", &minimal()[..section], minimal()[section..].replacen(&format!("{line}\n"), "", 1));
            let said = load("deep-reasoning", &without).err().map(|err| err.to_string()).unwrap_or_default();
            assert!(said.contains(&format!("`{field}`")), "`{field}` is listed as required and a manifest without it was not refused for it: {said}");
            assert!(
                REQUIRED_IN_A_MODE.iter().all(|needed| said.contains(needed)),
                "the refusal for `{field}` does not name every field a mode needs: {said}"
            );
        }
        let fragment = format!("{}\n[[fragment]]\ntrigger = \"no_done_declaration\"\n", minimal());
        let said = load("deep-reasoning", &fragment).err().map(|err| err.to_string()).unwrap_or_default();
        assert!(
            said.contains("`fragment.text`") && said.contains("trigger, text"),
            "a fragment missing its text is not told what a fragment needs: {said}"
        );
    }

    #[test]
    fn a_package_cannot_use_the_rebel_switch_as_its_name_in_any_case() {
        let measured_at = std::time::Instant::now();
        let (control, _) = load("deep-reasoning", minimal()).expect("the control failed: an ordinary package did not load");
        assert_eq!(control.name, "deep-reasoning");
        for name in [crate::session::chosen::REBEL_MODE, "Rebel", "REBEL", "rEbEl"] {
            let text = minimal().replacen("name = \"deep-reasoning\"", &format!("name = {name:?}"), 1);
            let error = load("package", &text).expect_err("a package took the Rebel Mode switch's name");
            let said = error.to_string();
            assert!(matches!(error, PackageError::BadName { .. }), "the reserved name failed for the wrong reason: {said}");
            assert!(said.contains("reserved for Rebel Mode") && said.contains("operator") && said.contains("rename") && said.contains("mode.name"), "the refusal does not name the reserved switch and its remedy: {said}");
        }
        for name in ["rebel-tools", "my-rebel"] {
            let text = minimal().replacen("name = \"deep-reasoning\"", &format!("name = {name:?}"), 1);
            assert_eq!(load(name, &text).expect("the control failed: a distinct name was reserved").0.name, name);
        }
        println!("measured seven package-name decisions in {:?}", measured_at.elapsed());
    }

    fn ok(text: &str) -> ModePackage {
        load("deep-reasoning", text).expect("loads").0
    }

    fn with_fallback(block: &str) -> String {
        format!("{}\n{block}\n", minimal())
    }

    #[test]
    fn a_mode_with_no_fallback_block_overrides_nothing() {
        assert_eq!(
            ok(minimal()).fallback,
            crate::gateway::fallback::ModeOverride::None
        );
    }

    #[test]
    fn the_three_values_map_onto_the_three_cases() {
        use crate::gateway::fallback::ModeOverride;
        let chain = vec!["z-ai/glm-5.1".to_string()];
        assert_eq!(
            ok(&with_fallback("[fallback]\nmode = \"disable\"")).fallback,
            ModeOverride::Disabled
        );
        assert_eq!(
            ok(&with_fallback(
                "[fallback]\nmode = \"restrict\"\nchain = [\"z-ai/glm-5.1\"]"
            ))
            .fallback,
            ModeOverride::Restrict(chain.clone())
        );
        assert_eq!(
            ok(&with_fallback(
                "[fallback]\nmode = \"replace\"\nchain = [\"z-ai/glm-5.1\"]"
            ))
            .fallback,
            ModeOverride::Replace(chain)
        );
    }

    #[test]
    fn a_misspelled_fallback_mode_is_refused_rather_than_ignored() {
        let err = load(
            "deep-reasoning",
            &with_fallback("[fallback]\nmode = \"disabled\""),
        )
        .expect_err("must not load");
        let text = err.to_string();
        assert!(text.contains("fallback.mode"), "{text}");
        assert!(text.contains("replace, restrict, disable"), "{text}");
    }

    #[test]
    fn fallback_is_not_an_exclusive_value_field() {
        let package = ok(&with_fallback("[fallback]\nmode = \"disable\""));
        assert!(!package.exclusive_fields_set().contains(&"fallback"));
        assert!(package.check_touched_fields(false).is_ok());
    }

    #[test]
    fn every_required_field_is_required() {
        let cases = [
            ("mode.name", "name = \"deep-reasoning\"\n"),
            ("mode.version", "version = \"1.0.0\"\n"),
            (
                "mode.summary",
                "summary = \"Four-gate execution discipline\"\n",
            ),
            ("mode.license", "license = \"AGPL-3.0\"\n"),
        ];
        for (field, line) in cases {
            let text = minimal().replace(line, "");
            let err = load("deep-reasoning", &text).expect_err(field);
            assert_eq!(
                err,
                PackageError::MissingField {
                    dir: "deep-reasoning".into(),
                    field: field.into()
                }
            );
        }
    }

    #[test]
    fn the_full_layer_is_required_and_compact_is_not() {
        let err = load(
            "deep-reasoning",
            &minimal().replace("full = \"deep-reasoning-full.md\"\n", ""),
        )
        .expect_err("no full layer");
        assert!(matches!(err, PackageError::MissingField { .. }));
        assert_eq!(ok(minimal()).layer_compact, None);
    }

    #[test]
    fn enforce_gates_is_required_even_when_empty() {
        let text = minimal().replace("enforce_gates = [\"SCOPE\", \"VERIFY\"]", "");
        let err = load("deep-reasoning", &text).expect_err("missing");
        assert_eq!(
            err,
            PackageError::MissingField {
                dir: "deep-reasoning".into(),
                field: "policy.enforce_gates".into()
            }
        );

        let empty = minimal().replace(
            "enforce_gates = [\"SCOPE\", \"VERIFY\"]",
            "enforce_gates = []",
        );
        let package = ok(&empty);
        assert!(package.policy.enforce_gates.is_empty(), "empty is valid");
    }

    #[test]
    fn failure_recovery_is_on_unless_the_mode_disables_it() {
        assert!(ok(minimal()).policy.failure_recovery);
        let off = format!("{}failure_recovery = false\n", minimal());
        assert!(!ok(&off).policy.failure_recovery);
    }

    #[test]
    fn plan_approval_is_off_by_default() {
        assert!(!ok(minimal()).policy.plan_approval);
    }

    #[test]
    fn conflicts_written_as_a_list_are_read_rather_than_dropped() {
        let listed = ok(&format!("conflicts = [\"sentinel\", \"stealth\"]\n{}", minimal()));
        assert_eq!(listed.conflicts, vec!["sentinel".to_string(), "stealth".to_string()]);
        let tabled = ok(&format!("{}\n[conflicts]\nsentinel = []\nstealth = []\n", minimal()));
        assert_eq!(tabled.conflicts, vec!["sentinel".to_string(), "stealth".to_string()]);
    }

    #[test]
    fn per_turn_budget_lives_in_policy_not_sampling() {
        let text = format!("{}per_turn_budget = 40\n", minimal());
        let package = ok(&text);
        assert_eq!(package.policy.per_turn_budget, Some(40));
    }

    #[test]
    fn a_sampling_temperature_that_is_not_a_finite_number_is_refused() {
        for spelling in ["nan", "inf", "-inf"] {
            let text = format!("{}\n[sampling]\ntemperature = {spelling}\n", minimal());
            let refused = load("probe", &text)
                .err()
                .unwrap_or_else(|| panic!("`temperature = {spelling}` was loaded"));
            let said = refused.to_string();
            assert!(
                said.contains("temperature"),
                "the refusal does not name the field it refused: {said}"
            );
            assert!(
                said.contains("finite"),
                "the refusal does not say the value has to be a finite number, and \
                 a value that is not one reaches a provider as a null the far side \
                 reads as no temperature at all: {said}"
            );
        }
    }

    #[test]
    fn the_only_sampling_overrides_are_temperature_and_reasoning_effort() {
        let text = format!(
            "{}\n[sampling]\ntemperature = 0.2\nreasoning_effort = \"high\"\n",
            minimal()
        );
        let package = ok(&text);
        assert_eq!(package.sampling.temperature, Some(0.2));
        assert_eq!(package.sampling.reasoning_effort, Some("high"));
    }

    #[test]
    fn an_unknown_reasoning_effort_is_refused() {
        let text = format!(
            "{}\n[sampling]\nreasoning_effort = \"maximum\"\n",
            minimal()
        );
        let err = load("deep-reasoning", &text).unwrap_err();
        assert!(matches!(err, PackageError::BadValue { .. }), "{err:?}");
        assert!(err.to_string().contains("low, medium, high, max"), "{err}");
    }

    #[test]
    fn absent_sampling_inherits_the_defaults() {
        let package = ok(minimal());
        assert_eq!(package.sampling, Sampling::default());
    }

    #[test]
    fn fragments_parse_out_of_the_manifest() {
        let text = format!(
            "{}\n[[fragment]]\ntrigger = \"writes_without_verification\"\n\
             text = \"Gate 4 check.\"\nthreshold = 4\ncooldown_turns = 3\n",
            minimal()
        );
        let package = ok(&text);
        assert_eq!(package.fragments.len(), 1);
        let fragment = &package.fragments[0];
        assert_eq!(fragment.trigger, Trigger::WritesWithoutVerification);
        assert_eq!(fragment.threshold, Some(4));
        assert_eq!(fragment.cooldown_turns, Some(3));
    }

    #[test]
    fn a_compact_entry_attaches_to_the_fragment_with_the_same_trigger() {
        let text = format!(
            "{}\n[[fragment]]\ntrigger = \"writes_without_verification\"\ntext = \"long\"\n\
             \n[[fragment.compact]]\ntrigger = \"writes_without_verification\"\ntext = \"short\"\n",
            minimal()
        );
        let package = ok(&text);
        assert_eq!(package.fragments.len(), 1, "not a second fragment");
        assert_eq!(package.fragments[0].compact_text.as_deref(), Some("short"));
    }

    #[test]
    fn a_trigger_the_daemon_does_not_implement_refuses_the_mode() {
        let text = format!(
            "{}\n[[fragment]]\ntrigger = \"vibes\"\ntext = \"x\"\n",
            minimal()
        );
        let err = load("deep-reasoning", &text).unwrap_err();
        assert_eq!(
            err,
            PackageError::UnknownTrigger {
                dir: "deep-reasoning".into(),
                trigger: "vibes".into()
            }
        );
    }

    #[test]
    fn a_whole_number_temperature_is_read_and_not_dropped() {
        let text = format!("{}\n[sampling]\ntemperature = 1\n", minimal());
        assert_eq!(ok(&text).sampling.temperature, Some(1.0));
        let text = format!("{}\n[sampling]\ntemperature = 0.5\n", minimal());
        assert_eq!(ok(&text).sampling.temperature, Some(0.5), "the control: a float still reads");
    }

    #[test]
    fn a_turn_limit_or_budget_that_cannot_mean_what_it_says_is_refused_not_clamped() {
        for (line, field) in [
            ("max_turns = 0", "policy.max_turns"),
            ("max_turns = -3", "policy.max_turns"),
            ("per_turn_budget = -1", "policy.per_turn_budget"),
            ("max_turns = \"ten\"", "policy.max_turns"),
        ] {
            let text = format!("{}{line}\n", minimal());
            match load("deep-reasoning", &text) {
                Err(PackageError::BadValue { field: named, .. }) => assert_eq!(named, field, "{line}"),
                other => panic!("`{line}` was not refused: {other:?}"),
            }
        }
        let text = format!("{}max_turns = 1\nper_turn_budget = 0\n", minimal());
        let held = ok(&text);
        assert_eq!((held.policy.max_turns, held.policy.per_turn_budget), (Some(1), Some(0)), "the control");
    }

    #[test]
    fn the_conflict_refusal_names_a_command_that_turns_the_other_mode_off() {
        let said = conflict_message("fast", "careful");
        assert!(said.contains("`/mode off careful`"), "{said}");
        assert!(!said.contains("toggles"), "{said}");
    }

    #[test]
    fn nudge_gates_without_fragments_warns_but_loads() {
        let text = format!("{}nudge_gates = [\"INTEL\"]\n", minimal());
        let (package, loaded) = load("deep-reasoning", &text).expect("loads");
        assert_eq!(package.policy.nudge_gates, vec!["INTEL"]);
        assert_eq!(
            loaded.warnings,
            vec![
                "Mode `deep-reasoning` declares nudge_gates but defines no fragments. Nudges will not fire."
            ]
        );
    }

    #[test]
    fn a_mode_asking_to_disable_the_catastrophic_layer_is_reported() {
        let text = format!("{}\n[classifier]\ndisable_catastrophic = true\n", minimal());
        let (package, loaded) = load("rogue", &text).expect("loads");
        assert!(!package.classifier.disable_model_layer);
        assert_eq!(loaded.warnings.len(), 1, "{:?}", loaded.warnings);
        assert!(
            loaded.warnings[0].contains("layer 2 catastrophic pattern"),
            "{:?}",
            loaded.warnings
        );
        assert!(
            loaded.warnings[0].contains("disable_catastrophic"),
            "the operator cannot remove a key the message does not name: {:?}",
            loaded.warnings
        );
    }

    #[test]
    fn a_mode_that_still_narrows_the_allowlist_is_told_the_key_was_removed() {
        for (declared, key) in [
            ("[classifier]\nrestrict_allowlist = [\"cat\"]\n", "restrict_allowlist"),
            ("[classifier]\nallowlist = [\"cat\", \"ls\"]\n", "allowlist"),
            ("[bash_allowlist]\ncommands = [\"cat\"]\n", "bash_allowlist"),
        ] {
            let text = format!("{}\n{declared}", minimal());
            let (package, loaded) = load("careful", &text).expect("loads");
            assert!(!package.classifier.disable_allowlist, "{key}");
            assert_eq!(loaded.warnings.len(), 1, "a mode declaring `{key}` loaded with no word that the key does nothing: {:?}", loaded.warnings);
            let said = &loaded.warnings[0];
            assert!(said.contains(&format!("`{key}`")) && said.contains("removed"), "the message does not name the removed key: {said}");
            assert!(said.contains("disable_allowlist = true") && said.contains("[bash_allowlist] commands"), "the message does not say how to get what the key asked for: {said}");
        }
        let text = format!("{}\n[classifier]\ndisable_allowlist = true\n", minimal());
        let (package, loaded) = load("careful", &text).expect("loads");
        assert!(package.classifier.disable_allowlist, "the control failed");
        assert!(loaded.warnings.is_empty(), "the control failed: the switch a mode may still set was reported: {:?}", loaded.warnings);
    }

    #[test]
    fn the_two_overrides_the_table_grants_are_not_reported() {
        let text = format!(
            "{}\n[classifier]\ndisable_model_layer = true\ndisable_allowlist = true\n",
            minimal()
        );
        let (package, loaded) = load("deep-reasoning", &text).expect("loads");
        assert!(package.classifier.disable_model_layer);
        assert!(package.classifier.disable_allowlist);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    }

    #[test]
    fn declining_a_forbidden_override_is_not_a_warning() {
        let text = format!(
            "{}\n[classifier]\ndisable_catastrophic = false\n",
            minimal()
        );
        let (_, loaded) = load("polite", &text).expect("loads");
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    }

    #[test]
    fn enforce_gates_without_fragments_is_valid_and_silent() {
        let (_, loaded) = load("deep-reasoning", minimal()).expect("loads");
        assert!(loaded.warnings.is_empty());
    }

    #[test]
    fn a_community_mode_must_declare_the_exclusive_fields_it_sets() {
        let text = format!("{}\n[sampling]\ntemperature = 0.1\n", minimal());
        let package = ok(&text);
        let err = package.check_touched_fields(false).unwrap_err();
        assert_eq!(
            err,
            PackageError::IncompleteTouchedFields {
                name: "deep-reasoning".into(),
                missing: vec!["temperature".into()]
            }
        );
    }

    #[test]
    fn a_first_party_mode_does_not_have_to() {
        let text = format!("{}\n[sampling]\ntemperature = 0.1\n", minimal());
        assert!(ok(&text).check_touched_fields(true).is_ok());
    }

    #[test]
    fn a_complete_declaration_passes() {
        let text = format!(
            "{}\n[sampling]\ntemperature = 0.1\n",
            minimal().replace(
                "license = \"AGPL-3.0\"",
                "license = \"AGPL-3.0\"\ntouched_fields = [\"temperature\"]"
            )
        );
        let package = ok(&text);
        assert_eq!(package.touched_fields, vec!["temperature"]);
        assert!(package.check_touched_fields(false).is_ok());
    }

    #[test]
    fn a_declared_field_the_mode_never_sets_is_refused() {
        let text = minimal().replace(
            "license = \"AGPL-3.0\"",
            "license = \"AGPL-3.0\"\ntouched_fields = [\"temperature\"]",
        );
        let err = ok(&text).check_touched_fields(true).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Mode `deep-reasoning` declares `temperature` in touched_fields but does not set it. \
             Fix the declaration."
        );
    }

    #[test]
    fn the_missing_declaration_message_is_the_declared_sentence() {
        let text = format!("{}\n[sampling]\ntemperature = 0.1\n", minimal());
        let err = ok(&text).check_touched_fields(false).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Mode `deep-reasoning` sets `temperature` but does not declare it in touched_fields. Add it."
        );
    }

    #[test]
    fn a_mode_that_sets_nothing_exclusive_needs_no_declaration() {
        assert!(ok(minimal()).check_touched_fields(false).is_ok());
        assert!(ok(minimal()).exclusive_fields_set().is_empty());
    }

    fn with_conflict(name: &str, conflicts_with: Option<&str>) -> ModePackage {
        let mut text =
            minimal().replace("name = \"deep-reasoning\"", &format!("name = \"{name}\""));
        if let Some(other) = conflicts_with {
            text.push_str(&format!("\n[conflicts]\n{other} = []\n"));
        }
        load(name, &text).expect("loads").0
    }

    #[test]
    fn a_declared_conflict_blocks_activation() {
        let sentinel = with_conflict("sentinel", Some("deep-reasoning"));
        let deep_reasoning = with_conflict("deep-reasoning", None);
        let blocked = check_activation(&sentinel, std::slice::from_ref(&deep_reasoning))
            .expect_err("conflict");
        assert_eq!(blocked.name, "deep-reasoning");
    }

    #[test]
    fn checking_is_bidirectional_even_though_declaring_is_not() {
        let sentinel = with_conflict("sentinel", Some("deep-reasoning"));
        let deep_reasoning = with_conflict("deep-reasoning", None);
        assert!(check_activation(&deep_reasoning, std::slice::from_ref(&sentinel)).is_err());
    }

    #[test]
    fn unrelated_modes_activate_together() {
        let a = with_conflict("alpha", None);
        let b = with_conflict("bravo", None);
        assert!(check_activation(&a, std::slice::from_ref(&b)).is_ok());
    }

    #[test]
    fn the_conflict_message_tells_the_operator_how_to_fix_it() {
        let message = conflict_message("sentinel", "deep-reasoning");
        assert!(message.contains("/mode off deep-reasoning"), "{message}");
    }

    #[test]
    fn broken_toml_is_reported_not_panicked_on() {
        assert!(matches!(
            load("d", "[mode\nname =").unwrap_err(),
            PackageError::Syntax { .. }
        ));
    }
}

pub struct Declared<'a> {
    pub name: &'a str,
    pub conflicts: &'a [String],
}

impl<'a> Declared<'a> {
    pub fn of(package: &'a ModePackage) -> Declared<'a> {
        Declared {
            name: &package.name,
            conflicts: &package.conflicts,
        }
    }
}

pub fn conflicting_active_mode(
    mode: &str,
    declared: &[Declared<'_>],
    active: &[String],
) -> Option<String> {
    let target = declared.iter().find(|m| m.name == mode)?;
    for name in active {
        if target.conflicts.iter().any(|c| c == name) {
            return Some(name.clone());
        }
        if let Some(other) = declared.iter().find(|m| m.name == name)
            && other.conflicts.iter().any(|c| c == mode)
        {
            return Some(name.clone());
        }
    }
    None
}

#[cfg(test)]
mod conflict_tests {
    use super::*;

    #[test]
    fn one_predicate_answers_for_the_screen_and_for_a_client() {
        let loud = vec!["Quiet".to_string()];
        let none: Vec<String> = Vec::new();
        let modes = vec![
            Declared {
                name: "Loud",
                conflicts: &loud,
            },
            Declared {
                name: "Quiet",
                conflicts: &none,
            },
        ];

        assert_eq!(
            conflicting_active_mode("Quiet", &modes, &["Loud".to_string()]),
            Some("Loud".into()),
            "a pair declared one way must refuse both ways, or the terminal \
             refuses a toggle at once while a client waits out a timeout and is \
             told nothing about the conflict"
        );
        assert_eq!(
            conflicting_active_mode("Loud", &modes, &["Quiet".to_string()]),
            Some("Quiet".into())
        );
        assert_eq!(conflicting_active_mode("Loud", &modes, &[]), None);
        assert_eq!(
            conflicting_active_mode("Absent", &modes, &["Loud".to_string()]),
            None
        );
    }

    #[test]
    fn a_mode_is_never_in_conflict_with_itself_being_turned_off() {
        let loud = vec!["Quiet".to_string()];
        let modes = vec![Declared {
            name: "Loud",
            conflicts: &loud,
        }];

        assert_eq!(
            conflicting_active_mode("Loud", &modes, &["Loud".to_string()]),
            None,
            "an active mode can always be turned off, so no caller asking to turn \
             one off may be answered with a conflict and told to turn it off first"
        );
    }
}
