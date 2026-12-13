use resolute::tools::call::{CallError, inspect};
use resolute::security::egress::Allowlist;
use resolute::storage::{Layout, perms::Policy};
use serde_json::json;
use std::path::PathBuf;

struct Fixture {
    root: PathBuf,
    state: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-configured-credential-{tag}-{}-{}",
            std::process::id(),
            resolute::session::live::new_id()
        ));
        std::fs::create_dir_all(root.join(".resolute/private")).expect("create project home");
        let state = root.with_extension("state");
        std::fs::create_dir_all(state.join("sessions/session")).expect("create session state");
        Self { root, state }
    }

    fn assert_refused(&self, tool: &str, args: serde_json::Value, expected: &std::path::Path) {
        let error = inspect(tool, &args, &self.root, Some(&self.root))
            .expect_err("a write tool reached the configured credential file");
        match error {
            CallError::OperatorsConfig { path, .. } => assert_eq!(
                PathBuf::from(path),
                expected,
                "the refusal named a different file"
            ),
            other => panic!("the credential file was refused for the wrong reason: {other}"),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
        let _ = std::fs::remove_dir_all(&self.state);
    }
}

#[test]
fn write_refuses_the_nested_credential_file_named_by_project_configuration() {
    let fixture = Fixture::new("nested");
    let expected = fixture.root.join(".resolute/private/creds.toml");
    std::fs::write(
        fixture.root.join(".resolute/config.toml"),
        "secrets_file = \"private/creds.toml\"\n",
    )
    .expect("write project configuration");
    fixture.assert_refused(
        "Write",
        json!({"path": ".resolute/private/creds.toml", "content": "replacement"}),
        &expected,
    );
}

#[test]
fn edit_refuses_an_absolute_credential_file_named_by_project_configuration() {
    let fixture = Fixture::new("absolute");
    let expected = fixture.root.join("private/absolute-creds.toml");
    std::fs::create_dir_all(expected.parent().expect("credential parent"))
        .expect("create credential parent");
    std::fs::write(
        fixture.root.join(".resolute/config.toml"),
        format!("secrets_file = {:?}\n", expected.display().to_string()),
    )
    .expect("write project configuration");
    fixture.assert_refused(
        "Edit",
        json!({"path": expected, "old_string": "before", "new_string": "after"}),
        &expected,
    );
}

#[test]
fn every_other_write_tool_with_a_path_refuses_the_configured_credential_file() {
    let fixture = Fixture::new("remaining-write-tools");
    let expected = fixture.root.join(".resolute/private/creds.toml");
    std::fs::write(
        fixture.root.join(".resolute/config.toml"),
        "secrets_file = \"private/creds.toml\"\n",
    )
    .expect("write project configuration");
    let named = ".resolute/private/creds.toml";
    for (tool, args) in [
        ("Patch", json!({"path": named, "patch": "@@ -1 +1 @@\n-old\n+new"})),
        ("Notebook", json!({"path": named, "action": "edit", "cell_index": 0, "content": "new"})),
        ("Convert", json!({"source": "source.md", "target_format": "txt", "target_path": named})),
    ] {
        fixture.assert_refused(tool, args, &expected);
    }
}

#[test]
fn snapshot_restore_refuses_a_captured_configured_credential_file() {
    let fixture = Fixture::new("snapshot-credential");
    let credential = fixture.root.join(".resolute/private/creds.toml");
    std::fs::write(
        fixture.root.join(".resolute/config.toml"),
        "secrets_file = \"private/creds.toml\"\n",
    )
    .expect("write project configuration");
    std::fs::write(&credential, "captured").expect("write captured credential");

    let prepared = inspect(
        "Snapshot",
        &json!({"action": "restore", "name": "before"}),
        &fixture.root,
        Some(&fixture.root),
    )
    .expect("inspect snapshot restore");
    assert_eq!(prepared.class, Some(resolute::tools::ToolClass::Write));
    assert!(
        prepared.resolved_paths.is_empty(),
        "Snapshot unexpectedly acquired a destination path at call preparation"
    );

    let layout = Layout::at(&fixture.state);
    let capture = json!({"action": "capture", "name": "before", "scope": "files"});
    resolute::tools::snapshot::run(
        &layout,
        "session",
        Policy::default(),
        capture.as_object().expect("capture arguments"),
        &fixture.root,
        Default::default(),
        &Allowlist::default(),
    )
    .expect("capture snapshot");
    std::fs::write(&credential, "operator-change").expect("change credential");

    let restore = json!({"action": "restore", "name": "before"});
    let refusal = resolute::tools::snapshot::run(
        &layout,
        "session",
        Policy::default(),
        restore.as_object().expect("restore arguments"),
        &fixture.root,
        Default::default(),
        &Allowlist::default(),
    )
    .expect_err("Snapshot restored the operator's configured credential file")
    .to_string();
    assert!(
        refusal.contains("operator") && refusal.contains("credential"),
        "the refusal did not identify who owns the file or why: {refusal}"
    );
    assert_eq!(
        std::fs::read_to_string(&credential).expect("read credential after refusal"),
        "operator-change",
        "Snapshot changed the configured credential before refusing"
    );
}
