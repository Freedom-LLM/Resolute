use resolute::storage::Layout;

#[test]
fn configured_thresholds_are_shown() {
    let home = resolute::storage::scratch::root().join(format!("model-show-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let layout = Layout::at(&home);
    resolute::cli::models::run(&layout, None, &[
        "add", "--backend", "llamacpp", "--id", "kept/model", "--license-class", "own",
        "--window", "32768", "--instruction-tier", "medium",
    ]).unwrap();
    let path = layout.models().join("kept/model/manifest.toml");
    let source = std::fs::read_to_string(&path).unwrap().replace(
        "window = 32768",
        "window = 32768\npruning_threshold = 0.5\ncompaction_threshold = 0.8",
    );
    std::fs::write(&path, &source).unwrap();
    let (entries, errors) = resolute::gateway::store::scan(&layout.models());
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(entries[0].manifest.pruning_threshold, Some(0.5));
    assert_eq!(entries[0].manifest.compaction_threshold, Some(0.8));
    let output = resolute::cli::models::run(&layout, None, &["show", "kept/model"]).unwrap();
    eprintln!("configured thresholds shown:\n{output}");
    assert_eq!(std::fs::read_to_string(path).unwrap(), source);
    std::fs::remove_dir_all(layout.root()).unwrap();
    assert!(output.contains("pruning_threshold = 0.5") && output.contains("compaction_threshold = 0.8"));
}
