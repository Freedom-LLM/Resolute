mod common;

use common::Fixture;
use resolute::cli::display_redaction::{DISPLAY_REDACTION_WARNING, WITHHELD_DISPLAY_FIELD, display_command};
use resolute::storage::{Layout, perms::Policy};
use std::io::Read;
use std::os::fd::FromRawFd;
use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};
use std::process::{Command, ExitCode};

const VALUE: &str = "fixture_amber_value";

struct Answers(usize);

impl resolute::cli::settings::Ask for Answers {
    fn choice(&mut self, _: &str, _: &[String]) -> std::io::Result<Option<usize>> { Ok(None) }
    fn line(&mut self, _: &str, _: Option<&str>, _: bool) -> std::io::Result<Option<String>> {
        self.0 += 1;
        Ok(Some(if self.0 <= 2 { "show 1" } else { "" }.to_string()))
    }
    fn say(&mut self, text: &str) -> std::io::Result<()> { println!("{text}"); Ok(()) }
}

fn populate(fixture: &Fixture, surface: &str) {
    let layout = Layout::at(fixture.home());
    match surface {
        "cabinet" => {
            let cabinet = resolute::context::cabinet::Cabinet::open(&layout,
                resolute::context::cabinet::Which::General, Policy::default()).unwrap();
            for n in 0..4 {
                cabinet.file(&layout, "s_display", format!("# {VALUE}\n## Details\nBody {n}.\n").as_bytes()).unwrap();
            }
        }
        "canary" => {
            for n in 0..4 {
                let held = resolute::tools::canary::state::Canary::from_value(&serde_json::json!({
                    "canary_id":format!("watch-{n}"), "name":VALUE, "session":"s_display",
                    "target_type":"file", "target":VALUE, "interval_sec":60,
                    "status":"active", "created_at":resolute::events::clock::iso8601(0)
                })).unwrap();
                resolute::tools::canary::state::save(&layout, Policy::default(), &held).unwrap();
            }
        }
        "prompt" => {
            let library = resolute::storage::prompts::Library::open(&layout, Policy::default()).unwrap();
            for n in 0..4 { library.create_prompt(&format!("Prompt {n}"), "general", VALUE).unwrap(); }
        }
        "team" => {
            let path = layout.agents().join("worker");
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join(resolute::contribution::FILE), format!(
                "[agent]\nname = \"worker\"\nversion = \"{}\"\nlicense = \"MIT\"\nsummary = \"Reports status\"\n[identity]\nrole = \"worker\"\npersona = \"Reports status\"\n[memory]\nscope = \"agent\"\n[schedule]\ntype = \"event-driven\"\n", env!("CARGO_PKG_VERSION")
            )).unwrap();
            let mut queue = resolute::agents::bus::Queue::new();
            for _ in 0..4 {
                queue.push(resolute::agents::comms::Message { approval: None,
                    from: "sender".into(), to: "worker".into(),
                    message_type: resolute::agents::comms::MessageType::Status,
                    content: VALUE.into(), priority: 0, platform_origin: false, sent_from_session: None,
                }, 1, &resolute::agents::bus::QueueLimits::from_config(None));
            }
            queue.save(&layout, "worker", Policy::default()).unwrap();
        }
        _ => {}
    }
}

struct ScreenKeys(std::collections::VecDeque<u8>);

impl resolute::cli::ui::screen::Io for ScreenKeys {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        match self.0.pop_front() { Some(byte) => { bytes[0] = byte; Ok(1) }, None => Ok(0) }
    }
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        std::io::stdout().write_all(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    fn size(&self) -> resolute::cli::ui::term::Size { resolute::cli::ui::term::Size { width: 100, height: 24 } }
    fn tty(&self) -> resolute::cli::ui::term::Tty { resolute::cli::ui::term::Tty::Piped }
    fn poll(&mut self, _: u64) -> bool { false }
}

fn redraw_permission_screen(data_root: &std::path::Path) {
    let menu = resolute::cli::ui::statusbar::Menu::new(vec![], vec![], vec![]);
    let mut screen = resolute::cli::ui::screen::Screen::at(
        ScreenKeys(b"dnn".iter().copied().collect()), menu,
        resolute::cli::ui::statusbar::Readouts::default(), resolute::cli::ui::palette::Paint::Off, data_root.to_path_buf(),
    );
    let prompt = resolute::cli::ui::permission::Prompt::Single {
        tool: "Read".into(), summary: VALUE.into(), classification: VALUE.into(),
        sandbox: VALUE.into(), grant_scope: VALUE.into(), folder_scope: String::new(), origin: None, breakdown: None,
    };
    for _ in 0..2 { assert!(screen.ask_permission(&prompt).unwrap().is_some()); }
}

#[test]
fn display_driver() -> ExitCode {
    let Ok(surface) = std::env::var("RESOLUTE_DISPLAY_SURFACE") else { return ExitCode::SUCCESS; };
    let home = std::path::PathBuf::from(std::env::var_os("RESOLUTE_HOME").unwrap());
    let layout = Layout::at(&home);
    if surface == "screen" { redraw_permission_screen(&home); return ExitCode::SUCCESS; }
    display_command(|| {
        match surface.as_str() {
            "cabinet" => match resolute::cli::cabinet_cmd::review(&mut Answers(0), &layout, Policy::default()) {
                Ok(text) => println!("{text}"),
                Err(err) => { eprintln!("{err}"); return ExitCode::FAILURE; }
            },
            "canary" => {
                let result = resolute::cli::canary_cmd::list(&layout, false);
                for line in result.lines { println!("{line}"); }
                if !result.ok { return ExitCode::FAILURE; }
            }
            "prompt" => return resolute::cli::prompt_cmd::run(&["list"], home.clone()),
            "team" => return resolute::cli::team_cmd::agent(&["messages", "worker"], home.clone()),
            "plugins" => {
                let changed = resolute::cli::plugins_cmd::Changed {
                    added: vec![VALUE.into(); 4], gone: vec![VALUE.into(); 4], different: vec![VALUE.into(); 4],
                    not_compared: vec![VALUE.into(); 4],
                    not_walked: vec![VALUE.into(); 4],
                };
                println!("{}", resolute::cli::plugins_cmd::changed_bytes_notice(
                    "package", env!("CARGO_PKG_VERSION"), "local package", "before", "after", Some(&changed)));
            }
            "permission" => {
                let prompt = resolute::cli::ui::permission::Prompt::Single {
                    tool: "Read".into(), summary: VALUE.into(), classification: VALUE.into(),
                    sandbox: VALUE.into(), grant_scope: VALUE.into(), folder_scope: String::new(), origin: None, breakdown: None,
                };
                for _ in 0..2 {
                    for line in prompt.render(100, resolute::cli::ui::palette::Paint::Off) { assert!(line.chars().count() <= 100, "warning overran its frame: {line}"); println!("{line}"); }
                }
            }
            "statusbar" => {
                let entry = resolute::cli::ui::statusbar::AgentEntry {
                    name: "worker".into(), role: VALUE.into(), persona: VALUE.into(),
                };
                let mut menu = resolute::cli::ui::statusbar::Menu::new(vec![], vec![], vec![entry]);
                menu.focused = true; menu.slot = 2;
                for _ in 0..2 {
                    for line in resolute::cli::ui::statusbar::panel(&menu, resolute::cli::ui::palette::Paint::Off) { assert!(line.chars().count() <= resolute::cli::ui::statusbar::PROFILE_WIDTH, "warning overran its panel: {line}"); println!("{line}"); }
                }
            }
            _ => panic!("unknown surface"),
        }
        ExitCode::SUCCESS
    })
}

fn check_surface(surface: &str) {
    let faults: &[&str] = if surface == "screen" { &["valid"] } else { &["valid", "truncated", "type", "unreadable"] };
    for &fault in faults {
        let fixture = Fixture::new(&format!("display-{surface}-{fault}"));
        populate(&fixture, surface);
        let text = match fault {
            "truncated" => format!("[secrets]\nprobe = \"{VALUE}\"\nbroken = [\n"),
            "type" => format!("[secrets]\nprobe = \"{VALUE}\"\nbroken = 7\n"),
            _ => format!("[secrets]\nprobe = \"{VALUE}\"\n"),
        };
        fixture.write_config(&text);
        let config = fixture.home().join("config.toml");
        if fault == "unreadable" { std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o000)).unwrap(); }
        // SAFETY: the call takes only flags and returns a fresh descriptor.
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
        assert!(fd >= 0);
        // SAFETY: ownership of the live descriptor is transferred exactly once.
        let mut watcher = unsafe { std::fs::File::from_raw_fd(fd) };
        let watched = std::ffi::CString::new(fixture.home().as_os_str().as_bytes()).unwrap();
        // SAFETY: the descriptor and nul-terminated path remain live through the call.
        assert!(unsafe { libc::inotify_add_watch(fd, watched.as_ptr(), libc::IN_OPEN | libc::IN_CLOSE_NOWRITE) } >= 0);
        let mut command = match surface {
            "canary" => { let mut c = Command::new(common::BIN); c.args(["canary", "list"]); c },
            "prompt" => { let mut c = Command::new(common::BIN); c.args(["prompt", "list"]); c },
            "team" => { let mut c = Command::new(common::BIN); c.args(["agent", "messages", "worker"]); c },
            _ => { let mut c = Command::new(std::env::current_exe().unwrap()); c.args(["--exact", "display_driver", "--nocapture"]); c },
        };
        let output = command
            .env("RESOLUTE_DISPLAY_SURFACE", surface).env("RESOLUTE_HOME", fixture.home())
            .current_dir(fixture.project()).output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let screen = format!("{stdout}{stderr}");
        let mut bytes = [0u8; 32768];
        let mut opens = 0;
        while let Ok(n) = watcher.read(&mut bytes) {
            if n == 0 { break; }
            let mut offset = 0;
            while offset + 16 <= n {
                let mask = u32::from_ne_bytes(bytes[offset + 4..offset + 8].try_into().unwrap());
                let len = u32::from_ne_bytes(bytes[offset + 12..offset + 16].try_into().unwrap()) as usize;
                let name = &bytes[offset + 16..offset + 16 + len];
                let name = name.split(|byte| *byte == 0).next().unwrap_or_default();
                if mask & libc::IN_OPEN != 0 && name == b"config.toml" { opens += 1; }
                offset += 16 + len;
            }
        }
        println!("SURFACE={surface} CONFIG={fault} EXIT={:?} CONFIG_OPENS={opens}\nSTDOUT:\n{stdout}\nSTDERR:\n{stderr}", output.status.code());
        assert!(!screen.contains("panicked at"), "the renderer panicked: {screen}");
        assert!(opens <= 1, "{surface}/{fault}: configuration was opened {opens} times");
        if fault == "valid" {
            assert_eq!(opens, 1, "the configured secret must actually be loaded");
            assert!(output.status.success(), "{surface}: {screen}");
            assert!(!screen.contains(VALUE), "{surface}: configured secret escaped: {screen}");
            assert!(screen.contains("REDACTED"), "{surface}: the protected cell was not drawn: {screen}");
        } else {
            assert!(!output.status.success(), "{surface}/{fault}: an unredactable display exited zero: {screen}");
            assert!(screen.contains(DISPLAY_REDACTION_WARNING), "{surface}/{fault}: {screen}");
            assert!(!screen.contains(VALUE), "{surface}/{fault}: an unsafe value reached the display: {screen}");
            if surface == "prompt" {
                assert!(!screen.contains("Prompt 0"), "{surface}/{fault}: a library was listed although where it is kept is not known: {screen}");
                assert!(screen.contains("stores.prompts"), "{surface}/{fault}: the refusal does not say which setting it could not read: {screen}");
            } else {
                assert!(screen.contains(WITHHELD_DISPLAY_FIELD), "{surface}/{fault}: no withheld field marker was drawn: {screen}");
            }
            assert!(!screen.contains("TOML parse error"), "raw parser diagnostics entered the display: {screen}");
        }
    }
}

#[test] fn cabinet_reports_unavailable_secret_redaction() { check_surface("cabinet"); }
#[test] fn canary_reports_unavailable_secret_redaction() { check_surface("canary"); }
#[test] fn prompt_reports_unavailable_secret_redaction() { check_surface("prompt"); }
#[test] fn team_reports_unavailable_secret_redaction() { check_surface("team"); }
#[test] fn plugins_report_unavailable_secret_redaction() { check_surface("plugins"); }
#[test] fn permission_reports_unavailable_secret_redaction() { check_surface("permission"); }
#[test] fn statusbar_reports_unavailable_secret_redaction() { check_surface("statusbar"); }

#[test] fn one_screen_keeps_its_redactor_for_later_prompts() { check_surface("screen"); }

#[test]
fn invalid_plugin_configuration_names_the_key_without_its_value() {
    let fixture = Fixture::new("display-plugin-config");
    fixture.write_config(&format!("[plugins]\nsources = \"{VALUE}\"\n"));
    let output = Command::new(common::BIN).args(["plugins", "install", "package", "--unconfined"])
        .env("RESOLUTE_HOME", fixture.home()).current_dir(fixture.project()).output().unwrap();
    let screen = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.status.code(), Some(3), "{screen}");
    assert!(screen.contains("Configuration error at `plugins.sources`."), "{screen}");
    assert!(screen.contains(DISPLAY_REDACTION_WARNING), "{screen}");
    assert!(!screen.contains(VALUE), "{screen}");
}
