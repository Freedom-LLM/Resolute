use resolute::mcp::{Transport, provider::{Provider, Settings}, rpc};
use serde_json::Value;

const CAPABILITY_METHODS: &[(&str, &[&str])] = &[
    ("tools", &["tools/list"]),
    ("logging", &["logging/setLevel"]),
    ("resources", &["resources/list"]),
    ("prompts", &["prompts/list"]),
    ("completions", &["completion/complete"]),
];

struct Served {
    provider: Provider,
    client: std::sync::Arc<resolute::mcp::provider::ClientHandle>,
    root: std::path::PathBuf,
}

impl Served {
    fn new(tag: &str) -> Served {
        let root = resolute::storage::scratch::root()
            .join(format!("mcp-says-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a home");
        let layout = resolute::storage::Layout::at(&root);
        let provider = Provider::new(
            resolute::daemon::registry::Registry::new(
                root.join("sessions"),
                resolute::daemon::perm::Broker::new(),
            ),
            layout,
            Settings::default(),
        );
        let client = provider.connect(Transport::Stdio);
        Served { provider, client, root }
    }

    fn ask(&self, body: &str) -> Value {
        let raw = format!("{{\"jsonrpc\":\"{}\",{body}}}", rpc::VERSION);
        let request = rpc::parse(&raw).expect("the request parses");
        let answered = self
            .provider
            .handle(&self.client, &request)
            .expect("the server answers");
        let line = answered.line();
        println!("-> {raw}\n<- {line}");
        serde_json::from_str(&line).expect("the answer is JSON")
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn hello(served: &Served) -> Value {
    served.ask(
        "\"id\":1,\"method\":\"initialize\",\"params\":{\"clientInfo\":{\"name\":\"probe\"}}",
    )
}

#[test]
fn every_capability_the_server_advertises_is_one_it_answers() {
    let served = Served::new("capabilities");
    let advertised = hello(&served)["result"]["capabilities"]
        .as_object()
        .expect("initialize answers with capabilities")
        .keys()
        .cloned()
        .collect::<Vec<String>>();
    assert!(
        !advertised.is_empty(),
        "the server advertises nothing, so the walk below measures nothing"
    );

    for name in &advertised {
        let Some((_, methods)) = CAPABILITY_METHODS.iter().find(|(key, _)| key == name) else {
            panic!(
                "the server advertises `{name}` and this gate does not know what that \
                 obliges it to answer. Add it here with the methods the protocol \
                 requires of it, or stop advertising it."
            );
        };
        for method in *methods {
            let answer = served.ask(&format!("\"id\":2,\"method\":\"{method}\""));
            let refused = answer["error"]["code"].as_i64();
            assert_ne!(
                refused,
                Some(-32601),
                "the server advertises `{name}` and answers `{method}` with method not \
                 found, so a client that reads the capability and uses it fails against \
                 a server that said the feature was there"
            );
        }
    }
}

#[test]
fn a_tool_that_is_not_offered_is_refused_as_a_tool_and_not_as_a_method() {
    let served = Served::new("unknown-tool");
    hello(&served);
    let answer = served.ask(
        "\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"no.such.tool\",\"arguments\":{}}",
    );
    let said = answer["error"]["message"].as_str().expect("a refusal");
    assert!(
        said.contains("is not a tool") && said.contains("tools/list"),
        "`tools/call` exists and the tool does not, so a client author is sent looking \
         for a method name they never sent: {said}"
    );
    assert_eq!(
        answer["error"]["code"].as_i64(),
        Some(-32602),
        "an unnamed tool is a bad parameter of a method that exists"
    );
}

#[test]
fn control_a_method_that_is_not_offered_is_still_refused_as_a_method() {
    let served = Served::new("unknown-method");
    hello(&served);
    let answer = served.ask("\"id\":2,\"method\":\"no/such/method\"");
    assert_eq!(answer["error"]["code"].as_i64(), Some(-32601));
    assert!(
        answer["error"]["message"]
            .as_str()
            .expect("a refusal")
            .contains("is not a method"),
        "the tool wording reached a request that named no tool: {answer}"
    );
}

fn columns_of(line: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut previous = ' ';
    for (at, c) in line.chars().enumerate() {
        if previous == ' ' && c != ' ' {
            out.push(at);
        }
        previous = c;
    }
    out
}

#[test]
fn every_column_of_the_token_listing_stands_under_its_heading() {
    let root = resolute::storage::scratch::root()
        .join(format!("mcp-token-listing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("a home for the token store");
    let mut store = resolute::mcp::tokens::Store::load(root.join("tokens.toml"));
    for _ in 0..3 {
        store
            .generate(
                resolute::mcp::server::ClientTrust::Operator,
                vec![],
                Vec::new(),
                resolute::storage::perms::Policy::default(),
            )
            .expect("a token");
    }
    let rendered = resolute::mcp::tokens::render_list(&store);
    println!("{rendered}");
    let mut lines = rendered.lines();
    let headings = columns_of(lines.next().expect("a header row"));
    assert_eq!(headings.len(), 3, "the header does not have three columns");
    let mut rows = 0;
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        rows += 1;
        assert_eq!(
            columns_of(line),
            headings,
            "a row's columns do not start where its headings do, so every value after \
             the widest one is read under the wrong heading:\n{rendered}"
        );
    }
    assert_eq!(rows, 3, "the listing did not render the tokens:\n{rendered}");
    let _ = std::fs::remove_dir_all(&root);
}
