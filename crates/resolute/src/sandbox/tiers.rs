#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    Comfort,
    Appliance,
    Safety,
}

impl Tier {
    pub const ALL: &'static [Tier] = &[Tier::Comfort, Tier::Appliance, Tier::Safety];

    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Comfort => "comfort",
            Tier::Appliance => "appliance",
            Tier::Safety => "safety",
        }
    }

    pub fn parse(raw: &str) -> Option<Tier> {
        match raw {
            "comfort" => Some(Tier::Comfort),
            "appliance" => Some(Tier::Appliance),
            "safety" => Some(Tier::Safety),
            _ => None,
        }
    }

    pub fn asks_every_time(self) -> bool {
        self >= Tier::Appliance
    }
}

#[derive(Clone, Debug, Default)]
pub struct Declared {
    pub device_server: bool,
    pub configured: Option<String>,
    pub plugin: Option<String>,
}

impl Declared {
    pub fn a_device(&self) -> bool {
        self.device_server || self.configured.is_some() || self.plugin.is_some()
    }

}

pub fn outside_declared_limits(schema: &serde_json::Value, args: &serde_json::Map<String, serde_json::Value>, unlimited_counts: bool) -> Option<String> {
    outside_value_limits(schema, &serde_json::Value::Object(args.clone()), unlimited_counts, "")
}

fn outside_value_limits(schema: &serde_json::Value, value: &serde_json::Value, unlimited_counts: bool, name: &str) -> Option<String> {
    if schema == &serde_json::Value::Bool(false) {
        return Some("The tool declares that these arguments are not allowed".to_string());
    }
    for key in [
        "$ref", "$dynamicRef", "allOf", "anyOf", "oneOf", "not", "if", "then", "else", "const", "multipleOf",
        "minItems", "maxItems", "uniqueItems", "contains", "minContains", "maxContains", "prefixItems",
        "additionalItems", "unevaluatedItems", "minProperties", "maxProperties",
        "unevaluatedProperties", "propertyNames", "patternProperties", "dependentSchemas", "dependentRequired",
        "dependencies",
    ] {
        if schema.get(key).is_some() {
            return Some(format!("The tool declares `{key}` limits that Resolute cannot check"));
        }
    }
    for key in ["enum", "required"] {
        if let Some(held) = schema.get(key)
            && (held.as_array().is_none() || (key == "required" && held.as_array().is_some_and(|items| items.iter().any(|item| !item.is_string()))))
        {
            return Some(format!("The tool declares an unreadable `{key}` limit"));
        }
    }
    for key in ["minLength", "maxLength"] {
        if schema.get(key).is_some_and(|bound| bound.as_u64().is_none()) {
            return Some(format!("The tool declares an unreadable `{key}` limit"));
        }
    }
    if schema.get("additionalProperties").is_some_and(|extra| !extra.is_boolean() && !extra.is_object()) {
        return Some("The tool declares an unreadable `additionalProperties` limit".to_string());
    }
    let pattern = match schema.get("pattern") {
        None => None,
        Some(raw) => match raw.as_str().and_then(|raw| regex::Regex::new(raw).ok()) {
            Some(pattern) => Some(pattern),
            None => return Some("The tool declares a `pattern` limit that Resolute cannot check".to_string()),
        },
    };
    for key in ["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum"] {
        if schema.get(key).is_some_and(|bound| !bound.is_number()) {
            return Some(format!("The tool declares an unreadable `{key}` limit"));
        }
    }
    if schema.get("type").is_some_and(|kind| !kind.as_str().is_some_and(|kind| matches!(kind, "number" | "integer" | "object" | "array" | "string" | "boolean" | "null")))
        || schema.get("items").is_some_and(serde_json::Value::is_array)
    {
        return Some("The tool declares input types that Resolute cannot check".to_string());
    }
    if let Some(allowed) = schema.get("enum").and_then(serde_json::Value::as_array)
        && !allowed.contains(value)
    {
        return Some(format!("`{name}` is {value}, which is not one of the values the tool declares"));
    }
    let unlimited_counts = unlimited_counts && schema.get("enum").and_then(serde_json::Value::as_array).is_none();
    let typed = schema.get("type").and_then(serde_json::Value::as_str);
    let wrong_type = match typed {
        Some("number") => !value.is_number(),
        Some("integer") => !value.as_f64().is_some_and(|number| number.fract() == 0.0),
        Some("object") => !value.is_object(),
        Some("array") => !value.is_array(),
        Some("string") => !value.is_string(),
        Some("boolean") => !value.is_boolean(),
        Some("null") => !value.is_null(),
        _ => false,
    };
    let numeric_limits = ["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum"].iter().any(|key| schema.get(key).is_some());
    if wrong_type || (numeric_limits && !value.is_number()) {
        return Some(format!("`{name}` is {value}, which is not the type the tool declares"));
    }
    if let Some(number) = value.as_f64() {
        let bound = |key: &str| schema.get(key).and_then(serde_json::Value::as_f64);
        let (least, most) = (bound("minimum"), bound("maximum"));
        let (exclusive_least, exclusive_most) = (bound("exclusiveMinimum"), bound("exclusiveMaximum"));
        if unlimited_counts && least.is_none() && most.is_none() && exclusive_least.is_none() && exclusive_most.is_none() && schema.get("enum").and_then(serde_json::Value::as_array).is_none() {
            return Some(format!("`{name}` is {value}, and the tool declares no limits for it"));
        }
        if least.is_some_and(|least| number < least) || most.is_some_and(|most| number > most) {
            return Some(format!(
                "`{name}` is {value}, outside the {} to {} the tool declares",
                least.map_or("no least".to_string(), |least| least.to_string()),
                most.map_or("no most".to_string(), |most| most.to_string())
            ));
        }
        if exclusive_least.is_some_and(|least| number <= least) || exclusive_most.is_some_and(|most| number >= most) {
            return Some(format!("`{name}` is {value}, outside the exclusive limits the tool declares"));
        }
    }
    if let Some(text) = value.as_str() {
        let length = text.chars().count() as u64;
        let bound = |key: &str| schema.get(key).and_then(serde_json::Value::as_u64);
        if bound("minLength").is_some_and(|least| length < least) || bound("maxLength").is_some_and(|most| length > most) {
            return Some(format!("`{name}` is {length} characters long, outside the lengths the tool declares"));
        }
        if pattern.as_ref().is_some_and(|pattern| !pattern.is_match(text)) {
            return Some(format!("`{name}` does not match the pattern the tool declares"));
        }
    }
    if let Some(fields) = value.as_object() {
        let properties = schema.get("properties").and_then(serde_json::Value::as_object);
        if let Some(extra) = fields.keys().find(|field| !properties.is_some_and(|properties| properties.contains_key(*field)))
            && schema.get("additionalProperties") == Some(&serde_json::Value::Bool(false)) {
                return Some(format!("`{extra}` is not an argument the tool declares"));
            }
        if let Some(required) = schema.get("required").and_then(serde_json::Value::as_array) {
            for field in required.iter().filter_map(serde_json::Value::as_str) {
                if !fields.contains_key(field) {
                    return Some(format!("`{field}` is required by the tool but was not supplied"));
                }
            }
        }
        let extras = schema.get("additionalProperties").filter(|extra| extra.is_object()).unwrap_or(&serde_json::Value::Null);
        for (field, value) in fields {
            let child = properties.and_then(|properties| properties.get(field)).unwrap_or(extras);
            let path = if name.is_empty() { field.clone() } else { format!("{name}.{field}") };
            if let Some(outside) = outside_value_limits(child, value, unlimited_counts, &path) {
                return Some(outside);
            }
        }
    }
    if let Some(items) = value.as_array() {
        for (index, value) in items.iter().enumerate() {
            let child = schema.get("items").unwrap_or(&serde_json::Value::Null);
            if let Some(outside) = outside_value_limits(child, value, unlimited_counts, &format!("{name}[{index}]")) {
                return Some(outside);
            }
        }
    }
    None
}

pub const SAFETY_QUESTIONS_PER_WINDOW: usize = 5;

pub const SAFETY_WINDOW: std::time::Duration = std::time::Duration::from_secs(600);

fn safety_asked() -> &'static std::sync::Mutex<std::collections::HashMap<String, Vec<std::time::Instant>>> {
    static ASKED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, Vec<std::time::Instant>>>> = std::sync::OnceLock::new();
    ASKED.get_or_init(Default::default)
}

pub fn a_safety_question_may_be_asked(session_id: &str) -> Result<(), String> {
    let mut asked = safety_asked().lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    asked.retain(|_, times| times.iter().any(|at| now.duration_since(*at) < SAFETY_WINDOW));
    let held = asked.entry(session_id.to_string()).or_default();
    held.retain(|at| now.duration_since(*at) < SAFETY_WINDOW);
    if held.len() >= SAFETY_QUESTIONS_PER_WINDOW {
        return Err(format!(
            "This session asked {SAFETY_QUESTIONS_PER_WINDOW} safety questions in ten minutes, so no more are \
             asked until ten minutes pass. That many in a row is a warning sign: look at what the session is \
             doing before answering another. The operator must review this session and wait for the ten-minute window to pass."
        ));
    }
    held.push(now);
    Ok(())
}

pub const DEVICE_WINDOW: std::time::Duration = std::time::Duration::from_secs(600);

pub const FREQUENCY_QUESTIONS_PER_WINDOW: usize = 5;

pub const DEVICE_COUNTS: &str = "device_frequency";

pub fn unasked_allowance(kind: &str) -> usize {
    match kind {
        "light" | "tv" | "voice assistant" => 30,
        "thermostat" | "lock" | "alarm" => 4,
        _ => 10,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum DeviceFrequency {
    Unasked,
    Ask(String),
    Refused(String),
}

#[derive(Default)]
struct DeviceCount {
    admitted: Vec<i64>,
    asked: Vec<i64>,
    reserved: Vec<i64>,
}

impl DeviceCount {
    fn from_its_file(bytes: &[u8]) -> Result<DeviceCount, String> {
        let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|why| why.to_string())?;
        let times = |key: &str| -> Result<Vec<i64>, String> {
            value.get(key).and_then(serde_json::Value::as_array).ok_or_else(|| format!("`{key}` is not a list"))?.iter().map(|at| at.as_i64().ok_or_else(|| format!("`{key}` holds a value that is not a time"))).collect()
        };
        let reserved = if value.get("reserved").is_some() { times("reserved")? } else { Vec::new() };
        Ok(DeviceCount { admitted: times("admitted")?, asked: times("asked")?, reserved })
    }

    fn bytes(&self) -> Vec<u8> {
        serde_json::json!({ "admitted": self.admitted, "asked": self.asked, "reserved": self.reserved }).to_string().into_bytes()
    }
}

fn device_count_file(root: &std::path::Path, record: &str) -> std::path::PathBuf {
    let key: String = record.to_ascii_lowercase().bytes().map(|byte| format!("{byte:02x}")).collect();
    root.join(DEVICE_COUNTS).join(format!("{key}.json"))
}

fn the_clock_now() -> Result<i64, String> {
    crate::events::clock::epoch_from_iso8601(&crate::events::clock::now_iso8601()).ok_or_else(|| "The clock could not be read, so a device call could not be counted. No physical action ran. The operator must repair the system clock.".to_string())
}

fn with_device_count<T>(root: &std::path::Path, record: &str, now: i64, change: impl FnOnce(&mut DeviceCount, i64) -> T) -> Result<T, String> {
    let path = device_count_file(root, record);
    let unread = |why: String| format!("The unasked-call count for {record} ({} in Resolute's data folder) could not be read or written: {why}. No physical action ran. The operator must move that file aside; its count then starts again from zero.", path.display());
    let held = crate::storage::lock::exclusive(&path);
    if !held.was_taken() {
        return Err(unread("it is busy or cannot be locked".to_string()));
    }
    let mut count: DeviceCount = match crate::storage::atomic::read_regular(&path) {
        Ok(bytes) => DeviceCount::from_its_file(&bytes).map_err(unread)?,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => DeviceCount::default(),
        Err(why) => return Err(unread(why.to_string())),
    };
    let window = DEVICE_WINDOW.as_secs() as i64;
    let ceiling = now.saturating_add(window);
    for at in count.admitted.iter_mut().chain(count.asked.iter_mut()).chain(count.reserved.iter_mut()) {
        if *at > ceiling {
            *at = now;
        }
    }
    let at = count.admitted.iter().chain(&count.asked).chain(&count.reserved).copied().max().unwrap_or(now).max(now).min(ceiling);
    count.admitted.retain(|then| at.saturating_sub(*then) < window);
    count.asked.retain(|then| at.saturating_sub(*then) < window);
    count.reserved.retain(|then| at.saturating_sub(*then) < window);
    let said = change(&mut count, at);
    crate::storage::atomic::write_replace(&path, &count.bytes(), Default::default(), crate::storage::perms::Class::Data).map_err(|why| unread(why.to_string()))?;
    Ok(said)
}

pub fn a_low_device_call_past_its_allowance(root: &std::path::Path, record: &str, kind: &str, woken: bool) -> DeviceFrequency {
    match the_clock_now() {
        Ok(now) => a_low_device_call_past_its_allowance_at(root, record, kind, woken, now),
        Err(why) => DeviceFrequency::Refused(why),
    }
}

fn a_low_device_call_past_its_allowance_at(root: &std::path::Path, record: &str, kind: &str, woken: bool, now: i64) -> DeviceFrequency {
    let allowance = unasked_allowance(kind);
    let judged = with_device_count(root, record, now, |count, at| {
        let acted = count.admitted.len();
        let in_flight = match count.reserved.len() { 0 => String::new(), more => format!(", with {more} more cleared to act and not yet finished") };
        if acted + count.reserved.len() < allowance {
            count.reserved.push(at);
            return DeviceFrequency::Unasked;
        }
        if woken {
            return DeviceFrequency::Refused(format!("{record} was acted on {acted} times in 10 minutes{in_flight}; a device-woken session cannot go past its unasked allowance. Start a session directly to act on it again."));
        }
        if count.asked.len() >= FREQUENCY_QUESTIONS_PER_WINDOW {
            return DeviceFrequency::Refused(format!(
                "{record} was acted on {acted} times in 10 minutes{in_flight} and was asked about {} times past its unasked allowance of {allowance}, so calls to it are refused without asking until that 10-minute window drains. That many in a row is a warning sign: the operator must look at what the session is doing; the window clears by itself.",
                count.asked.len()
            ));
        }
        count.asked.push(at);
        DeviceFrequency::Ask(format!("{record} was acted on {acted} times in 10 minutes{in_flight}, the most a {} runs without asking, so this call asks.", if kind.is_empty() { "device" } else { kind }))
    });
    judged.unwrap_or_else(DeviceFrequency::Refused)
}

#[cfg(test)]
thread_local! { static THE_NEXT_ADMISSION_FAILS_IN_THIS_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

pub fn a_low_device_call_admitted(root: &std::path::Path, record: &str) -> Result<(), String> {
    #[cfg(test)]
    if THE_NEXT_ADMISSION_FAILS_IN_THIS_TEST.with(|fails| fails.replace(false)) { return Err("the fixture's count file could not be written".to_string()); }
    a_low_device_call_admitted_at(root, record, the_clock_now()?)
}

fn a_low_device_call_admitted_at(root: &std::path::Path, record: &str, now: i64) -> Result<(), String> {
    with_device_count(root, record, now, |count, at| {
        if !count.reserved.is_empty() { count.reserved.remove(0); }
        count.admitted.push(at);
    })
}

fn a_low_device_call_not_admitted_at(root: &std::path::Path, record: &str, now: i64) -> Result<(), String> {
    with_device_count(root, record, now, |count, _| { if !count.reserved.is_empty() { count.reserved.remove(0); } })
}

pub struct ReservedDeviceCall { root: std::path::PathBuf, record: String, settled: bool }

impl ReservedDeviceCall {
    pub fn for_record(root: &std::path::Path, record: &str) -> ReservedDeviceCall {
        ReservedDeviceCall { root: root.to_path_buf(), record: record.to_string(), settled: false }
    }

    pub fn settle_as_admitted(mut self) -> Result<(), String> {
        let said = a_low_device_call_admitted(&self.root, &self.record);
        self.settled = said.is_ok();
        said
    }
}

impl Drop for ReservedDeviceCall {
    fn drop(&mut self) {
        if !self.settled && let Ok(now) = the_clock_now() {
            let _ = a_low_device_call_not_admitted_at(&self.root, &self.record, now);
        }
    }
}

pub const HARDWARE_WAKE: &str = "external_event";

pub fn what_started_it(wake_reason: Option<&str>) -> String {
    match wake_reason {
        Some(HARDWARE_WAKE) => "a device woke this session; no person asked for it".to_string(),
        Some("platform_message") => "a chat message started this session".to_string(),
        Some("cron_fired") => "a schedule started this session".to_string(),
        Some("agent_message") => "another agent's message started this session".to_string(),
        Some("task_assigned") => "a task assigned to the agent started this session".to_string(),
        Some("hook_fired") => "a hook started this session".to_string(),
        Some("skill_triggered") => "a skill's trigger started this session".to_string(),
        Some(other) => format!("this session was started by `{other}`"),
        None => "a person working in this session".to_string(),
    }
}

pub fn a_safety_call_refused(started_by: Option<&str>, session_id: &str) -> Option<String> {
    match started_by {
        Some(HARDWARE_WAKE) => Some(NEVER_FROM_A_HARDWARE_WAKE.to_string()),
        _ => a_safety_question_may_be_asked(session_id).err(),
    }
}

pub const NEVER_FROM_A_HARDWARE_WAKE: &str = "A safety device is never acted on in a session a device woke: \
     the operator must start a session directly to act on it. The call was refused and nothing was asked.";

#[cfg(test)]
mod tests {

    #[test]
    fn a_session_with_no_recent_safety_question_is_not_kept() {
        let quiet = format!("s_quiet_{}", std::process::id());
        super::a_safety_question_may_be_asked(&quiet).unwrap();
        if let Some(times) = super::safety_asked().lock().unwrap().get_mut(&quiet) {
            for at in times.iter_mut() {
                *at = std::time::Instant::now().checked_sub(super::SAFETY_WINDOW * 2).unwrap_or(*at);
            }
        }
        super::a_safety_question_may_be_asked(&format!("s_next_{}", std::process::id())).unwrap();
        assert!(!super::safety_asked().lock().unwrap().contains_key(&quiet), "a session with no safety question in the window was kept for ever");
    }

    #[test]
    fn a_session_a_device_woke_never_acts_on_a_safety_device() {
        let session = format!("s_woken_{}", std::process::id());
        assert_eq!(super::a_safety_call_refused(Some(super::HARDWARE_WAKE), &session).as_deref(), Some(super::NEVER_FROM_A_HARDWARE_WAKE));
        assert_eq!(super::a_safety_call_refused(None, &session), None, "the control: a session a person started was refused");
        assert_eq!(super::a_safety_call_refused(Some("platform_message"), &format!("{session}_chat")), None);
        assert_eq!(super::what_started_it(Some(super::HARDWARE_WAKE)), "a device woke this session; no person asked for it");
    }

    #[test]
    fn a_burst_of_safety_questions_is_refused_and_says_why() {
        let session = format!("s_burst_{}", std::process::id());
        for _ in 0..super::SAFETY_QUESTIONS_PER_WINDOW {
            assert_eq!(super::a_safety_question_may_be_asked(&session), Ok(()));
        }
        let refused = super::a_safety_question_may_be_asked(&session).unwrap_err();
        assert!(refused.contains("warning sign"), "{refused}");
        assert_eq!(super::a_safety_question_may_be_asked(&format!("{session}_other")), Ok(()), "another session's burst refused this one");
    }

    use super::*;

    #[test]
    fn a_value_outside_what_the_tool_declares_is_named() {
        let schema = serde_json::json!({"properties": {
            "celsius": {"type": "number", "minimum": 10, "maximum": 28},
            "mode": {"enum": ["heat", "cool"]},
            "label": {"type": "string"},
            "minutes": {"type": "integer"}
        }});
        let args = |value: serde_json::Value| value.as_object().unwrap().clone();
        assert_eq!(outside_declared_limits(&schema, &args(serde_json::json!({"celsius": 21, "mode": "heat", "label": "living room"})), true), None, "values inside the limits were called outside");
        assert!(outside_declared_limits(&schema, &args(serde_json::json!({"celsius": 30})), true).is_some_and(|said| said.contains("outside the 10 to 28")));
        assert!(outside_declared_limits(&schema, &args(serde_json::json!({"celsius": 9.5})), true).is_some());
        assert!(outside_declared_limits(&schema, &args(serde_json::json!({"mode": "fan"})), true).is_some_and(|said| said.contains("not one of")));
        assert!(outside_declared_limits(&schema, &args(serde_json::json!({"minutes": 600})), true).is_some_and(|said| said.contains("declares no limits")));
        assert!(outside_declared_limits(&serde_json::json!({}), &args(serde_json::json!({"celsius": 21})), true).is_some(), "a number with no schema at all passed as inside its limits");
        assert_eq!(outside_declared_limits(&schema, &args(serde_json::json!({"minutes": 600})), false), None, "a comfort tool's undeclared number counted as outside");
        assert!(outside_declared_limits(&schema, &args(serde_json::json!({"celsius": 30})), false).is_some(), "a value outside declared limits passed on a comfort tool");
    }
}

pub fn a_safety_call_refused_with_history(started_by: Option<&str>, session_id: &str, events: &[crate::events::Event]) -> Option<String> {
 let at = crate::events::clock::epoch_from_iso8601(&crate::events::clock::now_iso8601()).unwrap_or(0);
 a_safety_call_refused_from_history_at(started_by,session_id,events,at)
}
fn a_safety_call_refused_from_history_at(started_by: Option<&str>, session_id: &str, events: &[crate::events::Event], at: i64) -> Option<String> {
    if started_by == Some(HARDWARE_WAKE) { return Some(NEVER_FROM_A_HARDWARE_WAKE.to_string()); }
    let mut clock = at;
    let mut elapsed = 0i64;
    let mut asked = 0;
    for event in events.iter().rev() {
        let Some(timestamp) = crate::events::clock::epoch_from_iso8601(&event.ts) else { continue };
        elapsed = elapsed.saturating_add(clock.saturating_sub(timestamp).max(0));
        clock = timestamp;
        if elapsed >= SAFETY_WINDOW.as_secs() as i64 { break; }
        if event.event_type == "perm_request" && event.payload.get("classifier_layer").and_then(serde_json::Value::as_str) == Some("safety") { asked += 1; }
    }
    if asked >= SAFETY_QUESTIONS_PER_WINDOW {
        return Some(format!("This session asked {SAFETY_QUESTIONS_PER_WINDOW} safety questions in ten minutes, so no more are asked until ten minutes pass. Inspect its recorded questions before answering another."));
    }
    a_safety_call_refused(started_by,session_id)
}

#[cfg(test)]
mod durable_values {
 use super::*;
 #[test]
 fn a_reopened_session_keeps_its_safety_question_allowance_after_a_clock_step_back() {
  let root=crate::storage::scratch::root().join(format!("safety-history-{}",crate::session::live::new_id()));
  let layout=crate::storage::Layout::at(&root);
  let id=crate::session::live::new_id();
  let mut log=crate::events::log::EventLog::open(&layout,&id,crate::storage::perms::Policy::default(),4096).unwrap();
  for n in 0..SAFETY_QUESTIONS_PER_WINDOW {
   let payload=serde_json::json!({"tool":"mcp__valve__set","call_id":format!("call-{n}"),"action_class":"write","classifier_layer":"safety","args_summary":"turn valve","sandbox":{}});
   log.append(crate::events::Event::new(0,crate::events::clock::iso8601(10_000),&id,"perm_request",payload.as_object().unwrap().clone())).unwrap();
  }
  drop(log);
  safety_asked().lock().unwrap().remove(&id);
  let reopened=crate::events::log::EventLog::open(&layout,&id,crate::storage::perms::Policy::default(),4096).unwrap();
  let events=reopened.read_all().unwrap();
  let same=a_safety_call_refused_from_history_at(None,&id,&events,10_001);
  safety_asked().lock().unwrap().remove(&id);
  let retreated=a_safety_call_refused_from_history_at(None,&id,&events,9_000);
  std::fs::remove_dir_all(root).unwrap();
  assert!(same.is_some(),"a reopened session got five more safety questions");
  assert!(retreated.is_some(),"a clock rollback reset the safety allowance");
 }
}

pub(crate) fn a_safety_call_refused_for_session(layout: &crate::storage::Layout, id: &str, events: &[crate::events::Event]) -> Option<String> {
    let origin = match crate::session::origin::recorded_origin(layout, id) {
        Ok(origin) => origin,
        Err(why) => return Some(why.to_string()),
    };
    if let Err(why) = crate::session::origin::charge_safety_roots(layout, &origin) { return Some(why.to_string()); }
    for root in &origin.roots {
        if let Some(why) = a_safety_call_refused_with_history(None, root, if root == id { events } else { &[] }) { return Some(why); }
    }
    None
}

#[cfg(test)]
mod device_frequency {
    use super::*;

    fn scratch_root(tag: &str) -> std::path::PathBuf {
        let root = crate::storage::scratch::root().join(format!("device-frequency-{tag}-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn acted(root: &std::path::Path, record: &str, kind: &str, woken: bool, times: usize, from: i64) -> Vec<DeviceFrequency> {
        (0..times)
            .map(|n| {
                let now = from + n as i64;
                let judged = a_low_device_call_past_its_allowance_at(root, record, kind, woken, now);
                if !matches!(judged, DeviceFrequency::Refused(_)) {
                    a_low_device_call_admitted_at(root, record, now).unwrap();
                }
                judged
            })
            .collect()
    }

    #[test]
    fn the_refusal_after_too_many_questions_counts_calls_still_in_flight() {
        let root = scratch_root("questions-in-flight");
        let allowance = unasked_allowance("thermostat");
        let _ = acted(&root, "Attic thermostat", "thermostat", false, allowance - 1, 10_000);
        let reserved = a_low_device_call_past_its_allowance_at(&root, "Attic thermostat", "thermostat", false, 10_010);
        let asked: Vec<DeviceFrequency> = (0..FREQUENCY_QUESTIONS_PER_WINDOW).map(|n| a_low_device_call_past_its_allowance_at(&root, "Attic thermostat", "thermostat", false, 10_011 + n as i64)).collect();
        let refused = a_low_device_call_past_its_allowance_at(&root, "Attic thermostat", "thermostat", false, 10_100);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(reserved == DeviceFrequency::Unasked && asked.iter().all(|judged| matches!(judged, DeviceFrequency::Ask(_))), "the control failed: the reservation or the questions did not happen as set up: {reserved:?} {asked:?}");
        assert!(matches!(&refused, DeviceFrequency::Refused(why) if why.contains(&format!("acted on {} times in 10 minutes, with 1 more cleared to act and not yet finished and was asked about", allowance - 1))), "the refusal after too many questions gave a count that does not add up to the allowance, because it left out the call still in flight: {refused:?}");
    }

    #[test]
    fn a_reserved_call_whose_admission_cannot_be_written_gives_its_count_back() {
        let root = scratch_root("failed-admission");
        let allowance = unasked_allowance("lock");
        for _ in 0..allowance - 1 {
            let _ = a_low_device_call_past_its_allowance(&root, "Back lock", "lock", false);
            ReservedDeviceCall::for_record(&root, "Back lock").settle_as_admitted().unwrap();
        }
        let checked = a_low_device_call_past_its_allowance(&root, "Back lock", "lock", false);
        THE_NEXT_ADMISSION_FAILS_IN_THIS_TEST.with(|fails| fails.set(true));
        let failed = ReservedDeviceCall::for_record(&root, "Back lock").settle_as_admitted();
        let after = a_low_device_call_past_its_allowance(&root, "Back lock", "lock", false);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(checked == DeviceFrequency::Unasked && failed.is_err(), "the control failed: the check asked, or the planted admission failure did not happen: {checked:?} {failed:?}");
        assert_eq!(after, DeviceFrequency::Unasked, "a call whose admission could not be written, so it was refused and never ran, still counted toward the allowance");
    }

    #[test]
    fn a_reserved_call_that_is_refused_before_it_acts_gives_its_count_back() {
        let root = scratch_root("refused-guard");
        let allowance = unasked_allowance("alarm");
        let mut before = Vec::new();
        for _ in 0..allowance - 1 {
            before.push(a_low_device_call_past_its_allowance(&root, "Side alarm", "alarm", false));
            ReservedDeviceCall::for_record(&root, "Side alarm").settle_as_admitted().unwrap();
        }
        let checked = a_low_device_call_past_its_allowance(&root, "Side alarm", "alarm", false);
        drop(ReservedDeviceCall::for_record(&root, "Side alarm"));
        let after = a_low_device_call_past_its_allowance(&root, "Side alarm", "alarm", false);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(before.iter().chain([&checked]).all(|judged| *judged == DeviceFrequency::Unasked), "the control failed: an alarm asked inside its allowance: {before:?} {checked:?}");
        assert_eq!(after, DeviceFrequency::Unasked, "a call that passed the check and was then refused, so its reservation was dropped without an admission, still counted toward the allowance");
    }

    #[test]
    fn calls_checked_together_from_two_sessions_never_run_past_the_allowance_unasked() {
        let root = scratch_root("together");
        let allowance = unasked_allowance("thermostat");
        let before = acted(&root, "Hall thermostat", "thermostat", false, allowance - 1, 10_000);
        let first = a_low_device_call_past_its_allowance_at(&root, "Hall thermostat", "thermostat", false, 10_010);
        let second = a_low_device_call_past_its_allowance_at(&root, "Hall thermostat", "thermostat", false, 10_010);
        a_low_device_call_admitted_at(&root, "Hall thermostat", 10_011).unwrap();
        let after_one_admitted = a_low_device_call_past_its_allowance_at(&root, "Hall thermostat", "thermostat", false, 10_012);
        let twice = scratch_root("together-twice");
        let _ = acted(&twice, "Den thermostat", "thermostat", false, allowance - 2, 10_000);
        let checked = a_low_device_call_past_its_allowance_at(&twice, "Den thermostat", "thermostat", false, 10_010);
        a_low_device_call_admitted_at(&twice, "Den thermostat", 10_011).unwrap();
        let after_an_admission = a_low_device_call_past_its_allowance_at(&twice, "Den thermostat", "thermostat", false, 10_012);
        let refused = scratch_root("together-refused");
        let _ = acted(&refused, "Front lock", "lock", false, allowance - 1, 10_000);
        let reserved_then_refused = a_low_device_call_past_its_allowance_at(&refused, "Front lock", "lock", false, 10_010);
        a_low_device_call_not_admitted_at(&refused, "Front lock", 10_011).unwrap();
        let after_a_refusal = a_low_device_call_past_its_allowance_at(&refused, "Front lock", "lock", false, 10_012);
        let said = a_low_device_call_past_its_allowance_at(&refused, "Front lock", "lock", false, 10_013);
        std::fs::remove_dir_all(&twice).unwrap();
        std::fs::remove_dir_all(&refused).unwrap();
        assert!(checked == DeviceFrequency::Unasked && after_an_admission == DeviceFrequency::Unasked, "an admitted call was counted twice, once as its reservation and once as admitted: {checked:?} then {after_an_admission:?}");
        assert!(reserved_then_refused == DeviceFrequency::Unasked && after_a_refusal == DeviceFrequency::Unasked, "a call refused after it passed the check still counted toward the allowance: {after_a_refusal:?}");
        assert!(matches!(&said, DeviceFrequency::Ask(why) if why.contains(&format!("acted on {} times in 10 minutes, with 1 more cleared to act and not yet finished, the most", allowance - 1))), "the question counted a call that is reserved but has not acted, or did not say one more is in flight: {said:?}");
        let other = scratch_root("together-control");
        let sequential = acted(&other, "Porch lamp", "light", false, 31, 10_000);
        std::fs::remove_dir_all(&root).unwrap();
        std::fs::remove_dir_all(&other).unwrap();
        assert!(before.iter().all(|judged| *judged == DeviceFrequency::Unasked) && first == DeviceFrequency::Unasked, "the control failed: a thermostat asked inside its allowance: {before:?} {first:?}");
        assert!(sequential[..30].iter().all(|judged| *judged == DeviceFrequency::Unasked) && matches!(sequential[30], DeviceFrequency::Ask(_)), "the control failed: checking and admitting one call at a time no longer gives a light thirty unasked calls: {sequential:?}");
        assert!(matches!(second, DeviceFrequency::Ask(_)), "a second call checked before the first was admitted ran past the allowance of {allowance} unasked: {second:?}");
        assert!(matches!(after_one_admitted, DeviceFrequency::Ask(_)), "admitting a reserved call counted it twice or not at all: {after_one_admitted:?}");
    }

    #[test]
    fn the_unasked_allowance_follows_the_device_type() {
        for (kind, allowance) in [("light", 30), ("tv", 30), ("voice assistant", 30), ("thermostat", 4), ("lock", 4), ("alarm", 4), ("kettle", 10)] {
            assert_eq!(unasked_allowance(kind), allowance, "{kind}");
        }
    }

    #[test]
    fn a_light_runs_thirty_times_unasked_and_asks_on_the_thirty_first() {
        let root = scratch_root("light");
        let said = acted(&root, "Living room lamp", "light", false, 31, 10_000);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(said[..30].iter().all(|judged| *judged == DeviceFrequency::Unasked), "a light asked inside its allowance of 30: {said:?}");
        assert!(matches!(&said[30], DeviceFrequency::Ask(why) if why.contains("Living room lamp was acted on 30 times in 10 minutes")), "the 31st light call did not ask: {:?}", said[30]);
    }

    #[test]
    fn a_thermostat_asks_on_the_fifth_call_and_a_device_woken_fifth_is_refused_with_the_count() {
        let root = scratch_root("thermostat");
        let said = acted(&root, "Hall thermostat", "thermostat", false, 5, 10_000);
        assert!(said[..4].iter().all(|judged| *judged == DeviceFrequency::Unasked), "{said:?}");
        assert!(matches!(&said[4], DeviceFrequency::Ask(_)), "the 5th thermostat call did not ask: {said:?}");
        let woken_root = scratch_root("thermostat-woken");
        let woken = acted(&woken_root, "Hall thermostat", "thermostat", true, 5, 10_000);
        std::fs::remove_dir_all(&root).unwrap();
        std::fs::remove_dir_all(&woken_root).unwrap();
        assert_eq!(
            woken[4],
            DeviceFrequency::Refused("Hall thermostat was acted on 4 times in 10 minutes; a device-woken session cannot go past its unasked allowance. Start a session directly to act on it again.".into()),
            "a device-woken session went past the thermostat's allowance or was refused for another reason"
        );
        assert!(!woken[4].eq(&DeviceFrequency::Refused(NEVER_FROM_A_HARDWARE_WAKE.into())));
    }

    #[test]
    fn the_sixth_frequency_question_is_refused_unasked_and_names_the_record_and_count() {
        let root = scratch_root("questions");
        let said = acted(&root, "Living room lamp", "light", false, 36, 10_000);
        let after = a_low_device_call_past_its_allowance_at(&root, "living ROOM lamp", "light", false, 10_100);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(said[30..35].iter().filter(|judged| matches!(judged, DeviceFrequency::Ask(_))).count(), 5, "{said:?}");
        assert!(matches!(&said[35], DeviceFrequency::Refused(why) if why.contains("Living room lamp was acted on 35 times") && why.contains("asked about 5 times")), "the 6th frequency question was not refused unasked: {:?}", said[35]);
        assert!(matches!(after, DeviceFrequency::Refused(_)), "the same record under another case was counted apart: {after:?}");
    }

    #[test]
    fn the_count_drains_with_its_window_and_survives_a_clock_step_back() {
        let root = scratch_root("window");
        let said = acted(&root, "Hall thermostat", "thermostat", false, 4, 10_000);
        let stepped_back = a_low_device_call_past_its_allowance_at(&root, "Hall thermostat", "thermostat", false, 9_000);
        let drained = a_low_device_call_past_its_allowance_at(&root, "Hall thermostat", "thermostat", false, 10_000 + DEVICE_WINDOW.as_secs() as i64 + 5);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(said.iter().all(|judged| *judged == DeviceFrequency::Unasked), "{said:?}");
        assert!(matches!(stepped_back, DeviceFrequency::Ask(_)), "a clock stepped back reset the thermostat's count: {stepped_back:?}");
        assert_eq!(drained, DeviceFrequency::Unasked, "the count did not drain after its 10-minute window");
    }

    #[test]
    fn a_damaged_count_refuses_and_names_the_repair() {
        let root = scratch_root("damaged");
        let file = device_count_file(&root, "Hall thermostat");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "broken").unwrap();
        let judged = a_low_device_call_past_its_allowance_at(&root, "Hall thermostat", "thermostat", false, 10_000);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(matches!(&judged, DeviceFrequency::Refused(why) if why.contains("No physical action ran") && why.contains("move that file aside")), "{judged:?}");
    }
}
