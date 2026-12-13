mod common;

use std::path::PathBuf;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

const PRELOAD_MARKER: &str = "the operator is auditing a ledger";

struct Fixture {
    root: PathBuf,
    provider: common::FakeProvider,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "agentmanifest-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        let fixture = Fixture { root, provider: common::FakeProvider::start(vec![common::Reply::text("Done.")]) };
        fixture.point_at(&fixture.provider);
        fixture
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    fn write_config(&self, text: &str) {
        std::fs::write(self.home().join("config.toml"), text).unwrap();
    }

    fn point_at(&self, provider: &common::FakeProvider) {
        self.write_config(&format!(
            "[model]\nbackend = \"openai\"\nid = \"{}\"\n\
             base_url = \"{}\"\napi_key = \"tk-test-000000000000000000\"\n",
            common::MODEL_ID,
            provider.base_url()
        ));
    }

    fn install_skill(&self, name: &str) {
        let dir = self.home().join("skills").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("resolute.toml"),
            format!(
                "[skill]\nname = \"{name}\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\n\
                 summary = \"Reads a ledger.\"\n\
                 when_to_use = \"When {PRELOAD_MARKER}.\"\n\
                 index_line = \"{name}: reads a ledger\"\n"
            ),
        )
        .unwrap();
        std::fs::write(dir.join("SKILL.md"), "# ledger\nRead the ledger.\n").unwrap();
    }

    fn install_agent(&self, name: &str, mode: Option<&str>, skills: &[&str]) {
        let dir = self.home().join("agents").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let mode_line = match mode {
            Some(mode) => format!("mode = \"{mode}\"\n"),
            None => String::new(),
        };
        let skills_line = format!(
            "skills = [{}]\n",
            skills
                .iter()
                .map(|s| format!("\"{s}\""))
                .collect::<Vec<_>>()
                .join(", ")
        );
        std::fs::write(
            dir.join("resolute.toml"),
            format!(
                "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\n\
                 summary = \"Reads ledgers.\"\n\
                 [identity]\nrole = \"reads ledgers\"\n\
                 persona = \"You read ledgers carefully and say what you find.\"\n\
                 [memory]\nscope = \"agent\"\n\
                 [schedule]\ntype = \"event-driven\"\n\
                 [runtime]\n{mode_line}{skills_line}\
                 [access]\nprojects = [{project:?}]\n",
                project = self.project().display().to_string()
            ),
        )
        .unwrap();
    }

    fn install_agent_denying(&self, name: &str, disallowed: &[&str]) {
        let dir = self.home().join("agents").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let list = disallowed
            .iter()
            .map(|t| format!("\"{t}\""))
            .collect::<Vec<_>>()
            .join(", ");
        std::fs::write(
            dir.join("resolute.toml"),
            format!(
                "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\n\
                 summary = \"Reads ledgers.\"\n\
                 [identity]\nrole = \"reads ledgers\"\n\
                 persona = \"You read ledgers carefully and say what you find.\"\n\
                 [memory]\nscope = \"agent\"\n\
                 [schedule]\ntype = \"event-driven\"\n\
                 [runtime]\ndisallowed_tools = [{list}]\n\
                 [access]\nprojects = [{project:?}]\n",
                project = self.project().display().to_string()
            ),
        )
        .unwrap();
    }

    fn events(&self) -> Vec<serde_json::Value> {
        let sessions = self.home().join("sessions");
        let mut out = Vec::new();
        for entry in common::reads::absent_or_list(&sessions) {
            let log = entry.path().join("events.jsonl");
            let text = common::reads::absent_or_read(&log);
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                if let Ok(value) = serde_json::from_str(line) {
                    out.push(value);
                }
            }
        }
        out
    }

    fn install_mode(&self, name: &str) {
        let dir = self.home().join("modes").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("resolute.toml"),
            format!(
                "[mode]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
                 summary = \"A mode\"\nlicense = \"AGPL-3.0\"\n\
                 [layers]\nfull = \"full.md\"\n\
                 [policy]\nenforce_gates = []\n"
            ),
        )
        .unwrap();
        std::fs::write(dir.join("full.md"), "# The mode\n\nWork carefully.\n").unwrap();
    }

    fn install_agent_with_hooks(&self, name: &str, enabled: &[&str], disabled: &[&str]) {
        let dir = self.home().join("agents").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let list = |items: &[&str]| {
            items
                .iter()
                .map(|s| format!("\"{s}\""))
                .collect::<Vec<_>>()
                .join(", ")
        };
        std::fs::write(
            dir.join("resolute.toml"),
            format!(
                "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\n\
                 summary = \"Reads ledgers.\"\n\
                 [identity]\nrole = \"reads ledgers\"\n\
                 persona = \"You read ledgers carefully and say what you find.\"\n\
                 [memory]\nscope = \"agent\"\n\
                 [schedule]\ntype = \"event-driven\"\n\
                 [runtime]\n\
                 [hooks]\nenabled = [{}]\ndisabled = [{}]\n\
                 [access]\nprojects = [{project:?}]\n",
                list(enabled),
                list(disabled),
                project = self.project().display().to_string()
            ),
        )
        .unwrap();
    }

    fn cli(&self, args: &[&str]) -> String {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(self.project())
            .env("RESOLUTE_HOME", self.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .expect("the binary did not run");
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
    }

    fn cli_terminal(&self, args: &[&str]) -> String {
        use std::io::Read as _;
        use std::os::fd::{FromRawFd, OwnedFd};
        let (mut master, mut slave) = (-1, -1);
        let size = libc::winsize { ws_row: 40, ws_col: 120, ws_xpixel: 0, ws_ypixel: 0 };
        // SAFETY: the output pointers and window size are valid for openpty.
        assert_eq!(unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), &size) }, 0);
        // SAFETY: openpty returned two new descriptors owned by this function.
        let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        let mut child = common::processes::Owned::adopt(Command::new(BIN)
            .args(args).current_dir(self.project()).env("RESOLUTE_HOME", self.home())
            .env("NO_COLOR", "1").stdin(Stdio::null())
            .stdout(Stdio::from(slave.try_clone().unwrap())).stderr(Stdio::from(slave))
            .spawn().expect("the binary did not run"));
        let reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = std::fs::File::from(master).read_to_end(&mut bytes);
            bytes
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            if child.try_wait().unwrap().is_some() { break; }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                common::stop_fixture_daemon(&self.home());
                panic!("the terminal run did not finish before its deadline");
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        child.wait().unwrap();
        common::stop_fixture_daemon(&self.home());
        String::from_utf8_lossy(&reader.join().expect("the terminal reader panicked")).into_owned()
    }

    fn all_events(&self) -> String {
        let mut text = String::new();
        for entry in common::reads::absent_or_list(&self.home().join("sessions")) {
            text.push_str(&common::reads::absent_or_read(
                &entry.path().join("events.jsonl"),
            ));
        }
        text
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        common::stop_fixture_daemon(&self.home());
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn an_agents_declared_mode_is_active_in_its_session() {
    let fixture = Fixture::new("mode");
    fixture.install_mode("ledgerly");
    fixture.install_agent("ledgerkeeper", Some("ledgerly"), &[]);

    let piped = fixture.cli(&["run", "--agent", "ledgerkeeper", "hello"]);
    assert!(piped.contains("Done."), "the piped agent answer was lost: {piped}");
    assert!(!piped.contains("Mode ledgerly |") && !piped.contains('\u{1b}'), "the pipe received terminal status: {piped}");
    let text = fixture.cli_terminal(&["run", "--agent", "ledgerkeeper", "hello"]);
    assert!(
        text.contains("Mode ledgerly |"),
        "the agent's declared mode was not activated:\n{text}"
    );

    let plain = fixture.cli_terminal(&["run", "hello"]);
    assert!(plain.contains("Mode none"), "the status bar control was absent:\n{plain}");
    assert!(
        !plain.contains("Mode ledgerly |"),
        "a plain session activated the agent's mode:\n{plain}"
    );
    assert!(
        !plain.contains("Mode: "),
        "a session nobody asked for a mode in has one active, so a mode arrives \
         without the operator or an agent asking for it:\n{plain}"
    );
}

#[test]
fn an_explicit_mode_flag_beats_the_manifests_declaration() {
    let fixture = Fixture::new("modeflag");
    fixture.install_agent("ledgerkeeper", Some("deep-reasoning"), &[]);

    let text = fixture.cli(&[
        "run",
        "--agent",
        "ledgerkeeper",
        "--mode",
        "nosuchmode",
        "hi",
    ]);
    assert!(
        text.contains("No mode named `nosuchmode`"),
        "an unknown `--mode` did not stop the session:\n{text}"
    );
}

#[test]
fn a_manifest_mode_that_is_not_installed_reports_and_continues() {
    let fixture = Fixture::new("modemissing");
    fixture.install_agent("ledgerkeeper", Some("nosuchmode"), &[]);

    let text = fixture.cli(&["run", "--agent", "ledgerkeeper", "hello"]);
    assert!(
        text.contains("No mode named `nosuchmode`"),
        "the missing mode was not reported:\n{text}"
    );
    assert!(
        !fixture.all_events().is_empty(),
        "the session did not start at all; a manifest mode must not be fatal"
    );
}

fn system_prompt(request: &serde_json::Value) -> String {
    request["messages"]
        .as_array()
        .and_then(|messages| messages.iter().find(|m| m["role"] == "system"))
        .and_then(|m| m["content"].as_str())
        .unwrap_or_default()
        .to_string()
}

#[test]
fn an_agents_declared_skills_are_preloaded_into_the_skills_slot() {
    let provider = common::FakeProvider::start(vec![common::Reply::text("done")]);
    let fixture = Fixture::new("skills");
    fixture.point_at(&provider);
    fixture.install_skill("ledger");
    fixture.install_agent("ledgerkeeper", None, &["ledger"]);

    fixture.cli(&["run", "--agent", "ledgerkeeper", "hello"]);
    let sent = provider.requests();
    assert!(!sent.is_empty(), "the agent session never called the model");
    let body = system_prompt(&sent[0]);
    assert!(
        body.contains(PRELOAD_MARKER),
        "the declared skill was not preloaded; the skills slot carries only \
         its index line:\n{body}"
    );

    let control = common::FakeProvider::start(vec![common::Reply::text("done")]);
    let plain = Fixture::new("skillsplain");
    plain.point_at(&control);
    plain.install_skill("ledger");
    plain.cli(&["run", "hello"]);
    let control_sent = control.requests();
    assert!(
        !control_sent.is_empty(),
        "the control session never called the model"
    );
    let control_body = system_prompt(&control_sent[0]);
    assert!(
        control_body.contains("ledger"),
        "the control fixture did not load the skill at all, so it proves \
         nothing:\n{control_body}"
    );
    assert!(
        !control_body.contains(PRELOAD_MARKER),
        "a session with no agent preloaded a skill nobody asked to \
         preload:\n{control_body}"
    );
}

#[test]
fn a_declared_skill_that_is_not_installed_is_reported() {
    let fixture = Fixture::new("skillmissing");
    fixture.install_agent("ledgerkeeper", None, &["nosuchskill"]);

    let text = fixture.cli(&["run", "--agent", "ledgerkeeper", "hello"]);
    assert!(
        text.contains("nosuchskill"),
        "an agent silently ran without a skill its own manifest declares:\n{text}"
    );
}

#[test]
fn an_agent_session_names_its_identity_in_its_own_log() {
    let fixture = Fixture::new("logid");
    fixture.install_agent("ledgerkeeper", None, &[]);

    fixture.cli(&["run", "--agent", "ledgerkeeper", "hello"]);
    let events = fixture.all_events();
    let start = events
        .lines()
        .find(|line| line.contains("\"session_start\""))
        .unwrap_or_else(|| panic!("no session_start was written:\n{events}"));
    assert!(
        start.contains("\"agent\":\"ledgerkeeper\""),
        "session_start does not name the identity that produced it:\n{start}"
    );

    let plain = Fixture::new("logplain");
    plain.cli(&["run", "hello"]);
    let plain_events = plain.all_events();
    let plain_start = plain_events
        .lines()
        .find(|line| line.contains("\"session_start\""))
        .unwrap_or_else(|| panic!("no session_start was written:\n{plain_events}"));
    assert!(
        !plain_start.contains("\"agent\""),
        "an operator session claimed an agent identity in its log:\n{plain_start}"
    );
}

#[test]
fn a_session_that_starts_in_a_mode_names_it_in_its_own_first_event() {
    let fixture = Fixture::new("startmode");
    fixture.install_mode("deep-reasoning");
    fixture.cli(&["run", "--mode", "deep-reasoning", "hello"]);
    let start = start_event(&fixture.all_events());
    assert!(
        start.contains("\"mode\":\"deep-reasoning\""),
        "an operator started a session with `--mode deep-reasoning` and its first event \
         does not say so:\n{start}"
    );

    let declared = Fixture::new("startmodeagent");
    declared.install_mode("deep-reasoning");
    declared.install_agent("ledgerkeeper", Some("deep-reasoning"), &[]);
    declared.cli(&["run", "--agent", "ledgerkeeper", "hello"]);
    let declared_start = start_event(&declared.all_events());
    assert!(
        declared_start.contains("\"mode\":\"deep-reasoning\""),
        "an agent declaring `mode = \"deep-reasoning\"` did not record it at session \
         start:\n{declared_start}"
    );

    let plain = Fixture::new("startmodeplain");
    plain.cli(&["run", "hello"]);
    let plain_start = start_event(&plain.all_events());
    assert!(
        !plain_start.contains("\"mode\""),
        "a session that named no mode still claimed one:\n{plain_start}"
    );

    let unknown = Fixture::new("startmodeunknown");
    let refused = unknown.cli(&["run", "--mode", "nosuchmode", "hello"]);
    assert!(refused.contains("No mode named `nosuchmode`"), "the uninstalled mode was not refused: {refused}");
    assert!(unknown.all_events().is_empty(), "an uninstalled mode started a session before its refusal");
}

#[test]
fn an_agent_cannot_enable_a_hook_the_operator_disabled_globally() {
    let fixture = Fixture::new("hookoverride");
    fixture.install_agent_with_hooks("ledgerkeeper", &["skill_loaded"], &[]);
    fixture.write_config(
        "[model]\nbackend = \"openai\"\nid = \"test/model\"\n\
         [hooks.builtin]\nskill_loaded = false\n",
    );

    let text = fixture.cli(&["run", "--agent", "ledgerkeeper", "hello"]);
    assert!(
        text.contains("skill_loaded") && text.contains("disabled globally"),
        "an agent manifest enabled a hook the operator switched off and nothing \
         said so:\n{text}"
    );

    let allowed = Fixture::new("hookoverrideok");
    allowed.install_agent_with_hooks("ledgerkeeper", &["skill_loaded"], &[]);
    let allowed_text = allowed.cli(&["run", "--agent", "ledgerkeeper", "hello"]);
    assert!(
        !allowed_text.contains("disabled globally"),
        "the agent was refused a hook the operator never switched off:\n{allowed_text}"
    );
}

#[test]
fn an_agent_naming_a_daemon_safety_hook_in_disabled_is_refused_and_said_out_loud() {
    let fixture = Fixture::new("hookdisable");
    fixture.install_agent_with_hooks("ledgerkeeper", &[], &["Secret Redactor"]);

    let listed = fixture.cli(&["agent", "list"]);
    assert!(
        listed.contains("Secret Redactor") || listed.contains("safety hook"),
        "an agent manifest was refused for naming a daemon safety hook and \
         `agent list` did not say why:\n{listed}"
    );

    let ok = Fixture::new("hookdisableok");
    ok.install_agent_with_hooks("ledgerkeeper", &[], &["noisy-linter"]);
    let ok_listed = ok.cli(&["agent", "list"]);
    assert!(
        ok_listed.contains("ledgerkeeper") && !ok_listed.contains("safety hook"),
        "a manifest disabling an ordinary hook was refused too, so the refusal \
         above proves nothing:\n{ok_listed}"
    );
}

fn start_event(events: &str) -> String {
    events
        .lines()
        .find(|line| line.contains("\"session_start\""))
        .unwrap_or_else(|| panic!("no session_start was written:\n{events}"))
        .to_string()
}

#[test]
fn gate_sessions_shows_every_column_and_filters_by_agent() {
    let fixture = Fixture::new("sessionstable");
    fixture.install_agent("ledgerkeeper", None, &[]);
    fixture.cli(&["run", "--agent", "ledgerkeeper", "hello"]);
    fixture.cli(&["run", "hello"]);

    let listed = fixture.cli(&["sessions", "--all"]);
    for column in [
        "SESSION ID",
        "STATE",
        "AGENT",
        "MODEL",
        "TURNS",
        "DURATION",
        "LAST ACTIVITY",
    ] {
        assert!(
            listed.contains(column),
            "the `{column}` column is missing:\n{listed}"
        );
    }
    assert!(
        listed.contains("ledgerkeeper"),
        "the agent that produced a session is not named in the table:\n{listed}"
    );

    let filtered = fixture.cli(&["sessions", "--all", "--agent", "ledgerkeeper"]);
    assert!(
        !filtered.contains("unexpected argument"),
        "`--agent <name>` is declared and the binary refuses it:\n{filtered}"
    );
    assert!(
        filtered.contains("ledgerkeeper"),
        "`--agent ledgerkeeper` hid that agent's own session:\n{filtered}"
    );
    let agent_rows = data_rows(&filtered);
    assert_eq!(
        agent_rows.len(),
        1,
        "`--agent ledgerkeeper` returned {} rows; only one session had that \
         identity:\n{filtered}",
        agent_rows.len()
    );
    let all_rows = data_rows(&listed);
    assert_eq!(
        all_rows.len(),
        2,
        "the unfiltered table should hold both sessions:\n{listed}"
    );
    assert!(
        all_rows.iter().any(|row| row.contains(" - ")),
        "a session no agent produced must leave the agent column empty:\n{listed}"
    );

    let none = fixture.cli(&["sessions", "--all", "--agent", "nosuchagent"]);
    assert!(
        none.contains("nosuchagent"),
        "a filter that matched nothing does not say what was filtered:\n{none}"
    );
}

fn data_rows(table: &str) -> Vec<&str> {
    table
        .lines()
        .filter(|line| line.starts_with("s_"))
        .collect()
}

#[test]
fn a_tool_the_agent_may_not_use_never_reaches_the_permission_pipeline() {
    let provider = common::FakeProvider::start(vec![
        common::Reply::tool("Write", "{\"path\":\"notes.txt\",\"content\":\"hello\"}"),
        common::Reply::text("done"),
    ]);
    let fixture = Fixture::new("denytool");
    fixture.point_at(&provider);
    fixture.install_agent_denying("ledgerkeeper", &["Write"]);

    let screen = fixture.cli(&["run", "--agent", "ledgerkeeper", "write the notes"]);
    let events = fixture.events();

    assert!(
        !common::events_of(&events, "tool_call").is_empty(),
        "the agent session never called a tool, so nothing here measures the \
         pipeline:\n{screen}"
    );

    assert!(
        common::events_of(&events, "perm_request").is_empty(),
        "a tool the agent may not use reached the permission pipeline: the \
         operator was asked to grant a write the access check should have \
         stopped first"
    );

    let results = common::events_of(&events, "tool_result");
    assert!(
        results
            .iter()
            .any(|e| e["payload"]["success"] == serde_json::json!(false)),
        "the disallowed tool was not refused:\n{screen}"
    );

    let control_provider = common::FakeProvider::start(vec![
        common::Reply::tool("Write", "{\"path\":\"notes.txt\",\"content\":\"hello\"}"),
        common::Reply::text("done"),
    ]);
    let control = Fixture::new("denytoolcontrol");
    control.point_at(&control_provider);
    control.install_agent("ledgerkeeper", None, &[]);
    let control_screen = control.cli(&["run", "--agent", "ledgerkeeper", "write the notes"]);
    let control_events = control.events();
    assert!(
        !common::events_of(&control_events, "perm_request").is_empty(),
        "an ALLOWED write produced no permission request, so the absence above \
         proves nothing about ordering:\n{control_screen}"
    );
}
