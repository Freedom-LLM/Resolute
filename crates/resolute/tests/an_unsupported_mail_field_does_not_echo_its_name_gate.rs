mod common;

use common::Fixture;

#[test]
fn an_unsupported_mail_field_does_not_echo_a_credential_shaped_name() {
    let fixture = Fixture::new("unsupported-mail-field-name");
    let credential = "api-key-private-value-7491";
    let mail = serde_json::json!({credential: "ordinary-value"});
    std::fs::write(
        fixture.home().join("mail.json"),
        serde_json::to_vec(&mail).expect("serialize mail fixture"),
    )
    .expect("write mail fixture");

    let checked = fixture.cli(&["config", "check"]);
    let diagnostic = checked.all();
    assert!(
        diagnostic.contains("unsupported field") && diagnostic.contains("mail.json"),
        "the malformed mail file was not diagnosed with a place to fix: {diagnostic}"
    );
    assert!(
        !diagnostic.contains(credential),
        "an arbitrary mail key reached the operator diagnostic: {diagnostic}"
    );
}
