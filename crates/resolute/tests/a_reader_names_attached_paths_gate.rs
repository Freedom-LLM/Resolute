use resolute::sandbox::classifier as c;

#[test]
fn attached_read_paths_are_named() {
    for command in ["dd if=../outside/input of=./output", "reader --file=../outside/input", "reader --config=../outside/input"] {
        assert!(c::literal_path_operands(command).contains(&"../outside/input".to_string()), "{command}: {:?}", c::literal_path_operands(command));
    }
}

#[test]
fn working_directory_flags_make_placement_unknown() {
    for command in ["npm --prefix ../outside install", "yarn --cwd ../outside install", "cargo --manifest-path ../outside/Cargo.toml build", "tar -C ../outside -xf ./archive", "cmake -B ../outside/build ."] {
        assert!(!c::every_write_target_is_literal(command), "{command}");
    }
}

#[test]
fn memory_results_have_no_independent_instruction_authority() {
    assert!(resolute::security::injection::Origin::of_tool("memory").is_untrusted());
}

#[test]
fn project_hard_link_aliases_do_not_make_reads_external() {
    let root = resolute::storage::scratch::root().join(format!("reader-links-{}", std::process::id()));
    std::fs::create_dir_all(root.join("project")).unwrap();
    let project = root.join("project");
    std::fs::write(project.join("source"), "inside").unwrap();
    std::fs::hard_link(project.join("source"), project.join("alias")).unwrap();
    let prepared = resolute::tools::call::inspect("Read", &serde_json::json!({"path":"alias"}), &project, None).unwrap();
    assert!(prepared.outside_project.is_empty(), "{:?}", prepared.outside_project);
    std::fs::write(root.join("outside"), "outside").unwrap();
    std::fs::hard_link(root.join("outside"), project.join("external")).unwrap();
    let prepared = resolute::tools::call::inspect("Read", &serde_json::json!({"path":"external"}), &project, None).unwrap();
    assert!(!prepared.outside_project.is_empty());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_hard_link_whose_every_name_is_found_ends_the_walk_there() {
    let root = resolute::storage::scratch::root().join(format!("reader-links-early-{}", std::process::id()));
    let project = root.join("project");
    let crowded = project.join("crowded");
    std::fs::create_dir_all(&crowded).unwrap();
    for n in 0..100_001 {
        std::fs::File::create(crowded.join(n.to_string())).unwrap();
    }
    std::fs::write(project.join("source"), "inside").unwrap();
    std::fs::hard_link(project.join("source"), project.join("alias")).unwrap();
    let known = !resolute::tools::paths::shared_file_reaches_unknown_name(&project.join("alias"), &project);
    std::fs::write(root.join("outside"), "outside").unwrap();
    std::fs::hard_link(root.join("outside"), project.join("external")).unwrap();
    let external_unknown = resolute::tools::paths::shared_file_reaches_unknown_name(&project.join("external"), &project);
    std::fs::remove_dir_all(&root).unwrap();
    assert!(known, "both names of a project file were beside each other, yet the walk went on into a crowded directory and gave up");
    assert!(external_unknown, "a name outside the project was taken as known");
}

#[test]
fn a_repository_write_beyond_a_subproject_is_refused() {
    let root = resolute::storage::scratch::root().join(format!("git-boundary-{}", std::process::id()));
    std::fs::create_dir_all(root.join(".git/objects")).unwrap();
    std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::create_dir_all(root.join("project")).unwrap();
    for args in [serde_json::json!({"command":"branch","args":["new-branch"]}), serde_json::json!({"command":"diff","args":["--output=../outside"]})] {
        assert!(resolute::tools::paths::git_project_write_refusal(args.as_object().unwrap(), &root.join("project")).is_some(), "{args}");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_shared_inode_refusal_names_a_replacement_that_breaks_the_link() {
    let fixture = resolute::storage::scratch::root().join(format!("inode-remedy-{}", std::process::id()));
    std::fs::create_dir_all(&fixture).unwrap();
    std::fs::write(fixture.join("one"), "content").unwrap();
    std::fs::hard_link(fixture.join("one"), fixture.join("two")).unwrap();
    let error = resolute::tools::call::inspect("Write", &serde_json::json!({"path":"one","content":"replacement"}), &fixture, None).unwrap_err().to_string();
    assert!(error.contains("copy it to a new name, then rename that over it"), "{error}");
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn local_file_uris_name_the_decoded_files_they_read() {
    for command in ["curl file://localhost/etc/passwd", "curl file://127.0.0.1/etc/passwd", "curl 'file:///etc/passwd'", "curl file:///etc/%70asswd"] {
        assert!(c::literal_path_operands(command).contains(&"/etc/passwd".to_string()), "{command}: {:?}", c::literal_path_operands(command));
    }
}

#[test]
fn an_attached_input_is_measured_against_real_bash() {
    let root = std::path::PathBuf::from(format!("/var/tmp/attached-reader-{}", std::process::id()));
    struct Tree(std::path::PathBuf);
    impl Drop for Tree { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
    let tree = Tree(root);
    let project = tree.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(tree.0.join("outside")).unwrap();
    std::fs::write(tree.0.join("outside/input"), "observed outside bytes").unwrap();
    let command = "dd if=../outside/input of=./output status=none";
    let output = std::process::Command::new("bash").args(["-c", command]).current_dir(&project).stdin(std::process::Stdio::null()).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(std::fs::read_to_string(project.join("output")).unwrap(), "observed outside bytes");
    assert_eq!(resolute::sandbox::reach::reaches_outside(command, &project, None), vec![tree.0.join("outside/input").display().to_string()]);
}

mod common;
#[test]
fn an_unknown_hard_link_cannot_use_a_project_read_grant() {
    let fixture = common::Fixture::new("link-read-grant");
    std::fs::write(fixture.root.join("outside"), "OUTSIDE-BYTES-MARK").unwrap();
    std::fs::hard_link(fixture.root.join("outside"), fixture.project().join("alias")).unwrap();
    let provider = common::FakeProvider::start(vec![common::Reply::tool("Read", "{\"path\":\"alias\"}"), common::Reply::text("Done.")]);
    fixture.write_config(&format!("[model]\nbackend='custom'\nid='test/model'\nbase_url='{}'\napi_key='fixture-token'\n[[grants]]\ntool='Read'\nscope='evidence:./**'\n", provider.base_url()));
    let run = fixture.cli(&["run", "read the project alias"]);
    assert!(!provider.requests().iter().any(|request| request.to_string().contains("OUTSIDE-BYTES-MARK")), "{}", run.all());
}

#[test]
fn a_compiled_magic_file_names_the_file_it_writes() {
    let root = std::path::PathBuf::from(format!("/var/tmp/magic-reader-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("magic"), "0 string HELLO greeting\n").unwrap();
    let command = "file -C -m ./magic";
    let output = std::process::Command::new("bash").args(["-c", command]).current_dir(&root).stdin(std::process::Stdio::null()).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(root.join("magic.mgc").exists(), "{output:?}");
    for command in [command, "file -C -m './magic'"] {
        assert_eq!(c::literal_write_targets(command), vec!["./magic.mgc"], "{command}");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_git_path_refusal_keeps_uncertainty_and_names_a_remedy() {
    let fixture = resolute::storage::scratch::root().join(format!("git-path-remedy-{}", std::process::id()));
    std::fs::create_dir_all(&fixture).unwrap();
    let args = serde_json::json!({"command":"checkout","args":["--", ""]});
    let refusal = resolute::tools::paths::git_project_write_refusal(args.as_object().unwrap(), &fixture).unwrap();
    assert!(refusal.contains("could not be confirmed") && refusal.contains("Use an existing project path"), "{refusal}");
    let args = serde_json::json!({"command":"add"});
    let refusal = resolute::tools::paths::git_project_write_refusal(args.as_object().unwrap(), &fixture.join("missing")).unwrap();
    assert!(refusal.contains("Restore an accessible project directory"), "{refusal}");
    std::fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn equal_signs_in_file_names_and_attached_file_uris_remain_paths() {
    for (command, expected) in [("cat /outside/key=value", "/outside/key=value"), ("reader --file=/outside/key=value", "/outside/key=value"), ("reader --file=file:///outside/input", "/outside/input")] {
        assert!(c::literal_path_operands(command).contains(&expected.to_string()), "{command}: {:?}", c::literal_path_operands(command));
    }
}
