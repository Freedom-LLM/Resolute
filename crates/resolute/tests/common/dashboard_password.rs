use std::io::{Read, Write};
use serde_json::{Value, json};

pub fn unlock(connect_to: &str, host: &str, hello: &Value) {
    if hello["password_required"] != true { return; }
    let token = hello["token"].as_str().expect("the fixture got no provisional page token");
    let action = if hello["password_set"] == true { "unlock" } else { "password_setup" };
    let body = json!({"action":action,"password":"correct horse battery"}).to_string();
    let mut wire = std::net::TcpStream::connect(connect_to).unwrap();
    wire.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
    write!(wire,"POST /api/devices HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nX-Resolute-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    let mut reply = Vec::new();
    let mut bytes = [0;4096];
    loop {
        match wire.read(&mut bytes) {
            Ok(0) => break,
            Ok(read) => reply.extend_from_slice(&bytes[..read]),
            Err(why) if why.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(why) => panic!("fixture password reply: {why}"),
        }
    }
    let reply = String::from_utf8(reply).unwrap();
    assert!(reply.starts_with("HTTP/1.1 200"),"fixture password unlock failed: {reply}");
}
