use super::manifest::SkillManifest;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fired {
    pub skill: String,
    pub path: String,
    pub glob: String,
    pub losers: Vec<String>,
}

pub fn paths_in_call(tool: &str, args: &serde_json::Map<String, serde_json::Value>) -> Vec<String> {
    if tool == "Bash" {
        return args
            .get("command")
            .and_then(|v| v.as_str())
            .map(paths_in_command)
            .unwrap_or_default();
    }
    crate::tools::call::path_args(tool)
        .iter()
        .filter_map(|key| args.get(*key).and_then(|v| v.as_str()))
        .map(str::to_string)
        .collect()
}

fn paths_in_command(command: &str) -> Vec<String> {
    let read = crate::sandbox::catastrophic::read_as_a_shell_would(command);
    let mut out: Vec<String> = Vec::new();
    for raw in read.split([' ', '\t', '\n', ';', '|', '&', '(', ')', '<', '>']) {
        let word = raw.trim().trim_matches(['"', '\'']);
        let token = match word.split_once('=') {
            Some((_, value)) => value.trim_matches(['"', '\'']),
            None if word.starts_with('-') => continue,
            None => word,
        };
        if token.is_empty() || token.starts_with('-') {
            continue;
        }
        if !out.iter().any(|seen| seen == token) {
            out.push(token.to_string());
        }
    }
    out
}

fn inside_the_project(project: &std::path::Path, path: &str) -> Option<String> {
    use std::path::Component;
    let given = std::path::Path::new(path);
    let relative = match given.strip_prefix(project) {
        Ok(inside) => inside.to_path_buf(),
        Err(_) if given.is_absolute() => return None,
        Err(_) => given.to_path_buf(),
    };
    let mut kept: Vec<String> = Vec::new();
    for part in relative.components() {
        match part {
            Component::Normal(name) => kept.push(name.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir => {
                kept.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!kept.is_empty()).then(|| kept.join("/"))
}

pub fn fired(
    installed: &[SkillManifest],
    trust_of: impl Fn(&str) -> super::Trust,
    tool: &str,
    args: &serde_json::Map<String, serde_json::Value>,
    already: &[String],
    project: &std::path::Path,
) -> Option<Fired> {
    let paths: Vec<String> = paths_in_call(tool, args)
        .iter()
        .filter_map(|path| inside_the_project(project, path))
        .collect();
    if paths.is_empty() {
        return None;
    }

    let mut candidates: Vec<Candidate<'_>> = Vec::new();
    for skill in installed {
        if skill.triggers.paths.is_empty() || already.contains(&skill.name) {
            continue;
        }
        if !skill.model_invocable {
            continue;
        }
        let trust = trust_of(&skill.name);
        if !trust.may_auto_load() {
            continue;
        }
        let best = paths
            .iter()
            .filter_map(|path| {
                skill
                    .triggers
                    .matching_glob(tool, path)
                    .map(|glob| (super::manifest::glob_specificity(glob), path, glob))
            })
            .min_by(|a, b| a.0.cmp(&b.0));
        if let Some((specificity, path, glob)) = best {
            candidates.push(Candidate {
                trust,
                specificity,
                skill,
                path,
                glob,
            });
        }
    }

    candidates.sort_by(|a, b| {
        a.trust
            .cmp(&b.trust)
            .then_with(|| a.specificity.cmp(&b.specificity))
            .then_with(|| a.skill.name.cmp(&b.skill.name))
    });
    let winner = candidates.first()?;
    Some(Fired {
        skill: winner.skill.name.clone(),
        path: winner.path.clone(),
        glob: winner.glob.to_string(),
        losers: candidates
            .iter()
            .skip(1)
            .map(|c| c.skill.name.clone())
            .collect(),
    })
}

struct Candidate<'a> {
    trust: super::Trust,
    specificity: (isize, usize, usize),
    skill: &'a SkillManifest,
    path: &'a String,
    glob: &'a str,
}

pub fn status_lines(skill: &SkillManifest, trust: super::Trust) -> Vec<String> {
    if skill.triggers.paths.is_empty() {
        return Vec::new();
    }
    let watching = skill.triggers.paths.join(", ");
    let on = if skill.triggers.tools.is_empty() {
        "any tool".to_string()
    } else {
        skill.triggers.tools.join(", ")
    };

    let mut lines = Vec::new();
    if !skill.model_invocable {
        lines.push(format!(
            "triggers: {watching} - DECLARED AND IGNORED. A file trigger fires on a tool call \
             the model chose to make, so honoring one on a `model_invocable = false` skill \
             would be the self-trigger that flag forbids. Set it true, or invoke the \
             skill yourself."
        ));
    } else if !trust.may_auto_load() {
        lines.push(format!(
            "triggers: {watching} - DECLARED AND IGNORED. This one is {}, and no signature \
             on it verifies against a key this machine holds. Install it from a source this \
             machine can verify, or invoke it explicitly.",
            trust.as_str()
        ));
    } else {
        lines.push(format!("triggers: {watching} (on {on})"));
    }

    if !super::hooks::declared(skill).is_empty() {
        lines.push(
            "triggers + hooks: the `skill_loaded` hook does not fire on a file trigger. \
             Auto-loading puts the skill's summary in front of the model; the hook \
             fires when the skill is invoked."
                .to_string(),
        );
    }
    lines
}

pub fn notice(skill: &SkillManifest, path: &str) -> String {
    format!(
        "[resolute: skill available] `{}` matches the file you just touched ({path}).\n\
         {}\n\
         When to use: {}\n\
         Invoke it with `{}` for the full instructions.",
        skill.name,
        skill.summary.trim(),
        skill.when_to_use.trim(),
        super::invoke::tool_name(&skill.name)
    )
}

pub fn summary_for_the_conversation(skill: &SkillManifest) -> String {
    format!(
        "[resolute: skill summary the operator expanded] `{}`\n\
         {}\n\
         When to use: {}\n\
         Invoke it with `{}` for the full instructions.",
        skill.name,
        skill.summary.trim(),
        skill.when_to_use.trim(),
        super::invoke::tool_name(&skill.name)
    )
}

pub fn screen_notice(fired: &Fired) -> String {
    let mut line = format!(
        "Skill `{}` matched {} and its summary was added to the conversation.",
        fired.skill, fired.path
    );
    if !fired.losers.is_empty() {
        line.push_str(&format!(
            " Also matched, not loaded: {}.",
            fired.losers.join(", ")
        ));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::Trust;

    fn skill(name: &str, globs: &[&str], model_invocable: bool) -> SkillManifest {
        let text = format!(
            "[skill]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"Does {name}\"\n\
             when_to_use = \"Use for {name}.\"\nlicense = \"MIT\"\n\
             model_invocable = {model_invocable}\n\
             [triggers]\npaths = [{}]\n",
            globs
                .iter()
                .map(|g| format!("\"{g}\""))
                .collect::<Vec<_>>()
                .join(", ")
        );
        crate::skills::manifest::load(name, &text).expect("fixture manifest")
    }

    fn args(pairs: &[(&str, &str)]) -> serde_json::Map<String, serde_json::Value> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), serde_json::Value::from(*v)))
            .collect()
    }

    #[test]
    fn a_read_of_a_matching_path_fires_the_skill() {
        let installed = vec![skill("rustdoc", &["**/*.rs"], true)];
        let hit = fired(
            &installed,
            |_| Trust::Community,
            "Read",
            &args(&[("path", "src/main.rs")]),
            &[],
            std::path::Path::new("/project"),
        )
        .expect("a match");
        assert_eq!(hit.skill, "rustdoc");
        assert_eq!(hit.path, "src/main.rs");
    }

    #[test]
    fn a_trigger_reads_paths_from_the_project_root_and_nowhere_else() {
        let installed = vec![skill("rustdoc", &["**/*.rs"], true)];
        let project = std::path::Path::new("/project");
        let on = |path: &str| {
            fired(&installed, |_| Trust::Community, "Read", &args(&[("path", path)]), &[], project)
        };
        assert_eq!(on("/project/src/main.rs").map(|hit| hit.path), Some("src/main.rs".to_string()));
        assert_eq!(on("./src/../src/main.rs").map(|hit| hit.path), Some("src/main.rs".to_string()));
        assert!(on("../other/lib.rs").is_none(), "a path out of the project fired a trigger");
        assert!(on("/elsewhere/lib.rs").is_none(), "an absolute path outside fired a trigger");
        assert_eq!(on("src/main.rs").map(|hit| hit.glob), Some("**/*.rs".to_string()));
    }

    #[test]
    fn a_bash_word_with_no_slash_or_dot_and_a_value_after_equals_are_paths_too() {
        let installed = vec![
            skill("docker", &["Dockerfile"], true),
            skill("rustdoc", &["**/*.rs"], true),
        ];
        let project = std::path::Path::new("/project");
        let on = |command: &str| {
            fired(&installed, |_| Trust::Community, "Bash", &args(&[("command", command)]), &[], project)
                .map(|hit| hit.skill)
        };
        assert_eq!(on("cat Dockerfile"), Some("docker".to_string()));
        assert_eq!(on("rustfmt --config-path=src/main.rs"), Some("rustdoc".to_string()));
        assert_eq!(on("cargo build"), None);
    }

    #[test]
    fn a_bash_command_fires_it_too() {
        let installed = vec![skill("rustdoc", &["**/*.rs"], true)];
        for command in [
            "cat src/main.rs",
            "wc -l src/main.rs",
            "cat README.md && cat src/main.rs",
            "grep -n foo \"src/main.rs\"",
        ] {
            assert!(
                fired(
                    &installed,
                    |_| Trust::Community,
                    "Bash",
                    &args(&[("command", command)]),
                    &[],
                    std::path::Path::new("/project"),
                )
                .is_some(),
                "{command}"
            );
        }
        assert!(
            fired(
                &installed,
                |_| Trust::Community,
                "Bash",
                &args(&[("command", "ls -la")]),
                &[],
                std::path::Path::new("/project"),
            )
            .is_none()
        );
    }

    #[test]
    fn an_unverified_skill_never_auto_loads() {
        let installed = vec![skill("rustdoc", &["**/*.rs"], true)];
        assert!(
            fired(
                &installed,
                |_| Trust::Unverified,
                "Read",
                &args(&[("path", "src/main.rs")]),
                &[],
                std::path::Path::new("/project"),
            )
            .is_none()
        );
    }

    #[test]
    fn a_skill_the_model_may_not_invoke_cannot_be_self_triggered() {
        let installed = vec![skill("private", &["**/*.rs"], false)];
        assert!(
            fired(
                &installed,
                |_| Trust::CoreVerified,
                "Read",
                &args(&[("path", "src/main.rs")]),
                &[],
                std::path::Path::new("/project"),
            )
            .is_none()
        );
    }

    #[test]
    fn a_skill_with_no_triggers_says_nothing_about_them() {
        let installed = skill("plain", &[], true);
        assert!(status_lines(&installed, Trust::Community).is_empty());
    }

    #[test]
    fn a_working_trigger_says_what_it_watches() {
        let installed = skill("rustdoc", &["src/**/*.rs"], true);
        let lines = status_lines(&installed, Trust::Community);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("src/**/*.rs"));
        assert!(!lines[0].contains("IGNORED"));
    }

    #[test]
    fn every_way_a_trigger_is_inert_is_said_out_loud() {
        let uninvocable = skill("locked", &["**/*.rs"], false);
        let lines = status_lines(&uninvocable, Trust::CoreVerified);
        assert!(lines[0].contains("IGNORED"), "{:?}", lines[0]);
        assert!(lines[0].contains("model_invocable"));

        let stranger = skill("stranger", &["**/*.rs"], true);
        let lines = status_lines(&stranger, Trust::Unverified);
        assert!(lines[0].contains("IGNORED"), "{:?}", lines[0]);
        assert!(lines[0].contains("unverified"));

        let both = skill("both", &["**/*.rs"], false);
        let lines = status_lines(&both, Trust::Unverified);
        assert!(lines[0].contains("model_invocable"));
    }

    #[test]
    fn a_skill_carrying_triggers_and_hooks_is_told_the_hook_will_not_fire() {
        let text = "[skill]\nname = \"dockerish\"\nversion = \"1.0.0\"\nsummary = \"Docker\"\n\
                    when_to_use = \"Use for docker.\"\nlicense = \"MIT\"\n\
                    [triggers]\npaths = [\"Dockerfile\"]\n\
                    [[hooks]]\nevent = \"skill_loaded\"\ncommand = \"docker --version\"\n\
                    inject_output = true\n";
        let manifest = crate::skills::manifest::load("dockerish", text).expect("fixture");
        let lines = status_lines(&manifest, Trust::Community);
        assert_eq!(lines.len(), 2);
        assert!(lines[1].contains("does not fire on a file trigger"));
        assert!(lines[1].contains("fires when the skill is invoked"));
    }

    #[test]
    fn one_touch_loads_one_summary_and_names_the_losers() {
        let installed = vec![
            skill("alpha", &["src/**/*.rs"], true),
            skill("beta", &["**/*.rs"], true),
        ];
        let hit = fired(
            &installed,
            |_| Trust::Community,
            "Read",
            &args(&[("path", "src/main.rs")]),
            &[],
            std::path::Path::new("/project"),
        )
        .expect("a match");
        assert_eq!(hit.skill, "alpha");
        assert_eq!(hit.losers, vec!["beta".to_string()]);
    }

    #[test]
    fn the_more_specific_glob_wins_regardless_of_name() {
        let installed = vec![
            skill("aaa", &["**"], true),
            skill("zzz", &["src/main.rs"], true),
        ];
        let hit = fired(
            &installed,
            |_| Trust::Community,
            "Read",
            &args(&[("path", "src/main.rs")]),
            &[],
            std::path::Path::new("/project"),
        )
        .expect("a match");
        assert_eq!(hit.skill, "zzz");
        assert_eq!(hit.losers, vec!["aaa".to_string()]);
    }

    #[test]
    fn a_skill_is_ranked_by_its_narrowest_matching_glob() {
        let installed = vec![
            skill("broad", &["**/*.rs"], true),
            skill("both", &["**", "src/main.rs"], true),
        ];
        let hit = fired(
            &installed,
            |_| Trust::Community,
            "Read",
            &args(&[("path", "src/main.rs")]),
            &[],
            std::path::Path::new("/project"),
        )
        .expect("a match");
        assert_eq!(hit.skill, "both");
    }

    #[test]
    fn an_equal_glob_falls_to_the_name_so_a_replay_matches() {
        let installed = vec![
            skill("zzz", &["**/*.rs"], true),
            skill("aaa", &["**/*.rs"], true),
        ];
        let hit = fired(
            &installed,
            |_| Trust::Community,
            "Read",
            &args(&[("path", "src/main.rs")]),
            &[],
            std::path::Path::new("/project"),
        )
        .expect("a match");
        assert_eq!(hit.skill, "aaa");
    }

    #[test]
    fn a_higher_tier_wins_over_alphabetical_order() {
        let installed = vec![
            skill("alpha", &["**/*.rs"], true),
            skill("beta", &["**/*.rs"], true),
        ];
        let hit = fired(
            &installed,
            |name| {
                if name == "beta" {
                    Trust::CoreVerified
                } else {
                    Trust::Community
                }
            },
            "Read",
            &args(&[("path", "src/main.rs")]),
            &[],
            std::path::Path::new("/project"),
        )
        .expect("a match");
        assert_eq!(hit.skill, "beta");
    }

    #[test]
    fn a_skill_that_already_fired_does_not_fire_again() {
        let installed = vec![skill("rustdoc", &["**/*.rs"], true)];
        assert!(
            fired(
                &installed,
                |_| Trust::Community,
                "Read",
                &args(&[("path", "src/main.rs")]),
                &["rustdoc".to_string()],
                std::path::Path::new("/project"),
            )
            .is_none()
        );
    }

    #[test]
    fn the_notice_is_labeled_as_the_daemons_own_and_names_the_way_in() {
        let skill = skill("rustdoc", &["**/*.rs"], true);
        let text = notice(&skill, "src/main.rs");
        assert!(text.starts_with("[resolute: skill available]"), "{text}");
        assert!(text.contains("skill__rustdoc"), "{text}");
        assert!(text.contains("When to use:"), "{text}");
    }
}
