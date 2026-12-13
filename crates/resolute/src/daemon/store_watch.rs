use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::storage::stores::{ALL, Roots};

use super::log::DaemonLog;
use super::protocol::ServerMessage;
use super::registry::Registry;

pub const TICK: Duration = Duration::from_secs(2);

const MOST_ENTRIES: usize = 20_000;

const DEEPEST: usize = 16;

pub struct Watch {
    stop: Arc<AtomicBool>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

pub fn watch_the_stores(mut roots: Roots, registry: Registry, log: Arc<DaemonLog>) -> std::io::Result<Watch> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::Builder::new()
        .name("store-watch".to_string())
        .spawn(move || {
            let mut seen: Vec<u64> = ALL.iter().map(|store| stores_fingerprint(roots.get(*store))).collect();
            let home = crate::storage::Layout::at(registry.home());
            let mut plugins_seen = entries_fingerprint(&home.plugins());
            let catalogs = [
                (MODELS, home.models()),
                (AGENTS, home.agents()),
                (SKILLS, home.skills()),
                (MODES, home.modes()),
            ];
            let mut catalogs_seen: Vec<u64> = catalogs.iter().map(|(_, dir)| stores_fingerprint(dir)).collect();
            let mut config_seen = {
                let mut announced = registry.while_settings_are_written();
                let seen = file_fingerprint(&home.config());
                *announced = Some(seen);
                seen
            };
            let mut boards_seen: std::collections::HashMap<std::path::PathBuf, u64> = std::collections::HashMap::new();
            log.write("store watch started");
            while !flag.load(Ordering::SeqCst) {
                std::thread::sleep(TICK);
                for (store, held) in ALL.iter().zip(seen.iter_mut()) {
                    let now = stores_fingerprint(roots.get(*store));
                    if now != *held {
                        *held = now;
                        registry.pages_hear(&ServerMessage::StoreChanged {
                            store: store.key().to_string(),
                        });
                    }
                }
                for ((name, dir), held) in catalogs.iter().zip(catalogs_seen.iter_mut()) {
                    let now = stores_fingerprint(dir);
                    if now != *held {
                        *held = now;
                        registry.pages_hear(&ServerMessage::StoreChanged {
                            store: name.to_string(),
                        });
                    }
                }
                for root in registry.boards() {
                    let coordinator = crate::projects::coordinator_of(registry.home(), &root)
                        .and_then(|id| registry.state_and_last_turn(&id).map(|(state, failed)| (id, state, failed)));
                    let now = a_boards_fingerprint(&crate::projects::log_file(&root), coordinator);
                    if boards_seen.insert(root.clone(), now).is_some_and(|held| held != now) {
                        registry.pages_hear(&ServerMessage::ProjectChanged {
                            project_path: root.display().to_string(),
                        });
                    }
                }
                let plugins_now = entries_fingerprint(&home.plugins());
                if plugins_now != plugins_seen {
                    plugins_seen = plugins_now;
                    registry.pages_hear(&ServerMessage::StoreChanged {
                        store: PLUGINS.to_string(),
                    });
                }
                let config_now = {
                    let mut announced = registry.while_settings_are_written();
                    let now = file_fingerprint(&home.config());
                    if now != config_seen {
                        *announced = Some(now);
                    }
                    now
                };
                if config_now != config_seen {
                    config_seen = config_now;
                    if let Ok(read) = crate::config::load_for_the_daemon(registry.home()) {
                        let kept_now = Roots::resolve(&home, &read);
                        if kept_now != roots {
                            for (store, held) in ALL.iter().zip(seen.iter_mut()) {
                                if kept_now.get(*store) != roots.get(*store) {
                                    *held = stores_fingerprint(kept_now.get(*store));
                                    registry.pages_hear(&ServerMessage::StoreChanged {
                                        store: store.key().to_string(),
                                    });
                                }
                            }
                            roots = kept_now;
                        }
                    }
                    registry.pages_hear(&ServerMessage::SettingsChanged { keys: Vec::new(), revision: Some(a_revision(config_now)) });
                }
            }
            log.write("store watch stopped");
        })?;
    Ok(Watch { stop })
}

const PLUGINS: &str = "plugins";
const MODELS: &str = "models";
const AGENTS: &str = "agents";
const SKILLS: &str = "skills";
const MODES: &str = "modes";

fn entries_fingerprint(dir: &Path) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    match std::fs::read_dir(dir) {
        Ok(listing) => {
            let mut names: Vec<(String, u64)> = Vec::new();
            for entry in listing {
                match entry {
                    Ok(entry) => names.push((
                        entry.file_name().to_string_lossy().to_string(),
                        file_fingerprint(&entry.path()),
                    )),
                    Err(err) => err.kind().hash(&mut hasher),
                }
            }
            names.sort();
            names.hash(&mut hasher);
        }
        Err(err) => err.kind().hash(&mut hasher),
    }
    hasher.finish()
}

fn a_boards_fingerprint(log: &Path, coordinator: Option<(String, String, bool)>) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (file_fingerprint(log), coordinator).hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn config_fingerprint(home: &Path) -> u64 {
    file_fingerprint(&crate::storage::Layout::at(home).config())
}

pub(crate) fn a_revision(fingerprint: u64) -> String {
    format!("{fingerprint:016x}")
}

fn file_fingerprint(path: &Path) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            meta.len().hash(&mut hasher);
            meta.modified().ok().hash(&mut hasher);
        }
        Err(err) => err.kind().hash(&mut hasher),
    }
    hasher.finish()
}

pub fn stores_fingerprint(root: &Path) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut entries = 0usize;
    walk(root, root, 0, &mut entries, &mut hasher);
    entries.hash(&mut hasher);
    hasher.finish()
}

fn ignored(name: &str) -> bool {
    name.starts_with('.') || name.ends_with("-shm") || name.ends_with(".lock")
}

fn walk(root: &Path, dir: &Path, depth: usize, entries: &mut usize, hasher: &mut impl Hasher) {
    let listing = match std::fs::read_dir(dir) {
        Ok(listing) => listing,
        Err(err) => {
            dir.strip_prefix(root).unwrap_or(dir).hash(hasher);
            err.kind().hash(hasher);
            return;
        }
    };
    let mut names: Vec<(String, std::path::PathBuf)> = Vec::new();
    for entry in listing {
        match entry {
            Ok(entry) => {
                let name = entry.file_name().to_string_lossy().to_string();
                if !ignored(&name) {
                    names.push((name, entry.path()));
                }
            }
            Err(err) => err.kind().hash(hasher),
        }
    }
    names.sort();
    for (name, path) in names {
        if *entries >= MOST_ENTRIES {
            return;
        }
        *entries += 1;
        name.hash(hasher);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) => {
                meta.len().hash(hasher);
                meta.modified().ok().hash(hasher);
                if meta.is_dir() && depth < DEEPEST {
                    walk(root, &path, depth + 1, entries, hasher);
                }
            }
            Err(err) => err.kind().hash(hasher),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_boards_fingerprint_moves_with_its_coordinators_state_as_well_as_its_log() {
        let dir = crate::storage::scratch::root().join(format!("store-watch-board-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("project-log.jsonl");
        std::fs::write(&log, "one\n").unwrap();
        let held = |id: &str, state: &str, failed: bool| Some((id.to_string(), state.to_string(), failed));
        let working = || held("s_one", "running", false);
        let before = a_boards_fingerprint(&log, working());
        assert_eq!(a_boards_fingerprint(&log, working()), before, "the control: nothing changed and the fingerprint moved");
        assert_ne!(a_boards_fingerprint(&log, held("s_one", "waiting_user_input", false)), before, "the coordinator's state changed and the board did not");
        assert_ne!(a_boards_fingerprint(&log, held("s_one", "running", true)), before, "the coordinator's last turn failed and the board did not");
        assert_ne!(a_boards_fingerprint(&log, held("s_two", "running", false)), before, "another session became the coordinator and the board did not");
        assert_ne!(a_boards_fingerprint(&log, None), before, "the coordinator ended and the board did not");
        std::fs::write(&log, "one\ntwo\n").unwrap();
        assert_ne!(a_boards_fingerprint(&log, working()), before, "an action added to the log did not move the board");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_write_moves_the_fingerprint_and_a_lock_or_shared_memory_file_does_not() {
        let dir = crate::storage::scratch::root().join(format!(
            "store-watch-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        std::fs::write(dir.join("library.db"), "one").unwrap();
        let before = stores_fingerprint(&dir);
        assert_eq!(stores_fingerprint(&dir), before, "nothing changed and the fingerprint moved");
        std::fs::write(dir.join("library.db-shm"), "shared").unwrap();
        std::fs::write(dir.join("library.db.lock"), "").unwrap();
        std::fs::write(dir.join(".write-in-progress"), "x").unwrap();
        assert_eq!(stores_fingerprint(&dir), before, "a file readers touch moved the fingerprint");
        std::fs::write(dir.join("library.db"), "one and more").unwrap();
        let written = stores_fingerprint(&dir);
        assert_ne!(written, before, "a write to the store did not move the fingerprint");
        std::fs::write(dir.join("folder").join("a note.md"), "text").unwrap();
        assert_ne!(stores_fingerprint(&dir), written, "a note added in a folder did not move it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn after_the_notes_store_moves_an_edit_made_in_its_new_place_reaches_the_page() {
        let home = crate::storage::scratch::root().join(format!(
            "store-watch-move-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let moved_to = home.join("elsewhere").join("notes");
        std::fs::create_dir_all(&moved_to).unwrap();
        std::fs::write(home.join("config.toml"), "").unwrap();
        let layout = crate::storage::Layout::at(&home);
        let registry = Registry::new(home.clone(), crate::daemon::perm::Broker::new());
        let page = Arc::new(super::super::browser::Outbox::default());
        registry.watch_page_list(&page);
        let log = Arc::new(DaemonLog::open(&layout.daemon_log(), false).unwrap());
        let watch = watch_the_stores(Roots::under_home(&layout), registry, log).unwrap();
        let started_by = std::time::Instant::now() + TICK * 2;
        while !std::fs::read_to_string(layout.daemon_log()).unwrap_or_default().contains("store watch started")
            && std::time::Instant::now() < started_by
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        let heard_notes = |within: Duration| {
            let until = std::time::Instant::now() + within;
            while std::time::Instant::now() < until {
                if page.take_line(Duration::from_millis(200)).is_some_and(|line| line.contains("store.changed") && line.contains("\"notes\"")) {
                    return true;
                }
            }
            false
        };
        std::fs::write(home.join("config.toml"), format!("[stores]\nnotes = \"{}\"\n", moved_to.display())).unwrap();
        assert!(heard_notes(TICK * 4), "the page was not told the notes store moved");
        assert!(
            !heard_notes(TICK * 3),
            "the page was told of a change to the notes store that nobody made, so the watcher \
             is still looking at the old place"
        );
        std::fs::write(moved_to.join("written outside.md"), "an edit from another editor").unwrap();
        let heard = heard_notes(TICK * 4);
        drop(watch);
        let _ = std::fs::remove_dir_all(&home);
        assert!(heard, "an edit made in the notes store's new place never reached the page");
    }

    #[test]
    fn a_settings_write_made_of_several_edits_is_announced_whole_and_never_half_done() {
        let home = crate::storage::scratch::root().join(format!(
            "store-watch-whole-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.toml"), "").unwrap();
        let layout = crate::storage::Layout::at(&home);
        let registry = Registry::new(home.clone(), crate::daemon::perm::Broker::new());
        let page = Arc::new(super::super::browser::Outbox::default());
        registry.watch_page_list(&page);
        let log = Arc::new(DaemonLog::open(&layout.daemon_log(), false).unwrap());
        let watch = watch_the_stores(Roots::under_home(&layout), registry.clone(), log).unwrap();
        let started_by = std::time::Instant::now() + TICK * 2;
        while !std::fs::read_to_string(layout.daemon_log()).unwrap_or_default().contains("store watch started")
            && std::time::Instant::now() < started_by
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        let announced = |within: Duration| {
            let until = std::time::Instant::now() + within;
            let mut out = Vec::new();
            while std::time::Instant::now() < until {
                if let Some(line) = page.take_line(Duration::from_millis(100)) {
                    let parsed: serde_json::Value = serde_json::from_str(line.trim()).unwrap_or_default();
                    if parsed["type"] == "settings.changed" {
                        out.push(parsed["revision"].as_str().unwrap_or_default().to_string());
                    }
                }
            }
            out
        };
        let whole = {
            let _written_whole = registry.while_settings_are_written();
            std::fs::write(home.join("config.toml"), "[model]\nbackend = \"openrouter\"\n").unwrap();
            std::thread::sleep(TICK * 2 + TICK / 2);
            std::fs::write(home.join("config.toml"), "[model]\nbackend = \"openrouter\"\nbase_url = \"https://openrouter.ai/api/v1\"\n").unwrap();
            a_revision(config_fingerprint(&home))
        };
        let heard = announced(TICK * 3);
        drop(watch);
        let _ = std::fs::remove_dir_all(&home);
        assert!(!heard.is_empty(), "the control failed: the finished write was never announced");
        assert!(
            heard.iter().all(|revision| *revision == whole),
            "the store watch announced a write before it was whole, so the page that made it reads the half-done state as a change made elsewhere: whole {whole}, heard {heard:?}"
        );
    }

    #[test]
    fn an_installed_plugin_or_a_configuration_edit_moves_what_the_page_is_told_about() {
        let dir = crate::storage::scratch::root().join(format!(
            "store-watch-plugins-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("plugins")).unwrap();
        let config = dir.join("config.toml");
        std::fs::write(&config, "a = 1\n").unwrap();
        let plugins = entries_fingerprint(&dir.join("plugins"));
        let settings = file_fingerprint(&config);
        assert_eq!(entries_fingerprint(&dir.join("plugins")), plugins, "nothing changed and the plugins fingerprint moved");
        std::fs::create_dir_all(dir.join("plugins").join("scout")).unwrap();
        assert_ne!(entries_fingerprint(&dir.join("plugins")), plugins, "an installed plugin did not move it");
        std::fs::write(&config, "a = 1\n[plugins.enabled]\nscout = false\n").unwrap();
        assert_ne!(file_fingerprint(&config), settings, "a configuration edit did not move it");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
