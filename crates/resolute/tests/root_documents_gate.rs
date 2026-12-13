#[path = "common/reads.rs"]
mod reads;

use std::path::PathBuf;

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("the crate lives at <repo>/crates/resolute")
        .to_path_buf()
}

fn documents() -> Vec<(String, String)> {
    let root = repository();
    let mut out = Vec::new();
    for name in [
        "README.md",
        "ARCHITECTURE.md",
        "CONTRIBUTING.md",
        "SECURITY.md",
        "AUTHORS.md",
    ] {
        out.push((name.to_string(), reads::must_read(&root.join(name))));
    }
    for name in [
        "api.md",
        "install.md",
        "manual.md",
        "quickstart.md",
        "releasing.md",
    ] {
        out.push((
            format!("crates/resolute/docs/{name}"),
            reads::must_read(&root.join("crates/resolute/docs").join(name)),
        ));
    }
    out
}

fn modules() -> Vec<String> {
    let dir = repository().join("crates/resolute/src");
    let mut out = Vec::new();
    for entry in reads::absent_or_list(&dir) {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            out.push(name);
        } else if let Some(stem) = name.strip_suffix(".rs") {
            out.push(stem.to_string());
        }
    }
    out.sort();
    assert!(
        out.len() > 20,
        "the crate's modules could not be read, so nothing here checks what the \
         documents claim exists: {out:?}"
    );
    out
}

const OUTSIDE_THE_MAP: &[(&str, &str)] = &[
    (
        "lib",
        "the crate root, which declares the modules rather than being one",
    ),
    (
        "main",
        "the binary's entry point, which routes commands into the modules",
    ),
    (
        "reachability",
        "the debt walk over the crate's own source, which describes no product surface",
    ),
    (
        "refusal",
        "the one type a refusal is carried in, used by every module and owned by none",
    ),
];

fn module_map() -> Vec<(usize, String)> {
    let text = reads::must_read(&repository().join("ARCHITECTURE.md"));
    let mut rows = Vec::new();
    let mut inside = false;
    for (number, line) in text.lines().enumerate() {
        if line.trim() == "| Module | What it owns |" {
            inside = true;
            continue;
        }
        if inside {
            if !line.trim_start().starts_with('|') {
                break;
            }
            if let Some(named) = line
                .trim_start()
                .strip_prefix("| `")
                .and_then(|rest| rest.split_once('`'))
                .map(|(named, _)| named.to_string())
            {
                rows.push((number + 1, named));
            }
        }
    }
    assert!(
        rows.len() > 10,
        "the module table could not be read out of ARCHITECTURE.md, so nothing here \
         checks it against the crate: {rows:?}"
    );
    rows
}

fn the_crate_has(claim: &str) -> bool {
    let src = repository().join("crates/resolute/src");
    let relative = claim.replace("::", "/");
    src.join(&relative).is_dir() || src.join(format!("{relative}.rs")).is_file()
}

#[test]
fn every_module_the_architecture_table_names_is_one_the_crate_has() {
    let wrong: Vec<String> = module_map()
        .into_iter()
        .filter(|(_, claim)| !the_crate_has(claim))
        .map(|(line, claim)| format!("ARCHITECTURE.md:{line}: `{claim}`"))
        .collect();
    assert!(
        wrong.is_empty(),
        "\n\nThe module table describes a module of `crates/resolute/src` the crate \
         does not have. A reader takes that table as a map of the source:\n\n  {}\n\n\
         Write what the crate holds, or describe the thing as designed rather than \
         built.\n",
        wrong.join("\n  ")
    );
}

#[test]
fn every_module_the_crate_has_is_one_the_architecture_table_names() {
    let named: Vec<String> = module_map().into_iter().map(|(_, claim)| claim).collect();
    let missing: Vec<&String> = modules()
        .iter()
        .filter(|module| !OUTSIDE_THE_MAP.iter().any(|(name, _)| name == module))
        .filter(|module| {
            !named
                .iter()
                .any(|claim| claim == *module || claim.starts_with(&format!("{module}::")))
        })
        .collect::<Vec<_>>()
        .into_iter()
        .cloned()
        .collect::<Vec<String>>()
        .leak()
        .iter()
        .collect();
    assert!(
        missing.is_empty(),
        "\n\nThe crate has these modules and the table that claims to map it names \
         none of them, so a reader is given a map with holes:\n\n  {missing:?}\n"
    );
}

#[test]
fn every_module_left_out_of_the_map_is_still_in_the_crate() {
    for (name, why) in OUTSIDE_THE_MAP {
        assert!(
            the_crate_has(name),
            "`{name}` is left out of the module table because it is {why}, and the \
             crate no longer has it, so the exemption outlives what it excused"
        );
    }
}

#[test]
fn control_a_module_that_is_not_there_is_reported() {
    let held = modules();
    assert!(
        !held.iter().any(|module| module == "zzq_no_such_module"),
        "the module walk claims a module nobody wrote, so it credits anything"
    );
    assert!(
        held.iter().any(|module| module == "daemon"),
        "the module walk cannot see `daemon`, so it would report every row as wrong \
         and the test above would be failing for the wrong reason"
    );
}

#[test]
fn the_documents_name_the_socket_the_daemon_actually_opens() {
    let held = reads::must_read(&repository().join("crates/resolute/src/storage/mod.rs"));
    let opened = held
        .split('"')
        .find(|piece| piece.ends_with(".sock"))
        .expect(
            "no socket name could be read out of the storage layout, so nothing here \
             holds the documents against the one the daemon opens",
        );
    let mcp = reads::must_read(&repository().join("crates/resolute/src/mcp/provider.rs"));
    let served = mcp
        .split('"')
        .find(|piece| piece.ends_with(".sock"))
        .expect(
            "no socket name could be read out of the MCP server's settings, so a document \
             naming the socket it listens on cannot be told from a wrong one",
        );
    let mut checked = 0;
    for (name, text) in documents() {
        for (number, line) in text.lines().enumerate() {
            for named in line.split(|c: char| c.is_whitespace() || "`\"'(),;".contains(c)) {
                if !named.ends_with(".sock") {
                    continue;
                }
                checked += 1;
                let file = named.rsplit(['/', '\\']).next().unwrap_or(named);
                if file == served && line.contains("mcp_server.unix_socket") {
                    continue;
                }
                assert_eq!(
                    file,
                    opened,
                    "{name}:{}: names a socket that is not the one the daemon opens \
                     (`{opened}`). A client written from this line cannot \
                     connect:\n{line}",
                    number + 1
                );
            }
        }
    }
    assert!(
        checked > 0,
        "no document names a socket, so a client written from them has no name to connect to and nothing here was checked"
    );
}

#[test]
fn control_the_socket_walk_reads_a_name_and_passes_over_a_key_that_starts_with_one() {
    let line = "`daemon.socket_path` puts it elsewhere, and the default is \
                `~/.resolute/resolute.sock`.";
    let named: Vec<&str> = line
        .split(|c: char| c.is_whitespace() || "`\"'(),;".contains(c))
        .filter(|piece| piece.ends_with(".sock"))
        .collect();
    assert_eq!(
        named,
        vec!["~/.resolute/resolute.sock"],
        "the walk reads a configuration key whose name begins with the socket's \
         extension as though it were a socket, so a sentence that names the key \
         fails for a socket nobody wrote"
    );
}
