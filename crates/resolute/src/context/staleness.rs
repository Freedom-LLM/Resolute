use crate::tools::call::path_args;

pub const DEFAULT_PIN_THRESHOLD: u32 = 2;

pub const DEFAULT_PIN_BUDGET: usize = 5;

pub const DEFAULT_RETRIEVAL_BUDGET: u32 = 10;

pub const RETRIEVED_EVENT: &str = "stub_retrieved";
pub const PIN_EVENT: &str = "pin";

pub const MEMORY_STORE: &str = "memory:";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteRecord {
    pub seq: u64,
    pub tool: String,
    pub path: String,
    pub whole_directory: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WriteLedger {
    writes: Vec<WriteRecord>,
    project: String,
}

impl WriteLedger {
    pub fn new() -> WriteLedger {
        WriteLedger::default()
    }

    pub fn in_project(project: &str) -> WriteLedger {
        WriteLedger {
            writes: Vec::new(),
            project: project.to_string(),
        }
    }

    pub fn record(&mut self, seq: u64, tool: &str, path: &str) {
        self.enter_write(seq, tool, path, false);
    }

    fn enter_write(&mut self, seq: u64, tool: &str, path: &str, whole_directory: bool) {
        self.writes.push(WriteRecord {
            seq,
            tool: tool.to_string(),
            path: project_relative(&self.project, path),
            whole_directory,
        });
    }

    pub fn superseding(&self, target: &str, since: u64, mode: MatchMode) -> Option<&WriteRecord> {
        let target = project_relative(&self.project, target);
        self.writes
            .iter()
            .filter(|w| w.seq > since)
            .find(|w| mode.matches(&target, &w.path) || (w.whole_directory && within(&w.path, &target)))
    }
}

pub fn project_relative(project: &str, path: &str) -> String {
    let root = project.trim_end_matches('/');
    let rest = match path.strip_prefix(root) {
        Some(rest) if !root.is_empty() && root.starts_with('/') && (rest.is_empty() || rest.starts_with('/')) => {
            rest.trim_start_matches('/')
        }
        _ => path,
    };
    let absolute = rest.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            ".." if absolute => {}
            part => parts.push(part),
        }
    }
    match (absolute, parts.is_empty()) {
        (true, _) => format!("/{}", parts.join("/")),
        (false, true) => ".".to_string(),
        (false, false) => parts.join("/"),
    }
}

fn within(directory: &str, path: &str) -> bool {
    directory == "." || path == directory || path.starts_with(&format!("{directory}/"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchMode {
    ExactPath,
    DirectoryContainment,
}

impl MatchMode {
    fn matches(self, target: &str, written: &str) -> bool {
        match self {
            MatchMode::ExactPath => target == written,
            MatchMode::DirectoryContainment => within(target, written),
        }
    }
}

pub fn ledger_from(events: &[crate::events::Event]) -> WriteLedger {
    let project = events
        .iter()
        .find(|e| e.event_type == "session_start")
        .and_then(|e| e.payload.get("project_path"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let mut ledger = WriteLedger::in_project(project);
    for event in events {
        let tool = event
            .payload
            .get("tool")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if let Some(path) = write_target(event) {
            ledger.record(event.seq, tool, &path);
        } else if let Some(scope) = unnamed_write_scope(events, event) {
            ledger.enter_write(event.seq, tool, &scope, true);
        }
    }
    ledger
}

fn unnamed_write_scope(
    events: &[crate::events::Event],
    event: &crate::events::Event,
) -> Option<String> {
    if event.event_type != "tool_call" {
        return None;
    }
    let settled = crate::taxonomy::class_the_result_carries(events, event);
    let class = settled.or(event.context.action_class).or_else(|| {
        event
            .payload
            .get("action_class")
            .and_then(serde_json::Value::as_str)
            .and_then(crate::events::ActionClass::parse)
    });
    if class != Some(crate::events::ActionClass::Write) {
        return None;
    }
    let tool = event.payload.get("tool").and_then(serde_json::Value::as_str)?;
    if tool == "Report" {
        return None;
    }
    let named = event
        .payload
        .get("args")
        .and_then(|a| a.get("path"))
        .and_then(serde_json::Value::as_str)
        .filter(|_| tool == "Git");
    Some(named.unwrap_or(".").to_string())
}

pub fn call_args<'a>(
    events: &'a [crate::events::Event],
    event: &crate::events::Event,
) -> Option<&'a serde_json::Value> {
    if event.event_type == "tool_call" {
        return events
            .iter()
            .find(|e| e.seq == event.seq)
            .and_then(|e| e.payload.get("args"));
    }
    crate::events::call_of(events, event).and_then(|e| e.payload.get("args"))
}

pub fn call_path(events: &[crate::events::Event], event: &crate::events::Event) -> Option<String> {
    call_args(events, event)
        .and_then(|a| a.get("path"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

pub fn write_target(event: &crate::events::Event) -> Option<String> {
    if event.event_type == crate::session::history::RESTORED_EVENT {
        return event
            .payload
            .get("path")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
    }
    if event.event_type != "tool_call" && event.event_type != "tool_result" {
        return None;
    }
    let tool = event
        .payload
        .get("tool")
        .and_then(serde_json::Value::as_str)?;
    let arg = match tool {
        "Write" | "Edit" | "Patch" => "path",
        "Convert" => "target_path",
        "memory" if event.event_type == "tool_call" => {
            let action = event.payload.get("args").and_then(|a| a.get("action")).and_then(serde_json::Value::as_str);
            return matches!(action, Some("write" | "remove")).then(|| MEMORY_STORE.to_string());
        }
        _ => return None,
    };
    event
        .payload
        .get("args")
        .and_then(|a| a.get(arg))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

pub fn match_mode(tool: &str) -> MatchMode {
    match tool {
        "Grep" | "Glob" | "Scan" | "Git" | "Tree" => MatchMode::DirectoryContainment,
        _ => MatchMode::ExactPath,
    }
}

pub fn re_runnable(tool: &str) -> bool {
    matches!(tool, "Read" | "Grep" | "Glob" | "Tree" | "Diff" | "Git")
}

pub fn re_runnable_call(event: &crate::events::Event) -> bool {
    let tool = event
        .payload
        .get("tool")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    if re_runnable(tool) {
        return true;
    }
    crate::mcp::client::safe_to_rerun(crate::mcp::client::Annotations {
        idempotent_hint: event
            .payload
            .get("idempotent")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        ..crate::mcp::client::Annotations::default()
    })
}

pub fn grant_still_holds(events: &[crate::events::Event], event: &crate::events::Event) -> bool {
    let Some(call_id) = event.payload.get("call_id").and_then(serde_json::Value::as_str) else {
        return true;
    };
    !events.iter().any(|e| {
        e.event_type == "perm_grant"
            && e.payload.get("call_id").and_then(serde_json::Value::as_str) == Some(call_id)
            && e.payload.get("decision").and_then(serde_json::Value::as_str) == Some("granted")
    })
}

pub fn has_write_target(tool: &str) -> bool {
    if tool.starts_with("mcp__") || tool == "memory" {
        return true;
    }
    !path_args(tool).is_empty()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Current,
    FreshRerun,
    StaleLabeled { label: String },
}

impl Verdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            Verdict::Current => "current",
            Verdict::FreshRerun => "fresh_rerun",
            Verdict::StaleLabeled { .. } => "stale_labeled",
        }
    }
}

pub fn stale_label(kind: &str, target: &str, write: &WriteRecord) -> String {
    format!(
        "[STALE: {kind} {target} modified by {} at seq {}]",
        write.tool, write.seq
    )
}

pub fn expired_grant_label(kind: &str, target: &str, write: &WriteRecord) -> String {
    format!(
        "[STALE: grant expired, {kind} {target} modified by {} at seq {}]",
        write.tool, write.seq
    )
}

pub fn retrieve(
    tool: &str,
    target: &str,
    stub_seq: u64,
    ledger: &WriteLedger,
    re_runnable: bool,
    grant_valid: bool,
) -> Verdict {
    let Some(write) = ledger.superseding(target, stub_seq, match_mode(tool)) else {
        return Verdict::Current;
    };
    let (kind, target) = match match_mode(tool) {
        _ if target == MEMORY_STORE => ("memory", "store"),
        MatchMode::ExactPath => ("file", target),
        MatchMode::DirectoryContainment => ("directory", target),
    };
    if re_runnable {
        if grant_valid {
            return Verdict::FreshRerun;
        }
        return Verdict::StaleLabeled {
            label: expired_grant_label(kind, target, write),
        };
    }
    Verdict::StaleLabeled {
        label: stale_label(kind, target, write),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pins {
    threshold: u32,
    budget: usize,
    counts: Vec<(u64, u32)>,
    pinned: Vec<u64>,
}

impl Default for Pins {
    fn default() -> Pins {
        Pins::new(DEFAULT_PIN_THRESHOLD, DEFAULT_PIN_BUDGET)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinOutcome {
    pub pinned: Option<u64>,
    pub evicted: Option<u64>,
}

impl Pins {
    pub fn new(threshold: u32, budget: usize) -> Pins {
        Pins {
            threshold,
            budget,
            counts: Vec::new(),
            pinned: Vec::new(),
        }
    }

    pub fn retrieved(&mut self, seq: u64) -> PinOutcome {
        let count = match self.counts.iter_mut().find(|(s, _)| *s == seq) {
            Some((_, n)) => {
                *n += 1;
                *n
            }
            None => {
                self.counts.push((seq, 1));
                1
            }
        };

        if self.pinned.contains(&seq) {
            self.pinned.retain(|s| *s != seq);
            self.pinned.push(seq);
            return PinOutcome {
                pinned: None,
                evicted: None,
            };
        }

        if count < self.threshold {
            return PinOutcome {
                pinned: None,
                evicted: None,
            };
        }

        let evicted = if self.pinned.len() >= self.budget && self.budget > 0 {
            Some(self.pinned.remove(0))
        } else {
            None
        };
        self.pinned.push(seq);
        PinOutcome {
            pinned: Some(seq),
            evicted,
        }
    }

    pub fn is_pinned(&self, seq: u64) -> bool {
        self.pinned.contains(&seq)
    }

    pub fn unpin(&mut self, seq: u64) -> bool {
        let before = self.pinned.len();
        self.pinned.retain(|s| *s != seq);
        self.pinned.len() != before
    }

    pub fn pins(&self) -> &[u64] {
        &self.pinned
    }

    pub fn compactable(&self, seq: u64) -> bool {
        !self.is_pinned(seq)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetrievalBudget {
    limit: u32,
    used: u32,
}

impl Default for RetrievalBudget {
    fn default() -> RetrievalBudget {
        RetrievalBudget::new(DEFAULT_RETRIEVAL_BUDGET)
    }
}

pub fn queue_full_message(used: u32, limit: u32) -> String {
    format!(
        "[retrieval budget exhausted: {used}/{limit} this cycle, and {limit} already queued for the next boundary, so this one is not queued]"
    )
}

pub fn exhausted_message(used: u32, limit: u32) -> String {
    format!("[retrieval budget exhausted: {used}/{limit} this cycle, queued for next boundary]")
}

impl RetrievalBudget {
    pub fn new(limit: u32) -> RetrievalBudget {
        RetrievalBudget { limit, used: 0 }
    }

    pub fn request(&mut self, pinned: bool) -> Result<(), String> {
        if pinned {
            return Ok(());
        }
        if self.used >= self.limit {
            return Err(exhausted_message(self.used, self.limit));
        }
        self.used += 1;
        Ok(())
    }

    pub fn reset(&mut self) {
        self.used = 0;
    }

    pub fn has_room_to_queue(&self, queued: usize) -> bool {
        (queued as u64) < u64::from(self.limit)
    }

    pub fn used(&self) -> u32 {
        self.used
    }

    pub fn unspent(&self) -> u32 {
        self.limit.saturating_sub(self.used)
    }

    pub fn set_limit(&mut self, limit: u32) {
        self.limit = limit;
    }
}

#[cfg(test)]
mod tests {
    fn reused(seq: u64, kind: &str, payload: serde_json::Value, class: Option<crate::events::ActionClass>) -> crate::events::Event {
        let mut event = crate::events::Event::new(seq, "t", "s_test", kind, payload.as_object().cloned().unwrap());
        event.context.action_class = class;
        event
    }

    #[test]
    fn a_result_under_a_reused_call_id_is_read_against_its_own_call() {
        let events = [
            reused(0, "session_start", serde_json::json!({"project_path": "/p"}), None),
            reused(1, "tool_call", serde_json::json!({"tool": "Read", "call_id": "call_1", "args": {"path": "a.txt"}}), None),
            reused(2, "tool_result", serde_json::json!({"tool": "Read", "call_id": "call_1"}), None),
            reused(3, "tool_call", serde_json::json!({"tool": "Read", "call_id": "call_1", "args": {"path": "b.txt"}}), None),
            reused(4, "tool_result", serde_json::json!({"tool": "Read", "call_id": "call_1"}), None),
        ];
        assert_eq!(call_path(&events, &events[2]).as_deref(), Some("a.txt"));
        assert_eq!(
            call_path(&events, &events[4]).as_deref(),
            Some("b.txt"),
            "the second read's result was checked against the first read's path"
        );
    }

    #[test]
    fn a_write_whose_id_a_later_read_reuses_is_still_in_the_ledger() {
        use crate::events::ActionClass::{Evidence, Write};
        let events = [
            reused(0, "session_start", serde_json::json!({"project_path": "/p"}), None),
            reused(1, "tool_call", serde_json::json!({"tool": "Bash", "call_id": "call_1", "args": {"command": "make install"}}), Some(Write)),
            reused(2, "tool_result", serde_json::json!({"tool": "Bash", "call_id": "call_1"}), Some(Write)),
            reused(3, "tool_call", serde_json::json!({"tool": "Bash", "call_id": "call_1", "args": {"command": "ls"}}), Some(Evidence)),
            reused(4, "tool_result", serde_json::json!({"tool": "Bash", "call_id": "call_1"}), Some(Evidence)),
        ];
        let ledger = ledger_from(&events);
        assert!(
            ledger.superseding("notes.txt", 0, MatchMode::ExactPath).is_some(),
            "a write-class Bash call left no mark on the ledger because a later read reused its call id"
        );
    }

    fn logged(seq: u64, kind: &str, payload: serde_json::Value) -> crate::events::Event {
        crate::events::Event::new(seq, "t", "s_test", kind, payload.as_object().cloned().unwrap())
    }

    #[test]
    fn a_grant_given_once_does_not_carry_a_rerun_and_a_session_grant_does() {
        let result = |call: &str| logged(40, "tool_result", serde_json::json!({"tool": "Read", "call_id": call}));
        let log = [
            logged(10, "perm_grant", serde_json::json!({"call_id": "once", "decision": "granted", "tool": "Read"})),
            logged(11, "perm_grant", serde_json::json!({"call_id": "kept", "decision": "granted_session", "tool": "Read"})),
        ];
        assert!(!grant_still_holds(&log, &result("once")));
        assert!(grant_still_holds(&log, &result("kept")));
        assert!(grant_still_holds(&log, &result("never_asked")));
        let mut l = WriteLedger::new();
        l.record(50, "Write", "config.toml");
        let Verdict::StaleLabeled { label } = retrieve("Read", "config.toml", 10, &l, true, grant_still_holds(&log, &result("once"))) else {
            panic!("an expired grant was re-run");
        };
        assert!(label.starts_with("[STALE: grant expired"), "{label}");
    }

    #[test]
    fn a_memory_changed_after_it_was_read_is_labeled_stale() {
        let call = |seq: u64, action: &str| logged(seq, "tool_call", serde_json::json!({"tool": "memory", "call_id": format!("m{seq}"), "args": {"action": action, "topic": "t"}}));
        let ledger = ledger_from(&[call(20, "search"), call(30, "write"), call(40, "read")]);
        let Verdict::StaleLabeled { label } = retrieve("memory", MEMORY_STORE, 20, &ledger, false, true) else {
            panic!("a memory search read before a write came back current");
        };
        assert_eq!(label, "[STALE: memory store modified by memory at seq 30]");
        assert_eq!(retrieve("memory", MEMORY_STORE, 40, &ledger, false, true), Verdict::Current);
        assert!(has_write_target("memory"));
        let removed = ledger_from(&[call(50, "remove")]);
        assert!(removed.superseding(MEMORY_STORE, 45, MatchMode::ExactPath).is_some());
    }

    #[test]
    fn a_shell_call_its_permission_found_to_read_is_no_write_even_if_its_envelope_said_so() {
        let mut called = logged(20, "tool_call", serde_json::json!({"tool": "Bash", "call_id": "b", "args": {"command": "python3 -c 1"}}));
        called.context.action_class = Some(crate::events::ActionClass::Write);
        let mut answered = logged(21, "tool_result", serde_json::json!({"tool": "Bash", "call_id": "b", "success": true}));
        answered.context.action_class = Some(crate::events::ActionClass::Evidence);
        assert!(ledger_from(&[called.clone(), answered]).superseding("src/auth.rs", 10, MatchMode::ExactPath).is_none());
        assert!(ledger_from(&[called]).superseding("src/auth.rs", 10, MatchMode::ExactPath).is_some(), "with no decided result the envelope stands");
    }

    #[test]
    fn one_file_named_three_ways_is_one_file() {
        let log = [
            logged(1, "session_start", serde_json::json!({"project_path": "/work/app"})),
            logged(20, "tool_call", serde_json::json!({"tool": "Write", "call_id": "w", "args": {"path": "./src/../src/auth.rs"}})),
        ];
        let ledger = ledger_from(&log);
        for named in ["src/auth.rs", "/work/app/src/auth.rs", "src//auth.rs", "./src/auth.rs"] {
            assert!(ledger.superseding(named, 10, MatchMode::ExactPath).is_some(), "{named}");
        }
        assert!(ledger.superseding("/work/application/src/auth.rs", 10, MatchMode::ExactPath).is_none());
        assert!(ledger.superseding(".", 10, MatchMode::DirectoryContainment).is_some(), "a search of the whole project missed a write inside it");
        assert!(ledger.superseding("/work/app", 10, MatchMode::DirectoryContainment).is_some());
        assert_eq!(project_relative("", "../up/./x"), "../up/x");
        assert_eq!(project_relative("/work/app", "/work/app"), ".");
    }

    #[test]
    fn a_write_whose_target_is_not_named_supersedes_everything_it_could_have_touched() {
        let write_class = |seq: u64, tool: &str, args: serde_json::Value| {
            logged(seq, "tool_call", serde_json::json!({"tool": tool, "call_id": format!("c{seq}"), "action_class": "write", "args": args}))
        };
        let shell = ledger_from(&[write_class(30, "Bash", serde_json::json!({"command": "sed -i s/a/b/ src/auth.rs"}))]);
        let by = shell.superseding("src/auth.rs", 10, MatchMode::ExactPath).expect("a writing shell command left a read current");
        assert_eq!((by.tool.as_str(), by.seq), ("Bash", 30));
        let git = ledger_from(&[write_class(31, "Git", serde_json::json!({"command": "checkout", "path": "vendor"}))]);
        assert!(git.superseding("vendor/lib.rs", 10, MatchMode::ExactPath).is_some());
        assert!(git.superseding("src/auth.rs", 10, MatchMode::ExactPath).is_none(), "a checkout of one directory staled another");
        let converted = ledger_from(&[logged(32, "tool_call", serde_json::json!({"tool": "Convert", "call_id": "v", "args": {"source": "a.md", "target_path": "out/a.pdf"}}))]);
        assert!(converted.superseding("out/a.pdf", 10, MatchMode::ExactPath).is_some());
        assert!(converted.superseding("a.md", 10, MatchMode::ExactPath).is_none());
        let reported = ledger_from(&[write_class(33, "Report", serde_json::json!({"metric": "m", "value": 1}))]);
        assert!(reported.superseding("src/auth.rs", 10, MatchMode::ExactPath).is_none());
        let read = ledger_from(&[logged(34, "tool_call", serde_json::json!({"tool": "Bash", "call_id": "r", "action_class": "evidence", "args": {"command": "ls"}}))]);
        assert!(read.superseding("src/auth.rs", 10, MatchMode::ExactPath).is_none());
    }

    #[test]
    fn an_undo_makes_an_earlier_read_of_that_file_stale_and_a_later_one_fresh() {
        let restore = crate::events::Event::new(
            35,
            "t",
            "s_test",
            crate::session::history::RESTORED_EVENT,
            serde_json::json!({
                "path": "src/auth.py", "restored_from_seq": 20,
                "before_hash": "a", "after_hash": "b", "cascade": false
            })
            .as_object()
            .cloned()
            .unwrap(),
        );
        let ledger = ledger_from(&[restore]);
        assert!(ledger.superseding("src/auth.py", 5, MatchMode::ExactPath).is_some());
        assert!(ledger.superseding("src/auth.py", 40, MatchMode::ExactPath).is_none());
        assert!(ledger.superseding("src/other.py", 5, MatchMode::ExactPath).is_none());
    }

    use super::*;

    fn ledger() -> WriteLedger {
        let mut l = WriteLedger::new();
        l.record(45, "Write", "config.toml");
        l.record(52, "Edit", "src/auth.rs");
        l
    }

    #[test]
    fn no_superseding_write_returns_the_log_copy() {
        let verdict = retrieve("Read", "README.md", 10, &ledger(), true, true);
        assert_eq!(verdict, Verdict::Current);
        assert_eq!(verdict.as_str(), "current");
    }

    #[test]
    fn a_write_before_the_stub_does_not_make_it_stale() {
        assert_eq!(
            retrieve("Read", "config.toml", 90, &ledger(), true, true),
            Verdict::Current
        );
    }

    #[test]
    fn a_re_runnable_tool_with_a_valid_grant_is_re_run() {
        let verdict = retrieve("Read", "config.toml", 10, &ledger(), true, true);
        assert_eq!(verdict, Verdict::FreshRerun);
        assert_eq!(verdict.as_str(), "fresh_rerun");
    }

    #[test]
    fn an_expired_grant_labels_instead_of_re_running() {
        let Verdict::StaleLabeled { label } =
            retrieve("Read", "config.toml", 10, &ledger(), true, false)
        else {
            panic!("should be stale-labeled");
        };
        assert_eq!(
            label,
            "[STALE: grant expired, file config.toml modified by Write at seq 45]"
        );
    }

    #[test]
    fn a_non_re_runnable_tool_is_always_labeled() {
        for tool in [
            "WebSearch",
            "WebFetch",
            "Spawn",
            "Notebook",
            "CodeExec",
            "AskUser",
        ] {
            assert!(!re_runnable(tool), "{tool}");
        }
    }

    #[test]
    fn an_mcp_tool_is_re_runnable_only_when_its_server_said_so() {
        let call = |payload: serde_json::Value| crate::events::Event {
            seq: 5,
            ts: crate::events::clock::iso8601(19_526_400),
            ts_ms: None,
            session: "s_test".into(),
            event_type: "tool_call".into(),
            context: crate::events::Context::default(),
            payload: payload.as_object().unwrap().clone(),
        };

        assert!(
            re_runnable_call(&call(
                serde_json::json!({"tool": "mcp__files__fetch", "idempotent": true})
            )),
            "a server that declared idempotentHint was refused a re-run"
        );
        assert!(!re_runnable_call(&call(
            serde_json::json!({"tool": "mcp__files__peek"})
        )));
        assert!(!re_runnable_call(&call(
            serde_json::json!({"tool": "mcp__files__peek", "idempotent": false})
        )));
        assert!(re_runnable_call(&call(serde_json::json!({"tool": "Read"}))));
        assert!(!re_runnable_call(&call(
            serde_json::json!({"tool": "WebFetch"})
        )));
    }

    #[test]
    fn an_mcp_call_has_a_write_target_the_guard_can_check() {
        assert!(has_write_target("mcp__files__fetch"));
        assert!(has_write_target("Read"));
        assert!(!has_write_target("WebSearch"));
        assert!(!has_write_target("AskUser"));
    }

    #[test]
    fn the_stale_label_names_the_target_the_tool_and_the_seq() {
        let l = ledger();
        let write = l
            .superseding("config.toml", 10, MatchMode::ExactPath)
            .unwrap();
        assert_eq!(
            stale_label("file", "config.toml", write),
            "[STALE: file config.toml modified by Write at seq 45]"
        );
    }

    #[test]
    fn a_directory_tool_goes_stale_on_a_write_inside_it() {
        assert_eq!(match_mode("Grep"), MatchMode::DirectoryContainment);
        let verdict = retrieve("Grep", "src/", 10, &ledger(), true, true);
        assert_eq!(verdict, Verdict::FreshRerun, "Grep is re-runnable");

        let verdict = retrieve("Scan", "src/", 10, &ledger(), false, true);
        let Verdict::StaleLabeled { label } = verdict else {
            panic!("Scan is not re-runnable");
        };
        assert_eq!(label, "[STALE: directory src/ modified by Edit at seq 52]");
    }

    #[test]
    fn a_write_outside_the_searched_directory_is_not_superseding() {
        let mut l = WriteLedger::new();
        l.record(50, "Write", "docs/readme.md");
        assert_eq!(
            retrieve("Grep", "src/", 10, &l, true, true),
            Verdict::Current
        );
    }

    #[test]
    fn directory_containment_does_not_match_a_sibling_with_a_shared_prefix() {
        let mut l = WriteLedger::new();
        l.record(50, "Write", "src-old/auth.rs");
        assert_eq!(
            retrieve("Grep", "src", 10, &l, true, true),
            Verdict::Current
        );
    }

    #[test]
    fn a_file_tool_uses_exact_matching() {
        assert_eq!(match_mode("Read"), MatchMode::ExactPath);
        let mut l = WriteLedger::new();
        l.record(50, "Write", "src/auth.rs");
        assert_eq!(
            retrieve("Read", "src/main.rs", 10, &l, true, true),
            Verdict::Current
        );
    }

    #[test]
    fn an_answer_from_the_owner_has_no_write_target_to_check() {
        assert!(!has_write_target("AskUser"));
        assert!(has_write_target("Read"));
    }

    #[test]
    fn the_three_verdicts_are_the_declared_strings() {
        assert_eq!(Verdict::Current.as_str(), "current");
        assert_eq!(Verdict::FreshRerun.as_str(), "fresh_rerun");
        assert_eq!(
            Verdict::StaleLabeled {
                label: String::new()
            }
            .as_str(),
            "stale_labeled"
        );
        assert_eq!(RETRIEVED_EVENT, "stub_retrieved");
    }

    #[test]
    fn a_result_retrieved_twice_is_pinned() {
        let mut pins = Pins::default();
        assert_eq!(pins.retrieved(41).pinned, None);
        assert_eq!(pins.retrieved(41).pinned, Some(41));
        assert!(pins.is_pinned(41));
    }

    #[test]
    fn pinning_is_lru_by_use_not_by_when_it_was_pinned() {
        let mut pins = Pins::new(1, 2);
        pins.retrieved(1);
        pins.retrieved(2);
        pins.retrieved(1);
        let outcome = pins.retrieved(3);
        assert_eq!(outcome.evicted, Some(2), "2 was least recently used");
        assert!(pins.is_pinned(1));
        assert!(pins.is_pinned(3));
    }

    #[test]
    fn a_full_pin_budget_evicts_the_oldest() {
        let mut pins = Pins::new(1, 2);
        pins.retrieved(1);
        pins.retrieved(2);
        let outcome = pins.retrieved(3);
        assert_eq!(outcome.pinned, Some(3));
        assert_eq!(outcome.evicted, Some(1));
        assert_eq!(pins.pins(), &[2, 3]);
    }

    #[test]
    fn an_evicted_pin_becomes_prunable_again() {
        let mut pins = Pins::new(1, 1);
        pins.retrieved(1);
        pins.retrieved(2);
        assert!(!pins.is_pinned(1));
    }

    #[test]
    fn a_pin_can_be_released_by_hand() {
        let mut pins = Pins::default();
        pins.retrieved(41);
        pins.retrieved(41);
        assert!(pins.unpin(41));
        assert!(!pins.is_pinned(41));
        assert!(!pins.unpin(41), "already unpinned");
    }

    #[test]
    fn a_pinned_result_is_neither_pruned_nor_compacted() {
        let mut pins = Pins::default();
        pins.retrieved(41);
        pins.retrieved(41);
        assert!(!pins.compactable(41));
        assert!(pins.compactable(99));
    }

    #[test]
    fn the_budget_stops_the_eleventh_retrieval_in_a_cycle_and_says_what_is_left() {
        let mut budget = RetrievalBudget::default();
        for spent in 0..10 {
            assert_eq!(budget.unspent(), 10 - spent);
            budget.request(false).expect("within budget");
        }
        assert_eq!(budget.unspent(), 0);
        let message = budget.request(false).expect_err("exhausted");
        assert_eq!(
            message,
            "[retrieval budget exhausted: 10/10 this cycle, queued for next boundary]"
        );
    }

    #[test]
    fn a_pinned_result_costs_no_budget() {
        let mut budget = RetrievalBudget::new(1);
        budget.request(false).unwrap();
        budget.request(true).expect("pinned costs nothing");
        budget.request(true).expect("still nothing");
        assert_eq!(budget.used(), 1);
    }

    #[test]
    fn the_budget_resets_at_the_cycle_boundary() {
        let mut budget = RetrievalBudget::new(1);
        budget.request(false).unwrap();
        assert!(budget.request(false).is_err());
        budget.reset();
        budget.request(false).expect("a fresh cycle");
    }

    #[test]
    fn the_defaults_are_the_declared_numbers() {
        assert_eq!(DEFAULT_PIN_THRESHOLD, 2);
        assert_eq!(DEFAULT_PIN_BUDGET, 5);
        assert_eq!(DEFAULT_RETRIEVAL_BUDGET, 10);
    }

    #[test]
    fn the_ledger_is_per_session() {
        let fresh = WriteLedger::new();
        assert_eq!(
            retrieve("Read", "config.toml", 10, &fresh, true, true),
            Verdict::Current
        );
    }
}
