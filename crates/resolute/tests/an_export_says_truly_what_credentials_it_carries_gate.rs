mod common;

use common::Fixture;

fn exported(tag: &str, config: &str, extra: &[&str]) -> (String, String) {
    let fixture = Fixture::new(tag);
    fixture.write_config(config);
    let target = fixture.home().join("bundle.tar.gz");
    let mut args = vec!["export", target.to_str().expect("a target path")];
    args.extend_from_slice(extra);
    let said = fixture.cli(&args).all();
    let bytes = std::fs::read(&target).unwrap_or_else(|err| {
        panic!("the export wrote nothing to {}: {err}\n{said}", target.display())
    });
    (said, String::from_utf8_lossy(&decompress(&bytes)).to_string())
}

fn decompress(bytes: &[u8]) -> Vec<u8> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .read_to_end(&mut out)
        .expect("the archive is readable");
    out
}

const A_KEY: &str = "alpenglow-cistern-6614";
const A_SECRET: &str = "rookery-plainsong-2208";

fn a_config_with_credentials() -> String {
    format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\n\
         base_url = \"http://127.0.0.1:1\"\napi_key = \"{A_KEY}\"\n\n\
         [secrets]\nservice_token = \"{A_SECRET}\"\n"
    )
}

#[test]
fn a_credential_written_into_the_configuration_does_not_travel_in_the_archive() {
    let (said, carried) = exported("exportcreds", &a_config_with_credentials(), &[]);
    assert!(
        !carried.contains(A_KEY),
        "the archive an operator hands to somebody else carries the key written into \
         their configuration, in the clear:\n{said}"
    );
    assert!(
        !carried.contains(A_SECRET),
        "the archive carries a value the operator put under the secrets table, in \
         the clear:\n{said}"
    );
    assert!(
        carried.contains("test/model"),
        "the configuration was taken out of the archive altogether rather than \
         shipped without its credentials, so a restore loses every setting"
    );
}

#[test]
fn what_the_export_says_about_the_credentials_names_the_ones_it_took_out() {
    let (said, _) = exported("exportsays", &a_config_with_credentials(), &[]);
    assert!(
        said.contains("model.api_key") && said.contains("secrets.service_token"),
        "the export does not say which credentials it took out, so an operator \
         cannot tell what a restore will ask them for again:\n{said}"
    );
    assert!(
        !said.contains("your API keys are not in this file"),
        "the export says the keys are not in the file without having looked at the \
         configuration it just packed, which is the sentence an operator reads \
         before handing the archive on:\n{said}"
    );
}

#[test]
fn a_configuration_holding_no_credential_is_said_to_hold_none() {
    let (said, carried) = exported(
        "exportnocreds",
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n",
        &[],
    );
    assert!(
        said.contains("holds no credential of its own"),
        "an export of a configuration with nothing in it to take out does not say \
         so:\n{said}"
    );
    assert!(
        carried.contains("test/model"),
        "the configuration is not in the archive at all"
    );
}

#[test]
fn control_asking_for_the_credentials_still_gets_them() {
    let (said, carried) = exported(
        "exportwith",
        &a_config_with_credentials(),
        &["--with-secrets"],
    );
    assert!(
        carried.contains(A_KEY),
        "asking for an archive that carries the credentials produced one without \
         them, so the rule above refuses everything and proves nothing:\n{said}"
    );
    assert!(
        said.contains("Treat the archive as a credential"),
        "an archive that does carry the credentials does not say so:\n{said}"
    );
}

#[test]
fn taking_the_credentials_out_leaves_every_other_setting_where_it_was() {
    let (cleaned, lifted) = resolute::cli::backup_cmd::config_without_its_credentials(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\napi_key = \"held\"\n\n\
         [network]\negress_allowlist = [\"one.example.com\"]\n",
    );
    assert_eq!(lifted, vec!["model.api_key".to_string()]);
    assert!(cleaned.contains("egress_allowlist"), "{cleaned}");
    assert!(cleaned.contains("id = \"test/model\""), "{cleaned}");
    assert!(!cleaned.contains("held"), "{cleaned}");

    let (untouched, none) =
        resolute::cli::backup_cmd::config_without_its_credentials("[model]\nid = \"a/b\"\n");
    assert!(none.is_empty());
    assert_eq!(untouched, "[model]\nid = \"a/b\"\n");

    let (kept, empty) =
        resolute::cli::backup_cmd::config_without_its_credentials("not = toml = at all");
    assert!(empty.is_empty(), "a file nobody can parse was reported as cleaned");
    assert_eq!(
        kept, "not = toml = at all",
        "a file nobody can parse was rewritten anyway"
    );
}

const A_KEY_IN_A_LOG: &str = "api_key=driftwood-quarry-77140022";

#[test]
fn a_credential_outside_the_configuration_refuses_the_whole_default_export() {
    let fixture = Fixture::new("exportelsewhere");
    fixture.write_config(&a_config_with_credentials());
    let session = fixture.home().join("sessions").join("s_standin");
    std::fs::create_dir_all(&session).expect("a session directory");
    let original = format!("{{\"type\":\"user_msg\",\"payload\":{{\"content\":\"the key is {A_KEY_IN_A_LOG}\"}}}}\n");
    std::fs::write(session.join("events.jsonl"), &original).expect("a session log");
    let target = fixture.root.join("bundle.tar.gz");
    let output = fixture.cli(&["export", target.to_str().expect("a target path")]);
    let said = output.all();
    assert!(!output.ok, "a credential-bearing default export succeeded: {said}");
    assert!(!target.exists(), "a refused export left an artifact: {said}");
    assert!(said.contains("sessions/s_standin/events.jsonl"), "the refusal must identify the file the operator can fix: {said}");
    assert!(!said.contains(A_KEY_IN_A_LOG), "the refusal exposed the credential: {said}");
    assert_eq!(common::reads::must_read(&session.join("events.jsonl")), original, "refusing a backup must not rewrite the source record");
}

#[test]
fn control_an_archive_carrying_no_credential_anywhere_says_every_file_was_read() {
    let (said, _) = exported(
        "exportreadall",
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n",
        &[],
    );
    assert!(
        said.contains("none was found"),
        "an archive with nothing in it to find is not reported as read, so the \
         gate above would pass over an export that never looked:\n{said}"
    );
    assert!(
        !said.contains("still carry something"),
        "an archive with nothing in it is reported as carrying something:\n{said}"
    );
    let flat = said.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        !flat.contains("will ask for your keys") && flat.contains("`resolute setup model`"),
        "the export promises that a restore asks for the keys, and `import` asks for nothing; it names where they go back:\n{said}"
    );
}

const A_STORED_KEY: &str = "belltower-marigold-3097";

fn a_home_with_its_credentials_stored(tag: &str, declared: Option<&str>) -> (String, String) {
    let fixture = Fixture::new(tag);
    let named = declared.map(|named| format!("secrets_file = \"{named}\"\n")).unwrap_or_default();
    fixture.write_config(&format!(
        "{named}[model]\nbackend = \"custom\"\nid = \"test/model\"\n\
         base_url = \"http://127.0.0.1:1\"\napi_key = \"secrets:openrouter.api_key\"\n"
    ));
    let secrets = resolute::storage::Layout::at(fixture.home()).secrets();
    if let Some(parent) = secrets.parent() {
        std::fs::create_dir_all(parent).expect("a place for the credential file");
    }
    std::fs::write(&secrets, format!("[openrouter]\napi_key = \"{A_STORED_KEY}\"\n"))
        .expect("a stored credential");
    let target = fixture.home().join("bundle.tar.gz");
    let said = fixture.cli(&[
        "export",
        target.to_str().expect("a target path"),
        "--with-secrets",
    ])
    .all();
    let bytes = std::fs::read(&target)
        .unwrap_or_else(|err| panic!("the export wrote nothing: {err}\n{said}"));
    let _ = std::fs::remove_file(&secrets);
    (said, String::from_utf8_lossy(&decompress(&bytes)).to_string())
}

#[test]
fn an_export_does_not_promise_a_credential_file_it_could_not_reach() {
    let (said, carried) = a_home_with_its_credentials_stored("exportsecretshere", None);
    assert!(
        carried.contains(A_STORED_KEY),
        "the control did not carry the stored credential, so the refusals below \
         prove nothing:\n{said}"
    );
    assert!(
        said.contains("IS in this file"),
        "an archive that does carry the credential file does not say so:\n{said}"
    );

    let (said, carried) =
        a_home_with_its_credentials_stored("exportsecretsaway", Some("../outside-creds.toml"));
    assert!(
        !carried.contains(A_STORED_KEY),
        "a credential file outside the exported folder reached the archive anyway"
    );
    assert!(
        !said.contains("IS in this file"),
        "the export promises a credential file it never visited, so an operator \
         believes their keys are backed up when they are not:\n{said}"
    );
    assert!(
        said.contains("outside the folder this archive covers"),
        "the export does not say why the credential file is missing:\n{said}"
    );
    assert!(
        said.contains("outside-creds.toml"),
        "the export does not name where the credential file actually is:\n{said}"
    );
}

#[test]
fn an_export_with_no_credential_file_says_there_is_none_rather_than_promising_one() {
    let fixture = Fixture::new("exportsecretsnone");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"http://127.0.0.1:1\"\n",
    );
    let target = fixture.home().join("bundle.tar.gz");
    let said = fixture
        .cli(&["export", target.to_str().expect("a target path"), "--with-secrets"])
        .all();
    assert!(
        std::fs::metadata(&target).is_ok(),
        "the export wrote nothing:\n{said}"
    );
    assert!(
        !said.contains("IS in this file"),
        "the export promises a credential file that does not exist:\n{said}"
    );
    assert!(
        said.contains("there is no such file"),
        "the export does not say the credential file is simply absent:\n{said}"
    );
}
