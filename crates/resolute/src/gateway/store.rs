use super::manifest::{self, Manifest};
use std::path::{Path, PathBuf};

const MAX_DEPTH: usize = 3;

#[derive(Clone)]
pub struct Entry {
    pub manifest: Manifest,
    pub dir: PathBuf,
}

pub fn could_not_be_read(models_root: &Path) -> Option<String> {
    crate::storage::listing::read_dir(models_root)
        .could_not_look()
        .map(|why| {
            crate::storage::listing::could_not_look_notice("The models on this machine", why)
        })
}

pub fn scan(models_root: &Path) -> (Vec<Entry>, Vec<String>) {
    let (found, problems, _) = scan_with_warnings(models_root);
    (found, problems)
}

fn scan_with_warnings(
    models_root: &Path,
) -> (Vec<Entry>, Vec<String>, Vec<manifest::ManifestWarning>) {
    let mut found = Vec::new();
    let mut problems = Vec::new();
    let mut warnings = Vec::new();
    walk(models_root, 0, &mut found, &mut problems, &mut warnings);
    found.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    (found, problems, warnings)
}

pub fn scan_checked(
    models_root: &Path,
    overrides: &crate::gateway::registry::Overrides,
    configured: Option<&crate::config::Config>,
) -> (Vec<Entry>, Vec<String>, Vec<manifest::ManifestWarning>) {
    let (found, mut problems, mut warnings) = scan_with_warnings(models_root);

    let adapters: Vec<&str> = crate::gateway::ALL_ADAPTERS
        .iter()
        .map(|a| a.as_str())
        .collect();
    let providers: Option<Vec<String>> = configured.map(configured_provider_keys);

    let mut notices: Vec<String> = Vec::new();
    let mut found: Vec<Entry> = found
        .into_iter()
        .filter(|entry| {
            let keys: Vec<&str> = match &providers {
                Some(keys) => keys.iter().map(String::as_str).collect(),
                None => vec![entry.manifest.config_key.as_str()],
            };
            match manifest::validate_references(&entry.manifest, &adapters, &keys) {
                Ok(()) => true,
                Err(err @ manifest::ManifestError::UnknownBackend { .. }) => {
                    problems.push(format!("{}: {err}", entry.dir.display()));
                    false
                }
                Err(err) => {
                    notices.push(err.to_string());
                    true
                }
            }
        })
        .collect();
    problems.extend(notices);

    for entry in &mut found {
        let Some(stated) = crate::gateway::registry::stated_license_class(&entry.manifest.id, overrides) else { continue };
        if let Some(warning) = manifest::reconcile_license_class(
            &mut entry.manifest,
            Some(stated.as_str()),
        ) {
            warnings.push(warning);
        }
    }
    (found, problems, warnings)
}

fn configured_provider_keys(cfg: &crate::config::Config) -> Vec<String> {
    let mut keys: Vec<String> = cfg
        .get("providers")
        .and_then(|entry| entry.node.as_table())
        .map(|table| table.keys().cloned().collect())
        .unwrap_or_default();
    keys.extend(
        crate::cli::providers::PROVIDERS
            .iter()
            .filter(|native| !native.base_url.is_empty())
            .map(|native| native.key.to_string()),
    );
    keys
}

fn walk(
    dir: &Path,
    depth: usize,
    found: &mut Vec<Entry>,
    problems: &mut Vec<String>,
    warnings: &mut Vec<manifest::ManifestWarning>,
) {
    if depth > MAX_DEPTH {
        if let Some(below) = a_manifest_below(dir, MAX_DEPTH) {
            problems.push(format!(
                "{}: a model id has at most {} segments and this manifest is deeper, so it is \
                 not listed. Move its directory up so its id has {} segments or fewer.",
                below.display(),
                MAX_DEPTH + 1,
                MAX_DEPTH + 1
            ));
        }
        return;
    }
    let listing = crate::storage::listing::read_dir(dir);
    if let Some(why) = listing.could_not_look() {
        problems.push(crate::storage::listing::could_not_look_notice(
            "The models on this machine",
            why,
        ));
        return;
    }

    for item in listing.read_entries() {
        let path = item.path();
        if path.is_dir() {
            let candidate = path.join("manifest.toml");
            if candidate.is_file() {
                match load(&candidate) {
                    Ok((manifest, said)) => {
                        warnings.extend(said);
                        found.push(Entry {
                            manifest,
                            dir: path.clone(),
                        })
                    }
                    Err(reason) => problems.push(reason),
                }
            }
            walk(&path, depth + 1, found, problems, warnings);
        }
    }
}

fn a_manifest_below(dir: &Path, levels: usize) -> Option<PathBuf> {
    let candidate = dir.join("manifest.toml");
    if candidate.is_file() {
        return Some(candidate);
    }
    if levels == 0 {
        return None;
    }
    crate::storage::listing::read_dir(dir)
        .read_entries()
        .iter()
        .map(|item| item.path())
        .filter(|path| path.is_dir())
        .find_map(|path| a_manifest_below(&path, levels - 1))
}

fn load(path: &Path) -> Result<(Manifest, Vec<manifest::ManifestWarning>), String> {
    let dir = path.parent().unwrap_or(path).display().to_string();
    let body = std::fs::read_to_string(path).map_err(|err| format!("{dir}: {err}"))?;
    manifest::parse(&dir, &body).map_err(|err| format!("{dir}: {err}"))
}

pub fn dir_for(models_root: &Path, id: &str) -> Result<PathBuf, String> {
    if id.is_empty() {
        return Err("a model id cannot be empty".to_string());
    }
    if id.starts_with('/') || id.contains("..") || id.contains('\\') {
        return Err(format!(
            "`{id}` is not a usable model id: it must be a relative path with no `..` segments"
        ));
    }
    if id.split('/').any(|part| part.is_empty() || matches!(part, "." | "..")) {
        return Err(format!(
            "`{id}` is not a usable model id: every segment must name a directory, with no empty, `.` or `..` segments. Choose a model name such as `vendor/model`."
        ));
    }
    let segments = id.split('/').count();
    if segments > MAX_DEPTH + 1 {
        return Err(format!(
            "`{id}` has {segments} segments, and a model id has at most {}: the model list \
             reads no deeper, so a manifest written there would never be found",
            MAX_DEPTH + 1
        ));
    }
    Ok(models_root.join(id))
}

pub fn write(models_root: &Path, manifest: &Manifest) -> Result<PathBuf, String> {
    let dir = dir_for(models_root, &manifest.id)?;
    std::fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    let path = dir.join("manifest.toml");
    crate::storage::atomic::write_replace(
        &path,
        render(manifest).as_bytes(),
        crate::storage::perms::Policy::configured_for_operator(),
        crate::storage::perms::Class::Data,
    ).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(path)
}

pub fn remove(models_root: &Path, id: &str) -> Result<PathBuf, String> {
    let dir = dir_for(models_root, id)?;
    if !dir.join("manifest.toml").is_file() {
        return Err(format!("no model `{id}` is configured"));
    }
    let beside = models_root.parent().unwrap_or(models_root);
    let removed = crate::storage::remove_whole(&dir, beside, "model", &dir.join(crate::skills::install::UPDATE_GUARD_FILE)).map_err(|refused| refused.said(id, &dir))?;
    match removed.left(id) {
        None => Ok(dir),
        Some(left) => Err(left),
    }
}

pub fn render(m: &Manifest) -> String {
    let mut out = String::new();
    out.push_str("# Written by `resolute models add`.\n\n[model]\n");
    push_str_field(&mut out, "id", &m.id);
    push_str_field(&mut out, "name", &m.name);
    if let Some(description) = &m.description {
        push_str_field(&mut out, "description", description);
    }
    push_str_field(&mut out, "backend", &m.backend);
    push_str_field(&mut out, "license_class", &m.license_class);
    if let Some(added_at) = &m.added_at {
        push_str_field(&mut out, "added_at", added_at);
    }
    if let Some(added_by) = &m.added_by {
        push_str_field(&mut out, "added_by", added_by.as_str());
    }

    out.push_str("\n[connection]\n");
    push_str_field(&mut out, "config_key", &m.config_key);

    out.push_str("\n[context]\n");
    out.push_str(&format!("window = {}\n", m.window));
    if let Some(bytes) = m.ingestion_stub_bytes {
        out.push_str(&format!("ingestion_stub_bytes = {bytes}\n"));
    }
    if let Some(threshold) = m.oversized_threshold {
        out.push_str(&format!("oversized_threshold = {threshold}\n"));
    }

    if let Some(threshold) = m.pruning_threshold {
        out.push_str(&format!("pruning_threshold = {threshold}\n"));
    }
    if let Some(threshold) = m.compaction_threshold {
        out.push_str(&format!("compaction_threshold = {threshold}\n"));
    }

    out.push_str("\n[capabilities]\n");
    push_str_field(&mut out, "instruction_tier", m.instruction_tier.as_str());
    if let Some(tool_calls) = m.tool_calls {
        out.push_str(&format!("tool_calls = {tool_calls}\n"));
    }
    if let Some(vision) = m.vision {
        out.push_str(&format!("vision = {vision}\n"));
    }

    let sampling = &m.sampling;
    if sampling.temperature.is_some() || sampling.max_tokens.is_some() || sampling.top_p.is_some() {
        out.push_str("\n[sampling]\n");
        if let Some(temperature) = sampling.temperature {
            out.push_str(&format!("temperature = {}\n", toml_edit::Value::from(temperature)));
        }
        if let Some(max_tokens) = sampling.max_tokens {
            out.push_str(&format!("max_tokens = {max_tokens}\n"));
        }
        if let Some(top_p) = sampling.top_p {
            out.push_str(&format!("top_p = {}\n", toml_edit::Value::from(top_p)));
        }
    }

    out.push_str("\n[fallback]\n");
    let chain = m
        .fallback
        .chain
        .iter()
        .map(|id| escape(id))
        .collect::<Vec<_>>()
        .join(", ");
    out.push_str(&format!("chain = [{chain}]\n"));
    out.push_str(&format!(
        "retry_before_fallback = {}\n",
        m.fallback.retry_before_fallback
    ));
    out.push_str(&format!("max_retries = {}\n", m.fallback.max_retries));
    out
}

fn push_str_field(out: &mut String, key: &str, value: &str) {
    out.push_str(&format!("{key} = {}\n", escape(value)));
}

fn escape(value: &str) -> String {
    toml_edit::Value::from(value).to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn model_data_follows_the_configured_data_mode() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("model-data-mode-{}-{:?}", std::process::id(), std::thread::current().id()));
        let cfg = crate::config::from_str_for_test("file_permissions = \"0640\"\n");
        let path = crate::cli::display_redaction::with_configuration(cfg, || super::write(&root, &sample("example")).unwrap());
        let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(mode, 0o640, "model manifest ignored file_permissions");
    }

    use super::*;
    use crate::gateway::manifest::{Fallback, InstructionTier, Sampling};

    fn sample(id: &str) -> Manifest {
        Manifest {
            id: id.to_string(),
            name: "Sample".to_string(),
            description: None,
            backend: "openai_compat".to_string(),
            license_class: "proprietary".to_string(),
            added_at: None,
            added_by: None,
            config_key: "openrouter".to_string(),
            sampling: Sampling {
                temperature: None,
                max_tokens: None,
                top_p: None,
            },
            window: 128_000,
            oversized_threshold: None,
            ingestion_stub_bytes: None,
            pruning_threshold: None,
            compaction_threshold: None,
            tool_calls: None,
            vision: None,
            instruction_tier: InstructionTier::High,
            fallback: Fallback::default(),
            unknown_fields: Vec::new(),
        }
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let dir = crate::storage::scratch::root()
            .join(format!("resolute-store-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_manifest_the_list_cannot_reach_is_refused_or_named_and_its_warnings_are_kept() {
        let root = tmpdir("depth");
        write(&root, &sample("a/b/c/d")).expect("the control failed: a four-segment id is refused");
        let refused = write(&root, &sample("a/b/c/d/e")).expect_err("a five-segment id was written where the list never reads");
        assert!(refused.contains("5 segments"), "{refused}");
        assert!(!root.join("a/b/c/d/e").exists(), "the refused manifest was written anyway");

        let deep = root.join("x/y/z/w/v");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("manifest.toml"), render(&sample("x/y/z/w/v"))).unwrap();
        let (found, problems, _) = scan_checked(&root, &crate::gateway::registry::Overrides::empty(), None);
        assert_eq!(found.iter().map(|e| e.manifest.id.as_str()).collect::<Vec<_>>(), vec!["a/b/c/d"]);
        assert!(
            problems.iter().any(|p| p.contains("x/y/z/w/v/manifest.toml") && p.contains("not listed")),
            "a manifest nested past the walk was dropped without a word: {problems:?}"
        );

        let odd = root.join("p/q");
        std::fs::create_dir_all(&odd).unwrap();
        std::fs::write(odd.join("manifest.toml"), format!("{}\nwobble = 1\n", render(&sample("p/q")))).unwrap();
        let (_, _, warnings) = scan_checked(&root, &crate::gateway::registry::Overrides::empty(), None);
        assert!(
            warnings.iter().any(|w| w.to_string().contains("wobble")),
            "an unknown key in a model manifest was ignored without a word: {:?}",
            warnings.iter().map(ToString::to_string).collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_stale_manifest_class_is_corrected_from_the_registry_and_said_out_loud() {
        let root = tmpdir("reconcile");
        let mut stale = sample("z-ai/glm-5.2");
        stale.license_class = "own".to_string();
        write(&root, &stale).unwrap();

        let (overrides, problems) = crate::gateway::registry::Overrides::parse(
            "[[model]]\nid = \"z-ai/glm-5.2\"\nlicense_class = \"restricted\"\n",
        );
        assert!(problems.is_empty(), "{problems:?}");

        let (found, _, warnings) = scan_checked(&root, &overrides, None);
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].manifest.license_class, "restricted",
            "the manifest's stale claim survived the registry"
        );
        assert_eq!(warnings.len(), 1, "the correction was made silently");
        let said = warnings[0].to_string();
        assert!(said.contains("z-ai/glm-5.2"), "{said}");
        assert!(said.contains("restricted"), "{said}");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn config_with(providers: &[&str]) -> crate::config::Config {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-storecfg-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("user")).unwrap();
        std::fs::create_dir_all(dir.join("project")).unwrap();
        let mut body = String::new();
        for key in providers {
            body.push_str(&format!(
                "[providers.{key}]\nbase_url = \"http://127.0.0.1:1\"\n\n"
            ));
        }
        std::fs::write(dir.join("user/config.toml"), body).unwrap();
        crate::config::load(&crate::config::load::Paths {
            system_dir: dir.join("system"),
            user_dir: dir.join("user"),
            project_dir: dir.join("project"),
        })
        .expect("test config")
    }

    #[test]
    fn a_model_naming_an_unconfigured_provider_still_loads_and_says_so() {
        let root = tmpdir("badprovider");
        let mut yours = sample("lan/model");
        yours.config_key = "lan-box".to_string();
        write(&root, &yours).unwrap();
        let cfg = config_with(&["anthropic"]);
        let (found, problems, _) = scan_checked(
            &root,
            &crate::gateway::registry::Overrides::empty(),
            Some(&cfg),
        );
        assert_eq!(found.len(), 1, "the model was dropped, not flagged");
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("lan-box"), "{}", problems[0]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_model_on_a_known_provider_with_no_table_of_its_own_is_not_called_unconfigured() {
        let root = tmpdir("nativeprovider");
        write(&root, &sample("z-ai/glm-5.2")).unwrap();
        let cfg = config_with(&["deepseek"]);
        let (found, problems, _) = scan_checked(
            &root,
            &crate::gateway::registry::Overrides::empty(),
            Some(&cfg),
        );
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found.len(), 1, "{problems:?}");
        assert!(
            problems.is_empty(),
            "a model on OpenRouter, which reaches OpenRouter's own address with no table of its own, was called unconfigured once another provider had a table: {problems:?}"
        );
    }

    #[test]
    fn control_a_model_whose_provider_is_configured_loads() {
        let root = tmpdir("goodprovider");
        write(&root, &sample("z-ai/glm-5.2")).unwrap();
        let cfg = config_with(&["openrouter"]);
        let (found, problems, _) = scan_checked(
            &root,
            &crate::gateway::registry::Overrides::empty(),
            Some(&cfg),
        );
        assert_eq!(found.len(), 1, "{problems:?}");
        assert!(problems.is_empty(), "{problems:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_model_naming_an_unknown_backend_does_not_load() {
        let root = tmpdir("badbackend");
        let mut wrong = sample("z-ai/glm-5.2");
        wrong.backend = "not_an_adapter".to_string();
        write(&root, &wrong).unwrap();
        let cfg = config_with(&["openrouter"]);
        let (found, problems, _) = scan_checked(
            &root,
            &crate::gateway::registry::Overrides::empty(),
            Some(&cfg),
        );
        assert!(found.is_empty());
        assert!(problems[0].contains("not_an_adapter"), "{}", problems[0]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn one_unloadable_manifest_disqualifies_its_own_model_and_nothing_else() {
        let root = tmpdir("onebad");
        let mut broken = sample("z-ai/glm-5.2");
        broken.backend = "not_an_adapter".to_string();
        write(&root, &broken).unwrap();
        let mut good = sample("anthropic/claude");
        good.config_key = "anthropic".to_string();
        good.backend = "anthropic".to_string();
        write(&root, &good).unwrap();
        let cfg = config_with(&["anthropic"]);
        let (found, problems, _) = scan_checked(
            &root,
            &crate::gateway::registry::Overrides::empty(),
            Some(&cfg),
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].manifest.id, "anthropic/claude");
        assert_eq!(problems.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn with_no_config_to_ask_the_provider_check_is_skipped_not_failed() {
        let root = tmpdir("noconfig");
        write(&root, &sample("z-ai/glm-5.2")).unwrap();
        let (found, problems, _) =
            scan_checked(&root, &crate::gateway::registry::Overrides::empty(), None);
        assert_eq!(found.len(), 1, "{problems:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn control_a_manifest_that_agrees_with_the_registry_is_not_warned_about() {
        let root = tmpdir("reconcile-agree");
        write(&root, &sample("z-ai/glm-5.2")).unwrap();
        let (overrides, _) = crate::gateway::registry::Overrides::parse(
            "[[model]]\nid = \"z-ai/glm-5.2\"\nlicense_class = \"proprietary\"\n",
        );
        let (found, _, warnings) = scan_checked(&root, &overrides, None);
        assert_eq!(found[0].manifest.license_class, "proprietary");
        assert!(warnings.is_empty(), "{warnings:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_model_the_list_does_not_name_keeps_the_class_it_was_added_with_and_says_nothing() {
        let root = tmpdir("reconcile-unlisted");
        let mut unlisted = sample("local/a-self-hosted-model");
        unlisted.license_class = "own".to_string();
        write(&root, &unlisted).unwrap();
        let mut listed = sample("z-ai/glm-5.2");
        listed.license_class = "own".to_string();
        write(&root, &listed).unwrap();

        let (overrides, problems) = crate::gateway::registry::Overrides::parse("[[model]]\nid = \"local/a-self-hosted-model\"\ninstruction_tier = \"high\"\n");
        assert!(problems.is_empty() && !overrides.is_empty(), "the control failed: the tier-only override was not read: {problems:?}");
        let (found, _, warnings) = scan_checked(&root, &overrides, None);
        let class_of = |id: &str| found.iter().find(|e| e.manifest.id == id).map(|e| e.manifest.license_class.clone());
        assert_eq!(class_of("z-ai/glm-5.2").as_deref(), Some("proprietary"), "the control failed: a model the list names kept a class the list contradicts");
        assert_eq!(class_of("local/a-self-hosted-model").as_deref(), Some("own"), "a class chosen when the model was added was replaced by the default for unknown models");
        let said: Vec<String> = warnings.iter().map(ToString::to_string).collect();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains("z-ai/glm-5.2") && !said.iter().any(|w| w.contains("local/a-self-hosted-model")), "a model the list does not name was reported as corrected by it: {said:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn round_trips_through_the_parser() {
        let original = sample("z-ai/glm-5.2");
        let (parsed, warnings) = manifest::parse("t", &render(&original)).expect("renders valid");
        assert_eq!(parsed, original);
        assert!(warnings.is_empty(), "render emitted an unknown field");
    }

    #[test]
    fn a_model_whose_text_holds_line_breaks_or_control_characters_is_listed_as_written() {
        let root = tmpdir("control-text");
        let mut original = sample("z-ai/glm-5.2");
        original.description = Some("line one\nline two\ttabbed".to_string());
        original.name = "Bell\u{7} name \"quoted\" back\\slash".to_string();
        original.fallback.chain = vec!["v/n\u{1}".to_string()];
        write(&root, &original).unwrap();
        let (found, problems) = scan(&root);
        let _ = std::fs::remove_dir_all(&root);
        assert!(problems.is_empty(), "a model that was added is not listed: {problems:?}");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].manifest, original);
    }

    #[test]
    fn scan_finds_a_slashed_id_nested_two_levels_down() {
        let root = tmpdir("nested");
        write(&root, &sample("z-ai/glm-5.2")).unwrap();
        let (found, problems) = scan(&root);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].manifest.id, "z-ai/glm-5.2");
        assert!(problems.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_broken_manifest_disqualifies_only_itself() {
        let root = tmpdir("broken");
        write(&root, &sample("good/one")).unwrap();
        let bad = root.join("bad").join("two");
        std::fs::create_dir_all(&bad).unwrap();
        std::fs::write(bad.join("manifest.toml"), "[model]\nid = \"bad/two\"\n").unwrap();

        let (found, problems) = scan(&root);
        assert_eq!(found.len(), 1, "the good model must still load");
        assert_eq!(found[0].manifest.id, "good/one");
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("model.name"), "{}", problems[0]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_is_sorted_so_the_drawer_order_is_stable() {
        let root = tmpdir("sorted");
        write(&root, &sample("z-ai/glm-5.2")).unwrap();
        write(&root, &sample("a-vendor/model")).unwrap();
        let (found, _) = scan(&root);
        let ids: Vec<&str> = found.iter().map(|e| e.manifest.id.as_str()).collect();
        assert_eq!(ids, vec!["a-vendor/model", "z-ai/glm-5.2"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_absent_models_directory_is_not_an_error() {
        let (found, problems) = scan(Path::new("/nonexistent/resolute/models"));
        assert!(found.is_empty());
        assert!(problems.is_empty());
    }

    #[test]
    fn a_traversing_id_is_refused() {
        let root = tmpdir("traverse");
        assert!(dir_for(&root, "../../etc/cron.d").is_err());
        assert!(dir_for(&root, "/etc/cron.d").is_err());
        assert!(dir_for(&root, "").is_err());
        assert!(dir_for(&root, "z-ai/glm-5.2").is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn remove_deletes_the_directory_and_says_so_when_absent() {
        let root = tmpdir("remove");
        write(&root, &sample("z-ai/glm-5.2")).unwrap();
        assert!(remove(&root, "z-ai/glm-5.2").is_ok());
        assert!(scan(&root).0.is_empty());
        assert!(remove(&root, "z-ai/glm-5.2").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
