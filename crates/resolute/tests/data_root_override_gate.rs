#[path = "common/source.rs"]
mod source;
#[path = "common/enforcement.rs"]
mod enforcement;

use std::path::{Path, PathBuf};

fn scratch(tag: &str) -> PathBuf {
    let dir = resolute::storage::scratch::root().join(format!(
        "resolute-dataroot-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_system_layer_data_root_is_read_from_a_real_file() {
    let dir = scratch("read");

    assert_eq!(
        resolute::config::load::system_data_root_in(&dir),
        Ok(None),
        "a missing system config produced an override"
    );

    std::fs::write(
        dir.join("config.toml"),
        "default_mode = \"deep-reasoning\"\n",
    )
    .unwrap();
    assert_eq!(
        resolute::config::load::system_data_root_in(&dir),
        Ok(None),
        "a system config without `data_root` produced an override"
    );

    std::fs::write(
        dir.join("config.toml"),
        "data_root = \"/srv/resolute-data\"\ndefault_mode = \"deep-reasoning\"\n",
    )
    .unwrap();
    assert_eq!(
        resolute::config::load::system_data_root_in(&dir),
        Ok(Some(PathBuf::from("/srv/resolute-data"))),
        "`data_root` was not read out of the system layer"
    );

    std::fs::write(dir.join("config.toml"), "this is not toml [[[\n").unwrap();
    let unparsed = resolute::config::load::system_data_root_in(&dir);
    assert!(
        unparsed.as_ref().is_err_and(|why| why.contains("config.toml")),
        "an unparseable system config must yield no override and say which file, not a panic and not an absent file: {unparsed:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_system_config_that_cannot_be_read_is_not_taken_for_an_absent_one() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("unreadable");
    let path = dir.join("config.toml");
    std::fs::write(&path, "data_root = \"/srv/resolute-data\"\n").unwrap();
    assert_eq!(
        resolute::config::load::system_data_root_in(&dir),
        Ok(Some(PathBuf::from("/srv/resolute-data"))),
        "the control failed"
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    let readable_anyway = std::fs::read_to_string(&path).is_ok();
    let unread = resolute::config::load::system_data_root_in(&dir);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    if readable_anyway {
        enforcement::stood_down(
            "a system config this account may not read",
            Some("this account read a mode-000 file, so it bypasses file permissions"),
            "a run as an ordinary account",
        );
        return;
    }
    assert!(
        unread.as_ref().is_err_and(|why| why.contains(&path.display().to_string())),
        "a system config that exists and could not be read answered as if there were none: {unread:?}"
    );
}

#[test]
fn the_precedence_is_env_then_data_root_then_home() {
    let env = Path::new("/env/home");
    let data = Path::new("/data/root");
    let home = Path::new("/user");

    assert_eq!(
        resolute::storage::Layout::resolve(Some(env), Some(data), Some(home)).root(),
        env,
        "RESOLUTE_HOME must win outright"
    );
    assert_eq!(
        resolute::storage::Layout::resolve(None, Some(data), Some(home)).root(),
        data,
        "`data_root` must beat the home directory"
    );
    assert_eq!(
        resolute::storage::Layout::resolve(None, None, Some(home)).root(),
        Path::new("/user/.resolute"),
        "the home directory is the last step"
    );
}

#[test]
fn neither_resolver_of_the_home_root_is_written_without_the_system_data_root() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let main = std::fs::read_to_string(src.join("main.rs")).expect("main.rs");
    let load = std::fs::read_to_string(src.join("config/load.rs")).expect("config/load.rs");

    let shipping = |text: &str| source::strip_test_blocks(text);

    let main = shipping(&main);
    let load = shipping(&load);

    let home_root = main
        .split_once("fn home_root()")
        .expect("`home_root` is gone, so this gate is reading nothing")
        .1;
    let home_root = &home_root[..home_root.find("\n}\n").unwrap_or(home_root.len())];
    assert!(
        home_root.contains("Layout::try_of_this_operator()"),
        "`home_root()` no longer asks the one resolver the library shares, so it can \
         answer differently from it:\n{home_root}"
    );
    let storage = shipping(&std::fs::read_to_string(src.join("storage/mod.rs")).expect("storage/mod.rs"));
    let delegate = storage
        .split_once("pub fn of_this_operator()")
        .expect("`Layout::of_this_operator` is gone, so this gate is reading nothing")
        .1;
    let delegate = &delegate[..delegate.find("\n    }\n").unwrap_or(delegate.len())];
    assert!(
        delegate.contains("Self::try_of_this_operator()"),
        "`Layout::of_this_operator()` no longer answers through `try_of_this_operator`, so the two can \
         disagree:\n{delegate}"
    );
    let resolver = storage
        .split_once("pub fn try_of_this_operator()")
        .expect("`Layout::try_of_this_operator` is gone, so this gate is reading nothing")
        .1;
    let resolver = &resolver[..resolver.find("\n    }\n").unwrap_or(resolver.len())];
    assert!(
        resolver.contains("system_data_root"),
        "`Layout::try_of_this_operator()` does not consult `data_root`, so the override is \
         inert:\n{resolver}"
    );

    let discover = load
        .split_once("pub fn try_discover(")
        .expect("`Paths::try_discover` is gone")
        .1;
    let discover = &discover[..discover.find("\n    }\n").unwrap_or(discover.len())];
    assert!(
        discover.contains("system_data_root"),
        "`Paths::try_discover` does not consult `data_root`, so the user layer is \
         looked for under the unoverridden root:\n{discover}"
    );

    let unrelated = load
        .split_once("pub fn dir(")
        .expect("`Paths::dir` is gone")
        .1;
    let unrelated = &unrelated[..unrelated.find("\n    }\n").unwrap_or(unrelated.len())];
    assert!(
        !unrelated.contains("system_data_root"),
        "the scanner sees the name in a function that does not use it, so it is \
         matching the whole file"
    );
}
