use crate::events::LicenseClass;
use crate::gateway::manifest::InstructionTier;
use crate::storage::Layout;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Assignment {
    pub license_class: LicenseClass,
    pub instruction_tier: InstructionTier,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    UserOverride,
    Embedded,
    Default,
}

pub const DEFAULT_ASSIGNMENT: Assignment = Assignment {
    license_class: LicenseClass::Proprietary,
    instruction_tier: InstructionTier::Medium,
};

pub fn not_in_registry_notice(id: &str) -> String {
    format!(
        "Model `{id}` is not on the license list built into Resolute. License class defaults to `proprietary`. \
         If you know its license, override with `--license-class`, which takes \
         own, permissive-reviewed, restricted or proprietary."
    )
}

pub static EMBEDDED: &[(&str, LicenseClass, InstructionTier)] = &[
    (
        "z-ai/glm-5.2",
        LicenseClass::Proprietary,
        InstructionTier::High,
    ),
    (
        "anthropic/claude-sonnet-4",
        LicenseClass::Proprietary,
        InstructionTier::High,
    ),
    (
        "meta/llama-3-8b-instruct",
        LicenseClass::PermissiveReviewed,
        InstructionTier::Medium,
    ),
    (
        "meta/llama-3-70b-instruct",
        LicenseClass::PermissiveReviewed,
        InstructionTier::High,
    ),
];

fn embedded_lookup(id: &str) -> Option<Assignment> {
    EMBEDDED.iter().find(|(model, _, _)| *model == id).map(
        |(_, license_class, instruction_tier)| Assignment {
            license_class: *license_class,
            instruction_tier: *instruction_tier,
        },
    )
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overrides {
    entries: Vec<(String, Option<LicenseClass>, Option<InstructionTier>)>,
}

impl Overrides {
    pub fn empty() -> Overrides {
        Overrides::default()
    }

    pub fn parse(body: &str) -> (Overrides, Vec<String>) {
        let mut warnings = Vec::new();
        let doc: toml_edit::DocumentMut = match body.parse() {
            Ok(doc) => doc,
            Err(err) => {
                warnings.push(format!(
                    "license-overrides.toml is not valid TOML ({err}). Ignoring it; \
                     the embedded registry still applies. Use `resolute models edit` \
                     rather than editing this file by hand."
                ));
                return (Overrides::empty(), warnings);
            }
        };

        let mut entries = Vec::new();
        if let Some(array) = doc.get("model").and_then(|m| m.as_array_of_tables()) {
            for table in array.iter() {
                let Some(id) = table.get("id").and_then(|v| v.as_str()) else {
                    warnings.push(
                        "license-overrides.toml has a [[model]] entry with no id. Skipping it."
                            .to_string(),
                    );
                    continue;
                };
                let license = table
                    .get("license_class")
                    .and_then(|v| v.as_str())
                    .and_then(LicenseClass::parse);
                let tier = table
                    .get("instruction_tier")
                    .and_then(|v| v.as_str())
                    .and_then(InstructionTier::parse);
                if license.is_none() && tier.is_none() {
                    warnings.push(format!(
                        "license-overrides.toml entry for `{id}` sets neither a valid \
                         license_class nor a valid instruction_tier. Skipping it."
                    ));
                    continue;
                }
                entries.push((id.to_string(), license, tier));
            }
        }
        (Overrides { entries }, warnings)
    }

    pub fn load(layout: &Layout) -> (Overrides, Vec<String>) {
        match crate::storage::atomic::read_regular_text(layout.license_overrides()) {
            Ok(body) => Overrides::parse(&body),
            Err(_) => (Overrides::empty(), Vec::new()),
        }
    }

    fn lookup(&self, id: &str) -> Option<(Option<LicenseClass>, Option<InstructionTier>)> {
        self.entries
            .iter()
            .find(|(model, _, _)| model == id)
            .map(|(_, license, tier)| (*license, *tier))
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn tier_override(&self, id: &str) -> Option<InstructionTier> {
        self.lookup(id).and_then(|(_, tier)| tier)
    }
}

pub fn resolve(id: &str, overrides: &Overrides) -> (Assignment, Source) {
    let embedded = embedded_lookup(id);
    let base = embedded.unwrap_or(DEFAULT_ASSIGNMENT);

    match overrides.lookup(id) {
        Some((license, tier)) => (
            Assignment {
                license_class: license.unwrap_or(base.license_class),
                instruction_tier: tier.unwrap_or(base.instruction_tier),
            },
            Source::UserOverride,
        ),
        None if embedded.is_some() => (base, Source::Embedded),
        None => (DEFAULT_ASSIGNMENT, Source::Default),
    }
}

pub fn stated_license_class(id: &str, overrides: &Overrides) -> Option<LicenseClass> {
    overrides.lookup(id).and_then(|(license, _)| license).or_else(|| embedded_lookup(id).map(|assignment| assignment.license_class))
}

pub fn license_class_of(
    installed: &[crate::gateway::store::Entry],
    overrides: &Overrides,
    id: &str,
    config: Option<&crate::config::Config>,
) -> LicenseClass {
    installed
        .iter()
        .find(|entry| entry.manifest.id == id)
        .and_then(|entry| LicenseClass::parse(&entry.manifest.license_class))
        .or_else(|| overrides.lookup(id).and_then(|(license, _)| license))
        .or_else(|| declared_in_config(config, id))
        .unwrap_or_else(|| resolve(id, overrides).0.license_class)
}

pub fn declared_in_config(config: Option<&crate::config::Config>, id: &str) -> Option<LicenseClass> {
    let config = config?;
    let named = config.get("model.id").and_then(|entry| entry.node.as_str())?;
    if named != id {
        return None;
    }
    config
        .get("model.license_class")
        .and_then(|entry| entry.node.as_str())
        .and_then(LicenseClass::parse)
}

pub fn class_for_provider(provider: &str) -> LicenseClass {
    match crate::cli::providers::find(provider).is_some_and(crate::cli::providers::Provider::is_local) {
        true => LicenseClass::Own,
        false => LicenseClass::Proprietary,
    }
}

pub const FROZEN_AT_CONFIG_TIME: &str = "A model's license class is set when the model is added and cannot be changed \
     mid-session. To change it, remove and re-add the model.";

#[cfg(test)]
mod tests {
    use super::*;

    fn overrides(body: &str) -> Overrides {
        Overrides::parse(body).0
    }

    #[test]
    fn an_unknown_model_fails_safe_to_proprietary() {
        let (assignment, source) = resolve("nobody/knows-this", &Overrides::empty());
        assert_eq!(assignment.license_class, LicenseClass::Proprietary);
        assert_eq!(assignment.instruction_tier, InstructionTier::Medium);
        assert_eq!(source, Source::Default);
    }

    #[test]
    fn a_curated_model_comes_from_the_embedded_registry() {
        let (assignment, source) = resolve("meta/llama-3-70b-instruct", &Overrides::empty());
        assert_eq!(assignment.license_class, LicenseClass::PermissiveReviewed);
        assert_eq!(assignment.instruction_tier, InstructionTier::High);
        assert_eq!(source, Source::Embedded);
    }

    #[test]
    fn the_operator_override_beats_the_embedded_registry() {
        let o = overrides(
            r#"
[[model]]
id = "meta/llama-3-70b-instruct"
license_class = "own"
instruction_tier = "medium"
"#,
        );
        let (assignment, source) = resolve("meta/llama-3-70b-instruct", &o);
        assert_eq!(assignment.license_class, LicenseClass::Own);
        assert_eq!(assignment.instruction_tier, InstructionTier::Medium);
        assert_eq!(source, Source::UserOverride);
    }

    #[test]
    fn a_tier_only_override_does_not_reset_the_license_class() {
        let o = overrides(
            r#"
[[model]]
id = "meta/llama-3-8b-instruct"
instruction_tier = "high"
"#,
        );
        let (assignment, source) = resolve("meta/llama-3-8b-instruct", &o);
        assert_eq!(assignment.instruction_tier, InstructionTier::High);
        assert_eq!(
            assignment.license_class,
            LicenseClass::PermissiveReviewed,
            "the embedded class must survive a tier-only override"
        );
        assert_eq!(source, Source::UserOverride);
    }

    #[test]
    fn a_class_only_override_keeps_the_embedded_tier() {
        let o = overrides(
            r#"
[[model]]
id = "meta/llama-3-70b-instruct"
license_class = "own"
"#,
        );
        let (assignment, _) = resolve("meta/llama-3-70b-instruct", &o);
        assert_eq!(assignment.license_class, LicenseClass::Own);
        assert_eq!(assignment.instruction_tier, InstructionTier::High);
    }

    #[test]
    fn an_override_for_an_uncurated_model_starts_from_the_default() {
        let o = overrides(
            r#"
[[model]]
id = "custom/my-finetune"
license_class = "own"
"#,
        );
        let (assignment, source) = resolve("custom/my-finetune", &o);
        assert_eq!(assignment.license_class, LicenseClass::Own);
        assert_eq!(assignment.instruction_tier, InstructionTier::Medium);
        assert_eq!(source, Source::UserOverride);
    }

    #[test]
    fn overrides_still_win_after_a_release_curates_the_model() {
        let o = overrides(
            r#"
[[model]]
id = "z-ai/glm-5.2"
license_class = "own"
"#,
        );
        assert!(embedded_lookup("z-ai/glm-5.2").is_some());
        assert_eq!(
            resolve("z-ai/glm-5.2", &o).0.license_class,
            LicenseClass::Own
        );
    }

    #[test]
    fn the_override_file_example_parses() {
        let o = overrides(
            r#"
[[model]]
id = "custom/my-finetune"
license_class = "own"
instruction_tier = "medium"

[[model]]
id = "local/llama-3-8b.gguf"
license_class = "own"
instruction_tier = "medium"
"#,
        );
        assert!(!o.is_empty());
        assert_eq!(
            resolve("local/llama-3-8b.gguf", &o).0.license_class,
            LicenseClass::Own
        );
    }

    #[test]
    fn a_malformed_override_file_is_ignored_rather_than_fatal() {
        let (o, warnings) = Overrides::parse("[[model\nid = ");
        assert!(o.is_empty());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("Ignoring it"));
        assert_eq!(
            resolve("z-ai/glm-5.2", &o).1,
            Source::Embedded,
            "the embedded registry still applies"
        );
    }

    #[test]
    fn an_entry_with_no_id_is_skipped_with_a_warning() {
        let (o, warnings) = Overrides::parse("[[model]]\nlicense_class = \"own\"\n");
        assert!(o.is_empty());
        assert!(warnings[0].contains("no id"));
    }

    #[test]
    fn an_entry_with_nothing_valid_is_skipped() {
        let (o, warnings) =
            Overrides::parse("[[model]]\nid = \"x\"\nlicense_class = \"invented\"\n");
        assert!(o.is_empty());
        assert!(warnings[0].contains("neither"));
    }

    #[test]
    fn an_absent_override_file_is_not_an_error() {
        let layout = Layout::at("/tmp/resolute-no-such-registry-dir");
        let (o, warnings) = Overrides::load(&layout);
        assert!(o.is_empty());
        assert!(warnings.is_empty());
    }

    #[test]
    fn ollama_and_vllm_are_local_even_though_they_use_the_openai_adapter() {
        for provider in ["ollama", "llamacpp", "lmstudio", "vllm"] {
            assert_eq!(
                class_for_provider(provider),
                LicenseClass::Own,
                "{provider}"
            );
        }
        for provider in ["openrouter", "anthropic", "custom", "openai"] {
            assert_eq!(
                class_for_provider(provider),
                LicenseClass::Proprietary,
                "{provider}"
            );
        }
    }

    #[test]
    fn a_custom_endpoint_defaults_to_proprietary() {
        assert_eq!(class_for_provider("custom"), LicenseClass::Proprietary);
    }

    #[test]
    fn the_uncurated_notice_tells_the_operator_how_to_override() {
        let notice = not_in_registry_notice("custom/mine");
        assert!(notice.contains("not on the license list built into Resolute"));
        assert!(notice.contains("defaults to `proprietary`"));
        assert!(notice.contains("--license-class"));
        for class in ["own", "permissive-reviewed", "restricted", "proprietary"] {
            assert!(
                notice.contains(class),
                "the notice offers a choice that leaves out `{class}`: {notice}"
            );
        }
    }

    #[test]
    fn every_embedded_entry_is_well_formed() {
        let mut ids: Vec<&str> = EMBEDDED.iter().map(|(id, _, _)| *id).collect();
        let before = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(
            ids.len(),
            before,
            "duplicate model ids in the embedded registry"
        );
        for (id, _, _) in EMBEDDED {
            assert!(!id.is_empty());
        }
    }

    #[test]
    fn no_embedded_entry_claims_restricted() {
        for (id, class, _) in EMBEDDED {
            assert_ne!(*class, LicenseClass::Restricted, "{id}");
        }
    }

    #[test]
    fn all_four_license_classes_exist_and_round_trip() {
        for class in [
            LicenseClass::Own,
            LicenseClass::PermissiveReviewed,
            LicenseClass::Restricted,
            LicenseClass::Proprietary,
        ] {
            assert_eq!(LicenseClass::parse(class.as_str()), Some(class));
        }
    }
}
