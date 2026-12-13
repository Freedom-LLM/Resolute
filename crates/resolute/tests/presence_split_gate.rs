use std::os::unix::fs::PermissionsExt;

use resolute::storage::presence::{Presence, at};

#[test]
fn one_split_answers_for_every_caller() {
    let root = resolute::storage::scratch::root()
        .join(format!("resolute-presence-gate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let outer = root.join("outer");
    std::fs::create_dir_all(outer.join("inner")).expect("the fixture is ours to make");
    std::fs::set_permissions(&outer, std::fs::Permissions::from_mode(0o000))
        .expect("the permissions are ours to set");

    let verdict = at(&outer.join("inner"));
    let _ = std::fs::set_permissions(&outer, std::fs::Permissions::from_mode(0o700));
    let _ = std::fs::remove_dir_all(&root);

    assert!(
        matches!(verdict, Presence::Unexaminable(_)),
        "the one place the split is made reported a permission failure as \
         something else, so every caller of it now says the wrong thing"
    );
}
