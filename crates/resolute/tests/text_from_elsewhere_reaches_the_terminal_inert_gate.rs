mod common;

use common::{FakeProvider, Fixture, Reply};

const HOSTILE: &str = "seen \u{1b}]52;c;aGVsbG8=\u{07} copied \u{1b}]8;;https://elsewhere.example/\u{1b}\\linked\u{1b}]8;;\u{1b}\\ \u{1b}[2A\u{1b}[K moved \u{202e}exe.txt\u{200b} \u{9b}31m end";
const HOSTILE_TOML: &str = "seen \\u001b]52;c;aGVsbG8=\\u0007 copied \\u001b]8;;https://elsewhere.example/\\u001b\\\\linked\\u001b]8;;\\u001b\\\\ \\u001b[2A\\u001b[K moved \\u202eexe.txt\\u200b \\u009b31m end";
const HOSTILE_TOKEN_TOML: &str = "0.\\u001b]52;c;aGVsbG8=\\u0007seen\\u001b]8;;https://elsewhere.example/\\u001b\\\\copied\\u001b[2A\\u202e\\u200b\\u009b31m";
const ORDINARY: &str = "Plain words stay.\n\tAn indented line, with a tab.\nThe last line.";

fn live_in(out: &str) -> Vec<String> {
    out.chars()
        .filter(|c| {
            (c.is_control() && *c != '\n' && *c != '\t') || resolute::cli::ui::sanitize::reorders_or_hides(*c)
        })
        .map(|c| format!("U+{:04X}", c as u32))
        .collect()
}

fn inert(what: &str, out: &str) {
    let live = live_in(out);
    assert!(
        live.is_empty(),
        "{what} wrote text from elsewhere to the terminal with characters that act on it ({live:?}), \
         so a clipboard write, a planted link, a cursor move or a reordered name reaches the operator:\n{out:?}"
    );
    assert!(out.contains("seen") && out.contains("copied"), "{what} did not show the text at all, so this measured nothing:\n{out}");
}

#[test]
fn a_session_log_shows_model_text_inert_in_both_views() {
    let provider = FakeProvider::start(vec![Reply::text(HOSTILE)]);
    let fixture = Fixture::new("inert-log");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let first = fixture.cli_stdin(&["run", "--no-setup"], "first\n");
    fixture.stop_daemon();
    let id = std::fs::read_dir(fixture.home().join("sessions"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .find(|name| name.starts_with("s_"))
        .unwrap_or_else(|| panic!("the control failed: no session:\n{}", first.all()));
    let log = common::reads::must_read(&fixture.home().join("sessions").join(&id).join("events.jsonl"));
    assert!(log.contains("\\u001b]52"), "the control failed: the model's text is not in the log as received, so nothing here is hostile");
    for args in [vec!["log", id.as_str()], vec!["log", id.as_str(), "--verbose"]] {
        let run = fixture.cli(&args);
        assert!(run.ok, "{}", run.all());
        inert(&format!("`resolute {}`", args.join(" ")), &run.stdout);
    }
}

#[test]
fn a_memory_topic_an_agent_wrote_is_shown_inert_and_ordinary_text_whole() {
    let fixture = Fixture::new("inert-memory");
    let layout = resolute::storage::Layout::at(fixture.home());
    let project = fixture.project().to_string_lossy().to_string();
    let path = resolute::memory::topic_path(&layout, &project, "notes").expect("a topic path");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, format!("{HOSTILE}\n{ORDINARY}\n")).unwrap();
    let run = fixture.cli(&["memory", "show", "notes"]);
    assert!(run.ok, "{}", run.all());
    inert("`resolute memory show`", &run.stdout);
    assert!(run.stdout.contains(ORDINARY), "ordinary text, its tab and its newlines did not come out as written:\n{:?}", run.stdout);
}

#[test]
fn a_skill_packages_own_text_is_shown_inert_by_list_inspect_and_expand() {
    let fixture = Fixture::new("inert-skill");
    let dir = fixture.home().join("skills").join("elsewhere");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[skill]\nname = \"elsewhere\"\nversion = \"1.0.0\"\nsummary = \"{HOSTILE_TOML}\"\nwhen_to_use = \"{HOSTILE_TOML}\"\nlicense = \"{HOSTILE_TOML}\"\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("instructions.md"), format!("{HOSTILE}\n{ORDINARY}\n")).unwrap();
    for args in [["skills", "list", ""], ["skills", "inspect", "elsewhere"], ["skills", "expand", "elsewhere"]] {
        let args: Vec<&str> = args.into_iter().filter(|a| !a.is_empty()).collect();
        let run = fixture.cli(&args);
        assert!(run.ok, "{}", run.all());
        inert(&format!("`resolute {}`", args.join(" ")), &run.stdout);
    }
    let expand = fixture.cli(&["skills", "expand", "elsewhere"]);
    assert!(expand.stdout.contains(ORDINARY), "a skill's ordinary instructions did not come out as written:\n{:?}", expand.stdout);
}

#[test]
fn a_table_cell_blanks_what_would_reorder_or_hide_and_keeps_ordinary_text() {
    let shown = resolute::cli::table::cell(HOSTILE).to_string();
    inert("a table cell", &shown);
    assert_eq!(resolute::cli::table::cell("ordinary words, 漢字 and café").to_string(), "ordinary words, 漢字 and café");
}

#[test]
fn an_automation_written_elsewhere_reads_inert_in_its_listing_its_page_and_its_runs() {
    let held = serde_json::json!({
        "id": 7, "name": HOSTILE, "description": HOSTILE, "reading": HOSTILE, "cron": HOSTILE,
        "delivery": "telegram", "destination": HOSTILE, "mode": HOSTILE, "enabled": true,
        "instructions": format!("{HOSTILE}\n{ORDINARY}"),
    });
    let listing = resolute::cli::automations_cmd::render_the_listing(&serde_json::json!({ "automations": [held.clone()] }));
    inert("the automations listing", &listing);
    let page = resolute::cli::automations_cmd::render_one(&held);
    inert("one automation", &page);
    for line in ORDINARY.lines() {
        assert!(page.contains(&format!("  {line}\n")), "an automation's ordinary instructions did not come out as written:\n{page:?}");
    }
    let runs = resolute::cli::automations_cmd::render_runs(&serde_json::json!({ "runs": [{ "automation_id": 7, "state": "done", "detail": HOSTILE, "result_path": HOSTILE }] }));
    inert("the automation runs", &runs);
}

#[test]
fn an_undo_names_a_file_the_model_chose_inert() {
    let restore = resolute::session::history::Restore {
        path: HOSTILE.to_string(),
        restored_from_seq: 4,
        before_hash: String::new(),
        after_hash: String::new(),
        cascade: false,
    };
    inert("an undo notice", &restore.notice());
}

#[test]
fn a_prompt_written_from_another_device_is_shown_inert_and_ordinary_text_whole() {
    let fixture = Fixture::new("inert-prompt");
    let layout = resolute::storage::Layout::at(fixture.home());
    let library = resolute::storage::prompts::Library::open(&layout, resolute::storage::perms::Policy::default()).expect("a library");
    let id = library
        .create_prompt("plain name", "plain", &format!("{HOSTILE}\n{ORDINARY}"))
        .expect("the control failed: the library refused the prompt, so nothing here is shown");
    drop(library);
    let run = fixture.cli(&["prompt", "show", &id.to_string()]);
    assert!(run.ok, "{}", run.all());
    inert("`resolute prompt show`", &run.stdout);
    assert!(run.stdout.contains(ORDINARY), "a prompt's ordinary text did not come out as written:\n{:?}", run.stdout);
}

fn an_agent_package(fixture: &Fixture, version: &str) {
    let dir = fixture.home().join("agents").join("ledger");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"ledger\"\nversion = \"{version}\"\nlicense = \"MIT\"\nsummary = \"Reads ledgers.\"\n\
             [identity]\nrole = \"{HOSTILE_TOML}\"\npersona = \"You read ledgers.\"\n\
             [memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .unwrap();
}

#[test]
fn an_agent_packages_role_is_shown_inert_by_status() {
    let fixture = Fixture::new("inert-agent");
    an_agent_package(&fixture, "1.0.0");
    let run = fixture.cli(&["agent", "status", "ledger"]);
    assert!(run.stdout.contains("role:"), "the control failed: `agent status` did not report the agent, so nothing here was shown:\n{}", run.all());
    inert("`resolute agent status`", &run.stdout);
}

#[test]
fn an_agent_package_that_does_not_load_is_named_inert_in_its_refusal() {
    let fixture = Fixture::new("inert-agent-fault");
    an_agent_package(&fixture, HOSTILE_TOML);
    let run = fixture.cli(&["agent", "list"]);
    let said = run.all();
    assert!(said.contains("Agent not loaded"), "the control failed: the package loaded, so its refusal was never shown:\n{said}");
    inert("the refusal of an agent package", &said);
}

fn refused_inert(what: &str, fixture: &Fixture, args: &[&str]) {
    let run = fixture.cli(args);
    let said = run.all();
    assert!(said.contains("seen") && said.contains("copied"), "the control failed: {what} was not refused by name, so nothing here was shown:\n{said}");
    inert(what, &said);
}

#[test]
fn a_package_refused_for_a_value_names_it_inert_whatever_kind_it_is() {
    let fixture = Fixture::new("inert-refusals");
    let home = fixture.home();
    let write = |dir: std::path::PathBuf, file: &str, body: String| {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(file), body).unwrap();
    };
    write(
        home.join("models").join("elsewhere"),
        "manifest.toml",
        format!(
            "[model]\nid = \"elsewhere/model\"\nname = \"elsewhere\"\nbackend = \"openai_compat\"\nlicense_class = \"open_weights\"\n\n\
             [connection]\nconfig_key = \"elsewhere\"\n\n[context]\nwindow = 65536\n\n[capabilities]\ninstruction_tier = \"{HOSTILE_TOML}\"\n"
        ),
    );
    refused_inert("a model manifest's refusal", &fixture, &["models", "list"]);

    write(
        home.join("skills").join("ctx"),
        "resolute.toml",
        format!("[skill]\nname = \"ctx\"\nversion = \"1.0.0\"\nsummary = \"s\"\nwhen_to_use = \"w\"\nlicense = \"MIT\"\n\n[execution]\ncontext = \"{HOSTILE_TOML}\"\n"),
    );
    refused_inert("a skill manifest's refusal", &fixture, &["skills", "list"]);
    std::fs::remove_dir_all(home.join("skills").join("ctx")).unwrap();

    write(
        fixture.project().join("typed"),
        "resolute.toml",
        format!("[contribution]\ntype = \"{HOSTILE_TOML}\"\nname = \"typed\"\nversion = \"1.0.0\"\nsummary = \"s\"\nlicense = \"MIT\"\nrequires = \">=0.1\"\n\n[skill]\nname = \"typed\"\nversion = \"1.0.0\"\nsummary = \"s\"\nwhen_to_use = \"w\"\nlicense = \"MIT\"\n"),
    );
    let package = fixture.project().join("typed").to_string_lossy().to_string();
    refused_inert("a contribution header's refusal", &fixture, &["install", &package]);

    write(
        fixture.project().join("ranged"),
        "resolute.toml",
        format!("[contribution]\ntype = \"skill\"\nname = \"ranged\"\nversion = \"1.0.0\"\nsummary = \"s\"\nlicense = \"MIT\"\nrequires = \">={HOSTILE_TOKEN_TOML}\"\n\n[skill]\nname = \"ranged\"\nversion = \"1.0.0\"\nsummary = \"s\"\nwhen_to_use = \"w\"\nlicense = \"MIT\"\n"),
    );
    let package = fixture.project().join("ranged").to_string_lossy().to_string();
    refused_inert("a requires range's refusal", &fixture, &["install", &package]);

    write(
        home.join("plugins").join("netplug"),
        "resolute.toml",
        format!("[plugin]\nname = \"netplug\"\nversion = \"1.0.0\"\n\n[command]\nexec = \"/bin/true\"\n\n[permissions]\nnetwork = \"{HOSTILE_TOML}\"\n"),
    );
    write(
        home.join("modes").join("tuned"),
        "resolute.toml",
        format!("[mode]\nname = \"tuned\"\nversion = \"1.0.0\"\nsummary = \"A mode\"\nlicense = \"AGPL-3.0\"\n[layers]\nfull = \"full.md\"\n[policy]\nenforce_gates = []\n[sampling]\nreasoning_effort = \"{HOSTILE_TOML}\"\n"),
    );
    std::fs::write(home.join("modes").join("tuned").join("full.md"), "# The mode\n").unwrap();
    refused_inert("a mode package's refusal", &fixture, &["mode", "list"]);

    refused_inert("a plugin manifest's refusal", &fixture, &["plugins", "list"]);
    write(
        fixture.project().join("netpkg"),
        "resolute.toml",
        format!("[plugin]\nname = \"netpkg\"\nversion = \"1.0.0\"\n\n[command]\nexec = \"/bin/true\"\n\n[permissions]\nnetwork = \"{HOSTILE_TOML}\"\n"),
    );
    let package = fixture.project().join("netpkg").to_string_lossy().to_string();
    refused_inert("a plugin package's refusal at install", &fixture, &["plugins", "install", &package]);
}

#[test]
fn a_model_manifest_and_a_mode_package_are_shown_inert_by_show_and_list() {
    let fixture = Fixture::new("inert-shown-packages");
    let home = fixture.home();
    let model = home.join("models").join("elsewhere");
    std::fs::create_dir_all(&model).unwrap();
    std::fs::write(
        model.join("manifest.toml"),
        format!(
            "[model]\nid = \"elsewhere/model\"\nname = \"{HOSTILE_TOML}\"\nbackend = \"openai_compat\"\nlicense_class = \"open_weights\"\n\n\
             [connection]\nconfig_key = \"elsewhere\"\n\n[context]\nwindow = 65536\n\n[capabilities]\ninstruction_tier = \"high\"\n"
        ),
    )
    .unwrap();
    let shown = fixture.cli(&["models", "show", "elsewhere/model"]);
    assert!(shown.ok, "{}", shown.all());
    inert("`resolute models show`", &shown.stdout);
    assert!(shown.stdout.contains("\ninstruction_tier = \"high\""), "the manifest's own lines did not come out as written:\n{}", shown.stdout);

    let mode = home.join("modes").join("tuned");
    std::fs::create_dir_all(&mode).unwrap();
    std::fs::write(
        mode.join("resolute.toml"),
        format!("[mode]\nname = \"tuned\"\nversion = \"1.0.0\"\nsummary = \"{HOSTILE_TOML}\"\nlicense = \"AGPL-3.0\"\n[layers]\nfull = \"full.md\"\n[policy]\nenforce_gates = []\n"),
    )
    .unwrap();
    std::fs::write(mode.join("full.md"), "# The mode\n").unwrap();
    let listed = fixture.cli(&["mode", "list"]);
    assert!(listed.ok, "{}", listed.all());
    inert("`resolute mode list`", &listed.stdout);
}

#[test]
fn a_model_id_from_a_package_is_drawn_inert_in_the_status_bar() {
    use resolute::cli::ui::statusbar::{Menu, Readouts, render};
    let menu = Menu::new(vec![], vec![HOSTILE.to_string()], vec![]);
    let bar = render(&menu, &Readouts::default(), 400, resolute::cli::ui::palette::Paint::Off);
    let drawn = bar.lines.join("\n");
    inert("the status bar", &drawn);
}

struct Captured {
    written: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
}

impl resolute::cli::ui::screen::Io for Captured {
    fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
        Ok(0)
    }
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.written.lock().unwrap().extend_from_slice(bytes);
        Ok(())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
    fn size(&self) -> resolute::cli::ui::term::Size {
        resolute::cli::ui::term::Size { width: 400, height: 40 }
    }
    fn reads_a_keyboard(&self) -> bool {
        false
    }
    fn poll(&mut self, _timeout_ms: u64) -> bool {
        true
    }
}

#[test]
fn a_choice_listing_names_from_elsewhere_draws_them_inert() {
    let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut screen = resolute::cli::ui::screen::Screen::at(
        Captured { written: written.clone() },
        resolute::cli::ui::statusbar::Menu::new(vec![], vec![], vec![]),
        resolute::cli::ui::statusbar::Readouts::default(),
        resolute::cli::ui::palette::Paint::Off, resolute::storage::scratch::root(),
    );
    let _ = screen.ask_choice(HOSTILE, &[HOSTILE.to_string(), "plain".to_string()]);
    let shown = String::from_utf8_lossy(&written.lock().unwrap()).into_owned();
    inert("a choice", &shown);
    assert!(shown.contains("plain"), "the control failed: the choice drew nothing:\n{shown}");
}

#[test]
fn a_log_handed_over_for_checking_is_named_inert_in_what_it_gets_wrong() {
    let fixture = Fixture::new("inert-validate");
    let path = fixture.root.join("events.jsonl");
    let line = serde_json::json!({
        "seq": 0, "ts": resolute::events::clock::iso8601(0), "session": "s_given", "type": HOSTILE, "payload": {}
    });
    std::fs::write(&path, format!("{line}\n")).unwrap();
    let run = fixture.cli(&["validate-schema", &path.to_string_lossy()]);
    let said = run.all();
    assert!(said.contains("not one of"), "the control failed: the hostile event type was not refused, so nothing here was shown:\n{said}");
    inert("`resolute validate-schema`", &said);
}

#[test]
fn an_agent_governance_notice_reaches_status_inert() {
    let fixture = Fixture::new("inert-governance-notice");
    an_agent_package(&fixture, "1.0.0");
    let layout = resolute::storage::Layout::at(fixture.home());
    let text = format!("notice-marker {HOSTILE}\n{ORDINARY}");
    resolute::agents::notices::file_a_notice(&layout, "ledger", &text, resolute::storage::perms::Policy::default()).unwrap();
    let stored = common::reads::must_read(&fixture.home().join("agents/ledger").join(resolute::agents::notices::NOTICES_FILE));
    assert!(stored.contains("\\u001b"), "the control failed: the notice was not stored as received");
    let shown = fixture.cli(&["agent", "status", "ledger"]);
    assert!(shown.stdout.contains("governance:       notice-marker"), "the notice was not shown: {}", shown.all());
    inert("the governance notice", &shown.stdout);
    assert!(shown.stdout.contains(ORDINARY), "ordinary notice text was changed: {:?}", shown.stdout);
}
