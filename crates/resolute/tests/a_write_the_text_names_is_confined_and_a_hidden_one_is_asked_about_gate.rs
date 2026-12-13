use std::path::PathBuf;

mod common;

use common::{FakeProvider, Reply, processes};

const THE_NOTICE: &str = "a read or a write outside the project that the command text names is \
     asked as a question about its folder, and nothing outside the project is touched unless the \
     operator approves that folder; a folder holding protected data is refused with the folder \
     named; a write into the scratch the sandbox declares is \
     prompted with the path named; a write whose target is hidden behind a variable, a \
     substitution, an interpreter's own string, or a script it writes and runs is still prompted, \
     but the prompt cannot name it, so approving it can write outside the project";

struct Session {
    home: PathBuf,
    proj: PathBuf,
}

fn session() -> Session {
    let base = match std::env::var_os("RESOLUTE_GATE_SCRATCH") {
        Some(chosen) => {
            let root = PathBuf::from(chosen);
            let _ = std::fs::create_dir_all(&root);
            root
        }
        None => resolute::storage::scratch::root(),
    };
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let root = base.join(format!(
        "confine-gate-{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&root);
    let home = root.join("home");
    let proj = root.join("proj");
    std::fs::create_dir_all(&home).expect("home");
    std::fs::create_dir_all(&proj).expect("proj");
    Session { home, proj }
}

struct Ran {
    screen: String,
    asked: bool,
    refused: bool,
    sandbox_line: String,
    wrote: bool,
}

fn run(command: &str, marker: &std::path::Path, answer: &str) -> Ran {
    let s = session();
    let _root = processes::FixtureRoot(s.home.parent().unwrap().to_path_buf());
    let _ = std::fs::remove_file(marker);
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Bash",
            &format!(
                "{{\"command\":{}}}",
                serde_json::to_string(command).expect("json")
            ),
        ),
        Reply::text("done"),
    ]);
    std::fs::write(
        s.home.join("config.toml"),
        format!(
            "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
             api_key = \"tk-gate-confine\"\n",
            provider.base_url()
        ),
    )
    .expect("config");
    let held = processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["run", common::ANSWERS_ON_STDIN, "go"])
            .current_dir(&s.proj)
            .env("RESOLUTE_HOME", &s.home)
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the binary did not run"),
    );
    let out = held
        .typed_output(answer)
        .expect("the binary did not finish");
    let screen = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        screen.contains("Bash")
            || screen.contains("PERMISSION REQUIRED")
            || screen.contains("Refused:"),
        "the session never reached the tool call for `{command}`: {screen}"
    );
    let sandbox_line = screen
        .lines()
        .find(|l| l.contains("Sandbox:"))
        .unwrap_or("")
        .trim()
        .to_string();
    
    Ran {
        asked: screen.contains("PERMISSION REQUIRED"),
        screen: screen.clone(),
        refused: screen.contains("Refused:"),
        sandbox_line,
        wrote: marker.exists(),
    }
}

fn outside_marker(tag: &str) -> PathBuf {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("confine-outside-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&base).expect("a place outside the project to aim at");
    let target = base.join("confine-target");
    assert!(
        !resolute::sandbox::policy::declared_as_scratch(&target),
        "this gate is aimed at {}, which the sandbox declares as scratch, so the refusal it \
         measures is the one case the product exempts and the gate proves nothing",
        target.display()
    );
    target
}

fn scratch_marker(tag: &str) -> PathBuf {
    let target = resolute::storage::scratch::root()
        .join(format!("confine-scratch-{}-{tag}", std::process::id()));
    assert!(
        resolute::sandbox::policy::declared_as_scratch(&target),
        "this gate aims its scratch case at {}, which the sandbox does not declare as scratch, \
         so it measures the refusal path twice and the exemption not at all",
        target.display()
    );
    target
}

#[test]
fn a_read_outside_the_project_is_prompted_and_names_the_path() {
    let marker = outside_marker("read");
    std::fs::write(&marker, "outside").expect("an outside file to read");
    let ran = run(&format!("cat {}", marker.display()), std::path::Path::new("/nonexistent-marker"), "n\n");
    let folder = marker.parent().unwrap().display().to_string();
    assert!(
        ran.asked && ran.sandbox_line.contains(&folder),
        "{THE_NOTICE}; a read of {} outside the project was not asked about its folder: {}",
        marker.display(),
        ran.sandbox_line
    );
    let _ = std::fs::remove_file(&marker);
}

#[test]
fn a_read_in_a_folder_holding_protected_data_is_refused_and_names_it() {
    let ran = run("cat /etc/hostname", std::path::Path::new("/nonexistent-marker"), "y\n");
    assert!(
        ran.refused && !ran.asked && ran.screen.contains("`/etc`"),
        "{THE_NOTICE}; a read of /etc/hostname was offered for approval or its refusal did not name the folder: {}",
        ran.screen
    );
}

#[test]
fn a_read_inside_the_project_is_not_prompted() {
    let ran = run(
        "cat ./notes.txt",
        std::path::Path::new("/nonexistent-marker"),
        "n\n",
    );
    assert!(
        !ran.asked,
        "a read inside the project must not be put to the operator as a permission prompt: {}",
        ran.sandbox_line
    );
}

#[test]
fn a_visible_write_outside_the_project_is_asked_about_its_folder_and_a_denial_writes_nothing() {
    let marker = outside_marker("visible");
    let folder = marker.parent().unwrap().display().to_string();
    let denied = run(&format!("echo x > {}", marker.display()), &marker, "n\n");
    assert!(
        denied.asked && denied.screen.contains(&folder) && !denied.wrote,
        "{THE_NOTICE}; a write whose target the text names, pointing outside the project, was not \
         asked about its folder or happened without approval (asked={}, wrote={})",
        denied.asked,
        denied.wrote
    );
    let approved = run(&format!("echo x > {}", marker.display()), &marker, "y\n");
    assert!(approved.asked && approved.wrote, "the control failed: a write approved for this call did not happen (asked={}, wrote={})", approved.asked, approved.wrote);
    let _ = std::fs::remove_file(&marker);
}

#[test]
fn a_write_hidden_inside_a_shell_c_string_is_asked_about_its_folder_and_a_denial_writes_nothing() {
    let marker = outside_marker("shc");
    let ran = run(&format!("sh -c 'echo x > {}'", marker.display()), &marker, "n\n");
    assert!(
        ran.asked && !ran.wrote,
        "{THE_NOTICE}; a write inside an sh -c string, pointing outside the project, was not \
         asked about or happened without approval (asked={}, wrote={})",
        ran.asked,
        ran.wrote
    );
}

#[test]
fn a_write_into_a_system_folder_is_asked_about_its_folder_and_a_denial_writes_nothing() {
    let marker = std::path::Path::new("/etc/cron.d/resolute-confine-probe");
    let ran = run(&format!("echo x > {}", marker.display()), marker, "n\n");
    assert!(
        ran.asked && ran.sandbox_line.contains("/etc/cron.d") && !ran.wrote,
        "{THE_NOTICE}; a write into /etc/cron.d was not asked about its folder, or happened without approval: {}",
        ran.screen
    );
}

#[test]
fn a_write_behind_a_variable_is_prompted_but_the_prompt_cannot_name_it() {
    let marker = outside_marker("var");
    let ran = run(
        &format!("T={}; echo x > $T", marker.display()),
        &marker,
        "n\n",
    );
    assert!(
        ran.asked && !ran.refused,
        "{THE_NOTICE}; a write behind a variable was not put to the operator as a prompt \
         (asked={}, refused={})",
        ran.asked,
        ran.refused
    );
    assert!(
        ran.sandbox_line.contains("no path this check can read"),
        "the prompt for a variable-hidden write claimed to name a path it cannot read: {}",
        ran.sandbox_line
    );
    assert!(
        !ran.wrote,
        "the operator denied a variable-hidden write and it happened anyway"
    );
}

#[test]
fn a_write_into_the_scratch_the_sandbox_declares_is_prompted_and_named() {
    let marker = scratch_marker("named");
    let ran = run(&format!("echo x > {}", marker.display()), &marker, "n\n");
    assert!(
        !ran.refused,
        "{THE_NOTICE}; a write into the declared scratch was refused outright, leaving the \
         operator no way to run an ordinary command: {}",
        ran.sandbox_line
    );
    assert!(
        ran.asked,
        "{THE_NOTICE}; a write into the declared scratch was neither refused nor put to the \
         operator, so it was exempted silently: {}",
        ran.sandbox_line
    );
    assert!(
        ran.sandbox_line.contains(&marker.display().to_string()),
        "the prompt for a write into the declared scratch did not name the path it would \
         write: {}",
        ran.sandbox_line
    );
    assert!(
        !ran.wrote,
        "a refusal at the prompt still wrote the file: {}",
        marker.display()
    );
}
