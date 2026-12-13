mod common;

use common::processes::Owned;
use common::{FakeProvider, Reply};

use std::io::Read;
use std::os::fd::OwnedFd;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

struct Fixture {
    root: std::path::PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-statusbar-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        Fixture { root }
    }

    fn home(&self) -> std::path::PathBuf {
        self.root.join("home")
    }

    fn project(&self) -> std::path::PathBuf {
        self.root.join("project")
    }

    fn write_config(&self, text: &str) {
        std::fs::write(self.home().join("config.toml"), text).unwrap();
    }

    fn on_a_terminal(&self, args: &[&str], batches: &[&[u8]]) -> String {
        let (master, slave) = openpty();
        let (out, err, stdin) = (
            slave.try_clone().unwrap(),
            slave.try_clone().unwrap(),
            slave,
        );
        let mut child = Owned::adopt(
            Command::new(BIN)
                .args(args)
                .current_dir(self.project())
                .env("RESOLUTE_HOME", self.home())
                .env("NO_COLOR", "1")
                .env("TERM", "dumb")
                .stdin(Stdio::from(stdin))
                .stdout(Stdio::from(out))
                .stderr(Stdio::from(err))
                .spawn()
                .expect("the binary did not run"),
        );

        {
            use std::io::Write;
            let mut keyboard = std::fs::File::from(master.try_clone().unwrap());
            for batch in batches {
                std::thread::sleep(std::time::Duration::from_millis(1200));
                let _ = keyboard.write_all(batch);
                let _ = keyboard.flush();
            }
            std::thread::sleep(std::time::Duration::from_millis(1200));
            let _ = keyboard.write_all(b"/end\r");
            let _ = keyboard.flush();
        }

        let mut file = std::fs::File::from(master);
        let reader = std::thread::spawn(move || {
            let mut screen = Vec::new();
            let _ = file.read_to_end(&mut screen);
            screen
        });

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if std::time::Instant::now() >= deadline => {
                    let _ = child.kill();
                    break;
                }
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
                Err(err) => panic!("could not wait for the binary: {err}"),
            }
        }
        let _ = child.wait();
        common::stop_fixture_daemon(&self.home());
        String::from_utf8_lossy(&reader.join().expect("the pty reader panicked")).into_owned()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        common::stop_fixture_daemon(&self.home());
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn openpty() -> (OwnedFd, OwnedFd) {
    use std::os::fd::FromRawFd;
    let mut master = -1;
    let mut slave = -1;
    // SAFETY: both out-parameters are owned locals and the three optional
    // arguments are null, which `openpty` documents as "use the defaults".
    let rc = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    assert_eq!(rc, 0, "openpty failed: {}", std::io::Error::last_os_error());
    // SAFETY: `openpty` returned success, so both descriptors are open and owned
    // by this process; nothing else holds them.
    unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

fn figures_drawn(screen: &str) -> Vec<(bool, String)> {
    let shape = regex::Regex::new(r"(~?)([0-9][0-9.]*[KM]?)/[0-9][0-9.]*[KM]? \[[#.]{10}\]").unwrap();
    shape
        .captures_iter(screen)
        .map(|found| (!found[1].is_empty(), found[2].to_string()))
        .collect()
}

fn tokens_of(label: &str) -> f64 {
    match label.strip_suffix('K') {
        Some(thousands) => thousands.parse::<f64>().unwrap() * 1000.0,
        None => match label.strip_suffix('M') {
            Some(millions) => millions.parse::<f64>().unwrap() * 1_000_000.0,
            None => label.parse::<f64>().unwrap(),
        },
    }
}

fn two_turns(tag: &str, usage: Option<(u64, u64)>) -> Vec<(bool, String)> {
    let fixture = Fixture::new(tag);
    let reply = || Reply::TextUsage { content: "Noted, and here is a longer answer to carry.".into(), usage };
    let provider = FakeProvider::start(vec![reply(), reply()]);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-estimate-0001\"\ncontext_length = 128000\n",
        provider.base_url(),
    ));
    let long = format!("{}\r", "Remember every word of this line. ".repeat(40));
    let screen = fixture.on_a_terminal(&["run", "--no-setup"], &[b"First question.\r", long.as_bytes()]);
    let drawn = figures_drawn(&screen);
    println!("{drawn:?}");
    assert!(
        !drawn.is_empty(),
        "no context figure was drawn at all, so nothing here measures the bar:\n{screen}"
    );
    drawn
}

#[test]
fn a_figure_no_provider_counted_is_marked_on_every_turn_and_grows_with_the_conversation() {
    let drawn = two_turns("unreported", None);
    let last = drawn.last().unwrap();
    assert!(
        last.0,
        "after two turns the provider never counted, the bar shows {} as if a provider \
         had counted it: {drawn:?}",
        last.1
    );
    let first = drawn.iter().find(|(_, label)| tokens_of(label) > 0.0).expect("an estimate above zero");
    assert!(
        tokens_of(&last.1) > tokens_of(&first.1),
        "the estimate after a second, longer message is no larger than after the first, \
         so the first turn's figure was kept as if it were a count: {drawn:?}"
    );
}

#[test]
fn a_figure_the_provider_counted_is_drawn_without_the_mark() {
    let drawn = two_turns("reported", Some((9000, 3)));
    let last = drawn.last().unwrap();
    assert!(
        !last.0 && tokens_of(&last.1) == 9000.0,
        "the provider counted 9000 tokens but the bar shows {}{}: {drawn:?}",
        if last.0 { "~" } else { "" },
        last.1
    );
}

fn bars_drawn(screen: &str) -> Vec<String> {
    screen
        .split(['\r', '\n'])
        .filter(|line| line.contains("Mode ") && line.contains(" | Agent "))
        .map(str::to_string)
        .collect()
}

fn cost_on(bar: &str) -> Option<String> {
    let shape = regex::Regex::new(r"Cost (\$[0-9]+\.[0-9]{2}|FREE)").unwrap();
    shape.captures(bar).map(|found| found[1].to_string())
}

fn configured(fixture: &Fixture, provider: &FakeProvider) {
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
         api_key = \"tk-gate-estimate-0002\"\n",
        provider.base_url(),
    ));
}

fn priced(cost: Option<f64>) -> Reply {
    Reply::Text { content: "Done.".into(), cost, tokens_in: 120 }
}

#[test]
fn a_turn_that_reported_no_cost_takes_the_session_cost_off_the_bar() {
    let fixture = Fixture::new("cost-missed");
    let provider = FakeProvider::start(vec![priced(Some(0.39)), priced(None)]);
    configured(&fixture, &provider);
    let screen = fixture.on_a_terminal(&["run", "--no-setup"], &[b"One.\r", b"Two.\r"]);
    let bars = bars_drawn(&screen);
    let costs: Vec<Option<String>> = bars.iter().map(|bar| cost_on(bar)).collect();
    println!("{costs:?}");
    assert!(
        costs.contains(&Some("$0.39".to_string())),
        "the cost the first turn reported was never drawn, so nothing here measures the bar:\n{screen}"
    );
    assert_eq!(
        costs.last().cloned().flatten(),
        None,
        "after a turn the provider reported no cost for, the bar still shows a session cost \
         that leaves that turn out: {costs:?}"
    );
}

#[test]
fn a_resumed_session_shows_what_the_whole_session_cost() {
    let fixture = Fixture::new("cost-resumed");
    let provider = FakeProvider::start(vec![priced(Some(0.5))]);
    configured(&fixture, &provider);
    let mut earlier = resolute::session::live::LiveSession::start(
        &resolute::storage::Layout::at(fixture.home()),
        resolute::storage::perms::Policy::default(),
        4096,
        fixture.project().to_str().unwrap(),
        "test/model",
        serde_json::Map::new(),
        None,
        None,
        None,
        None,
    )
    .unwrap();
    earlier
        .transition(resolute::session::state::State::Running, resolute::session::state::Reason::OperatorInitiated)
        .unwrap();
    earlier.user_msg("One.").unwrap();
    let spent = resolute::gateway::Usage { tokens_in: Some(120), tokens_out: Some(8), cost: Some(0.25), ..Default::default() };
    earlier.model_turn(Some("Done."), &[], "stop", Some(spent), None, false, 1).unwrap();
    earlier
        .transition(resolute::session::state::State::WaitingUserInput, resolute::session::state::Reason::WaitingForUser)
        .unwrap();
    let id = earlier.id().to_string();
    drop(earlier);
    let screen = fixture.on_a_terminal(&["resume", &id], &[b"Two.\r"]);
    let costs: Vec<Option<String>> = bars_drawn(&screen).iter().map(|bar| cost_on(bar)).collect();
    println!("{costs:?}");
    assert_eq!(
        costs.last().cloned().flatten().as_deref(),
        Some("$0.75"),
        "the resumed session's bar does not show what the whole session cost, \
         only what was spent since it was resumed: {costs:?}\n{screen}"
    );
}

#[test]
fn a_model_served_on_this_machine_is_free_on_the_bar() {
    for local in ["ollama", "lmstudio", "vllm"] {
        let fixture = Fixture::new(local);
        let provider = FakeProvider::start(vec![priced(Some(0.5))]);
        fixture.write_config(&format!(
            "[model]\nbackend = \"{local}\"\nid = \"test/model\"\nbase_url = \"{}\"\n",
            provider.base_url(),
        ));
        let screen = fixture.on_a_terminal(&["run", "--no-setup"], &[b"One.\r"]);
        let costs: Vec<Option<String>> = bars_drawn(&screen).iter().map(|bar| cost_on(bar)).collect();
        println!("{local}: {costs:?}");
        assert!(!costs.is_empty(), "no bar was drawn for {local}:\n{screen}");
        assert!(
            costs.iter().all(|cost| cost.as_deref() == Some("FREE")),
            "a session served by {local} on this machine is not shown as FREE: {costs:?}"
        );
    }
}
