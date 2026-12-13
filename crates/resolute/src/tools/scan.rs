use serde_json::{Map, Value, json};
use std::path::Path;

use super::inspect::SKIP;

struct Finding {
    file: String,
    line: u64,
    column: u64,
    severity: Severity,
    message: String,
    rule_id: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Severity {
    Error,
    Warning,
    Info,
}

impl Severity {
    fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        }
    }

    fn parse(raw: &str) -> Severity {
        match raw.trim().to_ascii_lowercase().as_str() {
            "error" | "err" | "critical" | "high" | "fatal" | "denied" => Severity::Error,
            "info" | "note" | "notice" | "low" | "help" => Severity::Info,
            _ => Severity::Warning,
        }
    }
}

impl Finding {
    fn to_json(&self) -> Value {
        json!({
            "file": self.file,
            "line": self.line,
            "column": self.column,
            "severity": self.severity.as_str(),
            "message": self.message,
            "rule_id": self.rule_id,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Parse {
    RuffJson,
    EslintJson,
    CargoJson,
    CargoAuditJson,
    PipAuditJson,
    NpmAuditJson,
    ColonSeparated,
    TypeScript,
}

struct Analyzer {
    id: &'static str,
    binary: Option<&'static str>,
    argv: &'static [&'static str],
    parse: Option<Parse>,
    detect: &'static [&'static str],
    by_default: bool,
}

static ANALYZERS: &[Analyzer] = &[
    Analyzer {
        id: "secrets",
        binary: None,
        argv: &[],
        parse: None,
        detect: &[],
        by_default: true,
    },
    Analyzer {
        id: "licenses",
        binary: None,
        argv: &[],
        parse: None,
        detect: &[],
        by_default: true,
    },
    Analyzer {
        id: "ruff",
        binary: Some("ruff"),
        argv: &["check", "--output-format", "json", "{path}"],
        parse: Some(Parse::RuffJson),
        detect: &[
            "pyproject.toml",
            "requirements.txt",
            "setup.py",
            "ruff.toml",
        ],
        by_default: true,
    },
    Analyzer {
        id: "mypy",
        binary: Some("mypy"),
        argv: &[
            "--no-color-output",
            "--no-error-summary",
            "--show-column-numbers",
            "{path}",
        ],
        parse: Some(Parse::ColonSeparated),
        detect: &["pyproject.toml", "mypy.ini", "setup.cfg"],
        by_default: false,
    },
    Analyzer {
        id: "pylint",
        binary: Some("pylint"),
        argv: &["--output-format=parseable", "--score=n", "{path}"],
        parse: Some(Parse::ColonSeparated),
        detect: &["pylintrc", ".pylintrc", "pyproject.toml"],
        by_default: false,
    },
    Analyzer {
        id: "eslint",
        binary: Some("eslint"),
        argv: &["-f", "json", "{path}"],
        parse: Some(Parse::EslintJson),
        detect: &["package.json", ".eslintrc.json", "eslint.config.js"],
        by_default: true,
    },
    Analyzer {
        id: "tsc",
        binary: Some("tsc"),
        argv: &["--noEmit", "--pretty", "false"],
        parse: Some(Parse::TypeScript),
        detect: &["tsconfig.json"],
        by_default: false,
    },
    Analyzer {
        id: "clippy",
        binary: Some("cargo"),
        argv: &["clippy", "--all-targets", "--message-format", "json"],
        parse: Some(Parse::CargoJson),
        detect: &["Cargo.toml"],
        by_default: false,
    },
    Analyzer {
        id: "cargo-audit",
        binary: Some("cargo-audit"),
        argv: &["audit", "--json"],
        parse: Some(Parse::CargoAuditJson),
        detect: &["Cargo.lock"],
        by_default: true,
    },
    Analyzer {
        id: "pip-audit",
        binary: Some("pip-audit"),
        argv: &["-f", "json"],
        parse: Some(Parse::PipAuditJson),
        detect: &["requirements.txt", "pyproject.toml"],
        by_default: true,
    },
    Analyzer {
        id: "npm-audit",
        binary: Some("npm"),
        argv: &["audit", "--json"],
        parse: Some(Parse::NpmAuditJson),
        detect: &["package-lock.json"],
        by_default: true,
    },
];

fn analyzer(id: &str) -> Option<&'static Analyzer> {
    ANALYZERS.iter().find(|a| a.id == id)
}

pub fn known_analyzers() -> Vec<&'static str> {
    ANALYZERS.iter().map(|a| a.id).collect()
}

pub fn run(
    args: &Map<String, Value>,
    cwd: &Path,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
) -> Result<super::Produced, super::Failed> {
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or("Scan: `path` is required.")?;
    let target = if Path::new(path).is_absolute() {
        Path::new(path).to_path_buf()
    } else {
        cwd.join(path)
    };
    if !target.exists() {
        return Err(format!("Scan: {} does not exist.", target.display()).into());
    }
    let filter = args
        .get("severity_filter")
        .and_then(Value::as_str)
        .unwrap_or("all");

    let selected = select(args, cwd)?;

    let mut findings: Vec<Finding> = Vec::new();
    let mut ran: Vec<String> = Vec::new();
    let mut unavailable: Vec<Value> = Vec::new();
    let mut ended_by_sigsys = false;
    let mut resource_limits = Vec::new();
    let mut not_scanned: Vec<String> = Vec::new();
    let mut secret_files = None;

    for id in &selected {
        let Some(spec) = analyzer(id) else {
            unavailable.push(json!({
                "analyzer": id,
                "reason": format!(
                    "unknown analyzer; Scan knows {}",
                    known_analyzers().join(", ")
                ),
            }));
            continue;
        };
        match spec.binary {
            None => {
                let (found, unread) = if spec.id == "secrets" {
                    let (found, unread, files, omissions) = secrets_counted(&target, cwd);
                    secret_files = Some((files, omissions));
                    (found, unread)
                } else { builtin(spec.id, &target, cwd)? };
                findings.extend(found);
                not_scanned.extend(unread);
                ran.push(spec.id.to_string());
            }
            Some(binary) => match external(spec, binary, &target, cwd, posture, egress) {
                Ok((found, receipt)) => {
                    if let Some(receipt) = receipt { resource_limits.push(receipt); }
                    findings.extend(found);
                    ran.push(spec.id.to_string());
                }
                Err(failed) => {
                    ended_by_sigsys |= failed.ended_by_sigsys;
                    let mut unavailable_result = json!({"analyzer": spec.id, "reason": failed.message});
                    if let Some(observed) = failed.partial { unavailable_result["observation"] = json!(observed); }
                    unavailable.push(unavailable_result);
                }
            },
        }
    }

    let keep = |f: &Finding| filter == "all" || f.severity.as_str() == filter;
    let errors = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .count();
    let warnings = findings
        .iter()
        .filter(|f| f.severity == Severity::Warning)
        .count();
    let info = findings
        .iter()
        .filter(|f| f.severity == Severity::Info)
        .count();
    let shown: Vec<Value> = findings
        .iter()
        .filter(|f| keep(f))
        .map(Finding::to_json)
        .collect();

    let mut summary = Map::new();
    summary.insert("errors".into(), json!(errors));
    summary.insert("warnings".into(), json!(warnings));
    summary.insert("info".into(), json!(info));
    summary.insert("total".into(), json!(findings.len()));
    summary.insert("ran".into(), json!(ran));
    summary.insert("unavailable".into(), Value::Array(unavailable));
    if !resource_limits.is_empty() { summary.insert("resource_limits".into(), json!(resource_limits)); }
    not_scanned.sort();
    not_scanned.dedup();
    summary.insert("not_scanned".into(), json!(not_scanned));
    if let Some((files, omissions)) = secret_files { summary.insert("secret_scan".into(), json!({"files_scanned":files,"omissions":omissions,"pattern_families":["redaction_patterns","explicit_secret_assignment"]})); }

    let mut out = Map::new();
    out.insert("findings".into(), Value::Array(shown));
    out.insert("summary".into(), Value::Object(summary));
    Ok(super::Produced {
        result: out,
        ended_by_sigsys,
    })
}

fn select(args: &Map<String, Value>, cwd: &Path) -> Result<Vec<String>, String> {
    if let Some(list) = args.get("analyzers").and_then(Value::as_array) {
        let ids: Vec<String> = list
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        if !ids.is_empty() {
            return Ok(ids);
        }
    }

    if let Ok(config) = crate::config::held::for_the_session(cwd)
        && let Some(entry) = config.get("scan.analyzers")
        && let Some(nodes) = entry.node.as_array()
    {
        let ids: Vec<String> = nodes
            .iter()
            .filter_map(|n| n.as_str().map(str::to_string))
            .collect();
        if !ids.is_empty() {
            return Ok(ids);
        }
    }

    Ok(detected(cwd))
}

fn detected(cwd: &Path) -> Vec<String> {
    ANALYZERS
        .iter()
        .filter(|a| a.by_default)
        .filter(|a| a.detect.is_empty() || a.detect.iter().any(|f| cwd.join(f).exists()))
        .map(|a| a.id.to_string())
        .collect()
}

fn builtin(id: &str, target: &Path, cwd: &Path) -> Result<(Vec<Finding>, Vec<String>), String> {
    match id {
        "secrets" => Ok(secrets(target, cwd)),
        "licenses" => Ok((licenses(cwd), Vec::new())),
        other => Err(format!("Scan: `{other}` has no built-in implementation.")),
    }
}

fn secrets(target: &Path, cwd: &Path) -> (Vec<Finding>, Vec<String>) {
    let (found, unread, _, _) = secrets_counted(target, cwd);
    (found, unread)
}

fn secrets_counted(target: &Path, cwd: &Path) -> (Vec<Finding>, Vec<String>, usize, std::collections::BTreeMap<&'static str, usize>) {
    let redactor = crate::sandbox::redaction::Redactor::new();
    let assignments = crate::sandbox::redaction::advisory_secret_assignment();
    let mut scanned = 0;

    let mut findings = Vec::new();
    let (files, mut unread) = files_under(target, cwd);
    for file in files {
        let text = match super::beneath::read_beneath_up_to(cwd, &file, 4 * 1024 * 1024) {
            Ok((bytes, false)) => match String::from_utf8(bytes) {
                Ok(text) => text,
                Err(_) => { unread.note_scan_omission("non_utf8", format!("{} (non_utf8: not UTF-8 text)", rel(cwd, &file))); continue; },
            },
            Ok((_, true)) => {
                unread.note_scan_omission("size_limit", format!("{} (size_limit: larger than 4 MiB)", rel(cwd, &file)));
                continue;
            }
            Err(err) => {
                unread.note_scan_omission("unreadable", format!("{} (unreadable: {err})", rel(cwd, &file)));
                continue;
            }
        };
        scanned += 1;
        for (index, line) in text.lines().enumerate() {
            if let Some((kind, column)) = redactor.locate(line) {
                findings.push(Finding {
                    file: rel(cwd, &file),
                    line: index as u64 + 1,
                    column: column as u64,
                    severity: Severity::Error,
                    message: format!("possible {kind} in source"),
                    rule_id: "secrets/detected".to_string(),
                });
            } else if let Some(found) = assignments.find(line) {
                findings.push(Finding { file: rel(cwd, &file), line: index as u64 + 1, column: found.start() as u64 + 1, severity: Severity::Warning, message: "possible explicit secret assignment; review this value".into(), rule_id: "secrets/assignment".into() });
            }
        }
    }
    let counts = unread.counts.clone();
    (findings, unread.into_entries(), scanned, counts)
}

fn licenses(cwd: &Path) -> Vec<Finding> {
    let mut findings = Vec::new();
    let declared_in_file = license_file_spdx(cwd);

    for (manifest, key) in [
        ("Cargo.toml", "license"),
        ("package.json", "license"),
        ("pyproject.toml", "license"),
    ] {
        let Some(text) = read_at_the_root(cwd, manifest) else {
            continue;
        };
        match manifest_license(&text, key) {
            None => findings.push(Finding {
                file: manifest.to_string(),
                line: 1,
                column: 1,
                severity: Severity::Warning,
                message: format!("{manifest} declares no `{key}`; the project's terms cannot be determined from it"),
                rule_id: "licenses/undeclared".to_string(),
            }),
            Some((declared, line)) => {
                if let Some(from_file) = &declared_in_file
                    && !compatible(&declared, from_file)
                {
                    findings.push(Finding {
                        file: manifest.to_string(),
                        line,
                        column: 1,
                        severity: Severity::Error,
                        message: format!(
                            "{manifest} declares `{declared}` but the LICENSE file is `{from_file}`"
                        ),
                        rule_id: "licenses/mismatch".to_string(),
                    });
                }
            }
        }
    }
    findings
}

fn read_at_the_root(cwd: &Path, name: &str) -> Option<String> {
    match super::beneath::read_beneath_up_to(cwd, &cwd.join(name), 4 * 1024 * 1024) {
        Ok((bytes, false)) => String::from_utf8(bytes).ok(),
        _ => None,
    }
}

fn license_file_spdx(cwd: &Path) -> Option<String> {
    for name in ["LICENSE", "LICENSE.txt", "LICENSE.md", "COPYING"] {
        let Some(text) = read_at_the_root(cwd, name) else {
            continue;
        };
        let head: String = text.lines().take(30).collect::<Vec<_>>().join("\n");
        let upper = head.to_ascii_uppercase();
        for (needle, id) in [
            ("GNU AFFERO GENERAL PUBLIC LICENSE", "AGPL-3.0"),
            ("GNU GENERAL PUBLIC LICENSE", "GPL-3.0"),
            ("GNU LESSER GENERAL PUBLIC LICENSE", "LGPL-3.0"),
            ("APACHE LICENSE", "Apache-2.0"),
            ("MIT LICENSE", "MIT"),
            ("BSD 3-CLAUSE", "BSD-3-Clause"),
            ("MOZILLA PUBLIC LICENSE", "MPL-2.0"),
        ] {
            if upper.contains(needle) {
                return Some(id.to_string());
            }
        }
    }
    None
}

fn manifest_license(text: &str, key: &str) -> Option<(String, u64)> {
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        let matches_toml =
            trimmed.starts_with(key) && trimmed[key.len()..].trim_start().starts_with('=');
        let matches_json = trimmed.starts_with(&format!("\"{key}\""));
        if !(matches_toml || matches_json) {
            continue;
        }
        let value = line
            .split_once(['=', ':'])?
            .1
            .trim()
            .trim_end_matches(',')
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_string();
        if !value.is_empty() && !value.starts_with('{') {
            return Some((value, index as u64 + 1));
        }
    }
    None
}

fn compatible(declared: &str, from_file: &str) -> bool {
    let d = declared.to_ascii_uppercase();
    let f = from_file.to_ascii_uppercase();
    d.starts_with(&f) || f.starts_with(&d) || d.contains(&f)
}

fn external(
    spec: &Analyzer,
    binary: &str,
    target: &Path,
    cwd: &Path,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
) -> Result<(Vec<Finding>, Option<Value>), super::Failed> {
    let argv: Vec<String> = spec
        .argv
        .iter()
        .map(|a| {
            if *a == "{path}" {
                target.display().to_string()
            } else {
                (*a).to_string()
            }
        })
        .collect();

    crate::sandbox::manifest::check_exec("Scan", binary)?;

    let mut command = std::process::Command::new(binary);
    command.args(&argv).current_dir(cwd).env("NO_COLOR", "1");
    let wall = crate::sandbox::kill::tool_timeout_in(cwd, "Scan", None);
    let output =
        crate::sandbox::run::bounded_in_its_own_tree(command, wall, posture, egress).map_err(|e| crate::install::optional::launch_failure("Scan", binary, &e))?;

    if output.timed_out {
        return Err(format!(
            "`{binary}` exceeded {} and was killed",
            output.what_it_ran_past(wall.as_secs())
        )
        .into());
    }
    if let Some(note) = output.termination_note(binary) {
        return Err(super::Failed::stopped(
            note,
            &output,
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let parse = spec
        .parse
        .ok_or_else(|| format!("`{}` has no parser", spec.id))?;
    let text = format!("{stdout}\n{stderr}");
    judged(binary, output.exit_code, parse_output(parse, &text, cwd, spec.id), &text)
        .map(|found| (found, output.resource_limit_receipt()))
        .map_err(|why| super::Failed::stopped(why, &output))
}

fn judged(
    binary: &str,
    exit_code: Option<i32>,
    found: Vec<Finding>,
    text: &str,
) -> Result<Vec<Finding>, String> {
    if exit_code == Some(0) || !found.is_empty() {
        return Ok(found);
    }
    let how = match exit_code {
        Some(code) => format!("exited {code}"),
        None => "ended without an exit code".to_string(),
    };
    let said: String = text.trim().chars().take(400).collect();
    Err(format!(
        "`{binary}` {how} and reported nothing Scan could read, so it did not scan this path; \
         an empty result here is not a clean one. It said: {said}"
    ))
}

fn parse_output(parse: Parse, text: &str, cwd: &Path, analyzer: &str) -> Vec<Finding> {
    match parse {
        Parse::RuffJson => ruff(text, cwd),
        Parse::EslintJson => eslint(text, cwd),
        Parse::CargoJson => cargo_json(text),
        Parse::CargoAuditJson => cargo_audit(text),
        Parse::PipAuditJson => pip_audit(text),
        Parse::NpmAuditJson => npm_audit(text),
        Parse::ColonSeparated => colon_separated(text, analyzer),
        Parse::TypeScript => typescript(text),
    }
}

fn json_document(text: &str) -> Option<Value> {
    for (index, ch) in text.char_indices() {
        if ch != '{' && ch != '[' {
            continue;
        }
        let mut stream = serde_json::Deserializer::from_str(&text[index..]).into_iter::<Value>();
        if let Some(Ok(value)) = stream.next() {
            return Some(value);
        }
    }
    None
}

fn ruff(text: &str, cwd: &Path) -> Vec<Finding> {
    let Some(Value::Array(items)) = json_document(text) else {
        return Vec::new();
    };
    items
        .iter()
        .map(|item| {
            let code = item["code"].as_str().unwrap_or("ruff").to_string();
            Finding {
                file: rel(cwd, Path::new(item["filename"].as_str().unwrap_or(""))),
                line: item["location"]["row"].as_u64().unwrap_or(0),
                column: item["location"]["column"].as_u64().unwrap_or(0),
                severity: if code.starts_with("E9") || code.starts_with("F82") {
                    Severity::Error
                } else {
                    Severity::Warning
                },
                message: item["message"].as_str().unwrap_or("").to_string(),
                rule_id: code,
            }
        })
        .collect()
}

fn eslint(text: &str, cwd: &Path) -> Vec<Finding> {
    let Some(Value::Array(files)) = json_document(text) else {
        return Vec::new();
    };
    let mut findings = Vec::new();
    for file in &files {
        let path = file["filePath"].as_str().unwrap_or("");
        for message in file["messages"].as_array().unwrap_or(&Vec::new()) {
            findings.push(Finding {
                file: rel(cwd, Path::new(path)),
                line: message["line"].as_u64().unwrap_or(0),
                column: message["column"].as_u64().unwrap_or(0),
                severity: match message["severity"].as_u64() {
                    Some(2) => Severity::Error,
                    _ => Severity::Warning,
                },
                message: message["message"].as_str().unwrap_or("").to_string(),
                rule_id: message["ruleId"].as_str().unwrap_or("eslint").to_string(),
            });
        }
    }
    findings
}

fn cargo_json(text: &str) -> Vec<Finding> {
    let mut findings = Vec::new();
    for line in text.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if value["reason"] != json!("compiler-message") {
            continue;
        }
        let message = &value["message"];
        let level = message["level"].as_str().unwrap_or("warning");
        let Some(span) = message["spans"].as_array().and_then(|s| s.first()) else {
            continue;
        };
        findings.push(Finding {
            file: span["file_name"].as_str().unwrap_or("").to_string(),
            line: span["line_start"].as_u64().unwrap_or(0),
            column: span["column_start"].as_u64().unwrap_or(0),
            severity: Severity::parse(level),
            message: message["message"].as_str().unwrap_or("").to_string(),
            rule_id: message["code"]["code"]
                .as_str()
                .unwrap_or("clippy")
                .to_string(),
        });
    }
    findings
}

fn cargo_audit(text: &str) -> Vec<Finding> {
    let Some(doc) = json_document(text) else {
        return Vec::new();
    };
    let mut findings = Vec::new();
    for vuln in doc["vulnerabilities"]["list"]
        .as_array()
        .unwrap_or(&Vec::new())
    {
        let advisory = &vuln["advisory"];
        findings.push(Finding {
            file: "Cargo.lock".to_string(),
            line: 0,
            column: 0,
            severity: Severity::Error,
            message: format!(
                "{} {}: {}",
                vuln["package"]["name"].as_str().unwrap_or("?"),
                vuln["package"]["version"].as_str().unwrap_or("?"),
                advisory["title"].as_str().unwrap_or("known vulnerability")
            ),
            rule_id: advisory["id"].as_str().unwrap_or("RUSTSEC").to_string(),
        });
    }
    findings
}

fn pip_audit(text: &str) -> Vec<Finding> {
    let Some(doc) = json_document(text) else {
        return Vec::new();
    };
    let deps = doc["dependencies"].as_array().or_else(|| doc.as_array());
    let mut findings = Vec::new();
    for dep in deps.unwrap_or(&Vec::new()) {
        for vuln in dep["vulns"].as_array().unwrap_or(&Vec::new()) {
            findings.push(Finding {
                file: "requirements.txt".to_string(),
                line: 0,
                column: 0,
                severity: Severity::Error,
                message: format!(
                    "{} {}: {}",
                    dep["name"].as_str().unwrap_or("?"),
                    dep["version"].as_str().unwrap_or("?"),
                    vuln["description"]
                        .as_str()
                        .unwrap_or("known vulnerability")
                        .lines()
                        .next()
                        .unwrap_or("known vulnerability")
                ),
                rule_id: vuln["id"].as_str().unwrap_or("PYSEC").to_string(),
            });
        }
    }
    findings
}

fn npm_audit(text: &str) -> Vec<Finding> {
    let Some(doc) = json_document(text) else {
        return Vec::new();
    };
    let Some(vulns) = doc["vulnerabilities"].as_object() else {
        return Vec::new();
    };
    vulns
        .iter()
        .map(|(name, entry)| Finding {
            file: "package-lock.json".to_string(),
            line: 0,
            column: 0,
            severity: Severity::parse(entry["severity"].as_str().unwrap_or("warning")),
            message: format!(
                "{name}: {} advisory in {}",
                entry["severity"].as_str().unwrap_or("?"),
                entry["range"].as_str().unwrap_or("installed version")
            ),
            rule_id: "npm-audit".to_string(),
        })
        .collect()
}

fn colon_separated(text: &str, analyzer: &str) -> Vec<Finding> {
    let mut findings = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.splitn(5, ':').collect();
        if parts.len() < 4 {
            continue;
        }
        let Ok(row) = parts[1].trim().parse::<u64>() else {
            continue;
        };
        let (column, severity_at, rest) = match parts[2].trim().parse::<u64>() {
            Ok(column) => (column, 3, parts.get(4).copied().unwrap_or("")),
            Err(_) => (0, 2, parts[3]),
        };
        let severity = Severity::parse(parts[severity_at]);
        let message = rest.trim().to_string();
        let rule_id = message
            .rsplit_once('[')
            .and_then(|(_, tail)| tail.strip_suffix(']'))
            .map(str::to_string)
            .unwrap_or_else(|| analyzer.to_string());
        findings.push(Finding {
            file: parts[0].to_string(),
            line: row,
            column,
            severity,
            message,
            rule_id,
        });
    }
    findings
}

fn typescript(text: &str) -> Vec<Finding> {
    let mut findings = Vec::new();
    for line in text.lines() {
        let Some((location, tail)) = line.split_once("): ") else {
            continue;
        };
        let Some((file, position)) = location.split_once('(') else {
            continue;
        };
        let Some((row, column)) = position.split_once(',') else {
            continue;
        };
        let (Ok(row), Ok(column)) = (row.trim().parse::<u64>(), column.trim().parse::<u64>())
        else {
            continue;
        };
        let (severity, rest) = match tail.split_once(' ') {
            Some((word, rest)) => (Severity::parse(word), rest),
            None => (Severity::Warning, tail),
        };
        let (rule_id, message) = match rest.split_once(": ") {
            Some((code, message)) => (code.trim().to_string(), message.trim().to_string()),
            None => ("tsc".to_string(), rest.trim().to_string()),
        };
        findings.push(Finding {
            file: file.to_string(),
            line: row,
            column,
            severity,
            message,
            rule_id,
        });
    }
    findings
}

#[derive(Default)]
struct ScanOmissions {
    examples: Vec<String>,
    counts: std::collections::BTreeMap<&'static str, usize>,
}

impl ScanOmissions {
    fn note_scan_omission(&mut self, reason: &'static str, entry: String) {
        *self.counts.entry(reason).or_default() += 1;
        if self.examples.len() < 50 { self.examples.push(entry.chars().take(1024).collect()); }
    }

    fn into_entries(mut self) -> Vec<String> {
        let count: usize = self.counts.values().sum();
        if count > self.examples.len() {
            self.examples.push(format!("{} omitted entries; showing at most 50 examples. Reason counts: {}", count, self.counts.iter().map(|(reason, n)| format!("{reason} {n}")).collect::<Vec<_>>().join(", ")));
        }
        self.examples
    }
}

type FolderToWalk = (std::path::PathBuf, usize, Option<(std::rc::Rc<crate::storage::listing::HeldFolder>, std::ffi::OsString)>);

const FOLDERS_DEEP_THE_SCAN_WALKS: usize = 256;

fn files_under(target: &Path, cwd: &Path) -> (Vec<std::path::PathBuf>, ScanOmissions) {
    let mut out = Vec::new();
    let mut unread = ScanOmissions::default();
    let metadata = match std::fs::symlink_metadata(target) {
        Ok(metadata) => metadata,
        Err(err) => {
            unread.note_scan_omission("unreadable", format!("{} (unreadable: {err})", rel(cwd, target)));
            return (out, unread);
        }
    };
    if metadata.file_type().is_symlink() {
        unread.note_scan_omission("symlink", format!("{} (symlink: not followed)", rel(cwd, target)));
        return (out, unread);
    }
    #[cfg(test)]
    crate::storage::listing::a_change_due_after_typing(target);
    if metadata.is_file() {
        if metadata.len() > 4 * 1024 * 1024 {
            unread.note_scan_omission("size_limit", format!("{} (size_limit: larger than 4 MiB)", rel(cwd, target)));
        } else { out.push(target.to_path_buf()); }
        return (out, unread);
    }
    let mut stack: Vec<FolderToWalk> = vec![(target.to_path_buf(), 0, None)];
    while let Some((dir, depth, inside)) = stack.pop() {
        let opened = match inside {
            Some((parent, name)) => parent.opened_inside(&name),
            None if dir != cwd && dir.starts_with(cwd) => crate::storage::listing::HeldFolder::opened_down_from(cwd, &dir),
            None => crate::storage::listing::HeldFolder::opened_at_without_following(&dir),
        };
        let listed = opened.and_then(|folder| folder.names_inside().map(|names| (std::rc::Rc::new(folder), names)));
        let (folder, names) = match listed {
            Ok(listed) => listed,
            Err(err) => {
                unread.note_scan_omission("unreadable", format!("{}/ (unreadable: {err})", rel(cwd, &dir)));
                continue;
            }
        };
        for entry in names {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    unread.note_scan_omission("unreadable", format!("an entry of {}/ (unreadable: {err})", rel(cwd, &dir)));
                    continue;
                }
            };
            let path = dir.join(&entry);
            let name = entry.to_string_lossy().to_string();
            let meta = match folder.described(&entry) {
                Ok(meta) => meta,
                Err(err) => {
                    unread.note_scan_omission("unreadable", format!("{} (unreadable: {err})", rel(cwd, &path)));
                    continue;
                }
            };
            if meta.is_symlink {
                unread.note_scan_omission("symlink", format!("{} (symlink: not followed)", rel(cwd, &path)));
            } else if meta.is_dir {
                if SKIP.contains(&name.as_str()) {
                    unread.note_scan_omission("skipped_directory", format!("{}/ (skipped_directory: excluded directory family)", rel(cwd, &path)));
                } else if depth + 1 > FOLDERS_DEEP_THE_SCAN_WALKS {
                    unread.note_scan_omission("depth_limit", format!("{}/ (depth_limit: deeper than {FOLDERS_DEEP_THE_SCAN_WALKS} folders)", rel(cwd, &path)));
                } else { stack.push((path, depth + 1, Some((std::rc::Rc::clone(&folder), entry.clone())))); }
            } else if meta.is_file {
                if meta.size > 4 * 1024 * 1024 {
                    unread.note_scan_omission("size_limit", format!("{} (size_limit: larger than 4 MiB)", rel(cwd, &path)));
                } else { out.push(path); }
            } else {
                unread.note_scan_omission("unsupported_file", format!("{} (unsupported_file: not a regular text file)", rel(cwd, &path)));
            }
        }
    }
    out.sort();
    (out, unread)
}

fn rel(cwd: &Path, path: &Path) -> String {
    path.strip_prefix(cwd).unwrap_or(path).display().to_string()
}

pub fn scan_execution_plan(args: &Map<String, Value>, cwd: &Path) -> Result<String, String> {
    Ok(select(args, cwd)?.iter().map(|id| {
        match analyzer(id) {
            Some(spec) => match spec.binary {
                Some(binary) => format!("{binary} {}", spec.argv.join(" ")),
                None => format!("built-in {} (no external program)", spec.id),
            },
            None => format!("unknown analyzer {id} (not executed)"),
        }
    }).collect::<Vec<_>>().join("; "))
}


#[cfg(test)]
mod tests {
    #[test]
    fn the_scan_stops_at_its_folder_depth_and_says_so() {
        let root = crate::storage::scratch::root().join(format!("scan-depth-{}", crate::session::live::new_id()));
        let mut at_the_limit = root.join("project");
        for _ in 0..super::FOLDERS_DEEP_THE_SCAN_WALKS { at_the_limit.push("d"); }
        std::fs::create_dir_all(at_the_limit.join("d")).unwrap();
        let bottom = at_the_limit.join("bottom.txt");
        std::fs::write(&bottom, "bottom").unwrap();
        std::fs::write(at_the_limit.join("d").join("far.txt"), "far").unwrap();
        let (walked, omitted) = super::files_under(&root.join("project"), &root.join("project"));
        let omitted = omitted.into_entries();
        let _ = std::fs::remove_dir_all(&root);
        assert!(walked.contains(&bottom), "the scan did not list a file at exactly its folder depth: {walked:?}");
        assert!(!walked.iter().any(|path| path.ends_with("far.txt")), "the scan walked past its folder depth, holding a folder open for every level");
        assert!(omitted.iter().any(|said| said.contains("depth_limit")), "the scan stopped at its depth without saying so: {omitted:?}");
    }

    #[test]
    fn a_link_above_the_scanned_folder_does_not_redirect_the_walk() {
        let root = crate::storage::scratch::root().join(format!("scan-link-above-{}", crate::session::live::new_id()));
        let (project, elsewhere) = (root.join("project"), root.join("elsewhere"));
        std::fs::create_dir_all(project.join("real").join("kept")).unwrap();
        std::fs::create_dir_all(elsewhere.join("kept")).unwrap();
        std::fs::write(project.join("real").join("kept").join("own.txt"), "own").unwrap();
        std::fs::write(elsewhere.join("kept").join("planted-name.txt"), "planted").unwrap();
        std::os::unix::fs::symlink(&elsewhere, project.join("linked")).unwrap();
        let (own, _) = super::files_under(&project.join("real").join("kept"), &project);
        let (through, omitted) = super::files_under(&project.join("linked").join("kept"), &project);
        let omitted = omitted.into_entries();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(own, vec![project.join("real").join("kept").join("own.txt")], "the control failed: the scan did not list a folder's own file");
        assert!(!through.iter().any(|path| path.ends_with("planted-name.txt")) && !omitted.iter().any(|said| said.contains("planted-name")), "the scan walked a folder reached through a link above it, and named what it found there: {through:?} {omitted:?}");
        assert!(omitted.iter().any(|said| said.contains("unreadable")), "the folder reached through a link was neither walked nor said to be omitted: {omitted:?}");
    }

    #[test]
    fn a_top_folder_swapped_for_a_link_after_it_was_typed_is_not_walked_by_the_scan() {
        let root = crate::storage::scratch::root().join(format!("scan-top-swap-{}", crate::session::live::new_id()));
        let (project, elsewhere) = (root.join("project"), root.join("elsewhere"));
        std::fs::create_dir_all(project.join("kept")).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(project.join("kept").join("own.txt"), "own").unwrap();
        std::fs::write(elsewhere.join("planted.txt"), "planted").unwrap();
        let top = project.join("kept");
        let (before, _) = super::files_under(&top, &project);
        let (folder, link_to) = (top.clone(), elsewhere.clone());
        let (walked, omitted) = crate::storage::listing::with_a_change_after_typing(&top, move || {
            std::fs::rename(&folder, folder.with_file_name("kept-moved")).unwrap();
            std::os::unix::fs::symlink(&link_to, &folder).unwrap();
        }, || super::files_under(&top, &project));
        let omitted = omitted.into_entries();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(before, vec![top.join("own.txt")], "the control failed: the scan did not list the folder's own file before the swap");
        assert!(!walked.iter().any(|path| path.ends_with("planted.txt")), "the scan listed a file through its top folder swapped for a link after it was typed: {walked:?}");
        assert!(omitted.iter().any(|said| said.contains("kept") && said.contains("unreadable")), "the swapped top folder was neither walked nor said to be omitted: {omitted:?}");
    }

    #[test]
    fn a_folder_swapped_for_a_link_after_it_was_typed_is_not_walked_by_the_scan() {
        let root = crate::storage::scratch::root().join(format!("scan-swap-{}", crate::session::live::new_id()));
        let (project, elsewhere) = (root.join("project"), root.join("elsewhere"));
        std::fs::create_dir_all(project.join("kept")).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(project.join("kept").join("own.txt"), "own").unwrap();
        std::fs::write(elsewhere.join("planted.txt"), "planted").unwrap();
        let swap = |folder: &std::path::Path, elsewhere: &std::path::Path| {
            let (folder, elsewhere) = (folder.to_path_buf(), elsewhere.to_path_buf());
            move || {
                std::fs::rename(&folder, folder.with_file_name("kept-moved")).unwrap();
                std::os::unix::fs::symlink(&elsewhere, &folder).unwrap();
            }
        };
        let (before, _) = super::files_under(&project, &project);
        let (walked, omitted) = crate::storage::listing::with_a_change_after_typing(&project.join("kept"), swap(&project.join("kept"), &elsewhere), || super::files_under(&project, &project));
        let omitted = omitted.into_entries();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(before, vec![project.join("kept").join("own.txt")], "the control failed: the scan did not list the project's own file before the swap");
        assert!(!walked.iter().any(|path| path.ends_with("planted.txt")), "the scan listed a file through a folder swapped for a link after it was typed: {walked:?}");
        assert!(omitted.iter().any(|said| said.contains("kept")), "the swapped folder was neither walked nor said to be omitted: {omitted:?}");
    }

    #[test]
    fn a_file_named_past_path_max_is_listed_by_the_scan() {
        let (root, deep, name) = crate::storage::listing::a_folder_past_path_max("scan");
        let (found, omitted) = super::files_under(&deep, &deep);
        let omitted = omitted.into_entries();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found, vec![deep.join(&name)], "the scan walk did not list a file whose whole path is past PATH_MAX; it omitted: {omitted:?}");
        assert!(omitted.is_empty(), "the scan walk called a file past PATH_MAX unreadable: {omitted:?}");
    }

    #[test]
    fn process_limit_reporting_scan_receipt() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("limit-scan-{}", crate::session::live::new_id()));
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let program = bin.join("ruff");
        std::fs::write(&program, "#!/bin/sh\nprintf '[{\"code\":\"F001\",\"message\":\"native diagnostic\",\"location\":{\"row\":1,\"column\":1},\"filename\":\"source.py\"}]'\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let paths = std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())).collect::<Vec<_>>();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tools::scan::tests::process_limit_reporting_scan_worker", "--ignored", "--nocapture"])
            .env("RESOLUTE_LIMIT_FIXTURE", &root).env("PATH", std::env::join_paths(paths).unwrap()).output().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }

    #[test]
    #[ignore = "invoked by its receipt gate with an isolated executable path"]
    fn process_limit_reporting_scan_worker() {
        let root = std::path::PathBuf::from(std::env::var_os("RESOLUTE_LIMIT_FIXTURE").unwrap());
        std::fs::write(root.join("source.py"), "pass").unwrap();
        for injected in [false, true] {
            if injected { crate::sandbox::run::INJECTED_BREACH.with(|held| *held.borrow_mut() = Some(crate::sandbox::cgroup::Breach { limit:crate::sandbox::cgroup::Limit::Pids, limit_value:"16".into(), current_value:"1".into() })); }
            let answer = super::run(serde_json::json!({"path":".","analyzers":["ruff"]}).as_object().unwrap(), &root, crate::sandbox::run::Posture { waiver:Default::default(), sandboxed:false }, &Default::default());
            crate::sandbox::run::INJECTED_BREACH.with(|held| held.borrow_mut().take());
            let result = answer.unwrap_or_else(|why| panic!("{}", why.message)).result;
            assert_eq!(result["findings"].as_array().unwrap().len(), 1);
            assert_eq!(result["findings"][0]["message"], "native diagnostic");
            assert_eq!(result["summary"]["ran"], serde_json::json!(["ruff"]));
            assert_eq!(result["summary"].get("resource_limits").is_some(), injected);
            if injected {
                assert_eq!(result["summary"]["resource_limits"][0]["exit_code"], 0);
                assert_eq!(result["summary"]["resource_limits"][0]["action_taken"], "process_creation_refused");
            }
        }
    }


    #[test]
    fn process_limit_reporting_keeps_native_parser_streams_unchanged() {
        let run = || {
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", "printf '{\"findings\":[]}'; printf 'native diagnostic' >&2"]);
            crate::sandbox::run::bounded_in_its_own_tree(command, std::time::Duration::from_secs(2), crate::sandbox::run::Posture { waiver: Default::default(), sandboxed: false }, &Default::default()).unwrap()
        };
        let control = run();
        assert_eq!(control.exit_code, Some(0));
        assert_eq!(control.stdout, br#"{"findings":[]}"#);
        assert_eq!(control.stderr, b"native diagnostic");
        crate::sandbox::run::INJECTED_BREACH.with(|held| *held.borrow_mut() = Some(crate::sandbox::cgroup::Breach { limit: crate::sandbox::cgroup::Limit::Pids, limit_value: "16".into(), current_value: "1".into() }));
        let observed = run();
        crate::sandbox::run::INJECTED_BREACH.with(|held| held.borrow_mut().take());
        assert_eq!(observed.breach.unwrap().action_taken(), "process_creation_refused");
        assert_eq!(observed.stdout, control.stdout);
        assert_eq!(observed.stderr, control.stderr, "limit reporting changed the parser's raw input stream");
    }

    use super::*;

    #[test]
    fn a_file_the_secret_scan_could_not_read_is_named_and_a_binary_one_is_not() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-scan-unread-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plain.txt"), "nothing to see\n").unwrap();
        std::fs::write(dir.join("image.bin"), [0xff_u8, 0xfe, 0x00, 0x81]).unwrap();
        std::fs::write(dir.join("locked.txt"), "hidden\n").unwrap();
        std::fs::set_permissions(dir.join("locked.txt"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::read(dir.join("locked.txt")).is_ok();

        let (_, unread) = secrets(&dir, &dir);
        std::fs::set_permissions(dir.join("locked.txt"), std::fs::Permissions::from_mode(0o644)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(unread.iter().any(|said| said.starts_with("image.bin (non_utf8:")), "a non-UTF-8 omission has no reason: {unread:?}");
        assert!(!unread.iter().any(|said| said.contains("plain.txt")), "a checked text file was named as omitted: {unread:?}");
        if readable {
            crate::enforcement::stood_down(
                "a file the secret scan could not read",
                Some("this account reads a mode-000 file, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert!(
            unread.iter().any(|said| said.starts_with("locked.txt")),
            "a file the scan could not read was left out of what it says it scanned: {unread:?}"
        );
        assert!(
            !unread.iter().any(|said| said.starts_with("image.bin (unreadable:")),
            "a binary omission was mislabeled as a read failure: {unread:?}"
        );
    }

    #[test]
    fn every_analyzer_binary_is_one_the_manifest_allows() {
        for analyzer in ANALYZERS {
            let Some(binary) = analyzer.binary else {
                continue;
            };
            assert!(
                crate::sandbox::manifest::check_exec("Scan", binary).is_ok(),
                "Scan's `{}` analyzer runs `{binary}`, which its manifest does not allow",
                analyzer.id
            );
        }
        assert!(crate::sandbox::manifest::check_exec("Scan", "bash").is_err());
    }

    fn tmp(tag: &str) -> std::path::PathBuf {
        let d = crate::storage::scratch::root().join(format!(
            "resolute-scan-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn go(dir: &Path, args: Value) -> Map<String, Value> {
        run(
            args.as_object().unwrap(),
            dir,
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap()
        .result
    }

    #[test]
    fn secret_assignments_are_advisory_below_the_redaction_floor_and_show_coverage() {
        let d = tmp("short-secret-assignments");
        std::fs::write(d.join("settings.txt"), "password = \"hunter2\"\ntoken: \"abc\"\nsecret = \"\"\ndescription = \"ordinary words\"\n").unwrap();
        let out = Value::Object(go(&d, json!({"path":".","analyzers":["secrets"]})));
        assert_eq!(out["findings"].as_array().unwrap().len(), 2, "{out}");
        assert_eq!(out["summary"]["secret_scan"]["files_scanned"], 1);
        assert!(out["summary"]["secret_scan"]["pattern_families"].as_array().unwrap().len() >= 2);
        assert!(!out.to_string().contains("hunter2"));
        assert!(crate::sandbox::redaction::Redactor::new().locate("password = \"hunter2\"").is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn short_and_compound_secret_assignments_are_findings_but_empty_values_are_not() {
        let d = tmp("short-compound-secrets");
        std::fs::write(d.join("settings.txt"), "password = \"a\"\npassword = \"ab\"\nDB_PASSWORD = \"hunter2\"\nservice_access_token_prod = \"xy\"\nsecret = \"\"\ndescription = \"ordinary words\"\n").unwrap();
        let out = Value::Object(go(&d, json!({"path":".", "analyzers":["secrets"]})));
        let findings = out["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 4, "{out}");
        assert_eq!(findings.iter().map(|found| found["line"].as_u64().unwrap()).collect::<Vec<_>>(), [1, 2, 3, 4]);
        assert!(!out.to_string().contains("hunter2"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn secret_scan_counts_each_omission_reason_and_bounds_its_examples() {
        let d = tmp("scan-omissions");
        std::fs::write(d.join("control.txt"), "description = ordinary").unwrap();
        std::fs::write(d.join("binary"), [0xff, 0xfe]).unwrap();
        std::fs::File::create(d.join("large")).unwrap().set_len(4 * 1024 * 1024 + 1).unwrap();
        std::os::unix::fs::symlink(d.join("control.txt"), d.join("linked")).unwrap();
        std::fs::create_dir(d.join("node_modules")).unwrap();
        let out = Value::Object(go(&d, json!({"path":".", "analyzers":["secrets"]})));
        assert_eq!(out["summary"]["secret_scan"]["files_scanned"], 1, "{out}");
        for reason in ["non_utf8", "size_limit", "symlink", "skipped_directory"] {
            assert_eq!(out["summary"]["secret_scan"]["omissions"][reason], 1, "{out}");
            assert!(out["summary"]["not_scanned"].to_string().contains(reason), "{out}");
        }
        for index in 0..80 { std::fs::write(d.join(format!("binary-{index}")), [0xff]).unwrap(); }
        let out = Value::Object(go(&d, json!({"path":".", "analyzers":["secrets"]})));
        assert_eq!(out["summary"]["secret_scan"]["omissions"]["non_utf8"], 81, "{out}");
        assert!(out["summary"]["not_scanned"].as_array().unwrap().len() <= 51, "{out}");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_secret_scanner_reports_the_kind_and_never_the_value() {
        let d = tmp("secrets");
        std::fs::write(
            d.join("config.py"),
            "port = 8080\nKEY = \"sk-abcdefghijklmnopqrstuvwxyz0123\"\n",
        )
        .unwrap();
        let out = go(&d, json!({"path": ".", "analyzers": ["secrets"]}));
        let findings = out["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0]["line"], json!(2));
        assert_eq!(findings[0]["severity"], json!("error"));
        assert_eq!(findings[0]["rule_id"], json!("secrets/detected"));
        assert!(findings[0]["message"].as_str().unwrap().contains("api_key"));
        assert!(
            !findings[0]["message"].as_str().unwrap().contains("sk-abc"),
            "the finding quoted the secret it found"
        );
        assert!(findings[0]["column"].as_u64().unwrap() > 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_analyzer_that_ran_and_failed_is_not_listed_as_clean() {
        let failed = judged("eslint", Some(2), Vec::new(), "Oops! Something went wrong! :(\nESLint couldn't find a configuration file.");
        let Err(why) = failed else {
            panic!("an analyzer that exited 2 and reported nothing was taken as a clean scan");
        };
        assert!(why.contains("exited 2") && why.contains("couldn't find a configuration file"), "{why}");
        assert!(judged("ruff", Some(0), Vec::new(), "[]").is_ok_and(|found| found.is_empty()), "the control failed: a clean run is not clean");
        let finding = parse_output(Parse::ColonSeparated, "a.py:3:1: E302 expected 2 blank lines", std::path::Path::new("."), "pylint");
        assert!(!finding.is_empty(), "the control failed: the fixture finding did not parse");
        assert!(judged("pylint", Some(1), finding, "").is_ok(), "a linter that exits 1 because it found something was taken as failed");
    }

    #[test]
    fn an_analyzer_that_is_not_installed_is_reported_not_skipped() {
        let d = tmp("missing");
        let out = go(&d, json!({"path": ".", "analyzers": ["ruff"]}));
        let unavailable = out["summary"]["unavailable"].as_array().unwrap();
        assert_eq!(out["summary"]["ran"].as_array().unwrap().len(), 0);
        assert_eq!(unavailable.len(), 1);
        assert_eq!(unavailable[0]["analyzer"], json!("ruff"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_unknown_analyzer_name_lists_the_ones_that_exist() {
        let d = tmp("unknown");
        let out = go(&d, json!({"path": ".", "analyzers": ["shellcheck"]}));
        let reason = out["summary"]["unavailable"][0]["reason"].as_str().unwrap();
        assert!(reason.contains("secrets"), "{reason}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_severity_filter_hides_findings_but_never_the_counts() {
        let d = tmp("filter");
        std::fs::write(
            d.join("a.py"),
            "TOKEN = \"sk-abcdefghijklmnopqrstuvwxyz0123\"\n",
        )
        .unwrap();
        let out = go(
            &d,
            json!({"path": ".", "analyzers": ["secrets"], "severity_filter": "warning"}),
        );
        assert!(out["findings"].as_array().unwrap().is_empty());
        assert_eq!(
            out["summary"]["errors"],
            json!(1),
            "the count must survive the filter"
        );
        assert_eq!(out["summary"]["total"], json!(1));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_manifest_with_no_license_is_a_warning() {
        let d = tmp("nolicense");
        std::fs::write(d.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        let out = go(&d, json!({"path": ".", "analyzers": ["licenses"]}));
        let findings = out["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0]["rule_id"], json!("licenses/undeclared"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_manifest_that_contradicts_the_license_file_is_an_error() {
        let d = tmp("mismatch");
        std::fs::write(
            d.join("Cargo.toml"),
            "[package]\nname = \"x\"\nlicense = \"MIT\"\n",
        )
        .unwrap();
        std::fs::write(
            d.join("LICENSE"),
            "GNU AFFERO GENERAL PUBLIC LICENSE\nVersion 3\n",
        )
        .unwrap();
        let out = go(&d, json!({"path": ".", "analyzers": ["licenses"]}));
        let findings = out["findings"].as_array().unwrap();
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0]["rule_id"], json!("licenses/mismatch"));
        assert_eq!(findings[0]["severity"], json!("error"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_more_precise_spdx_id_is_not_a_mismatch() {
        let d = tmp("spdx");
        std::fs::write(
            d.join("Cargo.toml"),
            "[package]\nlicense = \"AGPL-3.0-only\"\n",
        )
        .unwrap();
        std::fs::write(d.join("LICENSE"), "GNU AFFERO GENERAL PUBLIC LICENSE\n").unwrap();
        let out = go(&d, json!({"path": ".", "analyzers": ["licenses"]}));
        assert!(out["findings"].as_array().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ruff_json_becomes_the_declared_finding_shape() {
        let text = r#"[{"code":"F821","message":"Undefined name `x`","filename":"/p/a.py",
          "location":{"row":3,"column":7}}]"#;
        let found = parse_output(Parse::RuffJson, text, Path::new("/p"), "ruff");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].file, "a.py");
        assert_eq!(found[0].line, 3);
        assert_eq!(found[0].column, 7);
        assert_eq!(found[0].rule_id, "F821");
        assert!(
            matches!(found[0].severity, Severity::Error),
            "F82x stops the program"
        );
    }

    #[test]
    fn eslint_severity_two_is_an_error_and_one_is_a_warning() {
        let text = r#"[{"filePath":"/p/a.js","messages":[
            {"line":1,"column":2,"severity":2,"message":"bad","ruleId":"no-undef"},
            {"line":5,"column":1,"severity":1,"message":"meh","ruleId":"semi"}]}]"#;
        let found = parse_output(Parse::EslintJson, text, Path::new("/p"), "eslint");
        assert_eq!(found.len(), 2);
        assert!(matches!(found[0].severity, Severity::Error));
        assert!(matches!(found[1].severity, Severity::Warning));
        assert_eq!(found[0].file, "a.js");
    }

    #[test]
    fn clippy_progress_lines_are_not_findings() {
        let text = concat!(
            r#"{"reason":"compiler-artifact","target":{"name":"x"}}"#,
            "\n",
            r#"{"reason":"compiler-message","message":{"level":"warning","message":"unused","code":{"code":"unused_variables"},"spans":[{"file_name":"src/a.rs","line_start":9,"column_start":5}]}}"#,
            "\n",
            r#"{"reason":"build-finished","success":false}"#,
        );
        let found = parse_output(Parse::CargoJson, text, Path::new("/p"), "clippy");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].file, "src/a.rs");
        assert_eq!(found[0].line, 9);
        assert_eq!(found[0].rule_id, "unused_variables");
    }

    #[test]
    fn mypy_lines_parse_with_and_without_a_column() {
        let text = "a.py:12:5: error: Incompatible return value  [return-value]\n\
                    b.py:3: note: see here\n\
                    not a finding at all\n";
        let found = parse_output(Parse::ColonSeparated, text, Path::new("/p"), "mypy");
        assert_eq!(found.len(), 2, "{}", found.len());
        assert_eq!(found[0].line, 12);
        assert_eq!(found[0].column, 5);
        assert_eq!(found[0].rule_id, "return-value");
        assert!(matches!(found[0].severity, Severity::Error));
        assert_eq!(
            found[1].column, 0,
            "a line with no column reports none, not a wrong one"
        );
        assert!(matches!(found[1].severity, Severity::Info));
    }

    #[test]
    fn tsc_diagnostics_parse() {
        let text = "src/a.ts(4,13): error TS2304: Cannot find name 'foo'.\n";
        let found = parse_output(Parse::TypeScript, text, Path::new("/p"), "tsc");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].file, "src/a.ts");
        assert_eq!(found[0].line, 4);
        assert_eq!(found[0].column, 13);
        assert_eq!(found[0].rule_id, "TS2304");
        assert!(found[0].message.starts_with("Cannot find name"));
    }

    #[test]
    fn cargo_audit_advisories_become_errors_against_the_lockfile() {
        let text = r#"{"vulnerabilities":{"found":true,"count":1,"list":[
            {"advisory":{"id":"RUSTSEC-2024-0001","title":"Buffer overflow"},
             "package":{"name":"thing","version":"1.0.0"}}]}}"#;
        let found = parse_output(Parse::CargoAuditJson, text, Path::new("/p"), "cargo-audit");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].rule_id, "RUSTSEC-2024-0001");
        assert_eq!(found[0].file, "Cargo.lock");
        assert!(matches!(found[0].severity, Severity::Error));
    }

    #[test]
    fn json_is_found_even_when_the_analyzer_printed_a_banner_first() {
        let text = "warning: something\n[{\"code\":\"E501\",\"message\":\"long\",\
                    \"filename\":\"a.py\",\"location\":{\"row\":1,\"column\":1}}]";
        let found = parse_output(Parse::RuffJson, text, Path::new("/p"), "ruff");
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn a_path_that_does_not_exist_is_an_error_not_an_empty_scan() {
        let d = tmp("nopath");
        let err = run(
            json!({"path": "nope"}).as_object().unwrap(),
            &d,
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap_err()
        .message;
        assert!(err.contains("does not exist"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_default_set_is_the_built_ins_plus_what_the_project_looks_like() {
        let d = tmp("detect");
        let plain = detected(&d);
        assert!(plain.contains(&"secrets".to_string()));
        assert!(plain.contains(&"licenses".to_string()));
        assert!(!plain.contains(&"ruff".to_string()), "no python here");

        std::fs::write(d.join("pyproject.toml"), "[project]\n").unwrap();
        assert!(detected(&d).contains(&"ruff".to_string()));
        assert!(!detected(&d).contains(&"clippy".to_string()));
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod linked_file_tests {
    #[test]
    fn scan_reads_no_file_through_a_link_the_project_holds() {
        let root = crate::storage::scratch::root().join(format!("scan-linked-{}", crate::session::live::new_id()));
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let license = root.join("outside-license");
        let manifest = root.join("outside-manifest");
        let secret = root.join("outside-secret");
        std::fs::write(&license, "MIT License\n").unwrap();
        std::fs::write(&manifest, "[package]\nname = \"x\"\n").unwrap();
        std::fs::write(&secret, "key = \"AKIAIOSFODNN7EXAMPLE\"\n").unwrap();
        std::os::unix::fs::symlink(&license, project.join("LICENSE")).unwrap();
        std::os::unix::fs::symlink(&manifest, project.join("Cargo.toml")).unwrap();
        std::os::unix::fs::symlink(&secret, project.join("settings.txt")).unwrap();
        let from_the_license = super::license_file_spdx(&project);
        let from_the_manifest = super::licenses(&project);
        let (found, _) = super::secrets(&project.join("settings.txt"), &project);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(from_the_license, None, "Scan read the project's LICENSE through a link to a file outside it");
        assert!(from_the_manifest.is_empty(), "Scan read the project's Cargo.toml through a link to a file outside it: {}", from_the_manifest.len());
        assert!(found.is_empty(), "Scan read a file named to it through a link to a file outside the project: {}", found.len());
    }
}
