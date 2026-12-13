use crate::storage::Layout;

pub const USAGE: &str =
    "usage: resolute grants list [<session-id>] | show | revoke <id> --session <id>";

pub struct Output {
    pub lines: Vec<String>,
    pub ok: bool,
}

impl Output {
    fn ok(lines: Vec<String>) -> Output {
        Output { lines, ok: true }
    }

    fn failed(message: impl Into<String>) -> Output {
        Output {
            lines: vec![message.into()],
            ok: false,
        }
    }
}

pub fn run(layout: &Layout, args: &[&str]) -> Output {
    let mut out = match args {
        ["show"] => show(layout),
        ["list"] => match newest_session(layout) {
            Some(id) => list(layout, &id),
            None => match crate::storage::listing::read_dir(&layout.sessions()).could_not_look() {
                Some(why) => Output {
                    lines: vec![crate::storage::listing::could_not_look_notice(
                        "The sessions on this machine",
                        why,
                    )],
                    ok: false,
                },
                None => Output::ok(vec![
                    "No sessions yet, so no session grants. `resolute run` starts one."
                        .to_string(),
                ]),
            },
        },
        ["list", id] | ["list", "--session", id] => list(layout, id),
        ["revoke", ..] => Output::failed(
            "usage: resolute grants revoke <id> --session <session-id>. `resolute grants list \
             <session-id>` shows each grant's id.",
        ),
        _ => Output {
            lines: crate::cli::help_cmd::not_a_command("grants", args).into_iter().chain(std::iter::once(USAGE.to_string())).collect(),
            ok: false,
        },
    };
    match args {
        ["show"] if out.ok => {
            out.lines.insert(0, "Standing grants below come from the user config, not other config layers. Session grants are not shown; `resolute grants list [<session-id>]` reads those.".to_string());
            out.lines.extend(canary_grants(layout));
        }
        ["list"] | ["list", _] | ["list", "--session", _] => out.lines.insert(0,
            "This lists recorded session grants only. Always folder approvals are kept as standing grants in user config; `resolute grants show` lists those. Continuous-read canary grants are also shown there. A grant the log records as revoked, cleared or dropped by a resume is left out; one whose session has since ended is still listed. This is what the log records, not a live authorization check.".to_string()),
        _ => {}
    }
    out
}

enum Standing {
    NoConfigFile,
    Read(Vec<crate::sandbox::grants::Grant>),
}

fn standing_in_user_config(layout: &Layout) -> Result<Standing, Output> {
    let text = match crate::storage::atomic::read_regular_text(layout.config()) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Standing::NoConfigFile),
        Err(err) => return Err(Output::failed(format!("{} cannot be read, so its standing grants cannot be listed: {err}", layout.config().display()))),
    };
    let Ok(doc) = text.parse::<toml_edit::DocumentMut>() else {
        return Err(Output::failed("The config file does not parse. `resolute config check` says why."));
    };
    Ok(Standing::Read(crate::sandbox::grants::standing_from_config(&doc)))
}

fn show(layout: &Layout) -> Output {
    let grants = match standing_in_user_config(layout) {
        Ok(Standing::Read(grants)) => grants,
        Ok(Standing::NoConfigFile) => return Output::ok(vec!["No user config file, so no standing grants from that file.".to_string()]),
        Err(refused) => return refused,
    };
    if grants.is_empty() {
        return Output::ok(vec![
            "No standing grants. They live in `[[grants]]` in config and apply to every \
             session."
                .to_string(),
        ]);
    }
    let mut lines = vec![
        format!("{} standing grant(s), from config:", grants.len()),
        String::new(),
    ];
    for grant in &grants {
        let inactive = matches!(grant.scope.class.as_str(), "evidence" | "write") && !crate::sandbox::grants::names_no_location(&grant.scope.glob) && !grant.folder_identity_is_current();
        let status = if inactive { "  inactive until the operator approves a usable scope" } else { "" };
        let omission = grant.filesystem_omission().map(|why| format!("  omitted from filesystem mounts: {why}")).unwrap_or_default();
        lines.push(format!(
            "  {:<20}  {}{}",
            crate::cli::table::cell(&(grant.tool)),
            crate::cli::table::cell(grant.scope.as_str()),
            crate::cli::table::cell(format!("{status}{omission}"))
        ));
    }
    lines.push(String::new());
    lines.push("Standing grants are config-only: Always answers save folder permissions in `[[grants]]`. Edit those entries to change or remove them.".to_string());
    Output::ok(lines)
}

fn held_by_live_canaries(layout: &Layout) -> Vec<(String, crate::sandbox::grants::CanaryGrant)> {
    crate::tools::canary::state::all(layout)
        .into_iter()
        .filter(|canary| canary.active())
        .filter_map(|canary| {
            canary
                .continuous_read_grant()
                .map(|grant| (canary.name.clone(), grant))
        })
        .collect()
}

fn canary_grants(layout: &Layout) -> Vec<String> {
    let held = held_by_live_canaries(layout);
    if held.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![
        String::new(),
        format!(
            "{} continuous-read grant(s), one per live canary:",
            held.len()
        ),
        String::new(),
    ];
    for (name, grant) in &held {
        lines.push(format!(
            "  {:<20}  {}",
            crate::cli::table::cell(name ),
            crate::cli::table::cell(grant.targets.join(", ") )
        ));
    }
    lines.push(String::new());
    lines.push(
        "A canary's grant lasts as long as the canary, not the session that made it. The \
         agent that created it ends it; `resolute canary clean --orphaned` is the \
         operator's backstop for canaries whose agent is gone."
            .to_string(),
    );
    lines
}

const GRANTED_FOR_THE_SESSION: &str = "granted_session";

struct Held {
    tool: String,
    scope: String,
    seq: u64,
    at: String,
}

fn granted_in_session(layout: &Layout, session_id: &str) -> Result<(Vec<Held>, usize), Output> {
    let events = layout.session_events(session_id);
    let text = match crate::storage::atomic::read_regular_text(&events) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(Output::failed(format!(
                "No session `{session_id}`. `resolute sessions` lists them."
            )));
        }
        Err(err) => {
            return Err(Output::failed(format!(
                "Session `{session_id}` is there and its log {} could not be read ({err}), so \
                 its grants cannot be listed. Make the log readable by your account and run \
                 this again.",
                events.display()
            )));
        }
    };

    let mut rows = Vec::new();
    let mut revoked = std::collections::BTreeSet::new();
    let mut unreadable = 0usize;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(event) = crate::events::Event::from_json(line) else {
            unreadable += 1;
            continue;
        };
        if event.event_type == "grant_revoked" {
            if let Some(ended) = event.payload.get("grant_id").and_then(serde_json::Value::as_str) {
                revoked.insert(ended.trim().to_string());
            }
            continue;
        }
        if event.event_type != "perm_grant" {
            continue;
        }
        let decision = event
            .payload
            .get("decision")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if decision != GRANTED_FOR_THE_SESSION {
            continue;
        }
        let said = |key: &str| {
            event
                .payload
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        };
        rows.push(Held {
            tool: said("tool").unwrap_or_else(|| "?".to_string()),
            scope: said("scope").unwrap_or_else(|| "no path to keep".to_string()),
            seq: event.seq,
            at: event.ts.clone(),
        });
    }
    rows.retain(|held| !revoked.contains(&held.seq.to_string()));
    Ok((rows, unreadable))
}

fn list(layout: &Layout, session_id: &str) -> Output {
    let (rows, unreadable) = match granted_in_session(layout, session_id) {
        Ok(read) => read,
        Err(refused) => return refused,
    };
    let not_read = (unreadable > 0).then(|| {
        format!(
            "{unreadable} line(s) of the session log could not be read, so a grant recorded \
             on one of them is not listed here. `resolute sessions verify {session_id}` \
             names them."
        )
    });
    if rows.is_empty() {
        let mut lines = vec![format!("Session {session_id} has no recorded session grants.")];
        lines.extend(not_read);
        return Output::ok(lines);
    }
    let tool_width = rows
        .iter()
        .map(|held| crate::cli::table::cell(&held.tool).display_columns())
        .chain(std::iter::once("TOOL".len()))
        .max()
        .unwrap_or_default();
    let scope_width = rows
        .iter()
        .map(|held| crate::cli::table::cell(&held.scope).display_columns())
        .chain(std::iter::once("SCOPE".len()))
        .max()
        .unwrap_or_default();
    let id_width = rows
        .iter()
        .map(|held| crate::cli::table::cell(held.seq.to_string()).display_columns())
        .chain(std::iter::once("ID".len()))
        .max()
        .unwrap_or_default();
    let mut lines = vec![
        format!(
            "{} session grant(s) in {session_id}; revoke one with `resolute grants revoke <id> --session {session_id}`:",
            rows.len()
        ),
        String::new(),
        format!(
            "{:<id_width$}  {:<tool_width$}  {:<scope_width$}  {}", "ID", "TOOL", "SCOPE", "GRANTED AT"),
    ];
    for held in rows {
        lines.push(format!(
            "{seq:<id_width$}  {tool:<tool_width$}  {scope:<scope_width$}  {at}",
            seq = crate::cli::table::cell(held.seq),
            tool = crate::cli::table::cell(&held.tool),
            scope = crate::cli::table::cell(&held.scope),
            at = crate::cli::table::cell(&held.at)
        ));
    }
    lines.push(String::new());
    lines.push(
        "A call answered once, and one that was denied, are answers rather than \
         grants: `resolute log <id>` has every one of them."
            .to_string(),
    );
    lines.push(format!("`resolute grants revoke <id> --session {session_id}` drops one from the running session."));
    lines.extend(not_read);
    Output::ok(lines)
}

pub fn grants_document(layout: &Layout, args: &[&str]) -> Output {
    let document = match args {
        ["show"] => {
            let standing = match standing_in_user_config(layout) {
                Ok(Standing::Read(grants)) => grants,
                Ok(Standing::NoConfigFile) => Vec::new(),
                Err(refused) => return refused,
            };
            let standing: Vec<serde_json::Value> = standing
                .iter()
                .map(|grant| serde_json::json!({ "tool": grant.tool, "scope": grant.scope.as_str() }))
                .collect();
            let canaries: Vec<serde_json::Value> = held_by_live_canaries(layout)
                .iter()
                .map(|(name, grant)| serde_json::json!({ "canary": name, "targets": grant.targets }))
                .collect();
            serde_json::json!({ "standing": standing, "canaries": canaries })
        }
        ["list"] | ["list", _] | ["list", "--session", _] => {
            let session = match args {
                ["list", id] | ["list", "--session", id] => Some((*id).to_string()),
                _ => newest_session(layout),
            };
            let (rows, unreadable) = match &session {
                Some(id) => match granted_in_session(layout, id) {
                    Ok(read) => read,
                    Err(refused) => return refused,
                },
                None => (Vec::new(), 0),
            };
            let grants: Vec<serde_json::Value> = rows
                .iter()
                .map(|held| serde_json::json!({ "id": the_grant_id_as_listed(held.seq), "tool": held.tool, "scope": held.scope, "granted_at": held.at }))
                .collect();
            serde_json::json!({ "session": session, "grants": grants, "unreadable_lines": unreadable })
        }
        _ => return Output::failed(USAGE),
    };
    Output::ok(vec![document.to_string()])
}

pub(crate) fn the_grant_id_as_listed(seq: u64) -> serde_json::Value {
    serde_json::json!(seq)
}

pub fn session_grants(layout: &Layout, session_id: &str) -> Result<serde_json::Value, String> {
    let (rows, unreadable) =
        granted_in_session(layout, session_id).map_err(|refused| refused.lines.join(" "))?;
    Ok(serde_json::json!({
        "session_id": session_id,
        "grants": rows
            .iter()
            .map(|held| serde_json::json!({ "id": the_grant_id_as_listed(held.seq), "tool": held.tool, "scope": held.scope, "granted_at": held.at }))
            .collect::<Vec<_>>(),
        "unreadable_lines": unreadable,
    }))
}

pub fn newest_session(layout: &Layout) -> Option<String> {
    let mut best: Option<(std::time::SystemTime, String)> = None;
    for entry in crate::storage::listing::read_dir(&layout.sessions()).read_entries() {
        let events = entry.path().join("events.jsonl");
        let Ok(modified) = events.metadata().and_then(|m| m.modified()) else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if best.as_ref().is_none_or(|(t, _)| modified > *t) {
            best = Some((modified, name));
        }
    }
    best.map(|(_, name)| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rig(tag: &str) -> (std::path::PathBuf, Layout) {
        let dir = crate::storage::scratch::root().join(format!(
            "grants-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sessions/s_1")).unwrap();
        (dir.clone(), Layout::at(&dir))
    }

    #[test]
    fn a_line_the_listing_could_not_read_is_counted_and_said() {
        let (dir, layout) = rig("unreadable-line");
        let granted = serde_json::json!({
            "seq": 3, "ts": "2026-01-01T00:00:00Z", "session": "s_1", "type": "perm_grant",
            "payload": {"call_id": "c1", "decision": GRANTED_FOR_THE_SESSION, "operator": "op", "tool": "Write", "scope": "write:./*"}
        });
        std::fs::write(layout.session_events("s_1"), format!("{granted}\nnot an event\n")).unwrap();
        let listed = run(&layout, &["list", "s_1"]).lines.join("\n");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(listed.contains("Write"), "the control: the readable grant is listed: {listed}");
        assert!(
            listed.contains("1 line(s) of the session log could not be read"),
            "the listing passed over a line it could not read and said nothing: {listed}"
        );
    }

    #[test]
    fn a_grant_the_log_records_as_revoked_is_not_listed() {
        let (dir, layout) = rig("revoked-not-listed");
        let granted = |seq: u64, tool: &str| serde_json::json!({
            "seq": seq, "ts": "2026-01-01T00:00:00Z", "session": "s_1", "type": "perm_grant",
            "payload": {"call_id": format!("c{seq}"), "decision": GRANTED_FOR_THE_SESSION, "operator": "op", "tool": tool, "scope": "write:./*"}
        });
        let revoked = serde_json::json!({
            "seq": 9, "ts": "2026-01-01T00:00:01Z", "session": "s_1", "type": "grant_revoked",
            "payload": {"grant_id": "3", "tool": "Write", "operator": "op"}
        });
        std::fs::write(layout.session_events("s_1"), format!("{}\n{}\n{revoked}\n", granted(3, "Write"), granted(5, "Edit"))).unwrap();
        let listed = session_grants(&layout, "s_1").unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let ids: Vec<u64> = listed["grants"].as_array().unwrap().iter().filter_map(|g| g["id"].as_u64()).collect();
        assert_eq!(ids, vec![5], "a grant the log records as revoked is still listed, or the one still held is not: {listed}");
    }

    #[test]
    fn a_session_whose_log_cannot_be_read_is_not_called_absent() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, layout) = rig("unread");
        let events = layout.session_events("s_1");
        std::fs::write(&events, "").unwrap();
        let control = run(&layout, &["list", "s_1"]);
        assert!(!control.lines.join("\n").contains("No session"), "the control failed: {:?}", control.lines);
        std::fs::set_permissions(&events, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read(&events).is_ok();
        let unread = run(&layout, &["list", "s_1"]);
        std::fs::set_permissions(&events, std::fs::Permissions::from_mode(0o600)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        if readable_anyway {
            crate::enforcement::stood_down(
                "a session log this account may not read",
                Some("this account read a mode-000 file, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        let said = unread.lines.join("\n");
        assert!(
            !unread.ok && !said.contains("No session") && said.contains(&events.display().to_string()),
            "a session `resolute sessions` lists was called absent because its log could not be read: {said}"
        );
    }

    #[test]
    fn each_session_listing_says_where_always_folder_grants_are_kept() {
        let (dir, layout) = rig("always-list");
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let _cleanup = Cleanup(dir.clone());
        std::fs::create_dir(dir.join("shared")).unwrap();
        let scope = format!("evidence:{}/shared/**", dir.display());
        std::fs::write(layout.config(), format!("[[grants]]\ntool = \"Bash\"\nscope = \"{scope}\"\n")).unwrap();
        let event = crate::events::Event::new(5, "t", "s_1", "perm_grant", serde_json::json!({"call_id":"folder-access","decision":"granted_always","operator":"operator","tool":"Bash","scope":scope}).as_object().unwrap().clone());
        crate::events::validate(&event).unwrap();
        std::fs::write(layout.session_events("s_1"), format!("{}\n", event.to_json())).unwrap();
        let standing = run(&layout, &["show"]);
        assert!(standing.ok && standing.lines.join("\n").contains(&scope), "the standing-grant control must list the saved folder");
        for args in [&["list"][..], &["list", "s_1"][..], &["list", "--session", "s_1"][..]] {
            let output = run(&layout, args);
            assert!(output.ok);
            let text = output.lines.join("\n");
            assert!(text.contains("Always") && text.contains("standing grants") && text.contains("`resolute grants show`"), "the session list lost the saved Always grant: {text}");
            assert!(!text.lines().any(|line| line.starts_with("5 ")), "an Always approval was listed as a revocable session grant: {text}");
        }
    }

    #[test]
    fn folder_identity_show_names_why_a_protected_folder_grant_is_omitted() {
        struct Folders([std::path::PathBuf; 2]);
        impl Drop for Folders {
            fn drop(&mut self) {
                for path in &self.0 { let _ = std::fs::remove_dir_all(path); }
            }
        }
        let (dir, layout) = rig("drop-cause");
        let outside = dir.with_file_name(format!("grant-outside-{}", crate::session::live::new_id()));
        let _folders = Folders([outside.clone(), dir.clone()]);
        let clean = outside.join("clean");
        let blocked = outside.join("blocked");
        std::fs::create_dir_all(&clean).unwrap();
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join(".netrc"), b"fixture").unwrap();
        let row = |folder: &std::path::Path| {
            use std::os::unix::fs::MetadataExt;
            let root = folder.canonicalize().unwrap();
            let metadata = std::fs::symlink_metadata(&root).unwrap();
            format!("[[grants]]\ntool = \"Bash\"\nscope = {:?}\nfolder_root = {:?}\nfolder_filesystem = {:?}\nfolder_inode = {:?}\n", format!("write:{}/**", folder.display()), root.display().to_string(), crate::storage::filesystem::of_path(&root, metadata.dev()), metadata.ino().to_string())
        };
        std::fs::write(layout.config(), format!("{}{}", row(&blocked), row(&clean))).unwrap();
        let out = run(&layout, &["show"]);
        assert!(out.ok, "{:?}", out.lines);
        let refused = out.lines.iter().find(|line| line.contains(&blocked.display().to_string())).unwrap();
        assert!(refused.contains("omitted") && refused.contains("credential"), "{refused}");
        let accepted = out.lines.iter().find(|line| line.contains(&clean.display().to_string())).unwrap();
        assert!(!accepted.contains("omitted") && !accepted.contains("inactive"), "{accepted}");
    }

    #[test]
    fn show_reads_standing_grants_out_of_config() {
        let (dir, layout) = rig("show");
        std::fs::write(
            layout.config(),
            "[[grants]]\ntool = \"Write\"\nscope = \"write:./src/**\"\n",
        )
        .unwrap();

        let out = run(&layout, &["show"]);
        assert!(out.ok, "{:?}", out.lines);
        let text = out.lines.join("\n");
        assert!(text.contains("Write"), "{text}");
        assert!(text.contains("./src/**"), "{text}");
        assert!(text.contains("config-only"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_reads_what_the_session_wrote_and_lists_only_what_still_stands() {
        let (dir, layout) = rig("list");
        let wrote = |seq: u64, decision: &str, tool: &str, scope: Option<&str>| {
            let mut payload = serde_json::Map::new();
            payload.insert("call_id".into(), format!("c{seq}").into());
            payload.insert("decision".into(), decision.into());
            payload.insert("operator".into(), "operator".into());
            payload.insert("tool".into(), tool.into());
            if let Some(scope) = scope {
                payload.insert("scope".into(), scope.into());
            }
            let event = crate::events::Event::new(seq, "t", "s_1", "perm_grant", payload);
            crate::events::validate(&event).unwrap_or_else(|err| {
                panic!("the fixture is not a row the product could write: {err}")
            });
            format!("{}\n", event.to_json())
        };
        std::fs::write(
            layout.session_events("s_1"),
            format!(
                "{}{}{}",
                wrote(4, "granted_session", "Write", Some("write:./src/**")),
                wrote(7, "granted", "Read", Some("read:./**")),
                wrote(9, "denied", "Bash", None),
            ),
        )
        .unwrap();

        let out = run(&layout, &["list", "s_1"]);
        assert!(out.ok, "{:?}", out.lines);
        let text = out.lines.join("\n");
        assert!(text.contains("Write"), "the tool is not named: {text}");
        assert!(
            text.contains("write:./src/**"),
            "the scope the answer kept is not named: {text}"
        );
        assert!(
            text.lines().any(|line| line.starts_with("4 ") && line.trim_end().ends_with(" t")),
            "the grant's id and the time it was given are not listed: {text}"
        );
        assert!(
            !text.contains("Read"),
            "a call answered once was listed as a grant that still stands:\n{text}"
        );
        assert!(
            !text.contains("Bash"),
            "a call that was denied was listed as a grant:\n{text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_listing_is_sized_from_the_sequence_numbers_it_prints() {
        let (dir, layout) = rig("widths");
        let wrote = |seq: u64| {
            let mut payload = serde_json::Map::new();
            payload.insert("call_id".into(), format!("c{seq}").into());
            payload.insert("decision".into(), "granted_session".into());
            payload.insert("operator".into(), "operator".into());
            payload.insert("tool".into(), "Write".into());
            payload.insert("scope".into(), "write:./src/**".into());
            let event = crate::events::Event::new(seq, "t", "s_1", "perm_grant", payload);
            crate::events::validate(&event).unwrap_or_else(|err| {
                panic!("the fixture is not a row the product could write: {err}")
            });
            format!("{}\n", event.to_json())
        };
        std::fs::write(
            layout.session_events("s_1"),
            format!("{}{}", wrote(4), wrote(1_234_567)),
        )
        .unwrap();

        let out = run(&layout, &["list", "s_1"]);
        assert!(out.ok, "{:?}", out.lines);
        let at = |line: &str, marker: &str| line.find(marker).map(|at| crate::cli::table::cell(&(line[..at])).display_columns());
        let heading = out
            .lines
            .iter()
            .find(|line| line.starts_with("ID "))
            .unwrap_or_else(|| panic!("{:?}", out.lines));
        let want = at(heading, "GRANTED AT");
        let mut seen = 0;
        for row in out.lines.iter().filter(|line| line.contains("write:")) {
            seen += 1;
            let time = row.trim_end().rfind(' ').map(|space| crate::cli::table::cell(&(row[..=space])).display_columns());
            assert_eq!(
                time,
                want,
                "a grant's time does not stand under its heading:\n{heading}\n{row}"
            );
        }
        assert_eq!(seen, 2, "{:?}", out.lines);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_answer_is_a_sentence_rather_than_a_blank() {
        let (dir, layout) = rig("empty");
        std::fs::write(layout.config(), "").unwrap();
        let out = run(&layout, &["show"]);
        assert!(out.ok);
        assert!(
            out.lines.iter().any(|line| line.contains("No standing grants"))
                && out.lines.iter().any(|line| line.contains("resolute grants list")),
            "{:?}",
            out.lines
        );

        std::fs::write(layout.session_events("s_1"), "").unwrap();
        let out = run(&layout, &["list", "s_1"]);
        assert!(out.ok);
        assert!(out.lines.iter().any(|line| line.contains("no recorded session grants")));
        assert!(out.lines.iter().any(|line| line.contains("resolute grants show")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn revoke_is_the_daemons_and_never_this_readers() {
        let (dir, layout) = rig("revoke");
        let out = run(&layout, &["revoke", "7"]);
        assert!(!out.ok);
        let text = out.lines.join("\n");
        assert!(text.contains("resolute grants revoke <id> --session <session-id>"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unknown_verb_is_named_and_prints_the_usage() {
        let (dir, layout) = rig("usage");
        let out = run(&layout, &["wat"]);
        assert!(!out.ok);
        assert!(out.lines[0].contains("`grants wat` is not a command"), "{:?}", out.lines);
        assert!(out.lines.iter().any(|line| line == USAGE), "the usage is gone from the answer: {:?}", out.lines);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn standing_grants_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            let layout = Layout::at(path.parent().unwrap().join("data"));
            crate::storage::atomic::regular_file_tests::relocated(path, &layout.config(), || standing_in_user_config(&layout).map(|_| ()).map_err(|why| why.lines.join("\n")))
        });
    }

    #[test]
    fn session_grants_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            let layout = Layout::at(path.parent().unwrap().join("data"));
            crate::storage::atomic::regular_file_tests::relocated(path, &layout.session_events("sample"), || granted_in_session(&layout, "sample").map(|_| ()).map_err(|why| why.lines.join("\n")))
        });
    }
}
