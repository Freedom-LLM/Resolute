use std::collections::BTreeMap;
use std::path::Path;

use super::cabinet::{Cabinet, USER_TERM};
use super::cabinet_notice::user_size;
use crate::storage::Layout;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holding {
    pub session_id: String,
    pub description: String,
    pub day: String,
    pub documents: usize,
    pub holds_bytes: u64,
    pub frees_bytes: u64,
    pub orphaned: bool,
}

impl Holding {
    pub fn shares_documents(&self) -> bool {
        self.frees_bytes < self.holds_bytes
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Review {
    pub holdings: Vec<Holding>,
    pub total_bytes: u64,
}

pub fn build(layout: &Layout, cabinets: &[Cabinet]) -> std::io::Result<Review> {
    let mut documents: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut total_bytes = 0;
    for cabinet in cabinets {
        for entry in cabinet.contents()? {
            total_bytes += entry.bytes;
            documents.insert(entry.hash, (entry.bytes, entry.held_by_sessions));
        }
    }

    let mut holdings = Vec::new();
    let sessions = layout.sessions();
    let dirs = match std::fs::read_dir(&sessions) {
        Ok(dirs) => dirs,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Review {
                holdings,
                total_bytes,
            });
        }
        Err(err) => return Err(err),
    };

    for dir in dirs {
        let dir = dir.map_err(|err| could_not_read(&sessions, err))?;
        if !dir.file_type().map_err(|err| could_not_read(&dir.path(), err))?.is_dir() {
            continue;
        }
        let Some(id) = dir.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let held = held_by(&layout.session_cache(&id), &documents)?;
        if held.is_empty() {
            continue;
        }

        let read = crate::events::log::EventLog::open(
            layout,
            &id,
            crate::storage::perms::Policy::configured_for_operator(),
            crate::events::log::DEFAULT_INLINE_THRESHOLD_BYTES,
        )
        .and_then(|log| {
            let events = log.read_all()?;
            Ok((events, log.reading_notice(&id)))
        });

        let (events, orphaned, description) = match read {
            Ok((events, notice)) if events.is_empty() && notice.is_none() => (
                events,
                true,
                format!("Session that did not finish cleanly ({id})"),
            ),
            Ok((events, notice)) => {
                let description = notice.unwrap_or_else(|| crate::session::describe::describe(layout, &id, &events));
                (events, false, description)
            }
            Err(err) => (
                Vec::new(),
                false,
                format!("Session {id}, whose log could not be read ({err})"),
            ),
        };
        let day = events
            .first()
            .map(|e| e.ts.split('T').next().unwrap_or("").to_string())
            .unwrap_or_default();

        let holds_bytes = held.iter().map(|(_, bytes, _)| bytes).sum();
        let frees_bytes = held
            .iter()
            .filter(|(_, _, holders)| *holders <= 1)
            .map(|(_, bytes, _)| bytes)
            .sum();

        holdings.push(Holding {
            session_id: id,
            description,
            day,
            documents: held.len(),
            holds_bytes,
            frees_bytes,
            orphaned,
        });
    }

    holdings.sort_by(|a, b| {
        b.frees_bytes
            .cmp(&a.frees_bytes)
            .then(b.holds_bytes.cmp(&a.holds_bytes))
            .then(a.session_id.cmp(&b.session_id))
    });

    Ok(Review {
        holdings,
        total_bytes,
    })
}

fn could_not_read(path: &Path, err: std::io::Error) -> std::io::Error {
    std::io::Error::other(format!("{} could not be read ({err})", path.display()))
}

fn held_by(
    cache: &Path,
    documents: &BTreeMap<String, (u64, u64)>,
) -> std::io::Result<Vec<(String, u64, u64)>> {
    let entries = match std::fs::read_dir(cache) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(could_not_read(cache, err)),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| could_not_read(cache, err))?;
        let name = entry.file_name();
        let Some(hash) = name.to_str() else { continue };
        if let Some((bytes, holders)) = documents.get(hash) {
            out.push((hash.to_string(), *bytes, *holders));
        }
    }
    Ok(out)
}

impl Review {
    pub fn frees_if_all_cleared(&self) -> u64 {
        self.total_bytes
    }

    pub fn render(&self) -> String {
        self.draw(false)
    }

    pub fn render_numbered(&self) -> String {
        self.draw(true)
    }

    fn draw(&self, numbered: bool) -> String {
        if self.holdings.is_empty() {
            return format!(
                "Your {USER_TERM} is empty. Nothing has been filed yet, so there \
                 is nothing to review.\n"
            );
        }

        let width = self
            .holdings
            .iter()
            .map(|h| h.description.chars().count())
            .max()
            .unwrap_or(20)
            .clamp(20, 52);
        let gutter = if numbered {
            self.holdings.len().to_string().len() + 2
        } else {
            0
        };
        let blank = " ".repeat(gutter);

        let mut out = format!("  What is in your {USER_TERM}\n\n");
        out.push_str(&format!(
            "  {blank}{:<width$}  {:>10}  {:>10}\n",
            "Session", "Holds", "Frees"
        ));
        out.push_str(&format!("  {}\n", "─".repeat(width + 26 + gutter)));

        for (n, holding) in self.holdings.iter().enumerate() {
            let mut description = holding.description.clone();
            if description.chars().count() > width {
                description = description
                    .chars()
                    .take(width.saturating_sub(3))
                    .collect::<String>()
                    + "...";
            }
            let number = if numbered {
                format!("{:<gutter$}", format!("{}.", n + 1))
            } else {
                String::new()
            };
            out.push_str(&format!(
                "  {number}{:<width$}  {:>10}  {:>10}\n",
                description,
                user_size(holding.holds_bytes),
                user_size(holding.frees_bytes),
            ));
        }

        out.push_str(&format!("  {}\n", "─".repeat(width + 26 + gutter)));
        out.push_str(&format!(
            "  {blank}{:<width$}  {:>10}  {:>10}\n",
            "Everything",
            user_size(self.total_bytes),
            user_size(self.frees_if_all_cleared()),
        ));

        if self.holdings.iter().any(Holding::shares_documents) {
            out.push_str(
                "\n  Holds and Frees differ where two sessions read the same \
                 thing.\n  It is kept once, so clearing one of them frees \
                 nothing on its own.\n",
            );
        }
        if self.holdings.iter().any(|h| h.orphaned) {
            out.push_str(
                "\n  Some of these did not finish cleanly. They were found by \
                 looking,\n  not by being reported, and they are holding \
                 documents like the rest.\n",
            );
        }
        out.push_str("\n  Nothing here is removed until you say which.\n");
        out
    }

    pub fn containing(&self, layout: &Layout, needle: &str) -> std::io::Result<Vec<String>> {
        let mut found = Vec::new();
        if needle.is_empty() {
            return Ok(found);
        }
        for holding in &self.holdings {
            let cache = layout.session_cache(&holding.session_id);
            let entries = match std::fs::read_dir(&cache) {
                Ok(entries) => entries,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => return Err(could_not_read(&cache, err)),
            };
            for entry in entries {
                let entry = entry.map_err(|err| could_not_read(&cache, err))?;
                if !entry.file_type().map_err(|err| could_not_read(&entry.path(), err))?.is_file() {
                    continue;
                }
                let body = std::fs::read(entry.path()).map_err(|err| could_not_read(&entry.path(), err))?;
                if find_bytes(&body, needle.as_bytes()) {
                    found.push(holding.session_id.clone());
                    break;
                }
            }
        }
        Ok(found)
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::cabinet::Which;
    use crate::storage::perms::Policy;

    fn layout(tag: &str) -> Layout {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-review-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Layout::at(root)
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

    const SHARED: &[u8] = b"the quarterly report that two sessions both read\n";
    const ALONE: &[u8] = b"a document only one session ever saw, with hunter2xyzzy in it\n";

    #[test]
    fn a_cabinet_review_shows_counted_corruption_and_does_not_call_it_an_orphan() {
        let began = std::time::Instant::now();
        let layout = layout("counted-corruption");
        let root = layout.root().to_path_buf();
        let id = "s_count_notice";
        let path = layout.session_events(id);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let first = format!(r#"{{"seq":0,"ts":"{}","session":"s_count_notice","type":"session_start","payload":{{}}}}"#, crate::events::clock::iso8601(24_537_600));
        let last = format!(r#"{{"seq":1,"ts":"{}","session":"s_count_notice","type":"user_msg","payload":{{"content":"control history"}}}}"#, crate::events::clock::iso8601(24_537_601));
        let clean = format!("{first}\n{last}\n");
        std::fs::write(&path, &clean).unwrap();
        let cabinet = Cabinet::open(&layout, Which::General, Policy::default()).unwrap();
        cabinet.file(&layout, id, b"a document retained by the session").unwrap();
        let control = build(&layout, std::slice::from_ref(&cabinet)).unwrap();
        assert_eq!(control.holdings.len(), 1);
        assert!(!control.holdings[0].orphaned);
        assert!(!control.holdings[0].description.contains("could not be read"));
        let mut failures = Vec::new();
        for (name, body) in [("middle", format!("{first}\nnot json\n{last}\n")), ("only", "not json\n".to_string())] {
            std::fs::write(&path, body).unwrap();
            let got = build(&layout, std::slice::from_ref(&cabinet)).unwrap();
            assert_eq!(got.holdings.len(), 1);
            let row = &got.holdings[0];
            if !row.description.contains("1 line(s) could not be read") {
                failures.push(format!("{name}: counted corruption was not shown: {}", row.description));
            }
            if row.orphaned {
                failures.push(format!("{name}: a corrupt log was called an unfinished orphan"));
            }
        }
        std::fs::write(&path, clean).unwrap();
        drop(cabinet);
        std::fs::remove_dir_all(&root).unwrap();
        eprintln!("cabinet review: clean control and two corrupt logs measured in {:?}", began.elapsed());
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn a_session_the_review_could_not_read_is_neither_unfinished_nor_empty() {
        use std::os::unix::fs::PermissionsExt;
        let l = layout("unread");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let id = session_with(&l, "refactor the auth module");
        c.file(&l, &id, ALONE).unwrap();
        let control = build(&l, std::slice::from_ref(&c)).unwrap();
        assert!(
            control.holdings.len() == 1 && !control.holdings[0].orphaned,
            "the control failed: {:?}",
            control.holdings
        );

        let log = l.session_events(&id);
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read(&log).is_ok();
        let unread_log = build(&l, std::slice::from_ref(&c));
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o600)).unwrap();

        let cache = l.session_cache(&id);
        std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unread_cache = build(&l, std::slice::from_ref(&c)).map(|r| r.holdings.len());
        let unread_search = control.containing(&l, "hunter2xyzzy");
        std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o700)).unwrap();
        if readable_anyway {
            crate::enforcement::stood_down(
                "a session log this account may not read",
                Some("this account opened a mode-000 path, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        let holding = unread_log.unwrap().holdings.into_iter().next().unwrap();
        assert!(
            !holding.orphaned && holding.description.contains("could not be read"),
            "a session whose log could not be read was described as {:?} (orphaned {})",
            holding.description,
            holding.orphaned
        );
        let cache_named = cache.display().to_string();
        assert!(
            unread_cache.as_ref().is_err_and(|err| err.to_string().contains(&cache_named)),
            "a session cache that could not be listed was reviewed as {unread_cache:?}"
        );
        assert!(
            unread_search.as_ref().is_err_and(|err| err.to_string().contains(&cache_named)),
            "a search over a cache it could not read answered {unread_search:?}"
        );
    }

    #[test]
    fn the_review_is_grouped_by_session_and_named_in_words() {
        let l = layout("grouped");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let first = session_with(&l, "refactor the auth module");
        let second = session_with(&l, "check the deploy");
        c.file(&l, &first, SHARED).unwrap();
        c.file(&l, &second, SHARED).unwrap();
        c.file(&l, &first, ALONE).unwrap();

        let review = build(&l, std::slice::from_ref(&c)).unwrap();
        assert_eq!(review.holdings.len(), 2);
        let described: Vec<&str> = review
            .holdings
            .iter()
            .map(|h| h.description.as_str())
            .collect();
        assert!(
            described.contains(&"refactor the auth module"),
            "{described:?}"
        );
        assert!(described.contains(&"check the deploy"), "{described:?}");

        let rendered = review.render();
        assert!(rendered.contains("refactor the auth module"), "{rendered}");
        assert!(
            !rendered.contains("s_"),
            "the review shows session ids, which nobody can decide about:\n{rendered}"
        );
    }

    #[test]
    fn holds_and_frees_are_different_numbers_and_both_are_shown() {
        let l = layout("figures");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let first = session_with(&l, "one");
        let second = session_with(&l, "two");
        c.file(&l, &first, SHARED).unwrap();
        c.file(&l, &second, SHARED).unwrap();
        c.file(&l, &first, ALONE).unwrap();

        let review = build(&l, std::slice::from_ref(&c)).unwrap();
        let one = review
            .holdings
            .iter()
            .find(|h| h.session_id == first)
            .unwrap();
        assert_eq!(one.holds_bytes, (SHARED.len() + ALONE.len()) as u64);
        assert_eq!(
            one.frees_bytes,
            ALONE.len() as u64,
            "the shared document was counted as recoverable space"
        );
        assert!(one.shares_documents());

        let two = review
            .holdings
            .iter()
            .find(|h| h.session_id == second)
            .unwrap();
        assert_eq!(two.holds_bytes, SHARED.len() as u64);
        assert_eq!(two.frees_bytes, 0, "clearing it alone frees nothing");

        let rendered = review.render();
        assert!(rendered.contains("Holds") && rendered.contains("Frees"));
        assert!(
            rendered.contains("clearing one of them frees nothing on its own"),
            "the two columns are a puzzle with no key:\n{rendered}"
        );
    }

    #[test]
    fn clearing_everything_frees_more_than_the_columns_add_up_to() {
        let l = layout("all");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let first = session_with(&l, "one");
        let second = session_with(&l, "two");
        c.file(&l, &first, SHARED).unwrap();
        c.file(&l, &second, SHARED).unwrap();

        let review = build(&l, std::slice::from_ref(&c)).unwrap();
        let summed: u64 = review.holdings.iter().map(|h| h.frees_bytes).sum();
        assert_eq!(summed, 0);
        assert_eq!(review.frees_if_all_cleared(), SHARED.len() as u64);
    }

    #[test]
    fn the_explanation_is_absent_when_nothing_is_shared() {
        let l = layout("noshare");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let only = session_with(&l, "one");
        c.file(&l, &only, ALONE).unwrap();

        let rendered = build(&l, std::slice::from_ref(&c)).unwrap().render();
        assert!(!rendered.contains("frees nothing on its own"), "{rendered}");
        assert!(rendered.contains("Nothing here is removed until you say which."));
    }

    #[test]
    fn a_session_that_never_finished_is_found_by_looking_rather_than_reported() {
        let l = layout("orphan");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();

        let ghost = "s_deadbeef";
        c.file(&l, ghost, ALONE).unwrap();

        let review = build(&l, std::slice::from_ref(&c)).unwrap();
        let found = review
            .holdings
            .iter()
            .find(|h| h.session_id == ghost)
            .expect("the orphan was not swept up");
        assert!(found.orphaned);
        assert!(found.frees_bytes > 0, "it is holding documents");

        let rendered = review.render();
        assert!(
            rendered.contains("did not finish cleanly"),
            "the orphan is in the list with nothing said about it:\n{rendered}"
        );
        assert!(rendered.contains("found by looking"), "{rendered}");
    }

    #[test]
    fn the_largest_recoverable_session_is_first() {
        let l = layout("order");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let shares = session_with(&l, "holds a lot, frees nothing");
        let other = session_with(&l, "also holds it");
        let big = vec![b'x'; 8000];
        c.file(&l, &shares, &big).unwrap();
        c.file(&l, &other, &big).unwrap();
        let clearable = session_with(&l, "holds less, frees all of it");
        c.file(&l, &clearable, &vec![b'y'; 3000]).unwrap();

        let review = build(&l, std::slice::from_ref(&c)).unwrap();
        assert_eq!(
            review.holdings[0].session_id, clearable,
            "the list is sorted by what cannot be recovered"
        );
    }

    #[test]
    fn the_cabinet_can_be_searched_for_a_credential_by_content() {
        let l = layout("search");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let leaky = session_with(&l, "the one that read the credentials");
        let clean = session_with(&l, "the one that did not");
        c.file(&l, &leaky, ALONE).unwrap();
        c.file(&l, &clean, SHARED).unwrap();

        let review = build(&l, std::slice::from_ref(&c)).unwrap();
        let hits = review.containing(&l, "hunter2xyzzy").unwrap();
        assert_eq!(hits, vec![leaky.clone()]);

        assert!(review.containing(&l, "truffle3plugh").unwrap().is_empty());
        assert!(review.containing(&l, "").unwrap().is_empty());
    }

    #[test]
    fn the_numbered_list_lines_up_and_says_the_same_thing() {
        let l = layout("numbered");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let first = session_with(&l, "refactor the auth module");
        let second = session_with(&l, "check the deploy");
        c.file(&l, &first, ALONE).unwrap();
        c.file(&l, &second, SHARED).unwrap();

        let review = build(&l, std::slice::from_ref(&c)).unwrap();
        let numbered = review.render_numbered();
        assert!(numbered.contains("1. "), "{numbered}");
        assert!(numbered.contains("2. "), "{numbered}");
        assert!(!review.render().contains("1. "), "{}", review.render());

        let widths: Vec<usize> = numbered
            .lines()
            .filter(|l| l.contains(" MB") || l.contains(" B") || l.contains("Holds"))
            .map(|l| l.chars().count())
            .collect();
        assert!(
            widths.len() == 4,
            "the heading, both sessions and the total were not all measured, so their alignment was not checked: {widths:?}\n{numbered}"
        );
        assert!(
            widths.windows(2).all(|w| w[0] == w[1]),
            "the rows are ragged:\n{numbered}"
        );
    }

    #[test]
    fn an_empty_cabinet_says_so_in_words_rather_than_printing_an_empty_table() {
        let l = layout("empty");
        let c = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let rendered = build(&l, std::slice::from_ref(&c)).unwrap().render();
        assert!(rendered.contains("is empty"), "{rendered}");
        assert!(rendered.contains("nothing to review"), "{rendered}");
    }

    #[test]
    fn the_review_never_removes_anything_by_itself() {
        let source = include_str!("review.rs");
        let body = crate::reachability::strip_test_blocks(source);
        let code: String = body
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for destructive in ["remove_file", "remove_dir", "forget(", "release("] {
            assert!(
                !code.contains(destructive),
                "the review calls `{destructive}`; deletion is the user's and the \
                 cabinet's, never the thing that draws the list"
            );
        }
        assert!(
            code.contains("pub fn render"),
            "there is no module body to check"
        );
    }
}
