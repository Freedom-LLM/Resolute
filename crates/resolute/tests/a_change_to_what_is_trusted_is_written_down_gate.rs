#[path = "common/reads.rs"]
mod reads;

mod common;

use common::Fixture;

fn daemon_log(fixture: &Fixture) -> String {
    reads::absent_or_read(&fixture.home().join("daemon.log"))
}

fn a_public_key(fixture: &Fixture) -> String {
    let path = fixture.project().join("publisher.pub");
    std::fs::write(
        &path,
        "untrusted comment: a stand-in\n\
         RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3\n",
    )
    .expect("a public key");
    path.display().to_string()
}

#[test]
fn a_setting_that_decides_a_control_is_written_to_the_record() {
    let fixture = Fixture::new("trustsetting");
    fixture.write_config("");
    let run = fixture.cli(&["config", "set", "sandbox", "false"]);
    assert!(run.all().contains("sandbox = false"), "{}", run.all());

    let log = daemon_log(&fixture);
    assert!(
        log.contains("`sandbox` was set to `false`"),
        "the setting that decides whether a tool runs confined was changed and \
         the only trace is the file it was written to:\n{log}"
    );
    assert!(
        log.contains("decides whether a tool runs confined"),
        "the record names the key and not what turning it changes:\n{log}"
    );
}

#[test]
fn control_a_setting_that_decides_no_control_is_not_written_up() {
    let fixture = Fixture::new("trustcosmetic");
    fixture.write_config("");
    let set = fixture.cli(&["config", "set", "display.code_theme", "base16-ocean.dark"]);
    assert_eq!(set.code, Some(0), "the ordinary setting was never set: {}", set.stderr);
    assert!(
        reads::must_read(&fixture.home().join("config.toml")).contains("base16-ocean.dark"),
        "the ordinary setting did not reach the configuration, so its absence from the \
         record below proves nothing"
    );

    let log = daemon_log(&fixture);
    assert!(
        !log.contains("display.code_theme"),
        "an ordinary setting is written up as a change to what the machine \
         trusts, so the gate above would fire for any setting at all:\n{log}"
    );
}

#[test]
fn a_signing_key_added_or_removed_is_written_to_the_record() {
    let fixture = Fixture::new("trustkey");
    fixture.write_config("");
    let key = a_public_key(&fixture);

    let added = fixture.cli(&["keys", "add", "stand-in", &key]);
    assert!(
        added.all().contains("Added publisher key"),
        "the key was not added, so nothing below is about adding one:\n{}",
        added.all()
    );
    let log = daemon_log(&fixture);
    assert!(
        log.contains("publisher key `stand-in` was added"),
        "a standing decision about what this machine trusts left no record but \
         the file itself:\n{log}"
    );
    assert!(
        log.contains("installs without the question"),
        "the record names the key and not what trusting it changes:\n{log}"
    );

    fixture.cli(&["keys", "remove", "stand-in"]);
    let log = daemon_log(&fixture);
    assert!(
        log.contains("publisher key `stand-in` was removed"),
        "a key stopped being trusted and nothing says so:\n{log}"
    );
}

#[test]
fn what_the_key_list_says_about_an_unsigned_package_is_what_install_does() {
    let fixture = Fixture::new("trustcopy");
    fixture.write_config("");
    let said = fixture.cli(&["keys"]).all();

    assert!(
        said.contains("No publisher signing keys are known"),
        "the fixture has keys already, so the copy below is not the empty \
         one:\n{said}"
    );
    assert!(
        said.contains("and so is a package that carries no signature at all"),
        "the copy puts a package with no signature somewhere other than where \
         install puts it, which is `unverified` alongside a package signed by a \
         key this machine does not hold:\n{said}"
    );
    assert!(
        said.contains("--allow-unverified"),
        "the copy does not say what an unsigned package actually needs:\n{said}"
    );
}
