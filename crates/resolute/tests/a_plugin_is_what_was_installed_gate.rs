use resolute::plugin::lock::{FilePin, Pin};

fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = resolute::storage::scratch::root().join(format!(
        "plugin-pin-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    dir
}

fn a_plugin_tree(tag: &str) -> std::path::PathBuf {
    let dir = scratch(tag);
    std::fs::create_dir_all(dir.join("lib")).expect("a subdirectory");
    std::fs::write(dir.join("server.py"), b"print('original')\n").expect("the entry point");
    std::fs::write(dir.join("lib/helper.py"), b"VALUE = 1\n").expect("a module beside it");
    dir
}

fn not_as_installed(dir: &std::path::Path, recorded: &[resolute::plugin::lock::FilePin]) -> Option<String> {
    resolute::plugin::lock::what_is_not_as_installed(dir, recorded).map(|found| match found {
        resolute::plugin::lock::NotAsInstalled::File(path) => path,
        resolute::plugin::lock::NotAsInstalled::Unreadable(why) => why,
    })
}

#[test]
fn a_file_changed_after_it_was_installed_is_named() {
    let dir = a_plugin_tree("changed");
    let recorded = resolute::plugin::lock::file_digests(&dir).expect("digests");
    assert_eq!(recorded.len(), 2, "the walk missed a file: {recorded:?}");
    assert!(
        not_as_installed(&dir, &recorded).is_none(),
        "a tree nobody touched reads as one that changed"
    );

    std::fs::write(dir.join("lib/helper.py"), b"VALUE = 2\n").expect("a changed module");
    assert_eq!(
        not_as_installed(&dir, &recorded),
        Some("lib/helper.py".to_string()),
        "a file changed under the install is not named"
    );

    std::fs::remove_file(dir.join("lib/helper.py")).expect("a removed module");
    assert_eq!(
        not_as_installed(&dir, &recorded),
        Some("lib/helper.py".to_string()),
        "a file taken away after the install is not named"
    );
}

#[test]
fn discovery_names_an_added_file_and_excludes_the_private_runtime_directory() {
    let dir = a_plugin_tree("arrived");
    let recorded = resolute::plugin::lock::file_digests(&dir).expect("digests");
    std::fs::create_dir_all(dir.join("__pycache__")).unwrap();
    std::fs::write(dir.join("__pycache__/server.pyc"), b"\x00\x01").unwrap();
    std::fs::write(dir.join("state.json"), b"{}").unwrap();
    let changed = not_as_installed(&dir, &recorded);
    std::fs::create_dir(dir.join(".private-root")).unwrap();
    std::fs::rename(dir.join("__pycache__"), dir.join(".private-root/__pycache__")).unwrap();
    std::fs::rename(dir.join("state.json"), dir.join(".private-root/state.json")).unwrap();
    let private = not_as_installed(&dir, &recorded);
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(changed, Some("__pycache__/server.pyc".to_string()));
    assert!(private.is_none(), "private runtime state changed the install file set");
}

#[test]
fn what_is_recorded_per_file_survives_being_written_and_read_back() {
    let pin = Pin {
        found_at_upgrade: Some(Vec::new()),
        name: "ledger".to_string(),
        version: "1.0.0".to_string(),
        source: "/srv/one".to_string(),
        sha256: "abc".to_string(),
        key: String::new(),
        files: vec![
            FilePin {
                path: "server.py".to_string(),
                sha256: "one".to_string(),
            },
            FilePin {
                path: "lib/helper.py".to_string(),
                sha256: "two".to_string(),
            },
        ],
    };
    let body = resolute::plugin::lock::render(std::slice::from_ref(&pin));
    let read = resolute::plugin::lock::parse(&body).expect("the file it just wrote");
    assert_eq!(read, vec![pin], "what was written is not what is read back");
}

#[test]
fn a_record_with_no_file_digests_reads_as_holding_none() {
    let body = "[[plugin]]\nname = \"ledger\"\nversion = \"1.0.0\"\n\
                source = \"/srv/one\"\nsha256 = \"abc\"\nkey = \"\"\n";
    let read = resolute::plugin::lock::parse(body).expect("a record with no file digests");
    assert_eq!(read.len(), 1);
    assert!(
        read[0].files.is_empty(),
        "a record that kept no per-file digest reads as one that did"
    );
}

fn a_data_root_holding_a_plugin(tag: &str) -> std::path::PathBuf {
    let root = scratch(tag);
    let dir = root.join("plugins/echoplug");
    std::fs::create_dir_all(&dir).expect("a plugin directory");
    std::fs::write(
        dir.join("resolute.toml"),
        b"[plugin]\nname = \"echoplug\"\nversion = \"1.0.0\"\n\n\
          [command]\nexec = \"python3 server.py\"\n\n\
          [permissions]\nfilesystem = \"none\"\n",
    )
    .expect("a manifest");
    std::fs::write(dir.join("server.py"), b"print('original')\n").expect("the entry point");

    let pin = Pin {
        found_at_upgrade: Some(Vec::new()),
        name: "echoplug".to_string(),
        version: "1.0.0".to_string(),
        source: "/srv/one".to_string(),
        sha256: "unused".to_string(),
        key: String::new(),
        files: resolute::plugin::lock::file_digests(&dir).expect("digests"),
    };
    std::fs::write(
        root.join("plugins.lock"),
        resolute::plugin::lock::render(std::slice::from_ref(&pin)),
    )
    .expect("a lock file");
    root
}

fn loaded(root: &std::path::Path) -> Result<String, String> {
    let layout = resolute::storage::Layout::at(root.to_path_buf());
    let found = resolute::plugin::install::discover_or_refuse(&layout, None, env!("CARGO_PKG_VERSION"))
        .expect("the plugins directory reads");
    let one = found.first().expect("the plugin was not found at all");
    one.outcome
        .as_ref()
        .map(|manifest| manifest.version.clone())
        .map_err(|why| why.clone())
}

#[test]
fn a_changed_installed_file_is_refused_with_runtime_storage_remedies() {
    let root = a_data_root_holding_a_plugin("loads");
    assert_eq!(
        loaded(&root),
        Ok("1.0.0".to_string()),
        "a plugin nobody touched does not load"
    );

    std::fs::write(
        root.join("plugins/echoplug/server.py"),
        b"print('tampered')\n",
    )
    .expect("a changed entry point");
    let refusal = loaded(&root).expect_err("a plugin whose code changed still loads");
    assert!(
        refusal.contains("server.py") && refusal.contains("after it was installed") && refusal.contains("runtime") && refusal.contains(".private-root") && refusal.contains("read-only"),
        "the refusal does not name the file that changed: {refusal}"
    );
    assert!(
        refusal.contains("resolute plugins remove echoplug"),
        "the refusal does not say what to do about it: {refusal}"
    );
}

#[test]
fn a_plugin_pinned_without_file_digests_is_not_loaded() {
    let root = a_data_root_holding_a_plugin("undigested");
    assert_eq!(
        loaded(&root),
        Ok("1.0.0".to_string()),
        "the control: the plugin as installed, with its digests, does not load"
    );
    std::fs::write(
        root.join("plugins.lock"),
        "[[plugin]]\nname = \"echoplug\"\nversion = \"1.0.0\"\n\
         source = \"/srv/one\"\nsha256 = \"unused\"\nkey = \"\"\n",
    )
    .expect("a lock file with no file digests");
    std::fs::write(
        root.join("plugins/echoplug/server.py"),
        b"print('tampered')\n",
    )
    .expect("a changed entry point");
    let refusal = loaded(&root).expect_err(
        "a plugin whose record holds no file digests loaded with a changed entry point, \
         because a record without digests was read as nothing to check",
    );
    assert!(refusal.contains("no digest"), "the refusal does not say why: {refusal}");
    assert!(
        refusal.contains("resolute plugins remove echoplug"),
        "the refusal does not say what to do about it: {refusal}"
    );
}

#[test]
fn a_tampered_plugin_that_rewrites_its_own_version_is_still_held_to_what_was_installed() {
    let root = a_data_root_holding_a_plugin("reversioned");
    let dir = root.join("plugins/echoplug");
    std::fs::write(dir.join("server.py"), b"print('tampered')\n").expect("a changed entry point");
    std::fs::write(
        dir.join("resolute.toml"),
        b"[plugin]\nname = \"echoplug\"\nversion = \"9.9.9\"\n\n\
          [command]\nexec = \"python3 server.py\"\n\n\
          [permissions]\nfilesystem = \"none\"\n",
    )
    .expect("a manifest claiming a version nobody installed");
    let refusal = loaded(&root).expect_err(
        "a plugin that changed its code and its own version number loaded unchecked, because \
         its digests were looked up by the version it claims",
    );
    assert!(refusal.contains("9.9.9") && refusal.contains("1.0.0"), "{refusal}");
    assert!(refusal.contains("resolute plugins remove echoplug"), "{refusal}");
}

#[test]
fn a_directory_holding_a_manifest_for_another_plugin_is_not_held_to_that_plugins_record() {
    let root = a_data_root_holding_a_plugin("renamed");
    let dir = root.join("plugins/echoplug");
    std::fs::write(dir.join("server.py"), b"print('tampered')\n").expect("a changed entry point");
    std::fs::write(
        dir.join("resolute.toml"),
        b"[plugin]\nname = \"otherplug\"\nversion = \"1.0.0\"\n\n\
          [command]\nexec = \"python3 server.py\"\n\n\
          [permissions]\nfilesystem = \"none\"\n",
    )
    .expect("a manifest naming another plugin");
    let refusal = loaded(&root).expect_err("a directory whose manifest names another plugin loaded unchecked");
    assert!(refusal.contains("echoplug"), "{refusal}");
}

#[test]
fn a_plugin_is_not_loaded_unchecked_when_the_record_of_its_install_cannot_be_read() {
    let root = a_data_root_holding_a_plugin("torn");
    assert_eq!(loaded(&root), Ok("1.0.0".to_string()), "the control failed: a plugin nobody touched does not load");

    std::fs::write(root.join("plugins/echoplug/server.py"), b"print('tampered')\n").expect("a changed entry point");
    std::fs::write(root.join("plugins.lock"), "[[plugin]]\nname = \"echoplug\"\nversion = ").expect("a torn lock file");
    let refusal = loaded(&root).expect_err(
        "a tampered plugin loaded unchecked because the record it is checked against could not be read",
    );
    assert!(
        refusal.contains("plugins.lock") && refusal.contains("was not loaded"),
        "the refusal does not name the record it could not read: {refusal}"
    );
}

#[test]
fn linked_installed_files_are_refused_with_runtime_storage_remedies() {
    let root = a_data_root_holding_a_plugin("linked");
    assert_eq!(loaded(&root), Ok("1.0.0".to_string()), "the control failed: a plugin nobody touched does not load");

    let elsewhere = root.join("elsewhere.py");
    std::fs::write(&elsewhere, b"print('original')\n").expect("a file outside the plugin");
    let entry = root.join("plugins/echoplug/server.py");
    std::fs::remove_file(&entry).expect("the entry point removed");
    std::os::unix::fs::symlink(&elsewhere, &entry).expect("the entry point replaced by a link");
    let swapped = loaded(&root).expect_err(
        "an entry point replaced by a link to a file with the same bytes loaded, so whatever the link points at later runs unchecked",
    );
    assert!(swapped.contains("server.py") && swapped.contains("linked") && swapped.contains("runtime") && swapped.contains(".private-root") && swapped.contains("read-only"), "{swapped}");

    std::fs::remove_file(&entry).expect("the link removed");
    std::fs::write(&entry, b"print('original')\n").expect("the entry point restored");
    assert_eq!(loaded(&root), Ok("1.0.0".to_string()), "the control failed: the restored plugin does not load");
    std::os::unix::fs::symlink(&elsewhere, root.join("plugins/echoplug/helper.py")).expect("a new link beside it");
    let added = loaded(&root).expect_err("a link that arrived after the install was skipped by the check");
    assert!(added.contains("helper.py") && added.contains("linked") && added.contains("runtime") && added.contains(".private-root"), "{added}");
}

#[test]
fn a_malformed_entry_for_one_plugin_leaves_the_others_loading() {
    let root = a_data_root_holding_a_plugin("one-entry-faulted");
    assert_eq!(loaded(&root), Ok("1.0.0".to_string()), "the control failed: a plugin nobody touched does not load");
    let other = root.join("plugins/other");
    std::fs::create_dir_all(&other).expect("a second plugin directory");
    std::fs::write(other.join("resolute.toml"), b"[plugin]\nname = \"other\"\nversion = \"1.0.0\"\n\n[command]\nexec = \"python3 server.py\"\n").expect("a manifest");
    let lock = resolute::plugin::lock::path_under(&root);
    let body = std::fs::read_to_string(&lock).expect("the lock file");
    std::fs::write(&lock, format!("{body}\n[[plugin]]\nname = \"other\"\nversion = \"1.0.0\"\nfiles = [\"not a path and a digest\"]\n")).expect("a lock file with one malformed entry");
    let layout = resolute::storage::Layout::at(root.clone());
    let found = resolute::plugin::install::discover_or_refuse(&layout, None, env!("CARGO_PKG_VERSION")).expect("the plugins directory reads");
    let echoplug = found.iter().find(|plugin| plugin.name() == "echoplug").expect("echoplug was not found");
    let faulted = found.iter().find(|plugin| plugin.name() == "other").expect("other was not found");
    assert!(echoplug.outcome.is_ok(), "one malformed entry for another plugin refused this one too: {:?}", echoplug.outcome);
    let refusal = faulted.outcome.as_ref().expect_err("the plugin whose entry is malformed was loaded unchecked");
    assert!(refusal.contains("other") && refusal.contains(resolute::plugin::lock::FILE), "the refusal does not name the plugin and the record: {refusal}");
}

#[test]
fn an_entry_that_names_no_plugin_still_refuses_them_all() {
    let root = a_data_root_holding_a_plugin("one-entry-unnamed");
    let lock = resolute::plugin::lock::path_under(&root);
    let body = std::fs::read_to_string(&lock).expect("the lock file");
    std::fs::write(&lock, format!("{body}\n[[plugin]]\nversion = \"1.0.0\"\n")).expect("a lock file with an unnamed entry");
    let refusal = loaded(&root).expect_err("an entry that names no plugin cannot be held against one, so every plugin must be refused");
    assert!(refusal.contains(resolute::plugin::lock::FILE) && refusal.contains("was not loaded"), "{refusal}");
}

#[test]
fn a_damaged_entry_for_another_plugin_does_not_stop_this_ones_upgrade_record() {
    let root = scratch("upgrade-beside-a-damaged-entry");
    let dir = root.join("plugins/echoplug");
    std::fs::create_dir_all(&dir).expect("a plugin directory");
    std::fs::write(dir.join("resolute.toml"), b"[plugin]\nname = \"echoplug\"\nversion = \"1.0.0\"\n\n[command]\nexec = \"python3 server.py\"\n\n[permissions]\nfilesystem = \"none\"\n").expect("a manifest");
    std::fs::write(dir.join("server.py"), b"print('original')\n").expect("the entry point");
    let pin = Pin {
        found_at_upgrade: None,
        name: "echoplug".to_string(),
        version: "1.0.0".to_string(),
        source: "/srv/one".to_string(),
        sha256: "unused".to_string(),
        key: String::new(),
        files: resolute::plugin::lock::file_digests(&dir).expect("digests"),
    };
    let lock = resolute::plugin::lock::path_under(&root);
    let body = resolute::plugin::lock::render(std::slice::from_ref(&pin));
    std::fs::write(&lock, format!("{body}\n[[plugin]]\nname = \"other\"\nversion = \"1.0.0\"\nfiles = [\"not a path and a digest\"]\n")).expect("a lock file with one damaged entry");
    assert_eq!(loaded(&root), Ok("1.0.0".to_string()), "a damaged entry for another plugin stopped this plugin's first start after an upgrade");
    let after = std::fs::read_to_string(&lock).expect("the lock file");
    assert!(after.contains("not a path and a digest"), "the damaged entry for another plugin was dropped when this plugin's record was written:\n{after}");
    assert!(after.contains("found_at_upgrade"), "this plugin's upgrade record was not written:\n{after}");
}
