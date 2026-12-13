mod common;

#[path = "common/enforcement.rs"]
mod enforcement;

use common::Fixture;
use resolute::daemon::protocol::{ClientMessage, ServerMessage};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::time::Duration;

fn request(f: &Fixture, message: ClientMessage) -> Value {
    resolute::cli::client::Client::connect(&f.home().join("resolute.sock"))
        .unwrap()
        .request(&message, |frame| match frame {
            ServerMessage::Reply { data } => Some(Ok(data.clone())),
            ServerMessage::Error { message } => Some(Err(message.clone())),
            _ => None,
        })
        .unwrap()
}

struct Page {
    address: String,
    token: String,
}

impl Page {
    fn open(f: &Fixture) -> Page {
        if !resolute::daemon::credentials::is_set(&f.home()) {
            resolute::daemon::credentials::set_the_password(&f.home(), "correct horse battery").unwrap();
        }
        let dashboard = request(f, ClientMessage::Dashboard);
        let (url, launch) = dashboard["url"].as_str().unwrap().split_once("#t=").unwrap();
        let address = url.strip_prefix("http://").unwrap().trim_end_matches('/').to_string();
        let mut page = Page { address, token: String::new() };
        let hello = page.post("/api/hello", json!({"launch": launch}));
        page.token = hello["token"].as_str().unwrap_or_else(|| panic!("the page was not let in: {hello}")).to_string();
        common::dashboard_password::unlock(&page.address, &page.address, &hello);
        page
    }

    fn post(&self, route: &str, request: Value) -> Value {
        let body = request.to_string();
        let mut wire = std::net::TcpStream::connect(&self.address).unwrap();
        wire.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        write!(
            wire,
            "POST {route} HTTP/1.1\r\nHost: {address}\r\nOrigin: http://{address}\r\nX-Resolute-Token: {token}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len(),
            address = self.address,
            token = self.token,
        )
        .unwrap();
        let mut answer = String::new();
        wire.read_to_string(&mut answer).unwrap();
        let (_, body) = answer.split_once("\r\n\r\n").unwrap();
        serde_json::from_str(body).unwrap_or_else(|_| panic!("the page got an answer it cannot read: {answer}"))
    }

    fn said(&self, request: Value) -> Value {
        let answer = self.post("/api/call", request);
        answer["messages"]
            .as_array()
            .and_then(|frames| frames.iter().find(|frame| frame["type"] == "reply" || frame["type"] == "error"))
            .cloned()
            .unwrap_or(answer)
    }
}

const A_DAEMON_HOME_WRITES: u64 = 1024 * 1024;

fn the_scratch_floor_holds(half: &str) -> bool {
    match enforcement::scratch_short_of(A_DAEMON_HOME_WRITES) {
        Some(why) => {
            enforcement::stood_down(half, Some(&why), "cargo test --test the_dashboard_lists_the_installed_skills_gate after the operator frees scratch space");
            false
        }
        None => true,
    }
}

const MADE_HERE: &str = "weekly-digest";
const HALF_MADE: &str = "half-made";

fn a_home_with_a_skill_of_its_own_and_one_that_does_not_load(tag: &str) -> Fixture {
    let f = Fixture::new(tag);
    let made = f.home().join("skills").join(MADE_HERE);
    std::fs::create_dir_all(&made).unwrap();
    std::fs::write(
        made.join("resolute.toml"),
        format!(
            "[skill]\nname = \"{MADE_HERE}\"\nversion = \"0.1.0\"\nsummary = \"Writes the week's digest from the team's notes\"\n\
             when_to_use = \"Use this skill when the week's digest is asked for.\"\nlicense = \"AGPL-3.0\"\n\n[execution]\ncontext = \"inline\"\n"
        ),
    )
    .unwrap();
    std::fs::write(made.join("instructions.md"), "Read the notes and write the digest.\n").unwrap();
    let broken = f.home().join("skills").join(HALF_MADE);
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("resolute.toml"), "[skill]\nversion = \"0.1.0\"\n").unwrap();
    f
}

fn everything_under(dir: &std::path::Path) -> Vec<(std::path::PathBuf, u64, std::time::SystemTime)> {
    let mut found = Vec::new();
    let mut waiting = vec![dir.to_path_buf()];
    while let Some(next) = waiting.pop() {
        for entry in std::fs::read_dir(&next).unwrap().map(|entry| entry.unwrap()) {
            let meta = std::fs::symlink_metadata(entry.path()).unwrap();
            if meta.is_dir() {
                waiting.push(entry.path());
            }
            found.push((entry.path(), meta.len(), meta.modified().unwrap()));
        }
    }
    found.sort();
    found
}

fn names(listed: &Value) -> Vec<String> {
    listed["skills"].as_array().into_iter().flatten().filter_map(|row| row["name"].as_str().map(str::to_string)).collect()
}

#[test]
fn the_skills_page_is_shown_what_resolute_skills_list_shows_with_where_each_lives_and_who_may_use_it() {
    if !the_scratch_floor_holds("the Skills page listing through a running daemon") {
        return;
    }
    let f = a_home_with_a_skill_of_its_own_and_one_that_does_not_load("skills-view");
    let _daemon = f.start_daemon();
    let page = Page::open(&f);
    let answered = page.said(json!({"type": "skills"}));
    assert_eq!(answered["type"], "reply", "the page could not list the skills: {answered}");
    let listed = &answered["data"];

    let cli = f.cli(&["skills", "list", "--json"]);
    let shown: Value = serde_json::from_str(cli.stdout.trim()).unwrap_or_else(|_| panic!("`resolute skills list --json` printed no JSON:\n{}", cli.all()));
    assert!(names(&shown).iter().any(|name| name == MADE_HERE), "the control failed: `resolute skills list` does not show the skill this home holds, so comparing the page with it proves nothing: {shown}");
    assert_eq!(names(listed), names(&shown), "the page is shown other skills than `resolute skills list` shows: {listed}");
    assert_eq!(listed["not_loaded"], shown["not_loaded"], "the page is told of other skills that did not load than `resolute skills list` says: {listed}");
    assert_eq!(listed["directory"], shown["directory"], "the page is told skills live somewhere other than `resolute skills list` says: {listed}");
    assert!(
        listed["not_loaded"].as_array().is_some_and(|faults| faults.iter().any(|fault| fault.as_str().is_some_and(|said| said.contains(HALF_MADE)))),
        "a skill that did not load is not named among the ones that did not load, so the page shows it nowhere: {listed}"
    );

    let row = listed["skills"].as_array().into_iter().flatten().find(|row| row["name"] == MADE_HERE).cloned().unwrap_or_else(|| panic!("{MADE_HERE} is not listed: {listed}"));
    assert_eq!(row["description"], "Writes the week's digest from the team's notes", "{row}");
    assert_eq!(row["shipped"], false, "a skill made in this home is shown as shipped with Resolute: {row}");
    assert_eq!(row["lives"], json!(f.home().join("skills").join(MADE_HERE).display().to_string()), "the page is not told where the skill lives: {row}");
    assert_eq!(row["used_by"], json!(["you", "the agent"]), "the page is not told who may use the skill: {row}");
    assert_eq!(row["tier"], "local", "{row}");

    let shipped = listed["skills"].as_array().into_iter().flatten().find(|row| row["shipped"] == true).cloned().unwrap_or_else(|| panic!("no skill shipped with Resolute is listed: {listed}"));
    assert!(shipped["lives"].is_null(), "a skill shipped with Resolute is shown living in a folder: {shipped}");
}

#[test]
fn listing_the_skills_needs_only_read_and_changes_nothing() {
    assert_eq!(
        ClientMessage::parse(r#"{"type":"skills"}"#),
        Ok(ClientMessage::Skills),
        "the daemon cannot read the request the Skills page sends"
    );
    assert_eq!(
        resolute::daemon::levels::level_needed(&ClientMessage::Skills),
        resolute::daemon::levels::Level::Read,
        "a page paired to read cannot see the skills, or listing them asks for more than read"
    );
    assert_eq!(
        resolute::daemon::levels::level_needed(&ClientMessage::Plugins),
        resolute::daemon::levels::Level::Read,
        "the control failed: the plugins list, which only reads, is not seen as Read"
    );
    if !the_scratch_floor_holds("the Skills listing leaving the skills folder as it was") {
        return;
    }
    let f = a_home_with_a_skill_of_its_own_and_one_that_does_not_load("skills-view-read");
    let before = everything_under(&f.home().join("skills"));
    let listed = resolute::skills::report::installed_skills(&resolute::storage::Layout::at(f.home()));
    assert!(names(&listed).iter().any(|name| name == MADE_HERE), "the control failed: the skill this home holds is not listed: {listed}");
    assert_eq!(everything_under(&f.home().join("skills")), before, "listing the skills wrote into the skills folder");
}
