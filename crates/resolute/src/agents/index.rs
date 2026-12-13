use serde_json::{Map, Value};

use super::lifecycle::{State, Transition, Trigger};
use crate::storage::Layout;
use crate::storage::atomic;
use crate::storage::perms::{Class, Policy};

pub const INDEX_FILE: &str = "index.jsonl";

pub fn path(layout: &Layout) -> std::path::PathBuf {
    layout.agents().join(INDEX_FILE)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spend {
    pub daily_key: String,
    pub daily: f64,
    pub monthly_key: String,
    pub monthly: f64,
    pub override_amount: f64,
    pub override_daily_key: String,
    pub override_monthly_key: String,
    pub daily_unreported: u64,
    pub monthly_unreported: u64,
}

pub fn daily_key(now: &str) -> String {
    now.chars().take(10).collect()
}

pub fn monthly_key(now: &str) -> String {
    now.chars().take(7).collect()
}

impl Spend {
    pub fn today(&self, now: &str) -> f64 {
        if self.daily_key >= daily_key(now) {
            self.daily
        } else {
            0.0
        }
    }

    pub fn this_month(&self, now: &str) -> f64 {
        if self.monthly_key >= monthly_key(now) {
            self.monthly
        } else {
            0.0
        }
    }

    pub fn override_for(&self, period: super::access::Period, now: &str) -> Option<f64> {
        let live = super::access::override_survives_period_reset()
            || match period {
                super::access::Period::Daily => self.override_daily_key == daily_key(now),
                super::access::Period::Monthly => self.override_monthly_key == monthly_key(now),
            };
        (live && self.override_amount > 0.0).then_some(self.override_amount)
    }

    pub fn unreported_today(&self, now: &str) -> u64 {
        if self.daily_key >= daily_key(now) {
            self.daily_unreported
        } else {
            0
        }
    }

    pub fn unreported_this_month(&self, now: &str) -> u64 {
        if self.monthly_key >= monthly_key(now) {
            self.monthly_unreported
        } else {
            0
        }
    }

    fn roll_over(&mut self, now: &str) {
        let day = daily_key(now);
        if self.daily_key < day {
            self.daily_key = day;
            self.daily = 0.0;
            self.daily_unreported = 0;
        }
        let month = monthly_key(now);
        if self.monthly_key < month {
            self.monthly_key = month;
            self.monthly = 0.0;
            self.monthly_unreported = 0;
        }
    }

    pub fn add(&mut self, cost: f64, now: &str) {
        self.roll_over(now);
        self.daily += cost;
        self.monthly += cost;
    }

    pub fn add_an_unreported_turn(&mut self, now: &str) {
        self.roll_over(now);
        self.daily_unreported += 1;
        self.monthly_unreported += 1;
    }

    fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("daily_key".into(), Value::from(self.daily_key.clone()));
        map.insert("daily".into(), Value::from(self.daily));
        map.insert("monthly_key".into(), Value::from(self.monthly_key.clone()));
        map.insert("monthly".into(), Value::from(self.monthly));
        map.insert("override_amount".into(), Value::from(self.override_amount));
        map.insert(
            "override_daily_key".into(),
            Value::from(self.override_daily_key.clone()),
        );
        map.insert(
            "override_monthly_key".into(),
            Value::from(self.override_monthly_key.clone()),
        );
        map.insert("daily_unreported".into(), Value::from(self.daily_unreported));
        map.insert("monthly_unreported".into(), Value::from(self.monthly_unreported));
        Value::Object(map)
    }

    fn from_json(value: &Value) -> Option<Spend> {
        let map = value.as_object()?;
        for period in ["daily", "monthly"] {
            if map.get(&format!("{period}_key")).and_then(Value::as_str).is_some_and(|key| !key.is_empty()) {
                let amount = map.get(period)?.as_f64()?;
                if !amount.is_finite() || amount < 0.0 { return None; }
                map.get(&format!("{period}_unreported"))?.as_u64()?;
            }
        }
        Some(Spend {
            daily_key: field_text(map, "daily_key")?.unwrap_or_default(),
            daily: nullable_number(map, "daily")?,
            monthly_key: field_text(map, "monthly_key")?.unwrap_or_default(),
            monthly: nullable_number(map, "monthly")?,
            override_amount: nullable_number(map, "override_amount")?,
            override_daily_key: field_text(map, "override_daily_key")?.unwrap_or_default(),
            override_monthly_key: field_text(map, "override_monthly_key")?.unwrap_or_default(),
            daily_unreported: field_count(map, "daily_unreported")?,
            monthly_unreported: field_count(map, "monthly_unreported")?,
        })
    }
}

fn field_count(map: &Map<String, Value>, key: &str) -> Option<u64> {
    match map.get(key) {
        None => Some(0),
        Some(held) => held.as_u64(),
    }
}

fn field_text(map: &Map<String, Value>, key: &str) -> Option<Option<String>> {
    match map.get(key) {
        None => Some(None),
        Some(Value::String(held)) => Some(Some(held.clone())),
        Some(_) => None,
    }
}

fn nullable_text(map: &Map<String, Value>, key: &str) -> Option<Option<String>> {
    match map.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(held)) => Some(Some(held.clone())),
        Some(_) => None,
    }
}

fn field_strings(map: &Map<String, Value>, key: &str) -> Option<Vec<String>> {
    match map.get(key) {
        None => Some(Vec::new()),
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| value.as_str().map(str::to_string))
            .collect(),
        Some(_) => None,
    }
}

fn nullable_number(map: &Map<String, Value>, key: &str) -> Option<f64> {
    match map.get(key) {
        None | Some(Value::Null) => Some(0.0),
        Some(Value::Number(held)) => held.as_f64(),
        Some(_) => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub agent: String,
    pub state: State,
    pub last_wake: Option<String>,
    pub last_cron_fire: Option<String>,
    pub overlay: super::access::Overlay,
    pub spend: Spend,
    pub platforms: Vec<(String, String)>,
    pub wake_depth: u32,
    pub recent_wakes: Vec<u64>,
    pub loaded_version: Option<String>,
    pub bindings: Vec<super::connector::Binding>,
    pub held_by: Option<Holder>,
    pub update_return: Option<State>,
    pub update_waiting: bool,
    pub pause_generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Holder {
    pub pid: u32,
    pub started: u64,
}

fn started_ticks(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after = &stat[stat.rfind(')')? + 1..];
    let fields: Vec<&str> = after.split_whitespace().collect();
    if matches!(fields.first().copied(), Some("Z" | "X")) {
        return None;
    }
    fields.get(19)?.parse().ok()
}

impl Holder {
    pub fn this_process() -> Option<Holder> {
        let pid = std::process::id();
        started_ticks(pid).map(|started| Holder { pid, started })
    }

    pub fn still_runs(self) -> bool {
        started_ticks(self.pid) == Some(self.started)
    }
}

fn holds_a_transient_state(state: State) -> bool {
    matches!(state, State::Running | State::Updating)
}

fn nobody_holds(record: &Record) -> bool {
    !record.held_by.is_some_and(Holder::still_runs)
}

impl Record {
    pub fn registered(agent: &str) -> Record {
        Record {
            agent: agent.to_string(),
            state: State::Registered,
            last_wake: None,
            last_cron_fire: None,
            overlay: super::access::Overlay::default(),
            spend: Spend::default(),
            platforms: Vec::new(),
            wake_depth: 0,
            recent_wakes: Vec::new(),
            loaded_version: None,
            bindings: Vec::new(),
            held_by: None,
            update_return: None,
            update_waiting: false,
            pause_generation: 0,
        }
    }

    pub fn wakes_in_window(&self, now_ms: u64) -> u32 {
        let floor = now_ms.saturating_sub(super::admission::RATE_WINDOW_MS);
        self.recent_wakes
            .iter()
            .filter(|started| **started >= floor)
            .count() as u32
    }

    pub fn to_json(&self) -> String {
        let mut map = Map::new();
        map.insert("agent".into(), Value::from(self.agent.clone()));
        map.insert("state".into(), Value::from(self.state.as_str()));
        map.insert("update_waiting".into(), Value::from(self.update_waiting));
        map.insert("pause_generation".into(), Value::from(self.pause_generation));
        map.insert("update_return".into(), self.update_return.map(|state| Value::from(state.as_str())).unwrap_or(Value::Null));
        map.insert(
            "last_wake".into(),
            self.last_wake
                .clone()
                .map(Value::from)
                .unwrap_or(Value::Null),
        );
        map.insert(
            "last_cron_fire".into(),
            self.last_cron_fire
                .clone()
                .map(Value::from)
                .unwrap_or(Value::Null),
        );
        let mut overlay = Map::new();
        let strings =
            |values: &[String]| Value::Array(values.iter().cloned().map(Value::from).collect());
        overlay.insert(
            "granted_projects".into(),
            strings(&self.overlay.granted_projects),
        );
        overlay.insert(
            "revoked_projects".into(),
            strings(&self.overlay.revoked_projects),
        );
        overlay.insert(
            "granted_can_message".into(),
            strings(&self.overlay.granted_can_message),
        );
        overlay.insert(
            "revoked_can_message".into(),
            strings(&self.overlay.revoked_can_message),
        );
        if let Some(devices) = self.overlay.home_devices {
            overlay.insert("home_devices".into(), Value::Bool(devices));
        }
        if let Some(shared) = self.overlay.shared_memory {
            overlay.insert("shared_memory".into(), Value::Bool(shared));
        }
        map.insert("overlay".into(), Value::Object(overlay));
        map.insert("spend".into(), self.spend.to_json());

        let mut health = Map::new();
        for (platform, status) in &self.platforms {
            health.insert(platform.clone(), Value::from(status.clone()));
        }
        map.insert("platforms".into(), Value::Object(health));
        map.insert("wake_depth".into(), Value::from(self.wake_depth));
        map.insert(
            "held_by".into(),
            self.held_by
                .map(|holder| serde_json::json!({"pid": holder.pid, "started": holder.started}))
                .unwrap_or(Value::Null),
        );
        map.insert(
            "recent_wakes".into(),
            Value::Array(
                self.recent_wakes
                    .iter()
                    .map(|ms| Value::from(*ms))
                    .collect(),
            ),
        );
        map.insert(
            "loaded_version".into(),
            self.loaded_version
                .clone()
                .map(Value::from)
                .unwrap_or(Value::Null),
        );

        let bindings: Vec<Value> = self
            .bindings
            .iter()
            .map(|binding| {
                let mut held = Map::new();
                held.insert(
                    "platform".into(),
                    Value::from(binding.conversation.platform.clone()),
                );
                held.insert(
                    "chat_id".into(),
                    Value::from(binding.conversation.id.clone()),
                );
                held.insert("session".into(), Value::from(binding.session.clone()));
                held.insert("last_active_ts".into(), Value::from(binding.last_active_ts));
                held.insert("session_ended".into(), Value::from(binding.session_ended));
                Value::Object(held)
            })
            .collect();
        map.insert("bindings".into(), Value::Array(bindings));
        Value::Object(map).to_string()
    }

    pub fn from_json(line: &str) -> Option<Record> {
        let value: Value = serde_json::from_str(line).ok()?;
        let map = value.as_object()?;
        let agent = field_text(map, "agent")??;
        let state = match field_text(map, "state")? {
            None => State::Registered,
            Some(raw) => State::parse(&raw)?,
        };
        let overlay = match map.get("overlay") {
            None => super::access::Overlay::default(),
            Some(Value::Object(held)) => super::access::Overlay {
                granted_projects: field_strings(held, "granted_projects")?,
                revoked_projects: field_strings(held, "revoked_projects")?,
                granted_can_message: field_strings(held, "granted_can_message")?,
                revoked_can_message: field_strings(held, "revoked_can_message")?,
                home_devices: match held.get("home_devices") {
                    None => None,
                    Some(Value::Bool(devices)) => Some(*devices),
                    Some(_) => return None,
                },
                shared_memory: match held.get("shared_memory") {
                    None => None,
                    Some(Value::Bool(shared)) => Some(*shared),
                    Some(_) => return None,
                },
            },
            Some(_) => return None,
        };
        let spend = match map.get("spend") {
            None => Spend::default(),
            Some(held) => Spend::from_json(held)?,
        };
        let platforms = match map.get("platforms") {
            None => Vec::new(),
            Some(Value::Object(health)) => health
                .iter()
                .map(|(platform, status)| {
                    status
                        .as_str()
                        .map(|status| (platform.clone(), status.to_string()))
                })
                .collect::<Option<Vec<(String, String)>>>()?,
            Some(_) => return None,
        };
        let wake_depth = match map.get("wake_depth") {
            None => 0,
            Some(Value::Number(held)) => u32::try_from(held.as_u64()?).ok()?,
            Some(_) => return None,
        };
        let held_by = match map.get("held_by") {
            None | Some(Value::Null) => None,
            Some(Value::Object(holder)) => Some(Holder {
                pid: u32::try_from(holder.get("pid")?.as_u64()?).ok()?,
                started: holder.get("started")?.as_u64()?,
            }),
            Some(_) => return None,
        };
        let recent_wakes = match map.get("recent_wakes") {
            None => Vec::new(),
            Some(Value::Array(held)) => held
                .iter()
                .map(Value::as_u64)
                .collect::<Option<Vec<u64>>>()?,
            Some(_) => return None,
        };
        let bindings = match map.get("bindings") {
            None => Vec::new(),
            Some(Value::Array(held)) => held
                .iter()
                .map(|entry| {
                    let entry = entry.as_object()?;
                    Some(super::connector::Binding {
                        conversation: super::platform::Conversation::new(
                            &field_text(entry, "platform")??,
                            &field_text(entry, "chat_id")??,
                        ),
                        agent: agent.clone(),
                        session: field_text(entry, "session")??,
                        last_active_ts: match entry.get("last_active_ts") {
                            Some(Value::Number(held)) => held.as_u64()?,
                            _ => return None,
                        },
                        session_ended: match entry.get("session_ended") {
                            None => false,
                            Some(Value::Bool(held)) => *held,
                            Some(_) => return None,
                        },
                    })
                })
                .collect::<Option<Vec<super::connector::Binding>>>()?,
            Some(_) => return None,
        };
        Some(Record {
            agent,
            state,
            last_wake: nullable_text(map, "last_wake")?,
            last_cron_fire: nullable_text(map, "last_cron_fire")?,
            overlay,
            spend,
            platforms,
            wake_depth,
            recent_wakes,
            loaded_version: nullable_text(map, "loaded_version")?,
            bindings,
            held_by,
            update_waiting: match map.get("update_waiting") { None => false, Some(value) => value.as_bool()? },
            pause_generation: match map.get("pause_generation") { None => 0, Some(value) => value.as_u64()? },
            update_return: match nullable_text(map, "update_return")? { Some(raw) => Some(State::parse(&raw)?), None => None },
        })
    }
}

pub fn load(layout: &Layout) -> std::io::Result<Reading> {
    read_rows_for_query(layout)
}

pub fn read_every_row(layout: &Layout) -> std::io::Result<Vec<Record>> {
    let file = path(layout);
    let read = atomic::read_lines(&file).map_err(|err| {
        std::io::Error::new(
            err.kind(),
            format!(
                "{} could not be read: {err}. Every row is rewritten whenever one \
                 changes, so a rewrite from a reading that did not happen would discard \
                 every row it could not read: the accrued spend, wake counters, platform \
                 bindings and permission overlays of every other agent. Check the \
                 permissions on that file, then run the command again.",
                file.display()
            ),
        )
    })?;
    if read.torn_tail {
        return Err(std::io::Error::other(format!(
            "{} ends mid-line at line {}, so that row cannot be read whole. Every row \
             is rewritten whenever one changes, so a rewrite from a partial reading \
             would discard the rows it could not read: the accrued spend, wake counters, \
             platform bindings and permission overlays of every other agent. Repair or \
             remove that line, then run the command again.",
            file.display(),
            read.lines.len() + 1
        )));
    }
    let mut out = Vec::with_capacity(read.lines.len());
    for (at, line) in read.lines.iter().enumerate() {
        match Record::from_json(line) {
            Some(record) => out.push(record),
            None => {
                let what = match line.trim().is_empty() {
                    true => "is empty",
                    false => "is not an agent row",
                };
                return Err(std::io::Error::other(format!(
                    "{} line {} {what}. Every row is rewritten whenever one changes, so \
                     a rewrite from a partial reading would discard the rows it could \
                     not read: the accrued spend, wake counters, platform bindings and \
                     permission overlays of every other agent. Repair or remove that \
                     line, then run the command again.",
                    file.display(),
                    at + 1
                )));
            }
        }
    }
    Ok(out)
}

pub struct Reading {
    pub records: Vec<Record>,
    pub unread: Vec<String>,
}

impl Reading {
    pub fn every_row_read(&self) -> bool {
        self.unread.is_empty()
    }
}

pub fn read_rows_for_query(layout: &Layout) -> std::io::Result<Reading> {
    let read = atomic::read_lines(&path(layout))?;
    let mut records = Vec::with_capacity(read.lines.len());
    let mut unread = Vec::new();
    for (at, line) in read.lines.iter().enumerate() {
        match Record::from_json(line) {
            Some(record) => records.push(record),
            None => unread.push(format!("line {} is not an agent row", at + 1)),
        }
    }
    if read.torn_tail {
        unread.push(format!(
            "line {} ends mid-line, so its row cannot be read whole",
            read.lines.len() + 1
        ));
    }
    Ok(Reading { records, unread })
}

fn retained_spend_path(layout: &Layout, agent: &str) -> std::path::PathBuf {
    let name: String = agent.as_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    layout.root().join("agent-spend").join(format!("{name}.json"))
}

fn retained_counters(spend: &Spend) -> Spend {
    Spend {
        daily_key: spend.daily_key.clone(),
        daily: spend.daily,
        monthly_key: spend.monthly_key.clone(),
        monthly: spend.monthly,
        daily_unreported: spend.daily_unreported,
        monthly_unreported: spend.monthly_unreported,
        ..Spend::default()
    }
}

fn registered_with_retained_spend(layout: &Layout, agent: &str) -> std::io::Result<Record> {
    let mut record = Record::registered(agent);
    let path = retained_spend_path(layout, agent);
    let read = || -> std::io::Result<Option<Spend>> {
        let text = match crate::security::outbound::read_text_within(&path, 64 * 1024) {
            Ok(text) => text,
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(why) => return Err(why),
        };
        let value: Value = serde_json::from_str(&text)?;
        Spend::from_json(&value).map(Some).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "not a spending record"))
    };
    if let Some(spend) = read().map_err(|why| std::io::Error::other(format!("Retained spend at {} cannot be read: {why}. Preserve this record and repair its contents or permissions before reinstalling or waking the agent. Manual: Agents and teams.", path.display())))? {
        record.spend = retained_counters(&spend);
    }
    Ok(record)
}

pub fn row_of(layout: &Layout, agent: &str) -> Result<Record, String> {
    super::uninstall::require_no_uninstall(layout, agent)?;
    let file = path(layout);
    let reading = read_rows_for_query(layout).map_err(|err| {
        format!(
            "the agent index at {} cannot be read: {err}",
            file.display()
        )
    })?;
    match reading.records.iter().find(|record| record.agent == agent) {
        Some(record) => Ok(record.clone()),
        None if reading.every_row_read() => registered_with_retained_spend(layout, agent).map_err(|why| why.to_string()),
        None => Err(format!(
            "`{agent}` has no row in the agent index at {}, and {} that cannot be read, \
             so one of them may be it: {}. Repair or remove them, then run the command \
             again.",
            file.display(),
            match reading.unread.len() {
                1 => "there is one line".to_string(),
                many => format!("there are {many} lines"),
            },
            reading.unread.join("; ")
        )),
    }
}

pub fn get(layout: &Layout, agent: &str) -> Result<Record, String> {
    row_of(layout, agent)
}

pub fn state_of(layout: &Layout, agent: &str) -> Result<State, String> {
    Ok(row_of(layout, agent)?.state)
}

fn unheld(layout: &Layout, agent: &str, consequence: &str, kind: std::io::ErrorKind) -> String {
    crate::daemon::log::note(
        layout,
        &format!("the agent index could not be held while `{agent}` changed, so nothing was changed: {consequence}."),
    );
    format!(
        "The agent index at {} could not be locked to change `{agent}` ({}), so nothing was changed. The operator can retry once the other change to the index finishes; if it does not, the operator restores the daemon account's access to that folder.",
        path(layout).display(),
        std::io::Error::from(kind)
    )
}

fn put_locked(layout: &Layout, mut record: Record, policy: Policy) -> std::io::Result<()> {
    if !holds_a_transient_state(record.state) {
        record.held_by = None;
    }
    let agent = record.agent.clone();
    let written = write_index(layout, record, policy);
    if let Err(err) = &written {
        crate::daemon::log::note(
            layout,
            &format!(
                "the agent index was NOT written for `{agent}`: {err}. Its accrued spend, wake \
                 counters and platform bindings are as they were before this change. Check the \
                 permissions and free space on {}.",
                path(layout).display()
            ),
        );
    }
    written
}

fn write_index(layout: &Layout, record: Record, _policy: Policy) -> std::io::Result<()> {
    let mut all = read_every_row(layout)?;
    match all.iter_mut().find(|held| held.agent == record.agent) {
        Some(held) => *held = record,
        None => all.push(record),
    }
    let mut body = String::new();
    for held in &all {
        body.push_str(&held.to_json());
        body.push('\n');
    }
    let file = path(layout);
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    atomic::write_replace(&file, body.as_bytes(), Policy::default(), Class::Data)
}

fn amend<T>(
    layout: &Layout,
    agent: &str,
    consequence: &str,
    policy: Policy,
    change: impl FnOnce(&mut Record) -> Result<T, String>,
) -> Result<T, String> {
    let held = crate::storage::lock::exclusive(&path(layout));
    if !held.was_taken() {
        return Err(unheld(layout, agent, consequence, held.refused_kind()));
    }
    let mut record = row_of(layout, agent)?;
    let out = change(&mut record)?;
    put_locked(layout, record, policy)
        .map_err(|err| format!("the agent index was not written: {err}"))?;
    Ok(out)
}

const TAKEN_BACK: &str = "this reads the agent's row, changes it and writes it back, and \
     nothing held a second change off, so one of the two is taken back";


pub fn forget_the_own_agents_health(layout: &Layout, policy: Policy) -> Result<(), String> {
    let held = load(layout).map_err(|err| err.to_string())?;
    if !held.records.iter().any(|record| record.agent == crate::daemon::platforms::THE_OWN_AGENT && !record.platforms.is_empty()) {
        return Ok(());
    }
    amend(layout, crate::daemon::platforms::THE_OWN_AGENT, TAKEN_BACK, policy, |record| {
        record.platforms.clear();
        Ok(())
    })
}

pub fn set_the_own_agents_chat(layout: &Layout, answers: bool, policy: Policy) -> Result<bool, String> {
    amend(layout, crate::daemon::platforms::THE_OWN_AGENT, TAKEN_BACK, policy, |record| {
        record.state = match answers {
            true => State::Registered,
            false => State::Paused,
        };
        Ok(answers)
    })
}

pub fn apply(
    layout: &Layout,
    agent: &str,
    trigger: Trigger,
    policy: Policy,
) -> Result<(State, Transition), String> {
    let held = crate::storage::lock::exclusive(&path(layout));
    if !held.was_taken() {
        return Err(unheld(
            layout,
            agent,
            "this reads the agent's state, decides the next one and writes it back, and \
             nothing held a second trigger off, so one of the two transitions is lost",
            held.refused_kind(),
        ));
    }
    apply_locked(layout, agent, trigger, policy)
}

fn what_works_from(state: State, agent: &str) -> String {
    let working: Vec<String> = [Trigger::Activate, Trigger::Pause, Trigger::Resume, Trigger::Terminate]
        .into_iter()
        .filter(|trigger| super::lifecycle::transition(state, *trigger).is_some())
        .map(|trigger| format!("`resolute agent {} {agent}`", trigger.as_str()))
        .collect();
    match working.as_slice() {
        [] => String::new(),
        [one] => format!(" From {}, {one} does.", state.as_str()),
        many => format!(" From {}: {}.", state.as_str(), many.join(", ")),
    }
}

fn apply_locked(
    layout: &Layout,
    agent: &str,
    trigger: Trigger,
    policy: Policy,
) -> Result<(State, Transition), String> {
    let mut record = row_of(layout, agent)?;
    let trigger = match trigger {
        Trigger::UpdateSucceeded(_) => Trigger::UpdateSucceeded(record.update_return.ok_or_else(|| format!("`{agent}` has no saved service state. Back up and repair its agent index row before retrying."))?),
        Trigger::UpdateFailed(_) => Trigger::UpdateFailed(record.update_return.ok_or_else(|| format!("`{agent}` has no saved service state. Back up and repair its agent index row before retrying."))?),
        other => other,
    };
    let transition = super::lifecycle::transition(record.state, trigger).ok_or_else(|| {
        format!(
            "`{agent}` is {} and there is no {} from there.{}",
            record.state.as_str(),
            trigger.as_str(),
            what_works_from(record.state, agent)
        )
    })?;
    let from = record.state;
    if trigger == Trigger::Update {
        record.update_waiting = true;
        record.update_return = Some(match from { State::Running => State::Dormant, other => other });
    }
    if matches!(trigger, Trigger::UpdateSucceeded(_) | Trigger::UpdateFailed(_) | Trigger::Terminate) {
        record.update_return = None;
        record.update_waiting = false;
    }
    let returning_to_same_pause = matches!(trigger, Trigger::UpdateSucceeded(State::Paused) | Trigger::UpdateFailed(State::Paused));
    if transition.to == State::Paused && from != State::Paused && !returning_to_same_pause {
        record.pause_generation = record.pause_generation.wrapping_add(1);
    }
    record.state = transition.to;
    if holds_a_transient_state(transition.to) && transition.to != from {
        record.held_by = Holder::this_process();
    }
    if record.update_waiting { record.held_by = None; }
    put_locked(layout, record, policy)
        .map_err(|err| format!("the agent index was not written: {err}"))?;
    if matches!(trigger, Trigger::Activate | Trigger::Pause | Trigger::Resume | Trigger::Terminate) {
        crate::daemon::log::note(layout, &format!("`{agent}` went from {} to {} on {}", from.as_str(), transition.to.as_str(), trigger.as_str()));
    }
    Ok((from, transition))
}

pub fn update_lock(layout: &Layout, agent: &str) -> Result<crate::storage::lock::Guard, String> {
    let dir = super::identity::install_dir(layout, agent).ok_or_else(|| "The agent name does not name an installed directory. Run `resolute agent list`.".to_string())?;
    let guard = crate::storage::lock::exclusive(&dir.join(crate::skills::install::UPDATE_GUARD_FILE));
    if !guard.was_taken() {
        return Err(format!("`{agent}` is changing in another process. Retry after it finishes."));
    }
    Ok(guard)
}

pub fn start_migration(layout: &Layout, agent: &str, policy: Policy) -> Result<(), String> {
    amend(layout, agent, TAKEN_BACK, policy, |record| {
        if record.state != State::Updating || !record.update_waiting {
            return Err(format!("`{agent}` has no held update. Run `resolute agent status {agent}`."));
        }
        record.update_waiting = false;
        record.held_by = Holder::this_process();
        Ok(())
    })
}

pub fn complete_update(layout: &Layout, agent: &str, version: &str, policy: Policy) -> Result<Transition, String> {
    amend(layout, agent, TAKEN_BACK, policy, |record| {
        let saved = record.update_return.ok_or_else(|| format!("`{agent}` has no saved service state. Back up and repair its agent index row before retrying."))?;
        let transition = super::lifecycle::transition(record.state, Trigger::UpdateSucceeded(saved)).ok_or_else(|| format!("`{agent}` is not updating. Inspect `resolute agent status {agent}` before retrying."))?;
        record.state = transition.to;
        record.loaded_version = Some(version.to_string());
        record.update_return = None;
        record.update_waiting = false;
        record.held_by = None;
        Ok(transition)
    })
}

pub fn arm_the_always_on(layout: &Layout, policy: Policy) -> Vec<String> {
    let mut said = Vec::new();
    for agent in super::identity::installed(layout).into_iter().filter(|agent| agent.runtime.always_on) {
        let state = match row_of(layout, &agent.name) {
            Ok(row) => row.state,
            Err(why) => {
                said.push(format!("`{}` is always on, and its state cannot be read, so it was not armed: {why}", agent.name));
                continue;
            }
        };
        if state != State::Registered {
            continue;
        }
        match activate(layout, &agent.name, policy) {
            Ok(_) => said.push(format!("`{}` is always on, so it was armed when the daemon started.", agent.name)),
            Err(why) => said.push(format!("`{}` is always on and could not be armed: {why}", agent.name)),
        }
    }
    said
}

pub fn activate(layout: &Layout, agent: &str, policy: Policy) -> Result<State, String> {
    amend(layout, agent, TAKEN_BACK, policy, |record| {
        let to = super::lifecycle::activate_command(record.state).ok_or_else(|| {
            format!(
                "`{agent}` is already {} and cannot be activated.",
                record.state.as_str()
            )
        })?;
        record.state = to;
        Ok(to)
    })
}

pub fn install(layout: &Layout, agent: &str, policy: Policy) -> std::io::Result<State> {
    super::uninstall::require_no_uninstall(layout, agent).map_err(std::io::Error::other)?;
    let held = crate::storage::lock::exclusive(&path(layout));
    if !held.was_taken() {
        return Err(std::io::Error::other(unheld(layout, agent, TAKEN_BACK, held.refused_kind())));
    }
    let records = read_every_row(layout)?;
    let record = match records.iter().find(|record| record.agent == agent) {
        Some(record) => record.clone(),
        None => registered_with_retained_spend(layout, agent)?,
    };
    let state = record.state;
    let known_already = records.iter().any(|record| record.agent == agent);
    put_locked(layout, record, policy)?;
    crate::daemon::log::note(
        layout,
        &match known_already {
            true => format!("`{agent}` was installed over the agent of that name"),
            false => format!("`{agent}` was installed"),
        },
    );
    Ok(state)
}

pub fn record_loaded_version(
    layout: &Layout,
    agent: &str,
    version: &str,
    policy: Policy,
) -> Result<(), String> {
    amend(layout, agent, TAKEN_BACK, policy, |record| {
        record.loaded_version = Some(version.to_string());
        Ok(())
    })
}

pub fn forget(layout: &Layout, agent: &str, policy: Policy) -> std::io::Result<()> {
    let held = crate::storage::lock::exclusive(&path(layout));
    if !held.was_taken() {
        return Err(std::io::Error::new(held.refused_kind(), format!("The index could not be held while `{agent}` was forgotten. The removal record is kept; retry after repairing the index's permissions or after the other writer finishes.")));
    }
    let mut all = read_every_row(layout)?;
    if let Some(record) = all.iter().find(|record| record.agent == agent) {
        let retained = retained_spend_path(layout, agent);
        if let Some(parent) = retained.parent() {
            use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(parent)?;
            let directory = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(parent)?;
            directory.set_permissions(std::fs::Permissions::from_mode(0o700))?;
        }
        atomic::write_replace(&retained, retained_counters(&record.spend).to_json().to_string().as_bytes(), policy, Class::Private)?;
    }
    let before = all.len();
    all.retain(|held| held.agent != agent);
    if all.len() == before {
        return Ok(());
    }
    let mut body = String::new();
    for held in &all {
        body.push_str(&held.to_json());
        body.push('\n');
    }
    let file = path(layout);
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    atomic::write_replace(&file, body.as_bytes(), policy, Class::Private)?;
    crate::daemon::log::note(layout, &format!("`{agent}` was removed"));
    Ok(())
}

pub fn binding_for(
    layout: &Layout,
    agent: &str,
    platform: &str,
    chat_id: &str,
) -> Result<Option<super::connector::Binding>, String> {
    Ok(get(layout, agent)?.bindings.into_iter().find(|binding| {
        binding.conversation.platform == platform && binding.conversation.id == chat_id
    }))
}

pub fn bind_conversation(
    layout: &Layout,
    binding: super::connector::Binding,
    policy: Policy,
) -> std::io::Result<()> {
    let agent = binding.agent.clone();
    amend(layout, &agent, TAKEN_BACK, policy, |record| {
        match record
            .bindings
            .iter_mut()
            .find(|held| held.conversation == binding.conversation)
        {
            Some(held) => *held = binding,
            None => record.bindings.push(binding),
        }
        Ok(())
    })
    .map_err(std::io::Error::other)
}

pub fn unbind_conversation(
    layout: &Layout,
    agent: &str,
    conversation: &super::platform::Conversation,
    policy: Policy,
) -> Result<Option<String>, String> {
    amend(layout, agent, TAKEN_BACK, policy, |record| {
        Ok(record
            .bindings
            .iter()
            .position(|held| held.conversation == *conversation)
            .map(|at| record.bindings.remove(at).session))
    })
}

pub fn set_wake_depth(
    layout: &Layout,
    agent: &str,
    depth: u32,
    policy: Policy,
) -> std::io::Result<()> {
    amend(layout, agent, TAKEN_BACK, policy, |record| {
        record.wake_depth = depth;
        Ok(())
    })
    .map_err(std::io::Error::other)
}

pub fn note_wake(layout: &Layout, agent: &str, now_ms: u64, policy: Policy) -> std::io::Result<()> {
    amend(layout, agent, TAKEN_BACK, policy, |record| {
        let floor = now_ms.saturating_sub(super::admission::RATE_WINDOW_MS);
        record.recent_wakes.retain(|started| *started >= floor);
        record.recent_wakes.push(now_ms);
        Ok(())
    })
    .map_err(std::io::Error::other)
}

const HEALTH_KEPT_AT_EACH_END: usize = 1024;

fn health_within_bounds(health: &str) -> String {
    if health.len() <= HEALTH_KEPT_AT_EACH_END * 2 {
        return health.to_string();
    }
    let head_end = crate::cli::ui::sanitize::cluster_start_at_or_before(health, HEALTH_KEPT_AT_EACH_END);
    let tail_start = crate::cli::ui::sanitize::cluster_start_at_or_after(health, health.len() - HEALTH_KEPT_AT_EACH_END);
    format!("{} [... {} bytes left out ...] {}", &health[..head_end], tail_start - head_end, &health[tail_start..])
}

pub fn record_platform_health(
    layout: &Layout,
    agent: &str,
    platform: &str,
    health: &str,
    policy: Policy,
) -> std::io::Result<()> {
    let health = health_within_bounds(health);
    let health = health.as_str();
    amend(layout, agent, TAKEN_BACK, policy, |record| {
        match record
            .platforms
            .iter_mut()
            .find(|(held, _)| held == platform)
        {
            Some(entry) => entry.1 = health.to_string(),
            None => record
                .platforms
                .push((platform.to_string(), health.to_string())),
        }
        Ok(())
    })
    .map_err(std::io::Error::other)
}

pub fn amend_access(
    layout: &Layout,
    agent: &str,
    change: impl FnOnce(&mut super::access::Overlay) -> Result<(), String>,
    policy: Policy,
) -> Result<super::access::Overlay, String> {
    amend(layout, agent, TAKEN_BACK, policy, |record| {
        change(&mut record.overlay)?;
        Ok(record.overlay.clone())
    })
}

pub fn add_model_spend(
    layout: &Layout,
    agent: &str,
    model: &str,
    cost: Option<f64>,
    unreported: bool,
    now: &str,
    policy: Policy,
) -> std::io::Result<()> {
    add_spend(layout, agent, cost, unreported, now, policy)?;
    if !model.is_empty() && let Some(cost) = cost.or_else(|| (!unreported).then_some(0.0)) {
        super::access::note_a_call_cost(agent, model, cost);
    }
    Ok(())
}

pub fn add_spend(
    layout: &Layout,
    agent: &str,
    cost: Option<f64>,
    unreported: bool,
    now: &str,
    policy: Policy,
) -> std::io::Result<()> {
    if cost.is_none() && !unreported {
        return Ok(());
    }
    amend(layout, agent, TAKEN_BACK, policy, |record| {
        if let Some(cost) = cost {
            record.spend.add(cost, now);
        }
        if unreported {
            record.spend.add_an_unreported_turn(now);
        }
        Ok(())
    })
    .map_err(std::io::Error::other)
}

pub fn set_budget_override(
    layout: &Layout,
    agent: &str,
    amount: f64,
    now: &str,
    policy: Policy,
) -> std::io::Result<Option<String>> {
    amend(layout, agent, TAKEN_BACK, policy, |record| {
        record.spend.override_amount = amount;
        record.spend.override_daily_key = daily_key(now);
        record.spend.override_monthly_key = monthly_key(now);
        Ok(())
    })
    .map_err(std::io::Error::other)?;
    Ok(crate::security::trust_log::note_a_spending_override(layout, agent, amount, &daily_key(now), &monthly_key(now)))
}

pub fn record_wake(layout: &Layout, agent: &str, ts: &str, policy: Policy) -> std::io::Result<()> {
    amend(layout, agent, TAKEN_BACK, policy, |record| {
        record.last_wake = Some(ts.to_string());
        Ok(())
    })
    .map_err(std::io::Error::other)
}

pub fn record_cron_fire(
    layout: &Layout,
    agent: &str,
    ts: &str,
    policy: Policy,
) -> std::io::Result<()> {
    let held = crate::storage::lock::exclusive(&path(layout));
    if !held.was_taken() {
        return Err(std::io::Error::new(held.refused_kind(), "the agent index could not be held to record the firing"));
    }
    let mut record = row_of(layout, agent).map_err(std::io::Error::other)?;
    record.last_cron_fire = Some(ts.to_string());
    put_locked(layout, record, policy)
}

pub fn wake_begins(layout: &Layout, agent: &str, policy: Policy) -> Result<State, String> {
    let held = crate::storage::lock::exclusive(&path(layout));
    if !held.was_taken() {
        return Err(unheld(
            layout,
            agent,
            "this reads the agent's state and writes the transitions it decides from \
             it, so a change arriving between the two makes the wake refuse a \
             transition it should have made, or drops another agent's record from the \
             file it rewrites",
            held.refused_kind(),
        ));
    }
    let mut state = state_of(layout, agent)?;
    if state == State::Running && nobody_holds(&row_of(layout, agent)?) {
        let (to, line) = let_go_locked(layout, agent, policy)?;
        crate::daemon::log::note(layout, &line);
        state = to;
    }
    if state == State::Running {
        return Ok(State::Running);
    }
    if state == State::Active {
        apply_locked(layout, agent, Trigger::ActivationComplete, policy)?;
    }
    apply_locked(layout, agent, Trigger::ScheduleFires, policy).map(|(_, t)| t.to)
}

fn let_go_of_a_dead_wake(record: &mut Record) -> String {
    let to = super::lifecycle::after_session_failure(State::Running);
    record.state = to;
    format!(
        "`{}` was running a wake that no process runs any more, so the wake did not \
         finish; it is {}, as a failed wake leaves it, and its next schedule wakes it.",
        record.agent,
        to.as_str()
    )
}

fn let_go_locked(layout: &Layout, agent: &str, policy: Policy) -> Result<(State, String), String> {
    let mut record = row_of(layout, agent)?;
    let line = let_go_of_a_dead_wake(&mut record);
    let to = record.state;
    put_locked(layout, record, policy).map_err(|err| format!("the agent index was not written: {err}"))?;
    Ok((to, line))
}

pub fn let_go_of_agents_a_stopped_daemon_left(layout: &Layout, policy: Policy) -> Vec<String> {
    let mut said = crate::cli::team_cmd::recover_agent_uninstalls(layout);
    said.extend(crate::storage::finish_earlier_removals(layout.root()));
    let reading = match load(layout) {
        Ok(reading) => reading,
        Err(why) => { said.push(format!("The agent index at {} could not be read: {why}. No held agents were released.", path(layout).display())); return said; },
    };
    for why in &reading.unread { said.push(format!("The agent index at {} is unreadable: {why}. The agents those rows held were not released.", path(layout).display())); }
    for record in reading.records {
        if record.update_waiting || !holds_a_transient_state(record.state) || !nobody_holds(&record) {
            continue;
        }
        let agent = record.agent.clone();
        match record.state {
            State::Running => {
                let released = amend(layout, &agent, TAKEN_BACK, policy, |row| {
                    Ok((row.state == State::Running && nobody_holds(row)).then(|| let_go_of_a_dead_wake(row)))
                });
                if let Ok(Some(line)) = released {
                    said.push(line);
                }
            }
            _ => {
                if let Ok((_, transition)) = apply(layout, &agent, Trigger::UpdateFailed(crate::agents::lifecycle::State::Active), policy) {
                    said.push(format!(
                        "`{agent}` was being updated by a process that no longer runs, so the update did \
                         not finish; it is {}. `resolute agent update {agent}` tries again.",
                        transition.to.as_str()
                    ));
                }
            }
        }
    }
    said
}

pub fn wake_ends(layout: &Layout, agent: &str, failed: bool, policy: Policy) -> Result<(), String> {
    let finish = || {
        let held = crate::storage::lock::exclusive(&path(layout));
        if !held.was_taken() {
            return Err(format!("the agent index could not be held to record wake completion: {}", std::io::Error::from(held.refused_kind())));
        }
        if super::inflight::sessions_open(agent) > 0 {
            return Ok(());
        }
        let mut record = row_of(layout, agent)?;
        record.wake_depth = 0;
        if failed {
            record.state = super::lifecycle::after_session_failure(record.state);
        }
        put_locked(layout, record, policy).map_err(|why| why.to_string())?;
        if !failed && state_of(layout, agent)? == State::Running {
            apply_locked(layout, agent, Trigger::AllSessionsComplete, policy)?;
        }
        Ok(())
    };
    finish().or_else(|_| finish())
}

#[cfg(test)]
mod tests {
    #[test]
    fn saved_current_period_unknown_spend_is_not_loaded_as_zero() {
        for period in ["daily", "monthly"] {
            let mut value = Spend::default().to_json();
            value[format!("{period}_key")] = "current-period".into();
            value[period] = serde_json::Value::Null;
            assert!(Spend::from_json(&value).is_none());
            value[period] = 0.0.into();
            assert!(Spend::from_json(&value).is_some());
            value.as_object_mut().unwrap().remove(&format!("{period}_unreported"));
            assert!(Spend::from_json(&value).is_none());
        }
    }

    #[test]
    fn daemon_start_finishes_what_a_crashed_removal_set_aside() {
        let home = crate::storage::scratch::root().join(format!("removal-orphan-start-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let mut ended = std::process::Command::new("true").spawn().unwrap();
        let pid = ended.id();
        ended.wait().unwrap();
        let orphans: Vec<_> = ["team", "model", "plugin"].iter().map(|kind| home.join(format!(".{kind}-removing-{pid}-3"))).collect();
        for orphan in &orphans {
            std::fs::create_dir_all(orphan.join("inner")).unwrap();
            std::fs::write(orphan.join("inner").join("left.txt"), "left by a crash").unwrap();
        }
        let running = home.join(".team-removing-1-3");
        let agent_aside = home.join(format!(".agent-removing-{pid}-3"));
        std::fs::create_dir_all(&running).unwrap();
        std::fs::create_dir_all(&agent_aside).unwrap();
        let layout = crate::storage::Layout::at(&home);
        let said = super::let_go_of_agents_a_stopped_daemon_left(&layout, crate::storage::perms::Policy::default());
        let left: Vec<_> = orphans.iter().filter(|orphan| orphan.exists()).cloned().collect();
        let (running_kept, agent_kept) = (running.exists(), agent_aside.exists());
        std::fs::remove_dir_all(&home).unwrap();
        assert!(left.is_empty(), "daemon start left what crashed removals set aside: {left:?} {said:?}");
        assert!(running_kept, "a set-aside folder whose process is still running was taken at daemon start");
        assert!(agent_kept, "an agent uninstall's own set-aside folder was taken by the package sweep");
    }

    #[test]
    fn authority_index_keeps_its_mode_under_a_loose_data_policy() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("authority-mode-{}-{:?}", std::process::id(), std::thread::current().id()));
        let layout = crate::storage::Layout::at(&root);
        let policy = crate::storage::perms::Policy::from_config(Some("0640")).unwrap();
        super::install(&layout, "example", policy).unwrap();
        let created = std::fs::metadata(super::path(&layout)).unwrap().permissions().mode() & 0o777;
        super::set_budget_override(&layout, "example", 50.0, "", policy).unwrap();
        let amended = std::fs::metadata(super::path(&layout)).unwrap().permissions().mode() & 0o777;
        super::forget(&layout, "example", policy).unwrap();
        let removed = std::fs::metadata(super::path(&layout)).unwrap().permissions().mode() & 0o777;
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!([created, amended, removed], [0o600; 3], "an authority index must never be writable by the data group");
    }

    use super::*;

    #[test]
    fn a_refused_lifecycle_step_names_the_ones_that_work_from_there() {
        let terminated = what_works_from(State::Terminated, "scout");
        assert!(
            terminated.contains("`resolute agent activate scout`") && !terminated.contains("resume"),
            "a terminated agent's refusal does not name the step that brings it back: {terminated}"
        );
        let paused = what_works_from(State::Paused, "scout");
        assert!(
            paused.contains("`resolute agent resume scout`") && paused.contains("`resolute agent terminate scout`"),
            "the control failed: a paused agent's steps are not named: {paused}"
        );
    }

    fn functions(product: &str) -> Vec<(&str, &str)> {
        let mut out = Vec::new();
        let mut at = 0usize;
        while let Some(found) = [product[at..].find("\nfn "), product[at..].find("\npub fn ")]
            .into_iter()
            .flatten()
            .min()
        {
            let start = at + found + 1;
            let after = &product[start..];
            let head = after.find("fn ").map(|i| start + i + 3).unwrap_or(start);
            let name_end = product[head..]
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .map(|i| head + i)
                .unwrap_or(product.len());
            let body_end = product[name_end..]
                .find("\n}\n")
                .map(|i| name_end + i)
                .unwrap_or(product.len());
            out.push((&product[head..name_end], &product[name_end..body_end]));
            at = body_end.max(start + 1);
        }
        out
    }

    #[test]
    fn two_changes_to_one_row_at_once_both_survive() {
        let layout = scratch("concurrent-amend");
        let policy = Policy::default();
        install(&layout, "scout", policy).expect("the row is there");

        let runs = 40;
        std::thread::scope(|threads| {
            threads.spawn(|| {
                for _ in 0..runs {
                    add_spend(&layout, "scout", Some(1.0), false, &crate::events::clock::iso8601(1_577_923_200), policy)
                        .expect("the spend is recorded");
                }
            });
            threads.spawn(|| {
                for at in 0..runs {
                    note_wake(&layout, "scout", 1_000 + at as u64, policy)
                        .expect("the wake is noted");
                }
            });
        });

        let record = row_of(&layout, "scout").expect("the row reads back");
        assert_eq!(
            record.spend.today(&crate::events::clock::iso8601(1_577_923_200)),
            runs as f64,
            "spend recorded beside another change to the same row was taken back"
        );
        assert_eq!(
            record.recent_wakes.len(),
            runs,
            "a wake noted beside another change to the same row was taken back"
        );
    }

    #[test]
    fn a_row_is_read_and_written_back_in_one_place_only() {
        let source = include_str!("index.rs");
        let product = crate::reachability::strip_test_blocks(source);
        let product = product.as_str();

        let found = functions(product);
        assert!(
            found.len() > 30,
            "the scan enumerated {} functions in this file, so it is reading \
             nothing and would report every read and write held together",
            found.len()
        );

        let mut readers: Vec<&str> = Vec::new();
        for (name, body) in &found {
            let reads = body.contains("row_of(layout") || body.contains("load(layout)");
            let writes = body.contains("put_locked(layout");
            if reads && writes && !["amend", "apply_locked", "let_go_locked", "install", "wake_ends", "record_cron_fire"].contains(name) {
                readers.push(name);
            }
        }
        assert!(
            readers.is_empty(),
            "these read a row and write it back themselves, so the read sits \
             outside the hold the write takes and a change landing between the \
             two is taken back. Ask `amend`:\n  {}",
            readers.join("\n  ")
        );

        let mut holders: Vec<&str> = found
            .iter()
            .filter(|(_, body)| body.contains("lock::exclusive(&path(layout))"))
            .map(|(name, _)| *name)
            .collect();
        holders.sort_unstable();
        assert_eq!(
            holders,
            vec!["amend", "apply", "forget", "install", "record_cron_fire", "wake_begins", "wake_ends"],
            "the hold on the index belongs to the functions that read a row and write \
             one back, and to no others: one missing is a read and a write standing \
             apart, and one added without being named here is a hold nobody has \
             looked at"
        );
    }

    #[test]
    fn every_index_write_without_the_lock_names_what_it_risks() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-index-unlocked-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = Layout::at(&dir);
        let policy = Policy::default();
        let agent = "scout";

        let index = path(&layout);
        std::fs::create_dir_all(index.parent().expect("a parent")).unwrap();
        let blocked = crate::storage::lock::lock_file_of(&index).unwrap();
        std::fs::create_dir(&blocked).unwrap();
        assert!(
            !crate::storage::lock::exclusive(&index).was_taken(),
            "the lock was taken anyway, so this measures nothing"
        );

        let refused = [
            amend(&layout, agent, TAKEN_BACK, policy, |_| Ok(())).map(|_| ()),
            apply(&layout, agent, Trigger::ScheduleFires, policy).map(|_| ()),
            wake_begins(&layout, agent, policy).map(|_| ()),
        ];
        for answer in &refused {
            assert!(
                answer.as_ref().is_err_and(|why| why.contains("nothing was changed")),
                "an index write was made without the lock: {answer:?}"
            );
        }
        assert!(!index.exists(), "a write refused for want of the lock still wrote the index");

        let said = std::fs::read_to_string(layout.root().join("daemon.log")).unwrap_or_default();
        for risk in [
            TAKEN_BACK,
            "one of the two transitions is lost",
            "drops another agent's record from the file it rewrites",
        ] {
            assert!(
                said.contains(risk),
                "an index write made without the lock did not say what it risks \
                 ({risk}): {said}"
            );
        }
        assert!(
            said.contains(agent),
            "the notes do not name the agent they are about: {said}"
        );
        std::fs::remove_dir(&blocked).unwrap();
        std::fs::remove_file(layout.root().join("daemon.log")).unwrap();
        assert!(
            crate::storage::lock::exclusive(&index).was_taken(),
            "the lock is still refused, so the quiet case below proves nothing"
        );
        amend(&layout, agent, TAKEN_BACK, policy, |_| Ok(())).expect("the index is written");
        let quiet = std::fs::read_to_string(layout.root().join("daemon.log")).unwrap_or_default();
        assert!(
            !quiet.contains("could not be opened or claimed"),
            "a write that DID hold the lock reported that it did not, so the note says \
             nothing about whether anything is wrong: {quiet}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_index_write_says_so_rather_than_going_quiet() {
        use std::os::unix::fs::PermissionsExt;
        let layout = scratch("unwritable");
        std::fs::create_dir_all(layout.agents()).unwrap();
        std::fs::set_permissions(layout.agents(), std::fs::Permissions::from_mode(0o555)).unwrap();

        let result = put_locked(&layout, Record::registered("scout"), Policy::default());

        let _ = std::fs::set_permissions(layout.agents(), std::fs::Permissions::from_mode(0o755));

        assert!(
            result.is_err(),
            "a read-only directory did not fail the write, so nothing was measured"
        );
        let log = std::fs::read_to_string(layout.root().join("daemon.log")).unwrap_or_default();
        assert!(
            log.contains("the agent index was NOT written for `scout`"),
            "the failure was swallowed: {log:?}"
        );
        assert!(
            log.contains("accrued spend") && log.contains("free space"),
            "the report does not say what was lost or what to check: {log:?}"
        );
    }

    #[test]
    fn a_write_that_works_reports_nothing() {
        let layout = scratch("writable");
        put_locked(&layout, Record::registered("scout"), Policy::default()).unwrap();
        let log = std::fs::read_to_string(layout.root().join("daemon.log")).unwrap_or_default();
        assert!(
            !log.contains("was NOT written"),
            "a successful write reported a failure: {log:?}"
        );
    }

    fn scratch(tag: &str) -> Layout {
        let at = crate::storage::scratch::root().join(format!(
            "resolute-agentindex-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).unwrap();
        Layout::at(at)
    }

    fn clean(layout: &Layout) {
        let _ = std::fs::remove_dir_all(layout.agents());
    }

    #[test]
    fn an_agent_with_no_line_is_registered_because_that_is_what_install_leaves() {
        let layout = scratch("default");
        assert_eq!(state_of(&layout, "scout").unwrap(), State::Registered);
        assert_eq!(get(&layout, "scout").unwrap().last_wake, None);
        clean(&layout);
    }

    #[test]
    fn activating_arms_the_agent_and_the_answer_survives_the_process() {
        let layout = scratch("activate");
        assert!(!state_of(&layout, "scout").unwrap().armed());
        assert_eq!(
            activate(&layout, "scout", Policy::default()).unwrap(),
            State::Active
        );
        assert_eq!(state_of(&layout, "scout").unwrap(), State::Active);
        assert!(state_of(&layout, "scout").unwrap().armed());
        clean(&layout);
    }

    #[test]
    fn a_terminated_agent_reactivates_in_one_command() {
        let layout = scratch("reactivate");
        activate(&layout, "scout", Policy::default()).unwrap();
        apply(&layout, "scout", Trigger::Terminate, Policy::default()).unwrap();
        assert_eq!(state_of(&layout, "scout").unwrap(), State::Terminated);
        assert_eq!(
            activate(&layout, "scout", Policy::default()).unwrap(),
            State::Active
        );
        clean(&layout);
    }

    #[test]
    fn a_transition_the_table_refuses_changes_nothing_on_disk() {
        let layout = scratch("refused");
        activate(&layout, "scout", Policy::default()).unwrap();
        assert!(apply(&layout, "scout", Trigger::Resume, Policy::default()).is_err());
        assert_eq!(state_of(&layout, "scout").unwrap(), State::Active);
        clean(&layout);
    }

    fn held_by_a_process_that_is_gone(layout: &Layout, agent: &str) {
        amend(layout, agent, TAKEN_BACK, Policy::default(), |row| {
            row.held_by = Some(Holder { pid: std::process::id(), started: u64::MAX });
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn an_agent_left_running_or_updating_by_a_process_that_is_gone_is_let_go_and_a_live_one_is_not() {
        let layout = scratch("crash-left");
        activate(&layout, "scout", Policy::default()).unwrap();
        assert_eq!(wake_begins(&layout, "scout", Policy::default()).unwrap(), State::Running);
        held_by_a_process_that_is_gone(&layout, "scout");
        activate(&layout, "courier", Policy::default()).unwrap();
        apply(&layout, "courier", Trigger::ActivationComplete, Policy::default()).unwrap();
        apply(&layout, "courier", Trigger::Update, Policy::default()).unwrap();
        start_migration(&layout, "courier", Policy::default()).unwrap();
        held_by_a_process_that_is_gone(&layout, "courier");
        activate(&layout, "live", Policy::default()).unwrap();
        assert_eq!(wake_begins(&layout, "live", Policy::default()).unwrap(), State::Running);
        activate(&layout, "idle", Policy::default()).unwrap();

        let said = let_go_of_agents_a_stopped_daemon_left(&layout, Policy::default());

        assert_eq!(state_of(&layout, "scout").unwrap(), State::Dormant);
        assert_eq!(state_of(&layout, "courier").unwrap(), State::Paused);
        assert_eq!(
            state_of(&layout, "live").unwrap(),
            State::Running,
            "a wake this process is still running was let go under it"
        );
        assert_eq!(state_of(&layout, "idle").unwrap(), State::Active, "an agent nothing held was moved");
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said.iter().any(|line| line.contains("`scout` was running a wake that no process runs any more")));
        assert!(said.iter().any(|line| line.contains("`courier` was being updated by a process that no longer runs")));
        assert_eq!(get(&layout, "scout").unwrap().held_by, None, "a let-go agent still names a holder");
        clean(&layout);
    }

    #[test]
    fn a_wake_of_an_agent_whose_last_wake_died_with_its_process_runs() {
        let layout = scratch("wake-after-death");
        activate(&layout, "scout", Policy::default()).unwrap();
        assert_eq!(wake_begins(&layout, "scout", Policy::default()).unwrap(), State::Running);
        let holder = get(&layout, "scout").unwrap().held_by.expect("a wake names the process running it");
        assert_eq!(holder.pid, std::process::id());
        assert!(holder.still_runs());
        held_by_a_process_that_is_gone(&layout, "scout");

        assert_eq!(wake_begins(&layout, "scout", Policy::default()).unwrap(), State::Running);
        assert_eq!(
            get(&layout, "scout").unwrap().held_by.map(|held| held.started),
            Holder::this_process().map(|held| held.started),
            "the new wake did not take the agent over"
        );
        clean(&layout);
    }

    #[test]
    fn a_completion_retries_the_companion_lock_once() {
        let layout = scratch("completion-retry");
        activate(&layout, "retryscout", Policy::default()).unwrap();
        wake_begins(&layout, "retryscout", Policy::default()).unwrap();
        let held = crate::storage::lock::exclusive(&path(&layout));
        assert!(held.was_taken());
        let worker_layout = layout.clone();
        let worker = std::thread::spawn(move || format!("{:?}", wake_ends(&worker_layout, "retryscout", false, Policy::default())));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(40);
        while crate::storage::lock::waiters_seen_on(&path(&layout)) < 2 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let waited = crate::storage::lock::waiters_seen_on(&path(&layout));
        let before = state_of(&layout, "retryscout").unwrap();
        drop(held);
        let answer = worker.join().unwrap();
        assert_eq!(waited, 2, "completion never retried the lock");
        assert_eq!(before, State::Running, "completion wrote without the lock");
        assert_eq!(answer, "Ok(())");
        assert_eq!(state_of(&layout, "retryscout").unwrap(), State::Dormant);
        clean(&layout);
    }

    #[test]
    fn a_change_that_cannot_hold_the_index_refuses_and_writes_nothing() {
        let layout = scratch("unheld-refuses");
        activate(&layout, "scout", Policy::default()).unwrap();
        let before = std::fs::read(path(&layout)).unwrap();
        let held = crate::storage::lock::exclusive(&path(&layout));
        assert!(held.was_taken());
        let refused = apply(&layout, "scout", Trigger::Pause, Policy::default());
        let after = std::fs::read(path(&layout)).unwrap();
        drop(held);
        assert!(refused.as_ref().is_err_and(|why| why.contains("nothing was changed")), "a transition was acknowledged without the index lock: {refused:?}");
        assert_eq!(before, after, "the index was rewritten without its lock");
        assert!(apply(&layout, "scout", Trigger::Pause, Policy::default()).is_ok(), "control: the same transition with the lock free was refused");
        clean(&layout);
    }

    #[test]
    fn an_exhausted_completion_returns_failure_without_writing() {
        crate::storage::lock::LOCK_WAIT_IN_THIS_TEST.with(|wait| wait.set(Some(std::time::Duration::from_millis(300))));
        let layout = scratch("completion-exhausted");
        activate(&layout, "scout", Policy::default()).unwrap();
        wake_begins(&layout, "scout", Policy::default()).unwrap();
        let before = std::fs::read(path(&layout)).unwrap();
        let held = crate::storage::lock::exclusive(&path(&layout));
        assert!(held.was_taken());
        let result = format!("{:?}", wake_ends(&layout, "scout", false, Policy::default()));
        let after = std::fs::read(path(&layout)).unwrap();
        drop(held);
        assert!(result.starts_with("Err(\"the agent index could not be held to record wake completion: timed out\")"), "completion hid the failure: {result}");
        assert_eq!(before, after, "completion wrote without a lock");
        assert_eq!(crate::storage::lock::waiters_seen_on(&path(&layout)), 2);
        assert_eq!(format!("{:?}", wake_ends(&layout, "scout", false, Policy::default())), "Ok(())");
        assert_eq!(state_of(&layout, "scout").unwrap(), State::Dormant);
        clean(&layout);
    }

    #[test]
    fn a_wake_runs_the_agent_and_puts_it_back_to_sleep() {
        let layout = scratch("wake");
        activate(&layout, "index-scout", Policy::default()).unwrap();
        assert_eq!(
            wake_begins(&layout, "index-scout", Policy::default()).unwrap(),
            State::Running
        );
        wake_ends(&layout, "index-scout", false, Policy::default()).unwrap();
        assert_eq!(state_of(&layout, "index-scout").unwrap(), State::Dormant);
        assert_eq!(
            wake_begins(&layout, "index-scout", Policy::default()).unwrap(),
            State::Running
        );
        clean(&layout);
    }

    #[test]
    fn a_wake_whose_ending_the_index_could_not_record_says_so() {
        use std::os::unix::fs::PermissionsExt;
        let layout = scratch("wake-unrecorded");
        activate(&layout, "index-scout", Policy::default()).unwrap();
        assert_eq!(wake_begins(&layout, "index-scout", Policy::default()).unwrap(), State::Running);
        let index = path(&layout);
        std::fs::set_permissions(&index, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read(&index).is_ok();
        let result = wake_ends(&layout, "index-scout", false, Policy::default());
        std::fs::set_permissions(&index, std::fs::Permissions::from_mode(0o600)).unwrap();
        let still = state_of(&layout, "index-scout").unwrap();
        clean(&layout);
        if readable_anyway {
            crate::enforcement::stood_down(
                "an agent index this account may not read",
                Some("this account read a mode-000 file, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert_eq!(still, State::Running, "the case was not staged: the index recorded the ending");
        assert!(result.is_err(), "completion concealed an unwritable index: {result:?}");
    }

    #[test]
    fn a_failed_session_returns_the_agent_to_dormant_rather_than_leaving_it_running() {
        let layout = scratch("failed");
        activate(&layout, "index-scout", Policy::default()).unwrap();
        wake_begins(&layout, "index-scout", Policy::default()).unwrap();
        wake_ends(&layout, "index-scout", true, Policy::default()).unwrap();
        assert_eq!(state_of(&layout, "index-scout").unwrap(), State::Dormant);
        clean(&layout);
    }

    #[test]
    fn a_paused_agent_stays_paused_when_its_session_ends() {
        let layout = scratch("pausedend");
        activate(&layout, "index-scout", Policy::default()).unwrap();
        wake_begins(&layout, "index-scout", Policy::default()).unwrap();
        apply(&layout, "index-scout", Trigger::Pause, Policy::default()).unwrap();
        wake_ends(&layout, "index-scout", false, Policy::default()).unwrap();
        assert_eq!(state_of(&layout, "index-scout").unwrap(), State::Paused);
        wake_ends(&layout, "index-scout", true, Policy::default()).unwrap();
        assert_eq!(state_of(&layout, "index-scout").unwrap(), State::Paused);
        clean(&layout);
    }

    #[test]
    fn one_agents_state_does_not_disturb_anothers() {
        let layout = scratch("many");
        activate(&layout, "scout", Policy::default()).unwrap();
        activate(&layout, "writer", Policy::default()).unwrap();
        apply(&layout, "writer", Trigger::Pause, Policy::default()).unwrap();
        assert_eq!(state_of(&layout, "scout").unwrap(), State::Active);
        assert_eq!(state_of(&layout, "writer").unwrap(), State::Paused);
        assert_eq!(load(&layout).unwrap().records.len(), 2);
        clean(&layout);
    }

    #[test]
    fn a_wake_is_remembered_for_the_status_line() {
        let layout = scratch("lastwake");
        activate(&layout, "scout", Policy::default()).unwrap();
        record_wake(&layout, "scout", &crate::events::clock::iso8601(1_596_747_600), Policy::default()).unwrap();
        assert_eq!(
            get(&layout, "scout").unwrap().last_wake.as_deref(),
            Some(crate::events::clock::iso8601(1_596_747_600).as_str())
        );
        wake_begins(&layout, "scout", Policy::default()).unwrap();
        assert_eq!(
            get(&layout, "scout").unwrap().last_wake.as_deref(),
            Some(crate::events::clock::iso8601(1_596_747_600).as_str())
        );
        clean(&layout);
    }

    #[test]
    fn a_peers_whole_error_page_is_not_kept_as_the_channels_health() {
        let layout = scratch("health-bounded");
        activate(&layout, "scout", Policy::default()).unwrap();
        let page = format!("<html><body>{}</body></html>", "\u{e9}proxy error ".repeat(80_000));
        let repair = "Put a valid token in `platforms.telegram.token`, then restart the daemon with `resolute daemon restart`.";
        let said = format!("down: telegram refused the bot token ({page}). {repair}");
        record_platform_health(&layout, "scout", "telegram", &said, Policy::default()).unwrap();
        record_platform_health(&layout, "scout", "discord", "down: Discord closed the gateway with 4014.", Policy::default()).unwrap();
        let held = get(&layout, "scout").unwrap().platforms;
        let kept = held.iter().find(|(platform, _)| platform == "telegram").map(|(_, health)| health.clone()).unwrap_or_default();
        eprintln!("measured a {} byte health reason kept as {} bytes", said.len(), kept.len());
        assert!(held.iter().any(|(platform, health)| platform == "discord" && health == "down: Discord closed the gateway with 4014."), "the control failed: a short health was not kept whole: {held:?}");
        assert!(kept.len() <= 4096, "a {} byte error page was kept whole in the channel's health ({} bytes)", said.len(), kept.len());
        assert!(kept.starts_with("down: telegram refused the bot token (<html>"), "the cut health lost what went wrong: {}", &kept[..kept.len().min(200)]);
        assert!(kept.ends_with(repair), "the cut health lost who fixes it and how: {}", &kept[kept.len().saturating_sub(200)..]);
        assert!(kept.contains("bytes left out") && !kept.contains('\n'), "the cut is not said in one line: {kept}");
    }

    #[test]
    fn platform_health_is_recorded_separately_from_the_agents_state() {
        let layout = scratch("health");
        activate(&layout, "scout", Policy::default()).unwrap();
        record_platform_health(
            &layout,
            "scout",
            "telegram",
            "not connected: Unauthorized",
            Policy::default(),
        )
        .unwrap();
        assert_eq!(state_of(&layout, "scout").unwrap(), State::Active);
        assert_eq!(
            get(&layout, "scout").unwrap().platforms,
            vec![(
                "telegram".to_string(),
                "not connected: Unauthorized".to_string()
            )]
        );

        record_platform_health(
            &layout,
            "scout",
            "telegram",
            "connected as @scout_research_bot",
            Policy::default(),
        )
        .unwrap();
        let held = get(&layout, "scout").unwrap();
        assert_eq!(held.platforms.len(), 1);
        assert!(held.platforms[0].1.contains("connected as"));
        apply(&layout, "scout", Trigger::Pause, Policy::default()).unwrap();
        assert_eq!(get(&layout, "scout").unwrap().platforms.len(), 1);
        clean(&layout);
    }

    #[test]
    fn spend_resets_itself_when_the_billing_period_rolls_over() {
        let mut spend = Spend::default();
        spend.add(4.0, &crate::events::clock::iso8601(1_596_758_340));
        assert_eq!(spend.today(&crate::events::clock::iso8601(1_596_758_399)), 4.0);
        assert_eq!(spend.this_month(&crate::events::clock::iso8601(1_596_758_399)), 4.0);

        assert_eq!(spend.today(&crate::events::clock::iso8601(1_596_758_400)), 0.0);
        assert_eq!(spend.this_month(&crate::events::clock::iso8601(1_596_758_400)), 4.0);

        assert_eq!(spend.this_month(&crate::events::clock::iso8601(1_598_918_400)), 0.0);

        spend.add(1.0, &crate::events::clock::iso8601(1_596_790_800));
        assert_eq!(spend.today(&crate::events::clock::iso8601(1_596_790_800)), 1.0);
        assert_eq!(
            spend.this_month(&crate::events::clock::iso8601(1_596_790_800)),
            5.0,
            "the month kept accruing across the day boundary"
        );
    }

    #[test]
    fn a_spending_override_and_a_lifecycle_change_are_written_down() {
        let layout = scratch("override-record");
        install(&layout, "scout", Policy::default()).unwrap();
        let logged_before = std::fs::read_to_string(layout.daemon_log()).unwrap_or_default();
        set_budget_override(&layout, "scout", 10.0, &crate::events::clock::now_iso8601(), Policy::default()).unwrap();
        apply(&layout, "scout", Trigger::Activate, Policy::default()).unwrap();
        apply(&layout, "scout", Trigger::Terminate, Policy::default()).unwrap();
        let kept = std::fs::read_to_string(crate::security::trust_log::kept_at(&layout)).unwrap_or_default();
        let logged = std::fs::read_to_string(layout.daemon_log()).unwrap_or_default();
        let _ = std::fs::remove_dir_all(layout.root());
        let added = logged.strip_prefix(logged_before.as_str()).unwrap_or(&logged).to_string();
        let override_row = kept.lines().filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok()).find(|row| row["agent"] == "scout");
        let lines: Vec<&str> = added.lines().filter(|line| line.contains("`scout`")).collect();
        let mut unrecorded = Vec::new();
        if !override_row.as_ref().is_some_and(|row| row["amount"].to_string().starts_with("10")) { unrecorded.push("the override in the kept record"); }
        for (what, word) in [("the override in the daemon log", "override"), ("the activation in the daemon log", "activate"), ("the termination in the daemon log", "terminate")] {
            if !lines.iter().any(|line| line.contains(word)) { unrecorded.push(what); }
        }
        assert!(unrecorded.is_empty(), "these changes were made with nothing written down: {unrecorded:?}\nkept:\n{kept}\nlogged:\n{added}");
    }

    #[test]
    fn a_budget_override_dies_with_the_period_it_was_granted_for() {
        let layout = scratch("override");
        set_budget_override(
            &layout,
            "scout",
            10.0,
            &crate::events::clock::iso8601(1_596_715_200),
            Policy::default(),
        )
        .unwrap();
        let spend = get(&layout, "scout").unwrap().spend;
        assert_eq!(
            spend.override_for(super::super::access::Period::Daily, &crate::events::clock::iso8601(1_596_754_800)),
            Some(10.0)
        );
        assert_eq!(
            spend.override_for(super::super::access::Period::Daily, &crate::events::clock::iso8601(1_596_758_460)),
            None,
            "the daily override survived into the next day"
        );
        assert_eq!(
            spend.override_for(
                super::super::access::Period::Monthly,
                &crate::events::clock::iso8601(1_596_758_460)
            ),
            Some(10.0)
        );
        assert_eq!(
            spend.override_for(
                super::super::access::Period::Monthly,
                &crate::events::clock::iso8601(1_598_918_460)
            ),
            None
        );
        clean(&layout);
    }

    #[test]
    fn an_unreported_cost_records_nothing_rather_than_a_zero() {
        let layout = scratch("nocost");
        add_spend(
            &layout,
            "scout",
            None,
            false,
            &crate::events::clock::iso8601(1_596_715_200),
            Policy::default(),
        )
        .unwrap();
        assert!(load(&layout).unwrap().records.is_empty(), "a run with nothing to count wrote a row");
        add_spend(
            &layout,
            "scout",
            Some(2.5),
            false,
            &crate::events::clock::iso8601(1_596_715_200),
            Policy::default(),
        )
        .unwrap();
        assert_eq!(
            get(&layout, "scout").unwrap().spend.today(&crate::events::clock::iso8601(1_596_715_200)),
            2.5
        );
        add_spend(&layout, "scout", Some(1.0), true, &crate::events::clock::iso8601(1_596_718_800), Policy::default()).unwrap();
        add_spend(&layout, "scout", None, true, &crate::events::clock::iso8601(1_596_722_400), Policy::default()).unwrap();
        let spend = get(&layout, "scout").unwrap().spend;
        assert_eq!(spend.today(&crate::events::clock::iso8601(1_596_722_400)), 3.5, "a reported cost beside an unreported mark added nothing");
        assert_eq!(spend.unreported_today(&crate::events::clock::iso8601(1_596_722_400)), 2, "a turn whose cost was not reported was not counted as one");
        assert_eq!(spend.unreported_this_month(&crate::events::clock::iso8601(1_596_790_800)), 2);
        assert_eq!(spend.unreported_today(&crate::events::clock::iso8601(1_596_790_800)), 0, "the unreported count did not reset with the day");
        clean(&layout);
    }

    #[test]
    fn the_shared_memory_an_operator_turns_on_is_kept_and_a_manifest_cannot_turn_it_on() {
        let layout = scratch("shared-memory");
        install(&layout, "scout", Policy::default()).unwrap();
        let declared = super::super::access::Access { shared_memory: true, ..Default::default() };
        let before = get(&layout, "scout").unwrap().overlay.apply(&declared);
        amend_access(&layout, "scout", |overlay| { overlay.shared_memory = Some(true); Ok(()) }, Policy::default()).unwrap();
        let granted = get(&layout, "scout").unwrap().overlay.apply(&Default::default());
        amend_access(&layout, "scout", |overlay| { overlay.shared_memory = Some(false); Ok(()) }, Policy::default()).unwrap();
        let revoked = get(&layout, "scout").unwrap().overlay.apply(&declared);
        clean(&layout);
        assert!(!before.shared_memory, "an agent's own declaration gave it the operator's shared memory");
        assert!(granted.shared_memory, "the operator's grant of the shared memory was not kept");
        assert!(!revoked.shared_memory, "the operator's revoke of the shared memory was not kept");
    }

    #[test]
    fn an_access_overlay_survives_a_reinstall_because_it_is_not_the_manifest() {
        let layout = scratch("overlay");
        amend_access(
            &layout,
            "scout",
            |overlay| { overlay.granted_projects.push("/srv/work/beta".into()); Ok(()) },
            Policy::default(),
        )
        .unwrap();
        install(&layout, "scout", Policy::default()).unwrap();
        assert_eq!(
            get(&layout, "scout").unwrap().overlay.granted_projects,
            vec!["/srv/work/beta".to_string()]
        );
        let base = super::super::access::Access {
            projects: vec!["/srv/work/alpha".into()],
            ..Default::default()
        };
        let effective = get(&layout, "scout").unwrap().overlay.apply(&base);
        assert_eq!(
            effective.projects,
            vec!["/srv/work/alpha", "/srv/work/beta"]
        );
        clean(&layout);
    }

    fn row(fields: &str) -> String {
        format!("{{\"agent\":\"scout\"{fields}}}")
    }

    #[test]
    fn a_field_of_the_wrong_shape_is_a_row_that_does_not_read() {
        for wrong in [
            ",\"state\":7",
            ",\"state\":\"asleep\"",
            ",\"last_wake\":7",
            ",\"loaded_version\":[]",
            ",\"overlay\":[]",
            ",\"overlay\":{\"granted_projects\":\"/srv/work\"}",
            ",\"overlay\":{\"granted_projects\":[7]}",
            ",\"overlay\":{\"revoked_projects\":[7]}",
            ",\"overlay\":{\"granted_can_message\":7}",
            ",\"overlay\":{\"revoked_can_message\":[false]}",
            ",\"spend\":[]",
            ",\"spend\":{\"daily\":\"lots\"}",
            ",\"spend\":{\"daily_key\":7}",
            ",\"spend\":{\"monthly\":[]}",
            ",\"spend\":{\"override_amount\":\"lots\"}",
            ",\"platforms\":[]",
            ",\"platforms\":{\"telegram\":7}",
            ",\"wake_depth\":\"deep\"",
            ",\"recent_wakes\":[\"soon\"]",
            ",\"recent_wakes\":7",
            ",\"bindings\":[{\"platform\":7,\"chat_id\":\"1\",\"session\":\"s\",\"last_active_ts\":1}]",
            ",\"bindings\":[{\"platform\":\"telegram\",\"chat_id\":1,\"session\":\"s\",\"last_active_ts\":1}]",
            ",\"bindings\":{}",
            ",\"bindings\":[{\"platform\":\"telegram\"}]",
            ",\"bindings\":[{\"platform\":\"telegram\",\"chat_id\":\"1\",\"session\":\"s\",\"last_active_ts\":\"now\"}]",
            ",\"bindings\":[{\"platform\":\"telegram\",\"chat_id\":\"1\",\"session\":\"s\",\"last_active_ts\":1,\"session_ended\":\"yes\"}]",
        ] {
            assert!(
                Record::from_json(&row(wrong)).is_none(),
                "a row carrying {wrong} was read rather than refused, so a field that is \
                 not the shape it must be is taken for the default"
            );
        }
    }

    #[test]
    fn a_field_that_is_absent_is_the_default_and_a_row_that_reads() {
        let record = Record::from_json(&row("")).expect("a row carrying only an agent reads");
        assert_eq!(record, Record::registered("scout"));
    }

    #[test]
    fn the_nulls_this_writer_emits_read_back_as_absent() {
        let written = Record::registered("scout").to_json();
        for key in ["last_wake", "last_cron_fire", "loaded_version"] {
            assert!(
                written.contains(&format!("\"{key}\":null")),
                "this writer does not emit a null for {key}, so nothing here is evidence \
                 about reading one back:\n{written}"
            );
        }
        assert_eq!(
            Record::from_json(&written).expect("what this writer emits reads back"),
            Record::registered("scout")
        );
    }

    #[test]
    fn a_row_carrying_a_null_where_a_spend_number_goes_still_reads() {
        let record = Record::from_json(&row(
            ",\"spend\":{\"daily\":null,\"monthly\":null,\"override_amount\":null}",
        ))
        .expect("a row whose spend numbers are null reads");
        assert_eq!(record.spend, Spend::default());
    }

    #[test]
    fn a_row_that_reads_is_answered_whatever_else_did_not() {
        let layout = scratch("rowof-found");
        activate(&layout, "scout", Policy::default()).unwrap();
        let file = path(&layout);
        let held = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, format!("{held}{{not an agent row\n")).unwrap();
        let record = row_of(&layout, "scout").expect("a row that reads is answered");
        assert_eq!(record.agent, "scout");
        assert_eq!(record.state, State::Active);
        clean(&layout);
    }

    #[test]
    fn no_row_and_every_line_read_is_an_agent_nobody_has_touched() {
        let layout = scratch("rowof-absent");
        activate(&layout, "scout", Policy::default()).unwrap();
        let record = row_of(&layout, "kestrel").expect("an index that read whole answers");
        assert_eq!(record, Record::registered("kestrel"));
        clean(&layout);
    }

    #[test]
    fn no_row_and_a_line_unread_is_refused_because_that_line_could_be_it() {
        let layout = scratch("rowof-unread");
        activate(&layout, "scout", Policy::default()).unwrap();
        let file = path(&layout);
        let held = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, format!("{held}{{not an agent row\n")).unwrap();
        let why = row_of(&layout, "kestrel")
            .expect_err("an agent with no row was answered from an index with a line nobody read");
        assert!(
            why.contains("kestrel") && why.contains("line 2") && why.contains("one line"),
            "the refusal does not name the agent, the line that could be its row, and \
             how many there are: {why}"
        );
        let file2 = path(&layout);
        let held2 = std::fs::read_to_string(&file2).unwrap();
        std::fs::write(&file2, format!("{held2}{{also not a row\n")).unwrap();
        let plural = row_of(&layout, "kestrel").expect_err("still no row for kestrel");
        assert!(
            plural.contains("there are 2 lines"),
            "the refusal does not count the lines it could not read: {plural}"
        );
        clean(&layout);
    }

    #[test]
    fn a_torn_tail_is_a_line_nobody_read() {
        let layout = scratch("rowof-torn");
        activate(&layout, "scout", Policy::default()).unwrap();
        let file = path(&layout);
        let held = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, format!("{held}{{\"agent\":\"kes")).unwrap();
        let reading = read_rows_for_query(&layout).expect("the file opens");
        assert!(
            !reading.every_row_read(),
            "a line that ends mid-row is counted as read"
        );
        assert!(
            row_of(&layout, "kestrel").is_err(),
            "an agent whose row may be the torn tail was answered from a default"
        );
        clean(&layout);
    }

    #[test]
    fn a_torn_line_does_not_take_the_other_agents_with_it() {
        let layout = scratch("torn");
        activate(&layout, "scout", Policy::default()).unwrap();
        let file = path(&layout);
        let good = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, format!("{{not json\n{good}")).unwrap();
        assert_eq!(state_of(&layout, "scout").unwrap(), State::Active);
        clean(&layout);
    }

    #[test]
    fn a_wake_depth_survives_a_write_and_is_cleared_when_the_wake_ends() {
        let layout = scratch("wakedepth");
        install(&layout, "depth-scout", Policy::default()).unwrap();
        set_wake_depth(&layout, "depth-scout", 3, Policy::default()).unwrap();
        assert_eq!(get(&layout, "depth-scout").unwrap().wake_depth, 3);

        activate(&layout, "depth-scout", Policy::default()).unwrap();
        wake_ends(&layout, "depth-scout", false, Policy::default()).unwrap();
        assert_eq!(get(&layout, "depth-scout").unwrap().wake_depth, 0);

        set_wake_depth(&layout, "depth-scout", 2, Policy::default()).unwrap();
        wake_ends(&layout, "depth-scout", true, Policy::default()).unwrap();
        assert_eq!(get(&layout, "depth-scout").unwrap().wake_depth, 0);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn the_rate_window_counts_only_what_is_inside_it() {
        let layout = scratch("wakerate");
        install(&layout, "scout", Policy::default()).unwrap();
        let now = 10 * super::super::admission::RATE_WINDOW_MS;
        note_wake(
            &layout,
            "scout",
            now - super::super::admission::RATE_WINDOW_MS - 1,
            Policy::default(),
        )
        .unwrap();
        note_wake(&layout, "scout", now - 10, Policy::default()).unwrap();
        note_wake(&layout, "scout", now, Policy::default()).unwrap();
        assert_eq!(get(&layout, "scout").unwrap().wakes_in_window(now), 2);
        assert_eq!(get(&layout, "scout").unwrap().recent_wakes.len(), 2);
        let _ = std::fs::remove_dir_all(layout.root());
    }

    #[test]
    fn concurrent_writers_for_different_agents_do_not_lose_each_others_rows() {
        let layout = scratch("concurrentwriters");
        let agents = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta"];
        for agent in agents {
            install(&layout, agent, Policy::default()).unwrap();
        }

        let mut threads = Vec::new();
        for agent in agents {
            let layout = layout.clone();
            threads.push(std::thread::spawn(move || {
                for round in 0..20 {
                    let _ = record_platform_health(
                        &layout,
                        agent,
                        "telegram",
                        &format!("connected round {round}"),
                        Policy::default(),
                    );
                }
            }));
        }
        for thread in threads {
            thread.join().expect("a writer panicked");
        }

        let held = load(&layout).unwrap().records;
        for agent in agents {
            let row = held.iter().find(|record| record.agent == agent);
            assert!(
                row.is_some_and(|record| !record.platforms.is_empty()),
                "`{agent}` lost its health line to another agent's write. rows: {:?}",
                held.iter()
                    .map(|r| (&r.agent, &r.platforms))
                    .collect::<Vec<_>>()
            );
        }
        let _ = std::fs::remove_dir_all(layout.root());
    }
}

#[cfg(test)]
mod rewrite_from_an_unread_index {
    use super::*;
    use crate::storage::Layout;

    fn scratch(tag: &str) -> Layout {
        let at = crate::storage::scratch::root().join(format!(
            "resolute-agentindex-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).unwrap();
        Layout::at(at)
    }

    fn armed(layout: &Layout, agent: &str) {
        let mut record = Record::registered(agent);
        record.state = State::Active;
        put_locked(layout, record, Policy::default()).expect("the row is written");
    }

    fn agents_in(layout: &Layout) -> Vec<String> {
        read_every_row(layout)
            .expect("the index reads")
            .into_iter()
            .map(|record| record.agent)
            .collect()
    }

    #[test]
    fn a_rewrite_refuses_an_index_it_could_not_read_rather_than_dropping_every_other_row() {
        use std::os::unix::fs::PermissionsExt;
        let layout = scratch("unreadrewrite");
        for agent in ["scout", "writer", "auditor"] {
            armed(&layout, agent);
        }
        let file = path(&layout);
        let whole = std::fs::read_to_string(&file).expect("the index is readable");
        assert_eq!(agents_in(&layout).len(), 3);

        let mut perms = std::fs::metadata(&file).unwrap().permissions();
        perms.set_mode(0o000);
        std::fs::set_permissions(&file, perms).unwrap();
        let readable_anyway = std::fs::read_to_string(&file).is_ok();
        let refused = put_locked(&layout, Record::registered("writer"), Policy::default());
        let mut perms = std::fs::metadata(&file).unwrap().permissions();
        perms.set_mode(0o644);
        std::fs::set_permissions(&file, perms).unwrap();

        assert!(
            !readable_anyway,
            "the index was still readable with mode 000, so nothing was tested"
        );
        assert!(
            refused.is_err(),
            "a rewrite built from an index it could not read reported success"
        );
        assert_eq!(
            std::fs::read_to_string(&file).expect("the index is readable"),
            whole,
            "the rewrite went ahead from an empty reading, so every row it was not about \
             was discarded, and each one carries an agent's accrued spend, wake counters, \
             platform bindings and permission overlays"
        );

        let mut lines: Vec<&str> = whole.lines().collect();
        lines[0] = "this line is not an agent row";
        std::fs::write(&file, format!("{}\n", lines.join("\n"))).unwrap();
        let partial = put_locked(&layout, Record::registered("writer"), Policy::default());
        assert!(
            partial.is_err(),
            "a rewrite built from an index whose first row does not read reported success"
        );
        assert!(
            partial
                .unwrap_err()
                .to_string()
                .contains("line 1 is not an agent row"),
            "the refusal does not name the line the operator has to repair"
        );
        assert_eq!(
            std::fs::read_to_string(&file).expect("the index is readable"),
            format!("{}\n", lines.join("\n")),
            "a refusal that has already rewritten the file is not a refusal"
        );

        std::fs::write(&file, format!("{}\n", lines.join("\n"))).unwrap();
        let forgotten = forget(&layout, "auditor", Policy::default());
        assert!(
            forgotten.is_err(),
            "removing one row rewrote the whole file from a partial reading, so every \
             row it could not read went with the one it was asked to remove"
        );
        assert_eq!(
            std::fs::read_to_string(&file).expect("the index is readable"),
            format!("{}\n", lines.join("\n")),
            "a removal that has already rewritten the file is not a refusal"
        );

        let torn = whole.trim_end_matches('\n').to_string();
        std::fs::write(&file, &torn).unwrap();
        let ends_mid_line = put_locked(&layout, Record::registered("writer"), Policy::default())
            .expect_err("a file ending mid-line was rewritten from anyway");
        assert!(
            ends_mid_line
                .to_string()
                .contains("ends mid-line at line 3"),
            "the refusal does not name the line that ends mid-line, so the operator \
             cannot find it: {ends_mid_line}"
        );
        assert_eq!(
            std::fs::read_to_string(&file).expect("the index is readable"),
            torn,
            "a refusal that has already rewritten the file is not a refusal"
        );

        std::fs::write(&file, &whole).unwrap();
        assert!(
            forget(&layout, "auditor", Policy::default()).is_ok(),
            "removing a row stopped working on an index that reads whole"
        );
        let mut left = agents_in(&layout);
        left.sort();
        assert_eq!(
            left,
            vec!["scout".to_string(), "writer".into()],
            "the removal took a row it was not asked to remove"
        );

        std::fs::write(&file, &whole).unwrap();
        assert!(
            put_locked(&layout, Record::registered("writer"), Policy::default()).is_ok(),
            "the rewrite stopped working on an index that reads whole"
        );
        let mut still = agents_in(&layout);
        still.sort();
        assert_eq!(
            still,
            vec!["auditor".to_string(), "scout".into(), "writer".into()],
            "an index that reads whole lost a row on an ordinary write"
        );
        let _ = std::fs::remove_dir_all(layout.agents());
    }
}

pub fn row_for_wake_at(layout: &Layout, agent: &str, now_ms: u64, policy: Policy) -> Result<Record, String> {
    let record=row_of(layout,agent)?;
    if record.recent_wakes.iter().all(|at| *at <= now_ms) { return Ok(record); }
    amend(layout,agent,TAKEN_BACK,policy,|record| {
        let latest=record.recent_wakes.iter().copied().max().unwrap_or(0);
        if latest > now_ms {
            let moved=latest-now_ms;
            for at in &mut record.recent_wakes { *at=at.saturating_sub(moved); }
        }
        Ok(())
    })?;
    row_of(layout,agent)
}
#[cfg(test)]
mod durable_values {
 use super::*;
 #[test]
 fn a_clock_step_back_does_not_reset_spend_or_unreported_turns() {
  let root=crate::storage::scratch::root().join(format!("spend-clock-{}",crate::session::live::new_id()));
  let layout=Layout::at(&root);install(&layout,"scout",Policy::default()).unwrap();
  add_spend(&layout,"scout",Some(4.0),true,"2030-06-15T08:00:00Z",Policy::default()).unwrap();
  let reopened=get(&layout,"scout").unwrap();
  assert_eq!(reopened.spend.today("2030-05-01T08:00:00Z"),4.0,"clock rollback reopened the daily spend ceiling");
  assert_eq!(reopened.spend.this_month("2030-05-01T08:00:00Z"),4.0);
  assert_eq!(reopened.spend.unreported_today("2030-05-01T08:00:00Z"),1);
  assert_eq!(reopened.spend.unreported_this_month("2030-05-01T08:00:00Z"),1);
  add_spend(&layout,"scout",Some(2.0),true,"2030-05-01T08:00:00Z",Policy::default()).unwrap();
  let next=get(&layout,"scout").unwrap();
  assert_eq!(next.spend.daily,6.0);assert_eq!(next.spend.monthly,6.0);
  assert_eq!(next.spend.daily_unreported,2);assert_eq!(next.spend.monthly_unreported,2);
  let (day,_)="2030-06-15T08:00:00Z".split_once('T').unwrap();assert_eq!(next.spend.daily_key,day);assert_eq!(next.spend.monthly_key,day.rsplit_once('-').unwrap().0);
  std::fs::remove_dir_all(root).unwrap();
 }

 #[test]
 fn a_reopened_agent_rate_window_ends_after_the_clock_moves_back() {
  let root=crate::storage::scratch::root().join(format!("agent-rate-clock-{}",crate::session::live::new_id()));
  let layout=Layout::at(&root);
  install(&layout,"scout",Policy::default()).unwrap();
  let window=super::super::admission::RATE_WINDOW_MS;
  note_wake(&layout,"scout",window*10,Policy::default()).unwrap();
  let restored=row_for_wake_at(&layout,"scout",window*8,Policy::default()).unwrap();
  assert_eq!(restored.wakes_in_window(window*8),1,"clock rollback erased a previous wake");
  let reopened=row_for_wake_at(&layout,"scout",window*9+1,Policy::default()).unwrap();
  std::fs::remove_dir_all(root).unwrap();
  assert_eq!(reopened.wakes_in_window(window*9+1),0,"the wake rate retained its pre-rollback future anchor beyond one full window");
 }
}

#[cfg(test)]
mod retained_spend_tests {
    #[test]
    fn reinstall_keeps_spend_without_restoring_authority() {
        let root = crate::storage::scratch::root().join(format!("retained-spend-{}", crate::session::live::new_id()));
        let layout = crate::storage::Layout::at(&root);
        let policy = crate::storage::perms::Policy::default();
        super::install(&layout, "scout", policy).unwrap();
        super::amend(&layout, "scout", super::TAKEN_BACK, policy, |record| {
            record.state = super::State::Paused;
            Ok(())
        }).unwrap();
        let now = crate::events::clock::now_iso8601();
        super::add_spend(&layout, "scout", Some(4.0), true, &now, policy).unwrap();
        let before = super::get(&layout, "scout").unwrap().spend;
        super::forget(&layout, "scout", policy).unwrap();
        assert!(super::load(&layout).unwrap().records.is_empty());
        super::install(&layout, "scout", policy).unwrap();
        let after = super::get(&layout, "scout").unwrap();
        assert_eq!(after.spend, before);
        assert_eq!(after.state, super::Record::registered("scout").state);
        super::forget(&layout, "scout", policy).unwrap();
        super::forget(&layout, "scout", policy).unwrap();
        super::install(&layout, "scout", policy).unwrap();
        assert_eq!(super::get(&layout, "scout").unwrap().spend, before);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn unreadable_retained_spend_cannot_be_replaced_with_a_fresh_budget() {
        let root = crate::storage::scratch::root().join(format!("retained-spend-damaged-{}", crate::session::live::new_id()));
        let layout = crate::storage::Layout::at(&root);
        let path = super::retained_spend_path(&layout, "scout");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "not a spending record").unwrap();
        assert!(super::install(&layout, "scout", crate::storage::perms::Policy::default()).is_err());
        assert!(super::get(&layout, "scout").is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "not a spending record");
        std::fs::remove_dir_all(root).unwrap();
    }

}

#[cfg(test)]
mod retained_counter_boundary_tests {
    #[test]
    fn reinstall_does_not_restore_a_spending_permission() {
        let root = crate::storage::scratch::root().join(crate::session::live::new_id());
        let layout = crate::storage::Layout::at(&root);
        let policy = crate::storage::perms::Policy::new(0o640);
        super::install(&layout, "scout", policy).unwrap();
        super::amend(&layout, "scout", super::TAKEN_BACK, policy, |record| {
            record.spend.daily = 4.0;
            record.spend.override_amount = 100.0;
            record.spend.override_daily_key = "current".into();
            record.spend.override_monthly_key = "current".into();
            Ok(())
        }).unwrap();
        super::forget(&layout, "scout", policy).unwrap();
        super::install(&layout, "scout", policy).unwrap();
        let spend = super::get(&layout, "scout").unwrap().spend;
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(spend.daily, 4.0);
        assert_eq!((spend.override_amount, spend.override_daily_key, spend.override_monthly_key), (0.0, String::new(), String::new()));
    }

    #[test]
    fn forgetting_uses_the_data_policy_and_a_private_retention_directory() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(crate::session::live::new_id());
        let layout = crate::storage::Layout::at(&root);
        let policy = crate::storage::perms::Policy::new(0o640);
        super::install(&layout, "scout", policy).unwrap();
        super::forget(&layout, "scout", policy).unwrap();
        let retained = super::retained_spend_path(&layout, "scout");
        let modes = [super::path(&layout), retained.clone(), retained.parent().unwrap().to_path_buf()].map(|path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777);
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(modes, [0o600, 0o600, 0o700]);
    }
}
