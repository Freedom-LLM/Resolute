#[path = "common/reads.rs"]
mod reads;

use std::path::{Path, PathBuf};

const TEST_MODULE: &str = "\n#[cfg(test)]\nmod ";

fn bare_needle() -> &'static str {
    TEST_MODULE
        .trim_start_matches('\n')
        .trim_end_matches("\nmod ")
}

fn refused_needles() -> Vec<String> {
    let bare = bare_needle();
    let newline = "\\n";
    vec![
        format!("\"{bare}\""),
        format!("\"{newline}{bare}\""),
        format!("\"{bare}{newline}\""),
        format!("'{bare}'"),
    ]
}

const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "a_setting_the_operator_can_type_decides_something_gate.rs",
        "if trimmed == ",
        "a per-declaration flag rather than a cut: it suppresses only the module \
         declaration the attribute governs, and the next line that is not an attribute \
         clears it, so no line below is discarded",
    ),
    (
        "reachability.rs",
        "from = at + ",
        "the same scan stepping past a mention that is not an attribute, so the words \
         inside a string or a comment do not open a block",
    ),
    (
        "source.rs",
        "const NOT_IN_A_RELEASE",
        "the attributes the shared stripper searches for, each found where it opens a \
         line and removed with the block it governs by matching braces",
    ),
    (
        "reachability.rs",
        "src[from..].find(",
        "it finds each attribute that opens a line, and its caller removes that block \
         by matching braces, so an attribute on an item costs it that item and not \
         the rest of the file",
    ),
    (
        "sweep_hardcoded_limits.py",
        "lines[i].strip() ==",
        "it walks braces from the attribute to the matching close and then resumes, \
         so an attribute on an item costs it the lines up to that close and not the \
         rest of the file",
    ),
    (
        "sweep_unread_items.py",
        "lines[i].strip() ==",
        "it walks braces from the attribute to the matching close and then resumes, \
         so an attribute on an item costs it the lines up to that close and not the \
         rest of the file",
    ),
];

const THIS_GATE: &str = "product_source_scan_gate.rs";

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs" || e == "py") {
            out.push(path);
        }
    }
}

fn rust_files() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut out = Vec::new();
    collect(&root.join("src"), &mut out);
    collect(&root.join("tests"), &mut out);
    collect(&root.join("ops"), &mut out);
    out.sort();
    out
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("?")
        .to_string()
}

#[test]
fn source_isolated_from_a_cfg_test_needle_is_isolated_at_the_test_module() {
    let files = rust_files();
    assert!(files.len() > 200, "the crate was not walked");

    let needles = refused_needles();
    let mut refused: Vec<String> = Vec::new();
    let mut canonical = 0usize;
    let mut excused: Vec<(&str, &str)> = Vec::new();

    for path in &files {
        let text = reads::must_read(path);
        let name = name_of(path);
        for (number, line) in text.lines().enumerate() {
            if name != THIS_GATE && line.contains(TEST_MODULE.escape_default().to_string().as_str())
            {
                canonical += 1;
            }
            if !needles.iter().any(|needle| line.contains(needle.as_str())) {
                continue;
            }
            match ALLOWED
                .iter()
                .find(|(file, shape, _)| *file == name && line.contains(shape))
            {
                Some((file, shape, _)) => excused.push((file, shape)),
                None => refused.push(format!("{name}:{}", number + 1)),
            }
        }
    }

    assert!(
        canonical > 0,
        "nothing outside {THIS_GATE} isolates source at its test module, so this gate \
         is aimed at nothing"
    );
    assert!(
        refused.is_empty(),
        "these isolate source at a bare cfg-test needle, which in a file whose first \
         match is an attribute on an item discards every line after it: {refused:?}. \
         Use the needle that reaches the test module."
    );

    for (file, shape, reason) in ALLOWED {
        assert!(
            excused.contains(&(file, shape)),
            "no line in {file} holds both a bare cfg-test needle and {shape}, so the \
             row excusing that pair excuses nothing. The pair was excused because \
             {reason}. Delete the row."
        );
    }
}

#[test]
fn the_needle_this_gate_asks_for_reaches_past_an_attribute_on_an_item() {
    let source = "fn a() {}\n#[cfg(test)]\nfn only_for_tests() {}\nfn b() {}\n\
                  #[cfg(test)]\nmod tests {}\n";

    assert!(
        TEST_MODULE.starts_with('\n'),
        "the needle has to open on a line boundary, or it matches an attribute \
         indented inside a module"
    );

    let cut_at_the_bare_needle = match source.find(bare_needle()) {
        Some(at) => &source[..at],
        None => source,
    };
    let cut_at_the_test_module = match source.find(TEST_MODULE) {
        Some(at) => &source[..at],
        None => source,
    };

    assert!(!cut_at_the_bare_needle.contains("fn b()"));
    assert!(cut_at_the_test_module.contains("fn b()"));
    assert!(!cut_at_the_test_module.contains("mod tests"));
}

const RUN_ON_REQUEST: &[(&str, &str)] = &[
    ("writable_scope_worker", "Its parent trusted_fetch_settings_are_outside_every_writable_launch_scope runs it on every sweep in a fresh process with TMPDIR behind a link and an isolated HOME, and requires it to pass."),
    ("project_install_sandboxed_pypi_rehearsal", "It installs from the real package index through the session sandbox, so it runs only when asked on a host with network; the beta package's install test in a fresh Ubuntu container drives the same path."),
    ("detached_admission_child", "Its parent runs it on every sweep in a fresh process with its own subreaper state and a live operator control process, requires it to succeed, and requires the line that says the detached admission was measured."),
    ("bounded_case", "Its parent runs it once per case in a child process under prlimit (256 MiB, one CPU-second) with a three-second kill, requires the ordinary control to finish first, and checks that every configured-value case finishes."),
    ("repository_config_inventory_home_child", "The home-repository parent runs it on every sweep in a fresh process with isolated HOME and RESOLUTE_HOME, requires one passed child test, and checks both the protected-home refusal control and the fixed internal configuration inventory. This keeps process-cached home identity separate from the sweep."),
    ("an_unanswered_execute_worker", "Its parent runs it in a fresh process with a fixture jupyter first on PATH and a secret file outside the project, and requires one passed child test in which the execute reads only inside the project."),
    ("migration_configuration_network_worker", "Its parent requires one passed child test for both readable and broken isolated configurations, measures a local CONNECT control, and requires refusal before third-party network code runs on a broken configuration."),
    ("operator_service_namespace_child", "Its parent runs it in a private mount view with live listeners and writable queue controls at operator service paths, checks a distinct product mount namespace, every refusal, and the listener accept logs and unchanged queues."),
    ("protected_path_child", "Its parent requires a successful child result with one passed test in a fresh process with controlled HOME and PATH, verifies the ordinary project read, and requires both automatic and confined layers to refuse protected PATH secrets."),
    ("privilege_and_ring_sample", "The probe launches it as the confined program, with and without confinement, and reads the uid, no-new-privileges flag, io_uring errors and user namespace it prints."),
    ("privilege_and_ring_probe", "Its parents run isolated nonroot tools and a root-owned setuid copy, require the unconfined privilege and syscall controls, and check the confined effective uid and all three io_uring refusals. The dedicated container drive requires both measurements."),
    ("interrupt_agent_removal", "Its parent runs it at every removal boundary on every sweep in an isolated process, verifies SIGKILL, and checks the original paused state or startup completion, preserved memory and the recorded working-folder choice."),
    ("canary_folders_made_under_a_group_umask", "Its parent, canary_folders_made_under_a_group_umask_stay_owner_only, runs it on every sweep in a fresh process, because it sets the process-wide umask to 0002, and then checks the folders it made and a plain control folder that proves the umask took effect."),
    ("refresh_under_an_unreadable_entry", "Its parent runs it on every sweep in a separate process under a failed directory entry and reads what the refresh printed, so the refusal's own words are checked."),
    ("interrupt_the_liveness_check", "Its parent runs it on every sweep in an isolated process that kills itself during the update check, then verifies the signal, the unconfirmed outcome and recovery of the previous binary."),
    ("process_tree_nonroot_helper", "Its parent runs it as a nonroot operator whenever namespaces are available and checks UID, HOME ownership, all capability masks and a low-port bind. The dedicated process-tree container helper requires measurement when the host cannot provide namespaces."),
    ("tool_tree_nonroot_helper", "Its parent runs it as a nonroot operator whenever namespaces are available and checks UID, HOME ownership and all capability masks for both a ToolTree and direct Sandbox command. The dedicated tool-tree container helper requires measurement when the host cannot provide namespaces."),
    ("change_a_control_with_the_kept_record_as_given", "Its parent, a_change_the_kept_record_cannot_take_is_told_to_the_operator, runs it on every sweep in a fresh process, once with an unwritable kept record and once with a writable one, and reads what it told the operator."),
    ("xdg_parent_worker", "Isolated child of the XDG parent-component gate; its parent supplies the route environment and checks the child result."),
    ("passed_xdg_worker", "Isolated child of the passed-XDG profile gate; its parent supplies the route and trusted GNU parallel fixture before tool threads start."),
    ("default_profile_worker", "Isolated default-HOME profile worker selected per route by ops/verify-sandbox-in-container.sh with a trusted GNU parallel fixture."),
    ("does_the_reserve_guard_poll_on_the_real_filesystem", "Writes against real free space only in ops/verify-sandbox-in-container.sh; the injected library row measures independent reserve polling on every sweep without filling a shared disk."),
    ("a_backup_keeps_the_free_disk_reserve_and_takes_back_what_it_wrote", "It measures the real scratch filesystem, whose free space every other test and agent moves, so it is run alone on a quiet host or in the container; a_backup_keeps_the_free_disk_reserve_of_the_data_disk_and_not_of_another_drive measures the same refusal with injected free space on every sweep."),
    ("token_mutation_child", "Its parent, a_tool_tree_cannot_mint_an_operator_mcp_token, runs it on every sweep in fresh processes, as the operator's own leaf and marked as a tool, and reads whether a token was minted, rotated or revoked."),
    ("ancestry_refusal_child", "Its parent, an_ancestry_refusal_names_its_own_cause, runs it on every sweep in a fresh process that holds no data root until it asks for one, and reads its status."),
    ("session_tables_child", "Its parent runs it on every sweep in a separate process so daemon shutdown cannot stop another parallel row's tools; the parent checks its status and all process-table counters."),
    ("checked_project_child", "Its parent runs it on every sweep with an isolated protected home, checks a retained-directory read control, and checks refusal of the replacement directory's secret."),
    ("operator_memory_child", "Its parent runs it on every sweep with an isolated protected home and checks the explicit operator-memory read plus refusals for ambient reads, other home folders, and writes."),
    ("relocated_store_environment", "Its parent runs it on every sweep with a relocated store in an isolated environment and checks the child status, so the gate process never changes its environment."),
    ("reach_without_store_child", "Its parent runs each unconfined Rebel case on every sweep in a separate process with its own home, data root and BASH_ENV, then checks the child status and whether the tool store was made."),
    ("own_folder_environment_child", "Its parent runs each folder case on every sweep with separate home variables and checks the child status so the gate process never changes its environment."),
    ("prepared_project_child", "Its parent runs it whenever namespaces are available, measures a real project bind control and replacement refusal, and uses the enforcement helper if this host cannot measure namespaces."),
    ("read_grant_child", "Its parent runs it on every sweep with an isolated protected home and checks unchanged evidence grants plus refusal after their path is replaced with that home."),
    ("a_session_held_by_another_process", "The kill row beside it starts this child under a command line naming resolute, so the daemon reads the session as held outside it; the parent runs on every sweep and stops the child when it ends."),
    ("operator_migration_home_worker", "The migration parent starts this child with an isolated Resolute home and measures its declared memory mount without changing the gate process environment."),
    ("credential_bridge_worker", "The bridge parent starts this child with isolated credential variables and measures removal plus replacement by the daemon's generated proxy URL."),
    ("secret_diagnostic_worker", "Its parent runs it on every sweep with an isolated home holding an unreadable configuration and checks that the secret-protection diagnostic names that configuration exactly once."),
    ("process_limit_reporting_convert_worker", "Its receipt parent runs it on every sweep with a stand-in converter first on PATH, so the parent's environment is never changed, and checks the observed exit beside the process-limit receipt."),
    ("process_limit_reporting_notebook_worker", "Its receipt parent runs it on every sweep with a stand-in kernel runner first on PATH and checks the notebook result keeps its process-limit receipt."),
    ("process_limit_reporting_scan_worker", "Its receipt parent runs it on every sweep with a stand-in scanner first on PATH and checks the scan summary keeps its process-limit receipt."),
    ("process_limit_reporting_migration_worker", "Its receipt parent runs it on every sweep with an isolated data home and checks the migration says the process-limit note beside its real result."),
    ("declared_home_worker", "The filesystem parent starts this child with an isolated protected home and measures declared grant refusal plus an allowed external grant."),
    (
        "environment_child",
        "it receives the private token in the isolated child the environment gate starts; the parent asks for it on every sweep and checks the child result",
    ),
    (
        "capped_write_worker",
        "it caps its own process's file size so a write fails part-way, so it runs \
         only as the worker the gates beside it start, once per case, and each gate \
         reads what it printed",
    ),
    (
        "the_task_index_rebuild_under_load",
        "it generates load with a thread count and a round count it reads from the \
         environment, so it is asked for on a machine that can carry it rather than \
         run on every sweep",
    ),
    (
        "regenerate_ambiguous_names",
        "it writes the blind-spot list from the tree, so it is a generator asked \
         for when a name is reviewed rather than a check; the check beside it \
         diffs against what it wrote and runs on every sweep",
    ),
    (
        "a_peer_signature_child",
        "it measures one changed-package metadata read in a fresh process, with the \
         case named by the parent memory gate; the parent runs each small and large \
         case on every sweep, and alone this worker has no case to run",
    ),
    (
        "ledger_attack_worker",
        "it IS the attack, spawned by the escape ledger as a child process with \
         the vector named in its environment, so running it on a sweep would be \
         the suite attacking itself with no vector to carry out",
    ),
    (
        "runtime_driver",
        "it IS each runtime policy case, run as a child copy of the test binary with \
         the case named in its environment by the gates beside it, and alone it has \
         no case to run",
    ),
    (
        "producer_driver",
        "it IS each secondary-writer case, run as a child copy of the test binary \
         with the case named in its environment by the gates beside it, and alone it \
         has no case to run",
    ),
    (
        "regenerate_security_md",
        "it writes the security document from the source that declares the policy, \
         so it is a generator asked for when the policy moves rather than a check",
    ),
    (
        "the_update_command_refuses_an_older_latest_and_an_http_redirect",
        "it builds a signed, location-bearing resolute binary in its own target directory \
         (one bin build) and drives `resolute update` against the GitHub-shaped stand-in; \
         run it by hand after a change to the updater or the release scripts",
    ),
    (
        "github_release_redirects_child",
        "the child half of the wire gate: its parent row spawns it with the stand-in's \
         addresses in the environment, and standalone it only says so",
    ),
    (
        "live_fetch_over_real_tls",
        "it reaches a site over the network, and a suite that fails when a machine \
         is offline reports the network rather than the product",
    ),
];

fn ignored_tests() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for path in rust_files() {
        if name_of(&path) == THIS_GATE {
            continue;
        }
        let text = reads::must_read(&path);
        let mut rest = text.as_str();
        while let Some(at) = rest.find("#[ignore") {
            let after = &rest[at..];
            rest = &after["#[ignore".len()..];
            let Some(named) = after.split("fn ").nth(1) else {
                continue;
            };
            let name: String = named
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                out.push((name, name_of(&path)));
            }
        }
    }
    out
}

#[test]
fn every_test_the_sweep_does_not_run_says_why_it_is_asked_for_instead() {
    let ignored = ignored_tests();
    let mut unaccounted = Vec::new();
    for (name, file) in &ignored {
        if !RUN_ON_REQUEST.iter().any(|(held, _)| held == name) {
            unaccounted.push(format!("{file}: {name}"));
        }
    }
    assert!(
        unaccounted.is_empty(),
        "these are held out of every sweep and nothing says why. A check the sweep \
         does not run is a check that stopped, and it reads as one that passed: \
         {unaccounted:?}"
    );

    for (name, why) in RUN_ON_REQUEST {
        assert!(
            ignored.iter().any(|(held, _)| held == name),
            "`{name}` runs on every sweep, so the row holding it out excuses \
             nothing. The row holds it out because {why}. Delete the row."
        );
    }
}

#[test]
fn the_walk_finds_every_held_out_test_and_names_each_one() {
    let held = ignored_tests();
    assert!(
        held.len() >= RUN_ON_REQUEST.len(),
        "the walk found {} test(s) held out of the sweep and {} row(s) name one, so \
         one added tomorrow would go unread: {held:?}",
        held.len(),
        RUN_ON_REQUEST.len()
    );
    for (name, file) in &held {
        assert!(
            !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_'),
            "{file} yielded `{name}`, which is not a test name"
        );
    }
    assert!(
        !held.iter().any(|(_, file)| file == THIS_GATE),
        "the walk read its own rows as tests held out of the sweep, so this gate \
         reports a name nobody can find: {held:?}"
    );
}
