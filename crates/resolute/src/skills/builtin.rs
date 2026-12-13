use super::manifest::{self, SkillError, SkillManifest};

pub struct Builtin {
    pub name: &'static str,
    pub manifest: &'static str,
    pub instructions: &'static str,
}

pub static BUILTINS: &[Builtin] = &[
    Builtin {
        name: "repo-triage",
        manifest: include_str!("../../assets/skills/repo-triage/resolute.toml"),
        instructions: include_str!("../../assets/skills/repo-triage/instructions.md"),
    },
    Builtin {
        name: "commit-hygiene",
        manifest: include_str!("../../assets/skills/commit-hygiene/resolute.toml"),
        instructions: include_str!("../../assets/skills/commit-hygiene/instructions.md"),
    },
    Builtin {
        name: "pr-review",
        manifest: include_str!("../../assets/skills/pr-review/resolute.toml"),
        instructions: include_str!("../../assets/skills/pr-review/instructions.md"),
    },
    Builtin {
        name: "test-runner",
        manifest: include_str!("../../assets/skills/test-runner/resolute.toml"),
        instructions: include_str!("../../assets/skills/test-runner/instructions.md"),
    },
    Builtin {
        name: "debug-flow",
        manifest: include_str!("../../assets/skills/debug-flow/resolute.toml"),
        instructions: include_str!("../../assets/skills/debug-flow/instructions.md"),
    },
    Builtin {
        name: "release-checklist",
        manifest: include_str!("../../assets/skills/release-checklist/resolute.toml"),
        instructions: include_str!("../../assets/skills/release-checklist/instructions.md"),
    },
    Builtin {
        name: "docker-compose",
        manifest: include_str!("../../assets/skills/docker-compose/resolute.toml"),
        instructions: include_str!("../../assets/skills/docker-compose/instructions.md"),
    },
    Builtin {
        name: "ci-pipeline",
        manifest: include_str!("../../assets/skills/ci-pipeline/resolute.toml"),
        instructions: include_str!("../../assets/skills/ci-pipeline/instructions.md"),
    },
    Builtin {
        name: "deps-update",
        manifest: include_str!("../../assets/skills/deps-update/resolute.toml"),
        instructions: include_str!("../../assets/skills/deps-update/instructions.md"),
    },
    Builtin {
        name: "docs-sync",
        manifest: include_str!("../../assets/skills/docs-sync/resolute.toml"),
        instructions: include_str!("../../assets/skills/docs-sync/instructions.md"),
    },
];

impl Builtin {
    pub fn load(&self) -> Result<SkillManifest, SkillError> {
        manifest::load(self.name, self.manifest).map(|loaded| SkillManifest { shipped: true, ..loaded })
    }
}

pub fn manifests() -> Vec<SkillManifest> {
    BUILTINS
        .iter()
        .filter_map(|builtin| builtin.load().ok())
        .collect()
}

pub fn instructions_for(name: &str) -> Option<&'static str> {
    BUILTINS
        .iter()
        .find(|builtin| builtin.name == name)
        .map(|builtin| builtin.instructions)
}

pub fn with_builtins(
    installed: Vec<crate::context::load::InstalledSkill>,
) -> Vec<crate::context::load::InstalledSkill> {
    let mut out = installed;
    for manifest in manifests() {
        if out.iter().any(|s| s.manifest.name == manifest.name) {
            continue;
        }
        out.push(crate::context::load::InstalledSkill {
            dir: std::path::PathBuf::new(),
            trust: crate::skills::Trust::CoreVerified,
            manifest,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_loads() {
        for builtin in BUILTINS {
            builtin.load().unwrap_or_else(|err| {
                panic!("built-in `{}` does not parse: {err:?}", builtin.name)
            });
        }
        assert_eq!(manifests().len(), BUILTINS.len());
    }

    #[test]
    fn the_directory_name_and_the_declared_name_agree() {
        for builtin in BUILTINS {
            assert_eq!(
                builtin.load().expect("parses").name,
                builtin.name,
                "`{}`'s manifest declares a different name",
                builtin.name
            );
        }
    }

    #[test]
    fn ten_ship_and_no_others() {
        assert_eq!(BUILTINS.len(), 10);
        for name in ["secrets-audit", "config-layering"] {
            assert!(
                !BUILTINS.iter().any(|b| b.name == name),
                "`{name}` is not a shipped skill and is compiled in"
            );
        }
    }

    #[test]
    fn every_builtin_has_instructions_to_load() {
        for builtin in BUILTINS {
            let body = builtin.instructions.trim();
            assert!(!body.is_empty(), "`{}` has no instructions", builtin.name);
            assert!(
                body.len() > 400,
                "`{}`'s instructions are {} bytes, which is a stub rather than a \
                 procedure",
                builtin.name,
                body.len()
            );
            assert_eq!(instructions_for(builtin.name), Some(builtin.instructions));
        }
        assert_eq!(instructions_for("no-such-skill"), None);
    }

    #[test]
    fn every_builtin_encodes_a_procedure_rather_than_an_explanation() {
        for builtin in BUILTINS {
            let body = builtin.instructions;
            let steps = body
                .lines()
                .filter(|line| {
                    let t = line.trim_start();
                    t.starts_with("## ") && t.chars().any(|c| c.is_ascii_digit())
                })
                .count();
            assert!(
                steps >= 3,
                "`{}` has {steps} numbered steps: an explainer, not a procedure",
                builtin.name
            );
            let lowered = body.to_lowercase();
            assert!(
                ["stop", "do not", "never", "refuse"]
                    .iter()
                    .any(|marker| lowered.contains(marker)),
                "`{}` names nothing it will not do, so it is advice rather than \
                 a discipline",
                builtin.name
            );
        }
    }

    #[test]
    fn there_is_one_list_of_what_ships_and_it_is_this_one() {
        for skill in manifests() {
            assert!(
                BUILTINS.iter().any(|b| b.name == skill.name),
                "{} is loaded and not shipped",
                skill.name
            );
            assert!(
                !skill.summary.trim().is_empty(),
                "{} has no purpose",
                skill.name
            );
        }
        assert_eq!(manifests().len(), BUILTINS.len());
    }

    #[test]
    fn no_two_builtins_share_a_name() {
        let mut names: Vec<&str> = BUILTINS.iter().map(|b| b.name).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before, "two built-ins share a name");
    }

    #[test]
    fn every_builtin_is_invocable_both_ways() {
        for skill in manifests() {
            assert!(
                skill.model_invocable,
                "{} is hidden from the model",
                skill.name
            );
            assert!(
                skill.user_invocable,
                "{} cannot be invoked by name",
                skill.name
            );
        }
    }

    #[test]
    fn an_installed_skill_of_the_same_name_wins() {
        let theirs = crate::context::load::InstalledSkill {
            manifest: manifest::load(
                "pr-review",
                "[skill]\nname = \"pr-review\"\nversion = \"9.9.9\"\n\
                 summary = \"mine\"\nwhen_to_use = \"Use this on request.\"\n\
                 license = \"MIT\"\n",
            )
            .expect("the operator's own manifest parses"),
            dir: std::path::PathBuf::from("/home/op/.resolute/skills/pr-review"),
            trust: crate::skills::Trust::Unverified,
        };

        let merged = with_builtins(vec![theirs]);
        let found = merged
            .iter()
            .find(|s| s.manifest.name == "pr-review")
            .expect("still there");
        assert_eq!(
            found.manifest.version, "9.9.9",
            "the built-in shadowed the operator's own skill"
        );
        assert_eq!(
            merged
                .iter()
                .filter(|s| s.manifest.name == "pr-review")
                .count(),
            1,
            "both copies were listed"
        );
        assert_eq!(merged.len(), BUILTINS.len());
    }

    #[test]
    fn the_built_ins_are_listed_when_nothing_is_installed() {
        let merged = with_builtins(Vec::new());
        assert_eq!(merged.len(), BUILTINS.len());
        assert!(
            merged
                .iter()
                .all(|s| s.trust == crate::skills::Trust::CoreVerified),
            "a skill inside the signed binary is not core-verified"
        );
    }

    #[test]
    fn a_builtin_declares_no_permissions_it_does_not_need() {
        for (builtin, skill) in BUILTINS.iter().zip(manifests()) {
            assert!(
                skill.permissions.is_none(),
                "`{}` declares permissions; a skill is instructions only",
                builtin.name
            );
        }
    }

    #[test]
    fn every_builtin_is_inline_rather_than_a_spawned_child() {
        for skill in manifests() {
            assert_eq!(
                skill.execution,
                manifest::ExecutionContext::Inline,
                "{} spawns a child session",
                skill.name
            );
        }
    }
}

#[cfg(test)]
mod slot_tests {

    use super::*;
    use crate::skills::disclosure::{Entry, Stage, build_slot};

    fn entries() -> Vec<Entry> {
        manifests()
            .into_iter()
            .map(|skill| Entry {
                name: skill.name,
                trust: crate::skills::Trust::CoreVerified,
                index_line: skill.index_line.trim().to_string(),
                when_to_use: skill.when_to_use.trim().to_string(),
                stage: Stage::IndexLine,
            })
            .collect()
    }

    #[test]
    fn the_ten_fit_the_default_slot_budget_uncompressed() {
        let entries = entries();
        let slot = build_slot(
            &entries,
            crate::skills::disclosure::DEFAULT_SLOT_BUDGET_TOKENS,
        );
        assert_eq!(
            slot.warning, None,
            "the shipped skills do not fit the default slot budget, so every install \
             starts over budget and is told to install fewer skills"
        );
        assert_eq!(slot.lines.len(), BUILTINS.len());
        for skill in manifests() {
            assert!(
                slot.lines
                    .iter()
                    .any(|line| line == skill.index_line.trim()),
                "`{}` was compressed out of its index line at the default budget",
                skill.name
            );
        }
    }

    #[test]
    fn there_is_headroom_for_the_operators_own_skills() {
        let used: usize = build_slot(&entries(), usize::MAX)
            .lines
            .iter()
            .map(|line| line.chars().count())
            .sum::<usize>()
            / 4;
        let budget = crate::skills::disclosure::DEFAULT_SLOT_BUDGET_TOKENS;
        assert!(
            used * 3 <= budget * 2,
            "the ten shipped skills use about {used} of {budget} tokens, leaving \
             too little room for the operator's own before the slot compresses"
        );
    }
}
