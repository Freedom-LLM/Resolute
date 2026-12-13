use super::package::{self, Loaded, ModePackage, PackageError};

pub struct Builtin {
    pub name: &'static str,
    pub manifest: &'static str,
    pub layers: &'static [(&'static str, &'static str)],
}

pub static BUILTINS: &[Builtin] = &[Builtin {
    name: "deep-reasoning",
    manifest: include_str!("../../assets/modes/deep-reasoning/resolute.toml"),
    layers: &[(
        "layer_full.md",
        include_str!("../../assets/modes/deep-reasoning/layer_full.md"),
    )],
}];

impl Builtin {
    pub fn load(&self) -> Result<(ModePackage, Loaded), PackageError> {
        let (mut package, loaded) = package::load(self.name, self.manifest)?;

        package.layer_full = self.resolve("full", &package.layer_full)?;
        if let Some(compact) = package.layer_compact.clone() {
            package.layer_compact = Some(self.resolve("compact", &compact)?);
        }
        Ok((package, loaded))
    }

    fn resolve(&self, field: &'static str, value: &str) -> Result<String, PackageError> {
        let trimmed = value.trim();
        if !trimmed.ends_with(".md") {
            return Ok(value.to_string());
        }
        self.layers
            .iter()
            .find(|(name, _)| *name == trimmed)
            .map(|(_, text)| (*text).to_string())
            .ok_or_else(|| PackageError::MissingLayerFile {
                dir: self.name.to_string(),
                field,
                file: trimmed.to_string(),
            })
    }
}

pub fn packages() -> Vec<ModePackage> {
    BUILTINS
        .iter()
        .filter_map(|builtin| builtin.load().ok().map(|(package, _)| package))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_loads() {
        for builtin in BUILTINS {
            let result = builtin.load();
            assert!(
                result.is_ok(),
                "built-in mode `{}` does not load: {:?}",
                builtin.name,
                result.err()
            );
        }
        assert_eq!(packages().len(), BUILTINS.len());
    }

    #[test]
    fn deep_reasoning_is_present_and_is_the_package_described() {
        let deep_reasoning = packages()
            .into_iter()
            .find(|p| p.name == "deep-reasoning")
            .expect("Deep Reasoning Mode is a built-in mode package and was not found");

        assert_eq!(deep_reasoning.version, "1.0.0");
        assert_eq!(deep_reasoning.summary, "Five-gate hard-task discipline");
        assert_eq!(deep_reasoning.license, "AGPL-3.0");
        assert!(
            deep_reasoning.policy.enforce_gates.is_empty(),
            "Deep Reasoning hard-blocks nothing: {:?}",
            deep_reasoning.policy.enforce_gates
        );
        assert_eq!(
            deep_reasoning.policy.nudge_gates,
            vec!["SCOPE", "INTEL", "ATTACK", "VERIFY", "REPORT"],
            "every gate nudges, so none of the five is silently unenforced"
        );
        assert!(deep_reasoning.policy.failure_recovery);
        assert_eq!(deep_reasoning.sampling.temperature, Some(0.2));
        assert_eq!(deep_reasoning.fragments.len(), 2);
    }

    #[test]
    fn the_layer_reference_is_resolved_to_text_not_left_as_a_filename() {
        let deep_reasoning = packages()
            .into_iter()
            .find(|p| p.name == "deep-reasoning")
            .unwrap();
        assert_ne!(deep_reasoning.layer_full.trim(), "layer_full.md");
        assert!(
            deep_reasoning.layer_full.len() > 1000,
            "the layer text is too short to be the full layer document: {} bytes",
            deep_reasoning.layer_full.len()
        );
    }

    #[test]
    fn the_layer_text_is_verbatim() {
        let deep_reasoning = packages()
            .into_iter()
            .find(|p| p.name == "deep-reasoning")
            .unwrap();
        let text = &deep_reasoning.layer_full;

        assert!(text.starts_with("DEEP REASONING MODE  -  hard-task discipline. Active."));
        for gate in ["SCOPE", "INTEL", "ATTACK", "VERIFY", "REPORT"] {
            assert!(text.contains(gate), "gate {gate} is missing from the layer");
        }
        for token in ["DONE", "KNOWN", "ASSUMED", "VERIFIED"] {
            assert!(text.contains(token), "token anchor {token} is missing");
        }
        assert!(text.trim_end().ends_with(
            "One gate at a time. Announce it. DONE before work. Evidence before design. \
             Attack before commit. Observe before report. Failure → SCOPE."
        ));
    }

    #[test]
    fn the_gate_progression_parses_out_of_the_layer_text() {
        let deep_reasoning = packages()
            .into_iter()
            .find(|p| p.name == "deep-reasoning")
            .unwrap();
        let gates = crate::modes::gates::gate_list(&deep_reasoning.layer_full);
        assert_eq!(gates, vec!["SCOPE", "INTEL", "ATTACK", "VERIFY", "REPORT"]);
    }

    #[test]
    fn a_builtin_satisfies_the_same_validation_an_installed_package_must() {
        let deep_reasoning = packages()
            .into_iter()
            .find(|p| p.name == "deep-reasoning")
            .unwrap();
        assert!(
            deep_reasoning
                .touched_fields
                .iter()
                .any(|f| f == "temperature")
        );
        assert!(deep_reasoning.check_touched_fields(true).is_ok());
        assert!(
            deep_reasoning.check_touched_fields(false).is_ok(),
            "Deep Reasoning would be rejected if it were community-published"
        );
    }
}
