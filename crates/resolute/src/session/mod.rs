pub mod chosen;
pub mod copies;
pub mod describe;
pub mod detached;
pub mod history;
pub(crate) mod idle;
pub mod live;
pub(crate) mod origin;
pub mod reading;
pub(crate) mod provider_replay;
pub mod sent;
pub mod spawn;
pub mod state;
pub mod subagent;
pub mod turn;

use serde_json::{Map, Value};

use crate::events::Event;
use crate::storage::perms::{Class, Policy};
use crate::storage::{Layout, atomic};
pub use state::{Reason, State, TransitionError, transition};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meta {
    pub session_id: String,
    pub state: State,
    pub project_path: String,
    pub model_id: String,
    pub parent_session: Option<String>,
    pub last_seq: u64,
    pub log_version: u32,
    pub min_reader: u32,
}

pub const SESSION_LOG_VERSION: u32 = 1;

impl Meta {
    pub fn to_json(&self) -> String {
        let mut out = Map::new();
        out.insert("session_id".into(), Value::from(self.session_id.clone()));
        out.insert("state".into(), Value::from(self.state.as_str()));
        out.insert(
            "project_path".into(),
            Value::from(self.project_path.clone()),
        );
        out.insert("model_id".into(), Value::from(self.model_id.clone()));
        if let Some(parent) = &self.parent_session {
            out.insert("parent_session".into(), Value::from(parent.clone()));
        }
        out.insert("last_seq".into(), Value::from(self.last_seq));
        out.insert("log_version".into(), Value::from(self.log_version));
        out.insert("min_reader".into(), Value::from(self.min_reader));
        Value::Object(out).to_string()
    }

    pub fn from_json(raw: &str) -> Option<Meta> {
        let value: Value = serde_json::from_str(raw).ok()?;
        let obj = value.as_object()?;
        Some(Meta {
            session_id: obj.get("session_id")?.as_str()?.to_string(),
            state: State::parse(obj.get("state")?.as_str()?)?,
            project_path: obj.get("project_path")?.as_str()?.to_string(),
            model_id: obj.get("model_id")?.as_str()?.to_string(),
            parent_session: obj
                .get("parent_session")
                .and_then(Value::as_str)
                .map(str::to_string),
            last_seq: obj.get("last_seq")?.as_u64()?,
            log_version: u32::try_from(obj.get("log_version")?.as_u64()?).ok()?,
            min_reader: u32::try_from(obj.get("min_reader").unwrap_or(obj.get("log_version")?).as_u64()?).ok()?,
        })
    }

    pub fn write(&self, layout: &Layout, policy: Policy) -> std::io::Result<()> {
        atomic::write_replace(
            &layout.session_meta(&self.session_id),
            self.to_json().as_bytes(),
            policy,
            Class::Data,
        )
    }

    pub fn read(layout: &Layout, session_id: &str) -> Option<Meta> {
        let raw = crate::storage::atomic::read_regular_text(layout.session_meta(session_id)).ok()?;
        Meta::from_json(&raw)
    }

    pub fn read_logged(layout: &Layout, session_id: &str) -> Option<Meta> {
        Self::check_file_format(layout, session_id).ok()?;
        Self::as_the_log_has_it(layout, session_id).or_else(|| Self::read(layout, session_id))
    }

    fn as_the_log_has_it(layout: &Layout, session_id: &str) -> Option<Meta> {
        let reading = reading::of_session(layout, session_id).ok()?;
        if !reading.is_whole() { return None; }
        let start = reading.events.first().filter(|event| event.event_type == "session_start")?;
        let text = |key| start.payload.get(key).and_then(Value::as_str).map(str::to_string);
        let recorded_project = text("project_path")?;
        let cached = Self::read(layout, session_id);
        let project_path = cached.as_ref().filter(|meta| {
            crate::sandbox::redaction::Redactor::new().redact(&meta.project_path).0 == recorded_project
        }).map_or(recorded_project.clone(), |meta| meta.project_path.clone());
        Some(Meta {
            session_id: session_id.to_string(),
            state: replay_state(&reading.events)?,
            project_path,
            model_id: text("model_id")?,
            parent_session: text("parent_session"),
            last_seq: reading.events.last()?.seq,
            log_version: cached.as_ref().map_or(SESSION_LOG_VERSION, |meta| meta.log_version),
            min_reader: cached.map_or(SESSION_LOG_VERSION, |meta| meta.min_reader),
        })
    }

    pub fn check_file_format(layout: &Layout, session_id: &str) -> Result<(), String> {
        let path = layout.session_meta(session_id);
        let raw = match crate::storage::atomic::read_regular_text(&path) {
            Ok(raw) => raw,
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(why) => return Err(format!("{} cannot be read: {why}. Fix its permissions before resuming this session.", path.display())),
        };
        let meta = Self::from_json(&raw).ok_or_else(|| format!("{} is not current session metadata with explicit log_version and last_seq fields. Back up and move this session directory aside, then start a new session. Nothing was converted.", path.display()))?;
        meta.compatible()
    }

    pub fn written_by_a_newer_binary(layout: &Layout, session_id: &str) -> Option<String> {
        let raw = crate::storage::atomic::read_regular_text(layout.session_meta(session_id)).ok()?;
        let value = serde_json::from_str::<Value>(&raw).ok()?;
        let (writer, oldest) = Self::reader_versions(&value)?;
        (oldest > SESSION_LOG_VERSION as u64).then(|| crate::update::compat::Store::SessionLog.too_new_message(u32::try_from(writer).unwrap_or(u32::MAX), SESSION_LOG_VERSION))
    }

    pub(crate) fn reader_versions(value: &Value) -> Option<(u64, u64)> {
        let writer = value.get("log_version")?.as_u64()?;
        let oldest = value.get("min_reader").and_then(Value::as_u64).filter(|oldest| *oldest > 0 && *oldest <= writer).unwrap_or(writer);
        Some((writer, oldest))
    }

    pub fn compatible(&self) -> Result<(), String> {
        if self.log_version == 0 { return crate::update::compat::gate(crate::update::compat::Store::SessionLog, 0, SESSION_LOG_VERSION).map(|_| ()); }
        if self.min_reader == 0 || self.min_reader > self.log_version { return Err("The session log has an invalid oldest reader version. Restore this session from backup; nothing was converted.".into()); }
        if self.min_reader > SESSION_LOG_VERSION {
            return Err(crate::update::compat::Store::SessionLog.too_new_message(self.log_version, SESSION_LOG_VERSION));
        }
        Ok(())
    }
}

pub fn replay_state(events: &[Event]) -> Option<State> {
    let mut current = None;
    for event in events {
        match event.event_type.as_str() {
            "session_start" => current = Some(State::Created),
            "session_state_change" => {
                if let Some(to) = event
                    .payload
                    .get("to_state")
                    .and_then(Value::as_str)
                    .and_then(State::parse)
                {
                    current = Some(to);
                }
            }
            "session_end" => {
                if let Some(final_state) = event
                    .payload
                    .get("final_state")
                    .and_then(Value::as_str)
                    .and_then(State::parse)
                    .filter(|state| state.is_terminal())
                {
                    current = Some(final_state);
                }
            }
            _ => {}
        }
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(seq: u64, event_type: &str, payload: Value) -> Event {
        Event::new(
            seq,
            crate::events::clock::iso8601(1_000_000_000),
            "s_test",
            event_type,
            payload.as_object().cloned().unwrap(),
        )
    }

    fn change(seq: u64, from: State, to: State, reason: Reason) -> Event {
        event(
            seq,
            "session_state_change",
            json!({
                "from_state": from.as_str(),
                "to_state": to.as_str(),
                "reason": reason.as_str()
            }),
        )
    }

    fn start(seq: u64) -> Event {
        event(
            seq,
            "session_start",
            json!({
                "project_path": "/p", "model_id": "m",
                "config_snapshot": {}, "pid": 1
            }),
        )
    }

    fn meta(state: State) -> Meta {
        Meta {
            session_id: "s_test".into(),
            state,
            project_path: "/p".into(),
            model_id: "m".into(),
            parent_session: None,
            last_seq: 0,
            log_version: SESSION_LOG_VERSION,
            min_reader: SESSION_LOG_VERSION,
        }
    }

    #[test]
    fn a_newer_session_writer_with_a_known_reader_floor_is_readable() {
        let mut raw: Value = serde_json::from_str(&meta(State::Running).to_json()).unwrap();
        raw["log_version"] = Value::from(SESSION_LOG_VERSION + 1);
        raw["min_reader"] = Value::from(SESSION_LOG_VERSION);
        let compatible = Meta::from_json(&raw.to_string()).unwrap();
        compatible.compatible().expect("an additive session log was refused");
        let written: Value = serde_json::from_str(&compatible.to_json()).unwrap();
        assert_eq!(written["log_version"], SESSION_LOG_VERSION + 1);
        assert_eq!(written["min_reader"], SESSION_LOG_VERSION);
        raw["min_reader"] = Value::from(SESSION_LOG_VERSION + 1);
        let why = Meta::from_json(&raw.to_string()).unwrap().compatible().unwrap_err();
        assert!(why.contains("newer than this binary") && why.contains("update Resolute"), "{why}");
    }

    #[test]
    fn invalid_session_reader_floors_are_refused_and_held_out_conservatively() {
        for oldest in [0, SESSION_LOG_VERSION + 3] {
            let mut value: Value = serde_json::from_str(&meta(State::Running).to_json()).unwrap();
            value["log_version"] = Value::from(SESSION_LOG_VERSION + 1);
            value["min_reader"] = Value::from(oldest);
            let why = Meta::from_json(&value.to_string()).unwrap().compatible().err();
            assert!(why.is_some_and(|why| why.contains("invalid oldest reader")), "invalid metadata was accepted");
            assert_eq!(Meta::reader_versions(&value), Some((u64::from(SESSION_LOG_VERSION + 1), u64::from(SESSION_LOG_VERSION + 1))));
        }
    }

    #[test]
    fn a_session_starts_in_created() {
        assert_eq!(replay_state(&[start(0)]), Some(State::Created));
    }

    #[test]
    fn a_log_that_ends_with_session_end_replays_as_what_it_ended_as() {
        let mut ended = start(0);
        ended.event_type = "session_end".to_string();
        ended.payload = serde_json::json!({
            "final_state": "completed",
            "total_turns": 1,
            "total_tool_calls": 0,
            "total_events": 2,
            "duration_sec": 1
        })
        .as_object()
        .cloned()
        .unwrap();
        assert_eq!(
            replay_state(&[start(0), ended.clone()]),
            Some(State::Completed)
        );

        let mut nonsense = ended.clone();
        nonsense
            .payload
            .insert("final_state".into(), serde_json::Value::from("running"));
        assert_eq!(replay_state(&[start(0), nonsense]), Some(State::Created));
    }

    #[test]
    fn an_empty_log_has_no_state() {
        assert_eq!(replay_state(&[]), None);
    }

    #[test]
    fn replay_follows_the_state_changes() {
        let log = vec![
            start(0),
            change(1, State::Created, State::Running, Reason::OperatorInitiated),
            change(
                2,
                State::Running,
                State::WaitingPermission,
                Reason::WaitingForPermission,
            ),
            change(
                3,
                State::WaitingPermission,
                State::Running,
                Reason::PermissionGranted,
            ),
            change(4, State::Running, State::Completed, Reason::TaskComplete),
        ];
        assert_eq!(replay_state(&log), Some(State::Completed));
    }

    #[test]
    fn replay_ignores_events_that_are_not_state_changes() {
        let log = vec![
            start(0),
            change(1, State::Created, State::Running, Reason::OperatorInitiated),
            event(2, "user_msg", json!({"content": "hi", "storage": "inline"})),
        ];
        assert_eq!(replay_state(&log), Some(State::Running));
    }

    #[test]
    fn replay_does_not_re_validate_history() {
        let log = vec![
            start(0),
            change(1, State::Created, State::Completed, Reason::TaskComplete),
        ];
        assert!(!state::is_permitted(State::Created, State::Completed));
        assert_eq!(replay_state(&log), Some(State::Completed));
    }

    #[test]
    fn the_log_beats_a_disagreeing_cache() {
        let log = vec![
            start(0),
            change(1, State::Created, State::Running, Reason::OperatorInitiated),
        ];
        assert_eq!(replay_state(&log), Some(State::Running));
        assert_eq!(meta(State::Detached).state, State::Detached);
    }

    #[test]
    fn a_session_from_a_newer_binary_is_refused_by_name() {
        let mut meta = meta(State::Running);
        meta.log_version = SESSION_LOG_VERSION + 1;
        meta.min_reader = SESSION_LOG_VERSION + 1;
        let err = meta.compatible().expect_err("must refuse");
        assert!(err.contains("newer than this binary supports"), "{err}");
        assert!(
            err.contains("The operator must update Resolute to read these sessions"),
            "the session-log wording says what the operator loses: {err}"
        );
    }

    #[test]
    fn a_session_requires_this_version() {
        let mut meta = meta(State::Running);
        assert!(meta.compatible().is_ok());
        meta.log_version = 0;
        assert!(meta.compatible().is_err());
    }

    #[test]
    fn meta_round_trips_through_json() {
        let original = Meta {
            session_id: "s_9f2c".into(),
            state: State::WaitingUserInput,
            project_path: "/home/user/project".into(),
            model_id: "z-ai/glm-5.2".into(),
            parent_session: Some("s_parent".into()),
            last_seq: 41,
            log_version: SESSION_LOG_VERSION,
            min_reader: SESSION_LOG_VERSION,
        };
        assert_eq!(Meta::from_json(&original.to_json()), Some(original));
    }

    #[test]
    fn meta_omits_a_parent_it_does_not_have() {
        let json = meta(State::Running).to_json();
        assert!(!json.contains("parent_session"), "{json}");
        assert!(!json.contains("null"));
    }

    #[test]
    fn meta_with_an_unknown_state_does_not_parse() {
        let raw = r#"{"session_id":"s","state":"invented","project_path":"/p","model_id":"m"}"#;
        assert_eq!(Meta::from_json(raw), None);
    }

    #[test]
    fn meta_writes_and_reads_back_from_the_session_directory() {
        let root =
            crate::storage::scratch::root().join(format!("resolute-meta-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let layout = Layout::at(&root);
        std::fs::create_dir_all(layout.session("s_test")).unwrap();

        let original = meta(State::Running);
        original.write(&layout, Policy::default()).unwrap();
        assert_eq!(Meta::read(&layout, "s_test"), Some(original));

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn meta_is_a_private_data_file() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root()
            .join(format!("resolute-meta-perm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let layout = Layout::at(&root);
        std::fs::create_dir_all(layout.session("s_test")).unwrap();

        meta(State::Running)
            .write(&layout, Policy::default())
            .unwrap();
        let mode = std::fs::metadata(layout.session_meta("s_test"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);

        std::fs::remove_dir_all(&root).ok();
    }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::{check, relocated};

    #[test]
    fn metadata_format_checks_refuse_a_fifo() {
        check(br#"{"session_id":"example","state":"created","project_path":".","model_id":"example","last_seq":0,"log_version":1}"#, |path| {
            let layout = Layout::at(path.parent().unwrap());
            relocated(path, &layout.session_meta("example"), || Meta::check_file_format(&layout, "example"))
        });
    }

    #[test]
    fn reading_cached_metadata_finishes_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(br#"{"session_id":"example","state":"created","project_path":".","model_id":"example","last_seq":0,"log_version":1}"#, |path, fifo| {
            let layout = Layout::at(path.parent().unwrap());
            relocated(path, &layout.session_meta("example"), || {
                assert_eq!(Meta::read(&layout, "example").is_some(), !fifo);
                Ok(())
            }).unwrap();
        });
    }

    #[test]
    fn checking_newer_metadata_finishes_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(br#"{"log_version":2,"min_reader":2}"#, |path, fifo| {
            let layout = Layout::at(path.parent().unwrap());
            relocated(path, &layout.session_meta("example"), || {
                assert_eq!(Meta::written_by_a_newer_binary(&layout, "example").is_some(), !fifo);
                Ok(())
            }).unwrap();
        });
    }

}
