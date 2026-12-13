use serde_json::{Map, Value};

pub const ACTIONS: &[&str] = &["list", "get", "create", "update", "delete", "between", "day", "next", "reminders"];

pub const TIMES: &[(&str, &str)] = &[("starts", "starts_at"), ("from", "from"), ("to", "to"), ("at", "at")];

fn action_of(args: &Map<String, Value>) -> Result<&str, String> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Schedule: `action` is required: {}. The manual explains calendar repair under \"When a calendar change is refused\".", ACTIONS.join(", ")))?;
    if !ACTIONS.contains(&action) {
        return Err(format!("Schedule: `{action}` is not an action. The actions are {}. The manual explains calendar repair under \"When a calendar change is refused\".", ACTIONS.join(", ")));
    }
    Ok(action)
}

const REPAIR: &str = "The manual explains calendar repair under \"When a calendar change is refused\".";

fn shown(raw: &str) -> String {
    raw.trim().chars().filter(|c| !c.is_control()).take(80).collect()
}

fn offset_text(offset: jiff::tz::Offset) -> String {
    let seconds = offset.seconds();
    let sign = if seconds < 0 { '-' } else { '+' };
    let seconds = seconds.unsigned_abs();
    format!("{sign}{:02}:{:02}", seconds / 3600, (seconds % 3600) / 60)
}

fn zone_label(zone: &jiff::tz::TimeZone) -> String {
    zone.iana_name().map(str::to_string).unwrap_or_else(|| format!("UTC{}", offset_text(zone.to_offset(jiff::Timestamp::now()))))
}

struct TimeRead {
    epoch: i64,
    offset: i32,
    zone: Option<String>,
}

fn not_a_time(name: &str, raw: &str) -> String {
    format!(
        "Schedule: `{name}` is \"{}\", which is not a time Resolute can read. Write a date and time such as \
         2026-10-06T18:30 (read in the operator's time zone, or in `zone` when given), one with its offset \
         such as 2026-10-06T18:30:00+01:00 or Z for UTC, or one with its zone such as \
         2026-10-06T18:30[America/Denver]. {REPAIR}",
        shown(raw)
    )
}

fn schedule_time_of(name: &str, raw: &str, zone: &jiff::tz::TimeZone) -> Result<TimeRead, String> {
    let raw = raw.trim();
    let pieces = jiff::fmt::temporal::Pieces::parse(raw).map_err(|_| not_a_time(name, raw))?;
    let annotated = match pieces.time_zone_annotation().map(|annotation| annotation.kind()) {
        None => None,
        Some(jiff::fmt::temporal::TimeZoneAnnotationKind::Named(named)) => Some(crate::daemon::settings::named_zone(named.as_str()).ok_or_else(|| {
            format!("Schedule: `{name}` names the zone \"{}\", which is not a named time zone. Give one such as America/Denver, or leave the zone out. {REPAIR}", shown(named.as_str()))
        })?),
        Some(jiff::fmt::temporal::TimeZoneAnnotationKind::Offset(offset)) => Some(jiff::tz::TimeZone::fixed(*offset)),
        Some(_) => return Err(not_a_time(name, raw)),
    };
    let civil = pieces.date().to_datetime(pieces.time().unwrap_or(jiff::civil::Time::midnight()));
    if let Some(offset) = pieces.to_numeric_offset() {
        let at = offset.to_timestamp(civil).map_err(|_| format!("Schedule: `{name}` is outside the supported time range. {REPAIR}"))?;
        return Ok(TimeRead { epoch: at.as_second(), offset: offset.seconds(), zone: annotated.as_ref().and_then(|held| held.iana_name()).map(str::to_string) });
    }
    let zone = annotated.as_ref().unwrap_or(zone);
    let label = zone_label(zone);
    match zone.to_ambiguous_zoned(civil).offset() {
        jiff::tz::AmbiguousOffset::Unambiguous { offset } => {
            let at = offset.to_timestamp(civil).map_err(|_| format!("Schedule: `{name}` is outside the supported time range. {REPAIR}"))?;
            Ok(TimeRead { epoch: at.as_second(), offset: offset.seconds(), zone: zone.iana_name().map(str::to_string) })
        }
        jiff::tz::AmbiguousOffset::Gap { before, after } => Err(format!(
            "Schedule: `{name}` is {civil}, a time that does not exist in {label}: the clocks jump from {} to {} that night. \
             Choose a time outside the jump, or write the offset you mean, such as {civil}{}. {REPAIR}",
            offset_text(before),
            offset_text(after),
            offset_text(after)
        )),
        jiff::tz::AmbiguousOffset::Fold { before, after } => Err(format!(
            "Schedule: `{name}` is {civil}, a time that happens twice in {label}: the clocks go back from {} to {} that night. \
             Write the offset of the one you mean: {civil}{} for the first or {civil}{} for the second. {REPAIR}",
            offset_text(before),
            offset_text(after),
            offset_text(before),
            offset_text(after)
        )),
    }
}

pub fn store_arguments(args: &Map<String, Value>, operator_zone: &jiff::tz::TimeZone) -> Result<Map<String, Value>, String> {
    let given = args.get("zone").and_then(Value::as_str).map(str::trim).filter(|named| !named.is_empty());
    let zone = match given {
        Some(named) => crate::daemon::settings::named_zone(named).ok_or_else(|| {
            format!("Schedule: `zone` is \"{}\", which is not a named time zone. Give one such as America/Denver or Europe/London, or leave `zone` out to use the operator's time zone. {REPAIR}", shown(named))
        })?,
        None => operator_zone.clone(),
    };
    let mut out = Map::new();
    let mut starts_read_in: Option<String> = None;
    for (key, value) in args {
        if key == "action" {
            continue;
        }
        if key == "at_offset_secs" || key == "at_zone" {
            return Err(format!("Schedule: give the offset or zone in `at` or `zone`, rather than a separate storage field. {REPAIR}"));
        }
        if key == "starts_at" {
            return Err(format!("Schedule: use `starts` for the event time; the storage field starts_at is not a tool argument. {REPAIR}"));
        }
        match TIMES.iter().find(|(said, _)| said == key) {
            Some((said, stored)) => {
                let epoch = match value {
                    Value::String(raw) => {
                        let read = schedule_time_of(said, raw, &zone)?;
                        if *said == "at" {
                            out.insert("at_offset_secs".into(), Value::from(read.offset));
                            if let Some(named) = &read.zone {
                                out.insert("at_zone".into(), Value::from(named.as_str()));
                            }
                        }
                        if *said == "starts" {
                            starts_read_in = read.zone.clone();
                        }
                        read.epoch
                    }
                    other => other
                        .as_i64()
                        .ok_or_else(|| format!("Schedule: `{said}` must be a time such as 2026-10-06T18:30. {REPAIR}"))?,
                };
                out.insert((*stored).to_string(), Value::from(epoch));
            }
            None => {
                out.insert(key.clone(), value.clone());
            }
        }
    }
    if args.get("action").and_then(Value::as_str) == Some("create")
        && given.is_none()
        && let Some(named) = starts_read_in.as_deref().or(zone.iana_name())
    {
        out.insert("zone".into(), Value::from(named));
    }
    Ok(out)
}

fn operator_zone_at(data_root: &std::path::Path) -> jiff::tz::TimeZone {
    crate::daemon::settings::operator_zone(crate::config::load_for_the_daemon(data_root).ok().as_ref()).zone
}

pub fn keep_the_calendar(data_root: &std::path::Path, args: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    calendar_call(data_root, args, None)
}

pub fn calendar_roots(data_root: &std::path::Path) -> crate::storage::stores::Roots {
    let layout = crate::storage::Layout::at(data_root.to_path_buf());
    match crate::config::load_for_the_daemon(data_root) {
        Ok(config) => crate::storage::stores::Roots::resolve(&layout, &config),
        Err(_) => crate::storage::stores::Roots::under_home(&layout),
    }
}

pub fn keep_the_calendar_from_call(data_root: &std::path::Path, args: &Map<String, Value>, origin: Option<(&str, &str)>) -> Result<Map<String, Value>, String> {
    let names_its_session = match args.get("action").and_then(Value::as_str) {
        Some("create") => true,
        Some("update") => true,
        _ => false,
    };
    if !names_its_session {
        return keep_the_calendar(data_root, args);
    }
    calendar_call(data_root, args, origin)
}

fn calendar_call(data_root: &std::path::Path, args: &Map<String, Value>, origin: Option<(&str, &str)>) -> Result<Map<String, Value>, String> {
    let action = action_of(args)?;
    let stored = store_arguments(args, &operator_zone_at(data_root))?;
    let roots = calendar_roots(data_root);
    let call = crate::daemon::stores::Call { store: crate::storage::stores::Store::Schedule, action, args: &stored };
    let limit = if origin.is_some() {
        let config = crate::config::load_for_the_daemon(data_root).map_err(|why| format!("Schedule: configuration could not be read ({why}). The operator runs `resolute config check` on the daemon host and repairs the reported configuration or access failure before retrying. The manual explains calendar repair under \"When a calendar change is refused\"."))?;
        config.get("schedule.max_model_events").and_then(|entry| entry.node.as_integer()).and_then(|value| u32::try_from(value).ok()).unwrap_or(crate::storage::schedule::DEFAULT_MODEL_EVENTS)
    } else { crate::storage::schedule::DEFAULT_MODEL_EVENTS };
    let answered = crate::daemon::stores::schedule_with_model_limit(&roots, crate::storage::perms::Policy::configured_for_operator(), &call, origin, limit)
        .map_err(|why| format!("Schedule: {} The manual explains calendar repair under \"When a calendar change is refused\".", crate::daemon::stores::with_a_remedy(&roots, crate::storage::stores::Store::Schedule, why)))?;
    match answered {
        Value::Object(result) => Ok(result),
        other => {
            let mut result = Map::new();
            result.insert("value".into(), other);
            Ok(result)
        }
    }
}

fn the_store(data_root: &std::path::Path) -> Option<crate::storage::schedule::Schedule> {
    let roots = calendar_roots(data_root);
    crate::storage::schedule::Schedule::at(roots.get(crate::storage::stores::Store::Schedule), crate::storage::perms::Policy::configured_for_operator()).ok()
}

pub fn last_written(data_root: &std::path::Path, id: i64) -> Option<String> {
    the_store(data_root).and_then(|store| store.get(id).ok()).map(|event| crate::events::log::sha256_hex(format!("{event:?}").as_bytes()))
}

pub fn moves_a_reminder_that_wakes(data_root: &std::path::Path, args: &Map<String, Value>, session_id: &str) -> bool {
    args.get("action").and_then(Value::as_str) == Some("update")
        && args.get("id").and_then(Value::as_i64).is_some_and(|id| the_store(data_root).is_none_or(|store| store.reminded_session(id).map_or(true, |woken| woken.as_deref() == Some(session_id))))
}

pub fn names_an_event_this_session_made(data_root: &std::path::Path, args: &Map<String, Value>, session_id: &str, left: &std::collections::HashMap<i64, String>) -> bool {
    let Some(id) = args.get("id").and_then(Value::as_i64) else {
        return false;
    };
    let Some(store) = the_store(data_root) else {
        return false;
    };
    let made_here = store.made_by_session(id).ok().flatten().is_some_and(|made_by| made_by == session_id);
    let unchanged_since = left.get(&id).is_some_and(|written| last_written(data_root, id).as_ref() == Some(written));
    made_here && unchanged_since
}

pub fn check_a_schedule_call(args: &Value) -> Result<(), String> {
    let empty = Map::new();
    let args = args.as_object().unwrap_or(&empty);
    action_of(args)?;
    store_arguments(args, &jiff::tz::TimeZone::UTC).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    fn denver() -> jiff::tz::TimeZone {
        crate::daemon::settings::named_zone("America/Denver").unwrap()
    }

    #[test]
    fn a_time_with_its_offset_becomes_the_moment_it_names() {
        let stored = store_arguments(&args(serde_json::json!({"action": "create", "starts": "2026-10-06T18:30:00+01:00", "title": "Bins out"})), &denver()).unwrap();
        assert_eq!(stored["starts_at"], Value::from(1_791_307_800_i64));
        assert_eq!(stored["title"], "Bins out");
        assert!(!stored.contains_key("action"));
    }

    #[test]
    fn a_time_with_no_offset_is_read_in_the_operators_zone_with_daylight_saving() {
        let summer = store_arguments(&args(serde_json::json!({"action": "create", "starts": "2026-10-06T18:30"})), &denver()).unwrap();
        assert_eq!(summer["starts_at"], Value::from(1_791_333_000_i64), "18:30 in Denver in October is 00:30 UTC the next day");
        assert_eq!(summer["zone"], "America/Denver", "a created event does not keep the zone its time was read in");
        let winter = store_arguments(&args(serde_json::json!({"action": "create", "starts": "2026-12-06T18:30:00"})), &denver()).unwrap();
        let expected = "2026-12-07T01:30:00Z".parse::<jiff::Timestamp>().unwrap().as_second();
        assert_eq!(winter["starts_at"], Value::from(expected), "December in Denver is UTC-07:00");
        let elsewhere = store_arguments(&args(serde_json::json!({"action": "create", "starts": "2026-10-06T18:30", "zone": "Europe/London"})), &denver()).unwrap();
        assert_eq!(elsewhere["starts_at"], Value::from(1_791_307_800_i64), "a time with `zone` is read in that zone");
        let annotated = store_arguments(&args(serde_json::json!({"action": "create", "starts": "2026-10-06T18:30[Europe/London]"})), &denver()).unwrap();
        assert_eq!(annotated["starts_at"], Value::from(1_791_307_800_i64));
        let control = store_arguments(&args(serde_json::json!({"action": "create", "starts": "2026-10-06T18:30"})), &jiff::tz::TimeZone::UTC).unwrap();
        assert_eq!(control["starts_at"], Value::from(1_791_311_400_i64), "the operator's zone did not change the reading");
    }

    #[test]
    fn only_a_time_a_clock_change_skips_or_repeats_is_refused_and_it_names_the_choice() {
        let gap = store_arguments(&args(serde_json::json!({"action": "create", "starts": "2027-03-14T02:30"})), &denver()).unwrap_err();
        assert!(gap.contains("does not exist in America/Denver") && gap.contains("-07:00 to -06:00"), "{gap}");
        let fold = store_arguments(&args(serde_json::json!({"action": "create", "starts": "2026-11-01T01:30"})), &denver()).unwrap_err();
        assert!(fold.contains("happens twice in America/Denver") && fold.contains("2026-11-01T01:30:00-06:00 for the first"), "{fold}");
        let chosen = store_arguments(&args(serde_json::json!({"action": "create", "starts": "2026-11-01T01:30:00-07:00"})), &denver()).unwrap();
        assert!(chosen["starts_at"].is_i64(), "a time in the fold written with its offset was refused");
        assert!(store_arguments(&args(serde_json::json!({"action": "create", "starts": "2026-11-01T03:30"})), &denver()).is_ok());
    }

    #[test]
    fn a_time_with_its_zone_named_is_held_to_the_same_clock_change_rules_and_keeps_that_zone() {
        let gap = store_arguments(&args(serde_json::json!({"action": "create", "starts": "2027-03-14T02:30[America/Denver]"})), &jiff::tz::TimeZone::UTC).unwrap_err();
        assert!(gap.contains("does not exist in America/Denver"), "an hour the clocks skip was moved instead of refused: {gap}");
        let fold = store_arguments(&args(serde_json::json!({"action": "create", "starts": "2026-11-01T01:30[America/Denver]"})), &jiff::tz::TimeZone::UTC).unwrap_err();
        assert!(fold.contains("happens twice in America/Denver"), "an hour the clocks repeat was settled silently: {fold}");
        let unknown = store_arguments(&args(serde_json::json!({"action": "create", "starts": "2026-10-06T18:30[Mars/Olympus]"})), &denver()).unwrap_err();
        assert!(unknown.contains("Mars/Olympus") && unknown.contains("not a named time zone"), "a made-up zone was dropped and the time read in another: {unknown}");
        let london = store_arguments(&args(serde_json::json!({"action": "create", "starts": "2026-10-06T18:30[Europe/London]", "repeat": "weekly"})), &denver()).unwrap();
        assert_eq!(london["zone"], "Europe/London", "a weekly event named in London repeats on another zone's clock");
        assert_eq!(london["starts_at"], Value::from(1_791_307_800_i64));
    }

    #[test]
    fn a_day_named_with_its_own_offset_or_zone_is_drawn_there() {
        let offset = store_arguments(&args(serde_json::json!({"action": "day", "at": "2026-11-01T00:00:00+09:00"})), &denver()).unwrap();
        assert!(offset.get("at_zone").is_none(), "a day given with its offset was drawn in the operator's zone: {offset:?}");
        assert_eq!(offset["at_offset_secs"], Value::from(9 * 3600));
        let tokyo = store_arguments(&args(serde_json::json!({"action": "day", "at": "2026-11-01T12:00[Asia/Tokyo]"})), &denver()).unwrap();
        assert_eq!(tokyo["at_zone"], "Asia/Tokyo");
    }

    #[test]
    fn text_that_is_not_a_time_or_a_zone_that_is_not_named_is_refused_and_says_the_forms() {
        let refused = store_arguments(&args(serde_json::json!({"action": "create", "starts": "tomorrow at six"})), &denver()).unwrap_err();
        assert!(refused.contains("2026-10-06T18:30:00+01:00") && refused.contains("2026-10-06T18:30[America/Denver]"), "{refused}");
        let zone = store_arguments(&args(serde_json::json!({"action": "create", "starts": "2026-10-06T18:30", "zone": "UTC+02:00"})), &denver()).unwrap_err();
        assert!(zone.contains("not a named time zone"), "{zone}");
        assert!(store_arguments(&args(serde_json::json!({"action": "day", "at_zone": "Europe/London"})), &denver()).is_err());
    }

    #[test]
    fn a_day_asked_for_carries_the_zone_its_bounds_are_drawn_in() {
        let day = store_arguments(&args(serde_json::json!({"action": "day", "at": "2026-11-01T12:00"})), &denver()).unwrap();
        assert_eq!(day["at_zone"], "America/Denver");
        assert_eq!(day["at_offset_secs"], Value::from(-7 * 3600), "noon on the day the clocks go back is already on standard time");
    }

    #[test]
    fn only_the_schedule_actions_an_agent_needs_are_offered() {
        assert!(check_a_schedule_call(&serde_json::json!({"action": "snooze"})).unwrap_err().contains("not an action"));
        assert!(check_a_schedule_call(&serde_json::json!({})).unwrap_err().contains("`action` is required"));
        assert!(check_a_schedule_call(&serde_json::json!({"action": "next"})).is_ok());
    }

    #[test]
    fn a_reminder_is_for_the_operator_unless_the_agent_sets_one_for_itself() {
        let root = crate::storage::scratch::root().join(format!("schedule-remind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mine = keep_the_calendar_from_call(&root, &args(serde_json::json!({"action": "create", "title": "Check the build", "starts": "2030-01-01T18:00:00Z", "reminder_secs": 600, "remind": "agent"})), Some(("s_mine", "c1"))).unwrap();
        assert_eq!(mine["reminds"], "agent");
        let theirs = keep_the_calendar_from_call(&root, &args(serde_json::json!({"action": "create", "title": "Dentist", "starts": "2030-01-01T18:00:00Z", "reminder_secs": 600})), Some(("s_mine", "c2"))).unwrap();
        assert_eq!(theirs["reminds"], "operator", "a reminder with no `remind` is not the operator's");
        let roots = calendar_roots(&root);
        let store = crate::storage::schedule::Schedule::at(roots.get(crate::storage::stores::Store::Schedule), crate::storage::perms::Policy::default()).unwrap();
        assert_eq!(store.reminded_session(mine["id"].as_i64().unwrap()).unwrap().as_deref(), Some("s_mine"));
        assert_eq!(store.reminded_session(theirs["id"].as_i64().unwrap()).unwrap(), None);
        let unwoken = keep_the_calendar_from_call(&root, &args(serde_json::json!({"action": "create", "title": "No lead", "starts": "2030-01-01T18:00:00Z", "remind": "agent"})), Some(("s_mine", "c3"))).unwrap_err();
        assert!(unwoken.contains("needs `reminder_secs`"), "{unwoken}");
        let from_a_page = keep_the_calendar(&root, &args(serde_json::json!({"action": "create", "title": "Page", "starts": "2030-01-01T18:00:00Z", "reminder_secs": 60, "remind": "agent"}))).unwrap_err();
        assert!(from_a_page.contains("set by the agent's own Schedule call"), "{from_a_page}");
        let back = keep_the_calendar_from_call(&root, &args(serde_json::json!({"action": "update", "id": mine["id"], "remind": "operator"})), Some(("s_mine", "c4"))).unwrap();
        assert_eq!(back["reminds"], "operator");
        assert_eq!(store.reminded_session(mine["id"].as_i64().unwrap()).unwrap(), None, "an update to the operator kept waking the session");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_session_cannot_keep_waking_itself_with_reminders() {
        let root = crate::storage::scratch::root().join(format!("schedule-remind-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let at = |minutes: i64| jiff::Timestamp::now().checked_add(jiff::SignedDuration::from_mins(minutes)).unwrap().to_string();
        let set = |minutes: i64, call: &str| keep_the_calendar_from_call(&root, &args(serde_json::json!({"action": "create", "title": "Follow up", "starts": at(minutes), "reminder_secs": 60, "remind": "agent"})), Some(("s_capped", call)));
        let soon = set(3, "c0").unwrap_err();
        assert!(soon.contains("at least 5 minutes"), "a reminder that wakes the session at once was set: {soon}");
        for n in 0..10 {
            set(30 + n * 10, &format!("c{}", n + 1)).unwrap_or_else(|why| panic!("reminder {n} refused: {why}"));
        }
        let crowded = set(32, "c20").unwrap_err();
        assert!(crowded.contains("10 reminders") || crowded.contains("at least 5 minutes"), "{crowded}");
        let eleventh = set(500, "c21").unwrap_err();
        assert!(eleventh.contains("10 reminders"), "an eleventh reminder for the agent was set: {eleventh}");
        assert!(keep_the_calendar_from_call(&root, &args(serde_json::json!({"action": "create", "title": "For the operator", "starts": at(600), "reminder_secs": 60})), Some(("s_capped", "c22"))).is_ok(), "control: a reminder for the operator was refused");
        let operators = keep_the_calendar_from_call(&root, &args(serde_json::json!({"action": "create", "title": "Theirs", "starts": at(700), "reminder_secs": 60})), Some(("s_capped", "c23"))).unwrap();
        let converted = keep_the_calendar_from_call(&root, &args(serde_json::json!({"action": "update", "id": operators["id"], "remind": "agent"})), Some(("s_capped", "c24"))).unwrap_err();
        assert!(converted.contains("10 reminders"), "an update turned an eleventh event into a reminder for the agent: {converted}");
        let roots = calendar_roots(&root);
        let store = crate::storage::schedule::Schedule::at(roots.get(crate::storage::stores::Store::Schedule), crate::storage::perms::Policy::default()).unwrap();
        let first = store.all().unwrap().into_iter().find(|event| event.title == "Follow up").unwrap();
        let moved = keep_the_calendar_from_call(&root, &args(serde_json::json!({"action": "update", "id": first.id, "starts": at(2)})), None).unwrap_err();
        assert!(moved.contains("at least 5 minutes"), "an update moved an agent reminder to wake the session at once: {moved}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_agent_reminder_keeps_a_positive_lead_on_create_and_update() {
        let root = crate::storage::scratch::root().join(format!("schedule-positive-lead-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let at = jiff::Timestamp::now().checked_add(jiff::SignedDuration::from_hours(1)).unwrap().to_string();
        let call = |value: Value| keep_the_calendar_from_call(&root, &args(value), Some(("s_lead", "call")));
        let ordinary = call(serde_json::json!({"action":"create", "title":"Check", "starts":at})).unwrap();
        let id = ordinary["id"].as_i64().unwrap();
        let before = last_written(&root, id);
        let conversion = call(serde_json::json!({"action":"update", "id":id, "remind":"agent", "title":"Changed"})).unwrap_err();
        assert!(conversion.contains("needs `reminder_secs`"), "{conversion}");
        assert_eq!(last_written(&root, id), before);
        let store = the_store(&root).unwrap();
        assert_eq!(store.reminded_session(id).unwrap(), None);
        let zero_create = call(serde_json::json!({"action":"create", "title":"Zero", "starts":at, "reminder_secs":0, "remind":"agent"})).unwrap_err();
        assert!(zero_create.contains("at least 1 second"), "{zero_create}");
        assert_eq!(store.all().unwrap().len(), 1);
        call(serde_json::json!({"action":"update", "id":id, "remind":"agent", "reminder_secs":1})).unwrap();
        let before = last_written(&root, id);
        for lead in [Value::Null, Value::from(0)] {
            let why = call(serde_json::json!({"action":"update", "id":id, "reminder_secs":lead, "title":"Changed"})).unwrap_err();
            assert!(why.contains("reminder_secs"), "{why}");
            assert_eq!(last_written(&root, id), before);
            assert_eq!(store.reminded_session(id).unwrap().as_deref(), Some("s_lead"));
        }
        assert!(call(serde_json::json!({"action":"create", "title":"Operator", "starts":at, "reminder_secs":0})).is_ok());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_reminder_for_the_agent_wakes_it_once_and_does_not_repeat() {
        let root = crate::storage::scratch::root().join(format!("schedule-remind-repeat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let at = |minutes: i64| jiff::Timestamp::now().checked_add(jiff::SignedDuration::from_mins(minutes)).unwrap().to_string();
        let daily = keep_the_calendar_from_call(&root, &args(serde_json::json!({"action": "create", "title": "Every day", "starts": at(60), "reminder_secs": 60, "remind": "agent", "repeat": "daily"})), Some(("s_daily", "c1"))).unwrap_err();
        assert!(daily.contains("does not repeat"), "a reminder that wakes the agent every day was set: {daily}");
        let once = keep_the_calendar_from_call(&root, &args(serde_json::json!({"action": "create", "title": "Once", "starts": at(60), "reminder_secs": 60, "remind": "agent"})), Some(("s_daily", "c2"))).unwrap();
        let made_daily = keep_the_calendar_from_call(&root, &args(serde_json::json!({"action": "update", "id": once["id"], "repeat": "daily"})), Some(("s_daily", "c3"))).unwrap_err();
        assert!(made_daily.contains("does not repeat"), "an update made the agent's reminder repeat: {made_daily}");
        assert!(keep_the_calendar_from_call(&root, &args(serde_json::json!({"action": "create", "title": "The operator's", "starts": at(60), "reminder_secs": 60, "repeat": "daily"})), Some(("s_daily", "c4"))).is_ok(), "control: a repeating reminder for the operator was refused");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_agents_edit_of_the_operators_event_is_said_to_be_the_agents() {
        let root = crate::storage::scratch::root().join(format!("schedule-written-by-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let at = jiff::Timestamp::now().checked_add(jiff::SignedDuration::from_hours(2)).unwrap().to_string();
        let theirs = keep_the_calendar(&root, &args(serde_json::json!({"action": "create", "title": "Dentist", "starts": at}))).unwrap();
        let id = theirs["id"].clone();
        let read = || keep_the_calendar(&root, &args(serde_json::json!({"action": "get", "id": id}))).unwrap();
        assert_eq!(read()["written_by_session"], Value::Null, "the control failed: the operator's own event names a session");
        keep_the_calendar_from_call(&root, &args(serde_json::json!({"action": "update", "id": id, "title": "Dentist, moved"})), Some(("s_editor", "c1"))).unwrap();
        assert_eq!(read()["written_by_session"], serde_json::json!("s_editor"), "an agent's edit of the operator's event reads as the operator's");
        keep_the_calendar(&root, &args(serde_json::json!({"action": "update", "id": id, "title": "Dentist"}))).unwrap();
        assert_eq!(read()["written_by_session"], Value::Null, "the operator's own later edit still names the session");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_reminder_already_past_does_not_count_against_the_ten() {
        let root = crate::storage::scratch::root().join(format!("schedule-remind-past-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let roots = calendar_roots(&root);
        let store = crate::storage::schedule::Schedule::at(roots.get(crate::storage::stores::Store::Schedule), crate::storage::perms::Policy::default()).unwrap();
        let now = jiff::Timestamp::now().as_second();
        for n in 0..10 {
            let past = store.create(&crate::storage::schedule::Draft { title: format!("done {n}"), starts_at: now - 3600 - n, duration_secs: 60, repeat: "never".into(), reminder_secs: Some(60), ..Default::default() }).unwrap();
            store.remind_the_agent(past, Some("s_long")).unwrap();
        }
        assert!(store.agent_reminders_of("s_long", now).unwrap().is_empty(), "delivered one-off reminders still count");
        let at = jiff::Timestamp::now().checked_add(jiff::SignedDuration::from_hours(1)).unwrap().to_string();
        assert!(keep_the_calendar_from_call(&root, &args(serde_json::json!({"action": "create", "title": "Next", "starts": at, "reminder_secs": 60, "remind": "agent"})), Some(("s_long", "c1"))).is_ok(), "a long session can never set another reminder for itself");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_reminder_made_here_is_one_the_daemon_raises() {
        let root = crate::storage::scratch::root().join(format!("schedule-tool-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let made = keep_the_calendar(&root, &args(serde_json::json!({"action": "create", "title": "Bins out", "starts": "2030-01-01T18:00:00Z", "duration_secs": 600, "reminder_secs": 900}))).unwrap();
        let id = made["id"].as_i64().unwrap();
        let due = keep_the_calendar(&root, &args(serde_json::json!({"action": "reminders", "from": "2030-01-01T17:00:00Z", "to": "2030-01-01T18:00:00Z"}))).unwrap();
        let text = serde_json::to_string(&due).unwrap();
        assert!(text.contains("Bins out"), "{text}");
        assert!(text.contains(&id.to_string()), "{text}");
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod refusal_repair_gate {
    use super::*;

    #[test]
    fn does_schedule_name_the_configuration_failure_without_inventing_a_bad_limit() {
        let dir = crate::storage::scratch::root().join(format!("schedule-repair-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), "[unclosed").unwrap();
        let args = serde_json::json!({"action":"create","title":"probe","starts":100});
        let said = keep_the_calendar_from_call(&dir, args.as_object().unwrap(), Some(("s_probe", "c_probe"))).unwrap_err();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(said.contains("operator") && said.contains("resolute config check"), "{said}");
        assert!(!said.contains("repair `schedule.max_model_events`"), "{said}");
        assert!(action_of(serde_json::json!({"action":"list"}).as_object().unwrap()).is_ok());
    }

}
