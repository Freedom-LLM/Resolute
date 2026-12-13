#[path = "common/reads.rs"]
mod reads;

use reads::{absent_or_list, must_read};
use std::path::{Path, PathBuf};

fn assets() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("assets")
}

fn declared_name(manifest: &str, table: &str) -> Option<String> {
    let mut in_table = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_table = line == format!("[{table}]");
            continue;
        }
        if !in_table {
            continue;
        }
        if let Some(value) = line.strip_prefix("name") {
            let value = value.trim_start().strip_prefix('=')?.trim();
            return Some(value.trim_matches('"').to_string());
        }
    }
    None
}

fn packages_under(kind: &str) -> Vec<(String, String)> {
    let dir = assets().join(kind);
    let mut found: Vec<(String, String)> = absent_or_list(&dir)
        .into_iter()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            let manifest = must_read(&entry.path().join("resolute.toml"));
            (name, manifest)
        })
        .collect();
    found.sort();
    assert!(
        !found.is_empty(),
        "{} holds no package, so this walk asserts nothing about the {kind} the \
         binary ships",
        dir.display()
    );
    found
}

fn shipped_modes() -> Vec<String> {
    resolute::modes::builtin::packages()
        .into_iter()
        .map(|package| package.name)
        .collect()
}

fn shipped_skills() -> Vec<String> {
    resolute::skills::builtin::manifests()
        .into_iter()
        .map(|manifest| manifest.name)
        .collect()
}

#[test]
fn a_shipped_package_declares_the_name_of_the_directory_it_lives_in() {
    let mut checked = 0;
    for (kind, table) in [("modes", "mode"), ("skills", "skill"), ("agents", "agent")] {
        for (directory, manifest) in packages_under(kind) {
            let declared = declared_name(&manifest, table).unwrap_or_else(|| {
                panic!("assets/{kind}/{directory}/resolute.toml declares no `[{table}] name`")
            });
            assert_eq!(
                declared, directory,
                "assets/{kind}/{directory} declares the name `{declared}`, so the \
                 directory it is read from and the name it installs under are two \
                 different names"
            );
            checked += 1;
        }
    }
    assert!(
        checked >= 12,
        "only {checked} shipped packages were read, which is fewer than the tree \
         holds, so the walk missed some"
    );
}

#[test]
fn every_mode_and_skill_a_shipped_agent_names_is_one_the_binary_carries() {
    let modes = shipped_modes();
    let skills = shipped_skills();
    let mut named = 0;

    for (directory, manifest) in packages_under("agents") {
        let agent = resolute::agents::identity::load(&directory, &manifest)
            .unwrap_or_else(|err| panic!("assets/agents/{directory} does not load: {err:?}"));

        if let Some(mode) = agent.runtime.mode.as_deref() {
            assert!(
                modes.contains(&mode.to_string()),
                "the shipped agent `{directory}` starts in the mode `{mode}`, and \
                 the binary carries {modes:?}, so the session it opens has no mode \
                 at all"
            );
            named += 1;
        }
        for skill in &agent.runtime.skills {
            assert!(
                skills.contains(skill),
                "the shipped agent `{directory}` is given the skill `{skill}`, and \
                 the binary carries {skills:?}"
            );
            named += 1;
        }
    }
    assert!(
        named > 0,
        "no shipped agent names a mode or a skill, so this proves nothing"
    );
}

#[test]
fn every_tool_a_shipped_agent_names_is_one_the_binary_offers() {
    let mut named = 0;
    for (directory, manifest) in packages_under("agents") {
        let agent = resolute::agents::identity::load(&directory, &manifest)
            .unwrap_or_else(|err| panic!("assets/agents/{directory} does not load: {err:?}"));

        for (list, field) in [
            (agent.runtime.allowed_tools.as_deref().unwrap_or_default(), "allowed_tools"),
            (agent.runtime.disallowed_tools.as_slice(), "disallowed_tools"),
        ] {
            for tool in list {
                assert!(
                    resolute::tools::NATIVE
                        .iter()
                        .any(|native| native.name.eq_ignore_ascii_case(tool)),
                    "the shipped agent `{directory}` names `{tool}` in {field}, and \
                     no tool the binary offers answers to that name, so the entry \
                     permits and refuses nothing"
                );
                named += 1;
            }
        }
    }
    assert!(
        named > 0,
        "no shipped agent names a tool, so this proves nothing"
    );
}

#[test]
fn the_walk_reads_a_name_out_of_a_manifest_and_a_wrong_one_is_seen() {
    let manifest = "\n[agent]\nname = \"scout\"\nversion = \"1.0.0\"\n";
    assert_eq!(declared_name(manifest, "agent").as_deref(), Some("scout"));
    assert_eq!(declared_name(manifest, "mode"), None);
    assert_eq!(
        declared_name("[runtime]\nname = \"scout\"\n", "agent"),
        None,
        "a name in another table is not the package's own name"
    );
}
