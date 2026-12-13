use serde_json::{Value, json};

use crate::refusal::Refusal;
use crate::storage::Layout;

pub const MOST_EVENTS: u64 = 50_000;
pub const EVENTS_BY_DEFAULT: u64 = 10_000;

pub fn unreadable_log(session_id: &str, err: &std::io::Error) -> String {
    format!(
        "The event log for session {session_id} is there and cannot be read: {err}. \
         Nothing sent with this call will change that."
    )
}

pub struct Snapshot {
    dir: Option<std::path::PathBuf>,
    pub events: std::path::PathBuf,
    _held: Option<crate::storage::lock::Guard>,
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        if let Some(dir) = &self.dir {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

#[cfg(test)]
thread_local! { pub(crate) static SNAPSHOTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

pub fn snapshot(events_path: &std::path::Path) -> std::io::Result<Snapshot> {
    #[cfg(test)]
    SNAPSHOTS.with(|count| count.set(count.get() + 1));
    static TAKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let session_dir = events_path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let dir = session_dir.join(format!(
        ".chronicle-{}-{}",
        std::process::id(),
        TAKEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    let guard = crate::storage::lock::exclusive(events_path);
    let copied = std::fs::create_dir(&dir).and_then(|()| {
        let _ = crate::storage::tree::tighten_dir(&dir);
        let events = dir.join(events_path.file_name().unwrap_or_default());
        crate::storage::atomic::copy_regular(events_path, &events)?;
        let authentication = events_path.with_file_name(crate::events::auth::FILE);
        if authentication.exists() {
            crate::storage::atomic::copy_regular(&authentication, events.with_file_name(crate::events::auth::FILE))?;
        }
        let chain = events_path.with_file_name(crate::events::chain::FILE);
        if chain.exists() {
            crate::storage::atomic::copy_regular(&chain, events.with_file_name(crate::events::chain::FILE))?;
        }
        Ok(events)
    });
    match copied {
        Ok(events) => {
            drop(guard);
            Ok(Snapshot { dir: Some(dir), events, _held: None })
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound && !events_path.exists() => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(err)
        }
        Err(_) => {
            let _ = std::fs::remove_dir_all(&dir);
            Ok(Snapshot { dir: None, events: events_path.to_path_buf(), _held: Some(guard) })
        }
    }
}

pub struct Read {
    pub events: Vec<crate::events::Event>,
    pub unreadable: u64,
    pub truncated: bool,
    pub verdict: String,
    pub before: Before,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Before {
    pub turn: Option<u64>,
    pub prompt_open: bool,
}

pub fn run(
    layout: &Layout,
    session_id: &str,
    from_seq: u64,
    limit: usize,
) -> Result<Value, Refusal> {
    let Read { events, unreadable, truncated, verdict, .. } = read_window(layout, session_id, from_seq, limit)?;
    let redactor = super::steps::the_sessions_redactor(layout, session_id)?;
    let cache = layout.session(session_id).join("cache");
    let events = events.iter().map(|event| {
        let mut event = crate::events::log::restored_in(&cache, event);
        crate::sandbox::redaction::redact_payload(&redactor, &mut event.payload);
        event
    }).collect::<Vec<_>>();
    let assembled = crate::chronicle::turns::assemble_run(
        session_id,
        &events,
        unreadable,
        crate::chronicle::turns::Window {
            from_seq,
            truncated,
        },
    );
    let mut document = crate::chronicle::turns::to_json(&assembled);
    if let Some(object) = document.as_object_mut() {
        object.insert("chain".into(), json!(verdict));
        if truncated && let Some(last) = events.last() {
            object.insert("next_seq".into(), json!(last.seq + 1));
        }
    }
    Ok(document)
}

pub fn read_window(
    layout: &Layout,
    session_id: &str,
    from_seq: u64,
    limit: usize,
) -> Result<Read, Refusal> {
    let path = layout.session_events(session_id);
    if let Err(err) = std::fs::metadata(&path) {
        return Err(match err.kind() {
            std::io::ErrorKind::NotFound => {
                Refusal::of_the_caller(format!("No event log for session {session_id}."))
            }
            _ => Refusal::of_the_daemon(unreadable_log(session_id, &err)),
        });
    }

    let mut digests = Vec::new();
    let mut events = Vec::new();
    let mut unreadable = 0u64;
    let mut truncated = false;
    let mut before = Before::default();

    let taken = snapshot(&path);
    let copy = taken.as_ref().map(|held| held.events.clone()).unwrap_or_else(|_| path.clone());
    let scanned = taken.as_ref().map_err(|err| std::io::Error::new(err.kind(), err.to_string())).and_then(|_| crate::storage::atomic::scan_lines(&copy, |_, line| {
        digests.push(crate::events::chain::LogIndex::digest(line));
        if line.trim().is_empty() || truncated {
            return;
        }
        match crate::events::Event::from_json(line) {
            Ok(event) => {
                if event.seq < from_seq {
                    match event.event_type.as_str() {
                        "model_turn" => {
                            before.turn = event.payload.get("turn").and_then(serde_json::Value::as_u64).or(before.turn);
                            before.prompt_open = false;
                        }
                        "user_msg" => before.prompt_open = true,
                        _ => {}
                    }
                    return;
                }
                if events.len() == limit {
                    truncated = true;
                    return;
                }
                events.push(event);
            }
            Err(_) => unreadable += 1,
        }
    }));
    let held = scanned.map(|scan| {
        let index = crate::events::chain::LogIndex {
            digests,
            torn_tail: scan.torn_tail,
        };
        let sentence = crate::events::chain::judged_as_a_session_log(crate::events::chain::verify_index(&copy, &index)).sentence();
        (sentence, index.torn_tail)
    });
    drop(taken);

    let (verdict, torn_tail) = match held {
        Ok(pair) => pair,
        Err(err) => return Err(Refusal::of_the_daemon(unreadable_log(session_id, &err))),
    };
    unreadable += u64::from(torn_tail);
    let cache = layout.session_cache(session_id);
    for event in &mut events { crate::events::log::hydrate_arguments_for_display_in(&cache, event); }
    Ok(Read { events, unreadable, truncated, verdict: verdict.to_string(), before })
}

pub fn asked_for(from_seq: Option<u64>, limit: Option<u64>) -> (u64, usize) {
    (
        from_seq.unwrap_or(0),
        limit.unwrap_or(EVENTS_BY_DEFAULT).clamp(1, MOST_EVENTS) as usize,
    )
}


#[cfg(test)]
fn policy_fixture(layout: &Layout, session: &str) {
    let project = layout.root().join("project");
    std::fs::create_dir_all(&project).unwrap();
    crate::session::Meta {
        session_id: session.into(), state: crate::session::State::Completed,
        project_path: project.canonicalize().unwrap().display().to_string(), model_id: "fixture".into(),
        parent_session: None, last_seq: 0, log_version: crate::session::SESSION_LOG_VERSION,
        min_reader: crate::session::SESSION_LOG_VERSION,
    }.write(layout, crate::storage::perms::Policy::default()).unwrap();
}

#[cfg(test)]
mod lock_span_tests {
    use super::*;

    #[test]
    fn reading_a_long_chronicle_holds_the_live_log_only_to_copy_it() {
        let dir = crate::storage::scratch::root().join(format!("chronicle-lockspan-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = Layout::at(dir.join("home"));
        let id = "s_0123456789abcdef0123456789abcdef";
        let path = layout.session_events(id);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let ts = crate::events::clock::iso8601(23_587_200);
        let mut body = String::new();
        for seq in 0..60_000u64 {
            body.push_str(&format!(
                "{{\"payload\":{{\"content\":\"line {seq} of a long session that a chronicle has to read\",\"storage\":\"inline\"}},\"seq\":{seq},\"session\":\"{id}\",\"ts\":\"{ts}\",\"type\":\"user_msg\"}}\n"
            ));
        }
        std::fs::write(&path, body).unwrap();
        let reading = {
            let layout = layout.clone();
            std::thread::spawn(move || {
                let begun = std::time::Instant::now();
                let _ = run(&layout, id, 0, MOST_EVENTS as usize);
                begun.elapsed()
            })
        };
        let mut longest = std::time::Duration::ZERO;
        while !reading.is_finished() {
            let begun = std::time::Instant::now();
            let guard = crate::storage::lock::exclusive_within(&path, std::time::Duration::from_secs(30));
            longest = longest.max(begun.elapsed());
            drop(guard);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let read_took = reading.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(read_took >= std::time::Duration::from_millis(300), "the control: reading the chronicle took only {read_took:?}, so the log was too short to show what holding it costs");
        assert!(
            longest < std::time::Duration::from_millis(150),
            "a writer to the live log waited {longest:?} while a chronicle read of {read_took:?} held its lock, so a running session stalls for the whole scan"
        );
    }
}

#[cfg(test)]
mod paging_tests {
    use super::*;

    #[test]
    fn a_window_cut_short_names_the_seq_that_reads_the_rest() {
        let dir = crate::storage::scratch::root().join(format!("chronicle-paging-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = Layout::at(dir.join("home"));
        let id = "s_0123456789abcdef0123456789abcdee";
        let path = layout.session_events(id);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let ts = crate::events::clock::iso8601(23_587_200);
        let mut body = String::new();
        for seq in [0u64, 1, 2, 5, 9] {
            body.push_str(&format!(
                "{{\"payload\":{{\"content\":\"at {seq}\",\"storage\":\"inline\"}},\"seq\":{seq},\"session\":\"{id}\",\"ts\":\"{ts}\",\"type\":\"user_msg\"}}\n"
            ));
        }
        std::fs::write(&path, body).unwrap();
        policy_fixture(&layout, id);
        let first = run(&layout, id, 0, 3).map_err(|_| "refused").unwrap();
        let rest = run(&layout, id, first["next_seq"].as_u64().unwrap_or(u64::MAX), 3).map_err(|_| "refused").unwrap();
        let whole = run(&layout, id, 0, 10).map_err(|_| "refused").unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(first["truncated"], json!(true), "{first}");
        assert_eq!(first["next_seq"], json!(3), "{first}");
        assert_eq!(rest["truncated"], json!(false), "{rest}");
        assert_eq!(rest["counted_events"], json!(2), "the rest did not start where the first window stopped: {rest}");
        assert!(whole.get("next_seq").is_none(), "a whole log offered a next window: {whole}");
    }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::{check, relocated};

    #[test]
    fn chronicle_history_refuses_a_fifo() {
        check(b"", |path| {
            let layout = Layout::at(path.parent().unwrap());
            policy_fixture(&layout, "example");
            relocated(path, &layout.session_events("example"), || run(&layout, "example", 0, 100).map(|document| assert!(document.is_object())).map_err(|why| why.message().to_string()))
        });
    }

}

#[cfg(test)]
mod argument_display_tests {
    #[test]
    fn chronicle_window_restores_spilled_arguments_and_names_repairs() {
        let measured = std::time::Instant::now();
        let mut checked = 0;
        let mut failures = Vec::new();
        for damage in 0..3 {
            let Some(fixture) = crate::events::log::argument_display_fixture::create() else { return; };
            super::policy_fixture(&fixture.layout, &fixture.session);
            crate::events::log::argument_display_fixture::change(&fixture, damage);
            let window = super::read_window(&fixture.layout, &fixture.session, 0, 10).map_err(|why| why.message().to_string()).unwrap();
            assert_eq!(window.events.len(), 2, "argument damage blanked the chronicle window");
            let nested = &window.events[0].payload["tool_calls"];
            let top = &window.events[1].payload["args"];
            let visible = if damage == 0 { *top == fixture.args && nested[1]["args"] == fixture.args && nested[0]["args"]["path"] == "ordinary.txt" } else { crate::events::log::argument_display_fixture::repair_note(top) && crate::events::log::argument_display_fixture::repair_note(&nested[0]["args"]) && crate::events::log::argument_display_fixture::repair_note(&nested[1]["args"]) };
            let detail = crate::chronicle::steps::one_event(&fixture.layout, &fixture.session, window.events[1].seq).map_err(|why| why.message().to_string()).unwrap();
            let detailed = &detail["event"]["payload"]["args"];
            let detail_visible = if damage == 0 { *detailed == fixture.args } else { crate::events::log::argument_display_fixture::repair_note(detailed) };
            if let Some(directory) = std::env::var_os("RESOLUTE_ARGUMENT_DISPLAY_EVIDENCE") {
                let directory = std::path::PathBuf::from(directory);
                std::fs::create_dir_all(&directory).unwrap();
                let label = ["intact", "missing", "corrupt"][damage];
                let steps = crate::chronicle::steps::steps(&fixture.layout, &fixture.session, 0, 10, false).map_err(|why| why.message().to_string()).unwrap();
                let events = window.events.iter().map(|event| serde_json::from_str::<serde_json::Value>(&event.to_json()).unwrap()).collect::<Vec<_>>();
                let payload = serde_json::json!({"case":label, "event":detail, "steps":steps, "window":{"events":events}});
                std::fs::write(directory.join(format!("{label}.json")), serde_json::to_vec_pretty(&payload).unwrap()).unwrap();
            }
            if !visible || !detail_visible { failures.push(damage); }
            checked += 1;
        }
        eprintln!("measured chronicle argument display: cases={checked}, intact=1, missing=1, corrupt=1, failures={}, elapsed={:?}", failures.len(), measured.elapsed());
        assert_eq!(checked, 3);
        assert!(failures.is_empty(), "chronicle argument display lost originals or readable repair notes: {failures:?}");
    }
}
