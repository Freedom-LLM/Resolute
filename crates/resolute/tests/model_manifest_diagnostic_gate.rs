use resolute::{cli::models, gateway::store, storage::Layout};

#[test]
fn show_names_the_invalid_required_field() {
    let mut hidden = Vec::new();
    for (field, old, new) in [
        ("window", "window = 32768", "window = \"not a count\""),
        ("backend", "backend = \"llama_cpp\"", "backend = 17"),
    ] {
        let home = resolute::storage::scratch::root().join(format!("model-diagnostic-{}-{field}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let layout = Layout::at(home);
        models::run(&layout, None, &[
            "add", "--backend", "llamacpp", "--id", "kept/model", "--name", "Fixture",
            "--window", "32768", "--license-class", "own",
        ]).unwrap();
        let path = layout.models().join("kept/model/manifest.toml");
        let before = std::fs::read_to_string(&path).unwrap();
        assert!(before.contains(old));
        let broken = before.replace(old, new);
        std::fs::write(&path, &broken).unwrap();
        let (found, errors) = store::scan(&layout.models());
        assert!(found.is_empty());
        assert!(errors.iter().any(|error| error.contains(field)), "{errors:?}");
        let result = models::run(&layout, None, &["show", "kept/model"]).unwrap_err();
        eprintln!("{field}: parser={errors:?}; show={result}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        if !result.to_string().contains(field) || !result.to_string().contains(&path.parent().unwrap().display().to_string()) {
            hidden.push(field);
        }
        std::fs::remove_dir_all(layout.root()).unwrap();
    }
    assert!(hidden.is_empty(), "show hides invalid required fields: {hidden:?}");
}
