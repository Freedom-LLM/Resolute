use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

use crate::storage::Layout;
use crate::storage::perms::Policy;

use super::inspect::SKIP;

const MAX_FILES: usize = 5_000;
const MAX_BYTES: u64 = 200 * 1024 * 1024;
const MAX_SESSION_BYTES: u64 = 512 * 1024 * 1024;

fn snapshot_room(snapshots: &[Value], additional: u64) -> Result<(), String> {
    let used = snapshots.iter().filter_map(|snapshot| snapshot["files"].as_array()).flatten().filter_map(|file| file["size"].as_u64()).fold(0u64, u64::saturating_add);
    if snapshots.len() >= 128 || used.saturating_add(additional) > MAX_SESSION_BYTES {
        return Err("Snapshot: this session's 512 MiB or 128 capture limit is reached. The operator may archive this session and start a new one after freeing data-root space; existing snapshots remain readable and restorable.".into());
    }
    Ok(())
}

pub fn run(
    layout: &Layout,
    session_id: &str,
    policy: Policy,
    args: &Map<String, Value>,
    cwd: &Path,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
) -> Result<super::Produced, super::Failed> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or("Snapshot: `action` is required.")?;

    match action {
        "capture" => capture(layout, session_id, policy, args, cwd, posture, egress),
        "restore" => restore(layout, session_id, policy, args, cwd)
            .map(|out| head_moved_since(out, layout, session_id, args, cwd, posture, egress))
            .map(|out| mid_operation(out, cwd))
            .map(Into::into),
        "list" => list(layout, session_id).map(Into::into).map_err(Into::into),
        "writes" => writes(layout, session_id).map(Into::into).map_err(Into::into),
        "undo" => Err("Snapshot: `undo` restores a write this session recorded, so it runs only inside a session.".to_string().into()),
        other => Err(format!(
            "Snapshot: `{other}` is not an action. There are five: capture, restore, list, writes, undo."
        )
        .into()),
    }
}

pub type Carried = Vec<(String, Map<String, Value>)>;

fn this_sessions_events(layout: &Layout, session_id: &str) -> Result<Vec<crate::events::Event>, String> {
    crate::session::reading::of_session(layout, session_id)
        .map(|read| read.events)
        .map_err(|err| format!("Snapshot: this session's event log could not be read ({err}), so no write it recorded can be listed or undone."))
}

const WRITES_LISTED: usize = 50;

pub fn writes(layout: &Layout, session_id: &str) -> Result<Map<String, Value>, String> {
    use crate::session::history;
    let events = this_sessions_events(layout, session_id)?;
    let mut listed = Vec::new();
    let mut more = false;
    for event in events.iter().rev().filter(|event| event.event_type == "tool_result") {
        let written = history::files_written(&events, event);
        if written.is_empty() {
            continue;
        }
        if listed.len() == WRITES_LISTED {
            more = true;
            break;
        }
        let call = crate::events::call_of(&events, event);
        let seq = call.map_or(event.seq, |call| call.seq);
        listed.push(json!({
            "seq": seq,
            "tool": call.and_then(|call| call.payload.get("tool")).and_then(Value::as_str).unwrap_or("a tool"),
            "files": written.iter().map(|row| row.path.clone()).collect::<Vec<_>>(),
            "undone": history::undone_at(&events, seq).is_some(),
        }));
    }
    let mut out = Map::new();
    out.insert("writes".into(), Value::from(listed));
    out.insert("summary".into(), Value::from(if more {
        format!("The newest {WRITES_LISTED} writes this session recorded, newest first; older ones are not listed.")
    } else {
        "Every write this session recorded, newest first.".to_string()
    }));
    Ok(out)
}

fn same_file(recorded: &str, named: &Path) -> bool {
    let recorded = Path::new(recorded);
    recorded == named || matches!((recorded.canonicalize(), named.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn for_the_agent(why: String) -> String {
    let mut said = format!("Snapshot: {why}");
    if why.contains("--force") {
        said.push_str(" Overwriting that change is the operator's decision: tell them what changed and let them choose.");
    }
    if why.contains("--cascade") {
        said.push_str(" Here, `cascade: true` undoes them together.");
    }
    said
}

pub fn undo_a_write(layout: &Layout, session_id: &str, args: &Map<String, Value>, cwd: &Path) -> Result<(Map<String, Value>, Carried), (String, Carried)> {
    use crate::session::history;
    let events = this_sessions_events(layout, session_id).map_err(|why| (why, Vec::new()))?;
    let cascade = args.get("cascade").and_then(Value::as_bool).unwrap_or(false);
    let file = args.get("file").and_then(Value::as_str).map(str::trim).filter(|named| !named.is_empty()).map(|named| cwd.join(named));
    let wrote = |event: &crate::events::Event, file: &Path| {
        let answered = (event.event_type == "tool_call").then(|| crate::events::result_of(&events, event)).flatten().unwrap_or(event);
        history::files_written(&events, answered).iter().any(|row| same_file(&row.path, file))
    };
    let seq = match (args.get("seq").and_then(Value::as_u64), &file) {
        (Some(seq), Some(file)) => {
            let named = events.iter().find(|event| event.seq == seq);
            if !named.is_some_and(|event| wrote(event, file)) {
                return Err((format!("Snapshot: the write at seq {seq} did not write {}, so nothing was restored. `action: writes` lists what each write changed.", file.display()), Vec::new()));
            }
            seq
        }
        (Some(_), None) => return Err(("Snapshot: `undo` needs `file`, the file it puts back, so the operator is shown what is restored; `seq` then picks which of its writes.".to_string(), Vec::new())),
        (None, Some(file)) => events
            .iter()
            .rev()
            .filter(|event| event.event_type == "tool_result" && wrote(event, file))
            .map(|event| crate::events::call_of(&events, event).map_or(event.seq, |call| call.seq))
            .find(|seq| history::undone_at(&events, *seq).is_none())
            .ok_or_else(|| (format!("Snapshot: this session recorded no write to {} that is not undone already, so nothing was restored. `action: writes` lists what it can undo.", file.display()), Vec::new()))?,
        (None, None) => return Err(("Snapshot: `undo` needs `file`, a file this session wrote (its newest write to it is undone, or the one at `seq` from `action: writes`).".to_string(), Vec::new())),
    };
    let targets = history::undo_targets(&events, session_id, seq, cascade, false).map_err(|why| (for_the_agent(why), Vec::new()))?;
    let mut carried: Carried = Vec::new();
    let restored = {
        let mut record = |restore: &history::Restore| -> Result<(), String> {
            carried.push((history::RESTORED_EVENT.to_string(), restore.to_payload()));
            Ok(())
        };
        history::restore_targets(layout, session_id, &events, &targets, cascade, false, &mut record)
    };
    let restores = match restored {
        Ok(restores) => restores,
        Err(why) => return Err((for_the_agent(why), carried)),
    };
    let mut out = Map::new();
    out.insert("restored".into(), Value::from(restores.iter().map(|restore| json!({"file": restore.path, "from_seq": restore.restored_from_seq})).collect::<Vec<_>>()));
    out.insert("summary".into(), Value::from(match (cascade, restores.as_slice()) {
        (true, _) => history::cascade_notice(targets.len(), seq),
        (false, [one]) => one.notice(),
        (false, _) => format!("Undid the write at seq {seq}: {} files restored to their pre-write state.", restores.len()),
    }));
    Ok((out, carried))
}

pub fn preflight(args: &Value) -> Result<(), String> {
    let Some(action) = args.get("action").and_then(Value::as_str) else {
        return Err("Snapshot: `action` is required".to_string());
    };
    if action == "undo" {
        let named = args.get("file").and_then(Value::as_str).is_some_and(|file| !file.trim().is_empty());
        return match named {
            true => Ok(()),
            false => Err("Snapshot: `undo` needs `file`, a file this session wrote; `seq` from `action: writes` picks which of its writes.".to_string()),
        };
    }
    let required = super::schema::required_action_args("Snapshot", action).unwrap_or(&["name"]);
    if required.is_empty() {
        return Ok(());
    }
    if args
        .get("name")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        return Err(format!(
            "Snapshot: action `{action}` requires `name`. A checkpoint is named so it \
             can be restored by name later."
        ));
    }
    Ok(())
}

fn snapshot_directory(root: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(root)
}
fn snapshot_held_path(directory: &std::fs::File) -> PathBuf {
    use std::os::fd::AsRawFd;
    PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), directory.as_raw_fd()))
}

fn capture(
    layout: &Layout,
    session_id: &str,
    policy: Policy,
    args: &Map<String, Value>,
    cwd: &Path,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
) -> Result<super::Produced, super::Failed> {
    #[cfg(test)]
    { capture_checked(layout, session_id, policy, args, cwd, posture, egress, &|| {}) }
    #[cfg(not(test))]
    { capture_checked(layout, session_id, policy, args, cwd, posture, egress) }
}
#[allow(clippy::too_many_arguments)]
fn capture_checked(layout: &Layout, session_id: &str, policy: Policy, args: &Map<String, Value>, cwd: &Path, posture: crate::sandbox::run::Posture, egress: &crate::security::egress::Allowlist, #[cfg(test)] checked: &dyn Fn()) -> Result<super::Produced, super::Failed> {
    let directory = snapshot_directory(cwd).map_err(|err| err.to_string())?;
    let held_root = snapshot_held_path(&directory);
    let name = named(args)?;
    let scope = args.get("scope").and_then(Value::as_str).unwrap_or("all");

    let at = index(layout, session_id);
    let held = crate::storage::lock::exclusive(&at);
    if !held.was_taken() {
        return Err(format!(
            "Snapshot: {} could not be locked, so this change is not safe to make: \
             another writer could overwrite it. The operator makes its directory writable by \
             this account; Snapshot cannot run until then.",
            at.display()
        )
        .into());
    }
    let mut snapshots = load(layout, session_id)?;
    snapshot_room(&snapshots, 0)?;
    crate::sandbox::disk::require_write(layout.root(), 0, Some(cwd)).map_err(|why| why.to_string())?;
    if snapshots.iter().any(|s| s["name"] == json!(name)) {
        return Err(format!(
            "Snapshot: `{name}` already exists. Restore it, or capture under a different \
             name - an existing checkpoint is never replaced."
        )
        .into());
    }

    let capture_files = matches!(scope, "files" | "all");
    let capture_git = matches!(scope, "git" | "all");
    let capture_processes = matches!(scope, "processes" | "all");

    let mut files = Vec::new();
    if capture_files {
        let mut found = Vec::new();
        collect(cwd, &mut found, A_CAPTURE_PAST_THE_DEPTH)?;
        if found.len() > MAX_FILES {
            return Err(format!(
                "Snapshot: {} files under {} exceeds the {MAX_FILES}-file capture limit. \
                 Capture `scope=\"git\"` instead, or run from a narrower directory.",
                found.len(),
                cwd.display()
            )
            .into());
        }
        #[cfg(test)]
        checked();
        let mut bytes = 0u64;
        for path in &found {
            let content = super::beneath::read_beneath_within(&held_root, &held_root.join(relative(cwd, path)), MAX_BYTES - bytes)
                .map_err(|e| match e.kind() {
                    std::io::ErrorKind::FileTooLarge => format!(
                        "Snapshot: the files under {} exceed the {}MB capture limit.",
                        cwd.display(),
                        MAX_BYTES / 1024 / 1024
                    ),
                    _ => format!("Snapshot: {} is not readable: {e}", path.display()),
                })?;
            bytes += content.len() as u64;
            if bytes > MAX_BYTES {
                return Err(format!(
                    "Snapshot: the files under {} exceed the {}MB capture limit.",
                    cwd.display(),
                    MAX_BYTES / 1024 / 1024
                )
                .into());
            }
            snapshot_room(&snapshots, bytes)?;
            crate::sandbox::disk::require_write(layout.root(), content.len() as u64, Some(cwd)).map_err(|why| why.to_string())?;
            let hash =
                crate::session::history::cache_before_content(layout, session_id, &content, policy)
                    .map_err(|e| format!("Snapshot: cannot cache {}: {e}", path.display()))?;
            files.push(json!({
                "path": relative(cwd, path),
                "hash": hash,
                "size": content.len(),
            }));
        }
    }

    let (git, ended_by_sigsys) = if capture_git {
        git_state(cwd, posture, egress)
    } else {
        (Value::Null, false)
    };
    let processes = if capture_processes {
        super::process::run(
            &json!({"action": "list"})
                .as_object()
                .cloned()
                .unwrap_or_default(),
            cwd,
        )
        .map(|mut out| out.remove("processes").unwrap_or_else(|| json!([])))
        .unwrap_or_else(|_| json!([]))
    } else {
        json!([])
    };

    let snapshot_id = format!(
        "snap_{}",
        crate::session::live::new_id().trim_start_matches("s_")
    );
    let running = processes
        .as_array()
        .map(|p| p.iter().filter(|j| j["status"] == json!("running")).count())
        .unwrap_or(0);

    snapshots.push(json!({
        "snapshot_id": snapshot_id,
        "name": name,
        "scope": scope,
        "created_ts": crate::events::clock::now_iso8601(),
        "root": cwd.display().to_string(),
        "files": files,
        "git": git,
        "processes": processes,
    }));
    save(layout, session_id, &snapshots)?;

    let mut summary = Map::new();
    summary.insert("files_captured".into(), json!(files.len()));
    summary.insert(
        "git_committed_state".into(),
        snapshots
            .last()
            .and_then(|s| s["git"].get("committed_state"))
            .cloned()
            .unwrap_or(Value::Null),
    );
    summary.insert("running_processes".into(), json!(running));

    let mut out = Map::new();
    out.insert("snapshot_id".into(), json!(snapshot_id));
    out.insert("summary".into(), Value::Object(summary));
    Ok(super::Produced {
        result: out,
        ended_by_sigsys,
    })
}

const A_CAPTURE_PAST_THE_DEPTH: &str = "Move that tree out of the project, or snapshot a project without it.";
const A_RESTORE_PAST_THE_DEPTH: &str = "Files created since the capture in that tree were not checked: look there by hand, or move the tree out of the project.";

fn collect(dir: &Path, out: &mut Vec<PathBuf>, past_the_depth: &str) -> Result<(), String> {
    let folder = crate::storage::listing::HeldFolder::opened_at_without_following(dir)
        .map_err(|e| format!("Snapshot: {} is not readable: {e}", dir.display()))?;
    collect_from(&folder, dir, 0, out, past_the_depth)
}

const FOLDERS_DEEP_A_SNAPSHOT_WALKS: usize = 256;

fn collect_from(folder: &crate::storage::listing::HeldFolder, dir: &Path, depth: usize, out: &mut Vec<PathBuf>, past_the_depth: &str) -> Result<(), String> {
    let mut names: Vec<std::ffi::OsString> = folder
        .names_inside()
        .map_err(|e| format!("Snapshot: {} is not readable: {e}", dir.display()))?
        .into_iter()
        .collect::<Result<_, _>>()
        .map_err(|e| format!("Snapshot: an entry of {} could not be read: {e}", dir.display()))?;
    names.sort();

    for entry in names {
        let path = dir.join(&entry);
        let name = entry.to_string_lossy().to_string();
        let meta = folder
            .described(&entry)
            .map_err(|e| format!("Snapshot: {} could not be examined: {e}", path.display()))?;
        if meta.is_symlink {
            continue;
        }
        if meta.is_dir {
            if SKIP.contains(&name.as_str()) {
                continue;
            }
            if depth + 1 > FOLDERS_DEEP_A_SNAPSHOT_WALKS {
                return Err(format!("Snapshot: {} is more than {FOLDERS_DEEP_A_SNAPSHOT_WALKS} folders deep, too deep to walk. {past_the_depth}", path.display()));
            }
            let inside = folder
                .opened_inside(&entry)
                .map_err(|e| format!("Snapshot: {} is not readable: {e}", path.display()))?;
            collect_from(&inside, &path, depth + 1, out, past_the_depth)?;
        } else if meta.is_file {
            out.push(path);
            if out.len() > MAX_FILES {
                return Ok(());
            }
        }
    }
    Ok(())
}

fn git_state(
    cwd: &Path,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
) -> (Value, bool) {
    if let Err(refusal) = crate::sandbox::manifest::check_exec("Snapshot", "git") {
        return (
            json!({
                "committed_state": format!("git state not captured. {refusal}"),
                "head": Value::Null,
                "branch": Value::Null,
                "status": Value::Null,
            }),
            false,
        );
    }

    let resource_limits = std::cell::RefCell::new(Vec::new());
    let stopped: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
    let killed = std::cell::Cell::new(false);
    let wall = crate::sandbox::kill::tool_timeout_in(cwd, "Snapshot", None);
    let quiet = match super::inspect::no_repository_programs(cwd, wall, posture, egress) {
        Ok(settings) => {
            resource_limits.borrow_mut().extend(settings.resource_limits);
            settings.arguments
        }
        Err(why) => {
            return (
                json!({
                    "committed_state": format!("git state not captured: {}", why.message),
                    "head": Value::Null,
                    "branch": Value::Null,
                    "status": Value::Null,
                }),
                why.ended_by_sigsys,
            );
        }
    };
    let run = |argv: &[&str]| -> Option<String> {
        let mut command = std::process::Command::new("/usr/bin/git");
        command
            .arg("--no-pager")
            .args(&quiet)
            .args(argv)
            .current_dir(cwd)
            .env("GIT_PAGER", "cat")
            .env("GIT_TERMINAL_PROMPT", "0");
        let out = match crate::sandbox::run::bounded_git_read(command, wall, posture, egress) {
            Ok(out) => out,
            Err(err) => {
                *stopped.borrow_mut() = Some(format!("git state not captured: git could not be run ({err})"));
                return None;
            }
        };
        if let Some(receipt) = out.resource_limit_receipt() { resource_limits.borrow_mut().push(receipt); }
        if let Some(note) = out.confinement_note() {
            *stopped.borrow_mut() = Some(format!(
                "git state not captured: `git {}` was stopped by the sandbox. {note}",
                argv.join(" ")
            ));
            if out.ended_by_sigsys() {
                killed.set(true);
            }
            return None;
        }
        if out.timed_out {
            *stopped.borrow_mut() = Some(format!(
                "git state not captured: `git {}` did not answer within {}",
                argv.join(" "),
                out.what_it_ran_past(wall.as_secs())
            ));
            return None;
        }
        if out.exit_code != Some(0) && argv.first() == Some(&"rev-parse") && stopped.borrow().is_none() {
            let said = String::from_utf8_lossy(&out.stderr).to_string();
            if !said.contains("not a git repository") {
                *stopped.borrow_mut() = Some(match said.contains("unknown revision") || said.contains("ambiguous argument") {
                    true => "a git repository with no commits yet".to_string(),
                    false => format!("git state not captured: `git {}` said {}", argv.join(" "), said.trim()),
                });
            }
        }
        (out.exit_code == Some(0)).then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };

    let Some(head) = run(&["rev-parse", "HEAD"]) else {
        return (
            json!({
                "resource_limits": resource_limits.borrow().clone(),
                "committed_state": stopped
                    .borrow()
                    .clone()
                    .unwrap_or_else(|| "not a git repository".to_string()),
                "head": Value::Null,
                "branch": Value::Null,
                "status": Value::Null,
            }),
            killed.get(),
        );
    };
    let branch = run(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_else(|| "an unknown branch".to_string());
    let status = run(&["status", "--porcelain"]);
    let short = head.chars().take(8).collect::<String>();
    let branch = match branch.trim() == "HEAD" {
        true => "a detached HEAD (no branch)".to_string(),
        false => branch,
    };
    let committed_state = match status.as_deref() {
        None => format!("{branch} @ {short}, uncommitted changes unknown: `git status` did not answer"),
        Some(listed) if listed.trim().is_empty() => format!("{branch} @ {short}, clean"),
        Some(listed) => format!("{branch} @ {short}, {} uncommitted change(s)", listed.lines().count()),
    };
    let status = status.unwrap_or_default();
    (
        json!({
            "resource_limits": resource_limits.borrow().clone(),
            "committed_state": committed_state,
            "head": head,
            "branch": branch,
            "status": status,
        }),
        killed.get(),
    )
}

fn head_moved_since(
    mut out: Map<String, Value>,
    layout: &Layout,
    session_id: &str,
    args: &Map<String, Value>,
    cwd: &Path,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
) -> Map<String, Value> {
    let name = args.get("name").and_then(Value::as_str).unwrap_or_default();
    let captured = load(layout, session_id).ok().and_then(|snapshots| {
        snapshots.iter().find(|s| s["name"] == json!(name)).map(|s| s["git"].clone())
    });
    let Some(captured) = captured.filter(|git| git["head"].is_string()) else {
        return out;
    };
    let (now, _) = git_state(cwd, posture, egress);
    if now["head"] != captured["head"] || now["branch"] != captured["branch"] {
        out.insert(
            "note".into(),
            json!(format!(
                "The repository has moved since this checkpoint: it was {}, and it is now {}. \
                 Only file content was restored; commits, the branch and any merge in progress \
                 were left as they are.",
                captured["committed_state"].as_str().unwrap_or("?"),
                now["committed_state"].as_str().unwrap_or("?")
            )),
        );
    }
    out
}

fn mid_operation(mut out: Map<String, Value>, cwd: &Path) -> Map<String, Value> {
    let Some(operation) = operation_in_progress(cwd) else {
        return out;
    };
    let said = format!(
        "The repository is in the middle of a {operation}, so the restored files were written \
         over its working tree as it stands, conflicted files included; the {operation} itself \
         was left as it is."
    );
    let note = match out.get("note").and_then(Value::as_str) {
        Some(before) => format!("{before} {said}"),
        None => said,
    };
    out.insert("note".into(), json!(note));
    out
}

fn operation_in_progress(cwd: &Path) -> Option<&'static str> {
    let dot_git = cwd.ancestors().map(|dir| dir.join(".git")).find(|candidate| candidate.exists())?;
    let pointer = crate::storage::atomic::open_regular_file(&dot_git, true).and_then(|file| {
        let mut pointer = String::new();
        std::io::Read::read_to_string(&mut std::io::Read::take(file, 4096), &mut pointer).map(|_| pointer)
    });
    let git_dir = match pointer {
        Ok(pointer) => {
            let named = PathBuf::from(pointer.strip_prefix("gitdir:")?.trim());
            if named.is_absolute() { named } else { dot_git.parent()?.join(named) }
        }
        Err(_) => dot_git,
    };
    [
        ("MERGE_HEAD", "merge"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
    ]
    .into_iter()
    .find(|(marker, _)| git_dir.join(marker).exists())
    .map(|(_, operation)| operation)
}

fn restore(
    layout: &Layout,
    session_id: &str,
    policy: Policy,
    args: &Map<String, Value>,
    cwd: &Path,
) -> Result<Map<String, Value>, super::Failed> {
    #[cfg(test)]
    { restore_checked(layout, session_id, policy, args, cwd, &|| {}) }
    #[cfg(not(test))]
    { restore_checked(layout, session_id, policy, args, cwd) }
}
fn holds_its_capture(target: &Path, hash: &str) -> Option<Vec<u8>> {
    let file = crate::storage::atomic::open_regular_file(target, true).ok()?;
    let mut held = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(file, MAX_BYTES + 1), &mut held).ok()?;
    (held.len() as u64 <= MAX_BYTES && crate::events::log::sha256_hex(&held) == hash).then_some(held)
}

fn restore_checked(layout: &Layout, session_id: &str, policy: Policy, args: &Map<String, Value>, cwd: &Path, #[cfg(test)] checked: &dyn Fn()) -> Result<Map<String, Value>, super::Failed> {
    let directory = snapshot_directory(cwd).map_err(|err| err.to_string())?;
    let held_root = snapshot_held_path(&directory);
    let name = named(args)?;
    let snapshots = load(layout, session_id)?;
    let snapshot = snapshots
        .iter()
        .find(|s| s["name"] == json!(name))
        .ok_or_else(|| {
            format!(
                "Snapshot: no checkpoint named `{name}`. Call `list` to see what this \
                 session captured."
            )
        })?;

    let files = snapshot["files"].as_array().cloned().unwrap_or_default();
    if files.is_empty() {
        return Err(format!(
            "Snapshot: `{name}` was captured with scope `{}`, so it holds no file content \
             to restore.",
            snapshot["scope"].as_str().unwrap_or("?")
        ).into());
    }

    let same_place = |root: &Path| {
        root == cwd
            || matches!((root.canonicalize(), cwd.canonicalize()), (Ok(a), Ok(b)) if a == b)
    };
    if let Some(root) = snapshot["root"].as_str().filter(|root| !same_place(Path::new(root))) {
        return Err(format!(
            "Snapshot: `{name}` was captured in {root}, and this session now works in {}. \
             Its paths are relative to where it was captured, so restoring here would write \
             them into a different tree. Nothing was restored.",
            cwd.display()
        ).into());
    }

    let mut planned: Vec<(String, std::path::PathBuf, String, Vec<u8>)> = Vec::new();
    for entry in &files {
        let (Some(rel), Some(hash)) = (entry["path"].as_str(), entry["hash"].as_str()) else {
            continue;
        };
        let target = cwd.join(rel);
        if let Some(named) = crate::tools::call::operators_own_config(&target)? {
            return Err(format!(
                "Snapshot: {rel} is the operator's `{named}`. Ask the operator to restore \
                 that credential or configuration file themselves; Snapshot will not \
                 overwrite it. Nothing was restored."
            ).into());
        }
        if let Some(why) = crate::tools::call::declaration_it_could_not_check(&target)? {
            return Err(format!(
                "Snapshot: {rel} is inside the operator's Resolute home, and {why}, so \
                 whether it is the operator's credential file could not be checked. \
                 Snapshot will not overwrite it until that file can be read. Nothing was restored."
            ).into());
        }
        if let Some(why) = cannot_be_written_back(cwd, &target) {
            return Err(format!("Snapshot: {rel} cannot be restored: it {why}. Nothing was restored.").into());
        }
        if !crate::events::log::is_sha256_hex(hash) {
            return Err(format!("Snapshot: the checkpoint names the captured content for {rel} by something that is not a content hash Resolute writes, so nothing was read. The checkpoint index was changed outside Resolute; capture a new checkpoint. Nothing was restored.").into());
        }
        if let Some(held) = holds_its_capture(&target, hash) {
            planned.push((rel.to_string(), target, hash.to_string(), held));
            continue;
        }
        let captured = crate::events::log::read_blob_within(&layout.session_cache(session_id), hash, MAX_BYTES).map_err(|e| match e.kind() {
            std::io::ErrorKind::FileTooLarge => format!(
                "Snapshot: the captured content for {rel} is larger than the {}MB a restore reads, so it was not read. Nothing was restored. The operator can restore it by hand from {} after checking that its sha256 is {hash}.",
                MAX_BYTES / 1024 / 1024,
                layout.session_blob(session_id, hash).display()
            ),
            _ => format!("Snapshot: the captured content for {rel} is no longer in the cache: {e}. Nothing was restored."),
        })?;
        if crate::events::log::sha256_hex(&captured) != hash {
            return Err(format!(
                "Snapshot: the content cached for {rel} in {} no longer matches the hash {hash} it was captured under, so the cache was changed after the capture. Nothing was restored. The operator can capture a new checkpoint once {rel} holds what it should, which writes that cache file again, or restore {rel} by hand from a copy they trust.",
                layout.session_blob(session_id, hash).display()
            ).into());
        }
        planned.push((rel.to_string(), target, hash.to_string(), captured));
    }

    if let Some((rel, ..)) = planned.iter().find(|(_, target, ..)| std::fs::metadata(target).is_ok_and(|held| held.len() > MAX_BYTES)) {
        return Err(format!(
            "Snapshot: {rel} is now larger than {}MB, so what it holds cannot be kept to undo the restore. Nothing was restored.",
            MAX_BYTES / 1024 / 1024
        ).into());
    }

    let events = crate::session::reading::of_session(layout, session_id).map(|reading| reading.events).unwrap_or_default();
    let changed_by_someone_else: Vec<String> = planned
        .iter()
        .filter(|(_, target, _, captured)| {
            let current = match super::beneath::read_beneath_within(&held_root, &held_root.join(relative(cwd, target)), MAX_BYTES) {
                Ok(current) => Some(current),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
                Err(_) => return true,
            };
            if current.as_ref() == Some(captured) {
                return false;
            }
            let now = current.as_deref().map(crate::events::log::sha256_hex).unwrap_or_default();
            crate::session::history::what_the_log_last_left(&events, &target.display().to_string(), 0).is_none_or(|left| left != now)
        })
        .map(|(rel, ..)| rel.clone())
        .collect();
    if !changed_by_someone_else.is_empty() {
        return Err(format!(
            "Snapshot: {} changed since `{name}` was captured, and not by this session: {}. Restoring would overwrite someone else's change. Nothing was restored. The operator can restore it themselves, with `resolute undo` of the write that changed it or by hand.",
            if changed_by_someone_else.len() == 1 { "a file has" } else { "files have" },
            changed_by_someone_else.join(", ")
        ).into());
    }

    #[cfg(test)]

    checked();
    let overwrote_changes: Vec<String> = planned
        .iter()
        .filter(|(_, target, _, captured)| {
            let _observation = crate::storage::obstacle::ToolRefusals::collect();
            match super::beneath::read_beneath_within(&held_root, &held_root.join(relative(cwd, target)), MAX_BYTES) {
                Ok(current) => &current != captured,
                Err(err) => err.kind() == std::io::ErrorKind::FileTooLarge,
            }
        })
        .map(|(rel, ..)| rel.clone())
        .collect();
    let created_since: Result<Vec<String>, String> = {
        let mut found = Vec::new();
        collect(cwd, &mut found, A_RESTORE_PAST_THE_DEPTH).map(|()| {
            found
                .iter()
                .map(|path| relative(cwd, path))
                .filter(|rel| !planned.iter().any(|(held, ..)| held == rel))
                .collect()
        })
    };

    let mut reverted = 0usize;
    let mut written = Vec::new();
    let stopped = |why: String, rel: &str, reverted: usize, written: &[Value]| -> super::Failed {
        let mut partial = Map::new();
        partial.insert("files_reverted".into(), json!(reverted));
        if !written.is_empty() {
            partial.insert(crate::session::history::FILES_WRITTEN.into(), json!(written));
        }
        partial.insert("stopped_at".into(), json!(rel));
        super::Failed { partial: Some(partial), ..super::Failed::from(why) }
    };
    let so_far = |written: &[Value]| match written.is_empty() {
        true => "Nothing was restored before it.".to_string(),
        false => format!(
            "Already restored before it: {}.",
            written.iter().filter_map(|w| w["path"].as_str()).collect::<Vec<_>>().join(", ")
        ),
    };
    for (rel, target, hash, captured) in planned {
        let current = super::beneath::read_beneath_within(&held_root, &held_root.join(relative(cwd, &target)), MAX_BYTES);
        if current.as_ref().is_ok_and(|current| *current == captured) {
            continue;
        }
        let now = match &current {
            Ok(current) => Some(crate::events::log::sha256_hex(current)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
            Err(_) => None,
        };
        if now.is_some_and(|now| crate::session::history::what_the_log_last_left(&events, &target.display().to_string(), 0).is_none_or(|left| left != now)) {
            return Err(stopped(format!(
                "Snapshot: {rel} changed after this restore checked it, and not by this session, so it was not overwritten. The operator can restore it themselves, with `resolute undo` or by hand. {}",
                so_far(&written)
            ), &rel, reverted, &written));
        }
        let before_hash = match current {
            Ok(current) => Some(
                crate::session::history::cache_before_content(layout, session_id, &current, policy)
                    .map_err(|e| stopped(format!("Snapshot: cannot cache the current {rel}: {e} {}", so_far(&written)), &rel, reverted, &written))?,
            ),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(stopped(format!("Snapshot: cannot read the current {rel}: {err} {}", so_far(&written)), &rel, reverted, &written)),
        };
        super::beneath::write(&held_root, &held_root.join(&rel), &captured).map_err(|e| {
            let mut touched = written.clone();
            let left = match super::beneath::read_beneath_within(&held_root, &held_root.join(relative(cwd, &target)), MAX_BYTES) {
                Ok(left) => Some(crate::events::log::sha256_hex(&left)),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
                Err(_) => None,
            };
            if let Some(left) = left.filter(|left| *left == crate::events::log::sha256_hex(&captured)) {
                touched.push(json!({"path": target.display().to_string(), "before_hash": before_hash, "after_hash": left}));
            }
            stopped(format!(
                "Snapshot: cannot restore {rel}: {e} Remove the link or restore into a \
                 directory tree without symbolic links. {}",
                so_far(&written)
            ), &rel, reverted, &touched)
        })?;
        reverted += 1;
        written.push(json!({
            "path": target.display().to_string(),
            "before_hash": before_hash,
            "after_hash": hash,
        }));
    }

    let mut out = Map::new();
    out.insert("files_reverted".into(), json!(reverted));
    if !written.is_empty() {
        out.insert(crate::session::history::FILES_WRITTEN.into(), json!(written));
    }
    let mut since = Vec::new();
    if !overwrote_changes.is_empty() {
        since.push(format!(
            "{} file(s) had changed since `{name}` was captured, and those changes were \
             overwritten: {}. What they held just before this restore is kept in this \
             session's cache, and `resolute undo` of this call puts it back.",
            overwrote_changes.len(),
            overwrote_changes.join(", ")
        ));
        out.insert("overwrote_changes_since".into(), json!(overwrote_changes));
    }
    let created_since = match created_since {
        Ok(created) => created,
        Err(why) => {
            since.push(format!("Whether files were created since `{name}` was captured could not be checked: {why}"));
            Vec::new()
        }
    };
    if !created_since.is_empty() {
        since.push(format!(
            "{} file(s) were created since `{name}` was captured and were left in place: {}. \
             Remove them if the tree should match the checkpoint.",
            created_since.len(),
            created_since.join(", ")
        ));
        out.insert("created_since_and_left".into(), json!(created_since));
    }
    if !since.is_empty() {
        out.insert("since_the_checkpoint".into(), json!(since.join(" ")));
    }
    Ok(out)
}

fn list(layout: &Layout, session_id: &str) -> Result<Map<String, Value>, String> {
    let snapshots = load(layout, session_id)?;
    let rows: Vec<Value> = snapshots
        .iter()
        .map(|s| {
            json!({
                "name": s["name"],
                "scope": s["scope"],
                "created_ts": s["created_ts"],
                "snapshot_id": s["snapshot_id"],
                "files": s["files"].as_array().map(Vec::len).unwrap_or(0),
            })
        })
        .collect();

    let mut out = Map::new();
    out.insert("snapshots".into(), Value::Array(rows));
    Ok(out)
}

fn named(args: &Map<String, Value>) -> Result<&str, String> {
    args.get("name")
        .and_then(Value::as_str)
        .filter(|n| !n.is_empty())
        .ok_or_else(|| "Snapshot: `name` is required for capture and restore.".to_string())
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
}

fn index(layout: &Layout, session_id: &str) -> PathBuf {
    layout.session(session_id).join("snapshots.json")
}

fn load(layout: &Layout, session_id: &str) -> Result<Vec<Value>, String> {
    let path = index(layout, session_id);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("Snapshot: {} is not readable: {e}", path.display()))?;
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Array(items)) => Ok(items),
        _ => Err(format!(
            "Snapshot: {} is not a snapshot index. The operator removes it to start over; say so.",
            path.display()
        )),
    }
}

fn save(layout: &Layout, session_id: &str, snapshots: &[Value]) -> Result<(), String> {
    let path = index(layout, session_id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Snapshot: cannot create {}: {e}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(&Value::Array(snapshots.to_vec()))
        .map_err(|e| format!("Snapshot: {e}"))?;
    crate::storage::atomic::write_replace(
        &path,
        text.as_bytes(),
        crate::storage::perms::Policy::configured_for_operator(),
        crate::storage::perms::Class::Data,
    )
    .map_err(|e| format!("Snapshot: cannot write {}: {e}", path.display()))
}

fn cannot_be_written_back(cwd: &Path, target: &Path) -> Option<String> {
    match std::fs::symlink_metadata(target) {
        Ok(meta) if meta.is_dir() => return crate::storage::obstacle::refuse(Some("is now a directory. Move it aside first".to_string())),
        Ok(meta) if meta.file_type().is_symlink() => {
            return crate::storage::obstacle::refuse(Some("is now a symbolic link. Remove the link first".to_string()));
        }
        Ok(meta) if !meta.is_file() => {
            return crate::storage::obstacle::refuse(Some("is no longer a regular file. Move it aside first".to_string()));
        }
        Ok(_) => match crate::storage::atomic::open_regular_file(target, true) {
            Err(err) if err.kind() == std::io::ErrorKind::InvalidData => {
                return crate::storage::obstacle::refuse(Some("is no longer a regular file. Move it aside first".to_string()));
            }
            Err(err) => return Some(format!("cannot be read ({err}). Restore its permissions first")),
            Ok(_) => {}
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Some(format!("cannot be examined ({err})")),
    }
    let mut above = target.parent();
    while let Some(dir) = above.filter(|dir| dir.starts_with(cwd) && *dir != cwd) {
        match std::fs::symlink_metadata(dir) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return crate::storage::obstacle::refuse(Some(format!("is under {}, which is now a symbolic link. Remove the link first", dir.display())));
            }
            Ok(meta) if !meta.is_dir() => {
                return crate::storage::obstacle::refuse(Some(format!("is under {}, which is now a file. Move it aside first", dir.display())));
            }
            _ => {}
        }
        above = dir.parent();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_swapped_for_a_link_after_it_was_typed_is_not_walked_by_the_snapshot() {
        let root = crate::storage::scratch::root().join(format!("snapshot-swap-{}", crate::session::live::new_id()));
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
        let mut before = Vec::new();
        let listed = collect(&project, &mut before, A_CAPTURE_PAST_THE_DEPTH);
        let mut walked = Vec::new();
        let swapped = crate::storage::listing::with_a_change_after_typing(&project.join("kept"), swap(&project.join("kept"), &elsewhere), || collect(&project, &mut walked, A_CAPTURE_PAST_THE_DEPTH));
        let _ = std::fs::remove_dir_all(&root);
        assert!(listed.is_ok() && before == vec![project.join("kept").join("own.txt")], "the control failed: the snapshot did not collect the project's own file before the swap: {listed:?} {before:?}");
        assert!(!walked.iter().any(|path| path.ends_with("planted.txt")), "the snapshot collected a file through a folder swapped for a link after it was typed: {walked:?}");
        assert!(matches!(&swapped, Err(why) if why.contains("kept") && why.contains("is not readable")), "the swapped folder was walked or passed over in silence: {swapped:?}");
    }

    #[test]
    fn the_snapshot_refuses_a_tree_deeper_than_it_walks_and_says_how_deep() {
        let root = crate::storage::scratch::root().join(format!("snapshot-depth-{}", crate::session::live::new_id()));
        let project = root.join("project");
        let mut at_the_limit = project.clone();
        for _ in 0..FOLDERS_DEEP_A_SNAPSHOT_WALKS { at_the_limit.push("d"); }
        std::fs::create_dir_all(&at_the_limit).unwrap();
        std::fs::write(at_the_limit.join("bottom.txt"), "bottom").unwrap();
        let mut within = Vec::new();
        let listed = collect(&project, &mut within, A_CAPTURE_PAST_THE_DEPTH);
        std::fs::create_dir_all(at_the_limit.join("d")).unwrap();
        let mut past = Vec::new();
        let refused = collect(&project, &mut past, A_CAPTURE_PAST_THE_DEPTH);
        let mut restored = Vec::new();
        let after_a_restore = collect(&project, &mut restored, A_RESTORE_PAST_THE_DEPTH);
        let _ = std::fs::remove_dir_all(&root);
        assert!(listed.is_ok() && within == vec![at_the_limit.join("bottom.txt")], "the control failed: the snapshot did not collect a file at its folder depth: {listed:?} {within:?}");
        assert!(matches!(&refused, Err(why) if why.contains(&format!("more than {FOLDERS_DEEP_A_SNAPSHOT_WALKS} folders deep")) && why.contains("Move that tree out")), "the snapshot walked past its folder depth, holding a folder open and a call frame for every level: {:?}", refused.as_ref().map(|()| past.len()));
        assert!(matches!(&after_a_restore, Err(why) if why.contains(&format!("more than {FOLDERS_DEEP_A_SNAPSHOT_WALKS} folders deep")) && why.contains("were not checked") && !why.contains("snapshot a project")), "a restore that met the folder depth gave capture advice instead of saying what the restore could not check: {after_a_restore:?}");
    }

    #[test]
    fn the_snapshot_does_not_walk_a_project_folder_that_is_a_link() {
        let root = crate::storage::scratch::root().join(format!("snapshot-top-link-{}", crate::session::live::new_id()));
        let (project, elsewhere) = (root.join("project"), root.join("elsewhere"));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(project.join("own.txt"), "own").unwrap();
        std::fs::write(elsewhere.join("planted.txt"), "planted").unwrap();
        let mut own = Vec::new();
        let listed = collect(&project, &mut own, A_CAPTURE_PAST_THE_DEPTH);
        let mut walked = Vec::new();
        let swapped = crate::storage::listing::with_a_change_after_typing(&project, {
            let (project, elsewhere) = (project.clone(), elsewhere.clone());
            move || {
                std::fs::rename(&project, project.with_file_name("project-moved")).unwrap();
                std::os::unix::fs::symlink(&elsewhere, &project).unwrap();
            }
        }, || { crate::storage::listing::a_change_due_after_typing(&project); collect(&project, &mut walked, A_CAPTURE_PAST_THE_DEPTH) });
        let _ = std::fs::remove_dir_all(&root);
        assert!(listed.is_ok() && own == vec![project.join("own.txt")], "the control failed: the snapshot did not collect the project's own file: {listed:?} {own:?}");
        assert!(!walked.iter().any(|path| path.ends_with("planted.txt")), "the snapshot collected files through a project folder that was swapped for a link: {walked:?}");
        assert!(matches!(&swapped, Err(why) if why.contains("is not readable")), "a project folder swapped for a link was walked or passed over in silence: {swapped:?}");
    }

    #[test]
    fn does_the_snapshot_guard_bound_all_session_captures() {
        let below = vec![json!({"files":[{"size":MAX_BYTES}]})];
        assert!(snapshot_room(&below, MAX_BYTES).is_ok());
        let full = vec![json!({"files":[{"size":MAX_SESSION_BYTES}]})];
        assert!(snapshot_room(&full, 1).unwrap_err().contains("session"));
    }

    #[test]
    fn a_status_git_could_not_give_is_not_reported_as_clean() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-snapshot-status-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let done = std::process::Command::new("git").args(args).current_dir(&dir).output().expect("git runs");
            assert!(done.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&done.stderr));
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "gate@example.invalid"]);
        git(&["config", "user.name", "gate"]);
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "a"]);
        let egress = crate::security::egress::Allowlist::default();
        let (clean, _) = git_state(&dir, crate::sandbox::run::Posture::default(), &egress);
        assert!(
            clean["committed_state"].as_str().is_some_and(|said| said.ends_with(", clean")),
            "the control failed: a clean tree was not reported clean: {clean}"
        );

        std::fs::write(dir.join(".git").join("index"), "not an index").unwrap();
        let (state, _) = git_state(&dir, crate::sandbox::run::Posture::default(), &egress);
        let said = state["committed_state"].as_str().unwrap_or_default().to_string();
        assert!(
            !said.ends_with(", clean") && said.contains("git status"),
            "a tree whose status git could not give was reported as: {said}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_detached_head_is_said_to_be_detached_and_not_named_as_a_branch() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-snapshot-detached-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let done = std::process::Command::new("git").args(args).current_dir(&dir).output().expect("git runs");
            assert!(done.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&done.stderr));
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "gate@example.invalid"]);
        git(&["config", "user.name", "gate"]);
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "a"]);
        let egress = crate::security::egress::Allowlist::default();
        let (on_a_branch, _) = git_state(&dir, crate::sandbox::run::Posture::default(), &egress);
        git(&["checkout", "-q", "--detach"]);
        let (detached, _) = git_state(&dir, crate::sandbox::run::Posture::default(), &egress);
        let _ = std::fs::remove_dir_all(&dir);
        let said = detached["committed_state"].as_str().unwrap_or_default().to_string();
        assert!(said.contains("detached"), "a detached HEAD was named as if it were a branch: {said}");
        assert!(
            !on_a_branch["committed_state"].as_str().unwrap_or_default().contains("detached"),
            "the control: a branch was called detached: {on_a_branch}"
        );
    }

    #[test]
    fn a_capture_runs_no_program_the_repository_names_and_says_when_there_are_no_commits() {
        let dir = crate::storage::scratch::root().join(format!("resolute-snapshot-quiet-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let done = std::process::Command::new("git").args(args).current_dir(&dir).output().expect("git runs");
            assert!(done.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&done.stderr));
        };
        let egress = crate::security::egress::Allowlist::default();
        git(&["init", "-q"]);
        let (unborn, _) = git_state(&dir, crate::sandbox::run::Posture::default(), &egress);
        let said = unborn["committed_state"].as_str().unwrap_or_default().to_string();
        assert!(
            said.contains("no commits yet") && !said.contains("not a git repository"),
            "a repository with no commits was reported as: {said}"
        );
        git(&["config", "user.email", "gate@example.invalid"]);
        git(&["config", "user.name", "gate"]);
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "a"]);
        let monitor = dir.join("monitor");
        std::fs::write(&monitor, "#!/bin/sh\nprintf ran >> \"$(dirname \"$0\")/monitor-ran\"\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&monitor, std::fs::Permissions::from_mode(0o755)).unwrap();
        git(&["config", "core.fsmonitor", &monitor.display().to_string()]);
        let (captured, _) = git_state(&dir, crate::sandbox::run::Posture::default(), &egress);
        let quiet = !dir.join("monitor-ran").exists();
        let _ = std::process::Command::new("git").args(["status", "--porcelain"]).current_dir(&dir).output();
        let control = dir.join("monitor-ran").exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(captured["head"].is_string(), "the control failed: the commit was not read: {captured}");
        assert!(control, "the control failed: a plain git status never ran the planted monitor");
        assert!(quiet, "a Snapshot capture ran the program the repository names as its fsmonitor");
    }

    #[test]
    fn a_snapshot_keeps_the_receipt_of_a_settings_read_that_met_the_process_limit() {
        let dir = crate::storage::scratch::root().join(format!("snapshot-settings-limit-{}", crate::session::live::new_id()));
        std::fs::create_dir(&dir).unwrap();
        assert!(std::process::Command::new("git").args(["init", "-q"]).current_dir(&dir).status().unwrap().success());
        assert!(std::process::Command::new("git").args(["-c", "core.hooksPath=/dev/null", "-c", "commit.gpgSign=false", "-c", "user.name=fixture", "-c", "user.email=fixture@example.test", "commit", "--allow-empty", "-qm", "initial"]).current_dir(&dir).status().unwrap().success());
        let posture = crate::sandbox::run::Posture { sandboxed: false, waiver: Default::default() };
        let (control, _) = git_state(&dir, posture, &crate::security::egress::Allowlist::default());
        assert!(control["head"].is_string() && control["resource_limits"].as_array().is_some_and(Vec::is_empty), "the ordinary capture failed or already holds a receipt: {control}");
        crate::sandbox::run::INJECTED_BREACH.with(|held| *held.borrow_mut() = Some(crate::sandbox::cgroup::Breach { limit: crate::sandbox::cgroup::Limit::Pids, limit_value: "16".into(), current_value: "1".into() }));
        let (measured, _) = git_state(&dir, posture, &crate::security::egress::Allowlist::default());
        crate::sandbox::run::INJECTED_BREACH.with(|held| held.borrow_mut().take());
        assert!(measured["head"].is_string(), "the capture was lost: {measured}");
        assert_eq!(measured["resource_limits"].as_array().map_or(0, Vec::len), 1, "the settings read's process-limit receipt was dropped: {measured}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn git_state_says_which_line_refused_it_rather_than_reporting_no_repository() {
        let (state, _killed) = git_state(
            std::path::Path::new("."),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        );
        let said = state["committed_state"].as_str().unwrap_or_default();
        assert!(
            !said.is_empty(),
            "the committed state is empty, so nothing here says what it reports"
        );
        match crate::sandbox::manifest::check_exec("Snapshot", "git").is_err() {
            true => {
                assert!(said.contains("permission manifest"), "{said}");
                assert!(!said.contains("not a git repository"), "{said}");
            }
            false => assert!(
                !said.contains("permission manifest"),
                "the manifest permits this command and the state blames the \
                 manifest, so a refusal is being reported for a reason that is \
                 not the one that happened: {said}"
            ),
        }
    }

    #[test]
    fn the_three_git_subcommands_are_the_whole_grant() {
        let source = include_str!("snapshot.rs");
        let product = crate::reachability::strip_test_blocks(source);
        let product = product.as_str();

        let calls: Vec<&str> = product
            .match_indices("run(&[")
            .map(|(at, _)| {
                let rest = &product[at..];
                let end = rest
                    .find("])")
                    .expect("an unterminated run(&[ argument list");
                &rest[..end + 2]
            })
            .collect();
        assert_eq!(
            calls.len(),
            3,
            "Snapshot makes {} git calls and the grant covers exactly three: {calls:?}",
            calls.len()
        );
        for expected in [
            r#"run(&["rev-parse", "HEAD"])"#,
            r#"run(&["rev-parse", "--abbrev-ref", "HEAD"])"#,
            r#"run(&["status", "--porcelain"])"#,
        ] {
            assert!(
                calls.contains(&expected),
                "the three pinned git calls are the whole grant and `{expected}` is not \
                 among what the code runs: {calls:?}"
            );
        }

        for destructive in ["reset", "checkout", "clean", "push", "commit", "rm"] {
            assert!(
                !calls.iter().any(|call| call.contains(destructive)),
                "Snapshot is a NEUTRAL-class tool on capture and `git {destructive}` is \
                 not: {calls:?}"
            );
        }
    }

    struct Fixture {
        home: PathBuf,
        project: PathBuf,
    }

    impl Fixture {
        fn new(tag: &str) -> Fixture {
            let base = crate::storage::scratch::root().join(format!(
                "resolute-snapshot-{tag}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&base);
            let home = base.join("home");
            let project = base.join("project");
            std::fs::create_dir_all(&home).unwrap();
            std::fs::create_dir_all(&project).unwrap();
            Fixture { home, project }
        }

        fn layout(&self) -> Layout {
            Layout::at(&self.home)
        }

        fn session_wrote(&self, rel: &str, content: &str) {
            let path = self.project.join(rel);
            let before = std::fs::read(&path).ok().map(|held| crate::events::log::sha256_hex(&held));
            std::fs::write(&path, content).unwrap();
            let events = self.layout().session_events("s_test");
            std::fs::create_dir_all(events.parent().unwrap()).unwrap();
            let seq = std::fs::read_to_string(&events).map(|held| held.lines().count() as u64).unwrap_or(0);
            let row = json!({"path": path.display().to_string(), "before_hash": before, "after_hash": crate::events::log::sha256_hex(content.as_bytes())});
            let payload = json!({"tool": "Write", "call_id": format!("c{seq}"), "success": true, "result": {crate::session::history::FILES_WRITTEN: [row]}});
            let event = crate::events::Event::new(seq, crate::events::clock::iso8601(0), "s_test", "tool_result", payload.as_object().cloned().unwrap());
            let mut held = std::fs::read_to_string(&events).unwrap_or_default();
            held.push_str(&format!("{}\n", event.to_json()));
            std::fs::write(&events, held).unwrap();
        }

        fn session_deleted(&self, rel: &str) {
            let path = self.project.join(rel);
            let before = crate::events::log::sha256_hex(&std::fs::read(&path).unwrap());
            std::fs::remove_file(&path).unwrap();
            let events = self.layout().session_events("s_test");
            std::fs::create_dir_all(events.parent().unwrap()).unwrap();
            let seq = std::fs::read_to_string(&events).map(|held| held.lines().count() as u64).unwrap_or(0);
            let row = json!({"path": path.display().to_string(), "before_hash": before, "after_hash": ""});
            let payload = json!({"tool": "Bash", "call_id": format!("c{seq}"), "success": true, "result": {crate::session::history::FILES_WRITTEN: [row]}});
            let event = crate::events::Event::new(seq, crate::events::clock::iso8601(0), "s_test", "tool_result", payload.as_object().cloned().unwrap());
            let mut held = std::fs::read_to_string(&events).unwrap_or_default();
            held.push_str(&format!("{}\n", event.to_json()));
            std::fs::write(&events, held).unwrap();
        }

        fn go(&self, args: Value) -> Result<Map<String, Value>, String> {
            run(
                &self.layout(),
                "s_test",
                Policy::from_config(None).unwrap(),
                args.as_object().unwrap(),
                &self.project,
                crate::sandbox::run::Posture::default(),
                &crate::security::egress::Allowlist::default(),
            )
            .map(|p| p.result)
            .map_err(|f| f.message)
        }
    }

    #[test]
    fn a_snapshot_does_not_capture_files_through_directory_or_file_links() {
        let f = Fixture::new("capture-links");
        let outside = f.home.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret"), "outside bytes").unwrap();
        std::fs::write(f.project.join("chosen"), "chosen bytes").unwrap();
        std::os::unix::fs::symlink(&outside, f.project.join("directory-link")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret"), f.project.join("file-link")).unwrap();
        let captured = f.go(json!({"action":"capture","name":"chosen","scope":"files"})).unwrap();
        assert_eq!(captured["summary"]["files_captured"], json!(1), "the capture followed a link");
    }

    #[test]
    fn a_checked_snapshot_source_is_not_reopened_through_a_replacement_link() {
        let f = Fixture::new("capture-replaced-link");
        let chosen = f.project.join("chosen");
        let outside = f.home.join("outside");
        std::fs::write(&chosen, "chosen bytes").unwrap();
        std::fs::write(&outside, "outside bytes").unwrap();
        let result = capture_checked(&f.layout(), "s_test", Policy::default(), json!({"action":"capture","name":"chosen","scope":"files"}).as_object().unwrap(), &f.project, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default(), &|| {
            std::fs::remove_file(&chosen).unwrap();
            std::os::unix::fs::symlink(&outside, &chosen).unwrap();
        });
        let hash = crate::events::log::sha256_hex(b"outside bytes");
        assert!(!f.layout().session_blob("s_test", &hash).exists(), "an outside source was cached");
        assert!(result.is_err(), "a replacement link was captured");
    }

    #[test]
    fn an_edit_landing_between_the_check_and_the_write_is_not_overwritten() {
        let f = Fixture::new("edit-in-the-window");
        std::fs::write(f.project.join("a.txt"), "one").unwrap();
        std::fs::write(f.project.join("b.txt"), "two").unwrap();
        f.go(json!({"action": "capture", "name": "x", "scope": "files"})).unwrap();
        f.session_wrote("a.txt", "the session's write to a");
        f.session_wrote("b.txt", "the session's write to b");
        let late = f.project.join("b.txt");
        let result = restore_checked(&f.layout(), "s_test", Policy::default(), json!({"action":"restore","name":"x"}).as_object().unwrap(), &f.project, &|| {
            std::fs::write(&late, "an edit after the check").unwrap();
        });
        let b = std::fs::read_to_string(f.project.join("b.txt")).unwrap();
        let why = result.expect_err("a restore overwrote an edit that landed after its check");
        assert_eq!(b, "an edit after the check", "the late edit was overwritten");
        assert!(why.message.contains("b.txt") && why.message.contains("Already restored before it: "), "the refusal does not name the file or what was restored before it: {why}");
        let partial = why.partial.expect("a restore that stopped partway carries no record of what it already restored");
        let written = partial[crate::session::history::FILES_WRITTEN].as_array().expect("no files_written for the file restored before the stop");
        assert_eq!(written.len(), 1, "{partial:?}");
        assert!(written[0]["path"].as_str().is_some_and(|path| path.ends_with("a.txt")), "{partial:?}");
        assert_eq!(written[0]["before_hash"].as_str().map(str::to_string), Some(crate::events::log::sha256_hex(b"the session's write to a")), "the record does not keep what a.txt held, so undo cannot put it back: {partial:?}");
        assert_eq!(partial["stopped_at"], json!("b.txt"));
        assert_eq!(partial["files_reverted"], json!(1));
    }

    #[test]
    fn a_snapshot_restore_does_not_cache_outside_content_after_its_destination_check() {
        let f = Fixture::new("restore-replaced-link");
        let chosen = f.project.join("chosen");
        let outside = f.home.join("outside");
        std::fs::write(&chosen, "chosen bytes").unwrap();
        std::fs::write(&outside, "outside bytes").unwrap();
        f.go(json!({"action":"capture","name":"chosen","scope":"files"})).unwrap();
        let result = restore_checked(&f.layout(), "s_test", Policy::default(), json!({"action":"restore","name":"chosen"}).as_object().unwrap(), &f.project, &|| {
            std::fs::remove_file(&chosen).unwrap();
            std::os::unix::fs::symlink(&outside, &chosen).unwrap();
        });
        let hash = crate::events::log::sha256_hex(b"outside bytes");
        assert!(result.is_err());
        assert!(!f.layout().session_blob("s_test", &hash).exists(), "the restore cached a file outside the checked project");
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "outside bytes");
    }

    #[test]
    fn a_restore_refuses_a_file_someone_else_changed_since_the_capture_and_writes_nothing() {
        let f = Fixture::new("someone-else");
        std::fs::write(f.project.join("a.txt"), "one").unwrap();
        std::fs::write(f.project.join("b.txt"), "two").unwrap();
        f.go(json!({"action": "capture", "name": "x", "scope": "files"})).unwrap();
        std::fs::write(f.project.join("a.txt"), "the operator's own edit").unwrap();
        f.session_wrote("b.txt", "the session's write");
        let refused = f.go(json!({"action": "restore", "name": "x"}));
        let a = std::fs::read_to_string(f.project.join("a.txt")).unwrap();
        let b = std::fs::read_to_string(f.project.join("b.txt")).unwrap();
        let why = refused.expect_err("a restore overwrote a change someone else made since the capture");
        assert!(why.contains("a.txt") && !why.contains("b.txt") && why.contains("resolute undo") && why.contains("Nothing was restored"), "the refusal does not name the file someone else changed, or how they restore it: {why}");
        assert_eq!(a, "the operator's own edit", "the other person's change was overwritten");
        assert_eq!(b, "the session's write", "a file was restored although the restore was refused");
    }

    #[test]
    fn a_restore_over_only_this_sessions_own_writes_proceeds() {
        let f = Fixture::new("own-writes");
        std::fs::write(f.project.join("a.txt"), "one").unwrap();
        f.go(json!({"action": "capture", "name": "x", "scope": "files"})).unwrap();
        f.session_wrote("a.txt", "the session's write");
        f.session_wrote("a.txt", "the session's second write");
        let out = f.go(json!({"action": "restore", "name": "x"})).expect("a restore over the session's own writes was refused");
        assert_eq!(out["files_reverted"], json!(1));
        assert_eq!(std::fs::read_to_string(f.project.join("a.txt")).unwrap(), "one");
    }

    #[test]
    fn the_repair_a_corrupt_cache_refusal_names_works() {
        let f = Fixture::new("blob-repaired");
        std::fs::write(f.project.join("a.txt"), "one").unwrap();
        f.go(json!({"action": "capture", "name": "x", "scope": "files"})).unwrap();
        let blob = f.layout().session_blob("s_test", &crate::events::log::sha256_hex(b"one"));
        std::fs::write(&blob, "planted").unwrap();
        f.session_wrote("a.txt", "the session's write");
        let refused = f.go(json!({"action": "restore", "name": "x"})).err().unwrap_or_default();
        assert!(refused.contains(&blob.display().to_string()) && refused.contains("capture a new checkpoint"), "the refusal did not name the cache file or the repair: {refused}");
        std::fs::write(f.project.join("a.txt"), "one").unwrap();
        f.go(json!({"action": "capture", "name": "y", "scope": "files"})).unwrap();
        assert_eq!(std::fs::read_to_string(&blob).unwrap(), "one", "a new capture of the same content left the corrupt cache file as it was");
        f.session_wrote("a.txt", "a later write");
        let repaired = f.go(json!({"action": "restore", "name": "y"}));
        assert!(repaired.is_ok() && std::fs::read_to_string(f.project.join("a.txt")).unwrap() == "one", "the repair the refusal names did not make the checkpoint restore: {repaired:?}");
    }

    #[test]
    fn a_file_that_still_holds_its_capture_is_restored_without_its_cache() {
        let f = Fixture::new("blob-unneeded");
        std::fs::write(f.project.join("a.txt"), "one").unwrap();
        std::fs::write(f.project.join("b.txt"), "two").unwrap();
        f.go(json!({"action": "capture", "name": "x", "scope": "files"})).unwrap();
        f.session_wrote("a.txt", "the session's write");
        let control = f.go(json!({"action": "restore", "name": "x"}));
        assert!(control.is_ok() && std::fs::read_to_string(f.project.join("a.txt")).unwrap() == "one", "the control failed: an intact checkpoint did not restore: {control:?}");
        std::fs::write(f.layout().session_blob("s_test", &crate::events::log::sha256_hex(b"two")), "planted").unwrap();
        f.session_wrote("a.txt", "a later write");
        let restored = f.go(json!({"action": "restore", "name": "x"}));
        assert!(restored.is_ok(), "a damaged cache file for b.txt, which still holds what was captured, refused the restore: {restored:?}");
        assert_eq!(std::fs::read_to_string(f.project.join("a.txt")).unwrap(), "one", "the changed file was not restored beside one that needed no cache");
        assert_eq!(std::fs::read_to_string(f.project.join("b.txt")).unwrap(), "two", "the file that still held its capture was changed by the restore");
        let said = restored.map(|out| serde_json::Value::Object(out).to_string()).unwrap_or_default();
        assert!(!said.contains("left in place"), "a file that still held its capture was reported as one the restore left: {said}");
    }

    #[test]
    fn a_cached_content_changed_after_the_capture_is_not_restored() {
        let restore_after = |tag: &str, planted: Option<&str>| {
            let f = Fixture::new(tag);
            std::fs::write(f.project.join("a.txt"), "one").unwrap();
            f.go(json!({"action": "capture", "name": "x", "scope": "files"})).unwrap();
            f.session_wrote("a.txt", "the session's write");
            if let Some(planted) = planted {
                std::fs::write(f.layout().session_blob("s_test", &crate::events::log::sha256_hex(b"one")), planted).unwrap();
            }
            let restored = f.go(json!({"action": "restore", "name": "x"}));
            (restored, std::fs::read_to_string(f.project.join("a.txt")).unwrap())
        };
        let (control, control_left) = restore_after("blob-intact", None);
        let (changed, changed_left) = restore_after("blob-changed", Some("planted"));
        assert!(control.is_ok() && control_left == "one", "the control failed: an intact checkpoint did not restore: {control:?}, left {control_left:?}");
        let said = changed.as_ref().err().map(|why| why.to_string()).unwrap_or_default();
        assert_eq!(changed_left, "the session's write", "a checkpoint whose cached content was changed after the capture was restored from the changed content: {changed:?}");
        assert!(said.contains("no longer matches the hash") && said.contains("Nothing was restored") && said.contains("capture a new checkpoint"), "the refusal did not say the cache changed or who restores it: {said}");
    }

    #[test]
    fn capture_stores_content_and_restore_puts_it_back() {
        let f = Fixture::new("roundtrip");
        std::fs::write(f.project.join("a.txt"), "original").unwrap();

        let out = f
            .go(json!({"action": "capture", "name": "before", "scope": "files"}))
            .unwrap();
        assert!(out["snapshot_id"].as_str().unwrap().starts_with("snap_"));
        assert_eq!(out["summary"]["files_captured"], json!(1));

        f.session_wrote("a.txt", "changed");
        let out = f
            .go(json!({"action": "restore", "name": "before"}))
            .unwrap();
        assert_eq!(out["files_reverted"], json!(1));
        assert_eq!(
            std::fs::read_to_string(f.project.join("a.txt")).unwrap(),
            "original"
        );
    }

    #[test]
    fn a_restore_after_the_head_moved_says_so() {
        let f = Fixture::new("headmoved");
        let git = |args: &[&str]| {
            let done = std::process::Command::new("git").args(args).current_dir(&f.project).output().expect("git runs");
            assert!(done.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&done.stderr));
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "gate@example.invalid"]);
        git(&["config", "user.name", "gate"]);
        git(&["config", "commit.gpgsign", "false"]);
        std::fs::write(f.project.join("a.txt"), "original").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "a"]);
        f.go(json!({"action": "capture", "name": "before", "scope": "all"})).unwrap();
        f.session_wrote("a.txt", "edited");
        let unmoved = f.go(json!({"action": "restore", "name": "before"})).unwrap();
        f.session_wrote("a.txt", "committed later");
        git(&["commit", "-q", "-am", "b"]);
        let moved = f.go(json!({"action": "restore", "name": "before"})).unwrap();
        assert!(unmoved.get("note").is_none(), "the control failed: a restore on the same HEAD said it moved: {unmoved:?}");
        let note = moved.get("note").and_then(Value::as_str).unwrap_or_default();
        assert!(note.contains("moved since this checkpoint"), "files from one commit were laid over another and nothing said so: {moved:?}");
    }

    #[test]
    fn a_restore_in_the_middle_of_a_merge_says_so() {
        let f = Fixture::new("midmerge");
        std::fs::create_dir_all(f.project.join(".git")).unwrap();
        std::fs::write(f.project.join("a.txt"), "original").unwrap();
        f.go(json!({"action": "capture", "name": "before", "scope": "files"})).unwrap();
        f.session_wrote("a.txt", "edited");
        let quiet = f.go(json!({"action": "restore", "name": "before"})).unwrap();
        assert!(quiet.get("note").is_none(), "the control failed: a restore with no merge said one: {quiet:?}");
        std::fs::write(f.project.join(".git/MERGE_HEAD"), "0123456789abcdef0123456789abcdef01234567\n").unwrap();
        f.session_wrote("a.txt", "<<<<<<< conflicted");
        let merging = f.go(json!({"action": "restore", "name": "before"})).unwrap();
        let note = merging.get("note").and_then(Value::as_str).unwrap_or_default();
        assert!(note.contains("middle of a merge"), "a restore over a merge in progress said nothing: {merging:?}");
    }

    #[test]
    fn a_restore_from_another_directory_than_the_capture_writes_nothing() {
        let f = Fixture::new("moved");
        std::fs::write(f.project.join("a.txt"), "original").unwrap();
        f.go(json!({"action": "capture", "name": "before", "scope": "files"})).unwrap();
        let elsewhere = f.project.parent().unwrap().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let moved = run(
            &f.layout(),
            "s_test",
            Policy::from_config(None).unwrap(),
            json!({"action": "restore", "name": "before"}).as_object().unwrap(),
            &elsewhere,
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .map(|p| p.result)
        .map_err(|f| f.message);
        let refused = moved.expect_err("a restore from another directory went ahead");
        assert!(refused.contains("captured in") && refused.contains("Nothing was restored"), "{refused}");
        assert!(!elsewhere.join("a.txt").exists(), "the checkpoint was written into a different tree");
        f.session_wrote("a.txt", "changed");
        assert!(f.go(json!({"action": "restore", "name": "before"})).is_ok(), "the control failed: a restore where it was captured was refused");
    }

    #[test]
    fn a_file_that_became_a_directory_a_link_or_sits_under_a_file_is_found_before_anything_is_written() {
        for (case, change) in [("a directory", 0), ("a symbolic link", 1), ("under a file", 2)] {
            let f = Fixture::new(&format!("precheck-{change}"));
            std::fs::write(f.project.join("a.txt"), "a original").unwrap();
            std::fs::create_dir_all(f.project.join("sub")).unwrap();
            std::fs::write(f.project.join("sub/z.txt"), "z original").unwrap();
            f.go(json!({"action": "capture", "name": "before", "scope": "files"})).unwrap();
            std::fs::write(f.project.join("a.txt"), "a changed").unwrap();
            match change {
                0 => {
                    std::fs::remove_file(f.project.join("sub/z.txt")).unwrap();
                    std::fs::create_dir(f.project.join("sub/z.txt")).unwrap();
                }
                1 => {
                    std::fs::remove_file(f.project.join("sub/z.txt")).unwrap();
                    std::os::unix::fs::symlink(f.project.join("a.txt"), f.project.join("sub/z.txt")).unwrap();
                }
                _ => {
                    std::fs::remove_dir_all(f.project.join("sub")).unwrap();
                    std::fs::write(f.project.join("sub"), "now a file").unwrap();
                }
            }
            let said = f.go(json!({"action": "restore", "name": "before"})).unwrap_err();
            assert!(said.contains("Nothing was restored"), "{case}: {said}");
            assert_eq!(
                std::fs::read_to_string(f.project.join("a.txt")).unwrap(),
                "a changed",
                "{case}: a.txt was put back before the restore found it could not finish: {said}"
            );
        }
    }

    #[test]
    fn a_checkpoint_hash_that_names_a_place_outside_the_cache_is_never_opened() {
        let f = Fixture::new("outsidehash");
        std::fs::write(f.project.join("a.txt"), "a original").unwrap();
        f.go(json!({"action": "capture", "name": "before", "scope": "files"})).unwrap();
        let mut snapshots = super::load(&f.layout(), "s_test").unwrap();
        let climbing = "../../../outside-of-the-cache";
        std::fs::create_dir_all(f.layout().session_blob("s_test", climbing)).unwrap();
        snapshots[0]["files"][0]["hash"] = json!(climbing);
        std::fs::write(super::index(&f.layout(), "s_test"), serde_json::to_vec(&snapshots).unwrap()).unwrap();
        let said = f.go(json!({"action": "restore", "name": "before"})).unwrap_err();
        let _ = std::fs::remove_dir(f.layout().session_blob("s_test", climbing));
        assert!(said.contains("Nothing was restored"), "the control failed: the restore did not refuse: {said}");
        assert!(said.contains("not a content hash"), "a checkpoint hash that is not a content hash was opened outside the session cache: {said}");
    }

    #[test]
    fn a_captured_content_past_the_bound_is_refused_for_its_size_and_names_the_operator() {
        let f = Fixture::new("overblob");
        if crate::sandbox::disk::free_bytes_near(f.layout().root()).expect("fixture free space cannot be measured") < 10_000_000_000 + MAX_BYTES + 1 {
            crate::enforcement::stood_down("an over-bound captured content", Some("the fixture filesystem has less than 10 GB free beyond the restore this row writes only if the bound fails; the operator must free space before measuring"), "this filtered library test after the operator frees scratch space");
            return;
        }
        std::fs::write(f.project.join("a.txt"), "a original").unwrap();
        f.go(json!({"action": "capture", "name": "before", "scope": "files"})).unwrap();
        let mut snapshots = super::load(&f.layout(), "s_test").unwrap();
        let over = MAX_BYTES + 1;
        let hash = crate::events::log::sha256_hex_of(std::io::Read::take(std::io::repeat(0), over)).unwrap();
        std::fs::File::create(f.layout().session_blob("s_test", &hash)).unwrap().set_len(over).unwrap();
        snapshots[0]["files"][0]["hash"] = json!(hash);
        std::fs::write(super::index(&f.layout(), "s_test"), serde_json::to_vec(&snapshots).unwrap()).unwrap();
        let said = f.go(json!({"action": "restore", "name": "before"})).unwrap_err();
        let _ = std::fs::remove_file(f.layout().session_blob("s_test", &hash));
        let kept = std::fs::read_to_string(f.project.join("a.txt")).unwrap();
        assert_eq!(kept, "a original", "the control failed: the restore touched the file");
        assert!(said.contains("Nothing was restored"), "the control failed: the restore did not refuse: {said}");
        assert!(said.contains("larger than the 200MB") && said.contains(&hash) && said.contains("by hand") && !said.contains("no longer in the cache"), "a restore refused for the size of its captured content blamed the cache or named no fix: {said}");
    }

    #[test]
    fn a_captured_content_that_is_a_pipe_refuses_the_restore_and_does_not_hang_it() {
        use std::os::unix::fs::OpenOptionsExt;
        let f = Fixture::new("pipeblob");
        std::fs::write(f.project.join("a.txt"), "a original").unwrap();
        f.go(json!({"action": "capture", "name": "before", "scope": "files"})).unwrap();
        let mut snapshots = super::load(&f.layout(), "s_test").unwrap();
        let hash = crate::events::log::sha256_hex(b"a captured elsewhere");
        let pipe = f.layout().session_blob("s_test", &hash);
        assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success(), "the control failed: no pipe was made");
        snapshots[0]["files"][0]["hash"] = json!(hash);
        std::fs::write(super::index(&f.layout(), "s_test"), serde_json::to_vec(&snapshots).unwrap()).unwrap();
        let (said, heard) = std::sync::mpsc::channel();
        let (home, project) = (f.home.clone(), f.project.clone());
        std::thread::spawn(move || { let _ = said.send(Fixture { home, project }.go(json!({"action": "restore", "name": "before"}))); });
        let answered = heard.recv_timeout(std::time::Duration::from_secs(5));
        if answered.is_err() { let _ = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&pipe); }
        let kept = std::fs::read_to_string(f.project.join("a.txt")).unwrap();
        assert_eq!(kept, "a original", "the restore touched the file");
        assert!(matches!(&answered, Ok(Err(said)) if said.contains("Nothing was restored")), "a restore whose captured content is a pipe in the session cache blocked on it or read it: {answered:?}");
    }

    #[test]
    fn a_restore_whose_file_became_a_pipe_refuses_and_does_not_hang_on_it() {
        use std::os::unix::fs::OpenOptionsExt;
        let f = Fixture::new("pipetarget");
        std::fs::write(f.project.join("a.txt"), "a original").unwrap();
        std::fs::write(f.project.join("b.txt"), "b original").unwrap();
        f.go(json!({"action": "capture", "name": "before", "scope": "files"})).unwrap();
        f.session_wrote("b.txt", "b changed");
        f.go(json!({"action": "restore", "name": "before"})).unwrap();
        let control = std::fs::read_to_string(f.project.join("b.txt")).unwrap();
        std::fs::remove_file(f.project.join("a.txt")).unwrap();
        let pipe = f.project.join("a.txt");
        assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success(), "the control failed: no pipe was made");
        let (said, heard) = std::sync::mpsc::channel();
        let (home, project) = (f.home.clone(), f.project.clone());
        std::thread::spawn(move || { let _ = said.send(Fixture { home, project }.go(json!({"action": "restore", "name": "before"}))); });
        let answered = heard.recv_timeout(std::time::Duration::from_secs(5));
        if answered.is_err() { let _ = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&pipe); }
        let still_a_pipe = std::fs::symlink_metadata(&pipe).is_ok_and(|meta| std::os::unix::fs::FileTypeExt::is_fifo(&meta.file_type()));
        assert_eq!(control, "b original", "the control failed: a restore of an ordinary changed file did not put it back");
        assert!(still_a_pipe, "the restore replaced the pipe the model made");
        assert!(matches!(&answered, Ok(Err(said)) if said.contains("a.txt") && said.contains("no longer a regular file") && said.contains("Move it aside") && said.contains("Nothing was restored")), "a restore whose file was replaced by a pipe blocked on it or did not say how to repair it: {answered:?}");
    }

    #[test]
    fn a_restore_that_cannot_put_back_every_file_puts_back_none() {
        let f = Fixture::new("allornone");
        std::fs::write(f.project.join("a.txt"), "a original").unwrap();
        std::fs::write(f.project.join("z.txt"), "z original").unwrap();
        f.go(json!({"action": "capture", "name": "before", "scope": "files"})).unwrap();
        let snapshots = super::load(&f.layout(), "s_test").unwrap();
        let lost = snapshots[0]["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["path"] == json!("z.txt"))
            .and_then(|entry| entry["hash"].as_str())
            .unwrap()
            .to_string();
        std::fs::remove_file(f.layout().session_blob("s_test", &lost)).unwrap();
        std::fs::write(f.project.join("a.txt"), "a changed").unwrap();
        std::fs::write(f.project.join("z.txt"), "z changed").unwrap();
        let said = f.go(json!({"action": "restore", "name": "before"})).unwrap_err();
        assert!(said.contains("z.txt") && said.contains("Nothing was restored"), "{said}");
        assert_eq!(
            std::fs::read_to_string(f.project.join("a.txt")).unwrap(),
            "a changed",
            "a restore that was going to fail put some files back and not others"
        );
    }

    #[test]
    fn a_file_grown_past_the_limit_since_the_capture_stops_the_restore_before_anything_is_written() {
        let f = Fixture::new("grown");
        std::fs::write(f.project.join("a.txt"), "a original").unwrap();
        std::fs::write(f.project.join("z.log"), "z original").unwrap();
        f.go(json!({"action": "capture", "name": "before", "scope": "files"})).unwrap();
        std::fs::write(f.project.join("a.txt"), "a changed").unwrap();
        std::fs::File::create(f.project.join("z.log")).unwrap().set_len(MAX_BYTES + 1).unwrap();
        let said = f.go(json!({"action": "restore", "name": "before"})).unwrap_err();
        assert!(said.contains("z.log") && said.contains("Nothing was restored"), "{said}");
        assert_eq!(
            std::fs::read_to_string(f.project.join("a.txt")).unwrap(),
            "a changed",
            "the restore wrote files before it reached the one it could not keep for undo"
        );
    }

    #[test]
    fn a_restore_names_the_changes_it_overwrote_and_the_files_it_left() {
        let f = Fixture::new("since");
        std::fs::write(f.project.join("a.txt"), "one").unwrap();
        std::fs::write(f.project.join("b.txt"), "two").unwrap();
        f.go(json!({"action": "capture", "name": "x", "scope": "files"})).unwrap();
        let untouched = f.go(json!({"action": "restore", "name": "x"})).unwrap();
        assert!(
            untouched.get("since_the_checkpoint").is_none(),
            "the control failed: a restore over an untouched tree reported changes since: {untouched:?}"
        );
        f.session_wrote("a.txt", "edited since");
        std::fs::write(f.project.join("c.txt"), "made since").unwrap();
        let out = f.go(json!({"action": "restore", "name": "x"})).unwrap();
        assert_eq!(std::fs::read_to_string(f.project.join("a.txt")).unwrap(), "one");
        assert_eq!(
            out.get("overwrote_changes_since"), Some(&json!(["a.txt"])),
            "a change made since the checkpoint was overwritten and the result does not name it: {out:?}"
        );
        assert_eq!(
            out.get("created_since_and_left"), Some(&json!(["c.txt"])),
            "a file made since the checkpoint was left in place and the result does not name it: {out:?}"
        );
        let said = out.get("since_the_checkpoint").and_then(Value::as_str).unwrap_or_default();
        assert!(
            said.contains("resolute undo") && said.contains("left in place"),
            "the result does not say how to get the overwritten change back, or that new files stayed: {said}"
        );
    }

    #[test]
    fn restoring_an_unchanged_tree_reverts_nothing() {
        let f = Fixture::new("noop");
        std::fs::write(f.project.join("a.txt"), "same").unwrap();
        f.go(json!({"action": "capture", "name": "x", "scope": "files"}))
            .unwrap();
        let out = f.go(json!({"action": "restore", "name": "x"})).unwrap();
        assert_eq!(out["files_reverted"], json!(0));
    }

    #[test]
    fn a_file_created_after_the_capture_is_left_alone() {
        let f = Fixture::new("newfile");
        std::fs::write(f.project.join("a.txt"), "one").unwrap();
        f.go(json!({"action": "capture", "name": "x", "scope": "files"}))
            .unwrap();
        std::fs::write(f.project.join("b.txt"), "new").unwrap();
        f.go(json!({"action": "restore", "name": "x"})).unwrap();
        assert!(
            f.project.join("b.txt").exists(),
            "restore deleted a file the snapshot never captured"
        );
    }

    #[test]
    fn a_deleted_file_comes_back() {
        let f = Fixture::new("deleted");
        std::fs::write(f.project.join("a.txt"), "content").unwrap();
        f.go(json!({"action": "capture", "name": "x", "scope": "files"}))
            .unwrap();
        f.session_deleted("a.txt");
        let out = f.go(json!({"action": "restore", "name": "x"})).unwrap();
        assert_eq!(out["files_reverted"], json!(1));
        assert_eq!(
            std::fs::read_to_string(f.project.join("a.txt")).unwrap(),
            "content"
        );
    }

    #[test]
    fn a_repeated_name_is_refused_rather_than_overwriting_a_checkpoint() {
        let f = Fixture::new("dupe");
        std::fs::write(f.project.join("a.txt"), "x").unwrap();
        f.go(json!({"action": "capture", "name": "x", "scope": "files"}))
            .unwrap();
        let err = f
            .go(json!({"action": "capture", "name": "x", "scope": "files"}))
            .unwrap_err();
        assert!(err.contains("already exists"), "{err}");
    }

    #[test]
    fn skipped_directories_are_not_captured() {
        let f = Fixture::new("skip");
        std::fs::create_dir_all(f.project.join("node_modules/pkg")).unwrap();
        std::fs::write(f.project.join("node_modules/pkg/huge.js"), "x".repeat(1000)).unwrap();
        std::fs::write(f.project.join("a.txt"), "keep").unwrap();
        let out = f
            .go(json!({"action": "capture", "name": "x", "scope": "files"}))
            .unwrap();
        assert_eq!(out["summary"]["files_captured"], json!(1));
    }

    #[test]
    fn list_reports_what_was_captured() {
        let f = Fixture::new("list");
        std::fs::write(f.project.join("a.txt"), "x").unwrap();
        f.go(json!({"action": "capture", "name": "one", "scope": "files"}))
            .unwrap();
        f.go(json!({"action": "capture", "name": "two", "scope": "git"}))
            .unwrap();
        let out = f.go(json!({"action": "list"})).unwrap();
        let rows = out["snapshots"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["name"], json!("one"));
        assert_eq!(rows[1]["scope"], json!("git"));
        assert!(rows[0]["created_ts"].as_str().unwrap().ends_with('Z'));
    }

    #[test]
    fn a_git_scope_capture_holds_no_file_content_and_says_so_on_restore() {
        let f = Fixture::new("gitscope");
        f.go(json!({"action": "capture", "name": "g", "scope": "git"}))
            .unwrap();
        let err = f.go(json!({"action": "restore", "name": "g"})).unwrap_err();
        assert!(err.contains("no file content"), "{err}");
    }

    #[test]
    fn a_directory_with_no_git_says_so_rather_than_failing() {
        let f = Fixture::new("nogit");
        let out = f
            .go(json!({"action": "capture", "name": "g", "scope": "git"}))
            .unwrap();
        let said = out["summary"]["git_committed_state"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if crate::sandbox::manifest::check_exec("Snapshot", "git").is_ok() {
            assert_eq!(said, "not a git repository");
        } else {
            assert!(said.contains("permission manifest"), "{said}");
        }
    }

    #[test]
    fn restoring_an_unknown_name_says_how_to_find_the_right_one() {
        let f = Fixture::new("unknown");
        let err = f
            .go(json!({"action": "restore", "name": "nope"}))
            .unwrap_err();
        assert!(err.contains("no checkpoint named"), "{err}");
        assert!(err.contains("list"), "{err}");
    }

    #[test]
    fn preflight_requires_a_name_for_everything_but_list() {
        assert!(preflight(&json!({"action": "list"})).is_ok());
        let err = preflight(&json!({"action": "capture"})).unwrap_err();
        assert!(err.contains("name"), "{err}");
    }
}

#[cfg(test)]
mod git_marker_tests {
    #[test]
    fn a_pipe_at_the_projects_git_marker_does_not_hold_a_snapshot() {
        let root = crate::storage::scratch::root().join(format!("snapshot-git-pipe-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let marker = root.join(".git");
        let name = std::ffi::CString::new(marker.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a nul-terminated path that this row owns.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let (said, heard) = std::sync::mpsc::channel();
        let project = root.clone();
        std::thread::spawn(move || { let _ = said.send(super::operation_in_progress(&project)); });
        let answered = heard.recv_timeout(std::time::Duration::from_secs(5));
        if answered.is_err() {
            use std::os::unix::fs::OpenOptionsExt;
            drop(std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&marker));
            let _ = heard.recv_timeout(std::time::Duration::from_secs(5));
        }
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(answered, Ok(None), "a named pipe at the project's .git held the snapshot's operation check");
    }
}
