mod common;
use resolute::session::turn::Grants;
use resolute::sandbox::grants::{Decision, Grant, Scope};

fn grant(tool: &str, seq: u64) -> Grant {
    Grant::session(tool, Scope::new("neutral", "**"), seq, "operator")
}

fn child(parent: &Grants) -> Grants {
    Grants { session: parent.child_session_rights(), ..Grants::default() }
}

fn covered(grants: &Grants, tool: &str) -> bool {
    matches!(resolute::sandbox::grants::check(tool, "neutral", "", &grants.standing, &grants.session_rights_for_call(), &[]), Decision::AllowedBySession { .. })
}

#[test]
fn a_child_consults_the_parent_again_after_revocation() {
    let mut parent = Grants::default();parent.session.add_session_right(grant("Spawn", 1));
    let child = child(&parent);
    assert!(covered(&child, "Spawn"), "the live parent grant did not cover the first child call");
    parent.session.revoke_session_right_at(0);
    let later = covered(&child, "Spawn");
    eprintln!("revocation: first_covered=true next_covered={later}");
    assert!(!later, "a revoked parent grant still covers the child's next call");
}

#[test]
fn a_child_sees_a_grant_the_parent_adds_after_spawn() {
    let mut parent = Grants::default();let child = child(&parent);
    assert!(!covered(&child, "Spawn"));parent.session.add_session_right(grant("Spawn", 1));
    let later=covered(&child, "Spawn");eprintln!("new_parent_grant: next_covered={later}");assert!(later);
}

#[test]
fn a_nested_child_cannot_keep_a_revoked_ancestor_grant() {
    let mut parent=Grants::default();parent.session.add_session_right(grant("Spawn", 1));
    let direct=child(&parent);let nested=child(&direct);
    assert!(covered(&nested,"Spawn"));parent.session.revoke_session_right_at(0);
    let later=covered(&nested,"Spawn");eprintln!("nested_revocation: next_covered={later}");assert!(!later);
}

#[test]
fn a_child_keeps_only_its_own_grant_after_the_parent_ends() {
    let mut parent=Grants::default();parent.session.add_session_right(grant("Spawn",1));
    let mut child=child(&parent);child.session.add_session_right(grant("Message",2));
    assert!(covered(&child,"Spawn"));drop(parent);
    let inherited=covered(&child,"Spawn");let own=covered(&child,"Message");
    eprintln!("parent_end: inherited_covered={inherited} own_covered={own}");assert!(!inherited);assert!(own);
}

#[test]
fn a_background_child_asks_again_after_a_recorded_parent_revocation() {
    let child=std::process::Command::new("python3")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/child_grant_fixture.py"))
        .arg(env!("CARGO_BIN_EXE_resolute"))
        .env("RESOLUTE_GATE_SCRATCH", resolute::storage::scratch::root())
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped())
        .spawn().unwrap();
    let output=common::processes::Owned::adopt(child).output().unwrap();
    let said=format!("{}{}",String::from_utf8_lossy(&output.stdout),String::from_utf8_lossy(&output.stderr));
    println!("{said}");assert!(output.status.success(),"{said}");
}
