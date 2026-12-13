mod common;

#[path = "common/processes.rs"]
mod process_guard;
use process_guard::Owned;

use std::path::PathBuf;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-mcpauth-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        Fixture { root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn write_config(&self, body: &str) {
        std::fs::write(self.home().join("config.toml"), body).unwrap();
    }

    fn cli(&self, args: &[&str], stdin: &str) -> (String, String, bool) {
        let held = Owned::adopt(
            Command::new(BIN)
                .args(args)
                .current_dir(self.root.join("project"))
                .env("RESOLUTE_HOME", self.home())
                .env("NO_COLOR", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("the binary did not run"),
        );
        let out = held.typed_output(stdin).expect("the binary did not finish");
        (
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
            out.status.success(),
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        common::stop_fixture_daemon(&self.home());
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const TOKEN: &str = "tkn-alpenglow-4417-not-a-real-one";

fn configured(fixture: &Fixture) {
    fixture.write_config(
        "[mcp.servers.remote]\ntransport = \"websocket\"\n\
         url = \"wss://mcp.example.com/socket\"\n",
    );
}

#[test]
fn gate_mcp_auth_stores_the_credential_in_the_secrets_file_and_leaves_a_reference() {
    let fixture = Fixture::new("store");
    configured(&fixture);

    let (stdout, stderr, ok) = fixture.cli(&["mcp", "auth", "remote"], &format!("{TOKEN}\n"));
    assert!(ok, "`mcp auth` failed:\n{stdout}{stderr}");

    let secrets = std::fs::read_to_string(fixture.home().join("secrets.toml"))
        .expect("no secrets.toml was written");
    assert!(
        secrets.contains(TOKEN),
        "the credential did not reach the secrets file:\n{secrets}"
    );

    let config = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap();
    assert!(
        config.contains("secrets:"),
        "config.toml holds no reference to the stored secret:\n{config}"
    );
    assert!(
        !config.contains(TOKEN),
        "the credential was written into config.toml:\n{config}"
    );
}

#[test]
#[cfg(unix)]
fn gate_the_secrets_file_is_not_readable_by_anyone_else() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("perms");
    configured(&fixture);
    let (_, stderr, ok) = fixture.cli(&["mcp", "auth", "remote"], &format!("{TOKEN}\n"));
    assert!(ok, "{stderr}");

    let mode = std::fs::metadata(fixture.home().join("secrets.toml"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "secrets.toml is mode {mode:o}");
}

#[test]
fn gate_the_credential_is_never_echoed_back() {
    let fixture = Fixture::new("echo");
    configured(&fixture);
    let (stdout, stderr, ok) = fixture.cli(&["mcp", "auth", "remote"], &format!("{TOKEN}\n"));
    assert!(ok, "{stdout}{stderr}");
    assert!(
        !stdout.contains(TOKEN) && !stderr.contains(TOKEN),
        "the credential was echoed:\n{stdout}{stderr}"
    );
    assert!(
        stdout.contains("remote"),
        "nothing was confirmed, so the assertion above proved nothing:\n{stdout}"
    );
}

#[test]
fn gate_an_unknown_server_is_refused_and_the_refusal_says_what_to_do() {
    let fixture = Fixture::new("unknown");
    configured(&fixture);
    let (stdout, stderr, ok) = fixture.cli(&["mcp", "auth", "ghost"], &format!("{TOKEN}\n"));
    let all = format!("{stdout}{stderr}");
    assert!(!ok, "an unknown server was accepted:\n{all}");
    assert!(
        all.contains("ghost"),
        "the refusal does not name it:\n{all}"
    );
    assert!(
        all.contains("mcp list") || all.contains("[mcp.servers"),
        "the refusal does not say what to do next:\n{all}"
    );
    assert!(
        !fixture.home().join("secrets.toml").exists(),
        "a credential was stored for a server that is not configured"
    );
}

#[test]
fn gate_a_local_server_is_told_there_is_nothing_to_authenticate() {
    let fixture = Fixture::new("local");
    fixture.write_config("[mcp.servers.here]\ncommand = \"a-server\"\n");
    let (stdout, stderr, ok) = fixture.cli(&["mcp", "auth", "here"], &format!("{TOKEN}\n"));
    let all = format!("{stdout}{stderr}");
    assert!(!ok, "a stdio server accepted a bearer token:\n{all}");
    assert!(
        all.contains("stdio") && all.contains("here"),
        "the refusal does not name the server and say why:\n{all}"
    );
}

#[test]
fn gate_an_empty_answer_cancels_rather_than_storing_nothing() {
    let fixture = Fixture::new("empty");
    configured(&fixture);
    let (stdout, stderr, _) = fixture.cli(&["mcp", "auth", "remote"], "\n");
    let all = format!("{stdout}{stderr}");
    assert!(
        !fixture.home().join("secrets.toml").exists(),
        "an empty credential was stored:\n{all}"
    );
    assert!(
        all.contains("remote") || all.to_lowercase().contains("cancel"),
        "the command was not understood, so the assertion above proved \
         nothing:\n{all}"
    );
}

#[test]
fn gate_a_stored_credential_is_registered_with_the_redactor() {
    let fixture = Fixture::new("redact");
    configured(&fixture);
    let (stdout, stderr, ok) = fixture.cli(&["mcp", "auth", "remote"], &format!("{TOKEN}\n"));
    assert!(ok, "`mcp auth` failed:\n{stdout}{stderr}");

    let paths = resolute::config::load::Paths {
        system_dir: fixture.home().join("no-such-system-dir"),
        user_dir: fixture.home(),
        project_dir: fixture.home().join("no-such-project-dir"),
    };
    let config = resolute::config::load(&paths).expect("the config must load");
    let redactor = resolute::sandbox::redaction::seed_from_config(
        resolute::sandbox::redaction::Redactor::new(),
        &config,
    );
    let (clean, report) = redactor.redact(&format!("the call used {TOKEN} to authenticate"));
    assert!(
        !clean.contains(TOKEN),
        "a credential stored by `mcp auth` is not registered with the redactor, \
         so it would reach the event log verbatim: {clean}"
    );
    assert!(!report.is_empty(), "nothing was recorded as redacted");
    let (plain, _) = redactor.redact("the call authenticated");
    assert_eq!(plain, "the call authenticated");
}

#[test]
fn gate_mcp_auth_for_an_oauth_server_also_keeps_its_refresh_token() {
    let fixture = Fixture::new("oauth");
    fixture.write_config(
        "[mcp.servers.remote]\ntransport = \"websocket\"\n\
         url = \"wss://mcp.example.com/socket\"\n\
         oauth_token_url = \"https://auth.example.com/token\"\n\
         oauth_client_id = \"resolute\"\n",
    );
    let refresh = "rft-glacier-2210-not-a-real-one";
    let (stdout, stderr, ok) =
        fixture.cli(&["mcp", "auth", "remote"], &format!("{TOKEN}\n{refresh}\n"));
    assert!(ok, "`mcp auth` failed:\n{stdout}{stderr}");
    let secrets = std::fs::read_to_string(fixture.home().join("secrets.toml")).unwrap();
    assert!(
        secrets.contains(TOKEN) && secrets.contains(refresh),
        "the refresh token did not reach the secrets file beside the access token"
    );
    let config = std::fs::read_to_string(fixture.home().join("config.toml")).unwrap();
    assert!(
        config.contains("secrets:mcp.remote.refresh_token") && !config.contains(refresh),
        "config.toml does not refer to the stored refresh token, or holds it itself:\n{config}"
    );
}

#[test]
fn gate_mcp_auth_in_a_session_stores_the_credential_and_tries_the_server_again() {
    let fixture = Fixture::new("insession");
    fixture.write_config(
        "[mcp.servers.remote]\ntransport = \"websocket\"\nurl = \"ws://127.0.0.1:9/socket\"\n",
    );
    let (stdout, stderr, _) = fixture.cli(
        &["run", "--no-setup"],
        &format!("/mcp-auth remote\n{TOKEN}\n/end\n"),
    );
    let said = format!("{stdout}{stderr}");
    let secrets = std::fs::read_to_string(fixture.home().join("secrets.toml"))
        .unwrap_or_else(|_| panic!("/mcp-auth stored nothing:\n{said}"));
    assert!(secrets.contains(TOKEN), "the credential typed in the session was not stored");
    assert!(
        said.contains("`remote` is still not connected"),
        "the session did not try the server again, or did not say how that went:\n{said}"
    );
    assert!(!said.contains(TOKEN), "the credential was echoed back to the screen");
}

#[test]
fn gate_a_credential_the_page_refuses_is_refused_here_and_nothing_is_stored() {
    let fixture = Fixture::new("refused");
    configured(&fixture);
    let (stdout, stderr, ok) = fixture.cli(&["mcp", "auth", "remote"], "${HOME}\n");
    let config = common::reads::absent_or_read(&fixture.home().join("config.toml"));
    let secrets = common::reads::absent_or_read(&fixture.home().join("secrets.toml"));
    assert!(!ok, "a reference typed as a credential was stored:\n{stdout}{stderr}");
    assert!(
        format!("{stdout}{stderr}").contains("requires a literal value here"),
        "the refusal is not the one the page gives:\n{stdout}{stderr}"
    );
    assert!(!config.contains("auth_token") && !secrets.contains("${HOME}"), "the refused credential was written:\n{config}\n{secrets}");
}
