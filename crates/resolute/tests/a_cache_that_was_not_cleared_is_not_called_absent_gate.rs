mod common;

use common::Fixture;

fn cache_of(fixture: &Fixture) -> std::path::PathBuf {
    let layout = resolute::storage::Layout::at(fixture.home());
    let project = std::fs::canonicalize(fixture.project()).expect("the project directory");
    resolute::sandbox::classifier::Cache::path(&layout, &project)
}

#[test]
fn gate_a_cache_that_could_not_be_removed_is_not_reported_as_absent() {
    let fixture = Fixture::new("cache-not-cleared");
    let cache = cache_of(&fixture);
    std::fs::create_dir_all(cache.join("held")).expect("a cache entry that cannot be unlinked");

    let run = fixture.cli(&["cache", "clear"]);
    let said = run.all();
    println!("{said}");

    assert!(cache.exists(), "the stimulus did not hold: {said}");
    assert!(
        !said.contains("Nothing to clear"),
        "a cache still at {} was reported as not there: {said}",
        cache.display()
    );
    assert!(!said.contains("Cleared"), "a cache still on disk was called cleared: {said}");
    assert!(!run.ok, "a clear that removed nothing exited as a success: {said}");
    assert!(
        said.contains(&cache.display().to_string()),
        "the refusal does not name the file it could not remove: {said}"
    );
}

#[test]
fn control_a_cache_that_is_removed_is_called_cleared_and_none_is_called_absent() {
    let fixture = Fixture::new("cache-cleared");
    let cache = cache_of(&fixture);
    std::fs::create_dir_all(cache.parent().expect("the cache directory")).unwrap();
    std::fs::write(&cache, "{\"entries\":[]}").unwrap();

    let cleared = fixture.cli(&["cache", "clear"]);
    println!("{}", cleared.all());
    assert!(cleared.ok, "{}", cleared.all());
    assert!(cleared.all().contains("Cleared"), "{}", cleared.all());
    assert!(!cache.exists(), "the cache is still there after it was called cleared");

    let again = fixture.cli(&["cache", "clear"]);
    println!("{}", again.all());
    assert!(again.ok, "{}", again.all());
    assert!(again.all().contains("Nothing to clear"), "{}", again.all());
}

#[test]
fn a_cache_is_cleared_from_a_folder_inside_the_project_as_a_session_there_keys_it() {
    let fixture = Fixture::new("cache-from-a-subfolder");
    std::fs::create_dir_all(fixture.project().join(".resolute")).unwrap();
    fixture.made_a_project(&fixture.project());
    let inside = fixture.project().join("src").join("deep");
    std::fs::create_dir_all(&inside).unwrap();
    let cache = cache_of(&fixture);
    std::fs::create_dir_all(cache.parent().expect("the cache directory")).unwrap();
    std::fs::write(&cache, "{\"entries\":[]}").unwrap();

    let run = std::process::Command::new(common::BIN)
        .args(["cache", "clear"])
        .current_dir(&inside)
        .env("RESOLUTE_HOME", fixture.home())
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("the binary runs");
    let said = format!("{}{}", String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
    assert!(run.status.success(), "{said}");
    assert!(
        !cache.exists() && said.contains("Cleared"),
        "`cache clear` from {} left the project's cache at {} and said: {said}",
        inside.display(),
        cache.display()
    );
}
