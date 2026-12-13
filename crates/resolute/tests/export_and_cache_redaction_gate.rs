mod common;

use common::{FakeProvider, Fixture, Reply, reads};
use std::path::Path;
use std::process::Command;

const SECRET: &str = "coppermeadow-saffron-482061";

fn exercised(tag: &str) -> Fixture {
    let fixture = Fixture::new(tag);
    let provider = FakeProvider::start(vec![
        Reply::tool("Bash", &serde_json::json!({"command":format!("frobnicate --token '{SECRET}'")}).to_string()),
        Reply::text("read"),
        Reply::text("Finished."),
    ]);
    fixture.write_config(&format!(
        "[[grants]]\ntool = \"Bash\"\nscope = \"write:**\"\n[model]\nbackend = \"custom\"\nid = \"test/model\"\nbase_url = \"{}\"\napi_key = \"{SECRET}\"\n[secrets]\nservice_token = \"{SECRET}\"\n", provider.base_url()
    ));
    let output = fixture.cli(&["run", "Print the configured test value."]);
    println!("$ resolute run 'Print the configured test value.'\n{}\nexit {:?}", output.all(), output.code);
    assert!(output.ok && output.all().contains("Finished."), "{}", output.all());
    assert!(provider.requests().len() >= 2, "the tool loop did not complete");
    fixture
}

fn scan(root: &Path, base: &Path, leaks: &mut Vec<String>) {
    for entry in reads::absent_or_list(root) {
        let path = entry.path();
        if path.is_dir() { scan(&path, base, leaks); }
        else if path.is_file() {
            let data = reads::must_read_bytes(&path);
            let leaked = data.windows(SECRET.len()).any(|window| window == SECRET.as_bytes());
            let name = path.strip_prefix(base).expect("member under root").display().to_string();
            println!("MEMBER {name} bytes={} configured_secret={leaked}", data.len());
            if leaked {
                println!("RAW {name}: {}", String::from_utf8_lossy(&data));
                leaks.push(name);
            }
        }
    }
}

#[test]
fn a_tool_command_cannot_leave_a_configured_secret_in_any_export_member() {
    let fixture = exercised("ex");
    let target = fixture.root.join("export.tar.gz");
    let output = fixture.cli(&["export", target.to_str().expect("archive path")]);
    println!("$ resolute export {}\n{}\nexit {:?}", target.display(), output.all(), output.code);
    assert!(output.ok, "{}", output.all());
    let unpacked = fixture.root.join("received");
    std::fs::create_dir(&unpacked).expect("receiving directory");
    let output = Command::new("tar").args(["-xzf"]).arg(&target).arg("-C").arg(&unpacked).output().expect("independent tar reader");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(reads::must_read(&unpacked.join("config.toml")).contains("test/model"), "the credential-safe backup must still carry its model configuration");
    let mut leaks = Vec::new();
    scan(&unpacked, &unpacked, &mut leaks);
    assert!(leaks.is_empty(), "export carries configured credentials in: {}", leaks.join(", "));
}

#[test]
fn the_classifier_cache_does_not_store_tool_command_credentials() {
    let fixture = exercised("ca");
    let layout = resolute::storage::Layout::at(fixture.home());
    let path = resolute::sandbox::classifier::Cache::path(&layout, &fixture.project());
    let data = reads::must_read_bytes(&path);
    println!("CACHE {}\n{}", path.display(), String::from_utf8_lossy(&data));
    assert!(!data.windows(SECRET.len()).any(|window| window == SECRET.as_bytes()), "cache holds the configured secret");
    let mut loaded = resolute::sandbox::classifier::Cache::load(&layout, &fixture.project());
    assert!(loaded.get(&format!("frobnicate --token '{SECRET}'")).is_some(), "credential-safe persistence must preserve the cache lookup");
}

#[test]
fn a_corrupt_cache_holding_a_secret_is_cleared_when_it_is_loaded() {
    let fixture = Fixture::new("cm");
    let layout = resolute::storage::Layout::at(fixture.home());
    let path = resolute::sandbox::classifier::Cache::path(&layout, &fixture.project());
    std::fs::create_dir_all(path.parent().expect("cache parent")).expect("cache directory");
    let command = format!("printf '%s' '{SECRET}'");
    let mut kept = resolute::sandbox::classifier::Cache::new();
    kept.insert(&command, resolute::sandbox::classifier::Verdict::Classified {
        class: resolute::sandbox::classifier::Class::Write,
        layer: resolute::sandbox::classifier::Layer::Model,
    });
    kept.save(&layout, &fixture.project());
    let mut restored = resolute::sandbox::classifier::Cache::load(&layout, &fixture.project());
    assert!(restored.get(&command).is_some(), "the control: a saved answer is not read back");
    assert!(restored.get("printf '%s' 'something-else'").is_none(), "different commands must not share a redacted cache key");
    std::fs::write(&path, format!("broken json {SECRET}")).expect("corrupt cache");
    let _ = resolute::sandbox::classifier::Cache::load(&layout, &fixture.project());
    assert!(!reads::must_read(&path).contains(SECRET), "a discarded corrupt cache still holds its old commands");
}

#[test]
fn checked_archives_check_substitutions_and_every_hardlink_name() {
    let fixture = Fixture::new("ac");
    let first = fixture.home().join("first.txt");
    std::fs::write(&first, "original").expect("archive member");
    std::fs::hard_link(&first, fixture.home().join("second.txt")).expect("hardlink member");
    let seen = std::cell::RefCell::new(Vec::new());
    let mut bytes = Vec::new();
    resolute::storage::archive::write_dir_checked(&fixture.home(), &mut bytes, &|_| true,
        &|path| (path == Path::new("first.txt")).then(|| b"replacement".to_vec()),
        &|path, data| { seen.borrow_mut().push((path.to_path_buf(), data.to_vec())); Ok(()) }
    ).expect("checked archive");
    assert!(seen.borrow().contains(&("first.txt".into(), b"replacement".to_vec())));
    assert!(seen.borrow().contains(&("second.txt".into(), b"original".to_vec())));
    let rejected = resolute::storage::archive::write_dir_checked(&fixture.home(), Vec::new(), &|_| true, &|_| None,
        &|path, _| if path == Path::new("second.txt") { Err(resolute::storage::archive::Error::Io("policy refusal".into())) } else { Ok(()) });
    assert!(rejected.is_err(), "hardlink names must not bypass policy");
}
