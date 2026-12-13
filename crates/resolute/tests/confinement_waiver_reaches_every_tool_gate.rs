mod common;
use common::{FakeProvider,Fixture,Reply,events_of};

fn analyzer_answered(tag:&str,body:&str,input:&str)->Vec<serde_json::Value>{
    let fixture=Fixture::new(tag);
    std::fs::write(fixture.project().join("thing.py"),"x=1\n").unwrap();
    let dir=fixture.project().join("fakebin");std::fs::create_dir_all(&dir).unwrap();
    let path=dir.join("ruff");std::fs::write(&path,body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o755)).unwrap();
    let provider=FakeProvider::start(vec![Reply::tool("Scan",&serde_json::json!({"path":".","analyzers":["ruff"]}).to_string()),Reply::text("Done.")]);
    fixture.write_config(&format!("[[grants]]\ntool=\"Scan\"\nscope=\"execute:./**\"\n[model]\nbackend=\"custom\"\nid=\"test/model\"\nbase_url=\"{}\"\napi_key=\"local-scan-fixture-key\"\n",provider.base_url()));
    let run=fixture.cli_stdin_with_path(&["run","--no-setup","scan the project"],input,&dir);
    assert!(run.ok,"{}",run.all());
    let events=fixture.events();
    if input.is_empty() { assert!(!events_of(&events,"perm_grant").iter().any(|e|e["payload"]["decision"]=="granted_session"),"Scan granted itself a waiver: {events:?}"); }
    assert_eq!(events_of(&events,"tool_result").len(),1,"an analyzer was automatically retried");events
}

fn analyzer(tag:&str,body:&str)->Vec<serde_json::Value>{analyzer_answered(tag,body,"")}

#[test]
fn a_self_signaling_analyzer_cannot_grant_itself_a_filter_waiver(){
    analyzer("scan-signal","#!/bin/sh\nkill -SYS $$\n");
}

#[test]
fn a_clean_analyzer_still_completes(){
    let events=analyzer("scan-clean","#!/bin/sh\nexec python3 -c \"print('[]')\"\n");
    assert!(events_of(&events,"tool_result").iter().any(|e|e["payload"]["result"]["summary"]["ran"].as_array().is_some_and(|ran|ran.iter().any(|name|name=="ruff"))),"clean analyzer did not run: {events:?}");
}

#[test]
fn a_blocked_analyzer_is_not_retried_without_its_filter(){
    analyzer("scan-blocked","#!/bin/sh\nexec python3 -c \"import ctypes; ctypes.CDLL(None).unshare(0x00020000); print('[]')\"\n");
}

#[test]
fn an_operator_can_waive_scan_without_confirming_the_signal_cause(){
    let events=analyzer_answered("operator-scan-waiver","#!/bin/sh\nexec python3 -c \"import ctypes; ctypes.CDLL(None).unshare(0x00020000); print('[]')\"\n","Scan\n");
    assert!(events_of(&events,"perm_grant").iter().any(|event|event["payload"]["decision"]=="granted_session"));
    assert!(events_of(&events,"tool_result").iter().any(|event|event["payload"]["result"]["summary"]["ran"].as_array().is_some_and(|ran|ran.iter().any(|name|name=="ruff"))),"{events:?}");
}
