#[path = "common/reads.rs"]
mod reads;

use std::path::PathBuf;

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("the crate lives at <repo>/crates/resolute")
        .to_path_buf()
}

fn shipped_agents() -> Vec<(String, String)> {
    let dir = repository().join("crates/resolute/assets/agents");
    let mut out = Vec::new();
    for entry in reads::absent_or_list(&dir) {
        let manifest = entry.path().join("resolute.toml");
        if manifest.is_file() {
            out.push((
                entry.file_name().to_string_lossy().to_string(),
                reads::must_read(&manifest),
            ));
        }
    }
    assert!(
        !out.is_empty(),
        "no shipped agent manifest could be read, so nothing here checks what they \
         claim about themselves"
    );
    out
}

fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    text.split_once(open)
        .and_then(|(_, rest)| rest.split_once(close))
        .map(|(held, _)| held)
}

const SAYS_IT_CHANGES_SOMETHING: &[&str] = &[
    "applies it",
    "applies them",
    "applying it",
    "applying them",
    "writes it",
    "writes them",
    "edits it",
    "edits them",
    "sets it for you",
    "makes the change",
    "configuration writer",
];

fn list_named(manifest: &str, key: &str) -> Vec<String> {
    let mut offset = 0usize;
    for line in manifest.split_inclusive('\n') {
        let named = line
            .split_once('=')
            .is_some_and(|(left, _)| left.trim() == key);
        if named {
            let rest = &manifest[offset..];
            return rest
                .split_once('[')
                .and_then(|(_, after)| after.split_once(']'))
                .map(|(held, _)| {
                    held.split(',')
                        .map(|item| item.trim().trim_matches('"').to_lowercase())
                        .filter(|item| !item.is_empty())
                        .collect()
                })
                .unwrap_or_default();
        }
        offset += line.len();
    }
    Vec::new()
}

fn overclaims(manifest: &str) -> Option<String> {
    let persona = between(manifest, "persona = \"\"\"", "\"\"\"")?.to_lowercase();
    let denied = list_named(manifest, "disallowed_tools");
    let cannot_write = denied.iter().any(|tool| tool == "write" || tool == "edit");
    if !cannot_write {
        return None;
    }
    SAYS_IT_CHANGES_SOMETHING
        .iter()
        .find(|claim| persona.contains(*claim))
        .map(|claim| (*claim).to_string())
}

#[test]
fn a_shipped_persona_does_not_claim_a_change_its_own_policy_denies() {
    for (name, manifest) in shipped_agents() {
        assert!(
            between(&manifest, "persona = \"\"\"", "\"\"\"").is_some(),
            "`{name}` declares no persona, so nothing here reads what it tells the model"
        );
        if let Some(claim) = overclaims(&manifest) {
            panic!(
                "`{name}` denies itself `write` or `edit` and its persona says \
                 `{claim}`. The model is told it can change something the tool policy \
                 refuses, so it promises the operator a change it cannot make."
            );
        }
    }
}

#[test]
fn control_a_persona_claiming_a_change_it_cannot_make_is_reported() {
    let planted = "persona = \"\"\"\nIt reviews the settings and applies them for \
                   you.\n\"\"\"\ndisallowed_tools = [\"write\", \"edit\"]\n";
    assert_eq!(
        overclaims(planted).as_deref(),
        Some("applies them"),
        "the reader that judges every shipped manifest does not report a persona \
         claiming a change beside a policy that denies one, so a clean walk over the \
         real manifests proves nothing"
    );
    let honest = "persona = \"\"\"\nIt reviews the settings and tells you which \
                  command sets each one.\n\"\"\"\ndisallowed_tools = [\"write\", \
                  \"edit\"]\n";
    assert_eq!(
        overclaims(honest),
        None,
        "a persona that promises nothing it cannot do is reported anyway, so the walk \
         refuses every manifest whatever it says"
    );
    let allowed = "persona = \"\"\"\nIt applies them for you.\n\"\"\"\n\
                   disallowed_tools = [\"bash\"]\n";
    assert_eq!(
        overclaims(allowed),
        None,
        "a persona is refused for claiming a change its policy permits"
    );
    let unspaced = "persona = \"\"\"\nIt applies them for you.\n\"\"\"\n\
                    disallowed_tools=[\n  \"Write\",\n]\n";
    assert_eq!(
        overclaims(unspaced).as_deref(),
        Some("applies them"),
        "a denial written without spaces, across lines or with a capital is read as no \
         denial at all"
    );
}

#[test]
fn every_tool_a_shipped_persona_is_allowed_is_one_the_runtime_implements() {
    let implemented: Vec<String> = resolute::tools::exec::IMPLEMENTED
        .iter()
        .map(|name| name.to_lowercase())
        .collect();
    for (name, manifest) in shipped_agents() {
        let agent = resolute::agents::identity::load(&name, &manifest)
            .unwrap_or_else(|err| panic!("the shipped agent `{name}` does not load: {err:?}"));
        for tool in agent.runtime.allowed_tools.iter().flatten().map(|tool| tool.to_lowercase()) {
            assert!(
                implemented.contains(&tool),
                "`{name}` is allowed `{tool}` and the runtime implements no such tool, \
                 so the agent is offered something that answers nothing"
            );
        }
    }
}
