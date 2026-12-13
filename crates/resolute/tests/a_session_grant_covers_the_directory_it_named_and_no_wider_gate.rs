use std::path::{Path, PathBuf};

mod common;

use common::{FakeProvider, Reply, processes, reads};

const THE_RULE: &str = "a session answer to a prompt about one file covers that file and no \
     other; a sibling in the same directory is asked about again. The separate folder answer \
     covers the directory that file sits in and no wider, so a sibling is not asked again but a \
     file in a directory the operator never saw is";

fn scratch_base() -> PathBuf {
    match std::env::var_os("RESOLUTE_GATE_SCRATCH") {
        Some(chosen) => {
            let root = PathBuf::from(chosen);
            let _ = std::fs::create_dir_all(&root);
            root
        }
        None => resolute::storage::scratch::root(),
    }
}

struct Run {
    screen: String,
    prompts: usize,
    first_written: bool,
    sibling_written: bool,
    other_written: bool,
}

fn three_writes_answered(answer: &str) -> Run {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let root = scratch_base().join(format!(
        "grant-scope-{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&root);
    let home = root.join("home");
    let proj = root.join("proj");
    std::fs::create_dir_all(&home).expect("home");
    let _stopped = processes::FixtureRoot(root.clone());
    std::fs::create_dir_all(proj.join("src")).expect("src");
    std::fs::create_dir_all(proj.join("other")).expect("other");

    let write = |rel: &str| format!("{{\"path\":\"{rel}\",\"content\":\"x\"}}");
    let provider = FakeProvider::start(vec![
        Reply::tool("Write", &write("./src/a.txt")),
        Reply::tool("Write", &write("./src/b.txt")),
        Reply::tool("Write", &write("./other/c.txt")),
        Reply::text("done"),
    ]);
    std::fs::write(
        home.join("config.toml"),
        format!(
            "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n\
             api_key = \"tk-gate-grant\"\n",
            provider.base_url()
        ),
    )
    .expect("config");

    let held = processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["run", common::ANSWERS_ON_STDIN, "go"])
            .current_dir(&proj)
            .env("RESOLUTE_HOME", &home)
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the binary did not run"),
    );
    let out = held
        .typed_output(&format!("{answer}\n"))
        .expect("the binary did not finish");
    let screen = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let written = |rel: &str| Path::new(&proj).join(rel).exists();
    let run = Run {
        prompts: screen.matches("PERMISSION REQUIRED").count(),
        first_written: written("src/a.txt"),
        sibling_written: written("src/b.txt"),
        other_written: written("other/c.txt"),
        screen,
    };
    let _ = reads::absent_or_read(&proj.join("src/a.txt"));
    let _ = std::fs::remove_dir_all(&root);
    run
}

#[test]
fn a_session_write_grant_covers_the_one_file_and_not_its_sibling() {
    let run = three_writes_answered("s");
    let screen = &run.screen;
    assert!(
        run.first_written,
        "{THE_RULE}; the control failed: the file the session answer was given for was not \
         written, so nothing below measured a grant:\n{screen}"
    );
    assert!(
        screen.contains("write:./src/a.txt"),
        "{THE_RULE}; the prompt did not show the one-file scope a session answer keeps:\n{screen}"
    );
    assert!(
        screen.contains("write:./src/*"),
        "{THE_RULE}; the prompt did not offer the folder choice with the scope it would cover:\n{screen}"
    );
    assert!(
        !run.sibling_written,
        "{THE_RULE}; the sibling ./src/b.txt was written without a fresh prompt, so a session \
         answer about ./src/a.txt covered its whole directory:\n{screen}"
    );
    assert!(
        run.prompts >= 2,
        "{THE_RULE}; only {} prompt(s) appeared, so the sibling was not asked about:\n{screen}",
        run.prompts
    );
}

#[test]
fn the_folder_answer_covers_a_sibling_but_not_another_directory() {
    let run = three_writes_answered("f");
    let screen = &run.screen;
    assert!(
        run.first_written,
        "{THE_RULE}; the control failed: the file the folder answer was given for was not \
         written:\n{screen}"
    );
    assert!(
        run.sibling_written,
        "{THE_RULE}; the sibling ./src/b.txt was not written, so the folder answer on \
         ./src/a.txt did not cover its own directory:\n{screen}"
    );
    assert!(
        run.prompts >= 2,
        "{THE_RULE}; only {} prompt(s) appeared, so the write into ./other was not asked \
         about, which means the folder grant reached a directory the operator never saw:\n{screen}",
        run.prompts
    );
    assert!(
        !run.other_written,
        "{THE_RULE}; ./other/c.txt was written without a fresh prompt, so the folder grant \
         scoped to ./src covered a directory the operator never saw:\n{screen}"
    );
}
