use super::NativeTool;
use super::schema::{Arg, ArgDefault, ArgTy, ToolSchema};

use serde_json::{Map, Value, json};

fn implemented() -> impl Iterator<Item = &'static NativeTool> {
    super::NATIVE
        .iter()
        .filter(|tool| super::exec::is_implemented(tool.name))
}

#[cfg(test)]
fn native() -> Vec<Value> {
    implemented().filter_map(definition).collect()
}

pub fn native_in(cwd: &std::path::Path) -> Vec<Value> {
    let config = crate::config::held::for_the_session(cwd).ok();
    implemented()
        .filter(|tool| tool.name != super::FIND_TOOLS)
        .filter(|tool| this_installation_can_run(tool.name, config.as_ref()))
        .filter_map(definition)
        .collect()
}

pub fn this_installation_can_run(_name: &str, _config: Option<&crate::config::Config>) -> bool {
    true
}

pub fn find_tools_definition() -> Option<Value> {
    implemented().find(|tool| tool.name == super::FIND_TOOLS).and_then(definition)
}

pub fn declared() -> Vec<Value> {
    super::NATIVE.iter().filter_map(definition).collect()
}

pub fn documented() -> Vec<&'static str> {
    super::NATIVE
        .iter()
        .map(|tool| tool.name)
        .filter(|name| super::exec::is_implemented(name))
        .collect()
}

pub fn is_documented(name: &str) -> bool {
    super::exec::is_implemented(name)
}

pub fn definition(tool: &NativeTool) -> Option<Value> {
    let schema = super::schema::schema(tool.name)?;
    Some(json!({
        "type": "function",
        "function": {
            "name": tool.name,
            "description": describe(tool, schema),
            "parameters": parameters(schema),
        }
    }))
}

fn describe(tool: &NativeTool, schema: &ToolSchema) -> String {
    let mut out = tool.summary.to_string();
    out.push(' ');
    out.push_str(super::schema::PENDING_NOTE);
    out.push_str(" Common conditional result fields:");
    for field in super::schema::COMMON_RESULTS { out.push_str(&format!(" {}", field.name)); }
    out.push('.');

    let conditional = super::schema::action_requirements(tool.name);
    if tool.name == "memory" || !conditional.is_empty() {
        out.push_str(" Required per action:");
        let memory: Vec<_> = crate::memory::ALL_ACTIONS.iter().map(|action| (action.as_str(), action.required_args())).collect();
        let actions = if tool.name == "memory" { memory.as_slice() } else { conditional };
        for (action, required) in actions {
            out.push_str(&format!(
                " {} ({});",
                action,
                if required.is_empty() {
                    "no further arguments".to_string()
                } else {
                    required.join(", ")
                }
            ));
        }
    }

    let required: Vec<&str> = schema
        .args
        .iter()
        .filter(|a| a.required && a.default.is_none())
        .map(|a| a.name)
        .collect();
    if !required.is_empty() {
        out.push_str(&format!(" Always required: {}.", required.join(", ")));
    }
    out
}

fn parameters(schema: &ToolSchema) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();

    for arg in schema.args {
        let mut described = property(arg);
        if let (Some(note), Value::Object(fields)) = (super::schema::arg_note(schema.tool, arg.name), &mut described) {
            fields.insert("description".into(), json!(note));
        }
        properties.insert(arg.name.to_string(), described);
        if arg.required && arg.default.is_none() {
            required.push(Value::from(arg.name));
        }
    }

    json!({
        "type": "object",
        "properties": Value::Object(properties),
        "required": Value::Array(required),
    })
}

fn property(arg: &Arg) -> Value {
    let mut out = Map::new();
    match arg.ty {
        ArgTy::Str => {
            out.insert("type".into(), json!("string"));
        }
        ArgTy::Bool => {
            out.insert("type".into(), json!("boolean"));
        }
        ArgTy::Int { min, max } => {
            out.insert("type".into(), json!("integer"));
            if let Some(min) = min {
                out.insert("minimum".into(), json!(min));
            }
            if let Some(max) = max {
                out.insert("maximum".into(), json!(max));
            }
        }
        ArgTy::Enum(values) => {
            out.insert("type".into(), json!("string"));
            out.insert("enum".into(), json!(values));
        }
        ArgTy::StrArray => {
            out.insert("type".into(), json!("array"));
            out.insert("items".into(), json!({"type": "string"}));
        }
        ArgTy::ObjectArray => {
            out.insert("type".into(), json!("array"));
            out.insert("items".into(), json!({"type": "object"}));
        }
        ArgTy::Map => {
            out.insert("type".into(), json!("object"));
        }
        ArgTy::Any => {}
    }

    if let Some(default) = arg.default {
        out.insert(
            "default".into(),
            match default {
                ArgDefault::Str(s) => json!(s),
                ArgDefault::Int(i) => json!(i),
                ArgDefault::Bool(b) => json!(b),
            },
        );
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    fn what_the_model_reads_of(name: &str) -> String {
        let tool = super::super::NATIVE.iter().find(|tool| tool.name == name).expect("a declared tool");
        super::definition(tool).expect("a definition").to_string()
    }

    #[test]
    fn bash_says_its_timeout_is_seconds_and_where_it_is_held_and_promises_no_sandbox() {
        let told = what_the_model_reads_of("Bash");

        assert!(
            told.contains("seconds") && told.contains("operator set") && told.contains("background_session_id") && told.contains("timeout_used_secs"),
            "Bash's `timeout` reaches the model with no unit, no ceiling and no word that it is held: {told}"
        );
        assert!(
            !told.contains("through the sandbox"),
            "Bash promises a sandbox that may be off or partial: {told}"
        );
    }

    #[test]
    fn snapshot_says_what_restore_puts_back_and_what_it_does_not() {
        let told = what_the_model_reads_of("Snapshot");
        assert!(!told.contains("active sessions"), "Snapshot claims to capture sessions: {told}");
        assert!(
            told.contains("created since") && told.contains("git") && told.contains("not restored"),
            "Snapshot does not say that restore leaves new files, git and processes as they are: {told}"
        );
    }

    #[test]
    fn read_does_not_promise_line_numbers_it_does_not_give() {
        let told = what_the_model_reads_of("Read");
        assert!(
            !told.contains("limit, and line numbers") && told.contains("next_offset"),
            "Read promises line numbers its `content` does not carry: {told}"
        );
    }

    #[test]
    fn grep_says_it_cuts_long_lines_and_what_it_cannot_search() {
        let told = what_the_model_reads_of("Grep");
        assert!(
            told.contains("500") && told.contains("not UTF-8"),
            "Grep cuts lines at 500 characters and skips non-UTF-8 files without saying so: {told}"
        );
    }

    #[test]
    fn convert_says_which_conversions_read_quality_and_what_it_takes() {
        let told = what_the_model_reads_of("Convert");
        assert!(
            told.contains("high") && told.contains("ffmpeg") && told.contains("ignore"),
            "Convert's `quality` is a free string with no values and no word that most converters drop it: {told}"
        );
    }

    #[test]
    fn send_message_says_who_decides_sync_and_what_priority_means() {
        let told = what_the_model_reads_of("SendMessage");
        assert!(
            !told.contains("synchronous or asynchronous") && told.contains("urgent") && told.contains("awake"),
            "SendMessage offers a sync/async choice no argument makes, and leaves priority unexplained: {told}"
        );
    }

    #[test]
    fn a_search_tool_is_offered_with_automatic_or_configured_search() {
        let chosen = crate::config::from_str_for_test("[web.search]\nprovider = \"tavily\"\n");
        assert!(super::this_installation_can_run("WebSearch", Some(&chosen)));
        let none = crate::config::from_str_for_test("[web.search]\nprovider = \"none\"\n");
        assert!(
            super::this_installation_can_run("WebSearch", Some(&none)),
            "automatic search was withheld when no separate provider was chosen"
        );
        assert!(
            super::this_installation_can_run("WebSearch", None),
            "automatic search was withheld from a fresh installation"
        );
    }

    #[test]
    fn a_tool_that_needs_nothing_configured_is_offered_whatever_the_configuration() {
        let none = crate::config::from_str_for_test("[web.search]\nprovider = \"none\"\n");
        for name in ["Read", "Write", "Bash", "WebFetch"] {
            assert!(
                super::this_installation_can_run(name, Some(&none)),
                "`{name}` is withheld from an ordinary installation"
            );
        }
    }

    #[test]
    fn every_tool_with_a_body_is_actually_offered_to_the_model() {
        let offered: Vec<String> = native()
            .iter()
            .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
            .collect();
        for tool in crate::tools::exec::IMPLEMENTED {
            assert!(
                offered.contains(&tool.to_string()),
                "`{tool}` has a body and is not on the model's surface"
            );
            assert!(
                is_documented(tool),
                "`{tool}` has a body and is undocumented"
            );
        }
        assert!(offered.contains(&"Spawn".to_string()));
    }

    #[test]
    fn a_deferred_tool_is_not_offered_to_the_model_or_to_the_manual() {
        assert!(
            !super::is_documented("CodeExec"),
            "a deferred tool is documentable"
        );
        assert!(!super::documented().contains(&"CodeExec"));
        let offered: Vec<String> = super::native()
            .iter()
            .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
            .collect();
        assert!(
            !offered.contains(&"CodeExec".to_string()),
            "a deferred tool is offered to the model"
        );

        assert!(super::is_documented("Read"));
        assert!(offered.contains(&"Read".to_string()));

        assert_eq!(super::declared().len(), super::super::NATIVE.len());
    }

    use super::*;

    fn find(name: &str) -> Value {
        native()
            .into_iter()
            .find(|d| d["function"]["name"] == name)
            .unwrap_or_else(|| panic!("{name} is not in the surface"))
    }

    #[test]
    fn the_surface_is_never_empty() {
        let surface = native();
        assert!(
            !surface.is_empty(),
            "no tools surfaced from {} native",
            super::super::NATIVE.len()
        );
    }

    #[test]
    fn every_declared_tool_still_has_a_definition() {
        assert!(
            declared().len() >= 20,
            "only {} of {} declared tools produced a definition",
            declared().len(),
            super::super::NATIVE.len()
        );
    }

    #[test]
    fn only_tools_with_bodies_are_offered_to_the_model() {
        for definition in native() {
            let name = definition["function"]["name"].as_str().unwrap().to_string();
            assert!(
                super::super::exec::is_implemented(&name),
                "`{name}` is published to the model and has no body"
            );
        }
        let offered: Vec<String> = native()
            .iter()
            .map(|d| d["function"]["name"].as_str().unwrap().to_string())
            .collect();
        assert!(offered.contains(&"WebSearch".to_string()));
        assert!(
            !offered.contains(&"CodeExec".to_string()),
            "an unimplemented tool is still being advertised"
        );
        assert!(
            offered.contains(&"Orchestrate".to_string()),
            "a tool with a body is not being offered to the model"
        );
        assert!(
            offered.contains(&"Canary".to_string()),
            "a tool with a body is not being offered to the model"
        );
    }

    #[test]
    fn each_action_names_the_arguments_its_preflight_requires() {
        type Check = fn(&Value) -> Result<(), String>;
        let cases: &[(&str, &str, &[&str], Check)] = &[
            ("Snapshot", "capture", &["name"], crate::tools::snapshot::preflight),
            ("Snapshot", "restore", &["name"], crate::tools::snapshot::preflight),
            ("Snapshot", "list", &[], crate::tools::snapshot::preflight),
            ("Notebook", "read", &[], crate::tools::notebook::preflight),
            ("Notebook", "edit", &["cell_index", "content"], crate::tools::notebook::preflight),
            ("Notebook", "execute", &["cell_index"], crate::tools::notebook::preflight),
            ("Process", "list", &[], crate::tools::process::preflight),
            ("Process", "poll", &["session_id"], crate::tools::process::preflight),
            ("Process", "wait", &["session_id"], crate::tools::process::preflight),
            ("Process", "kill", &["session_id"], crate::tools::process::preflight),
            ("Process", "submit", &["session_id", "data"], crate::tools::process::preflight),
            ("Process", "canary", &["session_id"], crate::tools::process::preflight),
            ("Canary", "create", &["name", "target_type", "target", "interval_sec"], crate::tools::canary::actions::preflight),
            ("Canary", "poll", &["name"], crate::tools::canary::actions::preflight),
            ("Canary", "kill", &["name"], crate::tools::canary::actions::preflight),
            ("Canary", "update", &["name"], crate::tools::canary::actions::preflight),
            ("Canary", "clear", &["name"], crate::tools::canary::actions::preflight),
            ("Canary", "list", &[], crate::tools::canary::actions::preflight),
        ];
        for (tool, action, required, check) in cases {
            let args = json!({"action": action, "path": "book.ipynb", "name": "checkpoint", "cell_index": 0, "content": "", "session_id": "job", "data": "input", "target_type": "file", "target": "observed.txt", "interval_sec": 15});
            assert!(check(&args).is_ok(), "{tool} {action}: the complete control was refused");
            for field in *required {
                let mut missing = args.clone();
                missing.as_object_mut().unwrap().remove(*field);
                let said = check(&missing).expect_err("a required action field was not enforced");
                assert!(said.contains(field), "{tool} {action}: {said}");
            }
            let description = find(tool)["function"]["description"].as_str().unwrap().to_string();
            let fields = if required.is_empty() { "no further arguments".to_string() } else { required.join(", ") };
            assert!(description.contains(&format!("{action} ({fields})")), "{tool}: its enforced action fields are not described: {description}");
        }
    }

    #[test]
    fn memory_tells_the_model_what_each_action_requires() {
        let desc = find("memory")["function"]["description"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            desc.contains("write (topic, description, content)"),
            "{desc}"
        );
        assert!(desc.contains("search (query)"), "{desc}");
        assert!(desc.contains("list (no further arguments)"), "{desc}");
    }

    #[test]
    fn every_description_names_its_always_required_arguments() {
        let read = find("Read")["function"]["description"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(read.contains("Always required: path"), "{read}");
    }

    #[test]
    fn bash_describes_the_local_socket_boundary_and_the_operators_terminal() {
        let bash = find("Bash");
        assert_eq!(bash["function"]["name"], "Bash");
        assert!(bash["function"]["parameters"]["required"].as_array().unwrap().contains(&Value::from("command")));
        let description = bash["function"]["description"].as_str().unwrap();
        assert!(description.contains("A sandboxed command cannot open a local Unix socket; the operator runs such commands in their own terminal."), "the model has no socket boundary or operator remedy: {description}");
    }

    #[test]
    fn bash_manual_names_the_local_socket_boundary_and_the_operators_terminal() {
        let manual = include_str!("../../docs/manual.md");
        let bash = manual.split("### Bash\n").nth(1).unwrap().split("\n### ").next().unwrap();
        assert!(bash.contains("Supply `command` as a string"));
        assert!(bash.contains("A sandboxed command cannot open a local Unix socket; the operator runs such commands in their own terminal."), "the Bash section has no socket boundary or operator remedy");
    }

    #[test]
    fn every_definition_is_shaped_the_way_openai_expects() {
        for def in native() {
            assert_eq!(def["type"], "function");
            let f = &def["function"];
            assert!(f["name"].as_str().is_some_and(|n| !n.is_empty()));
            assert!(f["description"].as_str().is_some_and(|d| !d.is_empty()));
            assert_eq!(f["parameters"]["type"], "object");
            assert!(f["parameters"]["properties"].is_object());
            assert!(f["parameters"]["required"].is_array());
        }
    }

    #[test]
    fn read_carries_its_path_argument_and_marks_it_required() {
        let read = find("Read");
        let params = &read["function"]["parameters"];
        assert_eq!(params["properties"]["path"]["type"], "string");
        assert!(
            params["required"]
                .as_array()
                .unwrap()
                .contains(&Value::from("path")),
            "{params}"
        );
    }

    #[test]
    fn an_enum_argument_reaches_the_model_as_an_enum() {
        let grep = find("Grep");
        let target = &grep["function"]["parameters"]["properties"]["target"];
        assert_eq!(target["type"], "string");
        let values = target["enum"].as_array().expect("enum values");
        assert!(values.contains(&Value::from("content")));
        assert!(values.contains(&Value::from("files")));
    }

    #[test]
    fn an_argument_with_a_default_is_not_demanded_of_the_model() {
        for def in native() {
            let params = &def["function"]["parameters"];
            let required: Vec<&str> = params["required"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .collect();
            for name in required {
                let prop = &params["properties"][name];
                assert!(
                    prop.get("default").is_none(),
                    "{} demands {name} and also defaults it",
                    def["function"]["name"]
                );
            }
        }
    }

    #[test]
    fn every_surfaced_tool_can_be_validated_by_the_schema_it_was_built_from() {
        for def in native() {
            let name = def["function"]["name"].as_str().unwrap();
            assert!(
                super::super::schema::schema(name).is_some(),
                "{name} was surfaced with no schema behind it"
            );
        }
    }
}
