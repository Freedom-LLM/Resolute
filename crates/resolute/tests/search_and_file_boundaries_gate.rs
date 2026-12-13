#[test]
fn default_query_destination_and_unconfirmed_price_are_disclosed() {
    let manual = include_str!("../docs/manual.md");
    assert!(manual.contains("Queries go to DuckDuckGo by default"));
    assert!(manual.contains("Price status: an estimate at the published rate, not confirmed by the provider."));
}

#[test]
fn password_reset_still_confirms_under_rebel() {
    use resolute::sandbox::{catastrophic, rebel::Rebel};
    let mut rebel = Rebel::new();
    rebel.activate("REBEL");
    for command in ["resolute setup credentials", "resolute --config alternate.toml setup credentials", "resolute setup --quiet credentials", "/usr/bin/resolute setup credentials", "env resolute setup credentials", "sh -c 'resolute setup credentials'"] {
        assert!(matches!(catastrophic::resolve_with(command, &rebel, |_| catastrophic::Posture::Allow), catastrophic::Outcome::PromptWithTypeBack { .. }), "{command} with allow override");
        assert!(matches!(catastrophic::resolve(command, &rebel), catastrophic::Outcome::PromptWithTypeBack { .. }), "{command}");
    }
    assert!(matches!(catastrophic::resolve("echo resolute setup credentials", &rebel), catastrophic::Outcome::NotCatastrophic));
    assert!(matches!(catastrophic::resolve("resolute setup", &rebel), catastrophic::Outcome::NotCatastrophic));
}
