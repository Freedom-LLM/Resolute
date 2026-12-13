use serde_json::json;
#[test]
fn conversation_membership_does_not_authorize_every_person() {
    use resolute::agents::connector::platform_sender_permitted;
    let chats=vec!["conversation".to_string()];
    let users=vec!["42".to_string()];
    assert!(!platform_sender_permitted(resolute::agents::connector::Platform::Telegram, &chats,&users,"conversation",Some("43")));
    assert!(!platform_sender_permitted(resolute::agents::connector::Platform::Telegram, &chats,&users,"conversation",None));
    assert!(!platform_sender_permitted(resolute::agents::connector::Platform::Telegram, &chats,&[],"conversation",Some("42")));
    assert!(platform_sender_permitted(resolute::agents::connector::Platform::Telegram, &chats,&users,"conversation",Some("42")));
    assert!(!platform_sender_permitted(resolute::agents::connector::Platform::Telegram, &chats,&users,"other",Some("42")));
}
#[test]
fn platform_sender_identity_is_the_stable_id_and_forwarding_is_disclosed() {
    let updates=resolute::agents::telegram::updates_from(&json!({"ok":true,"result":[{"update_id":1,"message":{"chat":{"id":-10},"from":{"id":42,"username":"display"},"text":"forwarded text","forward_origin":{"type":"user","sender_user":{"id":43}}}}]})).unwrap();
    assert_eq!(updates[0].from.as_deref(),Some("42"));
    assert!(updates[0].text.starts_with("forwarded text"));
    assert!(updates[0].text.contains("forwarded"));
    assert!(updates[0].text.contains("43"));
    let message=resolute::agents::discord::message_from(&json!({"id":"1","channel_id":"2","author":{"id":"42","username":"display"},"content":"text"})).unwrap();
    assert_eq!(message.from.as_deref(),Some("42"));
    let press=resolute::agents::slack::press_from(&json!({"type":"block_actions","channel":{"id":"D555"},"user":{"id":"U42","username":"display"},"actions":[{"value":"question:approve"}]})).unwrap();
    assert_eq!(press.from.as_deref(),Some("U42"));
}
#[test]
fn an_authorized_group_member_cannot_approve_a_call_or_a_session_grant() {
    use resolute::{agents::connector::Platform,daemon::{log::DaemonLog,platform_asks::settle_a_press}};
    let root=resolute::storage::scratch::root().join(format!("group-approval-{}",std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let log=DaemonLog::open(&root.join("daemon.log"),false).unwrap();
    for (platform,conversation) in [(Platform::Telegram,"-10"),(Platform::Discord,"guild:channel"),(Platform::Slack,"team:C555")] {
        for choice in ["approve","session"] {
            let said=settle_a_press(platform,conversation,&[conversation.into()],&["42".into()],&format!("question:{choice}"),"42",&log,&resolute::storage::scratch::root().join("no-device-book-here"));
            assert!(said.contains("disabled") && said.contains("operator") && said.contains("dashboard"),"{said}");
        }
    }
    drop(log);std::fs::remove_dir_all(root).unwrap();
}
