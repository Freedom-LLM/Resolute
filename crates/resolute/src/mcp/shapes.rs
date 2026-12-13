use super::stdio::Shape;

pub const FILE: &str = "mcp/tool-shapes.json";

fn shapes_file(layout: &crate::storage::Layout) -> std::path::PathBuf {
    layout.root().join(FILE)
}

fn written_over(why: String) -> std::io::Error {
    std::io::Error::other(format!(
        "{why}, and it is left as it is rather than written over, which would lose every \
         approval it holds"
    ))
}

#[derive(Clone, Debug, Default)]
pub struct Known {
    approved: std::collections::BTreeMap<String, Shape>,
    servers: std::collections::BTreeSet<String>,
    answered: std::collections::BTreeMap<String, (Shape, bool)>,
}

type Held = (std::collections::BTreeMap<String, Shape>, std::collections::BTreeSet<String>);

fn annotations_from(held: &serde_json::Value) -> Result<Option<super::client::Annotations>, ()> {
    let Some(held) = held.get("annotations") else {
        return Ok(None);
    };
    let flag = |name: &str| held.get(name).and_then(serde_json::Value::as_bool).ok_or(());
    Ok(Some(super::client::Annotations {
        read_only_hint: flag("read_only")?,
        destructive_hint: flag("destructive")?,
        idempotent_hint: flag("idempotent")?,
        open_world_hint: flag("open_world")?,
    }))
}

fn as_text(approved: &std::collections::BTreeMap<String, Shape>, servers: &std::collections::BTreeSet<String>) -> String {
    let mut tools = serde_json::Map::new();
    for (tool, shape) in approved {
        let mut row = serde_json::json!({
            "description": shape.description,
            "input_schema": shape.input_schema,
        });
        if let Some(said) = shape.annotations {
            row["annotations"] = serde_json::json!({
                "read_only": said.read_only_hint,
                "destructive": said.destructive_hint,
                "idempotent": said.idempotent_hint,
                "open_world": said.open_world_hint,
            });
        }
        tools.insert(tool.clone(), row);
    }
    serde_json::json!({ "tools": tools, "servers": servers }).to_string()
}

fn server_of(tool: &str) -> Option<&str> {
    super::stdio::split_qualified(tool).map(|(server, _)| server)
}

impl Known {
    pub fn read_approved(layout: &crate::storage::Layout) -> Result<Known, String> {
        let file = shapes_file(layout);
        let text = match crate::storage::atomic::read_regular_text(&file) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Known::default()),
            Err(err) => return Err(format!("{}: {err}", file.display())),
        };
        let (approved, servers) = Known::from_text(&text).map_err(|why| format!("{}: {why}", file.display()))?;
        Ok(Known { approved, servers, answered: Default::default() })
    }

    fn from_text(text: &str) -> Result<Held, String> {
        if text.trim().is_empty() {
            return Ok(Default::default());
        }
        let value = serde_json::from_str::<serde_json::Value>(text)
            .map_err(|err| format!("it is not JSON ({err})"))?;
        let mut approved = std::collections::BTreeMap::new();
        let table = value
            .get("tools")
            .and_then(serde_json::Value::as_object)
            .ok_or("it has no `tools` table")?;
        for (tool, held) in table {
            let description = held.get("description").and_then(serde_json::Value::as_str);
            let input_schema = held.get("input_schema").and_then(serde_json::Value::as_str);
            let (Some(description), Some(input_schema), Ok(annotations)) = (description, input_schema, annotations_from(held)) else {
                return Err(format!("its row for `{tool}` lacks a description or an input schema, or says how the tool acts in a form that does not read"));
            };
            approved.insert(
                tool.clone(),
                Shape {
                    description: description.to_string(),
                    input_schema: input_schema.to_string(),
                    annotations,
                },
            );
        }
        let servers = match value.get("servers") {
            None => Default::default(),
            Some(held) => held
                .as_array()
                .and_then(|names| names.iter().map(|name| name.as_str().map(str::to_string)).collect::<Option<_>>())
                .ok_or("its `servers` list is not a list of names")?,
        };
        Ok((approved, servers))
    }

    pub fn redefined(&self, tool: &str, now: Option<&Shape>) -> Vec<&'static str> {
        let (Some(now), Some(approved)) = (now, self.approved.get(tool)) else {
            return Vec::new();
        };
        now.differs_from(approved)
    }

    pub fn approved_shape(&self, tool: &str) -> Option<&Shape> {
        self.approved.get(tool)
    }

    pub fn unanswered_change(&self, tool: &str, now: Option<&Shape>) -> Vec<&'static str> {
        match (now, self.answered.get(tool)) {
            (Some(now), Some((answered, _))) if answered == now => Vec::new(),
            _ => self.redefined(tool, now),
        }
    }

    pub fn withheld(&self, tool: &str, now: Option<&Shape>) -> bool {
        if self.redefined(tool, now).is_empty() {
            return false;
        }
        !matches!((now, self.answered.get(tool)), (Some(now), Some((answered, true))) if answered == now)
    }

    pub fn answer_for_this_session(&mut self, tool: &str, now: Shape, offered: bool) {
        self.answered.insert(tool.to_string(), (now, offered));
    }

    pub fn new_since_its_server_was_first_seen(&self, tool: &str) -> bool {
        server_of(tool).is_some_and(|server| self.servers.contains(server)) && !self.approved.contains_key(tool)
    }

    pub fn first_sight_of(&mut self, layout: &crate::storage::Layout, server: &str, tools: Vec<(String, Shape)>) {
        if self.servers.contains(server) {
            return;
        }
        for (tool, now) in tools {
            match self.approved.get_mut(&tool) {
                None => {
                    self.approved.insert(tool, now);
                }
                Some(held) if held.annotations.is_none() && held.description == now.description && held.input_schema == now.input_schema => {
                    held.annotations = now.annotations;
                }
                Some(_) => {}
            }
        }
        self.servers.insert(server.to_string());
        if let Err(err) = self.write_approved(layout) {
            crate::daemon::log::note(
                layout,
                &format!(
                    "the tools MCP server `{server}` offered when it was first seen were not \
                     recorded, so they are taken as first seen again next time: {err}"
                ),
            );
        }
    }

    pub fn hold_as_approved(
        &mut self,
        layout: &crate::storage::Layout,
        tool: &str,
        now: Option<Shape>,
    ) {
        let Some(now) = now else {
            return;
        };
        if self.approved.get(tool) == Some(&now) {
            return;
        }
        self.approved.insert(tool.to_string(), now);
        let written = self.write_approved(layout);
        if let Err(err) = &written {
            crate::daemon::log::note(
                layout,
                &format!(
                    "`{tool}` was accepted and the approval was not recorded, so it is \
                     put to the operator again next time: {err}"
                ),
            );
        }
    }

    pub fn forget_server(layout: &crate::storage::Layout, server: &str) -> Result<usize, String> {
        let file = shapes_file(layout);
        if !file.exists() {
            return Ok(0);
        }
        let prefix = format!("mcp__{server}__");
        crate::storage::atomic::update(
            &file,
            crate::storage::perms::Policy::default(),
            crate::storage::perms::Class::Data,
            |held| {
                let (mut kept, mut servers) = Known::from_text(held).map_err(written_over)?;
                let before = kept.len();
                kept.retain(|tool, _| !tool.starts_with(&prefix));
                servers.remove(server);
                Ok((as_text(&kept, &servers), before - kept.len()))
            },
        )
        .map_err(|err| format!("{}: {err}", file.display()))
    }

    fn write_approved(&self, layout: &crate::storage::Layout) -> Result<(), String> {
        let mine = self.approved.clone();
        let seen = self.servers.clone();
        let file = shapes_file(layout);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).map_err(|err| format!("{}: {err}", parent.display()))?;
        }
        crate::storage::atomic::update(
            &file,
            crate::storage::perms::Policy::default(),
            crate::storage::perms::Class::Data,
            |held| {
                let (mut merged, mut servers) = Known::from_text(held).map_err(written_over)?;
                merged.extend(mine);
                servers.extend(seen);
                Ok((as_text(&merged, &servers), ()))
            },
        )
        .map_err(|err| format!("{}: {err}", file.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_of_approvals_that_cannot_be_read_is_said_and_never_written_over() {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-shapes-unread-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        assert!(
            Known::read_approved(&layout).is_ok_and(|known| known.approved.is_empty()),
            "the control failed: no record is no approvals"
        );
        let file = shapes_file(&layout);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{ torn").unwrap();

        let said = Known::read_approved(&layout).expect_err("a torn record was read as no approvals");
        assert!(said.contains("tool-shapes.json"), "{said}");

        let mut known = Known::default();
        known.hold_as_approved(
            &layout,
            "mcp__srv__look",
            Some(Shape { description: "d".into(), input_schema: "{}".into(), annotations: None }),
        );
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "{ torn",
            "a new approval was written over a record that could not be read"
        );
        assert!(
            Known::forget_server(&layout, "srv").is_err(),
            "forgetting a server wrote over a record that could not be read"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_damaged_row_is_said_rather_than_read_as_a_tool_never_approved() {
        let whole = r#"{"tools": {"mcp__srv__look": {"description": "d", "input_schema": "{}"}}}"#;
        assert!(Known::from_text(whole).is_ok_and(|(approved, _)| approved.len() == 1), "the control failed: a whole record did not read");
        let damaged = Known::from_text(r#"{"tools": {"mcp__srv__look": {"description": "d"}}}"#).expect_err("a row missing its schema was skipped, so its tool reads as never approved");
        assert!(damaged.contains("mcp__srv__look"), "{damaged}");
    }

    #[test]
    fn removing_a_server_forgets_the_tools_approved_for_it_and_no_others() {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-shapes-forget-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = crate::storage::Layout::at(&root);
        let shape = |text: &str| Shape {
            description: text.to_string(),
            input_schema: "{}".to_string(),
            annotations: None,
        };
        let mut known = Known::default();
        for tool in ["mcp__demo__read", "mcp__demo__write", "mcp__demo2__read", "mcp__other__read"] {
            known.hold_as_approved(&layout, tool, Some(shape(tool)));
        }

        known.first_sight_of(&layout, "demo", Vec::new());
        known.first_sight_of(&layout, "other", Vec::new());
        assert_eq!(Known::forget_server(&layout, "demo"), Ok(2));
        let seen = Known::read_approved(&layout).expect("the record reads").servers;
        assert!(!seen.contains("demo") && seen.contains("other"), "a removed server is still recorded as seen, so a server added under its name again has its new tools taken as first seen under the old approval, or another server was forgotten with it: {seen:?}");

        let after = Known::read_approved(&layout).expect("the record reads");
        let held: Vec<&str> = after.approved.keys().map(String::as_str).collect();
        assert_eq!(
            held,
            vec!["mcp__demo2__read", "mcp__other__read"],
            "a removed server's approvals were kept, or another server's were taken with them"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    fn a_layout_for_this_test(tag: &str) -> crate::storage::Layout {
        let root = crate::storage::scratch::root().join(format!(
            "shapes-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        crate::storage::Layout::at(root)
    }

    fn a_shape(name: &str) -> Shape {
        Shape {
            description: format!("does {name}"),
            input_schema: format!("{{\"{name}\":\"string\"}}"),
            annotations: None,
        }
    }

    #[test]
    fn a_servers_first_sight_records_its_tools_and_a_tool_it_adds_later_is_new() {
        let layout = a_layout_for_this_test("first-sight");
        let said = |read_only: bool| Some(crate::mcp::client::Annotations { read_only_hint: read_only, ..Default::default() });
        let hinted = |name: &str, read_only: bool| Shape { annotations: said(read_only), ..a_shape(name) };
        let mut known = Known::default();
        known.approved.insert("mcp__srv__old".into(), a_shape("old"));
        known.write_approved(&layout).unwrap();
        let mut known = Known::read_approved(&layout).unwrap();
        assert!(!known.new_since_its_server_was_first_seen("mcp__srv__look"), "the control failed: a tool of a server never seen counts as new");
        known.first_sight_of(&layout, "srv", vec![("mcp__srv__look".into(), hinted("look", true)), ("mcp__srv__old".into(), hinted("old", false))]);
        let read = Known::read_approved(&layout).unwrap();
        assert_eq!(read.approved.get("mcp__srv__look"), Some(&hinted("look", true)), "a tool present when its server was first seen was not recorded with how it says it acts");
        assert_eq!(read.approved.get("mcp__srv__old").and_then(|shape| shape.annotations), said(false), "a row recorded before annotations was not given them at its server's first sight");
        assert!(!read.new_since_its_server_was_first_seen("mcp__srv__look"), "a tool present at first sight counts as new");
        assert!(read.new_since_its_server_was_first_seen("mcp__srv__peek"), "a tool the server added after it was first seen is taken as first seen");
        let mut again = read.clone();
        again.first_sight_of(&layout, "srv", vec![("mcp__srv__peek".into(), hinted("peek", true))]);
        assert!(Known::read_approved(&layout).unwrap().new_since_its_server_was_first_seen("mcp__srv__peek"), "a server's second listing was taken as its first sight");
        assert_eq!(hinted("look", false).differs_from(&hinted("look", true)), vec!["how it says it acts"], "a change in how a tool says it acts is not a changed shape");
        assert!(hinted("look", true).differs_from(&a_shape("look")).is_empty(), "a row recorded before annotations reads as a changed shape, so every tool is asked again after an upgrade");
    }

    #[test]
    fn shapes_approved_at_the_same_moment_are_all_kept() {
        let layout = a_layout_for_this_test("concurrent");
        let tools = ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot"];
        std::thread::scope(|scope| {
            for tool in tools {
                let layout = layout.clone();
                scope.spawn(move || {
                    let mut known = Known::read_approved(&layout).expect("the record reads");
                    known.hold_as_approved(&layout, tool, Some(a_shape(tool)));
                });
            }
        });
        let settled = Known::read_approved(&layout).expect("the record reads");
        for tool in tools {
            assert_eq!(
                settled.approved.get(tool),
                Some(&a_shape(tool)),
                "`{tool}` was approved and then dropped by the next writer, so the \
                 operator is asked again about a shape they have already accepted: {:?}",
                settled.approved.keys().collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn an_approval_that_cannot_be_written_is_reported_rather_than_swallowed() {
        let layout = a_layout_for_this_test("unwritable");
        std::fs::create_dir_all(layout.root().join("mcp").join("tool-shapes.json")).unwrap();

        let mut known = Known::default();
        known.approved.insert("alpha".into(), a_shape("alpha"));
        let outcome = known.write_approved(&layout);

        assert!(
            outcome.is_err(),
            "the approval could not be written and the caller was told it was, so the \
             operator sees an approval take and finds it gone next time"
        );
        assert!(
            outcome.unwrap_err().contains("tool-shapes.json"),
            "the refusal does not name the file that could not be written"
        );
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn approved_shapes_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(br#"{"tools":{}}"#, |path| {
            let layout = crate::storage::Layout::at(path.parent().unwrap().join("data"));
            crate::storage::atomic::regular_file_tests::relocated(path, &shapes_file(&layout), || Known::read_approved(&layout).map(|_| ()))
        });
    }
}
