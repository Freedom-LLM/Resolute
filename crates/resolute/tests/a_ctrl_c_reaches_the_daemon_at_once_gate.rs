mod common;

use common::Fixture;
use resolute::cli::client::{Client, attach_with_paint};
use resolute::daemon::protocol::{Role, ServerMessage};
use std::io::{BufRead as _, Write as _};

#[test]
fn a_ctrl_c_pressed_in_the_starting_terminal_goes_out_before_the_next_frame_is_acted_on() {
    let fixture = Fixture::new("ctrl-c-at-once");
    let path = fixture.root.join("d.sock");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let daemon = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut lines = std::io::BufReader::new(stream.try_clone().unwrap());
        let mut out = stream;
        let mut line = String::new();
        lines.read_line(&mut line).unwrap();
        let attached = ServerMessage::Attached { session_id: "s_ctrl".into(), role: Role::Interactive, state: "running".into() };
        writeln!(out, "{}", attached.to_json()).unwrap();
        loop {
            line.clear();
            lines.read_line(&mut line).unwrap();
            if !line.contains("\"type\":\"resize\"") { break; }
        }
        resolute::cli::interrupt::pressed_at_a_question();
        let changed = ServerMessage::Changed { session_id: "s_ctrl".into() };
        writeln!(out, "{}", changed.to_json()).unwrap();
        let first = loop {
            line.clear();
            match lines.read_line(&mut line) {
                Ok(0) | Err(_) => break String::new(),
                Ok(_) if line.contains("\"type\":\"keys\"") || line.contains("\"type\":\"status\"") => break line.clone(),
                Ok(_) => continue,
            }
        };
        let closed = ServerMessage::Closed { session_id: "s_ctrl".into(), state: "detached".into(), reason: "client disconnected".into() };
        writeln!(out, "{}", closed.to_json()).unwrap();
        first
    });
    let (keyboard, held_open) = std::io::pipe().unwrap();
    let client = std::sync::Arc::new(Client::connect(&path).unwrap());
    let mut screen = Vec::new();
    let _ = attach_with_paint(client, "s_ctrl", (keyboard, false), &mut screen, (80, 24), false, resolute::cli::ui::Paint::from_no_color(false), false, Vec::new());
    drop(held_open);
    let first = daemon.join().unwrap();
    assert!(
        first.contains("\"type\":\"keys\"") && first.contains("\"bytes\":\"03\""),
        "a Ctrl-C pressed while the turn ran reached the daemon after the client had already acted on a later frame, so the turn can finish first and the stop lands on the next one: {first:?}"
    );
}
