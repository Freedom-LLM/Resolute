use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;

use serde_json::{Value, json};

struct Server {
    port: u16,
    request: mpsc::Receiver<String>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Server {
    fn serve(status: &str, content_type: &str, body: &str) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        let (tx, request) = mpsc::channel();
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            body.len()
        );
        let handle = thread::spawn(move || {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(&stream);
            let mut head = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            let _ = tx.send(head);
            let mut stream: &TcpStream = &stream;
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        });
        Server {
            port,
            request,
            handle: Some(handle),
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn received(&mut self) -> String {
        let head = self
            .request
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the tool never connected");
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        head
    }
}

fn reaching(server: &Server) -> String {
    let url = server.base_url();
    let reached = url
        .trim_start_matches("http://")
        .split('/')
        .next()
        .expect("a host and port in the served address");
    format!("[network]\negress_allowlist = [\"{reached}\"]\n")
}

struct Project {
    root: PathBuf,
    previous: Option<std::ffi::OsString>,
    #[allow(dead_code)]
    held: std::sync::MutexGuard<'static, ()>,
}

static THE_OPERATORS_HOME: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl Project {
    fn new(name: &str, config: &str) -> Project {
        let held = THE_OPERATORS_HOME
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-web-{}-{}-{:?}",
            name,
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        let home = root.join("operator-config");
        fs::create_dir_all(&home).expect("mkdir");
        fs::create_dir_all(root.join("work")).expect("mkdir");
        fs::write(home.join("config.toml"), config).expect("write config");
        let previous = std::env::var_os("RESOLUTE_HOME");
        // SAFETY: `THE_OPERATORS_HOME` is held for as long as this `Project`
        // lives, so no other test in this binary reads the environment while
        // it is being set.
        unsafe { std::env::set_var("RESOLUTE_HOME", &home) };
        Project {
            root,
            previous,
            held,
        }
    }

    fn path(&self) -> PathBuf {
        self.root.join("work")
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        // SAFETY: the same lock-held argument as above.
        unsafe {
            match self.previous.take() {
                Some(value) => std::env::set_var("RESOLUTE_HOME", value),
                None => std::env::remove_var("RESOLUTE_HOME"),
            }
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn args(value: Value) -> serde_json::Map<String, Value> {
    value.as_object().expect("object").clone()
}

#[test]
fn searxng_search_reaches_the_provider_and_returns_the_declared_result_shape() {
    let body = json!({"results": [
        {"title": "Rust", "url": "https://rust-lang.org", "content": "systems language"},
        {"title": "Cargo", "url": "https://doc.rust-lang.org/cargo", "content": "build tool"},
    ]})
    .to_string();
    let mut server = Server::serve("200 OK", "application/json", &body);
    let project = Project::new(
        "searxng",
        &format!(
            "[web.search]\nprovider = \"searxng\"\nbase_url = \"{}\"\n",
            server.base_url()
        ),
    );

    let out = resolute::tools::web::search(
        &args(json!({"query": "rust language", "limit": 10})),
        &project.path(),
    )
    .expect("search should succeed");

    let head = server.received();
    assert!(head.starts_with("GET /search?"), "path and method: {head}");
    assert!(head.contains("q=rust+language"), "query is sent: {head}");
    assert!(head.contains("format=json"), "json is requested: {head}");

    let results = out["results"].as_array().expect("results array");
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["title"], "Rust");
    assert_eq!(results[0]["url"], "https://rust-lang.org");
    assert_eq!(results[0]["snippet"], "systems language");
}

#[test]
fn brave_search_sends_the_key_as_a_subscription_token() {
    let body = json!({"web": {"results": [
        {"title": "Example Lab", "url": "https://example.com", "description": "open lab"},
    ]}})
    .to_string();
    let mut server = Server::serve("200 OK", "application/json", &body);
    let project = Project::new(
        "brave",
        &format!(
            "[web.search]\nprovider = \"brave\"\nbase_url = \"{}/res/v1/web/search\"\n\
             api_key = \"test-key-123\"\n",
            server.base_url()
        ),
    );

    let out = resolute::tools::web::search(
        &args(json!({"query": "local weather", "limit": 5})),
        &project.path(),
    )
    .expect("search should succeed");

    let head = server.received();
    assert!(
        head.contains("x-subscription-token: test-key-123")
            || head.contains("X-Subscription-Token: test-key-123"),
        "the key travels in the header Brave documents: {head}"
    );
    assert!(head.contains("count=5"), "limit becomes count: {head}");
    assert_eq!(
        out["results"].as_array().unwrap()[0]["url"],
        "https://example.com"
    );
}

#[test]
fn tavily_sends_a_bearer_key_and_reads_content_as_the_snippet() {
    let body = json!({"results": [
        {"title": "Rust", "url": "https://rust-lang.org", "content": "systems language", "score": 0.9},
    ]})
    .to_string();
    let mut server = Server::serve("200 OK", "application/json", &body);
    let project = Project::new(
        "tavily",
        &format!(
            "[web.search]\nprovider = \"tavily\"\nbase_url = \"{}/search\"\n\
             api_key = \"tvly-test\"\n",
            server.base_url()
        ),
    );

    let out = resolute::tools::web::search(
        &args(json!({"query": "rust", "limit": 10})),
        &project.path(),
    )
    .expect("tavily search should succeed");
    let head = server.received();
    assert!(head.starts_with("POST /search"), "{head}");
    assert!(
        head.to_lowercase()
            .contains("authorization: bearer tvly-test"),
        "{head}"
    );
    assert_eq!(out["results"][0]["snippet"], "systems language");
}

#[test]
fn exa_sends_x_api_key_and_prefers_highlights_over_page_text() {
    let body = json!({"results": [
        {"title": "A", "url": "https://a.example", "text": "the whole page", "highlights": ["the good bit"]},
        {"title": "B", "url": "https://b.example", "text": "only page text"},
    ]})
    .to_string();
    let mut server = Server::serve("200 OK", "application/json", &body);
    let project = Project::new(
        "exa",
        &format!(
            "[web.search]\nprovider = \"exa\"\nbase_url = \"{}/search\"\napi_key = \"exa-test\"\n",
            server.base_url()
        ),
    );

    let out =
        resolute::tools::web::search(&args(json!({"query": "x", "limit": 10})), &project.path())
            .expect("exa search should succeed");
    let head = server.received();
    assert!(
        head.to_lowercase().contains("x-api-key: exa-test"),
        "{head}"
    );
    assert_eq!(out["results"][0]["snippet"], "the good bit");
    assert_eq!(out["results"][1]["snippet"], "only page text");
}

#[test]
fn parallel_joins_excerpts_into_one_snippet() {
    let body = json!({"search_id": "s1", "results": [
        {"url": "https://a.example", "title": "A", "excerpts": ["first part", "second part"]},
    ]})
    .to_string();
    let mut server = Server::serve("200 OK", "application/json", &body);
    let project = Project::new(
        "parallel",
        &format!(
            "[web.search]\nprovider = \"parallel\"\nbase_url = \"{}/v1/search\"\n\
             api_key = \"par-test\"\n",
            server.base_url()
        ),
    );

    let out =
        resolute::tools::web::search(&args(json!({"query": "x", "limit": 10})), &project.path())
            .expect("parallel search should succeed");
    let head = server.received();
    assert!(
        head.to_lowercase().contains("x-api-key: par-test"),
        "{head}"
    );
    assert_eq!(out["results"][0]["snippet"], "first part second part");
}

#[test]
fn firecrawl_reads_results_from_the_nested_web_array() {
    let body = json!({"success": true, "data": {
        "web": [{"title": "T", "url": "https://t.example", "description": "desc"}],
        "images": [],
    }})
    .to_string();
    let mut server = Server::serve("200 OK", "application/json", &body);
    let project = Project::new(
        "firecrawl",
        &format!(
            "[web.search]\nprovider = \"firecrawl\"\nbase_url = \"{}/v2/search\"\n\
             api_key = \"fc-test\"\n",
            server.base_url()
        ),
    );

    let out =
        resolute::tools::web::search(&args(json!({"query": "x", "limit": 10})), &project.path())
            .expect("firecrawl search should succeed");
    let head = server.received();
    assert!(
        head.to_lowercase()
            .contains("authorization: bearer fc-test"),
        "{head}"
    );
    assert_eq!(out["results"][0]["url"], "https://t.example");
    assert_eq!(out["results"][0]["snippet"], "desc");
}

#[test]
fn a_keyed_provider_without_a_key_points_at_the_slash_command() {
    let project = Project::new("nokey", "[web.search]\nprovider = \"tavily\"\n");
    let err =
        resolute::tools::web::search(&args(json!({"query": "x", "limit": 10})), &project.path())
            .expect_err("no key is an error");
    assert!(err.contains("/web-config"), "{err}");
    assert!(err.contains("never to config.toml"), "{err}");
}

#[test]
fn a_provider_error_status_is_a_tool_error_not_an_empty_result() {
    let mut server = Server::serve("401 Unauthorized", "application/json", "{}");
    let project = Project::new(
        "unauthorized",
        &format!(
            "[web.search]\nprovider = \"brave\"\nbase_url = \"{}/search\"\napi_key = \"wrong\"\n",
            server.base_url()
        ),
    );

    let err =
        resolute::tools::web::search(&args(json!({"query": "x", "limit": 10})), &project.path())
            .expect_err("401 must not look like zero results");
    let _ = server.received();
    assert!(err.contains("401"), "{err}");
    assert!(
        err.contains("api_key"),
        "the operator is told which key: {err}"
    );
}

#[test]
fn an_unreachable_provider_reports_the_unresponsive_error() {
    let port = 1;
    let project = Project::new(
        "unresponsive",
        &format!("[web.search]\nprovider = \"searxng\"\nbase_url = \"http://127.0.0.1:{port}\"\n"),
    );

    let err =
        resolute::tools::web::search(&args(json!({"query": "x", "limit": 10})), &project.path())
            .expect_err("a dead provider is an error");
    assert!(err.contains("unresponsive"), "{err}");
}

#[test]
fn a_configured_egress_allowlist_refuses_a_host_it_omits() {
    let server = Server::serve("200 OK", "application/json", r#"{"results":[]}"#);
    let project = Project::new(
        "allowlist",
        &format!(
            "[network]\negress_allowlist = [\"search.example.com:443\"]\n\n\
             [web.search]\nprovider = \"searxng\"\nbase_url = \"{}\"\n",
            server.base_url()
        ),
    );

    let err =
        resolute::tools::web::search(&args(json!({"query": "x", "limit": 10})), &project.path())
            .expect_err("127.0.0.1 is not on the list");
    assert!(err.contains("egress_allowlist"), "{err}");
    drop(server.request);
}

#[test]
fn fetch_returns_markdown_by_default_with_every_declared_field() {
    let html = "<html><head><title>Resolute</title></head><body>\
                <h1>Born in the U.S.A</h1><p>An <b>AGPL</b> runtime.</p></body></html>";
    let mut server = Server::serve("200 OK", "text/html; charset=utf-8", html);
    let project = Project::new("fetch-markdown", &reaching(&server));

    let out = resolute::tools::web::fetch(
        &args(json!({"url": server.base_url(), "extract_depth": "markdown"})),
        &project.path(),
    )
    .expect("fetch should succeed");
    let _ = server.received();

    let content = out["content"].as_str().unwrap();
    assert!(content.contains("# Born in the U.S.A"), "{content}");
    assert!(
        content.contains("**AGPL**"),
        "inline markup survives: {content}"
    );
    assert_eq!(out["title"], "Resolute");
    assert!(out["content_type"].as_str().unwrap().contains("text/html"));
    assert_eq!(out["size"].as_u64().unwrap() as usize, content.len());
    assert_eq!(out["truncated"], false);
}

#[test]
fn raw_depth_returns_the_body_untouched() {
    let html = "<html><head><title>T</title></head><body><h1>H</h1></body></html>";
    let mut server = Server::serve("200 OK", "text/html", html);
    let project = Project::new("fetch-raw", &reaching(&server));

    let out = resolute::tools::web::fetch(
        &args(json!({"url": server.base_url(), "extract_depth": "raw"})),
        &project.path(),
    )
    .expect("fetch should succeed");
    let _ = server.received();
    assert_eq!(out["content"], html);
}

#[test]
fn an_http_error_returns_the_page_not_a_tool_error() {
    let mut server = Server::serve(
        "404 Not Found",
        "text/html",
        "<html><body>gone</body></html>",
    );
    let project = Project::new("fetch-404", &reaching(&server));

    let out =
        resolute::tools::web::fetch(&args(json!({"url": server.base_url()})), &project.path())
            .expect("a 404 is content, not a failure");
    let _ = server.received();
    let content = out["content"].as_str().unwrap();
    assert!(content.starts_with("[HTTP 404 Not Found]"), "{content}");
    assert!(
        content.contains("gone"),
        "the body is still returned: {content}"
    );
}

#[test]
fn an_oversized_body_stops_at_the_cap_and_says_so() {
    let big = "x".repeat(64 * 1024);
    let mut server = Server::serve("200 OK", "text/plain", &big);
    let project = Project::new(
        "fetch-cap",
        &format!("[web]\nmax_content_bytes = 4096\n\n{}", reaching(&server)),
    );

    let out =
        resolute::tools::web::fetch(&args(json!({"url": server.base_url()})), &project.path())
            .expect("fetch should succeed");
    let _ = server.received();
    assert_eq!(out["truncated"], true);
    assert_eq!(out["content"].as_str().unwrap().len(), 4096);
}

#[test]
#[ignore = "requires network"]
fn live_fetch_over_real_tls() {
    let project = Project::new("live", "");
    let out = resolute::tools::web::fetch(
        &args(json!({"url": "https://example.com", "extract_depth": "markdown"})),
        &project.path(),
    )
    .expect("a real HTTPS fetch should succeed");
    assert_eq!(out["title"], "Example Domain");
    assert!(out["content"].as_str().unwrap().contains("Example Domain"));
    assert_eq!(out["truncated"], false);
}

#[test]
fn a_file_url_cannot_be_used_to_read_the_disk() {
    let project = Project::new("fetch-file", "");
    let err =
        resolute::tools::web::fetch(&args(json!({"url": "file:///etc/passwd"})), &project.path())
            .expect_err("file:// is not fetchable");
    assert!(err.contains("not fetchable"), "{err}");
}
