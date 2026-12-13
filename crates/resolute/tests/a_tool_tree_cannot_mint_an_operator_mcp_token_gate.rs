#[path = "common/terminal.rs"]
mod terminal;

#[path = "common/enforcement.rs"]
mod enforcement;

#[path = "common/reads.rs"]
mod reads;

use std::process::{Command, Stdio};

struct Fixture(std::path::PathBuf);

impl Fixture {
    fn new(label: &str) -> Option<Self> {
        let free = Command::new("/bin/df").args(["-B1", "--output=avail", "--"])
            .arg("/tmp").env("LC_ALL", "C").output().ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8_lossy(&output.stdout).split_whitespace().next_back()?.parse::<u64>().ok());
        if !free.is_some_and(|bytes| bytes >= 21u64 * 1024 * 1024 * 1024 / 2) {
            let why = match free {
                Some(bytes) => format!("shared scratch has {bytes} bytes free, below the 10.5 GiB floor; the operator frees scratch space and retries"),
                None => "shared scratch free space could not be measured; the operator repairs /bin/df or the scratch mount and retries".into(),
            };
            enforcement::stood_down("the credential-writer CLI rows", Some(&why), "cargo test --test a_tool_tree_cannot_mint_an_operator_mcp_token_gate -- --nocapture on a host with 10.5 GiB free scratch");
            return None;
        }
        let root = resolute::storage::scratch::root().join(format!(
            "credential-gate-{label}-{}",
            resolute::session::live::new_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        Some(Self(root))
    }

    fn store(&self) -> std::path::PathBuf {
        resolute::mcp::tokens::store_path(&resolute::storage::Layout::at(&self.0))
    }

    fn id(&self) -> String {
        resolute::mcp::tokens::Store::load(self.store())
            .tokens()
            .first()
            .unwrap()
            .id
            .clone()
    }


}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_cli_requires_a_terminal_and_still_refuses_a_tool_with_one() {
    let Some(fixture) = Fixture::new("cli") else { return; };
    let run = |verb: &str, tty: bool, owner: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_resolute"));
        command
            .args(["mcp", "server", "token", verb])
            .env("RESOLUTE_HOME", &fixture.0)
            .env_remove(resolute::sandbox::kill::PROCESS_OWNER);
        if verb == "generate" {
            command.args(["--trust", "operator"]);
        } else {
            command.arg(fixture.id());
        }
        if owner {
            command.env(resolute::sandbox::kill::PROCESS_OWNER, "fixture-owner");
        }
        let keep = if tty {
            let (master, slave) = terminal::a_terminal();
            command.stdin(Stdio::from(slave));
            Some(master)
        } else {
            command.stdin(Stdio::null());
            None
        };
        let output = command.output().unwrap();
        drop(keep);
        output
    };
    let control = run("generate", true, false);
    assert!(
        control.status.success(),
        "the operator-terminal control could not mint: {}",
        String::from_utf8_lossy(&control.stderr)
    );
    let before = std::fs::read(fixture.store()).unwrap();
    for (verb, tty, owner) in [
        ("generate", false, false),
        ("generate", true, true),
        ("rotate", false, false),
        ("rotate", true, true),
        ("revoke", false, false),
        ("revoke", true, true),
    ] {
        let refused = run(verb, tty, owner);
        let said = String::from_utf8_lossy(&refused.stderr);
        let expected = if owner { "tool tree" } else { "stdin is not a terminal" };
        assert!(said.contains(expected), "the refused {verb} row did not explain {expected}: {said}");
        assert!(
            !refused.status.success(),
            "a token was minted without an operator terminal"
        );
        assert!(
            std::fs::read(fixture.store()).unwrap() == before,
            "a refused CLI token mutation changed the store"
        );
    }
}

#[test]
fn other_credential_and_approval_writers_refuse_a_tool_before_dispatch() {
    let Some(fixture) = Fixture::new("writers") else { return; };
    let run = |args: &[&str], owner: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_resolute"));
        command.args(args).env("RESOLUTE_HOME", &fixture.0)
            .env_remove(resolute::sandbox::kill::PROCESS_OWNER)
            .stdin(Stdio::null());
        if owner { command.env(resolute::sandbox::kill::PROCESS_OWNER, "fixture-owner"); }
        command.output().unwrap()
    };
    let control = run(&["config", "set", "daemon.log_level", "debug"], false);
    assert!(control.status.success(), "the operator configuration control failed: {}", String::from_utf8_lossy(&control.stderr));
    let layout = resolute::storage::Layout::at(&fixture.0);
    let agent_dir = layout.agents().join("fixture");
    std::fs::create_dir_all(&agent_dir).unwrap();
    std::fs::write(agent_dir.join(resolute::agents::identity::MANIFEST_FILE),
        "[agent]\nname = \"fixture\"\nversion = \"1.0.0\"\nsummary = \"Gate control\"\nlicense = \"AGPL-3.0\"\n[identity]\nrole = \"checker\"\npersona = \"Check the result.\"\n[runtime]\nmodel = \"test/model\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n").unwrap();
    resolute::agents::index::install(&layout, "fixture", resolute::storage::perms::Policy::default()).unwrap();
    for args in [vec!["agent", "budget", "override", "fixture", "--amount", "1"], vec!["agent", "activate", "fixture"]] {
        let control = run(&args, false);
        assert!(control.status.success(), "the unmarked agent control {args:?} failed: {}", String::from_utf8_lossy(&control.stderr));
    }
    let row = resolute::agents::index::row_of(&layout, "fixture").unwrap();
    assert_eq!(row.state, resolute::agents::lifecycle::State::Active, "the activation control did not arm the scheduler");
    assert_eq!(row.spend.override_amount, 1.0, "the budget control did not change the allowance");
    let index = resolute::agents::index::path(&layout);
    let index_before = std::fs::read(&index).unwrap();
    let path = fixture.0.join("config.toml");
    let before = std::fs::read(&path).unwrap();
    for args in [
        vec!["agent", "budget", "override", "fixture", "--amount", "2"],
        vec!["agent", "activate", "fixture"],
        vec!["agent", "pause", "fixture"],
        vec!["agent", "resume", "fixture"],
        vec!["agent", "terminate", "fixture"],
        vec!["config", "set", "daemon.log_level", "trace"],
        vec!["config", "unset", "daemon.log_level"],
        vec!["mcp", "add", "fixture", "--command", "/bin/true"],
        vec!["mcp", "auth", "fixture"],
        vec!["mcp", "relay", "enable", "fixture"],
        vec!["devices", "keys", "add", "fixture"],
        vec!["devices", "approve", "fixture"],
        vec!["keys", "add", "fixture"],
        vec!["hooks", "on", "fixture"],
        vec!["plugins", "enable", "fixture"],
        vec!["skills", "install", "fixture"],
        vec!["install", "fixture"],
        vec!["agent", "install", "fixture"],
        vec!["agent", "assistant", "fixture"],
        vec!["agent", "access", "grant", "fixture"],
        vec!["import", "fixture"],
        vec!["backup", "restore", "fixture"],
    ] {
        let refused = run(&args, true);
        let said = String::from_utf8_lossy(&refused.stderr);
        assert!(!refused.status.success() && said.contains("tool tree") && said.contains("own terminal"),
            "the writer {args:?} did not take the common tool-tree barrier");
        assert!(std::fs::read(&path).unwrap() == before, "a refused writer changed configuration");
        assert!(std::fs::read(&index).unwrap() == index_before, "a refused writer changed the agent index");
    }
    for args in [vec!["config", "get", "daemon.log_level"], vec!["mcp", "server", "token", "list"], vec!["devices", "keys", "list"]] {
        let read = run(&args, true);
        assert!(!String::from_utf8_lossy(&read.stderr).contains("changes operator credentials"),
            "the read {args:?} took the mutation barrier");
    }
}

#[test]
fn local_flags_do_not_move_a_credential_writer_around_its_tool_tree_barrier() {
    let Some(fixture) = Fixture::new("flags") else { return; };
    let hook = resolute::hooks::HOOKS.iter().find(|hook| resolute::hooks::switch_is_read(hook)).unwrap();
    std::fs::write(fixture.0.join("config.toml"), format!("[hooks.builtin]\n{} = true\n", hook.key)).unwrap();
    let run = |verb: &str, owner: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_resolute"));
        command.args(["hooks", "--all", verb, hook.key])
            .current_dir(&fixture.0)
            .env("RESOLUTE_HOME", &fixture.0)
            .env_remove(resolute::sandbox::kill::PROCESS_OWNER)
            .stdin(Stdio::null());
        if owner { command.env(resolute::sandbox::kill::PROCESS_OWNER, "fixture-owner"); }
        command.output().unwrap()
    };
    let control = run("off", false);
    assert!(control.status.success(), "the unmarked prefixed-flag control did not switch the hook: {}", String::from_utf8_lossy(&control.stderr));
    let path = fixture.0.join("config.toml");
    let before = std::fs::read(&path).unwrap();
    assert!(String::from_utf8_lossy(&before).contains("false"), "the control did not write its switch");
    let refused = run("on", true);
    let changed = std::fs::read(&path).unwrap() != before;
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success() && !changed && said.contains("tool tree") && said.contains("own terminal"), "a local flag bypassed the credential barrier: status={}, configuration_changed={changed}, stderr={said}", refused.status);
}

fn a_remaining_writer_is_named_and_refused(args: &[&str], act: &str) {
    let Some(fixture) = Fixture::new("remaining-writer") else { return; };
    let run = |args: &[&str], owner: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_resolute"));
        command.args(args).env("RESOLUTE_HOME", &fixture.0)
            .env_remove(resolute::sandbox::kill::PROCESS_OWNER)
            .stdin(Stdio::null());
        if owner { command.env(resolute::sandbox::kill::PROCESS_OWNER, "fixture-owner"); }
        command.output().unwrap()
    };
    let control = run(&["config", "set", "daemon.log_level", "debug"], false);
    assert!(control.status.success(), "the unmarked writer control failed: {}", String::from_utf8_lossy(&control.stderr));
    let path = fixture.0.join("config.toml");
    let before = std::fs::read(&path).unwrap();
    let tokens_before = (fixture.store().exists(), reads::absent_or_read_bytes(&fixture.store()));
    let refused = run(args, true);
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success() && said.contains(act) && said.contains("tool tree") && said.contains("own terminal"), "the {act} inventory row missed its named tool-tree refusal: {said}");
    assert_eq!(std::fs::read(&path).unwrap(), before, "a refused writer changed configuration");
    assert_eq!((fixture.store().exists(), reads::absent_or_read_bytes(&fixture.store())), tokens_before, "a refused writer changed the token store");
    assert_eq!(resolute::cli::operator_act::credential_command(args), Some(act));
}

macro_rules! remaining_writer_row {
    ($name:ident, $act:literal, [$($arg:literal),*]) => {
        #[test]
        fn $name() { a_remaining_writer_is_named_and_refused(&[$($arg),*], $act); }
    };
}

remaining_writer_row!(a_remaining_writer_models_default_is_named_and_refused, "resolute models default", ["models", "default", "fixture/model"]);
remaining_writer_row!(a_remaining_writer_models_add_is_named_and_refused, "resolute models add", ["models", "add", "--backend", "openai", "--id", "fixture/model"]);
remaining_writer_row!(a_remaining_writer_models_edit_is_named_and_refused, "resolute models edit", ["models", "edit", "fixture/model", "--window", "4096"]);
remaining_writer_row!(a_remaining_writer_models_remove_is_named_and_refused, "resolute models remove", ["models", "remove", "fixture/model"]);
remaining_writer_row!(a_remaining_writer_network_approve_is_named_and_refused, "resolute mcp server network approve", ["mcp", "server", "network", "approve", "fixture-token", "fixture-peer"]);
remaining_writer_row!(a_remaining_writer_network_pair_key_is_named_and_refused, "resolute mcp server network pair_key", ["mcp", "server", "network", "pair_key", "fixture-token", "fixture-key"]);
remaining_writer_row!(a_remaining_writer_network_add_interface_is_named_and_refused, "resolute mcp server network add_interface", ["mcp", "server", "network", "add_interface", "fixture-interface"]);
remaining_writer_row!(a_remaining_writer_network_add_range_is_named_and_refused, "resolute mcp server network add_range", ["mcp", "server", "network", "add_range", "127.0.0.0/8"]);
remaining_writer_row!(a_remaining_writer_network_unblock_is_named_and_refused, "resolute mcp server network unblock", ["mcp", "server", "network", "unblock", "127.0.0.1"]);
remaining_writer_row!(a_remaining_writer_network_plain_on_is_named_and_refused, "resolute mcp server network plain on", ["mcp", "server", "network", "plain", "on"]);
remaining_writer_row!(a_remaining_writer_session_approve_is_named_and_refused, "resolute session approve", ["session", "approve", "fixture-session", "yes"]);
remaining_writer_row!(a_remaining_writer_project_reset_seq_is_named_and_refused, "resolute project reset-seq", ["project", "reset-seq", "fixture-project"]);
