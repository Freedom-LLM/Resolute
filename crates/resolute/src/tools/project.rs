use serde_json::{Map, Value};

pub fn run(
    data_root: &std::path::Path,
    project_path: &str,
    agent: Option<&str>,
    session_id: &str,
    call_id: &str,
    args: &Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or("Project: `action` is required: board, report, log, add, assign, check or note.")?;
    let root = crate::projects::project_folder(project_path).map_err(|why| format!("Project: {why}"))?;
    crate::projects::not_the_data_root(&root, data_root).map_err(|why| format!("Project: {why}"))?;
    let by = crate::projects::Who::an_agent(agent.unwrap_or(session_id), Some(session_id)).by_call(call_id);
    if action == "assign"
        && let Some(named) = args.get("session_id").and_then(Value::as_str).map(str::trim)
        && !named.is_empty()
        && named != session_id
    {
        let layout = crate::storage::Layout::at(data_root.to_path_buf());
        let spawned_here = crate::session::Meta::read(&layout, named).is_some_and(|meta| {
            meta.parent_session.as_deref() == Some(session_id)
                && std::fs::canonicalize(&meta.project_path).is_ok_and(|path| path == root)
        });
        if !spawned_here {
            return Err(format!(
                "Project: `{named}` is neither this session nor one it started in this project, so \
                 a card is not tied to it. Name this session or a worker it spawned, or leave \
                 `session_id` out."
            ));
        }
    }
    let seal = crate::projects::Seal::of_data_root(data_root).map_err(|why| format!("Project: {why}"))?;
    let live = crate::daemon::registry::project_live_in_this_worker(&root);
    let named = match matches!(action, "add" | "assign" | "check" | "note") && names_by_title_or_text(action, args) {
        true => {
            let board = crate::projects::serve_action_with_census(data_root, "board", &root, &Map::new(), &seal, &by, live.as_deref(), crate::projects::log_clock_now(), crate::storage::atomic::MOST_RECORD_FILE_BYTES)
                .map_err(|why| format!("Project: {why}"))?;
            Some(with_names_resolved(action, args, &board.data).map_err(|why| format!("Project: {why}"))?)
        }
        false => None,
    };
    let args = named.as_ref().unwrap_or(args);
    let served = crate::projects::serve_action_with_census(data_root, action, &root, args, &seal, &by, live.as_deref(), crate::projects::log_clock_now(), crate::storage::atomic::MOST_RECORD_FILE_BYTES)
        .map_err(|why| format!("Project: {why}"))?;
    let result = match served.data {
        Value::Object(result) => result,
        other => {
            let mut result = Map::new();
            result.insert("value".into(), other);
            result
        }
    };
    Ok(result)
}

fn looks_like_a_card_id(text: &str) -> bool {
    let text = text.trim();
    text.len() > 1 && text.starts_with('c') && text[1..].bytes().all(|byte| byte.is_ascii_digit())
}

fn names_by_title_or_text(action: &str, args: &Map<String, Value>) -> bool {
    let by_title = |key: &str| args.get(key).and_then(Value::as_str).is_some_and(|text| !text.trim().is_empty() && !looks_like_a_card_id(text));
    by_title("parent") || by_title("card") || (action == "check" && args.get("index").is_none() && args.get("text").and_then(Value::as_str).is_some())
}

fn every_card(board: &Value) -> Vec<&Value> {
    board["goals"]
        .as_array()
        .map(|goals| goals.iter().flat_map(|goal| std::iter::once(goal).chain(goal["cards"].as_array().into_iter().flatten())).collect())
        .unwrap_or_default()
}

fn with_names_resolved(action: &str, args: &Map<String, Value>, board: &Value) -> Result<Map<String, Value>, String> {
    let cards = every_card(board);
    let mut out = args.clone();
    for key in ["parent", "card"] {
        let Some(named) = args.get(key).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty() && !looks_like_a_card_id(text)) else { continue };
        let titled: Vec<&&Value> = cards.iter().filter(|card| card["title"].as_str().is_some_and(|title| title.trim().eq_ignore_ascii_case(named))).collect();
        match titled.as_slice() {
            [one] => { out.insert(key.into(), one["id"].clone()); }
            [] => {}
            many => return Err(format!(
                "`{key}` names `{named}`, the title of {} cards ({}); give the id of the one you mean.",
                many.len(),
                many.iter().filter_map(|card| card["id"].as_str()).collect::<Vec<_>>().join(", ")
            )),
        }
    }
    if action == "check" && args.get("index").is_none()
        && let Some(said) = args.get("text").and_then(Value::as_str).map(str::trim)
    {
        let id = out.get("card").and_then(Value::as_str).unwrap_or_default().to_string();
        let card = cards.iter().find(|card| card["id"] == id.as_str()).ok_or_else(|| format!("`card` `{id}` is not on this project's board; the `board` action lists the cards."))?;
        let checks: Vec<&str> = card["checks"].as_array().into_iter().flatten().filter_map(|check| check["text"].as_str()).collect();
        let found: Vec<usize> = checks.iter().enumerate().filter(|(_, text)| text.trim().eq_ignore_ascii_case(said)).map(|(at, _)| at).collect();
        match found.as_slice() {
            [at] => { out.insert("index".into(), Value::from(*at as u64)); out.remove("text"); }
            _ => return Err(format!(
                "`text` `{said}` does not name exactly one check of {id}. Its checks are: {}. Give `index` (from 0) or the exact text of one.",
                checks.iter().enumerate().map(|(at, text)| format!("{at} `{text}`")).collect::<Vec<_>>().join(", ")
            )),
        }
    }
    Ok(out)
}

pub fn preflight(args: &Value) -> Result<(), String> {
    let empty = Map::new();
    let args = args.as_object().unwrap_or(&empty);
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or("Project: `action` is required: board, report, log, add, assign, check or note.")?;
    match action {
        "board" | "log" => Ok(()),
        "report" => match (args.get("card").and_then(Value::as_str), args.get("shift").and_then(Value::as_u64)) {
            (Some(_), None) | (None, Some(_)) => Ok(()),
            _ => Err("Project: a report is of one card or one shift: give exactly one of `card` or `shift`.".into()),
        },
        "check" if args.get("index").is_none() && args.get("text").and_then(Value::as_str).is_some() => Ok(()),
        _ => crate::projects::action_from_args(action, args)
            .map(|_| ())
            .map_err(|why| format!("Project: {why}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn board() -> Value {
        json!({"goals": [
            {"id": "c1", "title": "Ship it", "checks": [], "cards": [
                {"id": "c2", "title": "Build", "checks": [{"text": "compiles"}, {"text": "tests pass"}]},
                {"id": "c3", "title": "Page", "checks": []},
                {"id": "c4", "title": "page", "checks": []},
            ]},
        ]})
    }

    fn asked(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    #[test]
    fn a_goal_card_or_check_is_found_by_the_words_the_model_naturally_uses() {
        let added = with_names_resolved("add", &asked(json!({"action": "add", "title": "Docs", "parent": "ship it"})), &board()).unwrap();
        assert_eq!(added["parent"], json!("c1"), "a parent named by its title was not found");
        let checked = with_names_resolved("check", &asked(json!({"action": "check", "card": "Build", "text": "Tests pass"})), &board()).unwrap();
        assert_eq!((&checked["card"], &checked["index"]), (&json!("c2"), &json!(1)), "a check named by its text was not found: {checked:?}");
        assert!(checked.get("text").is_none(), "the check's text was left to be read as a note");
        let by_id = with_names_resolved("check", &asked(json!({"action": "check", "card": "c2", "index": 0})), &board()).unwrap();
        assert_eq!(by_id, asked(json!({"action": "check", "card": "c2", "index": 0})), "the control failed: a call by id and index was changed");
        let twice = with_names_resolved("note", &asked(json!({"action": "note", "card": "Page", "text": "x"})), &board()).unwrap_err();
        assert!(twice.contains("c3") && twice.contains("c4"), "a title two cards share was resolved to one of them: {twice}");
        let unknown = with_names_resolved("check", &asked(json!({"action": "check", "card": "c2", "text": "deployed"})), &board()).unwrap_err();
        assert!(unknown.contains("0 `compiles`") && unknown.contains("1 `tests pass`"), "a check that matches nothing does not list the card's checks: {unknown}");
        assert!(names_by_title_or_text("add", &asked(json!({"parent": "Ship it"}))) && !names_by_title_or_text("add", &asked(json!({"parent": "c1"}))));
    }
}
