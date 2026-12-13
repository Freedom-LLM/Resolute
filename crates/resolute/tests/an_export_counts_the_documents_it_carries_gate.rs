mod common;

use common::Fixture;

fn a_cabinet_holding(tag: &str, documents: usize) -> String {
    let fixture = Fixture::new(tag);
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    let general = fixture.home().join("cabinet/general");
    std::fs::create_dir_all(&general).expect("a cabinet");
    std::fs::create_dir_all(fixture.home().join("cabinet/projects/ledger"))
        .expect("a project cabinet");
    std::fs::write(fixture.home().join("cabinet/.notice"), b"seen\n").expect("a notice");
    std::fs::write(general.join(".tally"), b"1\n").expect("a tally");
    for nth in 0..documents {
        let body = format!("document {nth}");
        let filed = resolute::events::log::sha256_hex(body.as_bytes());
        std::fs::write(general.join(filed), body.as_bytes()).expect("a filed document");
    }
    let target = fixture.home().join("bundle.tar.gz");
    fixture
        .cli(&["export", target.to_str().expect("a target path")])
        .all()
}

#[test]
fn the_documents_counted_are_the_documents_and_not_the_folders_that_hold_them() {
    let said = a_cabinet_holding("cabinetone", 1);
    assert!(
        said.contains("is in it: 1 document that"),
        "a cabinet holding one document is not counted as one:\n{said}"
    );

    let said = a_cabinet_holding("cabinettwo", 2);
    assert!(
        said.contains("is in it: 2 documents that"),
        "a cabinet holding two documents is not counted as two:\n{said}"
    );
}

#[test]
fn a_cabinet_holding_nothing_is_not_said_to_hold_a_document() {
    let said = a_cabinet_holding("cabinetnone", 0);
    assert!(
        !said.contains("is in it:"),
        "an empty cabinet is reported as carrying documents:\n{said}"
    );
}
