mod common;

use common::Fixture;
use resolute::tools::schedule::{keep_the_calendar, keep_the_calendar_from_call};
use serde_json::{Map, Value, json};

fn calendar_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

fn appointment(title: &str) -> Map<String, Value> {
    json!({"action": "create", "title": title, "starts": calendar_now(), "duration_secs": 600, "zone": "UTC"}).as_object().unwrap().clone()
}

#[test]
fn a_model_calendar_limit_names_the_setting_and_preserves_operator_creation() {
    let fixture = Fixture::new("");
    fixture.write_config("[schedule]\nmax_model_events=1\n");
    keep_the_calendar(&fixture.home(), &appointment("Operator appointment")).unwrap();
    let made = keep_the_calendar_from_call(&fixture.home(), &appointment("Model appointment"), Some(("conversation", "first"))).unwrap();
    let refused = keep_the_calendar_from_call(&fixture.home(), &appointment("Excess appointment"), Some(("conversation", "second"))).expect_err("the model created past the configured calendar limit");
    assert!(refused.contains("schedule.max_model_events") && refused.contains("operator") && refused.contains("remove"), "{refused}");
    keep_the_calendar(&fixture.home(), &appointment("Another operator appointment")).unwrap();
    let root = resolute::tools::schedule::calendar_roots(&fixture.home());
    let store = resolute::storage::schedule::Schedule::at(root.get(resolute::storage::stores::Store::Schedule), resolute::storage::perms::Policy::default()).unwrap();
    assert_eq!(store.all().unwrap().len(), 3);
    store.delete_event(made["id"].as_i64().unwrap()).unwrap();
    keep_the_calendar_from_call(&fixture.home(), &appointment("Replacement appointment"), Some(("conversation", "third"))).unwrap();
    assert_eq!(store.all().unwrap().len(), 3);
}

#[test]
fn concurrent_model_creators_cannot_each_spend_the_last_calendar_place() {
    let fixture = Fixture::new("");
    fixture.write_config("[schedule]\nmax_model_events=1\n");
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
    let mut jobs = Vec::new();
    for index in 0..4 {
        let barrier = barrier.clone();
        let home = fixture.home();
        jobs.push(std::thread::spawn(move || {
            barrier.wait();
            keep_the_calendar_from_call(&home, &appointment("Model appointment"), Some(("conversation", &format!("call-{index}"))))
        }));
    }
    let results: Vec<_> = jobs.into_iter().map(|job| job.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1, "concurrent creates escaped the calendar limit: {results:?}");
    assert!(results.iter().filter_map(|result| result.as_ref().err()).all(|why| why.contains("schedule.max_model_events")), "{results:?}");
}

#[test]
fn the_calendar_event_list_observes_the_requested_window() {
    let fixture = Fixture::new("");
    let now = calendar_now();
    for (title, start) in [("Past appointment", now - 90000), ("Current appointment", now), ("Future appointment", now + 90000)] {
        let mut args = appointment(title);
        args.insert("starts".into(), json!(start));
        keep_the_calendar(&fixture.home(), &args).unwrap();
    }
    let args = json!({"action": "list", "from": now - 1, "to": now + 1000}).as_object().unwrap().clone();
    let answer = keep_the_calendar(&fixture.home(), &args).unwrap();
    let events = answer["events"].as_array().unwrap();
    assert_eq!(events.len(), 1, "the list read events outside its window: {answer:?}");
    assert_eq!(events[0]["title"], "Current appointment");
}
