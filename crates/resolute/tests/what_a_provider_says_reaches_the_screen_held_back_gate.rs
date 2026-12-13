mod common;

use common::{FakeProvider, Fixture, Reply};

const A_KEY: &str = "tk-gate-providersays-0001";

#[test]
fn a_failure_from_the_provider_does_not_carry_the_key_to_the_screen() {
    let provider = FakeProvider::start(vec![Reply::failure(
        401,
        &format!(
            "{{\"error\":{{\"message\":\"the key {A_KEY} is not recognized\",\
             \"type\":\"invalid_request_error\"}}}}"
        ),
    )]);
    let fixture = Fixture::new("providersays");
    fixture.write_config(&format!(
        "model_max_retries = 0\n[model]\nbackend = \"custom\"\nid = \"probe/model\"\n\
         base_url = \"{}\"\napi_key = \"{A_KEY}\"\n",
        provider.base_url()
    ));

    let run = fixture.cli(&["run", "--no-setup", "--max-turns", "1", "go"]);
    let said = run.all();
    assert!(
        said.contains("The provider's own words were:"),
        "the screen never reached the gateway failure, so nothing the provider \
         said was rendered and this gate proves nothing:\n{said}"
    );
    assert!(
        said.contains("invalid_request_error") || said.contains("not recognized"),
        "the provider was quoted with none of what it said, so there is nothing \
         to hold back:\n{said}"
    );
    assert!(
        !said.contains(A_KEY),
        "what the provider said carried the operator's key to the screen:\n{said}"
    );
}
