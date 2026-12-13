use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::storage::Layout;
use crate::storage::perms::{Class, Policy};

pub const MAX_LABEL_CHARS: usize = 80;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mark {
    pub pinned: bool,
    pub label: String,
}

impl Mark {
    fn is_nothing(&self) -> bool {
        !self.pinned && self.label.is_empty()
    }

    fn to_json(&self) -> Value {
        json!({ "pinned": self.pinned, "label": self.label })
    }

    fn from_json(value: &Value) -> Mark {
        Mark {
            pinned: value
                .get("pinned")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            label: value
                .get("label")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_default(),
        }
    }
}

pub fn readable(said: &str) -> String {
    let kept: String = said
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    kept.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_LABEL_CHARS)
        .collect()
}

#[derive(Clone, Debug, Default)]
pub struct Marks {
    path: PathBuf,
    held: BTreeMap<String, Mark>,
    unread: Option<String>,
}

pub fn marks_file(layout: &Layout) -> PathBuf {
    layout.root().join("marks").join("sessions.json")
}

impl Marks {
    pub fn load(path: impl Into<PathBuf>) -> Marks {
        let path = path.into();
        let text = match crate::storage::atomic::read_regular_text(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Marks {
                    path,
                    held: BTreeMap::new(),
                    unread: None,
                };
            }
            Err(err) => {
                return Marks {
                    path,
                    held: BTreeMap::new(),
                    unread: Some(err.to_string()),
                };
            }
        };
        if text.trim().is_empty() {
            return Marks {
                path,
                held: BTreeMap::new(),
                unread: None,
            };
        }
        let held = serde_json::from_str::<Value>(&text).ok().and_then(|value| {
            value
                .get("sessions")
                .and_then(Value::as_object)
                .map(|held| {
                    held.iter()
                        .map(|(id, mark)| (id.clone(), Mark::from_json(mark)))
                        .collect()
                })
        });
        match held {
            Some(held) => Marks {
                path,
                held,
                unread: None,
            },
            None => Marks {
                path,
                held: BTreeMap::new(),
                unread: Some(
                    "it is not the JSON this daemon writes, so what it holds cannot \
                     be read"
                        .to_string(),
                ),
            },
        }
    }

    pub fn unread_reason(&self) -> Option<&str> {
        self.unread.as_deref()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn of(&self, id: &str) -> Mark {
        self.held.get(id).cloned().unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }

    pub fn set_pinned(&mut self, id: &str, pinned: bool, policy: Policy) -> Result<Mark, String> {
        self.change(policy, |held| {
            let mut mark = held.of(id);
            mark.pinned = pinned;
            Ok((id.to_string(), mark))
        })
    }

    pub fn set_label(&mut self, id: &str, label: &str, policy: Policy) -> Result<Mark, String> {
        let root = self.path.parent().and_then(Path::parent).ok_or("The session marks path has no configuration root.")?;
        let (redactor, _) = crate::session::copies::session_text_policy(&Layout::at(root), id)?;
        let label = readable(&redactor.redact(label).0);
        self.change(policy, |held| {
            let mut mark = held.of(id);
            mark.label = label;
            Ok((id.to_string(), mark))
        })
    }

    pub fn forget(&mut self, id: &str, policy: Policy) -> Result<(), String> {
        let guard = crate::storage::lock::exclusive(&self.path);
        if !guard.was_taken() {
            return Err(unlockable(&self.path, guard.refused_kind()));
        }
        *self = Marks::load(self.path.clone());
        if self.held.remove(id).is_none() {
            return Ok(());
        }
        self.save(policy)
    }

    fn change(
        &mut self,
        policy: Policy,
        work: impl FnOnce(&Marks) -> Result<(String, Mark), String>,
    ) -> Result<Mark, String> {
        let guard = crate::storage::lock::exclusive(&self.path);
        if !guard.was_taken() {
            return Err(unlockable(&self.path, guard.refused_kind()));
        }
        *self = Marks::load(self.path.clone());
        let (id, mark) = work(self)?;
        self.keep(&id, mark, policy)
    }

    fn keep(&mut self, id: &str, mark: Mark, policy: Policy) -> Result<Mark, String> {
        if mark.is_nothing() {
            self.held.remove(id);
        } else {
            self.held.insert(id.to_string(), mark.clone());
        }
        self.save(policy)?;
        Ok(mark)
    }

    fn save(&self, policy: Policy) -> Result<(), String> {
        if let Some(why) = &self.unread {
            return Err(format!(
                "the file already there could not be read ({why}), and whatever it \
                 holds would be replaced by the one change asked for here. Move it \
                 aside to start again"
            ));
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let body = json!({
            "version": 1,
            "sessions": self
                .held
                .iter()
                .map(|(id, mark)| (id.clone(), mark.to_json()))
                .collect::<serde_json::Map<String, Value>>(),
        });
        let text = serde_json::to_string_pretty(&body).unwrap_or_default();
        crate::storage::atomic::write_replace(&self.path, text.as_bytes(), policy, Class::Data)
            .map_err(|e| format!("{}: {e}", self.path.display()))
    }
}

fn unlockable(path: &Path, kind: std::io::ErrorKind) -> String {
    format!(
        "{} could not be locked for writing, and the reason given was `{}`. This \
         change is not safe to make: another writer could overwrite it. Make its \
         directory writable by your account and try again.",
        path.display(),
        std::io::Error::from(kind)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-marks-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let layout = Layout::at(&dir);
        std::fs::create_dir_all(layout.session("s-one")).unwrap();
        let meta = serde_json::json!({"session_id":"s-one", "state":"created", "project_path":dir, "model_id":"test/model", "last_seq":0,"log_version":1});
        std::fs::write(layout.session_meta("s-one"), meta.to_string()).unwrap();
        std::fs::create_dir_all(dir.join("daemon")).unwrap();
        dir.join("daemon").join("sessions.json")
    }

    #[test]
    fn pins_set_at_the_same_moment_are_all_kept() {
        let path = temp("concurrent-pins");
        let ids = ["s-one", "s-two", "s-three", "s-four", "s-five", "s-six"];
        std::thread::scope(|scope| {
            for id in ids {
                let path = path.clone();
                scope.spawn(move || {
                    let mut marks = Marks::load(path);
                    marks.set_pinned(id, true, Policy::default()).unwrap();
                });
            }
        });
        let settled = Marks::load(path);
        for id in ids {
            assert!(
                settled.of(id).pinned,
                "`{id}` was pinned and the next writer wrote back the file it had read \
                 before that pin landed, so the operator's pin is gone"
            );
        }
    }

    #[test]
    fn a_missing_file_is_an_empty_store_rather_than_an_error() {
        let store =
            Marks::load(crate::storage::scratch::root().join("resolute-no-such-marks.json"));
        assert!(store.is_empty());
        assert_eq!(store.of("s-any"), Mark::default());
    }

    #[test]
    fn a_file_that_cannot_be_read_refuses_the_write_and_keeps_its_bytes() {
        let path = temp("unreadable");
        let bytes = b"{\"version\": 1, \"sessions\": ";
        std::fs::write(&path, bytes).unwrap();

        let store = Marks::load(&path);
        assert!(store.is_empty(), "a file it cannot read reads as no marks");
        let why = store
            .unread_reason()
            .expect("a file that is there and cannot be read says so");
        assert!(!why.is_empty());

        let mut store = store;
        let refused = store
            .set_pinned("s-one", true, Policy::default())
            .expect_err("writing over marks it could not read is refused");
        assert!(
            refused.contains("could not be read"),
            "the refusal does not say why: {refused}"
        );
        assert!(
            refused.contains("Move it aside"),
            "the refusal does not say what to do about it: {refused}"
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            bytes,
            "the file was rewritten, so the pins and names it held are gone"
        );
    }

    #[test]
    fn a_file_holding_nothing_is_no_marks_rather_than_marks_it_cannot_read() {
        let path = temp("empty");
        std::fs::write(&path, b"   \n").unwrap();

        let mut store = Marks::load(&path);
        assert!(store.is_empty());
        assert!(
            store.unread_reason().is_none(),
            "a file with nothing in it has no marks to lose, so a write is not \
             refused over it"
        );
        store
            .set_pinned("s-one", true, Policy::default())
            .expect("a file holding nothing takes the write");
        assert!(Marks::load(&path).of("s-one").pinned);
    }

    #[test]
    fn a_file_that_reads_takes_the_write() {
        let path = temp("readable");
        let mut store = Marks::load(&path);
        store.set_pinned("s-one", true, Policy::default()).unwrap();

        let mut reopened = Marks::load(&path);
        assert!(reopened.unread_reason().is_none());
        reopened
            .set_label("s-one", "A name", Policy::default())
            .expect("a file it can read takes the write");
        assert_eq!(Marks::load(&path).of("s-one").label, "A name");
    }

    #[test]
    fn a_pin_and_a_name_survive_the_file() {
        let path = temp("roundtrip");
        let mut store = Marks::load(&path);
        store.set_pinned("s-one", true, Policy::default()).unwrap();
        store
            .set_label("s-one", "Ledger rewrite", Policy::default())
            .unwrap();

        let reloaded = Marks::load(&path);
        assert!(reloaded.of("s-one").pinned);
        assert_eq!(reloaded.of("s-one").label, "Ledger rewrite");
        assert_eq!(reloaded.of("s-two"), Mark::default());
    }

    #[test]
    fn a_session_carrying_neither_a_pin_nor_a_name_is_not_kept() {
        let path = temp("empty");
        let mut store = Marks::load(&path);
        store.set_pinned("s-one", true, Policy::default()).unwrap();
        store.set_pinned("s-one", false, Policy::default()).unwrap();
        assert!(
            Marks::load(&path).is_empty(),
            "the file grows a row for every session anyone ever unpinned"
        );
    }

    #[test]
    fn a_name_is_one_line_and_has_a_ceiling() {
        assert_eq!(readable("  two   words  "), "two words");
        assert_eq!(readable("one\nline\ttoo"), "one line too");
        assert_eq!(readable(&"x".repeat(500)).chars().count(), MAX_LABEL_CHARS);
        assert_eq!(readable("   "), "");
    }

    #[test]
    fn a_name_of_nothing_leaves_the_pin_alone() {
        let path = temp("clear");
        let mut store = Marks::load(&path);
        store.set_pinned("s-one", true, Policy::default()).unwrap();
        store
            .set_label("s-one", "Ledger", Policy::default())
            .unwrap();
        store.set_label("s-one", "  ", Policy::default()).unwrap();

        let reloaded = Marks::load(&path);
        assert!(
            reloaded.of("s-one").pinned,
            "clearing the name threw the pin away with it"
        );
        assert_eq!(reloaded.of("s-one").label, "");
    }

    #[test]
    fn a_removed_session_takes_its_mark_with_it() {
        let path = temp("forget");
        let mut store = Marks::load(&path);
        store.set_pinned("s-one", true, Policy::default()).unwrap();
        store.forget("s-one", Policy::default()).unwrap();
        assert!(Marks::load(&path).is_empty());
        assert!(
            store.forget("s-nothing", Policy::default()).is_ok(),
            "forgetting a session that carries no mark is an error"
        );
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn session_marks_finish_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(br#"{"sessions":{}}"#, |path, fifo| {
            let marks = Marks::load(path);
            assert_eq!(marks.unread.is_some(), fifo);
        });
    }
}
