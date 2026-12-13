#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use std::path::PathBuf;

const NOBODY_SENDS: &[(&str, &str)] = &[
];

const SENT_THROUGH_A_VARIABLE: &[(&str, &str, &str)] = &[
    (
        "ProviderReach",
        "dashboard/src/components/SettingsProviders.tsx",
        "one function sends either this or `provider.save`, taking which as an \
         argument, so the name reaches the wire through a variable rather than as a \
         literal beside `type:`",
    ),
    (
        "ProviderSave",
        "dashboard/src/components/SettingsProviders.tsx",
        "the same function, taking which of the two to send as an argument",
    ),
];

const NOBODY_READS: &[(&str, &str)] = &[];

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("the crate lives at <repo>/crates/resolute")
        .to_path_buf()
}

fn protocol() -> String {
    reads::must_read(&repository().join("crates/resolute/src/daemon/protocol.rs"))
}

fn variants(after: &str) -> Vec<String> {
    variants_in(&protocol(), after)
}

fn variants_in(text: &str, after: &str) -> Vec<String> {
    let named = after.strip_prefix("pub enum ").and_then(|tail| tail.split_whitespace().next())
        .expect("the gate names a public enum");
    let parsed = syn::parse_file(text).unwrap_or_else(|error| panic!("the protocol source cannot be parsed: {error}"));
    let item = parsed.items.into_iter().find_map(|item| match item {
        syn::Item::Enum(item) if item.ident == named => Some(item),
        _ => None,
    }).unwrap_or_else(|| panic!("`{after}` could not be found in the protocol"));
    let out: Vec<String> = item.variants.into_iter().map(|variant| variant.ident.to_string()).collect();
    assert!(
        out.len() > 5,
        "only {} variant(s) read out of `{after}`, so this gate is aimed at nothing: \
         {out:?}",
        out.len()
    );
    out
}

fn crate_sources() -> Vec<(String, String)> {
    let root = repository().join("crates/resolute/src");
    let mut files = Vec::new();
    walk(&root, &mut files);
    assert!(
        files.len() > 100,
        "the crate walk read {} file(s), so a message something sends would read as \
         one nobody sends",
        files.len()
    );
    files
        .into_iter()
        .map(|path| {
            let rel = path
                .strip_prefix(&root)
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();
            let text = reads::must_read(&path);
            (rel, source::strip_test_blocks(&text))
        })
        .collect()
}

fn walk(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out);
        } else if path.extension().is_some_and(|held| held == "rs") {
            out.push(path);
        }
    }
}

fn front_end() -> String {
    let root = repository().join("dashboard/src");
    let mut files = Vec::new();
    walk_any(&root, &mut files);
    assert!(
        files.len() > 20,
        "the front-end walk read {} file(s), so a message the page handles would read \
         as one nobody handles",
        files.len()
    );
    files
        .iter()
        .map(|path| reads::must_read(path))
        .collect::<Vec<_>>()
        .join("\n")
}

fn shipped_bundle() -> String {
    let text = reads::must_read(
        &repository().join("crates/resolute/assets/dashboard/assets/index.js"),
    );
    assert!(
        text.len() > 100_000,
        "the shipped bundle read as {} bytes, so a name missing from it proves nothing",
        text.len()
    );
    text
}

fn bundle_carries(bundle: &str, wire: &str) -> bool {
    bundle.contains(&format!("\"{wire}\"")) || bundle.contains(&format!("'{wire}'"))
}

fn walk_any(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            walk_any(&path, out);
        } else {
            let named = path.to_string_lossy().to_string();
            if named.ends_with(".ts") || named.ends_with(".tsx") {
                out.push(path);
            }
        }
    }
}

fn names(src: &str, named: &str) -> bool {
    let src = source::code_only(src);
    src.match_indices(named).any(|(at, _)| {
        let left = src[..at].chars().next_back()
            .is_none_or(|c| !c.is_alphanumeric() && c != '_');
        left && src[at + named.len()..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_')
    })
}

fn page_carries(page: &str, wire: &str) -> bool {
    [
        format!("type: '{wire}'"),
        format!("type === '{wire}'"),
        format!("type !== '{wire}'"),
        format!("type: \"{wire}\""),
        format!("type === \"{wire}\""),
        format!("type !== \"{wire}\""),
    ]
    .iter()
    .any(|form| page.contains(form))
}

fn wire_name(kind: &str, variant: &str) -> String {
    let text = protocol();
    let named = format!("{kind}::{variant}");
    let mut names = Vec::new();
    for (at, _) in text.match_indices(&named) {
        let after = &text[at + named.len()..];
        if after
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            continue;
        }
        let stop = [
            "\n            ClientMessage::",
            "\n            ServerMessage::",
        ]
        .iter()
        .filter_map(|next| after.find(next))
        .min()
        .unwrap_or(after.len());
        let window = &after[..stop];
        let Some(open) = window.find("\"type\": \"") else {
            continue;
        };
        let rest = &window[open + "\"type\": \"".len()..];
        if let Some(end) = rest.find('"') {
            names.push(rest[..end].to_string());
        }
    }
    names.into_iter().next().unwrap_or_default()
}

#[test]
fn every_client_message_the_daemon_parses_is_one_something_sends() {
    let sources = crate_sources();
    let page = front_end();
    let bundle = shipped_bundle();
    let mut unsent = Vec::new();
    for variant in variants("pub enum ClientMessage {") {
        let named = format!("ClientMessage::{variant}");
        let sent_in_crate = sources.iter().any(|(rel, src)| {
            rel != "daemon/protocol.rs" && rel != "daemon/conn.rs" && rel != "daemon/levels.rs" && names(src, &named)
        });
        let wire = wire_name("ClientMessage", &variant);
        let sent_by_page =
            !wire.is_empty() && page_carries(&page, &wire) && bundle_carries(&bundle, &wire);
        let through_a_variable = SENT_THROUGH_A_VARIABLE
            .iter()
            .any(|(held, _, _)| *held == variant)
            && bundle_carries(&bundle, &wire);
        if !sent_in_crate
            && !sent_by_page
            && !through_a_variable
            && !NOBODY_SENDS.iter().any(|(held, _)| *held == variant)
        {
            unsent.push(variant);
        }
    }
    assert!(
        unsent.is_empty(),
        "\n\nThe daemon parses and handles these messages and nothing in the binary or \
         the page sends one, so the handler answers a question nobody asks:\n\n  {}\n\n\
         Send it, delete it, or give it a row in NOBODY_SENDS saying which client is \
         expected to.\n",
        unsent.join("\n  ")
    );
}

#[test]
fn every_server_message_the_daemon_sends_is_one_a_client_reads() {
    let sources = crate_sources();
    let page = front_end();
    let bundle = shipped_bundle();
    let mut unread = Vec::new();
    for variant in variants("pub enum ServerMessage {") {
        if NOBODY_READS.iter().any(|(held, _)| *held == variant) {
            continue;
        }
        let named = format!("ServerMessage::{variant}");
        let read_by_cli = sources
            .iter()
            .any(|(rel, src)| rel.starts_with("cli/") && names(src, &named));
        let wire = wire_name("ServerMessage", &variant);
        let read_by_page =
            !wire.is_empty() && page_carries(&page, &wire) && bundle_carries(&bundle, &wire);
        if !read_by_cli && !read_by_page {
            unread.push(variant);
        }
    }
    assert!(
        unread.is_empty(),
        "\n\nThe daemon sends these and no client does anything with one, so what the \
         daemon reports goes nowhere:\n\n  {}\n\n\
         Read it, stop sending it, or give it a row in NOBODY_READS saying why one \
         client can do without it.\n",
        unread.join("\n  ")
    );
}

#[test]
fn a_row_that_no_longer_names_a_message_fails() {
    let client = variants("pub enum ClientMessage {");
    let server = variants("pub enum ServerMessage {");
    for (variant, why) in NOBODY_SENDS {
        assert!(
            client.contains(&variant.to_string()),
            "NOBODY_SENDS excuses `{variant}` because {why}, and the protocol no longer \
             declares it, so the row outlives what it excused"
        );
    }
    for (variant, path, why) in SENT_THROUGH_A_VARIABLE {
        assert!(
            client.contains(&variant.to_string()),
            "SENT_THROUGH_A_VARIABLE names `{variant}`, which the protocol does not \
             declare, so the row stands for nothing"
        );
        let source = reads::must_read(&repository().join(path));
        let wire = wire_name("ClientMessage", variant);
        assert!(
            !wire.is_empty() && source.contains(&format!("'{wire}'")),
            "`{variant}` is excused because {why}, and `{path}` does not name \
             `{wire}` at all, so nothing there sends it"
        );
        assert!(
            bundle_carries(&shipped_bundle(), &wire),
            "`{variant}` is excused because {why}, and the shipped bundle does not carry \
             `{wire}`, so the page the binary serves never sends it"
        );
    }
    for (variant, why) in NOBODY_READS {
        assert!(
            server.contains(&variant.to_string()),
            "NOBODY_READS excuses `{variant}` because {why}, and the protocol no longer \
             declares it, so the row outlives what it excused"
        );
    }
}

fn documented_wire_names() -> Vec<String> {
    let api = reads::must_read(&repository().join("crates/resolute/docs").join("api.md"));
    let (_, tail) = api
        .split_once("Message shapes are in")
        .expect("the document points an integrator at the normative definition");
    let (list, _) = tail
        .split_once("\n\n`resolute run --json`")
        .expect("the list of message shapes is closed");
    let mut out = Vec::new();
    for line in list.lines() {
        let Some(rest) = line.strip_prefix("- **") else {
            continue;
        };
        let Some((named, _)) = rest.split_once("**") else {
            continue;
        };
        for one in named.split('/') {
            let one = one.trim();
            if !one.is_empty() {
                out.push(one.to_string());
            }
        }
    }
    out
}

fn undeclared(named: &[String], declared: &[String]) -> Vec<String> {
    named
        .iter()
        .filter(|one| !declared.contains(one))
        .cloned()
        .collect()
}

const DOCUMENTED: &[&str] = &[
    "SessionStart",
    "Attached",
    "SessionAttach",
    "Detach",
    "Input",
    "TurnStop",
    "ControlTake",
    "Event",
    "PermRequest",
    "PermDecide",
    "PermResolved",
    "Said",
    "SessionGrants",
    "GrantRevoke",
    "Closed",
    "Error",
];

#[test]
fn every_message_the_document_names_is_one_the_protocol_declares() {
    let named = documented_wire_names();
    let expected: Vec<String> = DOCUMENTED.iter().map(|one| (*one).to_string()).collect();
    assert_eq!(
        named, expected,
        "the list an integrator reads is not the list this gate holds against the \
         protocol, so a message dropped from the document costs nothing"
    );

    let protocol = protocol();
    assert!(
        protocol.contains("pub enum ClientMessage"),
        "the protocol declares no client message"
    );
    let declared: Vec<String> = variants("pub enum ClientMessage")
        .into_iter()
        .chain(variants("pub enum ServerMessage"))
        .collect();
    assert!(
        declared.len() > 20,
        "only {} variant(s) were read out of the protocol",
        declared.len()
    );

    let absent = undeclared(&named, &declared);
    assert!(
        absent.is_empty(),
        "the document sends an integrator to the protocol as the normative \
         definition and then names messages it does not declare, so a search for \
         the document's own vocabulary finds nothing: {absent:?}"
    );
}

#[test]
fn control_a_documented_name_the_protocol_does_not_declare_is_reported() {
    let declared = ["SessionAttach".to_string(), "Detach".to_string()];
    let named = [
        "SessionAttach".to_string(),
        "NotAMessageAnythingDeclares".to_string(),
    ];
    let absent = undeclared(&named, &declared);
    assert_eq!(
        absent,
        vec!["NotAMessageAnythingDeclares".to_string()],
        "the walk reports {absent:?}, so it either misses a name the protocol does \
         not declare or reports one it does"
    );
}

#[test]
fn a_reference_names_the_whole_message_type_and_variant() {
    for kind in ["ClientMessage", "ServerMessage"] {
        let named = format!("{kind}::Ready");
        assert!(names(&format!("crate::daemon::{named} {{}}"), &named));
        assert!(names(&format!("{named},"), &named));
        for text in [format!("Other{named}"), format!("_{named}"), format!("é{named}"), format!("{named}Again")] {
            assert!(!names(&text, &named), "unrelated reference {text}");
        }
    }
}

#[test]
fn quoted_examples_and_comments_are_not_message_references() {
    for text in [
        r#"const EXAMPLE: &str = "ClientMessage::Ready";"#,
        r###"const EXAMPLE: &str = r##"ClientMessage::Ready"##;"###,
        "// ClientMessage::Ready\nlet value = 1;",
        "/* outer /* nested */ ClientMessage::Ready */",
        r#"let value = "escaped \" ClientMessage::Ready";"#,
    ] {
        assert!(!names(text, "ClientMessage::Ready"), "inert example {text}");
        assert!(names(&format!("{text}\nlet value = ClientMessage::Ready;"), "ClientMessage::Ready"));
    }
    assert!(names("fn send<'a>(value: &'a str) { ClientMessage::Ready; }", "ClientMessage::Ready"));
}

#[test]
fn a_wrapped_field_type_is_not_another_message_variant() {
    let text = protocol();
    let wrapped = text.replacen("        project_path: String,", "        project_path:\n            String,", 1);
    assert_ne!(text, wrapped, "the field fixture did not wrap anything");
    assert_eq!(variants_in(&wrapped, "pub enum ClientMessage {"), variants_in(&text, "pub enum ClientMessage {"));
}

#[test]
fn variant_syntax_does_not_depend_on_line_layout_or_field_shapes() {
    let text = r#"
        pub enum Message {
            Start { project_path:
                String, nested: Option<Result<String, Error>> },
            Tuple(String, Option<u32>),
            #[serde(rename = "ready")]
            Ready,
            A, B,
            C = 5,
            D,
        }
    "#;
    assert_eq!(variants_in(text, "pub enum Message {"), vec!["Start", "Tuple", "Ready", "A", "B", "C", "D"]);
    assert!(std::panic::catch_unwind(|| variants_in("pub enum Message {", "pub enum Message {")).is_err());
}

fn table_names(api: &str, heading: &str) -> Vec<String> {
    let section = api.split_once(heading).unwrap_or_else(|| panic!("the API reference has no {heading} registry")).1;
    let section = section.split("\n### ").next().unwrap();
    section.lines().skip_while(|line| !line.starts_with("| ")).take_while(|line| line.starts_with('|')).filter_map(|line| line.strip_prefix("| `").and_then(|tail| tail.split_once('`')).map(|(name, _)| name.to_string())).collect()
}

fn literal_patterns(pattern: &syn::Pat, names: &mut Vec<String>) {
    match pattern {
        syn::Pat::Lit(value) => if let syn::Lit::Str(value) = &value.lit { names.push(value.value()); },
        syn::Pat::Or(value) => for case in &value.cases { literal_patterns(case, names); },
        _ => {}
    }
}

fn accepted_names(text: &str, receiver: &str) -> Vec<String> {
    struct Walk<'a> { receiver: &'a str, names: Vec<String> }
    impl<'ast> syn::visit::Visit<'ast> for Walk<'_> {
        fn visit_expr_match(&mut self, node: &'ast syn::ExprMatch) {
            if let syn::Expr::MethodCall(call) = node.expr.as_ref() {
                let selected = match call.receiver.as_ref() {
                    syn::Expr::Path(path) => path.path.is_ident(self.receiver),
                    syn::Expr::Field(field) => matches!(&field.member, syn::Member::Named(name) if name == self.receiver),
                    _ => false,
                };
                if call.method == "as_str" && selected {
                    for arm in &node.arms { literal_patterns(&arm.pat, &mut self.names); }
                }
            }
            syn::visit::visit_expr_match(self, node);
        }
    }
    let parsed = syn::parse_file(text).expect("the accepted-message source parses");
    let mut walk = Walk { receiver, names: Vec::new() };
    syn::visit::Visit::visit_file(&mut walk, &parsed);
    walk.names.sort();
    walk.names.dedup();
    walk.names
}

fn same_registry(actual: &[String], documented: &[String], surface: &str) {
    let absent = undeclared(actual, documented);
    let invented = undeclared(documented, actual);
    assert!(absent.is_empty() && invented.is_empty(), "{surface}: accepted but undocumented {absent:?}; documented but not accepted {invented:?}");
}

#[test]
fn every_accepted_daemon_frame_has_an_api_entry_and_every_entry_is_accepted() {
    let api = reads::must_read(&repository().join("crates/resolute/docs/api.md"));
    let text = source::strip_test_blocks(&protocol());
    let client = text.split_once("pub fn parse(line: &str) -> Result<ClientMessage, String>").unwrap().1.split_once("impl ServerMessage").unwrap().0;
    let server = text.split_once("pub fn parse(line: &str) -> Result<ServerMessage, String>").unwrap().1;
    let clients = accepted_names(&format!("fn parse() {{ {client}"), "kind");
    let servers = accepted_names(&format!("fn parse() {{ {server}"), "kind");
    assert!(clients.len() > 60 && servers.len() >= 20, "the frame walk missed its registries");
    same_registry(&clients, &table_names(&api, "### Client messages"), "client frames");
    same_registry(&servers, &table_names(&api, "### Server messages"), "server frames");
}

#[test]
fn every_mcp_method_and_page_route_has_an_api_entry() {
    let api = reads::must_read(&repository().join("crates/resolute/docs/api.md"));
    let provider = reads::must_read(&repository().join("crates/resolute/src/mcp/provider.rs"));
    let mut methods = accepted_names(&source::strip_test_blocks(&provider), "method");
    methods.push(resolute::mcp::roots::METHOD.to_string());
    methods.sort();
    methods.dedup();
    assert!(methods.len() > 25, "the MCP walk missed the provider methods");
    same_registry(&methods, &table_names(&api, "### MCP methods"), "MCP methods");
}

#[test]
fn every_page_route_has_an_api_entry() {
    let api = reads::must_read(&repository().join("crates/resolute/docs/api.md"));
    let routes: Vec<_> = resolute::daemon::dashboard::ROUTES.iter().map(|route| route.as_str().to_string()).collect();
    let dashboard = reads::must_read(&repository().join("crates/resolute/src/daemon/dashboard.rs"));
    assert_eq!(routes.len(), variants_in(&dashboard, "pub enum Route").len(), "an HTTP route is declared without joining the public registry");
    assert!(routes.len() >= 7, "the page route registry is empty");
    same_registry(&routes, &table_names(&api, "### Page HTTP routes"), "page HTTP routes");
}

#[test]
fn an_undocumented_parser_alias_is_reported_without_an_enum_change() {
    let sample = r#"fn parse(kind: &str) { match kind.as_str() { "version" | "version.more" => (), _ => () } }"#;
    let accepted = accepted_names(sample, "kind");
    let documented = vec!["version".to_string()];
    assert_eq!(undeclared(&accepted, &documented), vec!["version.more"]);
    assert!(std::panic::catch_unwind(|| same_registry(&accepted, &documented, "control")).is_err());
}

#[test]
fn the_api_names_the_tool_argument_object_and_notification_behavior() {
    let api = reads::must_read(&repository().join("crates/resolute/docs/api.md"));
    assert!(api.contains("`{session_id, tool, arguments}`"), "the native-tool example does not name the arguments field the provider reads");
    assert!(api.contains("Notifications are ignored without executing their method"), "the API does not say a notification performs no operation");
}

#[test]
fn every_client_entry_names_its_level_and_shared_refusal_contract() {
    let api = reads::must_read(&repository().join("crates/resolute/docs/api.md"));
    let section = api.split_once("### Client messages").unwrap().1.split_once("### Server messages").unwrap().0;
    for row in section.lines().filter(|line| line.starts_with("| `")) {
        assert!(row.split('|').nth(2).is_some_and(|level| ["Read", "Write", "Admin", "Context"].iter().any(|name| level.trim().starts_with(name))), "a client entry does not state its page level: {row}");
    }
    assert!(api.contains("A page-level refusal uses an `error` frame"), "the API omits the level refusal envelope");
    assert!(api.contains("A control-socket connection acts as the local operator"), "the API confuses page levels with control-socket access");
}

#[test]
fn device_key_routes_and_their_distinct_envelope_are_documented() {
    struct Paths(Vec<String>);
    impl<'ast> syn::visit::Visit<'ast> for Paths {
        fn visit_lit_str(&mut self, value: &'ast syn::LitStr) {
            let text = value.value();
            if text.starts_with("/device/v1/") { self.0.push(text); }
        }
    }
    let mut paths = Paths(Vec::new());
    for file in ["daemon/dashboard.rs", "daemon/device_door.rs"] {
        let text = reads::must_read(&repository().join("crates/resolute/src").join(file));
        let parsed = syn::parse_file(&source::strip_test_blocks(&text)).unwrap();
        syn::visit::Visit::visit_file(&mut paths, &parsed);
    }
    paths.0.sort(); paths.0.dedup();
    assert!(paths.0.len() >= 4, "the device path walk missed its door");
    let api = reads::must_read(&repository().join("crates/resolute/docs/api.md"));
    same_registry(&paths.0, &table_names(&api, "### Device-key HTTP messages"), "device-key HTTP messages");
    assert!(api.contains("`Authorization: Device <key>`"), "the device door's authorization scheme is missing");
    assert!(api.contains("Refusals use JSON `code` and `message`"), "device refusals are confused with page error bodies");
}

#[test]
fn the_api_explains_project_read_fences_and_withheld_settings() {
    let api = reads::must_read(&repository().join("crates/resolute/docs/api.md"));
    for text in [
        "Page reads of `project.board`, `project.log`, `project.report` and `project.settings` require a listed project",
        "`skills` takes no folder: it returns the installed skills",
        "An unlocked page reads settings values in full",
        "A coordinator already asking a question refuses `project.ask`",
    ] {
        assert!(api.contains(text), "the API omits a handler refusal or withholding rule: {text}");
    }
}
