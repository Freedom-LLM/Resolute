#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use std::path::{Path, PathBuf};

fn src_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn product_source(path: &Path) -> String {
    source::strip_test_blocks(&reads::must_read(path))
}

const OUTBOUND: &[&str] = &[
    "reqwest::Client",
    "reqwest::blocking",
    ".post(",
    ".put(",
    ".patch(",
    "TcpStream::connect",
    "tungstenite::connect",
];

const MAY_REACH_OUT: &[(&str, &str)] = &[
    (
        "security/connect_adapter.rs",
        "The trusted runtime supplies the call's loopback egress door port. The adapter connects only to that door on 127.0.0.1 and never dials an outside service.",
    ),
    (
        "update/release.rs",
        "the release location this build was made with, which the OPERATOR chose by \
         installing it: `resolute update` and the daemon's update check fetch latest.txt \
         and a signed release from it, through at most five https redirects, and the \
         signature and checksum decide what is installed.",
    ),
    (
        "security/outbound.rs",
        "not a destination at all: this is the one place an HTTP client is built, \
         and it exists so that every client refuses to follow a redirect. It names \
         no host and makes no request.",
    ),
    (
        "gateway/",
        "the model the OPERATOR configured, with the operator's own key. This is \
         the product: a runtime that cannot reach a model does nothing.",
    ),
    (
        "agents/discord.rs",
        "Discord - one of the three platforms allowed",
    ),
    (
        "agents/telegram.rs",
        "Telegram - one of the three platforms allowed",
    ),
    (
        "agents/slack.rs",
        "Slack - one of the three platforms allowed",
    ),
    (
        "tools/web.rs",
        "the search provider the OPERATOR configured, with the operator's own key",
    ),
    (
        "tools/web/search_auto.rs",
        "the search WebSearch makes when the operator configured no provider: a \
         local engine on this machine if one answers, else the keyless DuckDuckGo \
         page, which receives only the query the agent searched for",
    ),
    (
        "daemon/dashboard.rs",
        "not an outbound connection at all: the dashboard listener is bound to \
         loopback and the one connect here is to that listener's own port, made \
         on shutdown so the blocking accept returns and the thread can see the \
         stop flag. It reaches nothing outside this machine and carries no \
         bytes. This module refuses every bind that is not \
         loopback.",
    ),
    (
        "mcp/",
        "the MCP servers the OPERATOR configured. Their machines, their choice.",
    ),
    (
        "security/bridge.rs",
        "the egress proxy that POLICES every connection above - it is the thing \
         enforcing the allowlist, not a client of anything",
    ),
    (
        "tools/canary/",
        "a target the OPERATOR names in a canary they created",
    ),
    (
        "daemon/webhook.rs",
        "a LOOPBACK connect to `self.local_addr`, to unblock this process's own \
         blocking `accept` at shutdown. It reaches nothing outside the machine.",
    ),
    (
        "cli/doctor.rs",
        "the model endpoint the OPERATOR configured, and only that one: the host \
         and port are read from `model.base_url`, the socket is opened and \
         dropped without a byte written, and the row reports whether it was \
         taken. A health check that reports on a backend has to touch the \
         backend.",
    ),
];

#[test]
fn every_outbound_connection_in_the_product_is_one_somebody_justified() {
    let mut files = Vec::new();
    rust_files(&src_root(), &mut files);
    assert!(
        files.len() >= 200,
        "only {} source files were walked, so this gate is reading almost nothing",
        files.len()
    );

    let mut unexplained = Vec::new();
    let mut found = 0usize;
    for path in &files {
        let rel = path
            .strip_prefix(src_root())
            .unwrap_or(path)
            .display()
            .to_string();
        for (number, line) in product_source(path).lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            if !OUTBOUND.iter().any(|n| line.contains(n)) {
                continue;
            }
            found += 1;
            if !MAY_REACH_OUT.iter().any(|(m, _)| rel.starts_with(m)) {
                unexplained.push(format!("{rel}:{}  {}", number + 1, line.trim()));
            }
        }
    }

    assert!(
        found >= 20,
        "only {found} outbound call sites were found in the whole product. The \
         model gateway alone has more than that, so these needles have stopped \
         matching and this gate would pass over a new phone-home."
    );
    assert!(
        unexplained.is_empty(),
        "{} outbound connection(s) live outside every module allowed to make \
         one. Freedom LLM collects nothing and the only outside services this \
         product may reach are the operator's own model, the operator's own \
         search provider, the operator's own MCP servers, and Discord, Telegram \
         and Slack. If one of these is legitimate, add its module to \
         `MAY_REACH_OUT` with the reason - which is a decision somebody makes \
         once and records:\n  {}",
        unexplained.len(),
        unexplained.join("\n  ")
    );
}

#[test]
fn control_the_outbound_scan_would_catch_a_new_phone_home() {
    for (module, reason) in MAY_REACH_OUT {
        let path = src_root().join(module);
        assert!(
            path.exists(),
            "`{module}` is on the allowed list and is not in the tree"
        );
        assert!(!reason.is_empty(), "`{module}` has no recorded reason");
    }

    for forbidden in ["session/turn.rs", "telemetry/export.rs", "storage/mod.rs"] {
        assert!(
            !MAY_REACH_OUT.iter().any(|(m, _)| forbidden.starts_with(m)),
            "`{forbidden}` would be treated as allowed to reach out"
        );
    }

    let gateway = product_source(&src_root().join("gateway/openai.rs"));
    assert!(
        OUTBOUND.iter().any(|n| gateway.contains(n)),
        "the needles match nothing even in the model gateway, so they would \
         match nothing in a new phone-home either"
    );
}
