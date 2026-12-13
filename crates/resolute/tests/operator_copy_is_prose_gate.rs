#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const UNWALKED: &[&str] = &[
    "target",
    ".git",
    "dist",
    "node_modules",
    "__pycache__",
    ".venv",
];

const MACROS: &[&str] = &[
    "println!",
    "eprintln!",
    "writeln!",
    "write!",
    "print!",
    "eprint!",
    "format!",
];

const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "crates/resolute/src/tools/schedule.rs",
        "{event:?}",
        "not a message: the whole stored event is hashed into the fingerprint that \
         says whether this session's own event is unchanged since it wrote it, and \
         the text is never shown to anyone.",
    ),
    (
        "crates/resolute/src/daemon/registry.rs",
        "{within:?}",
        "the value is a `std::time::Duration`, which has no Display. Its debug \
         form is what a person would write — `20s`, `200ms` — where writing the \
         seconds alone renders every sub-second wait as `0s`.",
    ),
    (
        "crates/resolute/src/daemon/dashboard.rs",
        "format!(\"{value:?}\")",
        "the value is a header this server just refused, so it is whatever the \
         caller chose to send. A tab and any valid UTF-8 above ASCII survive \
         the parser, which includes the control characters above ASCII and the \
         Unicode line and paragraph separators. Display writes those into a \
         line-oriented log as invisible or terminal-significant bytes; the \
         debug form escapes them and quotes the value.",
    ),
    (
        "crates/resolute/src/daemon/dashboard.rs",
        "format!(\"{:?} and {} more byte(s)\"",
        "the same caller-chosen header, truncated. The debug form escapes the \
         part that is kept, and the count says how much was dropped so the \
         line cannot be read as the whole value.",
    ),
    (
        "crates/resolute/src/daemon/registry.rs",
        "format!(\"Session {id} did not answer within {timeout:?}.\")",
        "a Duration, which has no Display at all, and whose debug form is the \
         readable one — `30s` rather than a struct.",
    ),
    (
        "crates/resolute/src/acceptance/mod.rs",
        "\"{command:?} matched at {:?}, expected {expected:?}\"",
        "a diagnostic for whoever is reading a failing acceptance run, not for \
         an operator: it wants the classifier LAYER by its variant name, and \
         the command quoted so a trailing space is visible.",
    ),
    (
        "crates/resolute/src/tools/convert.rs",
        "other => format!(\"{other:?}\"),",
        "a YAML node that is not a scalar, being turned into a JSON object \
         key. There is no sentence for an arbitrary node here, and inventing \
         one would put a made-up key in the operator's converted document.",
    ),
];

fn allowed(path: &str, line: &str) -> Option<usize> {
    ALLOWED
        .iter()
        .position(|(file, text, _)| *file == path && line.contains(text))
}

fn rust_sources(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if !UNWALKED.contains(&name.as_str()) {
                rust_sources(&path, root, out);
            }
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let body = reads::must_read(&path);
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        out.push((rel, body));
    }
}

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the workspace root is two levels above the crate")
        .to_path_buf()
}

fn debug_in_a_message(lines: &[&str], index: usize) -> bool {
    let line = lines[index];
    if !line.contains(":?}") {
        return false;
    }
    let start = index.saturating_sub(3);
    let window = lines[start..=index].join("\n");
    MACROS.iter().any(|macro_name| window.contains(macro_name))
}

#[test]
fn no_operator_message_is_built_with_debug_formatting() {
    let root = repository_root();
    let mut files = Vec::new();
    rust_sources(&root, &root, &mut files);
    assert!(
        files.len() > 50,
        "the walk found only {} Rust files, so it is broken rather than the \
         tree being small",
        files.len()
    );

    let mut found = Vec::new();
    let mut used: BTreeSet<usize> = BTreeSet::new();
    for (path, body) in &files {
        if path.starts_with("crates/resolute/tests/") {
            continue;
        }
        let shipping = source::strip_test_blocks(body);
        let lines: Vec<&str> = shipping.lines().collect();
        for index in 0..lines.len() {
            if !debug_in_a_message(&lines, index) {
                continue;
            }
            match allowed(path, lines[index]) {
                Some(row) => {
                    used.insert(row);
                }
                None => found.push(format!("{path}:{}  {}", index + 1, lines[index].trim())),
            }
        }
    }

    assert!(
        found.is_empty(),
        "{} operator message(s) built with debug formatting. If the type has \
         a Display impl, the fix is to drop the `?`. If it genuinely has none, add a row to ALLOWED with the \
         reason.\n  {}",
        found.len(),
        found.join("\n  ")
    );

    let stale: Vec<&str> = ALLOWED
        .iter()
        .enumerate()
        .filter(|(row, _)| !used.contains(row))
        .map(|(_, (_, text, _))| *text)
        .collect();
    assert!(
        stale.is_empty(),
        "exemption(s) matched nothing, so they have outlived what they \
         excused. Delete them: {stale:?}"
    );
}

#[test]
fn the_search_finds_debug_formatting_when_it_is_there() {
    let lines = vec![
        "            failures.push(format!(",
        "                \"line {}: not a valid event envelope: {err:?}\",",
        "                index + 1",
        "            ));",
    ];
    assert!(
        debug_in_a_message(&lines, 1),
        "the search cannot see a debug format on a wrapped macro argument, \
         which is the exact shape of the defect it exists to find"
    );

    let same_line = vec!["    eprintln!(\"cannot read it: {err:?}\");"];
    assert!(
        debug_in_a_message(&same_line, 0),
        "the search cannot see a debug format on the macro's own line"
    );

    let not_a_message = vec![
        "    let shape = format_args_only_here(x);",
        "    // {err:?}",
    ];
    assert!(
        !debug_in_a_message(&not_a_message, 1),
        "the search fires on a debug format that is not in a message at all"
    );
}

fn refusal_names_repair(said: &str) -> bool {
    let lower = said.to_ascii_lowercase();
    ["operator", "package author", "program that sent it", "endpoint provider", "resolute maintainer", "you ", "calling session"]
        .iter().any(|actor| lower.contains(actor))
        && [" must ", " should ", " can "].iter().any(|remedy| lower.contains(remedy))
}

#[test]
fn sandbox_and_security_refusals_name_who_can_repair_them() {
    let root = repository_root();
    let mut files = Vec::new();
    for folder in ["sandbox", "security"] {
        rust_sources(&root.join("crates/resolute/src").join(folder), &root, &mut files);
    }
    assert!(files.len() >= 25, "the refusal walk did not inspect both source trees");
    let literal = regex::Regex::new(r#""(?:[^"\\]|\\[\s\S])*""#).unwrap();
    let mut found = Vec::new();
    let mut measured = 0;
    for (path, body) in files {
        let shipping = source::strip_test_blocks(&body);
        for text in literal.find_iter(&shipping) {
            let said = text.as_str();
            let before = &shipping[..text.start()];
            let before = before.trim_end();
            let direct_error = before.ends_with("io::Error::other(") || before.ends_with("io::Error::other(format!(") || before.ends_with("Err(format!(");
            let refusal = direct_error || said.contains("could not be opened before it is granted")
                || said.contains("could not be opened to check before it is given to write")
                || said.contains("could not be written:")
                || said.contains("Until it is fixed, every device type is held at safety.")
                || ["Refused:", "Refused at the egress bridge:", "Tool launch refused:",
                "Cannot create the session network namespace:", "Write rejected:",
                "Redaction failure:", "Event NOT written:", "The peer", "The WebSocket",
                "the egress door", "the child sent", "Binary signature",
                "No signature file", "This build has no embedded", "Tool `",
                "Sandbox namespace creation failed.", "Sandbox: it could not",
                "refusing to start the tool unconfined:", "The egress bridge permitted",
                "The egress bridge reached", "the record is held by another writer",
                "The classifier cache", "Device tiers could not be encoded:"]
                .iter().any(|start| said.starts_with(&format!("\"{start}")));
            if !refusal { continue; }
            if said == "\"Refused at the egress bridge: {why}\"" || said == "\"Refused at the egress bridge: the request's Host header is unusable: {why}\"" {
                continue;
            }
            measured += 1;
            if !refusal_names_repair(said) { found.push(format!("{path}: {said}")); }
        }
    }
    assert!(measured >= 50, "only {measured} refusal messages were inspected");
    assert!(found.is_empty(), "refusals without an actor and a repair: {}", found.join("\n"));
    eprintln!("inspected {measured} shipping refusal messages in sandbox and security");
}

#[test]
fn refusal_repair_shape_rejects_an_unnamed_or_unactionable_fix() {
    assert!(!refusal_names_repair("Refused: namespace setup failed."));
    assert!(!refusal_names_repair("Refused: the operator sees namespace setup failed."));
    assert!(!refusal_names_repair("Refused: run doctor."));
    assert!(refusal_names_repair("Refused: the operator should run `resolute doctor`."));
    assert!(refusal_names_repair("Refused: the package author must repair the permission manifest."));
    assert!(refusal_names_repair("Refused: the program that sent it must use an HTTP client or a CONNECT tunnel."));
}

#[test]
fn typed_security_errors_name_the_actor_and_repair() {
    use resolute::security::{egress::Rule, signing::Verification, injection::BashRefusal};
    let mut messages = Vec::new();
    for entry in ["missing-port", "host:no-port", ":443", "host:0", "host.*:443"] {
        messages.push(Rule::parse(entry).unwrap_err().to_string());
    }
    for state in [Verification::Failed, Verification::MissingSignature, Verification::UnreadableSignature, Verification::NoEmbeddedKey] {
        messages.push(state.message().to_string());
    }
    for refused in [BashRefusal::Secret("credential".into()), BashRefusal::Host("outside.example:443".into()), BashRefusal::Unreadable, BashRefusal::BrowserProgramChosen, BashRefusal::PowerShellMayReachTheNetwork, BashRefusal::TlsCertificateConfiguration("-k".into()), BashRefusal::OpaquePackageCarrier("--userconfig".into()), BashRefusal::ContainerBuild("podman".into()), BashRefusal::ContainerBuild("docker".into())] {
        messages.push(refused.message());
    }
    messages.push(resolute::security::injection::refusal_to_a_local_server("credential", "server environment"));
    let failed_socket = resolute::security::outbound::a_websocket_that_stays_where_it_was_sent("ftp://127.0.0.1/").unwrap_err();
    messages.push(failed_socket.to_string());
    messages.push(resolute::security::secrets::MEMORY_WRITE_REJECTED.to_string());
    messages.push(resolute::sandbox::redaction::VERIFICATION_FAILURE.to_string());
    for said in messages { assert!(refusal_names_repair(&said), "{said}"); }
}

#[test]
fn namespace_manifest_and_schema_refusals_name_the_actor_and_repair() {
    use resolute::sandbox::{manifest::ManifestError, Degradation};
    use resolute::security::bridge::{Posture, Unusable};
    let messages = [
        Degradation::SetupFailed.notice().unwrap().to_string(),
        Degradation::SetupFailed.as_the_model_reads_it(),
        Posture::SetupFailed.doctor_sentence().to_string(),
        Unusable::NotHttp.to_string(),
        Unusable::NotForwardable { method: "GET".into() }.to_string(),
        Unusable::BadAuthority { authority: "bad".into() }.to_string(),
        ManifestError::UnjustifiedFullEgress { tool: "test".into() }.to_string(),
        ManifestError::BadEgress { tool: "test".into(), found: "bad".into() }.to_string(),
        resolute::sandbox::tiers::NEVER_FROM_A_HARDWARE_WAKE.to_string(),
    ];
    for said in messages { assert!(refusal_names_repair(&said), "{said}"); }
}

#[test]
fn the_declared_limit_note_is_not_a_refusal_so_it_carries_no_repair() {
    for schema in [serde_json::json!(false), serde_json::json!({"$ref": "unsupported"}),
        serde_json::json!({"type": "object", "required": ["amount"]}),
        serde_json::json!({"type": "object", "properties": {"amount": {"type": "number", "maximum": 1}}})] {
        let args = serde_json::json!({"amount": 2});
        let args = if schema.get("required").is_some() { serde_json::Map::new() } else { args.as_object().unwrap().clone() };
        let said = resolute::sandbox::tiers::outside_declared_limits(&schema, &args, false).unwrap();
        assert!(!refusal_names_repair(&said), "the call this note is shown for proceeds at the Safety tier, so a repair sentence tells the operator to fix something that was not refused: {said}");
        assert!(!said.is_empty() && !said.ends_with('.'), "the note is finished by the notice that quotes it: {said}");
    }
}

#[test]
fn a_message_uses_one_term_for_one_thing_and_says_what_to_do() {
    let root = repository_root();
    let read = |path: &str| std::fs::read_to_string(root.join(path)).unwrap_or_else(|why| panic!("{path}: {why}"));
    let deploy = read("dashboard/src/components/DeployMenu.tsx");
    assert!(deploy.contains("Requires interactive control. This page only watches."), "the control failed: the hand-over hover no longer says what it needs");
    assert!(!deploy.contains("does not need control.") && !deploy.contains("needs its interactive control"), "the hand-over hover names interactive control by two names");
    assert!(read("dashboard/src/components/ModelSelect.tsx").contains("which model the session serves now"), "the model picker says a session runs on a model where every other line says it serves one");
    assert!(read("dashboard/src/components/modelId.ts").contains("is not a model id: no leading slash"), "the id check says the refused id is itself a relative name");
    let canaries = read("crates/resolute/src/daemon/canaries.rs") + &read("crates/resolute/src/daemon/conn.rs");
    assert!(!canaries.contains(". Canaries lists the ones"), "a canary refusal names the Canaries view as if it were a command");
    assert!(!canaries.contains("cannot be shown to watch it"), "a canary refusal says the page cannot be shown to watch, not which session it must watch");
    let report = read("crates/resolute/src/tools/report.rs");
    assert!(!report.contains("could not examine {}: {why}\","), "a Report refusal says what failed and not what to do");
    assert!(!read("crates/resolute/src/context/fit.rs").contains("raise a window Resolute knows too small"), "the window refusal tells the operator to raise a window Resolute knows too small");
}

#[test]
fn websocket_repair_copy_preserves_authentication_and_redirect_statuses() {
    use std::io::{Read, Write};
    for status in [401, 302] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                head.push(byte[0]);
                assert!(head.len() < 8192);
            }
            stream.write_all(format!("HTTP/1.1 {status} Refused\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
        });
        let failed = resolute::security::outbound::a_websocket_that_stays_where_it_was_sent(format!("ws://{address}/")).unwrap_err();
        server.join().unwrap();
        match failed {
            tungstenite::Error::Http(response) => assert_eq!(response.status().as_u16(), status),
            other => panic!("status {status} lost the variant its MCP caller needs: {other}"),
        }
    }
}

#[test]
fn model_input_refusals_address_the_model_and_setup_refusals_address_the_session() {
    use resolute::security::injection::{BashRefusal, refusal, refusal_to_a_local_server};
    let messages = [
        resolute::security::secrets::MEMORY_WRITE_REJECTED.to_string(),
        refusal("credential"),
        refusal_to_a_local_server("credential", "server environment"),
        BashRefusal::Host("outside.example:443".into()).message(),
        BashRefusal::Unreadable.message(),
    ];
    for said in messages {
        let lower = said.to_ascii_lowercase();
        assert!(lower.contains("you must"), "the model must be told how to repair its own input: {said}");
        assert!(!lower.contains("operator must remove") && !lower.contains("operator must make the call") && !lower.contains("author must write the address"), "the model's input repair was handed to someone else: {said}");
    }
    let launch = source::strip_test_blocks(include_str!("../src/sandbox/run.rs"));
    assert!(launch.contains("The calling session must set the tool command's project working directory"));
    assert!(!launch.contains("package author must supply a project working directory"));
    let manifest = source::strip_test_blocks(include_str!("../src/sandbox/manifest.rs"));
    assert!(manifest.contains("You must use an allowed binary"));
    let reach = source::strip_test_blocks(include_str!("../src/sandbox/reach.rs"));
    assert!(reach.contains("You must use a client that honors"));
    assert!(reach.contains("You must write the full path inside the project"));
}

#[test]
fn updater_refusals_name_who_can_repair_them() {
    let root = repository_root();
    let mut files = Vec::new();
    rust_sources(&root.join("crates/resolute/src/update"), &root, &mut files);
    assert_eq!(files.len(), 7, "the updater refusal walk must cover every module");
    let literal = regex::Regex::new(r#"(?s)(?:(?:Ok\(\(\)\)|Err\([^)]*\))\s*=>\s*format!\s*\(\s*|Err\s*\(\s*(?:format!\s*\(\s*)?|(?:map_err|ok_or_else)\s*\(\s*\|[^|]*\|\s*(?:\{\s*)?(?:format!\s*\(\s*)?|ok_or\s*\(\s*)"((?:[^"\\]|\\[\s\S])*)""#).unwrap();
    let bare = regex::Regex::new(r"(?:map_err\([^\n;]*\.to_string\(\)\)|Err\(why\.to_string\(\)\))").unwrap();
    let mut found = Vec::new();
    let mut measured = 0;
    for (path, body) in files {
        let shipping = source::strip_test_blocks(&body);
        for said in literal.captures_iter(&shipping) {
            measured += 1;
            if !refusal_names_repair(&said[1]) { found.push(format!("{path}: {}", &said[1])); }
        }
        for text in bare.find_iter(&shipping) { found.push(format!("{path}: uncontextualized operating-system refusal {}", text.as_str())); }
    }
    assert!(measured >= 45, "only {measured} updater refusals were measured");
    assert!(found.is_empty(), "updater refusals without an actor and actionable repair:\n{}", found.join("\n"));
    for store in [resolute::update::compat::Store::SessionLog, resolute::update::compat::Store::PromptLibrary] {
        for why in [store.too_new_message(2, 1), store.unsupported_message(1, 2)] { assert!(refusal_names_repair(&why), "{why}"); }
    }
    let why = resolute::update::CheckResult::Unanswered { why: "fixture refusal".into() }.message();
    assert!(refusal_names_repair(&why), "{why}");
    eprintln!("measured {measured} updater refusal literals across all six modules");
}

#[test]
fn updater_repairs_are_specific_and_are_not_appended_twice() {
    let root = repository_root().join("crates/resolute/src/update");
    let apply = std::fs::read_to_string(root.join("apply.rs")).unwrap();
    let release = std::fs::read_to_string(root.join("release.rs")).unwrap();
    let service = std::fs::read_to_string(root.join("service.rs")).unwrap();
    for stale in ["Retry when it finishes; nothing was replaced. The operator", "named installation or signature path", "The previous binary was kept; repair the signature path and retry. The operator", "Move it aside and retry; nothing was replaced. The operator", "The operator must update this copy through its package manager or as"] {
        assert!(!apply.contains(stale), "duplicate or nonspecific repair: {stale}");
    }
    assert!(!release.contains("Install from source instead. The operator"));
    assert!(!release.contains("Install a signed release, which can update itself. The operator"));
    assert!(!service.contains("Retry after the sessions finish and their logs can be read. The operator"));
    assert!(!apply.contains("did not start: {why}. The Resolute maintainer must publish"));
}
