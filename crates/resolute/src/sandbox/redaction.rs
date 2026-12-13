use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

const PRIVATE_KEY_OPEN: &str = r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY( BLOCK)?-----";
const PRIVATE_KEY_CLOSE: &str = r"-----END [A-Z0-9 ]*PRIVATE KEY( BLOCK)?-----";

static PRIVATE_KEY_MARKERS: LazyLock<(Regex, Regex)> = LazyLock::new(|| {
    (
        Regex::new(PRIVATE_KEY_OPEN).expect("the private key opening marker is a valid regex"),
        Regex::new(PRIVATE_KEY_CLOSE).expect("the private key closing marker is a valid regex"),
    )
});

pub(crate) fn private_key_opens(value: &str) -> bool {
    PRIVATE_KEY_MARKERS.0.find(value).is_some_and(|marker| marker.end() == value.len())
}

pub static PATTERN_ROWS: &[(&str, &str)] = &[
    ("private_key", PRIVATE_KEY_OPEN),
    ("api_key", r"\bsk-ant-[A-Za-z0-9-]{20,}"),
    ("api_key", r"\bsk-[A-Za-z0-9-]{20,}"),
    ("api_key", r"\bAIza[A-Za-z0-9_-]{30,}"),
    ("github_token", r"\bgh[pousr]_[A-Za-z0-9]{20,}"),
    ("github_pat", r"\bgithub_pat_[A-Za-z0-9_]{20,}"),
    ("gitlab_token", r"\bglpat-[A-Za-z0-9_-]{20,}"),
    ("slack_token", r"\bxox[bpasre]-[A-Za-z0-9-]{10,}"),
    ("slack_app_token", r"\bxapp-[0-9]-[A-Za-z0-9-]{10,}"),
    (
        "aws_key",
        r"\b(AKIA|ASIA|ABIA|ACCA|AGPA|AIDA|AIPA|ANPA|ANVA|APKA|AROA)[A-Z0-9]{16}",
    ),
    ("stripe_key", r"\b[sr]k_(live|test)_[A-Za-z0-9]{16,}"),
    ("npm_token", r"\bnpm_[A-Za-z0-9]{20,}"),
    ("pypi_token", r"\bpypi-AgEI[A-Za-z0-9_-]{16,}"),
    (
        "sendgrid_key",
        r"\bSG\.[A-Za-z0-9_-]{22}\.[A-Za-z0-9_-]{43}\b",
    ),
    ("google_oauth_token", r"\bya29\.[A-Za-z0-9_-]{20,}"),
    ("twilio_key", r"\bSK[0-9a-fA-F]{32}\b"),
    ("huggingface_token", r"\bhf_[A-Za-z0-9]{20,}"),
    ("docker_pat", r"\bdckr_pat_[A-Za-z0-9_-]{20,}"),
    ("shopify_token", r"\bshp(at|ss|ca|pa)_[0-9a-fA-F]{20,}"),
    ("square_token", r"\bsq0(atp|csp|idp)-[A-Za-z0-9_-]{20,}"),
    ("sentry_token", r"\bsntrys_[A-Za-z0-9_+/=.-]{20,}"),
    ("grafana_token", r"\bglc_[A-Za-z0-9+/=-]{20,}"),
    ("postman_key", r"\bPMAK-[0-9a-fA-F]{20,}"),
    ("linear_key", r"\blin_api_[A-Za-z0-9]{20,}"),
    ("supabase_key", r"\bsbp_[0-9a-f]{20,}"),
    ("notion_token", r"\bntn_[A-Za-z0-9]{30,}"),
    ("airtable_token", r"\bpat[A-Za-z0-9]{14}\.[0-9a-f]{40,}"),
    ("telegram_bot_token", r"\b[0-9]{8,10}:AA[A-Za-z0-9_-]{30,}"),
    (
        "url_password",
        r"\b[a-zA-Z][a-zA-Z0-9+.-]*://[^\s:/?#@]+:[^\s@/]+@",
    ),
    ("bearer_token", r"(?i)\bBearer\s+[A-Za-z0-9._~+/=-]{20,}"),
    ("basic_auth", r"(?i)\bBasic\s+[A-Za-z0-9+/=]{20,}"),
    (
        "signed_url",
        r"(?i)[?&](sig|signature|x-amz-signature)=[A-Za-z0-9%._~+/=-]{20,}",
    ),
    (
        "generic_secret",
        r#"(?i)\b(?:[a-z0-9]+[_-])*(?:[a-z0-9]*(?:password|passwd|passphrase|secret|api[_-]?key|token|credential|authorization|private[_-]?key|access[_-]?key)|key)(?:[_-]?(?:v?[0-9]+|prod|production|dev|development|staging|stage|test|live|sandbox|base|enterprise|primary|secondary|main|default|old|new|current|next|prev|previous|local|admin|root|master|value|hash|encrypted|eu|us))*(?:[_-]file)?["']?\s*[=:]\s*["']?(?:[^\s"'`,\\\[\]{}<>]|\\+[^\snrt\\"'`,\[\]{}<>]){16,}"#,
    ),
];

static PATTERNS: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    PATTERN_ROWS
        .iter()
        .copied()
        .map(|(label, pattern)| {
            (
                label,
                Regex::new(pattern).expect("the redaction patterns are valid regexes"),
            )
        })
        .collect()
});

static ANY_PATTERN: LazyLock<regex::RegexSet> = LazyLock::new(|| {
    regex::RegexSet::new(PATTERN_ROWS.iter().map(|(_, pattern)| *pattern))
        .expect("the redaction patterns are valid regexes")
});

pub const SHORTEST_ISOLABLE_SECRET: usize = 8;

pub fn configured_secret_values(table: &crate::config::value::Table) -> Vec<(String, String)> {
    let mut found = Vec::new();
    collect_secrets(table, "", &mut found);
    found
}

fn generic_secret_pattern() -> &'static str {
    PATTERN_ROWS.iter().find(|(kind, _)| *kind == "generic_secret").unwrap().1
}

pub(crate) fn advisory_secret_assignment() -> Regex {
    Regex::new(&generic_secret_pattern().replace("{16,}", "{1,}").replace(r"\s*", r"[ \t]*")).unwrap()
}

pub fn from_config(config: Option<&crate::config::Config>) -> Redactor {
    let plain = Redactor::new();
    match config {
        Some(config) => seed_from_config(plain.allow_from_config(config), config),
        None => plain,
    }
}

pub fn from_the_files(paths: &crate::config::load::Paths) -> Redactor {
    use crate::config::{load, value::Layer};
    let mut diags = crate::config::diag::Diagnostics::new();
    let mut redactor = Redactor::new();
    for layer in Layer::FILE_LAYERS {
        let config_path = paths.config(layer);
        if let Some(path) = &config_path
            && let Some(mut parsed) = load::parse_file(layer, path, &mut diags)
        {
            crate::config::secrets::resolve_env_refs(&mut parsed.table, &mut diags);
            for (key, value) in configured_secret_values(&parsed.table) {
                redactor = redactor.with_known(key, value);
            }
        }
        let declared = config_path.and_then(|path| load::declared_secrets_file(&path).ok().flatten());
        if let Some(parsed) = load::load_secret_layer(layer, declared.as_deref(), paths, &mut diags) {
            let mut every = Vec::new();
            every_string_in(&parsed.table, "", &mut every);
            for (key, value) in every {
                redactor = redactor.with_known(key, value);
            }
        }
    }
    redactor
}

pub(crate) fn every_string_in(table: &crate::config::value::Table, prefix: &str, out: &mut Vec<(String, String)>) {
    fn in_node(node: &crate::config::value::Node, path: &str, out: &mut Vec<(String, String)>) {
        match node {
            crate::config::value::Node::Table(table) => every_string_in(table, path, out),
            crate::config::value::Node::Array(items) => {
                for (index, item) in items.iter().enumerate() { in_node(item, &format!("{path}[{index}]"), out); }
            }
            _ => {
                if let Some(value) = node.as_str().filter(|value| !value.is_empty()) { out.push((path.to_string(), value.to_string())); }
            }
        }
    }
    for (name, entry) in table {
        let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}.{name}") };
        in_node(&entry.node, &path, out);
    }
}

pub fn seed_from_config(mut redactor: Redactor, config: &crate::config::Config) -> Redactor {
    let kept_unreferenced = config.secret_values.0.iter().filter(|(_, value)| !too_short_to_isolate(value)).cloned();
    for (path, value) in configured_secret_values(config.table()).into_iter().chain(kept_unreferenced) {
        redactor = redactor.with_known(path, value);
    }
    redactor
}

pub fn too_short_to_isolate(value: &str) -> bool {
    value.chars().count() < SHORTEST_ISOLABLE_SECRET
}

pub fn collision_warning(path: &str, value: &str) -> String {
    let length = value.chars().count();
    let forms = known_forms(value);
    let exposes = |candidate: &str| forms.iter().any(|form| !form.is_empty() && candidate.contains(form));
    let shown = if !exposes(path) { path } else if !exposes("known_value") { "known_value" } else { "" };
    let location = if shown.is_empty() { "This configured secret".to_string() } else { format!("`{shown}`") };
    format!(
        "{location} is {length} characters. A secret is redacted by replacing every \
         occurrence of its exact text, so one this short is replaced wherever those \
         characters happen to appear, and the commands and messages in your session \
         log become hard to read. It is still redacted. Use a value of at least \
         {SHORTEST_ISOLABLE_SECRET} characters."
    )
}

fn collect_secrets(table: &crate::config::value::Table, prefix: &str, out: &mut Vec<(String, String)>) {
    collect_secret_table(table, prefix, false, out);
}

fn collect_secret_table(table: &crate::config::value::Table, prefix: &str, secret: bool, out: &mut Vec<(String, String)>) {
    for (name, entry) in table {
        let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}.{name}") };
        let secret = secret || crate::config::is_a_secret(&path, name);
        let written = entry.reference.as_deref().and_then(|named| {
            if matches!(entry.node, crate::config::value::Node::Array(_)) { named.parse::<toml_edit::Value>().ok() }
            else { Some(toml_edit::Value::from(named)) }
        });
        collect_secret_node(&entry.node, &path, written.as_ref(), secret, out);
    }
}

fn credential_name(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    !name.starts_with("XDG_") && !crate::sandbox::policy::RUNTIME_ENVIRONMENT.contains(&name.as_str())
        && (name == "KEY" || name.ends_with("_KEY") || name.ends_with("_TOKEN") || name == "TOKEN" || name.contains("SECRET") || name.contains("PASSWORD") || name.contains("PASSWD") || name.contains("PASSPHRASE") || name.contains("CREDENTIAL") || name.contains("AUTHORIZATION"))
}

fn collect_secret_node(node: &crate::config::value::Node, path: &str, written: Option<&toml_edit::Value>, secret: bool, out: &mut Vec<(String, String)>) {
    match node {
        crate::config::value::Node::Table(table) => collect_secret_table(table, path, secret, out),
        crate::config::value::Node::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                let named = written.and_then(toml_edit::Value::as_array).and_then(|array| array.get(index));
                collect_secret_node(item, &format!("{path}[{index}]"), named, secret, out);
            }
        }
        _ => {
            let referenced = written.and_then(toml_edit::Value::as_str).is_some_and(|named| named.starts_with(crate::config::secrets::SECRETS_PREFIX) || (named.strip_prefix("${").and_then(|rest| rest.split_once('}')).is_some_and(|(name, _)| credential_name(name))));
            if let Some(value) = node.as_str()
                && (secret || referenced)
                && !value.is_empty()
                && !value.starts_with(crate::config::secrets::SECRETS_PREFIX)
                && !value.starts_with("${")
            {
                out.push((path.to_string(), value.to_string()));
            }
        }
    }
}

#[cfg(test)]
mod what_is_held_back_tests {

    #[test]
    fn a_home_argument_remains_visible_while_an_api_token_is_redacted() {
        let home = std::env::var("HOME").unwrap();
        let mut table = crate::config::value::Table::new();
        let origin = crate::config::value::Origin::builtin();
        let scalar = |text: &str| crate::config::value::Node::Scalar(crate::config::value::Scalar::String(text.into()));
        let mut args = crate::config::value::Entry::new(crate::config::value::Node::Array(vec![scalar(&format!("{home}/x"))]), origin.clone());
        args.reference = Some("[\"${HOME}/x\"]".into());
        let mut token = crate::config::value::Entry::new(scalar("quiet-private-token-61"), origin.clone());
        token.reference = Some("${API_TOKEN}".into());
        let mut env = crate::config::value::Table::new();
        env.insert("API_TOKEN".into(), token);
        table.insert("args".into(), args);
        table.insert("env".into(), crate::config::value::Entry::new(crate::config::value::Node::Table(env), origin));
        let mut redactor = super::Redactor::new();
        for (path, value) in super::configured_secret_values(&table) { redactor = redactor.with_known(path, value); }
        let said = redactor.redact(&format!("tool result {home}/x quiet-private-token-61")).0;
        assert!(said.contains(&format!("{home}/x")) && !said.contains("quiet-private-token-61"), "{said}");
    }

    #[test]
    fn references_and_secret_paths_are_held_back_in_every_value_shape() {
        let began = std::time::Instant::now();
        let root = crate::storage::scratch::root().join(format!("held-shapes-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();
        let shapes = [
            ("list", "args = [\"--token\", \"secrets:key\"]"),
            ("nested list", "args = [[\"literal\", \"secrets:key\"]]"),
            ("inline table", "env = { CUSTOM = \"secrets:key\" }"),
            ("tables in list", "args = [{ CUSTOM = \"secrets:key\" }, \"secrets:key\"]"),
            ("env map", "[mcp.servers.gh.env]\nCUSTOM = \"secrets:key\""),
            ("headers map", "[mcp.servers.gh.headers]\nCustom = \"secrets:key\""),
            ("secret list", "tokens = [\"q7z!x2\"]"),
            ("secret table in list", "args = [{ token = \"q7z!x2\" }]"),
            ("array of tables", "[[mcp.servers.gh.entries]]\nCUSTOM = \"secrets:key\""),
            ("escaped list", "args = [\"a\\\"b\", \"secrets:key\"]"),
            ("environment list", "args = [\"${HOME}\"]"),
            ("environment env map", "[mcp.servers.gh.env]\nCUSTOM = \"${HOME}\""),
            ("environment headers map", "[mcp.servers.gh.headers]\nCustom = \"${HOME}\""),
            ("environment inline map", "env = { CUSTOM = \"${HOME}\" }"),
            ("environment tables in list", "args = [{ CUSTOM = \"${HOME}\" }]"),
            ("environment array of tables", "[[mcp.servers.gh.entries]]\nCUSTOM = \"${HOME}\""),
        ];
        let mut leaked = Vec::new();
        for (shape, written) in shapes {
            let file = root.join("config.toml");
            std::fs::write(&file, format!("[mcp.servers.gh]\n{written}\n")).unwrap();
            let mut diags = crate::config::diag::Diagnostics::new();
            let mut parsed = crate::config::load::parse_file(crate::config::value::Layer::User, &file, &mut diags).unwrap();
            let mut secrets = crate::config::value::Table::new();
            secrets.insert("key".into(), crate::config::value::Entry::new(crate::config::value::Node::Scalar(crate::config::value::Scalar::String("q7z!x2".into())), crate::config::value::Origin::builtin()));
            crate::config::secrets::resolve_secret_refs(&mut parsed.table, &secrets, &mut diags);
            crate::config::secrets::resolve_env_refs(&mut parsed.table, &mut diags);
            let mut redactor = super::Redactor::new();
            for (path, value) in super::configured_secret_values(&parsed.table) { redactor = redactor.with_known(path, value); }
            let value = if shape.starts_with("environment ") { std::env::var("HOME").unwrap() } else { "q7z!x2".into() };
            let said = redactor.redact(&format!("command echo {value} ordinary argument")).0;
            let expected_visible = shape.starts_with("environment ");
            if said.contains(&value) != expected_visible || !said.contains("ordinary argument") { leaked.push(shape); }
        }
        std::fs::remove_dir_all(&root).unwrap();
        eprintln!("Reference shapes measured in {:?}", began.elapsed());
        assert!(leaked.is_empty(), "value shapes that leaked: {leaked:?}");
    }
    #[test]
    fn only_what_is_a_secret_is_held_back_from_what_a_session_reads() {
        let home = crate::storage::scratch::root().join(format!("held-back-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let place = std::env::var("HOME").expect("a home in the test environment");
        std::fs::write(home.join("config.toml"), "[model]\nid = \"${HOME}\"\napi_key = \"secrets:provider_key\"\n").unwrap();
        std::fs::write(home.join("secrets.toml"), "provider_key = \"sk-held-back-0123456789abcdef\"\nbranch = \"main\"\n").unwrap();
        std::fs::set_permissions(home.join("secrets.toml"), std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        let config = crate::config::load_for_the_daemon(&home).unwrap();
        let said = super::from_config(Some(&config)).redact(&format!("checked out main in {place} with sk-held-back-0123456789abcdef")).0;
        let _ = std::fs::remove_dir_all(&home);
        assert!(!said.contains("sk-held-back-0123456789abcdef"), "the control failed: a referenced key reached the session: {said}");
        assert!(said.contains(&place), "a folder named through ${{HOME}} in an ordinary field was held back as if it were a secret: {said}");
        assert!(said.contains("checked out main"), "a short word from the secrets file that nothing uses was held back wherever it appears: {said}");
    }
}

#[cfg(test)]
mod secrets_block_tests {

    #[test]
    fn every_declared_pattern_is_in_layer_two() {
        let kinds: Vec<&str> = PATTERNS.iter().map(|(kind, _)| *kind).collect();
        let declared = [
            "private_key",
            "api_key",
            "github_token",
            "github_pat",
            "gitlab_token",
            "slack_token",
            "slack_app_token",
            "aws_key",
            "stripe_key",
            "npm_token",
            "pypi_token",
            "sendgrid_key",
            "google_oauth_token",
            "twilio_key",
            "huggingface_token",
            "docker_pat",
            "shopify_token",
            "square_token",
            "sentry_token",
            "grafana_token",
            "postman_key",
            "linear_key",
            "supabase_key",
            "notion_token",
            "airtable_token",
            "telegram_bot_token",
            "url_password",
            "bearer_token",
            "basic_auth",
            "signed_url",
            "generic_secret",
        ];
        for named in declared {
            assert!(
                kinds.contains(&named),
                "`{named}` is declared and Layer 2 does not carry it: {kinds:?}"
            );
        }
        for carried in &kinds {
            assert!(
                declared.contains(carried),
                "Layer 2 carries `{carried}` and nothing declares it, so a row can be \
                 added without anyone naming what it covers: {kinds:?}"
            );
        }
        assert_eq!(
            kinds.iter().filter(|k| **k == "api_key").count(),
            3,
            "the three api_key shapes are OpenAI, Anthropic and Google: {kinds:?}"
        );
        assert_eq!(crate::security::secrets::DETECTION_LAYERS, 2);
    }

    #[test]
    fn the_two_multiline_patterns_actually_match_their_shape() {
        for (kind, sample) in [
            (
                "url_password",
                "postgres://user:hunter2@db.internal/app",
            ),
            ("generic_secret", "password = aVeryLongSecretValue123"),
        ] {
            let (clean, report) = Redactor::new().redact(sample);
            assert!(
                !clean.contains("hunter2") && !clean.contains("aVeryLongSecretValue123"),
                "`{kind}` did not redact `{sample}`: {clean}"
            );
            assert!(report.count > 0, "`{kind}` reported no redaction");
        }
    }
    use super::*;

    #[test]
    fn a_secrets_block_survives_the_loader_and_seeds_layer_one() {
        let config = crate::config::from_str_for_test(
            "[secrets]\nservice_token = \"hunter2-alpenglow-4417\"\n",
        );
        let redactor = seed_from_config(Redactor::new(), &config);
        let (clean, report) = redactor.redact("the value is hunter2-alpenglow-4417 here");
        assert!(
            !clean.contains("hunter2-alpenglow-4417"),
            "a `[secrets]` value did not reach Layer 1: {clean}"
        );
        assert_eq!(report.count, 1);
        assert!(
            clean.contains("secrets.service_token"),
            "the redaction does not name the key it came from: {clean}"
        );
    }

    #[test]
    fn the_same_value_unconfigured_is_not_redacted_by_shape() {
        let clean = Redactor::new()
            .redact("the value is hunter2-alpenglow-4417 here")
            .0;
        assert!(
            clean.contains("hunter2-alpenglow-4417"),
            "Layer 2 recognizes this value's shape, so it is the wrong control: {clean}"
        );
    }

    #[test]
    fn the_secrets_file_path_is_not_registered_as_a_secret() {
        let config =
            crate::config::from_str_for_test("secrets_file = \"/etc/resolute/secrets.toml\"\n");
        let redactor = seed_from_config(Redactor::new(), &config);
        let (clean, report) = redactor.redact("cannot read /etc/resolute/secrets.toml");
        assert!(
            report.is_empty() && clean.contains("/etc/resolute/secrets.toml"),
            "the path to the secrets file was registered as a secret: {clean}"
        );
    }

    #[test]
    fn every_entry_under_the_secrets_table_is_registered_whatever_it_is_called() {
        let config = crate::config::from_str_for_test("[secrets]\nnote = \"plain-words-0001\"\n");
        let redactor = seed_from_config(Redactor::new(), &config);
        let (clean, report) = redactor.redact("the note says plain-words-0001 here");
        assert!(
            !report.is_empty() && !clean.contains("plain-words-0001"),
            "a value an operator put under `[secrets]` reaches the log, so what they \
             called it is what decided whether it was held as a credential: {clean}"
        );

        let elsewhere = crate::config::from_str_for_test("[model]\nid = \"vendor/named\"\n");
        let ordinary = seed_from_config(Redactor::new(), &elsewhere);
        let (kept, quiet) = ordinary.redact("the model is vendor/named");
        assert!(
            quiet.is_empty() && kept.contains("vendor/named"),
            "an ordinary setting is seeded as a secret, so the assertion above holds \
             for everything: {kept}"
        );
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct EncodedEdges {
    before: Option<(u8, u8)>,
    after: Option<(u8, u8)>,
}

fn sextet(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

impl EncodedEdges {
    fn edges_agree(&self, text: &str, from: usize, to: usize) -> Option<bool> {
        let before = from.checked_sub(1).and_then(|at| text.as_bytes().get(at)).and_then(|byte| sextet(*byte));
        let after = text.as_bytes().get(to).and_then(|byte| sextet(*byte));
        let mut complete = true;
        for (wanted, seen) in [(self.before, before), (self.after, after)] {
            if let Some((mask, bits)) = wanted {
                match seen {
                    Some(seen) if seen & mask != bits => return Some(false),
                    Some(_) => {},
                    None => complete = false,
                }
            }
        }
        complete.then_some(true)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct KnownOrigin {
    raw: String,
    edges: Option<EncodedEdges>,
}

fn encoded_interiors(value: &str) -> Vec<(String, EncodedEdges)> {
    if too_short_to_isolate(value) { return Vec::new(); }
    use base64::Engine;
    let mut forms = Vec::new();
    for engine in [&base64::engine::general_purpose::STANDARD, &base64::engine::general_purpose::URL_SAFE] {
        for prefix in 0usize..3 {
            let mut surrounded = vec![0u8; prefix];
            surrounded.extend_from_slice(value.as_bytes());
            let encoded = engine.encode(&surrounded);
            let from = (prefix * 8).div_ceil(6);
            let to = (surrounded.len() * 8) / 6;
            let leading = prefix * 8 % 6;
            let trailing = surrounded.len() * 8 % 6;
            let before = (leading != 0).then(|| {
                let mask = (1u8 << (6 - leading)) - 1;
                (mask, sextet(encoded.as_bytes()[from - 1]).unwrap() & mask)
            });
            let after = (trailing != 0).then(|| {
                let mask = 63 ^ ((1u8 << (6 - trailing)) - 1);
                (mask, sextet(encoded.as_bytes()[to]).unwrap() & mask)
            });
            let form = (encoded[from..to].to_string(), EncodedEdges { before, after });
            if !forms.contains(&form) { forms.push(form); }
        }
    }
    forms
}

fn normalized_edge_views(text: &str) -> Vec<(String, Vec<usize>)> {
    the_joins(text, true, false).into_iter().map(|(joined, origin, _)| {
        let (normalized, encoded_origin) = url_normalized(&joined);
        let positions = encoded_origin.iter().map(|at| origin.get(*at).copied().unwrap_or(text.len())).collect();
        (normalized, positions)
    }).collect()
}

fn known_forms(value: &str) -> Vec<String> {
    let mut forms = ordinary_forms(value);
    for (form, _) in encoded_interiors(value) {
        if !forms.contains(&form) { forms.push(form); }
    }
    forms
}

fn ordinary_forms(value: &str) -> Vec<String> {
    let encoded = |lowercase: bool| -> String {
        value.bytes().map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (byte as char).to_string(),
            _ if lowercase => format!("%{byte:02x}"),
            _ => format!("%{byte:02X}"),
        }).collect()
    };
    let upper = encoded(false);
    let lower = encoded(true);
    let mut forms = vec![value.to_string(), upper.clone(), lower.clone(), upper.replace("%20", "+"), lower.replace("%20", "+")];
    for printed in [json_string_inner(value), value.replace('\'', "'\\''"), shell_double_quoted_inner(value), json_with_only_ascii(value), json_safe_for_html(value), value.replace('\'', "'\"'\"'"), shell_quoted_word(value)] {
        if printed != value && !forms.contains(&printed) { forms.push(printed); }
    }
    for printed in json_punctuation_forms(value) {
        if printed != value && !forms.contains(&printed) { forms.push(printed); }
    }
    if too_short_to_isolate(value) { return forms; }
    use base64::Engine;
    for engine in [&base64::engine::general_purpose::STANDARD, &base64::engine::general_purpose::URL_SAFE] {
        let printed = engine.encode(value.as_bytes());
        let unpadded = printed.trim_end_matches('=').to_string();
        let wrapped = BASE64_WRAP_WIDTHS.iter().filter(|width| unpadded.len().div_ceil(**width) <= WRAPPED_LINES_KEPT_AS_FORMS).flat_map(|width| unpadded.as_bytes().chunks(*width).map(|line| String::from_utf8_lossy(line).into_owned()).filter(|line| line.len() == *width || !too_short_to_isolate(line)).collect::<Vec<_>>());
        for printed in [printed.trim_end_matches('=').to_string(), printed.clone()].into_iter().chain(wrapped) {
            if printed != value && !forms.contains(&printed) { forms.push(printed); }
        }
    }
    forms
}

const BASE64_WRAP_WIDTHS: [usize; 2] = [76, 64];

const NARROWEST_WRAP: usize = 64;

const WRAPPED_LINES_KEPT_AS_FORMS: usize = 8;

fn json_string_inner(value: &str) -> String {
    let quoted = Value::from(value).to_string();
    quoted.strip_prefix('"').and_then(|held| held.strip_suffix('"')).unwrap_or(&quoted).to_string()
}

fn json_with_only_ascii(value: &str) -> String {
    json_string_inner(value).chars().map(|character| match character {
        ' '..='~' => character.to_string(),
        _ => character.encode_utf16(&mut [0; 2]).iter().map(|unit| format!("\\u{unit:04x}")).collect(),
    }).collect()
}

fn json_safe_for_html(value: &str) -> String {
    json_string_inner(value).chars().map(|character| match character {
        '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => format!("\\u{:04x}", character as u32),
        _ => character.to_string(),
    }).collect()
}

fn json_punctuation_forms(value: &str) -> Vec<String> {
    if !value.contains(['"', '/']) { return Vec::new(); }
    let mut forms = Vec::new();
    for base in [json_string_inner(value), json_with_only_ascii(value), json_safe_for_html(value)] {
        for unicode_quote in [false, true] {
            for slash in ["/", r"\/", r"\u002f", r"\u002F"] {
                if !unicode_quote && slash == "/" { continue; }
                let mut printed = String::new();
                let mut characters = base.chars();
                while let Some(character) = characters.next() {
                    match character {
                        '\\' => match characters.next() {
                            Some('"') if unicode_quote => printed.push_str(r"\u0022"),
                            Some(next) => { printed.push('\\'); printed.push(next); },
                            None => printed.push('\\'),
                        },
                        '/' => printed.push_str(slash),
                        other => printed.push(other),
                    }
                }
                if !forms.contains(&printed) { forms.push(printed); }
            }
        }
    }
    forms
}

fn shell_quoted_word(value: &str) -> String {
    if value.chars().any(|character| character.is_control()) { return value.to_string(); }
    value.chars().enumerate().flat_map(|(at, character)| {
        let escaped = matches!(character, ' ' | '!' | '"' | '$' | '&' | '\'' | '(' | ')' | '*' | ',' | ';' | '<' | '>' | '?' | '[' | '\\' | ']' | '^' | '`' | '{' | '|' | '}') || at == 0 && matches!(character, '#' | '~');
        escaped.then_some('\\').into_iter().chain(std::iter::once(character))
    }).collect()
}

fn shell_double_quoted_inner(value: &str) -> String {
    value.chars().flat_map(|character| match character {
        '"' | '\\' | '$' | '`' => vec!['\\', character],
        _ => vec![character],
    }).collect()
}

#[derive(Clone, Debug, Default)]
pub struct Redactor {
    known: Vec<(String, String)>,
    known_values: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
    origins: BTreeMap<String, BTreeMap<String, Vec<KnownOrigin>>>,
    allow: Vec<String>,
    allowed_project_values: std::collections::BTreeSet<String>,
    allowed_project_origins: std::collections::BTreeSet<String>,
}

impl Redactor {
    pub fn new() -> Redactor {
        Redactor::default()
    }

    #[cfg(test)]
    pub fn known_len(&self) -> usize {
        self.known.len()
    }

    pub fn with_known(mut self, name: impl Into<String>, value: impl Into<String>) -> Redactor {
        let value = value.into();
        let name = name.into();
        if value.is_empty() { return self; }
        let forms = ordinary_forms(&value).into_iter().map(|form| (form, None))
            .chain(encoded_interiors(&value).into_iter().map(|(form, edges)| (form, Some(edges))));
        for (form, edges) in forms {
            let origin = KnownOrigin { raw: value.clone(), edges };
            let origins = self.origins.entry(name.clone()).or_default().entry(form.clone()).or_default();
            if !origins.contains(&origin) { origins.push(origin); }
            let value = form;
            if !self.known_values.get(&name).is_some_and(|values| values.contains(&value)) {
                self.known_values.entry(name.clone()).or_default().insert(value.clone());
                let at = self.known.partition_point(|(_, held)| held.len() >= value.len());
                self.known.insert(at, (name.clone(), value));
            }
        }
        self
    }

    pub(crate) fn with_known_from(mut self, other: &Self) -> Self {
        for (name, value) in &other.known {
            if let Some(incoming) = other.origins.get(name).and_then(|forms| forms.get(value)) {
                let origins = self.origins.entry(name.clone()).or_default().entry(value.clone()).or_default();
                for origin in incoming { if !origins.contains(origin) { origins.push(origin.clone()); } }
            }
            if !self.known_values.get(name).is_some_and(|values| values.contains(value)) {
                self.known_values.entry(name.clone()).or_default().insert(value.clone());
                let at = self.known.partition_point(|(_, held)| held.len() >= value.len());
                self.known.insert(at, (name.clone(), value.clone()));
            }
        }
        self
    }

    #[cfg(test)]
    fn with_allow(self, value: &str) -> Redactor {
        let toml = format!("[redaction]\nallow = [{}]\n", serde_json::json!(value));
        self.allow_from_config(&crate::config::from_str_for_test(&toml))
    }

    fn outward_name(&self, name: &str) -> String {
        let exposes = |name: &str| self.known.iter().any(|(_, form)| name.contains(form));
        if !exposes(name) { name.to_string() }
        else if !exposes("known_value") { "known_value".to_string() }
        else { String::new() }
    }

    fn outward_groups(&self, mut groups: Vec<(Hidden, Vec<Hidden>)>) -> Vec<(Hidden, Vec<Hidden>)> {
        for (group, _) in &mut groups { group.name = self.outward_name(&group.name); }
        groups
    }

    fn known_reason(&self, name: &str) -> String {
        let name = self.outward_name(name);
        if name.is_empty() { "known secret".to_string() } else { format!("known secret `{name}`") }
    }

    fn known_is_allowed(&self, name: &str, value: &str) -> bool {
        name == "project_credential" && self.allowed_project_values.contains(value)
            && self.origins.get(name).and_then(|forms| forms.get(value)).is_some_and(|origins| {
                !origins.is_empty() && origins.iter().all(|origin| self.origin_is_allowed(value, origin))
            })
    }

    fn origin_is_allowed(&self, value: &str, origin: &KnownOrigin) -> bool {
        self.allowed_project_origins.contains(&origin.raw) || (origin.edges.is_none() && origin.raw != value && self.allowed_project_values.contains(value))
    }

    fn interior_only(&self, name: &str, value: &str) -> bool {
        self.origins.get(name).and_then(|forms| forms.get(value)).is_some_and(|origins| {
            !origins.is_empty() && origins.iter().all(|origin| origin.edges.is_some())
        })
    }

    fn private_edges(&self, name: &str, value: &str) -> Option<Vec<&EncodedEdges>> {
        let origins = self.origins.get(name)?.get(value)?;
        let private = |origin: &&KnownOrigin| name != "project_credential" || !self.origin_is_allowed(value, origin);
        if origins.iter().filter(private).any(|origin| origin.edges.is_none()) { return None; }
        Some(origins.iter().filter(private).filter_map(|origin| origin.edges.as_ref()).collect())
    }

    fn hidden_at(&self, name: &str, value: &str, text: &str, start: usize, end: usize, views: Option<&[(String, Vec<usize>)]>) -> bool {
        let Some(private) = self.private_edges(name, value) else { return true };
        if private.is_empty() { return false; }
        let Some(views) = views else {
            return private.iter().any(|edges| edges.edges_agree(text, start, end) != Some(false));
        };
        let mut decided = vec![false; private.len()];
        for (normalized, positions) in views {
            let from = positions.partition_point(|at| *at < start);
            let to = positions.partition_point(|at| *at < end);
            if normalized.get(from..to) != Some(value) { continue; }
            for (index, edges) in private.iter().enumerate() {
                match edges.edges_agree(normalized, from, to) {
                    Some(true) => return true,
                    Some(false) => decided[index] = true,
                    None => {},
                }
            }
        }
        decided.iter().any(|known| !known)
    }

    fn known_ranges(&self, text: &str, name: &str, value: &str) -> Vec<(usize, usize)> {
        let found = known_value_ranges(text, value);
        if found.is_empty() { return found; }
        let views = (self.private_edges(name, value).is_some_and(|edges| !edges.is_empty()) && text.contains(['\n', '\r', '%']))
            .then(|| normalized_edge_views(text));
        found.into_iter().filter(|(start, end)| self.hidden_at(name, value, text, *start, *end, views.as_deref())).collect()
    }

    pub fn allow_from_config(mut self, config: &crate::config::Config) -> Redactor {
        if let Some(entry) = config.get("redaction.allow")
            && let crate::config::value::Node::Array(items) = &entry.node
        {
            for item in items {
                if let crate::config::value::Node::Scalar(crate::config::value::Scalar::String(
                    text,
                )) = item
                {
                    self.allowed_project_origins.insert(text.clone());
                    self.allowed_project_values.extend(known_forms(text));
                    let pgpass = text.replace('\\', "\\\\").replace(':', "\\:");
                    self.allowed_project_origins.insert(pgpass.clone());
                    self.allowed_project_values.extend(known_forms(&pgpass));

                    if let Ok(encoded) = serde_json::to_string(text)
                        && let Some(encoded) = encoded.strip_prefix('"').and_then(|body| body.strip_suffix('"'))
                    {
                        self.allowed_project_origins.insert(encoded.to_string());
                        self.allowed_project_values.extend(known_forms(encoded));
                    }
                    self.allow.push(text.clone());
                }
            }
        }
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    pub line: usize,
    pub kind: String,
    pub reference: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub count: usize,
    pub types: BTreeMap<String, usize>,
    pub positions: Vec<Position>,
}

impl Report {
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    fn record(&mut self, line: usize, kind: &str, reference: Option<String>) {
        self.count += 1;
        *self.types.entry(kind.to_string()).or_insert(0) += 1;
        self.positions.push(Position {
            line,
            kind: kind.to_string(),
            reference,
        });
    }

    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("count".into(), Value::from(self.count));

        let mut types = Map::new();
        for (kind, n) in &self.types {
            types.insert(kind.clone(), Value::from(*n));
        }
        out.insert("types".into(), Value::Object(types));

        let positions: Vec<Value> = self
            .positions
            .iter()
            .map(|p| {
                let mut entry = Map::new();
                entry.insert("line".into(), Value::from(p.line));
                entry.insert("type".into(), Value::from(p.kind.clone()));
                if let Some(reference) = &p.reference {
                    entry.insert("ref".into(), Value::from(reference.clone()));
                }
                Value::Object(entry)
            })
            .collect();
        out.insert("positions".into(), Value::Array(positions));
        Value::Object(out)
    }
}

fn url_normalized(text: &str) -> (String, Vec<usize>) {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut origin = Vec::with_capacity(bytes.len() + 1);
    let mut at = 0;
    while at < bytes.len() {
        let escape = (bytes[at] == b'%' && at + 2 < bytes.len() && bytes[at + 1].is_ascii_hexdigit() && bytes[at + 2].is_ascii_hexdigit())
            .then(|| u8::from_str_radix(&text[at + 1..at + 3], 16).ok())
            .flatten();
        match escape {
            Some(byte) if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') => {
                out.push(byte);
                origin.push(at);
                at += 3;
            }
            Some(_) => {
                for (offset, byte) in bytes[at..at + 3].iter().enumerate() {
                    out.push(byte.to_ascii_uppercase());
                    origin.push(at + offset);
                }
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                origin.push(at);
                at += 1;
            }
        }
    }
    origin.push(bytes.len());
    (String::from_utf8(out).unwrap_or_else(|_| text.to_string()), origin)
}

static HELD_KEY_DETECTORS: LazyLock<std::sync::RwLock<std::collections::HashMap<PathBuf, Vec<[u8; 32]>>>> = LazyLock::new(Default::default);

fn the_detectors_kept_for(root: &Path) -> PathBuf {
    std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())
}

fn detectors_of_root<'a>(held: &'a mut std::collections::HashMap<PathBuf, Vec<[u8; 32]>>, root: &Path) -> &'a mut Vec<[u8; 32]> {
    held.entry(the_detectors_kept_for(root)).or_insert_with(|| {
        crate::projects::person::detectors_at(root).unwrap_or_else(|why| {
            eprintln!("{why}");
            Vec::new()
        })
    })
}

static HELD_KEY_HEX_SPANS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[0-9A-Fa-f][0-9A-Fa-f \t:\r\n]{62,}[0-9A-Fa-f]").expect("the held key hex span pattern is a valid regex")
});

static HELD_KEY_BASE64_RUNS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[A-Za-z0-9+/_-]{43,}={0,2}").expect("the held key base64 run pattern is a valid regex")
});

static HELD_KEY_DUMP_LINES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^[ \t]*([0-9A-Fa-f]{6,10}):?((?:[ \t]{1,3}[0-9A-Fa-f]{2,8})+)[^\n]*").expect("the held key dump line pattern is a valid regex")
});

pub const HELD_KEY: &str = "person_key";

pub const MOST_HELD_KEY_SCAN_BYTES: u64 = 256 * 1024 * 1024;

const HELD_KEY_SCAN_READ: usize = 64 * 1024;

const HELD_KEY_SCAN_CARRIED: usize = 4 * 1024;

const WIDEST_DUMP_LINE_BYTES: u64 = 256;

#[cfg(test)]
thread_local! {
    pub(crate) static HELD_KEYS_IN_THIS_TEST: std::cell::RefCell<Option<Vec<[u8; 32]>>> = const { std::cell::RefCell::new(None) };
}

fn held_detectors() -> Vec<[u8; 32]> {
    #[cfg(test)]
    if let Some(held) = HELD_KEYS_IN_THIS_TEST.with(|held| held.borrow().clone()) {
        return held;
    }
    let Some(layout) = crate::storage::Layout::held_by_this_process() else {
        let held = HELD_KEY_DETECTORS.read().unwrap_or_else(|poison| poison.into_inner());
        return held.values().flatten().copied().collect();
    };
    if let Some(found) = HELD_KEY_DETECTORS.read().unwrap_or_else(|poison| poison.into_inner()).get(&the_detectors_kept_for(layout.root())) {
        return found.clone();
    }
    detectors_of_root(&mut HELD_KEY_DETECTORS.write().unwrap_or_else(|poison| poison.into_inner()), layout.root()).clone()
}

pub enum HeldKeyScan {
    Absent { read: Option<u64> },
    Held,
    Unread { length: u64 },
}

pub fn watch_for_held_keys(root: &Path, detectors: &[[u8; 32]]) {
    let mut kept = HELD_KEY_DETECTORS.write().unwrap_or_else(|poison| poison.into_inner());
    let held = detectors_of_root(&mut kept, root);
    for detector in detectors {
        if !held.contains(detector) {
            held.push(*detector);
        }
    }
}

fn within_its_lines(text: &str, mut start: usize, mut end: usize) -> (usize, usize) {
    let glued = |at: Option<char>| at.is_some_and(char::is_alphanumeric);
    if glued(text[end..].chars().next()) && let Some(cut) = text[start..end].rfind('\n') {
        end = start + cut;
    }
    if glued(text[..start].chars().next_back()) && let Some(cut) = text[start..end].find('\n') {
        start += cut + 1;
    }
    (start, end.max(start))
}

fn dump_line_width(lines: Vec<(&str, usize)>) -> usize {
    [16, 10]
        .into_iter()
        .find_map(|radix| {
            let offsets: Vec<u64> = lines.iter().map(|(offset, _)| u64::from_str_radix(offset, radix).ok()).collect::<Option<_>>()?;
            let step = offsets.get(1)?.checked_sub(offsets[0]).filter(|step| (1..=WIDEST_DUMP_LINE_BYTES).contains(step))?;
            let even = offsets.windows(2).all(|pair| pair[1].checked_sub(pair[0]) == Some(step));
            let full = lines.split_last().is_some_and(|(_, before)| before.iter().all(|(_, digits)| *digits as u64 >= 2 * step));
            (even && full).then_some(step as usize)
        })
        .unwrap_or(16)
}

fn held_key_ranges(text: &str) -> Vec<(usize, usize)> {
    let held = held_detectors();
    if held.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(usize, usize)> = HELD_KEY_HEX_SPANS
        .find_iter(text)
        .map(|span| within_its_lines(text, span.start(), span.end()))
        .filter(|(start, end)| {
            let digits: Vec<u8> = text[*start..*end].bytes().filter(u8::is_ascii_hexdigit).collect();
            digits.len() >= 64 && crate::projects::person::hex_digits_hold_a_held_key(&digits, &held)
        })
        .collect();
    found.extend(
        HELD_KEY_BASE64_RUNS
            .find_iter(text)
            .filter(|run| crate::projects::person::base64_run_holds_a_held_key(run.as_str(), &held))
            .map(|run| (run.start(), run.end())),
    );
    let mut block: Vec<(usize, usize, &str, Vec<u8>)> = Vec::new();
    let mut blocks = Vec::new();
    for line in HELD_KEY_DUMP_LINES.captures_iter(text) {
        let (Some(whole), Some(offset), Some(groups)) = (line.get(0), line.get(1), line.get(2)) else { continue };
        let digits: Vec<u8> = groups.as_str().bytes().filter(u8::is_ascii_hexdigit).collect();
        if block.last().is_some_and(|(_, end, _, _)| !text[*end..whole.start()].trim_matches(['\r', '\n']).is_empty()) {
            blocks.push(std::mem::take(&mut block));
        }
        block.push((whole.start(), whole.end(), offset.as_str(), digits));
    }
    blocks.push(block);
    found.extend(blocks.iter().filter(|lines| !lines.is_empty()).filter(|lines| {
        let width = dump_line_width(lines.iter().map(|(_, _, offset, digits)| (*offset, digits.len())).collect());
        let digits: Vec<u8> = lines.iter().flat_map(|(_, _, _, line_digits)| line_digits.iter().take(2 * width).copied()).collect();
        crate::projects::person::hex_digits_hold_a_held_key(&digits, &held)
    }).filter_map(|lines| Some((lines.first()?.0, lines.last()?.1))));
    found.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in found {
        match merged.last_mut() {
            Some((_, held_end)) if start <= *held_end => *held_end = (*held_end).max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

pub fn a_held_key_is_in(file: &mut std::fs::File) -> std::io::Result<HeldKeyScan> {
    use std::io::{Read, Seek};
    let held = held_detectors();
    if held.is_empty() {
        return Ok(HeldKeyScan::Absent { read: None });
    }
    let length = file.metadata()?.len();
    if length > MOST_HELD_KEY_SCAN_BYTES {
        return Ok(HeldKeyScan::Unread { length });
    }
    let mut file = std::io::Read::take(&mut *file, MOST_HELD_KEY_SCAN_BYTES);
    let mut window = Vec::with_capacity(HELD_KEY_SCAN_READ + HELD_KEY_SCAN_CARRIED);
    let mut part = vec![0u8; HELD_KEY_SCAN_READ];
    let mut scanned = 0u64;
    let found = loop {
        let read = file.read(&mut part)?;
        scanned += read as u64;
        if read == 0 {
            break !held_key_ranges(&String::from_utf8_lossy(&window)).is_empty();
        }
        window.extend_from_slice(&part[..read]);
        let raw_holds = crate::projects::person::bytes_hold_a_held_key(&window, &held);
        if raw_holds || !held_key_ranges(&String::from_utf8_lossy(&window)).is_empty() {
            break true;
        }
        let keep = window.len().min(HELD_KEY_SCAN_CARRIED);
        window.drain(..window.len() - keep);
    };
    file.into_inner().rewind()?;
    Ok(if found { HeldKeyScan::Held } else { HeldKeyScan::Absent { read: Some(scanned) } })
}

pub const HELD_KEY_IN_WHAT_WAS_SENT: &str = "The offered file holds a private key of this installation's person key, so sending it stopped before the key. The operator removes the key from the file; the agent can then offer it again.";

pub struct HeldKeyGuard<R> {
    inner: R,
    held: Vec<[u8; 32]>,
    window: Vec<u8>,
    checked: Vec<u8>,
    given: usize,
    ended: bool,
    stopped: bool,
}

impl<R: std::io::Read> HeldKeyGuard<R> {
    pub fn around(inner: R) -> HeldKeyGuard<R> {
        HeldKeyGuard { inner, held: held_detectors(), window: Vec::new(), checked: Vec::new(), given: 0, ended: false, stopped: false }
    }

    fn holds_a_key(&self) -> bool {
        crate::projects::person::bytes_hold_a_held_key(&self.window, &self.held) || !held_key_ranges(&String::from_utf8_lossy(&self.window)).is_empty()
    }
}

impl<R: std::io::Read> std::io::Read for HeldKeyGuard<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.held.is_empty() {
            return self.inner.read(out);
        }
        if self.stopped {
            return Err(std::io::Error::other(HELD_KEY_IN_WHAT_WAS_SENT));
        }
        loop {
            if self.given < self.checked.len() {
                let count = out.len().min(self.checked.len() - self.given);
                out[..count].copy_from_slice(&self.checked[self.given..self.given + count]);
                self.given += count;
                return Ok(count);
            }
            if self.ended {
                return Ok(0);
            }
            self.checked.clear();
            self.given = 0;
            let mut part = vec![0u8; HELD_KEY_SCAN_READ];
            let read = self.inner.read(&mut part)?;
            if read == 0 {
                if !held_key_ranges(&String::from_utf8_lossy(&self.window)).is_empty() {
                    self.stopped = true;
                    self.window.clear();
                    return Err(std::io::Error::other(HELD_KEY_IN_WHAT_WAS_SENT));
                }
                self.checked = std::mem::take(&mut self.window);
                self.ended = true;
                continue;
            }
            self.window.extend_from_slice(&part[..read]);
            if self.holds_a_key() {
                self.stopped = true;
                self.window.clear();
                self.checked.clear();
                return Err(std::io::Error::other(HELD_KEY_IN_WHAT_WAS_SENT));
            }
            let keep = self.window.len().min(HELD_KEY_SCAN_CARRIED);
            self.checked = self.window.drain(..self.window.len() - keep).collect();
        }
    }
}

static A_CONTINUED_LINE_OPENS_WITH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[ \t]*(?:(?:[-*>|#]+|[0-9]+[.)]?)[ \t]+|[0-9]+[:)][ \t]*))*[ \t]*").expect("the pattern for what opens a continued line is a valid regex")
});

static A_CONTINUED_LINE_IS_MARKED_WITH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[ \t]*[-*>|#]+[ \t]+)*[ \t]*").expect("the pattern for the markers before a continued line is a valid regex")
});

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Openings {
    Kept,
    Marks,
    All,
}

impl Openings {
    fn opening_in(self, line: &str) -> &str {
        match self {
            Openings::Kept => "",
            Openings::Marks => A_CONTINUED_LINE_IS_MARKED_WITH.find(line).map_or("", |marks| marks.as_str()),
            Openings::All => what_opens(line),
        }
    }
}

fn matched_across_lines(value: &str) -> bool {
    !too_short_to_isolate(value) && !value.contains(['\n', '\r'])
}

fn held_back_for(value: &str, opening: usize) -> usize {
    value.len() + (2 + opening) * value.len().div_ceil(NARROWEST_WRAP)
}

fn what_opens(line: &str) -> &str {
    A_CONTINUED_LINE_OPENS_WITH.find(line).map_or("", |opening| opening.as_str())
}

fn breaks_removed(text: &str, stripped: Openings, a_break_is_a_space: bool) -> (String, Vec<usize>) {
    let mut joined = String::with_capacity(text.len());
    let mut origin = Vec::with_capacity(text.len());
    let mut line_starts_at = 0;
    for line in text.split_inclusive('\n') {
        let opening = if line_starts_at == 0 { "" } else { stripped.opening_in(line) };
        if line_starts_at > 0 && a_break_is_a_space {
            joined.push(' ');
            origin.push(line_starts_at - 1);
        }
        let data = line.strip_prefix(opening).unwrap_or(line);
        let data_starts_at = line_starts_at + opening.len();
        for (at, character) in data.char_indices() {
            if matches!(character, '\n' | '\r') { continue; }
            joined.push(character);
            origin.extend(data_starts_at + at..data_starts_at + at + character.len_utf8());
        }
        line_starts_at += line.len();
    }
    (joined, origin)
}

fn the_joins(text: &str, opened: bool, spaced: bool) -> Vec<(String, Vec<usize>, Openings)> {
    let mut joins = vec![(Openings::Kept, false)];
    if opened { joins.push((Openings::Marks, false)); }
    if spaced { joins.push((Openings::Marks, true)); }
    if opened { joins.push((Openings::All, false)); }
    joins.into_iter().map(|(stripped, a_break_is_a_space)| {
        let (joined, origin) = breaks_removed(text, stripped, a_break_is_a_space);
        (joined, origin, stripped)
    }).collect()
}

fn wrapped_value_ranges(text: &str, joined: &str, origin: &[usize], value: &str) -> Vec<(usize, usize)> {
    if !matched_across_lines(value) { return Vec::new(); }
    joined.match_indices(value)
        .filter_map(|(at, matched)| Some((*origin.get(at)?, origin.get(at + matched.len() - 1)? + 1)))
        .filter(|(start, end)| text.get(*start..*end).is_some_and(|span| span.contains(['\n', '\r'])))
        .collect()
}

fn begins_inside_an_opening(text: &str, start: usize, breaks: &[usize]) -> bool {
    let line_starts_at = breaks[..breaks.partition_point(|at| *at < start)].last().map_or(0, |at| at + 1);
    line_starts_at > 0 && text.get(line_starts_at..).is_some_and(|line| start < line_starts_at + what_opens(line).len())
}

fn redaction_placeholder(name: &str) -> String {
    if name.is_empty() { "[REDACTED]".to_string() } else { format!("[REDACTED:{name}]") }
}

fn each_line_of_masked(text: &str, name: &str, openings: Openings) -> String {
    text.split_inclusive('\n').enumerate().map(|(at, piece)| {
        let body = piece.trim_end_matches(['\n', '\r']);
        let ending = piece.strip_prefix(body).unwrap_or_default();
        let opening = if at == 0 { "" } else { openings.opening_in(body) };
        let data = body.strip_prefix(opening).unwrap_or(body);
        if data.is_empty() { format!("{body}{ending}") } else { format!("{opening}{}{ending}", redaction_placeholder(name)) }
    }).collect()
}

fn the_longest_tail_that_begins(value: &str, text: &str) -> usize {
    let wanted = value.as_bytes();
    let mut falls_back = vec![0usize; wanted.len()];
    let mut kept = 0;
    for (at, byte) in wanted.iter().enumerate().skip(1) {
        while kept > 0 && *byte != wanted[kept] { kept = falls_back[kept - 1]; }
        if *byte == wanted[kept] { kept += 1; }
        falls_back[at] = kept;
    }
    let seen = text.as_bytes();
    let mut matched = 0;
    for byte in seen.iter().skip(seen.len().saturating_sub(wanted.len())) {
        while matched > 0 && (matched == wanted.len() || *byte != wanted[matched]) { matched = falls_back[matched - 1]; }
        if *byte == wanted[matched] { matched += 1; }
    }
    matched
}

#[derive(Clone, Debug)]
struct Hidden {
    start: usize,
    end: usize,
    name: String,
    kind: &'static str,
    one_placeholder: bool,
    across_lines: bool,
    openings: Openings,
}

impl Hidden {
    fn on_one_line(start: usize, end: usize, name: &str) -> Hidden {
        Hidden { start, end, name: name.to_string(), kind: "known_value", one_placeholder: false, across_lines: false, openings: Openings::All }
    }

    fn in_one_placeholder(start: usize, end: usize, name: &str, kind: &'static str) -> Hidden {
        Hidden { start, end, name: name.to_string(), kind, one_placeholder: true, across_lines: true, openings: Openings::Kept }
    }

    fn wrapped(start: usize, end: usize, name: &str, openings: Openings) -> Hidden {
        Hidden { start, end, name: name.to_string(), kind: "known_value", one_placeholder: false, across_lines: true, openings }
    }

    fn reference(&self) -> Option<String> {
        (self.kind != HELD_KEY && !self.name.is_empty()).then(|| self.name.clone())
    }
}

fn joined_where_they_overlap(mut found: Vec<Hidden>) -> Vec<(Hidden, Vec<Hidden>)> {
    found.sort_by_key(|hidden| (hidden.start, std::cmp::Reverse(hidden.end)));
    let mut groups: Vec<(Hidden, Vec<Hidden>)> = Vec::new();
    for hidden in found {
        match groups.last_mut() {
            Some((group, members)) if hidden.start < group.end => {
                group.end = group.end.max(hidden.end);
                group.one_placeholder |= hidden.one_placeholder;
                group.across_lines |= hidden.across_lines;
                group.openings = group.openings.min(hidden.openings);
                members.push(hidden);
            }
            _ => groups.push((hidden.clone(), vec![hidden])),
        }
    }
    for (group, members) in &mut groups {
        if let Some(widest) = members.iter().rev().max_by_key(|member| member.end - member.start) {
            group.name = widest.name.clone();
            group.kind = widest.kind;
        }
    }
    groups
}

fn lines_each_group_moves(text: &str, groups: &[(Hidden, Vec<Hidden>)]) -> Vec<(usize, isize, String)> {
    let mut written = 0;
    let mut from = 0;
    let mut moves = Vec::new();
    for (group, _) in groups {
        let masked = if group.one_placeholder { redaction_placeholder(&group.name) } else { each_line_of_masked(&text[group.start..group.end], &group.name, group.openings) };
        written += group.start - from + masked.len();
        from = group.end;
        let breaks = |piece: &str| piece.matches('\n').count() as isize;
        let moved = breaks(&text[group.start..group.end]) - breaks(&masked);
        if moved != 0 { moves.push((written, moved, masked.rsplit('\n').next().unwrap_or_default().to_string())); }
    }
    moves
}

fn each_kind_once(members: &[Hidden]) -> Vec<&Hidden> {
    let mut seen: Vec<&Hidden> = Vec::new();
    for member in members {
        if !seen.iter().any(|held| held.kind == member.kind && held.name == member.name) { seen.push(member); }
    }
    seen
}

fn with_hidden_masked(text: &str, groups: &[(Hidden, Vec<Hidden>)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for (group, _) in groups {
        out.push_str(&text[from..group.start]);
        if group.one_placeholder {
            out.push_str(&redaction_placeholder(&group.name));
        } else {
            out.push_str(&each_line_of_masked(&text[group.start..group.end], &group.name, group.openings));
        }
        from = group.end;
    }
    out.push_str(&text[from..]);
    out
}

fn known_value_ranges(text: &str, value: &str) -> Vec<(usize, usize)> {
    if !text.contains('%') && !value.contains('%') {
        return text.match_indices(value).map(|(at, matched)| (at, at + matched.len())).collect();
    }
    let (wanted, _) = url_normalized(value);
    let (seen, origin) = url_normalized(text);
    if wanted.is_empty() || origin.len() != seen.len() + 1 {
        return text.match_indices(value).map(|(at, matched)| (at, at + matched.len())).collect();
    }
    seen.match_indices(wanted.as_str())
        .map(|(at, matched)| (origin[at], origin[at + matched.len()]))
        .filter(|(start, end)| text.is_char_boundary(*start) && text.is_char_boundary(*end))
        .collect()
}

fn credential_file_end(candidate: &str, base: Option<&std::path::Path>) -> Option<usize> {
    let (name, raw) = candidate.split_once(['=', ':'])?;
    let trimmed = raw.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\''));
    let full = trimmed.trim_end();
    let full_path = if let Some(tail) = full.strip_prefix("~/") {
        std::env::var_os("HOME").map(std::path::PathBuf::from).map(|home| home.join(tail))
    } else { Some(std::path::PathBuf::from(full)) };
    if full_path.as_ref().is_some_and(|path| {
        if path.is_absolute() { path.is_file() } else { base.map_or_else(|| path.is_file(), |base| base.join(path).is_file()) }
    }) { return Some(candidate.len() - trimmed.len() + full.len()); }
    let value = trimmed.split([';', '&', '|', '(', ')']).next()?.trim_end();
    if value.is_empty() { return None; }
    let end = candidate.len() - trimmed.len() + value.len();
    let name = name.trim().to_ascii_lowercase();
    let file_name = name.ends_with("_file") || name.ends_with("-file");
    let path_form = ["/", "./", "../", "~/"].iter().any(|prefix| value.starts_with(prefix));
    (file_name && path_form).then_some(end)
}

impl Redactor {
    pub fn redact(&self, text: &str) -> (String, Report) {
        let mut inside_private_key = false;
        self.redact_from(text, &mut inside_private_key)
    }

    pub fn redact_from(
        &self,
        text: &str,
        inside_private_key: &mut bool,
    ) -> (String, Report) {
        let mut report = Report::default();
        let mut out = String::with_capacity(text.len());
        let across: Vec<(Hidden, Vec<Hidden>)> = joined_where_they_overlap(self.hidden_in(text)).into_iter().filter(|(group, _)| group.across_lines).collect();
        let (mut line, mut counted) = (1, 0);
        for member in across.iter().flat_map(|(_, members)| each_kind_once(members)) {
            line += text.as_bytes()[counted..member.start.max(counted)].iter().filter(|byte| **byte == b'\n').count();
            counted = counted.max(member.start);
            let reference = member.reference().map(|name| self.outward_name(&name)).filter(|name| !name.is_empty());
            report.record(line, member.kind, reference);
        }
        let across = self.outward_groups(across);
        let shifts = lines_each_group_moves(text, &across);
        let spanning = if across.is_empty() { text.to_string() } else { with_hidden_masked(text, &across) };
        let text = spanning.as_str();

        let mut line_starts_at = 0;
        for (index, line) in text.split_inclusive('\n').enumerate() {
            let line_ends_at = line_starts_at + line.len();
            let moved_before: isize = shifts.iter().filter(|(ends_at, _, _)| *ends_at <= line_starts_at).map(|(_, moved, _)| *moved).sum();
            let on_this_line_moved: Vec<(isize, &str)> = shifts.iter().filter(|(ends_at, _, _)| line_starts_at < *ends_at && *ends_at <= line_ends_at).map(|(_, moved, marker)| (*moved, marker.as_str())).collect();
            line_starts_at = line_ends_at;
            let first_line = (index + 1) as isize + moved_before;
            let line_of = |current: &str, at: usize| -> usize {
                let mut seen = 0;
                let mut moved = 0;
                for (shift, marker) in &on_this_line_moved {
                    match current.get(seen..).and_then(|rest| rest.find(marker)) {
                        Some(found) if seen + found + marker.len() <= at => { seen += found + marker.len(); moved += shift; }
                        _ => break,
                    }
                }
                usize::try_from(first_line + moved).unwrap_or(1).max(1)
            };
            let line_no = usize::try_from(first_line).unwrap_or(1).max(1);
            let (body, newline) = match line.strip_suffix('\n') {
                Some(body) => (body, "\n"),
                None => (line, ""),
            };
            let mut current =
                strip_private_key_blocks(body, inside_private_key, line_no, &mut report);

            let mut on_this_line = Vec::new();
            for (name, value) in &self.known {
                if self.known_is_allowed(name, value) || self.interior_only(name, value) { continue; }
                let ranges = self.known_ranges(&current, name, value);
                if let Some((first, _)) = ranges.first().copied() {
                    let printed = self.outward_name(name);
                    report.record(line_of(&current, first), "known_value", (!printed.is_empty()).then(|| printed.clone()));
                    on_this_line.extend(ranges.into_iter().map(|(start, end)| Hidden::on_one_line(start, end, name)));
                }
            }
            let cut_short = self.collected_prefixes_after_a_key(&current);
            if let Some((first, _)) = cut_short.first().copied() {
                let printed = self.outward_name(COLLECTED_FROM_THE_PROJECT);
                report.record(line_of(&current, first), "known_value", (!printed.is_empty()).then(|| printed.clone()));
                on_this_line.extend(cut_short.into_iter().map(|(start, end)| Hidden::on_one_line(start, end, COLLECTED_FROM_THE_PROJECT)));
            }
            if !on_this_line.is_empty() {
                let over = self.patterns_reaching_past(&current, &on_this_line);
                on_this_line.extend(over);
                current = with_hidden_masked(&current, &self.outward_groups(joined_where_they_overlap(on_this_line)));
            }
            for (start, end) in held_key_ranges(&current).into_iter().rev() {
                report.record(line_of(&current, start), HELD_KEY, None);
                current.replace_range(start..end, &format!("[REDACTED:{HELD_KEY}]"));
            }

            if !ANY_PATTERN.is_match(&current) {
                out.push_str(&current);
                out.push_str(newline);
                continue;
            }

            for (kind, pattern) in PATTERNS.iter() {
                let mut from = 0;
                while let Some(found) = pattern.find_at(&current, from) {
                    let (start, end) = (found.start(), found.end());
                    if self.allow.iter().any(|a| a == found.as_str()) {
                        from = end;
                        continue;
                    }
                    let placeholder = format!("[REDACTED:{kind}]");
                    from = start + placeholder.len();
                    report.record(line_of(&current, start), kind, None);
                    current.replace_range(start..end, &placeholder);
                }
            }

            out.push_str(&current);
            out.push_str(newline);
        }

        (out, report)
    }

    fn continues(&self, name: &str, value: &str, data: &str) -> bool {
        !self.known_is_allowed(name, value) && matched_across_lines(value) && value.contains(data)
    }

    fn a_form_may_cross_lines(&self) -> bool {
        self.known.iter().any(|(name, value)| !self.known_is_allowed(name, value) && matched_across_lines(value))
    }

    fn wrapped_ranges(&self, text: &str) -> Vec<(usize, usize, String, Openings)> {
        if !text.contains('\n') || !self.a_form_may_cross_lines() { return Vec::new(); }
        let joins = the_joins(text, text.split('\n').skip(1).any(|line| !what_opens(line).is_empty()), self.a_spaced_form_may_cross_lines());
        let views = std::cell::OnceCell::new();
        let mut found = Vec::new();
        for (name, value) in &self.known {
            if self.known_is_allowed(name, value) { continue; }
            for (joined, origin, stripped) in &joins {
                let ranges = wrapped_value_ranges(text, joined, origin, value);
                if ranges.is_empty() { continue; }
                let context = self.private_edges(name, value).is_some_and(|edges| !edges.is_empty())
                    .then(|| views.get_or_init(|| normalized_edge_views(text)).as_slice());
                found.extend(ranges.into_iter().filter(|(start, end)| self.hidden_at(name, value, text, *start, *end, context)).map(|(start, end)| Hidden::wrapped(start, end, name, *stripped)));
            }
        }
        joined_where_they_overlap(found).into_iter().map(|(group, _)| (group.start, group.end, group.name, group.openings)).collect()
    }

    fn a_spaced_form_may_cross_lines(&self) -> bool {
        self.known.iter().any(|(name, value)| !self.known_is_allowed(name, value) && matched_across_lines(value) && value.contains([' ', '\t']))
    }

    fn where_a_cut_short_secret_begins(&self, text: &str, from: usize) -> (usize, Openings) {
        let mut found = self.hidden_in(text);
        found.push(Hidden::on_one_line(from, text.len(), ""));
        joined_where_they_overlap(found).into_iter().map(|(group, _)| group).find(|group| group.start <= from && from < group.end).map_or((from, Openings::All), |group| (group.start, group.openings))
    }

    fn patterns_reaching_past(&self, text: &str, known: &[Hidden]) -> Vec<Hidden> {
        if known.is_empty() || !ANY_PATTERN.is_match(text) { return Vec::new(); }
        let token = |character: char| !character.is_whitespace() && !matches!(character, '=' | ':' | '"' | '\'' | '`');
        let mut by_start: Vec<&Hidden> = known.iter().collect();
        by_start.sort_by_key(|held| held.start);
        let reach: Vec<usize> = by_start.iter().scan(0, |furthest, held| { *furthest = (*furthest).max(held.end); Some(*furthest) }).collect();
        let mut found = Vec::new();
        for (_, pattern) in PATTERNS.iter() {
            for matched in pattern.find_iter(text).filter(|matched| !self.allow.iter().any(|allowed| allowed == matched.as_str())) {
                let first = reach.partition_point(|end| *end <= matched.start());
                for held in by_start[first..].iter().take_while(|held| held.start < matched.end()).filter(|held| matched.start() < held.end) {
                    let before = text.get(matched.start()..held.start.max(matched.start())).unwrap_or_default();
                    let run_before = before.len() - before.trim_end_matches(token).len();
                    let after = text.get(held.end.min(matched.end())..matched.end()).unwrap_or_default();
                    let run_after = after.len() - after.trim_start_matches(token).len();
                    if run_before > 0 || run_after > 0 { found.push(Hidden::on_one_line(held.start - run_before, held.end + run_after, &held.name)); }
                }
            }
        }
        found
    }

    fn hidden_in(&self, text: &str) -> Vec<Hidden> {
        let mut found = Vec::new();
        let breaks: Vec<usize> = text.match_indices('\n').map(|(at, _)| at).collect();
        for (name, value) in &self.known {
            if self.known_is_allowed(name, value) { continue; }
            if value.contains('\n') {
                found.extend(text.match_indices(value.as_str()).map(|(at, matched)| Hidden::in_one_placeholder(at, at + matched.len(), name, "known_value")));
            } else {
                found.extend(self.known_ranges(text, name, value).into_iter().map(|(start, end)| {
                    let mut hidden = Hidden::on_one_line(start, end, name);
                    hidden.across_lines = self.interior_only(name, value);
                    if begins_inside_an_opening(text, start, &breaks) { hidden.openings = Openings::Kept; }
                    hidden
                }));
            }
        }
        found.extend(self.wrapped_ranges(text).into_iter().map(|(start, end, name, openings)| Hidden::wrapped(start, end, &name, openings)));
        found.extend(held_key_ranges(text).into_iter().map(|(start, end)| Hidden::in_one_placeholder(start, end, HELD_KEY, HELD_KEY)));
        found
    }

    fn reaches_across(&self, text: &str, cut: usize) -> Option<usize> {
        let known = self
            .known
            .iter()
            .filter(|(name, value)| !value.is_empty() && !self.known_is_allowed(name, value))
            .flat_map(|(name, value)| self.known_ranges(text, name, value));
        let patterns = PATTERNS
            .iter()
            .flat_map(|(_, pattern)| pattern.find_iter(text).map(|found| (found.start(), found.end())));
        let wrapped = self.wrapped_ranges(text).into_iter().map(|(start, end, _, _)| (start, end));
        let found = known.chain(wrapped).chain(patterns).chain(held_key_ranges(text)).map(|(start, end)| Hidden::on_one_line(start, end, "")).collect();
        joined_where_they_overlap(found).into_iter().map(|(group, _)| group).find(|group| group.start < cut && group.end > cut).map(|group| group.start)
    }

    pub fn survives(&self, text: &str) -> Option<String> {
        self.locate(text).map(|(kind, _)| kind)
    }

    pub fn argument_secret_in(&self, text: &str, base: Option<&std::path::Path>) -> Option<String> {
        self.locate_with_files(text, true, base).map(|(kind, _)| kind)
    }

    pub fn locate(&self, text: &str) -> Option<(String, usize)> {
        self.locate_with_files(text, false, None)
    }

    pub fn each_found(&self, text: &str) -> Vec<(String, String)> {
        let mut found = Vec::new();
        for (name, value) in &self.known {
            if self.known_is_allowed(name, value) { continue; }
            for _ in self.known_ranges(text, name, value) {
                found.push((self.known_reason(name), value.clone()));
            }
        }
        for (start, end, name, _) in self.wrapped_ranges(text) {
            found.push((self.known_reason(&name), text[start..end].to_string()));
        }
        for (start, end) in held_key_ranges(text) {
            found.push((HELD_KEY.to_string(), text[start..end].to_string()));
        }
        if !ANY_PATTERN.is_match(text) {
            return found;
        }
        for (kind, pattern) in PATTERNS.iter() {
            found.extend(
                pattern
                    .find_iter(text)
                    .filter(|matched| !self.allow.iter().any(|allowed| allowed == matched.as_str()))
                    .map(|matched| ((*kind).to_string(), matched.as_str().to_string())),
            );
        }
        found
    }

    fn locate_with_files(&self, text: &str, file_arguments: bool, base: Option<&std::path::Path>) -> Option<(String, usize)> {
        for (name, value) in &self.known {
            if self.known_is_allowed(name, value) { continue; }
            if let Some((at, _)) = self.known_ranges(text, name, value).first().copied() {
                return Some((self.known_reason(name), at + 1));
            }
        }
        if let Some((at, _, name, _)) = self.wrapped_ranges(text).into_iter().next() {
            return Some((self.known_reason(&name), at + 1));
        }
        if let Some((at, _)) = held_key_ranges(text).first().copied() {
            return Some((HELD_KEY.to_string(), at + 1));
        }
        if !ANY_PATTERN.is_match(text) {
            return None;
        }
        for (kind, pattern) in PATTERNS.iter() {
            let mut from = 0;
            while let Some(found) = pattern.find_at(text, from) {
                from = found.end();
                if file_arguments && *kind == "generic_secret"
                    && let Some(end) = credential_file_end(found.as_str(), base)
                {
                    from = found.start() + end;
                    continue;
                }
                if !self.allow.iter().any(|a| a == found.as_str()) {
                    return Some(((*kind).to_string(), found.start() + 1));
                }
            }
        }
        None
    }
}

const KEY_WORDS_A_PROJECT_CREDENTIAL_IS_KEPT_UNDER: &str = r"\b(?:[a-z0-9]+[_.-]+)*(?:[a-z0-9]*(?:pass|pwd|auth|salt|seed|dsn|otp)|sk|pin|pw|pat)(?:[_.-]+[a-z0-9]+)*\b";

static A_VALUE_AFTER_A_SECRET_KEY: LazyLock<Regex> = LazyLock::new(|| {
    let label = generic_secret_pattern().split_once(r"\s*[=:]").expect("the generic secret pattern has an assignment separator").0;
    let label = label.strip_prefix("(?i)").unwrap_or(label);
    Regex::new(&format!(r#"(?i)(?:["']?(?:{label}|{KEY_WORDS_A_PROJECT_CREDENTIAL_IS_KEPT_UNDER}["']?)\s*[=:]\s*|(?:^|\s)-p)(?:[bru]?["'`]{{1,3}}|\$["'])?"#))
        .expect("the pattern for a value after a secret-shaped key is a valid regex")
});

const COLLECTED_FROM_THE_PROJECT: &str = "project_credential";

const SHORTEST_CUT_SHORT_VALUE_WITHHELD: usize = 4;

impl Redactor {
    fn collected_prefixes_after_a_key(&self, line: &str) -> Vec<(usize, usize)> {
        let eligible: Vec<&str> = self.known.iter().filter(|(name, known)| name == COLLECTED_FROM_THE_PROJECT && !self.known_is_allowed(name, known)).map(|(_, known)| known.as_str()).collect();
        if eligible.is_empty() { return Vec::new(); }
        A_VALUE_AFTER_A_SECRET_KEY.find_iter(line).filter_map(|found| {
            let rest = &line[found.end()..];
            eligible.iter()
                .filter_map(|known| {
                    let shared = rest.char_indices().zip(known.chars()).take_while(|((_, shown), kept)| shown == kept).last().map(|((at, shown), _)| at + shown.len_utf8())?;
                    (shared < known.len() && rest[..shared].chars().count() >= SHORTEST_CUT_SHORT_VALUE_WITHHELD).then_some(shared)
                })
                .max()
                .map(|shared| (found.end(), found.end() + shared))
        }).collect()
    }
}

static WAITS_FOR_A_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    let label = generic_secret_pattern().split_once(r"\s*[=:]").expect("the generic secret pattern has an assignment separator").0;
    let label = label.strip_prefix("(?i)").unwrap_or(label);
    Regex::new(&format!(r#"(?i)["']?(?:{label}|\b(?:bearer|basic))\s*[=:]?\s*["']?\s*$"#))
        .expect("the pattern for a word that waits for its value is a valid regex")
});

pub(crate) fn waits_for_a_value(text: &str) -> bool {
    WAITS_FOR_A_VALUE.is_match(text)
}

pub const LONGEST_LINE_STREAMED: usize = 8192;

pub struct Streamed<'a> {
    redactor: &'a Redactor,
    line: String,
}

impl<'a> Streamed<'a> {
    pub fn for_redactor(redactor: &'a Redactor) -> Streamed<'a> {
        Streamed { redactor, line: String::new() }
    }

    pub fn release_words(&mut self, delta: &str) -> String {
        self.line.push_str(delta);
        let settled = if self.line.len() > LONGEST_LINE_STREAMED { 0 } else { self.settled() };
        if settled == 0 { return String::new(); }
        let ready: String = self.line.drain(..settled).collect();
        self.redact_complete(&ready)
    }

    pub fn the_rest(&mut self) -> String {
        let mut rest = std::mem::take(&mut self.line);
        let across = self.a_secret_cut_short_across_lines(&rest).map(|(from, name, openings_kept)| (from, name, Some(openings_kept)));
        let on_its_line = self.redactor.known.iter().filter(|(name, value)| !self.redactor.known_is_allowed(name, value) || !held_key_ranges(value).is_empty()).filter_map(|(name, value)| {
            let (normalized, _) = url_normalized(value);
            let reach = value.len().saturating_mul(3);
            rest.char_indices().map(|(at, _)| at).filter(|at| rest.len() - at < reach).find(|at| {
                let (tail, _) = url_normalized(&rest[*at..]);
                tail.len() >= SHORTEST_ISOLABLE_SECRET && tail.len() < normalized.len() && normalized.starts_with(&tail)
            }).map(|at| (at, name.clone(), None))
        });
        if let Some((from, name, openings_kept)) = across.into_iter().chain(on_its_line).min_by_key(|(from, _, _)| *from) {
            let (start, joined) = self.redactor.where_a_cut_short_secret_begins(&rest, from);
            let name = self.redactor.outward_name(&name);
            let masked = match openings_kept {
                Some(kept) => each_line_of_masked(&rest[start..], &name, kept.min(joined)),
                None => redaction_placeholder(&name),
            };
            rest.replace_range(start.., &masked);
        }
        self.redact_complete(&rest)
    }

    fn a_secret_cut_short_across_lines(&self, rest: &str) -> Option<(usize, String, Openings)> {
        if !rest.contains(['\n', '\r']) || !self.redactor.a_form_may_cross_lines() { return None; }
        let joins = the_joins(rest, true, self.redactor.a_spaced_form_may_cross_lines());
        let mut earliest: Option<(usize, String, Openings)> = None;
        for (name, value) in &self.redactor.known {
            if self.redactor.known_is_allowed(name, value) || !matched_across_lines(value) { continue; }
            for (joined, origin, stripped) in &joins {
                let held = the_longest_tail_that_begins(value, joined);
                if held < SHORTEST_ISOLABLE_SECRET || held >= value.len() { continue; }
                let Some(start) = origin.get(joined.len() - held).copied() else { continue };
                if rest.get(start..).is_some_and(|tail| tail.contains(['\n', '\r'])) && earliest.as_ref().is_none_or(|(from, _, _)| start < *from) {
                    earliest = Some((start, name.clone(), *stripped));
                }
            }
        }
        earliest
    }

    pub fn redact_complete(&self, text: &str) -> String {
        static OPEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-----B\s*E\s*G\s*I\s*N[\sA-Z0-9]*P\s*R\s*I\s*V\s*A\s*T\s*E\s*K\s*E\s*Y(?:\s*B\s*L\s*O\s*C\s*K)?\s*-----").expect("valid streamed private key marker"));
        static CLOSE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-----E\s*N\s*D[\sA-Z0-9]*P\s*R\s*I\s*V\s*A\s*T\s*E\s*K\s*E\s*Y(?:\s*B\s*L\s*O\s*C\s*K)?\s*-----").expect("valid streamed private key marker"));
        let mut out = text.to_string();
        while let Some(open) = OPEN.find(&out) {
            let start = open.start();
            let end = CLOSE.find_at(&out, open.end()).map_or(out.len(), |close| close.end());
            out.replace_range(start..end, "[REDACTED:private_key]");
        }
        let mut members = self.redactor.hidden_in(&out);
        members.extend(self.redactor.patterns_reaching_past(&out, &members));
        let hidden = self.redactor.outward_groups(joined_where_they_overlap(members));
        if !hidden.is_empty() { out = with_hidden_masked(&out, &hidden); }
        for (kind, pattern) in PATTERNS.iter() {
            let mut from = 0;
            while let Some(found) = pattern.find_at(&out, from) {
                let (start, end) = (found.start(), found.end());
                if self.redactor.allow.iter().any(|allowed| allowed == found.as_str()) { from = end; continue; }
                let placeholder = format!("[REDACTED:{kind}]");
                from = start + placeholder.len();
                out.replace_range(start..end, &placeholder);
            }
        }
        self.redactor.redact(&out).0
    }

    fn settled(&self) -> usize {
        let continued: Vec<(usize, &str)> = self.line.split('\n').skip(1).filter_map(|line| {
            let opening = what_opens(line);
            let data = line.strip_prefix(opening).unwrap_or(line).trim_end();
            (!opening.is_empty() && data.len() >= NARROWEST_WRAP && !data.contains(char::is_whitespace)).then_some((opening.len(), data))
        }).collect();
        let held = self.redactor.known.iter().map(|(name, value)| {
            let opening = continued.iter().filter(|(_, data)| self.redactor.continues(name, value, data)).map(|(width, _)| *width).max().unwrap_or(0);
            held_back_for(value, opening)
        }).max().unwrap_or(0).saturating_sub(1);
        let mut bound = self.line.len().saturating_sub(held);
        while !self.line.is_char_boundary(bound) { bound -= 1; }
        let Some((at, space)) = self.line[..bound].char_indices().rev().find(|(_, ch)| ch.is_whitespace()) else { return 0; };
        let mut settled = at + space.len_utf8();
        if let Some(waiting) = WAITS_FOR_A_VALUE.find(&self.line[..settled]) { settled = waiting.start(); }
        let mut from = 0;
        while let Some(offset) = self.line[from..].find("-----") {
            let start = from + offset;
            let tail = &self.line[start..];
            let compact: String = tail.chars().filter(|ch| !ch.is_whitespace()).collect();
            if compact.starts_with("-----BEGIN") {
                static CLOSE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-----E\s*N\s*D[\sA-Z0-9]*P\s*R\s*I\s*V\s*A\s*T\s*E\s*K\s*E\s*Y(?:\s*B\s*L\s*O\s*C\s*K)?\s*-----").expect("valid streamed private key marker"));
                if let Some(close) = CLOSE.find(tail) {
                    from = start + close.end();
                    if settled < from { settled = settled.min(start); break; }
                } else { settled = settled.min(start); break; }
            } else { settled = settled.min(start); break; }
        }
        if let Some(begun) = self.a_short_secret_begun_across_lines() { settled = settled.min(begun); }
        self.redactor.reaches_across(&self.line, settled).unwrap_or(settled)
    }

    fn a_short_secret_begun_across_lines(&self) -> Option<usize> {
        let short: Vec<&String> = self.redactor.known.iter().filter(|(name, value)| value.len() < NARROWEST_WRAP && !self.redactor.known_is_allowed(name, value) && matched_across_lines(value)).map(|(_, value)| value).collect();
        let reach = short.iter().map(|value| value.len() * (3 + NARROWEST_WRAP)).max()?;
        let mut from = self.line.len().saturating_sub(reach);
        while !self.line.is_char_boundary(from) { from += 1; }
        let whole = &self.line[from..];
        let finished = &whole[..whole.rfind(['\n', '\r'])? + 1];
        let mut earliest: Option<usize> = None;
        for (tail, its_last_break_counts) in [(whole, true), (finished, false)] {
            let joins = the_joins(tail, true, self.redactor.a_spaced_form_may_cross_lines());
            for value in &short {
                for (joined, origin, _) in &joins {
                    let held = the_longest_tail_that_begins(value, joined);
                    if held < 2 || held >= value.len() { continue; }
                    let Some(start) = origin.get(joined.len() - held).copied() else { continue };
                    let crossed = if its_last_break_counts { tail.get(start..) } else { tail.get(start..).map(|begun| begun.trim_end_matches(['\n', '\r'])) };
                    if crossed.is_some_and(|begun| begun.contains(['\n', '\r'])) && earliest.is_none_or(|at| from + start < at) { earliest = Some(from + start); }
                }
            }
        }
        earliest
    }
}

fn line_is_private_key_body(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '=')
    {
        return true;
    }
    match trimmed.split_once(':') {
        Some((name, _)) => {
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        }
        None => false,
    }
}

fn strip_private_key_blocks(
    body: &str,
    inside: &mut bool,
    line_no: usize,
    report: &mut Report,
) -> String {
    let (open, close) = &*PRIVATE_KEY_MARKERS;
    let mut kept = String::with_capacity(body.len());
    let mut rest = body;

    loop {
        if *inside {
            match close.find(rest) {
                Some(found) => {
                    *inside = false;
                    rest = &rest[found.end()..];
                }
                None if line_is_private_key_body(rest) => return kept,
                None => *inside = false,
            }
        }
        match open.find(rest) {
            Some(found) => {
                kept.push_str(&rest[..found.start()]);
                kept.push_str("[REDACTED:private_key]");
                report.record(line_no, "private_key", None);
                *inside = true;
                rest = &rest[found.end()..];
            }
            None => {
                kept.push_str(rest);
                return kept;
            }
        }
    }
}

pub const VERIFICATION_FAILURE: &str = "Redaction failure: secret detected in event after redaction pass. Event NOT \
     written. This is a daemon bug. The operator must report it to the Resolute maintainer before retrying. The manual explains the repair under \"When a credential would be exposed\".";

type FileState = Option<(u64, u64, i64, i64)>;

pub struct KeptBack {
    redactor: Redactor,
    home: Option<std::path::PathBuf>,
    watched: Vec<(std::path::PathBuf, FileState)>,
    loaded: bool,
}

fn file_state(path: &std::path::Path) -> FileState {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path)
        .ok()
        .map(|held| (held.ino(), held.len(), held.mtime(), held.mtime_nsec()))
}

impl KeptBack {
    pub fn holding(redactor: Redactor) -> KeptBack {
        KeptBack { redactor, home: None, watched: Vec::new(), loaded: true }
    }

    pub fn read_from(home: &std::path::Path) -> Option<KeptBack> {
        let config = crate::config::load_for_the_daemon(home).ok();
        let paths = crate::config::load::Paths::for_the_daemon(home);
        let watched = crate::config::value::Layer::FILE_LAYERS.into_iter()
            .flat_map(|layer| [paths.config(layer), paths.secrets(layer)])
            .flatten()
            .map(|path| { let state = file_state(&path); (path, state) })
            .collect();
        let redactor = match &config {
            Some(config) => from_config(Some(config)),
            None => from_the_files(&crate::config::load::Paths::for_the_daemon(home)),
        };
        Some(KeptBack { redactor, home: Some(home.to_path_buf()), watched, loaded: config.is_some() })
    }

    fn retaining_known_from(mut self, previous: &Self) -> Self {
        if !self.loaded && (previous.home.is_none() || previous.home == self.home) {
            self.redactor = self.redactor.with_known_from(&previous.redactor);
        }
        self
    }

    pub fn up_to_date(&mut self) -> &Redactor {
        let changed = self.watched.iter().any(|(path, state)| file_state(path) != *state);
        if changed
            && let Some(home) = self.home.clone()
            && let Some(again) = KeptBack::read_from(&home)
        {
            *self = again.retaining_known_from(self);
        }
        &self.redactor
    }
}

static WHAT_THE_DAEMON_KEEPS_BACK: std::sync::Mutex<Option<KeptBack>> = std::sync::Mutex::new(None);

thread_local! {
    static READING_KEPT_SECRETS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct ReadingKeptSecrets(bool);

impl Drop for ReadingKeptSecrets {
    fn drop(&mut self) { READING_KEPT_SECRETS.with(|reading| reading.set(self.0)); }
}

fn with_kept_secrets<T>(read: impl FnOnce(&mut Option<KeptBack>) -> T) -> T {
    let _reading = ReadingKeptSecrets(READING_KEPT_SECRETS.with(|reading| reading.replace(true)));
    let mut held = WHAT_THE_DAEMON_KEEPS_BACK.lock().unwrap_or_else(|e| e.into_inner());
    read(&mut held)
}

#[cfg(test)]
static KEPT_BACK_FOR_A_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) struct KeptBackForATest {
    previous: Option<KeptBack>,
    _held: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
pub(crate) fn kept_back_for_a_test() -> KeptBackForATest {
    let held = KEPT_BACK_FOR_A_TEST.lock().unwrap_or_else(|e| e.into_inner());
    KeptBackForATest { previous: with_kept_secrets(Option::take), _held: held }
}

#[cfg(test)]
impl Drop for KeptBackForATest {
    fn drop(&mut self) {
        let previous = self.previous.take();
        with_kept_secrets(|held| *held = previous);
    }
}

pub fn daemon_keeps_back(redactor: Redactor) {
    with_kept_secrets(|held| *held = Some(KeptBack::holding(redactor)));
}

pub fn daemon_reads_its_secrets_again(home: &std::path::Path) {
    if let Some(kept) = KeptBack::read_from(home) {
        with_kept_secrets(|held| {
            let kept = match held.as_ref() {
                Some(previous) => kept.retaining_known_from(previous),
                None => kept,
            };
            *held = Some(kept);
        });
    }
}

pub fn for_the_daemon_log(text: &str) -> String {
    static PATTERNS: std::sync::LazyLock<Redactor> = std::sync::LazyLock::new(Redactor::new);
    if READING_KEPT_SECRETS.with(std::cell::Cell::get) {
        return "[withheld: daemon log redaction is already in use by this thread]".to_string();
    }
    with_kept_secrets(|held| match held.as_mut() {
        Some(kept) => kept.up_to_date().redact(text).0,
        None => PATTERNS.redact(text).0,
    })
}

pub fn as_the_daemon_keeps_back(text: &str) -> String {
    static PATTERNS: std::sync::LazyLock<Redactor> = std::sync::LazyLock::new(Redactor::new);
    with_kept_secrets(|held| match held.as_mut() {
        Some(kept) => kept.up_to_date().redact(text).0,
        None => PATTERNS.redact(text).0,
    })
}

pub(crate) fn a_prompt_does_not_split_a_daemon_secret(text: &str) -> bool {
    with_kept_secrets(|held| held.as_mut().is_none_or(|kept| {
        let redactor = kept.up_to_date();
        !redactor.known.iter().any(|(_, known)| text.char_indices().any(|(at, _)| known.starts_with(&text[at..])))
    }))
}

pub fn the_daemon_allows(value: &str) -> bool {
    with_kept_secrets(|held| held.as_mut().is_some_and(|kept| kept.up_to_date().allow.iter().any(|allowed| allowed == value)))
}

pub fn kept_back_by_the_daemon(text: &str) -> String {
    with_kept_secrets(|held| match held.as_mut() {
        Some(kept) => kept.up_to_date().redact(text).0,
        None => text.to_string(),
    })
}

pub fn verify_line(redactor: &Redactor, composed_line: &str) -> Result<(), String> {
    for (name, value) in &redactor.known {
        if redactor.known_is_allowed(name, value) { continue; }
        if composed_line.contains(value.as_str()) && too_short_to_isolate(value) {
            let name = redactor.outward_name(name);
            let location = if name.is_empty() { String::new() } else { format!(" at {name}") };
            return Err(format!(
                "Event NOT written: secret{location} is too short to be redacted safely in this event. Lengthen this configured secret to at least {SHORTEST_ISOLABLE_SECRET} characters. The operator must repair that setting before retrying. The manual explains the repair under \"When a credential would be exposed\"."
            ));
        }
    }
    let escaped = redactor.known.iter().any(|(name, value)| {
        if redactor.known_is_allowed(name, value) { return false; }
        let inner = json_string_inner(value);
        inner != *value && composed_line.contains(&inner)
    });
    match redactor.survives(composed_line) {
        _ if escaped => Err(VERIFICATION_FAILURE.to_string()),
        Some(_) => Err(VERIFICATION_FAILURE.to_string()),
        None => Ok(()),
    }
}

pub fn redact_payload(redactor: &Redactor, payload: &mut Map<String, Value>) -> Report {
    let mut combined = Report::default();
    let held: Vec<String> = payload.keys().cloned().collect();
    for field in held {
        let Some(value) = payload.remove(&field) else {
            continue;
        };
        payload.insert(field, walk(redactor, value, &mut combined));
    }
    combined
}

pub fn redact_event(redactor: &Redactor, event: &mut crate::events::Event) -> Report {
    let mut combined = redact_payload(redactor, &mut event.payload);
    if let Some(model_id) = event.context.model_id.take() {
        let (clean, report) = redactor.redact(&model_id);
        combined.count += report.count;
        for (kind, n) in report.types {
            *combined.types.entry(kind).or_insert(0) += n;
        }
        combined.positions.extend(report.positions);
        event.context.model_id = Some(clean);
    }
    combined
}

fn redact_into(redactor: &Redactor, text: &str, combined: &mut Report) -> String {
    let (clean, report) = redactor.redact(text);
    combined.count += report.count;
    for (kind, n) in report.types {
        *combined.types.entry(kind).or_insert(0) += n;
    }
    combined.positions.extend(report.positions);
    clean
}

fn walk(redactor: &Redactor, value: Value, combined: &mut Report) -> Value {
    match value {
        Value::String(text) => Value::from(redact_into(redactor, &text, combined)),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|v| walk(redactor, v, combined))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (redact_into(redactor, &k, combined), walk(redactor, v, combined)))
                .collect(),
        ),
        other => other,
    }
}

#[cfg(test)]
mod held_root_per_thread_tests {
    use std::path::PathBuf;

    type ReadOnItsThread = (Option<PathBuf>, Vec<[u8; 32]>, Option<PathBuf>);

    fn read_on_its_own_thread(root: PathBuf, both_hold: std::sync::Arc<std::sync::Barrier>) -> std::thread::JoinHandle<ReadOnItsThread> {
        std::thread::spawn(move || {
            let before = crate::storage::Layout::held_by_this_process().map(|layout| layout.root().to_path_buf());
            let held = crate::storage::Layout::hold_for_this_thread(&root);
            both_hold.wait();
            let read = crate::storage::Layout::held_by_this_process().map(|layout| layout.root().to_path_buf());
            let detectors = super::held_detectors();
            both_hold.wait();
            drop(held);
            let after = crate::storage::Layout::held_by_this_process().map(|layout| layout.root().to_path_buf());
            let released = (read.is_some() && after == before).then_some(root);
            (read, detectors, released)
        })
    }

    #[test]
    fn two_test_threads_holding_different_roots_each_read_their_own() {
        let base = crate::storage::scratch::root().join(format!("held-per-thread-{}", crate::session::live::new_id()));
        let roots: Vec<PathBuf> = ["first", "second"].iter().map(|name| base.join(name)).collect();
        for root in &roots {
            std::fs::create_dir_all(root).unwrap();
            crate::projects::person::unlock_the_person_key(root, "a long enough passphrase").unwrap();
        }
        let own: Vec<Vec<[u8; 32]>> = roots.iter().map(|root| crate::projects::person::detectors_at(root).unwrap()).collect();
        let both_hold = std::sync::Arc::new(std::sync::Barrier::new(2));
        let threads: Vec<_> = roots.iter().map(|root| read_on_its_own_thread(root.clone(), both_hold.clone())).collect();
        let read: Vec<_> = threads.into_iter().map(|thread| thread.join().unwrap()).collect();
        roots.iter().for_each(|root| crate::projects::person::lock_the_person_key(root));
        let _ = std::fs::remove_dir_all(&base);
        assert!(own.iter().all(|found| !found.is_empty()) && own[0] != own[1], "the control failed: the two roots do not hold two different person keys, so reading the wrong one would not show");
        for (at, (root, (held, detectors, released))) in roots.iter().zip(read).enumerate() {
            assert_eq!(held.as_deref(), Some(root.as_path()), "a test thread holding {} read another data root while a second thread held its own", root.display());
            assert_eq!(detectors, own[at], "a test thread holding {} watched for another root's person key", root.display());
            assert_eq!(released.as_deref(), Some(root.as_path()), "dropping the hold for {} did not give the thread back what it read before", root.display());
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn what_is_sent_through_the_guard_is_only_what_it_checked() {
        use std::io::Read;
        let key = [9u8; 32];
        super::HELD_KEYS_IN_THIS_TEST.with(|held| *held.borrow_mut() = Some(vec![crate::projects::person::detector_of(&key)]));
        let hex: Vec<u8> = key.iter().flat_map(|byte| format!("{byte:02x}").into_bytes()).collect();
        for (what, at, form) in [("inside one read", 150 * 1024 + 7, key.to_vec()), ("across a read boundary", 64 * 1024 - 16, key.to_vec()), ("in hex across a read boundary", 128 * 1024 - 30, hex.clone())] {
            let mut planted = vec![b' '; 300 * 1024];
            planted[at..at + form.len()].copy_from_slice(&form);
            let mut guard = super::HeldKeyGuard::around(std::io::Cursor::new(planted));
            let mut sent = Vec::new();
            let mut part = [0u8; 1000];
            let stopped = loop {
                match guard.read(&mut part) {
                    Ok(0) => break None,
                    Ok(read) => sent.extend_from_slice(&part[..read]),
                    Err(why) => break Some(why.to_string()),
                }
            };
            assert_eq!(stopped.as_deref(), Some(super::HELD_KEY_IN_WHAT_WAS_SENT), "a file holding the key {what} was sent to its end");
            assert!(sent.len() <= at, "the guard handed out {} bytes, past the key {what} at {at}", sent.len());
            assert!(guard.read(&mut part).is_err(), "a guard that stopped at the key {what} later read as a clean end");
        }
        let clean = vec![7u8; 300 * 1024];
        let mut through = Vec::new();
        super::HeldKeyGuard::around(std::io::Cursor::new(clean.clone())).read_to_end(&mut through).unwrap();
        assert_eq!(through, clean, "the control failed: a file without the key did not pass through whole");
        super::HELD_KEYS_IN_THIS_TEST.with(|held| *held.borrow_mut() = None);
    }

    fn dumped(bytes: &[u8], per_line: usize, group: usize, radix: u32, canonical: bool) -> String {
        let offsets = radix != 0;
        let mut text = String::new();
        for (line, row) in bytes.chunks(per_line).enumerate() {
            if canonical {
                text.push_str(&format!("{:08x} ", line * per_line));
            } else if radix == 10 {
                text.push_str(&format!("{:08}:", line * per_line));
            } else if offsets {
                text.push_str(&format!("{:08x}:", line * per_line));
            }
            for (at, chunk) in row.chunks(group).enumerate() {
                text.push(' ');
                if canonical && at * group == per_line / 2 {
                    text.push(' ');
                }
                text.extend(chunk.iter().map(|byte| format!("{byte:02x}")));
            }
            if offsets || canonical {
                let shown: String = row.iter().map(|byte| if byte.is_ascii_graphic() { *byte as char } else { '.' }).collect();
                text.push_str(if canonical { "  |" } else { "  " });
                text.push_str(&shown);
                if canonical {
                    text.push('|');
                }
            }
            text.push('\n');
        }
        text
    }

    #[test]
    fn a_dumped_key_whose_lines_cross_a_read_boundary_is_still_found() {
        use std::io::Read;
        let key: [u8; 32] = std::array::from_fn(|at| (at as u8).wrapping_mul(37).wrapping_add(11));
        super::HELD_KEYS_IN_THIS_TEST.with(|held| *held.borrow_mut() = Some(vec![crate::projects::person::detector_of(&key)]));
        let dir = crate::storage::scratch::root().join(format!("held-dump-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("dump.txt");
        let mut missed = Vec::new();
        for (before, filler) in [(72, "."), (50, "."), (240, "."), (55, "be ")] {
            let padding = |count: usize| filler.bytes().cycle().take(count).collect::<Vec<u8>>();
            let mut region = padding(before);
            region.extend_from_slice(&key);
            region.extend(padding(72));
            for (form, per_line, group, radix, canonical) in [("xxd", 16, 2, 16, false), ("xxd -g 1", 16, 1, 16, false), ("hexdump -C", 16, 1, 0, true), ("od -An -tx1", 16, 1, 0, false), ("xxd -c 32", 32, 2, 16, false), ("xxd -c 64", 64, 2, 16, false), ("xxd -c 24", 24, 2, 16, false), ("xxd -c 256 -g 4", 256, 4, 16, false), ("xxd -d", 16, 2, 10, false), ("xxd -d -c 32", 32, 2, 10, false)] {
                let dump = dumped(&region, per_line, group, radix, canonical);
                let placed = |at: usize| {
                    let mut text = vec![b'\n'; 80 * 1024];
                    text[at..at + dump.len()].copy_from_slice(dump.as_bytes());
                    text
                };
                let found_by = |text: &[u8]| -> (bool, bool) {
                    std::fs::write(&file, text).unwrap();
                    let scanned = matches!(super::a_held_key_is_in(&mut std::fs::File::open(&file).unwrap()).unwrap(), super::HeldKeyScan::Held);
                    let mut sink = Vec::new();
                    let guarded = super::HeldKeyGuard::around(std::io::Cursor::new(text.to_vec())).read_to_end(&mut sink).is_err();
                    (scanned, guarded)
                };
                let inside = found_by(&placed(10 * 1024));
                if inside != (true, true) {
                    missed.push(format!("{form}, key at byte {before} among {filler:?}, inside one read: scan and guard found {inside:?}"));
                }
                for cut in (1..dump.len()).step_by((dump.len() / 48).max(7)) {
                    let (scanned, guarded) = found_by(&placed(64 * 1024 - cut));
                    if !scanned || !guarded {
                        missed.push(format!("{form}, key at byte {before} among {filler:?}, cut {cut} of {} bytes: scan found {scanned}, guard found {guarded}", dump.len()));
                    }
                }
            }
        }
        let other: [u8; 32] = std::array::from_fn(|at| (at as u8).wrapping_mul(53).wrapping_add(3));
        let mut unheld = vec![0x2eu8; 50];
        unheld.extend_from_slice(&other);
        unheld.extend(std::iter::repeat_n(0x2eu8, 72));
        let mut text = vec![b'\n'; 80 * 1024];
        let dump = dumped(&unheld, 32, 2, 16, false);
        text[64 * 1024 - dump.len() / 2..64 * 1024 - dump.len() / 2 + dump.len()].copy_from_slice(dump.as_bytes());
        std::fs::write(&file, &text).unwrap();
        assert!(matches!(super::a_held_key_is_in(&mut std::fs::File::open(&file).unwrap()).unwrap(), super::HeldKeyScan::Absent { .. }), "the control failed: a dump of a key that is not held was taken for the held key");
        let mut through = Vec::new();
        super::HeldKeyGuard::around(std::io::Cursor::new(text.clone())).read_to_end(&mut through).unwrap();
        assert_eq!(through, text, "the control failed: the guard stopped a dump of a key that is not held");
        let _ = std::fs::remove_dir_all(&dir);
        super::HELD_KEYS_IN_THIS_TEST.with(|held| *held.borrow_mut() = None);
        assert!(missed.is_empty(), "a dumped key across a read boundary was missed {} times:\n{}", missed.len(), missed.join("\n"));
    }

    #[test]
    fn a_file_too_large_to_read_for_a_held_key_is_said_unread_without_reading_it() {
        let key = [9u8; 32];
        let dir = crate::storage::scratch::root().join(format!("held-scan-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let large = dir.join("large.bin");
        std::fs::File::create(&large).unwrap().set_len(super::MOST_HELD_KEY_SCAN_BYTES + 1).unwrap();
        let small = dir.join("small.bin");
        let mut bytes = vec![0xffu8; 70 * 1024 + 7];
        bytes.extend_from_slice(&key);
        std::fs::write(&small, &bytes).unwrap();
        let (send, heard) = std::sync::mpsc::channel();
        let (asked_large, asked_small) = (large.clone(), small.clone());
        std::thread::spawn(move || {
            super::HELD_KEYS_IN_THIS_TEST.with(|held| *held.borrow_mut() = Some(vec![crate::projects::person::detector_of(&key)]));
            let read = |path: &std::path::Path| super::a_held_key_is_in(&mut std::fs::File::open(path).unwrap()).unwrap();
            let _ = send.send((read(&asked_large), read(&asked_small)));
        });
        let answer = heard.recv_timeout(std::time::Duration::from_secs(20));
        let _ = std::fs::remove_dir_all(&dir);
        let (large_read, small_read) = answer.expect("a file too large to read for a held key was read anyway: no answer within 20 seconds");
        assert!(matches!(large_read, super::HeldKeyScan::Unread { length } if length == super::MOST_HELD_KEY_SCAN_BYTES + 1), "a file over the scan limit was not said unread");
        assert!(matches!(small_read, super::HeldKeyScan::Held), "the control failed: the raw held key in a small file was not found");
    }


    #[test]
    fn a_log_line_written_while_this_thread_holds_the_kept_secrets_does_not_wait_for_itself() {
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let line = super::with_kept_secrets(|_| super::for_the_daemon_log("refused token=written0while0held0secret0042"));
            let _ = done.send(line);
        });
        let line = finished.recv_timeout(std::time::Duration::from_secs(5));
        assert!(line.is_ok(), "a daemon log line written by the thread that holds the kept secrets waited on itself");
        assert!(
            line.is_ok_and(|line| !line.contains("written0while0held0secret0042")),
            "a line written while the kept secrets were held went out unredacted"
        );
    }

    #[test]
    fn an_opaque_configured_secret_is_withheld_when_the_log_redactor_is_busy() {
        let secret = "opaque0configured0value0probe0042";
        let line = super::with_kept_secrets(|held| {
            let previous = held.take();
            *held = Some(super::KeptBack::holding(super::Redactor::new().with_known("secrets.probe", secret)));
            let line = super::for_the_daemon_log(&format!("request refused: {secret}"));
            *held = previous;
            line
        });
        assert!(!line.contains(secret), "configured secret reached the daemon log during contention: {line}");
    }

    #[test]
    fn a_test_that_sets_what_the_daemon_keeps_back_leaves_it_as_it_found_it() {
        let probe = "probe0set0inside0a0guard0042";
        {
            let _kept = super::kept_back_for_a_test();
            super::daemon_keeps_back(super::Redactor::new().with_known("secrets.probe", probe));
            assert!(!super::kept_back_by_the_daemon(&format!("said {probe}")).contains(probe), "the control failed: the probe was not kept back inside the guard");
        }
        assert!(super::kept_back_by_the_daemon(&format!("said {probe}")).contains(probe), "a test's redactor outlived the test, so a parallel test reads secrets it never set");
    }

    #[test]
    fn a_log_writer_waits_for_another_threads_redactor_and_keeps_the_diagnostic() {
        let secret = "opaque0other0thread0042";
        let _kept = super::kept_back_for_a_test();
        let previous = super::with_kept_secrets(|held| held.replace(super::KeptBack::holding(super::Redactor::new().with_known("secrets.probe", secret))));
        let (ready, waiting) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || super::with_kept_secrets(|_| {
            ready.send(()).unwrap();
            released.recv().unwrap();
        }));
        waiting.recv().unwrap();
        let (sent, answer) = std::sync::mpsc::channel();
        let writer = std::thread::spawn(move || sent.send(super::for_the_daemon_log(&format!("useful diagnostic: {secret}"))).unwrap());
        let early = answer.recv_timeout(std::time::Duration::from_millis(30)).ok();
        release.send(()).unwrap();
        holder.join().unwrap();
        let line = early.clone().unwrap_or_else(|| answer.recv_timeout(std::time::Duration::from_secs(5)).unwrap());
        writer.join().unwrap();
        super::with_kept_secrets(|held| *held = previous);
        assert!(early.is_none(), "a concurrent reader made the logger discard or bypass the diagnostic: {line}");
        assert!(line.contains("useful diagnostic") && !line.contains(secret), "the contended log was lost or leaked a credential: {line}");
    }

    #[test]
    fn a_value_already_hidden_is_not_held_a_second_time() {
        let once = super::Redactor::new().with_known("secrets.probe", "a-value-to-hide");
        let twice = once.clone().with_known("secrets.probe", "a-value-to-hide");
        assert_eq!(
            twice.known_len(),
            once.known_len(),
            "seeding the same value again holds it again, so a session that re-reads its \
             configuration every turn grows this list without bound and every redaction walks \
             all of it"
        );

        let other = twice.with_known("secrets.other", "a-different-value");
        assert_eq!(
            other.known_len(),
            once.known_len() + super::known_forms("a-different-value").into_iter().collect::<std::collections::BTreeSet<_>>().len(),
            "a value that is genuinely new is not held, so the check above is refusing \
             everything rather than refusing repeats"
        );
    }
    use super::*;

    fn plain() -> Redactor {
        Redactor::new()
    }

    #[test]
    fn a_collected_value_cut_short_after_its_key_is_withheld() {
        let redactor = plain().with_known("project_credential", "CANARY-DOTENV-a81f");
        let env = "DB_PASSWORD=CANARY-DOTENV-a81f\nAPP_NAME=orchard\n";
        let head_c_26 = &env[..26];
        let cut_c1_20: String = env.lines().map(|line| line.chars().take(20).collect::<String>() + "\n").collect();
        for printed in [head_c_26.to_string(), cut_c1_20, "export DB_PASSWORD='CANARY-DOT'\n".to_string(), "{\"db_password\": \"CANARY\"}".to_string(), "export DB_PASSWORD=CANARY-DOT;\n".to_string(), "(DB_PASSWORD=CANARY-DOT)\n".to_string(), "{password=CANARY-DOT}\n".to_string(), "[token=CANARY-DOT]\n".to_string(), "DB_PASSWORD=CANARY-DOT\\\n".to_string(), "<token=CANA>\n".to_string()] {
            let (shown, _) = redactor.redact(&printed);
            assert!(!shown.contains("CANARY"), "a collected value cut short after its key was shown: {printed:?} as {shown:?}");
            assert!(shown.contains("[REDACTED:project_credential]"), "{printed:?} as {shown:?}");
        }
        let names: String = env.lines().map(|line| line.split('=').next().unwrap_or_default().to_string() + "\n").collect();
        for ordinary in [names.as_str(), "enter your password: ", "grep -rn password src/", "DB_PASSWORD=something-else\n", "a CANARY-DOTENV note without a key\n", "APP_NAME=orchard\n", "DB_PASSWORD=C\n", "sort_key: C\n", "partition_key: CAN\n"] {
            assert_eq!(redactor.redact(ordinary).0, ordinary, "ordinary text was withheld");
        }
        assert!(!redactor.redact(env).0.contains("CANARY"), "the whole-value row, which proves this harness sees a collected value, showed it");
        for printed in ["DB_PASSWORD=CANARY-D$\n", "DB_PASSWORD=CANARY-DOT\u{2026}\n", "DB_PASSWORD=CANARY-DOT...\n", "DB_PASSWORD=CANARY-DOT|x\n", "DB_PASSWORD=CANARY-DOT\u{1b}[0m\n"] {
            let (shown, _) = redactor.redact(printed);
            assert!(!shown.contains("CANARY-D"), "a cut value followed by a marker was shown: {printed:?} as {shown:?}");
        }
        for key in ["DB_PASS", "export DB_PASS", "MYSQL_ROOT_PWD", "REDIS_AUTH", "STRIPE_SK", "SESSION_SALT", "SIGNING_SEED", "SENTRY_DSN", "db.pass", "ADMIN_PIN", "TOTP_OTP"] {
            for separator in ["=", ": ", " = "] {
                let printed = format!("{key}{separator}CANARY-DOTENV-\n");
                let (shown, _) = redactor.redact(&printed);
                assert!(!shown.contains("CANARY"), "a collected value cut short after a credential key spelled {key:?} was shown: {printed:?} as {shown:?}");
            }
        }
        for printed in ["DB_PASSWORD=`CANARY-DOT\n", "DB_PASSWORD=$'CANARY-DOT\n", "db_password = \"\"\"CANARY-DOT\n", "DB_PASSWORD=b'CANARY-DOT\n", "DB_PASS='\"CANARY-DOT\n", "DB_PASSWORD=r\"CANARY-DOT\n"] {
            let (shown, _) = redactor.redact(printed);
            assert!(!shown.contains("CANARY"), "a cut value behind a quoting prefix was shown: {printed:?} as {shown:?}");
        }
        for printed in ["DB_PW=CANARY-DOT\n", "LDAP_BIND_PW=CANARY-DOT\n", "GH_PAT=CANARY-DOT\n", "DB__PASS=CANARY-DOT\n", "mysql -u root -pCANARY-DOT app\n", "mysql -p'CANARY-DOT' app\n"] {
            let (shown, _) = redactor.redact(printed);
            assert!(!shown.contains("CANARY"), "a cut value after a short credential key or a joined -p was shown: {printed:?} as {shown:?}");
        }
        for ordinary in ["PATH=CANARY-DOTENV-\n", "PATTERN=CANARY-DOTENV-\n", "SPAWN=CANARY-DOTENV-\n", "mkdir -p CANARY-DOTENV-\n", "AUTHOR=CANARY-DOTENV-\n", "PASSPORT=CANARY-DOTENV-\n", "TASK=CANARY-DOTENV-\n", "COMPASS: north\n", "DB_PASS=orchard\n"] {
            assert_eq!(redactor.redact(ordinary).0, ordinary, "a key that only contains a credential word, or a value sharing no start with a collected one, was withheld");
        }
        let punctuated = plain().with_known("project_credential", "Pa;ss(w0rd)-Xy9q");
        for printed in ["DB_PASSWORD=\"Pa;ss(w0rd)-X\n", "DB_PASSWORD=Pa;ss(w0\n"] {
            let (shown, _) = punctuated.redact(printed);
            assert!(!shown.contains("Pa;ss"), "a cut value holding punctuation was shown: {printed:?} as {shown:?}");
        }
        assert_eq!(punctuated.redact("DB_PASSWORD=Pa;\n").0, "DB_PASSWORD=Pa;\n", "three characters of a value were withheld");
    }

    #[test]
    fn an_allowed_value_does_not_shield_a_real_one_beside_it() {
        let allowed = "sk-allowedallowedallowed1234";
        let real = "sk-realrealrealrealreal98765";
        let r = plain().with_allow(allowed);
        let line = format!("known-good {allowed} and the live one {real}");

        let (out, _) = r.redact(&line);
        assert!(
            out.contains(allowed),
            "the operator's allowed value was redacted anyway: {out}"
        );
        assert!(
            !out.contains(real),
            "a real key beside an allowed one reached the log verbatim: {out}"
        );
        assert_eq!(
            plain().with_allow(allowed).survives(&line),
            Some("api_key".to_string()),
            "the two-pass verify could not see the survivor either"
        );
    }

    #[test]
    fn an_allowed_value_on_its_own_is_still_left_alone() {
        let allowed = "sk-allowedallowedallowed1234";
        let r = plain().with_allow(allowed);
        let line = format!("the operator said this one is fine: {allowed}");
        assert_eq!(r.redact(&line).0, line);
        assert_eq!(r.survives(&line), None);
    }

    #[test]
    fn every_secret_shaped_key_in_config_reaches_layer_one() {
        let config = crate::config::from_str_for_test(
            "[model]\napi_key = \"bare0123456789abcdef0123456789abcdef\"\n\
             base_url = \"http://localhost:8000\"\n\
             [web.search]\napi_key = \"tok-nothing-matches-this-shape-at-all\"\n\
             [platforms.telegram]\ntoken = \"9876543210:AAquiteordinarylooking\"\n\
             [platforms.slack]\napp_token = \"xapp-1-A0123-4567-neverseenbylayertwo\"\n",
        );
        let r = seed_from_config(plain(), &config);

        let (out, report) = r.redact(
            "one bare0123456789abcdef0123456789abcdef two \
             tok-nothing-matches-this-shape-at-all three \
             9876543210:AAquiteordinarylooking four \
             xapp-1-A0123-4567-neverseenbylayertwo\n",
        );
        assert!(!out.contains("bare0123456789"), "{out}");
        assert!(!out.contains("tok-nothing-matches"), "{out}");
        assert!(!out.contains("AAquiteordinary"), "{out}");
        assert!(!out.contains("neverseenbylayertwo"), "{out}");
        assert_eq!(report.count, 4, "{out}");
        assert!(out.contains("[REDACTED:model.api_key]"), "{out}");
        assert!(out.contains("[REDACTED:web.search.api_key]"), "{out}");
        assert!(out.contains("[REDACTED:platforms.telegram.token]"), "{out}");
        assert!(
            out.contains("[REDACTED:platforms.slack.app_token]"),
            "{out}"
        );

        let (out, _) = r.redact("reaching http://localhost:8000 now\n");
        assert!(out.contains("http://localhost:8000"), "{out}");
    }

    #[test]
    fn an_empty_secret_value_is_not_registered() {
        let config = crate::config::from_str_for_test("[model]\napi_key = \"\"\n");
        let r = seed_from_config(plain(), &config);
        let (out, report) = r.redact("nothing secret here\n");
        assert_eq!(report.count, 0, "{out}");
        assert_eq!(out, "nothing secret here\n");
    }

    #[test]
    fn layer_one_and_config_show_ask_the_same_question() {
        for yes in ["api_key", "bot_token", "TOKEN", "client_secret"] {
            assert!(crate::config::is_secret_key(yes), "{yes}");
        }
        for no in ["base_url", "id", "backend", "context_length", "enabled"] {
            assert!(!crate::config::is_secret_key(no), "{no}");
        }
    }

    #[test]
    fn a_configured_secret_is_replaced_by_its_name_not_its_value() {
        let r = plain().with_known("OPENROUTER_API_KEY", "sk-or-v1-abc123def456ghi789jkl");
        let (out, report) = r.redact("key = sk-or-v1-abc123def456ghi789jkl\n");

        assert!(out.contains("[REDACTED:OPENROUTER_API_KEY]"));
        assert!(!out.contains("sk-or-v1-abc123"));
        assert_eq!(report.count, 1);
        assert_eq!(report.types.get("known_value"), Some(&1));
    }

    #[test]
    fn a_known_secret_is_redacted_wherever_it_appears() {
        let r = plain().with_known("TOKEN", "supersecretvalue1234");
        let (out, _) = r.redact("prefix supersecretvalue1234 suffix\n");
        assert_eq!(out, "prefix [REDACTED:TOKEN] suffix\n");
    }

    #[test]
    fn a_known_secret_is_never_allowlisted() {
        let r = plain()
            .with_known("TOKEN", "supersecretvalue1234")
            .with_allow("supersecretvalue1234");
        let (out, report) = r.redact("supersecretvalue1234\n");
        assert!(out.contains("[REDACTED:TOKEN]"));
        assert_eq!(report.count, 1);
    }

    #[test]
    fn an_empty_configured_secret_is_ignored() {
        let r = plain().with_known("EMPTY", "");
        let (out, report) = r.redact("nothing secret here\n");
        assert_eq!(out, "nothing secret here\n");
        assert!(report.is_empty());
    }

    #[test]
    fn every_declared_pattern_matches_its_example() {
        let github = ["ghp", "0123456789012345678901234567890123AB"].join("_");
        let slack_bot = ["xoxb", "0123456789", "abcdefgh"].join("-");
        let slack_session = ["xoxs", "0123456789", "abcdefgh"].join("-");
        let cases: &[(&str, &str)] = &[
            ("private_key", "-----BEGIN RSA PRIVATE KEY-----"),
            ("api_key", "sk-abcdefghij0123456789ABCDEFG"),
            ("api_key", "AIza0123456789012345678901234567890abcd"),
            ("github_token", github.as_str()),
            ("slack_token", slack_bot.as_str()),
            ("slack_token", slack_session.as_str()),
            ("slack_app_token", "xapp-1-A0123ABCD-4567890123-abcdefghij"),
            ("aws_key", "AKIA0123456789ABCDEF"),
            ("url_password", "postgres://user:pass@host/db"),
            ("url_password", "https://u:pass@internal.example/api"),
            ("bearer_token", "Bearer abcdefghijklmnopqrstuvwxyz0123"),
            ("generic_secret", "password = hunter2hunter2hunter2"),
        ];
        for (kind, sample) in cases {
            let (out, report) = plain().redact(&format!("{sample}\n"));
            assert!(
                out.contains(&format!("[REDACTED:{kind}]")),
                "{sample:?} should redact as {kind}, got {out:?}"
            );
            assert!(!report.is_empty());
        }
    }

    #[test]
    fn an_anthropic_key_is_labeled_as_such_not_swallowed_by_the_openai_pattern() {
        let key = ["sk", "ant", "abcdefghij0123456789ABCDEFG"].join("-");
        let (out, _) = plain().redact(&format!("{key}\n"));
        assert!(out.contains("[REDACTED:api_key]"));
        assert!(!out.contains("sk-ant-abcdefghij"));
    }

    #[test]
    fn a_real_hyphenated_key_is_redacted() {
        let anthropic = ["sk", "ant", "api03", "0123456789abcdefghijklmnop"].join("-");
        for bare in [
            anthropic.as_str(),
            "sk-or-v1-abc123def456ghi789jkl012mno",
        ] {
            let (out, report) = plain().redact(&format!("{bare}\n"));
            assert!(out.contains("[REDACTED:api_key]"), "{bare}");
            assert!(!out.contains(bare), "{bare} must not survive");
            assert_eq!(report.count, 1, "{bare}");
        }
    }

    #[test]
    fn a_broad_pattern_has_an_exact_allowlist_escape() {
        let identifier = "sk-not-really-a-secret-just-long";
        let (out, _) = plain().redact(&format!("{identifier}\n"));
        assert!(
            out.contains("[REDACTED:api_key]"),
            "over-redaction is expected"
        );

        let allowed = plain().with_allow(identifier);
        let (out, report) = allowed.redact(&format!("{identifier}\n"));
        assert!(
            out.contains(identifier),
            "the allowlist is the escape hatch"
        );
        assert!(report.is_empty());
    }

    #[test]
    fn multiple_secrets_on_one_line_are_all_redacted() {
        let (out, report) = plain().redact("AKIA0123456789ABCDEF and AKIA9876543210FEDCBA\n");
        assert!(!out.contains("AKIA0123456789ABCDEF"));
        assert!(!out.contains("AKIA9876543210FEDCBA"));
        assert_eq!(report.count, 2);
    }

    #[test]
    fn ordinary_text_survives_untouched() {
        let text = "fn main() {\n    println!(\"hello\");\n}\n";
        let (out, report) = plain().redact(text);
        assert_eq!(out, text);
        assert!(report.is_empty());
    }

    #[test]
    fn an_allowlisted_value_is_not_pattern_redacted() {
        let sku = "sk-product-sku-12345678901234567890";
        let r = plain().with_allow(sku);
        let (out, report) = r.redact(&format!("{sku}\n"));
        assert!(out.contains(sku));
        assert!(report.is_empty());
    }

    #[test]
    fn the_allowlist_matches_the_whole_value_not_a_substring() {
        let r = plain().with_allow("sk-safe");
        let (out, _) = r.redact("sk-safe0123456789abcdefghij\n");
        assert!(
            out.contains("[REDACTED:api_key]"),
            "a prefix must not exempt"
        );
    }

    #[test]
    fn the_report_says_what_and_where_but_never_the_content() {
        let r = plain().with_known("OPENROUTER_API_KEY", "sk-or-v1-abc123def456ghi789jkl");
        let text = "line one\nkey = sk-or-v1-abc123def456ghi789jkl\nAKIA0123456789ABCDEF\n";
        let (_, report) = r.redact(text);

        let json = report.to_json();
        assert_eq!(json["count"], 3.min(report.count));
        let rendered = json.to_string();
        assert!(
            !rendered.contains("sk-or-v1-abc123"),
            "no content in report"
        );
        assert!(!rendered.contains("AKIA0123456789ABCDEF"));
        assert!(rendered.contains("OPENROUTER_API_KEY"), "the ref is a name");
    }

    #[test]
    fn positions_carry_line_numbers() {
        let (_, report) = plain().redact("clean\nclean\nAKIA0123456789ABCDEF\n");
        assert_eq!(report.positions.len(), 1);
        assert_eq!(report.positions[0].line, 3);
        assert_eq!(report.positions[0].kind, "aws_key");
        assert_eq!(report.positions[0].reference, None);
    }

    #[test]
    fn a_layer_one_position_carries_the_reference_name() {
        let r = plain().with_known("MY_KEY", "supersecretvalue1234");
        let (_, report) = r.redact("supersecretvalue1234\n");
        assert_eq!(report.positions[0].reference.as_deref(), Some("MY_KEY"));
    }

    #[test]
    fn verification_passes_on_a_clean_line() {
        assert_eq!(verify_line(&plain(), r#"{"content":"hello"}"#), Ok(()));
    }

    #[test]
    fn verification_refuses_a_line_that_still_holds_a_secret() {
        let r = plain().with_known("TOKEN", "supersecretvalue1234");
        let err = verify_line(&r, r#"{"content":"supersecretvalue1234"}"#).unwrap_err();
        assert_eq!(err, VERIFICATION_FAILURE);
        assert!(err.contains("Event NOT written"));
        assert!(err.contains("This is a daemon bug"));
        assert!(err.contains("operator must report") && err.contains("Resolute maintainer"));
    }

    #[test]
    fn verification_catches_a_pattern_the_redactor_never_saw() {
        assert!(verify_line(&plain(), r#"{"note":"AKIA0123456789ABCDEF"}"#).is_err());
    }

    #[test]
    fn verification_tolerates_an_allowlisted_value() {
        let sku = "sk-product-sku-12345678901234567890";
        let r = plain().with_allow(sku);
        assert_eq!(verify_line(&r, &format!("{{\"sku\":\"{sku}\"}}")), Ok(()));
    }

    #[test]
    fn a_redacted_line_passes_its_own_verification() {
        let r = plain().with_known("TOKEN", "supersecretvalue1234");
        let (clean, _) = r.redact("token=supersecretvalue1234 and AKIA0123456789ABCDEF\n");
        assert_eq!(verify_line(&r, &clean), Ok(()));
    }

    #[test]
    fn every_field_an_event_carries_is_redacted_whatever_it_is_called() {
        let r = plain();
        for (event, field) in [
            ("tool_result", "result"),
            ("tool_result", "error"),
            ("user_msg", "content"),
            ("model_turn", "content"),
            ("stub_retrieved", "content"),
            ("memory_accessed", "results"),
            ("session_start", "project_path"),
            ("session_start", "config_snapshot"),
            ("perm_request", "args_summary"),
            ("anything_at_all", "a_field_nobody_declared"),
        ] {
            let mut payload = serde_json::Map::new();
            payload.insert(
                field.to_string(),
                serde_json::Value::from("token=supersecretvalue1234"),
            );
            redact_payload(&r, &mut payload);
            let line = serde_json::to_string(&payload).unwrap();
            assert!(
                !line.contains("supersecretvalue1234"),
                "`{event}` carries `{field}` past the redactor, and the pass that \
                 checks the written line reads every field, so the whole event is \
                 refused and nothing about it is ever written: {line}"
            );
        }
    }

    #[test]
    fn what_is_redacted_is_what_the_written_line_is_checked_against() {
        let r = plain();
        let mut event = crate::events::Event::new(
            0,
            crate::events::clock::iso8601(0),
            "s_00000000".to_string(),
            "session_start",
            serde_json::json!({ "project_path": "/home/token=supersecretvalue1234/x" })
                .as_object()
                .cloned()
                .unwrap(),
        );
        event.context.model_id = Some("token=supersecretvalue1234/model".to_string());
        redact_event(&r, &mut event);
        let line = event.to_json();
        assert!(
            !line.contains("supersecretvalue1234"),
            "a secret reaches the written line through a field the redactor was never \
             pointed at, so the check over that line refuses the event and the \
             session is logged as nothing: {line}"
        );
        assert_eq!(
            verify_line(&r, &line),
            Ok(()),
            "the pass that redacts and the pass that checks disagree about what an \
             event carries: {line}"
        );
    }

    #[test]
    fn a_tool_calls_arguments_are_redacted_rather_than_getting_the_event_refused() {
        let r = plain();
        let mut payload = serde_json::json!({
            "tool": "Bash",
            "call_id": "c1",
            "args": {"command": "curl -H 'Authorization: Bearer abcdefghijklmnopqrstuvwxyz012345'"},
            "budget_remaining": {},
        })
        .as_object()
        .cloned()
        .unwrap();
        redact_payload(&r, &mut payload);

        let line = serde_json::to_string(&payload).unwrap();
        assert!(line.contains("[REDACTED:bearer_token]"), "{line}");
        assert_eq!(
            verify_line(&r, &line),
            Ok(()),
            "the redacted event line still contains a forbidden credential: {line}"
        );
        assert!(line.contains("curl -H"), "{line}");
    }

    #[test]
    fn payload_redaction_cleans_every_covered_field() {
        let r = plain().with_known("TOKEN", "supersecretvalue1234");
        let mut payload = serde_json::json!({
            "call_id": "c1",
            "error": "failed with supersecretvalue1234",
            "result": "output supersecretvalue1234"
        })
        .as_object()
        .cloned()
        .unwrap();

        let report = redact_payload(&r, &mut payload);
        assert_eq!(report.count, 2);
        assert!(!payload["error"].as_str().unwrap().contains("supersecret"));
        assert!(!payload["result"].as_str().unwrap().contains("supersecret"));
        assert_eq!(
            payload["call_id"], "c1",
            "a field carrying no secret was changed anyway"
        );
    }

    #[test]
    fn no_event_type_is_left_out_of_the_payload_pass() {
        let r = plain().with_known("TOKEN", "supersecretvalue1234");
        let mut payload = serde_json::json!({"content": "supersecretvalue1234"})
            .as_object()
            .cloned()
            .unwrap();
        let report = redact_payload(&r, &mut payload);
        assert_eq!(
            report.count, 1,
            "an event of a kind nobody listed goes past the redactor, so the check \
             over the written line refuses it and the session records nothing"
        );
        assert_eq!(verify_line(&r, &Value::Object(payload).to_string()), Ok(()));
    }

    #[test]
    fn redaction_favors_over_redaction() {
        let (out, _) = plain().redact("api_key: aaaaaaaaaaaaaaaaaaaa\n");
        assert!(out.contains("[REDACTED:generic_secret]"));
    }

    const KEY_BODY: &str = "b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMw";

    fn key_block(label: &str) -> String {
        format!("-----BEGIN {label}-----\n{KEY_BODY}\n{KEY_BODY}\n-----END {label}-----\n")
    }

    #[test]
    fn a_private_key_block_leaves_no_key_material_behind() {
        for label in [
            "OPENSSH PRIVATE KEY",
            "RSA PRIVATE KEY",
            "PRIVATE KEY",
            "EC PRIVATE KEY",
            "ENCRYPTED PRIVATE KEY",
            "DSA PRIVATE KEY",
            "PGP PRIVATE KEY BLOCK",
        ] {
            let (out, report) = plain().redact(&key_block(label));
            assert!(
                !out.contains(KEY_BODY),
                "the body of a `{label}` reaches the caller, so the placeholder stands \
                 beside the key it was supposed to replace: {out}"
            );
            assert!(
                !out.contains("-----END"),
                "the closing marker of a `{label}` reaches the caller: {out}"
            );
            assert!(
                out.contains("[REDACTED:private_key]"),
                "a `{label}` was removed without saying so: {out}"
            );
            assert_eq!(
                report.types.get("private_key").copied(),
                Some(1),
                "a `{label}` block is one redaction, not one per line"
            );
        }
    }

    #[test]
    fn a_private_key_whose_closing_marker_never_arrives_is_still_removed() {
        let truncated = format!("-----BEGIN OPENSSH PRIVATE KEY-----\n{KEY_BODY}\n{KEY_BODY}\n");
        let (out, _) = plain().redact(&truncated);
        assert!(
            !out.contains(KEY_BODY),
            "output cut off before the closing marker keeps the key body, so truncation \
             is a way to carry a credential past redaction: {out}"
        );
    }

    #[test]
    fn a_whole_block_on_one_line_is_removed_and_its_neighbors_are_kept() {
        let line = format!(
            "wrote key: -----BEGIN RSA PRIVATE KEY-----{KEY_BODY}-----END RSA PRIVATE KEY----- to disk"
        );
        let (out, _) = plain().redact(&line);
        assert!(!out.contains(KEY_BODY), "a single-line block leaks: {out}");
        assert!(
            out.starts_with("wrote key: ") && out.ends_with(" to disk"),
            "the text around the block was discarded with it: {out}"
        );
    }

    #[test]
    fn an_opening_marker_in_ordinary_text_does_not_silence_the_rest_of_the_output() {
        let text = "-----BEGIN RSA PRIVATE KEY-----\nmatched 3 files in the project\nall done\n";
        let (out, _) = plain().redact(text);
        assert!(
            out.contains("matched 3 files in the project") && out.contains("all done"),
            "a marker printed as ordinary text blanks everything after it, so grepping a \
             key file turns the rest of the session invisible: {out}"
        );
    }

    #[test]
    fn a_redacted_block_does_not_move_the_line_numbers_reported_after_it() {
        let text = format!("first\n{}password = aaaaaaaaaaaaaaaaaaaa\n", key_block("PRIVATE KEY"));
        let (_, report) = plain().redact(&text);
        let generic = report
            .positions
            .iter()
            .find(|p| p.kind == "generic_secret")
            .expect("the line after the block is still scanned");
        assert_eq!(
            generic.line, 6,
            "the report places the finding on the wrong line, so an operator told to go \
             and rotate a credential is sent to the wrong place: {:?}",
            report.positions
        );
    }

    #[test]
    fn every_vendor_shape_in_the_table_is_removed() {
        for (kind, sample, credential) in [
            (
                "stripe_key",
                "sk_live_notarealkeynotarealkeynotareal",
                "sk_live_notarealkeynotarealkeynotareal",
            ),
            (
                "stripe_key",
                "rk_test_notarealkeynotarealkeynotareal",
                "rk_test_notarealkeynotarealkeynotareal",
            ),
            (
                "npm_token",
                "npm_notarealtokennotarealtokennotareal",
                "npm_notarealtokennotarealtokennotareal",
            ),
            (
                "pypi_token",
                "pypi-AgEInotarealtokennotarealtokennotareal",
                "pypi-AgEInotarealtokennotarealtokennotareal",
            ),
            (
                "sendgrid_key",
                "SG.aaaaaaaaaaaaaaaaaaaaaa.bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                "SG.aaaaaaaaaaaaaaaaaaaaaa.bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            ),
            (
                "google_oauth_token",
                "ya29.notarealtokennotarealtokennotareal",
                "ya29.notarealtokennotarealtokennotareal",
            ),
            (
                "twilio_key",
                "SK000000000000000000000000deadbeef",
                "SK000000000000000000000000deadbeef",
            ),
            (
                "huggingface_token",
                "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",
                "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",
            ),
            (
                "docker_pat",
                "dckr_pat_notarealtokennotarealtoken",
                "dckr_pat_notarealtokennotarealtoken",
            ),
            (
                "shopify_token",
                "shpat_000000000000000000000000deadbeef",
                "shpat_000000000000000000000000deadbeef",
            ),
            (
                "square_token",
                "sq0atp-notarealtokennotarealtoken",
                "sq0atp-notarealtokennotarealtoken",
            ),
            (
                "sentry_token",
                "sntrys_notarealtokennotarealtoken",
                "sntrys_notarealtokennotarealtoken",
            ),
            (
                "grafana_token",
                "glc_notarealtokennotarealtokennotareal",
                "glc_notarealtokennotarealtokennotareal",
            ),
            (
                "postman_key",
                "PMAK-000000000000000000000000deadbeef",
                "PMAK-000000000000000000000000deadbeef",
            ),
            (
                "linear_key",
                "lin_api_notarealkeynotarealkeynotareal",
                "lin_api_notarealkeynotarealkeynotareal",
            ),
            (
                "supabase_key",
                "sbp_00000000000000000000000000000000deadbeef",
                "sbp_00000000000000000000000000000000deadbeef",
            ),
            (
                "notion_token",
                "ntn_notarealtokennotarealtokennotarealtoken",
                "ntn_notarealtokennotarealtokennotarealtoken",
            ),
            (
                "airtable_token",
                "patnotarealkeyabc.00000000000000000000000000000000deadbeef",
                "patnotarealkeyabc.00000000000000000000000000000000deadbeef",
            ),
            (
                "telegram_bot_token",
                "123456789:AAnotarealtokennotarealtokennotareal",
                "123456789:AAnotarealtokennotarealtokennotareal",
            ),
            (
                "aws_key",
                "ASIANOTAREALKEYAAAAA",
                "ASIANOTAREALKEYAAAAA",
            ),
            (
                "basic_auth",
                "Authorization: Basic bm90YXJlYWxjcmVkZW50aQ==",
                "bm90YXJlYWxjcmVkZW50aQ==",
            ),
            (
                "signed_url",
                "https://storage.example/container/blob?se=later&sig=notarealsignaturenotareal",
                "notarealsignaturenotareal",
            ),
        ] {
            let (out, report) = plain().redact(sample);
            assert!(
                out.contains(&format!("[REDACTED:{kind}]")),
                "`{kind}` did not remove `{sample}`: {out}"
            );
            assert!(report.count > 0, "`{kind}` removed a value and reported nothing");
            for window in 1..=credential.len().saturating_sub(7) {
                let run = &credential[window - 1..(window + 7).min(credential.len())];
                assert!(
                    !out.contains(run),
                    "`{run}` of the credential stands beside the placeholder, so \
                     `{kind}` matches a shorter run than the value it names: {out}"
                );
            }
        }
    }

    #[test]
    fn the_one_pass_check_carries_every_rule_the_table_carries() {
        assert_eq!(
            ANY_PATTERN.patterns(),
            PATTERN_ROWS
                .iter()
                .map(|(_, pattern)| (*pattern).to_string())
                .collect::<Vec<_>>(),
            "a line is scanned rule by rule only when the one-pass check says something \
             is there, so a rule the check does not carry is a rule that never runs and \
             a credential that stands"
        );
    }

    #[test]
    fn no_rule_matches_the_placeholder_another_rule_wrote() {
        for (kind, _) in PATTERNS.iter() {
            let placeholder = format!("[REDACTED:{kind}]");
            let line = format!("authorization: {placeholder} and the rest of the line");
            let (out, _) = plain().redact(&line);
            assert!(
                out.contains(&placeholder),
                "a rule ate `{placeholder}`, so what one rule removed another reports \
                 as its own and the report counts a redaction that did not happen: {out}"
            );
        }
    }

    #[test]
    fn a_password_carried_in_a_url_or_a_header_is_removed_whatever_the_scheme_or_case() {
        for (what, sample, secret) in [
            (
                "a scheme the list does not name",
                "pg: postgresql://u:hunter2hunter2@h:5432/db",
                "hunter2hunter2",
            ),
            (
                "an ordinary web address carrying a password",
                "basic: https://u:hunter2hunter2@internal.example/api",
                "hunter2hunter2",
            ),
            (
                "a header scheme in lower case",
                "authorization: bearer abcdefghijklmnopqrstuvwxyz0123",
                "abcdefghijklmnopqrstuvwxyz0123",
            ),
            (
                "a value holding a character a query string uses",
                "PASSWORD=hunter2&3hunter2hunter2",
                "hunter2&3hunter2hunter2",
            ),
        ] {
            let (out, report) = plain().redact(sample);
            assert!(
                !out.contains(secret),
                "{what}: `{secret}` reaches the screen, the durable log, an export and \
                 a platform delivery: {out}"
            );
            assert!(report.count > 0, "{what}: nothing was reported");
        }
    }

    #[test]
    fn a_complete_credential_name_is_recognized_in_every_case() {
        for sample in [
            "PASSWORD=hunter2hunter2hunter2",
            "Token: 0123456789abcdefghijklmn",
            "AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEX",
            "aws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEX",
            "secret_key = 0123456789abcdefghijklmn",
            "private_key = 0123456789abcdefghijklmn",
            "credential = 0123456789abcdefghijklmn",
            "passphrase = 0123456789abcdefghijklmn",
            "SECRET_KEY_BASE=0123456789abcdef0123456789",
            "DB_PASSWORD_PROD=hunter2hunter2hunter2",
            "API_KEY_V2=0123456789abcdefghijk",
            "GITHUB_TOKEN_ENTERPRISE=0123456789abcdefghijk",
            "clientSecret: \"0123456789abcdefghijk\"",
            "refreshToken=0123456789abcdefghijk",
            "dbPassword=hunter2hunter2hunter2",
            "PASSWORD1=hunter2hunter2hunter2",
            "apiKeyProd=0123456789abcdefghijk",
            "CLIENT_SECRET_VALUE=0123456789abcdefghijk",
            "AUTH_TOKEN_EU=0123456789abcdefghijk",
            "\"password\": \"0123456789abcdefghijk\"",
        ] {
            let (out, _) = plain().redact(sample);
            assert!(
                out.contains("[REDACTED:generic_secret]"),
                "`{sample}` reaches the log, and an environment dump is written in upper \
                 case by convention: {out}"
            );
        }
    }

    #[test]
    fn an_ordinary_word_that_begins_with_a_key_name_is_not_a_key_name() {
        for sample in [
            "tokenizer = sentencepiece/model/file/name",
            "tokens = 1234567890123456789",
            "tokenized_input = some/long/path/here",
            "secretly = it is not a credential",
        ] {
            let (out, _) = plain().redact(sample);
            assert_eq!(
                out, sample,
                "ordinary output was taken off the screen by a key-name rule: {out}"
            );
        }
    }

    #[test]
    fn a_shape_with_no_vendor_marker_is_not_matched_by_shape_alone() {
        for sample in [
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dBjftJeZ4CVPmB92K2",
            "wJalrXUtnFEMIK7MDENGbPxRfiCYEXAMPLEKEYAA",
        ] {
            let (out, _) = plain().redact(sample);
            assert_eq!(
                out, sample,
                "a rule that matches high-entropy text without a vendor marker entered the \
                 table, and it takes ordinary tool output off the screen: {out}"
            );
        }
    }

    #[test]
    fn a_credential_stored_after_the_daemon_read_its_secrets_is_kept_back_without_a_restart() {
        const FIRST: &str = "tk-or-v1-stored-at-start-55213";
        const LATER: &str = "tk-or-v1-stored-from-the-cli-88407";
        let home = crate::storage::scratch::root().join(format!(
            "kept-back-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let layout = crate::storage::Layout::at(&home);
        crate::config::edit::set_secret(&layout.config(), &layout.secrets(), "model.api_key", "model.api_key", FIRST).unwrap();
        let mut kept = KeptBack::read_from(&home).expect("the daemon's configuration loads");
        let first = kept.up_to_date().redact(&format!("{FIRST} was refused")).0;
        let before = kept.up_to_date().redact(&format!("{LATER} was refused")).0;

        crate::config::edit::set_secret(
            &layout.config(),
            &layout.secrets(),
            "providers.openai.api_key",
            "providers.openai.api_key",
            LATER,
        )
        .unwrap();
        let after = kept.up_to_date().redact(&format!("{LATER} was refused")).0;
        let _ = std::fs::remove_dir_all(&home);

        assert!(!first.contains(FIRST), "the control: a credential read at start was not kept back: {first}");
        assert!(before.contains(LATER), "the control: a credential not yet stored was kept back anyway: {before}");
        assert!(
            !after.contains(LATER),
            "a credential stored by another road after the daemon read its secrets reached the page in the clear: {after}"
        );
    }

    #[test]
    fn a_daemon_whose_configuration_does_not_load_still_keeps_back_the_secrets_its_files_hold() {
        const HELD: &str = "plain-held-value-7f3a9c21e4b8d605";
        let home = crate::storage::scratch::root().join(format!(
            "kept-back-broken-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let layout = crate::storage::Layout::at(&home);
        crate::config::edit::set_secret(&layout.config(), &layout.secrets(), "model.api_key", "model.api_key", HELD).unwrap();
        let config = std::fs::read_to_string(layout.config()).unwrap();
        std::fs::write(layout.config(), format!("{config}\nthis is = = not toml\n")).unwrap();
        assert!(crate::config::load_for_the_daemon(&home).is_err(), "control: the configuration still loads, so this proves nothing");
        let patterns = super::Redactor::new().redact(&format!("{HELD} was refused")).0;
        let mut kept = KeptBack::read_from(&home).expect("what the daemon keeps back is read from the files");
        let told = kept.up_to_date().redact(&format!("{HELD} was refused")).0;
        let _ = std::fs::remove_dir_all(&home);
        assert!(patterns.contains(HELD), "control: the value is caught by the patterns alone, so this proves nothing: {patterns}");
        assert!(
            !told.contains(HELD),
            "a configured secret reaches the wire in the clear while the configuration does not load: {told}"
        );
    }

    #[test]
    fn every_secrets_file_value_is_kept_back_even_without_a_reference() {
        let home = crate::storage::scratch::root().join(format!("secret-census-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.toml"), "[model]\nid = \"secrets:model_name\"\n").unwrap();
        let secret = "opaque0unreferenced0probe0042";
        std::fs::write(home.join("secrets.toml"), format!("unused = \"{secret}\"\nmodel_name = \"opaque0model0probe0042\"\n")).unwrap();
        let config = crate::config::load_for_the_daemon(&home).unwrap();
        let redactor = super::from_config(Some(&config));
        let shown = crate::config::render_show(&config);
        let settings = crate::config::settings_document(&config).to_string();
        let line = redactor.redact(&format!("upstream refused {secret}")).0;
        std::fs::remove_dir_all(&home).unwrap();
        assert!(!line.contains(secret), "unreferenced secrets.toml value reached output: {line}");
        assert!(!shown.contains("opaque0model0probe0042"), "secret reference reached config show: {shown}");
        assert!(!settings.contains("opaque0model0probe0042"), "secret reference reached settings: {settings}");
    }

    #[test]
    fn a_secret_reference_in_an_ordinary_field_is_not_shown() {
        let home = crate::storage::scratch::root().join(format!("secret-display-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.toml"), "[model]\nid = \"secrets:model_name\"\n").unwrap();
        let secret = "opaque0model0probe0042";
        std::fs::write(home.join("secrets.toml"), format!("model_name = \"{secret}\"\n")).unwrap();
        let config = crate::config::load_for_the_daemon(&home).unwrap();
        let shown = crate::config::render_show(&config);
        let settings = crate::config::settings_document(&config).to_string();
        std::fs::remove_dir_all(&home).unwrap();
        assert!(!shown.contains(secret) && !settings.contains(secret), "secret reached config show or settings: config={shown}; settings={settings}");
    }

    #[test]
    fn the_daemon_log_refreshes_a_credential_changed_after_startup() {
        const CHILD: &str = "RESOLUTE_SECRET_LOG_FRESHNESS_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "sandbox::redaction::tests::the_daemon_log_refreshes_a_credential_changed_after_startup", "--nocapture"])
                .env(CHILD, "1").output().unwrap();
            assert!(output.status.success(), "isolated daemon log gate failed: {} {}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            return;
        }
        let home = crate::storage::scratch::root().join(format!("secret-log-refresh-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let layout = crate::storage::Layout::at(&home);
        crate::config::edit::set_secret(&layout.config(), &layout.secrets(), "model.api_key", "model.api_key", "opaque0original0probe0042").unwrap();
        super::daemon_reads_its_secrets_again(&home);
        let secret = "opaque0changed0probe0042";
        crate::config::edit::set_secret(&layout.config(), &layout.secrets(), "model.api_key", "model.api_key", secret).unwrap();
        let log = crate::daemon::log::DaemonLog::open(&home.join("daemon.log"), false).unwrap();
        log.error(&format!("upstream refused {secret}"));
        drop(log);
        let stored = std::fs::read_to_string(home.join("daemon.log")).unwrap();
        std::fs::remove_dir_all(&home).unwrap();
        assert!(!stored.contains(secret), "credential changed after startup reached the daemon log: {stored}");
    }

    #[test]
    fn a_known_secret_in_an_encoded_url_is_kept_back() {
        let secret = "gate+credential/with space%42";
        let redactor = super::Redactor::new().with_known("secrets.probe", secret);
        for encoded in ["gate%2Bcredential%2Fwith%20space%2542", "gate%2bcredential%2fwith%20space%2542", "gate%2Bcredential%2Fwith+space%2542", "gate%2bcredential%2Fwith%20space%2542"] {
            let line = redactor.redact(&format!("request failed: https://fixture.invalid/?ticket={encoded}")).0;
            assert!(!line.contains(encoded), "encoded configured credential reached a URL diagnostic: {line}");
            assert!(redactor.survives(encoded).is_some(), "verification did not recognize the encoded credential");
            for chunk in [1, 3, 7] {
                let streamed = streamed_in(&redactor, &format!("URL https://fixture.invalid/?ticket={encoded} end\n"), chunk).join("");
                assert!(!streamed.contains(encoded), "the encoded credential reached the stream: {streamed}");
            }
        }
        let control = "gate%2bCredential%2Fwith%20space%2542";
        assert_eq!(redactor.redact(control).0, control, "ordinary letters in credentials became case insensitive");
    }

    fn streamed_in(redactor: &super::Redactor, text: &str, chunk: usize) -> Vec<String> {
        let mut streamed = super::Streamed::for_redactor(redactor);
        let chars: Vec<char> = text.chars().collect();
        let mut out: Vec<String> = chars.chunks(chunk).map(|piece| streamed.release_words(&piece.iter().collect::<String>())).collect();
        out.push(streamed.the_rest());
        out
    }

    const BODY: &str = "Q7vR2mXp9LkT4wZs8NcY3hBd6FgJ1qWe";

    #[test]
    fn a_secret_split_across_chunks_never_reaches_the_screen() {
        let redactor = super::Redactor::new();
        for chunk in [1, 3, 7] {
            for said in [
                format!("here is the key sk-ant-{BODY} and more words\n"),
                format!("Authorization: Bearer {BODY} then the rest\n"),
                format!("set password = {BODY} for now\n"),
                format!("-----BEGIN RSA PRIVATE KEY-----\n{BODY}\n{BODY}\n-----END RSA PRIVATE KEY-----\nafter\n"),
            ] {
                let shown = streamed_in(&redactor, &said, chunk).concat();
                assert!(!shown.contains(&BODY[..8]), "a secret streamed in pieces of {chunk} reached the screen: {shown}");
            }
        }
    }

    #[test]
    fn the_first_words_are_shown_before_the_answer_is_complete() {
        let redactor = super::Redactor::new();
        let mut streamed = super::Streamed::for_redactor(&redactor);
        assert_eq!(streamed.release_words("Hello the"), "Hello ");
        assert_eq!(streamed.release_words("re, friend"), "there, ");
        assert_eq!(streamed.the_rest(), "friend");
    }

    #[test]
    fn a_very_long_line_is_held_whole_rather_than_scanned_again_on_every_piece() {
        let line = "word ".repeat(40_000) + "\n";
        let (sender, received) = std::sync::mpsc::channel();
        let streamed_line = line.clone();
        std::thread::spawn(move || {
            let redactor = super::Redactor::new();
            let started = crate::enforcement::processor_time();
            let shown = streamed_in(&redactor, &streamed_line, 7).concat();
            let _ = sender.send((shown, crate::enforcement::processor_time().saturating_sub(started)));
        });
        let Ok((shown, working)) = received.recv_timeout(std::time::Duration::from_secs(120)) else { panic!("a 200,000-character line did not finish streaming within two minutes") };
        assert_eq!(shown, line);
        assert!(working < std::time::Duration::from_secs(5), "a 200,000-character line took {working:?} of processor time to stream");
    }

    #[test]
    fn control_text_with_no_secret_streams_through_unchanged() {
        let redactor = super::Redactor::new().with_known("operator_key", "two words-secret-0001");
        let said = "A plain answer.\nIt has two lines and nothing to hide.\n";
        for chunk in [1, 4, 64] {
            assert_eq!(streamed_in(&redactor, said, chunk).concat(), said, "pieces of {chunk}");
        }
        for chunk in [1, 2, 5] {
            let held = streamed_in(&redactor, "the value two words-secret-0001 is here\n", chunk).concat();
            assert!(
                !held.contains("two") && !held.contains("words-secret"),
                "part of a known value with a space in it reached the screen in pieces of {chunk}: {held}"
            );
        }
    }

    #[test]
    fn a_known_value_written_with_its_unreserved_characters_escaped_is_kept_back_everywhere() {
        let secret = "probe+dummy/credential 4821";
        let redactor = super::Redactor::new().with_known("secrets.probe", secret);
        for encoded in ["%70robe%2Bdummy%2Fcredential%204821", "%70%72%6f%62%65%2b%64ummy%2Fcredential+4821", "probe%2bdummy%2F%63redential%204821"] {
            let text = format!("fetched https://host/?k={encoded} done");
            let (clean, _) = redactor.redact(&text);
            assert!(!clean.contains(encoded), "an escaped form of a known value survived redaction: {clean}");
            assert!(clean.contains("[REDACTED:secrets.probe]") && clean.starts_with("fetched https://host/?k=") && clean.ends_with(" done"), "the redaction did not replace exactly the escaped value: {clean}");
            assert!(redactor.survives(&text).is_some(), "the final line check let an escaped form of a known value through");
            for chunk in [1, 3, 7] {
                let mut stream = super::Streamed::for_redactor(&redactor);
                let mut shown = String::new();
                let chars: Vec<char> = text.chars().collect();
                for piece in chars.chunks(chunk) { shown.push_str(&stream.release_words(&piece.iter().collect::<String>())); }
                shown.push_str(&stream.the_rest());
                assert!(!shown.contains(encoded) && !shown.contains("%70robe") && !shown.contains("credential%204821"), "an escaped form of a known value reached the screen in pieces of {chunk}: {shown}");
            }
        }
        let (plain, _) = redactor.redact("a percent sign %41 and %zz stay as written");
        assert_eq!(plain, "a percent sign %41 and %zz stay as written");
    }

    #[test]
    fn a_known_value_used_as_an_object_key_is_kept_back() {
        for secret in ["fake-configured-credential-\"-quote-00042", "fake-configured-credential-\\-slash-00042", "fake-configured-credential-\n-line-00042"] {
            let redactor = super::Redactor::new().with_known("model.api_key", secret);
            let mut payload = serde_json::Map::new();
            let mut args = serde_json::Map::new();
            args.insert(secret.to_string(), serde_json::Value::from("value"));
            payload.insert("args".into(), serde_json::Value::Object(args));
            super::redact_payload(&redactor, &mut payload);
            let composed = serde_json::Value::Object(payload.clone()).to_string();
            let parsed: serde_json::Value = serde_json::from_str(&composed).expect("the payload serializes");
            assert!(!parsed.to_string().contains(&serde_json::Value::from(secret).to_string().trim_matches('"').to_string()), "a known value used as an object key reached the composed line: {composed}");
            assert!(!parsed["args"].as_object().is_some_and(|args| args.keys().any(|key| key.contains(secret))), "a known value used as an object key is recoverable from the line: {composed}");
            let mut raw = serde_json::Map::new();
            raw.insert(secret.to_string(), serde_json::Value::from("value"));
            let line = serde_json::Value::Object(raw).to_string();
            assert!(super::verify_line(&redactor, &line).is_err(), "the final line check passed a line carrying a known value as an escaped object key: {line}");
        }
    }
}


#[cfg(test)]
mod a_held_root_survives_account_lookup_failure {
    #[test]
    fn a_home_lookup_failure_does_not_replace_the_held_roots_detectors() {
        let root = crate::storage::scratch::root().join(format!("held-detector-control-{}", crate::session::live::new_id()));
        let held = crate::storage::Layout::hold_for_this_thread(&root);
        let detector = [37; 32];
        super::watch_for_held_keys(&root, &[detector]);
        assert_eq!(super::held_detectors(), vec![detector]);
        let why = "Account lookup unavailable. The operator sets HOME or repairs getent before retrying.";
        let found = crate::storage::with_operator_lookup_failure(why, super::held_detectors);
        assert_eq!(found, vec![detector]);
        drop(held);
    }
}

#[cfg(test)]
pub(crate) fn private_key_fixture(body: &str) -> String {
    format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n")
}

#[cfg(test)]
mod known_union_tests {
    use super::*;

    #[test]
    fn both_known_sources_survive_without_encoding_again() {
        let receiver = Redactor::new().with_known("configured", "alpha value/one");
        let donor = Redactor::new().with_known("project_credential", "beta value/two");
        let merged = receiver.clone().with_known_from(&donor);
        for (name, value) in receiver.known.iter().chain(donor.known.iter()) {
            assert!(merged.known_values[name].contains(value));
            assert!(merged.survives(value).is_some(), "{name}: {value}");
        }
        let expected = receiver.known_len() + donor.known_len();
        assert_eq!(merged.known_len(), expected);
        let repeated = merged.clone().with_known_from(&donor).with_known_from(&receiver);
        assert_eq!(repeated.known, merged.known);
        assert_eq!(repeated.known_values, merged.known_values);
        assert!(merged.known.windows(2).all(|pair| pair[0].1.len() >= pair[1].1.len()));
        assert_eq!(merged.redact("ordinary public text").0, "ordinary public text");
    }

    #[test]
    fn receiver_policy_and_each_sources_name_stay_distinct() {
        let value = "shared-value-abcdefgh";
        let receiver = Redactor::new().with_allow(value);
        let project = Redactor::new().with_known("project_credential", value);
        let merged = receiver.clone().with_known_from(&project);
        assert_eq!(merged.redact(value).0, value);
        let configured = Redactor::new().with_known("configured", value);
        let merged = merged.with_known_from(&configured);
        assert_ne!(merged.redact(value).0, value);
        assert!(merged.known_values["project_credential"].contains(value));
        assert!(merged.known_values["configured"].contains(value));
        let donor = project.with_allow(value);
        let no_exception = Redactor::new().with_known_from(&donor);
        assert!(no_exception.allow.is_empty());
        assert!(no_exception.allowed_project_values.is_empty());
        assert_ne!(no_exception.redact(value).0, value);
        let configured_receiver = configured.with_known_from(&donor);
        assert_ne!(configured_receiver.redact(value).0, value);
        assert!(configured_receiver.allow.is_empty());
    }
}

#[cfg(test)]
mod verification_respects_project_exceptions {
    use super::*;

    #[test]
    fn allowed_project_values_keep_the_same_verdict_after_serialization() {
        for value in ["public-project-\"-quote", "public-project-\\-slash", "public-project-\n-line", "xy"] {
            let project = Redactor::new().with_known("project_credential", value);
            let allowed = project.clone().with_allow(value);
            let configured = allowed.clone().with_known("configured_password", value);
            for line in [value.to_string(), serde_json::json!({"body": value}).to_string(), serde_json::json!({value: "public"}).to_string()] {
                assert!(allowed.survives(&line).is_none(), "the project exception control failed: {line:?}");
                assert!(verify_line(&allowed, &line).is_ok(), "the verifier refused an allowed project value: {line:?}");
                assert!(verify_line(&project, &line).is_err(), "the unallowed project value passed: {line:?}");
                assert!(verify_line(&configured, &line).is_err(), "a project exception covered a configured value: {line:?}");
            }
        }
        assert!(verify_line(&Redactor::new(), "ordinary public text").is_ok());
    }
}

#[cfg(test)]
mod streamed_assignment_prefix_grammar {
    use super::*;

    const PREFIXES: &[&str] = &[
        "password = ", "\"password\": ", "DB_PASSWORD_PROD = ",
        "dbpassword = ", "GITHUB_TOKEN_V2= ", "Bearer ", "Basic ",
    ];

    #[test]
    fn every_secret_assignment_prefix_waits_in_the_shared_process_reader() {
        for prefix in PREFIXES {
            assert!(waits_for_a_value(prefix), "a secret assignment prefix was released: {prefix:?}");
        }
        assert!(!waits_for_a_value("count = "));
        assert!(!waits_for_a_value("ordinary public text "));
    }

    #[test]
    fn a_stream_keeps_each_assignment_prefix_until_its_value_is_redacted() {
        let redactor = Redactor::new();
        let value = "ordinaryValueWithManyLettersabcdef";
        for prefix in PREFIXES {
            let complete = format!("{prefix}{value} ");
            let expected = redactor.redact(&complete).0;
            assert_ne!(expected, complete, "the complete-line control did not recognize the credential: {prefix:?}");
            for split in 0..=prefix.len() {
                let mut stream = Streamed::for_redactor(&redactor);
                let mut shown = stream.release_words(&prefix[..split]);
                shown.push_str(&stream.release_words(&prefix[split..]));
                assert!(shown.is_empty(), "a pending assignment was released before its value at {split}: {prefix:?}: {shown:?}");
                shown.push_str(&stream.release_words(value));
                shown.push_str(&stream.release_words(" "));
                shown.push_str(&stream.the_rest());
                assert_eq!(shown, expected, "streamed and whole-line protection disagree at {split}: {prefix:?}");
                assert!(!shown.contains(value));
            }
        }
        let mut stream = Streamed::for_redactor(&redactor);
        assert_eq!(stream.release_words("count = "), "count = ");
        assert_eq!(stream.release_words("public value "), "public value ");
        assert!(stream.the_rest().is_empty());
    }
}

#[cfg(test)]
mod an_encoded_form_can_be_a_new_known_value {
    use super::*;

    #[test]
    fn a_new_raw_value_gets_its_own_forms_even_if_it_was_an_earlier_form() {
        for (first, next, encoded) in [("a b", "a%20b", "a%2520b"), ("a b", "a+b", "a%2Bb"), ("a/b", "a%2Fb", "a%252Fb"), ("a/b", "a%2fb", "a%252fb")] {
            let original = Redactor::new().with_known("n", first);
            for value in known_forms(first) {
                assert_ne!(original.redact(&value).0, value, "the first source control was missed: {value}");
            }
            let copied = Redactor::new().with_known_from(&original);
            assert_eq!(copied.known, original.known);
            assert_eq!(copied.known_values, original.known_values);
            assert!(!copied.known_values["n"].contains(encoded));
            for seeded in [original, copied] {
                let expanded = seeded.with_known("n", next);
                let (clean, report) = expanded.redact(encoded);
                assert!(!clean.contains(encoded), "the new raw value's encoding was exposed: {clean}");
                assert!(!report.is_empty());
                assert!(expanded.known_values["n"].contains(encoded));
                assert!(expanded.survives(encoded).is_some());
                let repeated = expanded.clone().with_known("n", next).with_known("n", first).with_known("n", "");
                assert_eq!(repeated.known, expanded.known);
                assert_eq!(repeated.known_values, expanded.known_values);
                assert_eq!(expanded.redact("ordinary public text").0, "ordinary public text");
            }
        }
    }

    #[test]
    fn new_raw_forms_retain_their_own_names_and_project_exception_policy() {
        let project = Redactor::new()
            .with_known("project_credential", "a b")
            .with_known("project_credential", "a%20b")
            .with_allow("a b").with_allow("a%20b");
        assert!(project.known_values["project_credential"].contains("a%2520b"));
        assert!(project.survives("a%2520b").is_none());
        assert_eq!(project.redact("a%2520b").0, "a%2520b");
        let configured = project.with_known("n", "a b").with_known("n", "a%20b");
        assert!(configured.known_values["project_credential"].contains("a%2520b"));
        assert!(configured.known_values["n"].contains("a%2520b"));
        assert!(configured.survives("a%2520b").is_some());
        assert_ne!(configured.redact("a%2520b").0, "a%2520b");
    }
}

#[cfg(test)]
mod exact_project_output_policy {
    use super::*;

    fn streamed(redactor: &Redactor, text: &str, cut: usize) -> String {
        let mut stream = Streamed::for_redactor(redactor);
        let mut out = stream.release_words(&text[..cut]);
        out.push_str(&stream.release_words(&text[cut..]));
        out.push_str(&stream.the_rest());
        out
    }

    fn every_cut(text: &str) -> impl Iterator<Item = usize> + '_ {
        text.char_indices().map(|(at, _)| at).chain(std::iter::once(text.len()))
    }

    #[test]
    fn exact_allowed_project_values_and_their_public_prefixes_keep_their_output() {
        for value in ["public-project-value-abcdefgh", "public-first-line\npublic-second-line"] {
            let redactor = Redactor::new().with_known("project_credential", value).with_allow(value);
            let text = format!("public before {value} public after");
            let (clean, report) = redactor.redact(&text);
            assert_eq!(clean, text);
            assert!(report.is_empty());
            for cut in every_cut(&text) {
                assert_eq!(streamed(&redactor, &text, cut), text, "complete value at {cut}");
            }
            for end in every_cut(value).filter(|end| *end >= SHORTEST_ISOLABLE_SECRET) {
                let text = format!("public before {}", &value[..end]);
                for cut in every_cut(&text) {
                    assert_eq!(streamed(&redactor, &text, cut), text, "public prefix ending {end} at {cut}");
                }
            }
            assert_eq!(redactor.redact("ordinary public text").0, "ordinary public text");
        }
    }

    #[test]
    fn an_exact_allowed_multiline_value_keeps_the_complete_line_output() {
        let value = "public-first-line\npublic-second-line";
        let redactor = Redactor::new().with_known("project_credential", value).with_allow(value);
        let text = format!("public before {value} public after");
        let (clean, report) = redactor.redact(&text);
        assert_eq!(clean, text);
        assert!(report.is_empty());
    }

    #[test]
    fn an_exact_allowed_value_keeps_its_unfinished_public_prefix() {
        let value = "public-project-value-abcdefgh";
        let redactor = Redactor::new().with_known("project_credential", value).with_allow(value);
        let text = &value[..value.len() - 3];
        for cut in every_cut(text) {
            assert_eq!(streamed(&redactor, text, cut), text, "public prefix at {cut}");
        }
    }

    #[test]
    fn project_exceptions_never_cover_another_known_namespace_or_an_unallowed_value() {
        for value in ["public-project-value-abcdefgh", "public-first-line\npublic-second-line"] {
            let project = Redactor::new().with_known("project_credential", value);
            let allowed = project.clone().with_allow(value);
            for (redactor, name) in [(project, "project_credential"), (allowed.clone().with_known("configured_password", value), "configured_password"), (allowed.with_known("project_credential_extra", value), "project_credential_extra")] {
                let text = format!("public before {value} public after");
                let expected = redactor.redact(&text).0;
                assert!(!expected.contains(value));
                assert!(expected.contains(&format!("[REDACTED:{name}]")), "the wrong namespace answered for {name}: {expected}");
                for cut in every_cut(&text) {
                    assert_eq!(streamed(&redactor, &text, cut), expected, "{name} at {cut}");
                }
                assert_eq!(redactor.redact("ordinary public text").0, "ordinary public text");
            }
        }
    }

    #[test]
    fn an_allowed_project_prefix_does_not_cover_an_overlapping_configured_value() {
        let value = "shared-public-fragment";
        let project = "shared-public-fragment-project-suffix-long";
        let configured = "shared-public-fragment-private";
        let redactor = Redactor::new().with_known("project_credential", project).with_allow(project).with_known("configured_password", configured);
        let text = format!("public before {value}");
        for cut in every_cut(&text) {
            assert_eq!(streamed(&redactor, &text, cut), "public before [REDACTED:configured_password]", "overlapping prefix at {cut}");
        }
    }

    #[test]
    fn project_exceptions_do_not_release_private_keys_or_their_known_prefixes() {
        let body = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789+/ABCD";
        let key = private_key_fixture(body);
        let redactor = Redactor::new().with_known("project_credential", &key).with_allow(&key);
        assert!(!redactor.redact(&key).0.contains(body));
        for cut in every_cut(&key) {
            let clean = streamed(&redactor, &key, cut);
            assert!(!clean.contains(body), "private key body at {cut}");
            assert!(clean.contains("[REDACTED:"));
        }
        struct Held(Option<Vec<[u8; 32]>>);
        impl Drop for Held {
            fn drop(&mut self) { HELD_KEYS_IN_THIS_TEST.with(|held| *held.borrow_mut() = self.0.take()); }
        }
        let key = [11u8; 32];
        let _held = Held(HELD_KEYS_IN_THIS_TEST.with(|held| held.replace(Some(vec![crate::projects::person::detector_of(&key)]))));
        let hex: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
        let redactor = Redactor::new().with_known("project_credential", &hex).with_allow(&hex);
        assert!(!redactor.redact(&hex).0.contains(&hex));
        for text in [&hex[..], &hex[..hex.len() - 2]] {
            for cut in every_cut(text) {
                let clean = streamed(&redactor, text, cut);
                assert!(!clean.contains(text), "held key prefix at {cut}: {clean}");
                assert!(clean.contains("[REDACTED:"));
            }
        }
    }
}

#[cfg(test)]
mod multiline_progress_tests {
    use super::*;

    fn run_case_under_a_limit(case: &str) -> std::process::Output {
        let mut child = std::process::Command::new("/usr/bin/prlimit")
            .args(["--as=268435456", "--cpu=1", "--"])
            .arg(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "sandbox::redaction::multiline_progress_tests::bounded_case", "--nocapture"])
            .env("RESOLUTE_REDACTION_PROGRESS_CASE", case)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn().unwrap();
        let started = std::time::Instant::now();
        while child.try_wait().unwrap().is_none() {
            if started.elapsed() > std::time::Duration::from_secs(3) {
                child.kill().unwrap();
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        child.wait_with_output().unwrap()
    }

    #[test]
    fn configured_multiline_values_never_reenter_their_own_replacement() {
        if !cfg!(target_os = "linux") || !std::path::Path::new("/usr/bin/prlimit").is_file() {
            crate::enforcement::stood_down("bounded multiline replacement progress", Some("Linux and /usr/bin/prlimit are required; the operator installs util-linux and retries this library gate on Linux"), "cargo test --lib sandbox::redaction::multiline_progress_tests -- --nocapture");
            return;
        }
        for case in ["control", "same", "contains"] {
            let output = run_case_under_a_limit(case);
            println!("bounded {case}: {:?}\n{}", output.status, String::from_utf8_lossy(&output.stdout));
            assert!(output.status.success(), "bounded {case} failed: {:?}\n{}\n{}", output.status, String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            assert!(String::from_utf8_lossy(&output.stdout).contains("configuration progress measured"), "the control did not reach configured-value redaction: {output:?}");
        }
    }

    #[test]
    #[ignore]
    fn bounded_case() {
        let Ok(case) = std::env::var("RESOLUTE_REDACTION_PROGRESS_CASE") else { return; };
        let value = "secret\nabcdefgh";
        let name = match case.as_str() {
            "control" => "service_secret".to_string(),
            "same" => value.to_string(),
            "contains" => format!("service_{value}_token"),
            _ => panic!("unknown bounded case"),
        };
        let toml = format!("[secrets]\n{} = {}\n", serde_json::json!(name), serde_json::json!(value));
        let config = crate::config::from_str_for_test(&toml);
        let reference = format!("secrets.{name}");
        assert!(configured_secret_values(config.table()).iter().any(|(key, held)| key == &reference && held == value), "actual configured secret was not collected");
        let redactor = from_config(Some(&config));
        let input = format!("public before {value} public after");
        let (output, report) = redactor.redact(&input);
        let shown_reference = if case == "control" { reference.as_str() } else { "known_value" };
        assert_eq!(output, format!("public before [REDACTED:{shown_reference}] public after"));
        assert!(!output.contains(value));
        assert!(!format!("{report:?}").contains(&value.escape_debug().to_string()));
        assert!(report.positions.iter().all(|position| position.reference.as_deref().is_none_or(|reference| !reference.contains(value))));
        let escaped_value = serde_json::to_string(value).unwrap();
        assert!(!report.to_json().to_string().contains(&escaped_value[1..escaped_value.len() - 1]));
        assert!(output.starts_with("public before ") && output.ends_with(" public after"), "public control changed: {output:?}");
        assert!(report.positions.iter().any(|at| at.reference.as_deref() == Some(shown_reference)), "known-value provenance was not recorded");
        if case == "control" {
            assert!(!output.contains(value), "an ordinary configured value survived its replacement: {output:?}");
            assert!(output.contains("[REDACTED:secrets.service_secret]"), "ordinary provenance changed: {output:?}");
        }
        println!("configuration progress measured: {case}");
    }
}

#[cfg(test)]
mod failed_refresh_tests {
    use super::*;

    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { std::fs::remove_dir_all(&self.0).unwrap(); }
    }

    #[test]
    fn failed_secret_refresh_retains_the_live_credential() {
        if let Some(reason) = crate::enforcement::scratch_short_of(64 * 1024) {
            crate::enforcement::stood_down("failed secret refresh", Some(&reason), "cargo test --lib sandbox::redaction::failed_refresh_tests -- --nocapture");
            return;
        }
        const HELD: &str = "opaque0held0refresh0credential0042";
        const NEXT: &str = "opaque0next0refresh0credential0043";
        let home = crate::storage::scratch::root().join(format!("failed-refresh-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&home).unwrap();
        let _scratch = Scratch(home.clone());
        let layout = crate::storage::Layout::at(&home);
        crate::config::edit::set_secret(&layout.config(), &layout.secrets(), "model.api_key", "model.api_key", HELD).unwrap();
        let live = crate::config::load_for_the_daemon(&home).unwrap();
        assert_eq!(live.get("model.api_key").and_then(|entry| entry.node.as_str()), Some(HELD));
        let mut kept = KeptBack::read_from(&home).unwrap();
        let text = format!("upstream refused {HELD}");
        assert_eq!(Redactor::new().redact(&text).0, text);
        assert!(!kept.up_to_date().redact(&text).0.contains(HELD));
        assert_eq!(kept.up_to_date().redact("ordinary public output").0, "ordinary public output");
        let valid = std::fs::read_to_string(layout.secrets()).unwrap();
        std::fs::write(layout.secrets(), format!("{valid}\ninvalid = = value\n")).unwrap();
        assert!(crate::config::load_for_the_daemon(&home).is_err());
        assert_eq!(live.get("model.api_key").and_then(|entry| entry.node.as_str()), Some(HELD));
        assert!(!kept.up_to_date().redact(&text).0.contains(HELD), "failed refresh exposed a credential still held by the running configuration");
        std::fs::write(layout.secrets(), valid).unwrap();
        crate::config::edit::set_secret(&layout.config(), &layout.secrets(), "model.api_key", "model.api_key", NEXT).unwrap();
        let refreshed = crate::config::load_for_the_daemon(&home).unwrap();
        let fresh = from_config(Some(&refreshed));
        for value in [HELD, NEXT, "ordinary public output"] {
            assert_eq!(kept.up_to_date().redact(value).0, fresh.redact(value).0, "successful reload must retain its existing replacement policy");
        }
        assert!(!kept.up_to_date().redact(NEXT).0.contains(NEXT));
    }
    #[test]
    fn explicit_failed_secret_refresh_retains_the_loaded_seed() {
        if let Some(reason) = crate::enforcement::scratch_short_of(64 * 1024) {
            crate::enforcement::stood_down("explicit failed secret refresh", Some(&reason), "cargo test --lib sandbox::redaction::failed_refresh_tests -- --nocapture");
            return;
        }
        let _held = kept_back_for_a_test();
        const HELD: &str = "opaque0seeded0refresh0credential0042";
        const NEXT: &str = "opaque0reloaded0refresh0credential0043";
        let home = crate::storage::scratch::root().join(format!("explicit-refresh-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&home).unwrap();
        let _scratch = Scratch(home.clone());
        let layout = crate::storage::Layout::at(&home);
        crate::config::edit::set_secret(&layout.config(), &layout.secrets(), "model.api_key", "model.api_key", HELD).unwrap();
        let live = crate::config::load_for_the_daemon(&home).unwrap();
        daemon_keeps_back(from_config(Some(&live)));
        assert!(!as_the_daemon_keeps_back(HELD).contains(HELD));
        assert_eq!(Redactor::new().redact(HELD).0, HELD);
        let valid = std::fs::read_to_string(layout.secrets()).unwrap();
        std::fs::write(layout.secrets(), format!("{valid}\ninvalid = = value\n")).unwrap();
        assert!(crate::config::load_for_the_daemon(&home).is_err());
        assert_eq!(live.get("model.api_key").and_then(|entry| entry.node.as_str()), Some(HELD));
        daemon_reads_its_secrets_again(&home);
        assert!(!as_the_daemon_keeps_back(HELD).contains(HELD), "explicit failed reread discarded the loaded seed");
        std::fs::write(layout.secrets(), valid).unwrap();
        crate::config::edit::set_secret(&layout.config(), &layout.secrets(), "model.api_key", "model.api_key", NEXT).unwrap();
        let refreshed = crate::config::load_for_the_daemon(&home).unwrap();
        let fresh = from_config(Some(&refreshed));
        daemon_reads_its_secrets_again(&home);
        for value in [HELD, NEXT, "ordinary public output"] {
            assert_eq!(as_the_daemon_keeps_back(value), fresh.redact(value).0);
        }
        assert!(!as_the_daemon_keeps_back(NEXT).contains(NEXT));
    }

}

#[cfg(test)]
mod a_secret_printed_escaped_is_still_masked {
    use super::*;

    fn masked(secret: &str, printed: &str) -> bool {
        let (shown, _) = Redactor::new().with_known("secrets.probe", secret).redact(printed);
        !shown.contains(printed) && !shown.contains("inside-secret-value") && !shown.contains("slash-secret-value") && !shown.contains("line-secret-value") && !shown.contains("quote-secret-value")
    }

    #[test]
    fn a_secret_is_masked_in_every_escaped_form_a_tool_may_print_it_in() {
        let cases = [
            ("a json string with a quote", "quote\"inside-secret-value", "{\"a\":\"project-allowed-value-ABCDEFGH\",\"b\":\"quote\\\"inside-secret-value\"}"),
            ("a json string with a backslash", "back\\slash-secret-value-x", "{\"b\":\"back\\\\slash-secret-value-x\"}"),
            ("a json string with a newline", "first\nline-secret-value", "{\"b\":\"first\\nline-secret-value\"}"),
            ("a json string with a control character", "tab\u{1}line-secret-value", "{\"b\":\"tab\\u0001line-secret-value\"}"),
            ("a single-quoted shell word", "it's-quote-secret-value", "export TOKEN='it'\\''s-quote-secret-value'"),
            ("a double-quoted shell word", "a\"b$c`d\\quote-secret-value", "export TOKEN=\"a\\\"b\\$c\\`d\\\\quote-secret-value\""),
        ];
        assert!(masked("plain-inside-secret-value", "token plain-inside-secret-value here"), "the control failed: a plain secret printed as it is was not masked");
        let missed: Vec<&str> = cases.iter().filter(|(_, secret, printed)| !masked(secret, printed)).map(|(name, _, _)| *name).collect();
        assert!(missed.is_empty(), "a configured secret printed in an escaped form reached the output whole: {missed:?}");
    }

    fn tokens_left(secret: &str, tokens: &[String], printed: &str) -> Vec<String> {
        let (shown, _) = Redactor::new().with_known("secrets.probe", secret).redact(printed);
        tokens.iter().filter(|token| shown.contains(token.as_str())).cloned().collect()
    }

    #[test]
    fn a_secret_ending_in_a_newline_has_its_wrapped_base64_tail_masked() {
        use base64::Engine;
        let mut left = Vec::new();
        for (width, length) in [(76, 100), (64, 112)] {
            let secret: String = (0..length).map(|at| char::from(b'A' + (at % 26) as u8)).collect();
            let printed = base64::engine::general_purpose::STANDARD.encode(format!("{secret}\n"));
            let lines: Vec<String> = printed.as_bytes().chunks(width).map(|line| String::from_utf8_lossy(line).into_owned()).collect();
            let tail = lines.last().cloned().unwrap_or_default();
            assert!(lines.len() > 1 && tail.ends_with('='), "the control failed: at {width} the encoding of the secret and its newline did not wrap into a padded last line: {lines:?}");
            left.extend(tokens_left(&secret, &lines, &format!("the encoded token follows\n{}\nend of output", lines.join("\n"))));
        }
        assert!(left.is_empty(), "`echo \"$T\" | base64` (76) or `| openssl base64` (64) of a configured secret left these encoded lines in the output: {left:?}");
    }

    #[test]
    fn the_end_of_a_stream_with_a_long_secret_held_back_finishes_promptly() {
        let secret: String = (0..4096).map(|at| char::from(b'a' + (at % 26) as u8)).collect();
        let forms = known_forms(&secret).len();
        assert!(forms <= 12, "a 4 KiB secret kept {forms} forms, so the work at the end of every stream grows with the secret's length");
        let redactor = Redactor::new().with_known("secrets.probe", secret.clone());
        let held: String = secret[..secret.len() / 2].to_string();
        let sent = held.clone();
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let started = crate::enforcement::processor_time();
            let mut stream = Streamed::for_redactor(&redactor);
            let mut shown = stream.release_words(&format!("ordinary output then {sent}"));
            shown.push_str(&stream.the_rest());
            let _ = send.send((crate::enforcement::processor_time().saturating_sub(started), shown));
        });
        let finished = receive.recv_timeout(std::time::Duration::from_secs(120));
        let (took, shown) = finished.expect("the end of a stream holding back half of a 4 KiB configured secret did not finish within two minutes");
        assert!(took < std::time::Duration::from_secs(5), "the end of a stream holding back half of a 4 KiB configured secret took {took:?} of processor time");
        assert!(!shown.contains(&held[held.len() - 64..]), "the control failed: the held half of the secret was not masked at the end of the stream: {took:?}");
    }

    #[test]
    fn a_secret_printed_as_base64_is_masked_whole_or_wrapped() {
        use base64::Engine;
        let short = "base64-quote-secret-value";
        let standard = base64::engine::general_purpose::STANDARD.encode(short);
        let url_safe = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("url?safe>quote-secret-value");
        let long: String = (0..90).map(|at| char::from(b'a' + (at % 26) as u8)).collect();
        let encoded = base64::engine::general_purpose::STANDARD.encode(&long);
        let wrapped_at = |width: usize| -> Vec<String> { encoded.as_bytes().chunks(width).map(|line| String::from_utf8_lossy(line).into_owned()).collect() };
        let mut left = Vec::new();
        left.extend(tokens_left(short, std::slice::from_ref(&standard), &format!("the line reads {standard} and ends")));
        left.extend(tokens_left("url?safe>quote-secret-value", std::slice::from_ref(&url_safe), &format!("copied {url_safe} here")));
        for width in [76, 64] {
            let lines = wrapped_at(width);
            let full: Vec<String> = lines.clone();
            assert!(full.len() > 1, "the control failed: a 90-byte secret did not wrap at {width}");
            left.extend(tokens_left(&long, &full, &format!("the encoded token follows\n{}\nend of output", lines.join("\n"))));
        }
        assert!(left.is_empty(), "a configured secret printed as base64, standalone or wrapped by `base64` (76) or `openssl base64` (64), left these encoded tokens in the output: {left:?}");
    }

    fn wrapped(encoded: &str, width: usize) -> Vec<String> {
        encoded.as_bytes().chunks(width).map(|line| String::from_utf8_lossy(line).into_owned()).collect()
    }

    fn a_long_credential(length: usize) -> String {
        (0..length).map(|at| char::from(b'!' + ((at * 7 + at / 13) % 90) as u8)).collect()
    }

    fn a_long_alphanumeric_key(length: usize) -> String {
        const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
        (0..length).map(|at| char::from(DIGITS[(at * 7 + at / 13) % DIGITS.len()])).collect()
    }

    #[test]
    fn a_long_secret_printed_as_wrapped_base64_is_masked_on_every_line() {
        use base64::Engine;
        let mut left = Vec::new();
        for length in [600, 1704, 3247] {
            let secret = a_long_credential(length);
            for (width, printed) in [(76, secret.clone()), (64, secret.clone()), (76, format!("{secret}\n")), (64, format!("{secret}\n"))] {
                let encoded = base64::engine::general_purpose::STANDARD.encode(&printed);
                let lines = wrapped(&encoded, width);
                assert!(lines.len() > WRAPPED_LINES_KEPT_AS_FORMS, "the control failed: a {length}-byte secret at {width} wraps into no more lines than the forms kept per line cover");
                let whole: Vec<String> = lines.iter().filter(|line| line.len() == width).cloned().collect();
                for ending in ["\n", "\r\n"] {
                    let output = format!("the encoded token follows{ending}{}{ending}end of output", lines.join(ending));
                    let shown = Redactor::new().with_known("secrets.probe", secret.clone()).redact(&output).0;
                    left.extend(whole.iter().filter(|line| shown.contains(line.as_str())).map(|line| format!("{length} bytes at {width}: {line}")));
                    assert!(shown.starts_with("the encoded token follows") && shown.ends_with("end of output"), "the text around the encoded secret was masked too: {shown}");
                    assert_eq!(shown.matches('\n').count(), output.matches('\n').count(), "masking the wrapped secret took its line breaks with it: {shown}");
                }
            }
        }
        assert!(left.is_empty(), "`base64` (76) or `openssl base64` (64) of a configured secret longer than {WRAPPED_LINES_KEPT_AS_FORMS} wrapped lines left these lines in the output: {left:?}");
        let ordinary = wrapped(&base64::engine::general_purpose::STANDARD.encode(a_long_credential(900).to_uppercase()), 76).join("\n");
        assert_eq!(Redactor::new().with_known("secrets.probe", a_long_credential(900)).redact(&ordinary).0, ordinary, "the encoding of some other text was masked");
    }

    #[test]
    fn a_long_secret_streamed_as_wrapped_base64_is_masked_on_every_line() {
        use base64::Engine;
        for (length, piece) in [(1704, 7), (1704, 64), (1704, 65), (1704, 500), (4000, 7), (4000, 65)] {
            let secret = a_long_alphanumeric_key(length);
            let redactor = Redactor::new().with_known("secrets.probe", secret.clone());
            assert!(known_forms(&secret).iter().all(|form| form.len() <= secret.len().div_ceil(3) * 4), "the control failed: a form longer than the key's base64 sets the hold-back, so this row cannot see whether the hold-back makes room for line breaks");
            let lines = wrapped(&base64::engine::general_purpose::STANDARD.encode(&secret), 64);
            let output = format!("the encoded token follows\n{}\nend of output\n", lines.join("\n"));
            let mut stream = Streamed::for_redactor(&redactor);
            let mut shown = String::new();
            for chunk in output.as_bytes().chunks(piece) {
                shown.push_str(&stream.release_words(std::str::from_utf8(chunk).unwrap()));
            }
            shown.push_str(&stream.the_rest());
            let left: Vec<&str> = lines.iter().flat_map(|line| (0..=line.len().saturating_sub(20)).map(move |at| &line[at..at + 20])).filter(|piece_of_it| shown.contains(piece_of_it)).collect();
            assert!(left.is_empty(), "streamed in pieces of {piece}, `openssl base64` of a {length}-byte configured secret left these pieces of its lines: {left:?}");
            assert!(shown.contains("[REDACTED:secrets.probe]") && shown.ends_with("end of output\n"), "the control failed: the stream at pieces of {piece} did not finish with the secret masked: {shown}");
        }
    }

    #[test]
    fn many_wrapped_copies_of_a_secret_are_masked_in_work_that_grows_with_the_text() {
        const COPIES: usize = 40_000;
        let text: String = (0..COPIES).map(|_| "wrapped-sec\nret-value ").collect();
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let redactor = Redactor::new().with_known("secrets.probe", "wrapped-secret-value");
            let started = crate::enforcement::processor_time();
            let (shown, report) = redactor.redact(&text);
            let streamed = Streamed::for_redactor(&redactor).redact_complete(&text);
            let _ = send.send((crate::enforcement::processor_time().saturating_sub(started), shown, report.count, streamed));
        });
        let (took, shown, count, streamed) = receive.recv_timeout(std::time::Duration::from_secs(240)).expect("masking 40 000 wrapped copies of a configured secret did not finish within four minutes");
        assert!(took < std::time::Duration::from_secs(20), "masking 40 000 wrapped copies of a configured secret took {took:?} of processor time, so the work grows faster than the text");
        assert_eq!(count, COPIES, "not every wrapped copy was reported once: {took:?}");
        for (said, through) in [(&shown, "redact"), (&streamed, "the stream's last check")] {
            assert!(!said.contains("wrapped-sec\nret-value") && !said.contains("ret-value ") && said.matches("[REDACTED:secrets.probe]").count() == 2 * COPIES, "{through} left a wrapped copy of the secret shown");
            assert_eq!(said.matches('\n').count(), COPIES, "{through} took line breaks with the copies it masked");
        }
    }

    #[test]
    fn a_long_secret_encoded_behind_a_line_marker_is_masked_and_keeps_the_marker() {
        use base64::Engine;
        let secret = a_long_alphanumeric_key(900);
        let redactor = Redactor::new().with_known("secrets.probe", secret.clone());
        let lines = wrapped(&base64::engine::general_purpose::STANDARD.encode(&secret), 76);
        assert!(lines.len() > WRAPPED_LINES_KEPT_AS_FORMS, "the control failed: the encoding fits the per-line forms");
        let mut left = Vec::new();
        let opening_of = |shape: &str, at: usize| -> String {
            match shape {
                "a YAML list" => "  - ".to_string(),
                "a quoted reply" => "> ".to_string(),
                "`nl` output" => format!("{:>6}\t", at + 1),
                "a numbered list" => format!("{}. ", at + 1),
                "an indented YAML block" => "    ".to_string(),
                "a nested quote" => "> > ".to_string(),
                "`grep -n` output" => format!("{}:", at + 1),
                _ => "# ".to_string(),
            }
        };
        for (shape, ending) in [("a YAML list", "\n"), ("a quoted reply", "\n"), ("`nl` output", "\n"), ("a numbered list", "\n"), ("an indented YAML block", "\r\n"), ("a commented block", "\n"), ("a nested quote", "\n"), ("`grep -n` output", "\n")] {
            let opening = |at: usize| opening_of(shape, at);
            let printed = format!("the token follows{ending}{}{ending}that was all{ending}", lines.iter().enumerate().map(|(at, line)| format!("{}{line}", opening(at))).collect::<Vec<_>>().join(ending));
            for said in [redactor.redact(&printed).0, Streamed::for_redactor(&redactor).redact_complete(&printed)] {
                left.extend(lines.iter().flat_map(|line| (0..=line.len() - 20).map(move |at| line[at..at + 20].to_string())).filter(|window| said.contains(window.as_str())).map(|window| format!("{shape}: {window}")));
                assert!(said.contains(&format!("{}[REDACTED:secrets.probe]", opening(1))) && said.ends_with(&format!("that was all{ending}")) && said.matches(ending).count() == printed.matches(ending).count(), "{shape}: the markers, the line breaks or the text around the secret were lost: {said}");
            }
        }
        assert!(left.is_empty(), "base64 of a configured secret behind a line marker left these pieces: {:?}", left.iter().take(4).collect::<Vec<_>>());
        let digits_first: String = lines.iter().map(|line| format!("12 {line}\n")).collect();
        assert!(!redactor.redact(&digits_first).0.contains(&lines[3]), "the control failed: a numbered line was not read as a marker");
    }

    #[test]
    fn a_wrapped_line_whose_data_starts_with_digits_is_masked_whole() {
        let secret = format!("{}{}{}", "A".repeat(30), "1234567890", "B".repeat(30));
        let lines = [&secret[..30], &secret[30..60], &secret[60..]];
        assert!(lines[1].starts_with("1234"), "the control failed: no continued line starts with digits");
        let redactor = Redactor::new().with_known("secrets.probe", secret.clone());
        let shown = redactor.redact(&format!("{}\n", lines.join("\n"))).0;
        assert_eq!(shown, "[REDACTED:secrets.probe]\n[REDACTED:secrets.probe]\n[REDACTED:secrets.probe]\n", "a wrapped line that starts with digits lost its digits to the marker reading, or was left");
    }

    #[test]
    fn a_long_secret_streamed_under_an_indented_yaml_key_shows_none_of_it() {
        use base64::Engine;
        let secret = a_long_alphanumeric_key(4000);
        let redactor = Redactor::new().with_known("secrets.probe", secret.clone());
        assert!(known_forms(&secret).iter().all(|form| form.len() <= secret.len().div_ceil(3) * 4), "the control failed: a form longer than the key's base64 sets the hold-back");
        let lines = wrapped(&base64::engine::general_purpose::STANDARD.encode(&secret), 64);
        let output = format!("data:\n  token: |\n{}\n  other: plain\n", lines.iter().map(|line| format!("        {line}")).collect::<Vec<_>>().join("\n"));
        let mut left = Vec::new();
        for piece in [7, 65, 500] {
            let mut stream = Streamed::for_redactor(&redactor);
            let mut shown = String::new();
            for chunk in output.as_bytes().chunks(piece) {
                shown.push_str(&stream.release_words(std::str::from_utf8(chunk).unwrap()));
            }
            shown.push_str(&stream.the_rest());
            assert!(shown.contains("        [REDACTED:secrets.probe]") && shown.ends_with("  other: plain\n"), "the control failed: the stream at pieces of {piece} did not finish with the secret masked under its indent: {shown}");
            left.extend(lines.iter().flat_map(|line| (0..=line.len() - 20).map(move |at| line[at..at + 20].to_string())).filter(|window| shown.contains(window.as_str())).map(|window| format!("pieces of {piece}: {window}")));
        }
        assert!(left.is_empty(), "base64 of a configured key under an 8-space YAML indent was released in part while it streamed: {:?}", left.iter().take(4).collect::<Vec<_>>());
    }

    #[test]
    fn a_secret_whose_own_space_opens_the_continued_line_is_still_masked() {
        for (secret, printed) in [("abcdefghijklmno pqrstuvwxyzABCDEF", "abcdefghijklmno\n pqrstuvwxyzABCDEF"), ("abcdefghijklmno\tpqrstuvwxyzABCDEF", "abcdefghijklmno\n\tpqrstuvwxyzABCDEF"), ("abcdefghijklmno - pqrstuvwxyzABCDEF", "abcdefghijklmno\n - pqrstuvwxyzABCDEF")] {
            let redactor = Redactor::new().with_known("secrets.probe", secret);
            let text = format!("the value is\n{printed}\nand that is all\n");
            let (shown, _) = redactor.redact(&text);
            let streamed = Streamed::for_redactor(&redactor).redact_complete(&text);
            for (said, through) in [(&shown, "redact"), (&streamed, "the stream's last check")] {
                assert!(!said.contains("abcdefghijklmno") && !said.contains("pqrstuvwxyzABCDEF") && said.ends_with("and that is all\n"), "{through}: a secret split where its own whitespace opens the next line was not masked: {said:?}");
            }
            assert!(redactor.survives(&text).is_some_and(|kind| kind.contains("secrets.probe")) || redactor.redact(&text).1.count > 0, "the control failed: the split secret is not seen at all: {printed:?}");
        }
    }

    #[test]
    fn a_secret_whose_own_digit_groups_open_the_wrapped_lines_is_masked_whole() {
        for (secret, printed, pieces) in [
            ("4111 1111 1111 1111", "4111 \n1111 1111 \n1111", ["4111", "1111"]),
            ("5500 0000 0000 0004 9012 3456 7890 1234", "5500 0000 0000 0004 90\n12 3456 7890 1234", ["5500", "3456"]),
            ("admin123:hunter2zebra", "admin\n123:hunter2zebra", ["123:", "hunter2"]),
        ] {
            let redactor = Redactor::new().with_known("secrets.probe", secret);
            let text = format!("card:\n{printed}\nend\n");
            let mut stream = Streamed::for_redactor(&redactor);
            let mut streamed = stream.release_words(&text);
            streamed.push_str(&stream.the_rest());
            for (said, through) in [(redactor.redact(&text).0, "redact"), (Streamed::for_redactor(&redactor).redact_complete(&text), "the stream's last check"), (streamed, "the stream")] {
                assert!(said.starts_with("card:\n") && said.ends_with("\nend\n") && said.contains("[REDACTED:secrets.probe]"), "the control failed: {through} did not mask {secret:?} where it was printed across lines: {said:?}");
                assert!(pieces.iter().all(|piece| !said.contains(piece)), "{through}: characters of {secret:?} that open a wrapped line were kept as if they were a line marker: {said:?}");
            }
        }
    }

    #[test]
    fn a_raw_secret_with_punctuation_on_every_line_streamed_under_a_deep_indent_shows_none_of_it() {
        let secret: String = (0..4032).map(|at| if at % 64 == 31 { ':' } else { char::from(b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789"[(at * 7 + at / 13) % 62]) }).collect();
        let lines: Vec<&str> = secret.as_bytes().chunks(64).map(|part| std::str::from_utf8(part).unwrap()).collect();
        assert!(lines.iter().all(|line| line.contains(':')), "the control failed: a line of the secret is all base64 alphabet");
        let output = format!("config:\n{}\ndone\n", lines.iter().map(|line| format!("{}{line}", " ".repeat(40))).collect::<Vec<_>>().join("\n"));
        assert_eq!(Redactor::new().redact(&output).0, output, "the control failed: a shape rule masks the token without it being configured");
        let redactor = Redactor::new().with_known("secrets.probe", secret.clone());
        let mut left = Vec::new();
        for piece in [7, 65, 500, output.len()] {
            let mut stream = Streamed::for_redactor(&redactor);
            let mut shown = String::new();
            for chunk in output.as_bytes().chunks(piece) {
                shown.push_str(&stream.release_words(std::str::from_utf8(chunk).unwrap()));
            }
            shown.push_str(&stream.the_rest());
            assert!(shown.starts_with("config:\n") && shown.contains("[REDACTED:secrets.probe]") && shown.ends_with("\ndone\n"), "the control failed: the stream at pieces of {piece} did not finish with the secret masked: {shown}");
            left.extend(lines.iter().flat_map(|line| (0..=line.len() - 20).map(move |at| line[at..at + 20].to_string())).filter(|window| shown.contains(window.as_str())).map(|window| format!("pieces of {piece}: {window}")));
        }
        assert!(left.is_empty(), "a configured raw token with a colon on every line, wrapped under a 40-space indent, was released in part while it streamed: {:?}", left.iter().take(4).collect::<Vec<_>>());
    }

    #[test]
    fn a_short_reply_streams_while_a_short_secret_is_configured() {
        let redactor = Redactor::new().with_known("known", "abcdefghijklmno-secret-value");
        let reply = "Hello there, ordinary words and more words. Another plain sentence follows here and ends.";
        let mut stream = Streamed::for_redactor(&redactor);
        let before_the_end: String = reply.as_bytes().chunks(8).map(|chunk| stream.release_words(std::str::from_utf8(chunk).unwrap())).collect();
        let rest = stream.the_rest();
        assert_eq!(format!("{before_the_end}{rest}"), reply, "the control failed: an ordinary reply was changed");
        assert!(before_the_end.contains("Hello there, ordinary words"), "a short configured secret held a short ordinary reply back until the stream ended: {} bytes shown before the end, {} held", before_the_end.len(), rest.len());
    }

    #[test]
    fn a_short_secret_one_character_a_line_under_an_indent_a_marker_or_a_number_streams_none_of_it() {
        let mut left = Vec::new();
        for secret in ["Tr0ub4dor&3x", "k9#Qz!2m"] {
            let redactor = Redactor::new().with_known("secrets.probe", secret);
            for shape in ["    ", "        ", "cat -n", "grep -n", "> ", "- ", "  > > "] {
                let lines: String = secret.chars().enumerate().map(|(at, letter)| match shape {
                    "cat -n" => format!("{:>6}\t{letter}\n", at + 1),
                    "grep -n" => format!("{}:{letter}\n", at + 1),
                    marker => format!("{marker}{letter}\n"),
                }).collect();
                let text = format!("x\n{lines}y\n");
                let whole = redactor.redact(&text).0;
                assert!(whole.starts_with("x\n") && whole.ends_with("\ny\n") && whole.contains("[REDACTED:secrets.probe]") && !whole.contains(&secret[..2]), "the control failed: {secret:?} one character a line as {shape:?} is not masked whole: {whole:?}");
                for piece in [1, 7, text.len()] {
                    let mut stream = Streamed::for_redactor(&redactor);
                    let mut shown: String = text.as_bytes().chunks(piece).map(|chunk| stream.release_words(std::str::from_utf8(chunk).unwrap())).collect();
                    shown.push_str(&stream.the_rest());
                    if shown != whole { left.push(format!("{secret} as {shape:?} in pieces of {piece}: {shown:?}")); }
                }
            }
        }
        assert!(left.is_empty(), "a short secret printed one character a line was released in part while it streamed: {:?}", left.iter().take(4).collect::<Vec<_>>());
    }

    #[test]
    fn a_short_secret_parted_by_bare_carriage_returns_streams_none_of_it() {
        let mut left = Vec::new();
        for secret in ["Tr0ub4dor&3x", "k9#Qz!2m", "abcdefghijklmno-secret-value"] {
            let redactor = Redactor::new().with_known("secrets.probe", secret);
            let text = format!("Intro:\n{}\nok words\n", secret.chars().map(String::from).collect::<Vec<_>>().join("\r"));
            let whole = redactor.redact(&text).0;
            let letters: String = whole.replace("[REDACTED:secrets.probe]", "").chars().filter(|letter| !matches!(letter, '\r' | '\n')).collect();
            assert!(whole.starts_with("Intro:\n") && whole.ends_with("\nok words\n") && whole.contains("[REDACTED:secrets.probe]") && secret.as_bytes().windows(3).all(|run| !letters.contains(std::str::from_utf8(run).unwrap())), "the control failed: {secret:?} parted by bare carriage returns is not masked whole: {whole:?}");
            assert!(redactor.survives(&text).is_some(), "the check that a written line holds no secret missed {secret:?} parted by bare carriage returns");
            for piece in [1, 3, 7] {
                let mut stream = Streamed::for_redactor(&redactor);
                let mut shown: String = text.as_bytes().chunks(piece).map(|chunk| stream.release_words(std::str::from_utf8(chunk).unwrap())).collect();
                shown.push_str(&stream.the_rest());
                if shown != whole { left.push(format!("{secret} in pieces of {piece}: {shown:?}")); }
            }
        }
        assert!(left.is_empty(), "a short secret parted by bare carriage returns was released in part while it streamed: {left:?}");
        let redactor = Redactor::new().with_known("secrets.probe", "Tr0ub4dor&3x");
        let once = "Hello\nTr0ub\r4dor&3x done\n";
        let masked = redactor.redact(once).0;
        assert!(masked.contains("[REDACTED:secrets.probe]") && !masked.contains("Tr0ub") && !masked.contains("4dor") && masked.ends_with(" done\n"), "a secret parted by one bare carriage return was shown: {masked:?}");
    }

    #[test]
    fn a_line_that_ends_the_way_a_short_secret_begins_does_not_stall_the_next_line() {
        let redactor = Redactor::new().with_known("secrets.probe", "ed4X9qLm2@Zp");
        let paragraph: String = (0..40).map(|at| format!("Sentence {at} goes on in plain words. ")).collect();
        for between in ["\n", "\n\n", "\r\n", "\r\n\r\n"] {
            let reply = format!("Here is what changed{between}{paragraph}\n");
            let mut stream = Streamed::for_redactor(&redactor);
            let mut widest = 0;
            let mut shown = String::new();
            for chunk in reply.as_bytes().chunks(8) {
                shown.push_str(&stream.release_words(std::str::from_utf8(chunk).unwrap()));
                widest = widest.max(stream.line.len());
            }
            shown.push_str(&stream.the_rest());
            assert_eq!(shown, reply, "the control failed: an ordinary reply was changed");
            assert!(widest < 300, "a line ending in the first characters of a short secret held the next line back after {between:?}: {widest} bytes held at once");
        }
    }

    #[test]
    fn a_stream_that_ends_inside_a_short_secret_parted_by_bare_carriage_returns_shows_none_of_it() {
        let secret = "Tr0ub4dor&3x";
        let redactor = Redactor::new().with_known("secrets.probe", secret);
        let text = format!("Hello words.\n{}", secret.chars().take(9).map(String::from).collect::<Vec<_>>().join("\r"));
        let through = |redactor: &Redactor, piece: usize| {
            let mut stream = Streamed::for_redactor(redactor);
            let mut shown: String = text.as_bytes().chunks(piece).map(|chunk| stream.release_words(std::str::from_utf8(chunk).unwrap())).collect();
            shown.push_str(&stream.the_rest());
            shown
        };
        let control = through(&Redactor::new(), 1);
        assert_eq!(control, text, "the control failed: the text changed with no secret configured");
        let mut left = Vec::new();
        for piece in [1, 7, 40] {
            let shown = through(&redactor, piece);
            let letters: String = shown.chars().filter(|letter| !matches!(letter, '\r' | '\n')).collect();
            if !shown.starts_with("Hello words.\n") || secret.as_bytes().windows(3).any(|run| letters.contains(std::str::from_utf8(run).unwrap())) { left.push(format!("pieces of {piece}: {shown:?}")); }
        }
        assert!(left.is_empty(), "a stream cut short inside a short secret parted by bare carriage returns showed part of it: {left:?}");
    }

    #[test]
    fn a_secret_wrapped_behind_a_marker_or_an_indent_is_masked_with_its_own_digits_and_spaces() {
        for (secret, printed, pieces) in [
            ("4111 1111 1111 1111", "card:\n> 4111 \n> 1111 1111 \n> 1111\nend\n", vec!["4111", "1111"]),
            ("4111 1111 1111 1111", "card:\n- 4111 1111\n- 1111 1111\nend\n", vec!["4111", "1111"]),
            ("admin123:hunter2zebra", "login:\n  admin\n  123:hunter2zebra\nend\n", vec!["admin", "123:", "hunter2"]),
            ("abcd efgh ijkl mnop", "codes:\n  abcd efgh\n  ijkl mnop\nend\n", vec!["abcd", "efgh", "ijkl", "mnop"]),
        ] {
            let redactor = Redactor::new().with_known("secrets.probe", secret);
            assert_eq!(Redactor::new().redact(printed).0, printed, "the control failed: {printed:?} is masked with no secret configured");
            let mut said = vec![(redactor.redact(printed).0, "redact".to_string()), (Streamed::for_redactor(&redactor).redact_complete(printed), "the stream's last check".to_string())];
            for piece in [1, 7, printed.len()] {
                let mut stream = Streamed::for_redactor(&redactor);
                let mut shown: String = printed.as_bytes().chunks(piece).map(|chunk| stream.release_words(std::str::from_utf8(chunk).unwrap())).collect();
                shown.push_str(&stream.the_rest());
                said.push((shown, format!("the stream in pieces of {piece}")));
            }
            for (shown, through) in said {
                assert!(shown.contains("[REDACTED:secrets.probe]") && shown.ends_with("\nend\n") && shown.matches('\n').count() == printed.matches('\n').count(), "{through}: {secret:?} printed as {printed:?} lost its lines or was not masked: {shown:?}");
                assert!(pieces.iter().all(|piece| !shown.contains(piece)), "{through}: part of {secret:?} printed as {printed:?} was shown: {shown:?}");
            }
            assert!(redactor.survives(printed).is_some(), "the check that a written line holds no secret missed {secret:?} printed as {printed:?}");
        }
        let redactor = Redactor::new().with_known("secrets.probe", "4111 1111 1111 1111");
        let ordinary = "list:\n- 4111 1111\n- 2222 2222\n> 1111 3333\nend\n";
        assert_eq!(redactor.redact(ordinary).0, ordinary, "a list whose lines only share digit groups with the secret was masked");
    }

    #[test]
    fn another_secrets_indented_lines_do_not_hold_back_a_long_secret_to_the_end() {
        let token = a_long_alphanumeric_key(300);
        let redactor = Redactor::new().with_known("secrets.key", a_long_alphanumeric_key(4000).to_lowercase()).with_known("secrets.token", token.clone());
        let lines: Vec<&str> = token.as_bytes().chunks(64).map(|part| std::str::from_utf8(part).unwrap()).collect();
        let prose: String = (0..400).map(|at| format!("Sentence {at} of the reply goes on in plain words.\n")).collect();
        let reply = format!("The token is:\n{}\n{prose}", lines.iter().map(|line| format!("{}{line}", " ".repeat(40))).collect::<Vec<_>>().join("\n"));
        let mut stream = Streamed::for_redactor(&redactor);
        let mut before_the_end = String::new();
        for chunk in reply.as_bytes().chunks(16) {
            before_the_end.push_str(&stream.release_words(std::str::from_utf8(chunk).unwrap()));
        }
        let shown = format!("{before_the_end}{}", stream.the_rest());
        assert!(shown.contains("[REDACTED:secrets.token]") && lines.iter().all(|line| !shown.contains(line)) && shown.ends_with("Sentence 399 of the reply goes on in plain words.\n"), "the control failed: the indented token was not masked: {shown}");
        assert!(before_the_end.contains("Sentence 200 "), "a short secret's indented lines raised the hold-back of an unrelated long secret and held the reply to the end: {} bytes shown before the end", before_the_end.len());
    }

    #[test]
    fn a_cut_off_reply_masks_an_overlapping_card_without_keeping_its_digit_groups() {
        let text = "card:\n> 4111 \n> 1111 1111 \n> 1111 qwertyuiop\n> 2. as";
        let only_card = Redactor::new().with_known("secrets.card", "4111 1111 1111 1111 qwer");
        let mut stream = Streamed::for_redactor(&only_card);
        let mut shown = stream.release_words(text);
        shown.push_str(&stream.the_rest());
        assert!(shown.contains("[REDACTED:secrets.card]") && !shown.contains("1111"), "the control failed: the card alone is not masked digit for digit: {shown:?}");
        let mut left = Vec::new();
        for piece in [1, 5, text.len()] {
            let redactor = Redactor::new().with_known("secrets.card", "4111 1111 1111 1111 qwer").with_known("secrets.token", "qwertyuiopasdfghjkl");
            let mut stream = Streamed::for_redactor(&redactor);
            let mut shown: String = text.as_bytes().chunks(piece).map(|chunk| stream.release_words(std::str::from_utf8(chunk).unwrap())).collect();
            shown.push_str(&stream.the_rest());
            if shown.contains("1111") || shown.contains("qwerty") || !shown.starts_with("card:\n") { left.push(format!("pieces of {piece}: {shown:?}")); }
        }
        assert!(left.is_empty(), "a reply cut off inside one value showed the digit groups of a card it overlaps: {left:?}");
    }

    #[test]
    fn a_value_that_begins_at_a_continued_lines_opening_shows_none_of_it() {
        let text = "x\nabcdefgh\n7:12345678zzz\ny\n";
        let only = Redactor::new().with_known("secrets.second", "7:12345678zzz");
        assert_eq!(only.redact(text).0, "x\nabcdefgh\n[REDACTED:secrets.second]\ny\n", "the control failed: the second value alone is not masked whole");
        let mut left = Vec::new();
        for reverse in [false, true] {
            let redactor = if reverse { Redactor::new().with_known("secrets.second", "7:12345678zzz").with_known("secrets.first", "abcdefgh12345678") } else { Redactor::new().with_known("secrets.first", "abcdefgh12345678").with_known("secrets.second", "7:12345678zzz") };
            let mut stream = Streamed::for_redactor(&redactor);
            let mut streamed = stream.release_words(text);
            streamed.push_str(&stream.the_rest());
            for (shown, through) in [(redactor.redact(text).0, "redact"), (Streamed::for_redactor(&redactor).redact_complete(text), "the stream's last check"), (streamed, "the stream")] {
                if shown.contains("7:") || shown.contains("zzz") || shown.contains("abcdefgh") || !shown.starts_with("x\n") || !shown.ends_with("\ny\n") { left.push(format!("{through}, order {reverse}: {shown:?}")); }
            }
        }
        assert!(left.is_empty(), "the opening of a continued line that is part of a configured value was kept as a marker: {left:?}");
    }

    #[test]
    fn a_secret_printed_by_python_go_or_bash_quoting_is_masked() {
        for (secret, printed, through) in [
            ("pässwörd-Ünïcode-42-𝄞x", "p\\u00e4ssw\\u00f6rd-\\u00dcn\\u00efcode-42-\\ud834\\udd1ex", "Python json.dumps"),
            ("tok<en>&amp-secret-99", "tok\\u003cen\\u003e\\u0026amp-secret-99", "Go encoding/json"),
            ("it's-a-secret-value-77", "'it'\"'\"'s-a-secret-value-77'", "Python shlex.quote"),
            ("it's-a-secret-value-77", "it\\'s-a-secret-value-77", "bash printf %q"),
            ("sp ace$var\"q`b|c;d-secret", "sp\\ ace\\$var\\\"q\\`b\\|c\\;d-secret", "bash printf %q"),
        ] {
            let redactor = Redactor::new().with_known("secrets.probe", secret);
            let text = format!("the value is {printed} and that is all\n");
            assert_eq!(Redactor::new().redact(&text).0, text, "the control failed: {through} output is masked with no secret configured");
            let shown = redactor.redact(&text).0;
            assert!(shown.contains("[REDACTED:secrets.probe]") && shown.starts_with("the value is ") && shown.ends_with(" and that is all\n"), "a configured secret printed by {through} was shown: {shown:?}");
            assert_eq!(Streamed::for_redactor(&redactor).redact_complete(&text), shown, "the stream's last check and the whole text disagree for {through}");
            assert!(redactor.survives(&text).is_some(), "the check that a written line holds no secret missed {through} output");
        }
    }

    #[test]
    fn unicode_quote_and_slash_spellings_mask_configured_values_in_every_reader() {
        let secret = r#"opaque"quoted/credential"/tail-42"#;
        let spellings = [
            r#"opaque\u0022quoted/credential\u0022/tail-42"#,
            r#"opaque\"quoted\u002fcredential\"\u002ftail-42"#,
            r#"opaque\u0022quoted\u002fcredential\u0022\u002ftail-42"#,
            r#"opaque\u0022quoted\u002Fcredential\u0022\u002Ftail-42"#,
            r#"opaque\u0022quoted\/credential\u0022\/tail-42"#,
        ];
        let redactor = Redactor::new().with_known("secrets.probe", secret);
        for printed in spellings {
            let text = format!("before {printed} after\n");
            assert_eq!(Redactor::new().redact(&text).0, text);
            let expected = "before [REDACTED:secrets.probe] after\n";
            assert_eq!(redactor.redact(&text).0, expected, "{printed:?}");
            assert_eq!(Streamed::for_redactor(&redactor).redact_complete(&text), expected);
            for width in [1, 7, text.len()] {
                let mut stream = Streamed::for_redactor(&redactor);
                let mut shown: String = text.as_bytes().chunks(width).map(|part| stream.release_words(std::str::from_utf8(part).unwrap())).collect();
                shown.push_str(&stream.the_rest());
                assert_eq!(shown, expected, "{printed:?} in pieces of {width}");
            }
            assert!(redactor.survives(&text).is_some());
            assert_eq!(redactor.locate(&text).unwrap().1, "before ".len() + 1);
            assert!(!redactor.each_found(&text).is_empty());
        }
        let canonical = format!("before {} after\n", json_string_inner(secret));
        assert_eq!(redactor.redact(&canonical).0, "before [REDACTED:secrets.probe] after\n");
        let unrelated = r#"before opaque\u0022other\u002fcredential after"#;
        assert_eq!(redactor.redact(unrelated).0, unrelated);
    }

    #[test]
    fn unicode_punctuation_forms_preserve_project_allowance_and_configured_privacy() {
        let secret = r#"opaque"quoted/credential"/tail-42"#;
        let printed = r#"opaque\u0022quoted\u002fcredential\u0022\u002ftail-42"#;
        let text = format!("before {printed} after\n");
        let project = Redactor::new().with_known("project_credential", secret).with_allow(secret);
        assert_eq!(project.redact(&text).0, text);
        assert!(project.survives(&text).is_none());
        assert!(project.locate(&text).is_none());
        assert!(project.each_found(&text).is_empty());
        let configured = project.with_known("secrets.probe", secret);
        assert_eq!(configured.redact(&text).0, "before [REDACTED:secrets.probe] after\n");
        assert!(configured.survives(&text).is_some());
        let literal = r#"opaque\u0022quoted\u002fcredential\u0022\u002ftail-42"#;
        let separate = Redactor::new().with_known("secrets.literal", literal);
        assert_eq!(separate.redact(secret).0, secret);
    }

    #[test]
    fn unicode_punctuation_forms_compose_with_python_and_html_json_escaping() {
        for (secret, printed) in [
            ("opaque\"päss/credential-42", r#"opaque\u0022p\u00e4ss\u002fcredential-42"#),
            ("opaque\"<value>/credential-42", r#"opaque\u0022\u003cvalue\u003e\u002fcredential-42"#),
            (r#"opaque\"quoted/credential-42"#, r#"opaque\\\u0022quoted\u002fcredential-42"#),
        ] {
            let redactor = Redactor::new().with_known("secrets.probe", secret);
            let text = format!("before {printed} after\n");
            assert_eq!(Redactor::new().redact(&text).0, text);
            assert_eq!(redactor.redact(&text).0, "before [REDACTED:secrets.probe] after\n");
            assert_eq!(Streamed::for_redactor(&redactor).redact_complete(&text), "before [REDACTED:secrets.probe] after\n");
        }
    }

    #[test]
    fn unicode_punctuation_allowance_cannot_alias_a_different_configured_origin() {
        let raw = r#"opaque"quoted/credential"/tail-42"#;
        let escaped = r#"opaque\u0022quoted\u002fcredential\u0022\u002ftail-42"#;
        for (project_value, configured_value) in [(escaped, raw), (raw, escaped)] {
            let project = Redactor::new().with_known("project_credential", project_value);
            let configured = Redactor::new().with_known("secrets.probe", configured_value);
            for merged in [project.clone().with_known_from(&configured), configured.with_known_from(&project)] {
                let redactor = merged.with_allow(project_value);
                for printed in [configured_value, escaped] {
                    let text = format!("before {printed} after\n");
                    assert_eq!(redactor.redact(&text).0, "before [REDACTED:secrets.probe] after\n");
                    assert_eq!(Streamed::for_redactor(&redactor).redact_complete(&text), "before [REDACTED:secrets.probe] after\n");
                    assert!(redactor.survives(&text).is_some());
                    assert!(!redactor.each_found(&text).is_empty());
                }
            }
        }
    }

    #[test]
    fn a_pattern_token_that_overlaps_a_configured_value_is_masked_whole() {
        let text = "the header is Bearer abcdefghijklmnopqrsUVWXYZ0123456789 and more\n";
        assert_eq!(Redactor::new().redact(text).0, "the header is [REDACTED:bearer_token] and more\n", "the control failed: the bearer pattern alone does not mask the token whole");
        let redactor = Redactor::new().with_known("secrets.tail", "UVWXYZ0123456789");
        let mut stream = Streamed::for_redactor(&redactor);
        let mut streamed = stream.release_words(text);
        streamed.push_str(&stream.the_rest());
        for (shown, through) in [(redactor.redact(text).0, "redact"), (Streamed::for_redactor(&redactor).redact_complete(text), "the stream's last check"), (streamed, "the stream")] {
            assert!(!shown.contains("abcdefghijklmnopqrs") && !shown.contains("UVWXYZ") && shown.starts_with("the header is ") && shown.ends_with(" and more\n"), "{through}: masking the configured tail first left the rest of the bearer token shown: {shown:?}");
        }
        let key = ["sk", "ant", "api03", "abcdefghijklmnopqrstuvwxyz0123456789"].join("-");
        let configured = Redactor::new().with_known("secrets.key", &key);
        let (shown, report) = configured.redact(&format!("key {key} end"));
        assert_eq!((shown.as_str(), report.count), ("key [REDACTED:secrets.key] end", 1), "the control failed: a configured key that a vendor pattern also matches is reported differently");
    }

    #[test]
    fn a_pattern_token_around_a_configured_value_is_masked_by_one_placeholder() {
        let redactor = Redactor::new().with_known("secrets.tail", "UVWXYZ0123456789");
        for text in ["the header is Bearer abcdefghijklmnopqrsUVWXYZ0123456789 and more\n", "the header is Bearer UVWXYZ0123456789abcdefghijklmnopqrs and more\n", "the header is Bearer abcdefghiUVWXYZ0123456789jklmnopqrs and more\n"] {
            assert_eq!(redactor.redact(text).0, "the header is Bearer [REDACTED:secrets.tail] and more\n", "a token around a configured value was masked in pieces: {text:?}");
        }
    }

    #[test]
    fn a_deeply_indented_ordinary_line_does_not_hold_back_the_rest_of_a_stream() {
        let redactor = Redactor::new().with_known("secrets.probe", a_long_alphanumeric_key(4000));
        let prose: String = (0..400).map(|at| format!("Sentence {at} of the reply goes on in plain words.\n")).collect();
        let reply = format!("Here is the table:\n{}an aligned cell of ordinary text\n{prose}", " ".repeat(40));
        let mut stream = Streamed::for_redactor(&redactor);
        let mut before_the_end = String::new();
        for chunk in reply.as_bytes().chunks(16) {
            before_the_end.push_str(&stream.release_words(std::str::from_utf8(chunk).unwrap()));
        }
        let rest = stream.the_rest();
        assert!(before_the_end.contains("an aligned cell of ordinary text") && before_the_end.contains("Sentence 200 "), "one line indented 40 spaces held back the rest of the reply until the stream ended: {} bytes shown before the end, {} held", before_the_end.len(), rest.len());
        assert_eq!(format!("{before_the_end}{rest}"), reply, "the control failed: an ordinary reply was changed");
        for (indent, word) in [(40, "aligned"), (55, "return"), (48, "pass"), (44, "https://downloads.example.org/releases/stable/archive-of-the-project-sources.tar.gz")] {
            let reply = format!("Here is the code:\n{}{word}\n{prose}", " ".repeat(indent));
            let mut stream = Streamed::for_redactor(&redactor);
            let mut before_the_end = String::new();
            for chunk in reply.as_bytes().chunks(16) {
                before_the_end.push_str(&stream.release_words(std::str::from_utf8(chunk).unwrap()));
            }
            let rest = stream.the_rest();
            assert!(before_the_end.contains(&format!("{word}\n")) && before_the_end.contains("Sentence 200 "), "one word indented {indent} spaces held back the rest of the reply until the stream ended: {} bytes shown before the end, {} held", before_the_end.len(), rest.len());
            assert_eq!(format!("{before_the_end}{rest}"), reply, "the control failed: an ordinary reply with one indented word was changed");
        }
    }

    #[test]
    fn a_short_secret_folded_across_lines_is_still_masked() {
        let secret = "Tr0ub4dor&3x";
        let redactor = Redactor::new().with_known("secrets.probe", secret);
        assert_eq!(redactor.redact(&format!("the password is {secret} here\n")).0, "the password is [REDACTED:secrets.probe] here\n", "the control failed: the password printed whole is not masked");
        for width in [6, 1] {
            let folded: String = secret.as_bytes().chunks(width).map(|piece| format!("{}\n", std::str::from_utf8(piece).unwrap())).collect();
            let text = format!("the password is\n{folded}and that is all\n");
            let expected = format!("the password is\n{}and that is all\n", "[REDACTED:secrets.probe]\n".repeat(secret.len().div_ceil(width)));
            let mut said = vec![(redactor.redact(&text).0, "redact".to_string()), (Streamed::for_redactor(&redactor).redact_complete(&text), "the stream's last check".to_string())];
            for piece in [1, 5, text.len()] {
                let mut stream = Streamed::for_redactor(&redactor);
                let mut shown: String = text.as_bytes().chunks(piece).map(|chunk| stream.release_words(std::str::from_utf8(chunk).unwrap())).collect();
                shown.push_str(&stream.the_rest());
                said.push((shown, format!("the stream in pieces of {piece}")));
            }
            for (shown, through) in said {
                assert_eq!(shown, expected, "{through}: a 12-character password printed by `fold -w{width}` was shown");
            }
            assert!(redactor.survives(&text).is_some(), "the check that a written line holds no secret missed the password printed by `fold -w{width}`");
        }
        for marker in ["-", ">", "*", "1."] {
            for width in [1, 2, 3] {
                let mut deltas = vec!["the password is\n".to_string()];
                for piece in secret.as_bytes().chunks(width) {
                    deltas.extend([marker.to_string(), format!(" {}", std::str::from_utf8(piece).unwrap()), "\n".to_string()]);
                }
                deltas.push("and that is all\n".to_string());
                let text = deltas.concat();
                let whole = redactor.redact(&text).0;
                assert!(!whole.contains(&secret[..3]) && whole.ends_with("and that is all\n"), "the control failed: the password behind {marker:?} at {width} a line is not masked whole: {whole:?}");
                let mut stream = Streamed::for_redactor(&redactor);
                let mut shown: String = deltas.iter().map(|delta| stream.release_words(delta)).collect();
                shown.push_str(&stream.the_rest());
                assert_eq!(shown, whole, "the password behind {marker:?} at {width} characters a line was released in part when a delta ended on the bare marker");
            }
        }
    }

    #[test]
    fn the_checks_that_only_read_find_a_secret_the_output_masks_across_lines() {
        use base64::Engine;
        let secret = a_long_alphanumeric_key(1704);
        let redactor = Redactor::new().with_known("secrets.probe", secret.clone());
        let wrapped_base64 = wrapped(&base64::engine::general_purpose::STANDARD.encode(&secret), 76).join("\n");
        let split_raw = format!("{}\n{}", &secret[..900], &secret[900..]);
        for (shape, printed) in [("wrapped base64", wrapped_base64), ("the raw value split across two lines", split_raw)] {
            let text = format!("the file now holds\n{printed}\nand nothing else");
            assert!(redactor.redact(&text).0.contains("[REDACTED:secrets.probe]") && !redactor.redact(&text).0.contains(&printed), "the control failed: the output does not mask {shape}, so the checks below are compared with nothing");
            assert_eq!(redactor.survives(&text), Some("known secret `secrets.probe`".to_string()), "{shape}: the output masks it, and the check that a written line holds no secret says it holds none");
            assert!(redactor.locate(&text).is_some_and(|(_, column)| column == "the file now holds\n".len() + 1), "{shape}: the secret is not located where it starts: {:?}", redactor.locate(&text));
            assert!(redactor.each_found(&text).iter().any(|(kind, _)| kind == "known secret `secrets.probe`"), "{shape}: a patch that writes it is not asked about, though the output masks it");
        }
        let ordinary = format!("the file now holds\n{}\nand nothing else", wrapped(&base64::engine::general_purpose::STANDARD.encode(a_long_alphanumeric_key(1704).to_lowercase()), 76).join("\n"));
        assert_eq!(redactor.survives(&ordinary), None, "another text's encoding was taken for the secret");
        assert!(redactor.each_found(&ordinary).is_empty(), "another text's encoding was asked about");
    }

    #[test]
    fn a_stream_that_ends_partway_through_a_long_wrapped_secret_shows_none_of_it() {
        use base64::Engine;
        let mut left = Vec::new();
        for (length, cut, ending, piece) in [(1704, 0.6, "\n", 7), (1704, 0.6, "", 500), (4000, 0.35, "\n", 65), (4000, 0.9, "", 7)] {
            let secret = a_long_alphanumeric_key(length);
            let redactor = Redactor::new().with_known("secrets.probe", secret.clone());
            let encoded = base64::engine::general_purpose::STANDARD.encode(&secret);
            let printed: String = encoded.chars().take((encoded.len() as f64 * cut) as usize).collect();
            let lines = wrapped(&printed, 64);
            assert!(lines.len() > 1 && lines.last().is_some_and(|last| last.len() < 64), "the control failed: the cut at {cut} does not end partway through a line");
            let output = format!("the encoded token follows\n{}{ending}", lines.join("\n"));
            let mut stream = Streamed::for_redactor(&redactor);
            let mut shown = String::new();
            for chunk in output.as_bytes().chunks(piece) {
                shown.push_str(&stream.release_words(std::str::from_utf8(chunk).unwrap()));
            }
            shown.push_str(&stream.the_rest());
            assert!(shown.starts_with("the encoded token follows\n") && shown.contains("[REDACTED:secrets.probe]"), "the control failed: the stream did not keep its own words and mask the secret: {shown}");
            left.extend(lines.iter().filter(|line| line.len() >= 20).flat_map(|line| (0..=line.len() - 20).map(move |at| line[at..at + 20].to_string())).filter(|window| shown.contains(window.as_str())).map(|window| format!("{length} bytes cut at {cut}: {window}")));
        }
        assert!(left.is_empty(), "a stream that ended partway through `openssl base64` of a configured key showed these pieces of it: {:?}", left.iter().take(6).collect::<Vec<_>>());
        let redactor = Redactor::new().with_known("secrets.probe", a_long_alphanumeric_key(1704));
        let mut stream = Streamed::for_redactor(&redactor);
        let mut shown = stream.release_words("the build finished\nall checks passed\nQUJD");
        shown.push_str(&stream.the_rest());
        assert_eq!(shown, "the build finished\nall checks passed\nQUJD", "a stream with no secret in it was changed at its end");
    }

    #[test]
    fn text_that_only_looks_escaped_is_not_masked() {
        let redactor = Redactor::new().with_known("secrets.probe", "quote\"inside-secret-value");
        for ordinary in ["{\"b\":\"quote inside a value\"}", "it'\\''s fine", "a\\\"b"] {
            assert_eq!(redactor.redact(ordinary).0, ordinary, "ordinary text was redacted: {ordinary}");
        }
        let forms = known_forms("plain-secret-value-xyz");
        assert!(forms[5..].iter().all(|form| form != "plain-secret-value-xyz" && !form.contains('\\') && !form.contains('\'')), "a secret with nothing to escape gained escaped copies of itself: {forms:?}");
    }
}
#[cfg(test)]
mod known_value_overlap_controls {
    use super::*;
    use base64::Engine;

    fn streamed(redactor: &Redactor, text: &str, chunk: usize) -> String {
        let mut stream = Streamed::for_redactor(redactor);
        let mut shown = String::new();
        for part in text.as_bytes().chunks(chunk) {
            shown.push_str(&stream.release_words(std::str::from_utf8(part).unwrap()));
        }
        shown.push_str(&stream.the_rest());
        shown
    }

    fn outputs(redactor: &Redactor, text: &str) -> Vec<String> {
        let mut shown = vec![redactor.redact(text).0, Streamed::for_redactor(redactor).redact_complete(text)];
        for chunk in [1, 17, 65] { shown.push(streamed(redactor, text, chunk)); }
        shown
    }

    fn both(outer: &str, inner: &str, reverse: bool) -> Redactor {
        if reverse {
            Redactor::new().with_known("secrets.inner", inner).with_known("secrets.outer", outer)
        } else {
            Redactor::new().with_known("secrets.outer", outer).with_known("secrets.inner", inner)
        }
    }

    fn whole_controls(outer: &str, inner: &str, case: usize, failures: &mut Vec<(usize, bool, usize, String)>) {
        let input = format!("outside-before\n{outer}\noutside-after");
        let expected = "outside-before\n[REDACTED:secrets.outer]\noutside-after";
        assert_eq!(Redactor::new().redact(&input).0, input, "the ordinary control was caught at {case}");
        for shown in outputs(&Redactor::new().with_known("secrets.outer", outer), &input) {
            assert_eq!(shown, expected, "the outer-only whole-value control failed at {case}");
        }
        let public = Redactor::new().with_known("project_credential", outer).with_known("project_credential", inner).with_allow(outer).with_allow(inner);
        for shown in outputs(&public, &input) { assert_eq!(shown, input, "the public whole-value control changed at {case}"); }
        for reverse in [false, true] {
            let redactor = both(outer, inner, reverse);
            for (route, shown) in outputs(&redactor, &input).into_iter().enumerate() {
                if shown != expected { failures.push((case, reverse, route, shown)); }
            }
        }
    }

    #[test]
    fn two_values_that_overlap_on_one_line_show_neither() {
        let text = "the pair is alpha-secret-12-beta-secret-value here";
        let mut failures = Vec::new();
        for reverse in [false, true] {
            let redactor = both("12-beta-secret-value", "alpha-secret-12", reverse);
            assert_eq!(Redactor::new().with_known("secrets.outer", "12-beta-secret-value").redact("x 12-beta-secret-value y").0, "x [REDACTED:secrets.outer] y", "the control failed: one value alone is not masked");
            for (route, shown) in outputs(&redactor, text).into_iter().enumerate() {
                if shown.contains("alpha") || shown.contains("beta") || !shown.ends_with(" here") { failures.push((reverse, route, shown)); }
            }
        }
        assert!(failures.is_empty(), "masking one value left part of the value it overlaps: {failures:?}");
    }

    #[test]
    fn a_stream_holds_back_two_overlapping_values_together() {
        let text = format!("the pair is alpha melon 12 beta grape vine{} follows here\n", " and then ordinary words".repeat(8));
        let text = text.as_str();
        assert!(streamed(&Redactor::new().with_known("secrets.outer", "12 beta grape vine"), text, 1).contains("alpha melon"), "the control failed: the first value is masked without being configured");
        let mut failures = Vec::new();
        for reverse in [false, true] {
            let redactor = both("12 beta grape vine", "alpha melon 12", reverse);
            for chunk in [1, 3, 5] {
                let shown = streamed(&redactor, text, chunk);
                if shown.contains("alpha") || shown.contains("beta") || !shown.ends_with("follows here\n") { failures.push((reverse, chunk, shown)); }
            }
        }
        assert!(failures.is_empty(), "the stream released the start of one value while holding back the value it overlaps: {failures:?}");
    }

    #[test]
    fn a_reply_that_ends_inside_one_value_shows_none_of_a_value_it_overlaps() {
        let mut failures = Vec::new();
        for text in ["the pair is alpha melon 12 beta gr", "the pair is alpha melon 12 beta \ngr"] {
            let only = streamed(&Redactor::new().with_known("secrets.outer", "12 beta grape vine"), text, 1);
            assert!(only.contains("alpha melon ") && !only.contains("beta"), "the control failed: with only the cut-off value configured, the words before it were not kept or the value was shown: {only:?}");
            for reverse in [false, true] {
                for chunk in [1, 3, 5] {
                    let shown = streamed(&both("12 beta grape vine", "alpha melon 12", reverse), text, chunk);
                    if shown.contains("alpha") || shown.contains("melon") || shown.contains("beta") || !shown.starts_with("the pair is ") { failures.push((text, reverse, chunk, shown)); }
                }
            }
        }
        assert!(failures.is_empty(), "a reply cut off inside one configured value showed part of a whole value overlapping it: {failures:?}");
    }

    #[test]
    fn a_multiline_value_inside_a_wrapped_value_does_not_expose_the_wrapped_one() {
        let outer = "WRAPPEDouterSECRETvalueFORtheOVERLAProw";
        let printed = format!("{}\n{}", &outer[..20], &outer[20..]);
        let inner = format!("{}\n{}", &outer[12..20], &outer[20..28]);
        let input = format!("outside-before\n{printed}\noutside-after");
        for shown in outputs(&Redactor::new().with_known("secrets.outer", outer), &input) {
            assert!(!shown.contains(&outer[..12]) && !shown.contains(&outer[28..]), "the control failed: the wrapped outer value alone is not masked: {shown:?}");
        }
        let mut failures = Vec::new();
        for reverse in [false, true] {
            for (route, shown) in outputs(&both(outer, &inner, reverse), &input).into_iter().enumerate() {
                if shown.contains(&outer[..12]) || shown.contains(&outer[28..]) || !shown.starts_with("outside-before\n") || !shown.ends_with("\noutside-after") { failures.push((reverse, route, shown)); }
            }
        }
        assert!(failures.is_empty(), "a configured multi-line value inside a wrapped value left the rest of the wrapped value shown: {failures:?}");
    }

    #[test]
    fn a_wrapped_inner_value_does_not_expose_an_outer_multiline_value() {
        let inner = "wrapped-secret-value-42";
        let mut failures = Vec::new();
        let mut case = 0;
        for ending in ["\n", "\r\n", "\r"] {
            for split in [8, 11, 17] {
                let outer = format!("outer-private-before{ending}{}{ending}{}{ending}outer-private-after", &inner[..split], &inner[split..]);
                whole_controls(&outer, inner, case, &mut failures);
                case += 1;
            }
        }
        eprintln!("raw inner overlap cases={case} failures={}", failures.len());
        assert!(failures.is_empty(), "adding the wrapped inner value weakened the outer protection: {:?}", &failures[..failures.len().min(12)]);
    }

    #[test]
    fn aligned_inner_forms_do_not_expose_outer_known_values() {
        let mut failures = Vec::new();
        let mut partial_failures = Vec::new();
        let mut case = 0;
        for length in [95, 96, 97] {
            let inner: String = (0..length).map(|at| char::from(if at < 6 { b"~~~???"[at] } else { b'a' + (at % 26) as u8 })).collect();
            for prefix in [1, 2] {
                let mut bytes = vec![b'v'; prefix];
                bytes.extend_from_slice(inner.as_bytes());
                for engine in [&base64::engine::general_purpose::STANDARD, &base64::engine::general_purpose::URL_SAFE_NO_PAD] {
                    let encoded = engine.encode(&bytes);
                    let mut bodies = vec![encoded.clone()];
                    for width in [64, 76] {
                        for ending in ["\n", "\r\n"] {
                            bodies.push(encoded.as_bytes().chunks(width).map(|part| std::str::from_utf8(part).unwrap()).collect::<Vec<_>>().join(ending));
                        }
                    }
                    for body in bodies {
                        let separated = body.contains('\n');
                        let before = if separated { "outer-private-before\n" } else { "outer-private-before-" };
                        let after = if separated { "\nouter-private-after" } else { "-outer-private-after" };
                        let outer = format!("{before}{body}{after}");
                        whole_controls(&outer, &inner, case, &mut failures);
                        let partial = format!("outside-before\n{before}{body}");
                        let expected = "outside-before\n[REDACTED:secrets.outer]";
                        let only = Redactor::new().with_known("secrets.outer", &outer);
                        for chunk in [1, 17, 65] {
                            assert_eq!(streamed(&only, &partial, chunk), expected, "the outer-only partial control failed at {case}/{chunk}");
                            for reverse in [false, true] {
                                let shown = streamed(&both(&outer, &inner, reverse), &partial, chunk);
                                if shown != expected { partial_failures.push((case, reverse, chunk, shown)); }
                            }
                        }
                        case += 1;
                    }
                }
            }
        }
        eprintln!("aligned inner overlap cases={case} full_failures={} partial_failures={}", failures.len(), partial_failures.len());
        assert!(failures.is_empty() && partial_failures.is_empty(), "aligned inner masks weakened outer protection: full={:?} partial={:?}", &failures[..failures.len().min(12)], &partial_failures[..partial_failures.len().min(12)]);
    }
}
#[cfg(test)]
mod original_position_tests {
    use super::*;

    #[test]
    fn multiline_replacements_keep_positions_in_the_original_input() {
        let mut misplaced = Vec::new();
        for (name, multi, separator) in [("multiline", "αlpha\nbeta", "\n"), ("multiline", "αlpha\r\nbeta", "\r\n"), ("public\nlabel\nname", "αlpha\nbeta", "\n")] {
            let single = "opaque0position0credential0042";
            let key = "AKIAIOSFODNN7EXAMPLE";
            let redactor = Redactor::new().with_known(name, multi).with_known("single", single);
            let text = ["ordinary lead", multi, "ordinary middle", multi, "ordinary next", key, single].join(separator);
            let placeholder = format!("[REDACTED:{name}]");
            let expected = ["ordinary lead", &placeholder, "ordinary middle", &placeholder, "ordinary next", "[REDACTED:aws_key]", "[REDACTED:single]"].join(separator);
            let (out, report) = redactor.redact(&text);
            assert_eq!(out, expected, "masking output changed while measuring source positions");
            assert!(!out.contains(multi));
            assert!(!out.contains(single));
            assert!(!out.contains(key));
            assert_eq!(report.count, 4);
            let mut positions: Vec<_> = report.positions.iter().map(|position| (position.line, position.kind.as_str(), position.reference.as_deref())).collect();
            positions.sort();
            if positions != vec![(2, "known_value", Some(name)), (5, "known_value", Some(name)), (8, "aws_key", None), (9, "known_value", Some("single"))] {
                misplaced.push(format!("{name:?}/{separator:?}: {positions:?}"));
            }
        }
        assert!(misplaced.is_empty(), "positions describe mutated output instead of original input: {misplaced:?}");
    }
    struct Detectors(Option<Vec<[u8; 32]>>);
    impl Drop for Detectors {
        fn drop(&mut self) { HELD_KEYS_IN_THIS_TEST.with(|held| { held.replace(self.0.take()); }); }
    }

    #[test]
    fn multiline_held_key_replacements_keep_later_original_positions() {
        let key = [9u8; 32];
        let _detectors = Detectors(HELD_KEYS_IN_THIS_TEST.with(|held| held.replace(Some(vec![crate::projects::person::detector_of(&key)]))));
        let first = "09".repeat(16);
        let body = format!("{first}\n{first}");
        let token = "AKIAIOSFODNN7EXAMPLE";
        let text = format!("ordinary lead\n{body}\nordinary next\n{token}");
        let (out, report) = Redactor::new().redact(&text);
        assert_eq!(out, "ordinary lead\n[REDACTED:person_key]\nordinary next\n[REDACTED:aws_key]");
        assert!(!out.contains(&body));
        assert!(!out.contains(token));
        let positions: Vec<_> = report.positions.iter().map(|position| (position.line, position.kind.as_str(), position.reference.as_deref())).collect();
        assert_eq!(positions, vec![(2, "person_key", None), (5, "aws_key", None)], "held-key replacement shifted later source positions");
    }

    #[test]
    fn a_pattern_after_a_collapsed_span_keeps_its_original_line() {
        let value = "αlpha\nbeta";
        let token = "AKIAIOSFODNN7EXAMPLE";
        let mut misplaced = Vec::new();
        for name in ["multiline", "public\nlabel\nname"] {
            let text = format!("ordinary lead {value} {token}\nordinary tail");
            let (out, report) = Redactor::new().with_known(name, value).redact(&text);
            assert_eq!(out, format!("ordinary lead [REDACTED:{name}] [REDACTED:aws_key]\nordinary tail"));
            assert_eq!(report.count, 2);
            let positions: Vec<_> = report.positions.iter().map(|position| (position.line, position.kind.as_str(), position.reference.as_deref())).collect();
            if positions != vec![(1, "known_value", Some(name)), (2, "aws_key", None)] {
                misplaced.push(format!("{name:?}: {positions:?}"));
            }
        }
        assert!(misplaced.is_empty(), "a collapsed span moved a later pattern within its output line: {misplaced:?}");
    }

}

#[cfg(test)]
mod embedded_base64_tests {
    use super::*;
    use base64::Engine;

    fn chunks(text: &str, width: usize) -> String {
        text.as_bytes().chunks(width).map(|piece| std::str::from_utf8(piece).unwrap()).collect::<Vec<_>>().join("\n")
    }

    fn outputs(redactor: &Redactor, text: &str) -> Vec<String> {
        let mut outputs = vec![redactor.redact(text).0, Streamed::for_redactor(redactor).redact_complete(text)];
        for width in [1, 7, 65] {
            let mut stream = Streamed::for_redactor(redactor);
            let mut shown = String::new();
            for piece in text.as_bytes().chunks(width) { shown.push_str(&stream.release_words(std::str::from_utf8(piece).unwrap())); }
            shown.push_str(&stream.the_rest());
            outputs.push(shown);
        }
        outputs
    }

    #[test]
    fn a_known_value_encoded_inside_a_larger_base64_body_is_masked_at_every_alignment() {
        let mut missed = Vec::new();
        let mut cases = 0;
        for length in [8, 9, 10, 24, 25, 26, 95, 96, 97, 1704] {
            let secret: String = (0..length).map(|at| char::from(b"?~embedded-value-opaque-42"[at % 25])).collect();
            let redactor = Redactor::new().with_known("secrets.embedded", &secret);
            for prefix in ["", "u", "us"] {
                for engine in [&base64::engine::general_purpose::STANDARD, &base64::engine::general_purpose::URL_SAFE] {
                    for suffix in ["", ":tail"] {
                        let encoded = engine.encode(format!("{prefix}{secret}{suffix}"));
                        let interior = &encoded[(prefix.len() * 8).div_ceil(6)..((prefix.len() + secret.len()) * 8) / 6];
                        let windows: Vec<&str> = interior.as_bytes().windows(8).map(|piece| std::str::from_utf8(piece).unwrap()).collect();
                        assert!(!windows.is_empty(), "the control requires encoded interior windows");
                        let mut bodies = vec![encoded.clone(), encoded.trim_end_matches('=').to_string()];
                        if encoded.len().div_ceil(64) <= WRAPPED_LINES_KEPT_AS_FORMS { bodies.extend([chunks(&encoded, 64), chunks(&encoded, 76)]); }
                        for body in bodies {
                            let text = format!("public before\n{body}\npublic after");
                            assert_eq!(Redactor::new().redact(&text).0, text, "unconfigured encoding control changed");
                            for (route, shown) in outputs(&redactor, &text).into_iter().enumerate() {
                                let joined = shown.replace(['\n', '\r'], "");
                                if windows.iter().any(|window| joined.contains(*window)) || !shown.contains("[REDACTED:secrets.embedded]") || !shown.starts_with("public before\n") || !shown.ends_with("\npublic after") {
                                    missed.push(format!("length={length} prefix={prefix:?} suffix={suffix:?} route={route}: {shown:?}"));
                                }
                            }
                            cases += 1;
                        }
                    }
                }
            }
        }
        eprintln!("embedded encoded cases={cases} failures={}", missed.len());
        assert!(missed.is_empty(), "a configured value inside an encoded body remained visible: {:?}", missed.iter().take(12).collect::<Vec<_>>());
    }

    #[test]
    fn embedded_encoded_forms_keep_project_exceptions_and_configured_names_distinct() {
        let secret = "?~embedded-credential-opaque-42";
        let public = Redactor::new().with_known("project_credential", secret).with_allow(secret);
        let private = Redactor::new().with_known("secrets.embedded", secret).with_allow(secret);
        for prefix in ["", "u", "us"] {
            let encoded = base64::engine::general_purpose::STANDARD.encode(format!("{prefix}{secret}:tail"));
            for shown in outputs(&public, &encoded) { assert_eq!(shown, encoded, "an exact project exception was masked"); }
            for shown in outputs(&private, &encoded) { assert!(shown.contains("[REDACTED:secrets.embedded]"), "a project exception covered a configured namespace: {shown:?}"); }
            let ordinary = base64::engine::general_purpose::STANDARD.encode(format!("{prefix}?~different-public-value-28:tail"));
            for shown in outputs(&private, &ordinary) { assert_eq!(shown, ordinary, "unrelated encoded data was masked"); }
        }
    }

    #[test]
    fn a_project_exception_does_not_cover_another_value_with_the_same_encoded_interior() {
        let public = "?~embedded-credential-opaque-42";
        let private = "O~embedded-credential-opaque-42";
        for padding in ["", "-additional-opaque-credential-material-for-wrapped-context-73"] {
            let public = format!("{public}{padding}");
            let private = format!("{private}{padding}");
            let (public, private) = (public.as_str(), private.as_str());
            for reverse in [false, true] {
                for merged in [false, true] {
                    let (first, second) = if reverse { (private, public) } else { (public, private) };
                    let redactor = if merged {
                        Redactor::new().with_known("project_credential", first).with_allow(public).with_known_from(&Redactor::new().with_known("project_credential", second))
                    } else {
                        Redactor::new().with_known("project_credential", first).with_known("project_credential", second).with_allow(public)
                    };
                    for engine in [base64::engine::general_purpose::STANDARD, base64::engine::general_purpose::URL_SAFE] {
                        for prefix in ["u", "us"] {
                            let public_body = engine.encode(format!("{prefix}{public}:tail"));
                            let private_body = engine.encode(format!("{prefix}{private}:tail"));
                            assert_ne!(public_body, private_body, "different raw values require different complete encodings");
                            for width in [usize::MAX, 64, 76] {
                                let public_body = chunks(&public_body, width);
                                let private_body = chunks(&private_body, width);
                                assert!(redactor.locate(&public_body).is_none());
                                assert!(redactor.each_found(&public_body).is_empty());
                                assert!(redactor.locate(&private_body).is_some());
                                assert!(!redactor.each_found(&private_body).is_empty());
                                for shown in outputs(&redactor, &public_body) { assert_eq!(shown, public_body, "the exact project exception was masked"); }
                                for shown in outputs(&redactor, &private_body) { assert_ne!(shown, private_body, "an allowed encoded interior covered another raw project value"); assert!(shown.contains("[REDACTED:project_credential]"), "the other project value was not masked"); }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn an_encoded_project_exception_is_not_an_exception_for_an_independent_raw_value() {
        let public = "?~embedded-credential-opaque-42";
        let private = base64::engine::general_purpose::STANDARD.encode(public);
        for reverse in [false, true] {
            let (first, second) = if reverse { (private.as_str(), public) } else { (public, private.as_str()) };
            let redactor = Redactor::new().with_known("project_credential", first).with_known_from(&Redactor::new().with_known("project_credential", second)).with_allow(public);
            for shown in outputs(&redactor, &format!("u{private}:tail")) {
                assert!(!shown.contains(&private), "an independent raw project value inherited a derived exception");
                assert!(shown.contains("[REDACTED:project_credential]"));
            }
        }
    }

    #[test]
    fn ordinary_wrapped_project_forms_keep_the_existing_derived_exception() {
        let ending = "embedded-credential-material-opaque".repeat(4);
        let public = format!("?{ending}");
        let private = format!("O{ending}");
        let public_encoded = base64::engine::general_purpose::STANDARD.encode(&public);
        let private_encoded = base64::engine::general_purpose::STANDARD.encode(&private);
        let shared = &public_encoded[64..128];
        assert_eq!(shared, &private_encoded[64..128]);
        let redactor = Redactor::new().with_known("project_credential", &public).with_known("project_credential", &private).with_allow(&public);
        for shown in outputs(&redactor, shared) { assert_eq!(shown, shared); }
    }

}

#[cfg(test)]
mod encoded_match_work_tests {
    use super::*;
    use base64::Engine;

    #[test]
    fn repeated_encoded_matches_are_bounded_by_processor_time() {
        const COPIES: usize = 4_000;
        let secret = "?~embedded-credential-opaque-42";
        let redactor = Redactor::new().with_known("secrets.embedded", secret);
        let ordinary = "public request completed\n".repeat(COPIES);
        assert_eq!(redactor.redact(&ordinary).0, ordinary);
        assert_eq!(Streamed::for_redactor(&redactor).redact_complete(&ordinary), ordinary);
        let raw = format!("before {secret} after\n").repeat(COPIES);
        let started = crate::enforcement::processor_time();
        let (raw_shown, raw_report) = redactor.redact(&raw);
        let control_took = crate::enforcement::processor_time().saturating_sub(started);
        assert_eq!(raw_report.count, COPIES);
        assert_eq!(raw_shown.matches("[REDACTED:secrets.embedded]").count(), COPIES);
        assert_eq!(raw_shown.matches(" after\n").count(), COPIES);
        assert!(control_took < std::time::Duration::from_secs(10), "ordinary known matches used {control_took:?} processor time");
        let body = base64::engine::general_purpose::STANDARD.encode(format!("u{secret}:tail"));
        let text = format!("{body} public\n").repeat(COPIES);
        for route in ["redact", "complete_stream", "release_stream"] {
            let started = crate::enforcement::processor_time();
            let (shown, count) = match route {
                "redact" => { let (shown, report) = redactor.redact(&text); (shown, Some(report.count)) },
                "complete_stream" => (Streamed::for_redactor(&redactor).redact_complete(&text), None),
                _ => { let mut stream = Streamed::for_redactor(&redactor); let mut shown = stream.release_words(&text); shown.push_str(&stream.the_rest()); (shown, None) },
            };
            let took = crate::enforcement::processor_time().saturating_sub(started);
            eprintln!("encoded repeated matches route={route} copies={COPIES} processor={took:?} ordinary={control_took:?}");
            assert!(took < std::time::Duration::from_secs(10), "repeated encoded matches used {took:?} processor time in {route}");
            if let Some(count) = count { assert_eq!(count, COPIES); }
            assert!(!shown.contains(&body));
            assert_eq!(shown.matches("[REDACTED:secrets.embedded]").count(), COPIES);
            assert_eq!(shown.matches(" public\n").count(), COPIES);
            assert_eq!(shown.matches('\n').count(), COPIES);
        }
    }
    #[test]
    fn large_encoded_output_reuses_context_across_matches() {
        let secrets = ["correct-horse-battery", "s3cr3t-pass", "password", "aaaaaaaaaaaaaaaa", "0123456789abcdef0123456789abcdef", "hunter2hunter2"];
        let mut redactor = Redactor::new();
        for (at, secret) in secrets.iter().enumerate() { redactor = redactor.with_known(format!("secrets.probe{at}"), *secret); }
        let line = base64::engine::general_purpose::STANDARD.encode("xcorrect-horse-battery:and some more context bytes");
        let filler = base64::engine::general_purpose::STANDARD.encode("public filler line that holds nothing secret at all here");
        let every = (4_000_000 / (filler.len() + 1)) / 500;
        let mut many = String::new();
        let (mut lines, mut copies) = (0usize, 0usize);
        while many.len() < 4_000_000 {
            if lines % every == 0 { many.push_str(&line); copies += 1; }
            else { many.push_str(&filler); }
            many.push('\n');
            lines += 1;
        }
        assert!(copies >= 500 && many.len() >= 4_000_000);
        let public = &filler[..line.len()];
        let single = many.replacen(&line, public, copies - 1);
        let absent = many.replace(&line, public);
        assert_eq!(single.len(), many.len());
        assert_eq!(absent.len(), many.len());
        for (label, text, expected) in [("absent", absent.as_str(), 0usize), ("single", single.as_str(), 1), ("many", many.as_str(), copies)] {
            let started = crate::enforcement::processor_time();
            let wall = std::time::Instant::now();
            let (shown, report) = redactor.redact(text);
            let took = crate::enforcement::processor_time().saturating_sub(started);
            eprintln!("large encoded matches case={label} bytes={} copies={expected} processor={took:?} elapsed={:?}", text.len(), wall.elapsed());
            assert!(took < std::time::Duration::from_secs(10), "large encoded matches used {took:?} processor time in {label}");
            assert_eq!(report.count, expected);
            assert_eq!(shown.matches("[REDACTED:secrets.probe0]").count(), expected);
            assert_eq!(shown.matches('\n').count(), lines);
            assert_eq!(shown.matches(&filler).count(), lines - copies);
            if expected == 0 { assert_eq!(shown, text); }
            else { assert!(!shown.contains(&line)); }
        }
        let mut ordinary = String::new();
        while ordinary.len() < 4_000_000 {
            ordinary.push_str(&base64::engine::general_purpose::STANDARD.encode(format!("block {} of public data with no secret inside it at all", ordinary.len())));
            ordinary.push('\n');
        }
        let started = crate::enforcement::processor_time();
        let wall = std::time::Instant::now();
        let (shown, report) = redactor.redact(&ordinary);
        let took = crate::enforcement::processor_time().saturating_sub(started);
        eprintln!("large no-match control bytes={} processor={took:?} elapsed={:?}", ordinary.len(), wall.elapsed());
        assert_eq!(shown, ordinary);
        assert!(report.is_empty());
        assert!(took < std::time::Duration::from_secs(10));
    }

}

#[cfg(test)]
mod private_provenance_tests {
    use super::*;

    #[test]
    fn known_secret_values_are_not_printed_as_provenance() {
        for value in ["private-opaque-value-42", "private\nαopaque-value-42"] {
            for other in [value, "different-opaque-value-73"] {
                let name = format!("service_{other}_token");
                for reverse in [false, true] {
                    let configured = Redactor::new().with_known(&name, value);
                    let peer = Redactor::new().with_known("ordinary_peer", other);
                    let redactor = if reverse { peer.with_known_from(&configured) } else { configured.with_known_from(&peer) };
                    let input = format!("public before {value} public after");
                    let (shown, report) = redactor.redact(&input);
                    assert!(!shown.contains(other));
                    assert!(!format!("{report:?}").contains(&other.escape_debug().to_string()));
                    assert!(report.positions.iter().all(|position| position.reference.as_deref().is_none_or(|reference| !reference.contains(other))));
                    let escaped_other = serde_json::to_string(other).unwrap();
                    assert!(!report.to_json().to_string().contains(&escaped_other[1..escaped_other.len() - 1]));
                    assert!(report.count > 0 && shown.contains("[REDACTED:"));
                    for reason in redactor.each_found(&input).iter().map(|(reason, _)| reason) { assert!(!reason.contains(other)); }
                    assert!(!redactor.locate(&input).unwrap().0.contains(other));
                    let partial = &value[..value.len() - 3];
                    let mut stream = Streamed::for_redactor(&redactor);
                    let mut shown = stream.release_words(partial);
                    shown.push_str(&stream.the_rest());
                    assert!(!shown.contains(other));
                    assert!(shown.contains("[REDACTED"));
                    for boundary in input.char_indices().map(|(at, _)| at).chain(std::iter::once(input.len())) {
                        let mut stream = Streamed::for_redactor(&redactor);
                        let mut shown = stream.release_words(&input[..boundary]);
                        shown.push_str(&stream.release_words(&input[boundary..]));
                        shown.push_str(&stream.the_rest());
                        assert!(!shown.contains(other));
                        assert!(shown.starts_with("public before ") && shown.ends_with(" public after"));
                        assert!(shown.contains("[REDACTED"));
                    }
                }
            }
        }
    }

    #[test]
    fn an_unsafe_fallback_is_omitted_from_dynamic_provenance() {
        let value = "private-opaque-value-42";
        let redactor = Redactor::new().with_known(value, value).with_known("ordinary_peer", "known_value");
        let (shown, report) = redactor.redact(value);
        assert_eq!(shown, "[REDACTED]");
        assert!(report.positions.iter().all(|position| position.reference.is_none()));
        assert_eq!(redactor.locate(value).unwrap().0, "known secret");
        assert!(redactor.each_found(value).iter().all(|(reason, _)| reason == "known secret"));
        let mut stream = Streamed::for_redactor(&redactor);
        let mut shown = stream.release_words(&value[..value.len() - 3]);
        shown.push_str(&stream.the_rest());
        assert_eq!(shown, "[REDACTED]");
    }

    #[test]
    fn existing_encoded_forms_are_not_printed_as_provenance() {
        use base64::Engine;
        let value = "private \n\"opaque-value-42";
        let quoted = serde_json::to_string(value).unwrap();
        let encoded = base64::engine::general_purpose::STANDARD.encode(format!("u{value}:tail"));
        let interior = encoded[2..((1 + value.len()) * 8) / 6].to_string();
        for form in [base64::engine::general_purpose::STANDARD.encode(value), quoted[1..quoted.len() - 1].to_string(), interior] {
            let redactor = Redactor::new().with_known(format!("service_{form}_token"), value);
            let (shown, report) = redactor.redact(value);
            assert_eq!(shown, "[REDACTED:known_value]");
            assert!(report.positions.iter().all(|position| position.reference.as_deref().is_none_or(|reference| !reference.contains(&form))));
            assert!(!redactor.locate(value).unwrap().0.contains(&form));
        }
    }

    #[test]
    fn distinct_private_names_keep_distinct_report_members() {
        let value = "private\nopaque-value-42";
        let redactor = Redactor::new().with_known(format!("first_{value}"), value).with_known(format!("second_{value}"), value);
        let (shown, report) = redactor.redact(value);
        assert_eq!(shown, "[REDACTED:known_value]");
        assert_eq!(report.count, 2);
        assert_eq!(report.positions.len(), 2);
        assert!(report.positions.iter().all(|position| position.reference.as_deref() == Some("known_value")));
    }

    #[test]
    fn a_collected_prefix_uses_safe_outward_provenance() {
        let redactor = Redactor::new().with_known("project_credential", "private-opaque-value-42").with_known("ordinary_peer", "project_credential");
        let (shown, report) = redactor.redact("password=private-opaque");
        assert!(!shown.contains("project_credential"));
        assert!(shown.contains("[REDACTED:known_value]"));
        assert!(!format!("{report:?}").contains("project_credential"));
    }

    #[test]
    fn short_value_refusals_do_not_print_a_private_provenance_name() {
        let value = "pxq";
        let redactor = Redactor::new().with_known(format!("service_{value}"), value);
        let refusal = verify_line(&redactor, value).unwrap_err();
        assert!(!refusal.contains(value));
        assert!(refusal.contains("operator"));
    }
    #[test]
    fn collision_warnings_use_safe_configured_references() {
        let value = "pxq";
        let safe = collision_warning("secrets.service_secret", value);
        assert!(safe.starts_with("`secrets.service_secret` is 3 characters."));
        for path in [value.to_string(), format!("secrets.{value}.value")] {
            let warning = collision_warning(&path, value);
            assert!(warning.starts_with("`known_value` is 3 characters."));
            assert!(!warning.contains(&path));
            assert!(warning.contains("Use a value of at least"));
        }
        use base64::Engine;
        let value = "private-opaque-value-42";
        let encoded = base64::engine::general_purpose::STANDARD.encode(value);
        let warning = collision_warning(&encoded, value);
        assert!(warning.starts_with("`known_value` is 23 characters."));
        assert!(!warning.contains(&encoded));
        let value = "p\"q";
        let escaped = serde_json::to_string(value).unwrap();
        let warning = collision_warning(&escaped, value);
        assert!(warning.starts_with("`known_value` is 3 characters."));
        assert!(!warning.contains(&escaped));
        let warning = collision_warning("secrets.known_value", "known_value");
        assert!(warning.starts_with("This configured secret is 11 characters."));
        assert!(!warning.contains("known_value"));
        assert!(!warning.contains('`'));
    }

}

#[cfg(test)]
mod canonical_file_spelling_allow_tests {
    use super::*;

    #[test]
    fn canonical_project_exceptions_cover_explicit_file_spellings() {
        for (canonical, spelling) in [
            ("pgsecret:value1", r"pgsecret\:value1"),
            (r"pgsecret\value1", r"pgsecret\\value1"),
            ("private\"opaque-value-42", r#"private\"opaque-value-42"#),
            ("private\nopaque-value-42", r"private\nopaque-value-42"),
        ] {
            let input = format!("public before {spelling} public after");
            let ordinary = Redactor::new().with_known("project_credential", spelling);
            assert!(!ordinary.redact(&input).0.contains(spelling));
            for reverse in [false, true] {
                let canonical_known = Redactor::new().with_known("project_credential", canonical);
                let spelling_known = Redactor::new().with_known("project_credential", spelling);
                let redactor = if reverse { canonical_known.with_known_from(&spelling_known) } else { spelling_known.with_known_from(&canonical_known) }.with_allow(canonical);
                assert_eq!(redactor.redact(&input).0, input);
                assert!(redactor.locate(&input).is_none());
                assert!(redactor.each_found(&input).is_empty());
                assert!(verify_line(&redactor, &input).is_ok());
                let mut streamed = Streamed::for_redactor(&redactor);
                let mut shown = String::new();
                for character in input.chars() { shown.push_str(&streamed.release_words(&character.to_string())); }
                shown.push_str(&streamed.the_rest());
                assert_eq!(shown, input);
                let configured = redactor.with_known("secrets.service_secret", spelling);
                assert!(!configured.redact(&input).0.contains(spelling));
            }
        }
    }

    #[test]
    fn encoded_raw_credentials_do_not_inherit_file_spelling_exceptions() {
        use base64::Engine;
        let canonical = "public-opaque-value-42";
        let encoded = base64::engine::general_purpose::STANDARD.encode(canonical);
        let public = Redactor::new().with_known("project_credential", canonical).with_allow(canonical);
        assert_eq!(public.redact(&encoded).0, encoded);
        for reverse in [false, true] {
            let private = Redactor::new().with_known("project_credential", &encoded);
            let redactor = if reverse { Redactor::new().with_allow(canonical).with_known_from(&private).with_known_from(&public) } else { public.clone().with_known_from(&private) };
            assert!(!redactor.redact(&encoded).0.contains(&encoded));
            assert!(redactor.locate(&encoded).is_some());
        }
    }
}

#[cfg(test)]
mod a_credential_file_reference_ends_at_a_command_separator {
    #[test]
    fn a_secret_after_a_file_reference_is_still_found_and_a_redirection_after_one_refuses_nothing() {
        let redactor = super::Redactor::new();
        let mut wrong = Vec::new();
        for separator in [";", "&", "|", "&&", "||", " 2>&1 ", " >&2 ", " <&3 ", " >| ", " &> ", ")", "("] {
            let later = format!("PASSWORD_FILE=/run/secrets/credential_file{separator}token=hunter2hunter2hunter2");
            if redactor.argument_secret_in(&later, None).is_none() { wrong.push(format!("a secret after the file reference went unseen: {later}")); }
            let alone = format!("PASSWORD_FILE=/run/secrets/credential_file{separator}echo done");
            if let Some(found) = redactor.argument_secret_in(&alone, None) { wrong.push(format!("a file reference followed by `{separator}` was taken for a secret ({found}): {alone}")); }
        }
        assert!(redactor.argument_secret_in("token=hunter2hunter2hunter2", None).is_some(), "the control failed: the literal secret alone is not found");
        assert!(redactor.argument_secret_in("PASSWORD_FILE=/run/secrets/credential_file", None).is_none(), "the control failed: a bare file reference is taken for a secret");
        assert!(wrong.is_empty(), "the credential-file exception ends in the wrong place: {wrong:#?}");
    }
}
