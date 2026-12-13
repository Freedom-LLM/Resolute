use crate::cli::settings::Ask;
use crate::context::cabinet::{self, Cabinet, USER_TERM, Which};
use crate::context::cabinet_notice as notice;
use crate::context::clearing::{self, Selection};
use crate::context::review;
use crate::storage::Layout;
use crate::storage::perms::Policy;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Review,
    Later,
    Threshold,
    StopAsking,
}

pub fn parse_key(raw: &str) -> Option<Key> {
    Some(match raw.trim().to_lowercase().as_str() {
        "r" | "review" | "review it" => Key::Review,
        "l" | "later" => Key::Later,
        "t" | "threshold" => Key::Threshold,
        "s" | "stop" | "stop asking" => Key::StopAsking,
        _ => return None,
    })
}

pub fn parse_size(raw: &str) -> Option<u64> {
    let cleaned = raw.trim().to_lowercase().replace(' ', "");
    if cleaned.is_empty() {
        return None;
    }
    let (digits, unit) = cleaned.split_at(
        cleaned
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(cleaned.len()),
    );
    let number: f64 = digits.parse().ok()?;
    if !number.is_finite() || number < 0.0 {
        return None;
    }
    let multiplier: f64 = match unit {
        "" | "g" | "gb" | "gib" => 1024.0 * 1024.0 * 1024.0,
        "t" | "tb" | "tib" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        "m" | "mb" | "mib" => 1024.0 * 1024.0,
        "k" | "kb" | "kib" => 1024.0,
        "byte" | "bytes" => 1.0,
        _ => return None,
    };
    Some((number * multiplier) as u64)
}

pub fn notice_if_due(
    ask: &mut dyn Ask,
    layout: &Layout,
    policy: Policy,
    threshold: u64,
    now: i64,
) -> std::io::Result<Option<String>> {
    let cabinets = cabinet::all(layout, policy)?;
    let mut rows: Vec<notice::Row> = Vec::new();
    for c in &cabinets {
        let bytes = c.weight().map_err(|err| {
            std::io::Error::other(format!(
                "the size of {} could not be read ({err})",
                c.root().display()
            ))
        })?;
        rows.push(notice::Row {
            which: c.which().clone(),
            bytes,
        });
    }
    let total: u64 = rows.iter().map(|r| r.bytes).sum();

    let ledger = notice::Ledger::at(&cabinet::cabinets_root(layout), policy);
    ledger.record(now, total)?;

    let was = cabinet::notice_state(layout)?;
    let Some(rung) = notice::due(total, threshold, was) else {
        return Ok(None);
    };
    let seen = notice::Shown {
        rung: Some(rung),
        silenced: was.silenced,
    };
    cabinet::set_notice_state(layout, policy, seen).map_err(|err| notice_not_recorded(layout, err))?;

    ask.say(&notice::render(&rows, threshold, rung, ledger.trend(now)?))?;
    let answer = ask.line(
        "  Your choice (R, L, T or S; Enter leaves it alone)",
        None,
        false,
    )?;
    let Some(answer) = answer else {
        cabinet::set_notice_state(layout, policy, was).map_err(|err| notice_not_recorded(layout, err))?;
        return Ok(None);
    };

    match parse_key(&answer) {
        Some(Key::Review) => Ok(Some(run_review(ask, layout, &cabinets)?)),
        Some(Key::Later) => Ok(Some(format!(
            "Right you are. I will mention it again at {}.",
            notice::user_size(notice::next_crossing(threshold, rung))
        ))),
        Some(Key::Threshold) => Ok(Some(set_threshold(ask, layout)?)),
        Some(Key::StopAsking) => {
            let quiet = notice::Shown {
                rung: Some(rung),
                silenced: true,
            };
            match cabinet::set_notice_state(layout, policy, quiet) {
                Ok(()) => Ok(Some(format!(
                    "Understood - I will leave you to it. Nothing has been \
                     removed, and `/context review` opens your {USER_TERM} \
                     whenever you want to look."
                ))),
                Err(err) => Ok(Some(format!(
                    "I could not record that, so I may ask again. The reason given \
                     was: {err}. Check the permissions on {}.",
                    cabinet::cabinets_root(layout).display()
                ))),
            }
        }
        None => Ok(Some(format!(
            "`{}` is not one of the four, so nothing has changed. \
             `/context review` opens the same review whenever you want it.",
            answer.trim()
        ))),
    }
}

fn notice_not_recorded(layout: &Layout, err: std::io::Error) -> std::io::Error {
    std::io::Error::other(format!(
        "{} could not be written ({err}), so whether this notice was shown is not recorded",
        cabinet::cabinets_root(layout).join(".notice").display()
    ))
}

fn set_threshold(ask: &mut dyn Ask, layout: &Layout) -> std::io::Result<String> {
    let Some(answer) = ask.line(
        "  Mention it at what size? (for example 20GB; 0 means never)",
        None,
        false,
    )?
    else {
        return Ok("Left as it was.".to_string());
    };
    let Some(bytes) = parse_size(&answer) else {
        return Ok(format!(
            "I could not read `{}` as a size, so nothing has changed. A number \
             and a unit works - 20GB, 500MB.",
            answer.trim()
        ));
    };
    match crate::config::edit::set(
        &layout.config(),
        notice::THRESHOLD_KEY,
        crate::config::edit::Setting::Int(bytes as i64),
    ) {
        Ok(()) => {
            let here = std::env::current_dir()
                .ok()
                .and_then(|cwd| crate::config::load_for_cwd(&cwd).ok())
                .and_then(|config| config.get(notice::THRESHOLD_KEY).and_then(|entry| entry.node.as_integer()));
            Ok(said_once_saved(bytes, here))
        }
        Err(err) => Ok(format!(
            "I could not save that, so the size I mention it at is unchanged. The \
             reason given was: {err}. Check that {} is writable.",
            layout.config().display()
        )),
    }
}

fn said_once_saved(bytes: u64, here: Option<i64>) -> String {
    let own = match bytes {
        0 => "never mentioning the size".to_string(),
        _ => notice::user_size(bytes),
    };
    match here {
        Some(held) if held != bytes as i64 => format!(
            "Saved {own} as your own choice, and this project's configuration sets {}, which is the one used here.",
            match held {
                ..=0 => "never mentioning it".to_string(),
                _ => notice::user_size(held as u64),
            }
        ),
        _ if bytes == 0 => "Done - the size is not mentioned again. `/context review` still \
             opens your file cabinet whenever you want to look."
            .to_string(),
        _ => format!("Done. The file cabinet is mentioned when it reaches {}.", notice::user_size(bytes)),
    }
}

pub fn review(ask: &mut dyn Ask, layout: &Layout, policy: Policy) -> std::io::Result<String> {
    let cabinets = cabinet::all(layout, policy)?;
    run_review(ask, layout, &cabinets)
}

fn run_review(ask: &mut dyn Ask, layout: &Layout, cabinets: &[Cabinet]) -> std::io::Result<String> {
    crate::cli::display_redaction::display_io(|| run_cabinet_display(ask, layout, cabinets))
}

fn run_cabinet_display(ask: &mut dyn Ask, layout: &Layout, cabinets: &[Cabinet]) -> std::io::Result<String> {
    loop {
        let review = review::build(layout, cabinets)?;
        if review.holdings.is_empty() {
            return Ok(review.render());
        }
        ask.say(&review.render_numbered())?;

        let Some(answer) = ask.line(
            "  Which would you like to clear? (numbers like 1,3-5 | `all` | \
             `find <text>` | `show <n>` | Enter to leave it)",
            None,
            false,
        )?
        else {
            return Ok(format!("Nothing was removed from your {USER_TERM}."));
        };

        let trimmed = answer.trim().to_string();
        let lowered = trimmed.to_lowercase();

        if let Some(needle) = lowered
            .strip_prefix("find ")
            .map(|_| trimmed["find ".len()..].trim())
        {
            ask.say(&found(&review, layout, needle)?)?;
            continue;
        }
        if let Some(rest) = lowered.strip_prefix("show ") {
            match rest.trim().parse::<usize>() {
                Ok(n) if n >= 1 && n <= review.holdings.len() => {
                    ask.say(&drilled(layout, cabinets, &review.holdings[n - 1])?)?
                }
                _ => ask.say(&format!(
                    "  There is no row {}. The numbers run from 1 to {}.",
                    rest.trim(),
                    review.holdings.len()
                ))?,
            }
            continue;
        }

        let picked = match clearing::parse_selection(&trimmed, review.holdings.len()) {
            Selection::None => {
                return Ok(format!("Nothing was removed from your {USER_TERM}."));
            }
            Selection::Unreadable(part) => {
                ask.say(&format!(
                    "  I could not read `{part}`, so nothing has been selected. \
                     Numbers from the list, like `1,3-5`, or `all`."
                ))?;
                continue;
            }
            Selection::Rows(rows) => rows,
        };

        let sessions: Vec<String> = picked
            .iter()
            .map(|n| review.holdings[*n].session_id.clone())
            .collect();
        let promised = clearing::preview(layout, cabinets, &sessions);
        ask.say(&format!("\n  {}", promised.question(sessions.len())))?;
        let confirmed = ask
            .line("  Type yes to go ahead", None, false)?
            .map(|answer| {
                let answer = answer.trim().to_lowercase();
                answer == "yes" || answer == "y"
            })
            .unwrap_or(false);
        if !confirmed {
            ask.say("  Left alone. Nothing has been removed.")?;
            continue;
        }

        return Ok(clearing::clear(layout, cabinets, &sessions).message());
    }
}

fn found(review: &review::Review, layout: &Layout, needle: &str) -> std::io::Result<String> {
    if needle.is_empty() {
        return Ok("  Type what to look for, like `find AKIA`.".to_string());
    }
    let hits = review.containing(layout, needle)?;
    if hits.is_empty() {
        return Ok(format!(
            "  Nothing in your {USER_TERM} contains `{needle}`."
        ));
    }
    let mut out = format!(
        "  `{needle}` is in {} session{}:\n",
        hits.len(),
        if hits.len() == 1 { "" } else { "s" }
    );
    for (n, holding) in review.holdings.iter().enumerate() {
        if hits.contains(&holding.session_id) {
            out.push_str(&format!("    {}. {}\n", n + 1, holding.description));
        }
    }
    Ok(out)
}

fn drilled(
    layout: &Layout,
    cabinets: &[Cabinet],
    holding: &review::Holding,
) -> std::io::Result<String> {
    const PEEK_BYTES: usize = 64 * 1024;

    let mut out = format!("\n  {}\n", holding.description);
    if !holding.day.is_empty() {
        out.push_str(&format!("  {}\n\n", holding.day));
    }
    let cache = layout.session_cache(&holding.session_id);
    let entries = match std::fs::read_dir(&cache) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(format!(
                "{out}  Its documents are no longer on disk, so there is nothing to \
                 show. Clearing it will free nothing.\n"
            ));
        }
        Err(err) => {
            return Ok(format!(
                "{out}  Its documents could not be listed ({err}), so none are shown. \
                 Clearing it frees {}.\n",
                notice::user_size(holding.frees_bytes)
            ));
        }
    };

    let mut lines: Vec<(u64, String)> = Vec::new();
    let mut unread = 0usize;
    for entry in entries {
        let Ok(entry) = entry else {
            unread += 1;
            continue;
        };
        let Some(hash) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !cabinets.iter().any(|c| c.path(&hash).exists()) {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                unread += 1;
                continue;
            }
        };
        let Ok(peek) = read_peek(&entry.path(), PEEK_BYTES) else {
            unread += 1;
            continue;
        };
        let clean = crate::cli::display_redaction::redact_display_text(&peek);
        let card = crate::context::card::compute(&clean);
        let mut line = format!(
            "    {:<8} {:>9}",
            card.shape.as_str(),
            notice::user_size(meta.len())
        );
        if clean == crate::cli::display_redaction::WITHHELD_DISPLAY_FIELD {
            line.push_str(&format!("  preview: {clean}"));
        } else if let Some(quoted) = card.quoted.first() {
            let trimmed: String = quoted.chars().take(52).collect();
            line.push_str(&format!("  it says: {trimmed}"));
        }
        lines.push((meta.len(), line));
    }
    if lines.is_empty() && unread == 0 {
        out.push_str("    Nothing filed.\n");
        return Ok(out);
    }
    lines.sort_by_key(|line| std::cmp::Reverse(line.0));
    for (_, line) in lines {
        out.push_str(&line);
        out.push('\n');
    }
    if unread > 0 {
        out.push_str(&format!(
            "    {unread} more document(s) could not be read, so they are not listed.\n"
        ));
    }
    out.push_str(&format!(
        "\n  Clearing this frees {}.\n",
        notice::user_size(holding.frees_bytes)
    ));
    Ok(out)
}

fn read_peek(path: &std::path::Path, limit: usize) -> std::io::Result<String> {
    use std::io::Read;
    let mut buffer = Vec::new();
    crate::storage::atomic::open_regular_file(path, false)?.take(limit as u64).read_to_end(&mut buffer)?;
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}

pub fn which_for(project_path: &str) -> Which {
    if project_path.is_empty() || !std::path::Path::new(project_path).is_dir() {
        Which::General
    } else {
        Which::Project(cabinet::drawer_for(project_path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_the_notice_off_under_a_project_that_sets_a_size_says_the_project_wins() {
        let twenty = 20 * 1024 * 1024 * 1024;
        let said = said_once_saved(0, Some(twenty));
        assert!(said.contains("which is the one used here") && !said.starts_with("Done"), "{said}");
        let control = said_once_saved(0, None);
        assert!(control.starts_with("Done"), "{control}");
        let matching = said_once_saved(twenty as u64, Some(twenty));
        assert!(matching.starts_with("Done"), "{matching}");
    }

    #[test]
    fn a_document_that_cannot_be_read_is_not_shown_as_an_empty_one() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::storage::scratch::root().join(format!("cab-peek-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let held = dir.join("doc");
        std::fs::write(&held, "the filed report").unwrap();
        let readable = read_peek(&held, 64);
        std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = read_peek(&held, 64);
        let readable_anyway = std::fs::read(&held).is_ok();
        std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o600)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(readable.ok().as_deref(), Some("the filed report"), "the control failed");
        if readable_anyway {
            crate::enforcement::stood_down(
                "a document this account cannot read",
                Some("this account reads a mode-0000 file, as root does"),
                "this test as an account other than root",
            );
            return;
        }
        assert!(unreadable.is_err(), "a document that could not be read was shown as an empty one: {unreadable:?}");
    }

    #[test]
    fn two_project_folders_with_one_name_open_two_drawers() {
        let base = crate::storage::scratch::root().join(format!("cab-which-{}", std::process::id()));
        let one = base.join("one").join("ledger");
        let other = base.join("other").join("ledger");
        std::fs::create_dir_all(&one).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let first = which_for(&one.display().to_string());
        let second = which_for(&other.display().to_string());
        let _ = std::fs::remove_dir_all(&base);
        assert_ne!(first, second, "two folders called ledger were given one drawer");
    }

    struct Script {
        lines: Vec<Option<String>>,
        said: Vec<String>,
    }

    impl Script {
        fn new(lines: &[&str]) -> Script {
            Script {
                lines: lines.iter().map(|l| Some((*l).to_string())).collect(),
                said: Vec::new(),
            }
        }

        fn nobody() -> Script {
            Script {
                lines: Vec::new(),
                said: Vec::new(),
            }
        }

        fn screen(&self) -> String {
            self.said.join("\n")
        }
    }

    impl Ask for Script {
        fn choice(&mut self, _: &str, _: &[String]) -> std::io::Result<Option<usize>> {
            Ok(None)
        }
        fn line(&mut self, _: &str, _: Option<&str>, _: bool) -> std::io::Result<Option<String>> {
            Ok(if self.lines.is_empty() {
                None
            } else {
                self.lines.remove(0)
            })
        }
        fn say(&mut self, text: &str) -> std::io::Result<()> {
            self.said.push(text.to_string());
            Ok(())
        }
    }

    fn layout(tag: &str) -> Layout {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-cabcmd-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Layout::at(root)
    }

    #[test]
    fn a_cache_that_cannot_be_read_is_not_shown_as_empty_or_gone() {
        use std::os::unix::fs::PermissionsExt;
        let l = layout("drill-unread");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        c.file(&l, "s_one", ALONE).unwrap();
        let cabinets = [c];
        let review = review::build(&l, &cabinets).unwrap();
        let holding = review.holdings.iter().find(|h| h.session_id == "s_one").unwrap().clone();
        let cache = l.session_cache("s_one");
        let readable = drilled(&l, &cabinets, &holding).unwrap();
        assert!(
            !readable.contains("could not") && !readable.contains("Nothing filed"),
            "the control failed: a readable cache showed: {readable}"
        );

        std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o444)).unwrap();
        let unsearchable = drilled(&l, &cabinets, &holding).unwrap();
        std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o000)).unwrap();
        let bypassed = std::fs::read_dir(&cache).is_ok();
        let unlisted = drilled(&l, &cabinets, &holding).unwrap();
        std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o700)).unwrap();
        if bypassed {
            crate::enforcement::stood_down(
                "a session cache this account may not read",
                Some("this account listed a mode-000 directory, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert!(
            unsearchable.contains("could not be read") && !unsearchable.contains("Nothing filed"),
            "a cache whose documents could not be read was shown as holding nothing: {unsearchable}"
        );
        assert!(
            unlisted.contains("could not be listed") && !unlisted.contains("no longer on disk"),
            "a cache that could not be listed was shown as gone: {unlisted}"
        );

        std::fs::remove_dir_all(&cache).unwrap();
        let gone = drilled(&l, &cabinets, &holding).unwrap();
        assert!(gone.contains("no longer on disk"), "the control failed: a removed cache showed: {gone}");
    }

    const SHARED: &[u8] = b"the quarterly report that two sessions both read\n";
    const ALONE: &[u8] =
        b"# The auth notes\na document only one session ever saw, with hunter2xyzzy in it\n";

    #[test]
    fn a_notice_record_or_size_history_that_cannot_be_read_is_neither_defaulted_nor_written_over() {
        use std::os::unix::fs::PermissionsExt;
        let l = layout("notice-unread");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        c.file(&l, "s_one", ALONE).unwrap();
        let notice_file = cabinet::cabinets_root(&l).join(".notice");
        let sizes_file = cabinet::cabinets_root(&l).join(".sizes");
        std::fs::write(&notice_file, notice::Shown { rung: None, silenced: true }.encode()).unwrap();
        assert_eq!(
            notice_if_due(&mut Script::new(&["L"]), &l, Policy::default(), 1, 0).unwrap(),
            None,
            "the control failed: a silenced notice was shown"
        );
        let sizes_before = std::fs::read(&sizes_file).unwrap();
        let notice_before = std::fs::read(&notice_file).unwrap();

        std::fs::set_permissions(&notice_file, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read(&notice_file).is_ok();
        let mut shown = Script::new(&["L"]);
        let unread_notice = notice_if_due(&mut shown, &l, Policy::default(), 1, 0);
        std::fs::set_permissions(&notice_file, std::fs::Permissions::from_mode(0o600)).unwrap();

        std::fs::set_permissions(&sizes_file, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unread_sizes = notice_if_due(&mut Script::new(&["L"]), &l, Policy::default(), 1, 30 * 24 * 60 * 60);
        std::fs::set_permissions(&sizes_file, std::fs::Permissions::from_mode(0o600)).unwrap();
        if readable_anyway {
            crate::enforcement::stood_down(
                "a notice record this account may not read",
                Some("this account opened a mode-000 path, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert!(
            unread_notice.as_ref().is_err_and(|err| err.to_string().contains(".notice")),
            "a notice record that could not be read answered {unread_notice:?} and showed: {}",
            shown.screen()
        );
        assert_eq!(std::fs::read(&notice_file).unwrap(), notice_before, "the unread notice record was written over");
        assert!(
            unread_sizes.as_ref().is_err_and(|err| err.to_string().contains(".sizes")),
            "a size history that could not be read answered {unread_sizes:?}"
        );
        assert_eq!(std::fs::read(&sizes_file).unwrap(), sizes_before, "the unread size history was written over");
    }

    #[test]
    fn the_copy_names_no_command_the_product_refuses() {
        let source = include_str!("cabinet_cmd.rs");
        let body = crate::reachability::strip_test_blocks(source);
        let slashes = crate::cli::slash_commands();
        let mut checked = 0;
        for quoted in body.split('`').skip(1).step_by(2) {
            let mut words = quoted.split_whitespace();
            match words.next() {
                Some("resolute") => {
                    let verb = words.next().unwrap_or_default();
                    assert!(
                        crate::cli::known_command(verb),
                        "the copy tells the user to run `{quoted}` and `{verb}` is not a command"
                    );
                    if let Some(sub) = words.next()
                        && !sub.starts_with('-')
                    {
                        assert!(
                            crate::cli::subcommands(verb).contains(&sub),
                            "the copy names `{quoted}` and `{verb}` does not take `{sub}`"
                        );
                    }
                    checked += 1;
                }
                Some(word) if word.starts_with('/') => {
                    let command = word.split_whitespace().next().unwrap_or(word);
                    assert!(
                        slashes.contains(&command),
                        "the copy names `{quoted}` and `{command}` is not a slash command"
                    );
                    checked += 1;
                }
                _ => {}
            }
        }
        assert!(
            checked > 0,
            "the scan found no commands at all, so it is asserting nothing"
        );
    }

    fn session_with(l: &Layout, asked: &str) -> String {
        let mut s = crate::session::live::LiveSession::start(
            l,
            Policy::default(),
            4096,
            "",
            "test/model",
            serde_json::Map::new(),
            None,
            None,
            None,
            None,
        )
        .unwrap();
        s.user_msg(asked).unwrap();
        s.id().to_string()
    }

    #[test]
    fn the_four_keys_are_read_as_letters_or_as_the_words_on_the_screen() {
        for (typed, key) in [
            ("r", Key::Review),
            ("R", Key::Review),
            (" review ", Key::Review),
            ("l", Key::Later),
            ("Later", Key::Later),
            ("t", Key::Threshold),
            ("s", Key::StopAsking),
            ("stop asking", Key::StopAsking),
        ] {
            assert_eq!(parse_key(typed), Some(key), "{typed:?}");
        }
        assert_eq!(parse_key("d"), None);
        assert_eq!(parse_key(""), None);
        assert_eq!(parse_key("yes"), None);
    }

    #[test]
    fn a_size_is_read_the_way_it_is_written_on_the_screen() {
        let gb = 1024 * 1024 * 1024;
        assert_eq!(parse_size("20GB"), Some(20 * gb));
        assert_eq!(parse_size("20 gb"), Some(20 * gb));
        assert_eq!(
            parse_size("20"),
            Some(20 * gb),
            "a bare number is not bytes"
        );
        assert_eq!(parse_size("1.5tb"), Some(gb * 3 / 2 * 1024));
        assert_eq!(parse_size("500MB"), Some(500 * 1024 * 1024));
        assert_eq!(parse_size("0"), Some(0), "zero is a real answer: never ask");
        assert_eq!(parse_size("4096 bytes"), Some(4096));
        assert_eq!(parse_size("as much as it likes"), None);
        assert_eq!(parse_size(""), None);
        assert_eq!(parse_size("20 parsecs"), None);
    }

    #[test]
    fn the_notice_asks_and_a_choice_is_acted_on() {
        let l = layout("notice-later");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        c.file(&l, "s_one", ALONE).unwrap();

        let mut ask = Script::new(&["L"]);
        let said = notice_if_due(&mut ask, &l, Policy::default(), 1, 0)
            .unwrap()
            .expect("the notice was due and said nothing");
        assert!(said.contains("mention it again at"), "{said}");
        assert!(ask.screen().contains("is getting full"), "{}", ask.screen());

        let mut again = Script::new(&["L"]);
        assert_eq!(
            notice_if_due(&mut again, &l, Policy::default(), 1, 0).unwrap(),
            None
        );
    }

    #[test]
    fn a_notice_nobody_answered_is_shown_again_to_somebody_who_is_there() {
        let l = layout("notice-nobody");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        c.file(&l, "s_one", ALONE).unwrap();

        let mut nobody = Script::nobody();
        assert_eq!(
            notice_if_due(&mut nobody, &l, Policy::default(), 1, 0).unwrap(),
            None
        );
        assert_eq!(
            cabinet::notice_state(&l).unwrap(),
            notice::Shown::default(),
            "the rung was recorded as shown to a pipe"
        );

        let mut person = Script::new(&["L"]);
        assert!(
            notice_if_due(&mut person, &l, Policy::default(), 1, 0)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn stop_asking_is_recorded_and_means_it() {
        let l = layout("notice-stop");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        c.file(&l, "s_one", ALONE).unwrap();

        let mut ask = Script::new(&["s"]);
        let said = notice_if_due(&mut ask, &l, Policy::default(), 1, 0)
            .unwrap()
            .unwrap();
        assert!(said.contains("leave you to it"), "{said}");
        assert!(cabinet::notice_state(&l).unwrap().silenced);

        c.file(&l, "s_two", &vec![b'x'; 40_000]).unwrap();
        let mut later = Script::new(&["r"]);
        assert_eq!(
            notice_if_due(&mut later, &l, Policy::default(), 1, 0).unwrap(),
            None
        );
    }

    #[test]
    fn the_threshold_key_writes_a_number_the_config_reads_back() {
        let l = layout("notice-threshold");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        c.file(&l, "s_one", ALONE).unwrap();

        let mut ask = Script::new(&["T", "20GB"]);
        let said = notice_if_due(&mut ask, &l, Policy::default(), 1, 0)
            .unwrap()
            .unwrap();
        assert!(said.contains("20.0 GB"), "{said}");

        let text = std::fs::read_to_string(l.config()).unwrap();
        assert!(text.contains("file_cabinet_notify_bytes"), "{text}");
        let config = crate::config::from_str_for_test(&text);
        let policy = crate::context::settings::Policy::from_config(&config);
        assert_eq!(
            policy.file_cabinet_notify_bytes,
            20 * 1024 * 1024 * 1024,
            "the number the user typed did not survive a round trip through config"
        );
    }

    #[test]
    fn a_size_that_cannot_be_read_changes_nothing() {
        let l = layout("notice-bad-size");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        c.file(&l, "s_one", ALONE).unwrap();

        let mut ask = Script::new(&["t", "quite big"]);
        let said = notice_if_due(&mut ask, &l, Policy::default(), 1, 0)
            .unwrap()
            .unwrap();
        assert!(said.contains("could not read"), "{said}");
        assert!(said.contains("nothing has changed"), "{said}");
        assert!(
            !l.config().exists()
                || !std::fs::read_to_string(l.config())
                    .unwrap()
                    .contains("notify")
        );
    }

    #[test]
    fn the_review_removes_nothing_until_it_is_confirmed() {
        let l = layout("review-confirm");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let one = session_with(&l, "refactor the auth module");
        let filed = c.file(&l, &one, ALONE).unwrap();

        let mut ask = Script::new(&["1", "no", ""]);
        let said = review(&mut ask, &l, Policy::default()).unwrap();
        assert!(said.contains("Nothing was removed"), "{said}");
        assert!(
            c.path(&filed.hash).exists(),
            "a document went without a yes"
        );
        assert!(ask.screen().contains("Left alone"), "{}", ask.screen());
        assert!(
            ask.screen().contains("Clear 1 document"),
            "{}",
            ask.screen()
        );
    }

    #[test]
    fn a_confirmed_review_clears_exactly_what_was_chosen() {
        let l = layout("review-yes");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let keep = session_with(&l, "the one to keep");
        let drop = session_with(&l, "the one to clear");
        let kept = c.file(&l, &keep, SHARED).unwrap();
        let cleared = c.file(&l, &drop, ALONE).unwrap();

        let mut ask = Script::new(&["1", "yes"]);
        let said = review(&mut ask, &l, Policy::default()).unwrap();
        assert!(said.starts_with("Cleared 1 document"), "{said}");
        assert!(!c.path(&cleared.hash).exists(), "{said}");
        assert!(c.path(&kept.hash).exists(), "the wrong session was cleared");
    }

    #[test]
    fn an_answer_that_is_not_a_selection_asks_again_rather_than_guessing() {
        let l = layout("review-unreadable");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let one = session_with(&l, "the only one");
        let filed = c.file(&l, &one, ALONE).unwrap();

        let mut ask = Script::new(&["the big one", ""]);
        let said = review(&mut ask, &l, Policy::default()).unwrap();
        assert!(said.contains("Nothing was removed"), "{said}");
        assert!(ask.screen().contains("could not read"), "{}", ask.screen());
        assert!(c.path(&filed.hash).exists());
    }

    #[test]
    fn the_review_can_be_searched_for_a_credential_and_drilled_into() {
        let l = layout("review-find");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let leaky = session_with(&l, "the one that read the credentials");
        let clean = session_with(&l, "the one that did not");
        c.file(&l, &leaky, ALONE).unwrap();
        c.file(&l, &clean, SHARED).unwrap();

        let mut ask = Script::new(&["find hunter2xyzzy", "find truffle3plugh", "show 1", ""]);
        review(&mut ask, &l, Policy::default()).unwrap();
        let screen = ask.screen();
        assert!(
            screen.contains("is in 1 session"),
            "the search found nothing:\n{screen}"
        );
        assert!(
            screen.contains("the one that read the credentials"),
            "{screen}"
        );
        assert!(
            screen.contains("Nothing in your file cabinet contains"),
            "{screen}"
        );
        assert!(
            screen.contains("prose") || screen.contains("text"),
            "{screen}"
        );
        assert!(
            !screen.contains(&"a".repeat(16)),
            "a hash reached a user surface:\n{screen}"
        );
    }

    #[test]
    fn an_empty_cabinet_says_so_rather_than_asking_which_of_nothing_to_clear() {
        let l = layout("review-empty");
        let mut ask = Script::new(&["1"]);
        let said = review(&mut ask, &l, Policy::default()).unwrap();
        assert!(said.contains("is empty"), "{said}");
    }

    #[test]
    fn a_review_with_nobody_there_removes_nothing() {
        let l = layout("review-nobody");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let one = session_with(&l, "the only one");
        let filed = c.file(&l, &one, ALONE).unwrap();

        let mut nobody = Script::nobody();
        let said = review(&mut nobody, &l, Policy::default()).unwrap();
        assert!(said.contains("Nothing was removed"), "{said}");
        assert!(c.path(&filed.hash).exists());
    }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::check;

    #[test]
    fn cabinet_previews_refuse_a_fifo() {
        check(b"cached text", |path| read_peek(path, 1024).map(|text| assert_eq!(text, "cached text")).map_err(|why| why.to_string()));
    }

}
