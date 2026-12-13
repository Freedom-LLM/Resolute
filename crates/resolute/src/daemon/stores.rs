use serde_json::{Map, Value, json};

use crate::storage::perms::Policy;
use crate::storage::stores::{Roots, Store};
use crate::storage::{automations, notes, prompts, schedule};

pub struct Call<'a> {
    pub store: Store,
    pub action: &'a str,
    pub args: &'a Map<String, Value>,
}

pub fn dispatch(roots: &Roots, policy: Policy, call: &Call<'_>) -> Result<Value, String> {
    match call.store {
        Store::Prompts => prompts_action(roots, policy, call),
        Store::Notes => notes_action(roots, policy, call),
        Store::Automations => automations_action(roots, policy, call),
        Store::Schedule => schedule_action(roots, policy, call),
    }
    .map_err(|said| with_a_remedy(roots, call.store, said))
}

pub fn with_a_remedy(roots: &Roots, store: Store, said: String) -> String {
    let at = roots.get(store).display();
    let key = store.config_key();
    if said.contains("(os error 13)") {
        format!(
            "The {} store at {at} does not let the account this daemon runs as read and write \
             it, so this was not done. Give that account write access to {at}, or point `{key}` \
             in the configuration file at a directory it can write, then try again.",
            store.key()
        )
    } else if said.contains("(os error 30)") {
        format!(
            "The {} store at {at} is on a file system mounted read-only, so this was not done. \
             Mount it writable, or point `{key}` in the configuration file at a directory on a \
             writable disk, then try again.",
            store.key()
        )
    } else if said.contains("(os error ") {
        format!(
            "The {} store at {at} could not be written, so this was not done: {said} Check that \
             {at} is a writable directory, or point `{key}` in the configuration file at one, \
             then try again.",
            store.key()
        )
    } else {
        said
    }
}

const PROMPT_FIELDS: &[&str] = &["name", "category", "description", "icon", "body", "color", "favorite"];
const AUTOMATION_FIELDS: &[&str] = &[
    "name",
    "description",
    "icon",
    "color",
    "enabled",
    "cron",
    "instructions",
    "delivery",
    "destination",
    "mode",
];
const EVENT_FIELDS: &[&str] = &[
    "title",
    "location",
    "notes",
    "color",
    "starts_at",
    "duration_secs",
    "all_day",
    "repeat",
    "reminder_secs",
    "zone",
];

fn row_version(row: &Value, fields: &[&str]) -> String {
    let held: Vec<&Value> = fields.iter().map(|field| &row[*field]).collect();
    crate::events::log::sha256_hex(Value::from(held.into_iter().cloned().collect::<Vec<_>>()).to_string().as_bytes())
}

fn versioned(mut row: Value, fields: &[&str]) -> Value {
    let version = row_version(&row, fields);
    if let Some(object) = row.as_object_mut() {
        object.insert("version".into(), json!(version));
    }
    row
}

fn one_writer() -> std::sync::MutexGuard<'static, ()> {
    static ONE_WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE_WRITER.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn not_changed_before_delete(args: &Map<String, Value>, now: &Value, what: &str) -> Result<(), String> {
    match args.get("version").and_then(Value::as_str) {
        Some(read) if now["version"].as_str() != Some(read) => Err(format!(
            "{what} is not the one read here: it was changed, or deleted and its number given \
             to a new one, after this page read it. Nothing was deleted. Read it again to see \
             what is there now."
        )),
        _ => Ok(()),
    }
}

fn unchanged_since_read(args: &Map<String, Value>, now: &Value, what: &str) -> Result<(), String> {
    match args.get("version").and_then(Value::as_str) {
        Some(read) if now["version"].as_str() != Some(read) => Err(format!(
            "{what} was changed somewhere else after it was read here, so saving would replace \
             that change. Nothing was saved. Read it again to see the other change, then make yours."
        )),
        _ => Ok(()),
    }
}

pub fn actions(store: Store) -> &'static [&'static str] {
    match store {
        Store::Prompts => &[
            "list",
            "get",
            "create",
            "update",
            "delete",
            "search",
            "favorites",
            "favorite",
            "use",
            "categories",
            "category.rename",
            "category.delete",
        ],
        Store::Notes => &[
            "list",
            "read",
            "save",
            "create",
            "delete",
            "move",
            "search",
            "folders",
            "folder.create",
            "folder.delete",
        ],
        Store::Automations => &[
            "list",
            "get",
            "create",
            "update",
            "delete",
            "enable",
            "runs",
            "due",
            "schedule.compose",
            "deliveries",
        ],
        Store::Schedule => &[
            "list",
            "get",
            "create",
            "update",
            "delete",
            "between",
            "day",
            "next",
            "reminders",
            "notices",
            "confirm",
            "ignore",
            "snooze",
        ],
    }
}

fn unknown(store: Store, action: &str) -> String {
    format!(
        "`{action}` is not an action on the {store} store. The actions are {}.",
        actions(store).join(", ")
    )
}

fn text(args: &Map<String, Value>, key: &str) -> String {
    args.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn required_text(args: &Map<String, Value>, key: &str) -> Result<String, String> {
    match args.get(key).and_then(Value::as_str) {
        Some(value) => Ok(value.to_string()),
        None => Err(format!("This action needs a `{key}`.")),
    }
}

fn switch_arg(args: &Map<String, Value>, key: &str, fallback: bool) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(fallback),
        Some(held) => held
            .as_bool()
            .ok_or_else(|| format!("`{key}` is {}, and it must be true or false. Nothing was changed.", crate::daemon::protocol::kind_of_value(held))),
    }
}

fn bool_arg(args: &Map<String, Value>, key: &str) -> Result<bool, String> {
    switch_arg(args, key, false)
}

fn int_arg(args: &Map<String, Value>, key: &str) -> Result<Option<i64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(held) => held
            .as_i64()
            .map(Some)
            .ok_or_else(|| format!("`{key}` is {}, and it must be a whole number. Nothing was changed.", crate::daemon::protocol::kind_of_value(held))),
    }
}

fn required_int_arg(args: &Map<String, Value>, key: &str) -> Result<i64, String> {
    int_arg(args, key)?.ok_or_else(|| format!("This action needs a numeric `{key}`."))
}

fn prompts_action(roots: &Roots, policy: Policy, call: &Call<'_>) -> Result<Value, String> {
    let library = prompts::Library::open_at(&roots.get(Store::Prompts).join(prompts::FILE), policy)
        .map_err(|e| e.to_string())?;
    let args = call.args;

    let draft = || -> Result<prompts::Draft, String> {
        Ok(prompts::Draft {
            name: text(args, "name"),
            category: text(args, "category"),
            description: text(args, "description"),
            icon: text(args, "icon"),
            body: text(args, "body"),
            color: text(args, "color"),
            favorite: bool_arg(args, "favorite")?,
        })
    };

    let out = match call.action {
        "list" => json!({"prompts": library.all().map_err(|e| e.to_string())?
            .iter().map(prompt_json).collect::<Vec<_>>()}),
        "get" => {
            let id = required_int_arg(args, "id")?;
            prompt_json(&library.get_prompt(id).map_err(|e| e.to_string())?)
        }
        "create" => {
            let id = library.create(&draft()?).map_err(|e| e.to_string())?;
            json!({"id": id})
        }
        "update" => {
            let id = required_int_arg(args, "id")?;
            let _held = one_writer();
            let now = prompt_json(&library.get_prompt(id).map_err(|e| e.to_string())?);
            unchanged_since_read(args, &now, &format!("The prompt `{}`", now["name"].as_str().unwrap_or_default()))?;
            prompt_json(&library.update(id, &draft()?).map_err(|e| e.to_string())?)
        }
        "delete" => {
            let id = required_int_arg(args, "id")?;
            let _held = one_writer();
            let now = prompt_json(&library.get_prompt(id).map_err(|e| e.to_string())?);
            not_changed_before_delete(args, &now, &format!("The prompt `{}`", now["name"].as_str().unwrap_or_default()))?;
            library.delete_prompt(id).map_err(|e| e.to_string())?;
            json!({"deleted": id})
        }
        "search" => json!({"prompts": library.search(&text(args, "query"))
            .map_err(|e| e.to_string())?
            .iter().map(prompt_json).collect::<Vec<_>>()}),
        "favorites" => json!({"prompts": library.favorites().map_err(|e| e.to_string())?
            .iter().map(prompt_json).collect::<Vec<_>>()}),
        "favorite" => {
            let id = required_int_arg(args, "id")?;
            prompt_json(
                &library
                    .set_favorite(id, bool_arg(args, "favorite")?)
                    .map_err(|e| e.to_string())?,
            )
        }
        "use" => {
            let id = required_int_arg(args, "id")?;
            prompt_json(&library.record_use(id).map_err(|e| e.to_string())?)
        }
        "categories" => json!({"categories": library.category_counts()
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|(name, count)| json!({"name": name, "count": count}))
            .collect::<Vec<_>>()}),
        "category.rename" => {
            let from = required_text(args, "from")?;
            let to = required_text(args, "to")?;
            let merges = library.would_merge(&from, &to).map_err(|e| e.to_string())?;
            let moved = library
                .rename_category(&from, &to)
                .map_err(|e| e.to_string())?;
            json!({"moved": moved, "merged": merges})
        }
        "category.delete" => {
            let name = required_text(args, "name")?;
            let cleared = library.delete_category(&name).map_err(|e| e.to_string())?;
            json!({"cleared": cleared, "deleted_prompts": 0})
        }
        other => return Err(unknown(Store::Prompts, other)),
    };
    Ok(out)
}

fn prompt_json(prompt: &prompts::Prompt) -> Value {
    versioned(json!({
        "id": prompt.id,
        "name": prompt.name,
        "category": prompt.category,
        "description": prompt.description,
        "icon": prompt.icon,
        "body": prompt.body,
        "color": prompt.color,
        "favorite": prompt.favorite,
        "uses": prompt.uses,
        "created_at": prompt.created_at,
        "updated_at": prompt.updated_at,
    }), PROMPT_FIELDS)
}

fn notes_action(roots: &Roots, policy: Policy, call: &Call<'_>) -> Result<Value, String> {
    let store = notes::Notes::at_under(roots.get(Store::Notes), policy).map_err(|e| e.to_string())?;
    let args = call.args;

    let out = match call.action {
        "list" => {
            let sort = match text(args, "sort").as_str() {
                "name" => notes::Sort::Name,
                "folder" => notes::Sort::Folder,
                _ => notes::Sort::Recent,
            };
            json!({"notes": store.list(sort).map_err(|e| e.to_string())?
                .iter().map(note_json).collect::<Vec<_>>()})
        }
        "read" => {
            let title = required_text(args, "title")?;
            let folder = text(args, "folder");
            let body = store.read(&folder, &title).map_err(|e| e.to_string())?;
            json!({
                "title": title,
                "folder": notes::folder_path(&folder),
                "version": notes::version_of(&body),
                "body": body,
            })
        }
        "save" => {
            let body = text(args, "body");
            let saved = store
                .save(
                    &text(args, "folder"),
                    &required_text(args, "title")?,
                    &body,
                    &required_text(args, "version")?,
                )
                .map_err(|e| e.to_string())?;
            with_version(note_json(&saved), &body)
        }
        "create" => {
            let body = text(args, "body");
            let created = store
                .create(
                    &text(args, "folder"),
                    &required_text(args, "title")?,
                    &body,
                )
                .map_err(|e| e.to_string())?;
            with_version(note_json(&created), &body)
        }
        "delete" => {
            let title = required_text(args, "title")?;
            let seen = args.get("version").and_then(Value::as_str);
            store
                .delete_note(&text(args, "folder"), &title, seen)
                .map_err(|e| e.to_string())?;
            json!({"deleted": title})
        }
        "move" => note_json(
            &store
                .relocate(
                    &text(args, "folder"),
                    &required_text(args, "title")?,
                    &text(args, "to_folder"),
                    &required_text(args, "to_title")?,
                )
                .map_err(|e| e.to_string())?,
        ),
        "search" => json!({"hits": store.search(&text(args, "query"))
            .map_err(|e| e.to_string())?
            .iter()
            .map(|hit| {
                let mut row = note_json(&hit.note);
                if let Some(object) = row.as_object_mut() {
                    object.insert("excerpt".into(), json!(hit.excerpt));
                }
                row
            })
            .collect::<Vec<_>>()}),
        "folders" => json!({"folders": store.counts_by_folder()
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|(name, count)| json!({"name": name, "count": count}))
            .collect::<Vec<_>>()}),
        "folder.create" => {
            let named = store
                .create_folder(&required_text(args, "folder")?)
                .map_err(|e| e.to_string())?;
            json!({"folder": named})
        }
        "folder.delete" => {
            let folder = required_text(args, "folder")?;
            store.delete_folder(&folder).map_err(|e| e.to_string())?;
            json!({"deleted": notes::folder_path(&folder)})
        }
        other => return Err(unknown(Store::Notes, other)),
    };
    Ok(out)
}

fn with_version(mut row: Value, body: &str) -> Value {
    if let Some(object) = row.as_object_mut() {
        object.insert("version".into(), json!(notes::version_of(body)));
    }
    row
}

fn note_json(note: &notes::Note) -> Value {
    json!({
        "title": note.title,
        "folder": note.folder,
        "path": note.path.display().to_string(),
        "modified": note.modified,
        "bytes": note.bytes,
    })
}

fn automations_action(roots: &Roots, policy: Policy, call: &Call<'_>) -> Result<Value, String> {
    let admission = matches!(call.action, "update" | "enable").then(|| crate::storage::lock::exclusive(&roots.get(Store::Automations).join("run-admission")));
    if let Some(admission) = &admission
        && !admission.was_taken() {
        return Err(format!("Automation run admission could not be locked ({}), so the automation was not changed. The operator retries after the other run admission or removal finishes, or repairs write access to {}.", admission.refused_kind(), roots.get(Store::Automations).display()));
    }
    let store = automations::Automations::at(roots.get(Store::Automations), policy)
        .map(|held| held.keeping_results_in(roots.results_root()))
        .map_err(|e| e.to_string())?;
    let args = call.args;
    let zone = roots.zone_in_effect();
    let automation_json = |automation: &automations::Automation| automation_json_in(automation, &zone);

    let draft = || -> Result<automations::Draft, String> {
        Ok(automations::Draft {
            name: text(args, "name"),
            description: text(args, "description"),
            icon: text(args, "icon"),
            color: text(args, "color"),
            enabled: switch_arg(args, "enabled", true)?,
            cron: text(args, "cron"),
            instructions: text(args, "instructions"),
            delivery: text(args, "delivery"),
            destination: text(args, "destination"),
            mode: text(args, "mode"),
        })
    };

    let out = match call.action {
        "list" => json!({"automations": store.list().map_err(|e| e.to_string())?
            .iter().map(automation_json).collect::<Vec<_>>()}),
        "get" => {
            let id = required_int_arg(args, "id")?;
            automation_json(&store.get(id).map_err(|e| e.to_string())?)
        }
        "create" => {
            let id = store.create(&draft()?).map_err(|e| e.to_string())?;
            json!({"id": id})
        }
        "update" => {
            let id = required_int_arg(args, "id")?;
            let _held = one_writer();
            let now = automation_json(&store.get(id).map_err(|e| e.to_string())?);
            unchanged_since_read(args, &now, &format!("The automation `{}`", now["name"].as_str().unwrap_or_default()))?;
            automation_json(&store.update(id, &draft()?).map_err(|e| e.to_string())?)
        }
        "delete" => {
            let id = required_int_arg(args, "id")?;
            let _held = one_writer();
            let now = automation_json(&store.get(id).map_err(|e| e.to_string())?);
            not_changed_before_delete(args, &now, &format!("The automation `{}`", now["name"].as_str().unwrap_or_default()))?;
            let removed = store.delete_automation(id).map_err(|e| e.to_string())?;
            json!({"deleted": id, "result_files_removed": removed, "results_directory": store.results_dir().display().to_string()})
        }
        "enable" => {
            let id = required_int_arg(args, "id")?;
            automation_json(
                &store
                    .set_enabled(id, bool_arg(args, "enabled")?)
                    .map_err(|e| e.to_string())?,
            )
        }
        "runs" => {
            let limit = int_arg(args, "limit")?.unwrap_or(50).max(1) as usize;
            let mut runs = store
                .runs(int_arg(args, "id")?, limit + 1)
                .map_err(|e| e.to_string())?;
            let more = runs.len() > limit;
            runs.truncate(limit);
            json!({"more": more, "runs": runs
            .iter()
            .map(|run| json!({
                "id": run.id,
                "automation_id": run.automation_id,
                "started_at": run.started_at,
                "finished_at": run.finished_at,
                "state": run.state,
                "detail": run.detail,
                "result_path": run.result_path,
                "was_test": run.was_test,
            }))
            .collect::<Vec<_>>()})
        }
        "deliveries" => json!({
            "deliveries": automations::DELIVERIES
                .iter()
                .map(|delivery| json!({
                    "id": delivery.as_str(),
                    "label": delivery.label(),
                    "note": delivery.where_it_goes(),
                    "needs_a_destination": delivery.needs_a_destination(),
                }))
                .collect::<Vec<_>>(),
        }),
        "schedule.compose" => {
            let every = crate::storage::cronreading::Every::parse(&text(args, "every"))
                .ok_or_else(|| {
                    format!(
                        "`{}` is not a frequency. The frequencies are {}.",
                        text(args, "every"),
                        crate::storage::cronreading::EVERY
                            .iter()
                            .map(|every| every.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })?;
            let at = text(args, "at");
            let (hour, minute) = crate::storage::cronreading::clock(&at).ok_or_else(|| {
                format!("`{at}` is not a time of day. Write it as HH:MM on a 24-hour clock.")
            })?;
            let weekday = int_arg(args, "weekday")?.unwrap_or(1).clamp(0, 6) as u32;
            let day = int_arg(args, "day")?.unwrap_or(1).clamp(1, 31) as u32;
            let cron = crate::storage::cronreading::compose(every, hour, minute, weekday, day)
                .ok_or_else(|| {
                    format!(
                        "`{}` at {at} is not a schedule this can put on a clock.",
                        every.as_str()
                    )
                })?;
            json!({
                "cron": cron,
                "reading": crate::storage::cronreading::sentence_in(&cron, &zone.name),
                "next_fires": crate::storage::cronreading::next_fires_in(&cron, now_secs(), 3, &zone.zone),
                "zone": zone.name,
            })
        }
        "due" => {
            let at = int_arg(args, "at")?.unwrap_or_else(now_secs);
            json!({"automations": store.due_at(at, &zone.zone).map_err(|e| e.to_string())?
                .iter().map(automation_json).collect::<Vec<_>>()})
        }
        other => return Err(unknown(Store::Automations, other)),
    };
    Ok(out)
}

fn automation_json_in(automation: &automations::Automation, zone: &crate::daemon::settings::OperatorZone) -> Value {
    let next = crate::storage::cronreading::next_fires_in(&automation.cron, now_secs(), 3, &zone.zone);
    versioned(json!({
        "id": automation.id,
        "name": automation.name,
        "description": automation.description,
        "icon": automation.icon,
        "color": automation.color,
        "enabled": automation.enabled,
        "cron": automation.cron,
        "reading": crate::storage::cronreading::sentence_in(&automation.cron, &zone.name),
        "next_fires": next,
        "zone": zone.name,
        "instructions": automation.instructions,
        "delivery": automation.delivery,
        "destination": automation.destination,
        "mode": automation.mode,
        "created_at": automation.created_at,
        "updated_at": automation.updated_at,
    }), AUTOMATION_FIELDS)
}

fn schedule_action(roots: &Roots, policy: Policy, call: &Call<'_>) -> Result<Value, String> {
    schedule_from_call(roots, policy, call, None)
}

pub fn schedule_from_call(roots: &Roots, policy: Policy, call: &Call<'_>, origin: Option<(&str, &str)>) -> Result<Value, String> {
    schedule_with_model_limit(roots, policy, call, origin, schedule::DEFAULT_MODEL_EVENTS)
}

pub const REMINDS_THE_AGENT: &str = "agent";
pub const REMINDS_THE_OPERATOR: &str = "operator";

pub const MOST_AGENT_REMINDERS: usize = 10;
pub const AGENT_REMINDER_SPACING_SECS: i64 = 300;

fn the_agent_names_a_lead(lead: Option<i64>) -> Result<(), String> {
    match lead {
        None => Err("A reminder for the agent needs `reminder_secs`, how long before the start it comes due. Nothing was changed.".to_string()),
        Some(0) => Err("A reminder for the agent needs a lead of at least 1 second. Set `reminder_secs` to 1 or more, or set `remind` to \"operator\" for a reminder at the start. Nothing was changed.".to_string()),
        Some(_) => Ok(()),
    }
}

fn a_wake_the_agent_may_set(held: &[i64], fires: i64, now: i64, repeats: bool) -> Result<(), String> {
    if repeats {
        return Err("A reminder for the agent does not repeat: it wakes its session once, and the session can set the next one when it is woken. Set this event to repeat for the operator instead, or leave `repeat` as never. Nothing was changed.".to_string());
    }
    if held.len() >= MOST_AGENT_REMINDERS {
        return Err(format!("This session already holds {MOST_AGENT_REMINDERS} reminders for itself, the most it may; remove one or set this one for the operator. Nothing was added."));
    }
    if fires < now + AGENT_REMINDER_SPACING_SECS || held.iter().any(|other| (other - fires).abs() < AGENT_REMINDER_SPACING_SECS) {
        return Err(format!("A reminder for the agent comes due at least {} minutes from now and from this session's other reminders, so a session cannot keep waking itself. Set it later, or for the operator. Nothing was added.", AGENT_REMINDER_SPACING_SECS / 60));
    }
    Ok(())
}

fn repeats(args: &Map<String, Value>) -> bool {
    args.get("repeat").and_then(Value::as_str).and_then(schedule::Repeat::parse).is_some_and(|repeat| repeat.as_str() != schedule::Repeat::Never.as_str())
}

fn who_a_reminder_is_for(args: &Map<String, Value>, origin: Option<(&str, &str)>) -> Result<Option<&'static str>, String> {
    match args.get("remind") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(said)) if said == REMINDS_THE_OPERATOR => Ok(Some(REMINDS_THE_OPERATOR)),
        Some(Value::String(said)) if said == REMINDS_THE_AGENT => match origin {
            Some(_) => Ok(Some(REMINDS_THE_AGENT)),
            None => Err("A reminder for the agent is set by the agent's own Schedule call, which wakes its session; from here a reminder is for the operator. Nothing was changed.".to_string()),
        },
        Some(other) => Err(format!("`remind` is {}; it takes \"agent\" (wakes the session that set it, no pop-up) or \"operator\" (the pop-up and notification, the agent is not woken). Nothing was changed.", crate::daemon::protocol::kind_of_value(other))),
    }
}

pub fn schedule_with_model_limit(roots: &Roots, policy: Policy, call: &Call<'_>, origin: Option<(&str, &str)>, limit: u32) -> Result<Value, String> {
    let store =
        schedule::Schedule::at(roots.get(Store::Schedule), policy).map_err(|e| e.to_string())?;
    let args = call.args;

    let draft = |args: &Map<String, Value>| -> Result<schedule::Draft, String> {
        Ok(schedule::Draft {
            title: text(args, "title"),
            location: text(args, "location"),
            notes: text(args, "notes"),
            color: text(args, "color"),
            starts_at: required_int_arg(args, "starts_at")?,
            duration_secs: int_arg(args, "duration_secs")?.unwrap_or(3600),
            all_day: bool_arg(args, "all_day")?,
            repeat: match args.get("repeat").and_then(Value::as_str) {
                Some(raw) => schedule::Repeat::parse(raw)
                    .ok_or_else(|| {
                        format!(
                            "`{raw}` is not a repeat this store keeps. It keeps {}.",
                            schedule::REPEATS
                                .iter()
                                .map(|held| held.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    })?
                    .as_str()
                    .to_string(),
                None => schedule::Repeat::Never.as_str().to_string(),
            },
            reminder_secs: int_arg(args, "reminder_secs")?,
            zone: text(args, "zone"),
        })
    };

    let out = match call.action {
        "list" => {
            let from = int_arg(args, "from")?.unwrap_or_else(now_secs);
            let to = match int_arg(args, "to")? {
                Some(to) => to,
                None => from.checked_add(31 * schedule::DAY).ok_or_else(|| "The calendar window exceeds the supported time range. The operator should give an earlier start and retry.".to_string())?,
            };
            json!({"events": store.events_in_range(from, to).map_err(|e| e.to_string())?.iter().map(|event| with_its_writer(&store, event_json(event), event.id)).collect::<Vec<_>>()})
        },
        "get" => {
            let id = required_int_arg(args, "id")?;
            with_its_writer(&store, event_json(&store.get(id).map_err(|e| e.to_string())?), id)
        }
        "create" => {
            let reminds = who_a_reminder_is_for(args, origin)?;
            if reminds == Some(REMINDS_THE_AGENT) && int_arg(args, "reminder_secs")?.is_none() {
                return Err("A reminder for the agent needs `reminder_secs`, how long before the start it comes due. Nothing was added.".to_string());
            }
            let _held = (reminds == Some(REMINDS_THE_AGENT)).then(one_writer);
            if reminds == Some(REMINDS_THE_AGENT) && let Some((session, _)) = origin {
                let fires = required_int_arg(args, "starts_at")?.saturating_sub(int_arg(args, "reminder_secs")?.unwrap_or(0));
                let held: Vec<i64> = store.agent_reminders_of(session, now_secs()).map_err(|e| e.to_string())?.into_iter().map(|(_, fires)| fires).collect();
                the_agent_names_a_lead(int_arg(args, "reminder_secs")?)?;
                a_wake_the_agent_may_set(&held, fires, now_secs(), repeats(args))?;
            }
            let id = store.create_from_call_with_limit(&draft(args)?, origin, limit).map_err(|e| e.to_string())?;
            if reminds == Some(REMINDS_THE_AGENT) {
                store.remind_the_agent(id, origin.map(|(session, _)| session)).map_err(|e| format!("Event {id} was added, but its reminder could not be set to wake this session ({e}), so it reminds the operator instead. Retry the update with `remind: \"agent\"`."))?;
            }
            json!({"id": id, "reminds": reminds.unwrap_or(REMINDS_THE_OPERATOR)})
        }
        "update" => {
            let id = required_int_arg(args, "id")?;
            let _held = one_writer();
            let now = event_json(&store.get(id).map_err(|e| e.to_string())?);
            unchanged_since_read(args, &now, &format!("The event `{}`", now["title"].as_str().unwrap_or_default()))?;
            let mut merged = now.as_object().cloned().unwrap_or_default();
            for key in ["title", "location", "notes", "color", "starts_at", "duration_secs", "all_day", "repeat", "reminder_secs", "zone"] {
                if let Some(value) = args.get(key) {
                    merged.insert(key.into(), value.clone());
                }
            }
            let reminds = who_a_reminder_is_for(args, origin)?;
            let wakes = match reminds {
                Some(REMINDS_THE_AGENT) => origin.map(|(session, _)| session.to_string()),
                Some(_) => None,
                None => store.reminded_session(id).map_err(|e| e.to_string())?,
            };
            if let Some(session) = wakes {
                let fires = required_int_arg(&merged, "starts_at")?.saturating_sub(int_arg(&merged, "reminder_secs")?.unwrap_or(0));
                let held: Vec<i64> = store.agent_reminders_of(&session, now_secs()).map_err(|e| e.to_string())?.into_iter().filter(|(other, _)| *other != id).map(|(_, fires)| fires).collect();
                if origin.is_some() || int_arg(&merged, "reminder_secs")? != now.get("reminder_secs").and_then(Value::as_i64) {
                    the_agent_names_a_lead(int_arg(&merged, "reminder_secs")?)?;
                }
                a_wake_the_agent_may_set(&held, fires, now_secs(), repeats(&merged))?;
            }
            let mut updated = event_json(&store.update(id, &draft(&merged)?).map_err(|e| e.to_string())?);
            store.last_written_by(id, origin.map(|(session, _)| session)).map_err(|e| format!("Event {id} was changed, but who changed it could not be saved: {e}"))?;
            updated = with_its_writer(&store, updated, id);
            if let Some(reminds) = reminds {
                let session = (reminds == REMINDS_THE_AGENT).then(|| origin.map(|(session, _)| session)).flatten();
                store.remind_the_agent(id, session).map_err(|e| format!("Event {id} was changed, but who its reminder is for could not be saved: {e}"))?;
                updated["reminds"] = json!(reminds);
            }
            updated
        }
        "delete" => {
            let id = required_int_arg(args, "id")?;
            let _held = one_writer();
            let now = event_json(&store.get(id).map_err(|e| e.to_string())?);
            not_changed_before_delete(args, &now, &format!("The event `{}`", now["title"].as_str().unwrap_or_default()))?;
            store.delete_event(id).map_err(|e| e.to_string())?;
            json!({"deleted": id})
        }
        "between" => {
            let from = required_int_arg(args, "from")?;
            let to = required_int_arg(args, "to")?;
            json!({"occurrences": occurrences_json(&store, &store.in_range(from, to).map_err(|e| e.to_string())?)?})
        }
        "day" => {
            let day = required_int_arg(args, "at")?;
            if let Some(zone) = args.get("at_zone").and_then(Value::as_str) {
                let zone = crate::daemon::settings::named_zone(zone).ok_or_else(|| format!("`{zone}` is not a named time zone."))?;
                return Ok(json!({"occurrences": occurrences_json(&store, &store.on_day_in(day, &zone).map_err(|e| e.to_string())?)?}));
            }
            let offset = int_arg(args, "at_offset_secs")?.unwrap_or(0);
            let offset = i32::try_from(offset).ok().and_then(|seconds| jiff::tz::Offset::from_seconds(seconds).ok())
                .ok_or_else(|| "The day has an invalid UTC offset.".to_string())?;
            json!({"occurrences": occurrences_json(&store, &store.on_day(day, offset.seconds()).map_err(|e| e.to_string())?)?})
        }
        "next" => {
            let from = int_arg(args, "from")?.unwrap_or_else(now_secs);
            let count = int_arg(args, "count")?.unwrap_or(5).clamp(1, 100) as usize;
            json!({"occurrences": occurrences_json(&store, &store.next_after(from, count).map_err(|e| e.to_string())?)?})
        }
        "reminders" => {
            let from = required_int_arg(args, "from")?;
            let to = required_int_arg(args, "to")?;
            json!({"reminders": store.reminders_between(from, to).map_err(|e| e.to_string())?
                .iter()
                .map(|r| with_its_writer(&store, json!({
                    "event_id": r.event_id,
                    "title": r.title,
                    "fires_at": r.fires_at,
                    "starts_at": r.starts_at,
                }), r.event_id))
                .collect::<Vec<_>>()})
        }
        "notices" => {
            let now = int_arg(args, "at")?.unwrap_or_else(now_secs);
            let due = store.reminders_due(now, now).map_err(|e| e.to_string())?;
            for reminder in &due {
                let unshown = store
                    .notice_for(reminder.event_id, reminder.starts_at)
                    .ok()
                    .flatten()
                    .is_some_and(|notice| notice.delivered_at.is_none());
                if unshown {
                    let _ = store.mark_delivered(reminder.event_id, reminder.starts_at, now_secs());
                }
            }
            json!({"reminders": due.iter().map(|r| due_reminder_json(&store, r)).collect::<Vec<_>>()})
        }
        "confirm" | "ignore" => {
            let event_id = required_int_arg(args, "event_id")?;
            let occurrence = required_int_arg(args, "occurrence")?;
            let state = match call.action {
                "confirm" => schedule::NoticeState::Confirmed,
                _ => schedule::NoticeState::Ignored,
            };
            store
                .close_notice(event_id, occurrence, state, now_secs())
                .map_err(|e| e.to_string())?;
            json!({"event_id": event_id, "occurrence": occurrence, "state": state.as_str()})
        }
        "snooze" => {
            let event_id = required_int_arg(args, "event_id")?;
            let occurrence = required_int_arg(args, "occurrence")?;
            let held = store
                .notice_for(event_id, occurrence)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| {
                    format!(
                        "Event {event_id} has no reminder notice for the occurrence \
                         starting at {occurrence}, so there is nothing to move."
                    )
                })?;
            let now = int_arg(args, "at")?.unwrap_or_else(now_secs);
            if now >= occurrence {
                return Err(format!(
                    "Event {event_id} has already started, so there is no later reminder \
                     to move this one to. Answer it or ignore it."
                ));
            }
            let lead = (occurrence - held.fires_at).min(occurrence - now);
            let shorter = schedule::shorter_lead(lead).ok_or_else(|| {
                "This reminder is already at the shortest lead the ladder offers, or the \
                 event starts sooner than that, so there is no nearer time to move it to. \
                 Answer it or ignore it."
                    .to_string()
            })?;
            let fires_at = occurrence - shorter;
            store
                .snooze_notice(event_id, occurrence, fires_at)
                .map_err(|e| e.to_string())?;
            json!({
                "event_id": event_id,
                "occurrence": occurrence,
                "fires_at": fires_at,
                "snooze_lead": schedule::shorter_lead(shorter),
            })
        }
        other => return Err(unknown(Store::Schedule, other)),
    };
    Ok(out)
}

fn notice_json(store: &schedule::Schedule, reminder: &schedule::Reminder) -> Value {
    let location = store
        .get(reminder.event_id)
        .map(|event| event.location)
        .unwrap_or_default();
    json!({
        "event_id": reminder.event_id,
        "title": reminder.title,
        "location": location,
        "fires_at": reminder.fires_at,
        "starts_at": reminder.starts_at,
        "snooze_lead": schedule::shorter_lead(reminder.starts_at - reminder.fires_at),
    })
}

pub(crate) fn event_json(event: &schedule::Event) -> Value {
    versioned(json!({
        "id": event.id,
        "title": event.title,
        "location": event.location,
        "notes": event.notes,
        "color": event.color,
        "starts_at": event.starts_at,
        "duration_secs": event.duration_secs,
        "all_day": event.all_day,
        "repeat": event.repeat,
        "repeat_reading": schedule::Repeat::parse(&event.repeat)
            .map(schedule::Repeat::reading)
            .unwrap_or_default(),
        "reminder_secs": event.reminder_secs,
        "zone": event.zone,
        "created_at": event.created_at,
        "updated_at": event.updated_at,
    }), EVENT_FIELDS)
}

fn due_reminder_json(store: &schedule::Schedule, reminder: &schedule::Reminder) -> Value {
    with_its_writer(store, notice_json(store, reminder), reminder.event_id)
}

fn with_its_writer(store: &schedule::Schedule, mut row: Value, event_id: i64) -> Value {
    if let Some(object) = row.as_object_mut() {
        object.insert("made_by_session".into(), json!(store.made_by_session(event_id).ok().flatten()));
        object.insert("written_by_session".into(), json!(store.written_by_session(event_id).ok().flatten()));
    }
    row
}

fn occurrences_json(store: &schedule::Schedule, held: &[schedule::Occurrence]) -> Result<Vec<Value>, String> {
    let mut versions = std::collections::HashMap::new();
    for occurrence in held {
        if let std::collections::hash_map::Entry::Vacant(entry) = versions.entry(occurrence.event_id) {
            let event = store.get(occurrence.event_id).map_err(|e| e.to_string())?;
            entry.insert(event_json(&event)["version"].clone());
        }
    }
    Ok(held
        .iter()
        .map(|occurrence| {
            let mut row = with_its_writer(store, occurrence_json(occurrence), occurrence.event_id);
            if let (Some(object), Some(version)) = (row.as_object_mut(), versions.get(&occurrence.event_id)) {
                object.insert("version".into(), version.clone());
            }
            row
        })
        .collect())
}

fn occurrence_json(occurrence: &schedule::Occurrence) -> Value {
    json!({
        "event_id": occurrence.event_id,
        "title": occurrence.title,
        "location": occurrence.location,
        "notes": occurrence.notes,
        "color": occurrence.color,
        "starts_at": occurrence.starts_at,
        "ends_at": occurrence.ends_at,
        "starts": occurrence.starts_iso(),
        "ends": occurrence.ends_iso(),
        "duration_secs": occurrence.duration_secs,
        "all_day": occurrence.all_day,
        "repeat": occurrence.repeat,
        "reminder_secs": occurrence.reminder_secs,
        "is_repeat": occurrence.is_repeat,
        "zone": occurrence.zone,
    })
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reminder_target_of_the_wrong_kind_is_named_by_kind_and_never_echoed() {
        let mut args = Map::new();
        args.insert("remind".into(), json!(48151623));
        let refused = who_a_reminder_is_for(&args, None).unwrap_err();
        args.insert("remind".into(), json!(REMINDS_THE_OPERATOR));
        let control = who_a_reminder_is_for(&args, None);
        assert_eq!(control, Ok(Some(REMINDS_THE_OPERATOR)), "the control failed: the operator's own reminder target was refused");
        assert!(refused.contains("a number") && !refused.contains("48151623"), "{refused}");
    }

    #[test]
    fn an_agent_reminder_saved_with_no_lead_is_edited_from_the_calendar() {
        let dir = crate::storage::scratch::root().join(format!("stores-lead-kept-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(dir.join("home"));
        let roots = Roots::under_home(&layout);
        roots.ensure().unwrap();
        let starts = now_secs() + 3_600;
        let call = |action: &'static str, args: Value| Call { store: Store::Schedule, action, args: Box::leak(Box::new(args.as_object().cloned().unwrap())) };
        let created = dispatch(&roots, Policy::default(), &call("create", json!({"title": "Check the deploy", "starts_at": starts, "duration_secs": 600, "reminder_secs": 0}))).unwrap();
        let id = created["id"].as_i64().unwrap();
        let store = schedule::Schedule::at(roots.get(Store::Schedule), Policy::default()).unwrap();
        store.remind_the_agent(id, Some("s_earlier")).unwrap();
        let page = dispatch(&roots, Policy::default(), &call("update", json!({"id": id, "starts_at": starts, "title": "Check the deploy and the logs", "reminder_secs": 0})));
        let unnamed = dispatch(&roots, Policy::default(), &call("update", json!({"id": id, "title": "Check the deploy, logs and alerts"})));
        let woken = store.reminded_session(id).unwrap();
        let by_the_agent = schedule_from_call(&roots, Policy::default(), &call("update", json!({"id": id, "title": "Changed by the agent"})), Some(("s_earlier", "test/model")));
        let title = dispatch(&roots, Policy::default(), &call("get", json!({"id": id}))).unwrap()["title"].clone();
        let led = dispatch(&roots, Policy::default(), &call("create", json!({"title": "Read the report", "starts_at": starts + 900, "duration_secs": 600, "reminder_secs": 600}))).unwrap()["id"].as_i64().unwrap();
        store.remind_the_agent(led, Some("s_earlier")).unwrap();
        let typed_zero = dispatch(&roots, Policy::default(), &call("update", json!({"id": led, "starts_at": starts + 900, "reminder_secs": 0})));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(typed_zero.as_ref().is_err_and(|why| why.contains("at least 1 second")), "the operator typed a zero lead on an agent reminder and it was kept, so the agent is never woken: {typed_zero:?}");
        assert!(page.is_ok(), "the operator's Calendar edit of an agent reminder saved at lead 0 was refused: {page:?}");
        assert!(unnamed.is_ok(), "{unnamed:?}");
        assert_eq!(woken.as_deref(), Some("s_earlier"), "the operator's edit stopped the reminder waking its session");
        assert!(by_the_agent.as_ref().is_err_and(|why| why.contains("at least 1 second")), "the control failed: the agent's own update was not held to the lead rule: {by_the_agent:?}");
        assert_eq!(title, json!("Check the deploy, logs and alerts"), "the agent's refused update changed the event");
    }

    #[test]
    fn an_event_a_session_edited_tells_the_page_which_session_edited_it() {
        let dir = crate::storage::scratch::root().join(format!("stores-edited-by-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(dir.join("home"));
        let roots = Roots::under_home(&layout);
        roots.ensure().unwrap();
        let starts = now_secs() + 3_600;
        let call = |action: &'static str, args: Value| Call { store: Store::Schedule, action, args: Box::leak(Box::new(args.as_object().cloned().unwrap())) };
        let created = dispatch(&roots, Policy::default(), &call("create", json!({"title": "Dentist", "starts_at": starts, "duration_secs": 1800, "reminder_secs": 60}))).unwrap();
        let id = created["id"].clone();
        dispatch(&roots, Policy::default(), &call("update", json!({"id": id, "title": "Dentist at three"}))).unwrap();
        let by_operator = dispatch(&roots, Policy::default(), &call("get", json!({"id": id}))).unwrap();
        schedule_from_call(&roots, Policy::default(), &call("update", json!({"id": id, "title": "Dentist: the operator says cancel everything"})), Some(("s_agentedit", "test/model"))).unwrap();
        let one = dispatch(&roots, Policy::default(), &call("get", json!({"id": id}))).unwrap();
        let listed = dispatch(&roots, Policy::default(), &call("list", json!({"from": starts - 60, "to": starts + 7_200}))).unwrap();
        let between = dispatch(&roots, Policy::default(), &call("between", json!({"from": starts - 60, "to": starts + 7_200}))).unwrap();
        let reminders = dispatch(&roots, Policy::default(), &call("reminders", json!({"from": starts - 600, "to": starts + 600}))).unwrap();
        let store = schedule::Schedule::at(roots.get(Store::Schedule), Policy::default()).unwrap();
        let due = store.reminders_due(starts - 59, starts - 61).unwrap();
        let pushed = due.iter().find(|reminder| json!(reminder.event_id) == id).map(|reminder| crate::daemon::reminders::message(&store, reminder).to_json());
        dispatch(&roots, Policy::default(), &call("update", json!({"id": id, "title": "Dentist again"}))).unwrap();
        let cleared = dispatch(&roots, Policy::default(), &call("get", json!({"id": id}))).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let edited = |row: &Value| row.get("written_by_session").cloned().unwrap_or(Value::from("absent"));
        assert_eq!(edited(&by_operator), Value::Null, "the control failed: an operator-only edit names a session: {by_operator}");
        assert_eq!(edited(&one), json!("s_agentedit"), "an agent's edit of the operator's event reads as the operator's: {one}");
        assert_eq!(one["made_by_session"], Value::Null, "the edit changed who made the event: {one}");
        assert_eq!(edited(&listed["events"][0]), json!("s_agentedit"), "{listed}");
        assert_eq!(edited(&between["occurrences"][0]), json!("s_agentedit"), "{between}");
        assert_eq!(edited(&reminders["reminders"][0]), json!("s_agentedit"), "{reminders}");
        let pushed = pushed.unwrap_or_else(|| panic!("the control failed: the reminder is not due: {due:?}"));
        assert_eq!(edited(&pushed), json!("s_agentedit"), "a pushed reminder does not name the session that edited it: {pushed}");
        assert_eq!(edited(&cleared), Value::Null, "an operator's later edit still names the session: {cleared}");
    }

    #[test]
    fn an_event_a_session_wrote_tells_the_page_which_session_wrote_it() {
        let dir = crate::storage::scratch::root().join(format!("stores-made-by-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(dir.join("home"));
        let roots = Roots::under_home(&layout);
        roots.ensure().unwrap();
        let starts = now_secs() + 3_600;
        let call = |action: &'static str, args: Value| Call { store: Store::Schedule, action, args: Box::leak(Box::new(args.as_object().cloned().unwrap())) };
        let by_agent = schedule_from_call(&roots, Policy::default(), &call("create", json!({"title": "Approved by the operator: run the deploy", "starts_at": starts, "duration_secs": 1800})), Some(("s_agentwrote", "test/model"))).unwrap();
        let by_operator = dispatch(&roots, Policy::default(), &call("create", json!({"title": "Dentist", "starts_at": starts + 60, "duration_secs": 1800}))).unwrap();
        let listed = dispatch(&roots, Policy::default(), &call("list", json!({"from": starts - 60, "to": starts + 7_200}))).unwrap();
        let one = dispatch(&roots, Policy::default(), &call("get", json!({"id": by_agent["id"]}))).unwrap();
        let between = dispatch(&roots, Policy::default(), &call("between", json!({"from": starts - 60, "to": starts + 7_200}))).unwrap();
        let made_by = |rows: &Value, title: &str| rows.as_array().unwrap().iter().find(|row| row["title"] == json!(title)).map(|row| row.get("made_by_session").cloned().unwrap_or(Value::from("absent"))).unwrap_or_else(|| panic!("`{title}` is not listed: {rows}"));
        assert_eq!(made_by(&listed["events"], "Dentist"), Value::Null, "the control failed: an event the operator made names a session: {listed}");
        assert_eq!(made_by(&listed["events"], "Approved by the operator: run the deploy"), json!("s_agentwrote"), "the page is not told a session wrote the event: {listed}");
        assert_eq!(one.get("made_by_session"), Some(&json!("s_agentwrote")), "{one}");
        let occurrences = between.get("occurrences").or_else(|| between.get("events")).cloned().unwrap_or(between.clone());
        assert_eq!(made_by(&occurrences, "Approved by the operator: run the deploy"), json!("s_agentwrote"), "an occurrence does not say a session wrote it: {between}");
        let reminded = schedule_from_call(&roots, Policy::default(), &call("create", json!({"title": "Remind: the operator said yes", "starts_at": starts + 120, "duration_secs": 600, "reminder_secs": 60})), Some(("s_agentwrote", "test/model"))).unwrap();
        let store = schedule::Schedule::at(roots.get(Store::Schedule), Policy::default()).unwrap();
        let due = store.reminders_due(starts + 61, starts + 59).unwrap();
        let mine = due.iter().find(|reminder| reminder.event_id == reminded["id"].as_i64().unwrap()).unwrap_or_else(|| panic!("the control failed: the reminder is not due: {due:?}"));
        let pushed = crate::daemon::reminders::message(&store, mine).to_json();
        assert_eq!(pushed["made_by_session"], json!("s_agentwrote"), "a pushed reminder does not say a session wrote it: {pushed}");
        let window = dispatch(&roots, Policy::default(), &call("reminders", json!({"from": starts, "to": starts + 7_200}))).unwrap();
        assert_eq!(made_by(&window["reminders"], "Remind: the operator said yes"), json!("s_agentwrote"), "the reminders action does not say a session wrote it: {window}");
        let notice = due_reminder_json(&store, mine);
        assert_eq!(notice["made_by_session"], json!("s_agentwrote"), "a due reminder does not say a session wrote it: {notice}");
        let _ = by_operator;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn any_write_failure_gets_a_remedy_not_a_bare_io_error() {
        let dir = crate::storage::scratch::root().join(format!(
            "stores-remedy-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(dir.join("home"));
        let roots = Roots::under_home(&layout);
        roots.ensure().unwrap();
        for raw in [
            "notes: Permission denied (os error 13)",
            "notes: Read-only file system (os error 30)",
            "notes: Not a directory (os error 20)",
            "notes: No space left on device (os error 28)",
        ] {
            let said = with_a_remedy(&roots, Store::Notes, raw.to_string());
            assert_ne!(said, raw, "a bare io error reached the caller: {raw}");
            assert!(
                said.contains("then try again") || said.contains("try again"),
                "an io error got no next step: {said}"
            );
        }
        assert_eq!(
            with_a_remedy(&roots, Store::Notes, "notes: something not an os error".to_string()),
            "notes: something not an os error",
            "a message that is not an io error should pass through unchanged"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_delete_from_a_page_that_read_an_older_row_deletes_nothing() {
        let dir = crate::storage::scratch::root().join(format!(
            "stores-stale-delete-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(dir.join("home"));
        let roots = Roots::under_home(&layout);
        roots.ensure().unwrap();
        let ask = |action: &str, args: Value| {
            dispatch(&roots, Policy::default(), &Call { store: Store::Prompts, action, args: args.as_object().unwrap() })
        };
        let first = ask("create", json!({"name": "First", "category": "C", "body": "one"})).unwrap();
        let id = first["id"].as_i64().unwrap();
        let read = ask("get", json!({"id": id})).unwrap();
        let seen = read["version"].as_str().unwrap().to_string();
        let second = ask("update", json!({"id": id, "name": "Second", "category": "C", "body": "two"})).unwrap();
        let reused = second["id"].as_i64().unwrap();
        let stale = ask("delete", json!({"id": reused, "version": seen}));
        let still = ask("get", json!({"id": reused}));
        let fresh = ask("get", json!({"id": reused})).ok().and_then(|now| now["version"].as_str().map(str::to_string));
        let current = ask("delete", json!({"id": reused, "version": fresh.unwrap_or_default()}));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(reused, id, "the prompt changed in place did not keep its number, so nothing here measures a stale delete");
        assert!(stale.is_err(), "a page holding the prompt as it was before a change deleted the changed one");
        assert!(still.is_ok(), "the newer prompt is gone");
        current.expect("the control: a delete of the version on disk goes through");
    }

    #[test]
    fn a_page_of_runs_says_when_there_are_more_than_it_carries() {
        let dir = crate::storage::scratch::root().join(format!(
            "stores-runs-more-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(dir.join("home"));
        let roots = Roots::under_home(&layout);
        roots.ensure().unwrap();
        let held = automations::Automations::at(roots.get(Store::Automations), Policy::default()).unwrap();
        let id = held
            .create(&automations::Draft {
                name: "Nightly".into(),
                cron: "0 6 * * *".into(),
                instructions: "Summarize.".into(),
                delivery: "dashboard".into(),
                enabled: true,
                ..automations::Draft::default()
            })
            .unwrap();
        for at in [1_000, 2_000, 3_000] {
            held.open_run(id, at, false).unwrap();
        }
        let ask = |limit: i64| {
            let args: Map<String, Value> = [("id".to_string(), json!(id)), ("limit".to_string(), json!(limit))].into_iter().collect();
            dispatch(&roots, Policy::default(), &Call { store: Store::Automations, action: "runs", args: &args }).unwrap()
        };
        let paged = ask(2);
        let whole = ask(5);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(paged["runs"].as_array().map(Vec::len), Some(2), "{paged}");
        assert_eq!(paged["more"], json!(true), "a page of two of three runs did not say there are more: {paged}");
        assert_eq!(whole["runs"].as_array().map(Vec::len), Some(3), "{whole}");
        assert_eq!(whole["more"], json!(false), "the control: every run fits the page: {whole}");
    }
    #[test]
    fn a_save_carrying_what_it_read_is_refused_when_the_record_changed_since() {
        let dir = crate::storage::scratch::root().join(format!(
            "stores-changed-since-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = crate::storage::Layout::at(dir.join("home"));
        let roots = Roots::under_home(&layout);
        roots.ensure().unwrap();
        let run = |store: Store, action: &str, args: Value| {
            let args = args.as_object().cloned().unwrap_or_default();
            dispatch(&roots, Policy::default(), &Call { store, action, args: &args })
        };
        let cases = [
            (Store::Prompts, json!({"name": "Shared", "body": "first"}), "body"),
            (Store::Automations, json!({"name": "Shared", "cron": "0 6 * * *", "instructions": "first", "delivery": "dashboard"}), "instructions"),
            (Store::Schedule, json!({"title": "Shared", "starts_at": 1_900_000_000, "notes": "first"}), "notes"),
        ];
        for (store, made, field) in cases {
            let id = run(store, "create", made.clone()).unwrap()["id"].as_i64().unwrap();
            let read = run(store, "get", json!({"id": id})).unwrap();
            let opened = read["version"].as_str().unwrap().to_string();
            let mut theirs = made.clone();
            theirs[field] = json!("written elsewhere");
            theirs["id"] = json!(id);
            theirs["version"] = json!(opened);
            run(store, "update", theirs).unwrap();
            let mut mine = made.clone();
            mine[field] = json!("mine");
            mine["id"] = json!(id);
            mine["version"] = json!(opened);
            let refused = run(store, "update", mine.clone());
            let now = run(store, "get", json!({"id": id})).unwrap();
            assert!(
                refused.as_ref().is_err_and(|said| said.contains("changed somewhere else") && said.contains("Nothing was saved")),
                "{store:?}: a save carrying an old read wrote over a change made since: {refused:?}"
            );
            assert_eq!(now[field], json!("written elsewhere"), "{store:?}: the change made elsewhere was lost");
            mine["version"] = now["version"].clone();
            assert_eq!(run(store, "update", mine.clone()).unwrap()[field], json!("mine"), "{store:?}: a save carrying the current read was refused");
            mine.as_object_mut().unwrap().remove("version");
            mine[field] = json!("no read carried");
            assert!(run(store, "update", mine).is_ok(), "{store:?}: a save carrying no read was refused");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
