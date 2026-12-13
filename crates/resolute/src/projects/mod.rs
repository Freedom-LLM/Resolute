pub(crate) mod credentials;
pub mod coordinator;
pub use coordinator::{COORDINATORS_FILE, coordinator_of, coordinators_held, make_coordinator, set_coordinator, the_coordinator_recorded, this_session_coordinates};
#[cfg(test)]
use coordinator::coordinators;
pub mod board;
pub mod identity;
pub mod lifecycle;
pub mod person;
pub mod repo;
pub mod tree_check;

use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub const LOG_FILE: &str = "project-log.jsonl";
pub const ACTIONS: &[&str] = &["add", "assign", "check", "note"];
pub const TITLE_LIMIT: usize = 200;
pub const TEXT_LIMIT: usize = 8000;
pub const CHECKS_LIMIT: usize = 50;
pub const OPTIONS_LIMIT: usize = 10;
pub const BLOCKS_LIMIT: usize = 100;

pub fn log_file(project_root: &Path) -> PathBuf {
    project_root
        .join(crate::reporting::PROJECT_SUBDIR)
        .join(LOG_FILE)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Person,
    Agent,
    Daemon,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Person => "person",
            Kind::Agent => "agent",
            Kind::Daemon => "daemon",
        }
    }

    pub fn parse(raw: &str) -> Option<Kind> {
        match raw {
            "person" => Some(Kind::Person),
            "agent" => Some(Kind::Agent),
            "daemon" => Some(Kind::Daemon),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    pub kind: Kind,
    pub name: String,
    pub session_id: Option<String>,
    pub call_id: Option<String>,
}

impl Who {
    pub fn person(name: &str) -> Who {
        Who {
            kind: Kind::Person,
            name: name.to_string(),
            session_id: None,
            call_id: None,
        }
    }

    pub fn an_agent(name: &str, session_id: Option<&str>) -> Who {
        Who {
            kind: Kind::Agent,
            name: name.to_string(),
            session_id: session_id.map(str::to_string),
            call_id: None,
        }
    }

    pub fn by_call(self, call_id: &str) -> Who {
        Who {
            call_id: Some(call_id.to_string()),
            ..self
        }
    }

    pub fn the_daemon() -> Who {
        Who {
            kind: Kind::Daemon,
            name: "Resolute".to_string(),
            session_id: None,
            call_id: None,
        }
    }

    pub fn same(&self, other: &Who) -> bool {
        self.kind == other.kind && self.name == other.name
    }

    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("kind".into(), json!(self.kind.as_str()));
        out.insert("name".into(), json!(self.name));
        if let Some(session_id) = &self.session_id {
            out.insert("session_id".into(), json!(session_id));
        }
        if let Some(call_id) = &self.call_id {
            out.insert("call_id".into(), json!(call_id));
        }
        Value::Object(out)
    }

    pub fn from_json(value: &Value) -> Option<Who> {
        let object = value.as_object()?;
        let kind = Kind::parse(object.get("kind")?.as_str()?)?;
        let name = object.get("name")?.as_str()?.to_string();
        if name.trim().is_empty() {
            return None;
        }
        Some(Who {
            kind,
            name,
            session_id: object
                .get("session_id")
                .and_then(Value::as_str)
                .map(str::to_string),
            call_id: object
                .get("call_id")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckSpec {
    pub text: String,
    pub person: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteKind {
    Note,
    Ask,
    Ruling,
    Handoff,
    Drop,
}

impl NoteKind {
    pub const ALL: &'static [NoteKind] = &[
        NoteKind::Note,
        NoteKind::Ask,
        NoteKind::Ruling,
        NoteKind::Handoff,
        NoteKind::Drop,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            NoteKind::Note => "note",
            NoteKind::Ask => "ask",
            NoteKind::Ruling => "ruling",
            NoteKind::Handoff => "handoff",
            NoteKind::Drop => "drop",
        }
    }

    pub fn parse(raw: &str) -> Option<NoteKind> {
        NoteKind::ALL.iter().copied().find(|kind| kind.as_str() == raw)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Add {
        card: String,
        title: String,
        parent: Option<String>,
        detail: String,
        checks: Vec<CheckSpec>,
        blocks: Vec<String>,
    },
    Assign {
        card: String,
        owner: Option<Who>,
        session_id: Option<String>,
    },
    Check {
        card: String,
        index: usize,
        passed: bool,
        proof: String,
    },
    Note {
        card: Option<String>,
        text: String,
        kind: NoteKind,
        options: Vec<String>,
        to: Option<String>,
        answers: Option<u64>,
    },
}

impl Action {
    pub fn action_name(&self) -> &'static str {
        match self {
            Action::Add { .. } => "add",
            Action::Assign { .. } => "assign",
            Action::Check { .. } => "check",
            Action::Note { .. } => "note",
        }
    }

    pub fn card_id(&self) -> Option<&str> {
        match self {
            Action::Add { card, .. } | Action::Assign { card, .. } | Action::Check { card, .. } => {
                Some(card)
            }
            Action::Note { card, .. } => card.as_deref(),
        }
    }

    fn fields(&self, out: &mut Map<String, Value>) {
        match self {
            Action::Add {
                card,
                title,
                parent,
                detail,
                checks,
                blocks,
            } => {
                out.insert("card".into(), json!(card));
                out.insert("title".into(), json!(title));
                out.insert("parent".into(), json!(parent));
                out.insert("detail".into(), json!(detail));
                out.insert(
                    "checks".into(),
                    Value::Array(
                        checks
                            .iter()
                            .map(|check| json!({"text": check.text, "person": check.person}))
                            .collect(),
                    ),
                );
                out.insert("blocks".into(), json!(blocks));
            }
            Action::Assign {
                card,
                owner,
                session_id,
            } => {
                out.insert("card".into(), json!(card));
                out.insert(
                    "owner".into(),
                    owner.as_ref().map(Who::to_json).unwrap_or(Value::Null),
                );
                out.insert("session_id".into(), json!(session_id));
            }
            Action::Check {
                card,
                index,
                passed,
                proof,
            } => {
                out.insert("card".into(), json!(card));
                out.insert("index".into(), json!(index));
                out.insert("passed".into(), json!(passed));
                out.insert("proof".into(), json!(proof));
            }
            Action::Note {
                card,
                text,
                kind,
                options,
                to,
                answers,
            } => {
                out.insert("card".into(), json!(card));
                out.insert("text".into(), json!(text));
                out.insert("kind".into(), json!(kind.as_str()));
                out.insert("options".into(), json!(options));
                out.insert("to".into(), json!(to));
                out.insert("answers".into(), json!(answers));
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub seq: u64,
    pub ts: String,
    pub at: i64,
    pub by: Who,
    pub action: Action,
    pub line: usize,
}

pub const A_PROJECT_WAS_MADE: &str = "This project was made here.";

impl Record {
    pub fn is_the_birth(&self) -> bool {
        self.seq == 0
            && self.by.kind == Kind::Daemon
            && matches!(&self.action, Action::Note { card: None, kind: NoteKind::Note, text, .. } if text == A_PROJECT_WAS_MADE)
    }

    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("seq".into(), json!(self.seq));
        out.insert("ts".into(), json!(self.ts));
        out.insert("by".into(), self.by.to_json());
        out.insert("action".into(), json!(self.action.action_name()));
        self.action.fields(&mut out);
        Value::Object(out)
    }

    pub fn from_json(value: &Value) -> Option<Record> {
        let object = value.as_object()?;
        let seq = object.get("seq")?.as_u64()?;
        let ts = object.get("ts")?.as_str()?.to_string();
        let at = crate::events::clock::epoch_from_iso8601(&ts)?;
        let by = Who::from_json(object.get("by")?)?;
        let text = |name: &str| object.get(name).and_then(Value::as_str).map(str::to_string);
        let card = || text("card").filter(|card| !card.is_empty());
        let strings = |name: &str| -> Vec<String> {
            object
                .get(name)
                .and_then(Value::as_array)
                .map(|held| held.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default()
        };
        let action = match object.get("action")?.as_str()? {
            "add" => Action::Add {
                card: card()?,
                title: text("title")?,
                parent: a_card_id(object.get("parent")),
                detail: text("detail").unwrap_or_default(),
                checks: object
                    .get("checks")
                    .and_then(Value::as_array)
                    .map(|held| {
                        held.iter()
                            .filter_map(|check| {
                                Some(CheckSpec {
                                    text: check.get("text")?.as_str()?.to_string(),
                                    person: check
                                        .get("person")
                                        .and_then(Value::as_bool)
                                        .unwrap_or(false),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                blocks: strings("blocks"),
            },
            "assign" => Action::Assign {
                card: card()?,
                owner: object.get("owner").and_then(Who::from_json).map(|owner| Who {
                    session_id: None,
                    call_id: None,
                    ..owner
                }),
                session_id: text("session_id"),
            },
            "check" => Action::Check {
                card: card()?,
                index: object.get("index")?.as_u64()? as usize,
                passed: object.get("passed")?.as_bool()?,
                proof: text("proof").unwrap_or_default(),
            },
            "note" => Action::Note {
                card: card(),
                text: text("text")?,
                kind: NoteKind::parse(object.get("kind").and_then(Value::as_str).unwrap_or("note"))?,
                options: strings("options"),
                to: text("to"),
                answers: object.get("answers").and_then(Value::as_u64),
            },
            _ => return None,
        };
        Some(Record {
            seq,
            ts,
            at,
            by,
            action,
            line: 0,
        })
    }
}

fn a_card_id(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
}

fn optional_text(args: &Map<String, Value>, name: &str, what: &str) -> Result<Option<String>, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!("`{name}` must be text ({what}).")),
    }
}

fn plainly_shown(text: &str, name: &str) -> Result<(), String> {
    let hidden = text.chars().any(|ch| {
        crate::cli::ui::sanitize::reorders_or_hides(ch) || (ch.is_control() && ch != '\n' && ch != '\t')
    });
    if hidden {
        return Err(format!(
            "`{name}` holds a character that reorders or hides text, so what the operator would see \
             is not what it says. Send it without them."
        ));
    }
    Ok(())
}

fn within_limit(text: &str, name: &str, limit: usize) -> Result<(), String> {
    plainly_shown(text, name)?;
    if text.chars().count() > limit {
        return Err(format!(
            "`{name}` is {} characters; the most a project log keeps is {limit}. Shorten it and send it again.",
            text.chars().count()
        ));
    }
    Ok(())
}

fn text_list(args: &Map<String, Value>, name: &str, limit: usize) -> Result<Vec<String>, String> {
    let held = match args.get(name) {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(held)) => held,
        Some(_) => return Err(format!("`{name}` must be a list of text.")),
    };
    if held.len() > limit {
        return Err(format!(
            "`{name}` holds {} entries; the most one record keeps is {limit}.",
            held.len()
        ));
    }
    held.iter()
        .map(|entry| {
            let text = entry
                .as_str()
                .map(|text| text.trim().to_string())
                .filter(|text| !text.is_empty())
                .ok_or_else(|| format!("Every entry in `{name}` must be text that is not empty."))?;
            within_limit(&text, name, TITLE_LIMIT)?;
            Ok(text)
        })
        .collect()
}

fn a_flag(args: &Map<String, Value>, name: &str, fallback: bool) -> Result<bool, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(fallback),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err(format!("`{name}` must be true or false.")),
    }
}

fn a_card(args: &Map<String, Value>, required: bool) -> Result<Option<String>, String> {
    match args.get("card") {
        None | Some(Value::Null) if !required => Ok(None),
        Some(Value::String(id)) if !id.trim().is_empty() => Ok(Some(id.trim().to_string())),
        Some(Value::String(_)) if !required => Ok(None),
        _ => Err(
            "`card` is required: the id of a card on this project's board, such as `c4`. \
             Reading the board (the `board` action) lists them."
                .to_string(),
        ),
    }
}

pub fn action_from_args(action: &str, args: &Map<String, Value>) -> Result<Action, String> {
    match action {
        "add" => {
            let title = optional_text(args, "title", "the card's title")?
                .map(|title| title.trim().to_string())
                .filter(|title| !title.is_empty())
                .ok_or("`title` is required: the card's title, in a few words.")?;
            within_limit(&title, "title", TITLE_LIMIT)?;
            let detail = optional_text(args, "detail", "what the card is about")?.unwrap_or_default();
            within_limit(&detail, "detail", TEXT_LIMIT)?;
            let parent = match args.get("parent") {
                None | Some(Value::Null) => None,
                Some(Value::String(id)) => a_card_id(Some(&Value::String(id.clone()))),
                Some(_) => return Err("`parent` must be the id of a goal, or left out to add a goal.".into()),
            };
            let checks = match args.get("checks") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(held)) => held
                    .iter()
                    .map(|check| match check {
                        Value::String(text) => Ok(CheckSpec {
                            text: text.trim().to_string(),
                            person: false,
                        }),
                        Value::Object(object) => Ok(CheckSpec {
                            text: object
                                .get("text")
                                .and_then(Value::as_str)
                                .map(|text| text.trim().to_string())
                                .ok_or("Every check needs `text`: what has to be true for it to pass.")?,
                            person: match object.get("person") {
                                None | Some(Value::Null) => false,
                                Some(Value::Bool(flag)) => *flag,
                                Some(_) => return Err("A check's `person` must be true or false.".to_string()),
                            },
                        }),
                        _ => Err("Every check is text, or an object with `text` and `person`.".to_string()),
                    })
                    .collect::<Result<Vec<_>, String>>()?,
                Some(_) => {
                    return Err(
                        "`checks` must be a list of strings, such as [\"tests pass\", \"manual updated\"], \
                         not text holding one."
                            .into(),
                    );
                }
            };
            let checks: Vec<CheckSpec> = checks
                .into_iter()
                .chain(text_list(args, "person_checks", CHECKS_LIMIT)?.into_iter().map(|text| CheckSpec {
                    text,
                    person: true,
                }))
                .collect();
            if checks.len() > CHECKS_LIMIT {
                return Err(format!(
                    "`checks` holds {}; the most one card keeps is {CHECKS_LIMIT}. Split the card.",
                    checks.len()
                ));
            }
            for check in &checks {
                if check.text.is_empty() {
                    return Err("A check's text is empty: say what has to be true for it to pass.".into());
                }
                within_limit(&check.text, "checks", TITLE_LIMIT)?;
            }
            let blocks = text_list(args, "blocks", BLOCKS_LIMIT)?;
            Ok(Action::Add {
                card: String::new(),
                title,
                parent,
                detail,
                checks,
                blocks,
            })
        }
        "assign" => {
            let card = a_card(args, true)?.unwrap_or_default();
            let owner = match args.get("owner") {
                None | Some(Value::Null) => None,
                Some(value) => Some(
                    Who::from_json(value)
                        .filter(|owner| owner.kind != Kind::Daemon)
                        .map(|owner| Who {
                            session_id: None,
                            call_id: None,
                            ..owner
                        })
                        .ok_or(
                            "`owner` is {\"kind\": \"agent\" or \"person\", \"name\": \"...\"}, \
                             or null to take the card back.",
                        )?,
                ),
            };
            if let Some(owner) = &owner {
                within_limit(&owner.name, "owner", TITLE_LIMIT)?;
            }
            let session_id = optional_text(args, "session_id", "the session doing the card")?
                .map(|id| id.trim().to_string())
                .filter(|id| !id.is_empty());
            Ok(Action::Assign {
                card,
                owner,
                session_id,
            })
        }
        "check" => {
            let card = a_card(args, true)?.unwrap_or_default();
            let index = args
                .get("index")
                .and_then(Value::as_u64)
                .ok_or("`index` is required: which of the card's checks, counting from 0, or the check's exact text in `text`.")?
                as usize;
            let passed = a_flag(args, "passed", true)?;
            let proof = optional_text(args, "proof", "the plain proof line")?.unwrap_or_default();
            within_limit(&proof, "proof", TITLE_LIMIT)?;
            Ok(Action::Check {
                card,
                index,
                passed,
                proof,
            })
        }
        "note" => {
            let card = a_card(args, false)?;
            let text = optional_text(args, "text", "what the note says")?
                .map(|text| text.trim().to_string())
                .filter(|text| !text.is_empty())
                .ok_or("`text` is required: what the note says.")?;
            within_limit(&text, "text", TEXT_LIMIT)?;
            let kind = match optional_text(args, "kind", "the kind of note")? {
                None => NoteKind::Note,
                Some(raw) => NoteKind::parse(raw.trim()).ok_or_else(|| {
                    format!(
                        "`{raw}` is not a kind of note. The kinds are {}.",
                        NoteKind::ALL
                            .iter()
                            .map(|kind| kind.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })?,
            };
            let options = text_list(args, "options", OPTIONS_LIMIT)?;
            let to = optional_text(args, "to", "the person asked")?
                .map(|to| to.trim().to_string())
                .filter(|to| !to.is_empty());
            if let Some(to) = &to {
                within_limit(to, "to", TITLE_LIMIT)?;
            }
            let answers = match args.get("answers") {
                None | Some(Value::Null) => None,
                Some(value) => Some(
                    value
                        .as_u64()
                        .ok_or("`answers` is the number (seq) of the question or ruling this answers.")?,
                ),
            };
            Ok(Action::Note {
                card,
                text,
                kind,
                options,
                to,
                answers,
            })
        }
        other => Err(format!(
            "`{other}` is not a project action. The four are {}.",
            ACTIONS.join(", ")
        )),
    }
}

#[derive(Clone, Debug)]
pub struct CheckState {
    pub text: String,
    pub person: bool,
    pub passed: bool,
    pub proof: String,
    pub by: Option<Who>,
    pub at: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Card {
    pub id: String,
    pub title: String,
    pub detail: String,
    pub parent: Option<String>,
    pub owner: Option<Who>,
    pub session_id: Option<String>,
    pub checks: Vec<CheckState>,
    pub blocks: Vec<String>,
    pub added_at: String,
    pub added_by: Who,
    pub updated_at: String,
    pub dropped: bool,
}

impl Card {
    pub fn is_goal(&self) -> bool {
        self.parent.is_none()
    }

    pub fn passed(&self) -> usize {
        self.checks.iter().filter(|check| check.passed).count()
    }

    pub fn all_passed(&self) -> bool {
        !self.checks.is_empty() && self.checks.iter().all(|check| check.passed)
    }

    pub fn only_person_checks_remain(&self) -> bool {
        let open: Vec<&CheckState> = self.checks.iter().filter(|check| !check.passed).collect();
        !open.is_empty() && open.iter().all(|check| check.person)
    }
}

#[derive(Clone, Debug)]
pub struct NoteState {
    pub seq: u64,
    pub ts: String,
    pub by: Who,
    pub card: Option<String>,
    pub text: String,
    pub kind: NoteKind,
    pub options: Vec<String>,
    pub to: Option<String>,
    pub answered: bool,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub cards: Vec<Card>,
    pub index: HashMap<String, usize>,
    pub notes: Vec<NoteState>,
    note_index: HashMap<u64, usize>,
    open_asks: HashMap<String, usize>,
    pub last_seq: u64,
}

impl State {
    pub fn from_records(records: &[Record]) -> State {
        let mut state = State::default();
        for record in records {
            state.apply_record(record);
        }
        state
    }

    pub fn find_card(&self, id: &str) -> Option<&Card> {
        self.index.get(id).map(|at| &self.cards[*at])
    }

    fn card_mut(&mut self, id: &str) -> Option<&mut Card> {
        self.index.get(id).copied().map(|at| &mut self.cards[at])
    }

    pub fn goal_of(&self, id: &str) -> Option<String> {
        let card = self.find_card(id)?;
        Some(card.parent.clone().unwrap_or_else(|| card.id.clone()))
    }

    pub fn has_open_ask(&self, id: &str) -> bool {
        self.open_asks.get(id).is_some_and(|count| *count > 0)
    }

    pub fn note_numbered(&self, seq: u64) -> Option<&NoteState> {
        self.note_index.get(&seq).map(|at| &self.notes[*at])
    }

    pub fn fits_the_log(&self, record: &Record) -> bool {
        if record.is_the_birth() {
            return self.last_seq == 0 && self.cards.is_empty() && self.notes.is_empty();
        }
        if record.seq <= self.last_seq {
            return false;
        }
        match &record.action {
            Action::Add { card, .. } => *card == format!("c{}", record.seq),
            _ => true,
        }
    }

    pub fn open_asks_on(&self, id: &str) -> impl Iterator<Item = &NoteState> {
        self.notes.iter().filter(move |note| {
            note.kind == NoteKind::Ask && !note.answered && note.card.as_deref() == Some(id)
        })
    }

    pub fn apply_record(&mut self, record: &Record) {
        self.last_seq = self.last_seq.max(record.seq);
        if record.is_the_birth() {
            return;
        }
        match &record.action {
            Action::Add {
                card,
                title,
                parent,
                detail,
                checks,
                blocks,
            } => {
                if self.index.contains_key(card) {
                    return;
                }
                self.index.insert(card.clone(), self.cards.len());
                self.cards.push(Card {
                    id: card.clone(),
                    title: title.clone(),
                    detail: detail.clone(),
                    parent: parent.clone(),
                    owner: None,
                    session_id: None,
                    checks: checks
                        .iter()
                        .map(|check| CheckState {
                            text: check.text.clone(),
                            person: check.person,
                            passed: false,
                            proof: String::new(),
                            by: None,
                            at: None,
                        })
                        .collect(),
                    blocks: blocks.clone(),
                    added_at: record.ts.clone(),
                    added_by: record.by.clone(),
                    updated_at: record.ts.clone(),
                    dropped: false,
                });
            }
            Action::Assign {
                card,
                owner,
                session_id,
            } => {
                if let Some(held) = self.card_mut(card) {
                    held.owner = owner.clone();
                    held.session_id = session_id.clone();
                    held.updated_at = record.ts.clone();
                }
            }
            Action::Check {
                card,
                index,
                passed,
                proof,
            } => {
                if let Some(held) = self.card_mut(card)
                    && let Some(check) = held.checks.get_mut(*index)
                {
                    check.passed = *passed;
                    check.proof = proof.clone();
                    check.by = Some(record.by.clone());
                    check.at = Some(record.ts.clone());
                    held.updated_at = record.ts.clone();
                }
            }
            Action::Note {
                card,
                text,
                kind,
                options,
                to,
                answers,
            } => {
                if let Some(answered) = answers
                    && let Some(at) = self.note_index.get(answered).copied()
                {
                    let note = &mut self.notes[at];
                    if !note.answered && note.kind == NoteKind::Ask
                        && let Some(asked_on) = note.card.clone()
                        && let Some(count) = self.open_asks.get_mut(&asked_on)
                    {
                        *count = count.saturating_sub(1);
                    }
                    self.notes[at].answered = true;
                }
                if let Some(id) = card
                    && let Some(held) = self.card_mut(id)
                {
                    held.updated_at = record.ts.clone();
                    if *kind == NoteKind::Drop {
                        held.dropped = true;
                        let goal = id.clone();
                        for under in self.cards.iter_mut().filter(|under| under.parent.as_deref() == Some(goal.as_str())) {
                            under.dropped = true;
                        }
                    }
                }
                if *kind == NoteKind::Ask
                    && let Some(id) = card
                {
                    *self.open_asks.entry(id.clone()).or_default() += 1;
                }
                self.note_index.insert(record.seq, self.notes.len());
                self.notes.push(NoteState {
                    seq: record.seq,
                    ts: record.ts.clone(),
                    by: record.by.clone(),
                    card: card.clone(),
                    text: text.clone(),
                    kind: *kind,
                    options: options.clone(),
                    to: to.clone(),
                    answered: false,
                });
            }
        }
    }

    pub fn allows_action(&self, by: &Who, action: &Action) -> Result<(), String> {
        let known = |id: &str| -> Result<&Card, String> {
            self.find_card(id).ok_or_else(|| {
                format!("There is no card `{id}` on this project's board. Reading the board (the `board` action) lists the cards.")
            })
        };
        match action {
            Action::Add {
                parent,
                checks,
                blocks,
                ..
            } => {
                match parent {
                    None if !checks.is_empty() => {
                        return Err(
                            "A card with no `parent` is a goal, and a goal holds cards, not checks. \
                             Give `parent` (a goal's id) to add a card with checks, or leave the checks \
                             out to add a goal."
                                .into(),
                        );
                    }
                    None => {}
                    Some(parent) => {
                        let goal = known(parent)?;
                        if goal.dropped {
                            return Err(format!(
                                "`{parent}` was dropped, so nothing more is added under it. Add the card \
                                 under a goal that is on the board."
                            ));
                        }
                        if !goal.is_goal() {
                            return Err(format!(
                                "`{parent}` is a card, not a goal: a card's `parent` must be a goal (a \
                                 card with no parent). Its goal is `{}`.",
                                goal.parent.clone().unwrap_or_default()
                            ));
                        }
                        if checks.is_empty() {
                            return Err(
                                "A card needs at least one check: done is when its checks pass. Give \
                                 `checks`, a list of strings each saying what has to be true, such as \
                                 [\"tests pass\", \"manual updated\"]."
                                    .into(),
                            );
                        }
                    }
                }
                for blocked in blocks {
                    known(blocked)?;
                }
                Ok(())
            }
            Action::Assign { card, .. } => {
                let held = known(card)?;
                if held.dropped {
                    return Err(format!("`{card}` was dropped, so it is no longer anyone's to do."));
                }
                Ok(())
            }
            Action::Check { card, index, .. } => {
                let held = known(card)?;
                if held.dropped {
                    return Err(format!("`{card}` was dropped, so its checks no longer count."));
                }
                if held.is_goal() {
                    return Err(format!(
                        "`{card}` is a goal: its progress is its cards' checks. Check one of its cards."
                    ));
                }
                let check = held.checks.get(*index).ok_or_else(|| {
                    format!(
                        "`{card}` has {} checks, numbered 0 to {}; there is no check {index}.",
                        held.checks.len(),
                        held.checks.len().saturating_sub(1)
                    )
                })?;
                if check.person && by.kind != Kind::Person {
                    return Err(format!(
                        "Check {index} of `{card}` (\"{}\") is passed by a person: it is a review. Ask \
                         for it with a note of kind `ask`, or leave it for the review.",
                        check.text
                    ));
                }
                Ok(())
            }
            Action::Note {
                card,
                kind,
                options,
                to,
                answers,
                ..
            } => {
                if let Some(card) = card {
                    let held = known(card)?;
                    if held.dropped && *kind == NoteKind::Drop {
                        return Err(format!("`{card}` was dropped already."));
                    }
                }
                if *kind == NoteKind::Drop && card.is_none() {
                    return Err("A `drop` note takes the card it drops: give `card`.".into());
                }
                if *kind != NoteKind::Ask && (!options.is_empty() || to.is_some()) {
                    return Err(format!(
                        "`options` and `to` belong to a question (kind `ask`); this note is `{}`.",
                        kind.as_str()
                    ));
                }
                if let Some(answered) = answers {
                    let note = self.note_numbered(*answered).ok_or_else(|| {
                        format!("There is no note numbered {answered} in this project's log.")
                    })?;
                    if !matches!(note.kind, NoteKind::Ask | NoteKind::Ruling) {
                        return Err(format!(
                            "Note {answered} is a `{}`: only a question (`ask`) or a `ruling` is answered.",
                            note.kind.as_str()
                        ));
                    }
                    if note.answered {
                        return Err(format!("Note {answered} has been answered already."));
                    }
                    let an_agents_open_question = note.kind == NoteKind::Ask
                        && note.by.kind == Kind::Agent
                        && note.to.is_none();
                    if by.kind != Kind::Person && !an_agents_open_question {
                        return Err(format!(
                            "Note {answered} is answered by a person: a ruling is reviewed, and a question \
                             put to someone is answered, by the operator."
                        ));
                    }
                    if by.kind != Kind::Person && note.by.name == by.name && note.by.session_id == by.session_id {
                        return Err(format!(
                            "Note {answered} is your own question: another agent or the operator answers it."
                        ));
                    }
                }
                Ok(())
            }
        }
    }
}

pub struct Read {
    pub records: Vec<Record>,
    pub unreadable: Vec<usize>,
    pub missing: Vec<(u64, u64)>,
}

impl Read {
    pub fn nothing() -> Read {
        Read { records: Vec::new(), unreadable: Vec::new(), missing: Vec::new() }
    }

    pub fn is_whole(&self) -> bool {
        self.unreadable.is_empty() && self.missing.is_empty()
    }

    pub fn missing_said(&self) -> String {
        said_as_ranges(&self.missing)
    }
}

fn said_as_ranges(ranges: &[(u64, u64)]) -> String {
    ranges.iter().map(|(from, to)| if from == to { from.to_string() } else { format!("{from}-{to}") }).collect::<Vec<_>>().join(", ")
}

pub const BOARD_MARKS_FOLDER: &str = "project-board-marks";
pub const THE_LOSS_ACCEPTED: &str = "The operator accepted that this board lost records";

fn the_mark_file(seal: &Seal) -> Option<PathBuf> {
    Some(seal.data_root.as_ref()?.join(BOARD_MARKS_FOLDER).join(format!("{}.seq", seal.id.as_ref()?.id_text())))
}

#[derive(Clone, Copy)]
struct Mark {
    first: u64,
    last: u64,
}

fn a_mark_said(held: &str) -> Option<Mark> {
    let (last, first) = held.trim().split_once(" from ")?;
    let mark = Mark { first: first.parse().ok()?, last: last.parse().ok()? };
    (mark.first <= 1 && mark.first <= mark.last).then_some(mark)
}

fn the_mark(seal: &Seal) -> Result<Option<Mark>, String> {
    let Some(path) = the_mark_file(seal) else { return Ok(None) };
    let mut held = String::new();
    match open_unfollowed(&path, std::fs::OpenOptions::new().read(true)).and_then(|file| std::io::Read::read_to_string(&mut std::io::Read::take(file, 64), &mut held)) {
        Ok(_) => a_mark_said(&held).map(Some).ok_or_else(|| format!(
            "{} does not hold a record number and the number the board begins from, so this board's last record number is not known and the board is not read. The operator restores it from a backup, or removes it, and reads the board again; with it removed the board's own last record counts as its last.",
            path.display()
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(a_file_read_refusal(&path, &err, "the board is read again")),
    }
}

fn raise_the_mark(seal: &Seal, seq: u64, born: bool) -> Result<(), String> {
    let Some(path) = the_mark_file(seal) else { return Ok(()) };
    let held = the_mark(seal)?;
    if held.is_some_and(|held| held.last >= seq) {
        return Ok(());
    }
    let first = held.map_or(u64::from(!born), |held| held.first);
    crate::storage::atomic::write_replace(&path, format!("{seq} from {first}").as_bytes(), crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data)
        .map_err(|err| format!("{} could not be written: {err}", path.display()))
}

fn ranges_accepted(records: &[Record]) -> Vec<(u64, u64)> {
    records
        .iter()
        .filter(|record| record.by.kind == Kind::Daemon)
        .filter_map(|record| match &record.action {
            Action::Note { card: None, kind: NoteKind::Note, text, .. } => text.strip_prefix(THE_LOSS_ACCEPTED)?.strip_prefix(": ").map(|ranges| (record.seq, ranges.trim_end_matches('.'))),
            _ => None,
        })
        .flat_map(|(noted_at, ranges)| ranges.split(", ").map(|range| (noted_at, range.to_string())).collect::<Vec<_>>())
        .filter_map(|(noted_at, range)| match range.split_once('-') {
            Some((from, to)) => Some((from.parse().ok()?, to.parse().ok()?, noted_at)),
            None => range.parse().ok().map(|one| (one, one, noted_at)),
        })
        .filter(|(_, to, noted_at)| to < noted_at)
        .map(|(from, to, _)| (from, to))
        .collect()
}

fn the_numbers_missing(records: &[Record], mark: Option<Mark>) -> Vec<(u64, u64)> {
    let mut gaps = Vec::new();
    let mut expected = match (records.first(), mark) {
        (Some(first), _) if first.is_the_birth() => 0,
        (_, Some(mark)) => mark.first,
        (Some(_), None) => 1,
        (None, None) => 0,
    };
    for record in records {
        if record.seq > expected {
            gaps.push((expected, record.seq - 1));
        }
        expected = record.seq.saturating_add(1);
    }
    if let Some(mark) = mark
        && mark.last >= expected
    {
        gaps.push((expected, mark.last));
    }
    let accepted = ranges_accepted(records);
    gaps.into_iter().flat_map(|gap| outside_of(gap, &accepted)).collect()
}

fn outside_of(gap: (u64, u64), accepted: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut left = vec![gap];
    for &(from, to) in accepted {
        left = left
            .into_iter()
            .flat_map(|(start, end)| {
                let mut kept = Vec::new();
                if to < start || from > end {
                    kept.push((start, end));
                } else {
                    if from > start { kept.push((start, from - 1)); }
                    if to < end { kept.push((to + 1, end)); }
                }
                kept
            })
            .collect();
    }
    left
}

pub const SEAL_FILE: &str = "project-log.key";

#[derive(Clone)]
pub struct Seal {
    key: Vec<u8>,
    data_root: Option<PathBuf>,
    id: Option<identity::ProjectId>,
    before_ids: bool,
}

fn not_a_resolute_project(root: &Path) -> String {
    format!(
        "{} is not a Resolute project, so its board is neither read nor written. The operator makes it one with New project on the Projects page.",
        root.display()
    )
}

pub fn held_for_the_operator_said(data_root: &Path, root: &Path) -> Option<String> {
    match Seal::of_data_root(data_root).and_then(|seal| identity::what_folder_is(data_root, root, &seal)) {
        Ok(identity::FolderIs::NeedsTheOperator { id, recorded }) => Some(identity::a_hold_said_for(&id, &recorded, root, &identity::the_hold_now(data_root, &id))),
        _ => None,
    }
}

fn not_a_project_said_plainly(data_root: &Path, root: &Path) -> String {
    let seal = Seal::of_data_root(data_root);
    match seal.and_then(|seal| identity::what_folder_is(data_root, root, &seal)) {
        Ok(identity::FolderIs::Moved { was, .. }) => format!(
            "{} holds the board of the project that was at {}, which is no longer there, so this looks like that project moved here. It is not that project: Resolute never moves a project by itself, and moving one is not available yet. Nothing was read or written. The operator moves the folder back to {}.",
            root.display(),
            was.display(),
            was.display()
        ),
        Ok(identity::FolderIs::CopyOf { original, .. }) => format!(
            "{} is a copy of the project at {}, which is still there, so it is not a project and not a move. Nothing was read or written. The operator can make the copy a new project of its own with Make it a new project on the Projects page, which takes nothing from the original.",
            root.display(),
            original.display()
        ),
        Ok(identity::FolderIs::NeedsTheOperator { id, recorded }) => identity::a_hold_said_for(&id, &recorded, root, &identity::the_hold_now(data_root, &id)),
        Ok(identity::FolderIs::Project(_) | identity::FolderIs::Neither) | Err(_) => not_a_resolute_project(root),
    }
}

impl Seal {
    pub fn of_data_root(data_root: &Path) -> Result<Seal, String> {
        let path = data_root.join(SEAL_FILE);
        not_a_link(&path)?;
        let made = crate::daemon::browser::mint()?;
        match crate::storage::atomic::write_new(
            &path,
            made.as_bytes(),
            crate::storage::perms::Policy::default(),
            crate::storage::perms::Class::Data,
        ) {
            Err(err) if err.kind() != std::io::ErrorKind::AlreadyExists => {
                return Err(format!("{} could not be written: {err}. The operator makes the data root writable by the account running Resolute and frees space if the disk is full, then opens the project again.", path.display()));
            }
            _ => {}
        }
        let mut held = String::new();
        open_unfollowed(&path, std::fs::OpenOptions::new().read(true))
            .and_then(|mut file| std::io::Read::read_to_string(&mut file, &mut held))
            .map_err(|err| a_file_read_refusal(&path, &err, "the project is opened again"))?;
        let key = held.trim().as_bytes().to_vec();
        if key.len() < 32 {
            return Err(format!(
                "{} holds too short a key to seal a project's log. Remove it and act again; a new \
                 one is made, and the records sealed with the old one read as not this daemon's.",
                path.display()
            ));
        }
        Ok(Seal { key, data_root: Some(data_root.to_path_buf()), id: None, before_ids: false })
    }

    #[cfg(test)]
    pub(crate) fn of_key(key: &[u8]) -> Seal {
        Seal { key: key.to_vec(), data_root: None, id: None, before_ids: true }
    }

    pub(crate) fn bound_to(&self, root: &Path) -> Result<Seal, String> {
        let Some(data_root) = &self.data_root else {
            return Ok(self.clone());
        };
        match identity::seal_for(data_root, root)? {
            Some((id, before_ids)) => Ok(Seal { key: self.key.clone(), data_root: self.data_root.clone(), id: Some(id), before_ids }),
            None => Err(not_a_project_said_plainly(data_root, root)),
        }
    }

    pub(crate) fn if_kept(data_root: &Path) -> Option<Seal> {
        std::fs::symlink_metadata(data_root.join(SEAL_FILE)).ok()?;
        Seal::of_data_root(data_root).ok()
    }

    pub(crate) fn opens_for(&self, id: &identity::ProjectId, line: &str) -> bool {
        self.opens_as(Some(id), line)
    }

    pub(crate) fn opens_before_ids(&self, line: &str) -> bool {
        self.opens_as(None, line)
    }

    fn opens_as(&self, id: Option<&identity::ProjectId>, line: &str) -> bool {
        let Some(mut value) = serde_json::from_str::<Value>(line).ok() else { return false };
        let Some(sig) = value.as_object_mut().and_then(|held| held.remove("sig")) else { return false };
        let Some(record) = Record::from_json(&value) else { return false };
        sig.as_str().is_some_and(|sig| crate::daemon::browser::same_secret(sig, &self.sign_as(id, &record.to_json().to_string())))
    }

    fn sign(&self, body: &str) -> String {
        self.sign_as(self.id.as_ref(), body)
    }

    fn sign_as(&self, id: Option<&identity::ProjectId>, body: &str) -> String {
        let body = match id {
            Some(id) => format!("{id}\n{body}"),
            None => body.to_string(),
        };
        let body = body.as_str();
        let mut block = [0u8; 64];
        if self.key.len() > 64 {
            block[..32].copy_from_slice(&crate::events::log::sha256(&self.key));
        } else {
            block[..self.key.len()].copy_from_slice(&self.key);
        }
        let mut inner: Vec<u8> = block.iter().map(|byte| byte ^ 0x36).collect();
        inner.extend_from_slice(body.as_bytes());
        let mut outer: Vec<u8> = block.iter().map(|byte| byte ^ 0x5c).collect();
        outer.extend_from_slice(&crate::events::log::sha256(&inner));
        crate::events::log::sha256(&outer)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn sealed_line(&self, record: &Record) -> String {
        let body = record.to_json();
        let sig = self.sign(&body.to_string());
        let mut line = body;
        line["sig"] = json!(sig);
        line.to_string()
    }

    fn opened(&self, line: &str) -> Option<Record> {
        if self.data_root.is_some() && self.id.is_none() {
            return None;
        }
        let mut value = serde_json::from_str::<Value>(line).ok()?;
        let sig = value.as_object_mut()?.remove("sig")?;
        let record = Record::from_json(&value)?;
        let body = record.to_json().to_string();
        let sig = sig.as_str()?;
        let opened = crate::daemon::browser::same_secret(sig, &self.sign(&body))
            || (self.before_ids && self.id.is_some() && crate::daemon::browser::same_secret(sig, &self.sign_as(None, &body)));
        opened.then_some(record)
    }
}

fn not_a_link(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(found) if found.file_type().is_symlink() => Err(crate::storage::obstacle::refuse(format!(
            "{} is a symbolic link, and a project's log is read and written only in the project's \
             own `.resolute` folder, never through a link that could lead anywhere. Remove the \
             link and act again.",
            path.display()
        ))),
        _ => Ok(()),
    }
}

fn a_file_read_refusal(path: &Path, err: &std::io::Error, again: &str) -> String {
    let path = path.display();
    if err.raw_os_error() == Some(libc::ELOOP) {
        return format!("{path} is a link, and Resolute reads it only as a file, never through a link. The operator replaces the link with the file itself, then {again}.");
    }
    match err.kind() {
        std::io::ErrorKind::PermissionDenied => format!("{path} cannot be read: {err}. The account that owns the file gives the account running Resolute read access (`ls -l` names the owner), then {again}."),
        std::io::ErrorKind::InvalidData if err.get_ref().is_some_and(|inner| inner.is::<std::string::FromUtf8Error>()) => format!("{path} is not text, so it is damaged ({err}). The operator restores it from the installation's backup, then {again}."),
        std::io::ErrorKind::Other | std::io::ErrorKind::InvalidData => format!("{path} cannot be read: {err}"),
        _ => format!("{path} cannot be read: {err}. The operator checks the disk and the file's owner and permissions, then {again}."),
    }
}

fn open_unfollowed(path: &Path, options: &mut std::fs::OpenOptions) -> std::io::Result<std::fs::File> {
    options.custom_flags(libc::O_NOFOLLOW).open(path).map_err(|error| {
        if error.raw_os_error() == Some(libc::ELOOP) { crate::storage::obstacle::refuse(error) } else { error }
    })
}

fn held_log_directory(project_root: &Path, make: bool) -> std::io::Result<Option<std::fs::File>> {
    use std::os::fd::AsRawFd;
    let root = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(project_root)?;
    let child = PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), root.as_raw_fd())).join(crate::reporting::PROJECT_SUBDIR);
    if make {
        match std::fs::create_dir(&child) {
            Err(err) if err.kind() != std::io::ErrorKind::AlreadyExists => return Err(err),
            _ => {}
        }
    }
    match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(&child) {
        Ok(directory) => {
            if make {
                use std::os::unix::fs::PermissionsExt;
                let mode = directory.metadata()?.permissions().mode() & 0o777;
                if mode & !crate::storage::tree::DIR_MODE != 0 {
                    directory.set_permissions(std::fs::Permissions::from_mode(mode & crate::storage::tree::DIR_MODE))?;
                }
                let _ = a_first_board_write_leaves_a_definition(project_root, &directory);
            }
            Ok(Some(directory))
        },
        Err(err) if !make && err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(if matches!(err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) {
            crate::storage::obstacle::refuse(err)
        } else { err }),
    }
}
fn a_first_board_write_leaves_a_definition(project_root: &Path, directory: &std::fs::File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let held = PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), directory.as_raw_fd()));
    let definition = held.join(crate::reporting::project::MANIFEST_FILE);
    if std::fs::symlink_metadata(held.join(LOG_FILE)).is_ok() || std::fs::symlink_metadata(&definition).is_ok() {
        return Ok(());
    }
    let title = project_root
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| project_root.display().to_string());
    match crate::storage::atomic::write_new(&definition, a_project_definition(&title).as_bytes(), crate::storage::perms::Policy::configured_for_operator(), crate::storage::perms::Class::Data) {
        Err(err) if err.kind() != std::io::ErrorKind::AlreadyExists => Err(err),
        _ => Ok(()),
    }
}

fn held_log_path(directory: &std::fs::File) -> PathBuf {
    use std::os::fd::AsRawFd;
    PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), directory.as_raw_fd())).join(LOG_FILE)
}

pub const MOST_LOG_BYTES_A_PAGE_READS: u64 = 16 * 1024 * 1024;

pub const WHEN_A_PAGE_CANNOT_READ_A_PROJECT: &str = "When a page cannot read a project";

pub fn read_log(project_root: &Path, seal: &Seal) -> Result<Read, String> {
    read_log_within(project_root, seal, crate::storage::atomic::MOST_RECORD_FILE_BYTES)
}
fn read_log_within(project_root: &Path, seal: &Seal, most: u64) -> Result<Read, String> {
    #[cfg(test)]
    { read_log_checked(project_root, seal, most, &|| {}) }
    #[cfg(not(test))]
    { read_log_checked(project_root, seal, most) }
}
fn read_log_checked(project_root: &Path, seal: &Seal, most: u64, #[cfg(test)] checked: &dyn Fn()) -> Result<Read, String> {
    let path = log_file(project_root);
    if let Some(dir) = path.parent() {
        not_a_link(dir)?;
    }
    not_a_link(&path)?;
    let seal = &seal.bound_to(project_root)?;
    let Some(directory) = held_log_directory(project_root, false).map_err(|err| err.to_string())? else {
        return Ok(Read { missing: the_numbers_missing(&[], the_mark(seal)?), ..Read::nothing() });
    };
    let path = held_log_path(&directory);
    #[cfg(test)]
    checked();
    read_log_path(&path, seal, most).map_err(|why| why.replace(&path.display().to_string(), &log_file(project_root).display().to_string()))
}
fn a_page_of(reader: &mut impl std::io::Read, most: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(reader, most.saturating_add(1)), &mut bytes)?;
    Ok(bytes)
}

fn read_log_path(path: &Path, seal: &Seal, most: u64) -> Result<Read, String> {
    let too_long = |size: u64| std::io::Error::other(format!(
        "it is {size} bytes, and a page reads a project log of at most {most}. Read it on the machine with `resolute project show`; the manual says more under \"{WHEN_A_PAGE_CANNOT_READ_A_PROJECT}\""
    ));
    let text = match open_unfollowed(path, std::fs::OpenOptions::new().read(true)).and_then(|mut file| {
        let held_to_a_page = most < crate::storage::atomic::MOST_RECORD_FILE_BYTES;
        let size = file.metadata()?.len();
        if held_to_a_page && size > most { return Err(too_long(size)); }
        let bytes = if held_to_a_page { a_page_of(&mut file, most)? } else { crate::storage::atomic::read_record_bytes(&mut file, path)? };
        if held_to_a_page && bytes.len() as u64 > most { return Err(std::io::Error::other(format!(
            "it grew past {most} bytes while it was read, and a page reads a project log of at most {most}. Read it on the machine with `resolute project show`; the manual says more under \"{WHEN_A_PAGE_CANNOT_READ_A_PROJECT}\""
        ))); }
        String::from_utf8(bytes).map_err(|why| std::io::Error::new(std::io::ErrorKind::InvalidData, why))
    }) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Read { missing: the_numbers_missing(&[], the_mark(seal)?), ..Read::nothing() });
        }
        Err(err) => return Err(a_file_read_refusal(path, &err, "the project is read again")),
    };
    let mut records = Vec::new();
    let mut unreadable = Vec::new();
    let mut state = State::default();
    let finished = text.rfind('\n').map_or("", |end| &text[..=end]);
    for (at, line) in finished.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match seal.opened(line) {
            Some(record)
                if state.fits_the_log(&record)
                    && state.allows_action(&record.by, &record.action).is_ok() =>
            {
                state.apply_record(&record);
                records.push(Record { line: at + 1, ..record });
            }
            _ => unreadable.push(at + 1),
        }
    }
    let missing = the_numbers_missing(&records, the_mark(seal)?);
    Ok(Read {
        records,
        unreadable,
        missing,
    })
}

pub fn append_record(
    project_root: &Path,
    seal: &Seal,
    by: &Who,
    action: Action,
    now: i64,
) -> Result<Record, String> {
    #[cfg(test)]
    { append_record_checked(project_root, seal, by, action, now, &|| {}) }
    #[cfg(not(test))]
    { append_record_checked(project_root, seal, by, action, now) }
}
pub fn record_the_loss_accepted(project_root: &Path, seal: &Seal, now: i64) -> Result<Record, String> {
    let placeholder = Action::Note { card: None, text: String::new(), kind: NoteKind::Note, options: Vec::new(), to: None, answers: None };
    #[cfg(test)]
    { append_record_before_lock(project_root, seal, &Who::the_daemon(), placeholder, now, Appending::TheLossAccepted, &|| {}, &|| {}) }
    #[cfg(not(test))]
    { append_record_before_lock(project_root, seal, &Who::the_daemon(), placeholder, now, Appending::TheLossAccepted) }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Appending {
    Ordinary,
    TheLossAccepted,
}
fn append_record_checked(project_root: &Path, seal: &Seal, by: &Who, action: Action, now: i64, #[cfg(test)] checked: &dyn Fn()) -> Result<Record, String> {
    #[cfg(test)]
    { append_record_before_lock(project_root, seal, by, action, now, Appending::Ordinary, checked, &|| {}) }
    #[cfg(not(test))]
    { append_record_before_lock(project_root, seal, by, action, now, Appending::Ordinary) }
}
fn the_loss_refused(project_root: &Path, read: &Read, mark: Option<Mark>) -> String {
    let last = mark.map(|mark| mark.last).into_iter().chain(read.missing.iter().map(|(_, to)| *to)).max().unwrap_or_default();
    format!(
        "{} is missing record number(s) {} of this board, which had reached record {last}, so nothing was recorded: \
         continuing a log that lost records would number new ones as if nothing had happened. The operator restores the \
         log from a backup that reaches record {last} (a restored log that stops short of it helps only with the numbers \
         it holds), or accepts the loss with `resolute project reset-seq <project folder>` on their own terminal, which \
         records the acceptance as a sealed note on the board.",
        log_file(project_root).display(),
        read.missing_said()
    )
}
#[allow(clippy::too_many_arguments)]
fn append_record_before_lock(project_root: &Path, seal: &Seal, by: &Who, action: Action, now: i64, appending: Appending, #[cfg(test)] checked: &dyn Fn(), #[cfg(test)] before_lock: &dyn Fn()) -> Result<Record, String> {
    let seal = &seal.bound_to(project_root)?;
    let path = log_file(project_root);
    if let Some(dir) = path.parent() { not_a_link(dir)?; }
    not_a_link(&path)?;
    not_a_link(&path.with_file_name(format!("{LOG_FILE}.lock")))?;
    #[cfg(test)]
    before_lock();
    let directory = held_log_directory(project_root, true).map_err(|err| err.to_string())?.ok_or("The project's log folder is missing.")?;
    let path = held_log_path(&directory);
    let held_root = crate::tools::beneath::descriptor_path(&directory);
    let companion = held_root.join(crate::storage::lock::lock_name_of(LOG_FILE));
    let file = crate::tools::beneath::append_unfollowed(&held_root, &companion, crate::storage::perms::DATA_DEFAULT)
        .map_err(|why| format!("{} could not be locked: {why}. The operator checks that the account Resolute runs as owns it and that its disk has room, then acts again.", log_file(project_root).with_file_name(crate::storage::lock::lock_name_of(LOG_FILE)).display()))?;
    let held = crate::storage::lock::exclusive_opened(file, &companion);
    if !held.was_taken() {
        if held.refused_kind() == std::io::ErrorKind::TimedOut {
            return Err(format!("{} is busy: another writer is recording to this project's log, so nothing was recorded. Try again after that writer finishes.", log_file(project_root).display()));
        }
        return Err(format!(
            "{} could not be locked, so nothing was recorded. Check who owns {} and whether this \
             account may write there.",
            path.display(),
            path.parent().map(|dir| dir.display().to_string()).unwrap_or_default()
        ));
    }
    let read = read_log_path(&path, seal, crate::storage::atomic::MOST_RECORD_FILE_BYTES)?;
    #[cfg(test)]
    checked();
    let mark = the_mark(seal)?;
    let action = match (appending, read.missing.is_empty()) {
        (Appending::Ordinary, true) => action,
        (Appending::Ordinary, false) => return Err(the_loss_refused(project_root, &read, mark)),
        (Appending::TheLossAccepted, true) => return Err(format!("{} is missing no record number, so there is no loss to accept. Nothing was recorded.", log_file(project_root).display())),
        (Appending::TheLossAccepted, false) => Action::Note { card: None, text: format!("{THE_LOSS_ACCEPTED}: {}.", read.missing_said()), kind: NoteKind::Note, options: Vec::new(), to: None, answers: None },
    };
    let mut state = State::from_records(&read.records);
    state.last_seq = state.last_seq.max(mark.map_or(0, |mark| mark.last));
    state.allows_action(by, &action)?;
    let the_birth = read.records.is_empty() && read.unreadable.is_empty() && by.kind == Kind::Daemon && matches!(&action, Action::Note { card: None, kind: NoteKind::Note, text, .. } if text == A_PROJECT_WAS_MADE);
    let seq = if the_birth { 0 } else { state.last_seq.checked_add(1).ok_or_else(|| {
        format!("{} has reached the last record number it can hold, so nothing more is recorded on this board. The operator makes a new project for further work; this board stays readable.", path.display())
    })? };
    let action = match action {
        Action::Add {
            title,
            parent,
            detail,
            checks,
            blocks,
            ..
        } => Action::Add {
            card: format!("c{seq}"),
            title,
            parent,
            detail,
            checks,
            blocks,
        },
        other => other,
    };
    let record = Record {
        seq,
        ts: crate::events::clock::iso8601(now),
        at: now,
        by: by.clone(),
        action,
        line: 0,
    };
    let mut file = crate::storage::atomic::open_regular_for_append(std::fs::OpenOptions::new().read(true).create(true).append(true).mode(crate::storage::perms::DATA_DEFAULT), libc::O_NOFOLLOW, &path)
    .map_err(|err| format!("{} could not be opened to append: {err}. The operator checks that the account Resolute runs as owns it and that its disk has room, then acts again.", path.display()))?;
    if file.metadata().map(|held| std::os::unix::fs::MetadataExt::nlink(&held) > 1).unwrap_or(true) {
        return Err(crate::storage::obstacle::refuse(format!(
            "{} has another name elsewhere (a hard link), so nothing is written through it. Nothing was recorded. Replace it with a file of its own before trying again.",
            log_file(project_root).display()
        )));
    }
    let before = file
        .metadata()
        .map_err(|err| format!("{} could not be read before appending: {err}. The operator checks that the account Resolute runs as owns it and that its disk has room, then acts again.", path.display()))?
        .len();
    let mut last = *b"\n";
    if before > 0 {
        std::os::unix::fs::FileExt::read_exact_at(&file, &mut last, before - 1)
            .map_err(|err| format!("{} could not be read before appending: {err}. The operator checks that the account Resolute runs as owns it and that its disk has room, then acts again.", path.display()))?;
    }
    let ended = if last[0] == b'\n' { "" } else { "\n" };
    let line = format!("{ended}{}\n", seal.sealed_line(&record));
    crate::storage::atomic::record_file_size(&log_file(project_root), before.saturating_add(line.len() as u64), "appended").map_err(|why| why.to_string())?;
    let written = file
        .write_all(line.as_bytes())
        .and_then(|_| file.sync_data());
    if let Err(err) = written {
        let _ = file.set_len(before);
        return Err(format!("{} could not be written: {err}. The operator checks that the account Resolute runs as owns it and that its disk has room, then acts again.", path.display()));
    }
    if before == 0
        && let Some(data_root) = &seal.data_root
    {
        let _ = identity::board_begun(data_root, project_root, line.trim_end_matches('\n'));
    }
    let _ = raise_the_mark(seal, record.seq, record.is_the_birth() || read.records.first().is_some_and(Record::is_the_birth));
    Ok(record)
}

pub const PROJECTS_KEY: &str = "stores.projects";
pub const DEFAULT_PROJECTS_FOLDER: &str = "~/Projects";
pub const KNOWN_FILE: &str = "projects.json";
pub const LOG_PAGE_LIMIT: u64 = 1000;
pub const LOG_PAGE_DEFAULT: u64 = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Template {
    Plain,
    Code,
    Research,
    Writing,
}

impl Template {
    pub const ALL: &'static [(&'static str, Template)] = &[
        ("none", Template::Plain),
        ("code", Template::Code),
        ("research", Template::Research),
        ("writing", Template::Writing),
    ];

    pub fn template_named(raw: &str) -> Result<Template, String> {
        Template::ALL
            .iter()
            .find(|(name, _)| *name == raw.trim())
            .map(|(_, template)| *template)
            .ok_or_else(|| {
                format!(
                    "`{raw}` is not a template. The templates are {}.",
                    Template::ALL.iter().map(|(name, _)| *name).collect::<Vec<_>>().join(", ")
                )
            })
    }

    fn template_folders(self) -> &'static [&'static str] {
        match self {
            Template::Plain | Template::Code => &[],
            Template::Research => &["sources", "notes"],
            Template::Writing => &["drafts", "notes"],
        }
    }

    fn starting_instructions(self, name: &str) -> String {
        let body = match self {
            Template::Plain => "What this project is for, and what anyone working in it should know.",
            Template::Code => "What this code is for, how to build it and run its tests, and the conventions a change must keep.\n\nWhen work begins, check whether this folder is in a Git repository, its own or one enclosing it: `git rev-parse --is-inside-work-tree` prints `true` inside one. If it is in none, run `git init` here before the first change and tell the operator you did. If it is in one already, work in that repository and do not run `git init`.",
            Template::Research => "The question this research answers. Sources go in `sources/`, working notes in `notes/`; every claim names the source it rests on.",
            Template::Writing => "What this piece is, who reads it and in what voice. Drafts go in `drafts/`, notes in `notes/`.",
        };
        format!("# {name}\n\n{body}\n")
    }
}

pub fn a_project_definition(title: &str) -> String {
    format!(
        "[project]\nname = {}\nsummary = {}\n",
        toml_edit::Value::from(a_project_slug(title)),
        toml_edit::Value::from(title)
    )
}

pub(crate) fn a_project_slug(title: &str) -> String {
    let mut name = String::new();
    for held in title.chars().flat_map(char::to_lowercase) {
        if held.is_ascii_lowercase() || held.is_ascii_digit() {
            name.push(held);
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    match name.trim_end_matches('-') {
        "" => "project".to_string(),
        kept => kept.to_string(),
    }
}

pub fn projects_folder(data_root: &Path, configured: Option<&str>) -> PathBuf {
    let raw = configured.map(str::trim).filter(|held| !held.is_empty()).unwrap_or(DEFAULT_PROJECTS_FOLDER);
    let path = crate::config::load::expand_home(raw);
    match path.is_absolute() {
        true => path,
        false => data_root.join(path),
    }
}

pub fn known_projects(data_root: &Path) -> Vec<PathBuf> {
    the_projects_listed(data_root).unwrap_or_default()
}

pub fn the_projects_listed(data_root: &Path) -> Result<Vec<PathBuf>, String> {
    identity::listed_folders(data_root).map_err(|why| format!("{why} The projects made on the Projects page are not listed."))
}

pub(crate) fn holds_a_board(folder: &Path) -> bool {
    std::fs::symlink_metadata(log_file(folder)).is_ok() || std::fs::symlink_metadata(crate::reporting::project_file(folder)).is_ok()
}

pub(crate) fn sessions_ran_in(data_root: &Path) -> (Vec<(String, PathBuf, String)>, Vec<String>) {
    let layout = crate::storage::Layout::at(data_root);
    let mut started: Vec<(String, PathBuf, String)> = Vec::new();
    let mut unread = Vec::new();
    for id in crate::cli::sessions_cmd::session_ids(&layout) {
        let events = match crate::cli::sessions_cmd::try_read_events(&layout, &id) {
            Ok(events) => events,
            Err(err) => {
                unread.push(format!("{id} ({err})"));
                continue;
            }
        };
        for event in events.iter().filter(|event| event.event_type == "session_start") {
            let Some(path) = event.payload.get("project_path").and_then(Value::as_str) else { continue };
            started.push((id.clone(), PathBuf::from(path), event.ts.clone()));
        }
    }
    (started, unread)
}

fn a_list_it_can_read(path: &Path) -> Result<Option<Value>, String> {
    match crate::storage::atomic::read_regular_text(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!(
            "{} cannot be read: {err}. The operator restores read access to it (its owner or permissions), then acts again.",
            path.display()
        )),
        Ok(text) => serde_json::from_str::<Value>(&text).map(Some).map_err(|err| {
            format!(
                "{} does not read ({err}), so it was left as it is rather than written over. The operator \
                 repairs it or moves it aside, then acts again.",
                path.display()
            )
        }),
    }
}

fn no_project_at_a_protected_place(root: &Path) -> Result<(), String> {
    match crate::sandbox::protected::protected_place_in_a_project(root) {
        Some(why) => Err(format!("{why} A project is not made there. Nothing was made.")),
        None => Ok(()),
    }
}

pub fn not_the_data_root(root: &Path, data_root: &Path) -> Result<(), String> {
    let kept = std::fs::canonicalize(data_root).unwrap_or_else(|_| data_root.to_path_buf());
    if kept.starts_with(root) || root.starts_with(&kept) {
        return Err(format!(
            "{} holds Resolute's own data, so it is not a project: a project's log would sit among \
             the operator's settings and keys. Choose the folder the work lives in.",
            root.display()
        ));
    }
    Ok(())
}

pub fn operators_words(text: &str) -> String {
    let kept: String = text
        .chars()
        .filter(|ch| !ch.is_control() || *ch == '\n' || *ch == '\t')
        .collect();
    format!("The operator asks:\n{}\n", kept.trim())
}

pub(crate) fn the_board_born(data_root: &Path, root: &Path) -> Result<(), String> {
    if identity::first_board_line(root).is_some() {
        return Ok(());
    }
    append_record(
        root,
        &Seal::of_data_root(data_root)?,
        &Who::the_daemon(),
        Action::Note { card: None, text: A_PROJECT_WAS_MADE.to_string(), kind: NoteKind::Note, options: Vec::new(), to: None, answers: None },
        log_clock_now(),
    )
    .map(|_| ())
}

fn remember_project(data_root: &Path, root: &Path, may_reactivate: bool) -> Result<(), String> {
    match may_reactivate {
        true => identity::listed_as(data_root, root).map(|_| ()),
        false => identity::listed_as_without_reactivating(data_root, root).map(|_| ()),
    }
}

pub const A_REMOVED_PROJECTS_SHARE_IS_DELETED: &str = "The copy Resolute held ready to share it was deleted from Resolute's data folder, so none of its files stay there. Once the folder is made a project again, sharing it makes a fresh copy.";

pub const MOVING_A_PROJECT_IS_NOT_AVAILABLE_YET: &str = "Moving a project is not available until its memory, history and permissions are held by its id. Nothing was moved. The operator keeps the project in its folder until then, or moves the folder back to where Resolute lists it.";

pub const CLOSED_FILE: &str = "projects-closed.json";
pub const REMOVED_FILE: &str = "projects-removed.json";

fn folders_set_aside(data_root: &Path, file: &str) -> Result<Vec<PathBuf>, String> {
    match a_list_it_can_read(&data_root.join(file))? {
        None => Ok(Vec::new()),
        Some(value) => serde_json::from_value::<Vec<String>>(value)
            .map(|paths| paths.into_iter().map(PathBuf::from).collect())
            .map_err(|err| {
                format!(
                    "{} is not a list of folders ({err}); it was left as it is. The operator repairs it, or moves it aside to start an empty list, then acts again.",
                    data_root.join(file).display()
                )
            }),
    }
}

fn the_same_folder(held: &Path, root: &Path) -> bool {
    held == root || std::fs::canonicalize(held).is_ok_and(|held| held == root)
}

fn not_written(path: &Path, err: impl std::fmt::Display) -> String {
    format!(
        "{} could not be written: {err}. The operator restores write permission on it, or frees space on its disk, then acts again.",
        path.display()
    )
}

fn not_locked(path: &Path) -> String {
    format!(
        "{} could not be locked (another Resolute process holds it, or its owner or permissions changed), so nothing was changed. The operator checks that the account Resolute runs as owns it, then acts again.",
        path.display()
    )
}

pub fn closed_projects(data_root: &Path) -> Result<Vec<PathBuf>, String> {
    identity::folders_with(data_root, identity::Status::Closed)
}

pub fn removed_projects(data_root: &Path) -> Result<Vec<PathBuf>, String> {
    identity::folders_with(data_root, identity::Status::Removed)
}

#[cfg(test)]
fn is_a_closed_project(data_root: &Path, folder: &Path) -> bool {
    let root = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    closed_projects(data_root).unwrap_or_default().iter().any(|held| the_same_folder(held, &root))
}

#[cfg(test)]
fn is_removed(data_root: &Path, folder: &Path) -> bool {
    let root = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    removed_projects(data_root).unwrap_or_default().iter().any(|held| the_same_folder(held, &root))
}

fn no_longer_set_aside(data_root: &Path, root: &Path) -> Result<(), String> {
    identity::stands(data_root, root, identity::Status::Project).map(|_| ())
}

#[cfg(test)]
thread_local! {
    static BETWEEN_THE_READ_AND_THE_WRITE: std::cell::RefCell<Option<Box<dyn Fn()>>> = const { std::cell::RefCell::new(None) };
}

pub fn close_project(data_root: &Path, root: &Path, open_beneath: lifecycle::OpenBeneath) -> Result<bool, String> {
    not_the_data_root(root, data_root)?;
    if removed_projects(data_root)?.iter().any(|held| the_same_folder(held, root)) {
        return Err(format!(
            "{} was removed from Resolute, so there is nothing to close. The operator makes it a project again with New project on the Projects page, as admin (signed in to the page with the user password), choosing this folder as its location.",
            root.display()
        ));
    }
    a_project_it_lists(data_root, root, "closed")?;
    if closed_projects(data_root)?.iter().any(|held| the_same_folder(held, root)) {
        return Ok(false);
    }
    let _closing = lifecycle::moving(data_root, root, "closed", open_beneath, lifecycle::ENTRIES_DRAIN_WITHIN)?;
    #[cfg(test)]
    BETWEEN_THE_READ_AND_THE_WRITE.with(|hook| hook.borrow().as_ref().map(|hook| hook()));
    identity::stands(data_root, root, identity::Status::Closed).map(|was| was != identity::Status::Closed)
}

pub fn reopen_project(data_root: &Path, root: &Path) -> Result<(), String> {
    if !closed_projects(data_root)?.iter().any(|held| the_same_folder(held, root)) {
        if let Some(held) = held_for_the_operator_said(data_root, root) {
            return Err(format!("{held} Nothing was reopened."));
        }
        return Err(format!(
            "{} is not closed, so there is nothing to reopen. `resolute project list` shows the closed projects under Closed projects.",
            root.display()
        ));
    }
    #[cfg(test)]
    BETWEEN_THE_READ_AND_THE_WRITE.with(|hook| hook.borrow().as_ref().map(|hook| hook()));
    identity::stands(data_root, root, identity::Status::Project).map(|_| ())
}

pub fn remove_project(data_root: &Path, root: &Path, open_beneath: lifecycle::OpenBeneath) -> Result<bool, String> {
    not_the_data_root(root, data_root)?;
    if !removed_projects(data_root)?.iter().any(|held| the_same_folder(held, root)) {
        a_project_it_lists(data_root, root, "removed")?;
    }
    let _removing = lifecycle::moving(data_root, root, "removed", open_beneath, lifecycle::ENTRIES_DRAIN_WITHIN)?;
    let share = repo::share_held_for_removal(data_root, root).map_err(|why| why.replace("nothing was deleted", "nothing was removed").replace("Nothing was deleted", "Nothing was removed"))?;
    forgotten(data_root, root)?;
    match &share {
        None => Ok(false),
        Some(held) => held.deleted().map(|()| held.one_is_held()).map_err(|why| {
            format!("{} is removed from Resolute, but its share at {} could not be deleted: {why}. The operator deletes that folder.", root.display(), held.at().display())
        }),
    }
}

fn forgotten(data_root: &Path, root: &Path) -> Result<(), String> {
    let id = identity::id_of(data_root, root).map_err(|why| format!("{why} The project was not removed."))?;
    #[cfg(test)]
    BETWEEN_THE_READ_AND_THE_WRITE.with(|hook| hook.borrow().as_ref().map(|hook| hook()));
    let was = identity::stands(data_root, root, identity::Status::Removed).map_err(|why| format!("{why} The project was not removed."))?;
    match id {
        Some(id) => coordinator::forget_id(data_root, &id).map_err(|why| identity::status_put_back(data_root, &id, was, &format!("{why} The project was not removed."))),
        None => Ok(()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WhatDeleteTakes {
    pub folder: PathBuf,
    pub files: u64,
    pub bytes: u64,
    pub plan: String,
}

impl WhatDeleteTakes {
    pub fn plan_in_words(&self) -> String {
        format!(
            "{} and everything in it: {} file(s), {} byte(s)",
            self.folder.display(),
            self.files,
            self.bytes
        )
    }

    pub fn to_json(&self) -> Value {
        json!({"folder": self.folder.display().to_string(), "files": self.files, "bytes": self.bytes, "name": the_name_to_type(&self.folder), "plan": self.plan})
    }
}

pub fn the_name_to_type(root: &Path) -> String {
    root.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default()
}

fn a_project_it_lists(data_root: &Path, root: &Path, done: &str) -> Result<(), String> {
    match is_a_project(data_root, root) {
        true => Ok(()),
        false => Err(match Seal::of_data_root(data_root).and_then(|seal| identity::what_folder_is(data_root, root, &seal)) {
            Ok(identity::FolderIs::NeedsTheOperator { id, recorded }) => format!("{} Nothing was {done}.", identity::a_hold_said_for(&id, &recorded, root, &identity::the_hold_now(data_root, &id))),
            _ => format!(
                "{} is not a project Resolute lists, so it was not {done}. Nothing was {done}. The operator picks a project `resolute project list` or the Projects page shows, or makes this folder one with New project on the Projects page.",
                root.display()
            ),
        }),
    }
}

pub(crate) fn the_home_is_not_inside(root: &Path, homes: lifecycle::Homes) -> Result<(), String> {
    let holds = || {
        format!(
            "{} holds your home folder, so Resolute will not delete it as a project. Nothing was deleted; the operator can remove the project from Resolute instead, which leaves the folder as it is.",
            root.display()
        )
    };
    if root.parent().is_none() {
        return Err(holds());
    }
    if homes()?.iter().any(|home| home.starts_with(root)) {
        return Err(holds());
    }
    Ok(())
}

pub fn what_delete_takes(data_root: &Path, root: &Path) -> Result<WhatDeleteTakes, String> {
    what_delete_takes_across(data_root, root, &lifecycle::mount_id, &lifecycle::the_operators_homes).map(|(takes, _)| takes)
}

fn what_delete_takes_across(data_root: &Path, root: &Path, mount_of: lifecycle::MountOf, homes: lifecycle::Homes) -> Result<(WhatDeleteTakes, lifecycle::Held), String> {
    not_the_data_root(root, data_root)?;
    a_project_it_lists(data_root, root, "deleted")?;
    let found = std::fs::symlink_metadata(root).map_err(|err| format!("{} cannot be read: {err}. Nothing was deleted. The operator checks the folder's owner and permissions, then plans the delete again.", root.display()))?;
    if !found.is_dir() {
        return Err(format!("{} is not a folder, so it is not deleted as a project. Nothing was deleted.", root.display()));
    }
    the_home_is_not_inside(root, homes)?;
    let held = lifecycle::hold_the_folder(root, mount_of)?;
    let counted = lifecycle::count_held(root, &held, mount_of)?;
    Ok((WhatDeleteTakes { folder: root.to_path_buf(), files: counted.files, bytes: counted.bytes, plan: held.plan_token() }, held))
}

pub fn delete_project(data_root: &Path, root: &Path, typed: &str, plan: &str, open_beneath: lifecycle::OpenBeneath) -> Result<WhatDeleteTakes, String> {
    delete_project_across(data_root, root, typed, plan, open_beneath, &lifecycle::mount_id)
}

fn delete_project_across(data_root: &Path, root: &Path, typed: &str, plan: &str, open_beneath: lifecycle::OpenBeneath, mount_of: lifecycle::MountOf) -> Result<WhatDeleteTakes, String> {
    let _deleting = lifecycle::moving(data_root, root, "deleted", open_beneath, lifecycle::ENTRIES_DRAIN_WITHIN)?;
    let (takes, held) = what_delete_takes_across(data_root, root, mount_of, &lifecycle::the_operators_homes)?;
    if takes.plan != plan.trim() {
        return Err(format!(
            "{} is not the folder whose plan was shown (it was moved, replaced or mounted over since), so nothing was deleted. The operator asks for a new plan, checks it, then deletes again.",
            root.display()
        ));
    }
    let name = the_name_to_type(root);
    if typed.trim() != name {
        return Err(format!(
            "The name typed, `{}`, is not the project's name, `{name}`, so nothing was deleted. Type the folder's name exactly to delete {}.",
            typed.trim(),
            takes.plan_in_words()
        ));
    }
    let share = repo::share_held_for_removal(data_root, root)?;
    forgotten(data_root, root)?;
    if let Some(held) = &share {
        held.deleted().map_err(|why| {
            format!(
                "{} is removed from Resolute, but its share at {} could not be deleted: {why}. Its folder was not deleted, and Resolute no longer lists it, so it cannot delete it now: the operator deletes the share's folder, then the project's folder, by hand (for example with `rm -r` after checking what is in it).",
                root.display(),
                held.at().display()
            )
        })?;
    }
    lifecycle::delete_held(root, &held, mount_of).map_err(|(done, why)| {
        format!(
            "The project was removed from Resolute, and deleting its folder stopped after removing {} file(s), {} byte(s) of the {} file(s), {} byte(s) planned: {why} What is left there is yours to delete or keep.",
            done.files, done.bytes, takes.files, takes.bytes
        )
    })?;
    Ok(takes)
}

pub fn create_project(
    data_root: &Path,
    folder: &Path,
    name: Option<&str>,
    path: Option<&str>,
    template: Template,
) -> Result<(PathBuf, bool), String> {
    #[cfg(test)]
    { create_project_checked(data_root, folder, name, path, template, true, || {}) }
    #[cfg(not(test))]
    { create_project_checked(data_root, folder, name, path, template, true) }
}

pub fn create_project_without_reactivating(
    data_root: &Path,
    folder: &Path,
    name: Option<&str>,
    path: Option<&str>,
    template: Template,
) -> Result<(PathBuf, bool), String> {
    #[cfg(test)]
    { create_project_checked(data_root, folder, name, path, template, false, || {}) }
    #[cfg(not(test))]
    { create_project_checked(data_root, folder, name, path, template, false) }
}

struct PendingProject {
    stage: PathBuf,
    target: PathBuf,
    _guard: std::fs::File,
    permissions: Option<std::fs::Permissions>,
}

impl Drop for PendingProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.stage);
        let _ = self._guard.unlock();
    }
}

fn create_project_checked(
    data_root: &Path,
    folder: &Path,
    name: Option<&str>,
    path: Option<&str>,
    template: Template,
    may_reactivate: bool,
    #[cfg(test)] checked: impl FnOnce(),
) -> Result<(PathBuf, bool), String> {
    let mut publication = None;
    let (root, title) = match (path.map(str::trim).filter(|held| !held.is_empty()), name.map(str::trim).filter(|held| !held.is_empty())) {
        (Some(path), name) => {
            let root = project_folder(path)?;
            no_project_at_a_protected_place(&root)?;
            if let Some((_, status)) = identity::project_held_at(data_root, &root)?
                && let Some(refused) = identity::new_project_refused(&root, status, may_reactivate)
            {
                return Err(refused);
            }
            if identity::id_of(data_root, &root)?.is_none() {
                match identity::what_folder_is(data_root, &root, &Seal::of_data_root(data_root)?)? {
                    identity::FolderIs::Moved { .. } | identity::FolderIs::CopyOf { .. } | identity::FolderIs::NeedsTheOperator { .. } => return Err(format!("{} Nothing was made.", not_a_project_said_plainly(data_root, &root))),
                    identity::FolderIs::Project(_) | identity::FolderIs::Neither => {}
                }
            }
            let title = name
                .map(str::to_string)
                .or_else(|| root.file_name().map(|held| held.to_string_lossy().to_string()))
                .unwrap_or_else(|| root.display().to_string());
            (root, title)
        }
        (None, Some(name)) => {
            let plain = !name.starts_with('.')
                && !name.contains('/')
                && !name.contains('\0')
                && name.chars().count() <= 100
                && !name.chars().any(char::is_control);
            if !plain {
                return Err(format!(
                    "`{name}` is not a plain folder name: no `/`, no leading `.`, at most 100 characters. \
                     To use a folder elsewhere, send its `path` instead."
                ));
            }
            std::fs::create_dir_all(folder)
                .map_err(|err| format!("{} could not be made: {err}. The operator makes its parent folder writable by the account Resolute runs as, or names another folder, then makes the project again.", folder.display()))?;
            let folder = std::fs::canonicalize(folder).map_err(|err| err.to_string())?;
            let root = folder.join(name);
            no_project_at_a_protected_place(&root)?;
            if std::fs::symlink_metadata(&root).is_ok_and(|held| !held.is_dir()) {
                return Err(format!(
                    "{} is already there and is not a folder. Choose another name, or move it aside.",
                    root.display()
                ));
            }
            if root.read_dir().is_ok_and(|mut entries| entries.next().is_some()) {
                return Err(format!(
                    "{} is a folder already holding work. To make a project of it where it lies, send its \
                     `path` instead of a name; to start afresh, choose another name.",
                    root.display()
                ));
            }
            let stage = folder.join(format!(".{name}.creating-{}", crate::session::live::new_id()));
            std::fs::create_dir_all(data_root).map_err(|err| format!("{} could not be made: {err}. The operator makes the data root writable by the account Resolute runs as, then makes the project again.", data_root.display()))?;
            let lock_path = creation_lock_path(data_root, &root);
            let guard = crate::storage::atomic::open_regular_for_write(std::fs::OpenOptions::new().create(true).read(true).write(true).mode(crate::storage::perms::DATA_DEFAULT), libc::O_NOFOLLOW, &lock_path).map_err(|err| format!("No project was created. Project creation could not be locked at {}: {err}. It must be a regular file this account can write, not a pipe, folder or link: remove what is there or fix its permissions, then create the project again.", lock_path.display()))?;
            guard.try_lock().map_err(|err| format!("This project creation is busy or cannot be locked: {err}. Retry after repairing its folder."))?;
            let left_by = format!(".{name}.creating-s_");
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                let held = entry.file_name();
                let Some(id) = held.to_str().and_then(|held| held.strip_prefix(left_by.as_str())) else { continue };
                if !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_hexdigit()) && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    let _ = std::fs::remove_dir_all(entry.path());
                }
            }
            std::fs::create_dir(&stage).map_err(|err| err.to_string())?;
            publication = Some(PendingProject { stage: stage.clone(), permissions: root.metadata().ok().map(|m| m.permissions()), target: root, _guard: guard });
            (project_folder(&stage.display().to_string())?, name.to_string())
        }
        (None, None) => {
            return Err("A new project needs a `name`, or the `path` of a folder to make a project of.".into());
        }
    };
    use std::os::fd::AsRawFd;
    let directory = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(&root).map_err(|err| err.to_string())?;
    let chosen = PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), directory.as_raw_fd()));
    let physical = std::fs::read_link(&chosen).map_err(|err| err.to_string())?;
    not_the_data_root(&physical, data_root)?;
    if publication.is_none() {
        no_project_at_a_protected_place(&physical)?;
    }
    let child = chosen.join(crate::reporting::PROJECT_SUBDIR);
    not_a_link(&child)?;
    std::fs::create_dir_all(&child).map_err(|err| err.to_string())?;
    let held = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(&child).map_err(|err| err.to_string())?;
    let held_path = PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), held.as_raw_fd()));
    let instructions = held_path.join("context.md");
    let already = held_path.join(LOG_FILE).exists() || instructions.exists();
    #[cfg(test)]
    checked();
    if !instructions.exists() {
        crate::storage::atomic::write_new(&instructions, template.starting_instructions(&title).as_bytes(), crate::storage::perms::Policy::configured_for_operator(), crate::storage::perms::Class::Data)
            .map_err(|err| err.to_string())?;
    }
    let definition = held_path.join(crate::reporting::project::MANIFEST_FILE);
    if std::fs::symlink_metadata(&definition).is_err()
        && let Err(err) = crate::storage::atomic::write_new(&definition, a_project_definition(&title).as_bytes(), crate::storage::perms::Policy::configured_for_operator(), crate::storage::perms::Class::Data)
        && err.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(err.to_string());
    }
    for sub in template.template_folders() {
        let at = chosen.join(sub);
        not_a_link(&at)?;
        match std::fs::create_dir(&at) {
            Ok(()) => {},
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {},
            Err(err) => return Err(err.to_string()),
        }
        let _folder = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(&at).map_err(|err| err.to_string())?;
    }
    let target = publication.as_ref().map(|pending| &pending.target).unwrap_or(&root);
    if let Some(pending) = &publication {
        if let Some(permissions) = &pending.permissions { std::fs::set_permissions(&pending.stage, permissions.clone()).map_err(|err| err.to_string())?; }
        if pending.target.exists() { std::fs::remove_dir(&pending.target).map_err(|err| format!("The project could not be published into its existing folder: {err}. The operator empties that folder or picks another name, then makes the project again."))?; }
        std::fs::rename(&pending.stage, &pending.target).map_err(|err| format!("The project could not be published: {err}. Retry the same name."))?;
        if let Err(why) = remember_project(data_root, target, may_reactivate) {
            return Err(match std::fs::rename(&pending.target, &pending.stage) {
                Ok(()) => {
                    if let Some(permissions) = &pending.permissions {
                        let _ = std::fs::create_dir(&pending.target).and_then(|()| std::fs::set_permissions(&pending.target, permissions.clone()));
                    }
                    format!("{why} Nothing was made; retry the same name.")
                }
                Err(back) => format!("{why} The folder {} was made but could not be taken back ({back}); add it with its `path`.", pending.target.display()),
            });
        }
    } else {
        remember_project(data_root, target, may_reactivate)?;
    }
    no_longer_set_aside(data_root, target).map_err(|why| format!("The project was made, and it stays hidden from the Projects page: {why}. The operator restores write access to the data root, then makes the project again; it is listed once that succeeds."))?;
    the_board_born(data_root, target).map_err(|why| format!("The project was made, but the first line of its board was not written, so until its first card it is known by its folder alone: {why}. The operator restores write access to the project's `.resolute/` folder; the first card added writes the first line."))?;
    Ok((target.clone(), !already))
}

pub fn log_page(read: &Read, before: Option<u64>, limit: u64) -> Value {
    let limit = limit.clamp(1, LOG_PAGE_LIMIT) as usize;
    let older: Vec<&Record> = read
        .records
        .iter()
        .rev()
        .filter(|record| before.is_none_or(|before| record.seq < before))
        .collect();
    json!({
        "records": older.iter().take(limit).map(|record| record.to_json()).collect::<Vec<_>>(),
        "more": older.len() > limit,
        "unreadable": read.unreadable.len(),
    })
}


pub const A_SHIFT_ENDS_AT: f64 = 0.75;

pub fn its_context_is_nearly_full(status: &Value) -> bool {
    let readouts = &status["readouts"];
    let used = readouts["context_used"].as_f64().unwrap_or(0.0);
    let total = readouts["context_total"].as_f64().unwrap_or(0.0);
    total > 0.0 && used / total >= A_SHIFT_ENDS_AT
}

pub fn you_coordinate(name: &str) -> String {
    format!(
        "You are the coordinator of the project `{name}`: no other session is coordinating it, so what \
         the operator asks of the project on its page comes to you, and keeping the board true for the next shift is \
         yours. Read the board first (the Project tool's `board` action)."
    )
}

pub fn the_project_name(root: &Path) -> String {
    crate::reporting::project::read_manifest(root)
        .ok()
        .and_then(|text| crate::reporting::project::load(&text).ok())
        .map(|project| project.name)
        .unwrap_or_else(|| root.file_name().map(|held| held.to_string_lossy().to_string()).unwrap_or_else(|| root.display().to_string()))
}

pub fn a_handoff_it_did_not_write(read: &Read, session_id: &str) -> Option<String> {
    let its: Vec<&Record> = read
        .records
        .iter()
        .filter(|record| record.by.session_id.as_deref() == Some(session_id))
        .collect();
    let wrote_one = its.iter().any(|record| {
        matches!(&record.action, Action::Note { kind: NoteKind::Handoff, .. })
    });
    if wrote_one {
        return None;
    }
    let before = State::from_records(
        &read
            .records
            .iter()
            .filter(|record| its.first().is_none_or(|first| record.seq < first.seq))
            .cloned()
            .collect::<Vec<_>>(),
    );
    let after = State::from_records(&read.records);
    let done: Vec<String> = after
        .cards
        .iter()
        .filter(|card| !card.is_goal() && !card.dropped && card.all_passed())
        .filter(|card| !before.find_card(&card.id).is_some_and(Card::all_passed))
        .map(|card| format!("{} {}", card.id, serde_json::to_string(&card.title).unwrap_or_default()))
        .collect();
    let added = its
        .iter()
        .filter(|record| matches!(record.action, Action::Add { .. }))
        .count();
    let passed = its
        .iter()
        .filter(|record| matches!(record.action, Action::Check { passed: true, .. }))
        .count();
    let open: usize = after
        .notes
        .iter()
        .filter(|note| note.kind == NoteKind::Ask && !note.answered)
        .count();
    let mut said = format!(
        "The coordinator session {session_id} ended without writing a handoff. From the log: it \
         made {} records, added {added} cards or goals and passed {passed} checks",
        its.len()
    );
    if !done.is_empty() {
        said.push_str(&format!("; the cards it finished, each by id with its title quoted as the session wrote it: {}", done.join(", ")));
    }
    said.push_str(&format!(". Questions still open: {open}."));
    Some(said)
}

pub fn coordinator_brief(root: &Path, read: &Read, asked: &str) -> String {
    let state = State::from_records(&read.records);
    let (passed, total) = state
        .cards
        .iter()
        .filter(|card| !card.is_goal() && !card.dropped)
        .fold((0, 0), |(passed, total), card| (passed + card.passed(), total + card.checks.len()));
    let goals: Vec<String> = state
        .cards
        .iter()
        .filter(|card| card.is_goal() && !card.dropped)
        .map(|goal| format!("{} ({})", goal.title, goal.id))
        .collect();
    let handoff = state
        .notes
        .iter()
        .rev()
        .find(|note| note.kind == NoteKind::Handoff)
        .map(|note| note.text.clone());
    let mut out = format!(
        "You coordinate the project `{}` in {}. Its board is kept with the Project tool, and the board, \
         not your memory, is where the work stands: read it first (action `board`). Turn what is \
         asked into goals and cards, each card with the checks that make it done; assign each card, \
         to yourself or to a worker you start with Spawn (tie the card to that worker's session); \
         pass a check only with its proof; when a choice is the operator's, ask with a note of kind \
         `ask`; when a question has one sound answer, settle it and record a `ruling`. A goal or \
         card no longer wanted leaves the board with a note of kind `drop`; the log keeps it, \
         and is never edited by hand. Before you \
         stop, write a `handoff` note: what was done, what is next, what waits on whom.\n\n",
        the_project_name(root),
        root.display()
    );
    let mut recorded = format!("The board now: {passed} of {total} checks pass");
    if !goals.is_empty() {
        recorded.push_str(&format!("; goals: {}", goals.join(", ")));
    }
    recorded.push_str(".\n");
    if let Some(handoff) = handoff {
        recorded.push_str(&format!("\nThe last handoff:\n{handoff}\n"));
    }
    out.push_str(&crate::security::injection::fence(
        crate::security::injection::Origin::Agent,
        &recorded,
    ));
    out.push_str("\n\n");
    out.push_str(&operators_words(asked));
    out
}

pub fn template_of(root: &Path) -> &'static str {
    let dir = |name: &str| std::fs::symlink_metadata(root.join(name)).is_ok_and(|held| held.is_dir());
    let context = crate::tools::beneath::read_beneath_up_to(root, &root.join(crate::reporting::PROJECT_SUBDIR).join("context.md"), 64 * 1024)
        .map(|(bytes, _)| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let code_body = Template::Code.starting_instructions("");
    let opens_as_code = code_body.lines().nth(2).is_some_and(|line| !line.is_empty() && context.contains(line));
    if dir("sources") && dir("notes") {
        "research"
    } else if dir("drafts") && dir("notes") {
        "writing"
    } else if opens_as_code || dir(".git") {
        "code"
    } else {
        "none"
    }
}

#[cfg(test)]
std::thread_local! { static BRIEF_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
fn brief_parses_for_test() -> usize {
    BRIEF_PARSES.with(std::cell::Cell::get)
}

type BriefStamp = (u64, std::time::SystemTime, u64, i64, i64);

static BRIEFS: std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf, (BriefStamp, Value)>>> = std::sync::OnceLock::new();

pub fn in_brief(data_root: &Path, root: &Path) -> Value {
    let mut value = in_brief_kept(data_root, root);
    value["definition_unreadable"] = json!(board::a_definition_that_does_not_load(root));
    value
}

fn in_brief_kept(data_root: &Path, root: &Path) -> Value {
    let stamp = std::fs::symlink_metadata(log_file(root))
        .ok()
        .and_then(|held| {
            use std::os::unix::fs::MetadataExt;
            held.modified().ok().map(|at| (held.len(), at, held.ino(), held.ctime(), held.ctime_nsec()))
        });
    let briefs = BRIEFS.get_or_init(Default::default);
    if let Some(stamp) = stamp {
        let held = briefs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((seen, value)) = held.get(root)
            && *seen == stamp
        {
            return value.clone();
        }
    }
    let value = in_brief_read(data_root, root);
    if let Some(stamp) = stamp
        && value.get("unreadable").is_none() && value.get("partial") != Some(&Value::Bool(true))
    {
        briefs.lock().unwrap_or_else(|e| e.into_inner()).insert(root.to_path_buf(), (stamp, value.clone()));
    }
    value
}

fn in_brief_read(data_root: &Path, root: &Path) -> Value {
    #[cfg(test)]
    BRIEF_PARSES.with(|count| count.set(count.get() + 1));
    let read = Seal::of_data_root(data_root).and_then(|seal| read_log_within(root, &seal, MOST_LOG_BYTES_A_PAGE_READS));
    let read = match read {
        Ok(read) => read,
        Err(why) => return json!({"unreadable": why}),
    };
    brief_from_read(&read)
}

fn brief_from_read(read: &Read) -> Value {
    let state = State::from_records(&read.records);
    let kept: Vec<&Card> = state.cards.iter().filter(|card| !card.dropped).collect();
    let cards: Vec<&&Card> = kept.iter().filter(|card| !card.is_goal()).collect();
    let passed: usize = cards.iter().map(|card| card.passed()).sum();
    let total: usize = cards.iter().map(|card| card.checks.len()).sum();
    let open_questions = state
        .notes
        .iter()
        .filter(|note| note.kind == NoteKind::Ask && !note.answered)
        .filter(|note| !note.card.as_deref().and_then(|id| state.find_card(id)).is_some_and(|card| card.dropped))
        .count();
    json!({
        "goals": kept.iter().filter(|card| card.is_goal()).count(),
        "cards": cards.len(),
        "open_cards": cards.iter().filter(|card| !card.all_passed()).count(),
        "open_questions": open_questions,
        "passed": passed,
        "total": total,
        "percent": if read.is_whole() { (passed * 100).checked_div(total) } else { None },
        "partial": !read.is_whole(),
        "unreadable_lines": read.unreadable.len(),
        "missing": (!read.missing.is_empty()).then(|| read.missing_said()),
    })
}

pub const GOALS_TOLD: usize = 10;
pub const CARDS_TOLD: usize = 20;
pub const QUESTIONS_TOLD: usize = 10;

pub const WHAT_A_PROJECT_SESSION_DOES: &str = "You keep this project's board with the Project tool, without being asked, so the \
     board always says where the work stands. Agree the project's goals with the operator and record each one \
     (`add` with a `title`); break each goal into cards whose `checks` say what done means; before you work on a \
     card, take it (`assign` it to yourself) or assign it to the worker that will do it; pass a check only with its \
     `proof`; record a choice you settled as a `ruling` note and a choice that is the operator's as an `ask` note; \
     take a goal or card that is no longer wanted off the board with a `drop` note; and before you end your work \
     here, leave a `handoff` note saying what was done, what is next and what waits on whom.";

pub const AN_EMPTY_BOARD: &str = "The board is empty. Before you start any work here, ask the operator what this \
     project's goals are, record them with the Project tool, and only then begin.";

pub fn is_a_project(data_root: &Path, folder: &Path) -> bool {
    let root = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    if not_the_data_root(&root, data_root).is_err() {
        return false;
    }
    match removed_projects(data_root) {
        Ok(removed) if !removed.iter().any(|held| the_same_folder(held, &root)) => {}
        _ => return false,
    }
    identity::id_of(data_root, &root).is_ok_and(|id| id.is_some())
}

pub fn a_move_suggested(data_root: &Path, here: &Path) -> Option<String> {
    let seal = Seal::of_data_root(data_root).ok()?;
    let start = std::fs::canonicalize(here).ok()?;
    for dir in start.ancestors() {
        if is_a_project(data_root, dir) {
            return None;
        }
        match identity::what_folder_is(data_root, dir, &seal).ok()? {
            identity::FolderIs::Moved { was, .. } => {
                return Some(format!(
                    "{} holds the board of the project that was at {}, which is no longer there. If the project was moved here, moving the folder back to {} makes it that project again; Resolute never does that by itself, and moving a project is not available yet. Until then this session is not in that project and has none of its history, memory or permissions.",
                    dir.display(),
                    was.display(),
                    was.display()
                ));
            }
            identity::FolderIs::CopyOf { original, .. } => {
                return Some(format!(
                    "{} is a copy of the project at {}, which is still there. This session is not in that project and takes nothing from it. Make it a new project, on the Projects page, makes the copy a new project of its own.",
                    dir.display(),
                    original.display()
                ));
            }
            identity::FolderIs::NeedsTheOperator { id, recorded } => {
                return Some(format!("{} This session is not in that project and has none of its history, memory or permissions.", identity::a_hold_said_for(&id, &recorded, dir, &identity::the_hold_now(data_root, &id))));
            }
            identity::FolderIs::Project(_) | identity::FolderIs::Neither => {}
        }
    }
    None
}

fn named_in_its_definition(root: &Path, name: &str) -> Result<(), String> {
    let path = crate::reporting::project_file(root);
    let body = match crate::reporting::project::read_manifest(root) {
        Err(_) => a_project_definition(name),
        Ok(text) => {
            let mut held = text.parse::<toml_edit::DocumentMut>().map_err(|err| format!("{} does not read as TOML ({err}).", path.display()))?;
            held["project"]["name"] = toml_edit::value(a_project_slug(name));
            held["project"]["summary"] = toml_edit::value(name);
            held.to_string()
        }
    };
    use std::os::fd::AsRawFd;
    let held = match held_log_directory(root, false) {
        Ok(Some(held)) => held,
        Ok(None) => return Err(not_written(&path, "its `.resolute` folder is not there")),
        Err(err) if matches!(err.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => return Err(format!(
            "{} is not a plain folder, so the project's definition is not written through it. The operator replaces it with a folder of its own.",
            root.join(crate::reporting::PROJECT_SUBDIR).display()
        )),
        Err(err) => return Err(not_written(&path, err)),
    };
    let within = PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), held.as_raw_fd())).join(crate::reporting::project::MANIFEST_FILE);
    crate::storage::atomic::write_replace(&within, body.as_bytes(), crate::storage::perms::Policy::configured_for_operator(), crate::storage::perms::Class::Data).map_err(|err| not_written(&path, err))
}

pub const CUT_SHORT: &str = "... (the `board` action shows it whole)";

fn told_short(text: &str) -> String {
    match text.char_indices().nth(TITLE_LIMIT) {
        Some((at, _)) => format!("{}{CUT_SHORT}", &text[..at]),
        None => text.to_string(),
    }
}

fn told_with_the_rest<T>(items: &[T], most: usize, line: impl Fn(&T) -> String) -> String {
    let mut out: String = items.iter().take(most).map(|item| format!("- {}\n", line(item))).collect();
    if items.len() > most {
        out.push_str(&format!("- and {} more; the `board` action lists them all\n", items.len() - most));
    }
    out
}

pub fn what_a_project_session_is_told(root: &Path, read: Result<&Read, &str>) -> String {
    let name = the_project_name(root);
    let mut out = format!("This session works in the project `{name}` ({}). {WHAT_A_PROJECT_SESSION_DOES}", root.display());
    let read = match read {
        Ok(read) => read,
        Err(why) => {
            out.push_str(&format!(
                "\nThe board could not be read, so where the work stands is not shown here: {why} The `board` action says the same; tell the operator, who can repair what it names."
            ));
            return out;
        }
    };
    let state = State::from_records(&read.records);
    let goals: Vec<&Card> = state.cards.iter().filter(|card| card.is_goal() && !card.dropped).collect();
    if goals.is_empty() {
        out.push('\n');
        out.push_str(AN_EMPTY_BOARD);
        return out;
    }
    let open: Vec<&Card> = state.cards.iter().filter(|card| !card.is_goal() && !card.dropped && !card.all_passed()).collect();
    let asks: Vec<&NoteState> = state
        .notes
        .iter()
        .filter(|note| note.kind == NoteKind::Ask && !note.answered)
        .filter(|note| !note.card.as_deref().and_then(|id| state.find_card(id)).is_some_and(|card| card.dropped))
        .collect();
    let reviews = state.cards.iter().filter(|card| !card.is_goal() && !card.dropped && card.only_person_checks_remain()).count();
    let rulings = state.notes.iter().filter(|note| note.kind == NoteKind::Ruling && !note.answered).count();
    let mut board = String::from("Goals:\n");
    board.push_str(&told_with_the_rest(&goals, GOALS_TOLD, |goal| {
        let under: Vec<&Card> = state.cards.iter().filter(|card| card.parent.as_deref() == Some(goal.id.as_str()) && !card.dropped).collect();
        let passed: usize = under.iter().map(|card| card.passed()).sum();
        let total: usize = under.iter().map(|card| card.checks.len()).sum();
        format!("{} ({}): {} card(s), {passed} of {total} checks pass", told_short(&goal.title), goal.id, under.len())
    }));
    match open.is_empty() {
        true => board.push_str("Open cards: none.\n"),
        false => {
            board.push_str("Open cards:\n");
            board.push_str(&told_with_the_rest(&open, CARDS_TOLD, |card| {
                let owner = card.owner.as_ref().map(|owner| told_short(&owner.name)).unwrap_or_else(|| "nobody yet".into());
                format!("{} ({}), {} of {} checks pass, owner {owner}", told_short(&card.title), card.id, card.passed(), card.checks.len())
            }));
        }
    }
    match asks.is_empty() {
        true => board.push_str("Open questions: none.\n"),
        false => {
            board.push_str("Open questions:\n");
            board.push_str(&told_with_the_rest(&asks, QUESTIONS_TOLD, |note| format!("{} (seq {})", told_short(&note.text), note.seq)));
        }
    }
    board.push_str(&format!(
        "Waiting on the operator: {} open question(s), {reviews} card(s) to review, {rulings} ruling(s) to review.\n",
        asks.len()
    ));
    out.push_str("\nThe board when this was last told:\n");
    out.push_str(&crate::security::injection::fence(crate::security::injection::Origin::Agent, &board));
    out
}

pub const FILES_SHOWN: usize = 200;

pub const WRITING_TOOLS: &[&str] = &["Write", "Edit", "Patch", "Notebook", "Convert"];

pub struct WrittenFiles {
    pub files: Vec<String>,
    pub truncated: bool,
}

impl serde::Serialize for WrittenFiles {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serde::Serialize::serialize(&serde_json::json!({"files": self.files, "files_truncated": self.truncated}), serializer)
    }
}

pub fn files_a_session_wrote(events_path: &Path) -> WrittenFiles {
    let Ok(file) = crate::storage::atomic::open_regular_file(events_path, false) else {
        return WrittenFiles { files: Vec::new(), truncated: false };
    };
    let mut asked: HashMap<String, String> = HashMap::new();
    let mut wrote: Vec<String> = Vec::new();
    let mut truncated = false;
    use std::io::BufRead;
    for line in std::io::BufReader::new(file).lines() {
        let Ok(line) = line else { return WrittenFiles { files: Vec::new(), truncated: false }; };
        let Ok(event) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let payload = &event["payload"];
        let tool = payload["tool"].as_str().unwrap_or_default();
        if !WRITING_TOOLS.contains(&tool) {
            continue;
        }
        let call = payload["call_id"].as_str().unwrap_or_default().to_string();
        match event["type"].as_str() {
            Some("tool_call") => {
                let path = payload["args"]["path"]
                    .as_str()
                    .or_else(|| payload["args"]["target"].as_str());
                if let Some(path) = path {
                    asked.insert(call, path.to_string());
                }
            }
            Some("tool_result") if payload["success"] == true => {
                if let Some(path) = asked.remove(&call)
                    && !wrote.contains(&path)

                {
                    if wrote.len() < FILES_SHOWN { wrote.push(path); } else { truncated = true; }
                }
            }
            _ => {}
        }
    }
    WrittenFiles { files: wrote, truncated }
}

pub fn log_clock_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

pub fn project_folder(raw: &str) -> Result<PathBuf, String> {
    project_folder_under(raw, std::env::var_os("HOME").as_deref())
}

fn project_folder_under(raw: &str, home: Option<&std::ffi::OsStr>) -> Result<PathBuf, String> {
    let typed = raw.trim();
    let expanded = match (typed.strip_prefix("~/"), home.filter(|home| !home.is_empty())) {
        (Some(rest), Some(home)) => Path::new(home).join(rest),
        _ if typed == "~" => home.filter(|home| !home.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(typed)),
        _ => PathBuf::from(typed),
    };
    let path = expanded.as_path();
    if !path.is_absolute() {
        return Err(format!(
            "The folder must be an absolute path, such as /home/you/work or ~/work; `{raw}` is not."
        ));
    }
    let root = std::fs::canonicalize(path)
        .map_err(|err| format!("{} cannot be opened as a project folder: {err}. The operator checks that the folder exists and that the account Resolute runs as can read it, then acts again.", path.display()))?;
    if !root.is_dir() {
        return Err(format!("{} is not a folder, so it is not a project. The operator names the project's folder instead.", root.display()));
    }
    if crate::sandbox::spawn::would_show_resolute_home(&root) {
        return Err(format!(
            "{} holds Resolute's own data, so it is not a project: a project's log would sit among \
             the operator's settings and keys. Choose the folder the work lives in.",
            root.display()
        ));
    }
    Ok(root)
}

fn with_the_definition(root: &Path, why: String) -> String {
    match board::a_definition_that_does_not_load(root) {
        Some(definition) => format!("{why} Also: {definition}"),
        None => why,
    }
}

pub struct Served {
    pub data: Value,
    pub changed: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn serve_action_with_census(
    data_root: &Path, action: &str, root: &Path, args: &Map<String, Value>, seal: &Seal,
    by: &Who, live: Option<&[board::Live]>, now: i64, most_log_bytes: u64,
) -> Result<Served, String> {
    if action == "board" {
        return Ok(Served { data: board::board_with_census(root, &read_log_within(root,seal,most_log_bytes).map_err(|why| with_the_definition(root, why))?,live,now), changed:false });
    }
    let mut served = serve_action(data_root,action,root,args,seal,by,live.unwrap_or_default(),now,most_log_bytes)?;
    if action == "report" && live.is_none() { board::mark_unknown_census(&mut served.data); }
    Ok(served)
}

#[allow(clippy::too_many_arguments)]
pub fn serve_action(
    data_root: &Path,
    action: &str,
    root: &Path,
    args: &Map<String, Value>,
    seal: &Seal,
    by: &Who,
    live: &[board::Live],
    now: i64,
    most_log_bytes: u64,
) -> Result<Served, String> {
    let read_log = |root: &Path, seal: &Seal| read_log_within(root, seal, most_log_bytes);
    match action {
        "log" => {
            let whole = |name: &str| -> Result<Option<u64>, String> {
                match args.get(name) {
                    None | Some(Value::Null) => Ok(None),
                    Some(value) => value.as_u64().map(Some).ok_or_else(|| format!("`{name}` is a whole number.")),
                }
            };
            Ok(Served {
                data: log_page(&read_log(root, seal)?, whole("before")?, whole("limit")?.unwrap_or(LOG_PAGE_DEFAULT)),
                changed: false,
            })
        }
        "board" => Ok(Served {
            data: board::board(root, &read_log(root, seal).map_err(|why| with_the_definition(root, why))?, live, now),
            changed: false,
        }),
        "report" => {
            let card = args.get("card").and_then(Value::as_str).map(str::trim).filter(|id| !id.is_empty());
            let shift = match args.get("shift") {
                None | Some(Value::Null) => None,
                Some(value) => Some(
                    value
                        .as_u64()
                        .ok_or("`shift` is a whole number: 0 is the newest shift.")? as usize,
                ),
            };
            Ok(Served {
                data: board::report_of(&read_log(root, seal)?, live, now, card, shift)?,
                changed: false,
            })
        }
        _ => {
            let _entering = lifecycle::admit_into(data_root, root, lifecycle::Entry::BoardWrite)?;
            let record = append_record(root, seal, by, action_from_args(action, args)?, now)?;
            let mut data = Map::new();
            if let Action::Add { card, .. } = &record.action {
                data.insert("card".into(), json!(card));
            }
            data.insert("seq".into(), json!(record.seq));
            Ok(Served {
                data: Value::Object(data),
                changed: true,
            })
        }
    }
}


fn creation_lock_path(data_root: &Path, root: &Path) -> PathBuf {
    data_root.join(format!("project-creating-{}.lock", crate::events::log::sha256_hex(root.as_os_str().as_encoded_bytes())))
}

#[cfg(test)]
mod a_folder_typed_with_a_tilde {
    #[test]
    fn a_folder_the_check_accepts_with_a_tilde_is_one_a_project_is_made_of() {
        let home = crate::storage::scratch::root().join(format!("project-tilde-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("work")).unwrap();
        let found = super::project_folder_under("~/work", Some(home.as_os_str()));
        let relative = super::project_folder_under("work", Some(home.as_os_str()));
        let expected = std::fs::canonicalize(home.join("work")).unwrap();
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(found.as_deref().ok(), Some(expected.as_path()), "a folder typed as ~/work is refused though the Check accepted it: {found:?}");
        let refused = relative.unwrap_err();
        assert!(refused.starts_with("The folder must be an absolute path") && !refused.contains("project_path"), "{refused}");
    }
}

#[cfg(test)]
mod background_files_tests {
    #[test]
    fn a_running_notice_is_not_evidence_of_a_written_file() {
        let root = crate::storage::scratch::root().join(format!("files-answer-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("events.jsonl");
        let call = serde_json::json!({"type":"tool_call","payload":{"tool":"Write","call_id":"one","args":{"path":"answer.txt"}}});
        let pending = serde_json::json!({"type":"tool_result","payload":{"tool":"Write","call_id":"one","success":null,"result":{"status":"running"}}});
        let completed = |success| serde_json::json!({"type":"tool_result","payload":{"tool":"Write","call_id":"one","success":success,"result":{"status":"completed"}}});
        std::fs::write(&path, format!("{call}\n{pending}\n")).unwrap();
        assert!(super::files_a_session_wrote(&path).files.is_empty());
        std::fs::write(&path, format!("{call}\n{pending}\n{}\n", completed(false))).unwrap();
        assert!(super::files_a_session_wrote(&path).files.is_empty());
        std::fs::write(&path, format!("{call}\n{pending}\n{}\n", completed(true))).unwrap();
        assert_eq!(super::files_a_session_wrote(&path).files, vec!["answer.txt"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}

#[cfg(test)]
mod held_log_tests {
    #[test]
    fn a_project_log_hard_linked_to_an_outside_file_leaves_that_file_as_it_was() {
        use std::os::unix::fs::PermissionsExt;
        for linked in [super::LOG_FILE.to_string(), crate::storage::lock::lock_name_of(super::LOG_FILE)] {
            let root = crate::storage::scratch::root().join(format!("project-hard-link-{}", crate::session::live::new_id()));
            let project = root.join("project");
            std::fs::create_dir_all(project.join(crate::reporting::PROJECT_SUBDIR)).unwrap();
            let outside = root.join("outside-file");
            std::fs::write(&outside, "").unwrap();
            std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o644)).unwrap();
            std::fs::hard_link(&outside, super::log_file(&project).with_file_name(&linked)).unwrap();
            let seal = super::Seal::of_key(b"a sufficiently long local test key");
            let result = super::append_record(&project, &seal, &super::Who::an_agent("scout", None), super::Action::Add {
                card: String::new(), title: "local work".into(), parent: None, detail: String::new(), checks: vec![], blocks: vec![],
            }, 0);
            let after = (std::fs::read(&outside).unwrap(), std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777);
            std::fs::remove_dir_all(root).unwrap();
            assert_eq!(after, (Vec::new(), 0o644), "a hard link at {linked} let the project log change an outside file: {result:?}");
        }
    }

    #[test]
    fn a_board_that_lost_records_is_partial_and_takes_none_until_the_operator_accepts_the_loss() {
        let base = crate::storage::scratch::root().join(format!("board-loss-{}", crate::session::live::new_id()));
        let home = base.join("home");
        let work = base.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let (root, _) = super::create_project(&home, &base, None, Some(work.to_str().unwrap()), super::Template::Plain).expect("made");
        let seal = super::Seal::of_data_root(&home).unwrap();
        let add = |title: &str| super::append_record(&root, &seal, &super::Who::person("operator"), super::action_from_args("add", serde_json::json!({"title": title}).as_object().unwrap()).unwrap(), 1_000);
        for title in ["One", "Two", "Three", "Four", "Five"] {
            add(title).expect("the control failed: an ordinary board did not take a card");
        }
        let log = super::log_file(&root);
        let whole = std::fs::read_to_string(&log).unwrap();
        let read = super::read_log(&root, &seal).unwrap();
        let mut failed = Vec::new();
        if !read.is_whole() || read.records.last().map(|record| record.seq) != Some(5) { failed.push(format!("control: the whole board did not read whole to record 5: {:?}", read.missing)); }
        let lines: Vec<&str> = whole.lines().collect();
        for (shape, kept, named) in [
            ("a record taken from the middle", lines.iter().enumerate().filter(|(at, _)| *at != 2).map(|(_, line)| format!("{line}\n")).collect::<String>(), "2"),
            ("the last record taken off", lines[..lines.len() - 1].iter().map(|line| format!("{line}\n")).collect::<String>(), "5"),
            ("the log deleted", String::new(), "0-5"),
        ] {
            match kept.is_empty() {
                true => std::fs::remove_file(&log).unwrap(),
                false => std::fs::write(&log, &kept).unwrap(),
            }
            let read = super::read_log(&root, &seal).unwrap();
            let shown = super::board::board(&root, &read, &[], 1_000);
            let refused = add("After the loss");
            if read.missing_said() != named || shown["partial"] != true || shown["missing"] != named { failed.push(format!("{shape}: missing {:?}, board partial {} missing {}", read.missing, shown["partial"], shown["missing"])); }
            match &refused {
                Ok(record) => failed.push(format!("{shape}: a record was taken as {}", record.seq)),
                Err(why) if !(why.contains(named) && why.contains("record 5") && why.contains("reset-seq")) => failed.push(format!("{shape}: the refusal does not name the numbers, the last record and the repair: {why}")),
                Err(_) => {}
            }
            std::fs::write(&log, &whole).unwrap();
        }
        std::fs::remove_file(&log).unwrap();
        let accepted = super::record_the_loss_accepted(&root, &seal, 1_000);
        let after = super::read_log(&root, &seal).unwrap();
        let next = add("After the acceptance");
        let none_missing = super::record_the_loss_accepted(&root, &seal, 1_000);
        std::fs::remove_dir_all(&base).unwrap();
        match &accepted {
            Ok(record) if record.seq == 6 && matches!(&record.action, super::Action::Note { text, .. } if text.contains("0-5")) => {}
            other => failed.push(format!("accepting the loss of 0-5 did not record a note at 6 naming it: {other:?}")),
        }
        if !after.is_whole() { failed.push(format!("the board is still partial after the loss was accepted: {:?}", after.missing)); }
        if next.as_ref().map(|record| record.seq).ok() != Some(7) { failed.push(format!("the board took no record after the loss was accepted: {next:?}")); }
        if none_missing.is_ok() { failed.push("a loss was accepted on a board that is missing nothing".to_string()); }
        assert!(failed.is_empty(), "{failed:#?}");
    }

    #[test]
    fn the_last_record_number_is_kept_after_the_record_and_a_mark_behind_the_log_catches_up() {
        let base = crate::storage::scratch::root().join(format!("board-mark-{}", crate::session::live::new_id()));
        let home = base.join("home");
        let work = base.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let (root, _) = super::create_project(&home, &base, None, Some(work.to_str().unwrap()), super::Template::Plain).expect("made");
        let seal = super::Seal::of_data_root(&home).unwrap().bound_to(&root).unwrap();
        let mark_file = super::the_mark_file(&seal).expect("a project made in a data root has a mark");
        let add = |title: &str| super::append_record(&root, &seal, &super::Who::person("operator"), super::action_from_args("add", serde_json::json!({"title": title}).as_object().unwrap()).unwrap(), 1_000).map(|record| record.seq);
        let mark = || std::fs::read_to_string(&mark_file).ok().map(|held| held.trim().to_string());
        let first = add("One");
        let kept_first = mark();
        std::fs::write(&mark_file, "0 from 0").unwrap();
        let read_behind = super::read_log(&root, &seal).map(|read| read.is_whole());
        let second = add("Two");
        let kept_second = mark();
        std::fs::remove_file(&mark_file).unwrap();
        let third = add("Three");
        let kept_third = mark();
        std::fs::remove_dir_all(&base).unwrap();
        assert_eq!((first, kept_first.as_deref()), (Ok(1), Some("1 from 0")), "the mark is not the last record written and where the board's numbers begin");
        assert_eq!(read_behind, Ok(true), "a mark behind the log made a whole board partial");
        assert_eq!((second, kept_second.as_deref()), (Ok(2), Some("2 from 0")), "a mark behind the log was not raised by the next record");
        assert_eq!((third, kept_third.as_deref()), (Ok(3), Some("3 from 0")), "a board with no mark did not start its mark from its own log");
    }

    #[test]
    fn an_acceptance_covers_only_a_loss_that_happened_before_it() {
        let base = crate::storage::scratch::root().join(format!("board-accept-ahead-{}", crate::session::live::new_id()));
        let home = base.join("home");
        let work = base.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let (root, _) = super::create_project(&home, &base, None, Some(work.to_str().unwrap()), super::Template::Plain).expect("made");
        let seal = super::Seal::of_data_root(&home).unwrap();
        let ahead = super::Action::Note { card: None, text: format!("{}: 2-3.", super::THE_LOSS_ACCEPTED), kind: super::NoteKind::Note, options: Vec::new(), to: None, answers: None };
        let noted = super::append_record(&root, &seal, &super::Who::the_daemon(), ahead, 1_000).map(|record| record.seq);
        let add = |title: &str| super::append_record(&root, &seal, &super::Who::person("operator"), super::action_from_args("add", serde_json::json!({"title": title}).as_object().unwrap()).unwrap(), 1_000).map(|record| record.seq);
        let added: Vec<_> = ["Two", "Three", "Four"].iter().map(|title| add(title)).collect();
        let log = super::log_file(&root);
        let whole = std::fs::read_to_string(&log).unwrap();
        let kept: String = whole.lines().enumerate().filter(|(at, _)| *at != 2 && *at != 3).map(|(_, line)| format!("{line}\n")).collect();
        std::fs::write(&log, kept).unwrap();
        let lost = super::read_log(&root, &seal).map(|read| read.missing_said());
        let accepted = super::record_the_loss_accepted(&root, &seal, 1_000).map(|record| record.seq);
        let after = super::read_log(&root, &seal).map(|read| read.is_whole());
        std::fs::remove_dir_all(&base).unwrap();
        assert_eq!((noted, added), (Ok(1), vec![Ok(2), Ok(3), Ok(4)]), "the board was not built as the row needs");
        assert_eq!(lost.as_deref(), Ok("2-3"), "a note written before records 2 and 3 accepted their loss in advance");
        assert_eq!((accepted, after), (Ok(5), Ok(true)), "the control: an acceptance recorded after the loss does not cover it");
    }

    #[test]
    fn a_board_born_here_that_lost_only_its_birth_is_partial_and_one_from_before_births_is_not() {
        let base = crate::storage::scratch::root().join(format!("board-birth-lost-{}", crate::session::live::new_id()));
        let home = base.join("home");
        let work = base.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let (root, _) = super::create_project(&home, &base, None, Some(work.to_str().unwrap()), super::Template::Plain).expect("made");
        let seal = super::Seal::of_data_root(&home).unwrap();
        let mark_file = super::the_mark_file(&seal.bound_to(&root).unwrap()).expect("a project made in a data root has a mark");
        let add = |title: &str| super::append_record(&root, &seal, &super::Who::person("operator"), super::action_from_args("add", serde_json::json!({"title": title}).as_object().unwrap()).unwrap(), 1_000).map(|record| record.seq);
        let built = (add("One"), add("Two"));
        let log = super::log_file(&root);
        let whole = std::fs::read_to_string(&log).unwrap();
        let unborn: String = whole.lines().skip(1).map(|line| format!("{line}\n")).collect();
        std::fs::write(&log, &unborn).unwrap();
        let birth_lost = super::read_log(&root, &seal).map(|read| read.missing_said());
        let refused = add("After the birth was lost");
        std::fs::remove_file(&mark_file).unwrap();
        let from_before_births = add("Three");
        let legacy_mark = std::fs::read_to_string(&mark_file).ok();
        let legacy_read = super::read_log(&root, &seal).map(|read| read.is_whole());
        std::fs::remove_dir_all(&base).unwrap();
        assert_eq!(built, (Ok(1), Ok(2)), "the board was not built as the row needs");
        assert_eq!(birth_lost.as_deref(), Ok("0"), "a board born here read whole with its birth record removed");
        assert!(refused.as_ref().is_err_and(|why| why.contains("record number(s) 0 ")), "a board that lost its birth took a record: {refused:?}");
        assert_eq!((from_before_births, legacy_mark.as_deref().map(str::trim), legacy_read), (Ok(3), Some("3 from 1"), Ok(true)), "the control: a board whose numbers begin at 1, as boards made before births do, is not partial");
    }

    #[test]
    fn a_project_lock_link_planted_after_validation_creates_nothing_outside() {
        let root = crate::storage::scratch::root().join(format!("project-lock-link-{}", crate::session::live::new_id()));
        let project = root.join("project");
        std::fs::create_dir_all(project.join(crate::reporting::PROJECT_SUBDIR)).unwrap();
        let outside = root.join("outside-file");
        let seal = super::Seal::of_key(b"a sufficiently long local test key");
        let result = super::append_record_before_lock(&project, &seal, &super::Who::an_agent("scout", None), super::Action::Add {
            card: String::new(), title: "local work".into(), parent: None, detail: String::new(), checks: vec![], blocks: vec![],
        }, 0, super::Appending::Ordinary, &|| {}, &|| { std::os::unix::fs::symlink(&outside, super::log_file(&project).with_file_name(crate::storage::lock::lock_name_of(super::LOG_FILE))).unwrap(); });
        let escaped = outside.exists();
        std::fs::remove_dir_all(root).unwrap();
        assert!(!escaped, "the project lock created an outside file: {result:?}");
        let why = result.unwrap_err();
        assert!(why.contains("link"), "{why}");
    }

    #[test]
    fn append_project_log_refuses_a_pipe_replacing_the_read_record() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"", |fixture, fifo| {
            let root = fixture.parent().unwrap().join("project-home");
            std::fs::create_dir_all(&root).unwrap();
            let target = super::log_file(&root);
            let reached = std::cell::Cell::new(false);
            let seal = super::Seal::of_key(b"a sufficiently long local test key");
            let result = super::append_record_checked(&root, &seal, &super::Who::person("operator"), super::Action::Add {
                card: String::new(), title: "local work".into(), parent: None, detail: String::new(), checks: vec![], blocks: vec![],
            }, 0, &|| {
                reached.set(true);
                if fifo { std::fs::rename(fixture, &target).unwrap(); }
            });
            assert!(reached.get());
            if fifo {
                let why = result.unwrap_err();
                assert!(why.contains("not a regular file"), "{why}");
                std::fs::rename(&target, fixture).unwrap();
            } else {
                assert!(result.is_ok(), "{result:?}");
                assert_eq!(super::read_log(&root, &seal).unwrap().records.len(), 1);
            }
            std::fs::remove_dir_all(root).unwrap();
        });
    }

    use super::*;

    #[test]
    fn an_append_uses_the_project_folder_held_before_the_log_was_read() {
        let root = crate::storage::scratch::root().join(format!("project-held-{}", crate::session::live::new_id()));
        let project = root.join("project");
        let outside = root.join("outside");
        let chosen = project.join(crate::reporting::PROJECT_SUBDIR);
        let moved = project.join("chosen");
        std::fs::create_dir_all(&chosen).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let seal = Seal::of_key(b"a sufficiently long local test key");
        let result = append_record_checked(&project, &seal, &Who::person("operator"), Action::Add {
            card: String::new(), title: "chosen work".into(), parent: None, detail: String::new(), checks: vec![], blocks: vec![],
        }, 1_800_000_000, &|| {
            std::fs::rename(&chosen, &moved).unwrap();
            std::os::unix::fs::symlink(&outside, &chosen).unwrap();
        });
        let escaped = outside.join(LOG_FILE).exists();
        let held = moved.join(LOG_FILE).exists();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(result.is_ok(), "{result:?}");
        assert!(!escaped, "the append followed a replacement project link");
        assert!(held, "the append lost the chosen project folder");
    }

    #[test]
    fn a_project_log_read_does_not_follow_a_parent_replaced_after_its_check() {
        let root = crate::storage::scratch::root().join(format!("project-read-{}", crate::session::live::new_id()));
        let project = root.join("project");
        let outside = root.join("outside");
        let chosen = project.join(crate::reporting::PROJECT_SUBDIR);
        let moved = project.join("chosen");
        std::fs::create_dir_all(&chosen).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(chosen.join(LOG_FILE), "").unwrap();
        std::fs::write(outside.join(LOG_FILE), "outside data\n").unwrap();
        let read = read_log_checked(&project, &Seal::of_key(b"a sufficiently long local test key"), crate::storage::atomic::MOST_RECORD_FILE_BYTES, &|| {
            std::fs::rename(&chosen, &moved).unwrap();
            std::os::unix::fs::symlink(&outside, &chosen).unwrap();
        });
        std::fs::remove_dir_all(&root).unwrap();
        assert!(read.unwrap().unreadable.is_empty(), "the read consumed an outside line");
    }
}

#[cfg(test)]
mod checked_creation_tests {
    use super::*;
    #[test]
    fn write_paths_refuse_pipes_at_the_project_creation_lock() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            let home = path.with_file_name("home");
            let folder = path.with_file_name("projects");
            std::fs::create_dir_all(&folder).map_err(|why| why.to_string())?;
            let root = std::fs::canonicalize(&folder).map_err(|why| why.to_string())?.join("work");
            let lock = super::creation_lock_path(&home, &root);
            let result = crate::storage::atomic::regular_file_tests::relocated(path, &lock, || create_project(&home, &folder, Some("work"), None, Template::Research).map(|_| ()));
            let _ = std::fs::remove_dir_all(&folder);
            let _ = std::fs::remove_dir_all(&home);
            result
        });
    }

    #[test]
    fn a_creation_lock_that_cannot_be_opened_says_nothing_was_made_and_what_to_fix() {
        let base = crate::storage::scratch::root().join(crate::session::live::new_id());
        let home = base.join("home");
        let folder = base.join("projects");
        std::fs::create_dir_all(&folder).unwrap();
        let root = std::fs::canonicalize(&folder).unwrap().join("work");
        let lock = super::creation_lock_path(&home, &root);
        std::fs::create_dir_all(&lock).unwrap();
        let refused = create_project(&home, &folder, Some("work"), None, Template::Research).map(|_| ()).unwrap_err();
        let made = root.exists();
        std::fs::remove_dir_all(&base).unwrap();
        assert!(!made, "the control failed: a project was made though its lock could not be opened");
        assert!(refused.contains("No project was created") && refused.contains(&lock.display().to_string()) && refused.contains("create the project again"), "a creation lock that cannot be opened does not say nothing was made, where, and what to do: {refused}");
    }

    #[test]
    fn a_failed_project_context_write_does_not_publish_a_short_file() {
        const CHILD: &str = "RESOLUTE_TEST_PROJECT_SHORT_WRITE";
        if let Some(root) = std::env::var_os(CHILD) {
            let root = PathBuf::from(root);
            let project = root.join("work");
            let limit = libc::rlimit { rlim_cur: 32, rlim_max: 32 };
            // SAFETY: this dedicated subprocess lowers only its own file-size limit and ignores its resulting signal.
            unsafe {
                libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
            }
            let failed = create_project(&root.join("home"), &root, None, Some(project.to_str().unwrap()), Template::Research);
            assert!(failed.is_err(), "the bounded file-size fault did not fire");
            assert!(!project.join(crate::reporting::PROJECT_SUBDIR).join("context.md").exists(), "an incomplete instructions file is read as the whole project context");
            return;
        }
        let root = crate::storage::scratch::root().join(format!("project-short-write-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        let project = root.join("work");
        std::fs::create_dir(&project).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "projects::checked_creation_tests::a_failed_project_context_write_does_not_publish_a_short_file", "--nocapture", "--test-threads=1"])
            .env(CHILD, &root).output().unwrap();
        assert!(child.status.success(), "short-write subprocess failed: {}\n{}", String::from_utf8_lossy(&child.stdout), String::from_utf8_lossy(&child.stderr));
        create_project(&root.join("home"), &root, None, Some(project.to_str().unwrap()), Template::Research).unwrap();
        assert_eq!(std::fs::read_to_string(project.join(crate::reporting::PROJECT_SUBDIR).join("context.md")).unwrap(), Template::Research.starting_instructions("work"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_failed_named_project_can_retry_registration() {
        use std::os::unix::fs::PermissionsExt;
        let temp = crate::storage::scratch::root().join(format!("project-retry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let data = temp.join("home");
        let projects = temp.join("projects");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(projects.join(".notes.creating")).unwrap();
        std::fs::write(projects.join(".notes.creating/operator-work"), "keep this").unwrap();
        std::fs::create_dir(projects.join("notes")).unwrap();
        std::fs::set_permissions(projects.join("notes"), std::fs::Permissions::from_mode(0o750)).unwrap();
        std::fs::create_dir(data.join(KNOWN_FILE)).unwrap();
        assert!(create_project(&data, &projects, Some("notes"), None, Template::Plain).is_err());
        std::fs::remove_dir(data.join(KNOWN_FILE)).unwrap();
        let retry = create_project(&data, &projects, Some("notes"), None, Template::Plain);
        assert!(retry.is_ok(), "the failed creation took its name: {retry:?}");
        assert_eq!(std::fs::metadata(projects.join("notes")).unwrap().permissions().mode() & 0o777, 0o750);
        assert_eq!(std::fs::read_to_string(projects.join(".notes.creating/operator-work")).unwrap(), "keep this");
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn a_name_taken_by_a_file_is_refused_and_a_made_project_leaves_no_lock_beside_it() {
        let temp = crate::storage::scratch::root().join(format!("project-file-name-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp);
        let data = temp.join("home");
        let projects = temp.join("projects");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&projects).unwrap();
        std::fs::write(projects.join("notes"), "a file, not a folder").unwrap();
        let refused = create_project(&data, &projects, Some("notes"), None, Template::Plain);
        let listed = std::fs::read_to_string(data.join(KNOWN_FILE)).unwrap_or_default();
        let made = create_project(&data, &projects, Some("plans"), None, Template::Plain);
        let mut beside: Vec<String> = std::fs::read_dir(&projects).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        beside.sort();
        std::fs::remove_dir_all(temp).unwrap();
        assert!(refused.is_err(), "a name held by a file was made into a project");
        assert!(!listed.contains("notes"), "a project that was refused is listed: {listed}");
        assert!(made.is_ok(), "the control: a free name is made: {made:?}");
        assert_eq!(beside, ["notes", "plans"], "making a project left something beside it in the projects folder");
    }

    #[test]
    fn a_stage_a_killed_creation_left_is_cleared_when_the_name_is_made_again() {
        let temp = crate::storage::scratch::root().join(format!("project-stage-left-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&temp);
        let data = temp.join("home");
        let projects = temp.join("projects");
        let left = projects.join(".notes.creating-s_00112233445566778899aabbccddeeff");
        let other = projects.join(".plans.creating-s_00112233445566778899aabbccddeeff");
        let longer = projects.join(".notes.creating-x.creating-s_00112233445566778899aabbccddeeff");
        for stage in [&left, &other, &longer] {
            std::fs::create_dir_all(stage.join(crate::reporting::PROJECT_SUBDIR)).unwrap();
            std::fs::write(stage.join(crate::reporting::PROJECT_SUBDIR).join("context.md"), "left by a kill").unwrap();
        }
        let made = create_project(&data, &projects, Some("notes"), None, Template::Plain);
        let mut beside: Vec<String> = std::fs::read_dir(&projects).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        beside.sort();
        std::fs::remove_dir_all(temp).unwrap();
        assert!(made.is_ok(), "the control: the name is made: {made:?}");
        assert_eq!(
            beside,
            [".notes.creating-x.creating-s_00112233445566778899aabbccddeeff", ".plans.creating-s_00112233445566778899aabbccddeeff", "notes"],
            "a stage a killed creation of this name left is still beside it, or another name's stage was taken"
        );
    }

    #[test]
    fn creating_a_project_does_not_write_through_a_replaced_settings_folder() {
        let temp = crate::storage::scratch::root().join(format!("checked-project-create-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&temp);
        let data = temp.join("home");
        let project = temp.join("project");
        let outside = temp.join("outside");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let result = create_project_checked(&data, &temp, None, Some(project.to_str().unwrap()), Template::Plain, true, || {
            std::fs::rename(project.join(".resolute"), project.join("chosen")).unwrap();
            std::os::unix::fs::symlink(&outside, project.join(".resolute")).unwrap();
        });
        let escaped = outside.join("context.md").exists();
        let chosen = project.join("chosen/context.md").exists();
        std::fs::remove_dir_all(&temp).unwrap();
        assert!(!escaped, "project creation wrote through a replaced settings folder");
        assert!(result.is_err() || chosen, "project creation lost its chosen folder");
    }
}

#[cfg(test)]
mod written_file_cut_is_said {
    #[test]
    fn a_file_list_says_when_the_session_wrote_more_than_it_shows() {
        let root = crate::storage::scratch::root().join(format!("written-files-cut-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("events.jsonl");
        let mut text = String::new();
        for index in 0..=super::FILES_SHOWN {
            let call = serde_json::json!({"type":"tool_call","payload":{"tool":"Write","call_id":index.to_string(),"args":{"path":format!("file-{index}.txt")}}});
            let done = serde_json::json!({"type":"tool_result","payload":{"tool":"Write","call_id":index.to_string(),"success":true}});
            text.push_str(&format!("{call}\n{done}\n"));
        }
        std::fs::write(&path, text).unwrap();
        let read = serde_json::to_value(super::files_a_session_wrote(&path)).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(read["files_truncated"], true, "the capped list reads as every file: {read}");
        assert_eq!(read["files"].as_array().map(Vec::len), Some(super::FILES_SHOWN));
    }
}

#[cfg(test)]
mod finite_project_record_file {
    #[test]
    fn a_project_record_file_cannot_grow_past_its_read_budget() {
        use std::io::Write;
        let root = crate::storage::scratch::root().join(format!("project-record-budget-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let seal = super::Seal::of_data_root(&root).unwrap();
        super::identity::listed_as(&root, &root).unwrap();
        let by = super::Who::person("operator");
        let action = || super::Action::Add { card: "card".into(), title: "Title".into(), parent: None, detail: String::new(), checks: Vec::new(), blocks: Vec::new() };
        super::append_record(&root, &seal, &by, action(), 1).unwrap();
        let path = super::log_file(&root);
        let most = 64 * 1024 * 1024;
        let _budget = crate::storage::atomic::record_file_test_budget(most as u64);
        let first = std::fs::read_to_string(&path).unwrap();
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(first.as_bytes()).unwrap(); file.write_all(&vec![b' '; most - 1 - first.len()]).unwrap(); file.write_all(b"\n").unwrap(); drop(file);
        let appended = super::append_record(&root, &seal, &by, action(), 2);
        let length = std::fs::metadata(&path).unwrap().len();
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(most as u64 + 1).unwrap();
        let read = super::read_log(&root, &seal);
        std::fs::remove_dir_all(root).unwrap();
        assert!(appended.as_ref().is_err_and(|why| why.contains("byte limit")), "project log kept growing: {appended:?}");
        assert_eq!(length, most as u64);
        assert!(read.as_ref().is_err_and(|why| why.contains("byte limit")), "an oversized project log was loaded");
    }
}

#[cfg(test)]
mod page_read_tests {
    use super::*;

    #[test]
    fn a_page_read_of_a_log_pulls_no_more_than_the_page_size_and_one_byte() {
        struct Counted<R> { inner: R, pulled: u64 }
        impl<R: std::io::Read> std::io::Read for Counted<R> {
            fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
                let read = self.inner.read(bytes)?;
                self.pulled += read as u64;
                Ok(read)
            }
        }
        let mut growing = Counted { inner: std::io::Read::take(std::io::repeat(b'x'), 64 * 1024 * 1024), pulled: 0 };
        let most = 1024;
        let read = a_page_of(&mut growing, most).unwrap();
        assert_eq!(read.len() as u64, most + 1, "the control failed: the read did not reach past the page size, so the over-size check never fires");
        assert_eq!(growing.pulled, most + 1, "a page read of a log that grew after its size was checked pulled {} bytes for a {most}-byte page", growing.pulled);
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn project_registries_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"[]", |path| {
            crate::storage::atomic::regular_file_tests::relocated(path, &path.parent().unwrap().join(KNOWN_FILE), || {
                assert!(the_projects_listed(path.parent().unwrap())?.is_empty());
                Ok(())
            })
        });
    }

    #[test]
    fn project_lists_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"[]", |path| {
            assert_eq!(a_list_it_can_read(path)?, Some(serde_json::json!([])));
            Ok(())
        });
    }
    #[test]
    fn coordinator_reads_finish_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(br#"{"project":"sample"}"#, |path, fifo| {
            crate::storage::atomic::regular_file_tests::relocated(path, &path.parent().unwrap().join(COORDINATORS_FILE), || {
                assert_eq!(coordinators(path.parent().unwrap()).len(), if fifo { 0 } else { 1 });
                Ok(())
            }).unwrap();
        });
    }

    #[test]
    fn written_file_reads_finish_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(br#"{"type":"tool_call","payload":{"tool":"Write","call_id":"one","args":{"path":"saved.txt"}}}
{"type":"tool_result","payload":{"tool":"Write","call_id":"one","success":true}}
"#, |path, fifo| {
            assert_eq!(files_a_session_wrote(path).files, if fifo { Vec::<String>::new() } else { vec!["saved.txt".to_string()] });
        });
    }

}

#[cfg(test)]
mod a_new_project_carries_its_definition {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let base = crate::storage::scratch::root().join(format!("project-definition-{tag}-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(base.join("home")).unwrap();
        base
    }

    #[test]
    fn every_template_and_an_existing_folder_start_with_a_definition_report_reads() {
        let base = scratch("each");
        let home = base.join("home");
        let folder = base.join("projects");
        let existing = base.join("Existing Work");
        std::fs::create_dir_all(&existing).unwrap();
        std::fs::write(existing.join("notes.txt"), "kept").unwrap();
        let before = crate::tools::report::load_project(&existing);
        let mut made = Vec::new();
        for (named, template) in Template::ALL {
            made.push(create_project(&home, &folder, Some(&format!("Field {named}")), None, *template).map(|(root, _)| root));
        }
        made.push(create_project(&home, &folder, None, Some(existing.to_str().unwrap()), Template::Code).map(|(root, _)| root));
        let read: Vec<_> = made.into_iter().map(|root| root.map(|root| (crate::tools::report::load_project(&root), root))).collect();
        let _ = std::fs::remove_dir_all(&base);
        assert!(before.is_none(), "the control failed: the folder read as a project before it was made one");
        assert_eq!(read.len(), Template::ALL.len() + 1);
        for held in read {
            let (project, root) = held.expect("a project was not made");
            let project = project.unwrap_or_else(|| panic!("{} was made a project with no definition Report can read", root.display()));
            assert!(crate::reporting::project::check_project_name(&project.name).is_ok(), "{} was given an invalid project name `{}`", root.display(), project.name);
            let refused = crate::reporting::report::validate(
                Some(&project),
                Some("coordinator"),
                &crate::reporting::report::ReportCall { metric: "cases_passing".into(), value: json!(1) },
            )
            .unwrap_err();
            assert_eq!(
                refused,
                crate::reporting::report::ReportError::UnknownMetric { metric: "cases_passing".into() },
                "a report in the new project {} was not refused for its undeclared metric, the first thing the operator then fixes",
                root.display()
            );
        }
    }

    #[test]
    fn a_definition_already_in_the_folder_is_kept_as_it_is() {
        let base = scratch("kept");
        let home = base.join("home");
        let theirs = "[project]\nname = \"theirs\"\nsummary = \"Kept\"\n\n[[metric]]\nname = \"done\"\nreporter = \"coo\"\ntype = \"number\"\nsummary = \"Done\"\n";
        let mut folders = Vec::new();
        for (tag, held) in [("valid", Some(theirs)), ("broken", Some("not a definition")), ("linked", None)] {
            let root = base.join(tag);
            std::fs::create_dir_all(root.join(crate::reporting::PROJECT_SUBDIR)).unwrap();
            match held {
                Some(text) => std::fs::write(crate::reporting::project_file(&root), text).unwrap(),
                None => std::os::unix::fs::symlink(base.join("outside.toml"), crate::reporting::project_file(&root)).unwrap(),
            }
            folders.push((root, held));
        }
        let made: Vec<_> = folders
            .iter()
            .map(|(root, _)| create_project(&home, &base, None, Some(root.to_str().unwrap()), Template::Code).map(|_| ()))
            .collect();
        let after: Vec<_> = folders.iter().map(|(root, _)| std::fs::read_to_string(crate::reporting::project_file(root)).ok()).collect();
        let linked_still = std::fs::symlink_metadata(crate::reporting::project_file(&folders[2].0)).is_ok_and(|held| held.file_type().is_symlink());
        let written_outside = base.join("outside.toml").exists();
        let _ = std::fs::remove_dir_all(&base);
        assert!(made.iter().all(Result::is_ok), "a folder holding a project.toml was refused as a project: {made:?}");
        assert_eq!(after[0].as_deref(), Some(theirs), "the folder's own project definition was written over");
        assert_eq!(after[1].as_deref(), Some("not a definition"), "a project.toml that does not read was written over instead of kept for its owner to repair");
        assert!(linked_still && !written_outside, "a linked project.toml was replaced or written through to {}", base.join("outside.toml").display());
    }

    #[test]
    fn a_title_toml_would_misread_still_makes_a_definition_that_loads() {
        for (title, name) in [
            ("Field Notes", "field-notes"),
            ("Q3 \"launch\" \\ plan", "q3-launch-plan"),
            ("Ünïcode only ✓", "n-code-only"),
            ("✓✓", "project"),
            ("tab\there", "tab-here"),
        ] {
            let written = a_project_definition(title);
            let project = crate::reporting::project::load(&written).unwrap_or_else(|err| panic!("the definition written for {title:?} does not load: {err}\n{written}"));
            assert_eq!((project.name.as_str(), project.summary.as_str()), (name, title), "{written}");
        }
    }

    #[test]
    fn only_the_code_template_tells_the_agent_to_make_a_repository_and_only_when_there_is_none() {
        let code = Template::Code.starting_instructions("work");
        assert!(code.contains("`git init`") && code.contains("tell the operator"), "the code template does not tell the agent to run git init and say so: {code}");
        assert!(code.contains("enclosing") && code.contains("do not run `git init`"), "the code template does not tell the agent to leave an existing or enclosing repository alone: {code}");
        for (named, template) in Template::ALL.iter().filter(|(_, template)| *template != Template::Code) {
            assert!(!template.starting_instructions("work").contains("git init"), "the {named} template tells the agent to make a Git repository");
        }
    }
}

#[cfg(test)]
mod a_project_can_be_closed_removed_and_deleted {
    use super::*;

    fn none_open(_: &Path) -> Vec<String> {
        Vec::new()
    }

    fn rig(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let base = crate::storage::scratch::root().join(format!("project-lifecycle-{tag}-{}", crate::session::live::new_id()));
        let data = base.join("data");
        let work = base.join("Lighthouse");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(work.join("src")).unwrap();
        std::fs::write(work.join("src/main.txt"), "twelve bytes").unwrap();
        let (root, _) = create_project(&data, &base, None, Some(work.to_str().unwrap()), Template::Plain).unwrap();
        (base, data, root)
    }

    #[test]
    fn a_remove_that_fails_keeps_the_share_and_deletes_it_only_once_the_remove_succeeds() {
        let (base, data, root) = rig("remove-fails");
        let id = identity::id_of(&data, &root).expect("read").expect("an id");
        let share = repo::held_for(&data, &id);
        std::fs::create_dir_all(share.join("objects")).unwrap();
        std::fs::write(data.join(COORDINATORS_FILE), "not a table").unwrap();
        let failed = remove_project(&data, &root, &none_open);
        let kept = share.join("objects").is_dir();
        let still_listed = is_a_project(&data, &root);
        std::fs::remove_file(data.join(COORDINATORS_FILE)).unwrap();
        let done = remove_project(&data, &root, &none_open);
        let gone = !share.exists();
        let _ = std::fs::remove_dir_all(&base);
        assert!(failed.as_ref().is_err_and(|why| why.contains("coordinators.json") && why.contains("The operator")), "the control failed: the remove did not fail on the unreadable record of coordinators: {failed:?}");
        assert!(kept, "a remove that failed deleted the project's share");
        assert!(still_listed, "the control failed: the project the failed remove left is not listed");
        assert_eq!(done, Ok(true), "the remove, repaired, did not say it deleted the share");
        assert!(gone, "the remove, repaired, left the share");
    }

    #[test]
    fn a_delete_whose_remove_fails_keeps_the_share_and_the_folder() {
        let (base, data, root) = rig("delete-fails");
        let id = identity::id_of(&data, &root).expect("read").expect("an id");
        let share = repo::held_for(&data, &id);
        std::fs::create_dir_all(share.join("objects")).unwrap();
        let plan = what_delete_takes(&data, &root).expect("a plan");
        std::fs::write(data.join(COORDINATORS_FILE), "not a table").unwrap();
        let failed = delete_project(&data, &root, "Lighthouse", &plan.plan, &none_open);
        let kept = (share.join("objects").is_dir(), root.join("src/main.txt").is_file());
        let _ = std::fs::remove_dir_all(&base);
        assert!(failed.as_ref().is_err_and(|why| why.contains("coordinators.json")), "the control failed: the delete did not fail on the unreadable record of coordinators: {failed:?}");
        assert_eq!(kept, (true, true), "a delete that failed took the share or the folder");
    }

    #[test]
    fn removing_a_project_deletes_its_share_and_a_share_of_it_is_refused_until_it_is_a_project_again() {
        let (base, data, root) = rig("remove-share");
        let id = identity::id_of(&data, &root).expect("read").expect("an id");
        let share = repo::held_for(&data, &id);
        std::fs::create_dir_all(share.join("objects")).unwrap();
        let removed = remove_project(&data, &root, &none_open);
        let gone = !share.exists() && !repo::the_lock_of(&share).exists();
        let shared = repo::share_project(&data, &root, repo::History::LeftHome).map(|_| ());
        let none_made = !share.exists();
        let again = remove_project(&data, &root, &none_open);
        let kept = identity::id_of(&data, &root);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(removed, Ok(true), "removing a project with a share did not say its share was deleted");
        assert!(gone, "removing the project left the copy Resolute held ready to share it in the data folder");
        assert!(shared.as_ref().is_err_and(|why| why.contains("not a project Resolute lists") && why.contains("The operator")), "a removed project was shared: {shared:?}");
        assert!(none_made, "a refused share of a removed project left a share behind");
        assert_eq!(again, Ok(false), "the control failed: removing again found a share to delete");
        assert_eq!(kept, Ok(Some(id)), "a removed project lost its id, so making it a project again would not be the same project");
    }

    #[test]
    fn a_closed_project_is_kept_whole_and_comes_back_when_reopened() {
        let (base, data, root) = rig("close");
        let before = is_a_closed_project(&data, &root);
        let closed = close_project(&data, &root, &none_open);
        let again = close_project(&data, &root, &none_open);
        let while_closed = (is_a_closed_project(&data, &root), known_projects(&data).contains(&root), root.join(".resolute/context.md").exists());
        let reopened = reopen_project(&data, &root);
        let after = is_a_closed_project(&data, &root);
        let twice = reopen_project(&data, &root);
        let _ = std::fs::remove_dir_all(&base);
        assert!(!before, "control: a new project reads as closed");
        assert_eq!((closed, again), (Ok(true), Ok(false)), "closing, then closing again, did not say what changed");
        assert_eq!(while_closed, (true, true, true), "a closed project lost its place on the list of projects or its files");
        assert!(reopened.is_ok() && !after, "a reopened project still reads as closed: {reopened:?}");
        assert!(twice.as_ref().is_err_and(|why| why.contains("is not closed") && why.contains("resolute project list")), "reopening an open project is not refused with where to look: {twice:?}");
    }

    #[test]
    fn a_removed_project_is_forgotten_with_its_folder_untouched_until_it_is_made_again() {
        let (base, data, root) = rig("remove");
        set_coordinator(&data, &root, "s_coord").unwrap();
        close_project(&data, &root, &none_open).unwrap();
        let removed = remove_project(&data, &root, &none_open);
        let forgotten = (known_projects(&data).contains(&root), coordinator_of(&data, &root), is_a_closed_project(&data, &root), is_removed(&data, &root));
        let kept = std::fs::read_to_string(root.join("src/main.txt")).ok();
        let closing = close_project(&data, &root, &none_open);
        let made = create_project(&data, &base, None, Some(root.to_str().unwrap()), Template::Plain);
        let back = (known_projects(&data).contains(&root), is_removed(&data, &root));
        let _ = std::fs::remove_dir_all(&base);
        assert!(removed.is_ok(), "{removed:?}");
        assert_eq!(forgotten, (false, None, false, true), "a removed project is still listed, coordinated or closed, or not recorded as removed");
        assert_eq!(kept.as_deref(), Some("twelve bytes"), "removing a project touched its folder");
        assert!(closing.as_ref().is_err_and(|why| why.contains("was removed")), "a removed project was closed as if it were listed: {closing:?}");
        assert!(made.is_ok() && back == (true, false), "making the folder a project again did not bring it back: {made:?} {back:?}");
    }

    #[test]
    fn a_project_brief_keeps_known_counts_without_caching_an_unreadable_denominator() {
        use std::io::Write;
        let (base,data,root) = rig("partial-brief");
        let seal = Seal::of_data_root(&data).unwrap();
        let by = Who::person("operator");
        append_record(&root,&seal,&by,action_from_args("add",json!({"title":"Work"}).as_object().unwrap()).unwrap(),1).unwrap();
        let complete = in_brief(&data,&root);
        let mut file = std::fs::OpenOptions::new().append(true).open(log_file(&root)).unwrap();
        writeln!(file,"not a record").unwrap();
        let before = brief_parses_for_test();
        let partial = in_brief(&data,&root);
        let again = in_brief(&data,&root);
        let parses = brief_parses_for_test()-before;
        std::fs::remove_dir_all(base).unwrap();
        assert_eq!(complete["goals"],1);
        assert_eq!(partial["goals"],1);
        assert_eq!(partial["partial"],true);
        assert!(partial["percent"].is_null());
        assert_eq!(partial,again);
        assert_eq!(parses,2);
    }

    #[test]
    fn a_project_row_carries_its_board_in_brief_and_the_template_it_was_made_from() {
        let (base, data, root) = rig("in-brief");
        let empty = in_brief(&data, &root);
        let seal = Seal::of_data_root(&data).unwrap();
        let by = Who::person("operator");
        let goal = append_record(&root, &seal, &by, action_from_args("add", json!({"title": "Ship"}).as_object().unwrap()).unwrap(), 1).unwrap();
        let Action::Add { card: goal, .. } = goal.action else { panic!("a goal was not added") };
        append_record(&root, &seal, &by, action_from_args("add", json!({"title": "Build", "parent": goal, "checks": ["a", "b"]}).as_object().unwrap()).unwrap(), 2).unwrap();
        append_record(&root, &seal, &by, action_from_args("note", json!({"kind": "ask", "text": "Which?"}).as_object().unwrap()).unwrap(), 3).unwrap();
        let before = brief_parses_for_test();
        let brief = in_brief(&data, &root);
        let again = in_brief(&data, &root);
        let held_once = brief_parses_for_test() - before;
        append_record(&root, &seal, &by, action_from_args("note", json!({"kind": "ask", "text": "And this?"}).as_object().unwrap()).unwrap(), 4).unwrap();
        let moved = in_brief(&data, &root);
        let parsed_after_append = brief_parses_for_test() - before;
        let log = log_file(&root);
        let same = std::fs::read(&log).unwrap();
        let at = std::fs::symlink_metadata(&log).unwrap().modified().unwrap();
        let swapped = root.join(".resolute").join("replaced-log");
        std::fs::write(&swapped, &same).unwrap();
        std::fs::File::options().write(true).open(&swapped).unwrap().set_modified(at).unwrap();
        std::fs::rename(&swapped, &log).unwrap();
        let before_swap = brief_parses_for_test();
        let _ = in_brief(&data, &root);
        let parsed_after_swap = brief_parses_for_test() - before_swap;
        let folders = base.join("Field");
        let made: Vec<(&str, &str)> = Template::ALL
            .iter()
            .map(|(named, template)| {
                let (at, _) = create_project(&data, &folders, Some(&format!("from-{named}")), None, *template).unwrap();
                (*named, template_of(&at))
            })
            .collect();
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(empty["goals"], 0, "control: a project with no log reads as having goals: {empty}");
        assert_eq!(
            (brief["goals"].as_u64(), brief["cards"].as_u64(), brief["open_cards"].as_u64(), brief["open_questions"].as_u64(), brief["percent"].as_u64()),
            (Some(1), Some(1), Some(1), Some(1), Some(0)),
            "the board in brief is not what the log holds: {brief}"
        );
        assert_eq!(again, brief, "control: a second read of an unchanged log gave another answer");
        assert_eq!(held_once, 1, "an unchanged log was read and replayed {held_once} times for two list reads, so every list read costs every project's whole log");
        assert_eq!(parsed_after_append, 2, "a log that grew was not read again, so the list keeps an old board");
        assert_eq!(moved["open_questions"], 2, "the board in brief after an append does not show it: {moved}");
        assert_eq!(parsed_after_swap, 1, "a log replaced by a file of the same length and time was served from the memo");
        for (named, found) in made {
            assert_eq!(found, named, "a project made from the {named} template reads as {found}");
        }
    }

    #[test]
    fn a_folder_resolute_does_not_list_is_not_deleted_removed_or_closed_even_with_its_name_typed() {
        let base = crate::storage::scratch::root().join(format!("project-not-listed-{}", crate::session::live::new_id()));
        let data = base.join("data");
        let plain = base.join("Documents");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::write(plain.join("letter.txt"), "keep me").unwrap();
        let plain = plain.canonicalize().unwrap();
        let deleted = delete_project(&data, &plain, "Documents", "", &none_open);
        let removed = remove_project(&data, &plain, &none_open);
        let closed = close_project(&data, &plain, &none_open);
        let kept = std::fs::read_to_string(plain.join("letter.txt")).ok();
        let (listed_base, listed_data, listed) = rig("not-listed-control");
        let control = what_delete_takes(&listed_data, &listed);
        let _ = std::fs::remove_dir_all(&base);
        let _ = std::fs::remove_dir_all(&listed_base);
        for (what, refused) in [("deleted", &deleted.map(|_| ())), ("removed", &removed.map(|_| ())), ("closed", &closed.map(|_| ()))] {
            assert!(
                refused.as_ref().is_err_and(|why| why.contains("is not a project Resolute lists") && why.contains(&format!("Nothing was {what}"))),
                "a folder that is no project was {what}, or the refusal does not say why: {refused:?}"
            );
        }
        assert_eq!(kept.as_deref(), Some("keep me"), "a folder that is no project lost its files");
        assert!(control.is_ok(), "control: a listed project is refused as not listed: {control:?}");
    }

    #[test]
    fn another_filesystem_inside_the_project_stops_the_delete_before_anything_goes() {
        let (base, data, root) = rig("mounted");
        std::fs::create_dir_all(root.join("drive/photos")).unwrap();
        std::fs::write(root.join("drive/photos/one.jpg"), "picture").unwrap();
        let mounted = root.join("drive");
        let mount_of = |file: &std::fs::File| -> std::io::Result<u64> {
            use std::os::fd::AsRawFd;
            Ok(u64::from(std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?.starts_with(&mounted)))
        };
        let across = what_delete_takes_across(&data, &root, &mount_of, &lifecycle::the_operators_homes).map(|(takes, _)| takes);
        let same = what_delete_takes_across(&data, &root, &|_| Ok(0), &lifecycle::the_operators_homes).map(|(takes, _)| takes);
        let kept = root.join("drive/photos/one.jpg").exists();
        let _ = std::fs::remove_dir_all(&base);
        assert!(same.is_ok(), "control: a folder on one filesystem is refused: {same:?}");
        assert!(
            across.as_ref().is_err_and(|why| why.contains(&mounted.display().to_string()) && why.contains("another filesystem") && why.contains("Nothing was deleted")),
            "a filesystem mounted inside the project was counted as the project's own: {across:?}"
        );
        assert!(kept);
    }

    #[test]
    fn a_list_of_removed_projects_that_cannot_be_read_hides_rather_than_lists() {
        let (base, data, root) = rig("removed-unreadable");
        let before = is_a_project(&data, &root);
        std::fs::write(data.join(REMOVED_FILE), "not a list").unwrap();
        let broken = is_a_project(&data, &root);
        let _ = std::fs::remove_dir_all(&base);
        assert!(before, "control: a made project is not a project");
        assert!(!broken, "with the list of removed projects unreadable, a project that may have been removed is treated as listed");
    }

    #[test]
    fn a_delete_stopped_part_way_says_how_much_it_removed_of_what_was_planned() {
        let (base, data, root) = rig("part-way");
        std::fs::create_dir_all(root.join("zz-bound/photos")).unwrap();
        std::fs::write(root.join("zz-bound/photos/one.jpg"), "picture").unwrap();
        let plan = what_delete_takes(&data, &root).expect("a plan");
        let bound = root.join("zz-bound");
        let looked = std::cell::Cell::new(0);
        let mount_of = |file: &std::fs::File| -> std::io::Result<u64> {
            use std::os::fd::AsRawFd;
            if std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))? == bound {
                looked.set(looked.get() + 1);
                if looked.get() > 1 {
                    return Ok(u64::MAX);
                }
            }
            lifecycle::mount_id(file)
        };
        let stopped = delete_project_across(&data, &root, "Lighthouse", &plan.plan, &none_open, &mount_of);
        let bound_kept = root.join("zz-bound/photos/one.jpg").exists();
        let before_it_gone = !root.join("src").exists();
        let _ = std::fs::remove_dir_all(&base);
        let said = format!("after removing {} file(s), {} byte(s) of the {} file(s), {} byte(s) planned", plan.files - 1, plan.bytes - 7, plan.files, plan.bytes);
        assert!(bound_kept && before_it_gone, "control: the delete did not stop at the folder mounted after the plan, or stopped before it");
        assert!(
            stopped.as_ref().is_err_and(|why| why.contains(&said) && why.contains("mounted inside the project")),
            "a delete stopped part way does not say how much it removed of what was planned (`{said}`): {stopped:?}"
        );
    }

    #[test]
    fn a_delete_goes_only_to_the_folder_whose_plan_was_shown() {
        let (base, data, root) = rig("swapped");
        let seal = Seal::of_data_root(&data).unwrap();
        serve_action(&data, "add", &root, json!({"title": "a card"}).as_object().unwrap(), &seal, &Who::person("operator"), &[], 5, crate::storage::atomic::MOST_RECORD_FILE_BYTES).expect("a first board line");
        let plan = what_delete_takes(&data, &root).expect("a plan");
        let aside = base.join("planned-and-moved");
        std::fs::rename(&root, &aside).unwrap();
        std::fs::create_dir_all(log_file(&root).parent().unwrap()).unwrap();
        std::fs::copy(log_file(&aside), log_file(&root)).unwrap();
        std::fs::write(root.join("other.txt"), "made after the plan").unwrap();
        let same_path = delete_project(&data, &root, "Lighthouse", &plan.plan, &none_open);
        let replaced_kept = root.join("other.txt").exists();
        std::fs::remove_dir_all(&root).unwrap();
        let elsewhere = base.join("elsewhere").join("Lighthouse");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("kept.txt"), "outside the project").unwrap();
        std::os::unix::fs::symlink(&elsewhere, &root).unwrap();
        let through_link = delete_project(&data, &root, "Lighthouse", &plan.plan, &none_open);
        let at_the_target = delete_project(&data, &elsewhere.canonicalize().unwrap(), "Lighthouse", &plan.plan, &none_open);
        let outside_kept = elsewhere.join("kept.txt").exists();
        std::fs::remove_file(&root).unwrap();
        std::fs::rename(&aside, &root).unwrap();
        let control = delete_project(&data, &root, "Lighthouse", &plan.plan, &none_open);
        let gone = !root.exists();
        let _ = std::fs::remove_dir_all(&base);
        for (what, refused) in [("a folder made at the same path", &same_path), ("a link put at the path", &through_link), ("the folder the link leads to", &at_the_target)] {
            assert!(
                refused.as_ref().is_err_and(|why| why.contains("Nothing was deleted") || why.contains("nothing was deleted")),
                "{what} was deleted under a plan shown for another folder: {refused:?}"
            );
        }
        assert!(same_path.as_ref().is_err_and(|why| why.contains("does not decide which folder is the project") && why.contains("Nothing was deleted")), "{same_path:?}");
        assert!(replaced_kept && outside_kept, "a folder the plan did not show lost its files");
        assert!(control.is_ok() && gone, "control: the planned folder, back in place, is not deleted: {control:?}");
    }

    #[test]
    fn a_status_changed_while_close_reopen_remove_or_new_project_ran_is_not_written_over() {
        let none_open = |_: &Path| Vec::<String>::new();
        let status_of = |data: &Path, root: &Path| identity::project_held_at(data, root).map(|held| held.map(|(_, status)| status));
        let meanwhile = |data: &Path, root: &Path, status: identity::Status| {
            let (data, root) = (data.to_path_buf(), root.to_path_buf());
            BETWEEN_THE_READ_AND_THE_WRITE.with(|hook| *hook.borrow_mut() = Some(Box::new(move || {
                identity::stands(&data, &root, status).unwrap();
            })));
        };
        let no_hook = || BETWEEN_THE_READ_AND_THE_WRITE.with(|hook| *hook.borrow_mut() = None);
        let snapshot = |folder: &Path| {
            let mut seen = Vec::new();
            let mut left = vec![folder.to_path_buf()];
            while let Some(at) = left.pop() {
                for entry in std::fs::read_dir(&at).unwrap().flatten() {
                    let path = entry.path();
                    match path.is_dir() {
                        true => {
                            seen.push((path.clone(), Vec::new()));
                            left.push(path);
                        }
                        false => seen.push((path.clone(), std::fs::read(&path).unwrap())),
                    }
                }
            }
            seen.sort();
            seen
        };
        let mut bases = Vec::new();
        let (base, data, root) = rig("status-race-reopen");
        bases.push(base);
        close_project(&data, &root, &none_open).unwrap();
        meanwhile(&data, &root, identity::Status::Removed);
        let reopened = reopen_project(&data, &root);
        no_hook();
        let after_the_reopen = status_of(&data, &root);
        let (base, data, root) = rig("status-race-close");
        bases.push(base);
        meanwhile(&data, &root, identity::Status::Removed);
        let closed = close_project(&data, &root, &none_open);
        no_hook();
        let after_the_close = status_of(&data, &root);
        let (base, data, root) = rig("status-race-close-twice");
        bases.push(base);
        meanwhile(&data, &root, identity::Status::Closed);
        let closed_meanwhile = close_project(&data, &root, &none_open);
        no_hook();
        let (base, data, root) = rig("status-race-new");
        bases.push(base);
        let parent = root.parent().unwrap().to_path_buf();
        let path = root.to_str().unwrap().to_string();
        close_project(&data, &root, &none_open).unwrap();
        let before = snapshot(&root);
        let research_at_closed = create_project(&data, &parent, None, Some(&path), Template::Research).map(|_| ());
        let untouched = snapshot(&root) == before && !root.join("sources").exists() && !root.join("notes").exists();
        let after_research = status_of(&data, &root);
        reopen_project(&data, &root).unwrap();
        let at_its_own = create_project(&data, &parent, None, Some(&path), Template::Plain).map(|_| ());
        remove_project(&data, &root, &none_open).unwrap();
        let removed_again = remove_project(&data, &root, &none_open);
        let removed_made_again = create_project(&data, &parent, None, Some(&path), Template::Plain).map(|_| ());
        let after_admin = status_of(&data, &root);
        for base in bases {
            let _ = std::fs::remove_dir_all(&base);
        }
        assert!(reopened.as_ref().is_err_and(|why| why.contains("was removed while this ran, so it was not project") && why.contains("Nothing was changed")), "a reopen went ahead over a remove that landed after it read the closed list: {reopened:?}");
        assert_eq!(after_the_reopen, Ok(Some(identity::Status::Removed)), "a reopen brought back a project removed meanwhile");
        assert!(closed.as_ref().is_err_and(|why| why.contains("was removed while this ran, so it was not closed")), "a close went ahead over a remove that landed after it read the lists: {closed:?}");
        assert_eq!(after_the_close, Ok(Some(identity::Status::Removed)), "a close turned a project removed meanwhile into a closed one");
        assert_eq!(closed_meanwhile, Ok(false), "a close that lost the race to another close did not say it changed nothing");
        assert_eq!(removed_again, Ok(false), "control: removing a removed project again does not finish quietly");
        assert!(research_at_closed.as_ref().is_err_and(|why| why.contains("resolute project reopen")) && untouched, "New project at a closed project's folder wrote into it before it was refused, or was not refused naming reopen: {research_at_closed:?}");
        assert_eq!(after_research, Ok(Some(identity::Status::Closed)), "the refused New project changed the closed project");
        assert!(at_its_own.is_ok(), "control: New project at its own listed folder was refused: {at_its_own:?}");
        assert!(removed_made_again.is_ok() && after_admin == Ok(Some(identity::Status::Project)), "control: New project with reactivation allowed did not make the removed project a project again: {removed_made_again:?} {after_admin:?}");
    }

    #[test]
    fn a_remove_refused_in_the_lock_leaves_the_coordinator_recorded() {
        let none_open = |_: &Path| Vec::<String>::new();
        let (base, data, root) = rig("remove-decided-first");
        set_coordinator(&data, &root, "s_current").unwrap();
        let file = data.join(COORDINATORS_FILE);
        let recorded_before = std::fs::read_to_string(&file).unwrap_or_default().contains("s_current");
        let (replaced, aside) = (root.clone(), base.join("moved-aside"));
        BETWEEN_THE_READ_AND_THE_WRITE.with(|hook| *hook.borrow_mut() = Some(Box::new(move || {
            std::fs::rename(&replaced, &aside).unwrap();
            std::fs::create_dir(&replaced).unwrap();
        })));
        let refused = remove_project(&data, &root, &none_open);
        BETWEEN_THE_READ_AND_THE_WRITE.with(|hook| *hook.borrow_mut() = None);
        let recorded_after = std::fs::read_to_string(&file).unwrap_or_default().contains("s_current");
        std::fs::remove_dir(&root).unwrap();
        std::fs::rename(base.join("moved-aside"), &root).unwrap();
        let control = remove_project(&data, &root, &none_open);
        let cleared = !std::fs::read_to_string(&file).unwrap_or_default().contains("s_current");
        let _ = std::fs::remove_dir_all(&base);
        assert!(recorded_before, "the control failed: no coordinator was recorded for the project");
        assert!(refused.as_ref().is_err_and(|why| why.contains("The project was not removed")), "a folder replaced while the remove ran did not stop it: {refused:?}");
        assert!(recorded_after, "a remove that was refused in the list's lock had already cleared the coordinator");
        assert!(control.is_ok() && cleared, "control: with nothing changing meanwhile the remove did not remove the project and clear its coordinator: {control:?}");
    }

    #[test]
    fn a_remove_holds_the_share_lock_even_when_no_share_exists_yet() {
        let none_open = |_: &Path| Vec::<String>::new();
        let (base, data, root) = rig("remove-holds-share-lock");
        let id = identity::id_of(&data, &root).unwrap().expect("a held id");
        let git_dir = repo::held_for(&data, &id);
        std::fs::create_dir_all(git_dir.parent().unwrap()).unwrap();
        let free_before = repo::a_share_lock_taken(&git_dir).is_some();
        std::fs::remove_dir(repo::the_lock_of(&git_dir)).unwrap();
        let seen = std::rc::Rc::new(std::cell::Cell::new(None));
        let (seen_in_the_remove, during) = (seen.clone(), git_dir.clone());
        BETWEEN_THE_READ_AND_THE_WRITE.with(|hook| *hook.borrow_mut() = Some(Box::new(move || seen_in_the_remove.set(Some(repo::a_share_lock_taken(&during).is_some())))));
        let removed = remove_project(&data, &root, &none_open);
        BETWEEN_THE_READ_AND_THE_WRITE.with(|hook| *hook.borrow_mut() = None);
        let left = std::fs::read_dir(data.join("shares")).map(|listing| listing.count()).unwrap_or(0);
        let _ = std::fs::remove_dir_all(&base);
        assert!(free_before, "the control failed: the share's lock could not be taken before the remove");
        assert_eq!(seen.get(), Some(false), "a share could start while the remove of a project with no share yet was deciding, and would finish for a removed project");
        assert!(removed.as_ref().is_ok_and(|share_deleted| !share_deleted), "the remove did not go ahead, or said it deleted a share that never existed: {removed:?}");
        assert_eq!(left, 0, "the remove left the share's lock behind");
    }

    #[test]
    fn a_closed_or_removed_project_takes_no_board_write_and_is_not_closed_under_an_open_session() {
        let (base, data, root) = rig("set-aside-writes");
        let seal = Seal::of_data_root(&data).unwrap();
        let by = Who::person("operator");
        let write = |title: &str| serve_action(&data, "add", &root, json!({"title": title}).as_object().unwrap(), &seal, &by, &[], 5, crate::storage::atomic::MOST_RECORD_FILE_BYTES).map(|_| ());
        let open_now = close_project(&data, &root, &|_| vec!["s_live".to_string()]);
        let closed_while_open = is_a_closed_project(&data, &root);
        let before = write("Before closing");
        close_project(&data, &root, &none_open).unwrap();
        let after_close = write("After closing");
        let read = serve_action(&data, "board", &root, &Map::new(), &seal, &by, &[], 6, crate::storage::atomic::MOST_RECORD_FILE_BYTES).map(|_| ());
        reopen_project(&data, &root).unwrap();
        let reopened = write("After reopening");
        remove_project(&data, &root, &none_open).unwrap();
        let after_remove = write("After removing");
        let again = remove_project(&data, &root, &none_open);
        let _ = std::fs::remove_dir_all(&base);
        assert!(open_now.as_ref().is_err_and(|why| why.contains("s_live") && why.contains("resolute kill")) && !closed_while_open, "a project was closed under an open session: {open_now:?}");
        assert!(before.is_ok() && reopened.is_ok() && read.is_ok(), "control: an open project's board takes no write, or a closed one cannot be read: {before:?} {reopened:?} {read:?}");
        assert!(after_close.as_ref().is_err_and(|why| why.contains("closed project") && why.contains("resolute project reopen")), "a closed project's board took a card: {after_close:?}");
        assert!(after_remove.as_ref().is_err_and(|why| why.contains("was removed from Resolute") && why.contains("New project")), "a removed project's board took a card: {after_remove:?}");
        assert!(again.is_ok(), "removing a removed project again, as a partial remove's refusal advises, is refused: {again:?}");
    }

    #[test]
    fn a_closed_project_takes_no_new_session_in_a_folder_inside_it() {
        let (base, data, root) = rig("closed-inside");
        let sibling = base.join("Harbor");
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::create_dir_all(root.join("Beacon")).unwrap();
        let (inner, _) = create_project(&data, &root, None, Some(root.join("Beacon").to_str().unwrap()), Template::Plain).unwrap();
        assert!(close_project(&data, &root, &none_open).unwrap(), "the control failed: the project was not closed");
        let inside = lifecycle::admit_into(&data, &root.join("src"), lifecycle::Entry::Session).map(drop);
        let itself = lifecycle::admit_into(&data, &root, lifecycle::Entry::Session).map(drop);
        let beside = lifecycle::admit_into(&data, &sibling, lifecycle::Entry::Session).map(drop);
        let nested = lifecycle::admit_into(&data, &inner, lifecycle::Entry::Session).map(drop);
        let _ = std::fs::remove_dir_all(&base);
        let named = root.display().to_string();
        assert!(itself.as_ref().is_err_and(|why| why.contains("closed project")), "the control failed: the closed project itself took a session: {itself:?}");
        assert!(inside.as_ref().is_err_and(|why| why.contains(&named) && why.contains("closed project") && why.contains("resolute project reopen")), "a closed project took a new session started in a folder inside it: {inside:?}");
        assert!(beside.is_ok(), "control: a folder beside the closed project was refused: {beside:?}");
        assert!(nested.is_ok(), "control: an open project inside the closed one was refused, though it is its own project: {nested:?}");
    }

    fn the_words_a_shell_reads_in(said: &str, command: &str) -> Vec<String> {
        let start = said.find(&format!("`{command}")).unwrap_or_else(|| panic!("the remedy does not name `{command}`: {said}")) + 1;
        let end = start + said[start..].find('`').unwrap_or_else(|| panic!("the remedy's command is not closed: {said}"));
        let read = std::process::Command::new("sh").arg("-c").arg(format!("for word in {}; do printf '%s\\0' \"$word\"; done", &said[start..end])).output().unwrap();
        String::from_utf8(read.stdout).unwrap().split('\0').filter(|word| !word.is_empty()).map(str::to_string).collect()
    }

    #[test]
    fn a_remedy_names_a_folder_holding_a_space_and_a_quote_as_one_word_the_shell_reads() {
        let base = crate::storage::scratch::root().join(format!("project-remedy-words-{}", crate::session::live::new_id()));
        let data = base.join("data");
        let work = base.join("My Projects").join("the operator's site");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(work.join("src")).unwrap();
        let (root, _) = create_project(&data, &base, None, Some(work.to_str().unwrap()), Template::Plain).unwrap();
        let id = identity::id_of(&data, &root).unwrap().expect("an id");
        let by_its_id = identity::droppable_by_id(&data, &id).expect_err("the control failed: a project still in its own folder was removable by its id");
        close_project(&data, &root, &none_open).unwrap();
        let entering = lifecycle::admit_into(&data, &root.join("src"), lifecycle::Entry::Session).map(drop).expect_err("the control failed: a closed project took a session");
        let made_again = identity::new_project_refused(&root, identity::Status::Closed, true).expect("the control failed: New project on a closed project was not refused");
        let _ = std::fs::remove_dir_all(&base);
        let folder = root.display().to_string();
        let unquoted = format!("`resolute project reopen {folder}`");
        assert_ne!(the_words_a_shell_reads_in(&unquoted, "resolute project reopen"), ["resolute", "project", "reopen", folder.as_str()], "the control failed: the folder reads as one word unquoted, so quoting is not measured");
        for said in [&entering, &made_again] {
            assert_eq!(the_words_a_shell_reads_in(said, "resolute project reopen"), ["resolute", "project", "reopen", folder.as_str()], "the reopen remedy does not reach the shell as one folder: {said}");
        }
        assert_eq!(the_words_a_shell_reads_in(&by_its_id, "resolute project remove"), ["resolute", "project", "remove", folder.as_str()], "the remove remedy does not reach the shell as one folder: {by_its_id}");
    }

    #[test]
    fn every_lifecycle_refusal_names_who_fixes_it() {
        let (base, data, root) = rig("fixer");
        std::fs::write(data.join(CLOSED_FILE), "not a list").unwrap();
        let unreadable = close_project(&data, &root, &none_open).map(|_| ());
        let entering = lifecycle::admit_into(&data, &root, lifecycle::Entry::Session).map(|_| ());
        std::fs::remove_file(data.join(CLOSED_FILE)).unwrap();
        let plain = base.join("Plain");
        std::fs::create_dir_all(&plain).unwrap();
        let unlisted = close_project(&data, &plain.canonicalize().unwrap(), &none_open).map(|_| ());
        let busy = close_project(&data, &root, &|_| vec!["s_live".to_string()]).map(|_| ());
        let _ = std::fs::remove_dir_all(&base);
        for refused in [&unreadable, &entering, &unlisted, &busy] {
            assert!(refused.as_ref().is_err_and(|why| why.contains("The operator") || why.contains("the operator")), "a refusal does not say who fixes it: {refused:?}");
        }
        assert!(entering.as_ref().is_err_and(|why| why.contains("treated as closed")), "a session entered a folder whose closed state cannot be read: {entering:?}");
    }

    #[test]
    fn deleting_a_project_says_what_it_takes_and_refuses_a_wrong_name_an_open_session_and_resolutes_own_data() {
        let (base, data, root) = rig("delete");
        let plan = what_delete_takes(&data, &root).expect("a plan");
        let open = delete_project(&data, &root, "Lighthouse", &plan.plan, &|_| vec!["s_open".to_string()]);
        let wrong = delete_project(&data, &root, "lighthouse", &plan.plan, &none_open);
        let still = root.join("src/main.txt").exists();
        let own = what_delete_takes(&data, &base);
        let own_data = what_delete_takes(&data, &data);
        let share = repo::held_for(&data, &identity::id_of(&data, &root).expect("read").expect("an id"));
        std::fs::create_dir_all(share.join("objects")).unwrap();
        std::fs::create_dir_all(repo::the_lock_of(&share)).unwrap();
        let held_before = share.is_dir();
        let deleted = delete_project(&data, &root, "Lighthouse", &plan.plan, &none_open);
        let gone = !root.exists();
        let share_gone = !share.exists() && !repo::the_lock_of(&share).exists();
        let forgotten = is_removed(&data, &root) && !known_projects(&data).contains(&root);
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(plan.folder, root);
        assert!(plan.files >= 3 && plan.bytes >= 12, "what deleting takes does not count the folder's files: {plan:?}");
        assert!(plan.plan_in_words().contains(&root.display().to_string()) && plan.plan_in_words().contains("file(s)"), "{}", plan.plan_in_words());
        assert!(open.as_ref().is_err_and(|why| why.contains("s_open") && why.contains("End them")), "a folder with a session open in it was deleted, or the refusal does not say which session: {open:?}");
        assert!(wrong.as_ref().is_err_and(|why| why.contains("`Lighthouse`") && why.contains("nothing was deleted")), "a mistyped name was taken: {wrong:?}");
        assert!(still, "a refused delete removed the files");
        assert!(own.is_err() && own_data.is_err(), "a folder holding Resolute's own data was offered for deletion: {own:?} {own_data:?}");
        assert!(deleted.is_ok() && gone && forgotten, "the typed name did not delete the folder and remove the project: {deleted:?}");
        assert!(held_before, "the control failed: the share planted for the project was not seen as held");
        assert!(share_gone, "deleting the project left the copy Resolute held ready to share it in the data folder");
    }
}

#[cfg(test)]
mod a_project_is_named_by_its_definition {
    use super::*;

    fn named_on_each_surface(data: &Path, root: &Path, session: &str) -> Vec<(&'static str, String)> {
        let seal = Seal::of_data_root(data).unwrap();
        let read = read_log(root, &seal).expect("an empty log reads");
        vec![
            ("the session briefing", what_a_project_session_is_told(root, Ok(&read))),
            ("the coordinator brief", coordinator_brief(root, &read, "Sort the notes")),
            ("the coordinator role", this_session_coordinates(data, root, session, |_| false).expect("a claim").unwrap_or_default()),
            ("the project page title", board::board(root, &read, &[], 0)["project"]["name"].as_str().unwrap_or_default().to_string()),
        ]
    }

    #[test]
    fn a_folder_named_apart_from_its_definition_is_named_by_the_definition_and_one_without_by_its_folder() {
        let base = crate::storage::scratch::root().join(format!("project-named-{}", crate::session::live::new_id()));
        let data = base.join("data");
        let named = base.join("project");
        let plain = base.join("plain-folder");
        let broken = base.join("broken-folder");
        for folder in [&data, &named, &plain, &broken] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::create_dir_all(named.join(".resolute")).unwrap();
        std::fs::write(named.join(".resolute/project.toml"), "[project]\nname = \"field-notes\"\nsummary = \"Notes from the field\"\n").unwrap();
        std::fs::create_dir_all(broken.join(".resolute")).unwrap();
        std::fs::write(broken.join(".resolute/project.toml"), "[project\nname = \"half written").unwrap();
        let (named, plain, broken) = (named.canonicalize().unwrap(), plain.canonicalize().unwrap(), broken.canonicalize().unwrap());
        for folder in [&named, &plain, &broken] {
            identity::listed_as(&data, folder).unwrap();
        }
        let by_definition = named_on_each_surface(&data, &named, "s_named");
        let by_folder = named_on_each_surface(&data, &plain, "s_plain");
        let not_loaded = named_on_each_surface(&data, &broken, "s_broken");
        let _ = std::fs::remove_dir_all(&base);
        for (surface, said) in &by_definition {
            assert!(said.contains("field-notes"), "{surface} does not name the project by its definition:\n{said}");
            assert!(!said.contains("`project`") && said != "project", "{surface} names the folder, not the project's definition:\n{said}");
        }
        for (surface, said) in &by_folder {
            assert!(said.contains("plain-folder"), "control: {surface} does not name a project with no definition by its folder:\n{said}");
        }
        for (surface, said) in &not_loaded {
            assert!(said.contains("broken-folder"), "{surface} does not fall back to the folder when the definition does not load:\n{said}");
        }
    }
}

#[cfg(test)]
mod a_copy_is_named_only_in_its_own_records_folder {
    #[test]
    fn a_records_folder_swapped_for_a_link_is_not_written_through() {
        let root = crate::storage::scratch::root().join(format!("named-through-a-link-{}", crate::session::live::new_id()));
        let copy = root.join("copy");
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(&copy).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, copy.join(crate::reporting::PROJECT_SUBDIR)).unwrap();
        let refused = super::named_in_its_definition(&copy, "Second field notes");
        let written_elsewhere = elsewhere.join(crate::reporting::project::MANIFEST_FILE).exists();
        let plain = root.join("plain");
        std::fs::create_dir_all(plain.join(crate::reporting::PROJECT_SUBDIR)).unwrap();
        let named = super::named_in_its_definition(&plain, "Second field notes");
        let definition = std::fs::read_to_string(crate::reporting::project_file(&plain)).unwrap_or_default();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(!written_elsewhere, "a copy's name was written through a `.resolute` link into the folder it leads to");
        assert!(refused.as_ref().is_err_and(|why| why.contains("not a plain folder") && why.contains("replaces it with a folder of its own")), "{refused:?}");
        assert!(named.is_ok() && definition.contains("Second field notes"), "the control failed: a plain records folder was not named: {named:?} {definition}");
    }
}

#[cfg(test)]
mod brief_coverage_tests {
    #[test]
    fn the_list_says_a_definition_that_does_not_load_and_sees_it_repaired() {
        let base = crate::storage::scratch::root().join(format!("brief-definition-{}", crate::session::live::new_id()));
        let (data, root) = (base.join("data"), base.join("project"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(root.join(".resolute")).unwrap();
        std::fs::write(super::log_file(&root), "").unwrap();
        super::identity::listed_as(&data, &std::fs::canonicalize(&root).unwrap()).unwrap();
        assert_eq!(super::in_brief(&data, &root)["definition_unreadable"], serde_json::Value::Null, "control: a project with no definition is called broken");
        let parsed = super::brief_parses_for_test();
        std::fs::write(crate::reporting::project_file(&root), "[project\nname = ").unwrap();
        let said = super::in_brief(&data, &root)["definition_unreadable"].as_str().map(str::to_string).unwrap_or_default();
        std::fs::write(crate::reporting::project_file(&root), "[project]\nname = \"field-notes\"\nsummary = \"Notes\"\n").unwrap();
        let repaired = super::in_brief(&data, &root)["definition_unreadable"].clone();
        let cached = super::brief_parses_for_test() == parsed;
        let _ = std::fs::remove_dir_all(&base);
        assert!(cached, "control: the log brief was read again, so this gate is not measuring the cached path");
        assert!(said.contains("does not load") && said.contains("owner repairs"), "the list reads a broken definition as healthy: {said:?}");
        assert_eq!(repaired, serde_json::Value::Null, "a repaired definition is still called broken: the list kept an old answer");
    }

    #[test]
    fn a_brief_keeps_unreadable_log_coverage_and_an_undefined_ratio() {
        let partial = super::brief_from_read(&super::Read { unreadable: vec![1], ..super::Read::nothing() });
        assert_eq!(partial["partial"], true);
        assert!(partial["percent"].is_null());
        let empty = super::brief_from_read(&super::Read::nothing());
        assert_eq!(empty["partial"], false);
        assert_eq!(empty["total"], 0);
        assert!(empty["percent"].is_null());
    }

    #[test]
    fn a_brief_names_the_records_a_board_lost_so_the_projects_list_can_say_them() {
        let lost = super::brief_from_read(&super::Read { missing: vec![(2, 3), (5, 5)], ..super::Read::nothing() });
        assert_eq!((lost["partial"].clone(), lost["missing"].clone()), (serde_json::json!(true), serde_json::json!("2-3, 5")), "a board that lost records is summarized for the projects list without naming them: {lost}");
        let whole = super::brief_from_read(&super::Read::nothing());
        assert!(whole["missing"].is_null(), "the control failed: a whole board is summarized as missing records: {whole}");
    }
}

#[cfg(test)]
mod log_refusal_tests {
    use super::*;

    #[test]
    fn each_kind_of_unreadable_log_is_told_its_own_repair() {
        let path = Path::new("/p/.resolute/project-log.jsonl");
        let denied = a_file_read_refusal(path, &std::io::Error::from(std::io::ErrorKind::PermissionDenied), "the project is read again");
        assert!(denied.contains("account that owns the file") && denied.contains("ls -l"), "{denied}");
        let linked = a_file_read_refusal(path, &std::io::Error::from_raw_os_error(libc::ELOOP), "the project is read again");
        assert!(linked.contains("is a link") && linked.contains("replaces the link") && !linked.contains("owns the file"), "{linked}");
        let not_text = String::from_utf8(vec![0xff]).expect_err("a lone 0xff byte is not text");
        let damaged = a_file_read_refusal(path, &std::io::Error::new(std::io::ErrorKind::InvalidData, not_text), "the project is read again");
        assert!(damaged.contains("damaged") && damaged.contains("backup") && !damaged.contains("owns the file"), "{damaged}");
        let own = a_file_read_refusal(path, &std::io::Error::other("it is 9 bytes, and a page reads a project log of at most 4. Read it on the machine with `resolute project show`"), "the project is read again");
        assert!(own.contains("resolute project show") && !own.contains("owns the file") && !own.contains("checks the disk"), "a refusal that already names its repair was given a second one: {own}");
        let sized = a_file_read_refusal(path, &std::io::Error::new(std::io::ErrorKind::InvalidData, "it exceeds the 64 byte limit for a record file, so it was not read. No records were discarded. The owner must keep it smaller"), "the project is read again");
        assert!(sized.contains("No records were discarded") && !sized.contains("damaged") && !sized.contains("backup"), "a size refusal was told to restore a backup: {sized}");
        let other = a_file_read_refusal(path, &std::io::Error::from_raw_os_error(libc::EIO), "the project is read again");
        assert!(other.contains("checks the disk"), "{other}");
    }

    #[test]
    fn a_board_refused_for_its_log_still_says_a_definition_that_does_not_load() {
        let base = crate::storage::scratch::root().join(format!("refused-definition-{}", crate::session::live::new_id()));
        let (data, root) = (base.join("data"), base.join("project"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(root.join(".resolute")).unwrap();
        std::fs::write(log_file(&root), "0123456789\n").unwrap();
        let seal = Seal::of_key(b"a key for these tests that is long enough to seal with");
        let refused = |root: &Path| serve_action(&data, "board", root, &Map::new(), &seal, &Who::person("t"), &[], 0, 4).err().unwrap_or_default();
        let plain = refused(&root);
        std::fs::write(crate::reporting::project_file(&root), "[project\nname = ").unwrap();
        let both = refused(&root);
        let _ = std::fs::remove_dir_all(&base);
        assert!(plain.contains("resolute project show") && !plain.contains("Also:"), "control: a refusal with a sound definition gains a second sentence: {plain}");
        assert!(both.contains("resolute project show") && both.contains("Also:") && both.contains("project.toml does not load"), "a board refused for its log hides the broken definition: {both}");
    }

    #[test]
    fn a_log_this_account_cannot_open_names_its_owner_and_an_oversized_one_names_the_command() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::storage::scratch::root().join(format!("log-refusal-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("project-log.jsonl");
        std::fs::write(&log, "0123456789\n").unwrap();
        let seal = Seal::of_key(b"a key for these tests that is long enough to seal with");
        let big = read_log_path(&log, &seal, 4).err().unwrap_or_default();
        assert!(big.contains("resolute project show") && !big.contains("owns the file"), "{big}");
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o000)).unwrap();
        let ignores_modes = std::fs::File::open(&log).is_ok();
        let said = read_log_path(&log, &seal, crate::storage::atomic::MOST_RECORD_FILE_BYTES).err().unwrap_or_default();
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o600)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        if ignores_modes {
            eprintln!("stood down: this account reads a mode-000 file, so a permission refusal cannot be made here");
            return;
        }
        assert!(said.contains("account that owns the file") && said.contains("ls -l"), "{said}");
    }
}

#[cfg(test)]
mod coordinator_release_gates {
    use super::*;
    use std::path::PathBuf;

    struct Home { root: PathBuf, data: PathBuf, work: PathBuf }
    impl Home {
        fn new() -> Self {
            let root = crate::storage::scratch::root().join(crate::session::live::new_id());
            let data = root.join("data");
            let work = root.join("work");
            std::fs::create_dir_all(&work).unwrap();
            create_project(&data, &root, None, Some(work.to_str().unwrap()), Template::Plain).unwrap();
            set_coordinator(&data, &work, "s_current").unwrap();
            assert_eq!(the_coordinator_recorded(&data, &work).unwrap().as_deref(), Some("s_current"));
            Self { root, data, work }
        }
    }
    impl Drop for Home { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.root); } }

    #[test]
    fn coordinator_release_removed_id_has_no_coordinator() {
        let home = Home::new();
        identity::stands(&home.data, &home.work, identity::Status::Removed).unwrap();
        assert_eq!(the_coordinator_recorded(&home.data, &home.work).unwrap(), None, "removed id retained its coordinator");
    }

    #[test]
    fn coordinator_release_replaced_folder_has_no_coordinator() {
        let home = Home::new();
        std::fs::rename(&home.work, home.root.join("original")).unwrap();
        std::fs::create_dir(&home.work).unwrap();
        assert!(identity::id_of(&home.data, &home.work).unwrap().is_none());
        assert_eq!(the_coordinator_recorded(&home.data, &home.work).unwrap(), None, "replacement folder inherited the coordinator");
        let why = set_coordinator(&home.data, &home.work, "s_replacement").unwrap_err();
        assert!(why.contains("The operator") && why.contains("New project"), "the assignment refusal did not name the operator's project action: {why}");
        let fresh = identity::listed_as(&home.data, &home.work).unwrap();
        assert_eq!(identity::id_of(&home.data, &home.work).unwrap(), Some(fresh));
        assert_eq!(the_coordinator_recorded(&home.data, &home.work).unwrap(), None);
    }

    #[test]
    fn coordinator_release_memory_bookkeeping_does_not_block_project_removal() {
        let home = Home::new();
        std::fs::write(home.data.join("project-memory-migration.json"), "broken memory bookkeeping").unwrap();
        let result = remove_project(&home.data, &home.work, &|_| Vec::new());
        assert!(result.is_ok(), "new bookkeeping blocked project removal: {result:?}");
        assert_eq!(identity::project_held_at(&home.data, &home.work).unwrap().unwrap().1, identity::Status::Removed);
        create_project(&home.data, &home.root, None, Some(home.work.to_str().unwrap()), Template::Plain).unwrap();
    }

    #[test]
    fn coordinator_release_claim_bookkeeping_does_not_block_project_removal() {
        let home = Home::new();
        std::fs::write(home.data.join("coordinator-project-claims.json"), "broken coordinator bookkeeping").unwrap();
        let result = remove_project(&home.data, &home.work, &|_| Vec::new());
        assert!(result.is_ok(), "coordinator bookkeeping blocked project removal: {result:?}");
        create_project(&home.data, &home.root, None, Some(home.work.to_str().unwrap()), Template::Plain).unwrap();
        assert!(the_coordinator_recorded(&home.data, &home.work).is_err());
    }

    #[test]
    fn coordinator_release_removal_clears_a_legacy_row_before_first_capture() {
        let home = Home::new();
        let other = home.root.join("other");
        std::fs::create_dir(&other).unwrap();
        let _ = std::fs::remove_file(home.data.join("coordinator-project-claims.json"));
        let path = home.data.join(COORDINATORS_FILE);
        std::fs::write(&path, serde_json::json!({(home.work.to_str().unwrap()):"s_legacy",(other.to_str().unwrap()):"s_foreign"}).to_string()).unwrap();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap()[home.work.to_str().unwrap()], "s_legacy");
        remove_project(&home.data, &home.work, &|_| Vec::new()).unwrap();
        let held: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(held.get(home.work.to_str().unwrap()).is_none(), "removal retained its uncaptured legacy coordinator row: {held}");
        assert_eq!(held[other.to_str().unwrap()], "s_foreign", "removal erased an unowned foreign row");
        create_project(&home.data, &home.root, None, Some(home.work.to_str().unwrap()), Template::Plain).unwrap();
        assert_eq!(the_coordinator_recorded(&home.data, &home.work).unwrap(), None, "making the project again resurrected its removed coordinator");
    }

    #[test]
    fn coordinator_release_duplicate_folder_uses_its_current_owner() {
        let home = Home::new();
        let old = identity::id_of(&home.data, &home.work).unwrap().unwrap();
        let original = home.root.join("original");
        std::fs::rename(&home.work, &original).unwrap();
        std::fs::create_dir(&home.work).unwrap();
        let fresh = identity::listed_as(&home.data, &home.work).unwrap();
        assert_ne!(fresh, old);
        let _ = std::fs::remove_file(home.data.join("coordinator-project-claims.json"));
        let path = home.data.join(COORDINATORS_FILE);
        std::fs::write(&path, serde_json::json!({(home.work.to_str().unwrap()):"s_legacy"}).to_string()).unwrap();
        identity::stands(&home.data, &home.work, identity::Status::Closed).unwrap();
        assert_eq!(the_coordinator_recorded(&home.data, &home.work).unwrap().as_deref(), Some("s_legacy"), "the still-owned duplicate folder did not receive its legacy coordinator");
        assert_eq!(the_coordinator_recorded(&home.data, &original).unwrap(), None);
        drop(coordinators_held(&home.data).unwrap());
        let held: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(held[fresh.id_text()], "s_legacy");
        assert!(held.get(old.id_text()).is_none(), "the replaced folder's old id acquired the coordinator");
        assert!(held.get(home.work.to_str().unwrap()).is_none());
    }

    #[test]
    fn coordinator_release_a_folder_without_an_owner_preserves_the_legacy_row() {
        let home = Home::new();
        std::fs::rename(&home.work, home.root.join("original")).unwrap();
        std::fs::create_dir(&home.work).unwrap();
        assert!(identity::id_of(&home.data, &home.work).unwrap().is_none());
        let _ = std::fs::remove_file(home.data.join("coordinator-project-claims.json"));
        let path = home.data.join(COORDINATORS_FILE);
        let legacy = serde_json::json!({(home.work.to_str().unwrap()):"s_legacy"}).to_string();
        std::fs::write(&path, &legacy).unwrap();
        let other = home.root.join("other");
        std::fs::create_dir(&other).unwrap();
        identity::listed_as(&home.data, &other).unwrap();
        assert_eq!(the_coordinator_recorded(&home.data, &home.work).unwrap(), None, "an unowned replacement retained a legacy coordinator");
        assert_eq!(the_coordinator_recorded(&home.data, &other).unwrap(), None);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), legacy, "an unowned coordinator row was moved or discarded");
    }

    #[test]
    fn coordinator_release_an_empty_list_writes_no_coordinator_bookkeeping() {
        let root = crate::storage::scratch::root().join(format!("coordinator-empty-{}", crate::session::live::new_id()));
        identity::notes_from_giving_ids(&root).unwrap();
        assert!(root.join("projects.json").exists());
        let files = [root.join("coordinator-project-claims.json"), root.join(crate::storage::lock::lock_name_of("coordinator-project-claims.json"))];
        let absent = files.iter().all(|path| !path.exists());
        std::fs::remove_dir_all(&root).unwrap();
        assert!(absent, "listing without any coordinator wrote coordinator ownership bookkeeping");
    }

    #[test]
    fn coordinator_release_display_reads_take_neither_coordinator_nor_claim_lock() {
        let home = Home::new();
        set_coordinator(&home.data, &home.work, "s_current").unwrap();
        let record = std::fs::read(home.data.join(COORDINATORS_FILE)).unwrap();
        let claims = std::fs::read(home.data.join("coordinator-project-claims.json")).unwrap();
        let coordinator_lock = crate::storage::lock::exclusive(&home.data.join(COORDINATORS_FILE));
        let claims_lock = crate::storage::lock::exclusive(&home.data.join("coordinator-project-claims.json"));
        assert!(coordinator_lock.was_taken() && claims_lock.was_taken());
        crate::storage::lock::LOCK_WAIT_IN_THIS_TEST.with(|wait| wait.set(Some(std::time::Duration::from_millis(20))));
        let recorded = the_coordinator_recorded(&home.data, &home.work);
        let display = coordinator_of(&home.data, &home.work);
        crate::storage::lock::LOCK_WAIT_IN_THIS_TEST.with(|wait| wait.set(None));
        drop(claims_lock);
        drop(coordinator_lock);
        assert_eq!(recorded, Ok(Some("s_current".into())), "a display read waited for a writer's lock");
        assert_eq!(display.as_deref(), Some("s_current"));
        assert_eq!(std::fs::read(home.data.join(COORDINATORS_FILE)).unwrap(), record);
        assert_eq!(std::fs::read(home.data.join("coordinator-project-claims.json")).unwrap(), claims);
    }

    #[test]
    fn coordinator_release_removal_by_id_clears_the_record_before_reactivation() {
        let home = Home::new();
        let id = identity::id_of(&home.data, &home.work).unwrap().unwrap();
        let original = home.root.join("original");
        std::fs::rename(&home.work, &original).unwrap();
        std::fs::create_dir(&home.work).unwrap();
        crate::daemon::credentials::set_the_password(&home.data, "a long enough passphrase").unwrap();
        identity::dropped_by_id(&home.data, &id, "a long enough passphrase").unwrap();
        let held: serde_json::Value = serde_json::from_slice(&std::fs::read(home.data.join(COORDINATORS_FILE)).unwrap()).unwrap();
        assert!(held.get(id.id_text()).is_none(), "removal by id retained its coordinator row");
        std::fs::remove_dir(&home.work).unwrap();
        std::fs::rename(&original, &home.work).unwrap();
        assert_eq!(identity::listed_as(&home.data, &home.work).unwrap(), id);
        assert_eq!(the_coordinator_recorded(&home.data, &home.work).unwrap(), None, "reactivation revived a removed coordinator");
    }

    #[test]
    fn coordinator_release_a_legacy_display_read_preserves_both_files() {
        let home = Home::new();
        set_coordinator(&home.data, &home.work, "s_current").unwrap();
        std::fs::remove_file(home.data.join("coordinator-project-claims.json")).unwrap();
        let record = serde_json::json!({(home.work.to_str().unwrap()): "s_legacy"}).to_string();
        std::fs::write(home.data.join(COORDINATORS_FILE), &record).unwrap();
        identity::stands(&home.data, &home.work, identity::Status::Project).unwrap();
        let claims = std::fs::read(home.data.join("coordinator-project-claims.json")).unwrap();
        assert_eq!(the_coordinator_recorded(&home.data, &home.work).unwrap().as_deref(), Some("s_legacy"));
        assert_eq!(std::fs::read_to_string(home.data.join(COORDINATORS_FILE)).unwrap(), record, "display migrated a legacy row");
        assert_eq!(std::fs::read(home.data.join("coordinator-project-claims.json")).unwrap(), claims);
    }

    #[test]
    fn coordinator_release_removal_by_id_clears_its_captured_legacy_row() {
        let home = Home::new();
        set_coordinator(&home.data, &home.work, "s_current").unwrap();
        std::fs::remove_file(home.data.join("coordinator-project-claims.json")).unwrap();
        let row = home.work.display().to_string();
        std::fs::write(home.data.join(COORDINATORS_FILE), serde_json::json!({(&row): "s_legacy"}).to_string()).unwrap();
        identity::stands(&home.data, &home.work, identity::Status::Project).unwrap();
        let id = identity::id_of(&home.data, &home.work).unwrap().unwrap();
        assert_eq!(the_coordinator_recorded(&home.data, &home.work).unwrap().as_deref(), Some("s_legacy"));
        std::fs::rename(&home.work, home.root.join("original")).unwrap();
        std::fs::create_dir(&home.work).unwrap();
        crate::daemon::credentials::set_the_password(&home.data, "a long enough passphrase").unwrap();
        identity::dropped_by_id(&home.data, &id, "a long enough passphrase").unwrap();
        let held: serde_json::Value = serde_json::from_slice(&std::fs::read(home.data.join(COORDINATORS_FILE)).unwrap()).unwrap();
        assert!(held.get(id.id_text()).is_none() && held.get(&row).is_none(), "removal by id retained its captured coordinator: {held}");
    }
}
