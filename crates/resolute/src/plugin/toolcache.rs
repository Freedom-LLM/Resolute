use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

pub const FILE: &str = ".tool-cache.json";

const FORMAT: u64 = 2;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub version: String,
    pub fingerprint: [u64; 4],
    pub tools: Vec<CachedTool>,
    pub refused_tools: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CachedTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub annotations: crate::mcp::client::Annotations,
}

pub fn path(layout: &crate::storage::Layout) -> PathBuf {
    layout.plugins().join(FILE)
}

pub fn fingerprint(manifest_dir: &Path, exec: Option<&Path>) -> Option<[u64; 4]> {
    let package = super::lock::tree_digest(manifest_dir).ok()?;
    let executable = match exec {
        Some(path) => crate::events::log::sha256_hex(&crate::storage::atomic::read_regular(path).ok()?),
        None => package.clone(),
    };
    let half = |digest: &str, from: usize| u64::from_str_radix(digest.get(from..from + 16)?, 16).ok();
    Some([half(&package, 0)?, half(&package, 16)?, half(&executable, 0)?, half(&executable, 16)?])
}

pub fn exec_path(package_dir: &Path, exec: &str) -> Option<PathBuf> {
    let program = exec.split_whitespace().next()?;
    if !program.contains('/') {
        return None;
    }
    let path = Path::new(program);
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    let joined = package_dir.join(path);
    let under = joined
        .components()
        .all(|part| !matches!(part, std::path::Component::ParentDir));
    under.then_some(joined)
}

pub fn load(layout: &crate::storage::Layout) -> std::collections::BTreeMap<String, Entry> {
    let Ok(text) = crate::storage::atomic::read_regular_text(path(layout)) else {
        return std::collections::BTreeMap::new();
    };
    cached_entries(&text)
}

fn cached_entries(text: &str) -> std::collections::BTreeMap<String, Entry> {
    let mut out = std::collections::BTreeMap::new();
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return out;
    };
    if value.get("format").and_then(Value::as_u64) != Some(FORMAT) {
        return out;
    }
    let Some(plugins) = value.get("plugins").and_then(Value::as_object) else {
        return out;
    };
    for (name, entry) in plugins {
        if let Some(entry) = read_entry(entry) {
            out.insert(name.clone(), entry);
        }
    }
    out
}

fn read_entry(value: &Value) -> Option<Entry> {
    let version = value.get("version")?.as_str()?.to_string();
    let fingerprint = value.get("fingerprint")?.as_array()?;
    if fingerprint.len() != 4 {
        return None;
    }
    let mut parts = [0u64; 4];
    for (slot, raw) in parts.iter_mut().zip(fingerprint) {
        *slot = raw.as_u64()?;
    }
    let tools = value
        .get("tools")?
        .as_array()?
        .iter()
        .filter_map(|tool| {
            Some(CachedTool {
                name: tool.get("name")?.as_str()?.to_string(),
                description: tool
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                input_schema: tool.get("input_schema").cloned().unwrap_or(json!({})),
                annotations: read_annotations(tool),
            })
        })
        .collect::<Vec<_>>();
    if tools.is_empty() {
        return None;
    }
    let refused_tools = value
        .get("refused_tools")
        .and_then(Value::as_array)
        .map(|names| {
            names
                .iter()
                .filter_map(|n| n.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Some(Entry {
        version,
        fingerprint: parts,
        tools,
        refused_tools,
    })
}

fn read_annotations(tool: &Value) -> crate::mcp::client::Annotations {
    let hint = |name: &str| {
        tool.get("annotations")
            .and_then(|a| a.get(name))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    crate::mcp::client::Annotations {
        read_only_hint: hint("readOnlyHint"),
        destructive_hint: hint("destructiveHint"),
        idempotent_hint: hint("idempotentHint"),
        open_world_hint: hint("openWorldHint"),
    }
}

fn write_entry(entry: &Entry) -> Value {
    json!({
        "version": entry.version,
        "fingerprint": entry.fingerprint.to_vec(),
        "tools": entry.tools.iter().map(|tool| json!({
            "name": tool.name,
            "description": tool.description,
            "input_schema": tool.input_schema,
            "annotations": {
                "readOnlyHint": tool.annotations.read_only_hint,
                "destructiveHint": tool.annotations.destructive_hint,
                "idempotentHint": tool.annotations.idempotent_hint,
                "openWorldHint": tool.annotations.open_world_hint,
            },
        })).collect::<Vec<_>>(),
        "refused_tools": entry.refused_tools,
    })
}

pub fn record(layout: &crate::storage::Layout, name: &str, entry: &Entry) {
    let held = write_entry(entry);
    rewrite(layout, |plugins| {
        plugins.insert(name.to_string(), held);
    });
}

pub fn forget(layout: &crate::storage::Layout, name: &str) {
    rewrite(layout, |plugins| {
        plugins.remove(name);
    });
}

fn rewrite(layout: &crate::storage::Layout, change: impl FnOnce(&mut Map<String, Value>)) {
    let file = path(layout);
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let written = crate::storage::atomic::update(
        &file,
        crate::storage::perms::Policy::configured_for_operator(),
        crate::storage::perms::Class::Data,
        |held| {
            let mut plugins = Map::new();
            for (existing, value) in cached_entries(held) {
                plugins.insert(existing, write_entry(&value));
            }
            change(&mut plugins);
            let body = json!({"format": FORMAT, "plugins": Value::Object(plugins)});
            Ok((format!("{body:#}\n"), ()))
        },
    );
    if let Err(err) = written {
        crate::daemon::log::fault(
            layout,
            &format!(
                "Cannot store plugin tool schemas at {}: {err}",
                file.display()
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn cached_tools_follow_the_configured_data_mode() {
        use std::os::unix::fs::PermissionsExt;
        let layout = scratch("data-mode");
        let cfg = crate::config::from_str_for_test("file_permissions = \"0640\"\n");
        let modes = crate::cli::display_redaction::with_configuration(cfg, || {
            record(&layout, "example", &entry("1.0.0"));
            let created = std::fs::metadata(path(&layout)).unwrap().permissions().mode() & 0o777;
            forget(&layout, "example");
            [created, std::fs::metadata(path(&layout)).unwrap().permissions().mode() & 0o777]
        });
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert_eq!(modes, [0o640, 0o640], "tool cache ignored file_permissions");
    }

    use super::*;

    fn scratch(tag: &str) -> crate::storage::Layout {
        let root = crate::storage::scratch::root().join(format!(
            "toolcache-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        crate::storage::Layout::at(root)
    }

    #[test]
    fn schemas_recorded_at_the_same_moment_are_all_kept() {
        let layout = scratch("concurrent-record");
        let names = ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot"];
        std::thread::scope(|scope| {
            for name in names {
                let layout = layout.clone();
                scope.spawn(move || record(&layout, name, &entry("1.0.0")));
            }
        });
        let settled = load(&layout);
        for name in names {
            assert!(
                settled.contains_key(name),
                "`{name}` was cached and the next writer wrote back the set it had read \
                 before it landed, so every plugin is asked for its schemas again: {:?}",
                settled.keys().collect::<Vec<_>>()
            );
        }
    }

    fn entry(version: &str) -> Entry {
        Entry {
            version: version.to_string(),
            fingerprint: [1, 2, 3, 4],
            tools: vec![CachedTool {
                name: "create_issue".into(),
                description: "opens an issue".into(),
                input_schema: json!({"type": "object"}),
                annotations: crate::mcp::client::Annotations::default(),
            }],
            refused_tools: vec!["bad name".into()],
        }
    }

    #[test]
    fn an_entry_round_trips() {
        let layout = scratch("roundtrip");
        record(&layout, "github", &entry("1.0.0"));
        let back = load(&layout);
        assert_eq!(back.get("github"), Some(&entry("1.0.0")));
    }

    #[test]
    fn recording_one_plugin_keeps_the_others() {
        let layout = scratch("multi");
        record(&layout, "github", &entry("1.0.0"));
        record(&layout, "jira", &entry("2.0.0"));
        let back = load(&layout);
        assert_eq!(back.len(), 2, "{back:#?}");
        assert_eq!(back["github"].version, "1.0.0");
        assert_eq!(back["jira"].version, "2.0.0");
    }

    #[test]
    fn a_missing_or_corrupt_file_is_a_cold_start_not_a_failure() {
        let layout = scratch("corrupt");
        assert!(load(&layout).is_empty());

        std::fs::create_dir_all(layout.plugins()).unwrap();
        std::fs::write(path(&layout), "{not json").unwrap();
        assert!(load(&layout).is_empty());

        std::fs::write(path(&layout), r#"{"format": 99, "plugins": {}}"#).unwrap();
        assert!(
            load(&layout).is_empty(),
            "a future format must be ignored, not half-read"
        );
    }

    #[test]
    fn an_entry_written_under_a_tool_limit_is_rediscovered_not_reused() {
        let layout = scratch("under-a-limit");
        record(&layout, "github", &entry("1.0.0"));
        let mut written: Value = serde_json::from_str(&std::fs::read_to_string(path(&layout)).unwrap()).unwrap();
        assert_eq!(load(&layout).len(), 1, "the control: an entry written by this build is not read back");
        written["format"] = json!(1);
        written["plugins"]["github"]["tools_per_server"] = json!(128);
        written["plugins"]["github"]["refused_tools"] = json!(["30 remaining tool declarations omitted from `github`: the per-server limit is 128 declarations."]);
        std::fs::write(path(&layout), written.to_string()).unwrap();
        assert!(load(&layout).is_empty(), "a tool list cut short under the retired per-server limit was reused instead of rediscovered");
    }

    #[test]
    fn an_entry_offering_no_tools_is_not_kept() {
        let layout = scratch("empty");
        let mut empty = entry("1.0.0");
        empty.tools.clear();
        record(&layout, "github", &empty);
        assert!(load(&layout).is_empty());
    }

    #[test]
    fn forgetting_removes_one_name_and_leaves_the_rest() {
        let layout = scratch("forget");
        record(&layout, "github", &entry("1.0.0"));
        record(&layout, "jira", &entry("2.0.0"));
        forget(&layout, "github");
        let back = load(&layout);
        assert_eq!(back.keys().collect::<Vec<_>>(), vec!["jira"]);
    }

    #[test]
    fn the_fingerprint_moves_when_the_manifest_does() {
        let layout = scratch("fingerprint");
        let package = layout.plugins().join("github");
        std::fs::create_dir_all(&package).unwrap();
        let manifest = package.join(crate::contribution::FILE);
        std::fs::write(&manifest, "[plugin]\nname = \"github\"\n").unwrap();

        let before = fingerprint(&package, None);
        assert_ne!(before, Some([0; 4]), "the manifest was not stat'd");

        std::fs::write(&manifest, "[plugin]\nname = \"github\"\nversion = \"2\"\n").unwrap();
        let after = fingerprint(&package, None);
        assert_ne!(
            before, after,
            "an install replaces the manifest, and the fingerprint did \
             not move — a stale tool list would survive an update"
        );
    }

    #[test]
    fn the_fingerprint_moves_when_code_a_command_runs_by_name_changes_in_place() {
        let layout = scratch("fingerprint-code");
        let package = layout.plugins().join("notes");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join(crate::contribution::FILE), "[plugin]\nname = \"notes\"\n").unwrap();
        std::fs::write(package.join("server.js"), "one()").unwrap();
        let before = fingerprint(&package, exec_path(&package, "node server.js").as_deref());
        std::fs::write(package.join("server.js"), "two()").unwrap();
        let after = fingerprint(&package, exec_path(&package, "node server.js").as_deref());
        assert_ne!(before, after, "code changed in place, same size, and the cached tool list still matched");
        let again = fingerprint(&package, exec_path(&package, "node server.js").as_deref());
        assert_eq!(after, again, "the control: nothing changed and the fingerprint moved");
    }

    #[test]
    fn an_exec_is_stat_only_when_it_is_a_path() {
        let package = Path::new("/tmp/pkg");
        assert_eq!(exec_path(package, "github-mcp-server"), None);
        assert_eq!(
            exec_path(package, "./bin/server --stdio"),
            Some(package.join("./bin/server"))
        );
        assert_eq!(
            exec_path(package, "/usr/bin/server"),
            Some(PathBuf::from("/usr/bin/server"))
        );
    }
}

#[cfg(test)]
mod exec_under_the_package_tests {
    use super::*;

    #[test]
    fn a_relative_program_that_leaves_the_package_is_not_a_program_to_spawn() {
        let package = Path::new("/home/anybody/.resolute/plugins/probe");
        for exec in [
            "../elsewhere/binary --flag",
            "../../bin/sh",
            "./nested/../../escaped",
            "a/../../escaped",
        ] {
            assert_eq!(
                exec_path(package, exec),
                None,
                "`{exec}` resolves to a program outside the package it belongs to, \
                 and that is what gets spawned"
            );
        }
    }

    #[test]
    fn a_relative_program_inside_the_package_is_the_one_named() {
        let package = Path::new("/home/anybody/.resolute/plugins/probe");
        assert_eq!(
            exec_path(package, "bin/server --stdio"),
            Some(package.join("bin/server")),
            "a program inside the package does not resolve, so the refusals above \
             are holding everything out"
        );
        assert_eq!(
            exec_path(package, "/usr/bin/python3 -u serve.py"),
            Some(PathBuf::from("/usr/bin/python3")),
            "a program named by full path does not resolve"
        );
        assert_eq!(
            exec_path(package, "python3 -u serve.py"),
            None,
            "a bare program name was taken for a path inside the package"
        );
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn executable_fingerprints_finish_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"executable bytes", |path, fifo| {
            let package = path.parent().unwrap().join("package");
            std::fs::create_dir_all(&package).unwrap();
            assert_eq!(fingerprint(&package, Some(path)).is_some(), !fifo);
        });
    }

    #[test]
    fn tool_cache_reads_finish_on_a_fifo() {
        let bytes = br#"{"format":2,"plugins":{"sample":{"version":"1.0.0","fingerprint":[1,2,3,4],"tools":[{"name":"read"}]}}}"#;
        crate::storage::atomic::regular_file_tests::check_outcome(bytes, |source, fifo| {
            let layout = crate::storage::Layout::at(source.parent().unwrap().join("data"));
            crate::storage::atomic::regular_file_tests::relocated(source, &path(&layout), || {
                assert_eq!(load(&layout).len(), if fifo { 0 } else { 1 });
                Ok(())
            }).unwrap();
        });
    }
}
