#[path = "common/shipping.rs"]
mod shipping;

mod common;

use common::{FakeProvider, Fixture, Reply};

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

fn docs_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs")
}

fn repository() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("the crate sits two levels below the repository root")
        .to_path_buf()
}

fn read_doc(name: &str) -> String {
    std::fs::read_to_string(docs_dir().join(name))
        .unwrap_or_else(|err| panic!("docs/{name}: {err}"))
}

#[derive(Debug, PartialEq, Eq)]
struct Documented {
    line: String,
    skipped: bool,
}

fn commands_in(markdown: &str) -> Vec<Documented> {
    let mut out: Vec<Documented> = Vec::new();
    let mut in_block = false;
    let mut block_started_at = 0usize;
    for line in markdown.lines() {
        if line.starts_with("```") {
            if in_block {
                in_block = false;
                if out[block_started_at..].iter().any(|command| command.line.starts_with("cargo build")) {
                    for command in out.iter_mut().skip(block_started_at) {
                        command.skipped = true;
                    }
                }
            } else {
                in_block = true;
                block_started_at = out.len();
            }
            continue;
        }
        if !in_block {
            continue;
        }
        if let Some(command) = line.strip_prefix("$ ") {
            out.push(Documented {
                line: command.trim().to_string(),
                skipped: false,
            });
        }
    }
    out
}

fn runnable_resolute_commands(markdown: &str) -> Vec<String> {
    commands_in(markdown)
        .into_iter()
        .filter(|c| !c.skipped && c.line.starts_with("resolute "))
        .map(|c| c.line)
        .collect()
}

#[test]
fn the_three_documents_the_gate_names_exist() {
    for (name, must_mention) in [
        ("quickstart.md", "resolute setup model"),
        ("manual.md", "Exit codes"),
        ("api.md", "MCP server"),
    ] {
        let body = read_doc(name);
        assert!(
            body.len() > 1_000,
            "docs/{name} is a stub at {} bytes",
            body.len()
        );
        assert!(
            body.contains(must_mention),
            "docs/{name} does not cover `{must_mention}`"
        );
    }
}

#[test]
fn every_command_in_the_quickstart_actually_runs() {
    let quickstart = read_doc("quickstart.md");
    let commands = runnable_resolute_commands(&quickstart);

    assert!(
        commands.len() >= 4,
        "the extractor found {} commands in the quickstart, so it has stopped \
         matching the document: {commands:?}",
        commands.len()
    );

    let provider = FakeProvider::start(vec![Reply::text(
        "Done — the file says the project is called Resolute.",
    )]);
    let fixture = Fixture::new("docs-quickstart");

    for command in &commands {
        let args: Vec<&str> = command.split_whitespace().skip(1).collect();
        let (ok, output) = if args == ["setup", "model"] {
            let answers = format!("2\n3\n{}\n1\ny\n", provider.base_url());
            let run = fixture.cli_stdin(&args, &answers);
            (run.ok, run.all())
        } else {
            let rejoined = requoted(command);
            let argv: Vec<&str> = rejoined.iter().map(String::as_str).collect();
            let run = fixture.cli(&argv);
            (run.ok, run.all())
        };

        assert!(
            ok,
            "the quickstart tells a stranger to run `{command}` and it failed:\n{output}"
        );
        assert!(
            !output.contains("unknown command") && !output.contains("unrecognized"),
            "the quickstart names a command the binary does not have: `{command}`\n{output}"
        );
    }
}

#[test]
fn the_quickstart_runs_its_task_from_where_it_tells_a_stranger_to_stand() {
    let quickstart = read_doc("quickstart.md");
    let commands: Vec<String> = commands_in(&quickstart).into_iter().filter(|c| !c.skipped).map(|c| c.line).collect();
    let task = commands
        .iter()
        .position(|line| line.starts_with("resolute run "))
        .expect("the control failed: the quickstart runs no task");
    let provider = FakeProvider::start(vec![Reply::text("It is called hello.")]);
    let fixture = Fixture::new("docs-quickstart-stand");
    let stranger = fixture.root.clone();
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"test-key\"\n",
        provider.base_url()
    ));
    let before_the_task = quickstart
        .split(&format!("$ {}", commands[task]))
        .next()
        .expect("the control failed: the task line is not in the quickstart");
    let mut in_block = false;
    let shown: Vec<&str> = before_the_task
        .lines()
        .filter(|line| {
            if line.starts_with("```") {
                in_block = !in_block;
                return false;
            }
            in_block
        })
        .map(|line| line.strip_prefix("$ ").unwrap_or(line).trim())
        .collect();
    let mut standing = stranger.clone();
    for line in &shown {
        for step in line.split("&&").map(str::trim) {
            if let Some(folder) = step.strip_prefix("cd ") {
                let folder = folder.trim();
                standing = match folder.strip_prefix("~/") {
                    Some(rest) => stranger.join(rest),
                    None if folder == "~" => stranger.clone(),
                    None => standing.join(folder),
                };
                std::fs::create_dir_all(&standing).unwrap();
            }
        }
    }
    let argv = requoted(&commands[task]);
    let ran = std::process::Command::new(BIN)
        .args(argv.iter())
        .current_dir(&standing)
        .env("HOME", &stranger)
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("the binary did not run");
    let said = format!("{}{}", String::from_utf8_lossy(&ran.stdout), String::from_utf8_lossy(&ran.stderr));
    assert!(
        !said.contains("keeps its own data inside"),
        "the quickstart has a stranger run `{}` from {} (where a fresh login puts them, unless it says to go elsewhere first), and Resolute refuses that folder:\n{said}",
        commands[task],
        standing.display()
    );
    assert!(ran.status.success(), "the quickstart's task failed from {}:\n{said}", standing.display());
    let _ = std::fs::remove_dir_all(&fixture.root);
}

#[test]
fn the_quickstart_tells_a_headless_owner_how_to_reach_and_unlock_the_dashboard() {
    let quickstart = read_doc("quickstart.md");
    let section = quickstart
        .split_once("## 4. Open the dashboard")
        .and_then(|(_, rest)| rest.split_once("\n## ").map(|(body, _)| body.to_string()))
        .expect("the quickstart has no dashboard section");
    let missing: Vec<&str> = [
        ("ssh -L", "how to reach the dashboard of a machine with no browser through an ssh tunnel"),
        ("same port", "that forwarding the port the printed link names lets that link open unchanged"),
        ("tailnet", "how to reach it over a tailnet"),
        ("user password", "that the dashboard still needs the user password over a tunnel"),
        ("short code", "how a new browser is approved"),
        ("loopback", "the listener needed by the loopback SSH tunnel"),
    ]
    .into_iter()
    .filter(|(phrase, _)| !section.contains(phrase))
    .map(|(_, what)| what)
    .collect();
    assert!(missing.is_empty(), "the quickstart's dashboard section leaves an owner of a headless machine without: {missing:?}");
}

#[test]
fn the_manual_says_where_a_restart_runs_with_systemd_and_without_it() {
    let manual = read_doc("manual.md");
    let main = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main.rs")).unwrap();
    assert!(main.contains("Daemon restarted through systemd") && main.contains("Starting the daemon in this terminal"), "restart no longer has the two paths this row holds the manual to");
    let section = &manual[manual.find("## The daemon").expect("the manual has a daemon section")..];
    let section = &section[..section.find("\n## ").unwrap_or(section.len())];
    let said = section.split_whitespace().collect::<Vec<_>>().join(" ");
    for needed in [
        "When a systemd user unit runs the daemon, `restart` asks systemd to restart it and returns.",
        "`restart` stops the daemon that is running and starts it again in the terminal you type it in, which it then holds",
        "over ssh, run it in a second ssh session or under `tmux`",
    ] {
        assert!(said.contains(needed), "the manual's daemon section does not say: {needed}");
    }
}

#[test]
fn the_manual_and_the_quickstart_require_the_user_password_over_ssh_too() {
    let quickstart = read_doc("quickstart.md");
    let manual = read_doc("manual.md");
    for text in [&quickstart,&manual] {
        let paragraph = text.split("\n\n").find(|paragraph| paragraph.contains("ssh -L") && paragraph.contains("user password")).expect("SSH instructions must explain password sign-in");
        assert!(paragraph.contains("dashboard.bind") && paragraph.contains("loopback"), "{paragraph}");
        assert!(paragraph.contains("dashboard.behind_a_proxy"), "{paragraph}");
    }
}

#[test]
fn the_api_says_which_acts_inside_a_session_the_control_socket_takes_without_control() {
    let api = read_doc("api.md");
    let socket = api
        .split("\n\n")
        .find(|paragraph| paragraph.starts_with("The control socket does not apply the browser page's watch fence."))
        .expect("the api's control socket paragraph is gone");
    for act in ["`mode.set`", "`mcp_reconnect`", "`session.attach_file`", "`deploy` to `device:<id>`", "`model.set`", "`answer`"] {
        assert!(socket.contains(act), "the api's control socket paragraph does not say whether {act} from the control socket needs control, while the page paragraph says it does from a page:\n{socket}");
    }
}

#[test]
fn the_manual_says_a_watching_page_names_who_holds_control_and_offers_to_take_it() {
    let manual = read_doc("manual.md");
    let flat = manual.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.contains("the line under it names who holds control, a terminal on this machine or another browser, beside a Take control button"), "the manual no longer says what a watching page shows");
    assert!(flat.contains("Every approved unlocked browser can take control"), "the manual relies on device levels");
    assert!(!flat.contains("says it is read-only and what it cannot do"), "the manual describes a sentence a watching page does not show");
}

#[test]
fn the_manual_says_who_may_act_on_a_session_without_its_control() {
    let manual = read_doc("manual.md");
    let paragraph = |opening: &str| manual.split("\n\n").find(|paragraph| paragraph.contains(opening)).unwrap_or_else(|| panic!("the manual no longer says `{opening}`")).to_string();
    let control = paragraph("A page that watches a session without holding control cannot change its modes");
    assert!(control.contains("revoke its grants") && control.contains("only takes authority away"), "the manual's control rule does not say a watching page may revoke grants without control, and why:\n{control}");
    let mcp = paragraph("Resolute is both an MCP client and an MCP server.");
    assert!(mcp.contains("An `operator` token is the operator") && mcp.contains("mode.activate"), "the manual's MCP section does not say an operator token switches modes without watching or control:\n{mcp}");
    let lockdown = paragraph("**Lockdown** is for a lost or stolen device");
    assert!(lockdown.contains("SSE or a WebSocket") && lockdown.contains("stdio keeps working") && lockdown.contains("no question is put to it"), "the manual's lockdown paragraph does not say an MCP client over the network is suspended:\n{lockdown}");
}

#[test]
fn the_manual_says_a_queued_model_switch_is_dropped_by_a_lockdown() {
    let manual = read_doc("manual.md");
    let flat = manual.split_whitespace().collect::<Vec<_>>().join(" ");
    let start = flat.find("A session in the middle of a turn takes the switch when the turn ends").expect("the manual's paragraph on a switch queued behind a turn is gone");
    let queued = &flat[start..flat[start..].find("### ").map_or(flat.len(), |end| start + end)];
    assert!(queued.contains("does not switch the model"), "the control failed: the manual no longer says a lowered device does not switch the model:\n{queued}");
    assert!(
        queued.contains("a lockdown raised before it lands drops a switch queued by a page away from home"),
        "the manual says a queued switch is checked again only at the device's level, while a lockdown raised before it lands drops a switch from a page away from home:\n{queued}"
    );
}

#[test]
fn the_manual_says_an_id_the_model_table_serves_has_one_route_for_children_too() {
    let manual = read_doc("manual.md");
    let flat = manual.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.contains("`resolute models add` says which address and which key setting the model will use."), "the control failed: the manual's models add sentence moved");
    assert!(
        flat.contains("An id `[model]` also names is reached through `[model]`, its address and its key, everywhere it is used: a session, a switch to it, a child a Spawn or a skill starts on it, a fallback to it and `resolute usage --balance`."),
        "the manual does not say a child or a fallback on an id [model] serves is reached through [model], so a reader expects the manifest's provider table"
    );
}

#[test]
fn the_manual_says_an_agent_child_may_name_the_model_its_session_was_switched_to() {
    let manual = read_doc("manual.md");
    let flat = manual.split_whitespace().collect::<Vec<_>>().join(" ");
    let start = flat.find("Optional `model` names an installed model manifest ID.").expect("the manual's Spawn model paragraph is gone");
    let paragraph = &flat[start..flat[start..].find("The child starts without a mode or gate").map_or(flat.len(), |end| start + end)];
    assert!(paragraph.contains("`[runtime] child_models`"), "the control failed: the Spawn model paragraph no longer names child_models:\n{paragraph}");
    assert!(
        paragraph.contains("the model the operator switched the session to"),
        "the manual says an agent's Spawn may name only its own model or child_models, while a Spawn with no model runs on the model the operator switched the session to and naming it runs too:\n{paragraph}"
    );
    assert!(paragraph.contains("an ID `[model]` also names is reached through `[model]`"), "the manual says a Spawn model always uses its manifest's provider endpoint:\n{paragraph}");
}

#[test]
fn the_manual_says_a_disk_write_is_judged_where_the_shell_would_write() {
    let manual = read_doc("manual.md");
    let judged = manual
        .split("\n\n")
        .find(|paragraph| paragraph.starts_with("These patterns are judged on the command word of each simple command"))
        .expect("the manual's paragraph on how hard-block patterns are judged is gone");
    assert!(judged.contains("A disk write is judged the same way") && judged.contains("redirect"), "the manual says patterns are judged on the command word without saying the disk-write block is too, so a reader cannot tell whether quoting a disk write in a message is refused:\n{judged}");
}

#[test]
fn the_manual_says_which_links_and_hard_links_the_project_writers_refuse() {
    let manual = read_doc("manual.md");
    let section = |heading: &str| {
        let start = manual.find(heading).unwrap_or_else(|| panic!("the manual's {heading} section is gone"));
        let rest = &manual[start + heading.len()..];
        rest[..rest.find("\n### ").unwrap_or(rest.len())].to_string()
    };
    for (heading, says) in [
        ("\n### Report\n", ["follows no link there", "has another name elsewhere (a hard link), the report is refused"]),
        ("\n### Project\n", ["follows no link there", "has another name elsewhere (a hard link), the action is refused"]),
        ("\n### Notebook\n", ["is refused and nothing is written", "is replaced rather than written through"]),
        ("\n### Convert\n", ["is not followed", "is replaced, not written through"]),
    ] {
        let text = section(heading);
        for said in says {
            assert!(text.contains(said), "the manual's{} section does not say what it does with a link or a hard link (`{said}`), so an owner refused with \"has another name elsewhere\" has nothing to read", heading.trim_end());
        }
    }
}

#[test]
fn the_manual_shows_a_project_definition_that_loads_and_says_when_each_project_file_appears() {
    let manual = read_doc("manual.md");
    let heading = "\n### The project definition\n";
    let start = manual.find(heading).expect("the manual has no section on the project definition, so a Report refusal has nowhere to send the reader");
    let rest = &manual[start + heading.len()..];
    let section = &rest[..rest.find("\n## ").unwrap_or(rest.len())];
    let examples: Vec<&str> = section.split("```toml\n").skip(1).filter_map(|block| block.split("```").next()).collect();
    assert_eq!(examples.len(), 2, "the control failed: the section no longer holds its minimal and its full example");
    let loaded: Vec<_> = examples.iter().map(|example| resolute::reporting::project::load(example)).collect();
    assert!(loaded.iter().all(Result::is_ok), "an example in the manual is not a definition Report can read: {loaded:?}");
    let full = loaded[1].as_ref().unwrap();
    assert!(!full.roles.is_empty() && full.metrics.len() > 1, "the full example does not show a role and more than one metric");
    for field in ["name", "summary", "agent", "role", "reporter", "type", "enum_values", "stale_after"] {
        assert!(section.contains(&format!("`{field}`")), "the section does not explain the field `{field}`");
    }
    for kind in resolute::reporting::metric::METRIC_TYPES {
        assert!(section.contains(&format!("`{kind}`")), "the section does not name the metric type `{kind}`");
    }
    let minimal = resolute::projects::a_project_definition("Field Notes");
    assert_eq!(examples[0], minimal, "the manual's minimal example is not the file a new project is given");
    let projects = &manual[manual.find("\n## Projects\n").expect("the manual's Projects chapter is gone")..];
    let kept = &projects[..projects.find("**Making one.**").expect("the Projects chapter no longer says how one is made")];
    for (file, when) in [
        ("`project.toml`", "when the project is made"),
        ("`project-log.jsonl`", "by the first board action"),
        ("`config.toml`", "when a project setting is first saved"),
        ("`metrics.jsonl`", "by the first accepted Report"),
    ] {
        assert!(kept.contains(file) && kept.contains(when), "the manual lists {file} among a project's files without saying it appears {when}, so a new project reads as missing it");
    }
}

fn requoted(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for ch in command.chars() {
        match ch {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out.into_iter().skip(1).collect()
}

#[test]
fn the_manual_names_no_command_the_binary_does_not_have() {
    let manual = read_doc("manual.md");
    let mut groups: Vec<String> = Vec::new();
    let mut in_block = false;
    for line in manual.lines() {
        if line.starts_with("```") {
            in_block = !in_block;
            continue;
        }
        if !in_block {
            continue;
        }
        let trimmed = line.trim().trim_start_matches("$ ");
        if let Some(rest) = trimmed.strip_prefix("resolute ")
            && let Some(group) = rest.split_whitespace().next()
            && group.chars().all(|c| c.is_ascii_lowercase() || c == '-')
            && !groups.iter().any(|g| g == group)
        {
            groups.push(group.to_string());
        }
    }
    assert!(
        groups.len() > 15,
        "the manual scanner found only {} command groups: {groups:?}",
        groups.len()
    );

    let usage = usage_text();
    for group in &groups {
        assert!(
            usage.contains(&format!("resolute {group}")),
            "the manual documents `resolute {group}` and the binary's own usage does \
             not list it:\n{usage}"
        );
    }
}

#[test]
fn the_root_documents_name_no_command_the_binary_does_not_have() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("the crate sits two levels below the repository root")
        .to_path_buf();

    let documents = [
        "README.md",
        "ARCHITECTURE.md",
        "CONTRIBUTING.md",
        "SECURITY.md",
        "crates/resolute/README.md",
    ];

    let usage = usage_text();
    let mut checked = 0;
    let mut flags: Vec<(&str, usize, String)> = Vec::new();
    for name in documents {
        let path = root.join(name);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("{}: {err}", path.display()));
        for (number, line) in text.lines().enumerate() {
            let mut rest = line;
            while let Some(at) = rest.find("`resolute ") {
                rest = &rest[at + "`resolute ".len()..];
                let Some(end) = rest.find('`') else { break };
                let phrase = &rest[..end];
                let Some(verb) = phrase.split_whitespace().next() else {
                    continue;
                };
                if verb.starts_with('-') {
                    flags.push((name, number + 1, verb.to_string()));
                    continue;
                }
                if !verb.chars().all(|c| c.is_ascii_lowercase() || c == '-') {
                    continue;
                }
                checked += 1;
                assert!(
                    usage.contains(&format!("resolute {verb}")),
                    "{name}:{} names `resolute {verb}` and the binary's own usage does not list it:\n{usage}",
                    number + 1
                );
            }
        }
    }

    for (name, number, flag) in &flags {
        let run = std::process::Command::new(BIN)
            .arg(flag)
            .output()
            .expect("the binary runs");
        let said = String::from_utf8_lossy(&run.stdout).to_string()
            + &String::from_utf8_lossy(&run.stderr);
        assert!(
            !said.contains("unexpected argument") && !said.contains("not a command"),
            "{name}:{number} tells the reader to run `resolute {flag}` and the \
             binary refuses it: {said}"
        );
    }

    assert!(
        checked >= 5,
        "the root-document scanner found only {checked} command(s), which is not \
         these files — a scan that reads nothing passes for the wrong reason"
    );
}

#[test]
fn the_documents_state_the_hook_count_the_code_declares() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("the crate sits two levels below the repository root")
        .to_path_buf();

    let entries = resolute::hooks::TOTAL_HOOK_COUNT;
    let positions = resolute::hooks::positions();
    let firing = resolute::hooks::FIRING_POSITIONS.len();

    for (name, phrase, must) in [
        (
            "crates/resolute/docs/api.md",
            "lifecycle position",
            vec![positions.len(), firing],
        ),
        (
            "ARCHITECTURE.md",
            "hook events across",
            vec![entries, positions.len()],
        ),
    ] {
        let text =
            std::fs::read_to_string(root.join(name)).unwrap_or_else(|err| panic!("{name}: {err}"));
        let flowed = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let at = flowed
            .find(phrase)
            .unwrap_or_else(|| panic!("{name} no longer contains {phrase:?}"));
        let from = flowed[..at]
            .char_indices()
            .rev()
            .nth(60)
            .map(|(index, _)| index)
            .unwrap_or(0);
        let window = &flowed[from..flowed.len().min(at + 240)];
        for count in must {
            assert!(
                window.contains(&count.to_string()),
                "{name} states a hook count that is not the {count} the code \
                 declares:\n{window}"
            );
        }
    }
    assert!(
        positions.len() > firing,
        "every declared position fires, so the sentence the documents carry about \
         the ones that do not has nothing to describe"
    );
}

#[test]
fn the_documents_state_the_acceptance_and_event_counts_the_code_declares() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("the crate sits two levels below the repository root")
        .to_path_buf();

    let architecture =
        std::fs::read_to_string(root.join("ARCHITECTURE.md")).expect("ARCHITECTURE.md is readable");
    let acceptance = resolute::acceptance::TESTS.len();
    let row = architecture
        .lines()
        .find(|line| line.contains("acceptance tests and the release scope"))
        .expect("ARCHITECTURE.md still describes the acceptance module");
    assert!(
        row.contains(&acceptance.to_string()),
        "ARCHITECTURE.md states an acceptance-test count that is not the \
         {acceptance} the code declares:\n{row}"
    );

    let events = resolute::events::EVENT_TYPE_COUNT;
    let api = std::fs::read_to_string(root.join("crates/resolute/docs/api.md"))
        .expect("api.md is readable");
    let line = api
        .lines()
        .find(|line| line.contains("event types across"))
        .expect("api.md still states an event-type count");
    assert!(
        line.contains(&events.to_string()),
        "docs/api.md states an event-type count that is not the {events} the \
         code declares:\n{line}"
    );

    let stated = architecture
        .lines()
        .find(|line| line.contains("event types"))
        .expect("ARCHITECTURE.md still states an event-type count");
    assert!(
        stated.contains(&events.to_string()),
        "ARCHITECTURE.md states an event-type count that is not the {events} the \
         code declares. Both documents must state the declared event count:\n{stated}"
    );
}

fn spelled(n: usize) -> Option<&'static str> {
    Some(match n {
        3 => "three",
        4 => "four",
        5 => "five",
        6 => "six",
        7 => "seven",
        8 => "eight",
        9 => "nine",
        10 => "ten",
        11 => "eleven",
        12 => "twelve",
        13 => "thirteen",
        14 => "fourteen",
        15 => "fifteen",
        16 => "sixteen",
        17 => "seventeen",
        18 => "eighteen",
        19 => "nineteen",
        20 => "twenty",
        21 => "twenty-one",
        22 => "twenty-two",
        23 => "twenty-three",
        24 => "twenty-four",
        25 => "twenty-five",
        _ => return None,
    })
}

#[test]
fn the_documents_state_the_slash_command_and_event_category_counts_the_code_declares() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("the crate sits two levels below the repository root")
        .to_path_buf();

    let commands = resolute::cli::slash_commands().len();
    assert!(
        commands >= 10,
        "only {commands} slash commands were found, so this walk is reading the \
         wrong list and a document could say anything"
    );
    let architecture =
        std::fs::read_to_string(root.join("ARCHITECTURE.md")).expect("ARCHITECTURE.md is readable");
    let line = architecture
        .lines()
        .find(|line| line.contains("slash commands"))
        .expect("ARCHITECTURE.md still describes the slash commands");
    let written = spelled(commands).expect("a count this document spells out");
    assert!(
        line.contains(written) || line.contains(&commands.to_string()),
        "ARCHITECTURE.md states a slash-command count that is not the {commands} \
         the code declares. The gate that sentence CITES already asserts at least \
         {commands}, so the document contradicts the test it names:\n{line}"
    );

    let mut categories: Vec<&str> = resolute::events::schema::EVENT_TYPES
        .iter()
        .map(|t| t.category)
        .collect();
    categories.sort_unstable();
    categories.dedup();
    let api = std::fs::read_to_string(root.join("crates/resolute/docs/api.md"))
        .expect("api.md is readable");
    let at = api
        .find("event types across")
        .expect("api.md still states an event-category count");
    let sentence: String = api[at..]
        .split_once('`')
        .map(|(before, _)| before.to_string())
        .unwrap_or_else(|| api[at..].to_string())
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let spelled_out = spelled(categories.len()).expect("a count this document spells out");
    assert!(
        sentence.contains(spelled_out),
        "api.md states an event-category count that is not the {} the schema \
         declares:\n{sentence}",
        categories.len()
    );
    for name in &categories {
        assert!(
            sentence.to_lowercase().contains(&name.to_lowercase()),
            "api.md counts the categories and does not name `{name}`, so a category \
             can be added without anything saying what it is:\n{sentence}"
        );
    }
}

#[test]
fn no_launch_checklist_row_carries_a_number_of_its_own() {
    let rows = resolute::acceptance::checklist::COMPONENTS;
    assert!(
        rows.len() > 20,
        "the checklist read {} rows, so finding nothing in it proves nothing",
        rows.len()
    );
    let numbered: Vec<&str> = rows
        .iter()
        .map(|row| row.name)
        .filter(|name| name.chars().any(|c| c.is_ascii_digit()))
        .collect();
    assert!(
        numbered.is_empty(),
        "a launch-checklist row states a count in its NAME, where nothing computes \
         it and nothing can go red when it drifts. A hard-coded count can disagree with the computed value. \
         Say the number in the value the row computes, or do not say it: {numbered:?}"
    );
}

#[test]
fn every_directory_the_readmes_draw_is_one_a_clone_gets() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("the crate sits two levels below the repository root")
        .to_path_buf();

    let tracked = shipping::paths().join("\n");
    assert!(
        tracked.lines().count() > 300,
        "the shipping walk listed {} files, which is not this repository",
        tracked.lines().count()
    );

    let mut checked = 0;
    for name in ["README.md", "crates/resolute/README.md"] {
        let text =
            std::fs::read_to_string(root.join(name)).unwrap_or_else(|err| panic!("{name}: {err}"));
        for line in text.lines() {
            let candidate = line
                .split_whitespace()
                .find(|word| word.ends_with('/') && word.len() > 2)
                .map(|word| word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '/'))
                .filter(|word| {
                    word.ends_with('/')
                        && word[..word.len() - 1]
                            .chars()
                            .all(|c| c.is_ascii_lowercase() || c == '-' || c == '_')
                });
            let Some(directory) = candidate else { continue };
            let bare = directory.trim_end_matches('/');
            if bare == "target" {
                continue;
            }
            checked += 1;
            assert!(
                tracked
                    .lines()
                    .any(|path| path.split('/').any(|part| part == bare)),
                "{name} draws `{bare}/` and git tracks nothing in it, so it is \
                 in no clone. A map that names a directory a reader does not \
                 have sends them looking for it."
            );
        }
    }
    assert!(
        checked >= 5,
        "the directory scanner found only {checked} row(s), which is not these \
         files — a scan that reads nothing passes for the wrong reason"
    );

    let readme = std::fs::read_to_string(root.join("README.md")).expect("README.md is readable");
    let mut shipped: Vec<&str> = tracked
        .lines()
        .filter_map(|path| path.strip_prefix("crates/resolute/"))
        .filter_map(|rest| rest.split_once('/'))
        .map(|(directory, _)| directory)
        .collect();
    shipped.sort_unstable();
    shipped.dedup();
    assert!(
        shipped.len() >= 5,
        "the crate has {} tracked directories, which is not this crate",
        shipped.len()
    );
    for directory in shipped {
        assert!(
            readme.contains(&format!("{directory}/")),
            "`crates/resolute/{directory}/` ships and the README's layout does \
             not draw it. The map is a claim about the whole tree, so a missing \
             row is a false one."
        );
    }
}

#[test]
fn the_module_map_names_every_module_that_ships() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("the crate sits two levels below the repository root")
        .to_path_buf();
    let map =
        std::fs::read_to_string(root.join("ARCHITECTURE.md")).expect("ARCHITECTURE.md is readable");

    let source = root.join("crates/resolute/src");
    let mut modules: Vec<String> = std::fs::read_dir(&source)
        .expect("the source directory is readable")
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    modules.sort();

    assert!(
        modules.len() >= 15,
        "the walk found {} module directories, which is not this crate",
        modules.len()
    );
    for module in &modules {
        assert!(
            map.contains(&format!("`{module}`")),
            "`src/{module}/` ships and ARCHITECTURE.md's module map does not \
             name it. The map is a claim about the tree, so a missing row is a \
             false one."
        );
    }
}

#[test]
fn every_command_the_binary_advertises_is_in_the_manual() {
    let manual = read_doc("manual.md");
    let usage = usage_text();

    let mut verbs: Vec<&str> = Vec::new();
    for line in usage.lines() {
        if line.starts_with("Flags") {
            break;
        }
        if !line.starts_with("  ") {
            continue;
        }
        if let Some(rest) = line.trim_start().strip_prefix("resolute ")
            && let Some(verb) = rest.split_whitespace().next()
            && verb.chars().all(|c| c.is_ascii_lowercase() || c == '-')
            && !verbs.contains(&verb)
        {
            verbs.push(verb);
        }
    }

    assert!(
        verbs.len() > 25,
        "the usage-wall scanner found only {} verb(s): {verbs:?}",
        verbs.len()
    );
    for verb in &verbs {
        assert!(
            names_whole(&manual, &format!("resolute {verb}")),
            "the binary advertises `resolute {verb}` and the manual never names \
             it, so an operator reading the manual cannot learn it exists."
        );
    }

    let in_session = resolute::cli::slash_commands();
    assert!(
        in_session.len() > 12,
        "the in-session surface came to {} command(s), which is not it",
        in_session.len()
    );
    for command in &in_session {
        assert!(
            names_whole(&manual, command),
            "`{command}` is offered inside a session and the manual never names \
             it."
        );
    }
}

#[test]
fn every_subcommand_the_binary_lists_is_in_the_manual() {
    let manual = read_doc("manual.md");
    let usage = usage_text();
    let verbs: Vec<&str> = usage
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("resolute "))
        .filter_map(|rest| rest.split_whitespace().next())
        .filter(|verb| verb.chars().all(|c| c.is_ascii_lowercase() || c == '-'))
        .collect();
    let pairs: Vec<(&str, &str)> = verbs
        .iter()
        .flat_map(|verb| resolute::cli::subcommands(verb).iter().map(move |sub| (*verb, *sub)))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    assert!(
        pairs.len() > 30 && pairs.contains(&("mcp", "add")),
        "the walk found {} subcommands, which is not this binary's: {pairs:?}",
        pairs.len()
    );
    let missing: Vec<String> = pairs
        .iter()
        .filter(|(verb, sub)| !names_a_subcommand(&manual, verb, sub))
        .map(|(verb, sub)| format!("resolute {verb} {sub}"))
        .collect();
    assert!(
        missing.is_empty(),
        "the binary lists these subcommands under `resolute help <command>` and the manual never names them: {missing:?}"
    );
}

#[test]
fn every_command_help_lists_inside_a_session_is_in_the_manuals_list_of_them() {
    let manual = read_doc("manual.md");
    let section = manual
        .split("## Commands inside a session")
        .nth(1)
        .and_then(|rest| rest.split("\n## ").next())
        .unwrap_or_default();
    let block = section.split("```").nth(1).unwrap_or_default();
    let leading: std::collections::BTreeSet<&str> = block.lines().filter_map(|line| line.split_whitespace().next()).collect();
    let listed: std::collections::BTreeSet<&str> = resolute::cli::GROUPS.iter().flat_map(|group| group.in_session.iter().copied()).collect();
    assert!(
        listed.len() > 15 && listed.contains("/help") && leading.contains("/help"),
        "the walk did not find this binary's session commands or the manual's list of them: {listed:?} against {leading:?}"
    );
    let missing: Vec<&str> = listed.iter().copied().filter(|command| !leading.contains(command)).collect();
    assert!(
        missing.is_empty(),
        "`/help` in a session lists these and the manual's list of session commands does not: {missing:?}"
    );
}

#[test]
fn what_the_manual_says_of_a_wake_at_capacity_is_what_admission_does_with_a_scheduled_one() {
    use resolute::agents::lifecycle::{Admission, WakeSource, admit};
    let manual = read_doc("manual.md").split_whitespace().collect::<Vec<_>>().join(" ");
    let paragraph = manual
        .split("A wake that arrives while an agent is at its `max_concurrent_sessions` is held")
        .nth(1)
        .and_then(|rest| rest.split("`resolute agent status <name>`").next())
        .unwrap_or_default()
        .to_string();
    assert!(!paragraph.is_empty(), "the control failed: the manual no longer says what happens to a wake at capacity");
    assert_eq!(admit(WakeSource::EventDriven, 3, 3), Admission::Queue, "the control failed: an event-driven wake at capacity is not held");
    if admit(WakeSource::Cron, 3, 3) == Admission::SkipWithWarning {
        assert!(
            paragraph.contains("schedule") && paragraph.contains("skipped"),
            "a scheduled wake at capacity is skipped, and the manual says every wake at capacity is held: {paragraph}"
        );
    }
}

#[test]
fn what_the_manual_says_mail_json_holds_is_what_the_loader_accepts() {
    let manual = read_doc("manual.md").split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(resolute::daemon::mail_config::accepts_mail_field("operator.email"), "the control failed: the loader no longer reads the contact address from mail.json");
    assert!(manual.contains("`mail.json` holds only `operator.email`"), "the manual does not say mail.json holds only the contact address");
    for field in ["mail.smtp_host", "mail.from", "mail.to"] {
        assert!(!resolute::daemon::mail_config::accepts_mail_field(field), "the control failed: the loader accepts `{field}`");
    }
    assert!(!manual.contains("`mail.*`"), "the manual names `mail.*` keys, and the loader refuses every one of them");
}

fn names_a_subcommand(manual: &str, verb: &str, sub: &str) -> bool {
    let word = |text: &str| {
        text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .any(|token| token == sub)
    };
    let flat = manual.split_whitespace().collect::<Vec<_>>().join(" ");
    names_whole(&flat, &format!("resolute {verb} {sub}"))
        || names_whole(&flat, &format!("`{verb} {sub}"))
        || manual
            .lines()
            .filter_map(|line| line.trim_start().strip_prefix(&format!("resolute {verb} ")))
            .any(word)
}

#[test]
fn control_a_subcommand_is_named_on_its_own_line_or_beside_another() {
    let manual = "resolute plugins enable <name> | disable <name>   whether it loads\nrun `mcp status` to see\n";
    assert!(names_a_subcommand(manual, "plugins", "disable"), "the control failed: a subcommand after a bar was not found");
    assert!(names_a_subcommand(manual, "mcp", "status"), "the control failed: a quoted subcommand was not found");
    assert!(!names_a_subcommand(manual, "plugins", "list"), "a subcommand the text never names was found");
    assert!(!names_a_subcommand(manual, "mcp", "stat"), "a prefix of a named subcommand was read as naming it");
}

fn names_whole(doc: &str, phrase: &str) -> bool {
    doc.match_indices(phrase).any(|(at, _)| {
        !doc[at + phrase.len()..]
            .chars()
            .next()
            .is_some_and(|next| next.is_ascii_alphanumeric() || next == '_' || next == '-')
    })
}

#[test]
fn control_a_longer_command_does_not_name_a_shorter_one() {
    assert!(names_whole("run `resolute session list` now", "resolute session"), "the control failed: a named command was not found");
    assert!(!names_whole("run `resolute sessions` now", "resolute session"), "`resolute sessions` was read as naming `resolute session`");
    assert!(!names_whole("type /model-config", "/model"), "`/model-config` was read as naming `/model`");
    assert!(names_whole("type /model", "/model"), "the control failed: a command at the end of the text was not found");
}

#[test]
fn a_command_the_binary_lacks_is_not_in_its_usage() {
    let usage = usage_text();
    assert!(
        usage.contains("resolute run"),
        "the usage text is not the usage text: {usage}"
    );
    assert!(
        !usage.contains("resolute deploy"),
        "the check would pass for any word at all"
    );
}

fn usage_text() -> String {
    let out = std::process::Command::new(BIN)
        .arg("--help")
        .output()
        .expect("the binary did not run");
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn the_build_block_alone_is_exempt() {
    let quickstart = read_doc("quickstart.md");
    let all = commands_in(&quickstart);
    let skipped: Vec<&Documented> = all.iter().filter(|c| c.skipped).collect();

    assert!(
        !skipped.is_empty(),
        "nothing is exempt, so the skip mechanism is not working at all: {all:?}"
    );
    for command in &skipped {
        assert!(
            !command.line.starts_with("resolute "),
            "a `resolute` command was exempted, and every one of those is supposed to \
             run: {command:?}"
        );
        assert!(
            ["rustup target add", "cargo build", "mkdir -p", "install -m"]
                .iter()
                .any(|step| command.line.contains(step)),
            "something other than a step of the source build was exempted: {command:?}"
        );
    }
    assert!(
        all.iter().filter(|c| !c.skipped).count() >= 4,
        "the skip swallowed the rest of the document: {all:?}"
    );
}

fn number_named(text: &str) -> Option<usize> {
    const WORDS: &[(&str, usize)] = &[
        ("one", 1),
        ("two", 2),
        ("three", 3),
        ("four", 4),
        ("five", 5),
        ("six", 6),
        ("seven", 7),
        ("eight", 8),
        ("nine", 9),
        ("ten", 10),
        ("eleven", 11),
        ("twelve", 12),
        ("thirteen", 13),
        ("fourteen", 14),
        ("fifteen", 15),
        ("sixteen", 16),
        ("seventeen", 17),
        ("eighteen", 18),
        ("nineteen", 19),
        ("twenty", 20),
    ];
    let lowered = text.to_lowercase();
    WORDS
        .iter()
        .find(|(word, _)| lowered.starts_with(word))
        .map(|(_, count)| *count)
}

#[test]
fn the_count_the_quickstart_opens_with_is_the_number_of_commands_it_holds() {
    let quickstart = read_doc("quickstart.md");
    let all = commands_in(&quickstart);
    assert!(
        all.len() >= 8,
        "the extractor found {} command(s), so the count below stands for nothing",
        all.len()
    );

    let flowed = quickstart
        .split_whitespace()
        .collect::<Vec<&str>>()
        .join(" ");
    let stated = flowed
        .split_once(" commands, most of the time in the build")
        .map(|(before, _)| before)
        .and_then(|before| before.rsplit(['\n', ' ']).next().map(str::to_string))
        .and_then(|word| number_named(&word))
        .expect("the quickstart opens with a count of the commands it holds");
    assert_eq!(
        stated,
        all.len(),
        "the quickstart opens by saying it holds {stated} commands and holds {}, so \
         a reader counting them finds a different document from the one described",
        all.len()
    );

    let skipped = all.iter().filter(|held| held.skipped).count();
    let said = flowed
        .split_once(" build commands are not run")
        .map(|(before, _)| before)
        .and_then(|before| before.rsplit(['\n', ' ']).next().map(str::to_string))
        .and_then(|word| number_named(&word))
        .expect("the quickstart says how many of its commands the suite does not run");
    assert_eq!(
        said, skipped,
        "the quickstart says {said} of its commands are not run and {skipped} are \
         marked that way, so a reader is told a different thing from what the suite \
         does"
    );
}

#[test]
fn what_the_manual_says_about_installing_a_plugin_is_what_the_build_does() {
    let whole = read_doc("manual.md");
    let section = whole
        .split("## Plugins")
        .nth(1)
        .expect("the manual has no plugins section")
        .split("\n## ")
        .next()
        .expect("the plugins section does not end");
    let manual: String = section.split_whitespace().collect::<Vec<&str>>().join(" ");
    assert!(
        manual.contains("Resolute does not download plugins."),
        "the prose is not read joined and anchored to its own section, so a \
         sentence wrapped across two lines, or one answered from elsewhere in the \
         manual, is invisible to every assertion below"
    );
    assert!(
        manual.len() > 2_000,
        "the plugins section is {} characters, so this reads almost nothing",
        manual.len()
    );

    assert!(
        manual.contains(resolute::plugin::lock::FILE),
        "the manual does not name the file a plugin install writes"
    );
    assert!(
        manual.contains(resolute::plugin::source::SOURCES_KEY),
        "the manual does not name the key that says where to look"
    );

    let unpacked = resolute::plugin::MAX_UNPACKED_BYTES / (1024 * 1024);
    assert_eq!(
        unpacked, 256,
        "the unpacked ceiling moved and the manual spells it out"
    );
    assert!(
        manual.contains("Two hundred and fifty-six megabytes"),
        "the manual does not carry the unpacked ceiling"
    );

    for form in ["a `.tar.gz` archive", "bare name"] {
        assert!(
            manual.contains(form),
            "the manual does not name the {form} source form"
        );
    }
    for told in ["git clone", "curl", "`https://`", "`github:owner/name`"] {
        assert!(
            manual.contains(told),
            "the manual does not say how an address is answered: {told}"
        );
    }
    let refused = resolute::plugin::source::parse("https://example.test/a.tar.gz")
        .expect_err("an address is read as something to install")
        .to_string();
    assert!(
        refused.contains("git clone") && refused.contains("curl"),
        "the manual tells the operator to download first and the refusal does not: {refused}"
    );
    for removed in ["Redirects are followed", "Plain `http` is refused", "Sixty-four megabytes"] {
        assert!(
            !manual.contains(removed),
            "the manual promises a fetch the build does not make: {removed}"
        );
    }
    assert!(
        manual.contains("~/.resolute/keys"),
        "the manual does not say where the keys a plugin is held to come from"
    );
    for held in [
        "A version's bytes do not change.",
        "wherever the package was downloaded to",
        "A later install signed by a different key stops and asks",
    ] {
        assert!(
            manual.contains(held),
            "the manual no longer says every install is held to what was recorded: {held}"
        );
    }
}

fn tokens_before(joined: &str, phrase: &str) -> Vec<String> {
    joined
        .match_indices(phrase)
        .filter_map(|(at, _)| joined[..at].split_whitespace().next_back())
        .map(|token| {
            token
                .trim_matches(|c: char| !c.is_ascii_alphanumeric())
                .to_string()
        })
        .collect()
}

fn stated_before(joined: &str, phrase: &str) -> Vec<Option<usize>> {
    tokens_before(joined, phrase)
        .into_iter()
        .map(|token| token.parse().ok())
        .collect()
}

#[test]
fn the_counts_the_architecture_states_are_the_counts_the_build_has() {
    let doc = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .expect("the workspace root")
            .join("ARCHITECTURE.md"),
    )
    .expect("ARCHITECTURE.md");
    let joined: String = doc.split_whitespace().collect::<Vec<&str>>().join(" ");
    assert!(
        joined.len() > 5_000,
        "the architecture reads as {} characters, so this reads almost nothing",
        joined.len()
    );

    let keys = resolute::hooks::positions();
    assert_eq!(resolute::hooks::HOOKS.len(), 31);
    assert_eq!(keys.len(), 27);
    assert_eq!(resolute::hooks::FIRING_POSITIONS.len(), 25);
    let dormant = resolute::hooks::dormant_positions();
    assert_eq!(dormant.len(), 2);

    for said in [
        "The 31 hook events across 27 event keys",
        "Twenty-five of the 27 positions fire",
        "twenty-five of the twenty-seven do",
        "Two of the twenty-seven hook event positions",
    ] {
        assert!(
            joined.contains(said),
            "the architecture no longer says `{said}`, and the build's own counts \
             are 31 events, {} keys, {} firing and {} dormant",
            keys.len(),
            resolute::hooks::FIRING_POSITIONS.len(),
            dormant.len()
        );
    }
    let listed = joined
        .split("The two left: ")
        .nth(1)
        .and_then(|rest| rest.split(". `resolute hooks list`").next())
        .expect("the architecture no longer lists the positions that cannot fire");
    for position in &dormant {
        assert!(
            listed.contains(&format!("`{position}`")),
            "`{position}` cannot fire and the architecture's list does not name it: \
             {listed}"
        );
    }
    for position in resolute::hooks::FIRING_POSITIONS {
        assert!(
            !listed.contains(&format!("`{position}`")),
            "`{position}` fires and the architecture lists it as one that cannot: \
             {listed}"
        );
    }

    let declared = resolute::tools::NATIVE.len();
    let bodied = resolute::tools::exec::IMPLEMENTED.len();
    for (phrase, has) in [("native tools declared", declared), ("with bodies", bodied)] {
        let stated = stated_before(&joined, phrase);
        assert!(
            !stated.is_empty(),
            "the architecture states no number before `{phrase}`, and the build has {has}"
        );
        assert!(
            stated.iter().all(|said| *said == Some(has)),
            "the architecture states {stated:?} before `{phrase}` and the build has {has}"
        );
    }

    let deferred: std::collections::BTreeSet<&str> = resolute::tools::NATIVE
        .iter()
        .map(|tool| tool.name)
        .filter(|name| !resolute::tools::exec::is_implemented(name))
        .collect();
    assert_eq!(
        deferred.len(),
        declared - bodied,
        "the tools without a body and the two counts disagree: {deferred:?}"
    );
    let named: std::collections::BTreeSet<String> = tokens_before(&joined, "is the deferred one")
        .into_iter()
        .collect();
    assert_eq!(
        named
            .iter()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<&str>>(),
        deferred,
        "the architecture names these tools as deferred and the build defers those"
    );
    assert_eq!(
        joined.matches("is the deferred one").count(),
        deferred.len(),
        "the architecture names a deferred tool more than once, so one of them is \
         unchecked: {named:?}"
    );

    use resolute::sandbox::netns::NamespaceOutcome;
    use resolute::security::bridge::{Posture, posture_from_outcome};
    assert_eq!(
        posture_from_outcome(&NamespaceOutcome::Ready),
        Posture::Enforced,
        "the architecture says the namespace is applied where the kernel allows \
         one, and a host that gave us one is not reported as enforcing"
    );
    assert_eq!(
        posture_from_outcome(&NamespaceOutcome::Unavailable),
        Posture::UnavailableOnThisHost,
        "the architecture says `resolute doctor` states which of the two the host \
         gives, and a host that has no namespace to give is not reported as such"
    );
    let failed = posture_from_outcome(&NamespaceOutcome::Failed("the holder never answered".into()));
    assert_ne!(
        failed,
        Posture::Enforced,
        "a namespace this host allows and failed to create was reported as enforced"
    );
    assert_ne!(
        failed,
        Posture::UnavailableOnThisHost,
        "a namespace that FAILED was reported as one the host does not offer, \
         which is the difference between a defect here and a limit there"
    );
    let run = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/sandbox/run.rs"),
    )
    .expect("src/sandbox/run.rs");
    assert!(
        run.contains("netns::"),
        "the architecture says a tool subprocess is given a namespace and the \
         module is called from nowhere that runs one"
    );
    assert!(
        !joined.contains("The network sandbox is not built"),
        "the architecture says the network sandbox is not built while \
         `sandbox::netns` is in the tree and applies one"
    );
}

#[test]
fn the_scratch_directory_cannot_reach_a_package_or_a_build() {
    let crate_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = std::fs::read_to_string(crate_root.join("Cargo.toml")).expect("Cargo.toml");
    let declared = manifest
        .lines()
        .find(|line| line.trim_start().starts_with("exclude"))
        .map(str::trim)
        .expect("the manifest declares an exclude list");
    assert_eq!(
        declared, "exclude = [\"work/\", \"dist/\"]",
        "the exclude list is matched WHOLE, not by prefix. `work/` is local \
         scratch and `dist/` is what a release build writes, and both stay out \
         of a package. A prefix match admits any further entry in silence, and \
         an entry here is read by everyone who reads the manifest"
    );

    let root = crate_root.parent().and_then(|p| p.parent()).expect("root");
    let ignored = std::fs::read_to_string(root.join(".gitignore")).expect(".gitignore");
    assert!(
        ignored
            .lines()
            .any(|line| line.trim() == "crates/resolute/work/"),
        "`work/` is no longer ignored by git, so it is one `git add -A` from the \
         repository"
    );

    let mut files = Vec::new();
    collect_rust(&crate_root.join("src"), &mut files);
    assert!(
        files.len() > 100,
        "the scan walked {} source files, so it is reading nothing",
        files.len()
    );
    for path in &files {
        let text = common::reads::must_read(path);
        for reach in ["work/spec", "../work/", "work/dashboard"] {
            assert!(
                !text.contains(reach),
                "{} reaches into the scratch directory ({reach}), so its contents \
                 would be compiled into the binary",
                path.display()
            );
        }
    }
}

fn collect_rust(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in common::reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            collect_rust(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn where_a_bug_report_goes_is_a_place_the_release_procedure_fills_in() {
    let root = docs_dir()
        .parent()
        .expect("the docs sit inside the crate")
        .parent()
        .expect("the crate sits inside the workspace")
        .parent()
        .expect("the workspace sits at the repository root")
        .to_path_buf();
    let contributing = common::reads::must_read(&root.join("CONTRIBUTING.md"));
    assert!(
        contributing.contains("named in the notes for the release"),
        "the file that asks for a bug report says nothing about where one goes, so a \
         reader is asked for something with nowhere to send it"
    );
    let addressed = contributing
        .split_whitespace()
        .find(|word| word.contains('@') && word.contains('.'));
    assert!(
        addressed.is_none(),
        "the file carries an address of its own, `{}`, and a file in the repository \
         outlives the channel it names",
        addressed.unwrap_or_default()
    );

    let releasing = read_doc("releasing.md");
    let (_, checklist) = releasing
        .split_once("## Checklist")
        .expect("the release procedure has a checklist");
    assert!(
        checklist.contains("name the address a bug report goes to"),
        "the file that asks for a bug report points at the release notes and the \
         release procedure never fills them in, so the reader is sent somewhere that \
         does not exist"
    );
}

fn published_markdown() -> Vec<(String, String)> {
    let root = repository();
    shipping::paths_ending_in(&[".md"])
        .into_iter()
        .map(|named| {
            let text = std::fs::read_to_string(root.join(&named))
                .unwrap_or_else(|err| panic!("{named}: {err}"));
            (named, text)
        })
        .collect()
}

fn plain(paragraph: &str) -> String {
    paragraph
        .replace(['*', '`'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

const LEAVING: &[&str] = &[
    "closing the terminal",
    "close the terminal",
    "leaving the terminal",
    "leave the terminal",
    "dropped connection",
    "lost connection",
    "the terminal goes away",
    "without a terminal",
];

const CARRIES_ON: &[&str] = &[
    "survive",
    "carries on",
    "keeps running",
    "does not end",
    "still running",
    "does not stop",
    "goes on",
];

fn survival_tied_to_a_flag(named: &str, text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for paragraph in text.split("\n\n") {
        let said = plain(paragraph);
        if !LEAVING.iter().any(|phrase| said.contains(phrase)) {
            continue;
        }
        if !CARRIES_ON.iter().any(|phrase| said.contains(phrase)) {
            continue;
        }
        if !said.contains("--daemon") {
            continue;
        }
        out.push(format!("{named}: {said}"));
    }
    out
}

#[test]
fn a_document_that_says_work_carries_on_without_a_terminal_does_not_tie_it_to_a_flag() {
    let documents = published_markdown();
    assert!(
        documents.len() >= 12,
        "only {} published document(s) were read",
        documents.len()
    );
    assert!(
        documents
            .iter()
            .any(|(named, _)| named == "crates/resolute/docs/quickstart.md"),
        "the quickstart is the first thing a reader follows and this walk does not \
         reach it"
    );

    let mut tied = Vec::new();
    for (named, text) in &documents {
        tied.extend(survival_tied_to_a_flag(named, text));
    }
    assert!(
        tied.is_empty(),
        "every session lives in the daemon and outlives the terminal that started it \
         whatever was passed. These paragraphs still tie that to `--daemon`, so a \
         reader believes a plain `resolute run` ends with its terminal:\n  {}",
        tied.join("\n  ")
    );
}

#[test]
fn control_a_survival_claim_tied_to_a_flag_is_reported_and_one_with_none_is_not() {
    let tied = "Closing the terminal detaches the client and the work carries on, \
                for a session started with `resolute run --daemon`.";
    assert_eq!(
        survival_tied_to_a_flag("README.md", tied).len(),
        1,
        "a paragraph tying survival to `--daemon` went unreported"
    );
    let plain_claim = "Closing the terminal does not stop the run: the work carries on \
                       and `resolute attach <id>` joins it again.";
    assert!(
        survival_tied_to_a_flag("guide.md", plain_claim).is_empty(),
        "a paragraph that names no flag was reported, so the walk invents findings"
    );
    let unrelated = "A session still running cannot be cleaned whatever you pass, \
                     and `--state completed` picks a terminal state.";
    assert!(
        survival_tied_to_a_flag("manual.md", unrelated).is_empty(),
        "a paragraph about a terminal state was read as a claim about a terminal"
    );
}

fn number_word(count: usize) -> String {
    match count {
        1 => "one".to_string(),
        2 => "two".to_string(),
        3 => "three".to_string(),
        4 => "four".to_string(),
        5 => "five".to_string(),
        6 => "six".to_string(),
        7 => "seven".to_string(),
        8 => "eight".to_string(),
        9 => "nine".to_string(),
        10 => "ten".to_string(),
        other => other.to_string(),
    }
}

fn is_executable(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
}

fn crate_scripts() -> Vec<String> {
    let ops = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ops");
    let mut out: Vec<String> = std::fs::read_dir(&ops)
        .unwrap_or_else(|err| panic!("{}: {err}", ops.display()))
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter(|path| {
            path.extension().is_some_and(|e| e == "sh" || e == "py") || is_executable(path)
        })
        .filter_map(|path| path.file_name()?.to_str().map(str::to_string))
        .collect();
    out.sort();
    out
}

fn ops_row() -> String {
    let text =
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md"))
            .expect("the crate README");
    text.lines()
        .find(|line| line.starts_with("| `ops/` |"))
        .unwrap_or_else(|| {
            panic!("the crate README draws no row for the directory its scripts live in")
        })
        .to_lowercase()
}

fn unaccounted_scripts(scripts: &[String], row: &str) -> Vec<String> {
    const FAMILIES: &[(&str, &str, &str)] = &[
        ("verify-", "-in-container.sh", "container checks"),
        ("probe_", ".py", "kernel-capability probes"),
        ("sweep_", ".py", "source sweeps"),
    ];
    let mut missing = Vec::new();
    let mut counted: Vec<&String> = Vec::new();
    for (prefix, suffix, phrase) in FAMILIES {
        let held: Vec<&String> = scripts
            .iter()
            .filter(|name| name.starts_with(prefix) && name.ends_with(suffix))
            .collect();
        if held.is_empty() {
            if row.contains(phrase) {
                missing.push(format!(
                    "the row says `{phrase}` and the directory holds no script \
                     matching {prefix}*{suffix}"
                ));
            }
        } else {
            let stated = format!("{} {phrase}", number_word(held.len()));
            if !row.contains(&stated) {
                missing.push(format!(
                    "the directory holds {} script(s) matching {prefix}*{suffix} and \
                     the row does not say `{stated}`",
                    held.len()
                ));
            }
        }
        counted.extend(held);
    }
    for name in scripts {
        if counted.contains(&name) {
            continue;
        }
        let stem = name.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(name);
        for word in stem.split(['-', '_']).filter(|word| !word.is_empty()) {
            if !row.contains(word) {
                missing.push(format!(
                    "{name} is not accounted for: the row never says `{word}`"
                ));
            }
        }
    }
    missing
}

#[test]
fn the_crate_readme_accounts_for_every_script_in_the_directory_it_draws() {
    let scripts = crate_scripts();
    assert!(
        scripts.len() >= 9,
        "only {} script(s) were read, so this walk sees almost nothing: {scripts:?}",
        scripts.len()
    );
    let missing = unaccounted_scripts(&scripts, &ops_row());
    assert!(
        missing.is_empty(),
        "the row a reader inventories the crate's tooling from does not describe \
         what the directory holds:\n  {}",
        missing.join("\n  ")
    );
}

#[test]
fn control_a_script_the_row_does_not_describe_is_reported() {
    let row = "| `ops/` | scripts local to the crate: build and sign a release, three \
               container checks, two kernel-capability probes, two source sweeps |";
    let scripts: Vec<String> = [
        "build-dashboard.sh",
        "build-release.sh",
        "sign-release.sh",
        "probe_one.py",
        "probe_two.py",
        "sweep_one.py",
        "sweep_two.py",
        "verify-a-in-container.sh",
        "verify-b-in-container.sh",
        "verify-c-in-container.sh",
    ]
    .iter()
    .map(|name| name.to_string())
    .collect();
    let missing = unaccounted_scripts(&scripts, row);
    assert_eq!(
        missing.len(),
        1,
        "a script the row never describes went unreported: {missing:?}"
    );
    assert!(
        missing[0].starts_with("build-dashboard.sh"),
        "the script reported is not the one the row leaves out: {}",
        missing[0]
    );

    let mut with_a_second_verb = scripts.clone();
    with_a_second_verb.push("publish-release.sh".to_string());
    let full = "| `ops/` | scripts local to the crate: build the dashboard bundle, \
                build and sign a release, three container checks, two \
                kernel-capability probes, two source sweeps |";
    let unnamed = unaccounted_scripts(&with_a_second_verb, full);
    assert_eq!(
        unnamed.len(),
        1,
        "a script sharing a word with one the row describes was taken for it: \
         {unnamed:?}"
    );
    assert!(
        unnamed[0].contains("publish"),
        "the script reported is not the one the row leaves out: {}",
        unnamed[0]
    );

    let short = "| `ops/` | scripts local to the crate: build the dashboard bundle, \
                 build and sign a release, two container checks, two \
                 kernel-capability probes, two source sweeps |";
    let counted = unaccounted_scripts(&scripts, short);
    assert_eq!(
        counted.len(),
        1,
        "a count the directory contradicts went unreported: {counted:?}"
    );
}

const NAMES_SOMETHING_ELSE: &[(&str, &str)] = &[
    (
        "terraform.tfstate",
        "the Terraform state filename included in project credential handling",
    ),
    ("config.toml", "the file the configuration is written in"),
    ("server.disconnect", "the notification the MCP server sends a network client before it closes that connection"),
    ("events.auth", "the authentication record beside a session's event log, from which its hash chain's first value is derived"),
    ("files.pythonhosted.org", "the Python package host the plugin-egress container check fetches its pinned wheels from"),
    ("mcp.tools_per_server", "a retired MCP setting the manual names only to say it is no longer read and how to remove it"),
    ("resolute.service", "the systemd user service unit a .deb or .rpm installs and setup writes"),
    ("resolute.socket", "the systemd user socket unit a .deb or .rpm installs and setup writes and switches on"),
    ("migrate.sh", "the shell memory migration an agent package may ship beside its manifest"),
    ("migrate.py", "the Python memory migration an agent package may ship beside its manifest"),
    ("projects.json", "the file in the data root that lists the projects made"),
    ("fence.key", "the private key in each session's folder that the boundaries around untrusted text are derived from"),
    ("poweroff.target", "a systemd power-off target the hard block refuses to start, isolate or restart"),
    ("reboot.target", "a systemd reboot target the hard block refuses to start, isolate or restart"),
    ("halt.target", "a systemd halt target the hard block refuses to start, isolate or restart"),
    ("core.worktree", "the Git configuration key that names the work tree a repository's metadata belongs to"),
    ("kexec.target", "a systemd kexec target the hard block refuses to start, isolate or restart"),
    ("projects.ids", "the file in the data root that records when projects were first given their ids"),
    ("projects.shape", "the file in the data root that marks the list of projects as written by a release that says its shape"),
    ("coordinators.json", "the file in the data root that names each project's coordinator session"),
    ("device_record.jsonl", "the file in the data root that records what each paired device changed"),
    ("admin_password.json", "the file in the data root that keeps the administrator password as a slow salted hash"),
    ("devices.json", "the pairing book in the data root that keeps paired-device credential hashes"),
    ("smart_devices.json", "the named smart-home device records and their low/high security levels"),
    ("identity.md", "the operator identity text loaded into every session"),
    ("device_keys.json", "the hardware device-key file in the data root that keeps authentication hashes"),
    ("update.json", "the file in the data root that keeps what the daemon last heard about a newer release"),
    ("update.log", "the file in the data root the updater the daemon starts writes its output to"),
    ("mail.json", "the file in the data root that keeps the operator's contact address"),
    ("resolute.previous", "the binary an update replaced, kept beside the new one"),
    (
        "secrets.toml",
        "the file credentials are written in, at 0600",
    ),
    ("pins.toml", "the file a skills directory pins its versions in"),
    (
        "resolute.toml",
        "the file a skill, a mode and an agent each declare themselves in",
    ),
    (
        "instructions.md",
        "the file a skill writes its instructions in",
    ),
    (
        "context.md",
        "the file a project carries standing instructions for its own work in, \
         read into every session run there and not writable by the agent",
    ),
    (
        "project.toml",
        "the file a project declares its name, roles and metrics in, under its own \
         .resolute folder",
    ),
    (
        "metrics.jsonl",
        "the file a project keeps its accepted Report entries in, under its own \
         .resolute folder",
    ),
    (
        "handoff.md",
        "the file a session leaves a note for the next one in, beside a project's \
         own configuration",
    ),
    (
        "events.jsonl.lock",
        "the lock a session takes while it appends to its event log",
    ),
    (
        "events.jsonl.torn",
        "the file beside a session's event log that keeps the bytes an interrupted write left as an unfinished last line, cut before the next record",
    ),
    (
        "events.chain",
        "the file a session's event chain is written to",
    ),
    (
        "events.pending",
        "the receipt beside a session's event log that names the append in progress, so a stop between the append and its chain entry can be finished on resume",
    ),
    (
        "latest.txt",
        "the file a release location publishes its current version in",
    ),
    (
        "resolute.session",
        "the label Orchestrate puts on each container a session starts, so the \
         operator can find and remove them with the runtime's own commands",
    ),
    (
        "auth.test",
        "a method of the Slack API this build calls, named so an operator reading \
         their own app's settings finds the field it answers with",
    ),
];

fn stands_under_a_free_table(name: &str) -> bool {
    let Some((parent, _)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        resolute::config::schema::declared_type(parent),
        Some(resolute::config::schema::Ty::MapOf(_) | resolute::config::schema::Ty::Free)
    )
}

fn mcp_method_names() -> Vec<String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/mcp/provider.rs");
    let source =
        std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    let mut out = Vec::new();
    for piece in source.split("        name: \"").skip(1) {
        if let Some(name) = piece.split('"').next() {
            out.push(name.to_string());
        }
    }
    out
}

fn daemon_message_types() -> Vec<String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/daemon/protocol.rs");
    let source =
        std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    let mut out = Vec::new();
    for piece in source.split("\"type\": \"").skip(1) {
        if let Some(name) = piece.split('"').next() {
            out.push(name.to_string());
        }
    }
    for line in source.lines() {
        let held = line.trim_start();
        if let Some(rest) = held.strip_prefix('"')
            && let Some((name, tail)) = rest.split_once('"')
            && tail.trim_start().starts_with("=> ClientMessage::")
        {
            out.push(name.to_string());
        }
    }
    out
}

fn dotted_names_in_the_documents() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for named in [
        "api.md",
        "install.md",
        "manual.md",
        "quickstart.md",
        "releasing.md",
    ] {
        let text = read_doc(named);
        let mut rest = text.as_str();
        while let Some(at) = rest.find('`') {
            let after = &rest[at + 1..];
            let Some(end) = after.find('`') else { break };
            let held = &after[..end];
            rest = &after[end + 1..];
            let dotted = held.contains('.')
                && held
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_')
                && held.starts_with(|c: char| c.is_ascii_lowercase())
                && !held.ends_with('.');
            if dotted && !out.iter().any(|(one, _): &(String, String)| one == held) {
                out.push((held.to_string(), named.to_string()));
            }
        }
    }
    out
}

#[test]
fn every_dotted_name_the_documents_print_is_one_this_build_answers_to() {
    let found = dotted_names_in_the_documents();
    assert!(
        found.len() > NAMES_SOMETHING_ELSE.len() + 4,
        "the walk read {} dotted name(s) out of the documents, so a name that \
         resolves to nothing would go unread: {found:?}",
        found.len()
    );

    let methods = mcp_method_names();
    assert!(
        methods.len() >= 8,
        "the walk read {} method name(s) out of the provider, so a document naming \
         one that is not there would read as accounted for",
        methods.len()
    );

    let messages = daemon_message_types();
    assert!(
        messages.iter().any(|held| held == "setting.set") && messages.len() >= 20,
        "the walk read {} message type(s) out of the daemon's protocol, so a document naming \
         one that is not there would read as accounted for",
        messages.len()
    );

    let mut stranded = Vec::new();
    for (name, doc) in &found {
        if messages.iter().any(|held| held == name) {
            continue;
        }
        if NAMES_SOMETHING_ELSE.iter().any(|(held, _)| held == name) {
            continue;
        }
        if resolute::config::schema::is_declared(name) {
            continue;
        }
        if methods.iter().any(|held| held == name) {
            continue;
        }
        stranded.push(format!("{doc}: {name}"));
    }
    assert!(
        stranded.is_empty(),
        "these are printed to a reader as names this build answers to, and it \
         answers to none of them — they are not configuration keys, not methods the \
         server offers, and no row says what else they are: {stranded:?}"
    );

    for (name, why) in NAMES_SOMETHING_ELSE {
        assert!(
            found.iter().any(|(held, _)| held == name),
            "no document prints `{name}`, so the row excusing it excuses nothing. \
             The row excuses it as {why}. Delete the row."
        );
        assert!(
            !resolute::config::schema::is_declared(name) || stands_under_a_free_table(name),
            "`{name}` is a key the schema declares, so the row calling it {why} \
             stands in front of the answer this gate would give on its own. Delete \
             the row."
        );
        assert!(
            !methods.iter().any(|held| held == name),
            "`{name}` is a method the server offers, so the row calling it {why} \
             stands in front of the answer this gate would give on its own. Delete \
             the row."
        );
    }
}

fn client_message_types(protocol: &str) -> Vec<String> {
    let parser = protocol
        .split("pub fn parse(line: &str) -> Result<ClientMessage, String> {")
        .nth(1)
        .expect("the client message parser is in protocol.rs");
    let body = parser.split("\n    }\n").next().unwrap_or_default();
    let mut found: Vec<String> = body
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix('"'))
        .filter_map(|rest| rest.split_once("\" =>").map(|(name, _)| name.to_string()))
        .collect();
    found.sort();
    found.dedup();
    found
}

#[test]
fn every_message_a_client_may_send_has_a_row_in_the_integration_guide() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let protocol = std::fs::read_to_string(root.join("src/daemon/protocol.rs")).expect("protocol.rs is readable");
    let api = std::fs::read_to_string(root.join("docs/api.md")).expect("api.md is readable");
    let types = client_message_types(&protocol);
    assert!(
        types.len() >= 40 && types.iter().any(|t| t == "session.start") && types.iter().any(|t| t == "answer"),
        "the walk of the client message parser found {} types, so a clean result would prove nothing: {types:?}",
        types.len()
    );
    let table = client_messages_table(&api);
    assert!(
        table.contains("| `session.start` |") && !table.contains("### Server messages"),
        "the walk did not find the client messages table of docs/api.md, so a clean result would prove nothing"
    );
    let missing: Vec<&String> = types.iter().filter(|t| !table.contains(&format!("| `{t}` |"))).collect();
    assert!(
        missing.is_empty(),
        "the daemon accepts these messages and the client messages table of docs/api.md, which says it is the whole of what a client needs, has no row for them: {missing:?}"
    );
}

fn client_message_fields(protocol: &str) -> Vec<(String, Vec<String>)> {
    let parser = protocol
        .split("pub fn parse(line: &str) -> Result<ClientMessage, String> {")
        .nth(1)
        .expect("the client message parser is in protocol.rs");
    let body = parser.split("\n    }\n").next().unwrap_or_default();
    let mut arms: Vec<(String, String)> = Vec::new();
    for line in body.lines() {
        let opened = line
            .trim_start()
            .strip_prefix('"')
            .and_then(|rest| rest.split_once("\" =>"))
            .map(|(name, rest)| (name.to_string(), rest.to_string()));
        match (opened, arms.last_mut()) {
            (Some((name, rest)), _) => arms.push((name, rest)),
            (None, Some((_, text))) => {
                text.push('\n');
                text.push_str(line);
            }
            (None, None) => {}
        }
    }
    arms.into_iter()
        .map(|(name, text)| {
            let mut fields: Vec<String> = Vec::new();
            for opener in ["object, \"", ".get(\""] {
                for piece in text.split(opener).skip(1) {
                    if let Some((field, _)) = piece.split_once('"') {
                        fields.push(field.to_string());
                    }
                }
            }
            if text.contains("a_value_written_as_text(object)") {
                fields.push("value".to_string());
            }
            for piece in text.split("these_fields(object, &[").skip(1) {
                let listed = piece.split(']').next().unwrap_or_default();
                fields.extend(listed.split(',').filter_map(|name| name.trim().strip_prefix('"')?.strip_suffix('"').map(str::to_string)));
            }
            fields.retain(|field| field != "type");
            fields.sort();
            fields.dedup();
            (name, fields)
        })
        .collect()
}

fn fields_a_row_does_not_name(table: &str, arms: &[(String, Vec<String>)]) -> Vec<String> {
    let mut missing = Vec::new();
    for (name, fields) in arms {
        let row = table
            .lines()
            .find(|line| line.starts_with(&format!("| `{name}` |")))
            .unwrap_or_default();
        for field in fields {
            if !row.contains(&format!("`{field}`")) {
                missing.push(format!("{name}.{field}"));
            }
        }
    }
    missing
}

#[test]
fn every_field_the_client_message_parser_reads_is_named_in_its_row() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let protocol = std::fs::read_to_string(root.join("src/daemon/protocol.rs")).expect("protocol.rs is readable");
    let api = std::fs::read_to_string(root.join("docs/api.md")).expect("api.md is readable");
    let arms = client_message_fields(&protocol);
    let read: usize = arms.iter().map(|(_, fields)| fields.len()).sum();
    assert!(
        arms.iter().any(|(name, fields)| name == "session.start" && fields.iter().any(|f| f == "yes_fs_read"))
            && arms.iter().any(|(name, fields)| name == "setting.set" && fields.iter().any(|f| f == "value"))
            && read >= 60,
        "the walk of the client message parser read {read} fields, so a clean result would prove nothing: {arms:?}"
    );
    let missing = fields_a_row_does_not_name(&client_messages_table(&api), &arms);
    assert!(
        missing.is_empty(),
        "the daemon reads these fields of a client message and the message's row in docs/api.md does not name them: {missing:?}"
    );
}

#[test]
fn control_a_field_the_parser_reads_and_the_row_omits_is_found() {
    let planted = "    pub fn parse(line: &str) -> Result<ClientMessage, String> {\n        Ok(match kind.as_str() {\n            \"one\" => ClientMessage::One {\n                id: required(object, \"id\")?,\n                quiet: object.get(\"quiet\").and_then(Value::as_bool),\n            },\n            \"two\" => ClientMessage::Two,\n        })\n    }\n";
    let arms = client_message_fields(planted);
    assert_eq!(arms, vec![("one".to_string(), vec!["id".to_string(), "quiet".to_string()]), ("two".to_string(), Vec::new())]);
    let table = "| `one` | Required string `id`. |\n| `two` | No payload fields. |\n";
    assert_eq!(fields_a_row_does_not_name(table, &arms), vec!["one.quiet".to_string()]);
}

#[test]
fn control_a_field_read_through_a_field_list_is_found() {
    let planted = "    pub fn parse(line: &str) -> Result<ClientMessage, String> {\n        Ok(match kind.as_str() {\n            \"three\" => ClientMessage::Three {\n                args: these_fields(object, &[\"card\", \"shift\"]),\n            },\n        })\n    }\n";
    let arms = client_message_fields(planted);
    assert_eq!(arms, vec![("three".to_string(), vec!["card".to_string(), "shift".to_string()])]);
    let table = "| `three` | String `card`. |\n";
    assert_eq!(fields_a_row_does_not_name(table, &arms), vec!["three.shift".to_string()]);
}

fn client_messages_table(api: &str) -> String {
    format!("\n{api}")
        .split("\n### ")
        .find(|section| section.starts_with("Client messages\n"))
        .unwrap_or_default()
        .to_string()
}

#[test]
fn control_a_row_for_a_reply_does_not_stand_for_a_row_for_the_message() {
    let api = "### Client messages\n\n| `ping` | asks |\n\n### Server messages\n\n| `answer` | replies |\n";
    let table = client_messages_table(api);
    assert!(table.contains("| `ping` |"), "the control failed: the client table was not found: {table:?}");
    assert!(!table.contains("| `answer` |"), "a reply row was read as a client message row: {table:?}");
}

#[test]
fn control_the_parser_walk_reads_message_names_and_nothing_else() {
    let planted = "    pub fn parse(line: &str) -> Result<ClientMessage, String> {\n        Ok(match kind.as_str() {\n            \"one.kind\" => ClientMessage::One,\n            \"two\" => ClientMessage::Two {\n                field: required(object, \"field\")?,\n            },\n        })\n    }\n";
    assert_eq!(client_message_types(planted), vec!["one.kind".to_string(), "two".to_string()]);
}

#[test]
fn the_manual_distinguishes_operator_sessions_from_agent_cost_limits() {
    let manual = read_doc("manual.md");
    for heading in ["## Configuration", "### Tool call budgets", "## Agents"] {
        let section = manual.split_once(heading).unwrap_or_else(|| panic!("the manual has no {heading}" )).1;
        let section = section.split("\n## ").next().unwrap();
        assert!(section.contains("Sessions you start yourself have no cost limit"), "{heading} does not say that the sessions you start have no cost limit");
        assert!(section.contains("agent") && section.contains("daily") && section.contains("monthly"), "{heading} does not identify the agent's daily and monthly cost budgets");
    }
}

#[test]
fn the_manual_says_a_canary_address_loses_its_userinfo_and_keeps_its_host() {
    let manual = read_doc("manual.md");
    let paragraph = manual.split("\n\n").find(|paragraph| paragraph.contains("The Canaries view shows a web canary's address" )).unwrap();
    assert!(paragraph.contains("username and password are removed") && paragraph.contains("scheme, host and port"), "the manual does not describe removing a canary address's userinfo while retaining its host: {paragraph}");
    assert!(!paragraph.contains("a password in the address, or"), "the manual claims a password withholds the whole address: {paragraph}");
    assert!(paragraph.contains("an `@` past its host withholds the address entirely"), "the ambiguous address exception is missing: {paragraph}");
}

#[test]
fn the_manual_reserves_agent_spend_using_each_in_flight_calls_model() {
    let manual = read_doc("manual.md");
    let flat = manual.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(!flat.contains("judged by the agent's costliest call so far"), "the manual describes one cost estimate across all the agent's models");
    assert!(!flat.contains("Until a call of the agent has ended since the daemon started"), "the manual claims one known call prices every model");
    assert!(flat.contains("largest reported cost for that agent and that call's model"), "the manual does not identify the per-model reservation");
    assert!(flat.contains("a model with no reported cost since the daemon started"), "the manual does not describe an unknown per-model cost");
}

#[test]
fn refusal_notices_are_documented_for_operators_and_event_readers() {
    let manual = read_doc("manual.md");
    let api = read_doc("api.md");
    assert!(manual.contains("A tool refusal also reaches the operator directly"), "the manual omits direct operator refusal notices");
    assert!(api.contains("`kind: \"refusal\"` and `after_secs: 0`"), "the API omits the refusal notice fields");
    assert!(api.contains("does not mean the call is still running"), "the API conflates refusal and pending notices");
    assert!(api.contains("`tool_result` marks a deliberate refusal with `refused: true`"), "the API omits the deliberate refusal result marker");
}

#[test]
fn network_mcp_lockdown_is_documented_for_every_trust_level() {
    let api = read_doc("api.md");
    let threat = std::fs::read_to_string(repository().join("SECURITY.md")).unwrap();
    for (name, text) in [("API", api), ("security policy", threat)] {
        assert!(text.contains("Lockdown suspends SSE and WebSocket MCP clients, including operator tokens"), "{name} omits network MCP lockdown at operator trust");
        assert!(text.contains("Local Unix-socket and stdio MCP clients remain available"), "{name} omits the local transport boundary");
        assert!(text.contains("answers to earlier permission questions are ignored"), "{name} omits pending permission answers during lockdown");
    }
}

#[test]
fn the_manual_says_what_the_protected_file_rule_does_not_stop_through_bash() {
    let manual = read_doc("manual.md");
    let paragraph = manual
        .split("\n\n")
        .find(|paragraph| paragraph.starts_with("**identity.md.**"))
        .expect("the manual's identity.md paragraph");
    let flat = paragraph.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.contains("No file tool writes identity.md"), "the control failed: the paragraph no longer states the rule: {flat}");
    for said in ["Bash", "config.toml", "Rebel Mode"] {
        assert!(flat.contains(said), "the identity.md paragraph does not say what the rule leaves to Bash (`{said}` missing): {flat}");
    }
}

#[test]
fn the_ssh_tunnel_route_is_said_to_need_the_dashboard_left_on_loopback_wherever_it_is_offered() {
    let quickstart = read_doc("quickstart.md");
    let tailnet = quickstart.split("\n\n").find(|paragraph| paragraph.starts_with("**Over a tailnet**")).expect("the quickstart's tailnet paragraph");
    let manual = read_doc("manual.md");
    let away = manual.split("\n\n").find(|paragraph| paragraph.starts_with("On a server with no browser on it and no home network")).expect("the manual's tailnet-only paragraph");
    for (place, said) in [("the quickstart's tailnet paragraph", tailnet), ("the manual's tailnet-only paragraph", away)] {
        let flat = said.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("ssh"), "the control failed: {place} no longer offers the ssh tunnel: {flat}");
        assert!(
            flat.contains("dashboard.bind") && flat.contains("loopback"),
            "{place} offers an ssh tunnel to the machine without saying it needs `dashboard.bind` left on loopback, and a dashboard bound to a tailnet address has no loopback listener for the tunnel to reach: {flat}"
        );
    }
}

#[test]
fn project_manifest_read_boundaries_are_documented() {
    let manual = read_doc("manual.md");
    assert!(manual.contains("Manifest reads refuse symbolic links in the project's .resolute/project.toml or its path within the project"), "the manual omits the manifest path boundary");
    assert!(manual.contains("a regular UTF-8 file no larger than 4 MiB"), "the manual omits the manifest file and size requirements");
}

#[test]
fn history_repair_directory_refusal_is_documented() {
    let manual = read_doc("manual.md");
    assert!(manual.contains("Metric-history repair holds the project's `.resolute` directory open"), "the manual omits the held repair directory");
    assert!(manual.contains("A changed or refused directory stops the command with a named refusal"), "the manual omits the command-level directory refusal");
    assert!(manual.contains("Other repair failures may still return the readable history"), "the manual overstates the repair failure boundary");
}

#[test]
fn notebook_output_link_refusal_is_documented() {
    let manual = read_doc("manual.md");
    assert!(manual.contains("The executed output must be a regular file with neither a symbolic link nor another hard link"), "the manual omits the executed notebook output boundary");
    assert!(manual.contains("A refused output leaves the original notebook unchanged"), "the manual omits the notebook failure outcome");
}

#[test]
fn the_tailnet_instructions_state_the_loopback_tunnels_listener_requirement() {
    let quickstart = read_doc("quickstart.md");
    let tailnet = quickstart.split_once("**Over a tailnet**").unwrap().1.split("\n\n").next().unwrap();
    assert!(tailnet.contains("The loopback tunnel above requires a loopback listener"), "the tailnet instructions offer a loopback tunnel without its listener requirement");
    let manual = read_doc("manual.md");
    assert!(manual.contains("The loopback tunnel requires the dashboard to listen on loopback"), "the manual omits the tunnel listener requirement");
}

#[test]
fn lockdown_docs_distinguish_protocol_handshakes_from_operational_requests() {
    let manual = read_doc("manual.md");
    let api = read_doc("api.md");
    assert!(manual.contains("Protocol initialization and ping still answer"), "the manual incorrectly says every network MCP request is refused during lockdown");
    assert!(api.contains("`initialize` and `ping` still answer"), "the API omits the protocol-only lockdown exceptions");
    let policy = std::fs::read_to_string(repository().join("SECURITY.md")).unwrap();
    assert!(policy.contains("protocol initialization and ping still answer"), "the security policy omits the protocol-only lockdown exceptions");
}

#[test]
fn the_manual_says_what_the_pages_model_add_takes_and_no_more() {
    let manual = read_doc("manual.md");
    let section = manual.split("### Choosing a model from the dashboard").nth(1).and_then(|rest| rest.split("\n### ").next()).expect("the manual's dashboard model section");
    let flat = section.split_whitespace().collect::<Vec<_>>().join(" ");
    let page = std::fs::read_to_string(repository().join("dashboard/src/components/SettingsModels.tsx")).expect("the Providers models source");
    assert!(page.contains("type: 'model.add', provider, id }"), "the control failed: the page's Add no longer sends only an id for the provider in use, so this row must be revisited");
    assert!(
        !flat.contains("unless you choose another") && !flat.contains("the name and window you give"),
        "the manual says the page's Add lets you choose a provider, a name and a window, and the page takes an id for the provider in use only: {flat}"
    );
    assert!(flat.contains("select any configured provider in Provider for adding models and enter its model id") && flat.contains("resolute models edit"), "the manual does not say the page takes an id for the provider chosen for adding and how the window is set: {flat}");
}

#[test]
fn the_architecture_names_the_dashboards_http_json_transport() {
    let text = std::fs::read_to_string(repository().join("ARCHITECTURE.md")).unwrap();
    let shape = text.split_once("## Shape").unwrap().1.split("## Implementation").next().unwrap();
    assert!(shape.contains("HTTP JSON requests + NDJSON stream"), "the architecture does not name the dashboard's HTTP request and stream transport");
    assert!(shape.contains("NDJSON is newline-delimited JSON"), "the dashboard stream format is not explained");
    assert!(!shape.contains("WebSocket over loopback HTTP"), "the architecture claims the dashboard uses WebSocket");
}

#[test]
fn the_quickstart_distinguishes_permission_checks_from_a_new_question() {
    let text = read_doc("quickstart.md");
    assert!(!text.contains("asks before anything that changes your machine"), "the quickstart promises a question even when existing authority permits the call");
    assert!(text.contains("Existing session or standing grants can permit a call without another question"), "the quickstart omits calls already covered by grants");
    assert!(text.contains("Rebel Mode can suppress ordinary permission questions"), "the quickstart omits deliberate prompt suppression");
}

#[test]
fn the_architecture_limits_model_support_to_its_api_adapters() {
    let text = std::fs::read_to_string(repository().join("ARCHITECTURE.md")).unwrap();
    assert!(!text.contains("it runs any model"), "the architecture promises support beyond the available API adapters");
    assert!(text.contains("supported API adapters: OpenAI-compatible, Anthropic, Google Gemini and llama.cpp"), "the architecture does not name its supported API adapters");
}

#[test]
fn the_quickstart_describes_arm_as_a_best_effort_build() {
    let text = read_doc("quickstart.md");
    assert!(text.contains("ARM64 is a best-effort build target"), "the quickstart promises an ARM64 runtime rather than its build support");
    assert!(text.contains("not run on an ARM64 machine as part of a release"), "the quickstart omits the ARM64 runtime verification limit");
}

#[test]
fn the_architecture_separates_ipv6_address_and_prefix_bans() {
    let text = std::fs::read_to_string(repository().join("ARCHITECTURE.md")).unwrap();
    assert!(text.contains("An IPv6 /64 is banned only after failures from three distinct addresses"), "the architecture conflates an IPv6 address ban with a prefix ban");
    assert!(text.contains("Loopback addresses are never banned by address"), "the architecture omits the loopback source-ban boundary");
}

#[test]
fn the_readme_names_the_musl_builds_c_compiler() {
    let text = std::fs::read_to_string(repository().join("README.md")).unwrap();
    let build = text.split_once("## Building it").unwrap().1;
    assert!(build.contains("a musl C compiler"), "the README's Rust build instructions omit the C compiler needed by bundled dependencies");
    assert!(build.contains("CC_x86_64_unknown_linux_musl=musl-gcc"), "the README omits the compiler-name override used by the build image");
    assert!(build.contains("Node and npm"), "the README omits the page build and test toolchain");
}

#[test]
fn the_architecture_puts_the_wake_depth_check_before_concurrency() {
    let text = std::fs::read_to_string(repository().join("ARCHITECTURE.md")).unwrap();
    assert!(text.contains("depth, concurrency, budget and rate, in that order"), "the architecture gives the wrong precedence for wake admission");
    assert!(!text.contains("concurrency, depth, budget and rate, in that order"), "the architecture puts concurrency before the runaway-depth refusal");
}

#[test]
fn the_architecture_names_prompt_library_operations_without_a_stale_count() {
    let text = std::fs::read_to_string(repository().join("ARCHITECTURE.md")).unwrap();
    assert!(!text.contains("the six backend functions"), "the architecture understates the prompt library's operations");
    assert!(text.contains("favorites, usage counts and category management"), "the architecture omits the prompt library's other supported operations");
}

#[test]
fn the_architecture_calls_the_prompt_library_path_a_default() {
    let text = std::fs::read_to_string(repository().join("ARCHITECTURE.md")).unwrap();
    assert!(text.contains("by default at `prompts/library.db`"), "the architecture presents the prompt library's default path as fixed");
    assert!(text.contains("`stores.prompts` can place it elsewhere"), "the architecture omits the configured prompt store location");
}

#[test]
fn the_architecture_distinguishes_streaming_file_readers_from_whole_file_caps() {
    let text = std::fs::read_to_string(repository().join("ARCHITECTURE.md")).unwrap();
    assert!(!text.contains("the one reader every peer reply and every model-named file goes through"), "the architecture claims one file reader although tools also stream or read beneath a held directory");
    assert!(text.contains("File tools also use checked streaming and descriptor-relative readers"), "the architecture omits the other file reader paths");
    assert!(text.contains("Read limits each line rather than the whole file"), "the architecture turns a per-line limit into a whole-file cap");
}

#[test]
fn the_readme_reports_test_coverage_without_promising_every_host_is_green() {
    let text = std::fs::read_to_string(repository().join("README.md")).unwrap();
    assert!(!text.contains("The unit tests and the integration suites are green."), "the README presents a passing result as an unconditional property of the source");
    assert!(text.contains("Unit and integration checks are included"), "the README no longer identifies its test coverage");
    assert!(text.contains("escape ledger fails, rather than passes, when an escape attempt cannot be measured"), "the README omits the host-dependent escape measurement boundary");
}

#[test]
fn the_architecture_scopes_admin_deletion_to_stored_records() {
    let text = std::fs::read_to_string(repository().join("ARCHITECTURE.md")).unwrap();
    assert!(!text.contains("any delete needs admin"), "the architecture makes all tool file deletion require Admin");
    assert!(text.contains("deleting stored records needs admin"), "the architecture omits the stored-record deletion boundary");
    assert!(text.contains("file changes by tools follow tool permissions"), "the architecture does not distinguish tool work from record deletion");
}

#[test]
fn the_architecture_describes_checkpointing_between_database_holds() {
    let text = std::fs::read_to_string(repository().join("ARCHITECTURE.md")).unwrap();
    assert!(!text.contains("write-ahead log is checkpointed empty under the hold"), "the architecture says checkpointing happens while the read hold is retained");
    assert!(text.contains("a read hold is accepted only when its write-ahead log has no extra committed pages"), "the architecture omits the database-copy acceptance condition");
    assert!(text.contains("otherwise it releases the hold, checkpoints and retries"), "the architecture omits the checkpoint retry order");
}

#[test]
fn the_architecture_says_event_logging_can_continue_without_its_lock() {
    let text = std::fs::read_to_string(repository().join("ARCHITECTURE.md")).unwrap();
    assert!(text.contains("A session event can still be appended if its lock cannot be taken"), "the architecture promises locking where event recording deliberately continues without it");
    assert!(text.contains("a warning names the lost protection"), "the architecture omits the event-log lock warning");
}

#[test]
fn the_architecture_scopes_torn_tail_trimming_to_the_event_log() {
    let text = std::fs::read_to_string(repository().join("ARCHITECTURE.md")).unwrap();
    assert!(!text.contains("the one append path that removes bytes"), "the architecture describes all storage appends as immutable despite retained-record trimming");
    assert!(text.contains("trims an unfinished last line only while an event-log writer holds the lock"), "the architecture omits the scoped torn-tail trimming rule");
}

#[test]
fn the_architecture_says_a_missing_receipt_reduces_crash_repair() {
    let text = std::fs::read_to_string(repository().join("ARCHITECTURE.md")).unwrap();
    assert!(!text.contains("Before each append a receipt"), "the architecture promises a receipt for every event despite its reported best-effort path");
    assert!(text.contains("If a receipt cannot be stored, the event is still written and chained"), "the architecture omits the receipt-write failure outcome");
    assert!(text.contains("automatic repair of an interrupted chain write needs that receipt"), "the architecture omits the missing-receipt consequence");
}

#[test]
fn the_architecture_says_secrets_has_a_schema_row_and_feeds_redaction() {
    let text = std::fs::read_to_string(repository().join("ARCHITECTURE.md")).unwrap();
    assert!(text.contains("The schema includes `[secrets]`"), "the architecture leaves it unclear whether the current secrets table is stripped");
    assert!(text.contains("values also feed secret redaction"), "the architecture omits how accepted inline secrets reach redaction");
}

#[test]
fn the_manual_explains_the_command_discovery_accounting_budget() {
    let manual = read_doc("manual.md");
    assert!(manual.contains("Command discovery also has a 4 MiB accounting budget"), "the manual omits the command discovery budget");
    assert!(manual.contains("counts parsed words and command candidates as well as the original text"), "the manual treats discovery accounting as only a command-length limit");
    assert!(manual.contains("The accounting budget is not a wall-clock deadline"), "the manual promises more than a retained-work budget measures");
}

#[test]
fn the_manual_distinguishes_the_classifier_override_from_the_reader_budget() {
    let manual = read_doc("manual.md");
    assert_eq!(resolute::sandbox::catastrophic::default_posture("Command discovery limit"), resolute::sandbox::catastrophic::Posture::Blocked);
    assert_eq!(resolute::sandbox::catastrophic::posture_key("Command discovery limit"), "rebel.overrides.command_discovery_limit");
    let fixture = Fixture::new("command-discovery-override");
    for (value, expected) in [("confirm", resolute::sandbox::catastrophic::Posture::Confirm), ("allow", resolute::sandbox::catastrophic::Posture::Allow)] {
        fixture.write_config(&format!("[rebel.overrides]\ncommand_discovery_limit = {value:?}\n"));
        let config = resolute::config::load(&resolute::config::load::Paths {
            system_dir: fixture.root.join("system"), user_dir: fixture.home(), project_dir: fixture.home(),
        }).expect("the operator override configuration loads");
        assert_eq!(resolute::sandbox::catastrophic::configured_posture(Some(&config), "Command discovery limit"), expected);
    }
    assert!(manual.contains("`rebel.overrides.command_discovery_limit` to `confirm` or `allow`"), "the manual omits the classifier's operator override");
    assert!(manual.contains("does not increase the independent argument and network reader's budget"), "the manual presents a classifier override as permission to exceed the independent reader budget");
    assert!(manual.contains("blocked by default even in Rebel Mode"), "the manual omits the default discovery posture");
}

#[test]
fn the_manual_documents_the_unreadable_program_prompt_and_its_key() {
    let manual = read_doc("manual.md");
    assert_eq!(resolute::sandbox::catastrophic::posture_key("Unreadable program"), "rebel.overrides.unreadable_program");
    assert_eq!(resolute::sandbox::catastrophic::default_posture("Unreadable program"), resolute::sandbox::catastrophic::Posture::Allow);
    let fixture = Fixture::new("unreadable-program-override");
    for (value, expected) in [("confirm", resolute::sandbox::catastrophic::Posture::Confirm), ("blocked", resolute::sandbox::catastrophic::Posture::Blocked)] {
        fixture.write_config(&format!("[rebel.overrides]\nunreadable_program = {value:?}\n"));
        let config = resolute::config::load(&resolute::config::load::Paths {
            system_dir: fixture.root.join("system"), user_dir: fixture.home(), project_dir: fixture.home(),
        }).expect("the operator override configuration loads");
        assert_eq!(resolute::sandbox::catastrophic::configured_posture(Some(&config), "Unreadable program"), expected);
    }
    assert!(manual.contains("This is the unreadable program prompt"), "the manual does not name the unreadable program prompt");
    assert!(manual.contains("as in `$EDITOR notes.md`"), "the manual does not say what raises the unreadable program prompt");
    assert!(manual.contains("it follows `rebel.overrides.unreadable_program`"), "the manual omits the unreadable program key");
    assert!(manual.contains("`allow`, the default, runs it without a question"), "the manual omits the unreadable program default");
    assert!(manual.contains("### When what a command runs cannot be read"), "the unreadable refusal names a missing heading");
    assert!(manual.contains("### When a command is too large to read"), "the discovery refusal names a missing heading");
    assert!(manual.contains("any write to `/proc/sysrq-trigger`"), "the manual omits the sysrq power switch");
    for tool in ["`mke2fs`", "`mkswap`", "`parted`", "`sfdisk`", "`fdisk`", "`gdisk`", "`cgdisk`", "`dcfldd`", "`ddrescue`"] {
        assert!(manual.contains(tool), "the manual's hard-block table omits {tool}");
    }
}

#[test]
fn the_security_policy_names_command_discovery_accounting_and_its_refusal() {
    let policy = std::fs::read_to_string(repository().join("SECURITY.md")).unwrap();
    assert!(policy.contains("Command discovery has a 4 MiB accounting budget"), "the security policy omits command discovery resource accounting");
    assert!(policy.contains("Exhaustion is refused before execution"), "the security policy omits discovery exhaustion's failure outcome");
    assert!(policy.contains("the classifier override does not raise the independent argument and network reader's budget"), "the security policy omits the separate reader boundary");
}

#[test]
fn the_short_release_procedure_builds_the_verifier_the_packagers_refuse_to_run_without() {
    let packager = std::fs::read_to_string(repository().join("crates/resolute/packaging/build-deb.sh")).expect("the deb packager");
    assert!(packager.contains("resolute-release-verifier") && packager.contains("is missing"), "the control failed: the deb packager no longer needs the trusted release verifier, so this row must be revisited");
    let releasing = read_doc("releasing.md");
    let short = releasing.split("## The short version").nth(1).and_then(|rest| rest.split("```").nth(1)).expect("the short version's commands");
    let built = short.lines().position(|line| line.contains("cargo build --bin resolute-release-verifier"));
    let packaged = short.lines().position(|line| line.contains("packaging/build-deb.sh"));
    assert!(
        built.is_some_and(|built| packaged.is_some_and(|packaged| built < packaged)),
        "the short release procedure runs packaging/build-deb.sh without first building resolute-release-verifier, which the packager refuses to run without, so a maintainer following it stops at the packager: {short}"
    );
}

#[test]
fn the_install_guide_names_the_packagers_trusted_verifier() {
    let text = plain(&read_doc("install.md"));
    assert!(text.contains("the packagers use the trusted resolute-release-verifier helper, not the minisign command"));
    assert!(text.contains("resolute_package_verifier"));
}

#[test]
fn both_release_recipes_build_the_helper_in_an_explicit_target_directory() {
    for name in ["install.md", "releasing.md"] {
        let text = read_doc(name);
        assert!(text.contains("export CARGO_TARGET_DIR=\"${CARGO_TARGET_DIR:-$PWD/target}\""), "{name} leaves the helper's target directory implicit");
        let helper = text.find("cargo build --bin resolute-release-verifier").expect("the recipe builds the trusted verifier");
        let package = text.find("packaging/build-deb.sh amd64").expect("the recipe makes a package");
        assert!(helper < package, "{name} packages before preparing its trusted verifier");
    }
}

#[test]
fn download_checks_are_not_described_as_checksum_authentication() {
    for name in ["install.md", "releasing.md"] {
        let text = plain(&read_doc(name).replace("\n> ", "\n"));
        assert!(text.contains("a checksum from the download location alone does not authenticate a release"), "{name} does not distinguish authenticity from the checksum");
        assert!(text.contains("a release signing public key you authenticated independently"), "{name} does not say where trust comes from");
        assert!(!text.contains("trust mechanism: sha256 checksum verification"));
        assert!(!text.contains("to verify a release, use the sha256 checksum"));
    }
}

#[test]
fn manual_verification_quotes_the_public_key_placeholder() {
    let text = read_doc("install.md");
    assert!(text.contains("-P '<trusted release public key>'"));
    assert!(!text.contains("-P <"));
}

#[test]
fn cross_architecture_signing_does_not_claim_a_native_check() {
    let text = plain(&read_doc("releasing.md"));
    assert!(text.contains("if no native artifact is signed, that native verification is not measured by this script"));
}

#[test]
fn device_duplicates_keep_the_required_field_shape_checks() {
    let text = plain(&read_doc("devices.md"));
    assert!(text.contains("a duplicate is recognized after contract and required-field type checks"));
    assert!(!text.contains("before anything else in the body is judged"));
}

#[test]
fn device_recording_does_not_promise_a_successful_write_on_failure() {
    let text = plain(&read_doc("devices.md"));
    assert!(text.contains("an audit-write failure returns unavailable rather than promising a record was saved"));
}

#[test]
fn hardware_keys_are_distinguished_from_browser_pairing() {
    let text = plain(&read_doc("devices.md"));
    assert!(text.contains("hardware wake keys are separate from paired browser devices"));
    assert!(text.contains("there are no device levels or pins"));
    assert!(text.contains("every browser enters the user password at each open"));
    assert!(text.contains("full operator access after password unlock"));
    assert!(text.contains("short code"));
}

#[test]
fn the_device_guide_distinguishes_printed_and_page_renewal_links() {
    let text = plain(&read_doc("devices.md"));
    let minutes = resolute::daemon::browser::LAUNCH_LINK_LIFETIME.as_secs() / 60;
    assert!(text.contains(&format!("a printed launch link opens one page once within {minutes} minutes")));
    assert!(text.contains("the spare has no ten-minute expiry of its own"));
    assert!(text.contains("successful renewal returns a replacement token and its next spare"));
    assert!(text.contains("the old page token and spare must be presented together from the original source address"));
    assert!(text.contains(&format!("the shared launch store holds at most {} links", resolute::daemon::browser::LAUNCH_LINKS_HELD)));
}

#[test]
fn the_device_guide_names_renewal_withdrawal_and_lockdown_scope() {
    let text = plain(&read_doc("devices.md"));
    assert!(text.contains("goodbye, sign-out, device removal or a lockdown that suspends the page withdraws its spare"));
    assert!(text.contains("local unix-socket and stdio mcp clients remain available"));
}

#[test]
fn the_install_guide_does_not_equate_the_release_page_with_an_installer_asset() {
    let text = plain(&read_doc("install.md"));
    assert!(text.contains("before a release is published, the latest installer asset may return 404"));
    assert!(!text.contains("until then that address answers 404"));
}

#[test]
fn release_downloads_do_not_claim_one_physical_host() {
    let text = plain(&read_doc("releasing.md"));
    assert!(text.contains("no separately managed download host is required"));
    assert!(!text.contains("nothing is served from any other host"));
}

#[test]
fn release_measurement_names_the_container_drives_prerequisites() {
    let text = plain(&read_doc("releasing.md"));
    assert!(text.contains("systemd user session"));
    assert!(text.contains("delegated cpu, memory and pids controllers"));
    assert!(text.contains("git and node"));
    assert!(text.contains("a preflight refusal is not a measured enforcement pass"));
}

#[test]
fn release_source_correspondence_names_the_clean_tree_guard() {
    let text = plain(&read_doc("releasing.md"));
    assert!(text.contains("the build refuses tracked changes before archiving head"));
    assert!(text.contains("commit the intended changes and verify a clean checkout before building"));
}

#[test]
fn device_queue_expiry_explains_a_backward_clock() {
    let text = plain(&read_doc("devices.md"));
    assert!(text.contains("if the clock moves back before a queued wake's recorded admission time, it is refused because expiry cannot be verified"));
}

#[test]
fn device_event_warnings_do_not_cover_every_malformed_record() {
    let text = plain(&read_doc("devices.md"));
    assert!(text.contains("warnings cover successfully parsed, non-object json outcomes"));
    assert!(text.contains("a line or outcome string that does not parse as json is skipped without these warnings"));
}

#[test]
fn release_build_image_does_not_claim_exact_toolchain_identity() {
    let text = plain(&read_doc("releasing.md"));
    assert!(text.contains("the image tag and apt packages are not pinned by digest or exact package version"));
    assert!(text.contains("the host check compares rust major/minor, not the compiler's patch version"));
}

#[test]
fn hardware_transport_does_not_claim_end_client_locality() {
    let text = plain(&read_doc("devices.md"));
    assert!(text.contains("an undeclared headerless loopback proxy is indistinguishable from a direct loopback request"));
    assert!(text.contains("the transport check cannot prove that its end client is local"));
}

#[test]
fn local_model_memory_is_guidance_not_a_runtime_requirement() {
    let text = plain(&read_doc("install.md"));
    assert!(text.contains("model memory figures are planning estimates, not enforced requirements or measured capacity guarantees"));
    assert!(text.contains("a dedicated gpu is not a resolute requirement"));
    assert!(!text.contains("12gb+ vram, dedicated gpu"));
}

#[test]
fn hardware_key_revocation_is_not_a_job_cancellation() {
    let text = plain(&read_doc("devices.md"));
    assert!(text.contains("revocation refuses new authentication and is rechecked by long polls"));
    assert!(text.contains("it does not cancel an admission already in progress or work already admitted"));
}

#[test]
fn the_no_user_manager_repair_names_the_explicit_setup_step() {
    let text = plain(&read_doc("install.md"));
    assert!(text.contains("if no systemd user manager is available, no unit is written"));
    assert!(text.contains("the explicit resolute setup systemd step explains this"));
}

#[test]
fn installation_profile_failure_does_not_imply_landlock_support() {
    let text = plain(&read_doc("install.md"));
    assert!(text.contains("remaining filesystem protection depends on the active sandbox layer and kernel support"));
    assert!(!text.contains("and landlock stays in force"));
}

#[test]
fn installation_kernel_limits_admit_the_unheld_network_paths() {
    let text = plain(&read_doc("install.md"));
    assert!(text.contains("udp and connections to another host on that port remain unheld"));
}

#[test]
fn the_manual_says_what_an_orchestrate_build_fetches_by_itself() {
    let manual = read_doc("manual.md");
    let source = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/tools/orchestrate.rs")).expect("orchestrate source");
    let build = source.split("\nfn build(").nth(1).and_then(|rest| rest.split("\nfn start(").next()).expect("the build function");
    assert!(source.contains("\"--pull=never\".into()"), "the run path no longer refuses to pull; the manual's run sentence must change with it");
    let says_build_pulls = manual.contains("a `FROM` base image missing from the local store is pulled from its registry");
    if build.contains("builds_offline(cwd)") {
        for posture in ["When `[network] egress_allowlist` is configured", "including an empty list", "configuration cannot be read", "builds run offline with Podman", "Docker builds are refused"] {
            assert!(manual.contains(posture), "the manual does not describe the configured offline build posture: {posture}");
        }
    } else if build.contains("--pull=never") {
        assert!(!says_build_pulls, "Orchestrate build now passes --pull=never, but the manual still says it pulls missing images");
        return;
    }
    assert!(!manual.contains("Orchestrate does not pull images implicitly."), "the manual says Orchestrate never pulls, but its build lets the runtime pull a missing FROM image");
    assert!(says_build_pulls, "the manual does not say that an Orchestrate build pulls a missing FROM image");
    for fetched in ["`COPY --from=<image>`", "`RUN --mount=...,from=<image>`", "a `# syntax=` line", "an `ADD` with a URL is downloaded", "outside `network.egress_allowlist`"] {
        assert!(manual.contains(fetched), "the manual does not say what an Orchestrate build fetches by itself: {fetched}");
    }
}

#[test]
fn the_manual_plugin_requirement_matches_the_generated_starter() {
    let manual = read_doc("manual.md");
    let quickstart = manual.split_once("## Plugin quickstart: build a plugin").expect("the manual has the plugin quickstart").1.split("\n## ").next().unwrap();
    let example = quickstart.split_once("```toml\n").expect("the quickstart includes a TOML manifest").1.split("```").next().unwrap();
    let example: toml_edit::DocumentMut = example.parse().expect("the manual plugin manifest parses");
    let starter = resolute::cli::plugins_cmd::starter_files("weather");
    let manifest = starter.iter().find(|(name, _)| *name == "resolute.toml").expect("the starter includes its manifest");
    let generated: toml_edit::DocumentMut = manifest.1.parse().expect("the generated plugin manifest parses");
    let expected = generated["contribution"]["requires"].as_str().expect("the starter states its Resolute requirement");
    eprintln!("measured manual plugin requirement {} and generated starter requirement {expected}", example["contribution"]["requires"]);
    assert_eq!(example["contribution"]["requires"].as_str(), Some(expected), "the manual's copyable plugin requirement differs from plugins new; update the manual example alongside the scaffold");
}

#[test]
fn every_resolute_requirement_a_shipped_document_shows_holds_after_a_minor_and_a_major_bump() {
    let mut documents: Vec<std::path::PathBuf> = common::reads::absent_or_list(&docs_dir()).into_iter().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|e| e == "md")).collect();
    for beside in ["README.md", "ARCHITECTURE.md", "SECURITY.md", "CONTRIBUTING.md", "crates/resolute/README.md"] {
        documents.push(repository().join(beside));
    }
    let current = resolute::update::Version::current();
    let later = [
        current,
        resolute::update::Version { patch: current.patch + 1, ..current },
        resolute::update::Version { minor: current.minor + 1, patch: 0, ..current },
        resolute::update::Version { major: current.major + 1, minor: 0, patch: 0 },
    ];
    let mut seen = 0;
    let mut wrong = Vec::new();
    for document in &documents {
        for line in common::reads::must_read(document).lines() {
            let line = line.trim();
            for key in ["min_resolute_version", "requires"] {
                let pieces: Vec<&str> = line.split(key).collect();
                for (before, after) in pieces.iter().zip(pieces.iter().skip(1)) {
                    if before.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_') { continue; }
                    let Some(rest) = after.trim_start().strip_prefix('=') else { continue };
                    let Some(value) = rest.trim_start().strip_prefix('"').and_then(|text| text.split_once('"')).map(|(value, _)| value) else { continue };
                    seen += 1;
                    let range = if key == "requires" { value.to_string() } else { format!(">={value}") };
                    let Ok(parsed) = resolute::contribution::requires::Range::parse(&range) else {
                        wrong.push(format!("{}: `{line}` does not parse", document.display()));
                        continue;
                    };
                    if let Some(bound) = parsed.comparators.iter().find(|c| !matches!(c.op, resolute::contribution::requires::Op::GreaterEq | resolute::contribution::requires::Op::Greater)) {
                        wrong.push(format!("{}: `{line}` holds Resolute under `{bound}`, an upper bound or a pin", document.display()));
                    }
                    for version in later {
                        if !parsed.allows(version) {
                            wrong.push(format!("{}: `{line}` refuses {version}", document.display()));
                        }
                    }
                }
            }
        }
    }
    eprintln!("measured {seen} Resolute requirements in {} documents against {current} and its patch, minor and major bumps", documents.len());
    assert!(seen >= 3, "the control failed: only {seen} `requires` or `min_resolute_version` lines were found, so the documents were not read");
    assert!(wrong.is_empty(), "a copyable example in a shipped document stops loading after a release the team will cut; write the oldest version it needs with no upper bound:\n{}", wrong.join("\n"));
}

#[test]
fn the_manual_says_which_powershell_code_is_refused_under_an_allowlist_and_the_refusal_agrees() {
    let manual = read_doc("manual.md");
    let section = manual.split("### When network access is refused").nth(1).and_then(|rest| rest.split("\n### ").next()).expect("the manual has a network refusal section");
    let paragraph = section.split("\n\n").find(|paragraph| paragraph.contains("PowerShell (`pwsh`, `powershell`")).unwrap_or_else(|| panic!("the network refusal section does not say what PowerShell code an allowlist refuses: {section}"));
    for named in ["`Invoke-WebRequest`", "`iwr`", "`irm`", "`Net.WebClient`", "`-EncodedCommand`", "`-CommandWithArgs`", "`\\\\server\\share`", "`.exe` ending", "`Start-Process`", "`cmd /c`", "`Set-Alias`", "a `-File` given `-`, a name with an expansion or a UNC path", "an allowed host is refused too", "Windows PowerShell", "own shell"] {
        assert!(paragraph.contains(named), "the PowerShell paragraph does not name {named}: {paragraph}");
    }
    let redactor = resolute::sandbox::redaction::Redactor::new();
    let active = resolute::security::egress::Allowlist::parse(&["example.com:443".to_string()]).unwrap();
    let inactive = resolute::security::egress::Allowlist::from_handover("unconfigured").unwrap();
    let mut wrong = Vec::new();
    for (command, refused) in [
        ("pwsh -c 'iwr https://example.com/'", true),
        ("pwsh -c 'Invoke-WebRequest https://unlisted.example.org/'", true),
        ("pwsh -c 'irm https://example.com/x'", true),
        ("pwsh -c '(New-Object Net.WebClient).DownloadString(\"https://example.com/\")'", true),
        ("pwsh -c 'Copy-Item \\\\server\\share\\x .'", true),
        ("pwsh -EncodedCommand aQB3AHIA", true),
        ("echo x | pwsh", true),
        ("powershell ./build.ps1 '; iwr https://unlisted.example.org/'", true),
        ("pwsh -c 'curl.exe https://example.com/'", true),
        ("pwsh -c 'C:\\Windows\\System32\\curl.exe https://example.com/'", true),
        ("pwsh -c 'Start-Process curl -ArgumentList https://example.com/'", true),
        ("pwsh -c 'cmd /c curl https://example.com/'", true),
        ("pwsh -c 'Set-Alias g iwr; g https://example.com/'", true),
        ("pwsh -CommandWithArgs 'Get-Date'", true),
        ("pwsh -File '$script.ps1'", true),
        ("pwsh -c 'Start-Process notepad'", false),
        ("pwsh -c 'Set-Alias ll Get-ChildItem; ll'", false),
        ("pwsh -c 'Write-Output curl.exe'", false),
        ("pwsh -c 'Write-Output iwr'", false),
        ("pwsh -c 'Get-Content webclient.log'", false),
        ("pwsh -File build.ps1", false),
        ("pwsh ./build.ps1 '; iwr https://unlisted.example.org/'", false),
        ("pwsh --version", false),
        ("curl https://example.com/", false),
    ] {
        let found = resolute::security::injection::check_bash_in(command, &redactor, &active, None);
        let said = found.as_ref().is_some_and(|refusal| refusal.message().contains("When network access is refused"));
        if found.is_some() != refused || (refused && !said) { wrong.push(format!("{command}: the manual says refused={refused}, found {found:?}")); }
        if resolute::security::injection::check_bash_in(command, &redactor, &inactive, None).is_some() { wrong.push(format!("{command}: refused with no allowlist, which the manual says never happens")); }
    }
    assert!(wrong.is_empty(), "the manual's PowerShell paragraph and the egress check disagree: {wrong:#?}");
}

#[test]
fn the_manual_says_what_the_allowlist_checks_off_the_bridge_what_steers_the_classifier_model_and_when_cd_loses_its_folder() {
    let manual = read_doc("manual.md");
    let key = manual.lines().find(|line| line.starts_with("`network.egress_allowlist`")).expect("the manual describes network.egress_allowlist");
    assert!(key.contains("Where the bridge is not in force, `egress_allowlist` is checked only against destinations a command names to a recognized network client or as a `scheme://address`") && key.contains("reaches whatever it dials"), "the egress_allowlist key does not say what it checks where the bridge is not in force: {key}");
    let filters = manual.split("\n\n").find(|paragraph| paragraph.contains("**The Bash checks are filters, not containment**")).expect("the manual has the filters paragraph");
    assert!(filters.contains("A literal in a command can steer the classifier model's read") && filters.contains("read-only Evidence boundary") && filters.contains("the operator is asked"), "the filters paragraph does not name the classifier model residual and when a model read is honored: {filters}");
    let fenced = manual.split("\n\n").find(|paragraph| paragraph.contains("the file is fenced by its name wherever it is read")).expect("the manual says when a download is fenced by name");
    assert!(fenced.contains("a `$`, a backquote or the word `CDPATH` anywhere in the command makes every `cd`, `pushd` and `popd` in it lose its folder") && fenced.contains("every `cd` and `pushd` does"), "the manual does not say that an expansion anywhere in the command, or CDPATH, makes every folder change lose its folder: {fenced}");
    assert_eq!(manual.matches("the file is fenced by its name wherever it is read").count(), 1, "the folder-loss rule is stated twice instead of amended once");
}

#[test]
fn the_manual_says_orchestrate_commands_run_only_where_networking_is_off_and_who_repairs_a_refusal() {
    let manual = read_doc("manual.md");
    let paragraph = manual.split("\n\n").find(|paragraph| paragraph.contains("A call publishing ports is refused because container networking is disabled.")).expect("the manual has the Orchestrate container paragraph");
    assert!(paragraph.contains("Orchestrate commands run only in containers with networking off, so the egress allowlist has nothing to check there."), "the Orchestrate paragraph does not say why the egress allowlist checks nothing inside a container: {paragraph}");
    assert!(paragraph.contains("network mode is anything but `none` is refused") && paragraph.contains("Orchestrate run") && paragraph.contains("own shell"), "the Orchestrate paragraph does not say which exec is refused and who repairs it: {paragraph}");
}
