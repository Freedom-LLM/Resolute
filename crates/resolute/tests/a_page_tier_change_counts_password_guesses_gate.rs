mod common;

use common::Fixture;
use resolute::daemon::protocol::{ClientMessage, ServerMessage};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::time::Duration;

fn post(address: &str, route: &str, token: &str, request: Value) -> (String, Value) {
    let body = request.to_string();
    let mut wire = std::net::TcpStream::connect(address).unwrap();
    wire.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(wire, "POST {route} HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nX-Resolute-Token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut answer = String::new();
    wire.read_to_string(&mut answer).unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    (head.lines().next().unwrap().into(), serde_json::from_str(body).unwrap())
}

#[test]
fn retired_tier_routes_refuse_without_reading_a_password_or_mutating_the_record() {
    let fixture = Fixture::new("tier-page-password");
    fixture.write_config("[daemon]\nshutdown_grace_secs = 1\n");
    let home = fixture.home();
    resolute::daemon::credentials::set_the_password(&home, "correct horse battery").unwrap();
    let _daemon = fixture.start_daemon();
    let client = resolute::cli::client::Client::connect(&home.join("resolute.sock")).unwrap();
    let dashboard = client.request(&ClientMessage::Dashboard, |frame| match frame {
        ServerMessage::Reply { data } => Some(Ok(data.clone())),
        _ => None,
    }).unwrap();
    let (url, launch) = dashboard["url"].as_str().unwrap().split_once("#t=").unwrap();
    let address = url.strip_prefix("http://").unwrap().trim_end_matches('/');
    let (status, hello) = post(address, "/api/hello", "", json!({"launch":launch}));
    assert!(status.contains("200"), "{status}: {hello}");
    let token = hello["token"].as_str().unwrap();
    assert!(post(address, "/api/devices", token, json!({"action":"unlock", "password":"correct horse battery"})).0.contains("200"));
    let before = std::fs::read(home.join("admin_password.json")).unwrap();
    let attempts_before = std::fs::read(home.join("user_password_sign_in.json")).unwrap();
    for action in ["tiers","tier"] {
        let (status, answer)=post(address,"/api/devices",token,json!({"action":action,"type":"lock","tier":"appliance","password":"wrong horse battery"}));
        assert!(!status.contains("200"),"retired route accepted: {status}: {answer}");
        assert!(answer.to_string().contains("Settings") && answer.to_string().contains("not supported"),"{answer}");
    }
    assert_eq!(std::fs::read(home.join("admin_password.json")).unwrap(),before);
    assert!(!home.join("device_tiers.json").exists());
    assert_eq!(std::fs::read(home.join("user_password_sign_in.json")).unwrap(),attempts_before);
    assert_eq!(resolute::daemon::credentials::sign_in_seconds_left(&home).unwrap(),0);
}
