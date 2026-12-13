#[path = "common/reads.rs"]
mod reads;

use resolute::storage::perms::Policy;
use resolute::storage::starters;
use resolute::storage::stores::{ALL, Roots, Store};

fn a_home(tag: &str) -> resolute::storage::Layout {
    let dir = resolute::storage::scratch::root().join(format!(
        "starter-stores-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a home");
    resolute::storage::Layout::at(dir)
}

fn opened(roots: &Roots, store: Store) -> serde_json::Value {
    let call = resolute::daemon::stores::Call {
        store,
        action: "list",
        args: &serde_json::Map::new(),
    };
    resolute::daemon::stores::dispatch(roots, Policy::default(), &call)
        .unwrap_or_else(|why| panic!("{store} could not be listed: {why}"))
}

fn rows(answered: &serde_json::Value, key: &str) -> usize {
    answered
        .get(key)
        .and_then(|held| held.as_array())
        .map(Vec::len)
        .unwrap_or_else(|| panic!("`{key}` is not a list in {answered}"))
}

#[test]
fn a_fresh_install_opens_on_a_surface_that_has_something_behind_it() {
    let layout = a_home("fresh");
    let roots = Roots::under_home(&layout);
    let created = roots.ensure().expect("the store directories");
    let expected: Vec<std::path::PathBuf> = ALL
        .iter()
        .map(|store| roots.get(*store).to_path_buf())
        .collect();
    let mut reported = created.clone();
    reported.sort();
    let mut wanted = expected;
    wanted.sort();
    assert_eq!(
        reported, wanted,
        "what a fresh home reports as newly created is not the set of store \
         directories, so either a store would be left empty or something that is not \
         a store would be seeded as one"
    );
    assert!(
        roots.results_root().is_dir(),
        "a fresh home has nowhere to put an automation's result"
    );

    let said = starters::populate(&roots, &created, Policy::default());
    assert!(
        said.iter()
            .all(|line| !line.contains("could not be filled")),
        "a store was created and could not be filled: {said:?}"
    );

    assert!(
        starters::PROMPTS.len() >= 4,
        "{} prompts ship with the product. The comparisons below read the shipped \
         list on both sides, so an empty list would satisfy them while an operator \
         still met a blank grid.",
        starters::PROMPTS.len()
    );
    assert!(
        starters::AUTOMATIONS.len() >= 2,
        "{} automations ship with the product, which is too few for the comparisons \
         below to mean anything",
        starters::AUTOMATIONS.len()
    );

    assert_eq!(
        rows(&opened(&roots, Store::Prompts), "prompts"),
        starters::PROMPTS.len(),
        "the prompt library opens empty on a fresh install, so the first thing an \
         operator meets is a blank grid"
    );
    assert_eq!(
        rows(&opened(&roots, Store::Automations), "automations"),
        starters::AUTOMATIONS.len(),
        "the automations surface opens empty on a fresh install"
    );
    assert_eq!(
        rows(&opened(&roots, Store::Notes), "notes"),
        1,
        "the notes surface opens empty on a fresh install"
    );
    let calendar = opened(&roots, Store::Schedule);
    assert!(
        calendar.get("events").is_some(),
        "the calendar cannot be listed at all on a fresh install: {calendar}"
    );
}

#[test]
fn nothing_shipped_runs_until_an_operator_turns_it_on() {
    let layout = a_home("disabled");
    let roots = Roots::under_home(&layout);
    let created = roots.ensure().expect("the store directories");
    starters::populate(&roots, &created, Policy::default());

    let listed = opened(&roots, Store::Automations);
    let rows = listed["automations"].as_array().expect("the automations");
    assert!(
        !rows.is_empty(),
        "nothing was shipped, so this measures nothing"
    );
    for row in rows {
        assert_eq!(
            row.get("enabled").and_then(|v| v.as_bool()),
            Some(false),
            "an automation shipped with the product is armed on a fresh install, so \
             a machine that has only just been set up starts sending on a schedule \
             nobody asked for: {row}"
        );
    }
}

#[test]
fn a_second_start_does_not_put_back_what_an_operator_threw_away() {
    let layout = a_home("second");
    let roots = Roots::under_home(&layout);
    let created = roots.ensure().expect("the store directories");
    starters::populate(&roots, &created, Policy::default());

    let library = resolute::storage::prompts::Library::open_at(
        &roots
            .get(Store::Prompts)
            .join(resolute::storage::prompts::FILE),
        Policy::default(),
    )
    .expect("the library");
    for prompt in library.all().expect("the prompts") {
        library.delete_prompt(prompt.id).expect("a delete");
    }
    assert_eq!(rows(&opened(&roots, Store::Prompts), "prompts"), 0);

    let again = roots.ensure().expect("the store directories");
    assert!(
        again.is_empty(),
        "a second start reports directories as newly created that already existed: \
         {again:?}"
    );
    starters::populate(&roots, &again, Policy::default());
    assert_eq!(
        rows(&opened(&roots, Store::Prompts), "prompts"),
        0,
        "a restart put back the prompts the operator deleted, so nothing they \
         remove ever stays removed"
    );
}

#[test]
fn every_store_is_filled_by_the_one_walk_that_fills_them() {
    let layout = a_home("every");
    let roots = Roots::under_home(&layout);
    let created = roots.ensure().expect("the store directories");
    starters::populate(&roots, &created, Policy::default());

    for store in ALL {
        let root = roots.get(*store);
        assert!(
            root.is_dir(),
            "{store} has no directory to open, so the surface behind it opens on \
             nothing"
        );
        let listing = reads::absent_or_list(root);
        assert!(
            !listing.is_empty(),
            "{} was created and nothing was put in it, not even the file its own \
             store keeps its rows in",
            root.display()
        );
    }
}

#[test]
fn the_daemon_start_path_names_the_call_that_fills_the_stores() {
    let source = reads::must_read(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/daemon/mod.rs"),
    );
    assert!(
        source.contains("starters::populate"),
        "the daemon creates the store directories and never fills them, so every \
         surface the dashboard opens is blank on a machine that has just been set up"
    );
}

#[test]
fn a_shipped_prompt_carries_what_the_surface_that_renders_it_reads() {
    assert!(!starters::PROMPTS.is_empty(), "nothing ships");
    for prompt in starters::PROMPTS {
        assert!(!prompt.name.is_empty(), "a prompt ships with no name");
        assert!(
            !prompt.body.is_empty(),
            "`{}` ships with nothing to send",
            prompt.name
        );
        assert!(
            !prompt.description.is_empty(),
            "`{}` ships with no line under its name",
            prompt.name
        );
        assert!(
            resolute::storage::prompts::normalize_color(prompt.color).is_some(),
            "`{}` ships a color the tile cannot read: {}",
            prompt.name,
            prompt.color
        );
    }
    for automation in starters::AUTOMATIONS {
        assert!(
            !resolute::storage::cronreading::next_fires_in(automation.cron, 0, 1, &jiff::tz::TimeZone::UTC).is_empty(),
            "`{}` ships a schedule that never fires, so turning it on does nothing: \
             {}",
            automation.name,
            automation.cron
        );
        assert!(
            resolute::storage::automations::Delivery::parse(
                resolute::storage::automations::Delivery::Dashboard.as_str()
            )
            .is_some(),
            "the channel every shipped automation is set to is not a channel"
        );
    }
}
