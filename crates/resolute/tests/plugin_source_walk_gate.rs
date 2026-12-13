#[path = "common/reads.rs"]
mod reads;

use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_resolute");

struct Rig {
    root: PathBuf,
}

impl Rig {
    fn new(tag: &str) -> Rig {
        let root = resolute::storage::scratch::root().join(format!(
            "resolute-plugin-walk-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let rig = Rig { root };
        std::fs::create_dir_all(rig.home()).unwrap();
        std::fs::create_dir_all(rig.work()).unwrap();
        rig
    }

    fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    fn place(&self, name: &str) -> PathBuf {
        let dir = self.root.join("places").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sources(&self, entries: &[String]) {
        let dir = self.home();
        std::fs::create_dir_all(&dir).unwrap();
        let written: Vec<String> = entries.iter().map(|e| format!("\"{e}\"")).collect();
        std::fs::write(
            dir.join("config.toml"),
            format!("[plugins]\nsources = [{}]\n", written.join(", ")),
        )
        .unwrap();
    }

    fn raw_config(&self, body: &str) {
        let dir = self.home();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), body).unwrap();
    }

    fn cli(&self, args: &[&str]) -> (i32, String) {
        let out = Command::new(BIN)
            .args(args)
            .current_dir(self.work())
            .env("HOME", self.home())
            .env("RESOLUTE_HOME", self.home())
            .output()
            .expect("the binary did not run");
        let mut all = String::from_utf8_lossy(&out.stdout).into_owned();
        all.push_str(&String::from_utf8_lossy(&out.stderr));
        (out.status.code().unwrap_or(-1), all)
    }
}

fn package(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[plugin]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             description = \"A ledger\"\ncreated_by = \"example\"\n\n\
             [command]\nexec = \"python3 server.py\"\n\n\
             [permissions]\nfilesystem = \"none\"\nnetwork = \"none\"\n"
        ),
    )
    .unwrap();
}

#[test]
fn a_config_that_does_not_load_is_reported_as_a_config_error() {
    let rig = Rig::new("badconfig");
    rig.raw_config("[plugins]\nsources = \"/srv/plugins\"\n");
    let (code, out) = rig.cli(&["plugins", "install", "ledger", "--unconfined"]);
    assert_eq!(code, 3, "a config that does not load must exit 3: {out}");
    assert!(
        out.contains("sources"),
        "the operator is not told which key is wrong: {out}"
    );
}

#[test]
fn a_place_holding_the_name_but_no_package_does_not_stop_the_walk() {
    let rig = Rig::new("walkon");
    let broken = rig.place("broken");
    let good = rig.place("good");
    std::fs::create_dir_all(broken.join("ledger")).unwrap();
    package(&good.join("ledger"), "ledger");
    rig.sources(&[broken.display().to_string(), good.display().to_string()]);

    let (code, out) = rig.cli(&["plugins", "install", "ledger", "--unconfined"]);
    assert_eq!(code, 0, "the second place was never tried: {out}");
    assert!(
        out.contains(&good.join("ledger").display().to_string()),
        "the output does not say which place was taken: {out}"
    );
    assert!(
        rig.home().join("plugins").join("ledger").is_dir(),
        "nothing was installed: {out}"
    );
}

#[test]
fn every_place_holding_the_name_is_named_when_none_of_them_is_a_package() {
    let rig = Rig::new("nonepackage");
    let first = rig.place("first");
    let second = rig.place("second");
    std::fs::create_dir_all(first.join("ledger")).unwrap();
    std::fs::create_dir_all(second.join("ledger")).unwrap();
    rig.sources(&[first.display().to_string(), second.display().to_string()]);

    let (code, out) = rig.cli(&["plugins", "install", "ledger", "--unconfined"]);
    assert_ne!(
        code, 0,
        "a name that is nowhere installable succeeded: {out}"
    );
    for place in [&first, &second] {
        assert!(
            out.contains(&place.join("ledger").display().to_string()),
            "{} was searched and is not named: {out}",
            place.display()
        );
    }
}

#[test]
fn a_name_that_is_nowhere_exits_the_same_way_whatever_the_places_are() {
    let rig = Rig::new("notfound");
    let only = rig.place("only");
    rig.sources(&[only.display().to_string()]);
    let (local, local_out) = rig.cli(&["plugins", "install", "ledger", "--unconfined"]);

    let rig2 = Rig::new("notfoundmixed");
    let only2 = rig2.place("only");
    rig2.sources(&[
        only2.display().to_string(),
        "https://example.test/plugins".to_string(),
    ]);
    let (mixed, mixed_out) = rig2.cli(&["plugins", "install", "ledger", "--unconfined"]);

    assert_eq!(
        local, 5,
        "a name that is in none of the places must exit 5: {local_out}"
    );
    assert_eq!(
        mixed, local,
        "the code for a name that is nowhere changed because an address was \
         configured: {mixed_out}"
    );
    assert!(
        mixed_out.contains(&only2.display().to_string()),
        "the place that was searched is not named: {mixed_out}"
    );
}

#[test]
fn an_address_under_the_places_key_is_named_back_as_an_address() {
    let rig = Rig::new("addressplace");
    rig.sources(&["https://example.test/plugins".to_string()]);
    let (_, out) = rig.cli(&["plugins", "list"]);
    assert!(
        out.contains("https://example.test/plugins"),
        "the entry that cannot be used is not named: {out}"
    );
    assert!(
        out.contains("an address"),
        "an address is reported with the wrong reason: {out}"
    );
}

#[test]
fn a_directory_in_the_working_directory_that_is_not_a_package_does_not_end_the_search() {
    let rig = Rig::new("cwdnotpackage");
    let place = rig.place("configured");
    package(&place.join("ledger"), "ledger");
    std::fs::create_dir_all(rig.work().join("ledger")).unwrap();
    rig.sources(&[place.display().to_string()]);

    let (code, out) = rig.cli(&["plugins", "install", "ledger", "--unconfined"]);
    assert_eq!(
        code, 0,
        "a directory in the working directory carrying the name ended the search: {out}"
    );
    assert!(
        out.contains(&place.join("ledger").display().to_string()),
        "the configured place was never named: {out}"
    );
    assert!(
        rig.home().join("plugins").join("ledger").is_dir(),
        "nothing was installed: {out}"
    );
}

#[test]
fn a_bare_name_that_is_nowhere_with_no_places_set_says_where_to_set_them() {
    let rig = Rig::new("noplaces");
    let (code, out) = rig.cli(&["plugins", "install", "ledger", "--unconfined"]);
    assert_eq!(code, 5, "a name that is nowhere must exit 5: {out}");
    assert!(
        out.contains("plugins.sources"),
        "the operator is not told where to set the places to look: {out}"
    );
}

#[test]
fn a_bare_name_taken_from_the_working_directory_says_so() {
    let rig = Rig::new("cwdwins");
    let place = rig.place("configured");
    package(&place.join("ledger"), "ledger");
    package(&rig.work().join("ledger"), "ledger");
    rig.sources(&[place.display().to_string()]);

    let (code, out) = rig.cli(&["plugins", "install", "ledger", "--unconfined"]);
    assert_eq!(code, 0, "the install failed: {out}");
    assert!(
        out.contains("working directory"),
        "a local copy outranked the configured places in silence: {out}"
    );
    assert!(
        out.contains(&rig.work().join("ledger").display().to_string()),
        "the directory that was taken is not named: {out}"
    );
}

#[test]
fn a_real_install_writes_the_record_and_removing_the_plugin_forgets_it() {
    let rig = Rig::new("record");
    let place = rig.place("shelf");
    package(&place.join("ledger"), "ledger");
    rig.sources(&[place.display().to_string()]);

    let (code, out) = rig.cli(&["plugins", "install", "ledger", "--unconfined"]);
    assert_eq!(code, 0, "the install failed: {out}");

    let ledger = rig.home().join("plugins.lock");
    let written = std::fs::read_to_string(&ledger)
        .unwrap_or_else(|err| panic!("nothing was recorded at {}: {err}", ledger.display()));
    assert!(written.contains("name = \"ledger\""), "{written}");
    assert!(written.contains("version = \"1.0.0\""), "{written}");
    assert!(
        written.contains(&place.join("ledger").display().to_string()),
        "the record does not say where it came from: {written}"
    );
    let digest = written
        .lines()
        .find_map(|line| line.strip_prefix("sha256 = "))
        .unwrap_or_default()
        .trim_matches('"')
        .to_string();
    assert_eq!(digest.len(), 64, "no digest was recorded: {written}");

    let (code, out) = rig.cli(&["plugins", "remove", "ledger"]);
    assert_eq!(code, 0, "the remove failed: {out}");
    assert!(
        ledger.is_file(),
        "removing a plugin deleted the record rather than clearing its row"
    );
    let after = resolute::plugin::lock::read(&ledger)
        .expect("the record must still be readable after a remove");
    assert!(
        after.is_empty(),
        "removing the plugin kept what it came from: {after:?}"
    );

    let (code, out) = rig.cli(&["plugins", "install", "ledger", "--unconfined"]);
    assert_eq!(code, 0, "installing again after a remove failed: {out}");
    let again = reads::absent_or_read(&ledger);
    assert!(again.contains(&digest), "the digest changed: {again}");
}

#[test]
fn a_record_left_by_a_plugin_that_is_gone_is_forgotten_by_name() {
    let rig = Rig::new("forget");
    let place = rig.place("shelf");
    package(&place.join("ledger"), "ledger");
    rig.sources(&[place.display().to_string()]);
    rig.cli(&["plugins", "install", "ledger", "--unconfined"]);
    std::fs::remove_dir_all(rig.home().join("plugins").join("ledger")).unwrap();

    let (code, out) = rig.cli(&["plugins", "remove", "ledger"]);
    assert_eq!(
        code, 0,
        "a record with no plugin could not be cleared: {out}"
    );
    assert!(
        out.contains("no longer recorded"),
        "the operator is not told the record was cleared: {out}"
    );
    let ledger = rig.home().join("plugins.lock");
    assert!(
        ledger.is_file(),
        "the record was deleted rather than cleared"
    );
    let after = resolute::plugin::lock::read(&ledger).expect("the record must still be readable");
    assert!(after.is_empty(), "{after:?}");

    let (code, out) = rig.cli(&["plugins", "remove", "ghost"]);
    assert_ne!(code, 0, "a name that is nowhere reported success: {out}");
}

#[test]
fn a_status_whose_configuration_does_not_load_says_so_and_is_not_a_success() {
    let rig = Rig::new("statusbadconfig");
    rig.raw_config("[plugins]\nsources = \"/srv/plugins\"\n");
    let (code, out) = rig.cli(&["plugins", "status"]);
    assert!(
        out.contains("could not be read") && out.contains("not checked"),
        "an unreadable configuration is passed over without a word: {out}"
    );
    assert!(
        out.contains("No plugins installed"),
        "the report is no longer printed: {out}"
    );
    assert_eq!(code, 1, "a status that could not check the sources exits as a success: {out}");
}

#[test]
fn a_status_with_a_source_that_is_not_a_directory_is_not_a_success() {
    let rig = Rig::new("statusnotadir");
    let file = rig.root.join("a-file");
    std::fs::write(&file, "not a directory").unwrap();
    rig.sources(&[file.display().to_string()]);
    let (code, out) = rig.cli(&["plugins", "status"]);
    assert!(
        out.contains(&file.display().to_string()) && out.contains("not a directory"),
        "the entry that cannot be used is not named: {out}"
    );
    assert!(
        out.contains("No plugins installed"),
        "the report is no longer printed: {out}"
    );
    assert_eq!(code, 1, "a status with an unusable source exits as a success: {out}");
}

#[test]
fn control_a_status_whose_sources_are_all_directories_is_a_success() {
    let rig = Rig::new("statusgood");
    let place = rig.place("good");
    rig.sources(&[place.display().to_string()]);
    let (code, out) = rig.cli(&["plugins", "status"]);
    assert!(!out.contains("are not used"), "a usable source was refused: {out}");
    assert_eq!(code, 0, "{out}");
}
