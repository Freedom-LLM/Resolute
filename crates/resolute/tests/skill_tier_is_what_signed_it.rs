use resolute::skills::Trust;

fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = resolute::storage::scratch::root()
        .join(format!("resolute-tier-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_skill(root: &std::path::Path, name: &str) {
    let dir = root.join("skills").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(resolute::contribution::FILE),
        format!(
            "[skill]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"a skill the operator \
             wrote themselves\"\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("instructions.md"), "Do the thing.\n").unwrap();
}

#[test]
fn no_tier_claims_a_signature_that_nobody_made() {
    let home = scratch("home");
    let layout = resolute::storage::Layout::at(&home);
    let mine = "a-skill-i-wrote";
    write_skill(layout.root(), mine);

    let trust_of = resolute::skills::install::trust_resolver(&layout, None);

    let built_in = resolute::skills::builtin::BUILTINS
        .first()
        .expect("the binary ships at least one skill")
        .name;
    assert_eq!(
        trust_of(built_in),
        Trust::BuiltIn,
        "a skill compiled into the binary reports the wrong tier"
    );

    let mine_tier = trust_of(mine);
    assert_eq!(
        mine_tier,
        Trust::Local,
        "an unsigned package the operator wrote reports the wrong tier"
    );
    for (name, tier) in [(mine, mine_tier), (built_in, trust_of(built_in))] {
        assert!(
            !matches!(tier, Trust::CoreVerified | Trust::Community),
            "`{name}` is reported as {}, which says a publishing key verified a package \
             nobody signed",
            tier.as_str()
        );
    }

    let unresolvable = trust_of("no-such-skill-anywhere");
    assert_eq!(
        unresolvable,
        Trust::Unverified,
        "a name the resolver cannot place resolves to something that auto-loads"
    );
    assert!(
        !unresolvable.may_auto_load(),
        "a name the resolver cannot place arms its own file triggers"
    );

    let _ = std::fs::remove_dir_all(&home);
}

const PACKAGED: &str = r#"
[contribution]
type = "skill"
name = "ledger"
version = "1.0.0"
summary = "Keeps a ledger."
license = "AGPL-3.0-only"
requires = ">=0.1"

[skill]
name = "NAME"
version = "1.0.0"
summary = "Keeps a ledger."
when_to_use = "When there is a ledger to keep."
license = "AGPL-3.0-only"
"#;

#[test]
fn a_package_installing_under_one_name_and_declaring_another_is_refused() {
    let refusal = resolute::skills::install::validate(
        resolute::contribution::Kind::Skill,
        "ledger",
        &PACKAGED.replace("NAME", "something-else"),
    )
    .expect_err(
        "a package found under one name and loaded under another installs, and the tier \
         resolver cannot then place it",
    );
    assert!(refusal.contains("ledger"), "{refusal}");
    assert!(refusal.contains("something-else"), "{refusal}");
    assert!(refusal.contains("Nothing installed"), "{refusal}");

    assert_eq!(
        resolute::skills::install::validate(
            resolute::contribution::Kind::Skill,
            "ledger",
            &PACKAGED.replace("NAME", "ledger"),
        ),
        Ok(()),
        "a package whose two names agree is refused"
    );
}
