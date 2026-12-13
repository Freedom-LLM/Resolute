use serde_json::{Map, Value, json};

const STATUSES: &[&str] = &["pending", "in_progress", "complete", "canceled"];

pub fn run(
    layout: &crate::storage::Layout,
    session_id: &str,
    args: &Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or("Todo: `action` is required.")?;

    let path = layout.sessions().join(session_id).join("todo.json");
    let held = crate::storage::lock::exclusive(&path);
    if !held.was_taken() {
        return Err(format!(
            "Todo: {} could not be locked, so this change is not safe to make: another \
             writer could overwrite it. Make its directory writable by your account.",
            path.display()
        ));
    }
    let mut tasks = load(&path)?;

    match action {
        "read" => {}
        "create" => {
            let incoming = incoming(args)?;
            if incoming.is_empty() {
                return Err("Todo: `create` needs at least one entry in `tasks`.".into());
            }
            for task in incoming {
                let id = task
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| next_id(&tasks));
                if tasks.iter().any(|t| t["id"] == json!(id)) {
                    return Err(format!("Todo: task `{id}` already exists; use `update`."));
                }
                let content = content_of(&task)
                    .ok_or("Todo: every task needs `content`, the text of the task.")?;
                let dependencies = dependencies_of(&task).unwrap_or_else(|| json!([]));
                let status = status_of(&task, "pending")?;
                tasks.push(json!({
                    "id": id,
                    "content": content,
                    "status": status,
                    "dependencies": dependencies,
                }));
            }
        }
        "update" | "complete" | "cancel" => {
            let incoming = incoming(args)?;
            if incoming.is_empty() {
                return Err(format!("Todo: `{action}` needs `tasks` with an `id`."));
            }
            for change in incoming {
                let id = change
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("Todo: every entry needs an `id` to update.")?;
                let target = tasks
                    .iter_mut()
                    .find(|t| t["id"] == json!(id))
                    .ok_or_else(|| format!("Todo: no task with id `{id}`."))?;

                let status = match action {
                    "complete" => "complete".to_string(),
                    "cancel" => "canceled".to_string(),
                    _ => status_of(&change, target["status"].as_str().unwrap_or("pending"))?,
                };
                target["status"] = json!(status);
                if let Some(content) = content_of(&change) {
                    target["content"] = json!(content);
                }
                if let Some(dependencies) = dependencies_of(&change) {
                    target["dependencies"] = dependencies;
                }
            }
        }
        other => {
            return Err(format!(
                "Todo: `{other}` is not an action. There are five: create, update, read, \
                 complete, cancel."
            ));
        }
    }

    let problem = a_dependency_that_cannot_be_met(&tasks);
    let tasks = if action != "read" {
        let (redactor, policy) = crate::session::copies::session_text_policy(layout, session_id)?;
        let clean = crate::session::copies::redact_copy_value(&redactor, &Value::Array(tasks));
        let clean = clean.as_array().cloned().unwrap_or_default();
        save(&path, &clean, policy)?;
        clean
    } else {
        tasks
    };

    let mut out = Map::new();
    out.insert("task_list".into(), Value::Array(ordered(tasks)));
    if let Some(problem) = problem {
        out.insert(
            "dependency_problem".into(),
            json!(format!("{problem}; the list is ordered as if it were met. Fix the dependency with `update`.")),
        );
    }
    Ok(out)
}

fn a_dependency_that_cannot_be_met(tasks: &[Value]) -> Option<String> {
    let ids: Vec<&str> = tasks.iter().filter_map(|t| t["id"].as_str()).collect();
    for task in tasks {
        let id = task["id"].as_str().unwrap_or("?");
        for dependency in task["dependencies"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            if dependency == id {
                return Some(format!("task `{id}` depends on itself"));
            }
            if !ids.contains(&dependency) {
                return Some(format!("task `{id}` depends on `{dependency}`, and no task has that id"));
            }
        }
    }
    let mut placed: Vec<&str> = Vec::new();
    let mut remaining: Vec<&Value> = tasks.iter().collect();
    while !remaining.is_empty() {
        let ready = remaining.iter().position(|task| {
            task["dependencies"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .all(|d| placed.contains(&d))
        });
        let Some(index) = ready else {
            let stuck: Vec<&str> = remaining.iter().filter_map(|t| t["id"].as_str()).collect();
            return Some(format!("tasks {} depend on each other in a circle, so none of them can start", stuck.join(", ")));
        };
        if let Some(id) = remaining.remove(index)["id"].as_str() {
            placed.push(id);
        }
    }
    None
}

fn ordered(tasks: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(tasks.len());
    let mut placed: Vec<String> = Vec::new();
    let mut remaining = tasks;

    while !remaining.is_empty() {
        let ready = remaining.iter().position(|task| {
            task["dependencies"]
                .as_array()
                .map(|deps| {
                    deps.iter()
                        .filter_map(Value::as_str)
                        .all(|d| placed.iter().any(|p| p == d))
                })
                .unwrap_or(true)
        });
        let index = ready.unwrap_or_default();
        let task = remaining.remove(index);
        if let Some(id) = task["id"].as_str() {
            placed.push(id.to_string());
        }
        out.push(task);
    }
    out
}

fn content_of(task: &Value) -> Option<&str> {
    task.get("content").and_then(Value::as_str)
}

fn dependencies_of(task: &Value) -> Option<Value> {
    task.get("dependencies").cloned()
}

fn check_field_names(task: &Value) -> Result<(), String> {
    if ["text", "task", "depends_on"].iter().any(|name| task.get(*name).is_some()) {
        return Err("Todo: use `content` for task text and `dependencies` for prerequisite ids; remove the other field names and retry.".into());
    }
    Ok(())
}

fn incoming(args: &Map<String, Value>) -> Result<Vec<Value>, String> {
    match args.get("tasks") {
        Some(Value::Array(items)) => {
            for item in items { check_field_names(item)?; }
            Ok(items.clone())
        },
        Some(_) => Err("Todo: `tasks` must be an array of objects.".into()),
        None => Ok(Vec::new()),
    }
}

fn status_of(task: &Value, fallback: &str) -> Result<String, String> {
    match task.get("status").and_then(Value::as_str) {
        Some(status) if STATUSES.contains(&status) => Ok(status.to_string()),
        Some(other) => Err(format!(
            "Todo: `{other}` is not a status. Known: {}.",
            STATUSES.join(", ")
        )),
        None => Ok(fallback.to_string()),
    }
}

fn next_id(tasks: &[Value]) -> String {
    let highest = tasks
        .iter()
        .filter_map(|t| t["id"].as_str())
        .filter_map(|id| id.strip_prefix('t'))
        .filter_map(|n| n.parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    format!("t{}", highest + 1)
}

pub fn still_pending(layout: &crate::storage::Layout, session_id: &str) -> Option<String> {
    let tasks = match load(&layout.sessions().join(session_id).join("todo.json")) {
        Ok(tasks) => tasks,
        Err(why) => return Some(why),
    };
    let pending: Vec<String> = tasks
        .iter()
        .filter(|task| matches!(task["status"].as_str(), Some("pending") | Some("in_progress") | None))
        .filter_map(|task| task["content"].as_str().map(|content| content.chars().take(80).collect::<String>()))
        .collect();
    if pending.is_empty() {
        return None;
    }
    Some(format!(
        "{} task(s) on the agent's list were not finished: {}.",
        pending.len(),
        pending.iter().take(5).map(|task| format!("`{task}`")).collect::<Vec<_>>().join(", ")
    ))
}

fn load(path: &std::path::Path) -> Result<Vec<Value>, String> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("Todo: {} is not readable: {e}", path.display()))?;
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Array(items)) => {
            for item in &items {
                check_field_names(item).map_err(|why| format!("{} cannot be read. {why} The operator backs up and repairs the file; keep the list in your reply until then. Nothing was rewritten.", path.display()))?;
                if item.get("content").and_then(Value::as_str).is_none() {
                    return Err(format!("Todo: {} contains a task without text in `content`. The operator backs up and repairs the file; keep the list in your reply until then. Nothing was rewritten.", path.display()));
                }
            }
            Ok(items)
        },
        _ => Err(format!(
            "Todo: {} is not a task list. The operator removes it to start over; keep the list in your reply until then.",
            path.display()
        )),
    }
}

fn save(path: &std::path::Path, tasks: &[Value], policy: crate::storage::perms::Policy) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Todo: cannot create {}: {e}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(&Value::Array(tasks.to_vec()))
        .map_err(|e| format!("Todo: {e}"))?;
    let _reserve = crate::sandbox::disk::reserve_write(path, text.len() as u64, path.parent()).map_err(|e| format!("Todo: cannot write {}: {e}", path.display()))?;
    crate::storage::atomic::write_replace(path, text.as_bytes(), policy, crate::storage::perms::Class::Data).map_err(|e| format!("Todo: cannot write {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {

    #[test]
    fn todo_keeps_the_free_disk_reserve() {
        let measured = std::time::Instant::now();
        let mib = 1024 * 1024u64;
        let free = crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap();
        if free < 10_500_000_000 {
            crate::enforcement::stood_down("todo_keeps_the_free_disk_reserve", Some("the scratch filesystem needs at least 10.5 GB free; the operator must free space before measuring"), "cargo test --lib free_disk_reserve -- --nocapture on a scratch filesystem with at least 10.5 GB free");
            return;
        }
        let home = Home::new("disk-reserve");
        let _scope = crate::sandbox::disk::reservation_scope(&home.0);
        let _space = crate::sandbox::disk::free_space_for_this_thread(|_| Some(3 * 1024 * 1024));
        let _held = crate::config::held::hold_for_this_session(&home.0, crate::config::from_str_for_test("[limits]\nfree_disk_reserve_mb=2\nfree_disk_reserve_inodes=0\n"));
        let refused = go(&home, json!({"action":"create","tasks":[{"content":"x".repeat((2 * mib) as usize)}]}));
        assert!(refused.is_err(), "Todo spent the reserve on a two-MiB list");
        let why = refused.err().unwrap();
        assert!(why.contains("Disk reserve") && why.contains("operator"), "{why}");
        let path = home.layout().session("s_test").join("todo.json");
        assert!(!path.exists(), "a reserve-refused task list was published");
        go(&home, json!({"action":"create","tasks":[{"content":"x".repeat(512 * 1024)}]})).unwrap();
        assert_eq!(load(&path).unwrap()[0]["content"].as_str().unwrap().len(), 512 * 1024);
        eprintln!("measured Todo two-MiB refusal and a persisted 512-KiB control in {:?}", measured.elapsed());
    }
    use super::*;

    struct Home(std::path::PathBuf);

    impl Home {
        fn new(name: &str) -> Home {
            let root = crate::storage::scratch::root().join(format!(
                "resolute-todo-{}-{}-{:?}",
                name,
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            let layout = crate::storage::Layout::at(&root);
            std::fs::create_dir_all(layout.session("s_test")).unwrap();
            let meta = serde_json::json!({"session_id":"s_test", "state":"created", "project_path":root, "model_id":"test/model", "last_seq":0,"log_version":1});
            std::fs::write(layout.session_meta("s_test"), meta.to_string()).unwrap();
            Home(root)
        }
        fn layout(&self) -> crate::storage::Layout {
            crate::storage::Layout::at(self.0.clone())
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn go(home: &Home, v: Value) -> Result<Map<String, Value>, String> {
        run(&home.layout(), "s_test", &args(v))
    }

    #[test]
    fn the_tasks_left_unfinished_are_named_and_a_finished_list_says_nothing() {
        let home = Home::new("pending-at-end");
        go(&home, json!({"action": "create", "tasks": [{"id": "a", "content": "write the parser"}, {"id": "b", "content": "test it"}]})).unwrap();
        go(&home, json!({"action": "complete", "tasks": [{"id": "a"}]})).unwrap();
        let said = still_pending(&home.layout(), "s_test");
        assert!(said.as_deref().is_some_and(|s| s.contains("test it") && !s.contains("write the parser")), "{said:?}");
        go(&home, json!({"action": "complete", "tasks": [{"id": "b"}]})).unwrap();
        assert_eq!(still_pending(&home.layout(), "s_test"), None, "the control: a finished list is named as unfinished");
    }

    #[test]
    fn create_assigns_ids_and_read_returns_them() {
        let home = Home::new("create");
        let out = go(
            &home,
            json!({"action": "create", "tasks": [{"content": "write the parser"}, {"content": "test it"}]}),
        )
        .unwrap();
        let list = out["task_list"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["id"], "t1");
        assert_eq!(list[0]["status"], "pending");

        let read = go(&home, json!({"action": "read"})).unwrap();
        assert_eq!(read["task_list"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn complete_and_cancel_set_the_status_without_needing_one() {
        let home = Home::new("complete");
        go(
            &home,
            json!({"action": "create", "tasks": [{"content": "a"}, {"content": "b"}]}),
        )
        .unwrap();
        let out = go(
            &home,
            json!({"action": "complete", "tasks": [{"id": "t1"}]}),
        )
        .unwrap();
        assert_eq!(out["task_list"][0]["status"], "complete");
        let out = go(&home, json!({"action": "cancel", "tasks": [{"id": "t2"}]})).unwrap();
        let list = out["task_list"].as_array().unwrap();
        assert_eq!(list[1]["status"], "canceled");
    }

    #[test]
    fn update_changes_text_and_status_together() {
        let home = Home::new("update");
        go(
            &home,
            json!({"action": "create", "tasks": [{"content": "old"}]}),
        )
        .unwrap();
        let out = go(
            &home,
            json!({"action": "update", "tasks": [{"id": "t1", "content": "new", "status": "in_progress"}]}),
        )
        .unwrap();
        assert_eq!(out["task_list"][0]["content"], "new");
        assert_eq!(out["task_list"][0]["status"], "in_progress");
    }

    #[test]
    fn a_task_written_in_the_fields_the_tool_describes_is_taken_and_read_back_in_them() {
        let home = Home::new("named-fields");
        let out = go(
            &home,
            json!({"action": "create", "tasks": [
                {"id": "design", "content": "design it"},
                {"id": "build", "content": "build it", "dependencies": ["design"]},
            ]}),
        )
        .expect("a task in the described fields is taken");
        let list = out["task_list"].as_array().unwrap();
        assert_eq!(list[0]["content"], "design it");
        assert_eq!(list[1]["dependencies"], json!(["design"]));
        let out = go(&home, json!({"action": "update", "tasks": [{"id": "design", "content": "design it well"}]})).unwrap();
        assert_eq!(out["task_list"][0]["content"], "design it well");
        let summary = crate::tools::lookup("Todo").map(|tool| tool.summary).unwrap_or_default();
        for field in ["`content`", "`id`", "`status`", "`dependencies`"] {
            assert!(summary.contains(field), "the model is not told a task carries {field}: {summary}");
        }
    }

    #[test]
    fn dependencies_come_back_in_order() {
        let home = Home::new("deps");
        let out = go(
            &home,
            json!({"action": "create", "tasks": [
                {"id": "build", "content": "build", "dependencies": ["design"]},
                {"id": "design", "content": "design"},
            ]}),
        )
        .unwrap();
        let list = out["task_list"].as_array().unwrap();
        assert_eq!(
            list[0]["id"], "design",
            "a dependency was listed after its dependent"
        );
        assert_eq!(list[1]["id"], "build");
    }

    #[test]
    fn a_dependency_cycle_still_returns_the_list() {
        let home = Home::new("cycle");
        let out = go(
            &home,
            json!({"action": "create", "tasks": [
                {"id": "a", "content": "a", "dependencies": ["b"]},
                {"id": "b", "content": "b", "dependencies": ["a"]},
            ]}),
        )
        .unwrap();
        assert_eq!(out["task_list"].as_array().unwrap().len(), 2);
        assert!(
            out["dependency_problem"].as_str().is_some_and(|said| said.contains("circle")),
            "a cycle was ordered as if it were met with nothing said: {out:?}"
        );
    }

    #[test]
    fn a_dependency_on_no_task_is_said_and_a_met_one_is_not() {
        let home = Home::new("dangling");
        let out = go(
            &home,
            json!({"action": "create", "tasks": [{"id": "a", "content": "a", "dependencies": ["ghost"]}]}),
        )
        .unwrap();
        assert!(out["dependency_problem"].as_str().is_some_and(|said| said.contains("`ghost`")), "{out:?}");
        let fine = Home::new("met");
        let out = go(
            &fine,
            json!({"action": "create", "tasks": [{"id": "a", "content": "a"}, {"id": "b", "content": "b", "dependencies": ["a"]}]}),
        )
        .unwrap();
        assert!(out.get("dependency_problem").is_none(), "the control: {out:?}");
    }

    #[test]
    fn an_unknown_id_is_an_error_not_a_silent_no_op() {
        let home = Home::new("unknown");
        let err = go(
            &home,
            json!({"action": "complete", "tasks": [{"id": "t9"}]}),
        )
        .unwrap_err();
        assert!(err.contains("no task with id"), "{err}");
    }

    #[test]
    fn an_invalid_status_is_refused() {
        let home = Home::new("status");
        go(&home, json!({"action": "create", "tasks": [{"content": "a"}]})).unwrap();
        let err = go(
            &home,
            json!({"action": "update", "tasks": [{"id": "t1", "status": "nearly"}]}),
        )
        .unwrap_err();
        assert!(err.contains("not a status"), "{err}");
    }

    #[test]
    fn two_sessions_do_not_share_a_task_list() {
        let home = Home::new("isolation");
        go(
            &home,
            json!({"action": "create", "tasks": [{"content": "mine"}]}),
        )
        .unwrap();
        let other = run(&home.layout(), "s_other", &args(json!({"action": "read"}))).unwrap();
        assert!(other["task_list"].as_array().unwrap().is_empty());
    }
}
