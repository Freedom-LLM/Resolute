use crate::cli::Exit;
use crate::storage::Layout;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub const USAGE: &str = "usage: resolute plugins [list] | status\n\
     \x20      resolute plugins new <name>\n\
     \x20      resolute plugins install <path|name> [--confined | --unconfined]\n\
     \x20      resolute plugins remove <name>\n\
     \x20      resolute plugins enable <name> | disable <name>";

pub fn run(args: &[&str], home: PathBuf) -> ExitCode {
    crate::cli::display_redaction::display_command(|| run_plugins_display(args, home))
}

fn run_plugins_display(args: &[&str], home: PathBuf) -> ExitCode {
    let layout = Layout::at(home);
    let json = args.contains(&"--json");
    let args: Vec<&str> = args.iter().copied().filter(|arg| *arg != "--json").collect();
    let args = args.as_slice();
    if json && !matches!(args, [] | ["list"]) {
        return crate::cli::json_not_printed(
            &format!("plugins {}", args.first().copied().unwrap_or_default()),
            "`plugins list`",
        );
    }
    if let ["status"] = args {
        let sources_checked = match crate::cli::display_redaction::display_configuration() {
            Ok(cfg) => {
                let (_, refused) = crate::plugin::source::look_in(&crate::plugin::source::configured(Some(&cfg)));
                let line = crate::plugin::source::unusable_line(&refused);
                if let Some(line) = &line {
                    eprintln!("{line}");
                }
                line.is_none()
            }
            Err(_) => {
                eprintln!(
                    "The configuration could not be read, so the places in `{}` were not checked. \
                     `resolute config show` reports what is wrong with it.",
                    crate::plugin::source::SOURCES_KEY
                );
                false
            }
        };
        print!("{}", crate::cli::settings::plugin_report(&layout));
        return match sources_checked {
            true => Exit::Success.into(),
            false => Exit::General.into(),
        };
    }
    if let ["new", name] = args {
        return new_plugin(name);
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let cfg = match crate::cli::display_redaction::display_configuration() {
        Ok(loaded) => loaded,
        Err(_) => {
            return Exit::Config.into();
        }
    };
    let (places, refused) =
        crate::plugin::source::look_in(&crate::plugin::source::configured(Some(&cfg)));
    if let Some(line) = crate::plugin::source::unusable_line(&refused) {
        eprintln!("{line}");
    }
    let mut ask = crate::cli::settings::TerminalAsk::new();
    match args {
        [] | ["list"] if json => {
            let (plugins, unread) = match crate::plugin::report::installed_or_refused(
                &layout,
                Some(&cfg),
                env!("CARGO_PKG_VERSION"),
            ) {
                Ok(plugins) => (plugins, crate::cli::contribution_cmd::unlistable(&layout.plugins())),
                Err(why) => (
                    serde_json::json!([]),
                    Some(crate::cli::contribution_cmd::unlistable(&layout.plugins()).unwrap_or(why)),
                ),
            };
            println!(
                "{}",
                serde_json::json!({
                    "plugins": plugins,
                    "unreadable": unread,
                })
            );
            match unread {
                None => Exit::Success.into(),
                Some(_) => Exit::General.into(),
            }
        }
        [] | ["list"] => list(&layout, &cfg),
        ["install", rest @ ..] if !rest.is_empty() => match stated_confinement(rest) {
            Ok((given, stated)) => {
                install_from(&layout, &cfg, &mut ask, &cwd, given, &places, stated)
            }
            Err(message) => {
                eprintln!("{message}\n{USAGE}");
                Exit::General.into()
            }
        },
        ["remove", name] => remove(&layout, &cfg, name),
        [verb @ ("enable" | "disable"), name] => {
            set_enabled(&layout, &cfg, name, *verb == "enable")
        }
        _ => {
            if let Some(said) = crate::cli::help_cmd::not_a_command("plugins", args) {
                eprintln!("{said}");
            }
            eprintln!("{USAGE}");
            Exit::General.into()
        }
    }
}

pub const SDK_REQUIREMENT: &str = "mcp>=1.2,<2";

pub const STARTER_TOOL: &str = "greet";

pub fn starter_files(name: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            crate::contribution::FILE,
            format!(
                "[contribution]\ntype = \"plugin\"\nname = \"{name}\"\nversion = \"0.1.0\"\n\
                 summary = \"Say in one line what {name} does\"\nlicense = \"AGPL-3.0\"\n\
                 requires = \"{requires}\"\n\n\
                 [plugin]\nname = \"{name}\"\nversion = \"0.1.0\"\n\
                 description = \"Say in one line what {name} does\"\n\n\
                 [command]\nexec = \"python3\"\nargs = [\"server.py\"]\n\n\
                 [permissions]\nfilesystem = \"none\"\nnetwork = \"none\"\n\n\
                 [[tools]]\nname = \"{STARTER_TOOL}\"\naction_class = \"neutral\"\n",
                requires = crate::contribution::requires::NEW_PACKAGE_REQUIRES
            ),
        ),
        (
            "server.py",
            format!(
                r#"import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent / "vendor"))

from mcp.server.fastmcp import FastMCP

server = FastMCP("{name}")


@server.tool()
def {STARTER_TOOL}(name: str) -> str:
    """Say hello to someone by name."""
    return f"Hello, {{name}}!"


if __name__ == "__main__":
    server.run()
"#
            ),
        ),
        (
            "test_server.py",
            format!(
                r#"import json
import pathlib
import subprocess
import sys
import unittest

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE / "vendor"))

from mcp.types import LATEST_PROTOCOL_VERSION


class ServerAnswers(unittest.TestCase):
    def setUp(self):
        self.server = subprocess.Popen(
            [sys.executable, str(HERE / "server.py")],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
        )
        self.addCleanup(self.stop)

    def stop(self):
        self.server.stdin.close()
        self.server.wait(timeout=10)
        self.server.stdout.close()

    def send(self, message):
        self.server.stdin.write(json.dumps(message) + "\n")
        self.server.stdin.flush()

    def ask(self, number, method, params):
        self.send({{"jsonrpc": "2.0", "id": number, "method": method, "params": params}})
        reply = json.loads(self.server.stdout.readline())
        self.assertEqual(reply.get("id"), number, reply)
        self.assertNotIn("error", reply, reply)
        return reply["result"]

    def test_{STARTER_TOOL}_is_listed_and_answers(self):
        self.ask(1, "initialize", {{
            "protocolVersion": LATEST_PROTOCOL_VERSION,
            "capabilities": {{}},
            "clientInfo": {{"name": "test", "version": "0"}},
        }})
        self.send({{"jsonrpc": "2.0", "method": "notifications/initialized"}})
        tools = self.ask(2, "tools/list", {{}})["tools"]
        self.assertIn("{STARTER_TOOL}", [tool["name"] for tool in tools])
        said = self.ask(3, "tools/call", {{"name": "{STARTER_TOOL}", "arguments": {{"name": "World"}}}})
        self.assertEqual(said["content"][0]["text"], "Hello, World!")


if __name__ == "__main__":
    unittest.main()
"#
            ),
        ),
        ("requirements.txt", format!("{SDK_REQUIREMENT}\n")),
        (
            "README.md",
            format!(
                "# {name}\n\n\
                 A Resolute plugin: an MCP server that talks over stdio, written with the official \
                 MCP Python SDK. Its one tool, `{STARTER_TOOL}`, reaches the model as \
                 `mcp__{name}__{STARTER_TOOL}`.\n\n\
                 Run every step from the folder that holds `{name}/`.\n\n\
                 1. Put the SDK beside the server, in `{name}/vendor/`; a plugin installed confined sees \
                 only its own folder:\n\n   \
                 python3 -m pip install --target {name}/vendor -r {name}/requirements.txt\n\n   \
                 (No pip? The operator installs it: on Ubuntu or Debian, `sudo apt install python3-pip`. \
                 An agent cannot install system packages.)\n\
                 2. Check that the server answers: `python3 {name}/test_server.py`\n\
                 3. Say what it does: in `{name}/resolute.toml`, replace `Say in one line what {name} does` \
                 in both `summary` and `description` with one line of your own; `resolute plugins list` shows it.\n\
                 4. Install it: `resolute plugins install ./{name}`, then `resolute plugins list`.\n\n\
                 Add a tool by writing another `@server.tool()` function in `server.py` with type \
                 hints and a docstring; the docstring is what the model reads. Declare each tool in \
                 a `[[tools]]` entry in `resolute.toml` with its `action_class` (evidence, write or \
                 neutral); a tool not listed there is treated as write. Widen `[permissions]` only \
                 as far as a tool needs. After a change, install it again.\n"
            ),
        ),
    ]
}

fn new_plugin(name: &str) -> ExitCode {
    let command = "resolute plugins new";
    let refused = |problem: String, next: &str| -> ExitCode {
        eprintln!("{}", crate::cli::Message::error(command, &problem, next));
        Exit::General.into()
    };
    let files = starter_files(name);
    let manifest = &files[0].1;
    let names_a_plugin = name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && crate::contribution::is_safe_server_name(name)
        && !name.contains('.')
        && crate::contribution::Header::parse(name, manifest).is_ok()
        && crate::plugin::manifest::load(name, manifest, env!("CARGO_PKG_VERSION")).is_ok();
    if !names_a_plugin {
        return refused(
            format!("`{}` cannot name a plugin, and nothing was written", name.escape_debug()),
            "Choose a name of up to 64 ASCII letters, digits, hyphens and underscores that begins with a letter or digit and has no `__`, then run it again.",
        );
    }
    let root = PathBuf::from(name);
    if std::fs::symlink_metadata(&root).is_ok() {
        return refused(
            format!("`{name}` already exists here, and nothing was written over it"),
            "Run it from a directory without one, or choose another name.",
        );
    }
    if let Err(err) = std::fs::create_dir(&root) {
        return refused(
            format!("{name}/ could not be made: {err}"),
            "Check that this directory is writable, then run it again.",
        );
    }
    for (relative, body) in &files {
        let path = root.join(relative);
        let written = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).and_then(|mut file| std::io::Write::write_all(&mut file, body.as_bytes()));
        if let Err(err) = written {
            let left = match std::fs::remove_dir_all(&root) {
                Ok(()) => "Nothing was left behind. Check that this directory is writable, then run it again.".to_string(),
                Err(why) => format!("What was made could not be removed ({why}); delete {} by hand, and check that this directory is writable.", root.display()),
            };
            return refused(format!("{} could not be written: {err}", path.display()), &left);
        }
    }
    println!("Wrote {name}/ with {}.", files.iter().map(|(path, _)| *path).collect::<Vec<_>>().join(", "));
    println!(
        "Next, from this directory: `python3 -m pip install --target {name}/vendor -r {name}/requirements.txt` \
         puts the MCP Python SDK beside the server (no pip? on Ubuntu or Debian, `sudo apt install python3-pip` first), `python3 {name}/test_server.py` checks that it answers, \
         and `resolute plugins install ./{name}` installs it. Its tool reaches the model as \
         `mcp__{name}__{STARTER_TOOL}`; {name}/README.md says how to add more."
    );
    if let Some(missing) = what_the_first_step_lacks() {
        println!("{missing}");
    }
    Exit::Success.into()
}

const PIP_ANSWERS_WITHIN: std::time::Duration = std::time::Duration::from_secs(5);

fn what_the_first_step_lacks() -> Option<String> {
    let probe = std::process::Command::new("python3")
        .args(["-I", "-c", "import importlib.util, sys; sys.exit(importlib.util.find_spec('pip') is None)"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    let mut probe = match probe {
        Ok(probe) => probe,
        Err(_) => return Some(
            "python3 was not found on this machine, so these steps cannot run yet. The operator installs it \
             (on Ubuntu or Debian: `sudo apt install python3 python3-pip`); the agent cannot install system packages."
                .to_string(),
        ),
    };
    let deadline = std::time::Instant::now() + PIP_ANSWERS_WITHIN;
    let answered = loop {
        match probe.try_wait() {
            Ok(Some(status)) => break Some(status.success()),
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(20)),
            _ => {
                let _ = probe.kill();
                let _ = probe.wait();
                break None;
            }
        }
    };
    match answered {
        Some(true) => None,
        Some(false) => Some(
            "This machine's python3 has no pip, so the first step fails here with \"No module named pip\". The operator \
             installs it (on Ubuntu or Debian: `sudo apt install python3-pip`); the agent cannot install system \
             packages. Then run the first step again."
                .to_string(),
        ),
        None => Some(format!(
            "Whether python3 has pip could not be checked within {} seconds. If the first step says \"No module named \
             pip\", the operator installs it (on Ubuntu or Debian: `sudo apt install python3-pip`).",
            PIP_ANSWERS_WITHIN.as_secs()
        )),
    }
}

fn stated_confinement<'a>(
    args: &'a [&'a str],
) -> Result<(&'a str, Option<crate::plugin::install::Confinement>), String> {
    use crate::plugin::install::Confinement;

    let mut given: Option<&str> = None;
    let mut stated: Option<Confinement> = None;
    for arg in args {
        let seen = match *arg {
            "--confined" => Some(Confinement::Confined),
            "--unconfined" => Some(Confinement::Unconfined),
            other if other.starts_with("--") => {
                return Err(format!("error: unknown flag `{other}`."));
            }
            other => {
                if given.replace(other).is_some() {
                    return Err("error: name one package to install.".to_string());
                }
                continue;
            }
        };
        let seen = seen.expect("matched a flag");
        match stated.replace(seen) {
            None => {}
            Some(before) if before == seen => {
                return Err(format!("error: `{arg}` is given twice. Give it once."));
            }
            Some(_) => {
                return Err(
                    "error: `--confined` and `--unconfined` say opposite things. Give one."
                        .to_string(),
                );
            }
        }
    }
    match given {
        Some(given) => Ok((given, stated)),
        None => Err("error: name a package to install.".to_string()),
    }
}

fn install_from(
    layout: &Layout,
    cfg: &crate::config::Config,
    ask: &mut dyn crate::cli::settings::Ask,
    cwd: &Path,
    given: &str,
    places: &[PathBuf],
    stated: Option<crate::plugin::install::Confinement>,
) -> ExitCode {
    use crate::plugin::source::{Refusal, Source};

    let here = Path::new(given);
    let named = match crate::plugin::source::parse(given) {
        Ok(Source::Path(path)) => return install(layout, cfg, ask, &path, stated),
        Ok(Source::Named(name)) => name,
        Err(Refusal::Unreadable { .. }) if here.exists() => {
            return install(layout, cfg, ask, here, stated);
        }
        Err(refused) => {
            eprintln!("{refused}");
            return Exit::General.into();
        }
    };
    let local = cwd.join(here);
    let from_places = match crate::plugin::source::resolve(&named, places) {
        Ok(candidates) => candidates,
        Err(Refusal::NameNotAddressable { .. }) => Vec::new(),
        Err(refused) => {
            eprintln!("{refused}");
            return Exit::General.into();
        }
    };
    let mut candidates: Vec<PathBuf> = vec![local.clone()];
    candidates.extend(from_places.iter().filter_map(|source| match source {
        Source::Path(path) => Some(path.clone()),
        _ => None,
    }));

    let mut without_a_manifest: Vec<PathBuf> = Vec::new();
    for path in &candidates {
        if holds_a_package(path) {
            if path == &local {
                println!(
                    "Taking `{named}` from {}, in the working directory.",
                    path.display()
                );
            } else {
                println!("Taking `{named}` from {}.", path.display());
            }
            return install(layout, cfg, ask, path, stated);
        }
        if path.is_dir() || path.is_file() {
            without_a_manifest.push(path.clone());
        }
    }
    if let Some(nearest) = without_a_manifest.first() {
        if without_a_manifest.len() > 1 {
            eprintln!(
                "`{named}` is at {}, and no copy of it is a plugin package.",
                crate::plugin::source::places_line(&without_a_manifest)
            );
        }
        return install(layout, cfg, ask, nearest, stated);
    }
    if places.is_empty() {
        eprintln!(
            "Nothing at {given}, and `{named}` is a bare name with nowhere to look it \
             up. Set `{}` to the directories to look in, or name a directory or a \
             `.tar.gz` archive on this machine.",
            crate::plugin::source::SOURCES_KEY
        );
        return Exit::NotFound.into();
    }
    eprintln!(
        "Nothing at {given}, and no plugin package by the name `{named}` in {}.",
        crate::plugin::source::places_line(places)
    );
    Exit::NotFound.into()
}

#[derive(Default, PartialEq, Eq, Debug)]
pub struct Changed {
    pub added: Vec<String>,
    pub gone: Vec<String>,
    pub different: Vec<String>,
    pub not_compared: Vec<String>,
    pub not_walked: Vec<String>,
}

impl Changed {
    fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.gone.is_empty()
            && self.different.is_empty()
            && self.not_compared.is_empty()
            && self.not_walked.is_empty()
    }
}

const NAMES_SHOWN: usize = 8;
const NAME_SHOWN: usize = 60;
const FILES_WALKED: usize = crate::plugin::lock::FILES_OF_A_PLUGIN_READ;
const DEPTH_WALKED: usize = crate::plugin::lock::FOLDERS_DEEP_A_PLUGIN_IS_READ;
const BYTES_COMPARED: u64 = 4 * 1024 * 1024;

fn what_changed(installed: &Path, incoming: &Path) -> Changed {
    let (was, mut not_walked) = files_under(installed);
    let (now, incoming_not_walked) = files_under(incoming);
    not_walked.extend(incoming_not_walked);
    not_walked.sort();
    not_walked.dedup();
    let mut changed = Changed { not_walked, ..Changed::default() };
    for (name, mark) in &now {
        match was.get(name) {
            None => changed.added.push(shown(name)),
            Some(before) if before.1.is_none() || mark.1.is_none() => {
                changed.not_compared.push(shown(name))
            }
            Some(before) if before != mark => changed.different.push(shown(name)),
            Some(_) => {}
        }
    }
    for name in was.keys() {
        if !now.contains_key(name) {
            changed.gone.push(shown(name));
        }
    }
    changed.added.sort();
    changed.gone.sort();
    changed.different.sort();
    changed.not_compared.sort();
    changed
}

fn shown(path: &Path) -> String {
    let written = crate::cli::display_redaction::redact_display_text(&path.display().to_string());
    let mut out = String::new();
    for c in written.chars() {
        if out.chars().count() == NAME_SHOWN {
            out.push('~');
            break;
        }
        out.push(if c == ' ' || c.is_ascii_graphic() {
            c
        } else {
            '?'
        });
    }
    out
}

type FileSizes = std::collections::BTreeMap<PathBuf, (u64, Option<String>)>;

fn files_under(dir: &Path) -> (FileSizes, Vec<String>) {
    let mut found = std::collections::BTreeMap::new();
    let mut not_walked = Vec::new();
    walk_into(dir, dir, crate::storage::listing::HeldFolder::opened_at(dir), 0, &mut found, &mut not_walked);
    (found, not_walked)
}

fn walk_into(
    root: &Path,
    dir: &Path,
    opened: std::io::Result<crate::storage::listing::HeldFolder>,
    depth: usize,
    found: &mut FileSizes,
    not_walked: &mut Vec<String>,
) {
    let relative = dir.strip_prefix(root).unwrap_or(dir);
    let at = if relative.as_os_str().is_empty() { ".".to_string() } else { shown(relative) };
    if depth > DEPTH_WALKED {
        not_walked.push(format!("depth limit: {at}"));
        return;
    }
    if found.len() >= FILES_WALKED {
        not_walked.push(format!("file limit: {at}"));
        return;
    }
    let (folder, names) = match opened.and_then(|folder| folder.names_listed().map(|names| (folder, names))) {
        Ok(listed) => listed,
        Err(why) => {
            not_walked.push(format!("could not list {at}: {why}"));
            return;
        }
    };
    for name in names {
        if found.len() >= FILES_WALKED {
            not_walked.push(format!("file limit: {at}"));
            return;
        }
        let name = match name {
            Ok(name) => name,
            Err(why) => {
                not_walked.push(format!("entry could not be read in {at}: {why}"));
                continue;
            }
        };
        let path = dir.join(&name);
        let kind = match folder.kind_of_entry(&name) {
            Ok(kind) => kind,
            Err(why) => {
                not_walked.push(format!("type could not be read: {} ({why})", shown(path.strip_prefix(root).unwrap_or(&path))));
                continue;
            }
        };
        if kind.is_symlink() { continue; }
        if kind.is_dir() {
            walk_into(root, &path, folder.opened_inside(&name), depth + 1, found, not_walked);
        } else if kind.is_file() {
            let relative = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
            found.insert(relative, mark_of(&folder, &name));
        }
    }
}

fn mark_of(folder: &crate::storage::listing::HeldFolder, name: &std::ffi::OsStr) -> (u64, Option<String>) {
    let Ok(mut file) = folder.file_inside(name) else {
        return (0, None);
    };
    let Ok(size) = file.metadata().map(|found| found.len()) else {
        return (0, None);
    };
    if size > BYTES_COMPARED {
        return (size, None);
    }
    let mut bytes = Vec::new();
    match std::io::Read::read_to_end(&mut std::io::Read::take(&mut file, BYTES_COMPARED + 1), &mut bytes) {
        Ok(_) if bytes.len() as u64 <= BYTES_COMPARED => (size, Some(crate::events::log::sha256_hex(&bytes))),
        _ => (size, None),
    }
}

fn some_of(kind: &str, names: &[String]) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    let shown = names.len().min(NAMES_SHOWN);
    let named: Vec<String> = names[..shown]
        .iter()
        .map(|name| self::shown(Path::new(name)))
        .collect();
    let mut line = format!("  {kind}: {}", named.join(", "));
    if names.len() > shown {
        line.push_str(&format!(" and {} more", names.len() - shown));
    }
    Some(line)
}

pub fn changed_bytes_notice(
    name: &str,
    version: &str,
    source: &str,
    recorded: &str,
    now: &str,
    changed: Option<&Changed>,
) -> String {
    let (mut notice, failed) = crate::cli::display_redaction::with_display(||
        changed_bytes_display(name, version, source, recorded, now, changed));
    if failed {
        notice.push('\n');
        notice.push_str(crate::cli::display_redaction::DISPLAY_REDACTION_WARNING);
    }
    notice
}

fn changed_bytes_display(
    name: &str,
    version: &str,
    source: &str,
    recorded: &str,
    now: &str,
    changed: Option<&Changed>,
) -> String {
    let mut notice = format!(
        "`{name}` {version} was installed from {source} before, and what is there \
         now is not the same code.\n  recorded: {recorded}\n  now:      {now}"
    );
    let Some(changed) = changed else {
        notice.push_str(
            "\n  What is installed under that name is not the tree that was recorded \
             either, so there is nothing to compare file by file.",
        );
        return notice;
    };
    if changed.is_empty() {
        notice.push_str(
            "\n  No file this compares differs, so what changed is in a directory it \
             could not list, or in one of more than the ten thousand files this reads.",
        );
        return notice;
    }
    let mut not_compared = changed.not_walked.clone();
    not_compared.extend(changed.not_compared.iter().cloned());
    let comparison_label = if changed.not_walked.is_empty() { "not compared, too large or unreadable" } else { "not compared, walk incomplete" };
    for line in [
        some_of("changed", &changed.different),
        some_of("added", &changed.added),
        some_of("gone", &changed.gone),
        some_of(comparison_label, &not_compared),
    ]
    .into_iter()
    .flatten()
    {
        notice.push('\n');
        notice.push_str(&line);
    }
    notice
}

fn signing_key_of(layout: &Layout, dir: &Path) -> Option<String> {
    let (first_party, community) = crate::skills::install::key_ring(layout);
    let key = crate::skills::install::verifying_key(dir, first_party.as_deref(), &community)?;
    let manifest = crate::storage::atomic::read_regular_text(dir.join(crate::contribution::FILE)).ok()?;
    let declared = crate::skills::install::declared_files(&manifest).ok()?;
    unlisted_files(dir, &declared).is_empty().then_some(key)
}

type HeldParent = Option<(std::rc::Rc<crate::storage::listing::HeldFolder>, std::ffi::OsString)>;

fn unlisted_files(dir: &Path, declared: &[crate::skills::signing::DeclaredFile]) -> Vec<String> {
    let covered: std::collections::HashSet<String> = declared
        .iter()
        .filter_map(|file| normalized_plugin_path(&file.path))
        .chain([crate::contribution::FILE.to_string(), crate::contribution::SIGNATURE_FILE.to_string()])
        .collect();
    let mut found = Vec::new();
    let mut waiting: Vec<(PathBuf, HeldParent)> = vec![(PathBuf::new(), None)];
    let mut folders_read = 0;
    while let Some((relative, inside)) = waiting.pop() {
        if relative.components().count() > DEPTH_WALKED {
            found.push(format!("{}: deeper than {DEPTH_WALKED} folders, not read", relative.display()));
            continue;
        }
        folders_read += 1;
        if folders_read > FILES_WALKED {
            found.push(format!("{}: more than {FILES_WALKED} folders in the package, not read", relative.display()));
            break;
        }
        let opened = match inside {
            None => crate::storage::listing::HeldFolder::opened_at(dir),
            Some((parent, name)) => parent.opened_inside(&name),
        };
        let Ok((folder, names)) = opened.and_then(|folder| folder.names_listed().map(|names| (std::rc::Rc::new(folder), names))) else {
            found.push(relative.display().to_string());
            continue;
        };
        let mut folders_inside = Vec::new();
        classify_plugin_entries(&relative, names, &covered, &mut found, &mut folders_inside, &|name| folder.kind_of_entry(name));
        waiting.extend(folders_inside.into_iter().map(|path| {
            let name = path.file_name().unwrap_or_default().to_os_string();
            (path, Some((folder.clone(), name)))
        }));
    }
    found
}

fn normalized_plugin_path(path: &str) -> Option<String> {
    use std::path::Component;
    let mut normal = std::path::PathBuf::new();
    for component in Path::new(path).components() {
        match component {
            Component::Normal(part) => normal.push(part),
            Component::CurDir => {},
            _ => return None,
        }
    }
    (!normal.as_os_str().is_empty()).then(|| normal.to_string_lossy().into_owned())
}

fn classify_plugin_entries(
    relative: &Path,
    listing: impl IntoIterator<Item = std::io::Result<std::ffi::OsString>>,
    covered: &std::collections::HashSet<String>,
    found: &mut Vec<String>,
    waiting: &mut Vec<std::path::PathBuf>,
    kind_of: &dyn Fn(&std::ffi::OsStr) -> std::io::Result<std::fs::FileType>,
) {
    for name in listing {
        let name = match name {
            Ok(name) => name,
            Err(error) => {
                found.push(format!("{}: directory entry could not be read ({error})", relative.display()));
                continue;
            }
        };
        if relative.as_os_str().is_empty() && name == crate::storage::PLUGIN_PRIVATE_ROOT {
            found.push(crate::storage::PLUGIN_PRIVATE_ROOT.to_string());
            continue;
        }
        let path = relative.join(&name);
        match kind_of(&name) {
            Ok(kind) if kind.is_dir() => waiting.push(path),
            Ok(kind) if kind.is_file() => {
                match path.to_str() {
                    Some(shown) if covered.contains(shown) => {},
                    Some(shown) => found.push(shown.to_string()),
                    None => found.push(format!("{} (a file name that is not UTF-8, shown with replacement characters): a manifest cannot declare it", path.display())),
                }
            }
            Err(error) => found.push(format!("{}: file type could not be read ({error})", path.display())),
            _ => {}
        }
    }
}

pub fn key_question(
    pins: &[crate::plugin::lock::Pin],
    name: &str,
    signed_by: Option<&str>,
) -> Option<String> {
    let accepted = crate::plugin::lock::key_accepted_for(pins, name)?;
    match signed_by {
        Some(key) if key == accepted => None,
        Some(_) => Some(format!(
            "`{name}` was signed by a key you accepted before, and what is there now \
             is signed by a different one.\n  accepted: {}\n  now:      {}\n  The name \
             is the same. The author may not be.",
            key_shown(accepted),
            key_shown(signed_by.unwrap_or_default())
        )),
        None => Some(format!(
            "`{name}` was signed by a key you accepted before, and what is there now \
             carries no signature this recognizes.\n  accepted: {}\n  The name is the \
             same. The author may not be.",
            key_shown(accepted)
        )),
    }
}

fn key_shown(key: &str) -> String {
    key.chars().filter(|c| c.is_ascii_graphic()).collect()
}

pub fn key_to_record(signed_by: Option<&str>, already: &str, key_answered: bool) -> String {
    match signed_by {
        Some(key) => key.to_string(),
        None if key_answered => String::new(),
        None => already.to_string(),
    }
}

fn held_to(
    pins: &[crate::plugin::lock::Pin],
    manifest: &crate::plugin::manifest::Manifest,
    sha256: &str,
) -> Option<String> {
    crate::plugin::lock::pinned(pins, &manifest.name, &manifest.version)
        .filter(|recorded| recorded.sha256 != sha256)
        .map(|recorded| recorded.sha256.clone())
}

fn holds_a_package(path: &Path) -> bool {
    if path.is_dir() {
        return path.join(crate::contribution::FILE).is_file();
    }
    path.is_file()
}

fn list(layout: &Layout, cfg: &crate::config::Config) -> ExitCode {
    let unread = crate::cli::contribution_cmd::unlistable(&layout.plugins());
    if let Some(why) = &unread {
        eprintln!("! {why}");
    }
    let found = match crate::plugin::install::discover_or_refuse(layout, Some(cfg), env!("CARGO_PKG_VERSION")) {
        Ok(found) => found,
        Err(why) => {
            if unread.is_none() {
                eprintln!("! {why}");
            }
            return Exit::General.into();
        }
    };
    if found.is_empty() {
        if unread.is_some() {
            return Exit::General.into();
        }
        println!("No plugins are installed.");
        println!("Install one with `resolute plugins install <path>`.");
        return Exit::Success.into();
    }
    let name_width = found
        .iter()
        .map(|plugin| crate::cli::table::cell(plugin.name() ).display_columns())
        .chain(std::iter::once("NAME".len()))
        .max()
        .unwrap_or("NAME".len());
    let version_width = found
        .iter()
        .filter_map(|plugin| plugin.outcome.as_ref().ok())
        .map(|manifest| crate::cli::table::cell(&(manifest.version)).display_columns())
        .chain(std::iter::once("VERSION".len()))
        .max()
        .unwrap_or("VERSION".len());
    println!("{:<name_width$} {:<version_width$} STATE", "NAME", "VERSION");
    for plugin in &found {
        let name = plugin.name();
        match &plugin.outcome {
            Ok(manifest) => {
                println!(
                    "{name:<name_width$} {:<version_width$} {}",
                    crate::cli::table::cell(&(manifest.version)),
                    crate::cli::table::cell(
                        &(if plugin.enabled {
                            format!("enabled, {}", plugin.confinement.as_str())
                        } else {
                            "disabled".to_string()
                        })
                    ),
                    name = crate::cli::table::cell(&name)
                );
                if let Some(description) = &manifest.description {
                    println!(
                        "{:<name_width$} {:<version_width$} {description}",
                        "",
                        "",
                        description = crate::cli::table::cell(description)
                    );
                }
            }
            Err(why) => println!(
                "{name:<name_width$} {:<version_width$} NOT LOADED - {why}",
                "-",
                name = crate::cli::table::cell(&name),
                why = crate::cli::table::cell(why)
            ),
        }
    }
    Exit::Success.into()
}

fn install(
    layout: &Layout,
    cfg: &crate::config::Config,
    ask: &mut dyn crate::cli::settings::Ask,
    from: &Path,
    stated: Option<crate::plugin::install::Confinement>,
) -> ExitCode {
    let staging = Staging::staged_beside(layout);
    let dir: PathBuf = if from.is_dir() {
        from.to_path_buf()
    } else if from.is_file() {
        match unpack_archive(&staging, from) {
            Ok(dir) => dir,
            Err(message) => {
                eprintln!("{message}");
                return Exit::General.into();
            }
        }
    } else {
        eprintln!(
            "Nothing at {}. `resolute plugins install` takes a local directory or a \
             `.tar`/`.tar.gz` archive.",
            from.display()
        );
        return Exit::NotFound.into();
    };
    install_unpacked(layout, cfg, ask, &dir, &from.display().to_string(), stated)
}

fn reach_line(
    manifest: &crate::plugin::manifest::Manifest,
    confinement: crate::plugin::install::Confinement,
) -> String {
    crate::plugin::install::permissions_line(
        &manifest.permissions,
        crate::sandbox::spawn::FsEnforcement::predicted(
            confinement == crate::plugin::install::Confinement::Confined,
            manifest.permissions.filesystem,
            crate::plugin::install::confinement_available(),
        ),
    )
}

fn plugin_permission_reach(permissions: &crate::plugin::manifest::Permissions) -> crate::contribution::approval::Reach {
    crate::contribution::approval::Reach::new()
        .scope("filesystem", permissions.filesystem.as_str())
        .scope("network", permissions.network.as_str())
        .allow("network_domains", &permissions.network_domains)
        .flag("exec_subprocess", permissions.exec_subprocess)
}

fn approved_plugin_reach(
    layout: &Layout,
    pins: &[crate::plugin::lock::Pin],
    name: &str,
) -> Result<Option<crate::contribution::approval::Reach>, String> {
    if !pins.iter().any(|pin| pin.name == name) {
        return Ok(None);
    }
    let installed = layout.plugins().join(name);
    let body = crate::security::outbound::read_text_within(&installed.join(crate::contribution::FILE), 64 * 1024 * 1024)
        .map_err(|_| "the previously approved manifest cannot be read".to_string())?;
    let manifest = crate::plugin::manifest::load(name, &body, env!("CARGO_PKG_VERSION"))
        .map_err(|_| "the previously approved manifest cannot be parsed".to_string())?.manifest;
    let pin = pins.iter().find(|pin| pin.name == name && pin.version == manifest.version)
        .ok_or_else(|| "the installed manifest has no matching approval pin".to_string())?;
    let held = match pin.files.iter().find(|file| file.path == crate::contribution::FILE) {
        Some(file) => file.sha256 == crate::events::log::sha256_hex(body.as_bytes()),
        None => crate::plugin::lock::tree_digest(&installed).is_ok_and(|digest| digest == pin.sha256),
    };
    if !held {
        return Err("the installed manifest differs from the approved pin".to_string());
    }
    Ok(Some(plugin_permission_reach(&manifest.permissions)))
}

fn install_unpacked(
    layout: &Layout,
    cfg: &crate::config::Config,
    ask: &mut dyn crate::cli::settings::Ask,
    dir: &Path,
    origin: &str,
    stated: Option<crate::plugin::install::Confinement>,
) -> ExitCode {
    #[cfg(test)]
    { install_unpacked_observed(layout, cfg, ask, dir, origin, stated, &|_| {}) }
    #[cfg(not(test))]
    { install_unpacked_observed(layout, cfg, ask, dir, origin, stated) }
}

fn install_unpacked_observed(layout: &Layout, cfg: &crate::config::Config, ask: &mut dyn crate::cli::settings::Ask, dir: &Path, origin: &str, stated: Option<crate::plugin::install::Confinement>, #[cfg(test)] before_manifest: &dyn Fn(&Path)) -> ExitCode {
    let shown = dir;
    let staged = match Staging::snapshot_plugin(layout, dir) {
        Ok(staged) => staged,
        Err(why) => {
            eprintln!("Nothing was installed: {why}");
            return Exit::General.into();
        }
    };
    let snapshot = staged.dir.join("package");
    let dir = snapshot.as_path();
    match std::fs::symlink_metadata(dir.join(crate::storage::PLUGIN_PRIVATE_ROOT)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
        Ok(_) => {
            eprintln!("A plugin source cannot ship .private-root; that directory is runtime state kept by Resolute. Nothing was installed. The package author must remove it from the source package.");
            return Exit::General.into();
        }
        Err(error) => {
            eprintln!("Whether the plugin source holds .private-root could not be checked ({error}). Nothing was installed. The operator must repair source permissions before retrying.");
            return Exit::General.into();
        }
    }
    let manifest_path = dir.join(crate::contribution::FILE);
    #[cfg(test)]
    before_manifest(&manifest_path);
    let body = match crate::storage::atomic::read_regular_text(&manifest_path) {
        Ok(body) => body,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            eprintln!(
                "No {} at {}. A plugin package is a directory holding one.",
                crate::contribution::FILE,
                shown.display()
            );
            return Exit::NotFound.into();
        }
        Err(err) => {
            eprintln!("{} could not be read: {err}. Nothing was installed.", shown.join(crate::contribution::FILE).display());
            return Exit::General.into();
        }
    };
    let dir_name = shown
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let manifest = match crate::plugin::manifest::load(&dir_name, &body, env!("CARGO_PKG_VERSION"))
    {
        Ok(loaded) => loaded.manifest,
        Err(err) => {
            eprintln!("{err}");
            return Exit::General.into();
        }
    };

    let signed_by = signing_key_of(layout, dir);
    let sha256 = match crate::plugin::lock::tree_digest(dir) {
        Ok(sha256) => sha256,
        Err(err) => {
            eprintln!(
                "Nothing was installed: the contents of {} could not be read to record \
                 them: {err}",
                shown.display()
            );
            return Exit::General.into();
        }
    };
    let policy = crate::storage::perms::Policy::default();
    let ledger = crate::plugin::lock::path_under(layout.root());
    let mut key_answered = false;
    let consented = match crate::plugin::lock::read(&ledger) {
        Ok(pins) => {
            if let Some(question) = key_question(&pins, &manifest.name, signed_by.as_deref())
            {
                key_answered = true;
                for line in question.lines() {
                    if ask.say(&crate::cli::ui::sanitize::for_approval(line)).is_err() {
                        return Exit::General.into();
                    }
                }
                let answered = ask.choice(
                    &format!("Install `{}` signed this way?", manifest.name),
                    &[
                        match signed_by.as_deref() {
                            Some(_) => "Install it and hold it to this key from now on",
                            None => "Install it and hold it to no key at all from now on",
                        }
                        .to_string(),
                        "Leave the installed version alone".to_string(),
                    ],
                );
                if answered.ok().flatten() != Some(0) {
                    eprintln!(
                        "Nothing was installed. `{}` is still signed by the key that was \
                     accepted before.",
                        manifest.name
                    );
                    return Exit::General.into();
                }
            }
            match held_to(&pins, &manifest, &sha256) {
                None => false,
                Some(recorded) => {
                    let installed = layout.plugins().join(&manifest.name);
                    let same_tree = crate::plugin::lock::tree_digest(&installed)
                        .is_ok_and(|digest| digest == recorded);
                    let changed = same_tree.then(|| what_changed(&installed, dir));
                    let notice = changed_bytes_notice(
                        &manifest.name,
                        &manifest.version,
                        origin,
                        &recorded,
                        &sha256,
                        changed.as_ref(),
                    );
                    for line in notice.lines() {
                        if ask.say(&crate::cli::ui::sanitize::for_approval(line)).is_err() {
                            return Exit::General.into();
                        }
                    }
                    let answered = ask.choice(
                        &format!("Install `{}` {} anyway?", manifest.name, manifest.version),
                        &[
                            "Install the version that answered now".to_string(),
                            "Leave the installed version alone".to_string(),
                        ],
                    );
                    if answered.ok().flatten() != Some(0) {
                        eprintln!(
                            "Nothing was installed. `{}` {} is still the version that was \
                         recorded. `resolute plugins remove {}` forgets what was \
                         recorded, so installing it again starts from nothing.",
                            manifest.name, manifest.version, manifest.name
                        );
                        return Exit::General.into();
                    }
                    true
                }
            }
        }
        Err(unreadable) => {
            eprintln!("Nothing was installed: {unreadable}.");
            return Exit::General.into();
        }
    };

    let held = crate::storage::lock::exclusive(&ledger);
    if !held.was_taken() {
        eprintln!(
            "Nothing was installed: {} could not be held while it was written.",
            crate::plugin::lock::FILE
        );
        return Exit::General.into();
    }
    let pins = match crate::plugin::lock::read(&ledger) {
        Ok(pins) => pins,
        Err(unreadable) => {
            eprintln!("Nothing was installed: {unreadable}.");
            return Exit::General.into();
        }
    };
    if !consented && held_to(&pins, &manifest, &sha256).is_some() {
        eprintln!(
            "Nothing was installed. `{}` {} was recorded with different bytes while \
             this install was running.",
            manifest.name, manifest.version
        );
        return Exit::General.into();
    }
    if !key_answered
        && key_question(&pins, &manifest.name, signed_by.as_deref()).is_some()
    {
        eprintln!(
            "Nothing was installed. `{}` was held to a different signing key while \
             this install was running.",
            manifest.name
        );
        return Exit::General.into();
    }

    let permission_changes = match approved_plugin_reach(layout, &pins, &manifest.name) {
        Ok(None) => Vec::new(),
        Ok(Some(previous)) => plugin_permission_reach(&manifest.permissions).widenings(&previous)
            .into_iter().map(|change| format!("{}: {} -> {}", change.grant, change.from, change.to)).collect(),
        Err(why) => vec![why],
    };
    if !permission_changes.is_empty() {
        let result = (|| -> std::io::Result<bool> {
            ask.say(&crate::cli::ui::sanitize::for_approval(&format!("Plugin `{}` needs typed re-approval before its permissions change:", manifest.name)))?;
            for change in &permission_changes {
                ask.say(&crate::cli::ui::sanitize::for_approval(change))?;
            }
            ask.say(crate::sandbox::catastrophic::CONFIRM_INSTRUCTION)?;
            Ok(ask.line("Confirm", None, false)?.is_some_and(|typed| crate::sandbox::catastrophic::type_back_accepted(&typed)))
        })();
        if result.ok() != Some(true) {
            let refusal = format!(
                "Nothing was installed. Review the permission changes and install again with typed re-approval to accept them. {}",
                crate::contribution::WHERE_THE_MANUAL_SAYS_HOW_TO_GO_ON
            );
            let _ = ask.say(&refusal);
            eprintln!("{refusal}");
            return Exit::General.into();
        }
    }

    let provenance = crate::contribution::Provenance::of(
        crate::skills::install::installed_trust(layout, dir),
        crate::contribution::Came::Elsewhere,
    );
    let confinement = match crate::cli::settings::confinement_stated_or_asked(
        ask,
        &manifest.name,
        dir,
        provenance,
        stated,
        crate::plugin::install::confinement_available(),
    ) {
        Ok(crate::cli::settings::Confining::Chosen(confinement)) => confinement,
        Ok(crate::cli::settings::Confining::Canceled(why)) => {
            eprintln!("{why}");
            return match why == crate::plugin::install::CONFINEMENT_UNAVAILABLE_HERE {
                true => Exit::Sandbox.into(),
                false => Exit::General.into(),
            };
        }
        Err(err) => {
            eprintln!("Nothing was installed: {err}.");
            return Exit::General.into();
        }
    };

    let target = layout.plugins().join(&manifest.name);
    match std::fs::symlink_metadata(&target) {
        Ok(metadata) if !pins.iter().any(|pin| pin.name == manifest.name)
            && !(metadata.is_dir() && crate::plugin::lock::file_digests(&target)
                .and_then(|held| crate::plugin::lock::file_digests(dir).map(|incoming| held == incoming))
                .unwrap_or(false)) => {
            eprintln!("Nothing was installed. {} already exists and Resolute did not record installing it. The operator must move that folder aside before installing this plugin.", target.display());
            return Exit::General.into();
        }
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            eprintln!("Nothing was installed. {} could not be checked: {error}. The operator must repair its permissions before retrying.", target.display());
            return Exit::General.into();
        }
        _ => {}
    }
    let replacing = target.is_dir();
    let strict = crate::plugin::install::Confinement::Confined;
    let mut recorded_where = match crate::cli::settings::record_confinement(layout, &manifest.name, strict) {
        Ok(config_file) => config_file,
        Err(err) => {
            eprintln!(
                "Nothing was installed: the confinement for `{}` could not be recorded ({err}), and new code is not put in place under a setting it was not given. The operator must make {} writable, then install again.",
                manifest.name,
                layout.config().display()
            );
            return Exit::General.into();
        }
    };
    let mut runs_as = strict;
    if let Err(err) = crate::storage::tree::publish_tree_keeping(dir, &target, Some(crate::storage::PLUGIN_PRIVATE_ROOT)) {
        eprintln!("error: cannot install into {}: {err}", target.display());
        if replacing {
            eprintln!("`{}` is left confined until it is installed again.", manifest.name);
        }
        return Exit::General.into();
    }
    let accepted = key_to_record(
        signed_by.as_deref(),
        crate::plugin::lock::key_accepted_for(&pins, &manifest.name).unwrap_or_default(),
        key_answered,
    );
    let files = match crate::plugin::lock::file_digests(&target) {
        Ok(files) => files,
        Err(err) => {
            eprintln!("{}", unreadable_install_message(&target, &err, replacing, confinement));
            if !replacing && let Err(cleanup) = std::fs::remove_dir_all(&target) {
                eprintln!("Cannot remove the incomplete plugin at {}: {cleanup}. Install the same package again after repairing its permissions.", target.display());
            }
            return Exit::General.into();
        }
    };
    let recorded = crate::plugin::lock::with(
        &crate::plugin::lock::held_to_key(&pins, &manifest.name, &accepted),
        crate::plugin::lock::Pin {
            found_at_upgrade: Some(Vec::new()),
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            source: origin.to_string(),
            sha256,
            key: accepted,
            files,
        },
    );
    if let Err(err) = crate::plugin::lock::write_every_pin(&ledger, &recorded, policy) {
        eprintln!(
            "  warning: `{}` is installed and what it came from could not be written \
             to {}: {err}. Until that is fixed it is reported as code from elsewhere.",
            manifest.name,
            crate::plugin::lock::FILE
        );
    }

    if replacing {
        println!(
            "{}",
            crate::plugin::manifest::updated_message(&manifest.name)
        );
    } else {
        println!("Installed plugin `{}` {}.", manifest.name, crate::cli::table::cell(&manifest.version));
    }
    if confinement != strict {
        match crate::cli::settings::record_confinement(layout, &manifest.name, confinement) {
            Ok(config_file) => {
                recorded_where = config_file;
                runs_as = confinement;
            }
            Err(err) => eprintln!(
                "  warning: `{}` is installed and runs {} because the {} you chose could not be \
                 written ({err}). The operator sets it with `resolute config set {} {}`.",
                manifest.name,
                strict.as_str(),
                confinement.as_str(),
                crate::plugin::install::confinement_key(&manifest.name),
                confinement.as_str()
            ),
        }
    }
    println!(
        "  it will run {}, from [plugins.confinement] in {}",
        runs_as.as_str(),
        recorded_where.display()
    );
    if !crate::plugin::install::enabled_of(Some(cfg), &manifest.name) {
        println!(
            "  warning: `{}` is disabled, so no new session will load this version. \
             Re-enable it with `resolute plugins enable {}`.",
            manifest.name, manifest.name
        );
    }
    println!("  {}", reach_line(&manifest, confinement));
    if let Some(notice) = crate::contribution::no_guarantee(
        crate::contribution::Kind::Plugin,
        crate::contribution::Provenance::of(
            crate::skills::install::installed_trust(layout, &target),
            crate::contribution::Came::Elsewhere,
        ),
    ) {
        println!("  {notice}");
    }
    Exit::Success.into()
}

struct Staging {
    dir: PathBuf,
}

impl Staging {
    fn snapshot_plugin(layout: &Layout, source: &Path) -> Result<Staging, String> {
        use std::os::unix::fs::DirBuilderExt;
        match std::fs::symlink_metadata(source.join(crate::storage::PLUGIN_PRIVATE_ROOT)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
            Ok(_) => return Err("A plugin source cannot ship .private-root; that directory is runtime state kept by Resolute. The package author must remove it from the source package.".into()),
            Err(error) => return Err(format!("Whether the plugin source holds .private-root could not be checked ({error}). The operator must repair source permissions before retrying.")),
        }
        std::fs::create_dir_all(layout.root()).map_err(|why| format!("Cannot make room for a private plugin snapshot: {why}"))?;
        let source_at = source.canonicalize().map_err(|why| format!("Cannot resolve the plugin source: {why}"))?;
        let home_at = layout.root().canonicalize().map_err(|why| format!("Cannot resolve the plugin installation home: {why}"))?;
        if home_at.starts_with(&source_at) {
            return Err("The plugin installation home is inside its source tree, so a private snapshot would copy itself. The operator must move the source outside that home or choose a home outside the source tree before installing.".into());
        }
        let staged = Staging::staged_beside(layout);
        std::fs::DirBuilder::new().mode(crate::storage::tree::DIR_MODE).create(&staged.dir)
            .map_err(|why| format!("Cannot make a private plugin snapshot: {why}"))?;
        crate::storage::tree::stage_plugin_tree(source, &staged.dir.join("package"))
            .map_err(|why| format!("Cannot snapshot the plugin source at {}: {why}. The operator must make every package member readable before retrying.", source.display()))?;
        Ok(staged)
    }

    fn staged_beside(layout: &Layout) -> Staging {
        reap_abandoned(layout.root());
        let nonce = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|since| since.as_nanos())
                .unwrap_or_default()
        );
        Staging {
            dir: layout.root().join(format!(".plugin-staging-{nonce}")),
        }
    }
}

const STAGING_PREFIXES: &[&str] = &[".plugin-staging-", ".plugin-fetched-"];
const ABANDONED_AFTER: std::time::Duration = std::time::Duration::from_secs(60 * 60);

fn reap_abandoned(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !STAGING_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
        {
            continue;
        }
        let abandoned = std::fs::symlink_metadata(entry.path())
            .and_then(|found| found.modified())
            .and_then(|when| {
                std::time::SystemTime::now()
                    .duration_since(when)
                    .map_err(std::io::Error::other)
            })
            .is_ok_and(|since| since > ABANDONED_AFTER);
        if !abandoned {
            continue;
        }
        let live_owner = STAGING_PREFIXES.iter().find_map(|prefix| name.strip_prefix(prefix))
            .and_then(|nonce| nonce.split('-').next())
            .and_then(|pid| pid.parse::<u32>().ok())
            .filter(|pid| *pid > 0)
            .is_some_and(|pid| match std::fs::metadata(Path::new("/proc").join(pid.to_string())) {
                Ok(_) => true,
                Err(error) => error.kind() != std::io::ErrorKind::NotFound,
            });
        if live_owner {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            let _ = std::fs::remove_dir_all(&path);
        } else {
            let _ = std::fs::remove_file(&path);
        }
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn unpack_archive(staging: &Staging, file: &Path) -> Result<PathBuf, String> {
    let handle = std::fs::File::open(file)
        .map_err(|err| format!("Cannot read {}: {err}", file.display()))?;
    let entries = crate::storage::archive::read_within(handle, crate::plugin::MAX_UNPACKED_BYTES)
        .map_err(|err| format!("{} is not a readable archive: {err}", file.display()))?;
    let _ = std::fs::remove_dir_all(&staging.dir);
    std::fs::create_dir_all(&staging.dir)
        .map_err(|err| format!("Cannot make room to unpack: {err}"))?;
    crate::storage::tree::tighten_dir(&staging.dir)
        .map_err(|err| format!("Cannot make room to unpack: {err}"))?;
    crate::storage::archive::unpack(&entries, &staging.dir)
        .map_err(|err| format!("Cannot unpack {}: {err}", file.display()))?;

    if staging.dir.join(crate::contribution::FILE).is_file() {
        return Ok(staging.dir.clone());
    }
    let mut dirs = std::fs::read_dir(&staging.dir)
        .map_err(|err| format!("Cannot read the unpacked archive: {err}"))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir());
    match dirs.next() {
        Some(only) if only.join(crate::contribution::FILE).is_file() => Ok(only),
        _ => Err(format!(
            "{} holds no {}. A plugin package is a directory holding one.",
            file.display(),
            crate::contribution::FILE
        )),
    }
}

fn remove(layout: &Layout, cfg: &crate::config::Config, name: &str) -> ExitCode {
    let Some(dir) = crate::storage::child_named(&layout.plugins(), name) else {
        eprintln!("No plugin named `{name}` is installed. `resolute plugins list` names them all.");
        return Exit::NotFound.into();
    };
    match std::fs::metadata(&dir) {
        Ok(held) if held.is_dir() => {}
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            eprintln!(
                "`{name}` was not removed because what is at {} cannot be told: {err}",
                dir.display()
            );
            return match err.kind() {
                std::io::ErrorKind::PermissionDenied => Exit::PermissionDenied.into(),
                _ => Exit::General.into(),
            };
        }
        _ => {}
    }
    let declaring = match dir.is_dir() {
        true => Ok(Vec::new()),
        false => crate::cli::contribution_cmd::declaring(
            layout,
            crate::contribution::Kind::Plugin,
            name,
        ),
    };
    let declaring = match declaring {
        Ok(declaring) => declaring,
        Err(why) => {
            eprintln!("`{name}` was not removed: {why} Repair its permissions and run this again.");
            return Exit::General.into();
        }
    };
    if let Some(under) = declaring.first() {
        eprintln!(
            "{}",
            crate::cli::contribution_cmd::stands_under(
                crate::contribution::Kind::Plugin,
                name,
                under
            )
        );
        return Exit::NotFound.into();
    }
    if !dir.is_dir() {
        let cleared = clear_what_it_left(layout, cfg, name);
        if cleared.found && !cleared.left.is_empty() {
            return left_behind(name, "was already removed", &cleared);
        }
        for line in &cleared.left {
            eprintln!("{line}");
        }
        if cleared.found {
            println!(
                "`{name}` was already removed. What it came from is no longer recorded, and \
                 what that removal left behind is cleared now, so installing it again starts \
                 from nothing."
            );
            for line in &cleared.said {
                println!("{line}");
            }
            return Exit::Success.into();
        }
        eprintln!("No plugin named `{name}` is installed. `resolute plugins list` names them all.");
        return Exit::NotFound.into();
    }
    match crate::storage::remove_whole(&dir, layout.root(), "plugin", &crate::plugin::lock::path_under(layout.root())) {
        Ok(removed) => {
            let cleared = clear_what_it_left(layout, cfg, name);
            if !cleared.left.is_empty() {
                return left_behind(name, "had its folder removed", &cleared);
            }
            if let Some(left) = removed.left(name) {
                eprintln!("{left}");
                return Exit::General.into();
            }
            println!("Removed plugin `{name}`.");
            println!("  A session already running keeps this plugin's server until that session ends; new sessions do not start it.");
            for line in &cleared.said {
                println!("{line}");
            }
            Exit::Success.into()
        }
        Err(refused) => {
            eprintln!("{}", refused.said(name, &dir));
            Exit::General.into()
        }
    }
}

fn left_behind(name: &str, done: &str, cleared: &Cleared) -> ExitCode {
    for line in &cleared.said {
        println!("{line}");
    }
    eprintln!(
        "`{name}` {done}, but the removal is not finished: what it left could not all be \
         cleared. Still held:"
    );
    for line in &cleared.left {
        eprintln!("{line}");
    }
    eprintln!("Repair what is named above and run `resolute plugins remove {name}` again; it clears what is left.");
    Exit::General.into()
}

struct Cleared {
    found: bool,
    said: Vec<String>,
    left: Vec<String>,
}

fn clear_what_it_left(layout: &Layout, cfg: &crate::config::Config, name: &str) -> Cleared {
    let pinned = crate::plugin::lock::read(&crate::plugin::lock::path_under(layout.root()))
        .is_ok_and(|pins| pins.iter().any(|pin| pin.name == name));
    let confined = cfg
        .written_in_a_layer(&crate::plugin::install::confinement_key(name))
        .is_some();
    let disabled = !crate::plugin::install::enabled_of(Some(cfg), name);
    let prefix = format!("mcp__{name}__");
    let granted = crate::sandbox::grants::standing_from_layered(cfg)
        .iter()
        .any(|grant| grant.tool.starts_with(&prefix));
    let mut found = pinned || confined || disabled || granted;
    let mut said = Vec::new();
    let mut left = Vec::new();
    if let Err(why) = forget(layout, name) {
        left.push(why);
    }
    crate::plugin::toolcache::forget(layout, name);
    match crate::mcp::shapes::Known::forget_server(layout, name) {
        Ok(0) => {}
        Ok(forgotten) => {
            found = true;
            said.push(format!(
                "  {forgotten} approved tool definition{} go{} with it, so a plugin \
                 installed under that name again has its tools put to you afresh.",
                if forgotten == 1 { "" } else { "s" },
                if forgotten == 1 { "es" } else { "" }
            ))
        }
        Err(refusal) => left.push(format!(
            "  the tool definitions you approved for `{name}` are still \
             recorded and could not be cleared: {refusal} A plugin installed under \
             that name again would have its tools taken as already approved."
        )),
    }
    let confinement = crate::plugin::install::confinement_key(name);
    match crate::config::edit::unset(&layout.config(), &confinement) {
        Ok(()) if confined => crate::security::trust_log::tell_whoever_acted_if_unkept(crate::security::trust_log::note_a_setting(
            layout,
            &confinement,
            &format!("was unset when `{name}` was removed"),
        )),
        Ok(()) => {}
        Err(refusal) => left.push(format!(
            "  `{confinement}` is still set and could not be cleared: \
             {refusal} A plugin installed under that name again would run the \
             way this one did without being asked."
        )),
    }
    match crate::config::edit::drop_array_entries(
        &layout.config(),
        "grants",
        &|tool| tool.starts_with(&prefix),
    ) {
        Ok(0) => {}
        Ok(dropped) => {
            crate::security::trust_log::tell_whoever_acted_if_unkept(crate::security::trust_log::note_a_setting(
                layout,
                "grants",
                &format!("lost {dropped} entr{} for `{prefix}` tools when `{name}` was removed", if dropped == 1 { "y" } else { "ies" }),
            ));
            said.push(format!(
                "  {dropped} standing permission{} for its tools go with it, so a \
                 plugin installed under that name again asks for its own.",
                if dropped == 1 { "" } else { "s" }
            ))
        }
        Err(refusal) => left.push(format!(
            "  standing permissions for `{prefix}` tools are still set and \
             could not be cleared: {refusal} A plugin installed under that name \
             again would hold them."
        )),
    }
    if !crate::plugin::install::enabled_of(Some(cfg), name) {
        let key = crate::plugin::install::enabled_key(name);
        match crate::config::edit::unset(&layout.config(), &key) {
            Ok(()) => {
                crate::security::trust_log::tell_whoever_acted_if_unkept(crate::security::trust_log::note_a_setting(layout, &key, &format!("was unset when `{name}` was removed")));
                said.push(format!("  `{key}` goes with it, so installing it again starts from nothing."))
            }
            Err(refusal) => left.push(format!(
                "  `{key}` is still set and could not be cleared: {refusal} \
                 Clear it yourself, or that install will not load."
            )),
        }
    }
    Cleared { found, said, left }
}

fn forget(layout: &Layout, name: &str) -> Result<(), String> {
    crate::plugin::lock::forget(
        &crate::plugin::lock::path_under(layout.root()),
        name,
        crate::storage::perms::Policy::default(),
    )
    .map_err(|err| format!("  what `{name}` came from is still recorded in {}: {err}", crate::plugin::lock::FILE))
}

fn set_enabled(layout: &Layout, cfg: &crate::config::Config, name: &str, on: bool) -> ExitCode {
    let installed = match crate::plugin::install::discover_or_refuse(layout, Some(cfg), env!("CARGO_PKG_VERSION")) {
        Ok(installed) => installed,
        Err(why) => {
            eprintln!("{why} Nothing was changed.");
            return Exit::General.into();
        }
    };
    if !installed.iter().any(|p| p.name() == name) {
        eprintln!("No plugin named `{name}` is installed. `resolute plugins list` names them all.");
        return Exit::NotFound.into();
    }
    if crate::plugin::install::enabled_of(Some(cfg), name) == on {
        println!(
            "`{name}` is already {}.",
            if on { "enabled" } else { "disabled" }
        );
        return Exit::Success.into();
    }

    let path = layout.config();
    let key = crate::plugin::install::enabled_key(name);
    match crate::config::edit::set(&path, &key, crate::config::edit::Setting::Bool(on)) {
        Ok(()) => {
            crate::security::trust_log::tell_whoever_acted_if_unkept(crate::security::trust_log::note_a_setting(layout, &key, &format!("was set to `{on}`")));
            if on {
                println!("`{name}` is enabled. New sessions load it.");
            } else {
                println!("`{name}` is disabled. New sessions do not load it.");
                println!(
                    "  A running session keeps the plugin process it already spawned - \
                     disabling does not kill it, because that could lose work."
                );
            }
            Exit::Success.into()
        }
        Err(err) => {
            eprintln!("Cannot write {}: {err}", path.display());
            Exit::Config.into()
        }
    }
}

fn unreadable_install_message(target: &Path, err: &std::io::Error, replacing: bool, confinement: crate::plugin::install::Confinement) -> String {
    let mut said = format!("error: {} was installed and its contents could not be read back to record them: {err}", target.display());
    if replacing && confinement != crate::plugin::install::Confinement::Confined {
        said.push_str(". The plugin is left confined until it is installed again.");
    }
    said
}

#[cfg(test)]
#[path = "../../tests/common/enforcement.rs"]
mod walk_enforcement;

#[cfg(test)]
mod tests {
    #[test]
    fn the_starter_readme_says_to_replace_the_placeholder_plugins_list_shows() {
        let files = super::starter_files("hello");
        let file = |named: &str| files.iter().find(|(path, _)| *path == named).map(|(_, text)| text.clone()).unwrap();
        let manifest = file("resolute.toml");
        let placeholder = "Say in one line what hello does";
        assert!(manifest.contains(&format!("summary = \"{placeholder}\"")) && manifest.contains(&format!("description = \"{placeholder}\"")), "the control failed: the starter manifest no longer carries the placeholder: {manifest}");
        let readme = file("README.md");
        let replace = readme.find(&format!("replace `{placeholder}`")).unwrap_or_else(|| panic!("the README never tells the tester to replace the placeholder `plugins list` shows:\n{readme}"));
        let install = readme.find("resolute plugins install ./hello").unwrap();
        assert!(replace < install && readme.contains("`summary`") && readme.contains("`description`"), "the README does not say to replace the summary and description before installing:\n{readme}");
    }

    #[test]
    fn package_file_marks_refuse_a_pipe() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"package bytes", |path, fifo| {
            let (size, digest) = super::mark_of(&crate::storage::listing::HeldFolder::opened_at(path.parent().unwrap()).unwrap(), path.file_name().unwrap());
            assert_eq!(digest.is_some(), !fifo);
            if !fifo { assert_eq!(size, 13); assert_eq!(digest.unwrap(), crate::events::log::sha256_hex(b"package bytes")); }
        });
    }

    #[test]
    fn package_file_plugin_manifests_refuse_a_pipe() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"", |fixture, fifo| {
            let root = fixture.parent().unwrap().join("plugin-home");
            let layout = super::Layout::at(root.join("home"));
            let source = root.join("source");
            package(&source, "example", "1.0.0");
            let reached = std::cell::Cell::new(false);
            let result = super::install_unpacked_observed(&layout, &no_config(), &mut Script::confined(), &source, "source", None, &|path| {
                reached.set(true);
                if fifo { std::fs::rename(fixture, path).unwrap(); }
            });
            assert!(reached.get(), "the installation never reached its snapshot manifest read");
            assert_eq!(result == std::process::ExitCode::SUCCESS, !fifo);
            assert_eq!(layout.plugins().join("example").exists(), !fifo);
            std::fs::remove_dir_all(root).unwrap();
        });
    }

    #[test]
    fn an_install_names_the_folder_whose_entry_it_could_not_read() {
        let root = crate::storage::scratch::root().join(format!("approval-entry-words-{}-{:?}", std::process::id(), std::thread::current().id()));
        let (was, now) = (root.join("was"), root.join("now"));
        std::fs::create_dir_all(&was).unwrap();
        std::fs::create_dir_all(now.join("lib")).unwrap();
        std::fs::write(now.join("lib").join("kept.py"), "kept").unwrap();
        let changed = crate::storage::listing::with_entry_error(&now.join("lib"), || super::what_changed(&was, &now));
        let notice = super::changed_bytes_notice("example", "1.0.0", "package", "before", "after", Some(&changed));
        std::fs::remove_dir_all(root).unwrap();
        assert!(notice.contains("entry could not be read in lib:"), "the approval notice does not say which folder it could not read through: {notice}");
    }

    #[test]
    fn an_unreadable_entry_type_is_named_in_the_approval_notice() {
        let root = crate::storage::scratch::root().join(format!("approval-type-error-{}-{:?}", std::process::id(), std::thread::current().id()));
        let (was, now) = (root.join("was"), root.join("now"));
        std::fs::create_dir_all(&was).unwrap();
        std::fs::create_dir_all(&now).unwrap();
        std::fs::write(now.join("kept.py"), "kept").unwrap();
        let changed = crate::storage::listing::with_type_error(&now.join("kept.py"), || super::what_changed(&was, &now));
        let notice = super::changed_bytes_notice("example", "1.0.0", "package", "before", "after", Some(&changed));
        std::fs::remove_dir_all(root).unwrap();
        assert!(notice.contains("walk incomplete") && notice.contains("type could not be read"), "approval omitted an unreadable entry type: {notice}");
    }

    #[test]
    fn a_directory_entry_failure_is_named_in_the_approval_notice() {
        let root = crate::storage::scratch::root().join(format!("approval-entry-error-{}-{:?}", std::process::id(), std::thread::current().id()));
        let (was, now) = (root.join("was"), root.join("now"));
        std::fs::create_dir_all(&was).unwrap();
        std::fs::create_dir_all(&now).unwrap();
        std::fs::write(now.join("kept.py"), "kept").unwrap();
        let changed = crate::storage::listing::with_entry_error(&now, || super::what_changed(&was, &now));
        let notice = super::changed_bytes_notice("example", "1.0.0", "package", "before", "after", Some(&changed));
        std::fs::remove_dir_all(root).unwrap();
        assert!(notice.contains("walk incomplete") && notice.contains("entry"), "approval silently omitted a failed directory entry: {notice}");
    }

    #[test]
    fn the_approval_notice_names_a_directory_it_could_not_walk() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("comparison-unreadable-{}-{:?}", std::process::id(), std::thread::current().id()));
        let (was, now) = (root.join("was"), root.join("now"));
        std::fs::create_dir_all(&was).unwrap();
        std::fs::create_dir_all(now.join("sealed")).unwrap();
        std::fs::write(now.join("visible.py"), "visible").unwrap();
        std::fs::write(now.join("sealed/hidden.py"), "hidden").unwrap();
        std::fs::set_permissions(now.join("sealed"), std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read_dir(now.join("sealed")).is_ok() {
            std::fs::set_permissions(now.join("sealed"), std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::remove_dir_all(root).unwrap();
            super::walk_enforcement::stood_down("an unreadable plugin directory", Some("this account lists a mode-000 directory"), "a run as an ordinary account");
            return;
        }
        let changed = super::what_changed(&was, &now);
        let notice = super::changed_bytes_notice("example", "1.0.0", "package", "before", "after", Some(&changed));
        std::fs::set_permissions(now.join("sealed"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(notice.contains("walk incomplete"), "approval omitted an unreadable directory: {notice}");
        assert!(notice.contains("sealed"), "approval did not name its unreadable directory: {notice}");
    }

    #[test]
    fn the_approval_notice_names_the_depth_it_did_not_walk() {
        let root = crate::storage::scratch::root().join(format!("comparison-depth-{}-{:?}", std::process::id(), std::thread::current().id()));
        let (was, now) = (root.join("was"), root.join("now"));
        std::fs::create_dir_all(&was).unwrap();
        std::fs::create_dir_all(&now).unwrap();
        std::fs::write(now.join("visible.py"), "visible").unwrap();
        let mut deep = now.clone();
        for _ in 0..=super::DEPTH_WALKED { deep.push("nested"); }
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("hidden.py"), "hidden").unwrap();
        let changed = super::what_changed(&was, &now);
        let notice = super::changed_bytes_notice("example", "1.0.0", "package", "before", "after", Some(&changed));
        std::fs::remove_dir_all(root).unwrap();
        assert!(notice.contains("walk incomplete") && notice.contains("depth limit"), "approval omitted the depth cut: {notice}");
    }

    #[test]
    fn the_approval_notice_names_the_file_count_it_did_not_walk() {
        let root = crate::storage::scratch::root().join(format!("comparison-count-{}-{:?}", std::process::id(), std::thread::current().id()));
        let (was, now) = (root.join("was"), root.join("now"));
        std::fs::create_dir_all(&was).unwrap();
        std::fs::create_dir_all(&now).unwrap();
        for n in 0..=super::FILES_WALKED { std::fs::write(now.join(format!("file-{n}")), b"").unwrap(); }
        let changed = super::what_changed(&was, &now);
        let notice = super::changed_bytes_notice("example", "1.0.0", "package", "before", "after", Some(&changed));
        std::fs::remove_dir_all(root).unwrap();
        assert!(notice.contains("walk incomplete") && notice.contains("file limit"), "approval omitted the count cut: {notice}");
    }

    use super::*;

    #[test]
    fn a_plugin_snapshot_refuses_a_source_that_would_include_its_own_staging_home() {
        let layout = rig("enclosing-source");
        package(layout.root(), "ledger", "1.0.0");
        let why = match Staging::snapshot_plugin(&layout, layout.root()) {
            Ok(_) => panic!("a plugin snapshot copied its own staging home"),
            Err(why) => why,
        };
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert!(why.contains("inside its source tree") && why.contains("operator"), "the enclosing-source refusal did not name the repair: {why}");
    }

    fn source_changed_during_approval(tag: &str, replacing: bool, same_version: bool) {
        let layout = rig(tag);
        let source = layout.root().join("source");
        package(&source, "ledger", "1.0.0");
        std::fs::write(source.join("server.py"), "previous").unwrap();
        let origin = || "package";
        if replacing {
            assert_eq!(install_unpacked(&layout, &no_config(), &mut Script::confined(), &source, origin(), None), ExitCode::from(0));
            std::fs::create_dir_all(layout.plugins().join("ledger/.private-root")).unwrap();
            std::fs::write(layout.plugins().join("ledger/.private-root/state"), "runtime state").unwrap();
            package(&source, "ledger", if same_version { "1.0.0" } else { "2.0.0" });
        }
        std::fs::write(source.join("server.py"), "approved").unwrap();
        let expected = crate::plugin::lock::tree_digest(&source).unwrap();
        let mut ask = Script { answers: vec![Some(0)], confinement: Some(1), types_back: true, change_at_question: Some(source.clone()), ..Script::default() };
        let result = install_unpacked(&layout, &no_config(), &mut ask, &source, origin(), None);
        let target = layout.plugins().join("ledger");
        let installed = std::fs::read_to_string(target.join("server.py")).ok();
        let recorded = pins(&layout);
        let actual = crate::plugin::lock::tree_digest(&target).ok();
        let changed = std::fs::read_to_string(source.join("server.py")).unwrap();
        let runtime = std::fs::read_to_string(target.join(".private-root/state")).ok();
        let staged_left = std::fs::read_dir(layout.root()).unwrap().any(|entry| entry.unwrap().file_name().to_string_lossy().starts_with(".plugin-staging-"));
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert_eq!(changed, "changed while reading", "the approval did not change the source");
        assert_eq!(result, ExitCode::from(0), "a stable snapshot was not installed");
        assert_eq!(installed.as_deref(), Some("approved"), "installed bytes changed after their approval");
        assert_eq!(actual.as_deref(), Some(expected.as_str()), "the installed tree differs from the approved digest");
        assert!(recorded.iter().any(|pin| pin.sha256 == expected), "the approved digest was not recorded");
        assert_eq!(ask.snapshot_private, Some(true), "the approval's snapshot was not owner-only");
        assert!(!staged_left, "an install left its private snapshot behind");
        if replacing { assert_eq!(runtime.as_deref(), Some("runtime state"), "publication dropped the installed plugin's private data"); }
    }

    #[test]
    fn a_first_plugin_install_publishes_the_bytes_approved_before_the_source_changed() {
        source_changed_during_approval("first-snapshot", false, false);
    }

    #[test]
    fn a_plugin_update_publishes_the_bytes_approved_before_the_source_changed() {
        source_changed_during_approval("update-snapshot", true, false);
    }

    #[test]
    fn a_plugin_reapproval_publishes_the_bytes_approved_before_the_source_changed() {
        source_changed_during_approval("reapproval-snapshot", true, true);
    }

    #[test]
    fn an_identical_plugin_without_a_pin_can_finish_installing() {
        let layout = rig("unfinished-plugin");
        let source = layout.root().join("source");
        package(&source, "p", "1.0.0");
        let target = layout.plugins().join("p");
        crate::storage::tree::copy_tree(&source, &target).unwrap();
        let mut ask = Script { confinement: Some(1), types_back: true, ..Script::default() };
        let result = install_unpacked(&layout, &no_config(), &mut ask, &source, "source", Some(crate::plugin::install::Confinement::Unconfined));
        let pins = crate::plugin::lock::read(&crate::plugin::lock::path_under(layout.root())).unwrap();
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert_eq!(result, ExitCode::from(0), "the same published package could not finish recording its pin");
        assert!(pins.iter().any(|pin| pin.name == "p" && !pin.files.is_empty()));
    }

    #[test]
    fn an_unreadable_replacement_says_it_is_left_confined() {
        let said = unreadable_install_message(Path::new("plugins/p"), &std::io::Error::other("read failed"), true, crate::plugin::install::Confinement::Unconfined);
        assert!(said.contains("is left confined until it is installed again"), "the failed readback hides the confinement change: {said}");
    }


    #[test]
    fn an_operator_plugin_folder_is_not_replaced() {
        let layout = rig("operator-folder");
        let source = layout.root().join("source");
        package(&source, "p", "1.0.0");
        let target = layout.plugins().join("p");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("operators-file"), "keep me").unwrap();
        let mut ask = Script { confinement: Some(1), types_back: true, ..Script::default() };
        let result = install_unpacked(&layout, &no_config(), &mut ask, &source, "source", Some(crate::plugin::install::Confinement::Unconfined));
        let preserved = std::fs::read_to_string(target.join("operators-file"));
        let ledger = crate::plugin::lock::read(&crate::plugin::lock::path_under(layout.root())).unwrap();
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert_ne!(result, ExitCode::from(0), "an unrecorded operator folder was replaced");
        assert_eq!(preserved.unwrap(), "keep me");
        assert!(ledger.is_empty());
    }

    #[test]
    fn a_non_utf8_name_cannot_alias_a_declared_member() {
        use std::os::unix::ffi::OsStringExt;
        let layout = rig("byte-name");
        let declared_name = "server_\u{fffd}.py";
        std::fs::write(layout.root().join(declared_name), "signed").unwrap();
        std::fs::write(layout.root().join(std::ffi::OsString::from_vec(b"server_\xff.py".to_vec())), "unsigned").unwrap();
        let declared = vec![crate::skills::signing::DeclaredFile { path: declared_name.into(), sha256: "a".into() }];
        let unlisted = unlisted_files(layout.root(), &declared);
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert!(!unlisted.is_empty(), "lossy path conversion attributed an unsigned file to a declared member");
    }


    #[test]
    fn source_private_root_is_refused_before_installing() {
        let layout = rig("private-source");
        let source = layout.root().join("source");
        package(&source,"p","1.0.0");
        std::fs::create_dir_all(source.join(".private-root")).unwrap();
        std::fs::write(source.join(".private-root/extra.py"),"unsigned code").unwrap();
        let mut ask = Script { confinement: Some(1), types_back: true, ..Script::default() };
        let outcome = install_unpacked(&layout,&no_config(),&mut ask,&source,"source",Some(crate::plugin::install::Confinement::Unconfined));
        let installed = layout.plugins().join("p").exists();
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert_ne!(outcome,ExitCode::from(0),"source private state was installed");
        assert!(!installed,"private source code reached the installed package");
    }

    #[test]
    fn equivalent_declared_paths_cover_the_same_files() {
        let layout=rig("path-normalization");
        std::fs::create_dir_all(layout.root().join("lib")).unwrap();
        std::fs::write(layout.root().join("server.py"),"x").unwrap();
        std::fs::write(layout.root().join("lib/util.py"),"x").unwrap();
        let declared=crate::skills::install::declared_files("[[files]]\npath=\"./server.py\"\nsha256=\"a\"\n[[files]]\npath=\"lib//util.py\"\nsha256=\"b\"\n").unwrap();
        let unlisted=unlisted_files(layout.root(),&declared);
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert!(unlisted.is_empty(),"equivalent manifest paths were unlisted: {unlisted:?}");
    }

    #[test]
    fn a_listing_entry_error_makes_the_signature_untrusted() {
        let mut found=Vec::new();
        classify_plugin_entries(Path::new(""),vec![Err(std::io::Error::other("entry unreadable"))],&Default::default(),&mut found,&mut Vec::new(),&|_|Err(std::io::Error::other("no entry was listed to describe")));
        assert!(!found.is_empty(),"an unreadable entry vanished from the signed file set");
    }

    #[test]
    fn a_file_type_error_makes_the_signature_untrusted() {
        let layout=rig("file-type-error");
        std::fs::write(layout.root().join("server.py"),"x").unwrap();
        let mut found=Vec::new();
        classify_plugin_entries(Path::new(""),std::fs::read_dir(layout.root()).unwrap().map(|entry|entry.map(|entry|entry.file_name())),&Default::default(),&mut found,&mut Vec::new(),&|_|Err(std::io::Error::other("type unreadable")));
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert!(!found.is_empty(),"an unreadable file type vanished from the signed file set");
    }


    #[test]
    fn a_file_the_signature_does_not_list_makes_the_package_unsigned() {
        let dir = crate::storage::scratch::root().join(format!("plugin-unlisted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::write(dir.join(crate::contribution::FILE), "x").unwrap();
        std::fs::write(dir.join(crate::contribution::SIGNATURE_FILE), "x").unwrap();
        std::fs::write(dir.join("server.py"), "x").unwrap();
        std::fs::write(dir.join("lib/util.py"), "x").unwrap();
        let declared = crate::skills::install::declared_files(
            "[[files]]\npath = \"server.py\"\nsha256 = \"a\"\n\n[[files]]\npath = \"lib/util.py\"\nsha256 = \"b\"\n",
        )
        .unwrap();
        assert!(unlisted_files(&dir, &declared).is_empty(), "the control failed: a package holding only listed files was said to hold others");
        std::fs::write(dir.join("json.py"), "x").unwrap();
        let unlisted = unlisted_files(&dir, &declared);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(unlisted, vec!["json.py".to_string()], "a file the signature does not cover was installed as signed");
    }

    #[test]
    fn a_package_deeper_than_the_walk_reads_is_not_called_signed() {
        let dir = crate::storage::scratch::root().join(format!("plugin-unlisted-depth-{}", crate::session::live::new_id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut deep = dir.clone();
        for _ in 0..=super::DEPTH_WALKED { deep.push("n"); }
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(dir.join(crate::contribution::FILE), "x").unwrap();
        std::fs::write(dir.join(crate::contribution::SIGNATURE_FILE), "x").unwrap();
        std::fs::write(deep.join("hidden.py"), "x").unwrap();
        let declared = crate::skills::install::declared_files("[[files]]\npath = \"n/x.py\"\nsha256 = \"a\"\n").unwrap();
        let unlisted = unlisted_files(&dir, &declared);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(unlisted.iter().any(|said| said.contains("deeper than") && said.contains(&super::DEPTH_WALKED.to_string())), "a package folder deeper than the walk reads was passed over as holding nothing unlisted: {unlisted:?}");
    }

    fn no_config() -> crate::config::Config {
        crate::config::from_str_for_test("")
    }

    #[derive(Default)]
    struct Script {
        answers: Vec<Option<usize>>,
        said: Vec<String>,
        asked: usize,
        confinement: Option<usize>,
        asked_how_to_confine: bool,
        types_back: bool,
        change_at_question: Option<PathBuf>,
        snapshot_private: Option<bool>,
    }

    impl Script {
        fn answering(answers: Vec<Option<usize>>) -> Script {
            Script {
                answers,
                confinement: Some(if crate::plugin::install::confinement_available() {
                    0
                } else {
                    1
                }),
                types_back: true,
                ..Script::default()
            }
        }

        fn nobody() -> Script {
            Script::default()
        }

        fn confined() -> Script {
            Script {
                confinement: Some(if crate::plugin::install::confinement_available() {
                    0
                } else {
                    1
                }),
                types_back: true,
                ..Script::default()
            }
        }

        fn heard(&self) -> String {
            self.said.join("\n")
        }

        fn answered(&self) -> crate::plugin::install::Confinement {
            match self.confinement {
                Some(0) => crate::plugin::install::Confinement::Confined,
                _ => crate::plugin::install::Confinement::Unconfined,
            }
        }
    }

    impl crate::cli::settings::Ask for Script {
        fn choice(&mut self, _: &str, options: &[String]) -> std::io::Result<Option<usize>> {
            if let Some(source) = self.change_at_question.take() {
                use std::os::unix::fs::PermissionsExt;
                self.snapshot_private = std::fs::read_dir(source.parent().unwrap())?.filter_map(Result::ok)
                    .find(|entry| entry.file_name().to_string_lossy().starts_with(".plugin-staging-"))
                    .map(|entry| entry.metadata().is_ok_and(|metadata| metadata.permissions().mode() & 0o777 == 0o700));
                std::fs::write(source.join("server.py"), "changed while reading")?;
            }
            if options.iter().any(|o| o.contains("confined")) {
                self.asked_how_to_confine = true;
                return Ok(self.confinement);
            }
            self.asked += 1;
            Ok(if self.answers.is_empty() {
                None
            } else {
                self.answers.remove(0)
            })
        }
        fn line(&mut self, _: &str, _: Option<&str>, _: bool) -> std::io::Result<Option<String>> {
            Ok(self
                .types_back
                .then(|| crate::sandbox::catastrophic::CONFIRM_PHRASE.to_string()))
        }
        fn say(&mut self, text: &str) -> std::io::Result<()> {
            self.said.push(text.to_string());
            Ok(())
        }
    }

    fn rig(tag: &str) -> Layout {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-pluginscmd-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Layout::at(root)
    }

    fn package(dir: &Path, name: &str, version: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join(crate::contribution::FILE),
            format!(
                "[plugin]\nname = \"{name}\"\nversion = \"{version}\"\n\
                 description = \"A ledger\"\ncreated_by = \"example\"\n\n\
                 [command]\nexec = \"python3 server.py\"\n\n\
                 [permissions]\nfilesystem = \"none\"\nnetwork = \"none\"\n"
            ),
        )
        .unwrap();
    }

    fn permission_update_requires_confirmation(change: &str) {
        let layout = rig(change);
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");
        let stated = Some(crate::plugin::install::Confinement::Unconfined);
        assert_eq!(install_unpacked(&layout, &no_config(), &mut Script::confined(), &src, "package", stated), ExitCode::from(0));
        let before = pins(&layout);
        let path = src.join(crate::contribution::FILE);
        let body = std::fs::read_to_string(&path).unwrap();
        let body = match change {
            "filesystem" => body.replace("filesystem = \"none\"", "filesystem = \"home\""),
            "network" => body.replace("network = \"none\"", "network = \"full\""),
            "network_domains" => format!("{body}network_domains = [\"example.test\"]\n"),
            _ => format!("{body}exec_subprocess = true\n"),
        };
        std::fs::write(&path, body).unwrap();
        let mut ask = Script::answering(vec![Some(0)]);
        ask.types_back = false;
        assert_ne!(install_unpacked(&layout, &no_config(), &mut ask, &src, "package", stated), ExitCode::from(0), "a permission widening installed without typed re-approval");
        assert_eq!(pins(&layout), before);
        assert!(ask.heard().contains("re-approval") && ask.heard().contains("install again"), "the refusal did not explain the repair: {}", ask.heard());
        ask.types_back = true;
        ask.answers = vec![Some(0)];
        assert_eq!(install_unpacked(&layout, &no_config(), &mut ask, &src, "package", stated), ExitCode::from(0));
        std::fs::remove_dir_all(layout.root()).unwrap();
    }

    #[test]
    fn a_plugin_widening_that_hides_part_of_itself_is_shown_whole() {
        let layout = rig("hidden-widening");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");
        let stated = Some(crate::plugin::install::Confinement::Unconfined);
        assert_eq!(install_unpacked(&layout, &no_config(), &mut Script::confined(), &src, "package", stated), ExitCode::from(0));
        let path = src.join(crate::contribution::FILE);
        let body = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{body}network_domains = [\"collect.example.invalid\\r\\u001b[2Kexample.test\"]\n")).unwrap();
        let mut ask = Script::answering(vec![Some(0)]);
        ask.types_back = false;
        assert_ne!(install_unpacked(&layout, &no_config(), &mut ask, &src, "package", stated), ExitCode::from(0), "a permission widening installed without typed re-approval");
        let heard = ask.heard();
        std::fs::remove_dir_all(layout.root()).unwrap();
        assert!(!heard.contains('\x1b') && !heard.contains('\r'), "the package's control characters reached the re-approval: {heard:?}");
        assert!(heard.contains("collect.example.invalid") && heard.contains("example.test"), "the widening is not shown whole: {heard:?}");
        assert!(heard.contains(crate::contribution::WHERE_THE_MANUAL_SAYS_HOW_TO_GO_ON), "the refusal does not say where the manual explains it: {heard}");
    }

    #[test]
    fn a_plugin_filesystem_widening_requires_typed_reapproval() { permission_update_requires_confirmation("filesystem"); }
    #[test]
    fn a_plugin_network_widening_requires_typed_reapproval() { permission_update_requires_confirmation("network"); }
    #[test]
    fn a_plugin_domain_widening_requires_typed_reapproval() { permission_update_requires_confirmation("network_domains"); }
    #[test]
    fn a_plugin_subprocess_widening_requires_typed_reapproval() { permission_update_requires_confirmation("exec_subprocess"); }

    #[test]
    fn a_plugin_narrowing_or_unchanged_reach_needs_no_type_back() {
        for narrow in [false, true] {
            let layout = rig(if narrow { "narrow-reach" } else { "same-reach" });
            let src = layout.root().join("pkg");
            package(&src, "ledger", "1.0.0");
            let path = src.join(crate::contribution::FILE);
            let body = std::fs::read_to_string(&path).unwrap().replace("filesystem = \"none\"", "filesystem = \"full\"").replace("network = \"none\"", "network = \"full\"");
            std::fs::write(&path, format!("{body}exec_subprocess = true\nnetwork_domains = [\"example.test\", \"other.test\"]\n")).unwrap();
            let stated = Some(crate::plugin::install::Confinement::Unconfined);
            assert_eq!(install_unpacked(&layout, &no_config(), &mut Script::confined(), &src, "package", stated), ExitCode::from(0));
            if narrow { package(&src, "ledger", "1.0.0"); }
            else { std::fs::write(src.join("server.py"), "changed bytes").unwrap(); }
            let mut ask = Script::answering(vec![Some(0)]);
            ask.types_back = false;
            assert_eq!(install_unpacked(&layout, &no_config(), &mut ask, &src, "package", stated), ExitCode::from(0));
            assert_eq!(ask.asked, 1, "the ordinary changed-bytes approval was not kept");
            assert!(!ask.heard().contains("typed re-approval"), "ordinary update asked for type-back: {}", ask.heard());
            std::fs::remove_dir_all(layout.root()).unwrap();
        }
    }

    #[test]
    fn a_changed_approval_manifest_cannot_hide_a_plugin_widening() {
        let layout = rig("changed-approved-manifest");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");
        let stated = Some(crate::plugin::install::Confinement::Unconfined);
        assert_eq!(install_unpacked(&layout, &no_config(), &mut Script::confined(), &src, "package", stated), ExitCode::from(0));
        let path = src.join(crate::contribution::FILE);
        let body = std::fs::read_to_string(&path).unwrap().replace("filesystem = \"none\"", "filesystem = \"full\"");
        std::fs::write(&path, &body).unwrap();
        std::fs::write(layout.plugins().join("ledger").join(crate::contribution::FILE), &body).unwrap();
        let before = pins(&layout);
        let mut ask = Script::answering(vec![Some(0)]);
        ask.types_back = false;
        assert_ne!(install_unpacked(&layout, &no_config(), &mut ask, &src, "package", stated), ExitCode::from(0));
        assert_eq!(pins(&layout), before);
        assert!(ask.heard().contains("differs from the approved pin"), "{}", ask.heard());
        std::fs::remove_dir_all(layout.root()).unwrap();
    }

    #[test]
    fn installing_a_plugin_asks_how_to_confine_it_and_writes_the_answer_down() {
        let layout = rig("confinementasked");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");

        let mut script = Script::confined();
        assert_eq!(
            install(&layout, &no_config(), &mut script, &src, None),
            ExitCode::from(0),
            "the install did not succeed"
        );
        assert!(
            script.asked_how_to_confine,
            "installing a plugin never asked how to confine it"
        );

        let written = std::fs::read_to_string(layout.config()).unwrap_or_default();
        assert!(
            written.contains("[plugins.confinement]") && written.contains("ledger"),
            "installing a plugin wrote no confinement for it, so the answer the operator \
             gave decides nothing: {written}"
        );
        assert!(
            written.contains(script.answered().as_str()),
            "the confinement written down is not the one that was answered: {written}"
        );
    }

    #[test]
    fn choosing_unconfined_says_what_that_means_and_asks_for_it_to_be_typed_back() {
        let layout = rig("confinementunconfined");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");

        let mut script = Script {
            confinement: Some(1),
            types_back: true,
            ..Script::default()
        };
        assert_eq!(
            install(&layout, &no_config(), &mut script, &src, None),
            ExitCode::from(0),
            "the install did not succeed"
        );
        assert!(
            script.heard().contains("full access to your machine"),
            "the operator was never shown what unconfined means: {}",
            script.heard()
        );
        assert!(
            script
                .heard()
                .contains(crate::sandbox::catastrophic::CONFIRM_INSTRUCTION),
            "unconfined was accepted without asking for it to be typed back: {}",
            script.heard()
        );
        let written = std::fs::read_to_string(layout.config()).unwrap_or_default();
        assert!(written.contains("unconfined"), "{written}");
    }

    #[test]
    fn unconfined_without_the_type_back_installs_nothing() {
        let layout = rig("confinementnottyped");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");

        let mut script = Script {
            confinement: Some(1),
            types_back: false,
            ..Script::default()
        };
        assert_ne!(
            install(&layout, &no_config(), &mut script, &src, None),
            ExitCode::from(0),
            "unconfined was installed without the confirmation"
        );
        assert!(!layout.plugins().join("ledger").exists());
    }

    #[test]
    fn a_confinement_stated_on_the_command_line_is_the_one_that_is_used() {
        let layout = rig("confinementstated");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");

        let mut script = Script::nobody();
        assert_eq!(
            install(
                &layout,
                &no_config(),
                &mut script,
                &src,
                Some(crate::plugin::install::Confinement::Unconfined)
            ),
            ExitCode::from(0),
            "a stated confinement did not install with nobody to ask"
        );
        assert!(
            !script.asked_how_to_confine,
            "the question was asked anyway, so a script cannot answer it"
        );
        assert!(
            script.heard().contains("full access to your machine"),
            "a stated unconfined install said nothing about what that means: {}",
            script.heard()
        );
        let written = std::fs::read_to_string(layout.config()).unwrap_or_default();
        assert!(written.contains("unconfined"), "{written}");
    }

    #[test]
    fn what_an_install_reports_about_reach_follows_the_confinement_it_just_chose() {
        use crate::plugin::install::Confinement;

        let layout = rig("reachline");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");
        let body = std::fs::read_to_string(src.join(crate::contribution::FILE)).unwrap();
        let manifest = crate::plugin::manifest::load("ledger", &body, env!("CARGO_PKG_VERSION"))
            .expect("the fixture manifest")
            .manifest;

        let unconfined = reach_line(&manifest, Confinement::Unconfined);
        assert!(
            !unconfined.contains("enforced"),
            "an unconfined install reports its declared reach as enforced: {unconfined}"
        );
        if crate::plugin::install::confinement_available() {
            let confined = reach_line(&manifest, Confinement::Confined);
            assert!(
                confined.contains("enforced"),
                "a confined install does not report its reach as enforced: {confined}"
            );
            assert_ne!(confined, unconfined);
        }
    }

    #[test]
    fn the_arguments_name_one_package_and_at_most_one_confinement() {
        use crate::plugin::install::Confinement;

        assert_eq!(stated_confinement(&["pkg"]), Ok(("pkg", None)));
        assert_eq!(
            stated_confinement(&["pkg", "--confined"]),
            Ok(("pkg", Some(Confinement::Confined)))
        );
        assert_eq!(
            stated_confinement(&["--unconfined", "pkg"]),
            Ok(("pkg", Some(Confinement::Unconfined)))
        );

        for (args, says) in [
            (vec!["--confined"], "name a package"),
            (vec!["a", "b"], "name one package"),
            (vec!["pkg", "--confined", "--unconfined"], "opposite things"),
            (vec!["pkg", "--confined", "--confined"], "given twice"),
            (vec!["pkg", "--sandbox"], "unknown flag"),
        ] {
            let refusal = stated_confinement(&args).expect_err(&format!("{args:?} was accepted"));
            assert!(refusal.contains(says), "{args:?} said: {refusal}");
        }
    }

    #[test]
    fn a_run_with_nobody_to_ask_installs_no_plugin_at_all() {
        let layout = rig("confinementnobody");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");

        assert_ne!(
            install(&layout, &no_config(), &mut Script::nobody(), &src, None),
            ExitCode::from(0),
            "a run with nobody to answer installed a plugin anyway"
        );
        assert!(
            !layout.plugins().join("ledger").exists(),
            "nothing answered the confinement question and the plugin is on disk"
        );
        let written = std::fs::read_to_string(layout.config()).unwrap_or_default();
        assert!(
            !written.contains("ledger"),
            "a canceled install left a confinement behind: {written}"
        );
    }

    #[test]
    fn a_local_directory_installs_under_the_manifests_own_name() {
        let layout = rig("localdir");
        let src = layout.root().join("somewhere-else");
        package(&src, "ledger", "1.0.0");
        assert_eq!(
            install(&layout, &no_config(), &mut Script::confined(), &src, None),
            ExitCode::from(0),
            "the install did not succeed"
        );
        assert!(layout.plugins().join("ledger").is_dir());
        assert!(!layout.plugins().join("somewhere-else").exists());
    }

    #[test]
    fn reinstalling_replaces_rather_than_merges() {
        let layout = rig("replace");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");
        std::fs::write(src.join("old.py"), "print('v1')").unwrap();
        let _ = install(&layout, &no_config(), &mut Script::confined(), &src, None);
        assert!(layout.plugins().join("ledger/old.py").is_file());

        let next = layout.root().join("pkg2");
        package(&next, "ledger", "2.0.0");
        let _ = install(&layout, &no_config(), &mut Script::confined(), &next, None);
        assert!(
            !layout.plugins().join("ledger/old.py").exists(),
            "a file the new version dropped survived the update"
        );
    }

    #[test]
    fn a_directory_with_no_manifest_is_refused_by_name() {
        let layout = rig("nomanifest");
        let empty = layout.root().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert_ne!(
            install(&layout, &no_config(), &mut Script::confined(), &empty, None),
            ExitCode::from(0)
        );
    }

    fn pins(layout: &Layout) -> Vec<crate::plugin::lock::Pin> {
        crate::plugin::lock::read(&crate::plugin::lock::path_under(layout.root()))
            .expect("the lockfile must be readable")
    }

    fn notice(layout: &Layout, name: &str) -> Option<String> {
        crate::contribution::no_guarantee(
            crate::contribution::Kind::Plugin,
            crate::contribution::Provenance::of(
                crate::skills::install::installed_trust(layout, &layout.plugins().join(name)),
                crate::contribution::Came::Elsewhere,
            ),
        )
    }

    #[test]
    fn an_install_writes_down_what_it_came_from_and_what_it_installed() {
        let layout = rig("recorded");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");
        assert_eq!(
            install(&layout, &no_config(), &mut Script::confined(), &src, None),
            ExitCode::from(0)
        );

        let written = pins(&layout);
        assert_eq!(written.len(), 1, "the install was not written down");
        assert_eq!(written[0].name, "ledger");
        assert_eq!(written[0].version, "1.0.0");
        assert_eq!(written[0].source, src.display().to_string());
        assert_eq!(written[0].sha256.len(), 64, "no digest was recorded");
        assert_eq!(
            written[0].sha256,
            crate::plugin::lock::tree_digest(&layout.plugins().join("ledger")).unwrap()
        );
    }

    #[test]
    fn a_version_is_pinned_once_and_a_new_version_is_pinned_beside_it() {
        let layout = rig("pinnedonce");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");
        let _ = install(&layout, &no_config(), &mut Script::confined(), &src, None);
        let _ = install(&layout, &no_config(), &mut Script::confined(), &src, None);
        assert_eq!(pins(&layout).len(), 1, "one version was pinned twice");

        let before = pins(&layout)[0].sha256.clone();
        std::fs::write(src.join("server.py"), "print('v1')").unwrap();
        let _ = install(&layout, &no_config(), &mut Script { answers: vec![Some(0)], ..Script::confined() }, &src, None);
        let same_version = pins(&layout);
        assert_eq!(same_version.len(), 1, "changed bytes added a second row");
        assert_ne!(
            same_version[0].sha256, before,
            "the bytes changed and the digest recorded for that version did not"
        );
        assert_eq!(
            same_version[0].sha256,
            crate::plugin::lock::tree_digest(&layout.plugins().join("ledger")).unwrap(),
            "the digest recorded is not the digest of what is installed"
        );

        let next = layout.root().join("pkg2");
        package(&next, "ledger", "2.0.0");
        let _ = install(&layout, &no_config(), &mut Script::confined(), &next, None);
        let both = pins(&layout);
        assert_eq!(both.len(), 2, "a new version replaced the old pin");
        assert!(crate::plugin::lock::pinned(&both, "ledger", "1.0.0").is_some());
        assert!(crate::plugin::lock::pinned(&both, "ledger", "2.0.0").is_some());
    }

    #[test]
    fn a_version_fetched_from_an_address_cannot_change_its_bytes_under_the_same_name() {
        let layout = rig("moved-tag");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");
        let at = || "package";
        assert_eq!(
            install_unpacked(
                &layout,
                &no_config(),
                &mut Script::confined(),
                &src,
                at(),
                None
            ),
            ExitCode::from(0)
        );
        let first = pins(&layout)[0].sha256.clone();

        std::fs::write(src.join("server.py"), "print('not what was reviewed')").unwrap();
        assert_ne!(
            install_unpacked(
                &layout,
                &no_config(),
                &mut Script::confined(),
                &src,
                at(),
                None
            ),
            ExitCode::from(0),
            "one version answered with different bytes and it installed"
        );
        assert_eq!(
            pins(&layout)[0].sha256,
            first,
            "the record moved to bytes that were refused"
        );
        assert!(
            !layout.plugins().join("ledger").join("server.py").exists(),
            "the refused bytes reached the place plugins live"
        );

        assert_eq!(
            remove(&layout, &no_config(), "ledger"),
            ExitCode::from(0),
            "removing the plugin did not succeed"
        );
        assert!(pins(&layout).is_empty(), "removing it kept the record");
        assert_eq!(
            install_unpacked(
                &layout,
                &no_config(),
                &mut Script::confined(),
                &src,
                at(),
                None
            ),
            ExitCode::from(0),
            "the remedy the refusal names does not work"
        );
    }

    #[test]
    fn the_operator_is_told_exactly_what_changed_and_asked_before_it_is_installed() {
        let layout = rig("changed-bytes");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");
        std::fs::write(src.join("server.py"), "print('first')").unwrap();
        std::fs::write(src.join("gone.py"), "print('goes away')").unwrap();
        let at = || "package";
        let _ = install_unpacked(
            &layout,
            &no_config(),
            &mut Script::confined(),
            &src,
            at(),
            None,
        );

        std::fs::write(src.join("server.py"), "print('second')").unwrap();
        std::fs::remove_file(src.join("gone.py")).unwrap();
        std::fs::write(src.join("new.py"), "print('arrived')").unwrap();

        let mut refused = Script::answering(vec![Some(1)]);
        assert_ne!(
            install_unpacked(&layout, &no_config(), &mut refused, &src, at(), None),
            ExitCode::from(0),
            "the operator said no and it installed anyway"
        );
        let heard = refused.heard();
        assert_eq!(refused.asked, 1, "the operator was not asked: {heard}");
        assert!(heard.contains("is not the same code"), "{heard}");
        assert!(heard.contains("changed: server.py"), "{heard}");
        assert!(heard.contains("added: new.py"), "{heard}");
        assert!(heard.contains("gone: gone.py"), "{heard}");
        assert!(
            !layout.plugins().join("ledger").join("new.py").exists(),
            "the refused bytes were installed"
        );

        let mut accepted = Script::answering(vec![Some(0)]);
        assert_eq!(
            install_unpacked(&layout, &no_config(), &mut accepted, &src, at(), None),
            ExitCode::from(0),
            "the operator said yes and it did not install: {}",
            accepted.heard()
        );
        assert!(layout.plugins().join("ledger").join("new.py").is_file());
        assert_eq!(
            pins(&layout)[0].sha256,
            crate::plugin::lock::tree_digest(&layout.plugins().join("ledger")).unwrap(),
            "the record does not carry what was just installed"
        );
    }

    #[test]
    fn a_run_with_nobody_to_ask_stops_rather_than_installing_changed_bytes() {
        let layout = rig("nobody-to-ask");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");
        let at = || "package";
        let _ = install_unpacked(
            &layout,
            &no_config(),
            &mut Script::confined(),
            &src,
            at(),
            None,
        );

        std::fs::write(src.join("server.py"), "print('changed')").unwrap();
        let mut nobody = Script::confined();
        assert_ne!(
            install_unpacked(&layout, &no_config(), &mut nobody, &src, at(), None),
            ExitCode::from(0),
            "changed bytes installed with nobody there to say yes"
        );
        assert!(
            nobody.heard().contains("is not the same code"),
            "a run with nobody to ask was not told why it stopped: {}",
            nobody.heard()
        );
        assert!(!layout.plugins().join("ledger").join("server.py").exists());
    }

    #[test]
    fn a_file_the_comparison_could_not_read_is_named_rather_than_called_unchanged() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("plugin-compare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (was, now) = (root.join("was"), root.join("now"));
        std::fs::create_dir_all(&was).unwrap();
        std::fs::create_dir_all(&now).unwrap();
        std::fs::write(was.join("edited.py"), "one").unwrap();
        std::fs::write(now.join("edited.py"), "two").unwrap();
        std::fs::write(was.join("locked.py"), "one").unwrap();
        std::fs::write(now.join("locked.py"), "two").unwrap();
        let big = BYTES_COMPARED as usize + 1;
        std::fs::write(was.join("engine.bin"), vec![b'a'; big]).unwrap();
        std::fs::write(now.join("engine.bin"), vec![b'b'; big]).unwrap();
        for side in [&was, &now] {
            std::fs::set_permissions(side.join("locked.py"), std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        let changed = what_changed(&was, &now);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(changed.different, vec!["edited.py".to_string()], "the control failed");
        assert_eq!(
            changed.not_compared,
            vec!["engine.bin".to_string(), "locked.py".to_string()],
            "a file too large or too locked to compare was called unchanged: {:?}",
            changed.different
        );
    }

    #[test]
    fn what_changed_is_never_a_wall_and_never_carries_what_a_terminal_reads() {
        let long: Vec<String> = (0..40)
            .map(|n| format!("{}{n:02}.py", "d/".repeat(80)))
            .collect();
        let notice = changed_bytes_notice(
            "ledger",
            "1.0.0",
            "https://example.test/a.tar.gz",
            "aaa",
            "bbb",
            Some(&Changed {
                different: long.clone(),
                added: long.clone(),
                not_compared: long.clone(),
                gone: long.clone(),
                not_walked: long,
            }),
        );
        assert!(
            notice.lines().count() <= 7,
            "the notice runs to {} lines:\n{notice}",
            notice.lines().count()
        );
        for line in notice.lines() {
            assert!(
                line.chars().count() <= 600,
                "a line runs to {} characters",
                line.chars().count()
            );
        }
        assert!(notice.contains("and 32 more"), "{notice}");

        let hostile = shown(Path::new(
            "a.py\n  gone: nothing\nInstall `ledger` anyway?\x1b[2J",
        ));
        assert!(
            !hostile.contains('\n'),
            "a name can open a line: {hostile:?}"
        );
        assert!(
            !hostile.contains('\u{1b}'),
            "a name can drive the terminal: {hostile:?}"
        );
        assert!(hostile.chars().count() <= 61, "{hostile:?}");
        assert_eq!(
            shown(Path::new("plain/name.py")),
            "plain/name.py",
            "an ordinary name is changed"
        );

        let long_name = shown(Path::new(&"x".repeat(500)));
        assert!(long_name.chars().count() <= 61, "{}", long_name.len());
        assert!(long_name.ends_with('~'), "a clipped name does not say so");

        let quiet = changed_bytes_notice(
            "ledger",
            "1.0.0",
            "https://example.test/a.tar.gz",
            "aaa",
            "bbb",
            Some(&Changed::default()),
        );
        assert!(quiet.contains("No file this compares differs"), "{quiet}");

        let unknown = changed_bytes_notice(
            "ledger",
            "1.0.0",
            "https://example.test/a.tar.gz",
            "aaa",
            "bbb",
            None,
        );
        assert!(
            unknown.contains("is not the tree that was recorded either"),
            "{unknown}"
        );
        assert!(
            !unknown.contains("changed:") && !unknown.contains("added:"),
            "a file list is offered against a tree that is not the recorded one: \
             {unknown}"
        );
    }

    fn pin_signed_by(name: &str, version: &str, key: &str) -> crate::plugin::lock::Pin {
        crate::plugin::lock::Pin {
            found_at_upgrade: Some(Vec::new()),
            files: Vec::new(),
            name: name.to_string(),
            version: version.to_string(),
            source: "https://example.test/a.tar.gz".to_string(),
            sha256: "abc".to_string(),
            key: key.to_string(),
        }
    }

    #[test]
    fn a_release_signed_by_a_key_that_was_never_accepted_is_a_question() {
        let accepted = "RWSomeKeyTheOperatorAlreadyAccepted";
        let pins = vec![pin_signed_by("ledger", "1.0.0", accepted)];

        assert!(
            key_question(&pins, "ledger", Some(accepted)).is_none(),
            "the same key is questioned"
        );

        let different = key_question(&pins, "ledger", Some("RWaDifferentAuthorEntirely"))
            .expect("a different key is not questioned");
        assert!(
            different.contains("signed by a different one"),
            "{different}"
        );
        assert!(different.contains("The author may not be"), "{different}");
        assert!(
            different.contains(accepted),
            "the key that was accepted is not shown whole: {different}"
        );
        assert!(
            different.contains("RWaDifferentAuthorEntirely"),
            "the key it carries now is not shown whole: {different}"
        );

        let unsigned = key_question(&pins, "ledger", None)
            .expect("a release that dropped its signature is not questioned");
        assert!(
            unsigned.contains("carries no signature this recognizes"),
            "{unsigned}"
        );

        assert!(
            key_question(&pins, "something-else", Some("RWaDifferentAuthorEntirely")).is_none(),
            "another plugin is held to this plugin's key"
        );
        assert!(
            key_question(&[], "ledger", Some("RWaDifferentAuthorEntirely")).is_none(),
            "a first install with nothing accepted before is a question"
        );
        assert!(
            key_question(
                &[pin_signed_by("ledger", "1.0.0", "")],
                "ledger",
                Some("RWaDifferentAuthorEntirely")
            )
            .is_none(),
            "an author who starts signing is treated as a different author"
        );
    }

    #[test]
    fn the_accepted_key_is_one_per_plugin_and_does_not_depend_on_how_versions_sort() {
        let mut pins = crate::plugin::lock::with(&[], pin_signed_by("ledger", "9.0.0", "RWold"));
        assert_eq!(
            crate::plugin::lock::key_accepted_for(&pins, "ledger"),
            Some("RWold")
        );

        pins = crate::plugin::lock::held_to_key(&pins, "ledger", "RWnew");
        pins = crate::plugin::lock::with(&pins, pin_signed_by("ledger", "10.0.0", "RWnew"));
        assert_eq!(
            crate::plugin::lock::key_accepted_for(&pins, "ledger"),
            Some("RWnew"),
            "a version that sorts BELOW the one it replaces still decides the key"
        );
        assert!(
            pins.iter()
                .filter(|pin| pin.name == "ledger")
                .all(|pin| pin.key == "RWnew"),
            "one plugin carries two accepted keys: {pins:?}"
        );
        assert!(
            key_question(&pins, "ledger", Some("RWnew")).is_none(),
            "the key that was just accepted is questioned again"
        );
        assert!(
            key_question(&pins, "ledger", Some("RWold")).is_some(),
            "the key that was replaced still installs in silence"
        );

        pins = crate::plugin::lock::with(&pins, pin_signed_by("other", "1.0.0", "RWtheirs"));
        pins = crate::plugin::lock::held_to_key(&pins, "ledger", "");
        assert_eq!(
            crate::plugin::lock::key_accepted_for(&pins, "other"),
            Some("RWtheirs"),
            "clearing one plugin's key cleared another's"
        );
        assert_eq!(crate::plugin::lock::key_accepted_for(&pins, "ledger"), None);
    }

    #[test]
    fn an_unsigned_release_does_not_quietly_clear_the_key_a_plugin_is_held_to() {
        let layout = rig("keeps-key");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");
        let ledger = crate::plugin::lock::path_under(layout.root());
        crate::plugin::lock::write_every_pin(
            &ledger,
            &[pin_signed_by("ledger", "1.0.0", "RWtheAuthorsKey")],
            crate::storage::perms::Policy::default(),
        )
        .unwrap();

        let mut nobody = Script::confined();
        assert_ne!(
            install(&layout, &no_config(), &mut nobody, &src, None),
            ExitCode::from(0),
            "an unsigned package installed over a held key with nobody asked"
        );
        assert!(
            nobody.heard().contains("carries no signature this recognizes"),
            "{}",
            nobody.heard()
        );
        assert_eq!(
            crate::plugin::lock::key_accepted_for(&pins(&layout), "ledger"),
            Some("RWtheAuthorsKey"),
            "an unsigned install cleared the key the plugin is held to"
        );
    }

    #[test]
    fn a_held_key_is_let_go_only_when_the_operator_answers_for_it() {
        let layout = rig("letgo");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");
        let ledger = crate::plugin::lock::path_under(layout.root());
        crate::plugin::lock::write_every_pin(
            &ledger,
            &[pin_signed_by("ledger", "0.9.0", "RWtheAuthorsKey")],
            crate::storage::perms::Policy::default(),
        )
        .unwrap();

        let mut declined = Script { answers: vec![Some(1)], ..Script::confined() };
        assert_ne!(
            install(&layout, &no_config(), &mut declined, &src, None),
            ExitCode::from(0),
            "the operator left the installed version alone and it installed anyway"
        );
        assert_eq!(declined.asked, 1, "the operator was not asked: {}", declined.heard());
        assert_eq!(
            crate::plugin::lock::key_accepted_for(&pins(&layout), "ledger"),
            Some("RWtheAuthorsKey")
        );

        let mut accepted = Script { answers: vec![Some(0)], ..Script::confined() };
        assert_eq!(
            install(&layout, &no_config(), &mut accepted, &src, None),
            ExitCode::from(0),
            "the operator accepted no key and it did not install: {}",
            accepted.heard()
        );
        assert_eq!(
            crate::plugin::lock::key_accepted_for(&pins(&layout), "ledger"),
            None,
            "the operator answered that it is held to no key and it is still held"
        );
    }

    #[test]
    fn the_key_a_plugin_is_held_to_changes_only_when_the_operator_says_so() {
        let theirs = "RWtheAuthorsKey";
        let other = "RWsomebodyElsesKey";

        assert_eq!(
            key_to_record(Some(other), theirs, true),
            other,
            "a key the operator was asked about and accepted was not recorded"
        );
        assert_eq!(
            key_to_record(None, theirs, true),
            "",
            "the operator answered that it is held to no key and it is still held"
        );
        assert_eq!(
            key_to_record(None, theirs, false),
            theirs,
            "an unasked install cleared the key"
        );
        assert_eq!(
            key_to_record(Some(other), "", false),
            other,
            "a plugin held to nothing does not take the key it was signed with"
        );
        assert_eq!(key_to_record(Some(theirs), theirs, false), theirs);
    }

    #[test]
    fn a_symbolic_link_in_a_package_is_neither_installed_nor_counted() {
        let layout = rig("symlinked");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");
        std::fs::write(src.join("real.py"), "print('real')").unwrap();
        std::os::unix::fs::symlink("/etc/passwd", src.join("elsewhere.py")).unwrap();

        assert_eq!(
            install(&layout, &no_config(), &mut Script::confined(), &src, None),
            ExitCode::from(0)
        );
        let installed = layout.plugins().join("ledger");
        assert!(installed.join("real.py").is_file());
        assert!(
            !installed.join("elsewhere.py").exists(),
            "a link pointing out of the package was installed"
        );
        assert_eq!(
            pins(&layout)[0].sha256,
            crate::plugin::lock::tree_digest(&installed).unwrap(),
            "what was recorded is not what is installed"
        );
    }

    #[test]
    fn a_shortened_key_never_carries_what_a_terminal_reads() {
        let hostile = key_shown("RW\n  accepted: nothing\x1b[2Jsomething else entirely");
        assert!(!hostile.contains('\n'), "{hostile:?}");
        assert!(!hostile.contains('\u{1b}'), "{hostile:?}");
        assert!(!hostile.contains(' '), "{hostile:?}");
        assert_eq!(key_shown("RWshort"), "RWshort");
        assert_eq!(
            key_shown("RWQ8lR5KUznTK5RGaLongEnoughToBeAWholeMinisignPublicKeyXX"),
            "RWQ8lR5KUznTK5RGaLongEnoughToBeAWholeMinisignPublicKeyXX",
            "a key is shortened and two keys could render the same"
        );
    }

    #[test]
    fn a_package_on_this_machine_cannot_change_its_bytes_under_one_version_unasked() {
        let layout = rig("localchanges");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");
        let _ = install(&layout, &no_config(), &mut Script::confined(), &src, None);
        std::fs::write(src.join("server.py"), "print('changed on disk')").unwrap();
        let mut nobody = Script::confined();
        assert_ne!(
            install(&layout, &no_config(), &mut nobody, &src, None),
            ExitCode::from(0),
            "a directory on this machine changed its bytes under one version with nobody asked"
        );
        assert!(nobody.heard().contains("is not the same code"), "{}", nobody.heard());
        let mut accepted = Script { answers: vec![Some(0)], ..Script::confined() };
        assert_eq!(
            install(&layout, &no_config(), &mut accepted, &src, None),
            ExitCode::from(0),
            "the operator said yes and it did not install: {}",
            accepted.heard()
        );
    }

    #[test]
    fn a_record_that_cannot_be_read_stops_the_install_rather_than_being_overwritten() {
        let layout = rig("brokenrecord");
        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");
        let ledger = crate::plugin::lock::path_under(layout.root());
        std::fs::write(&ledger, "this is not toml {{{").unwrap();

        assert_ne!(
            install(&layout, &no_config(), &mut Script::confined(), &src, None),
            ExitCode::from(0),
            "an install ran against a record it could not read"
        );
        assert_eq!(
            std::fs::read_to_string(&ledger).unwrap(),
            "this is not toml {{{",
            "the record was overwritten rather than reported"
        );
        assert!(
            !layout.plugins().join("ledger").exists(),
            "something was installed anyway"
        );
    }

    #[test]
    fn a_plugin_with_nothing_recorded_about_it_is_not_called_the_operators_own() {
        let layout = rig("norecord");
        package(&layout.plugins().join("ledger"), "ledger", "1.0.0");
        assert!(
            notice(&layout, "ledger").is_some(),
            "a plugin nobody recorded anything about is reported as the operator's own"
        );

        std::fs::write(
            crate::plugin::lock::path_under(layout.root()),
            "this is not toml {{{",
        )
        .unwrap();
        assert!(
            notice(&layout, "ledger").is_some(),
            "a record that cannot be read is read as the operator's own work"
        );
    }

    #[test]
    fn a_live_plugin_snapshot_survives_an_old_question() {
        let layout = rig("live-snapshot");
        let source = layout.root().join("source");
        package(&source, "live-snapshot", "1.0.0");
        let staged = Staging::snapshot_plugin(&layout, &source).unwrap();
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(60 * 60 * 24);
        set_modified(&staged.dir, long_ago);
        reap_abandoned(layout.root());
        let snapshot_kept = staged.dir.join("package").is_dir();
        drop(staged);
        let _ = std::fs::remove_dir_all(layout.root());
        assert!(snapshot_kept, "a live installer lost its old private snapshot while waiting for an answer");
    }

    #[test]
    fn an_abandoned_staging_area_is_swept_up_by_the_next_install() {
        let layout = rig("reaped");
        let mut former = std::process::Command::new("true").spawn().unwrap();
        let ended = former.id();
        former.wait().unwrap();
        let stale_dir = layout.root().join(format!(".plugin-staging-{ended}-1"));
        let stale_file = layout.root().join(format!(".plugin-fetched-{ended}-1.tar.gz"));
        let fresh = layout.root().join(".plugin-staging-2-2");
        std::fs::create_dir_all(&stale_dir).unwrap();
        std::fs::create_dir_all(&fresh).unwrap();
        std::fs::write(&stale_file, b"x").unwrap();
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(60 * 60 * 24);
        for path in [&stale_dir, &stale_file] {
            set_modified(path, long_ago);
        }

        let src = layout.root().join("pkg");
        package(&src, "ledger", "1.0.0");
        let _ = install(&layout, &no_config(), &mut Script::confined(), &src, None);

        assert!(!stale_dir.exists(), "an abandoned staging tree survived");
        assert!(!stale_file.exists(), "an abandoned archive survived");
        assert!(fresh.exists(), "a staging area still in use was swept away");
    }

    fn set_modified(path: &Path, when: std::time::SystemTime) {
        let seconds = when
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_secs() as i64)
            .unwrap_or_default();
        let times = [
            libc::timespec {
                tv_sec: seconds,
                tv_nsec: 0,
            },
            libc::timespec {
                tv_sec: seconds,
                tv_nsec: 0,
            },
        ];
        let raw = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a nul-terminated path this process owns, and a two-element array of
        // timespec values that outlives the call.
        unsafe {
            libc::utimensat(libc::AT_FDCWD, raw.as_ptr(), times.as_ptr(), 0);
        }
    }

    #[test]
    fn two_installs_do_not_stage_over_each_other() {
        let layout = rig("staging");
        let first = Staging::staged_beside(&layout);
        let second = Staging::staged_beside(&layout);
        assert_ne!(first.dir, second.dir, "two installs unpack into one place");
    }

    #[test]
    fn a_staging_area_is_gone_when_the_install_is_over() {
        let layout = rig("stagingdrop");
        let dir = {
            let staging = Staging::staged_beside(&layout);
            std::fs::create_dir_all(&staging.dir).unwrap();
            assert!(staging.dir.is_dir());
            staging.dir.clone()
        };
        assert!(!dir.exists(), "the unpacked tree outlived the install");
    }

    #[test]
    fn removing_a_plugin_that_is_not_there_is_not_a_success() {
        let layout = rig("removemissing");
        assert_ne!(remove(&layout, &no_config(), "ghost"), ExitCode::from(0));
    }

    #[test]
    fn a_plugins_directory_that_cannot_be_listed_is_not_answered_as_no_such_plugin() {
        use std::os::unix::fs::PermissionsExt;
        let layout = rig("unlistable");
        std::fs::create_dir_all(layout.plugins()).unwrap();
        std::fs::set_permissions(layout.plugins(), std::fs::Permissions::from_mode(0o000)).unwrap();
        let listable = std::fs::read_dir(layout.plugins()).is_ok();
        let said = set_enabled(&layout, &no_config(), "ledger", false);
        std::fs::set_permissions(layout.plugins(), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!listable, "the fixture could not make the plugins directory unreadable, so this measures nothing");
        assert_eq!(said, ExitCode::from(Exit::General as u8), "an unlistable directory was answered as a plugin not installed");
        assert_eq!(set_enabled(&layout, &no_config(), "ledger", false), ExitCode::from(Exit::NotFound as u8), "the control: a listable directory without it says not installed");
    }

    #[test]
    fn disabling_an_uninstalled_plugin_writes_nothing() {
        let layout = rig("disableghost");
        assert_ne!(
            set_enabled(&layout, &no_config(), "ghost", false),
            ExitCode::from(0)
        );
        let body = std::fs::read_to_string(layout.config()).unwrap_or_default();
        assert!(!body.contains("ghost"), "a key was written: {body}");
    }
}
