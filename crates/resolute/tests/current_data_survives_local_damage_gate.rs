mod common;
use resolute::storage::{Layout, perms::Policy};

#[test]
fn an_unrelated_cabinet_entry_does_not_hide_current_drawers() {
    use resolute::context::cabinet::{self, Cabinet, Which};
    let f = common::Fixture::new("cabinet-isolation");
    let layout = Layout::at(f.home());
    let name = cabinet::drawer_for("/project/usable");
    Cabinet::open(&layout, Which::Project(name.clone()), Policy::default()).unwrap();
    std::fs::write(cabinet::cabinets_root(&layout).join("projects/.DS_Store"), "retained").unwrap();
    let drawers = cabinet::all(&layout, Policy::default()).unwrap();
    assert!(drawers.iter().any(|row| row.which() == &Which::Project(name.clone())));
}

#[test]
fn a_moved_project_still_owns_its_memory_key() {
    let f = common::Fixture::new("memory-moved-owner");
    let layout = Layout::at(f.home());
    let current = resolute::memory::project_dir(&layout, "/work/my/app");
    std::fs::create_dir_all(&current).unwrap();
    std::fs::write(current.join("MEMORY.md"), "belongs to moved project").unwrap();
    resolute::memory::check_project_location(&layout, "/work/My_App").unwrap();
    assert_eq!(std::fs::read_to_string(current.join("MEMORY.md")).unwrap(), "belongs to moved project");
}

#[test]
fn empty_store_initialization_can_be_retried() {
    let f = common::Fixture::new("empty-schema-retry");
    let path = f.home().join("fresh.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE schema_version (version INTEGER NOT NULL)").unwrap();
    drop(conn);
    resolute::storage::prompts::Library::open_at(&path, Policy::default()).unwrap();
}

#[test]
fn concurrent_first_opens_publish_one_complete_schema() {
    let f = common::Fixture::new("store-concurrent-create");
    for kind in 0..3 {
        let root = f.home().join(format!("store-{kind}"));
        std::fs::create_dir_all(&root).unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let workers: Vec<_> = (0..8).map(|_| {
            let root = root.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                match kind {
                    0 => { resolute::storage::prompts::Library::open_at(&root.join("prompts.db"), Policy::default()).unwrap(); },
                    1 => { resolute::storage::automations::Automations::at(&root, Policy::default()).unwrap(); },
                    _ => { resolute::storage::schedule::Schedule::at(&root, Policy::default()).unwrap(); },
                }
            })
        }).collect();
        for worker in workers { worker.join().unwrap(); }
    }
}
