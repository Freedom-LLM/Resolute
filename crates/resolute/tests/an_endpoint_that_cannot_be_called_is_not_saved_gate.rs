mod common;

#[path = "common/reads.rs"]
mod reads;

use common::Fixture;
use resolute::cli::providers::an_endpoint_this_build_can_call as callable;

#[test]
fn an_address_this_build_cannot_call_is_refused_by_name() {
    for given in [
        "not a valid url ][",
        "example.com/v1",
        "ftp://example.com/v1",
        "http://",
        "https:// example.com",
        "http://example.com:notaport/v1",
        "",
        "   ",
    ] {
        assert!(
            callable(given).is_err(),
            "`{given}` is accepted as an endpoint this build can call, so it is written \
             to the operator's configuration and every turn after that fails"
        );
    }
}

#[test]
fn control_every_address_the_build_ships_is_one_it_says_it_can_call() {
    for known in resolute::cli::providers::PROVIDERS {
        if known.base_url.is_empty() {
            continue;
        }
        assert_eq!(
            callable(known.base_url),
            Ok(()),
            "the build ships `{}` as `{}`'s endpoint and then refuses it",
            known.base_url,
            known.key
        );
    }
}

#[test]
fn control_ordinary_addresses_are_accepted() {
    for given in [
        "http://127.0.0.1:11434/v1",
        "https://example.com/v1",
        "https://example.com",
        "http://localhost:8080/some/path",
        "https://example.com:443/v1",
    ] {
        assert_eq!(
            callable(given),
            Ok(()),
            "`{given}` is refused, so an operator cannot name a host this build can \
             plainly reach"
        );
    }
}

#[test]
fn a_saved_endpoint_that_cannot_be_called_leaves_the_configuration_alone() {
    let fixture = Fixture::new("endpoint-refused");
    fixture.write_config(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\n\
         base_url = \"http://127.0.0.1:9101/v1\"\napi_key = \"test-key-that-is-long\"\n",
    );
    let before = reads_the_config(&fixture);
    let said = resolute::daemon::models::keep_the_choice(
        &resolute::storage::Layout::at(fixture.home()),
        None,
        "openrouter",
        "not a valid url ][",
        "",
    );
    assert!(
        said.is_err(),
        "an endpoint this build cannot call was saved: {said:?}"
    );
    assert_eq!(
        reads_the_config(&fixture),
        before,
        "the operator's configuration was changed by a save that was refused"
    );
}

fn reads_the_config(fixture: &Fixture) -> String {
    reads::must_read(&fixture.home().join("config.toml"))
}
