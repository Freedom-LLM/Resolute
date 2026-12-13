pub fn outside_a_tool_tree(command: &str) -> Result<(), String> {
    the_operator_attends(command, true)
}

pub fn at_the_terminal(command: &str) -> Result<(), String> {
    the_operator_attends(command, std::io::IsTerminal::is_terminal(&std::io::stdin()))
}

fn the_operator_attends(command: &str, terminal: bool) -> Result<(), String> {
    let owner = std::env::var_os(crate::sandbox::kill::PROCESS_OWNER);
    crate::setup::attended(terminal, false, owner.as_deref()).map_err(|why| {
        if why == crate::setup::RUN_BY_A_TOOL {
            format!("`{command}` changes operator credentials, approvals or grants, and this process is in a session's tool tree. Nothing was changed. The operator must run the original command in their own terminal.")
        } else if why == crate::setup::NOT_AN_OPERATOR_AT_A_TERMINAL {
            format!("`{command}` changes operator credentials, approvals or grants, and stdin is not a terminal. Nothing was changed. The operator must run the original command in their own terminal with a TTY on stdin.")
        } else {
            format!("{why} Nothing was changed. The operator must repair the process-ancestry check and run `{command}` in their own terminal.")
        }
    })
}

pub fn credential_command(args: &[&str]) -> Option<&'static str> {
    match args {
        ["models", "default", _, ..] => Some("resolute models default"),
        ["models", "add", ..] => Some("resolute models add"),
        ["models", "edit", ..] => Some("resolute models edit"),
        ["models", "remove", ..] => Some("resolute models remove"),
        ["mcp", "server", "network", "approve", ..] => Some("resolute mcp server network approve"),
        ["mcp", "server", "network", "pair_key", ..] => Some("resolute mcp server network pair_key"),
        ["mcp", "server", "network", "add_interface", ..] => Some("resolute mcp server network add_interface"),
        ["mcp", "server", "network", "add_range", ..] => Some("resolute mcp server network add_range"),
        ["mcp", "server", "network", "unblock", ..] => Some("resolute mcp server network unblock"),
        ["mcp", "server", "network", "plain", "on", ..] => Some("resolute mcp server network plain on"),
        ["session", "approve", ..] => Some("resolute session approve"),
        ["session", "resume", ..] => Some("resolute session resume --this-folder"),
        [
            "mcp",
            "server",
            "token",
            "generate" | "rotate" | "revoke",
            ..,
        ] => Some("resolute mcp server token"),
        ["mcp", "add" | "remove" | "auth", ..] => Some("resolute mcp"),
        ["mcp", "relay", "enable" | "disable", ..] => Some("resolute mcp relay"),
        ["import", ..] => Some("resolute import"),
        ["project", "reset-seq", ..] => Some("resolute project reset-seq"),
        ["backup", "restore" | "forget" | "enable" | "disable", ..] => Some("resolute backup"),
        ["hooks", rest @ ..] if crate::cli::hooks_cmd::changes_configuration(rest) => Some("resolute hooks"),
        ["config", "set" | "unset", ..] => Some("resolute config"),
        ["devices", "keys", "add" | "revoke", ..] => Some("resolute devices keys"),
        [
            "devices",
            "approve" | "decline" | "revoke" | "home" | "lift",
            ..,
        ] => Some("resolute devices"),
        ["keys", "add" | "remove", ..] => Some("resolute keys"),
        ["install" | "remove", ..] => Some("resolute install or remove"),
        ["plugins", "install" | "remove" | "enable" | "disable", ..] => Some("resolute plugins"),
        ["skills", "install" | "remove", ..] => Some("resolute skills"),
        [
            "agent",
            "install" | "update" | "uninstall" | "assistant" | "activate" | "pause" | "resume" | "terminate",
            ..,
        ] => Some("resolute agent"),
        ["agent", "access", "grant" | "revoke", ..] => Some("resolute agent access"),
        ["team", "install" | "uninstall", ..] => Some("resolute team"),
        ["task", "assign" | "cancel", ..] => Some("resolute task"),
        ["agent", "budget", "override", _, ..] => Some("resolute agent budget override"),
        _ => None,
    }
}

pub fn needs_a_terminal(args: &[&str]) -> bool {
    matches!(
        args,
        [
            "mcp",
            "server",
            "token",
            "generate" | "rotate" | "revoke",
            ..
        ] | ["devices", "keys", "add" | "revoke", ..]
            | ["session", "resume", ..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_requirement_is_explicit_for_bearer_and_device_keys() {
        for verb in ["generate", "rotate", "revoke"] {
            let args = ["mcp", "server", "token", verb];
            assert!(credential_command(&args).is_some());
            assert!(needs_a_terminal(&args));
        }
        for verb in ["add", "revoke"] {
            assert!(needs_a_terminal(&["devices", "keys", verb]));
        }
        let accepting = ["session", "resume", "s_fixture", "--this-folder"];
        assert!(credential_command(&accepting).is_some() && needs_a_terminal(&accepting), "a session can be given a new project folder from outside the operator's own terminal");
        for verb in ["on", "off"] {
            for args in [vec!["hooks", "--all", verb, "fixture"], vec!["hooks", verb, "--all", "fixture"], vec!["hooks", "--json", "--all", verb, "fixture"]] {
                assert!(credential_command(&args).is_some());
                assert!(!needs_a_terminal(&args));
            }
        }
        for verb in ["activate", "pause", "resume", "terminate"] {
            assert!(credential_command(&["agent", verb, "fixture"]).is_some());
            assert!(!needs_a_terminal(&["agent", verb, "fixture"]));
        }
        assert!(credential_command(&["agent", "budget", "override", "fixture", "--amount", "2"]).is_some());
        assert!(!needs_a_terminal(&["agent", "budget", "override", "fixture", "--amount", "2"]));
        for args in [vec!["team", "install", "fixture"], vec!["team", "uninstall", "fixture"], vec!["task", "assign", "fixture", "a task"], vec!["task", "cancel", "fixture"]] {
            assert!(credential_command(&args).is_some(), "{args:?} reroutes or instructs agents and is not behind the operator barrier");
        }
        for args in [vec!["team", "list"], vec!["task", "list"], vec!["task", "show", "fixture"]] {
            assert!(credential_command(&args).is_none(), "{args:?} only reads and must stay open to a tool");
        }
        assert!(credential_command(&["hooks", "--all", "list"]).is_none());
        assert!(credential_command(&["config", "set", "key", "value"]).is_some());
        assert!(!needs_a_terminal(&["config", "set", "key", "value"]));
        for args in [
            vec!["mcp", "server", "token", "list"],
            vec!["config", "show"],
            vec!["devices", "keys", "list"],
            vec!["agent", "access", "show"],
            vec!["agent", "budget", "fixture"],
            vec!["agent", "budget", "override"],
            vec!["agent", "show", "fixture"],
            vec!["agent", "list"],
            vec!["backup", "list"],
        ] {
            assert!(
                credential_command(&args).is_none(),
                "a read was classified as a writer"
            );
        }
    }
}

#[cfg(test)]
mod remaining_writer_read_controls {
    #[test]
    fn inspecting_a_default_or_a_network_is_not_a_credential_write() {
        for args in [vec!["models", "default"], vec!["models", "list"], vec!["mcp", "server", "network"], vec!["mcp", "server", "network", "list"], vec!["mcp", "server", "network", "connections"], vec!["session", "show", "fixture-session"]] {
            assert_eq!(super::credential_command(&args), None, "the read control was refused: {args:?}");
        }
    }
}
