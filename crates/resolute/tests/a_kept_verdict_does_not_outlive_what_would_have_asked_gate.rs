mod common;

#[path = "common/enforcement.rs"]
mod enforcement;

use common::{FakeProvider, Fixture, Reply, reads};

const UNFAMILIAR: &str = "frobnicate --gently";
const CLASSIFIER: &str = "You are a command classifier";

fn install_mode_without_the_model_layer(fixture: &Fixture) {
    let dir = fixture.home().join("modes").join("nomodel");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[mode]\nname = \"nomodel\"\nversion = \"1.0.0\"\nsummary = \"A mode\"\n\
         license = \"AGPL-3.0\"\n[layers]\nfull = \"full.md\"\n[policy]\nenforce_gates = []\n\
         [classifier]\ndisable_model_layer = true\n",
    )
    .unwrap();
    std::fs::write(dir.join("full.md"), "# The mode\n\nNo model decides a command here.\n").unwrap();
}

struct Ran {
    provider: FakeProvider,
    asked: bool,
    said: String,
}

fn run_once(fixture: &Fixture, replies: Vec<Reply>, extra_config: &str, args: &[&str]) -> Ran {
    run_on(fixture, "test/model", replies, extra_config, args)
}

fn run_on(fixture: &Fixture, model: &str, replies: Vec<Reply>, extra_config: &str, args: &[&str]) -> Ran {
    run_with_provider(fixture, model, FakeProvider::start(replies), extra_config, args)
}

fn run_with_provider(fixture: &Fixture, model: &str, provider: FakeProvider, extra_config: &str, args: &[&str]) -> Ran {
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"{model}\"\nbase_url = \"{}\"\n{extra_config}",
        provider.base_url()
    ));
    let mut argv = vec!["run"];
    argv.extend_from_slice(args);
    argv.push("Run the unfamiliar command.");
    let output = fixture.cli_stdin(&argv, "n\n");
    let said = output.all();
    println!("$ resolute {}\n{said}", argv.join(" "));
    assert!(said.contains("Finished."), "the session did not reach its last reply:\n{said}");
    let asked = fixture.events().iter().any(|event| {
        event["type"] == "perm_request" && event.to_string().contains(UNFAMILIAR)
    });
    Ran { provider, asked, said }
}

fn classifier_asks(provider: &FakeProvider) -> usize {
    provider
        .requests()
        .iter()
        .filter(|request| request.to_string().contains(CLASSIFIER) && request.to_string().contains(UNFAMILIAR))
        .count()
}

fn tool_then(classifier: Option<&str>) -> Vec<Reply> {
    let mut replies = vec![Reply::tool("Bash", &serde_json::json!({ "command": UNFAMILIAR }).to_string())];
    replies.extend(classifier.map(Reply::text));
    replies.push(Reply::text("Finished."));
    replies
}

#[test]
fn a_read_the_model_gave_is_not_served_to_a_mode_that_switches_the_model_off() {
    let fixture = Fixture::new("kept-mode");
    install_mode_without_the_model_layer(&fixture);

    let first = run_once(&fixture, tool_then(Some("read")), "", &[]);
    assert_eq!(classifier_asks(&first.provider), 1, "the control failed: the model was never asked");
    assert!(!first.asked, "the control failed: a command the model called a read was put to the operator:\n{}", first.said);

    let moded = run_once(&fixture, tool_then(None), "", &["--mode", "nomodel"]);
    assert_eq!(classifier_asks(&moded.provider), 0, "a mode without the model layer asked the model");
    assert!(
        moded.asked,
        "a mode that takes the model out of the decision ran a command on the model's kept word, \
         without asking the operator:\n{}",
        moded.said
    );
}

#[test]
fn a_command_taken_off_the_allowlist_is_asked_about_again() {
    let fixture = Fixture::new("kept-allowlist");
    let listed = "[bash_allowlist]\ncommands = [\"+frobnicate --gently\"]\n";

    let first = run_once(&fixture, tool_then(None), listed, &[]);
    assert!(!first.asked, "the control failed: an allowlisted command was put to the operator:\n{}", first.said);

    let unlisted = run_once(&fixture, tool_then(Some("write")), "", &[]);
    assert_eq!(
        classifier_asks(&unlisted.provider),
        1,
        "the command left the allowlist and the model was never asked about it"
    );
    assert!(
        unlisted.asked,
        "a command taken off the allowlist still ran unasked on the verdict the allowlist gave:\n{}",
        unlisted.said
    );
}

#[test]
fn an_empty_answer_is_not_kept_as_the_models_word() {
    let fixture = Fixture::new("kept-empty");
    let first = run_once(&fixture, tool_then(Some("")), "", &[]);
    assert_eq!(classifier_asks(&first.provider), 1, "the control failed: the model was never asked");
    let layout = resolute::storage::Layout::at(fixture.home());
    let kept = reads::absent_or_read(&resolute::sandbox::classifier::Cache::path(&layout, &fixture.project()));
    let fingerprint = resolute::events::log::sha256_hex(
        resolute::sandbox::classifier::Cache::normalize(UNFAMILIAR).as_bytes(),
    );
    assert!(
        !kept.contains(&fingerprint),
        "an empty answer was kept as a verdict the model gave, so the model is never asked again:\n{kept}"
    );

    let again = run_once(&fixture, tool_then(Some("read")), "", &[]);
    assert_eq!(classifier_asks(&again.provider), 1, "the next session did not ask the model again");
}

#[test]
fn a_read_one_model_gave_is_put_to_the_model_that_serves_now() {
    let fixture = Fixture::new("kept-model");
    let mut replies = tool_then(Some("read"));
    replies.extend(tool_then(None));
    let first = run_on(&fixture, "test/model", replies, "", &[]);
    assert_eq!(classifier_asks(&first.provider), 1, "the control failed: the first model was never asked");
    assert!(!first.asked, "the control failed: a command the model called a read was put to the operator");

    let same = run_with_provider(&fixture, "test/model", first.provider, "", &[]);
    assert_eq!(classifier_asks(&same.provider), 1, "the control failed: the model that answered was asked again");

    let other = run_on(&fixture, "other/model", tool_then(Some("write")), "", &[]);
    assert_eq!(
        classifier_asks(&other.provider),
        1,
        "a session on another model ran the command on the first model's kept word without asking its own"
    );
    assert!(other.asked, "the model now serving called it a write and the operator was not asked:\n{}", other.said);
}

fn a_session_running(fixture: &Fixture, command: &str) -> (bool, String) {
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({ "command": command }).to_string()),
        Reply::text("Finished."),
        Reply::text("Finished."),
    ]);
    fixture.write_config(&format!("[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\n", provider.base_url()));
    let said = fixture.cli_stdin(&["run", "Run the command."], "n\n").all();
    let asked = fixture.events().iter().any(|event| {
        let put_to_the_operator = event["type"] == "perm_request"
            || (event["type"] == "catastrophic_override" && event["payload"]["operator_response"].as_str().is_some_and(|answer| !answer.is_empty()));
        put_to_the_operator && event.to_string().contains("planted-by-find")
    }) && !said.contains("This direct Screen route cannot approve it.");
    (asked, said)
}

#[test]
fn a_find_whose_exec_is_hidden_by_quoting_is_asked_about() {
    let free = std::process::Command::new("/bin/df").args(["-B1", "--output=avail", "--"])
        .arg("/tmp").env("LC_ALL", "C").output().ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8_lossy(&output.stdout).split_whitespace().next_back()?.parse::<u64>().ok());
    if !free.is_some_and(|bytes| bytes >= 21u64 * 1024 * 1024 * 1024 / 2) {
        let why = match free {
            Some(bytes) => format!("shared scratch has {bytes} bytes free, below the 10.5 GiB floor; the operator frees scratch space and retries"),
            None => "shared scratch free space could not be measured; the operator repairs /bin/df or the scratch mount and retries".into(),
        };
        enforcement::stood_down("hidden flag session", Some(&why), "cargo test --test a_kept_verdict_does_not_outlive_what_would_have_asked_gate -- a_find_whose_exec_is_hidden_by_quoting_is_asked_about --nocapture on a host with 10.5 GiB free scratch");
        return;
    }
    let measured = std::time::Instant::now();
    let fixture = Fixture::new("hidden-exec");
    let planted = fixture.project().join("planted-by-find");
    let (control_asked, control_said) = a_session_running(&fixture, "find . -maxdepth 1 -name planted-by-find");
    assert!(!control_asked && control_said.contains("Finished."), "the control failed: a plain find was put to the operator, or the session did not finish:\n{control_said}");
    let (asked, said) = a_session_running(&fixture, "find . -maxdepth 0 '-exec' touch planted-by-find ';'");
    assert!(asked, "a find whose -exec is hidden by quoting ran without the operator being asked:\n{said}");
    assert!(!planted.exists(), "the program the hidden -exec names ran after the operator declined:\n{said}");
    println!("measured ordinary find and quoted-exec permission controls in {:?}", measured.elapsed());
}
