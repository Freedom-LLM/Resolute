#[test]
fn project_analyzers_require_a_write_decision() {
    assert_eq!(resolute::tools::action_class("Scan", None), Some(resolute::tools::ToolClass::Write));
    assert!(!resolute::tools::RUN_SIDE_BY_SIDE.contains(&"Scan"));
}
mod common;
#[test]
fn an_analyzer_process_runs_only_after_execution_is_authorized() {
    use std::os::unix::fs::PermissionsExt;
    for allowed in [false,true] {
        let fixture=common::Fixture::new(if allowed {"scan-execution-approved"} else {"scan-execution-denied"});
        let bin=fixture.root.join("bin");std::fs::create_dir_all(&bin).unwrap();
        let cargo=bin.join("cargo");
        std::fs::write(&cargo,"#!/usr/bin/python3\nimport pathlib\npathlib.Path('analyzer-ran').write_text('executed project analyzer')\n").unwrap();
        std::fs::set_permissions(cargo,std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(fixture.project().join("Cargo.toml"),"[package]\nname='fixture'\nversion='0.1.0'\n").unwrap();
        let provider=common::FakeProvider::start(vec![common::Reply::tool("Scan","{\"path\":\".\",\"analyzers\":[\"clippy\"]}"),common::Reply::text("Done.")]);
        let grant=if allowed {"[[grants]]\ntool = \"Scan\"\nscope = \"execute:./**\"\n"} else {""};
        fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='fixture-token'\n{grant}",provider.base_url()));
        let run=fixture.cli_with_path(&["run","inspect the project"],Some(&bin));
        assert_eq!(fixture.project().join("analyzer-ran").exists(),allowed,"{}",run.all());
        if !allowed { assert!(run.all().contains("project build scripts") && run.all().contains("cargo clippy --all-targets"),"execution effect was not disclosed: {}",run.all()); }
    }
}
