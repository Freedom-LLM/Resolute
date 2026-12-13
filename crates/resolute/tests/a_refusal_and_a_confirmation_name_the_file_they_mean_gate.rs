mod common;

#[path = "common/source.rs"]
mod source;

use common::Fixture;

fn a_home_with_mail(fixture: &Fixture, document: &str) {
    fixture.write_config("[model]\nid = \"test/model\"\n");
    std::fs::write(fixture.home().join("mail.json"), document).expect("a mail document");
}

#[test]
fn every_mail_refusal_names_the_file_the_loader_read() {
    let broken = [
        ("{not json at all", "a document that is not JSON"),
        (r#"{"unknown.field":"x"}"#, "a field the loader does not take"),
        (r#"{"operator.email":5}"#, "a field holding something other than text"),
        (
            r#"{"agent_email.app_password":"in-the-clear"}"#,
            "a credential written in the clear",
        ),
    ];
    for (document, what) in broken {
        let fixture = Fixture::new("mail-refusal-names-it");
        a_home_with_mail(&fixture, document);
        let said = fixture.cli(&["config", "check"]).all();
        let at = fixture.home().join("mail.json");

        assert!(
            said.contains("Mail configuration") || said.contains("Mail credential"),
            "{what}: the loader said nothing about the mail layer:\n{said}"
        );
        assert!(
            said.contains(&at.display().to_string()),
            "{what}: the refusal names the file without saying where it is. An \
             operator has never opened this file and cannot find it from its name \
             alone.\nExpected the path {}\n{said}",
            at.display()
        );
        assert!(
            said.contains(
                fixture
                    .home()
                    .to_str()
                    .expect("the fixture home is a readable path")
            ),
            "{what}: the refusal carries only the file name and not the directory \
             it is in:\n{said}"
        );
    }
}

#[test]
fn control_a_mail_layer_the_loader_accepts_is_not_refused() {
    let fixture = Fixture::new("mail-refusal-control");
    a_home_with_mail(&fixture, r#"{"operator.email":"someone@example.test"}"#);
    let run = fixture.cli(&["config", "check"]);
    assert!(
        run.ok,
        "a mail layer the loader accepts was refused, so the refusals beside this \
         say nothing about being broken:\n{}",
        run.all()
    );
}

#[test]
fn a_confirmation_names_the_file_the_writer_chose_and_that_file_holds_it() {
    let fixture = Fixture::new("confirmation-names-it");
    fixture.write_config("[model]\nid = \"test/model\"\n");

    let set = fixture
        .cli(&["config", "set", "operator.email", "someone@example.test"])
        .all();
    let mail = fixture.home().join("mail.json");
    assert!(
        set.contains(&mail.display().to_string()),
        "the confirmation does not name the file the writer wrote:\n{set}"
    );
    assert!(
        common::reads::absent_or_read(&mail).contains("someone@example.test"),
        "the confirmation named a file that does not hold what was written"
    );

    let unset = fixture
        .cli(&["config", "unset", "operator.email"])
        .all();
    assert!(
        unset.contains(&mail.display().to_string()),
        "the unset confirmation does not name the file the writer emptied. A \
         destination rebuilt by the caller agrees with the writer today and has \
         nothing holding it there tomorrow:\n{unset}"
    );
    assert!(
        !common::reads::absent_or_read(&mail).contains("someone@example.test"),
        "the unset confirmation named a file it did not empty"
    );
}

#[test]
fn control_an_ordinary_key_is_confirmed_against_the_configuration_file() {
    let fixture = Fixture::new("confirmation-ordinary");
    fixture.write_config("[model]\nid = \"test/model\"\n");
    let config = fixture.home().join("config.toml");

    for args in [
        vec!["config", "set", "display.chat_font", "Georgia"],
        vec!["config", "unset", "display.chat_font"],
    ] {
        let said = fixture.cli(&args).all();
        assert!(
            said.contains(&config.display().to_string()),
            "{args:?} was not confirmed against the configuration file, so the mail \
             assertions beside this prove nothing about routing:\n{said}"
        );
        assert!(
            !said.contains("mail.json"),
            "an ordinary key was confirmed against the mail document:\n{said}"
        );
    }
}

#[test]
fn an_export_that_carries_credentials_says_what_it_carries() {
    let fixture = Fixture::new("export-accounts-for-itself");
    fixture.write_config("[model]\nid = \"test/model\"\n");
    std::fs::write(
        resolute::storage::Layout::at(fixture.home()).secrets(),
        "[openrouter]\napi_key = \"sk-or-v1-carried-in-the-clear-4417\"\n",
    )
    .expect("a secrets file");
    let archive = fixture.root.join("full.tar");

    let run = fixture.cli(&[
        "export",
        archive.to_str().expect("a path"),
        "--with-secrets",
    ]);
    assert!(run.ok, "the export was refused:\n{}", run.all());
    let said = run.all();

    assert!(
        said.contains("still carry something that reads as a credential"),
        "an export that ships credentials in the clear did not account for what it \
         carries. The mode that actually ships them is the one that must say so:\n{said}"
    );
    assert!(
        said.contains("secrets.toml"),
        "the accounting did not name the file carrying the credential:\n{said}"
    );
    assert!(
        !said.contains("sk-or-v1-carried-in-the-clear-4417"),
        "the accounting printed the credential itself:\n{said}"
    );
}

#[test]
fn control_an_export_carrying_nothing_says_that_instead() {
    let fixture = Fixture::new("export-carries-nothing");
    fixture.write_config("[model]\nid = \"test/model\"\n");
    let archive = fixture.root.join("plain.tar");

    let run = fixture.cli(&["export", archive.to_str().expect("a path")]);
    assert!(run.ok, "the export was refused:\n{}", run.all());
    let said = run.all();
    assert!(
        said.contains("none was found to hold a credential"),
        "an archive holding no credential did not say so, so the accounting in the \
         test beside this cannot be read as a measurement:\n{said}"
    );
    assert!(
        !said.contains("still carry something that reads as a credential"),
        "an archive holding no credential was reported as carrying one:\n{said}"
    );
}

const ASKS_THE_WRITER: &[&str] = &["cli/config_cmd.rs", "daemon/settings.rs"];
const REBUILDS_IT: &str = "mail.json";

fn product_source(rel: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join(rel);
    source::strip_test_blocks(&common::reads::must_read(&path))
}

#[test]
fn nobody_between_the_operator_and_the_writer_rebuilds_the_destination() {
    for rel in ASKS_THE_WRITER {
        let text = product_source(rel);
        assert!(
            text.len() > 500,
            "{rel} read as {} bytes, so finding nothing in it proves nothing",
            text.len()
        );
        assert!(
            text.contains("write_where_it_belongs"),
            "{rel} no longer routes a setting through the writer at all, so this \
             gate is watching the wrong file"
        );
        assert!(
            !text.contains(REBUILDS_IT),
            "{rel} names `{REBUILDS_IT}` itself. The destination is then decided in \
             two places and only one of them is the writer: they agree today, and \
             the next change to the routing has two sites to keep in step with \
             nothing holding them together. Take the path the writer returns."
        );
    }
}

#[test]
fn control_the_walk_can_see_a_destination_rebuilt_in_front_of_it() {
    let planted = "fn confirm() { let path = target.root().join(\"mail.json\"); }";
    assert!(
        planted.contains(REBUILDS_IT),
        "the walk cannot see a rebuilt destination even when one is put in front of \
         it, so its silence over the real files says nothing"
    );
    assert!(
        source::strip_test_blocks(planted).contains(REBUILDS_IT),
        "stripping test blocks removes what the walk is looking for"
    );
}
