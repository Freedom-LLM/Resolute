#![allow(dead_code)]

#[path = "../common/processes.rs"]
mod processes;

use serde_json::Value;
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const ALLOWED: &[&str] = &[
    "0BSD",
    "MIT",
    "MIT-0",
    "Apache-2.0",
    "BSD-1-Clause",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "MPL-2.0",
    "Zlib",
    "Unicode-3.0",
    "Unicode-DFS-2016",
    "Unlicense",
    "CC0-1.0",
    "BSL-1.0",
    "NCSA",
    "ICU",
    "UPL-1.0",
    "AGPL-3.0-only",
    "AGPL-3.0-or-later",
    "GPL-3.0-only",
    "GPL-3.0-or-later",
    "GPL-2.0-or-later",
    "LGPL-2.1-only",
    "LGPL-2.1-or-later",
    "LGPL-3.0-only",
    "LGPL-3.0-or-later",
    "CC-BY-4.0",
    "CDLA-Permissive-2.0",
];

struct Parser {
    tokens: Vec<String>,
    at: usize,
}

impl Parser {
    fn take(&mut self, token: &str) -> bool {
        if self.tokens.get(self.at).map(String::as_str) == Some(token) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn or(&mut self) -> Result<bool, String> {
        let mut value = self.and()?;
        while self.take("OR") {
            let right = self.and()?;
            value |= right;
        }
        Ok(value)
    }

    fn and(&mut self) -> Result<bool, String> {
        let mut value = self.primary()?;
        while self.take("AND") {
            let right = self.primary()?;
            value &= right;
        }
        Ok(value)
    }

    fn primary(&mut self) -> Result<bool, String> {
        if self.take("(") {
            let value = self.or()?;
            if !self.take(")") {
                return Err("unclosed SPDX parenthesis".into());
            }
            return Ok(value);
        }
        let id = self
            .tokens
            .get(self.at)
            .cloned()
            .ok_or("missing SPDX operand")?;
        self.at += 1;
        let normalized = match id.as_str() {
            "GPL-2.0+" => "GPL-2.0-or-later",
            "GPL-3.0+" => "GPL-3.0-or-later",
            "LGPL-2.1+" => "LGPL-2.1-or-later",
            "LGPL-3.0+" => "LGPL-3.0-or-later",
            "AGPL-3.0+" => "AGPL-3.0-or-later",
            other => other,
        };
        let approved = ALLOWED.contains(&normalized);
        let refused = [
            "GPL-2.0-only",
            "GPL-2.0",
            "AGPL-1.0-only",
            "UNLICENSED",
            "BUSL-1.1",
            "SSPL-1.0",
        ];
        if !approved && !refused.contains(&normalized) && !normalized.starts_with("LicenseRef-") {
            return Err(format!(
                "unknown or unsupported SPDX identifier {id:?}; review the identifier and explicit policy"
            ));
        }
        if self.take("WITH") {
            let exception = self
                .tokens
                .get(self.at)
                .ok_or("WITH requires an exception")?;
            self.at += 1;
            if ![
                "LLVM-exception",
                "Classpath-exception-2.0",
                "GCC-exception-3.1",
                "OpenSSL-exception",
                "Bison-exception-2.2",
            ]
            .contains(&exception.as_str())
            {
                return Err(format!(
                    "unsupported SPDX exception {exception:?}; review it explicitly"
                ));
            }
            return Ok(normalized == "Apache-2.0" && exception == "LLVM-exception");
        }
        Ok(approved)
    }
}

pub fn compatible(expression: Option<&str>) -> Result<(), String> {
    let expression = expression
        .filter(|text| !text.trim().is_empty())
        .ok_or("missing or empty license metadata; declare an SPDX expression")?;
    let mut tokens = Vec::new();
    let mut word = String::new();
    for character in expression.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '.' | '+' | ':') {
            word.push(character);
        } else {
            if !word.is_empty() {
                tokens.push(std::mem::take(&mut word));
            }
            if matches!(character, '(' | ')') {
                tokens.push(character.to_string());
            } else if !character.is_ascii_whitespace() {
                return Err(format!(
                    "unparseable SPDX character {character:?}; correct the license expression"
                ));
            }
        }
    }
    if !word.is_empty() {
        tokens.push(word);
    }
    let mut parser = Parser { tokens, at: 0 };
    let accepted = parser.or()?;
    if parser.at != parser.tokens.len() {
        return Err(format!(
            "unexpected SPDX token {:?}",
            parser.tokens[parser.at]
        ));
    }
    if accepted {
        Ok(())
    } else {
        Err(
            "license or WITH exception is incompatible or not accepted; obtain compatible terms"
                .into(),
        )
    }
}

pub struct Package {
    pub name: String,
    pub license: Option<String>,
    pub location: String,
}

pub fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

pub fn json(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn cargo_metadata(root: &Path) -> Result<Vec<Package>, String> {
    let cargo = std::env::var_os("RESOLUTE_LICENSE_CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command.current_dir(root).args([
        "metadata",
        "--locked",
        "--all-features",
        "--format-version",
        "1",
    ]);
    println!("COMMAND {command:?}");
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let out = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).map(|_| bytes)
    });
    let err = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stderr.read_to_end(&mut bytes).map(|_| bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(180);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(
                "cargo metadata timed out; resolve its lock or network failure and rerun".into(),
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let out = out
        .join()
        .map_err(|_| "stdout reader failed")?
        .map_err(|e| e.to_string())?;
    let err = err
        .join()
        .map_err(|_| "stderr reader failed")?
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&err)
        ));
    }
    let metadata: Value = serde_json::from_slice(&out).map_err(|e| e.to_string())?;
    let packages = metadata["packages"]
        .as_array()
        .filter(|p| !p.is_empty())
        .ok_or("empty cargo package graph")?;
    let ids: BTreeSet<_> = packages.iter().filter_map(|p| p["id"].as_str()).collect();
    let nodes = metadata["resolve"]["nodes"]
        .as_array()
        .filter(|n| !n.is_empty())
        .ok_or("cargo graph unresolved")?;
    for node in nodes {
        if !ids.contains(node["id"].as_str().ok_or("resolved node lacks id")?) {
            return Err("resolved crate lacks package metadata".into());
        }
        for dep in node["deps"]
            .as_array()
            .ok_or("resolved node lacks dependency list")?
        {
            if !ids.contains(dep["pkg"].as_str().ok_or("dependency lacks id")?) {
                return Err("dependency lacks package metadata".into());
            }
        }
    }
    Ok(packages
        .iter()
        .map(|p| Package {
            name: format!(
                "{}@{}",
                p["name"].as_str().unwrap_or("?"),
                p["version"].as_str().unwrap_or("?")
            ),
            license: p["license"].as_str().map(str::to_owned),
            location: p["manifest_path"].as_str().unwrap_or("?").into(),
        })
        .collect())
}

pub fn npm_expression(package: &Value) -> Option<String> {
    if let Some(license) = package.get("license") {
        return license
            .as_str()
            .or_else(|| license.get("type").and_then(Value::as_str))
            .map(str::to_owned);
    }
    let licenses = package
        .get("licenses")?
        .as_array()
        .filter(|array| !array.is_empty())?;
    let mut terms = Vec::new();
    for item in licenses {
        let text = item
            .as_str()
            .or_else(|| item.get("type").and_then(Value::as_str))?;
        if text.trim().is_empty() {
            return None;
        }
        terms.push(format!("({text})"));
    }
    Some(terms.join(" OR "))
}

fn npm_add(
    root: &Path,
    relative: &str,
    locked: Option<&Value>,
    seen: &mut BTreeSet<String>,
    rows: &mut Vec<Package>,
) -> Result<(), String> {
    if !seen.insert(relative.into()) {
        return Ok(());
    }
    let manifest = root.join(relative).join("package.json");
    let package = if manifest.exists() {
        let package = json(&manifest)?;
        if let Some(version) = locked.and_then(|p| p.get("version"))
            && package.get("version") != Some(version) {
                return Err(format!(
                    "{} installed version differs from lockfile",
                    manifest.display()
                ));
            }
        package
    } else if locked.and_then(|p| p["optional"].as_bool()) == Some(true) {
        locked.unwrap().clone()
    } else {
        return Err(format!(
            "{} missing; install the locked npm tree before checking it",
            manifest.display()
        ));
    };
    rows.push(Package {
        name: format!(
            "{}@{}",
            package["name"].as_str().unwrap_or(relative),
            package["version"].as_str().unwrap_or("?")
        ),
        license: npm_expression(&package),
        location: if manifest.exists() {
            manifest.display().to_string()
        } else {
            format!("package-lock.json:{relative}")
        },
    });
    Ok(())
}

fn npm_walk(
    root: &Path,
    directory: &Path,
    seen: &mut BTreeSet<String>,
    walked: &mut BTreeSet<PathBuf>,
    rows: &mut Vec<Package>,
) -> Result<(), String> {
    if !directory.exists() {
        return Ok(());
    }
    if !walked.insert(directory.canonicalize().map_err(|e| e.to_string())?) {
        return Ok(());
    }
    for entry in std::fs::read_dir(directory).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if name.starts_with('@') {
            npm_walk(root, &path, seen, walked, rows)?;
            continue;
        }
        let relative = path
            .strip_prefix(root)
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .into_owned();
        npm_add(root, &relative, None, seen, rows)?;
        npm_walk(root, &path.join("node_modules"), seen, walked, rows)?;
    }
    Ok(())
}

pub fn npm_packages(root: &Path) -> Result<Vec<Package>, String> {
    let lock = json(&root.join("package-lock.json"))?;
    let packages = lock["packages"]
        .as_object()
        .filter(|p| p.len() > 1)
        .ok_or("npm lockfile lacks full transitive package graph")?;
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    for (relative, package) in packages {
        npm_add(root, relative, Some(package), &mut seen, &mut rows)?;
    }
    npm_walk(
        root,
        &root.join("node_modules"),
        &mut seen,
        &mut BTreeSet::new(),
        &mut rows,
    )?;
    Ok(rows)
}

pub fn ratcheted_findings(
    rows: &[Package],
    kind: &str,
    outstanding: &[(&str, &str, &str, &str)],
) -> Vec<String> {
    let mut failures = Vec::new();
    let mut matched = vec![false; outstanding.len()];
    for package in rows {
        if let Err(reason) = compatible(package.license.as_deref()) {
            if let Some(index) = outstanding.iter().position(|(name, version, expression, why)| {
                package.name == format!("{name}@{version}")
                    && package.license.as_deref() == Some(*expression)
                    && !why.trim().is_empty()
            }) {
                matched[index] = true;
                println!(
                    "OUTSTANDING {kind} {} {:?}: {}",
                    package.name, package.license, outstanding[index].3
                );
            } else {
                failures.push(format!(
                    "NEW {kind} {} license={:?}: {reason}; location={}",
                    package.name, package.license, package.location
                ));
            }
        }
    }
    for (index, (name, version, expression, _)) in outstanding.iter().enumerate() {
        if !matched[index] {
            failures.push(format!(
                "STALE {kind} {name}@{version} {expression:?}; remove the resolved outstanding entry"
            ));
        }
    }
    println!(
        "RATCHET {kind} checked={} outstanding={} failed={} skipped=0",
        rows.len(),
        matched.iter().filter(|v| **v).count(),
        failures.len()
    );
    failures
}

pub fn findings(rows: &[Package], kind: &str) -> Vec<String> {
    let mut failures = Vec::new();
    for package in rows {
        if let Err(reason) = compatible(package.license.as_deref()) {
            let failure = format!(
                "FAIL {kind} {} license={:?}: {reason}; location={}",
                package.name, package.license, package.location
            );
            println!("{failure}");
            failures.push(failure);
        }
    }
    println!(
        "SUMMARY {kind} checked={} failed={} skipped=0",
        rows.len(),
        failures.len()
    );
    failures
}

pub fn scratch(label: &str) -> PathBuf {
    let root = resolute::storage::scratch::root().join(format!(
        "resolute-license-{label}-{}-{:?}-{}",
        std::process::id(),
        std::thread::current().id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    processes::scratch_until_thread_exit(root)
}

pub fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

pub fn copy(source: &Path, target: &Path) {
    println!("COMMAND cp {} {}", source.display(), target.display());
    assert!(
        Command::new("cp")
            .arg(source)
            .arg(target)
            .status()
            .unwrap()
            .success()
    );
}
