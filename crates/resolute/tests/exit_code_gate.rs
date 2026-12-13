#[path = "common/source.rs"]
mod source;

mod common;

use common::Fixture;

const NOT_FOUND: i32 = 5;
const GENERAL: i32 = 1;
const SUCCESS: i32 = 0;
const CONFIG: i32 = 3;

#[test]
fn a_lookup_that_finds_nothing_exits_five() {
    let fixture = Fixture::new("exit-notfound");
    let mut wrong: Vec<String> = Vec::new();
    for args in [
        &["resume", "s_nosuchsession"][..],
        &["log", "s_nosuchsession"][..],
        &["models", "show", "nosuchmodel"][..],
        &["models", "remove", "nosuchmodel"][..],
        &[
            "models",
            "edit",
            "nosuchmodel",
            "--instruction-tier",
            "high",
        ][..],
        &["agent", "status", "nosuchagent"][..],
        &["skills", "show", "nosuchskill"][..],
        &["skills", "expand", "nosuchskill"][..],
        &["skills", "remove", "nosuchskill"][..],
        &["hooks", "show", "nosuchhook"][..],
        &["plugins", "remove", "nosuchplugin"][..],
        &["memory", "show", "nosuchtopic"][..],
    ] {
        let run = fixture.cli(args);
        if run.code() != NOT_FOUND {
            wrong.push(format!(
                "`resolute {}` exited {} and the declared code is {NOT_FOUND}: {}",
                args.join(" "),
                run.code(),
                run.all().lines().next().unwrap_or_default()
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "5 is not-found: a session, a model, an agent or a skill:\n  {}",
        wrong.join("\n  ")
    );    assert!(
        !fixture.home().join("sessions").join("s_nosuchsession").exists(),
        "looking up a session that does not exist left a directory for it behind"
    );
}

#[test]
fn an_automation_or_a_cascade_that_finds_nothing_is_not_found() {
    let fixture = Fixture::new("exit-notfound-daemon");
    let _daemon = fixture.start_daemon();
    for args in [
        &["automations", "show", "99"][..],
        &["automations", "disable", "99"][..],
        &["automations", "remove", "99"][..],
        &["sessions", "clean", "--cascade", "s_nosuchsession", "--dry-run"][..],
    ] {
        let run = fixture.cli(args);
        assert_eq!(run.code(), NOT_FOUND, "`resolute {}` exited {}: {}", args.join(" "), run.code(), run.all());
    }
    let listed = fixture.cli(&["automations", "list"]);
    assert_eq!(listed.code(), 0, "the control: listing no automations is not a lookup that failed: {}", listed.all());
}

#[test]
fn control_success_is_zero_and_a_non_lookup_failure_is_not_five() {
    let fixture = Fixture::new("exit-control");

    for args in [
        &["models", "list"][..],
        &["help"][..],
        &["skills", "list"][..],
    ] {
        let run = fixture.cli(args);
        assert_eq!(
            run.code(),
            SUCCESS,
            "`resolute {}` succeeded and did not exit 0:\n{}",
            args.join(" "),
            run.all()
        );
    }

    let added = fixture.cli(&[
        "models",
        "add",
        "--id",
        "m1",
        "--name",
        "M1",
        "--backend",
        "openai",
        "--window",
        "8000",
    ]);
    assert!(
        added.code() == SUCCESS,
        "the control needs a configured model and the add failed:\n{}",
        added.all()
    );
    let refused = fixture.cli(&["models", "edit", "m1", "--license-class", "own"]);
    assert_eq!(
        refused.code(),
        GENERAL,
        "a refusal that is not a lookup must keep the generic code:\n{}",
        refused.all()
    );
}

#[test]
fn a_model_that_cannot_be_reached_exits_four_and_one_that_answers_badly_does_not() {
    let refused = Fixture::new("exit-network");
    let closed = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = closed.local_addr().expect("its address").port();
    drop(closed);
    refused.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"d/e\"\nbase_url = \"http://127.0.0.1:{port}/v1\"\napi_key = \"tk-exit-network-0001\"\n"
    ));
    let run = refused.cli(&["run", "--no-setup", "say hello"]);
    assert_eq!(run.code(), 4, "a model whose connection was refused is a network error:\n{}", run.all());

    let provider = common::FakeProvider::start(vec![common::Reply::failure(400, "{\"error\": {\"message\": \"bad request\"}}")]);
    let answered = Fixture::new("exit-network-control");
    answered.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"d/e\"\nbase_url = \"{}\"\napi_key = \"tk-exit-network-0001\"\n",
        provider.base_url()
    ));
    let run = answered.cli(&["run", "--no-setup", "say hello"]);
    assert_ne!(run.code(), 0, "the control failed: a model that refused the request did not fail the run:\n{}", run.all());
    assert_ne!(run.code(), 4, "a model that was reached and refused the request was reported as a network error:\n{}", run.all());
}

#[test]
fn a_run_with_nothing_configured_exits_three() {
    let fixture = Fixture::new("exit-config");
    let run = fixture.cli(&["run", "say hello"]);
    assert_eq!(
        run.code(),
        CONFIG,
        "a missing configuration is a 3:\n{}",
        run.all()
    );
}

#[test]
fn the_exit_codes_no_shipping_path_can_return_do_not_grow() {
    const UNREACHABLE: &[&str] = &[];

    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect(&src, &mut files);
    assert!(
        files.len() > 100,
        "the scan found {} source files, so it is reading nothing",
        files.len()
    );

    let mut unreachable_now: Vec<&str> = Vec::new();
    for variant in [
        "Success",
        "General",
        "PermissionDenied",
        "Config",
        "Network",
        "NotFound",
        "Sandbox",
        "BudgetExceeded",
        "CleanupNeeded",
    ] {
        let needles = [
            format!("Exit::{variant}"),
            format!("Failure::{}", snake(variant)),
        ];
        let constructed = files.iter().any(|path| {
            !path.ends_with("cli/mod.rs") && {
                let shipping = shipping(&common::reads::must_read(path));
                needles.iter().any(|needle| shipping.contains(needle))
            }
        });
        if !constructed {
            unreachable_now.push(variant);
        }
    }

    assert!(
        !unreachable_now.contains(&"NotFound"),
        "the scanner reports `Exit::NotFound` as unreachable, and the gate above \
         proves the binary returns it — so this scan is reading nothing"
    );
    let grown: Vec<&&str> = unreachable_now
        .iter()
        .filter(|v| !UNREACHABLE.contains(v))
        .collect();
    assert!(
        grown.is_empty(),
        "these exit codes were reachable and are not any more: {grown:?}"
    );
    assert!(
        unreachable_now.len() <= UNREACHABLE.len(),
        "nine codes are declared; {} have no shipping site: {unreachable_now:?}",
        unreachable_now.len()
    );

    let manual = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/manual.md"),
    )
    .expect("docs/manual.md");
    assert!(
        manual.contains("Every code has a producer."),
        "the manual no longer says that every exit code has a producer"
    );
    assert!(
        !unreachable_now.contains(&"Network"),
        "`Exit::Network` has no producer, and an update check that cannot reach the \
         release location is what returns it"
    );
}

fn snake(variant: &str) -> String {
    let mut out = String::new();
    for (i, ch) in variant.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn collect(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in common::reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn shipping(text: &str) -> String {
    source::strip_test_blocks(text)
}

#[test]
fn a_memory_topic_that_is_there_and_cannot_be_read_is_not_reported_absent() {
    let fixture = Fixture::new("exit-unreadable-topic");
    let project = fixture.project().to_string_lossy().to_string();
    let path = resolute::memory::topic_path(
        &resolute::storage::Layout::at(fixture.home()),
        &project,
        "blocked",
    )
    .expect("`blocked` is a topic name");
    std::fs::create_dir_all(&path).expect("a directory where the topic file goes");

    let run = fixture.cli(&["memory", "show", "blocked"]);
    assert_eq!(
        run.code(),
        GENERAL,
        "a topic that exists and cannot be read exited {}: {}",
        run.code(),
        run.all()
    );
    assert!(
        run.all().contains("could not be read") && !run.all().contains("no memory topic"),
        "a topic that is there was reported missing: {}",
        run.all()
    );
}

#[test]
fn a_corrupt_task_index_exits_eight_and_a_confinement_this_host_cannot_give_exits_six() {
    let fixture = Fixture::new("exit-six-eight");
    let index = resolute::storage::Layout::at(fixture.home())
        .tasks()
        .join(resolute::agents::tasks::INDEX_FILE);
    std::fs::create_dir_all(index.parent().unwrap()).unwrap();
    std::fs::write(&index, "this is not a task record\n").unwrap();
    let listed = fixture.cli(&["task", "list"]);
    assert_eq!(listed.code(), 8, "a corrupt index: {}", listed.all());

    let package = fixture.project().join("sixpkg");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(
        package.join("resolute.toml"),
        "[plugin]\nname = \"sixplug\"\nversion = \"1.0.0\"\n\n\
         [command]\nexec = \"true\"\n\n[permissions]\nfilesystem = \"none\"\n",
    )
    .unwrap();
    let asked = fixture.cli(&["plugins", "install", "--confined", package.to_str().unwrap()]);
    match resolute::plugin::install::confinement_available() {
        false => assert_eq!(
            asked.code(),
            6,
            "a confined install this host cannot give: {}",
            asked.all()
        ),
        true => assert_ne!(asked.code(), 6, "a host that can confine refused confinement: {}", asked.all()),
    }
}

#[test]
fn a_setup_step_with_nobody_to_answer_it_does_not_exit_as_done() {
    let fixture = Fixture::new("exit-setup-eof");
    let step = fixture.cli_stdin(&["setup", "model"], "");
    let whole = fixture.cli_stdin(&["setup"], "");
    assert_eq!(step.code(), GENERAL, "`resolute setup model` with nobody to answer exited as if it had finished: {}", step.all());
    assert!(step.all().contains("No terminal to answer from"), "{}", step.all());
    assert_eq!(whole.code(), SUCCESS, "the control: the whole setup run by an installer with no terminal still ends cleanly: {}", whole.all());
}

#[test]
fn a_setup_whose_input_ends_after_an_answer_says_where_and_does_not_exit_as_done() {
    let fixture = Fixture::new("exit-setup-ended");
    let step = fixture.cli_stdin(&["setup", "model"], "1\n");
    assert_eq!(step.code(), GENERAL, "`resolute setup model` whose answers ran out exited as if it had finished: {}", step.all());
    assert!(
        step.all().contains("Input ended at") && step.all().contains("(Step 1: model)") && step.all().contains("setup model`"),
        "the step the input ended in, or how to continue it, is not said: {}",
        step.all()
    );
    assert!(!step.all().contains("No terminal"), "answers that ran out were described as no terminal: {}", step.all());
    let whole = fixture.cli_stdin(&["setup"], "1\n");
    assert_eq!(whole.code(), GENERAL, "a setup whose answers ran out part-way exited as if it had finished: {}", whole.all());
    assert!(whole.all().contains("Input ended at") && whole.all().contains("Continue: "), "{}", whole.all());
    assert!(!whole.all().contains("No terminal: setup stopped"), "answers that ran out were described as no terminal: {}", whole.all());
}

#[test]
fn a_setup_with_no_terminal_names_a_command_this_shell_can_run() {
    let fixture = Fixture::new("exit-setup-eof-path");
    let installed = std::path::Path::new(common::BIN).parent().unwrap();
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    assert!(
        !std::env::split_paths(&inherited).any(|entry| entry == installed),
        "the test's own PATH already holds the binary, so the off-PATH row would measure nothing"
    );
    let off = fixture.cli_stdin(&["setup"], "");
    assert_eq!(off.code(), SUCCESS, "{}", off.all());
    assert!(
        !off.stdout.contains("`resolute setup`") && !off.stdout.contains("`resolute run`"),
        "with the binary off PATH, the no-terminal setup tells the operator to type a command this shell cannot find: {}",
        off.stdout
    );
    assert!(
        off.stdout.contains("resolute setup`, or `")
            && off.stdout.contains("resolute run` (offers the same walkthrough)")
            && off.stdout.contains("`resolute` alone is not on this shell's PATH"),
        "{}",
        off.stdout
    );
    let on = fixture.cli_stdin_with_path(&["setup"], "", installed);
    assert_eq!(on.code(), SUCCESS, "{}", on.all());
    assert!(
        on.stdout.contains("run `resolute setup`, or `resolute run`"),
        "the control: with the binary on PATH the sentence names the bare commands: {}",
        on.stdout
    );
}

#[test]
fn an_attach_with_no_daemon_names_the_way_back_to_a_detached_session() {
    let fixture = Fixture::new("attach-no-daemon");
    for args in [&["attach"][..], &["attach", "00000000-0000-0000-0000-000000000000"][..]] {
        let attached = fixture.cli(args);
        assert_eq!(attached.code(), GENERAL, "{}", attached.all());
        assert!(
            attached.all().contains("no live session to attach to") && attached.all().contains("`resolute resume <id>`"),
            "`resolute {}` with no daemon does not point at the detached session it may be after: {}",
            args.join(" "),
            attached.all()
        );
    }
    let listed = fixture.cli(&["sessions"]);
    assert!(listed.ok, "the sentence sends the operator to `resolute sessions`, which does not answer with no daemon: {}", listed.all());

    let layout = resolute::storage::Layout::at(fixture.home());
    std::fs::create_dir_all(layout.pid().parent().unwrap()).unwrap();
    let mut holder = std::process::Command::new("bash")
        .args(["-c", "exec -a resolute-holder sleep 60"])
        .spawn()
        .expect("bash did not start");
    let named = std::time::Instant::now();
    while !common::reads::a_process_file(std::path::Path::new(&format!("/proc/{}/cmdline", holder.id()))).is_some_and(|cmdline| cmdline.starts_with(b"resolute-holder")) {
        assert!(named.elapsed() < std::time::Duration::from_secs(30), "the holder never took the name `resolute-holder`");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::fs::write(layout.pid(), format!("{}\n", holder.id())).unwrap();
    let live = fixture.cli(&["attach"]);
    let _ = holder.kill();
    let _ = holder.wait();
    assert!(
        live.all().contains("is running and its socket") && !live.all().contains("no live session to attach to"),
        "the control: a live daemon pid with no socket yet is not a stopped daemon: {}",
        live.all()
    );
}
