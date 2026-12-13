mod common;

use common::Fixture;
use resolute::storage::Layout;

fn kept_model(fixture: &Fixture) -> std::path::PathBuf {
    let add = fixture.cli(&["models", "add", "--backend", "llamacpp", "--id", "kept/model", "--license-class", "own", "--window", "32768", "--instruction-tier", "medium"]);
    assert!(add.ok, "control: a valid model could not be added: {}", add.all());
    Layout::at(fixture.home()).models().join("kept/model/manifest.toml")
}

#[test]
fn invalid_add_ids_never_write_the_models_root_or_alias_another_model() {
    for id in [".", "a/.", "a//b", "./x", "a/../b", "a/"] {
        let fixture = Fixture::new("model-add-segment-refusal");
        let kept = kept_model(&fixture);
        let before = std::fs::read(&kept).unwrap();
        let add = fixture.cli(&["models", "add", "--backend", "llamacpp", "--id", id, "--license-class", "own", "--window", "32768", "--instruction-tier", "medium"]);
        assert!(!add.ok, "model add accepted the path-alias id {id}: {}", add.all());
        assert_eq!(std::fs::read(&kept).unwrap(), before, "invalid add changed another model");
        assert!(!Layout::at(fixture.home()).models().join("manifest.toml").exists(), "invalid add wrote a manifest in the models root");
    }
}

#[test]
fn invalid_remove_ids_never_remove_the_models_root_or_its_other_models() {
    for (id, alias) in [(".", ""), ("a/.", "a"), ("a//b", "a/b"), ("./x", "x"), ("a/../b", "b"), ("a/", "a")] {
        let fixture = Fixture::new("model-remove-segment-refusal");
        let kept = kept_model(&fixture);
        let before = std::fs::read(&kept).unwrap();
        let root = Layout::at(fixture.home()).models();
        let destination = root.join(alias);
        std::fs::create_dir_all(&destination).unwrap();
        std::fs::write(destination.join("manifest.toml"), "alias target marker").unwrap();
        let removed = fixture.cli(&["models", "remove", id]);
        assert!(!removed.ok, "model remove accepted the path-alias id {id}: {}", removed.all());
        assert!(root.is_dir(), "model remove deleted the models root");
        assert!(kept.is_file(), "invalid remove {id} deleted another model");
        assert_eq!(std::fs::read(&kept).unwrap(), before, "invalid remove deleted or changed another model");
        assert_eq!(std::fs::read_to_string(destination.join("manifest.toml")).unwrap(), "alias target marker", "invalid remove deleted its normalized alias target");
    }
}

#[test]
fn ordinary_and_dot_prefixed_models_that_the_list_reads_keep_working() {
    for id in ["vendor/model.v1", ".visible", "vendor/.visible"] {
        let fixture = Fixture::new("model-valid-segments");
        let kept = kept_model(&fixture);
        let before = std::fs::read(&kept).unwrap();
        let add = fixture.cli(&["models", "add", "--backend", "llamacpp", "--id", id, "--license-class", "own", "--window", "32768", "--instruction-tier", "medium"]);
        assert!(add.ok, "a valid model id was refused: {}", add.all());
        let (models, _) = resolute::gateway::store::scan(&Layout::at(fixture.home()).models());
        assert!(models.iter().any(|model| model.manifest.id == id), "the list could not find the accepted model {id}");
        let removed = fixture.cli(&["models", "remove", id]);
        assert!(removed.ok, "a valid model could not be removed: {}", removed.all());
        assert_eq!(std::fs::read(&kept).unwrap(), before, "removing one valid model changed another");
    }
}
