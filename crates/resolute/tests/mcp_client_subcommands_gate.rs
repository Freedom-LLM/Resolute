#[path = "common/reads.rs"]
mod reads;

use std::path::PathBuf;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-mcpsub-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("project")).unwrap();
        Fixture { root }
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn config(&self) -> String {
        reads::absent_or_read(&self.home().join("config.toml"))
    }

    fn cli(&self, args: &[&str]) -> (String, bool) {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(self.root.join("project"))
            .env("RESOLUTE_HOME", self.home())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .expect("the binary did not run");
        (
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
            out.status.success(),
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn gate_mcp_add_writes_the_declared_block() {
    let fixture = Fixture::new("add");
    let (said, ok) = fixture.cli(&[
        "mcp",
        "add",
        "github",
        "--command",
        "github-mcp-server",
        "--args",
        "--stdio,--verbose",
        "--trust",
        "trusted",
    ]);
    assert!(ok, "`mcp add` failed:\n{said}");

    let config = fixture.config();
    println!("--- config.toml ---\n{config}");
    assert!(config.contains("[mcp.servers.github]"), "{config}");
    assert!(config.contains("github-mcp-server"), "{config}");
    assert!(config.contains("trusted"), "{config}");

    let (listed, _) = fixture.cli(&["mcp", "list"]);
    assert!(
        listed.contains("github"),
        "the block `add` wrote is not one `list` reads:\n{listed}"
    );
    assert!(
        !listed.contains("is not a transport"),
        "`add` wrote a block its own reader calls malformed:\n{listed}"
    );
}

#[test]
fn gate_mcp_add_refuses_a_remote_block_with_no_url() {
    let fixture = Fixture::new("addnourl");
    let (said, ok) = fixture.cli(&["mcp", "add", "remote", "--transport", "websocket"]);
    assert!(!ok, "a websocket block with no url was written:\n{said}");
    assert!(
        said.contains("--url"),
        "the missing flag is not named:\n{said}"
    );
    assert!(
        !fixture.config().contains("[mcp.servers.remote]"),
        "a refused block was written anyway:\n{}",
        fixture.config()
    );
}

#[test]
fn control_a_remote_block_with_a_url_is_written() {
    let fixture = Fixture::new("addurl");
    let (said, ok) = fixture.cli(&[
        "mcp",
        "add",
        "remote",
        "--transport",
        "websocket",
        "--url",
        "wss://mcp.example.com/socket",
    ]);
    assert!(ok, "{said}");
    assert!(fixture.config().contains("wss://mcp.example.com/socket"));
}

#[test]
fn gate_adding_a_name_that_already_exists_is_refused_and_says_how_to_replace_it() {
    let fixture = Fixture::new("addtwice");
    let (_, ok) = fixture.cli(&["mcp", "add", "github", "--command", "a-server"]);
    assert!(ok);
    let (said, ok) = fixture.cli(&["mcp", "add", "github", "--command", "another"]);
    assert!(!ok, "a configured server was silently overwritten:\n{said}");
    assert!(said.contains("mcp remove github"), "{said}");
    assert!(
        fixture.config().contains("a-server"),
        "the original block was changed by a refused command:\n{}",
        fixture.config()
    );
}

#[test]
fn gate_mcp_remove_deletes_only_the_named_block() {
    let fixture = Fixture::new("remove");
    assert!(fixture.cli(&["mcp", "add", "one", "--command", "first"]).1);
    assert!(fixture.cli(&["mcp", "add", "two", "--command", "second"]).1);

    let (said, ok) = fixture.cli(&["mcp", "remove", "one"]);
    assert!(ok, "{said}");
    let config = fixture.config();
    assert!(!config.contains("[mcp.servers.one]"), "{config}");
    assert!(config.contains("[mcp.servers.two]"), "{config}");
    assert!(config.contains("second"), "{config}");
}

#[test]
fn gate_removing_an_unknown_server_is_refused_and_names_it() {
    let fixture = Fixture::new("removeghost");
    assert!(fixture.cli(&["mcp", "add", "real", "--command", "a"]).1);
    let (said, ok) = fixture.cli(&["mcp", "remove", "ghost"]);
    assert!(
        !ok,
        "removing a server that is not configured succeeded:\n{said}"
    );
    assert!(said.contains("ghost"), "{said}");
    assert!(fixture.config().contains("[mcp.servers.real]"));
}

#[test]
fn gate_mcp_status_reports_one_server_in_detail() {
    let fixture = Fixture::new("status");
    let script = fixture.root.join("server.py");
    std::fs::write(
        &script,
        r#"import sys, json
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    mid = msg.get("id")
    if mid is None:
        continue
    if msg.get("method") == "initialize":
        r = {"protocolVersion": "2024-11-05", "capabilities": {}}
    elif msg.get("method") == "tools/list":
        r = {"tools": [{"name": "ping_it", "description": "d",
                        "inputSchema": {"type": "object", "properties": {}}}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": mid, "result": r}) + "\n")
    sys.stdout.flush()
"#,
    )
    .unwrap();
    std::fs::write(
        fixture.home().join("config.toml"),
        format!(
            "[mcp.servers.local]\ncommand = \"python3\"\nargs = [\"{}\"]\n\
             trust_level = \"trusted\"\n\n\
             [mcp.servers.other]\ncommand = \"python3\"\nargs = [\"{}\"]\n",
            script.display(),
            script.display(),
        ),
    )
    .unwrap();

    let (said, ok) = fixture.cli(&["mcp", "status", "local"]);
    println!("--- resolute mcp status local ---\n{said}");
    assert!(ok, "{said}");
    assert!(said.contains("local"), "{said}");
    assert!(
        said.contains("stdio"),
        "the transport is not reported:\n{said}"
    );
    assert!(
        said.contains("trusted"),
        "the trust level is not reported:\n{said}"
    );
    assert!(
        said.contains("ping_it"),
        "the tools are not reported:\n{said}"
    );
    assert!(
        !said.contains("other"),
        "`status <name>` reported a server that was not asked for:\n{said}"
    );
}

#[test]
fn gate_mcp_status_with_no_name_covers_every_configured_server() {
    let fixture = Fixture::new("statusall");
    std::fs::write(
        fixture.home().join("config.toml"),
        "[mcp.servers.alpha]\ncommand = \"does-not-exist-alpha\"\n\n\
         [mcp.servers.beta]\ncommand = \"does-not-exist-beta\"\n",
    )
    .unwrap();
    let (said, _) = fixture.cli(&["mcp", "status"]);
    println!("--- resolute mcp status ---\n{said}");
    assert!(said.contains("alpha") && said.contains("beta"), "{said}");
}

#[test]
fn gate_status_for_an_unknown_server_is_refused_and_says_what_to_do() {
    let fixture = Fixture::new("statusghost");
    std::fs::write(
        fixture.home().join("config.toml"),
        "[mcp.servers.real]\ncommand = \"a\"\n",
    )
    .unwrap();
    let (said, ok) = fixture.cli(&["mcp", "status", "ghost"]);
    assert!(!ok, "{said}");
    assert!(said.contains("ghost"), "{said}");
    assert!(said.contains("mcp list"), "{said}");
}
