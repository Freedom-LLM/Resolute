mod common;

use common::{FakeProvider, Fixture, Reply};

fn backend_row(said: &str) -> String {
    common::doctor_row(said, "Backend reachable")
}

fn pointed_at(fixture: &Fixture, base_url: &str) {
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"probe/model\"\n\
         base_url = \"{base_url}\"\napi_key = \"tk-gate-reach-0001\"\n"
    ));
}

#[test]
fn a_port_nothing_listens_on_is_reported_as_unreachable() {
    let fixture = Fixture::new("reachclosed");
    pointed_at(&fixture, "http://127.0.0.1:0/v1");

    let said = fixture.cli(&["doctor"]).all();
    let row = backend_row(&said);

    assert!(
        row.starts_with("RED"),
        "nothing accepts a connection at 127.0.0.1:0, and the row does not say so:\n{row}"
    );
    assert!(
        row.contains("nothing answers at 127.0.0.1:0"),
        "the row does not name the address it could not reach:\n{row}"
    );
    assert!(
        !row.contains("takes a connection"),
        "the row claims a connection that was never made:\n{row}"
    );
}

#[test]
fn a_port_something_listens_on_is_reported_as_reachable() {
    let provider = FakeProvider::start(vec![Reply::text("Ready.")]);
    let fixture = Fixture::new("reachopen");
    pointed_at(&fixture, &provider.base_url());

    let said = fixture.cli(&["doctor"]).all();
    let row = backend_row(&said);

    assert!(
        row.starts_with("GREEN"),
        "a listener is accepting connections and the row does not say so:\n{row}"
    );
    assert!(
        row.contains("takes a connection"),
        "the row does not say what was measured:\n{row}"
    );
}
