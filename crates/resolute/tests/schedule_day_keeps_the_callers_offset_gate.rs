mod common;

use common::Fixture;
use serde_json::json;

#[test]
fn day_cuts_midnights_in_the_offset_supplied_with_at() {
    let fixture = Fixture::new("calendar-offset");
    let call = |args: serde_json::Value| resolute::tools::schedule::keep_the_calendar(&fixture.home(), args.as_object().unwrap()).unwrap();
    let midnight_utc: i64 = 1_601_942_400;
    let at_utc = |seconds: i64| resolute::events::clock::iso8601(midnight_utc + seconds);
    for (title, starts) in [("previous", at_utc(25_199)), ("midnight", at_utc(25_200)), ("evening", at_utc(111_599)), ("next", at_utc(111_600))] {
        call(json!({"action":"create", "title":title, "starts":starts, "duration_secs":1}));
    }
    let mut failures = Vec::new();
    let day = at_utc(0)[..10].to_string();
    for (at, expected) in [(format!("{day}T23:00:00-07:00"), vec!["midnight", "evening"]), (format!("{day}T23:00:00+00:00"), vec!["previous", "midnight"])] {
        let result = call(json!({"action":"day", "at":at}));
        let titles: Vec<_> = result["occurrences"].as_array().unwrap().iter().map(|row| row["title"].as_str().unwrap().to_string()).collect();
        eprintln!("{at}: local-midnight interval {}", if titles == expected { "accepted correct boundary events" } else { "selected wrong boundary events" });
        if titles != expected { failures.push(format!("{at}: {titles:?}, expected {expected:?}")); }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
