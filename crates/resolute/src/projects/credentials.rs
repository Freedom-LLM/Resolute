use crate::sandbox::redaction::Redactor;
use std::path::{Path, PathBuf};

pub(crate) fn credential_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    let parts: Vec<_> = lower.split(['.', '-', '_']).collect();
    if parts
        .iter()
        .any(|part| matches!(*part, "example" | "sample" | "template"))
    {
        return false;
    }
    lower == ".env"
        || lower.starts_with(".env.")
        || lower == ".envrc"
        || [
            ".netrc",
            ".npmrc",
            ".pypirc",
            ".pgpass",
            ".vault-token",
            ".git-credentials",
            ".credentials.json",
            "credentials",
            "credentials.json",
            "credentials.toml",
            "credentials.yaml",
            "credentials.yml",
            "secrets.json",
            crate::config::load::SECRETS_FILE,
            "secrets.yaml",
            "secrets.yml",
            "tokens.json",
            "token.json",
            "auth.json",
            "id_rsa",
            "id_ed25519",
            "id_ecdsa",
            "id_dsa",
            "id_ecdsa_sk",
            "id_ed25519_sk",
            "login.keyring",
            "cookies",
            "login data",
            "key4.db",
            "logins.json",
            "kubeconfig",
            "terraform.tfstate",
        ]
        .contains(&lower.as_str())
        || [".key", ".p12", ".pfx", ".pem", ".tfvars"]
            .iter()
            .any(|suffix| lower.ends_with(suffix))
        || lower.starts_with("service-account") && lower.ends_with(".json")
}

fn secret_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase().replace('-', "_");
    if [
        "_domain",
        "_issuer",
        "_audience",
        "_client_id",
        "_strategy",
        "_hasher",
        "_url",
        "_uri",
        "_endpoint",
        "_host",
        "_port",
        "_name",
        "_type",
        "_ip",
        "_path",
        "_file",
        "_dir",
        "_prefix",
    ]
    .iter()
    .any(|suffix| name.ends_with(suffix))
    {
        return false;
    }
    if public_payload_field(&name) {
        return false;
    }
    let compact = name.replace('_', "");
    if matches!(
        compact.as_str(),
        "publickey" | "publishablekey" | "publickeydata"
    ) {
        return false;
    }
    if matches!(
        name.as_str(),
        "public_key"
            | "public_key_data"
            | "token_uri"
            | "auth_uri"
            | "authorization_uri"
            | "auth_provider"
            | "key_id"
            | "private_key_id"
            | "client_id"
    ) {
        return false;
    }
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| {
            matches!(
                part,
                "pass"
                    | "pwd"
                    | "pw"
                    | "creds"
                    | "keys"
                    | "tokens"
                    | "secrets"
                    | "passwords"
                    | "oauth"
                    | "bearer"
                    | "sk"
                    | "key"
                    | "secret"
                    | "token"
                    | "password"
                    | "passwd"
                    | "passphrase"
                    | "private"
                    | "credential"
                    | "credentials"
                    | "authorization"
                    | "auth"
                    | "salt"
            )
        })
        || ["key", "pass", "pwd"]
            .iter()
            .any(|ending| name.ends_with(ending))
        || name.ends_with("password")
        || name.ends_with("secret")
        || name.ends_with("token")
        || ["keys", "tokens", "secrets", "passwords", "creds", "pw", "oauth", "bearer"]
            .iter()
            .any(|ending| name.ends_with(ending))
}


fn secret_payload_container(name: &str) -> bool {
    let name = name.to_ascii_lowercase().replace(['-', '_'], "");
    ["keys", "tokens", "secrets", "passwords", "creds", "oauth", "bearer"]
        .iter()
        .any(|ending| name.ends_with(ending))
}

fn ordinary_hostname(value: &str) -> bool {
    let labels = value.split('.').collect::<Vec<_>>();
    use base64::Engine as _;
    let signed_token = labels.len() == 3 && labels[..2].iter().all(|part| {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(part)
            .ok().and_then(|decoded| serde_json::from_slice::<serde_json::Value>(&decoded).ok())
            .is_some_and(|value| value.is_object())
    });
    labels.len() >= 2 && value.len() <= 253 && !signed_token
        && labels.iter().all(|label| !label.is_empty() && label.len() <= 63 && !label.starts_with('-') && !label.ends_with('-') && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        && labels.last().is_some_and(|label| label.len() >= 2 && label.chars().all(|c| c.is_ascii_alphabetic()))
}

fn public_payload_field(name: &str) -> bool {
    let opaque_service = ordinary_hostname(name)
        || name.parse::<std::net::IpAddr>().is_ok()
        || reqwest::Url::parse(name).is_ok_and(|url| url.has_host())
        || name.rsplit_once(':').is_some_and(|(host, port)| {
            port.parse::<u16>().is_ok()
                && (ordinary_hostname(host)
                    || host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok())
        });
    let name = name.to_ascii_lowercase();
    !opaque_service && ["public", "publishable", "anon"].iter().any(|part| name.contains(part))
}

fn url_password(value: &str, values: &mut std::collections::BTreeSet<String>) {
    if let Ok(url) = reqwest::Url::parse(value)
        && let Some(password) = url.password()
    {
        keep(password, values);
    }
}

const TOP_LEVEL_NAMES_A_CREDENTIAL_FILE_NAMES: &[&str] = &[
    "com", "net", "org", "edu", "gov", "mil", "int", "info", "biz", "name", "pro", "mobi", "aero", "coop", "museum", "travel", "jobs", "tel", "asia", "cat", "post", "arpa",
    "app", "dev", "cloud", "page", "site", "online", "store", "shop", "tech", "xyz", "top", "club", "blog", "live", "news", "world", "network", "systems", "services", "solutions", "digital", "email", "agency", "company", "group", "global", "studio", "design", "media", "zone", "link", "one", "host", "website", "space", "run",
    "test", "example", "invalid", "localhost", "local", "internal", "lan", "home", "corp", "intranet", "private",
];

fn a_top_level_name_a_credential_file_names(label: &str) -> bool {
    label.len() == 2 && label.bytes().all(|byte| byte.is_ascii_lowercase()) || TOP_LEVEL_NAMES_A_CREDENTIAL_FILE_NAMES.contains(&label)
}

fn common_value(value: &str) -> bool {
    let value = value.trim();
    if !value.contains(char::is_whitespace) && reqwest::Url::parse(value).is_ok_and(|url| url.has_host()) {
        return true;
    }
    if value.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    if ordinary_hostname(value) && value.rsplit('.').next().is_some_and(a_top_level_name_a_credential_file_names) {
        return true;
    }
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "database"
            | "argon2id"
            | "localhost"
            | "production"
            | "development"
            | "postgres"
            | "password"
            | "password123"
            | "changeme"
            | "change_me"
            | "service_account"
            | "127.0.0.1"
            | "0.0.0.0"
            | "undefined"
            | "placeholder"
            | "example"
            | "internal"
            | "default"
            | "username"
            | "administrator"
            | "anonymous"
            | "insecure"
            | "notasecret"
            | "secret"
            | "testing"
            | "testpassword"
    )
}

fn reference_value(value: &str) -> bool {
    let value = value.trim();
    value.starts_with("${") && value.ends_with('}')
        || value.starts_with("$(") && value.ends_with(')')
}

fn keep_private_line(value: &str, values: &mut std::collections::BTreeSet<String>) {
    if !crate::sandbox::redaction::too_short_to_isolate(value) && !common_value(value) {
        values.insert(value.to_string());
    }
}

fn private_key_bodies(value: &str, values: &mut std::collections::BTreeSet<String>) {
    let mut private = false;
    for line in value.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        if !private {
            private = crate::sandbox::redaction::private_key_opens(line.trim_end_matches(['\'', '"']));
            continue;
        }
        if line.contains("-----END ") {
            private = false;
            continue;
        }
        keep_private_line(line, values);
    }
}

fn private_key_value(value: &str, values: &mut std::collections::BTreeSet<String>) {
    private_key_bodies(value, values);
    let value = value.trim();
    let value = value.strip_prefix('\'').and_then(|value| value.strip_suffix('\'')).unwrap_or(value);
    let Ok(document) = serde_json::from_str::<serde_json::Value>(value) else { return; };
    let mut pending = vec![(document, 0usize)];
    let mut seen = 0usize;
    while let Some((value, depth)) = pending.pop() {
        seen += 1;
        if seen > 200_000 { incomplete_scan(); break; }
        match value {
            serde_json::Value::String(value) => {
                private_key_bodies(&value, values);
                if let Ok(decoded) = serde_json::from_str::<serde_json::Value>(&value) {
                    if depth < 8 { pending.push((decoded, depth + 1)); }
                    else { incomplete_scan(); }
                }
            }
            serde_json::Value::Array(items) => pending.extend(items.into_iter().map(|item| (item, depth))),
            serde_json::Value::Object(items) => pending.extend(items.into_iter().map(|(_, item)| (item, depth))),
            _ => {}
        }
    }
}

fn structural_field(name: &str) -> bool {
    let normalized = name.to_ascii_lowercase().replace(['_', '-'], "");
    public_payload_field(name) || matches!(
        normalized.as_str(),
        "scopes"
            | "universedomain"
            | "account"
            | "tokentype"
            | "apiversion"
            | "kind"
            | "metadata"
            | "name"
            | "namespace"
            | "type"
            | "url"
            | "uri"
            | "endpoint"
            | "host"
            | "port"
            | "username"
            | "user"
            | "clientemail"
            | "clientid"
            | "projectid"
            | "tokenuri"
            | "authuri"
            | "publickey"
            | "publishablekey"
    ) || normalized.starts_with("expiry")
        || ["domain", "issuer", "audience", "clientid", "strategy", "hasher"].iter().any(|suffix| normalized.ends_with(suffix))
        || ["_path", "_file", "_dir", "_prefix"]
        .iter()
        .any(|suffix| name.to_ascii_lowercase().ends_with(suffix))
}

fn keep_payload_value(value: &str, values: &mut std::collections::BTreeSet<String>, encoded: bool) {
    use base64::Engine as _;
    if !reference_value(value)
        || encoded
            && base64::engine::general_purpose::STANDARD
                .decode(value)
                .is_ok()
    {
        keep_interpreted(value, values);
    }
}

fn json_payload(
    value: &serde_json::Value,
    values: &mut std::collections::BTreeSet<String>,
    metadata: bool,
    encoded: bool,
) {
    match value {
        serde_json::Value::String(value) => {
            keep_payload_value(value, values, encoded);
        }
        serde_json::Value::Number(value) => keep(&value.to_string(), values),
        serde_json::Value::Array(items) => {
            for item in items {
                json_payload(item, values, metadata, encoded);
            }
        }
        serde_json::Value::Object(items) => {
            for (key, value) in items {
                if !public_payload_field(key) && (!metadata || !structural_field(key)) {
                    json_payload(value, values, metadata, encoded);
                }
            }
        }
        _ => {}
    }
}

fn yaml_payload(
    value: &yaml_rust2::Yaml,
    values: &mut std::collections::BTreeSet<String>,
    metadata: bool,
    encoded: bool,
) {
    match value {
        yaml_rust2::Yaml::String(value) | yaml_rust2::Yaml::Real(value) => {
            keep_payload_value(value, values, encoded);
        }
        yaml_rust2::Yaml::Integer(value) => keep(&value.to_string(), values),
        yaml_rust2::Yaml::Array(items) => {
            for item in items {
                yaml_payload(item, values, metadata, encoded);
            }
        }
        yaml_rust2::Yaml::Hash(items) => {
            for (key, value) in items {
                if !key.as_str().is_some_and(public_payload_field)
                    && (!metadata || !key.as_str().is_some_and(structural_field))
                {
                    yaml_payload(value, values, metadata, encoded);
                }
            }
        }
        _ => {}
    }
}

fn keep(value: &str, values: &mut std::collections::BTreeSet<String>) {
    if !crate::sandbox::redaction::too_short_to_isolate(value) && !common_value(value) {
        values.insert(value.to_string());
    }
}

fn keep_field_value(value: &str, values: &mut std::collections::BTreeSet<String>) {
    if !reference_value(value) {
        keep_interpreted(value, values);
    }
}

fn keep_interpreted(value: &str, values: &mut std::collections::BTreeSet<String>) {
    url_password(value, values);
    if crate::sandbox::redaction::too_short_to_isolate(value) || common_value(value) {
        return;
    }
    keep(value, values);
    if let Ok(encoded) = serde_json::to_string(value)
        && let Some(encoded) = encoded
            .strip_prefix('"')
            .and_then(|body| body.strip_suffix('"'))
    {
        keep(encoded, values);
    }
    let mut private = false;
    for line in value.lines() {
        let line = line.trim();
        if line.starts_with("-----BEGIN ") && crate::sandbox::redaction::private_key_opens(line) {
            private = true;
            continue;
        }
        if line.starts_with("-----END ") {
            private = false;
            continue;
        }
        if value.contains('\n') && line.len() >= 8 {
            keep(line, values);
        }
        if private {
            keep_private_line(line, values);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ValueFormat {
    Fields,
    SecretFields,
    SecretYaml,
    Yaml,
    Raw,
    Netrc,
    Pgpass,
    Tfstate,
}

fn value_format(path: &Path) -> ValueFormat {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(name.as_str(), "secrets.json" | "tokens.json" | "token.json") {
        return ValueFormat::SecretFields;
    }
    if matches!(name.as_str(), "secrets.yaml" | "secrets.yml") {
        return ValueFormat::SecretYaml;
    }
    if name == "terraform.tfstate" {
        return ValueFormat::Tfstate;
    }
    if name == ".netrc" {
        return ValueFormat::Netrc;
    }
    if name == ".pgpass" {
        return ValueFormat::Pgpass;
    }
    if name.ends_with(".yaml") || name.ends_with(".yml") || name == "kubeconfig" {
        return ValueFormat::Yaml;
    }
    if [".key", ".pem", ".p12", ".pfx"]
        .iter()
        .any(|suffix| name.ends_with(suffix))
        || matches!(
            name.as_str(),
            ".vault-token"
                | "id_rsa"
                | "id_ed25519"
                | "id_ecdsa"
                | "id_dsa"
                | "id_ecdsa_sk"
                | "id_ed25519_sk"
        )
    {
        ValueFormat::Raw
    } else {
        ValueFormat::Fields
    }
}

fn json_values(
    value: &serde_json::Value,
    values: &mut std::collections::BTreeSet<String>,
    fields: bool,
) {
    fn selected(
        value: &serde_json::Value,
        values: &mut std::collections::BTreeSet<String>,
        whole: bool,
    ) {
        match value {
            serde_json::Value::String(value) => keep_field_value(value, values),
            serde_json::Value::Number(value) => keep(&value.to_string(), values),
            serde_json::Value::Array(items) => {
                for item in items {
                    selected(item, values, whole);
                }
            }
            serde_json::Value::Object(items) => {
                if whole {
                    for item in items.values() {
                        selected(item, values, true);
                    }
                } else {
                    json_values(value, values, true);
                }
            }
            _ => {}
        }
    }
    match value {
        serde_json::Value::Array(items) => {
            for item in items {
                json_values(item, values, fields);
            }
        }
        serde_json::Value::Object(items) => {
            if items.get("kind").and_then(serde_json::Value::as_str) == Some("Secret") {
                for key in ["data", "stringData"] {
                    if let Some(value) = items.get(key) {
                        json_payload(value, values, false, key == "data");
                    }
                }
            }
            if items.get("sensitive").and_then(serde_json::Value::as_bool) == Some(true)
                && let Some(value) = items.get("value")
            {
                selected(value, values, true);
            }
            if let (Some(attributes), Some(paths)) = (
                items.get("attributes"),
                items
                    .get("sensitive_attributes")
                    .and_then(serde_json::Value::as_array),
            ) {
                for path in paths {
                    let Some(steps) = path.as_array() else {
                        continue;
                    };
                    let mut at = Some(attributes);
                    for step in steps {
                        let step = step.get("value").unwrap_or(step);
                        at = at.and_then(|value| match step {
                            serde_json::Value::String(name) => value.get(name),
                            serde_json::Value::Number(index) => {
                                index.as_u64().and_then(|index| value.get(index as usize))
                            }
                            _ => None,
                        });
                    }
                    if let Some(value) = at {
                        selected(value, values, true);
                    }
                }
            }
            for (key, value) in items {
                if fields && secret_name(key) {
                    if secret_payload_container(key) {
                        json_payload(value, values, false, false);
                    } else {
                        selected(value, values, false);
                    }
                } else {
                    json_values(value, values, fields);
                }
            }
        }
        serde_json::Value::String(value) => {
            private_key_value(value, values);
            if fields {
                url_password(value, values);
            }
        }
        _ => {}
    }
}

fn yaml_values(value: &yaml_rust2::Yaml, values: &mut std::collections::BTreeSet<String>) {
    fn selected(value: &yaml_rust2::Yaml, values: &mut std::collections::BTreeSet<String>) {
        match value {
            yaml_rust2::Yaml::String(value) | yaml_rust2::Yaml::Real(value) => {
                keep_field_value(value, values)
            }
            yaml_rust2::Yaml::Integer(value) => keep(&value.to_string(), values),
            yaml_rust2::Yaml::Array(items) => {
                for item in items {
                    selected(item, values);
                }
            }
            yaml_rust2::Yaml::Hash(_) => yaml_values(value, values),
            _ => {}
        }
    }
    match value {
        yaml_rust2::Yaml::Array(items) => {
            for item in items {
                yaml_values(item, values);
            }
        }
        yaml_rust2::Yaml::Hash(items) => {
            if value["kind"].as_str() == Some("Secret") {
                for key in ["data", "stringData"] {
                    yaml_payload(&value[key], values, false, key == "data");
                }
            }
            for (key, value) in items {
                if key.as_str().is_some_and(secret_name) {
                    if key.as_str().is_some_and(secret_payload_container) {
                        yaml_payload(value, values, false, false);
                    } else {
                        selected(value, values);
                    }
                } else {
                    yaml_values(value, values);
                }
            }
        }
        yaml_rust2::Yaml::String(value) => {
            private_key_value(value, values);
            url_password(value, values);
        }
        _ => {}
    }
}

fn closing_quote(text: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (at, ch) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && quote == '"' {
            escaped = true;
            continue;
        }
        if ch == quote {
            return Some(at);
        }
    }
    None
}

fn keep_quoted(
    value: &str,
    quote: char,
    field: bool,
    values: &mut std::collections::BTreeSet<String>,
) {
    if quote != '"' {
        keep_interpreted(value, values);
        return;
    }
    let escaped_reference = value.starts_with("\\${") || value.starts_with("\\$(");
    let mut decoded = String::new();
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            decoded.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => decoded.push('\n'),
            Some('r') => decoded.push('\r'),
            Some('t') => decoded.push('\t'),
            Some(ch @ ('"' | '\\' | '$' | '`')) => decoded.push(ch),
            Some(ch) => {
                decoded.push('\\');
                decoded.push(ch);
            }
            None => decoded.push('\\'),
        }
    }
    if !crate::sandbox::redaction::too_short_to_isolate(&decoded)
        && (!field || escaped_reference || !reference_value(&decoded))
    {
        keep(value, values);
        keep_interpreted(&decoded, values);
    }
}

fn bounded_yaml(text: &str) -> Result<(Vec<yaml_rust2::Yaml>, std::collections::BTreeMap<String, String>), ()> {
    use yaml_rust2::Event;
    let mut parser = yaml_rust2::parser::Parser::new_from_str(text);
    let mut depth = 0usize;
    let mut nodes = 0usize;
    let mut literal_references = false;
    loop {
        let (event, _) = match parser.next_token() {
            Ok(event) => event,
            Err(_) => return Err(()),
        };
        nodes += 1;
        if nodes > 200_000 {
            return Err(());
        }
        match event {
            Event::StreamEnd => break,
            Event::Alias(_) => return Err(()),
            Event::Scalar(ref value, yaml_rust2::scanner::TScalarStyle::SingleQuoted, _, _) => {
                literal_references |= reference_value(value);
            }
            Event::SequenceStart(_, _) | Event::MappingStart(_, _) => {
                depth += 1;
                if depth > 64 {
                    return Err(());
                }
            }
            Event::SequenceEnd | Event::MappingEnd => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    let documents = yaml_rust2::YamlLoader::load_from_str(text).unwrap_or_default();
    if !literal_references || documents.is_empty() {
        return Ok((documents, std::collections::BTreeMap::new()));
    }
    struct Frame {
        mapping: bool,
        key: bool,
        inside_key: bool,
    }
    struct Loader {
        inner: yaml_rust2::YamlLoader,
        frames: Vec<Frame>,
        literals: std::collections::BTreeMap<String, String>,
        prefix: String,
    }
    impl Loader {
        fn inside_key(&self) -> bool {
            self.frames.last().is_some_and(|frame| frame.inside_key || frame.mapping && frame.key)
        }
        fn complete(&mut self) {
            if let Some(frame) = self.frames.last_mut() && frame.mapping {
                frame.key = !frame.key;
            }
        }
    }
    impl yaml_rust2::parser::MarkedEventReceiver for Loader {
        fn on_event(&mut self, mut event: Event, mark: yaml_rust2::scanner::Marker) {
            match &mut event {
                Event::MappingStart(_, _) => {
                    let inside_key = self.inside_key();
                    self.frames.push(Frame { mapping: true, key: true, inside_key });
                }
                Event::SequenceStart(_, _) => {
                    let inside_key = self.inside_key();
                    self.frames.push(Frame { mapping: false, key: false, inside_key });
                }
                Event::MappingEnd | Event::SequenceEnd => {
                    self.frames.pop();
                    self.complete();
                }
                Event::Scalar(value, style, _, _) => {
                    if !self.inside_key()
                        && *style == yaml_rust2::scanner::TScalarStyle::SingleQuoted
                        && reference_value(value)
                    {
                        let marker = format!("{}{}", self.prefix, self.literals.len());
                        self.literals.insert(marker.clone(), std::mem::replace(value, marker));
                    }
                    self.complete();
                }
                _ => {}
            }
            yaml_rust2::parser::MarkedEventReceiver::on_event(&mut self.inner, event, mark);
        }
    }
    fn contains_marker(value: &yaml_rust2::Yaml, prefix: &str) -> bool {
        match value {
            yaml_rust2::Yaml::String(value) => value.contains(prefix),
            yaml_rust2::Yaml::Array(items) => items.iter().any(|value| contains_marker(value, prefix)),
            yaml_rust2::Yaml::Hash(items) => items.iter().any(|(key, value)| contains_marker(key, prefix) || contains_marker(value, prefix)),
            _ => false,
        }
    }
    let mut prefix = format!("literal-reference-{}-", crate::session::live::new_id());
    while documents.iter().any(|document| contains_marker(document, &prefix)) {
        prefix = format!("literal-reference-{}-", crate::session::live::new_id());
    }
    let mut loader = Loader {
        inner: yaml_rust2::YamlLoader::default(),
        frames: Vec::new(),
        literals: std::collections::BTreeMap::new(),
        prefix,
    };
    if yaml_rust2::parser::Parser::new_from_str(text).load(&mut loader, true).is_err() {
        return Ok((Vec::new(), std::collections::BTreeMap::new()));
    }
    Ok((loader.inner.documents().to_vec(), loader.literals))
}

#[cfg(test)]
fn values_in(text: &str) -> Result<std::collections::BTreeSet<String>, ()> {
    let format = if text.starts_with("machine ") {
        ValueFormat::Netrc
    } else if text.starts_with("-----BEGIN ") {
        ValueFormat::Raw
    } else {
        ValueFormat::Fields
    };
    values_in_format(text, format)
}

fn values_in_format(
    text: &str,
    format: ValueFormat,
) -> Result<std::collections::BTreeSet<String>, ()> {
    let mut values = std::collections::BTreeSet::new();
    private_key_value(text, &mut values);
    if format == ValueFormat::Netrc {
        let text = text
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join(" ");
        let words = text.split_whitespace().collect::<Vec<_>>();
        for pair in words.windows(2) {
            if pair[0] == "password" {
                let value = pair[1];
                if let Some(quote) = value.chars().next().filter(|c| matches!(c, '\'' | '"')) {
                    if let Some(end) = closing_quote(&value[1..], quote) {
                        keep_quoted(&value[1..end + 1], quote, false, &mut values);
                    }
                } else {
                    keep(value, &mut values);
                }
            }
        }
        return Ok(values);
    }
    if format == ValueFormat::Pgpass {
        for line in text
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
        {
            let mut fields = Vec::new();
            let mut raw_fields = Vec::new();
            let mut field = String::new();
            let mut raw_field = String::new();
            let mut escaped = false;
            for c in line.chars() {
                if escaped {
                    field.push(c);
                    raw_field.push(c);
                    escaped = false;
                } else if c == '\\' {
                    raw_field.push(c);
                    escaped = true;
                } else if c == ':' {
                    fields.push(std::mem::take(&mut field));
                    raw_fields.push(std::mem::take(&mut raw_field));
                } else {
                    field.push(c);
                    raw_field.push(c);
                }
            }
            fields.push(field);
            raw_fields.push(raw_field);
            if fields.len() == 5
                && !crate::sandbox::redaction::too_short_to_isolate(&fields[4])
                && !common_value(&fields[4])
            {
                keep_interpreted(&fields[4], &mut values);
                keep(&raw_fields[4], &mut values);
            }
        }
        return Ok(values);
    }
    if format == ValueFormat::Raw {
        if text.contains("-----BEGIN ") {
            let mut private = false;
            let mut body = String::new();
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with("-----BEGIN ") {
                    private = crate::sandbox::redaction::private_key_opens(line);
                    body.clear();
                    continue;
                }
                if line.starts_with("-----END ") {
                    if private {
                        keep(&body, &mut values);
                    }
                    private = false;
                    continue;
                }
                if private {
                    if !body.is_empty() {
                        body.push('\n');
                    }
                    body.push_str(line);
                    keep(line, &mut values);
                }
            }
        } else if text
            .lines()
            .filter(|line| !line.is_empty())
            .all(|line| !line.contains(char::is_whitespace))
        {
            keep(text.trim_end_matches(['\r', '\n']), &mut values);
            for line in text.lines() {
                keep(line, &mut values);
            }
        }
        return Ok(values);
    }
    if matches!(format, ValueFormat::Yaml | ValueFormat::SecretYaml) {
        let (documents, literals) = bounded_yaml(text)?;
        for document in documents {
            yaml_values(&document, &mut values);
            if format == ValueFormat::SecretYaml
                && matches!(
                    document,
                    yaml_rust2::Yaml::Hash(_) | yaml_rust2::Yaml::Array(_)
                )
            {
                yaml_payload(&document, &mut values, true, false);
            }
        }
        let selected_literals = values.iter().filter_map(|value| literals.get(value)).cloned().collect::<Vec<_>>();
        values.retain(|value| !literals.contains_key(value));
        for literal in selected_literals {
            keep_interpreted(&literal, &mut values);
        }
        let lines = text.lines().map(str::trim).filter(|line| line.len() >= 8)
            .filter(|line| values.iter().any(|value| value.contains(line)))
            .map(str::to_owned).collect::<Vec<_>>();
        for line in lines {
            keep(&line, &mut values);
        }
        return Ok(values);
    }
    if let Ok(value) = serde_json::from_str(text) {
        json_values(&value, &mut values, format != ValueFormat::Tfstate);
        if format == ValueFormat::SecretFields {
            json_payload(&value, &mut values, true, false);
        }
        return Ok(values);
    }
    if format == ValueFormat::Tfstate {
        return Ok(values);
    }
    if let Ok(document) = text.parse::<toml_edit::DocumentMut>() {
        fn walk(
            item: &toml_edit::Item,
            selected: bool,
            payload: bool,
            values: &mut std::collections::BTreeSet<String>,
        ) {
            if let Some(value) = item.as_str() {
                private_key_value(value, values);
            }
            if !selected && let Some(value) = item.as_str() {
                url_password(value, values);
            }
            if selected {
                if let Some(value) = item.as_str() {
                    let literal = item.as_value().is_some_and(|value| match value {
                        toml_edit::Value::String(value) => value.as_repr()
                            .and_then(|repr| repr.as_raw().as_str())
                            .is_some_and(|repr| repr.trim_start().starts_with('\'')),
                        _ => false,
                    });
                    if literal {
                        keep_interpreted(value, values);
                    } else {
                        keep_field_value(value, values);
                    }
                }
                if let Some(value) = item.as_integer() {
                    keep(&value.to_string(), values);
                }
            }
            if let Some(table) = item.as_table_like() {
                for (key, value) in table.iter() {
                    if payload && public_payload_field(key) { continue; }
                    walk(value, payload || secret_name(key), payload || secret_name(key) && secret_payload_container(key), values);
                }
            }
            if let Some(array) = item.as_array() {
                for value in array {
                    walk(&toml_edit::Item::Value(value.clone()), selected, payload, values);
                }
            }
            if let Some(tables) = item.as_array_of_tables() {
                for table in tables {
                    walk(&toml_edit::Item::Table(table.clone()), selected, payload, values);
                }
            }
        }
        walk(document.as_item(), false, false, &mut values);
        return Ok(values);
    }
    let mut private = false;
    for line in text.lines() {
        let line = line.trim().trim_matches(['\'', '"']);
        if line.starts_with("-----BEGIN ") && crate::sandbox::redaction::private_key_opens(line) {
            private = true;
            continue;
        }
        if line.contains("-----END ") {
            private = false;
            continue;
        }
        if private {
            keep(line, &mut values);
        }
    }
    let mut quoted: Option<(char, String)> = None;
    for raw_line in text.lines() {
        if let Some((quote, body)) = quoted.as_mut() {
            body.push('\n');
            if let Some(end) = closing_quote(raw_line, *quote) {
                body.push_str(&raw_line[..end]);
                keep_quoted(body, *quote, true, &mut values);
                quoted = None;
            } else {
                body.push_str(raw_line);
            }
            continue;
        }
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Ok(url) = reqwest::Url::parse(line)
            && let Some(password) = url.password()
        {
            keep(password, &mut values);
        }
        let assignment = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = assignment
            .split_once('=')
            .or_else(|| assignment.split_once(':'))
        else {
            continue;
        };
        let value = value.trim();
        let embedded = if let Some(quote) = value.chars().next().filter(|ch| matches!(ch, '\'' | '"')) {
            closing_quote(&value[1..], quote).map(|end| &value[..end + 2]).unwrap_or(value)
        } else {
            value.split(" #").next().unwrap_or(value).trim_end_matches(';').trim()
        };
        private_key_value(embedded, &mut values);
        if !secret_name(key.trim()) {
            url_password(value.trim_matches(['\'', '"']), &mut values);
            continue;
        }
        if let Some(quote) = value.chars().next().filter(|c| matches!(c, '\'' | '"')) {
            if let Some(end) = closing_quote(&value[1..], quote) {
                keep_quoted(&value[1..end + 1], quote, true, &mut values);
            } else {
                quoted = Some((quote, value[1..].to_string()));
            }
        } else {
            keep_field_value(
                value
                    .split(" #")
                    .next()
                    .unwrap_or(value)
                    .trim_end_matches(';')
                    .trim(),
                &mut values,
            );
        }
    }
    Ok(values)
}

const A_SCAN_WAS_INCOMPLETE: &str = "Some project credential locations could not be scanned or exceeded the redaction limits. The operator keeps sensitive credentials in readable regular files within the project and outside dependency and build folders, or uses external credential storage; skipped values may remain visible.";

enum WhatWasMissed {
    Locations,
    Retention,
    Collection,
}

static WHAT_THE_REDACTOR_MISSED: std::sync::Mutex<[Option<String>; 3]> = std::sync::Mutex::new([None, None, None]);

fn latch(missed: WhatWasMissed, said: String) {
    WHAT_THE_REDACTOR_MISSED.lock().unwrap_or_else(|e| e.into_inner())[missed as usize] = Some(said);
}

pub(crate) fn what_the_redactor_may_have_missed() -> Vec<String> {
    WHAT_THE_REDACTOR_MISSED.lock().unwrap_or_else(|e| e.into_inner()).iter().flatten().cloned().collect()
}

fn incomplete_scan() {
    #[cfg(test)]
    SKIPPED.with(|count| count.set(count.get() + 1));
    latch(WhatWasMissed::Locations, A_SCAN_WAS_INCOMPLETE.to_string());
    static NOTICE: std::sync::Once = std::sync::Once::new();
    NOTICE.call_once(|| eprintln!("{A_SCAN_WAS_INCOMPLETE}"));
}

fn excluded_folder(name: &std::ffi::OsStr) -> bool {
    name == ".git"
        || name == crate::reporting::PROJECT_SUBDIR
        || [
            "node_modules",
            ".venv",
            "venv",
            "site-packages",
            "target",
            "vendor",
            "dist",
            "build",
            "__pycache__",
            "testdata",
        ]
        .iter()
        .any(|skip| name == *skip)
}

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    modified: Option<std::time::SystemTime>,
    size: u64,
    inode: u64,
    changed: (i64, i64),
    resolved: Option<PathBuf>,
}

fn stamp(path: &Path) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::symlink_metadata(path).ok()?;
    Some(Stamp {
        modified: metadata.modified().ok(),
        size: metadata.len(),
        inode: metadata.ino(),
        changed: (metadata.ctime(), metadata.ctime_nsec()),
        resolved: metadata
            .file_type()
            .is_symlink()
            .then(|| std::fs::canonicalize(path).ok())
            .flatten(),
    })
}

#[derive(Clone)]
struct CachedFile {
    logical: Option<Stamp>,
    source: Option<Stamp>,
    bytes: usize,
    values: std::collections::BTreeSet<String>,
}

#[derive(Default)]
struct CachedProject {
    stamps: std::collections::BTreeMap<PathBuf, Option<Stamp>>,
    values: std::collections::BTreeSet<String>,
    files: std::collections::BTreeMap<PathBuf, CachedFile>,
}

type ProjectCacheKey = (PathBuf, Option<PathBuf>);
type ProjectCacheState = std::sync::Mutex<Option<CachedProject>>;
type ProjectCacheEntry = std::sync::Arc<ProjectCacheState>;

#[derive(Default)]
struct ProjectCacheRegistry {
    known: std::collections::BTreeMap<ProjectCacheKey, std::sync::Weak<ProjectCacheState>>,
    recent: std::collections::VecDeque<(ProjectCacheKey, ProjectCacheEntry)>,
}

fn project_cache_entry(project: &Path, private_root: Option<&Path>) -> ProjectCacheEntry {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<ProjectCacheRegistry>> = std::sync::OnceLock::new();
    let key = (project.to_path_buf(), private_root.map(Path::to_path_buf));
    let (entry, retired) = {
        let mut registry = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        registry.known.retain(|_, entry| entry.strong_count() > 0);
        let entry = registry.known.get(&key).and_then(std::sync::Weak::upgrade).unwrap_or_else(|| {
            let entry = std::sync::Arc::new(std::sync::Mutex::new(None));
            registry.known.insert(key.clone(), std::sync::Arc::downgrade(&entry));
            entry
        });
        let mut retired = Vec::new();
        if let Some(at) = registry.recent.iter().position(|(prior, _)| prior == &key) {
            retired.push(registry.recent.remove(at).unwrap());
        }
        registry.recent.push_back((key, entry.clone()));
        while registry.recent.len() > 16 {
            retired.push(registry.recent.pop_front().unwrap());
        }
        (entry, retired)
    };
    drop(retired);
    entry
}

pub(crate) fn project_values(
    project: &Path,
    private_root: Option<&Path>,
) -> Result<std::collections::BTreeSet<String>, String> {
    let entry = project_cache_entry(project, private_root);
    #[cfg(test)]
    probe_credential_cache_entry(project);
    let mut cache = entry.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut files = std::collections::BTreeMap::new();
    if let Some(held) = cache.take() {
        if held.stamps.iter().all(|(path, before)| stamp(path) == *before) {
            let values = held.values.clone();
            *cache = Some(held);
            return Ok(values);
        }
        files = held.files;
    }
    let mut refreshed = CachedProject { files, ..Default::default() };
    refreshed.stamps.insert(project.to_path_buf(), stamp(project));
    let values = collect_project_values(
        project,
        private_root,
        &mut refreshed.stamps,
        &mut refreshed.files,
    )?;
    refreshed.values = values.clone();
    *cache = Some(refreshed);
    Ok(values)
}

pub(crate) fn retain_values(
    held: &mut std::collections::BTreeSet<String>,
    found: std::collections::BTreeSet<String>,
) -> Vec<String> {
    let mut added = Vec::new();
    let mut bytes: usize = held.iter().map(String::len).sum();
    let mut overflow = 0;
    for value in found {
        if held.contains(&value) {
            continue;
        }
        if held.len() >= 4096 || bytes.saturating_add(value.len()) > 32 * 1024 * 1024 {
            overflow += 1;
            continue;
        }
        bytes += value.len();
        held.insert(value.clone());
        added.push(value);
    }
    let said = format!("Project credential retention limit: {overflow} new values were not added; earlier held values remain protected. The operator reduces active credential files or uses external credential storage, then starts a new session to collect them.");
    if overflow > 0 {
        latch(WhatWasMissed::Retention, said.clone());
    }
    static LAST_TOLD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    if LAST_TOLD.swap(overflow, std::sync::atomic::Ordering::SeqCst) != overflow && overflow > 0 {
        #[cfg(test)]
        OVERFLOWS_TOLD.with(|count| count.set(count.get() + 1));
        eprintln!("{said}");
    }
    added
}

pub(crate) fn share_candidate(path: &Path) -> bool {
    credential_name(path)
        && !path.parent().is_some_and(|parent| {
            parent
                .components()
                .any(|part| excluded_folder(part.as_os_str()))
        })
}

fn values_in_file(text: &str, path: &Path) -> Result<std::collections::BTreeSet<String>, ()> {
    let mut values = values_in_format(text, value_format(path))?;
    values.retain(|value| {
        value.contains('\n')
            || value.len() > 4096
            || !path
                .parent()
                .unwrap_or(Path::new("."))
                .join(value)
                .is_file()
    });
    Ok(values)
}

pub(crate) fn share_holds_values(path: &Path, content: &[u8]) -> bool {
    if !share_candidate(path) {
        return false;
    }
    std::str::from_utf8(content)
        .ok()
        .and_then(|text| values_in_file(text, path).ok())
        .is_some_and(|values| !values.is_empty())
}

#[cfg(test)]
type CredentialCollectionProbe = std::sync::Arc<dyn Fn() + Send + Sync>;

#[cfg(test)]
fn credential_collection_probes() -> &'static std::sync::Mutex<std::collections::BTreeMap<PathBuf, CredentialCollectionProbe>> {
    static PROBES: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeMap<PathBuf, CredentialCollectionProbe>>> = std::sync::OnceLock::new();
    PROBES.get_or_init(Default::default)
}

#[cfg(test)]
fn probe_credential_collection(project: &Path) {
    let probe = credential_collection_probes().lock().unwrap().get(project).cloned();
    if let Some(probe) = probe { probe(); }
}

#[cfg(test)]
fn credential_cache_entry_probes() -> &'static std::sync::Mutex<std::collections::BTreeMap<PathBuf, CredentialCollectionProbe>> {
    static PROBES: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeMap<PathBuf, CredentialCollectionProbe>>> = std::sync::OnceLock::new();
    PROBES.get_or_init(Default::default)
}

#[cfg(test)]
fn probe_credential_cache_entry(project: &Path) {
    let probe = credential_cache_entry_probes().lock().unwrap().get(project).cloned();
    if let Some(probe) = probe { probe(); }
}

fn collect_project_values(
    project: &Path,
    private_root: Option<&Path>,
    stamps: &mut std::collections::BTreeMap<PathBuf, Option<Stamp>>,
    file_cache: &mut std::collections::BTreeMap<PathBuf, CachedFile>,
) -> Result<std::collections::BTreeSet<String>, String> {
    let previous_files = std::mem::take(file_cache);
    #[cfg(test)]
    COLLECTIONS.with(|count| count.set(count.get() + 1));
    let mut values = std::collections::BTreeSet::new();
    if project.as_os_str().is_empty() {
        return Ok(values);
    }
    let project = match std::fs::canonicalize(project) {
        Ok(project) => project,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(values),
        Err(_) => {
            incomplete_scan();
            return Ok(values);
        }
    };
    let private_root =
        private_root.map(|path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()));
    if private_root.as_deref() == Some(project.as_path()) {
        return Ok(values);
    }
    let root = match crate::tools::beneath::directory_beneath(&project, &project) {
        Ok(root) => root,
        Err(_) => {
            incomplete_scan();
            return Ok(values);
        }
    };
    #[cfg(test)]
    probe_credential_collection(&project);
    let mut folders = vec![(root, PathBuf::new(), 0usize)];
    let mut files = Vec::new();
    let mut seen = 0usize;
    let mut bytes = 0usize;
    'walk: while let Some((directory, relative, depth)) = folders.pop() {
        let logical_folder = project.join(&relative);
        stamps.insert(logical_folder.clone(), stamp(&logical_folder));
        let held = crate::tools::beneath::descriptor_path(&directory);
        let described = match crate::storage::listing::HeldFolder::opened_at(&held) {
            Ok(folder) => folder,
            Err(_) => {
                incomplete_scan();
                continue;
            }
        };
        let entries = match std::fs::read_dir(&held) {
            Ok(entries) => entries,
            Err(_) => {
                incomplete_scan();
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    incomplete_scan();
                    continue;
                }
            };
            seen += 1;
            if seen > 200_000 {
                incomplete_scan();
                break 'walk;
            }
            let name = entry.file_name();
            let kind = match described.kind_of_entry(&name) {
                Ok(kind) => kind,
                Err(_) => {
                    incomplete_scan();
                    continue;
                }
            };
            if kind.is_dir() && excluded_folder(&name)
                || name == ".git"
                || name == crate::reporting::PROJECT_SUBDIR
            {
                continue;
            }
            let path = relative.join(&name);
            let logical = project.join(&path);
            if private_root
                .as_ref()
                .is_some_and(|root| logical.starts_with(root))
            {
                continue;
            }
            if kind.is_dir() {
                if depth >= 64 {
                    incomplete_scan();
                    continue;
                }
                match crate::tools::beneath::folder_beneath(&held, &held.join(&name)) {
                    Ok(child) => folders.push((child, path, depth + 1)),
                    Err(_) => incomplete_scan(),
                }
            } else if credential_name(&path) {
                stamps.insert(logical.clone(), stamp(&logical));
                files.push((path, kind.is_symlink()));
            }
        }
    }
    files.sort_by_key(|(path, _)| {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        (
            usize::from(!(name == ".env" || name.starts_with(".env.") || name == ".envrc")),
            path.clone(),
        )
    });
    for (path, symlink) in files {
        let name = path.file_name().unwrap();
        let parent = project.join(path.parent().unwrap_or(Path::new("")));
        let directory = match crate::tools::beneath::directory_beneath(&project, &parent) {
            Ok(directory) => directory,
            Err(_) => {
                incomplete_scan();
                continue;
            }
        };
        let held = crate::tools::beneath::descriptor_path(&directory);
        let resolved;
        let (base, source) = if symlink {
            resolved = match std::fs::canonicalize(held.join(name)) {
                Ok(target)
                    if target.starts_with(&project)
                        && !private_root
                            .as_ref()
                            .is_some_and(|root| target.starts_with(root))
                        && !target
                            .strip_prefix(&project)
                            .unwrap()
                            .components()
                            .any(|part| excluded_folder(part.as_os_str()))
                        && crate::sandbox::protected::protected_place_in_a_project(
                            target.parent().unwrap_or(&project),
                        )
                        .is_none() =>
                {
                    target
                }
                _ => {
                    incomplete_scan();
                    continue;
                }
            };
            stamps.insert(resolved.clone(), stamp(&resolved));
            (&project, resolved.clone())
        } else {
            (&held, held.join(name))
        };
        let logical_stamp = stamp(&project.join(&path));
        let source_stamp = stamp(&source);
        let cached = previous_files
            .get(&path)
            .filter(|cached| cached.logical == logical_stamp && cached.source == source_stamp);
        let cached = if let Some(cached) = cached {
            cached.clone()
        } else {
            #[cfg(test)]
            READS.with(|count| count.set(count.get() + 1));
            let content =
                match crate::tools::beneath::read_beneath_within(base, &source, 8 * 1024 * 1024) {
                    Ok(content) => content,
                    Err(_) => {
                        incomplete_scan();
                        continue;
                    }
                };
            let found = match std::str::from_utf8(&content) {
                Ok(text) => match values_in_file(text, &project.join(&path)) {
                    Ok(found) => found,
                    Err(_) => {
                        incomplete_scan();
                        continue;
                    }
                },
                Err(_) => {
                    incomplete_scan();
                    std::collections::BTreeSet::new()
                }
            };
            CachedFile {
                logical: logical_stamp,
                source: source_stamp,
                bytes: content.len(),
                values: found,
            }
        };
        bytes = bytes.saturating_add(cached.bytes);
        if bytes > 32 * 1024 * 1024 {
            incomplete_scan();
            return Ok(values);
        }
        let found = cached.values.clone();
        file_cache.insert(path.clone(), cached);
        for value in found {
            if values.len() >= 4096 && !values.contains(&value) {
                let said = format!(
                    "Project credential collection reached 4096 values while reading {}. The operator reduces active credentials or uses external credential storage; additional values may remain visible.",
                    project.join(&path).display()
                );
                eprintln!("{said}");
                latch(WhatWasMissed::Collection, said);
                return Ok(values);
            }
            values.insert(value);
        }
    }
    Ok(values)
}

pub(crate) fn seed(
    mut redactor: Redactor,
    project: &Path,
    private_root: Option<&Path>,
) -> Result<Redactor, String> {
    for value in project_values(project, private_root)? {
        redactor = redactor.with_known("project_credential", value);
    }
    Ok(redactor)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CredentialFixture(PathBuf);

    impl Drop for CredentialFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn space_for_credentials() -> bool {
        if let Some(reason) = crate::enforcement::scratch_short_of(8 * 1024 * 1024) {
            crate::enforcement::stood_down(
                "project credential fixtures",
                Some(&reason),
                "these library gates after the operator frees scratch space",
            );
            return false;
        }
        true
    }

    #[test]
    fn credential_names_include_the_missing_formats_and_leave_examples_visible() {
        for name in [
            ".env",
            ".env.production",
            ".envrc",
            "private.pem",
            "kubeconfig",
            "terraform.tfstate",
            "private.tfvars",
            "service-account-prod.json",
            ".netrc",
            "credentials.toml",
        ] {
            assert!(credential_name(Path::new(name)), "{name}");
        }
        for name in [
            ".env.example",
            ".env.sample",
            ".env.template",
            "private.example.pem",
            "service-account-template.json",
            "example.tfvars",
            "notes.md",
        ] {
            assert!(!credential_name(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn values_are_collected_across_assignment_structured_and_key_formats() {
        let key = crate::sandbox::redaction::private_key_fixture("orchardglasspebble");
        for text in [
            "SESSION_SALT=orchardglasspebble\nSHORT=tiny\n",
            "export SESSION_SALT='orchardglasspebble' # kept\n",
            "[service]\nsalt = \"orchardglasspebble\"\n",
            "{\"entries\":[{\"salt\":\"orchardglasspebble\"}]}",
            "users:\n  - user:\n      token: orchardglasspebble\n",
            "machine internal login account password orchardglasspebble\n",
            key.as_str(),
            "'orchardglasspebble'\n",
        ] {
            let values = values_in(text).unwrap();
            if text == "'orchardglasspebble'\n" {
                assert!(values.is_empty(), "unkeyed free text was held");
            } else {
                assert!(
                    values.contains("orchardglasspebble"),
                    "{text:?}: {values:?}"
                );
            }
            assert!(!values.contains("tiny"));
        }
    }

    #[test]
    fn quoted_credential_whitespace_remains_part_of_the_known_value() {
        let values = values_in(r#"export SALT="  orchardglasspebble  ""#).unwrap();
        assert!(values.contains("  orchardglasspebble  "));
        let values = values_in("export SALT='orchard\n  glasspebble'\n").unwrap();
        assert!(values.contains("orchard\n  glasspebble"));
    }

    #[test]
    fn escaped_quotes_in_exported_values_are_withheld_in_raw_and_decoded_forms() {
        let values = values_in(r#"export SESSION_SALT="orchard\"glasspebble""#).unwrap();
        assert!(values.contains(r#"orchard\"glasspebble"#));
        assert!(values.contains("orchard\"glasspebble"));
    }

    #[test]
    fn refreshed_values_and_old_values_are_held_without_changing_the_files() {
        if !space_for_credentials() {
            return;
        }
        let root = crate::storage::scratch::root().join(format!(
            "credential-refresh-{}",
            crate::session::live::new_id()
        ));
        let _cleanup = CredentialFixture(root.clone());
        std::fs::create_dir_all(root.join("nested")).unwrap();
        let path = root.join("nested/.env");
        std::fs::write(&path, "SALT=orchardglasspebble\n").unwrap();
        let initial = seed(Redactor::new(), &root, None).unwrap();
        assert!(
            !initial
                .redact("orchardglasspebble")
                .0
                .contains("orchardglasspebble")
        );
        std::fs::write(&path, "SALT=riverstonecopper\n").unwrap();
        let refreshed = seed(initial, &root, None).unwrap();
        for secret in ["orchardglasspebble", "riverstonecopper"] {
            assert!(!refreshed.redact(secret).0.contains(secret));
        }
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "SALT=riverstonecopper\n"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_named_key_inside_a_project_directory_is_also_withheld() {
        if !space_for_credentials() {
            return;
        }
        let root = crate::storage::scratch::root().join(format!(
            "credential-nested-key-{}",
            crate::session::live::new_id()
        ));
        let _cleanup = CredentialFixture(root.clone());
        std::fs::create_dir_all(root.join(".ssh")).unwrap();
        std::fs::write(root.join(".ssh/id_rsa"), "orchardglasspebble\n").unwrap();
        let redactor = seed(Redactor::new(), &root, None).unwrap();
        assert!(
            !redactor
                .redact("orchardglasspebble")
                .0
                .contains("orchardglasspebble")
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn private_data_is_excluded_without_losing_a_sibling_project_credential() {
        if !space_for_credentials() {
            return;
        }
        let root = crate::storage::scratch::root().join(format!(
            "credential-private-root-{}",
            crate::session::live::new_id()
        ));
        let _cleanup = CredentialFixture(root.clone());
        let private = root.join("nested/home");
        std::fs::create_dir_all(&private).unwrap();
        std::fs::write(private.join("fence.key"), [0xff; 32]).unwrap();
        std::fs::write(root.join("nested/.env"), "SALT=orchardglasspebble\n").unwrap();
        let redactor = seed(Redactor::new(), &root, Some(&private)).unwrap();
        assert!(
            !redactor
                .redact("orchardglasspebble")
                .0
                .contains("orchardglasspebble")
        );
        assert!(project_values(&private, Some(&private)).unwrap().is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_opaque_binary_key_remains_usable_without_collecting_unparsed_bytes() {
        if !space_for_credentials() {
            return;
        }
        let root = crate::storage::scratch::root().join(format!(
            "credential-binary-{}",
            crate::session::live::new_id()
        ));
        let _cleanup = CredentialFixture(root.clone());
        std::fs::create_dir_all(&root).unwrap();
        let content = [255, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
        std::fs::write(root.join("service.p12"), content).unwrap();
        let redactor = seed(Redactor::new(), &root, None).unwrap();
        let displayed = String::from_utf8_lossy(&content);
        assert_eq!(redactor.redact(&displayed).0, displayed);
        assert_eq!(std::fs::read(root.join("service.p12")).unwrap(), content);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ordinary_dependency_trees_links_and_public_certificates_leave_credentials_available() {
        if !space_for_credentials() {
            return;
        }
        let root = crate::storage::scratch::root().join(format!(
            "credential-layout-{}",
            crate::session::live::new_id()
        ));
        let _cleanup = CredentialFixture(root.clone());
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(".env"), "TOKEN=orchardglasspebble").unwrap();
        for folder in [
            "node_modules",
            ".venv",
            "venv",
            "site-packages",
            "target",
            "vendor",
            "dist",
            "build",
            "__pycache__",
        ] {
            std::fs::create_dir(root.join(folder)).unwrap();
            std::fs::write(
                root.join(folder).join(".env"),
                "TOKEN=excludeddependencyvalue",
            )
            .unwrap();
        }
        let certificates = (0..4200).map(|index| format!("-----BEGIN CERTIFICATE-----\npubliccertificate{index}\n-----END CERTIFICATE-----\n")).collect::<String>();
        std::fs::write(root.join("ca.pem"), certificates).unwrap();
        let values = project_values(&root, None).unwrap();
        assert!(values.contains("orchardglasspebble"));
        assert!(!values.contains("excludeddependencyvalue"));
        assert!(
            !values
                .iter()
                .any(|value| value.contains("publiccertificate"))
        );
        std::fs::write(root.join("shared.txt"), "LINKED=linkedcredentialvalue").unwrap();
        std::os::unix::fs::symlink("shared.txt", root.join(".env.local")).unwrap();
        std::os::unix::fs::symlink("/dev/zero", root.join("outside.pem")).unwrap();
        let values = project_values(&root, None).unwrap();
        assert!(!values.contains("linkedcredentialvalue") && values.contains("orchardglasspebble"));
        std::fs::write(
            root.join("shared.txt"),
            "LINKED_TOKEN=linkedcredentialvalue",
        )
        .unwrap();
        let values = project_values(&root, None).unwrap();
        assert!(values.contains("linkedcredentialvalue") && values.contains("orchardglasspebble"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_unreadable_unrelated_folder_does_not_disable_credential_redaction() {
        if !space_for_credentials() {
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!(
            "credential-permissions-{}",
            crate::session::live::new_id()
        ));
        let _cleanup = CredentialFixture(root.clone());
        std::fs::create_dir_all(root.join("pgdata")).unwrap();
        std::fs::write(root.join(".env"), "TOKEN=orchardglasspebble").unwrap();
        std::fs::set_permissions(root.join("pgdata"), std::fs::Permissions::from_mode(0o000))
            .unwrap();
        let result = project_values(&root, None);
        std::fs::set_permissions(root.join("pgdata"), std::fs::Permissions::from_mode(0o700))
            .unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(result.unwrap().contains("orchardglasspebble"));
    }

    #[test]
    fn scalar_credential_files_keep_values_without_hiding_short_fields() {
        if !space_for_credentials() {
            return;
        }
        let root = crate::storage::scratch::root().join(format!(
            "credential-scalars-{}",
            crate::session::live::new_id()
        ));
        let _cleanup = CredentialFixture(root.clone());
        std::fs::create_dir_all(&root).unwrap();
        let mut wrong = Vec::new();
        for (name, text, secret) in [
            ("secrets.yaml", "'orchardglasspebble'\n", None),
            ("secrets.yaml", "orchard glasspebble\n", None),
            ("secrets.yaml", "SHORT=tiny\n", None),
            (
                "private.key",
                "orchardglasspebble==\n",
                Some("orchardglasspebble=="),
            ),
            (
                ".vault-token",
                "orchardglasspebble==\n",
                Some("orchardglasspebble=="),
            ),
            (
                "secrets.json",
                r#"{"value":"orchard\"glasspebble"}"#,
                Some("orchard\"glasspebble"),
            ),
            (
                "credentials.toml",
                r#"salt = "orchard\"glasspebble""#,
                Some("orchard\"glasspebble"),
            ),
            (".env", r#"TOKEN='["tiny"]'"#, Some("[\"tiny\"]")),
            (".env", "SHORT=tiny\n", None),
            ("secrets.yaml", "'shorter'\n", None),
            ("secrets.json", "[\"tiny\"]", None),
            ("secrets.json", r#""shorter""#, None),
            ("credentials.toml", r#"items = ["tiny"]"#, None),
            ("private.tfvars", r#"items = ["tiny"]"#, None),
            ("secrets.yaml", "['tiny']", None),
            (".env", r#"export SALT="abc\"def""#, None),
        ] {
            let path = root.join(name);
            std::fs::write(&path, text).unwrap();
            let values = project_values(&root, None).unwrap();
            let redactor = seed(Redactor::new(), &root, None).unwrap();
            match secret {
                Some(secret) => {
                    if !values.contains(secret) {
                        wrong.push(format!("{name}: scalar value was not collected"));
                    }
                    if redactor.redact(secret).0 != "[REDACTED:project_credential]" {
                        wrong.push(format!("{name}: scalar value was not fully withheld"));
                    }
                    let encoded = serde_json::to_string(secret).unwrap();
                    let encoded = encoded
                        .strip_prefix('"')
                        .unwrap()
                        .strip_suffix('"')
                        .unwrap();
                    if text.contains(encoded) && redactor.redact(text).0.contains(encoded) {
                        wrong.push(format!("{name}: serialized value was not withheld"));
                    }
                }
                None => {
                    if redactor.redact(text).0 != text {
                        wrong.push(format!("{name}: an under-eight-character field was hidden by its surrounding syntax"));
                    }
                }
            }
            std::fs::remove_file(path).unwrap();
        }
        eprintln!(
            "measured scalar/string credential documents, their serialized values and short-field controls"
        );
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn overlapping_project_values_are_wholly_withheld_including_after_rotation() {
        if !space_for_credentials() {
            return;
        }
        let root = crate::storage::scratch::root().join(format!(
            "credential-overlap-{}",
            crate::session::live::new_id()
        ));
        let _cleanup = CredentialFixture(root.clone());
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join(".env");
        let mut wrong = Vec::new();
        for (short, long) in [
            ("postgres", "postgres1234"),
            ("orchardglasspebble", "orchardglasspebbleextension"),
        ] {
            std::fs::write(&path, format!("OLD={short}\nNEW={long}\n")).unwrap();
            let redactor = seed(Redactor::new(), &root, None).unwrap();
            if redactor.redact(long).0 != long {
                wrong.push("simultaneous values left a credential suffix visible");
            }
            std::fs::write(&path, format!("VALUE={short}\n")).unwrap();
            let held = seed(Redactor::new(), &root, None).unwrap();
            std::fs::write(&path, format!("VALUE={long}\n")).unwrap();
            let refreshed = seed(held, &root, None).unwrap();
            if refreshed.redact(long).0 != long {
                wrong.push("rotation left a credential suffix visible");
            }
        }
        for (short, long) in [
            ("postgres", "postgres1234"),
            ("orchardglasspebble", "orchardglasspebbleextension"),
        ] {
            std::fs::write(&path, format!("OLD_KEY={short}\nNEW_KEY={long}\n")).unwrap();
            assert_eq!(
                seed(Redactor::new(), &root, None).unwrap().redact(long).0,
                "[REDACTED:project_credential]"
            );
            std::fs::write(&path, format!("API_KEY={short}\n")).unwrap();
            let held = seed(Redactor::new(), &root, None).unwrap();
            std::fs::write(&path, format!("API_KEY={long}\n")).unwrap();
            assert_eq!(
                seed(held, &root, None).unwrap().redact(long).0,
                "[REDACTED:project_credential]"
            );
        }
        eprintln!("measured two overlapping value pairs both together and across rotation");
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn an_external_credential_link_is_skipped_without_reading_its_target() {
        if !space_for_credentials() {
            return;
        }
        let root = crate::storage::scratch::root().join(format!(
            "credential-link-{}",
            crate::session::live::new_id()
        ));
        let _cleanup = CredentialFixture(root.clone());
        std::fs::create_dir_all(&root).unwrap();
        std::os::unix::fs::symlink("/dev/zero", root.join(".env")).unwrap();
        assert!(project_values(&root, None).unwrap().is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}

fn redact_map(redactor: &Redactor, fields: &mut serde_json::Map<String, serde_json::Value>) {
    let mut held = serde_json::Map::from_iter([(
        "fields".to_string(),
        serde_json::Value::Object(std::mem::take(fields)),
    )]);
    crate::sandbox::redaction::redact_payload(redactor, &mut held);
    *fields = match held.remove("fields").unwrap() {
        serde_json::Value::Object(fields) => fields,
        _ => unreachable!(),
    };
}

pub(crate) fn redact_provider_content(
    redactor: &Redactor,
    redacted_plain_text: &str,
    provider_content: &mut Option<crate::gateway::ProviderContent>,
) {
    let mut use_plain_content = false;
    if let Some(content) = provider_content {
        let (anthropic, blocks) = match content {
            crate::gateway::ProviderContent::Anthropic(blocks) => (true, blocks),
            crate::gateway::ProviderContent::Gemini(blocks) => (false, blocks),
        };
        let mut dropped = false;
        let mut replace_visible_text = false;
        let mut replace_calls = false;
        blocks.retain_mut(|block| {
            let signed = if anthropic {
                matches!(block.get("type").and_then(serde_json::Value::as_str), Some("thinking" | "redacted_thinking"))
            } else {
                block.get("thoughtSignature").is_some()
            };
            if anthropic && signed { return true; }
            let mut held = serde_json::Map::from_iter([("block".to_string(), if signed { block.clone() } else { block.take() })]);
            crate::sandbox::redaction::redact_payload(redactor, &mut held);
            let redacted = held.remove("block").unwrap();
            if signed {
                if redacted != *block {
                    dropped = true;
                    if !anthropic {
                        replace_calls |= block.get("functionCall").is_some();
                        replace_visible_text |= block.get("text").is_some() && block.get("thought").and_then(serde_json::Value::as_bool) != Some(true);
                    }
                    return false;
                }
            } else {
                *block = redacted;
            }
            true
        });
        if dropped || anthropic {
            if replace_visible_text && !replace_calls {
                blocks.retain(|block| block.get("thoughtSignature").is_some() || block.get("thought").and_then(serde_json::Value::as_bool) == Some(true) || block.get("text").is_none());
                let mut remaining = redacted_plain_text;
                let mut rebuilt = Vec::new();
                let mut consistent = true;
                for block in blocks.iter() {
                    if block.get("thought").and_then(serde_json::Value::as_bool) != Some(true)
                        && let Some(text) = block.get("text").and_then(serde_json::Value::as_str).filter(|text| !text.is_empty())
                    {
                        let Some((before, after)) = remaining.split_once(text) else { consistent = false; break; };
                        if !before.is_empty() { rebuilt.push(serde_json::json!({"text": before})); }
                        rebuilt.push(block.clone());
                        remaining = after;
                    } else { rebuilt.push(block.clone()); }
                }
                if consistent {
                    if !remaining.is_empty() { rebuilt.push(serde_json::json!({"text": remaining})); }
                    *blocks = rebuilt;
                } else if !redacted_plain_text.is_empty() {
                    blocks.push(serde_json::json!({"text": redacted_plain_text}));
                }
            }
            use_plain_content = replace_calls || blocks.is_empty();
            if !use_plain_content && !redacted_plain_text.is_empty()
                && !blocks.iter().any(|block| block.get("thought").and_then(serde_json::Value::as_bool) != Some(true) && block.get("text").and_then(serde_json::Value::as_str).is_some_and(|text| !text.is_empty()))
            {
                blocks.push(if anthropic {
                    serde_json::json!({"type": "text", "text": redacted_plain_text})
                } else {
                    serde_json::json!({"text": redacted_plain_text})
                });
            }
        }
    }
    if use_plain_content { *provider_content = None; }
}

pub(crate) fn redact_request(redactor: &Redactor, request: &mut crate::gateway::CompletionRequest) {
    for message in &mut request.messages {
        message.content = redactor.redact(&message.content).0;
        if let Some(from) = &mut message.said_by {
            *from = redactor.redact(from).0;
        }
        if let Some(id) = &mut message.call_id {
            *id = redactor.redact(id).0;
        }
        for call in &mut message.tool_calls {
            call.tool = redactor.redact(&call.tool).0;
            call.call_id = redactor.redact(&call.call_id).0;
            redact_map(redactor, &mut call.args);
        }
        redact_provider_content(redactor, &message.content, &mut message.provider_content);
    }
    for tool in &mut request.tools {
        let mut held = serde_json::Map::from_iter([("tool".to_string(), tool.take())]);
        crate::sandbox::redaction::redact_payload(redactor, &mut held);
        *tool = held.remove("tool").unwrap();
    }
    for stop in &mut request.stop {
        *stop = redactor.redact(stop).0;
    }
    redact_map(redactor, &mut request.extra);
}

pub(crate) struct Model<'a> {
    pub(crate) inner: &'a dyn crate::gateway::BackendAdapter,
    pub(crate) project: &'a Path,
    pub(crate) private_root: &'a Path,
    pub(crate) redactor: &'a Redactor,
}

impl crate::gateway::BackendAdapter for Model<'_> {
    fn id(&self) -> &str {
        self.inner.id()
    }

    fn endpoint(&self) -> crate::gateway::EndpointIdentity {
        self.inner.endpoint()
    }

    fn complete(
        &self,
        mut request: crate::gateway::CompletionRequest,
    ) -> crate::gateway::BoxStream<
        '_,
        Result<crate::gateway::StreamChunk, crate::gateway::AdapterError>,
    > {
        let redactor = match seed(self.redactor.clone(), self.project, Some(self.private_root)) {
            Ok(redactor) => redactor,
            Err(why) => {
                return Box::pin(tokio_stream::iter([Err(
                    crate::gateway::AdapterError::InvalidRequest(why),
                )]));
            }
        };
        redact_request(&redactor, &mut request);
        self.inner.complete(request)
    }

    fn list_models(
        &self,
    ) -> crate::gateway::BoxFuture<
        '_,
        Result<Vec<crate::gateway::ModelInfo>, crate::gateway::AdapterError>,
    > {
        self.inner.list_models()
    }

    fn health_check(
        &self,
    ) -> crate::gateway::BoxFuture<'_, Result<bool, crate::gateway::AdapterError>> {
        self.inner.health_check()
    }

    fn capabilities(&self) -> crate::gateway::AdapterCapabilities {
        self.inner.capabilities()
    }

    fn attempt_timeout(&self) -> Option<std::time::Duration> {
        self.inner.attempt_timeout()
    }
}

#[cfg(test)]
mod request_tests {
    use super::*;
    fn signed_block(gemini: bool, text: &str, signature: &str) -> serde_json::Value {
        if gemini {
            serde_json::json!({"text": text, "thought": true, "thoughtSignature": signature})
        } else {
            serde_json::json!({"type": "thinking", "thinking": text, "signature": signature})
        }
    }

    fn signed_request(gemini: bool, blocks: Vec<serde_json::Value>) -> crate::gateway::CompletionRequest {
        let mut message = crate::gateway::Message::new(crate::gateway::Role::Assistant, "answer orchardglasspebble");
        message.provider_content = Some(if gemini {
            crate::gateway::ProviderContent::Gemini(blocks)
        } else {
            crate::gateway::ProviderContent::Anthropic(blocks)
        });
        crate::gateway::CompletionRequest::new("test/model", vec![message])
    }

    fn wire_request(gemini: bool, request: &crate::gateway::CompletionRequest) -> serde_json::Value {
        if gemini {
            crate::gateway::vendors::gemini(request)
        } else {
            crate::gateway::vendors::anthropic(request, false)
        }
    }

    #[test]
    fn signed_provider_blocks_follow_the_provider_replay_policy() {
        let secret = "orchardglasspebble";
        let redactor = Redactor::new().with_known("project_credential", secret);
        for gemini in [false, true] {
            let unchanged = signed_block(gemini, "reasoning kept as sent", "preserved-signature");
            let mut changed_blocks = vec![
                signed_block(gemini, secret, "original-signature"),
                signed_block(gemini, "reasoning kept as sent", secret),
            ];
            if !gemini { changed_blocks.push(serde_json::json!({"type": "redacted_thinking", "data": secret})); }
            for changed in changed_blocks {
                let text = if gemini { serde_json::json!({"text": secret}) } else { serde_json::json!({"type": "text", "text": secret}) };
                let original = changed.clone();
                let mut request = signed_request(gemini, vec![changed, unchanged.clone(), text]);
                redact_request(&redactor, &mut request);
                let blocks = match request.messages[0].provider_content.as_ref().unwrap() {
                    crate::gateway::ProviderContent::Anthropic(blocks) | crate::gateway::ProviderContent::Gemini(blocks) => blocks,
                };
                if !gemini {
                    assert_eq!(blocks.len(), 3);
                    assert_eq!(serde_json::to_vec(&blocks[0]).unwrap(), serde_json::to_vec(&original).unwrap());
                    assert_eq!(serde_json::to_vec(&blocks[1]).unwrap(), serde_json::to_vec(&unchanged).unwrap());
                    assert_eq!(blocks[2]["text"], "[REDACTED:project_credential]");
                    assert_eq!(request.messages[0].content, "answer [REDACTED:project_credential]");
                    continue;
                }
                assert_eq!(blocks.len(), 2, "a signed provider block was edited and retained");
                assert_eq!(serde_json::to_vec(&blocks[0]).unwrap(), serde_json::to_vec(&unchanged).unwrap(), "an unchanged signed provider block was rewritten");
                assert_eq!(blocks[1]["text"], "[REDACTED:project_credential]");
                assert_eq!(request.messages[0].content, "answer [REDACTED:project_credential]");
                let wire = wire_request(gemini, &request).to_string();
                assert!(!wire.contains(secret), "the provider wire retained a credential");
                assert!(wire.contains("preserved-signature") && wire.contains("REDACTED"));
            }
        }
        eprintln!("measured Anthropic exact replay and Gemini changed-block removal with exact unchanged controls");
    }

    #[test]
    fn gemini_signatures_protect_text_and_function_parts_without_thought_flags() {
        let redactor = Redactor::new().with_known("project_credential", "orchardglasspebble");
        for changed in [
            serde_json::json!({"text": "orchardglasspebble", "thoughtSignature": "original-signature"}),
            serde_json::json!({"functionCall": {"name": "lookup", "args": {"query": "orchardglasspebble"}}, "thoughtSignature": "original-signature"}),
        ] {
            let unchanged = serde_json::json!({"functionCall": {"name": "lookup", "args": {"query": "ordinary"}}, "thoughtSignature": "preserved-signature"});
            let changed_call = changed.get("functionCall").is_some();
            let mut request = signed_request(true, vec![changed, unchanged.clone()]);
            redact_request(&redactor, &mut request);
            if changed_call {
                assert!(request.messages[0].provider_content.is_none(), "changed signed calls require canonical fallback");
                assert!(!wire_request(true, &request).to_string().contains("original-signature"));
                continue;
            }
            let Some(crate::gateway::ProviderContent::Gemini(blocks)) = &request.messages[0].provider_content else { panic!("the unchanged signed function part was lost"); };
            assert_eq!(blocks.len(), 2);
            assert_eq!(serde_json::to_vec(&blocks[0]).unwrap(), serde_json::to_vec(&unchanged).unwrap());
            assert_eq!(blocks[1]["text"], "answer [REDACTED:project_credential]");
            let wire = wire_request(true, &request).to_string();
            assert!(!wire.contains("original-signature") && wire.contains("preserved-signature"));
        }
    }

    #[test]
    fn removing_signed_visible_text_keeps_the_full_plain_answer() {
        let redactor = Redactor::new().with_known("project_credential", "orchardglasspebble");
        let mut request = signed_request(true, vec![
            serde_json::json!({"text": "answer orchardglasspebble", "thoughtSignature": "original-signature"}),
            serde_json::json!({"text": " with an unsigned tail"}),
        ]);
        request.messages[0].content = "answer orchardglasspebble with an unsigned tail".into();
        redact_request(&redactor, &mut request);
        let wire = wire_request(true, &request);
        let text = wire["contents"][0]["parts"].as_array().unwrap().iter().filter_map(|part| part.get("text").and_then(serde_json::Value::as_str)).collect::<String>();
        assert_eq!(text, "answer [REDACTED:project_credential] with an unsigned tail");
        assert!(!wire.to_string().contains("original-signature"));
    }

    #[test]
    fn unchanged_signed_visible_text_stays_between_the_full_redacted_answer_pieces() {
        let redactor = Redactor::new().with_known("project_credential", "orchardglasspebble");
        let unchanged = serde_json::json!({"text": " middle", "thoughtSignature": "preserved-signature"});
        let mut request = signed_request(true, vec![
            serde_json::json!({"text": "answer orchardglasspebble", "thoughtSignature": "original-signature"}),
            unchanged.clone(),
            serde_json::json!({"text": " with an unsigned tail"}),
        ]);
        request.messages[0].content = "answer orchardglasspebble middle with an unsigned tail".into();
        redact_request(&redactor, &mut request);
        let wire = wire_request(true, &request);
        let parts = wire["contents"][0]["parts"].as_array().unwrap();
        let text = parts.iter().filter_map(|part| part.get("text").and_then(serde_json::Value::as_str)).collect::<String>();
        assert_eq!(text, "answer [REDACTED:project_credential] middle with an unsigned tail");
        let kept = parts.iter().find(|part| part.get("thoughtSignature").is_some()).unwrap();
        assert_eq!(serde_json::to_vec(kept).unwrap(), serde_json::to_vec(&unchanged).unwrap());
        assert!(!wire.to_string().contains("original-signature"));
    }

    #[test]
    fn removing_a_changed_signed_call_preserves_call_and_result_correlation() {
        let redactor = Redactor::new().with_known("project_credential", "orchardglasspebble");
        let mut request = signed_request(true, vec![
            serde_json::json!({"functionCall": {"name": "Read", "id": "opaque-first", "args": {"query": "orchardglasspebble"}}, "thoughtSignature": "original-signature"}),
            serde_json::json!({"functionCall": {"name": "Read", "id": "opaque-second", "args": {"query": "ordinary"}}, "thoughtSignature": "preserved-signature"}),
        ]);
        request.messages[0].content.clear();
        request.messages[0].tool_calls = vec![
            crate::gateway::ToolCall { tool: "Read".into(), call_id: "Read#first".into(), args: serde_json::Map::from_iter([("query".into(), serde_json::json!("orchardglasspebble"))]) },
            crate::gateway::ToolCall { tool: "Read".into(), call_id: "Read#second".into(), args: serde_json::Map::from_iter([("query".into(), serde_json::json!("ordinary"))]) },
        ];
        request.messages.push(crate::gateway::Message::tool_result("Read#second", "second result"));
        request.messages.push(crate::gateway::Message::tool_result("Read#first", "first result"));
        redact_request(&redactor, &mut request);
        let wire = wire_request(true, &request);
        let calls = wire["contents"][0]["parts"].as_array().unwrap().iter().filter_map(|part| part.get("functionCall")).collect::<Vec<_>>();
        assert_eq!(calls.len(), 2, "a tool call was lost while its result remained");
        assert_eq!(calls[0]["args"]["query"], "[REDACTED:project_credential]");
        assert_eq!(wire["contents"][1]["parts"][0]["functionResponse"].get("id"), calls[1].get("id"));
        assert_eq!(wire["contents"][2]["parts"][0]["functionResponse"].get("id"), calls[0].get("id"));
        assert!(!wire.to_string().contains("original-signature"));
    }

    #[test]
    fn signed_provider_replay_preserves_plain_replies_on_the_provider_wire() {
        let redactor = Redactor::new().with_known("project_credential", "orchardglasspebble");
        for gemini in [false, true] {
            for keep_unchanged in [false, true] {
                let mut blocks = vec![signed_block(gemini, "orchardglasspebble", "original-signature")];
                if keep_unchanged { blocks.push(signed_block(gemini, "reasoning kept as sent", "preserved-signature")); }
                let mut request = signed_request(gemini, blocks);
                redact_request(&redactor, &mut request);
                let wire = wire_request(gemini, &request).to_string();
                assert!(wire.contains("answer [REDACTED:project_credential]"), "dropping signed blocks lost the redacted plain reply: {wire}");
                if gemini { assert!(!wire.contains("original-signature") && !wire.contains("orchardglasspebble")); }
                else { assert!(wire.contains("original-signature") && wire.contains("orchardglasspebble")); }
                assert_eq!(wire.contains("preserved-signature"), keep_unchanged);
            }
        }
    }

    struct SamplingStub(std::sync::Mutex<Option<crate::gateway::CompletionRequest>>);

    impl crate::gateway::BackendAdapter for SamplingStub {
        fn endpoint(&self) -> crate::gateway::EndpointIdentity { crate::gateway::EndpointIdentity::of_adapter_and_base_url("SamplingStub", "test://samplingstub") }
        fn id(&self) -> &str { "stub" }
        fn complete(&self, request: crate::gateway::CompletionRequest) -> crate::gateway::BoxStream<'_, Result<crate::gateway::StreamChunk, crate::gateway::AdapterError>> {
            *self.0.lock().unwrap() = Some(request);
            Box::pin(tokio_stream::empty())
        }
        fn list_models(&self) -> crate::gateway::BoxFuture<'_, Result<Vec<crate::gateway::ModelInfo>, crate::gateway::AdapterError>> { Box::pin(async { Ok(Vec::new()) }) }
        fn health_check(&self) -> crate::gateway::BoxFuture<'_, Result<bool, crate::gateway::AdapterError>> { Box::pin(async { Ok(true) }) }
        fn capabilities(&self) -> crate::gateway::AdapterCapabilities { crate::gateway::AdapterCapabilities::for_adapter(crate::gateway::AdapterId::AnthropicNative) }
    }

    struct SamplingFixture(std::path::PathBuf);

    impl Drop for SamplingFixture {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    #[test]
    fn sampling_models_apply_provider_replay_policy_and_redact_plain_text() {
        use crate::gateway::BackendAdapter;
        if let Some(reason) = crate::enforcement::scratch_short_of(8 * 1024 * 1024) {
            crate::enforcement::stood_down("signed sampling request fixture", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = crate::storage::scratch::root().join(format!("signed-request-{}", crate::session::live::new_id()));
        let _cleanup = SamplingFixture(root.clone());
        std::fs::create_dir_all(&root).unwrap();
        let redactor = Redactor::new().with_known("project_credential", "orchardglasspebble");
        let stub = SamplingStub(std::sync::Mutex::new(None));
        let model = Model { inner: &stub, project: &root, private_root: &root, redactor: &redactor };
        for gemini in [false, true] {
            let request = signed_request(gemini, vec![signed_block(gemini, "orchardglasspebble", "original-signature")]);
            drop(model.complete(request));
            let captured = stub.0.lock().unwrap().take().expect("the sampling adapter was never reached");
            let wire = wire_request(gemini, &captured).to_string();
            assert!(wire.contains("answer [REDACTED:project_credential]"), "sampling lost the redacted plain reply: {wire}");
            assert_eq!(captured.messages[0].content, "answer [REDACTED:project_credential]");
            if gemini { assert!(!wire.contains("original-signature") && !wire.contains("orchardglasspebble")); }
            else { assert!(wire.contains("original-signature") && wire.contains("orchardglasspebble")); }
        }
        eprintln!("measured two sampling requests through a local stub; no live provider call");
    }

    #[test]
    fn project_values_are_withheld_from_every_textual_request_field() {
        let secret = "orchardglasspebble";
        let redactor = Redactor::new().with_known("project_credential", secret);
        let mut message = crate::gateway::Message::new(crate::gateway::Role::System, secret);
        message.tool_calls.push(crate::gateway::ToolCall {
            tool: "Read".into(),
            call_id: "read".into(),
            args: serde_json::Map::from_iter([(secret.into(), serde_json::Value::from(secret))]),
        });
        message.provider_content = Some(crate::gateway::ProviderContent::Anthropic(vec![
            serde_json::json!({"text":secret}),
        ]));
        let mut request = crate::gateway::CompletionRequest::new("test/model", vec![message]);
        request
            .tools
            .push(serde_json::json!({"description": secret}));
        request
            .extra
            .insert("field".into(), serde_json::Value::from(secret));
        redact_request(&redactor, &mut request);
        assert!(!format!("{request:?}").contains(secret));
        assert!(format!("{request:?}").contains("REDACTED"));
    }
}

#[cfg(test)]
mod selective_tests {
    use super::*;

    #[test]
    fn quoted_private_keys_do_not_consume_later_assignments() {
        for quote in ['\'', '"'] {
            let pem = crate::sandbox::redaction::private_key_fixture("orchardglasspebble");
            let text = format!(
                "JWT_KEY={quote}{}{quote}\nSTRIPE_SECRET=riverstonecopper\nDB_PASSWORD=meadowcopperglass\n",
                pem.trim_end()
            );
            let values = values_in(&text).unwrap();
            for secret in [
                "orchardglasspebble",
                "riverstonecopper",
                "meadowcopperglass",
            ] {
                assert!(
                    values.contains(secret),
                    "quoted key lost {secret}: {values:?}"
                );
            }
        }
    }

    #[test]
    fn ordinary_configuration_is_visible_and_secret_fields_are_held() {
        let text = "NODE_ENV=production\nDB_HOST=localhost\nDB_USER=postgres\nAPP_ENV=development\nHOST=127.0.0.1\nDB_PASSWORD=password\nAPI_SECRET=orchardglasspebble\n";
        let values = values_in(text).unwrap();
        assert!(values.contains("orchardglasspebble"));
        for public in [
            "production",
            "localhost",
            "postgres",
            "development",
            "127.0.0.1",
            "password",
        ] {
            assert!(
                !values.contains(public),
                "ordinary value was held: {public}"
            );
        }
        let json = r#"{"type":"service_account","token_uri":"https://accounts.example/token","private_key":"orchardglasspebble","project_id":"production"}"#;
        let values = values_in(json).unwrap();
        assert!(values.contains("orchardglasspebble"));
        for public in [
            "service_account",
            "https://accounts.example/token",
            "production",
        ] {
            assert!(
                !values.contains(public),
                "public structured field was held: {public}"
            );
        }
    }

    #[test]
    fn an_operator_allow_entry_exempts_a_project_value() {
        let value = "orchardglasspebble";
        let config =
            crate::config::from_str_for_test(&format!("[redaction]\nallow = [{:?}]\n", value));
        let redactor = Redactor::new()
            .with_known("project_credential", value)
            .allow_from_config(&config);
        assert_eq!(redactor.redact(value).0, value);
        assert!(redactor.locate(value).is_none());
        assert!(redactor.each_found(value).is_empty());
    }
}

#[cfg(test)]
thread_local! { static COLLECTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; static SKIPPED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; static OVERFLOWS_TOLD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[cfg(test)]
mod change_tests {
    use super::*;

    struct CollectionProbe(PathBuf);

    impl Drop for CollectionProbe {
        fn drop(&mut self) { credential_collection_probes().lock().unwrap().remove(&self.0); }
    }

    struct CacheEntryProbe(PathBuf);

    impl Drop for CacheEntryProbe {
        fn drop(&mut self) { credential_cache_entry_probes().lock().unwrap().remove(&self.0); }
    }

    struct CollectionWorkers {
        release: Option<std::sync::mpsc::Sender<()>>,
        workers: Vec<std::thread::JoinHandle<()>>,
    }

    impl CollectionWorkers {
        fn spawn<T: Send + 'static>(&mut self, work: impl FnOnce() -> T + Send + 'static) -> std::sync::mpsc::Receiver<T> {
            let (result, received) = std::sync::mpsc::channel();
            self.workers.push(std::thread::spawn(move || { let _ = result.send(work()); }));
            received
        }

        fn finish(mut self) -> bool {
            if let Some(release) = self.release.take() { let _ = release.send(()); }
            let mut joined = true;
            for worker in self.workers.drain(..) { joined = worker.join().is_ok() && joined; }
            joined
        }
    }

    impl Drop for CollectionWorkers {
        fn drop(&mut self) {
            if let Some(release) = self.release.take() { let _ = release.send(()); }
            for worker in self.workers.drain(..) { let _ = worker.join(); }
        }
    }

    struct CredentialWalkFixture(PathBuf);

    impl Drop for CredentialWalkFixture {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    #[test]
    fn one_projects_collection_does_not_block_another_projects_refresh() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4 * 1024 * 1024) {
            crate::enforcement::stood_down("independent credential refresh fixtures", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let root = crate::storage::scratch::root().join(format!("credential-walk-lock-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let _fixture = CredentialWalkFixture(root.clone());
        let slow = root.join("held-project");
        let other = root.join("independent-project");
        std::fs::create_dir_all(&slow).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(slow.join(".env"), "TOKEN=orchardglasspebble\n").unwrap();
        std::fs::write(other.join(".env"), "TOKEN=riverstonecopperx\n").unwrap();
        let (entered, arrival) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let released = std::sync::Mutex::new(released);
        let owner_released = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let release_observed = owner_released.clone();
        credential_collection_probes().lock().unwrap().insert(slow.clone(), std::sync::Arc::new(move || {
            let _ = entered.send(());
            release_observed.store(released.lock().unwrap().recv_timeout(std::time::Duration::from_secs(20)).is_ok(), std::sync::atomic::Ordering::SeqCst);
        }));
        let _probe = CollectionProbe(slow.clone());
        let mut workers = CollectionWorkers { release: Some(release), workers: Vec::new() };
        let first = workers.spawn(move || project_values(&slow, None));
        let reached_collection = arrival.recv_timeout(std::time::Duration::from_secs(5)).is_ok();
        let (completed, completion) = std::sync::mpsc::channel();
        let second = workers.spawn(move || {
            let values = project_values(&other, None);
            let _ = completed.send(());
            values
        });
        let independent_before_release = completion.recv_timeout(std::time::Duration::from_secs(5)).is_ok();
        let joined = workers.finish();
        let first = first.recv().unwrap().unwrap();
        let second = second.recv().unwrap().unwrap();
        assert!(joined, "a credential refresh worker panicked");
        assert!(owner_released.load(std::sync::atomic::Ordering::SeqCst), "the actual collection barrier expired before the owner released it");
        assert!(reached_collection, "the actual held-project walk never reached its private barrier");
        assert!(first.contains("orchardglasspebble"));
        assert!(second.contains("riverstonecopperx"));
        assert!(independent_before_release, "an unrelated project refresh needed the held-project walk to release the process-wide cache guard");
        eprintln!("measured independent actual credential refresh completion before releasing the held collection");
    }

    #[test]
    fn an_inflight_project_keeps_one_collection_across_other_project_evictions() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4 * 1024 * 1024) {
            crate::enforcement::stood_down("credential cache eviction fixtures", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let root = crate::storage::scratch::root().join(format!("credential-cache-eviction-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let _fixture = CredentialWalkFixture(root.clone());
        let held = root.join("held-project");
        std::fs::create_dir_all(&held).unwrap();
        std::fs::write(held.join(".env"), "TOKEN=orchardglasspebble\n").unwrap();
        let others: Vec<_> = (0..17).map(|index| {
            let project = root.join(format!("independent-project-{index}"));
            std::fs::create_dir_all(&project).unwrap();
            std::fs::write(project.join(".env"), "TOKEN=riverstonecopperx\n").unwrap();
            project
        }).collect();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = calls.clone();
        let (entered, arrival) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let released = std::sync::Mutex::new(released);
        let owner_released = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let release_observed = owner_released.clone();
        credential_collection_probes().lock().unwrap().insert(held.clone(), std::sync::Arc::new(move || {
            if observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                let _ = entered.send(());
                release_observed.store(released.lock().unwrap().recv_timeout(std::time::Duration::from_secs(20)).is_ok(), std::sync::atomic::Ordering::SeqCst);
            }
        }));
        let _probe = CollectionProbe(held.clone());
        let first_path = held.clone();
        let mut workers = CollectionWorkers { release: Some(release), workers: Vec::new() };
        let first = workers.spawn(move || project_values(&first_path, None));
        let reached_collection = arrival.recv_timeout(std::time::Duration::from_secs(5)).is_ok();
        let (churned, churn) = std::sync::mpsc::channel();
        let churner = workers.spawn(move || {
            let found: Result<Vec<_>, _> = others.iter().map(|project| project_values(project, None)).collect();
            let _ = churned.send(());
            found
        });
        let churned_before_release = churn.recv_timeout(std::time::Duration::from_secs(5)).is_ok();
        let updated = std::fs::write(held.join(".env"), "TOKEN=meadowcopperglass\n");
        let (following, followed) = std::sync::mpsc::channel();
        credential_cache_entry_probes().lock().unwrap().insert(held.clone(), std::sync::Arc::new(move || { let _ = following.send(()); }));
        let _entry_probe = CacheEntryProbe(held.clone());
        let follower = workers.spawn(move || project_values(&held, None));
        let follower_started = followed.recv_timeout(std::time::Duration::from_secs(5)).is_ok();
        let joined = workers.finish();
        updated.unwrap();
        let first = first.recv().unwrap().unwrap();
        let follower = follower.recv().unwrap().unwrap();
        let churned_values = churner.recv().unwrap().unwrap();
        assert!(joined, "a credential cache worker panicked");
        assert!(owner_released.load(std::sync::atomic::Ordering::SeqCst), "the actual inflight collection barrier expired before the owner released it");
        assert!(reached_collection, "the actual inflight project did not enter its controlled collection");
        assert!(first.contains("meadowcopperglass") && follower.contains("meadowcopperglass"), "one actual refresh reused stale credential values");
        assert!(churned_values.iter().all(|values| values.contains("riverstonecopperx")));
        assert!(churned_before_release, "other project refreshes could not evict idle cache entries while the original project was collecting");
        assert!(follower_started, "the follower did not acquire the live per-key cache entry before the owner released its collection");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1, "the same inflight project acquired a second collection after other keys churned");
        eprintln!("measured one inflight project collection across seventeen other project refreshes with a fresh same-key follower");
    }

    #[test]
    fn changing_the_private_root_keeps_each_projects_credential_view_separate() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("private-root credential cache views", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let root = crate::storage::scratch::root().join(format!("credential-cache-private-{}", crate::session::live::new_id()));
        let _fixture = CredentialWalkFixture(root.clone());
        let first = root.join("first");
        let second = root.join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        std::fs::write(first.join(".env"), "TOKEN=orchardglasspebble\n").unwrap();
        std::fs::write(second.join(".env"), "TOKEN=riverstonecopperx\n").unwrap();
        for _ in 0..3 {
            let excluding_first = project_values(&root, Some(&first)).unwrap();
            let excluding_second = project_values(&root, Some(&second)).unwrap();
            let whole = project_values(&root, None).unwrap();
            assert!(!excluding_first.contains("orchardglasspebble") && excluding_first.contains("riverstonecopperx"));
            assert!(excluding_second.contains("orchardglasspebble") && !excluding_second.contains("riverstonecopperx"));
            assert!(whole.contains("orchardglasspebble") && whole.contains("riverstonecopperx"));
        }
    }

    #[test]
    fn the_retention_limit_is_told_when_it_changes_and_not_on_every_refresh() {
        let full: std::collections::BTreeSet<String> = (0..4096).map(|n| format!("held-value-{n:05}")).collect();
        let told = |extra: usize| {
            let mut held = full.clone();
            let found = (0..extra).map(|n| format!("new-value-{n:05}")).collect();
            let before = OVERFLOWS_TOLD.with(|count| count.get());
            retain_values(&mut held, found);
            OVERFLOWS_TOLD.with(|count| count.get()) - before
        };
        assert_eq!(told(3), 1, "the control failed: a retention overflow was not told at all");
        assert_eq!(told(3), 0, "the same retention overflow was told again on the next refresh");
        assert_eq!(told(3), 0, "the same retention overflow was told again on a third refresh");
        assert_eq!(told(5), 1, "a larger retention overflow was not told");
        assert_eq!(told(0), 0, "a refresh with nothing left over told an overflow");
        assert_eq!(told(5), 1, "an overflow that came back after clearing was not told");
    }

    #[test]
    fn a_project_folder_that_is_gone_has_nothing_to_scan_and_is_not_an_incomplete_scan() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("a project folder that is gone", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let skipped_scanning = |root: &Path| {
            let before = SKIPPED.with(|count| count.get());
            let values = collect_project_values(root, None, &mut std::collections::BTreeMap::new(), &mut std::collections::BTreeMap::new());
            let after = SKIPPED.with(|count| count.get());
            (values.map(|found| found.len()).ok(), after - before)
        };
        let gone = crate::storage::scratch::root().join(format!("credential-gone-{}", crate::session::live::new_id()));
        assert!(!gone.exists(), "the control failed: the folder meant to be gone exists");
        assert_eq!(skipped_scanning(&gone), (Some(0), 0), "a project folder that no longer exists was reported as a credential scan that skipped locations");
        let shut = crate::storage::scratch::root().join(format!("credential-shut-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(shut.join("inner")).unwrap();
        std::fs::write(shut.join("inner").join(".env"), "API_TOKEN=orchardglasspebble\n").unwrap();
        std::fs::set_permissions(shut.join("inner"), std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
        let shut_result = skipped_scanning(&shut);
        std::fs::set_permissions(shut.join("inner"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(&shut);
        assert!(shut_result.1 > 0, "the control failed: a folder the scan cannot enter was not counted as skipped: {shut_result:?}");
    }

    #[test]
    fn a_credential_file_that_does_not_parse_or_is_not_text_is_counted_as_skipped() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("credential files that cannot be read as text", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let skipped_by = |name: &str, content: &[u8]| {
            let root = crate::storage::scratch::root().join(format!("credential-skipped-{}", crate::session::live::new_id()));
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join(name), content).unwrap();
            let before = SKIPPED.with(|count| count.get());
            let values = project_values(&root, None);
            let after = SKIPPED.with(|count| count.get());
            let _ = std::fs::remove_dir_all(&root);
            (values.is_ok(), after - before)
        };
        assert_eq!(skipped_by("secrets.yaml", b"token: [unclosed\n  - orchardglasspebble: {\n"), (true, 1), "a credential YAML file with a syntax error was skipped with no incomplete-scan notice");
        assert_eq!(skipped_by(".env", b"TOKEN=orchard\xff\xfeglass\n"), (true, 1), "a credential file that is not UTF-8 was skipped with no incomplete-scan notice");
        assert_eq!(skipped_by("secrets.yaml", b"token: orchardglasspebble\n"), (true, 0), "the control failed: a credential YAML file that parses was counted as skipped");
        assert_eq!(skipped_by(".env", b"TOKEN=orchardglasspebble\n"), (true, 0), "the control failed: a text credential file was counted as skipped");
    }

    #[test]
    fn unchanged_credentials_are_not_collected_again_and_changes_refresh() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down(
                "credential cache refresh",
                Some(&reason),
                "this library gate after the operator frees scratch space",
            );
            return;
        }
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root = crate::storage::scratch::root().join(format!(
            "credential-cache-{}",
            crate::session::live::new_id()
        ));
        let _fixture = Fixture(root.clone());
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join(".env");
        std::fs::write(&path, "TOKEN=orchardglasspebble\n").unwrap();
        let before = COLLECTIONS.with(|count| count.get());
        let reads = READS.with(|count| count.get());
        for _ in 0..10 {
            assert!(
                project_values(&root, None)
                    .unwrap()
                    .contains("orchardglasspebble")
            );
        }
        assert_eq!(
            COLLECTIONS.with(|count| count.get()) - before,
            1,
            "unchanged files were collected repeatedly"
        );
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, "TOKEN=riverstonecopperx\n").unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(modified))
            .unwrap();
        assert!(
            project_values(&root, None)
                .unwrap()
                .contains("riverstonecopperx")
        );
        std::fs::write(root.join(".env.local"), "TOKEN=meadowcopperglass\n").unwrap();
        assert!(
            project_values(&root, None)
                .unwrap()
                .contains("meadowcopperglass")
        );
        std::fs::remove_file(&path).unwrap();
        assert!(
            !project_values(&root, None)
                .unwrap()
                .contains("riverstonecopperx")
        );
        std::fs::write(root.join("ordinary.txt"), "ordinary output").unwrap();
        assert!(
            project_values(&root, None)
                .unwrap()
                .contains("meadowcopperglass")
        );
        assert_eq!(COLLECTIONS.with(|count| count.get()) - before, 5);
        assert_eq!(
            READS.with(|count| count.get()) - reads,
            3,
            "unchanged credentials were reread after an unrelated layout change"
        );
    }

    #[test]
    fn environment_files_take_priority_over_large_state_files() {
        if let Some(reason) = crate::enforcement::scratch_short_of(2 * 1024 * 1024) {
            crate::enforcement::stood_down(
                "credential collection priority",
                Some(&reason),
                "this library gate after the operator frees scratch space",
            );
            return;
        }
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root = crate::storage::scratch::root().join(format!(
            "credential-priority-{}",
            crate::session::live::new_id()
        ));
        let _fixture = Fixture(root.clone());
        std::fs::create_dir_all(&root).unwrap();
        let outputs = (0..4200)
            .map(|at| {
                (
                    format!("output{at}"),
                    serde_json::json!({"sensitive":true,"value":format!("statecredential{at:04}")}),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        std::fs::write(
            root.join("terraform.tfstate"),
            serde_json::to_vec(&serde_json::json!({"outputs":outputs})).unwrap(),
        )
        .unwrap();
        std::fs::write(root.join(".env"), "TOKEN=orchardglasspebble\n").unwrap();
        let values = project_values(&root, None).unwrap();
        assert!(
            values.contains("orchardglasspebble"),
            "state entries starved the environment credential"
        );
        assert_eq!(values.len(), 4096);
    }

    #[test]
    fn a_credential_scan_that_missed_values_is_in_the_daemon_status_warnings() {
        if let Some(reason) = crate::enforcement::scratch_short_of(16 * 1024 * 1024) {
            crate::enforcement::stood_down("credential scan warnings in the daemon status", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = crate::storage::scratch::root().join(format!("credential-missed-{}", crate::session::live::new_id()));
        let unparsed = root.join("unparsed");
        let crowded = root.join("crowded");
        let home = root.join("home");
        for dir in [&unparsed, &crowded, &home] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(unparsed.join("secrets.yaml"), "token: [unclosed\n  - orchardglasspebble: {\n").unwrap();
        let outputs = (0..4200)
            .map(|at| (format!("output{at}"), serde_json::json!({"sensitive":true,"value":format!("statecredential{at:04}")})))
            .collect::<serde_json::Map<_, _>>();
        std::fs::write(crowded.join("terraform.tfstate"), serde_json::to_vec(&serde_json::json!({"outputs":outputs})).unwrap()).unwrap();
        let registry = crate::daemon::registry::Registry::new(home, crate::daemon::perm::Broker::new());
        let warned = |words: &str| {
            let status = registry.what_the_daemon_is_doing();
            status["warnings"].as_array().into_iter().flatten().filter_map(serde_json::Value::as_str).any(|warning| warning.contains(words))
        };
        assert!(project_values(&unparsed, None).is_ok());
        let skipped_seen = warned("could not be scanned");
        assert_eq!(project_values(&crowded, None).unwrap().len(), 4096, "the control failed: the crowded project did not reach the collection cap");
        let collection_seen = warned("reached 4096 values");
        let mut held: std::collections::BTreeSet<String> = (0..4096).map(|n| format!("held-value-{n:05}")).collect();
        retain_values(&mut held, (0..11).map(|n| format!("left-over-{n:05}")).collect());
        let retention_seen = warned("retention limit");
        let _ = std::fs::remove_dir_all(&root);
        assert!(skipped_seen, "a credential file that could not be scanned is told only on the daemon's stderr, not in `daemon status` warnings or to a dashboard page");
        assert!(collection_seen, "a project past the 4096-value collection cap is told only on the daemon's stderr, not in `daemon status` warnings or to a dashboard page");
        assert!(retention_seen, "values left out past the retention limit are told only on the daemon's stderr, not in `daemon status` warnings or to a dashboard page");
    }
}

#[cfg(test)]
mod field_tests {
    use super::*;

    #[test]
    fn structured_and_legacy_formats_hold_only_secret_fields() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down(
                "selective credential formats",
                Some(&reason),
                "this library gate after the operator frees scratch space",
            );
            return;
        }
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root = crate::storage::scratch::root().join(format!(
            "credential-fields-{}",
            crate::session::live::new_id()
        ));
        let _fixture = Fixture(root.clone());
        std::fs::create_dir_all(&root).unwrap();
        for (name, content, public) in [
            (
                "kubeconfig",
                "clusters:\n- cluster:\n    server: https://cluster.example/\n    certificate-authority-data: publiccertificatebody\n  name: production\nusers:\n- user:\n    token: orchardglasspebble\n    client-key-data: meadowcopperglass\n",
                "publiccertificatebody",
            ),
            (
                "terraform.tfstate",
                r#"{"terraform_version":"1.8.0","outputs":{"session":{"sensitive":true,"value":"orchardglasspebble"},"region":{"sensitive":false,"value":"us-east-1"}},"resources":[{"type":"aws_instance","instances":[{"attributes":{"private_ip":"10.11.12.13","password":"unmarkedpublicvalue","login":"meadowcopperglass"},"sensitive_attributes":[["login"]]}]}]}"#,
                "unmarkedpublicvalue",
            ),
            (
                ".netrc",
                "machine internal.example login account password orchardglasspebble\n",
                "internal.example",
            ),
            (
                ".pgpass",
                "localhost:5432:database:postgres:orchardglasspebble\n",
                "database",
            ),
            (
                ".npmrc",
                "registry=https://registry.npmjs.org/\n//registry.npmjs.org/:_authToken=orchardglasspebble\n",
                "https://registry.npmjs.org/",
            ),
        ] {
            let path = root.join(name);
            std::fs::write(&path, content).unwrap();
            let values = project_values(&root, None).unwrap();
            assert!(
                values.contains("orchardglasspebble"),
                "secret field missing from {name}: {values:?}"
            );
            assert!(
                !values.contains(public),
                "public field held from {name}: {values:?}"
            );
            if matches!(name, "kubeconfig" | "terraform.tfstate") {
                assert!(values.contains("meadowcopperglass"));
            }
            for ordinary in [
                "production",
                "postgres",
                "localhost",
                "aws_instance",
                "10.11.12.13",
                "us-east-1",
            ] {
                assert!(
                    !values.contains(ordinary),
                    "ordinary field held from {name}: {ordinary}"
                );
            }
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn allowed_project_values_keep_their_encoded_forms_visible() {
        let value = "orchard/glass+pebble";
        let config =
            crate::config::from_str_for_test(&format!("[redaction]\nallow = [{:?}]\n", value));
        let redactor = Redactor::new()
            .with_known("project_credential", value)
            .allow_from_config(&config);
        for spelling in [
            value,
            "orchard%2Fglass%2Bpebble",
            "orchard%2fglass%2bpebble",
        ] {
            assert_eq!(redactor.redact(spelling).0, spelling);
            assert!(redactor.locate(spelling).is_none());
            assert!(redactor.each_found(spelling).is_empty());
        }
    }
}

#[cfg(test)]
mod container_tests {
    use super::*;

    #[test]
    fn nested_auth_objects_keep_public_child_fields_visible() {
        let json = r#"{"credentials":{"endpoint":"https://public.example/","username":"reporting_reader","password":"orchardglasspebble"},"auth":{"issuer":"https://identity.example/","token":"meadowcopperglass"}}"#;
        let yaml = "credentials:\n  endpoint: https://public.example/\n  username: reporting_reader\n  password: orchardglasspebble\nauth:\n  issuer: https://identity.example/\n  token: meadowcopperglass\n";
        for values in [
            values_in(json).unwrap(),
            values_in_format(yaml, ValueFormat::Yaml).unwrap(),
        ] {
            for secret in ["orchardglasspebble", "meadowcopperglass"] {
                assert!(values.contains(secret));
            }
            for public in [
                "https://public.example/",
                "reporting_reader",
                "https://identity.example/",
            ] {
                assert!(
                    !values.contains(public),
                    "nested public field was held: {public}"
                );
            }
        }
        let state = r#"{"outputs":{"bundle":{"sensitive":true,"value":{"arbitrary":"orchardglasspebble"}}}}"#;
        assert!(
            values_in_format(state, ValueFormat::Tfstate)
                .unwrap()
                .contains("orchardglasspebble"),
            "explicitly sensitive structured values must stay held"
        );
        let fixture = crate::sandbox::redaction::private_key_fixture("orchardglasspebble");
        let header = fixture.lines().next().unwrap();
        let text = format!(
            "# Documentation mentions {header}\nNODE_ENV=production\nAPI_SECRET=orchardglasspebble\n"
        );
        let values = values_in(&text).unwrap();
        assert!(
            !values.contains("NODE_ENV=production"),
            "public text was mistaken for a private key body"
        );
        assert!(values.contains("orchardglasspebble"));
    }
}

#[cfg(test)]
mod named_file_tests {
    use super::*;

    #[test]
    fn pgpass_uses_the_named_file_format_and_masks_escapes() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down(
                "named pgpass credential fields",
                Some(&reason),
                "this library gate after the operator frees scratch space",
            );
            return;
        }
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root = crate::storage::scratch::root().join(format!(
            "credential-pgpass-{}",
            crate::session::live::new_id()
        ));
        let _fixture = Fixture(root.clone());
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join(".pgpass");
        for (raw, decoded, held) in [
            ("pgsecretvalue1", "pgsecretvalue1", true),
            (r"pgsecret\:value1", "pgsecret:value1", true),
            (r"pgsecret\\value1", r"pgsecret\value1", true),
            (r"t\:i\:n\:y", "t:i:n:y", false),
        ] {
            let text = format!("localhost:5432:appdb:postgres:{raw}\n");
            std::fs::write(&path, &text).unwrap();
            let values = project_values(&root, None).unwrap();
            let redactor = seed(Redactor::new(), &root, None).unwrap();
            let seen = redactor.redact(&text).0;
            if held {
                assert!(
                    values.contains(decoded),
                    "the named password was not collected: {raw}"
                );
                if raw == decoded {
                    assert_eq!(
                        values,
                        std::collections::BTreeSet::from([decoded.to_string()])
                    );
                }
                assert!(
                    !seen.contains(raw),
                    "the password spelling from cat .pgpass remained visible: {raw}: {seen}"
                );
                for public in ["localhost", "appdb", "postgres"] {
                    assert!(seen.contains(public));
                    assert!(!values.contains(public));
                }
                let config = crate::config::from_str_for_test(&format!(
                    "[redaction]\nallow = [{}]\n",
                    serde_json::to_string(decoded).unwrap()
                ));
                let allowed =
                    seed(Redactor::new().allow_from_config(&config), &root, None).unwrap();
                assert_eq!(
                    allowed.redact(&text).0,
                    text,
                    "the canonical password exception did not cover its file spelling"
                );
            } else {
                assert!(values.is_empty());
                assert_eq!(seen, text);
            }
        }
    }
}

#[cfg(test)]
mod credential_spelling_tests {
    use super::*;

    fn folder() -> Option<Fixture> {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down(
                "credential spelling and references",
                Some(&reason),
                "this library gate after the operator frees scratch space",
            );
            return None;
        }
        let root = crate::storage::scratch::root().join(format!(
            "credential-spelling-{}",
            crate::session::live::new_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        Some(Fixture(root))
    }
    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn abbreviated_and_camel_case_names_hold_their_values() {
        let names = [
            "DB_PASS",
            "MAIL_PASS",
            "MYSQL_PWD",
            "APIKEY",
            "OPENAI_APIKEY",
            "SECRETKEY",
            "STRIPE_SK",
            "apiKey",
            "secretKey",
            "accessKey",
            "privateKey",
            "stripeKey",
        ];
        let mut lost = Vec::new();
        for name in names {
            let secret = "orchardglasspebble";
            for (format, text) in [
                (ValueFormat::Fields, format!("{name}={secret}\n")),
                (
                    ValueFormat::Fields,
                    serde_json::json!({name: secret}).to_string(),
                ),
                (ValueFormat::Yaml, format!("{name}: {secret}\n")),
                (ValueFormat::Fields, format!("{name} = \"{secret}\"\n")),
            ] {
                if !values_in_format(&text, format).unwrap().contains(secret) {
                    lost.push(format!("{name}: {text}"));
                }
            }
        }
        for name in [
            "publicKey",
            "publishableKey",
            "PUBLIC_KEY",
            "PUBLISHABLE_KEY",
        ] {
            assert!(
                values_in(&format!("{name}=publicconfiguration\n"))
                    .unwrap()
                    .is_empty()
            );
        }
        assert!(
            lost.is_empty(),
            "credential spellings were not held: {lost:#?}"
        );
    }

    #[test]
    fn private_key_bodies_are_held_under_ordinary_keys() {
        let key = crate::sandbox::redaction::private_key_fixture("orchardglasspebble");
        let mut lost = Vec::new();
        for (format, text) in [
            (
                ValueFormat::Fields,
                format!("GITHUB_APP_PEM=\"{key}\"\nNEXT_SECRET=riverstonecopper\n"),
            ),
            (
                ValueFormat::Fields,
                serde_json::json!({"pem": key}).to_string(),
            ),
            (
                ValueFormat::Yaml,
                format!(
                    "tls: |\n{}",
                    key.lines()
                        .map(|line| format!("  {line}\n"))
                        .collect::<String>()
                ),
            ),
            (
                ValueFormat::Fields,
                format!("pem = {}\n", serde_json::to_string(&key).unwrap()),
            ),
        ] {
            if !values_in_format(&text, format)
                .unwrap()
                .contains("orchardglasspebble")
            {
                lost.push(text);
            }
        }
        assert!(
            lost.is_empty(),
            "private key bodies were not held: {lost:#?}"
        );
    }

    #[test]
    fn secret_named_files_and_kubernetes_payloads_hold_arbitrary_fields() {
        let Some(root) = folder() else {
            return;
        };
        let yaml = "apiVersion: v1\nkind: Secret\nmetadata:\n  name: publicmetadata\ndata:\n  .dockerconfigjson: orchardglasspebble\nstringData:\n  connection-string: riverstonecopper\n  database-url: meadowcopperglass\n";
        std::fs::write(root.0.join("secrets.yaml"), yaml).unwrap();
        std::fs::write(root.0.join("secrets.json"), r#"{"stripe":"secretorchardvalue","db":"secretriverstone","type":"service_account","endpoint":"https://public.example/"}"#).unwrap();
        let values = project_values(&root.0, None).unwrap();
        for secret in [
            "orchardglasspebble",
            "riverstonecopper",
            "meadowcopperglass",
            "secretorchardvalue",
            "secretriverstone",
        ] {
            assert!(values.contains(secret), "secret payload missing: {secret}");
        }
        for public in [
            "publicmetadata",
            "service_account",
            "https://public.example/",
        ] {
            assert!(
                !values.contains(public),
                "structural metadata held: {public}"
            );
        }
    }

    #[test]
    fn literal_token_files_and_password_formats_do_not_expand_their_values() {
        let Some(root) = folder() else {
            return;
        };
        for secret in ["/orchardglasspebble", "$ORCHARDGLASSPEBBLE"] {
            let path = root.0.join(".vault-token");
            std::fs::write(&path, secret).unwrap();
            assert!(project_values(&root.0, None).unwrap().contains(secret));
            std::fs::remove_file(path).unwrap();
            assert!(
                values_in_format(
                    &format!("machine public.example login reader password {secret}"),
                    ValueFormat::Netrc
                )
                .unwrap()
                .contains(secret)
            );
            assert!(
                values_in_format(
                    &format!("localhost:5432:appdb:postgres:{secret}"),
                    ValueFormat::Pgpass
                )
                .unwrap()
                .contains(secret)
            );
        }
        assert!(
            values_in_format(
                "localhost:5432:appdb:postgres:/orchard\\:glasspebble",
                ValueFormat::Pgpass
            )
            .unwrap()
            .contains("/orchard:glasspebble")
        );
        for secret in ["/orchardglasspebble", "$ORCHARDGLASSPEBBLE"] {
            assert!(
                values_in_format(
                    &format!("machine public.example login reader password \"{secret}\""),
                    ValueFormat::Netrc
                )
                .unwrap()
                .contains(secret)
            );
        }
        let encoded = "/8AA/8AA/8AA/8AA";
        let literal = "$ORCHARDGLASSPEBBLE";
        for (format, text) in [
            (ValueFormat::Fields, serde_json::json!({"kind":"Secret","data":{"opaque":encoded},"stringData":{"password":literal}}).to_string()),
            (ValueFormat::Yaml, format!("kind: Secret\ndata:\n  opaque: {encoded}\nstringData:\n  password: {literal}\n")),
        ] {
            let values = values_in_format(&text, format).unwrap();
            assert!(values.contains(encoded));
            assert!(values.contains(literal));
        }
    }

    #[test]
    fn references_and_expansions_stay_visible() {
        let Some(root) = folder() else {
            return;
        };
        std::fs::create_dir_all(root.0.join("keys")).unwrap();
        std::fs::write(root.0.join("sa.json"), "{}").unwrap();
        std::fs::write(root.0.join("keys/material"), "public configuration").unwrap();
        let env = "GOOGLE_APPLICATION_CREDENTIALS=./sa.json\nSSL_KEY_PATH=/etc/ssl/private/app.key\nJWT_PRIVATE_KEY_FILE=keys/jwt.pem\nCACHE_KEY_PREFIX=myapp-cache\nDB_PASSWORD=${POSTGRES_PASSWORD}\nVAULT_TOKEN=$(vault print token)\nAPIKEY=$TOKEN_VALUE\nACCESS_KEY=keys/material\nREAL_PASSWORD=orchardglasspebble\n";
        std::fs::write(root.0.join(".env"), env).unwrap();
        std::fs::write(
            root.0.join(".npmrc"),
            "//registry.npmjs.org/:_authToken=${NPM_TOKEN}\n",
        )
        .unwrap();
        let values = project_values(&root.0, None).unwrap();
        assert!(values.contains("orchardglasspebble"));
        assert!(values.contains("$TOKEN_VALUE"));
        for reference in [
            "./sa.json",
            "/etc/ssl/private/app.key",
            "keys/jwt.pem",
            "myapp-cache",
            "${POSTGRES_PASSWORD}",
            "$(vault print token)",
            "keys/material",
            "${NPM_TOKEN}",
        ] {
            assert!(
                !values.contains(reference),
                "reference held as a credential: {reference}"
            );
        }
    }

    #[test]
    fn plural_and_short_password_names_hold_every_credential_value() {
        let mut missing = Vec::new();
        for name in ["API_KEYS", "ACCESS_TOKENS", "SIGNING_KEYS", "MAIL_PASSWORDS", "SECRETS", "DB_PW", "ADMIN_PW", "DB_CREDS", "apiKeys", "accessTokens", "signingKeys", "mailPasswords", "dbCreds", "adminPw"] {
            let secret = "amber8cobalt4river7glass";
            for (format, text) in [
                (ValueFormat::Fields, format!("{name}={secret}\n")),
                (ValueFormat::Fields, serde_json::json!({name: secret}).to_string()),
                (ValueFormat::Yaml, format!("{name}: {secret}\n")),
                (ValueFormat::Fields, format!("{name} = \"{secret}\"\n")),
            ] {
                if !values_in_format(&text, format).unwrap().contains(secret) { missing.push(format!("{name}: {text}")); }
            }
        }
        assert!(missing.is_empty(), "credential name variants escaped: {missing:#?}");
    }

    #[test]
    fn named_secret_containers_hold_arbitrary_nested_payload_keys() {
        let secret = "amber8cobalt4river7glass";
        let mut missing = Vec::new();
        for (format, text) in [
            (ValueFormat::Fields, serde_json::json!({"bearer": {"repo.example.com": secret}}).to_string()),
            (ValueFormat::Fields, serde_json::json!({"gitlab-oauth": {"repo.example.com": secret}}).to_string()),
            (ValueFormat::Fields, serde_json::json!({"secrets": {"db": {"value": secret}}}).to_string()),
            (ValueFormat::Fields, serde_json::json!({"DB_CREDS": {"db": secret}}).to_string()),
            (ValueFormat::Yaml, format!("secrets:\n  db:\n    value: {secret}\n")),
            (ValueFormat::Fields, format!("secrets = {{ db = \"{secret}\" }}")),
            (ValueFormat::Fields, format!("[secrets]\ndb = \"{secret}\"\n")),
            (ValueFormat::Fields, format!("[secrets.db]\nvalue = \"{secret}\"\n")),
            (ValueFormat::Fields, format!("secrets = [{{ db = \"{secret}\" }}]")),
            (ValueFormat::Fields, format!("[[secrets]]\ndb = \"{secret}\"\n")),
        ] {
            if !values_in_format(&text, format).unwrap().contains(secret) { missing.push(text); }
        }
        assert!(missing.is_empty(), "secret containers lost arbitrary child values: {missing:#?}");
    }

    #[test]
    fn explicit_secret_containers_leave_public_fields_visible_and_hold_service_host_values() {
        let secret = "quartz8cobalt4river7glass";
        let public = "cobalt7public9glass4stone";
        let mut wrong = Vec::new();
        for (format, text) in [
            (ValueFormat::Fields, serde_json::json!({"secrets": {"db": secret, "STRIPE_PUBLISHABLE_KEY": public, "NEXT_PUBLIC_SUPABASE_ANON_KEY": public, "publicKey": public}}).to_string()),
            (ValueFormat::Yaml, format!("secrets:\n  db: {secret}\n  STRIPE_PUBLISHABLE_KEY: {public}\n  NEXT_PUBLIC_SUPABASE_ANON_KEY: {public}\n  publicKey: {public}\n")),
            (ValueFormat::Fields, format!("[secrets]\ndb = \"{secret}\"\nSTRIPE_PUBLISHABLE_KEY = \"{public}\"\nNEXT_PUBLIC_SUPABASE_ANON_KEY = \"{public}\"\npublicKey = \"{public}\"\n")),
        ] {
            let values = values_in_format(&text, format).unwrap();
            if !values.contains(secret) || values.contains(public) { wrong.push(text); }
        }
        for container in ["bearer", "gitlab-oauth"] {
            let text = serde_json::json!({container: {"public.repo.example.com": secret}}).to_string();
            if !values_in_format(&text, ValueFormat::Fields).unwrap().contains(secret) { wrong.push(text); }
        }
        assert!(wrong.is_empty(), "public fields or opaque host payloads were misclassified: {wrong:#?}");
    }

    #[test]
    fn single_quoted_toml_secret_values_keep_literal_reference_spellings() {
        let mut missing = Vec::new();
        for literal in ["${LITERAL_VALUE}", "$(literal_command)"] {
            let text = format!("DB_PASSWORD = '{literal}'\n");
            if !values_in_format(&text, ValueFormat::Fields).unwrap().contains(literal) { missing.push(text); }
        }
        let reference = "${FROM_ENVIRONMENT}";
        assert!(!values_in_format(&format!("DB_PASSWORD = \"{reference}\"\n"), ValueFormat::Fields).unwrap().contains(reference));
        assert!(missing.is_empty(), "single quoted TOML literals escaped: {missing:#?}");
    }

}

#[cfg(test)]
mod metadata_and_literal_tests {
    use super::*;

    #[test]
    fn ordinary_metadata_is_not_held() {
        let text = "AUTH_STRATEGY=database\nAUTH_DOMAIN=myapp.eu.auth0.com\nAUTH_CLIENT_ID=ordinary-client-id\nTOKEN_ISSUER=https://auth.example.com\nPASSWORD_HASHER=argon2id\nSTRIPE_PUBLISHABLE_KEY=pk_live_visible123\nNEXT_PUBLIC_SUPABASE_ANON_KEY=eyPublicVisible123\nDB_PASSWORD=orchardglasspebble\n";
        let values = values_in_format(text, ValueFormat::Fields).unwrap();
        assert_eq!(values, std::collections::BTreeSet::from(["orchardglasspebble".to_owned()]));
        let text = r#"{"scopes":["https://www.googleapis.com/auth/drive.readonly"],"universe_domain":"googleapis.com","expiry":"future-expiry-marker","account":"ordinary-account","token_type":"Bearer","AUTH_CLIENT_ID":"ordinary-client-id","AUTH_STRATEGY":"saml-selection","TOKEN_ISSUER":"token-issuer-metadata","AUTH_AUDIENCE":"ordinary-audience","PASSWORD_HASHER":"hasher-algorithm-marker","access_token":"orchardglasspebble"}"#;
        let values = values_in_format(text, ValueFormat::SecretFields).unwrap();
        assert_eq!(values, std::collections::BTreeSet::from(["orchardglasspebble".to_owned()]));
        for value in ["database", "argon2id", "googleapis.com", "https://example.com/path"] {
            let values = values_in_format(&format!("PASSWORD={value}\n"), ValueFormat::Fields).unwrap();
            assert!(values.is_empty(), "ordinary value held: {value}");
        }
    }

    #[test]
    fn literal_prefixes_and_multiline_values_are_held() {
        for value in ["/k3J9mQp8Vx7", "$ecretPassw0rd", "'${LITERAL_VALUE}'", "'$(literal-command)'", "'/literal-secret-value'"] {
            let values = values_in_format(&format!("DB_PASSWORD={value}\n"), ValueFormat::Fields).unwrap();
            assert!(values.contains(value.trim_matches('\'')), "literal missed: {value}");
        }
        for style in ["|", ">"] {
            let text = format!("kind: Secret\nstringData:\n  opaque: {style}\n    first-secret-line-123\n    second-secret-line-456\n");
            let values = values_in_format(&text, ValueFormat::Yaml).unwrap();
            for line in ["first-secret-line-123", "second-secret-line-456"] {
                assert!(values.contains(line), "{style} missed line {line}");
            }
        }
    }
    #[test]
    fn url_leading_yaml_scalars_still_hold_the_following_secret_line() {
        let secret = "orchardglasspebble";
        for style in ["|", ">"] {
            let text = format!("kind: Secret\nstringData:\n  opaque: {style}\n    https://example.com/path/\n    {secret}\n");
            let values = values_in_format(&text, ValueFormat::Yaml).unwrap();
            assert!(values.contains(secret), "{style} discarded the secret line after a URL: {values:?}");
            let mut redactor = Redactor::new();
            for value in values {
                redactor = redactor.with_known("project_credential", value);
            }
            let redacted = redactor.redact(&text).0;
            assert!(!redacted.contains(secret), "{style} exposed the secret in raw indented YAML: {redacted}");
            assert!(redacted.contains("[REDACTED:project_credential]"));
        }
    }

    #[test]
    fn standalone_urls_hostnames_and_ip_addresses_remain_visible_in_password_fields() {
        for value in ["https://example.com/path", "auth.example.com", "eyJ.example.com", "192.0.2.9", "2001:db8::9"] {
            for (text, format) in [
                (format!("PASSWORD={value}\n"), ValueFormat::Fields),
                (serde_json::json!({"password": value}).to_string(), ValueFormat::SecretFields),
            ] {
                let values = values_in_format(&text, format).unwrap();
                assert!(values.is_empty(), "ordinary address was held: {value}: {values:?}");
                let mut redactor = Redactor::new();
                for value in values {
                    redactor = redactor.with_known("project_credential", value);
                }
                assert_eq!(redactor.redact(&text).0, Redactor::new().redact(&text).0);
                assert_eq!(redactor.redact(value).0, value);
            }
        }
    }

    #[test]
    fn a_short_dotted_secret_with_a_capitalized_last_part_is_not_mistaken_for_a_hostname() {
        for secret in ["ya29.PlainProbeAccessToken", "ya29.plainprobeaccesstoken", "ya29.plainprobetoken", "tok9.orchardglasspeb", "pk29.orchardglassmint"] {
            for (text, format) in [
                (format!("API_TOKEN={secret}\n"), ValueFormat::Fields),
                (serde_json::json!({"token": secret}).to_string(), ValueFormat::SecretFields),
            ] {
                let values = values_in_format(&text, format).unwrap();
                assert!(values.contains(secret), "a short dotted credential was treated as a hostname: {text}");
            }
        }
        for host in ["db.example.com", "cache.internal", "redis.svc.cluster.local", "api.neon.tech", "app.vercel.app", "edge.workers.dev", "shop.example.co.uk", "api.example.io", "db.home.arpa", "auth.example.org"] {
            let values = values_in_format(&format!("PASSWORD={host}\n"), ValueFormat::Fields).unwrap();
            assert!(values.is_empty(), "the control failed: a hostname under a top-level name a credential file names was held: {host}: {values:?}");
        }
        for (text, format) in [
            (serde_json::json!({"Anon.Service.COM": "orchardglasspebble7"}).to_string(), ValueFormat::SecretFields),
            (serde_json::json!({"tokens": {"Anon.Service.COM": "orchardglasspebble7"}}).to_string(), ValueFormat::SecretFields),
            (serde_json::json!({"tokens": {"Public.Example.ORG": "orchardglasspebble7"}}).to_string(), ValueFormat::SecretFields),
            (serde_json::json!({"tokens": {"Republic.Token": "orchardglasspebble7"}}).to_string(), ValueFormat::SecretFields),
            ("Anon.Service.COM: orchardglasspebble7\n".to_string(), ValueFormat::SecretYaml),
            ("tokens: {Public.Example.ORG: orchardglasspebble7}\n".to_string(), ValueFormat::SecretYaml),
        ] {
            let values = values_in_format(&text, format).unwrap();
            assert!(values.contains("orchardglasspebble7"), "a secret under a dotted key whose name says public or anon went unredacted, because the key name stopped counting as a hostname: {text}");
        }
        for host in ["auth.example.com", "eyJ.example.com", "db-1.internal.example.org"] {
            let values = values_in_format(&format!("PASSWORD={host}\n"), ValueFormat::Fields).unwrap();
            assert!(values.is_empty(), "the control failed: an ordinary lowercase hostname was held: {host}: {values:?}");
        }
    }

    #[test]
    fn overlong_dotted_secrets_are_not_mistaken_for_hostnames() {
        let secret = format!("{}.TOKEN", "Q7m9v2r4s6t8".repeat(7));
        for (text, format) in [
            (format!("API_TOKEN={secret}\n"), ValueFormat::Fields),
            (serde_json::json!({"api_token": secret}).to_string(), ValueFormat::SecretFields),
        ] {
            let values = values_in_format(&text, format).unwrap();
            assert!(values.contains(&secret), "dotted credential was treated as a hostname: {secret}");
            let mut redactor = Redactor::new();
            for value in values {
                redactor = redactor.with_known("project_credential", value);
            }
            let redacted = redactor.redact(&text).0;
            assert!(!redacted.contains(secret.as_str()), "dotted credential remained visible: {redacted}");
            assert!(redacted.contains("[REDACTED:project_credential]"));
        }
    }

    #[test]
    fn jwt_tokens_are_not_mistaken_for_hostnames() {
        use base64::Engine as _;
        for (claims, overlong) in [
            (r#"{"sub":"x"}"#, false),
            (r#"{"sub":"synthetic-subject","scope":"private-access","marker":"orchardglasspebble"}"#, true),
        ] {
            let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims);
            assert_eq!(payload.len() > 63, overlong);
            let secret = format!("eyJhbGciOiJIUzI1NiJ9.{payload}.{}", "A".repeat(43));
            if !overlong {
                assert!(secret.split('.').all(|label| label.len() <= 63 && label.chars().all(|c| c.is_ascii_alphanumeric())));
            }
            for (text, format) in [
                (format!("API_TOKEN={secret}\n"), ValueFormat::Fields),
                (serde_json::json!({"api_token": secret}).to_string(), ValueFormat::SecretFields),
            ] {
                let values = values_in_format(&text, format).unwrap();
                assert!(values.contains(&secret), "JWT credential was treated as a hostname: {secret}");
                let mut redactor = Redactor::new();
                for value in values {
                    redactor = redactor.with_known("project_credential", value);
                }
                let redacted = redactor.redact(&text).0;
                assert!(!redacted.contains(secret.as_str()), "JWT credential remained visible: {redacted}");
                assert!(redacted.contains("[REDACTED:project_credential]"));
            }
        }
    }

    #[test]
    fn multiline_docker_auth_is_redacted_in_the_raw_indented_yaml() {
        let auth = "b3JjaGFyZDpnbGFzc3BlYmJsZXM=";
        let text = "kind: Secret\nstringData:\n  .dockerconfigjson: |\n    {\n      \"auths\": {\"r.example.com\": {\"auth\": \"b3JjaGFyZDpnbGFzc3BlYmJsZXM=\"}}\n    }\n";
        assert!(text.contains(auth));
        let values = values_in_format(text, ValueFormat::Yaml).unwrap();
        let mut redactor = Redactor::new();
        for value in values {
            redactor = redactor.with_known("project_credential", value);
        }
        let redacted = redactor.redact(text).0;
        assert!(!redacted.contains(auth), "raw indented docker authentication remained visible: {redacted}");
        assert!(redacted.contains("[REDACTED:project_credential]"));
        assert!(redacted.contains("kind: Secret"));
        assert!(redacted.contains("stringData:"));
    }

    #[test]
    fn address_metadata_keeps_embedded_passwords_held() {
        let url = "https://reader:orchardglasspebble@example.com/path";
        for (text, format) in [
            (format!("PASSWORD='{url}'\n"), ValueFormat::Fields),
            (format!("PASSWORD=\"{url}\"\n"), ValueFormat::Fields),
            (serde_json::json!({"password":url}).to_string(), ValueFormat::SecretFields),
            (format!("password: '{url}'\n"), ValueFormat::Yaml),
        ] {
            let values = values_in_format(&text, format).unwrap();
            assert!(values.contains("orchardglasspebble"), "address password escaped: {text}: {values:?}");
            assert!(!values.contains(url), "whole public address held: {text}");
        }
    }

    #[test]
    fn dotted_public_fields_are_excluded_without_losing_service_host_secrets() {
        for (text, format) in [
            (serde_json::json!({"secrets":{"stripe.publishable_key":"public-visible-value","supabase.anon_key":"another-public-value","public.repo.example.com":"orchardglasspebble"}}).to_string(), ValueFormat::Fields),
            ("secrets:\n  stripe.publishable_key: public-visible-value\n  supabase.anon_key: another-public-value\n  public.repo.example.com: orchardglasspebble\n".to_owned(), ValueFormat::Yaml),
        ] {
            let values = values_in_format(&text, format).unwrap();
            assert_eq!(values, std::collections::BTreeSet::from(["orchardglasspebble".to_owned()]));
        }
    }
    #[test]
    fn escaped_dollar_references_in_double_quotes_are_literal_credentials() {
        for raw in [r"\${LITERAL_VALUE}", r"\$(literal_command)"] {
            let text = format!("DB_PASSWORD=\"{raw}\"\n");
            let values = values_in_format(&text, ValueFormat::Fields).unwrap();
            assert!(values.contains(&raw[1..]), "escaped dollar literal missed: {text}: {values:?}");
        }
        for reference in ["${REFERENCE_VALUE}", "$(reference_command)"] {
            let text = format!("DB_PASSWORD=\"{reference}\"\n");
            assert!(values_in_format(&text, ValueFormat::Fields).unwrap().is_empty());
        }
    }
}


#[cfg(test)]
mod yaml_literal_tests {
    use super::*;

    #[test]
    fn selected_single_quoted_yaml_scalars_keep_literal_references_without_holding_normal_references() {
        let mut wrong = Vec::new();
        for literal in ["${YAML_LITERAL_VALUE}", "$(yaml_literal_command)"] {
            for (text, format) in [
                (format!("DB_PASSWORD: '{literal}'\n"), ValueFormat::Yaml),
                (format!("kind: Secret\nstringData:\n  opaque: '{literal}'\n"), ValueFormat::Yaml),
                (format!("secrets:\n  db: '{literal}'\n"), ValueFormat::Yaml),
                (format!("passwords:\n  - '{literal}'\n"), ValueFormat::Yaml),
                (format!("ordinary: '{literal}'\n"), ValueFormat::SecretYaml),
            ] {
                if !values_in_format(&text, format).unwrap().contains(literal) { wrong.push(format!("single quoted literal was missed: {text}")); }
            }
        }
        for reference in ["${YAML_REFERENCE_VALUE}", "$(yaml_reference_command)"] {
            for spelling in [reference.to_string(), format!("\"{reference}\"")] {
                for (text, format) in [
                    (format!("DB_PASSWORD: {spelling}\n"), ValueFormat::Yaml),
                    (format!("kind: Secret\nstringData:\n  opaque: {spelling}\n"), ValueFormat::Yaml),
                    (format!("ordinary: {spelling}\n"), ValueFormat::SecretYaml),
                ] {
                    if values_in_format(&text, format).unwrap().contains(reference) { wrong.push(format!("normal reference was held: {text}")); }
                }
            }
        }
        assert!(wrong.is_empty(), "YAML scalar quoting changed selection: {wrong:#?}");
    }
}

#[cfg(test)]
mod yaml_occurrence_tests {
    use super::*;

    #[test]
    fn unselected_literal_notes_do_not_turn_selected_references_into_secrets() {
        for reference in ["${YAML_REFERENCE_VALUE}", "$(yaml_reference_command)"] {
            let text = format!("note: '{reference}'\nDB_PASSWORD: \"{reference}\"\n");
            assert!(values_in_format(&text, ValueFormat::Yaml).unwrap().is_empty());
            let text = format!("DB_PASSWORD: '{reference}'\nnote: \"{reference}\"\n");
            let values = values_in_format(&text, ValueFormat::Yaml).unwrap();
            assert!(values.contains(reference));
            assert!(!values.iter().any(|value| value.starts_with("literal-reference-")));
        }
    }

    #[test]
    fn literal_style_preserves_yaml_bounds_and_rejected_duplicate_keys() {
        assert!(values_in_format("password: '${LITERAL_VALUE}'\npassword: another-value\n", ValueFormat::Yaml).unwrap().is_empty());
        assert!(values_in_format("password: '${LITERAL_VALUE}'\nitems: [unfinished\n", ValueFormat::Yaml).is_err(), "a YAML syntax error was read as a file holding no values instead of one that could not be scanned");
        assert!(values_in_format("password: &credential '${LITERAL_VALUE}'\ncopy: *credential\n", ValueFormat::Yaml).is_err());
    }
}


#[cfg(test)]
mod armored_private_key_tests {
    use super::*;

    const BODY: [&str; 2] = [
        "ypeBEsobvcr6wjGzmiPcTaeG7/gUfE5yuYB3ha/uSLs+I+gWADlZSjOJ",
        "Ln0sA6lQeuJl7PW1NWiFpTOTogKdJBOUmXJloaJa78YYrD5zQ/AW",
    ];

    fn block(label: &str) -> String {
        format!("-----BEGIN {label}-----\n{}\n{}\n-----END {label}-----\n", BODY[0], BODY[1])
    }

    fn exposed_lines(text: &str, path: &Path) -> Vec<String> {
        let tail = BODY.join("\n");
        assert_eq!(Redactor::new().redact(&tail).0, tail, "the tail control already hides body lines without project values");
        let values = values_in_file(text, path).unwrap();
        let mut redactor = Redactor::new();
        let mut lost = Vec::new();
        for line in BODY {
            if !values.contains(line) { lost.push(format!("{} did not collect {line}", path.display())); }
        }
        for value in values { redactor = redactor.with_known("project_credential", value); }
        let redacted = redactor.redact(&tail).0;
        for line in BODY {
            if redacted.contains(line) { lost.push(format!("{} exposed tail line {line}", path.display())); }
        }
        lost
    }

    #[test]
    fn armored_pgp_files_hold_each_body_line_on_partial_reads() {
        let text = block("PGP PRIVATE KEY BLOCK");
        let mut lost = Vec::new();
        for name in ["signing.key", "private.key", "release.pem"] {
            assert!(credential_name(Path::new(name)));
            lost.extend(exposed_lines(&text, Path::new(name)));
        }
        assert!(lost.is_empty(), "armored private key files missed body lines: {lost:#?}");
    }

    #[test]
    fn armored_pgp_env_values_hold_each_body_line_on_partial_reads() {
        let key = block("PGP PRIVATE KEY BLOCK");
        let mut lost = Vec::new();
        for name in ["GPG_PRIVATE_KEY", "RELEASE_MATERIAL"] {
            for quote in ['\'', '"'] {
                let text = format!("{name}={quote}{key}{quote}\n");
                lost.extend(exposed_lines(&text, Path::new(".env")));
            }
        }
        assert!(lost.is_empty(), "armored private key values missed body lines: {lost:#?}");
    }

    #[test]
    fn existing_pem_private_openers_stay_held_and_public_armor_stays_visible() {
        for label in ["PRIVATE KEY", "RSA PRIVATE KEY", "EC PRIVATE KEY", "OPENSSH PRIVATE KEY"] {
            let text = block(label);
            assert!(exposed_lines(&text, Path::new("private.key")).is_empty(), "private opener lost: {label}");
            assert!(exposed_lines(&format!("RELEASE_MATERIAL='{text}'\n"), Path::new(".env")).is_empty(), "ordinary field opener lost: {label}");
        }
        for label in ["PGP PUBLIC KEY BLOCK", "PUBLIC KEY", "CERTIFICATE"] {
            let text = block(label);
            assert!(values_in_file(&text, Path::new("public.key")).unwrap().is_empty(), "public armor was collected: {label}");
            assert!(values_in_file(&format!("RELEASE_MATERIAL='{text}'\n"), Path::new(".env")).unwrap().is_empty(), "public field was collected: {label}");
        }
    }
}

#[cfg(test)]
mod embedded_key_tests {
    use super::*;

    #[test]
    fn embedded_configuration_private_keys_are_held_without_collecting_ordinary_fields() {
        let key = crate::sandbox::redaction::private_key_fixture("orchardglasspebble");
        let document = serde_json::json!({"private_key": key, "project_id": "ordinaryproject", "scope": "https://accounts.example/scope"}).to_string();
        let nested = serde_json::json!({"service": [{"credentials": {"private_key": key}}], "project_id": "ordinaryproject"}).to_string();
        let mut lost = Vec::new();
        for value in [format!("'{document}'"), document.clone(), serde_json::to_string(&document).unwrap(), format!("'{nested}'"), format!("'{document}' # ordinary configuration"), format!("{} # ordinary configuration", serde_json::to_string(&document).unwrap())] {
            for prefix in ["", "export "] {
                let text = format!("{prefix}FIREBASE_SERVICE_ACCOUNT={value}\nPUBLIC_LABEL=ordinaryproject\n");
                let values = values_in_format(&text, ValueFormat::Fields).unwrap();
                if !values.contains("orchardglasspebble") { lost.push(text.clone()); }
                assert!(!values.contains("ordinaryproject"), "ordinary fields became credentials: {text}");
                assert!(!values.contains("https://accounts.example/scope"), "ordinary URL became a credential: {text}");
            }
        }
        assert!(lost.is_empty(), "embedded private key bodies were not held: {lost:#?}");
        for text in ["FIREBASE_SERVICE_ACCOUNT='{broken json}'\n", "FIREBASE_SERVICE_ACCOUNT='{\"label\":\"ordinaryproject\"}'\n", "FIREBASE_SERVICE_ACCOUNT='-----BEGIN PUBLIC KEY-----\\nordinaryproject\\n-----END PUBLIC KEY-----'\n"] {
            assert!(values_in_format(text, ValueFormat::Fields).unwrap().is_empty(), "ordinary or malformed configuration was held: {text}");
        }
    }

}
