mod common;
#[test]
fn model_data_preserves_json_bytes_and_exact_values() {
    let text = "{\"z\":184467440737095516171234,\"a\":[1,2],\"source\":\"let a = [1, 2]; a && b\"}\n";
    assert_eq!(resolute::security::injection::model_result_data(text), text);
}
#[test]
fn reserved_openers_are_escaped_without_changing_decoded_source() {
    for opener in ["[seq 1", "[compacted from seqs", "[resolute:", "[Resolute mode nudge", "[The block above is", "[queued retrieval of seq", "[STALE:", "[REDACTED:"] {
        let raw = format!("{{\"z\":184467440737095516171234,\"text\":\"{opener}\"}}");
        let marked = resolute::security::injection::model_result_data(&raw);
        assert_eq!(marked, raw.replacen('[', "\\u005b", 1));
    }
}
#[test]
fn a_group_requires_a_listed_person_before_it_can_drive_work() {
    let chats = vec!["group".to_string()];
    assert!(!resolute::agents::connector::platform_sender_permitted(resolute::agents::connector::Platform::Telegram, &chats, &[], "group", Some("person")));
    assert!(!resolute::agents::connector::platform_sender_permitted(resolute::agents::connector::Platform::Telegram, &chats, &["other".into()], "group", Some("person")));
    assert!(resolute::agents::connector::platform_sender_permitted(resolute::agents::connector::Platform::Telegram, &chats, &["person".into()], "group", Some("person")));
}
#[test]
fn platform_words_are_plain_text_with_separate_sender_data() {
    let words = "say \"hello\"\nnext line";
    let delivered = resolute::agents::connector::platform_message_data(resolute::agents::connector::Platform::Telegram, Some("42"), words);
    assert!(delivered.starts_with(words));
    assert!(delivered.contains("sender DATA") && delivered.contains("42"));
}
#[test]
fn a_relay_source_token_cannot_bind_an_unknown_server() {
    let fixture = common::Fixture::new("relay-source-unknown");
    fixture.write_config("");
    let run = fixture.cli_at_terminal(&["mcp", "server", "token", "generate", "--relay-source", "missing-server"]);
    assert!(!run.ok && run.all().contains("configured"), "{}", run.all());
}

#[test]
fn a_rejected_sender_names_the_actual_tightening_list() {
    let chats = vec!["allowed".into()];
    assert_eq!(resolute::agents::connector::platform_denial_list(&chats, "allowed"), "platforms.allowed_user_ids");
    assert_eq!(resolute::agents::connector::platform_denial_list(&chats, "other"), "platforms.allowed_chat_ids");
}

#[test]
fn the_host_runtime_check_is_not_counted_as_a_container_check() {
    let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let text=include_str!("../README.md");
    assert!(text.contains("eight container checks") && text.contains("policy check on the host"));
    assert!(root.join("ops/verify-orchestrate-policy-on-host.sh").is_file());
    let container_checks = common::reads::absent_or_list(&root.join("ops")).into_iter()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("verify-") && name.ends_with("-in-container.sh") && name != "verify-escape-ledger-in-containers.sh")
        .count();
    assert_eq!(container_checks, 8, "the README counts eight container checks and ops/ holds {container_checks}");
}

#[test]
fn malformed_unicode_escape_text_is_preserved_without_a_panic() {
    let text = "\"\\uété\"";
    assert_eq!(resolute::security::injection::model_result_data(text), text);
}
