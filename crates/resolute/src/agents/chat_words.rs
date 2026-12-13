pub const THE_AGENT_INDEX_IS_DAMAGED: &str = "This message started no work because the index of agents is damaged. The operator must check the daemon log and repair it, then send the message again.";

pub const THE_EARLIER_CONVERSATION_COULD_NOT_CONTINUE: &str = "Started a new conversation because the earlier one could not be continued. The operator must check the daemon log and resolve the cause.";

pub const A_NEW_CONVERSATION_WAS_REFUSED: &str = "A new conversation could not be started because the agent index could not be changed. The operator must check the daemon log and resolve the cause, then ask for a new conversation again; the earlier conversation binding is kept.";

pub const THE_ANSWER_COULD_NOT_BE_READ: &str = "Your message reached the conversation, but its answer could not be read. The operator must check the daemon log and resolve the cause. Check the conversation on the dashboard before sending it again.";

pub const THE_CONVERSATION_COULD_NOT_BE_READ: &str = "This message started no work because the conversation record could not be read. The operator must check the daemon log and resolve the cause, then send the message again.";

pub const SOME_AGENTS_CANNOT_BE_READ: &str = "Some installed agents cannot be read. The operator must repair their records using the details in the daemon log.\n";

pub const GRANTS_ARE_REVOKED_ON_THE_DASHBOARD: &str = "revoke this session's grants on the dashboard";

pub const A_GROUP_CHAT_DOES_NOT_ACT_ON_THE_HOUSE: &str = "this session answers a group chat, so it does not act on the house. The operator can let group chats do so; a private chat on the operator's allowed list, in Settings > Configurations, may already.";

pub const NOT_ALLOWED_TO_ANSWER: &str = "This person is not authorized to answer permission questions. The operator can add them in Settings > Configurations, under Platforms, or answer on the dashboard. The manual explains this under \"Allowing people\".";

pub fn a_quiet_chat_is_not_resumed(hours: impl std::fmt::Display, session: &str) -> String {
    format!("this chat was quiet for more than {hours} hours, so session {session} was not resumed")
}

pub fn still_answering_another_wake(session: &str, minutes: u64) -> String {
    format!("session {session} was still answering another wake after {minutes} minutes, so this message was not run in it; the operator can see it on the dashboard")
}

pub fn no_turn_was_run(session: &str) -> String {
    format!("session {session} took this message and ran no turn for it; the reason is in its log, which the operator can read on the dashboard")
}

pub fn a_headless_child_takes_no_messages(session: &str) -> String {
    format!("session {session} is a headless child and takes no messages; the operator can end it on the dashboard or wait for its parent to finish")
}

pub fn the_rest_of_the_reply_was_lost(lost: &str) -> String {
    format!("The rest of this reply: {lost}. The operator must check the chat platform's connection in Settings > Configurations; the daemon log has the delivery details. Read the complete reply on the dashboard.")
}

pub fn nobody_answered_within_the_question_time(tool: &str) -> String {
    format!("Nobody answered the question about {tool} in time, so it did not run. The operator can change how long questions wait in Settings > General.")
}

pub const A_CHAT_IS_TOLD_NO_TERMINAL_STEP: &str = "Someone in a chat may have no terminal and no access to this machine: when something needs the operator, say what happened and that the operator can change it on the dashboard, naming the Settings page when there is one; never give them a command to type, a settings file to edit or a restart to run.";

const PUNCTUATION_AROUND_A_WORD: [char; 14] = ['`', '"', '\'', '(', ')', '[', ']', '{', '}', ',', ';', ':', '.', '*'];

fn without_the_punctuation_around(word: &str) -> &str {
    word.trim_matches(PUNCTUATION_AROUND_A_WORD)
}

const THE_HOSTS_OWN_COMMANDS: [&str; 3] = ["systemctl", "journalctl", "sudo"];

fn a_resolute_command(word: &str) -> bool {
    crate::cli::GROUPS.iter().any(|group| group.commands.contains(&word))
        || crate::cli::SUBCOMMANDS.iter().any(|(command, _)| *command == word)
        || ["daemon", "grants", "setup", "update"].contains(&word)
}

fn names_a_command(words: &[&str]) -> Option<String> {
    words.iter().enumerate().find_map(|(at, word)| {
        let bare = without_the_punctuation_around(word);
        let next = words.get(at + 1).map(|next| without_the_punctuation_around(next)).unwrap_or_default();
        let spelled = word.contains('`') || next.starts_with('-');
        let slashed = word.trim_start_matches(['`', '"', '\'', '(']).starts_with('/');
        let resolute = bare.eq_ignore_ascii_case("resolute")
            && !slashed
            && (spelled || a_resolute_command(next) || (bare == "resolute" && next.starts_with(|c: char| c.is_ascii_lowercase())));
        let the_hosts = THE_HOSTS_OWN_COMMANDS.contains(&bare) && !slashed && (spelled || next.starts_with(|c: char| c.is_ascii_lowercase()));
        (resolute || the_hosts).then(|| format!("the command `{}`", words.iter().skip(at).take(3).copied().collect::<Vec<_>>().join(" ").trim_matches(PUNCTUATION_AROUND_A_WORD)))
    })
}

fn a_resolute_place(word: &str) -> bool {
    word.contains(".resolute/") || word.starts_with("~/.resolute") || word.starts_with("$RESOLUTE_HOME")
}

fn names_a_path(words: &[&str]) -> Option<String> {
    words.iter().map(|word| without_the_punctuation_around(word)).find(|word| {
        if word.contains("://") {
            return false;
        }
        let parts: Vec<&str> = word.split('/').collect();
        let filled = parts.iter().filter(|part| !part.is_empty()).count();
        word.starts_with("~/")
            || a_resolute_place(word)
            || (word.starts_with('/') && filled >= 2)
            || (parts.len() >= 2 && filled == parts.len() && parts.last().is_some_and(|name| name.contains('.')))
    }).map(|word| format!("the path {word}"))
}

fn a_setting_in(said: &str, words: &[&str]) -> Option<String> {
    let dotted = said
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
        .map(|piece| piece.trim_matches('.'))
        .find(|piece| piece.contains('.') && crate::config::schema::is_declared(piece));
    if let Some(key) = dotted {
        return Some(key.to_string());
    }
    words.windows(2).find_map(|pair| {
        let table = pair[0].trim_start_matches('`').strip_prefix('[')?.strip_suffix(']')?;
        let key = format!("{table}.{}", without_the_punctuation_around(pair[1]));
        crate::config::schema::is_declared(&key).then_some(key)
    })
}

fn names_the_configuration_file(words: &[&str]) -> Option<String> {
    words.iter().map(|word| without_the_punctuation_around(word)).find(|word| {
        let named = word.rsplit('/').next().unwrap_or_default();
        ["config.toml", crate::config::load::SECRETS_FILE].contains(&named) && (!word.contains('/') || a_resolute_place(word))
    }).map(|word| format!("the configuration file {word}"))
}

fn holds_the_phrase(lowered: &str, phrase: &str) -> bool {
    lowered.split(phrase).skip(1).any(|after| !after.starts_with(char::is_alphabetic))
}

pub fn an_operator_step_in(said: &str) -> Option<String> {
    let lowered = said.to_lowercase();
    if holds_the_phrase(&lowered, "daemon restart") || holds_the_phrase(&lowered, "restart the daemon") {
        return Some("a daemon restart".to_string());
    }
    let words: Vec<&str> = said.split_whitespace().collect();
    names_the_configuration_file(&words)
        .or_else(|| names_a_command(&words))
        .or_else(|| a_setting_in(said, &words).map(|key| format!("the setting {key}")))
}

pub fn a_terminal_step_in(said: &str) -> Option<String> {
    an_operator_step_in(said).or_else(|| names_a_path(&said.split_whitespace().collect::<Vec<_>>()))
}

const PAGES: [(&[&str], &str); 6] = [
    (&["platforms.telegram", "platforms.discord", "platforms.slack", "platforms.allowed_chat_ids", "platforms.allowed_user_ids", "platforms.chat_daily_cost_limit", "platforms.chat_monthly_cost_limit"], "Settings > Configurations, under Platforms"),
    (&["mcp."], "Settings > MCP"),
    (&["providers.", "model."], "Settings > Providers"),
    (&["backup."], "Settings > Backups"),
    (&["limits.question_timeout_minutes", "operator.", "display."], "Settings > General"),
    (&["update."], "Settings > Updates"),
];

fn where_the_operator_changes(said: &str) -> String {
    let words: Vec<&str> = said.split_whitespace().collect();
    if words.iter().any(|word| without_the_punctuation_around(word).ends_with("identity.md")) {
        return "The operator can change this from Settings > General, under Identity, on the dashboard.".to_string();
    }
    let lowered: Vec<String> = words.iter().map(|word| without_the_punctuation_around(word).to_ascii_lowercase()).collect();
    let names_the_devices_command = lowered.windows(3).any(|three| three[0] == "resolute" && three[1] == "devices" && three[2] != "keys")
        || lowered.last().is_some_and(|last| last == "devices") && lowered.iter().rev().nth(1).is_some_and(|before| before == "resolute");
    if names_the_devices_command {
        return "The operator can change this from Settings > Devices on the dashboard.".to_string();
    }
    let Some(key) = a_setting_in(said, &words) else {
        return "This is for the operator to see to; they have the details.".to_string();
    };
    match PAGES.iter().find(|(keys, _)| keys.iter().any(|named| key.starts_with(named))) {
        Some((_, page)) => format!("The operator can change this from {page} on the dashboard."),
        None => "The operator can change this on the machine Resolute runs on; no Settings page holds it.".to_string(),
    }
}

fn without_asides_that_name(step: fn(&str) -> Option<String>, piece: &str) -> String {
    let mut parts = piece.split(" (");
    let mut kept = parts.next().unwrap_or_default().to_string();
    for part in parts {
        match part.split_once(')') {
            Some((aside, rest)) if step(aside).is_some() => kept.push_str(rest),
            _ => {
                kept.push_str(" (");
                kept.push_str(part);
            }
        }
    }
    kept
}

fn without(step: fn(&str) -> Option<String>, said: &str) -> String {
    if step(said).is_none() {
        return said.to_string();
    }
    let kept: String = said
        .split_inclusive(". ")
        .flat_map(|sentence| sentence.split_inclusive("; "))
        .map(|piece| without_asides_that_name(step, piece))
        .filter(|piece| step(piece).is_none())
        .collect();
    let kept = kept.trim_end().trim_end_matches([';', ',', ':']).trim_end();
    let what = match kept.is_empty() {
        true => "This could not be done from the chat.".to_string(),
        false if kept.ends_with(['.', '!', '?']) => kept.to_string(),
        false => format!("{kept}."),
    };
    format!("{what} {}", where_the_operator_changes(said))
}

pub fn for_the_chat(said: &str) -> String {
    without(an_operator_step_in, said)
}

pub fn for_a_person_in_the_chat(said: &str) -> String {
    without(a_terminal_step_in, said)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_of_a_second_destination_reaches_the_chat_still_naming_it() {
        for second in ["10.0.0.5:8080", "[fe80::1%eth0]:22", "fileserver.lan:2222", "http://10.0.0.5:8080/login", "[2001:db8::7]:443"] {
            let refused = format!("The connection to fileserver = 192.168.2.30:22 was approved, but it then tried to go on to {second}, which was not, so nothing was sent there. The operator can approve {second} as its own connection on the next call.");
            for (reader, said) in [("for_the_chat", for_the_chat(&refused)), ("for_a_person_in_the_chat", for_a_person_in_the_chat(&refused))] {
                assert_eq!(said, refused, "{reader} took the second destination {second} out of the refusal");
            }
            assert!(a_terminal_step_in(&refused).is_none(), "the refusal naming {second} reads as a terminal step");
        }
    }

    #[test]
    fn every_terminal_shape_is_found() {
        let shapes = [
            "The operator must run `resolute doctor` and repair it.",
            "Run resolute daemon restart now.",
            "or `resolute` at a terminal.",
            "set it with `platforms.group_chats_read_memory = true` in the file",
            "raise `[governance] wake_rate` if chat is busy",
            "add it to config.toml",
            "Then restart the daemon.",
            "the record at ~/.resolute/agents/x is damaged",
            "the record at /home/someone/data/x is damaged",
            "repair agents/scout/telegram-updates-taken.sqlite first",
            "the quiet time is platforms.session_resume_timeout_hours",
            "Resolute doctor names the line.",
            "run `systemctl --user restart resolute` first",
            "read it with sudo journalctl -u resolute",
            "it is kept in ~/.resolute/config.toml",
        ];
        let missed: Vec<&str> = shapes.iter().copied().filter(|said| a_terminal_step_in(said).is_none()).collect();
        assert!(missed.is_empty(), "terminal steps the reader did not find: {missed:?}");
    }

    #[test]
    fn plain_chat_words_hold_no_terminal_shape() {
        let running = format!("It was 12/10 and the and/or choice stood; version {} runs.", env!("CARGO_PKG_VERSION"));
        let plain = [
            "Resolute does not answer in this conversation.",
            "Send /new to start a new conversation, or /status to see it.",
            "Slack answers `/resolute status` here.",
            "Read the complete reply at https://example.invalid/a/b.html on the dashboard.",
            "The file `escape.txt` and identity.md and events.jsonl were mentioned.",
            running.as_str(),
            "the daemon restarts on its own after an upgrade",
            THE_AGENT_INDEX_IS_DAMAGED,
            A_CHAT_IS_TOLD_NO_TERMINAL_STEP,
        ];
        let flagged: Vec<(&str, String)> = plain.iter().filter_map(|said| a_terminal_step_in(said).map(|shape| (*said, shape))).collect();
        assert!(flagged.is_empty(), "plain chat words read as a terminal step: {flagged:?}");
    }

    #[test]
    fn a_refusal_for_the_chat_keeps_what_happened_and_names_the_page() {
        let said = for_the_chat("The chat spending cap cannot be read, because the configuration does not load. `resolute config check` names the line.");
        assert_eq!(said, "The chat spending cap cannot be read, because the configuration does not load. This is for the operator to see to; they have the details.");
        let said = for_the_chat(&crate::daemon::platforms::chat_over_its_limit(crate::agents::access::Period::Daily));
        assert!(a_terminal_step_in(&said).is_none() && said.contains("reached its daily cost limit") && said.contains("Settings > Configurations"), "{said}");
        let all_steps = for_the_chat("Run `resolute doctor`.");
        assert!(a_terminal_step_in(&all_steps).is_none() && all_steps.starts_with("This could not be done from the chat."), "{all_steps}");
        let clean = "Nothing here names a step.";
        assert_eq!(for_the_chat(clean), clean);
        let the_models_own = "Read: /srv/project/notes/today.md does not exist; name a path that exists.";
        assert_eq!(for_the_chat(the_models_own), the_models_own, "a path the model needs to repair its own call was taken from it");
        let a_projects_own = "Read: /p/site/config.toml does not exist; name a path that exists. The same holds for .cargo/config.toml.";
        assert_eq!(for_the_chat(a_projects_own), a_projects_own, "a project's own config.toml was taken for Resolute's");
    }

    #[test]
    fn the_page_is_the_one_that_holds_the_setting_the_refusal_names() {
        for withheld in [crate::agents::connector::IDENTITY_WITHHELD, crate::agents::connector::SHARED_MEMORY_WITHHELD] {
            let said = for_the_chat(withheld);
            assert_eq!(said, withheld, "a chat-ready refusal was rewritten on its way to the chat");
            assert!(said.contains("paired private chat") && a_terminal_step_in(&said).is_none(), "{said}");
        }
        let limit = for_the_chat(&crate::daemon::platforms::chat_over_its_limit(crate::agents::access::Period::Monthly));
        assert!(limit.contains("Settings > Configurations, under Platforms"), "{limit}");
        let devices = for_the_chat(crate::daemon::devices::LOCKED_DOWN);
        assert!(devices.contains("Settings > Devices") && an_operator_step_in(&devices).is_none(), "{devices}");
        let outside = for_the_chat("WebFetch: the MCP server said `resolute doctor` fixed nothing.");
        assert!(!outside.contains("Settings > MCP"), "a word outside the refusal's own setting chose the page: {outside}");
    }

    #[test]
    fn a_person_in_the_chat_is_never_handed_a_path_and_the_model_keeps_its_own() {
        let said = "The record at ~/.resolute/agents/scout/index.jsonl is damaged; the operator repairs it.";
        let person = for_a_person_in_the_chat(said);
        assert!(a_terminal_step_in(&person).is_none() && person.contains("the operator repairs it"), "{person}");
        assert_eq!(for_the_chat(said), said, "the model lost a path it may need");
    }
}
