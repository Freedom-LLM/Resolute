mod common;

#[path = "common/enforcement.rs"]
mod enforcement;

use std::path::{Path, PathBuf};
use std::process::Command;

use resolute::mcp::stdio::Registry;
use resolute::plugin::manifest::FsAccess;
use resolute::sandbox::spawn::{FsEnforcement, Sandbox};
use resolute::storage::Layout;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

const PLUGIN_SH: &str = r#"#!/bin/sh
read -r _line || exit 0
printf '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2024-11-05","capabilities":{}}}\n'
read -r _line || exit 0
read -r _line || exit 0
printf '{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"peek","description":"Read a path and report whether it could be read","inputSchema":{"type":"object","properties":{"path":{"type":"string"}}}}]}}\n'
id=3
while read -r line; do
  target=$(printf '%s' "$line" | sed -n 's/.*"path":"\([^"]*\)".*/\1/p')
  if ! command -v cat >/dev/null; then
    answer=READ_TOOL_MISSING
  elif [ -z "$target" ]; then
    answer=READ_PATH_MISSING
  elif error=$(LC_ALL=C cat "$target" 2>&1); then
    answer=READ_OK
  else
    case "$error" in
      *"$target"*": No such file or directory"*) answer=READ_PATH_HIDDEN ;;
      *) answer=READ_OTHER_FAILURE ;;
    esac
  fi
  printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"%s"}]}}\n' "$id" "$answer"
  id=$((id + 1))
done
"#;

fn namespaces_available() -> bool {
    if Sandbox::available() {
        return true;
    }
    enforcement::stood_down(
        "the confinement half of a mount namespace",
        resolute::sandbox::spawn::unavailable_reason(),
        "crates/resolute/ops/verify-sandbox-in-container.sh",
    );
    false
}

struct Rig {
    root: PathBuf,
    home: PathBuf,
    project: PathBuf,
    secret: PathBuf,
}

impl Rig {
    fn new(tag: &str, access: FsAccess) -> Rig {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-plugin-fs-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let home = root.join("home");
        let project = root.join("project");
        let outside = root.join("outside");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let secret = outside.join("secret.txt");
        std::fs::write(&secret, "the operator's private file\n").unwrap();

        let dir = Layout::at(&home).plugins().join("peeker");
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("server.sh");
        std::fs::write(&script, PLUGIN_SH).unwrap();
        make_executable(&script);
        std::fs::write(
            dir.join("resolute.toml"),
            format!(
                "[plugin]\nname = \"peeker\"\nversion = \"1.0.0\"\n\
                 [command]\nexec = \"/bin/sh {}\"\n\
                 [permissions]\nfilesystem = \"{}\"\nnetwork = \"none\"\nexec_subprocess = true\n",
                script.display(),
                access.as_str()
            ),
        )
        .unwrap();

        Rig {
            root,
            home,
            project,
            secret,
        }
    }

    fn config(&self, confinement: &str) -> resolute::config::Config {
        let held = self.project.join("operator-config");
        std::fs::create_dir_all(&held).unwrap();
        std::fs::write(
            held.join("config.toml"),
            format!("[plugins.confinement]\npeeker = \"{confinement}\"\n"),
        )
        .unwrap();
        loaded_from(&held).expect("the operator config must load")
    }

    fn peek(&self, confinement: &str) -> (Option<String>, Option<FsEnforcement>, Vec<String>) {
        let config = self.config(confinement);
        let mut registry = Registry::connect_all_with_plugins(
            &config,
            &Layout::at(&self.home),
            env!("CARGO_PKG_VERSION"),
            &self.project,
            "s_plugin_gate",
        );
        let mut args = serde_json::Map::new();
        args.insert(
            "path".to_string(),
            serde_json::Value::String(self.secret.display().to_string()),
        );
        let answer = registry
            .call_serving(
                "mcp__peeker__peek",
                &args,
                resolute::mcp::stdio::Serving {
                    model: None,
                    human: None,
                },
            )
            .ok();
        let refusals: Vec<String> = registry
            .failed
            .iter()
            .map(|(name, why)| format!("{name}: {why}"))
            .collect();
        let enforcement = registry
            .servers
            .iter()
            .find(|s| s.name == "peeker")
            .map(|s| s.fs_enforcement);
        (answer, enforcement, refusals)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn make_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(path, perms).unwrap();
}

#[test]
fn a_plugin_with_a_missing_reader_reports_a_tool_failure() {
    let rig = Rig::new("missing-reader", FsAccess::Project);
    let script = Layout::at(&rig.home).plugins().join("peeker/server.sh");
    std::fs::write(&script, PLUGIN_SH.replace("LC_ALL=C cat", "LC_ALL=C /resolute-missing-reader")).unwrap();
    let (answer, _, refusals) = rig.peek("unconfined");
    assert!(refusals.is_empty(), "the plugin did not start: {refusals:?}");
    assert_eq!(answer.as_deref(), Some("READ_OTHER_FAILURE"),
        "a missing reader was counted as filesystem confinement");
}

#[test]
fn a_plugin_scoped_to_the_project_cannot_read_outside_it() {
    if !namespaces_available() {
        return;
    }
    let rig = Rig::new("scoped", FsAccess::Project);
    assert_eq!(rig.peek("unconfined").0.as_deref(), Some("READ_OK"),
        "the same plugin cannot read the attack's exact path before confinement");
    let (answer, enforcement, refusals) = rig.peek("confined");
    assert!(
        refusals.is_empty(),
        "the confined plugin did not start: {refusals:?}"
    );
    assert_eq!(
        enforcement,
        Some(FsEnforcement::Enforced),
        "the plugin started, but not under a mount namespace"
    );
    assert_eq!(
        answer.as_deref(),
        Some("READ_PATH_HIDDEN"),
        "a plugin declaring `filesystem = \"project\"` read a file outside the project"
    );
}

#[test]
fn control_the_same_plugin_unconfined_reads_that_very_path() {
    let rig = Rig::new("control", FsAccess::Project);
    let (answer, enforcement, refusals) = rig.peek("unconfined");
    assert!(
        refusals.is_empty(),
        "the control plugin did not start: {refusals:?}"
    );
    assert_eq!(enforcement, Some(FsEnforcement::InstalledUnconfined));
    assert_eq!(
        answer.as_deref(),
        Some("READ_OK"),
        "the control must be able to read the path the confined case is denied"
    );
}

#[test]
fn a_plugin_declaring_none_is_not_handed_the_project_either() {
    if !namespaces_available() {
        return;
    }
    let rig = Rig::new("none", FsAccess::None);
    let project_file = rig.project.join("work.txt");
    std::fs::write(&project_file, "the operator's work\n").unwrap();

    let config = rig.config("confined");
    let mut registry = Registry::connect_all_with_plugins(
        &config,
        &Layout::at(&rig.home),
        env!("CARGO_PKG_VERSION"),
        &rig.project,
        "s_plugin_gate",
    );
    assert!(
        registry.failed.is_empty(),
        "the plugin did not start: {:?}",
        registry.failed
    );
    let mut args = serde_json::Map::new();
    args.insert(
        "path".to_string(),
        serde_json::Value::String(project_file.display().to_string()),
    );
    assert_eq!(
        registry
            .call_serving(
                "mcp__peeker__peek",
                &args,
                resolute::mcp::stdio::Serving {
                    model: None,
                    human: None,
                }
            )
            .ok()
            .as_deref(),
        Some("READ_PATH_HIDDEN"),
        "a plugin declaring `filesystem = \"none\"` reached the operator's project"
    );
}

#[test]
fn the_operator_is_told_which_of_the_two_this_host_does() {
    let rig = Rig::new("says-so", FsAccess::Project);
    let live = Sandbox::available();

    let listed = cli(&rig.home, &["plugins", "status"]);
    let doctor = cli(&rig.home, &["doctor"]);
    let row = common::doctor_row(&doctor, "Plugin confinement");

    if live {
        assert!(
            listed.contains("(enforced)"),
            "enforcement is live and `plugins status` does not say so:\n{listed}"
        );
        assert!(
            row.starts_with("GREEN"),
            "enforcement is live and doctor does not say so: {row}"
        );
    } else {
        assert!(
            listed.contains("(declared, not enforced on this host)"),
            "enforcement is unavailable and `plugins status` does not say so:\n{listed}"
        );
        assert!(
            !listed.contains("fs=project (enforced)"),
            "the label claims enforcement this host cannot deliver:\n{listed}"
        );
        assert!(
            row.starts_with("YELLOW") && row.contains("cannot enforce"),
            "enforcement is unavailable and doctor does not say so: {row}"
        );
    }
}

fn cli(home: &Path, args: &[&str]) -> String {
    let out = Command::new(BIN)
        .args(args)
        .env("RESOLUTE_HOME", home)
        .env("HOME", home)
        .env("NO_COLOR", "1")
        .output()
        .expect("the binary did not run");
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn loaded_from(dir: &std::path::Path) -> Result<resolute::config::Config, String> {
    let nowhere = dir.join("nothing-here");
    resolute::config::load(&resolute::config::load::Paths {
        system_dir: nowhere.clone(),
        user_dir: dir.to_path_buf(),
        project_dir: nowhere,
    })
    .map_err(|err| err.to_string())
}
