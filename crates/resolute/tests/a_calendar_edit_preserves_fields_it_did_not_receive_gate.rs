mod common;

use common::Fixture;
use serde_json::{Value, json};

#[test]
fn a_calendar_update_preserves_every_field_it_did_not_receive() {
    let fixture = Fixture::new("calendar-overlay");
    let call = |args: Value| {
        let checked = if args["action"] == "update" {
            resolute::tools::schema::validate("Schedule", &args).map_err(|why| why.to_string())?
        } else {
            args.as_object().unwrap().clone()
        };
        resolute::tools::schedule::keep_the_calendar(&fixture.home(), &checked)
    };
    let id = call(json!({"action": "create", "title": "Meeting", "starts": jiff::Timestamp::from_second(1_900_000_000).unwrap().to_string(), "duration_secs": 1800, "all_day": true, "notes": "Bring agenda", "location": "Room", "repeat": "weekly", "reminder_secs": 600, "color": "#2255AA", "zone": "UTC"})).unwrap()["id"].clone();
    let read = call(json!({"action": "get", "id": id})).unwrap();
    let saved = call(json!({"action": "update", "id": id, "title": "Renamed", "starts": jiff::Timestamp::from_second(1_900_000_100).unwrap().to_string()})).unwrap();
    for field in ["notes", "location", "repeat", "reminder_secs", "color", "duration_secs", "all_day", "zone"] {
        assert_eq!(saved[field], read[field], "omitting {field} erased a value the edit never read");
    }
    assert_eq!(saved["title"], "Renamed");
    assert_eq!(saved["starts_at"], 1_900_000_100);
    let refused = call(json!({"action": "update", "id": id, "notes": "stale", "version": read["version"]}));
    assert!(refused.as_ref().is_err_and(|why| why.contains("changed somewhere else after it was read here")), "{refused:?}");
    let saved = call(json!({"action": "update", "id": id, "notes": "", "color": "#22AA55", "repeat": "never", "all_day": false, "version": saved["version"]})).unwrap();
    assert_eq!(saved["notes"], "");
    assert_eq!(saved["color"], "#22AA55");
    assert_eq!(saved["repeat"], "never");
    assert_eq!(saved["all_day"], false);
    assert_eq!(saved["starts_at"], 1_900_000_100);
    eprintln!("partial event edits preserve omitted fields and reject a stale read");
}

#[test]
fn the_calendar_tool_can_send_the_color_and_version_it_read() {
    let schema = resolute::tools::schema::schema("Schedule").unwrap();
    assert!(schema.arg("color").is_some(), "the model cannot send an event color");
    assert!(schema.arg("version").is_some(), "the model cannot carry the event version it read");
    assert!(resolute::tools::schema::validate("Schedule", &json!({"action": "update", "id": 1, "color": "#2255AA", "version": "read-version"})).is_ok());
}

#[test]
fn an_explicit_null_update_clears_the_notes_through_the_tool_road() {
    let fixture = Fixture::new("calendar-null-update");
    let create = json!({"action":"create", "title":"Meeting", "starts":jiff::Timestamp::from_second(1_900_000_000).unwrap().to_string(), "notes":"Bring agenda", "location":"Room", "color":"#2255AA", "zone":"UTC"});
    let created = resolute::tools::schedule::keep_the_calendar(&fixture.home(), create.as_object().unwrap()).unwrap();
    let id = created["id"].clone();
    let before = resolute::tools::schedule::keep_the_calendar(&fixture.home(), json!({"action":"get", "id":id}).as_object().unwrap()).unwrap();
    let checked = resolute::tools::schema::validate("Schedule", &json!({"action":"update", "id":id, "notes":null})).unwrap();
    let updated = resolute::tools::schedule::keep_the_calendar(&fixture.home(), &checked).unwrap();
    assert_eq!(updated["notes"], "", "the tool silently kept the notes it was asked to clear");
    for key in ["title", "location", "color", "zone"] { assert_eq!(updated[key], before[key], "clearing notes changed an omitted field: {key}"); }
    let checked = resolute::tools::schema::validate("Schedule", &json!({"action":"update", "id":id, "location":null, "color":null, "zone":null})).unwrap();
    let updated = resolute::tools::schedule::keep_the_calendar(&fixture.home(), &checked).unwrap();
    for key in ["location", "color"] { assert_eq!(updated[key], "", "the tool retained explicitly cleared {key}"); }
    let direct = resolute::tools::schedule::keep_the_calendar(&fixture.home(), json!({"action":"update", "id":id, "zone":null}).as_object().unwrap()).unwrap();
    assert_eq!(updated["zone"], direct["zone"], "clearing the zone differs between the tool and direct store roads");
    let checked = resolute::tools::schema::validate("Schedule", &json!({"action":"update", "id":id, "title":null})).unwrap();
    assert!(resolute::tools::schedule::keep_the_calendar(&fixture.home(), &checked).is_err(), "clearing the required title bypassed store validation");
}

#[test]
fn only_update_text_fields_retain_explicit_null() {
    for key in ["title", "location", "notes", "color", "zone"] {
        let args = json!({"action":"update", "id":1, key:null});
        let checked = resolute::tools::schema::validate("Schedule", &args).unwrap();
        assert_eq!(checked.get(key), Some(&Value::Null), "the explicit text clear was erased: {key}");
        assert_eq!(resolute::tools::schedule::store_arguments(&checked, &jiff::tz::TimeZone::UTC).unwrap().get(key), Some(&Value::Null));
        let create = json!({"action":"create", key:null});
        let checked = resolute::tools::schema::validate("Schedule", &create).unwrap();
        assert!(!checked.contains_key(key), "a create gained update-only null semantics");
    }
    let checked = resolute::tools::schema::validate("Schedule", &json!({"action":"update", "id":1, "starts":null, "duration_secs":null, "all_day":null, "repeat":null})).unwrap();
    for key in ["starts", "duration_secs", "all_day", "repeat"] { assert!(!checked.contains_key(key), "a non-text field gained clearing semantics: {key}"); }
}
