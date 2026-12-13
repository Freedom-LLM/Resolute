use resolute::tools;
use serde_json::json;

#[test]
fn offers_regular_files_and_refuses_other_sources() {
    let dir = resolute::storage::scratch::root().join(format!("file-offer-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("picture.PNG"), b"picture").unwrap();
    assert!(ordinary_call::run("Read", &json!({"path":"picture.PNG"}), &dir).success);
    let offered = ordinary_call::run("Offer", &json!({"path":"picture.PNG","caption":"Look"}), &dir);
    assert!(offered.success, "{:?}", offered.error);
    assert_eq!(tools::lookup("Offer").unwrap().declared, tools::Declared::Fixed(tools::ToolClass::Neutral));
    let event = offered.events.iter().find(|(kind, _)| kind == "file_offer").unwrap();
    assert_eq!(event.1["media_type"], "image/png");
    assert_eq!(event.1["bytes"], 7);
    assert_eq!(event.1["caption"], "Look");
    assert!(!ordinary_call::run("Offer", &json!({"path":"."}), &dir).success);
    assert!(!ordinary_call::run("Offer", &json!({"path":"missing"}), &dir).success);
    std::os::unix::fs::symlink("picture.PNG", dir.join("link")).unwrap();
    assert!(!ordinary_call::run("Offer", &json!({"path":"link"}), &dir).success);
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(dir.join("unreadable"), b"private").unwrap();
    std::fs::set_permissions(dir.join("unreadable"), std::fs::Permissions::from_mode(0o000)).unwrap();
    assert!(!ordinary_call::run("Offer", &json!({"path":"unreadable"}), &dir).success);
    std::fs::remove_dir_all(dir).unwrap();
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;
