mod common;

use std::io::{BufRead, BufReader, Write};

use common::{FakeProvider, Fixture, Reply};

#[test]
fn a_page_watching_a_session_hears_the_answer_to_a_command_it_typed() {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("page-hears");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
        .to_string();

    let socket = fixture.home().join("resolute.sock");
    let stream = std::os::unix::net::UnixStream::connect(&socket).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    let send = |message: serde_json::Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    send(serde_json::json!({"type": "session.attach", "session_id": session, "view": "events"}));
    send(serde_json::json!({"type": "input", "session_id": session, "text": "/mode"}));

    let mut frames = Vec::new();
    let mut heard = None;
    let mut lines = BufReader::new(&stream).lines();
    for line in lines.by_ref() {
        let Ok(line) = line else { break };
        let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
        if frame["type"] == "said" && frame["text"].as_str().is_some_and(|text| text.contains("Modes:")) {
            heard = Some(frame);
            break;
        }
        frames.push(frame["type"].to_string());
    }
    send(serde_json::json!({"type": "input", "session_id": session, "text": "look"}));
    for line in lines.by_ref() {
        let Ok(line) = line else { break };
        let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
        if frame["type"] == "state" && frame["state"] == "waiting_user_input" && !provider.requests().is_empty() {
            break;
        }
    }
    send(serde_json::json!({"type": "status", "session_id": session}));
    let mut status = serde_json::Value::Null;
    for line in lines.by_ref() {
        let Ok(line) = line else { break };
        let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
        if frame["type"] == "reply" || frame["type"] == "error" {
            status = frame;
            break;
        }
    }
    let _ = fixture.cli(&["daemon", "stop"]);
    assert!(
        status["data"]["readouts"]["context_used"].as_u64().is_some_and(|used| used > 0),
        "the page is not told how much of its window a session has used: {status}"
    );
    let heard = heard.unwrap_or_else(|| {
        panic!("a page watching the session never heard the answer to `/mode`; it saw only: {frames:?}")
    });
    assert_eq!(heard["session_id"], session.as_str(), "the answer names another session: {heard}");
}

#[test]
fn a_page_watching_a_session_hears_a_question_the_session_asks_it() {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("page-hears-question");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
        .to_string();
    let socket = fixture.home().join("resolute.sock");
    let stream = std::os::unix::net::UnixStream::connect(&socket).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    let send = |message: serde_json::Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    send(serde_json::json!({"type": "session.attach", "session_id": session, "view": "events"}));
    send(serde_json::json!({"type": "input", "session_id": session, "text": "/rebel"}));
    let mut said = Vec::new();
    let mut asked = false;
    for line in BufReader::new(&stream).lines() {
        let Ok(line) = line else { break };
        let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
        if frame["type"] == "said" {
            let text = frame["text"].as_str().unwrap_or_default().to_string();
            asked = text.contains("Type REBEL to continue:");
            said.push(text);
            if asked {
                break;
            }
        }
    }
    let _ = fixture.cli(&["daemon", "stop"]);
    assert!(
        asked,
        "the session asked for a type-back and the page watching it was never told what to type: {said:?}"
    );
}

#[test]
fn a_page_watching_a_session_hears_the_choices_a_session_offers_it() {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("page-hears-choices");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
        .to_string();
    let socket = fixture.home().join("resolute.sock");
    let stream = std::os::unix::net::UnixStream::connect(&socket).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    let send = |message: serde_json::Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    send(serde_json::json!({"type": "session.attach", "session_id": session, "view": "events"}));
    send(serde_json::json!({"type": "input", "session_id": session, "text": "/prompts"}));
    let mut said = Vec::new();
    let mut asked = false;
    for line in BufReader::new(&stream).lines() {
        let Ok(line) = line else { break };
        let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
        if frame["type"] == "said" {
            let text = frame["text"].as_str().unwrap_or_default().to_string();
            asked = text.contains("Prompt library") && text.contains("1. NEW CATEGORY");
            said.push(text);
            if asked {
                break;
            }
        }
    }
    let _ = fixture.cli(&["daemon", "stop"]);
    assert!(
        asked,
        "the session offered numbered choices and the page watching it was never told what they were: {said:?}"
    );
}

#[test]
fn a_page_is_told_while_the_session_is_waiting_on_its_answer() {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("page-asking");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
        .to_string();
    let socket = fixture.home().join("resolute.sock");
    let stream = std::os::unix::net::UnixStream::connect(&socket).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    let send = |message: serde_json::Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    let mut lines = BufReader::new(&stream).lines();
    let mut until = |wanted: &dyn Fn(&serde_json::Value) -> bool| -> serde_json::Value {
        for line in lines.by_ref() {
            let Ok(line) = line else { break };
            let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
            if wanted(&frame) {
                return frame;
            }
        }
        serde_json::Value::Null
    };
    send(serde_json::json!({"type": "session.attach", "session_id": session, "view": "events"}));
    send(serde_json::json!({"type": "input", "session_id": session, "text": "/prompts"}));
    let offered = until(&|frame| frame["type"] == "said" && frame["text"].as_str().is_some_and(|text| text.contains("Prompt library")));
    send(serde_json::json!({"type": "status", "session_id": session}));
    let while_asked = until(&|frame| frame["type"] == "reply" || frame["type"] == "error");
    send(serde_json::json!({"type": "input", "session_id": session, "text": ""}));
    let closed = until(&|frame| frame["type"] == "said" && frame["text"].as_str().is_some_and(|text| text.contains("closed")));
    send(serde_json::json!({"type": "status", "session_id": session}));
    let after = until(&|frame| frame["type"] == "reply" || frame["type"] == "error");
    let _ = fixture.cli(&["daemon", "stop"]);

    assert!(!offered.is_null() && !closed.is_null(), "the drawer was never offered and closed, so nothing is measured");
    assert_eq!(while_asked["data"]["asking"], true, "the page is not told the session is waiting on its answer: {while_asked}");
    assert_eq!(after["data"]["asking"], false, "the page is still told the session waits after it was answered: {after}");
}

#[test]
fn a_secret_the_session_repeats_is_kept_back_from_the_page() {
    let secret = "tk-page-said-0001";
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("page-said-secret");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"{secret}\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
        .to_string();
    let socket = fixture.home().join("resolute.sock");
    let stream = std::os::unix::net::UnixStream::connect(&socket).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    let send = |message: serde_json::Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    send(serde_json::json!({"type": "session.attach", "session_id": session, "view": "events"}));
    send(serde_json::json!({"type": "input", "session_id": session, "text": format!("/mode {secret}")}));
    let mut answer = None;
    for line in BufReader::new(&stream).lines() {
        let Ok(line) = line else { break };
        if line.contains("\"said\"") && line.contains("Nothing matches") {
            answer = Some(line);
            break;
        }
    }
    let _ = fixture.cli(&["daemon", "stop"]);
    let answer = answer.expect("the session never answered the page's `/mode`, so nothing is measured");
    assert!(
        !answer.contains(secret),
        "the page was sent a configured secret the session repeated: {answer}"
    );
}

#[test]
fn a_page_is_told_how_long_a_session_has_been_in_its_state() {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("page-state-secs");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
        .to_string();
    let socket = fixture.home().join("resolute.sock");
    let stream = std::os::unix::net::UnixStream::connect(&socket).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    let send = |message: serde_json::Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    let mut lines = BufReader::new(&stream).lines();
    let mut until = |wanted: &dyn Fn(&serde_json::Value) -> bool| -> serde_json::Value {
        for line in lines.by_ref() {
            let Ok(line) = line else { break };
            let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
            if wanted(&frame) {
                return frame;
            }
        }
        serde_json::Value::Null
    };
    send(serde_json::json!({"type": "session.attach", "session_id": session, "view": "events"}));
    let _ = until(&|frame| frame["type"] == "attached");
    std::thread::sleep(std::time::Duration::from_millis(2200));
    send(serde_json::json!({"type": "status", "session_id": session}));
    let waited = until(&|frame| frame["type"] == "reply" || frame["type"] == "error");
    send(serde_json::json!({"type": "input", "session_id": session, "text": "look"}));
    let _ = until(&|frame| frame["type"] == "state" && frame["state"] == "running");
    send(serde_json::json!({"type": "status", "session_id": session}));
    let changed = until(&|frame| frame["type"] == "reply" || frame["type"] == "error");
    let _ = fixture.cli(&["daemon", "stop"]);

    let before = waited["data"]["state_secs"].as_u64();
    let after = changed["data"]["state_secs"].as_u64();
    assert!(before.is_some_and(|secs| secs >= 2), "the page is not told how long the session has been waiting: {waited}");
    assert!(
        after.is_some_and(|secs| secs < 2),
        "the time in a state did not start again when the state changed: {changed}"
    );
}

#[test]
fn a_page_is_told_when_the_answer_it_is_asked_for_is_a_secret() {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("page-asked-secret");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
        .to_string();
    let socket = fixture.home().join("resolute.sock");
    let stream = std::os::unix::net::UnixStream::connect(&socket).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    let send = |message: serde_json::Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    let mut lines = BufReader::new(&stream).lines();
    let mut until = |wanted: &dyn Fn(&serde_json::Value) -> bool| -> serde_json::Value {
        for line in lines.by_ref() {
            let Ok(line) = line else { break };
            let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
            if wanted(&frame) {
                return frame;
            }
        }
        serde_json::Value::Null
    };
    let said = |wanted: &'static str| move |frame: &serde_json::Value| frame["type"] == "said" && frame["text"].as_str().is_some_and(|text| text.starts_with(wanted));
    let reply = |frame: &serde_json::Value| frame["type"] == "reply" || frame["type"] == "error";
    send(serde_json::json!({"type": "session.attach", "session_id": session, "view": "events"}));
    send(serde_json::json!({"type": "input", "session_id": session, "text": "/model-config"}));
    let offered = until(&said("Configure a model provider"));
    send(serde_json::json!({"type": "input", "session_id": session, "text": "1"}));
    let endpoint = until(&said("Endpoint"));
    send(serde_json::json!({"type": "status", "session_id": session}));
    let at_the_endpoint = until(&reply);
    send(serde_json::json!({"type": "input", "session_id": session, "text": ""}));
    let key = until(&said("API key:"));
    send(serde_json::json!({"type": "status", "session_id": session}));
    let at_the_key = until(&reply);
    send(serde_json::json!({"type": "input", "session_id": session, "text": ""}));
    let _ = until(&said("No changes made"));
    send(serde_json::json!({"type": "status", "session_id": session}));
    let after = until(&reply);
    let _ = fixture.cli(&["daemon", "stop"]);

    assert!(
        !offered.is_null() && !endpoint.is_null() && !key.is_null(),
        "the session never reached the key it asks for, so nothing is measured: {offered} {endpoint} {key}"
    );
    assert_eq!(key["text"], "API key:", "the page was not told what the session asks for: {key}");
    assert_eq!(key["answer_is_secret"], true, "the line that asks for a secret does not say so, so a page masks its field only once a status read catches up: {key}");
    assert_eq!(endpoint["answer_is_secret"], false, "an endpoint was said as a secret question: {endpoint}");
    assert_eq!(offered["answer_is_secret"], false, "a chooser was said as a secret question: {offered}");
    assert_eq!(at_the_endpoint["data"]["asking"], true, "{at_the_endpoint}");
    assert_eq!(at_the_endpoint["data"]["answer_is_secret"], false, "an endpoint is not a secret: {at_the_endpoint}");
    assert_eq!(at_the_key["data"]["asking"], true, "{at_the_key}");
    assert_eq!(at_the_key["data"]["answer_is_secret"], true, "the page is not told the answer it is asked for is a secret: {at_the_key}");
    assert_eq!(after["data"]["answer_is_secret"], false, "the page is still told to keep an answer secret after it was given: {after}");
}

#[test]
fn a_page_that_ends_a_session_hears_its_parting_words_before_it_closes() {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("page-hears-goodbye");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run
        .stdout
        .split_whitespace()
        .find(|word| word.starts_with("s_"))
        .unwrap_or_else(|| panic!("run --detach named no session: {}", run.all()))
        .to_string();
    let socket = fixture.home().join("resolute.sock");
    let stream = std::os::unix::net::UnixStream::connect(&socket).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    let send = |message: serde_json::Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    send(serde_json::json!({"type": "session.attach", "session_id": session, "view": "events"}));
    send(serde_json::json!({"type": "input", "session_id": session, "text": "/end"}));
    let mut heard = Vec::new();
    for line in BufReader::new(&stream).lines() {
        let Ok(line) = line else { break };
        let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
        match frame["type"].as_str() {
            Some("said") => heard.push(format!("said {}", frame["text"].as_str().unwrap_or_default())),
            Some("closed") => {
                heard.push("closed".to_string());
                break;
            }
            _ => {}
        }
    }
    let _ = fixture.cli(&["daemon", "stop"]);
    assert_eq!(heard.last().map(String::as_str), Some("closed"), "the session never closed, so nothing is measured: {heard:?}");
    assert!(
        heard.iter().any(|line| line == "said Session ended."),
        "the page that ended the session was never told its parting words: {heard:?}"
    );
}

#[test]
fn an_answer_reaches_only_the_question_it_answers_and_never_the_model() {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("page-answers-bound");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run.stdout.split_whitespace().find(|word| word.starts_with("s_")).unwrap_or_else(|| panic!("run --detach named no session: {}", run.all())).to_string();
    let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    let send = |message: serde_json::Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    let mut lines = BufReader::new(&stream).lines();
    let mut until = |wanted: &dyn Fn(&serde_json::Value) -> bool| -> serde_json::Value {
        for line in lines.by_ref() {
            let Ok(line) = line else { break };
            let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
            if wanted(&frame) {
                return frame;
            }
        }
        serde_json::Value::Null
    };
    let said = |wanted: &'static str| move |frame: &serde_json::Value| frame["type"] == "said" && frame["text"].as_str().is_some_and(|text| text.starts_with(wanted));
    let refused = |frame: &serde_json::Value| frame["type"] == "error";
    const SECRET: &str = "answer-that-must-stay-home-4417";
    send(serde_json::json!({"type": "session.attach", "session_id": session, "view": "events"}));
    send(serde_json::json!({"type": "answer", "session_id": session, "text": SECRET, "secret": true}));
    let no_question = until(&refused);
    send(serde_json::json!({"type": "input", "session_id": session, "text": "/model-config"}));
    let _ = until(&said("Configure a model provider"));
    send(serde_json::json!({"type": "answer", "session_id": session, "text": "1", "secret": false}));
    let endpoint = until(&said("Endpoint"));
    send(serde_json::json!({"type": "answer", "session_id": session, "text": SECRET, "secret": true}));
    let not_for_a_secret = until(&refused);
    send(serde_json::json!({"type": "answer", "session_id": session, "text": "", "secret": false}));
    let key = until(&said("API key:"));
    send(serde_json::json!({"type": "answer", "session_id": session, "text": "", "secret": true}));
    let after_the_key = until(&|frame: &serde_json::Value| frame["type"] == "error" || (frame["type"] == "said" && !frame["text"].as_str().unwrap_or_default().starts_with("API key")));
    let _ = fixture.cli(&["daemon", "stop"]);
    let to_the_model = serde_json::to_string(&provider.requests()).unwrap_or_default();
    let message = |frame: &serde_json::Value| frame["message"].as_str().unwrap_or_default().to_string();
    assert!(message(&no_question).contains("no longer asking") && message(&no_question).contains("was not kept"), "an answer with no question open was not refused: {no_question}");
    assert!(!endpoint.is_null() && !key.is_null(), "the control: the chooser and the endpoint were answered and the session never reached the key: {endpoint} {key}");
    assert!(message(&not_for_a_secret).contains("does not take a secret"), "a secret offered to a question that does not take one was not refused: {not_for_a_secret}");
    assert_ne!(after_the_key["type"], "error", "the control: a secret answer to the question asking for it was refused: {after_the_key}");
    assert!(!to_the_model.contains(SECRET), "a refused answer reached the model");
}

#[test]
fn an_answer_naming_a_question_that_has_closed_is_refused_and_never_reaches_the_next_one() {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("page-answers-named");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let _daemon = fixture.start_daemon();
    let run = fixture.cli(&["run", "--detach", "--no-setup"]);
    let session = run.stdout.split_whitespace().find(|word| word.starts_with("s_")).unwrap_or_else(|| panic!("run --detach named no session: {}", run.all())).to_string();
    let stream = std::os::unix::net::UnixStream::connect(fixture.home().join("resolute.sock")).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    let send = |message: serde_json::Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    let mut lines = BufReader::new(&stream).lines();
    let mut until = |wanted: &dyn Fn(&serde_json::Value) -> bool| -> serde_json::Value {
        for line in lines.by_ref() {
            let Ok(line) = line else { break };
            let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
            if wanted(&frame) {
                return frame;
            }
        }
        serde_json::Value::Null
    };
    let said = |wanted: &'static str| move |frame: &serde_json::Value| frame["type"] == "said" && frame["text"].as_str().is_some_and(|text| text.starts_with(wanted));
    let numbered = |frame: &serde_json::Value| frame["type"] == "reply" && frame["data"]["session_id"].is_string();
    const STALE: &str = "typed-for-the-chooser-5521";
    send(serde_json::json!({"type": "session.attach", "session_id": session, "view": "events"}));
    send(serde_json::json!({"type": "input", "session_id": session, "text": "/model-config"}));
    let _ = until(&said("Configure a model provider"));
    send(serde_json::json!({"type": "status", "session_id": session}));
    let chooser = until(&numbered)["data"]["question"].clone();
    send(serde_json::json!({"type": "answer", "session_id": session, "text": "1", "secret": false, "question": chooser}));
    let endpoint = until(&said("Endpoint"));
    send(serde_json::json!({"type": "answer", "session_id": session, "text": STALE, "secret": false, "question": chooser}));
    let stale = until(&|frame: &serde_json::Value| frame["type"] == "error" || frame["type"] == "said");
    send(serde_json::json!({"type": "status", "session_id": session}));
    let open = until(&numbered)["data"]["question"].clone();
    send(serde_json::json!({"type": "answer", "session_id": session, "text": "", "secret": false, "question": open}));
    let key = until(&said("API key:"));
    send(serde_json::json!({"type": "answer", "session_id": session, "text": "", "secret": true}));
    let unnamed = until(&|frame: &serde_json::Value| frame["type"] == "error" || (frame["type"] == "said" && !frame["text"].as_str().unwrap_or_default().starts_with("API key")));
    let _ = fixture.cli(&["daemon", "stop"]);
    let to_the_model = serde_json::to_string(&provider.requests()).unwrap_or_default();
    assert!(chooser.is_u64() && open.is_u64() && chooser != open, "the control: status did not give the chooser and the endpoint question numbers of their own: {chooser} {open}");
    assert!(!endpoint.is_null() && !key.is_null(), "the control: an answer naming the open question was not taken: {endpoint} {key}");
    let told = stale["message"].as_str().unwrap_or_default();
    assert_eq!(stale["type"], "error", "an answer typed for the chooser was taken by the endpoint question after it: {stale}");
    assert!(told.contains("has asked another question since this answer was typed") && told.contains("was not sent"), "the refusal does not say in plain words why the answer was not sent: {told}");
    assert_ne!(unnamed["type"], "error", "an answer from an older page, which names no question, is no longer taken: {unnamed}");
    assert!(!to_the_model.contains(STALE), "an answer typed for a closed question reached the model");
}

#[test]
fn a_session_opens_its_drawers_on_its_own_project_not_the_directory_the_daemon_started_in() {
    let provider = FakeProvider::start(vec![Reply::text("On it.")]);
    let fixture = Fixture::new("page-drawer-project");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n\n\
         [daemon]\nshutdown_grace_secs = 1\n",
        provider.base_url()
    ));
    let elsewhere = fixture.root.join("where-the-daemon-started");
    std::fs::create_dir_all(elsewhere.join(".resolute")).unwrap();
    std::fs::write(elsewhere.join(".resolute/config.toml"), "[[[ this does not parse\n").unwrap();
    let _daemon = common::processes::Owned::adopt(
        std::process::Command::new(common::BIN)
            .args(["daemon", "start"])
            .current_dir(&elsewhere)
            .env("RESOLUTE_HOME", fixture.home())
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the daemon starts"),
    );
    let socket = fixture.home().join("resolute.sock");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::os::unix::net::UnixStream::connect(&socket).is_err() {
        assert!(std::time::Instant::now() < deadline, "the daemon did not open its socket");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let stream = std::os::unix::net::UnixStream::connect(&socket).expect("the daemon socket");
    stream.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    let send = |message: serde_json::Value| (&stream).write_all(format!("{message}\n").as_bytes()).unwrap();
    let mut lines = BufReader::new(&stream).lines();
    let mut until = |wanted: &dyn Fn(&serde_json::Value) -> bool| -> serde_json::Value {
        for line in lines.by_ref() {
            let Ok(line) = line else { break };
            let frame: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
            if wanted(&frame) {
                return frame;
            }
        }
        serde_json::Value::Null
    };
    let project = fixture.project().display().to_string();
    send(serde_json::json!({"type": "session.start", "project_path": project, "model": "", "detach": true}));
    let started = until(&|frame| frame["type"] == "reply" || frame["type"] == "error");
    let session = started["data"]["session_id"].as_str().unwrap_or_else(|| panic!("no session started: {started}")).to_string();
    send(serde_json::json!({"type": "session.attach", "session_id": session, "view": "events"}));
    let _ = until(&|frame| frame["type"] == "attached");
    send(serde_json::json!({"type": "input", "session_id": session, "text": "/prompts"}));
    let said = until(&|frame| {
        frame["type"] == "said"
            && frame["text"].as_str().is_some_and(|text| text.contains("Prompt library") || text.contains("did not load"))
    });
    let _ = fixture.cli(&["daemon", "stop"]);
    assert!(
        !said.is_null(),
        "the control failed: `/prompts` said neither that it opened nor that it could not"
    );
    assert!(
        said["text"].as_str().unwrap_or_default().contains("Prompt library"),
        "the prompt drawer read the configuration of the directory the daemon was started in, not the session's project: {said}"
    );
}
