mod common;

use common::Fixture;

const AGENT: &str = "scout";
const KEPT: &str = "The assay house quotes by the gram, not by the batch.";

fn install(fixture: &Fixture, name: &str) {
    let dir = fixture.root.join(format!("pkg-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\n\
             persona = \"{name} validates every source before surfacing a claim.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .unwrap();
    let installed = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(installed.ok, "agent install failed: {}", installed.all());
}

fn partition(fixture: &Fixture, name: &str) -> std::path::PathBuf {
    let layout = resolute::storage::Layout::at(fixture.home());
    resolute::agents::Partitions::agent_dir(&layout, name)
}

fn plant_memory(fixture: &Fixture, name: &str) -> std::path::PathBuf {
    let dir = partition(fixture, name);
    assert!(
        dir.starts_with(fixture.home().join("memory")),
        "the partition for `{name}` resolved outside the fixture: {}",
        dir.display()
    );
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("MEMORY.md"), KEPT).unwrap();
    dir
}

fn nothing_but_the_lock_is_left(dir: &std::path::Path) -> bool {
    let lock = resolute::storage::lock::lock_name_of(resolute::memory::INDEX_FILE);
    common::reads::absent_or_list(dir).iter().all(|entry| entry.file_name().to_string_lossy() == lock)
}

fn commands_the_message_names(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split('`').collect();
        for index in (1..parts.len().saturating_sub(1)).step_by(2) {
            if let Some(rest) = parts[index].trim().strip_prefix("resolute ") {
                out.push(rest.to_string());
            }
        }
    }
    out
}

fn command_the_message_names(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split('`').collect();
        for index in (1..parts.len().saturating_sub(1)).step_by(2) {
            let piece = parts[index].trim();
            if let Some(rest) = piece.strip_prefix("resolute ")
                && rest.starts_with("agent memory clear")
            {
                out.push(rest.to_string());
            }
        }
    }
    out
}

#[test]
fn the_command_the_uninstall_names_deletes_the_memory_it_preserved() {
    let fixture = Fixture::new("memclear-uninstalled");
    install(&fixture, AGENT);
    let dir = plant_memory(&fixture, AGENT);

    let listed = fixture.cli(&["agent", "list"]).all();
    assert!(
        listed.contains(AGENT),
        "`{AGENT}` is the installed agent this gate is about and the listing does \
         not carry it, so the run below would be about the compiled-in agent \
         instead:\n{listed}"
    );

    let removed = fixture.cli(&["agent", "uninstall", AGENT]);
    assert!(removed.ok, "agent uninstall failed: {}", removed.all());
    let said = removed.all();
    assert!(
        dir.join("MEMORY.md").exists(),
        "uninstall deleted the memory it says it preserved:\n{said}"
    );

    let named = command_the_message_names(&said);
    assert_eq!(
        named.len(),
        1,
        "uninstall is supposed to name the one command that deletes the memory it \
         preserved, and it named {}:\n{said}",
        named.len()
    );
    let argv: Vec<&str> = named[0].split_whitespace().collect();
    assert!(
        !argv.iter().any(|word| word.starts_with(['<', '{', '['])),
        "the message names a placeholder rather than the agent, so an operator \
         cannot type it:\n{said}"
    );

    let mut typed: Vec<&str> = argv.clone();
    typed.push("--yes");
    let cleared = fixture.cli(&typed);
    assert!(
        cleared.ok,
        "uninstall told the operator to run `resolute {}` and the binary answered \
         {}:\n{}",
        named[0],
        cleared.code(),
        cleared.all()
    );
    assert!(
        nothing_but_the_lock_is_left(&dir),
        "`resolute {}` reported success and the partition is still at {}:\n{}",
        named[0],
        dir.display(),
        cleared.all()
    );
}

#[test]
fn a_name_that_is_not_the_key_of_its_own_partition_cannot_be_installed() {
    let fixture = Fixture::new("memclear-noncanonical-install");
    let dir = fixture.root.join("pkg-hyphenated");
    std::fs::create_dir_all(&dir).unwrap();
    let name = format!("-{AGENT}-");
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\n\
             persona = \"It validates every source before surfacing a claim.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .unwrap();

    let run = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(
        !run.ok,
        "`{name}` and `{AGENT}` key one memory partition, so installing both \
         would put two agents in one:\n{}",
        run.all()
    );
    assert!(
        run.all().contains("hyphen"),
        "the refusal has to say what is wrong with the name:\n{}",
        run.all()
    );
    assert!(
        !fixture.home().join("agents").join(&name).exists(),
        "the package was written anyway:\n{}",
        run.all()
    );
}

#[test]
fn an_installed_agents_memory_is_still_cleared_by_name() {
    let fixture = Fixture::new("memclear-installed");
    install(&fixture, AGENT);
    let dir = plant_memory(&fixture, AGENT);

    let cleared = fixture.cli(&["agent", "memory", "clear", AGENT, "--yes"]);
    assert!(cleared.ok, "{}", cleared.all());
    assert!(nothing_but_the_lock_is_left(&dir), "{}", cleared.all());
}

#[test]
fn a_name_no_agent_ever_had_is_refused_rather_than_reported_cleared() {
    let fixture = Fixture::new("memclear-unknown");
    install(&fixture, AGENT);
    let dir = plant_memory(&fixture, AGENT);
    let removed = fixture.cli(&["agent", "uninstall", AGENT]);
    assert!(removed.ok, "agent uninstall failed: {}", removed.all());

    let absent = fixture.cli(&["agent", "memory", "clear", "nosuchagent", "--yes"]);
    assert_eq!(
        absent.code(),
        i32::from(resolute::cli::Exit::NotFound.code()),
        "a name with neither a package nor a partition is unknown:\n{}",
        absent.all()
    );

    for alias in ["SCOUT", "scout.", "s cout", "scoutx", "agent_scout"] {
        let run = fixture.cli(&["agent", "memory", "clear", alias, "--yes"]);
        assert_eq!(
            run.code(),
            i32::from(resolute::cli::Exit::NotFound.code()),
            "`{alias}` is not the name of the partition it would reach, so it is \
             unknown:\n{}",
            run.all()
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("MEMORY.md")).ok().as_deref(),
            Some(KEPT),
            "`{alias}` reached `{AGENT}`'s partition through sanitization and \
             deleted it:\n{}",
            run.all()
        );
    }
}

#[test]
fn no_name_but_an_agents_own_reaches_its_partition() {
    let fixture = Fixture::new("memclear-owned");
    install(&fixture, AGENT);
    let dir = plant_memory(&fixture, AGENT);

    let listed = fixture.cli(&["agent", "list"]).all();
    assert!(
        listed.contains(AGENT),
        "`{AGENT}` is not installed, so this is not about an installed \
         agent:\n{listed}"
    );

    let layout = resolute::storage::Layout::at(fixture.home());
    let mut reaching = 0;
    for typed in ["SCOUT", "-scout-", "scout-", "-scout", "scout.", "s cout", "scoutx"] {
        if resolute::agents::Partitions::agent_dir(&layout, typed) == dir {
            reaching += 1;
        }
        let run = fixture.cli(&["agent", "memory", "clear", typed, "--yes"]);
        assert_eq!(
            std::fs::read_to_string(dir.join("MEMORY.md")).ok().as_deref(),
            Some(KEPT),
            "`{AGENT}` is installed and its memory was deleted under `{typed}`:\n{}",
            run.all()
        );
        assert_eq!(
            run.code(),
            i32::from(resolute::cli::Exit::NotFound.code()),
            "`{typed}` is not an installed agent:\n{}",
            run.all()
        );
    }
    assert!(
        reaching > 0,
        "not one of the names tried resolves to `{AGENT}`'s partition, so the \
         run above proves nothing about reaching it"
    );
}

#[test]
fn a_partition_holding_a_directory_is_sized_at_what_the_whole_tree_comes_to() {
    let fixture = Fixture::new("memclear-nested");
    install(&fixture, AGENT);
    let dir = plant_memory(&fixture, AGENT);
    std::fs::remove_file(dir.join("MEMORY.md")).unwrap();
    std::fs::create_dir_all(dir.join("topics").join("pricing")).unwrap();
    std::fs::write(dir.join("topics").join("pricing").join("notes.md"), KEPT).unwrap();

    let status = fixture.cli(&["agent", "status", AGENT]);
    assert!(
        status.ok,
        "every byte in the partition was counted and status exited non-zero \
         anyway:\n{}",
        status.all()
    );
    assert!(
        status.all().contains(&format!("{} bytes", KEPT.len())),
        "the size skipped the files under a directory, which is where a \
         partition keeps everything but its index:\n{}",
        status.all()
    );

    let run = fixture.cli(&["agent", "memory", "clear", AGENT, "--yes"]);
    let said = run.all();
    assert!(
        !said.contains("none written"),
        "the partition holds a directory the count never went into, and the \
         confirmation for an irreversible deletion sized it at nothing:\n{said}"
    );
    assert!(
        !said.contains("not counted"),
        "every entry was a file or a directory, so there is nothing the count \
         did not reach to warn about:\n{said}"
    );
}

#[test]
fn a_partition_holding_something_that_is_not_a_file_says_what_it_did_not_count() {
    let fixture = Fixture::new("memclear-notafile");
    install(&fixture, AGENT);
    let dir = plant_memory(&fixture, AGENT);
    std::os::unix::fs::symlink(dir.join("MEMORY.md"), dir.join("shortcut")).unwrap();

    let status = fixture.cli(&["agent", "status", AGENT]);
    assert!(
        !status.ok,
        "status reported a size over an entry it did not count and exited \
         clean:\n{}",
        status.all()
    );
    assert!(
        status.all().contains("one entry that is not a file and is not counted"),
        "the size has to name what it did not reach, and say it of one entry the \
         way it is one entry:\n{}",
        status.all()
    );
}

#[test]
fn a_package_under_a_name_no_agent_may_have_is_not_reported_as_unknown() {
    let fixture = Fixture::new("memclear-refused-package");
    let name = "operator";
    let package = fixture.home().join("agents").join(name);
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(
        package.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\n\
             persona = \"It validates every source before surfacing a claim.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .unwrap();
    let dir = plant_memory(&fixture, name);

    let listed = fixture.cli(&["agent", "list"]).all();
    assert!(
        listed.contains(name),
        "the listing does not report the package, so this is not the case this is \
         about:\n{listed}"
    );

    let cleared = fixture.cli(&["agent", "memory", "clear", name, "--yes"]);
    assert!(
        !cleared.all().contains("No agent named"),
        "the listing reports the package and this says the name is unknown:\n{}",
        cleared.all()
    );
    assert!(
        nothing_but_the_lock_is_left(&dir),
        "the memory of a package the operator cannot install again was left with \
         no way to remove it:\n{}",
        cleared.all()
    );

    let bare = Fixture::new("memclear-refused-no-partition");
    let bare_package = bare.home().join("agents").join(name);
    std::fs::create_dir_all(&bare_package).unwrap();
    std::fs::copy(package.join("resolute.toml"), bare_package.join("resolute.toml")).unwrap();
    let nothing = bare.cli(&["agent", "memory", "clear", name, "--yes"]);
    assert!(
        nothing.all().contains("is not a name an agent may have"),
        "the run did not take the refused-name route, so the assertion below is \
         about the ordinary one:\n{}",
        nothing.all()
    );
    assert!(
        nothing.all().contains("Nothing to clear"),
        "a package with no partition has nothing to clear:\n{}",
        nothing.all()
    );
    assert!(
        !nothing.all().contains("cleared here"),
        "the command said it was clearing the memory here and then said there \
         was none:\n{}",
        nothing.all()
    );

    let removed = fixture.cli(&["agent", "uninstall", name]);
    assert!(
        !removed.all().contains("No agent named"),
        "the listing reports the package and uninstall says the name is \
         unknown:\n{}",
        removed.all()
    );
    assert!(
        !package.exists(),
        "a package that can never be installed again cannot be removed:\n{}",
        removed.all()
    );
    assert!(
        !fixture.cli(&["agent", "list"]).all().contains(name),
        "the fault survived the removal"
    );
}

#[test]
fn no_argument_reaches_a_directory_that_is_not_a_package_beside_the_agents() {
    let fixture = Fixture::new("memclear-path-argument");
    install(&fixture, AGENT);
    let kept = plant_memory(&fixture, AGENT);
    let outside = fixture.root.join("not-an-agent");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("file"), KEPT).unwrap();
    let memory = kept.parent().unwrap().to_path_buf();

    for argument in [
        outside.to_str().unwrap(),
        "../memory",
        "./scout",
        "scout/",
        "a/b",
        "..",
        ".",
    ] {
        for verb in ["uninstall", "memory"] {
            let run = match verb {
                "uninstall" => fixture.cli(&["agent", "uninstall", argument]),
                _ => fixture.cli(&["agent", "memory", "clear", argument, "--yes"]),
            };
            assert!(
                run.all().contains("No agent named"),
                "`resolute agent {verb} {argument}` was taken for a package rather \
                 than refused:\n{}",
                run.all()
            );
        }
        assert!(
            outside.join("file").exists(),
            "`{argument}` reached a directory that is not a package beside the \
             agents, and it was deleted"
        );
        assert!(
            memory
                .join(format!(
                    "{}{AGENT}",
                    resolute::memory::AGENT_PARTITION_PREFIX
                ))
                .exists(),
            "`{argument}` reached the memory tree and deleted it"
        );
        assert!(
            fixture.home().join("agents").join(AGENT).exists(),
            "`{argument}` removed the package of an agent it does not name"
        );
    }

    let removed = fixture.cli(&["agent", "uninstall", AGENT]);
    assert!(
        removed.ok,
        "the refusals above also refused the name that is a package:\n{}",
        removed.all()
    );
}

#[test]
fn a_partition_belongs_to_the_name_that_keys_it_and_to_no_other_spelling() {
    let fixture = Fixture::new("memclear-keyed-owner");
    let alias = format!("-{AGENT}-");
    let package = fixture.home().join("agents").join(&alias);
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(
        package.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{alias}\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\npersona = \"It checks.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .unwrap();
    let dir = plant_memory(&fixture, AGENT);
    assert!(
        !fixture.home().join("agents").join(AGENT).exists(),
        "a `{AGENT}` package is on disk, so the partition has a speaker other \
         than its own key and this is not the case this is about"
    );

    let run = fixture.cli(&["agent", "memory", "clear", &alias, "--yes"]);
    assert_eq!(
        std::fs::read_to_string(dir.join("MEMORY.md")).ok().as_deref(),
        Some(KEPT),
        "the partition is keyed `{AGENT}` and `{alias}` is not that key, so it \
         deleted a partition it does not name:\n{}",
        run.all()
    );
    assert_eq!(
        run.code(),
        i32::from(resolute::cli::Exit::NotFound.code()),
        "`{alias}` is not an agent and is not the key of any partition:\n{}",
        run.all()
    );
}

#[test]
fn a_package_that_does_not_load_still_owns_its_memory() {
    let fixture = Fixture::new("memclear-unloadable-owner");
    let agents = fixture.home().join("agents");
    let alias = format!("-{AGENT}-");
    for (dir, body) in [
        (
            agents.join(&alias),
            format!(
                "[agent]\nname = \"{alias}\"\nversion = \"1.0.0\"\n\
                 summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
                 [identity]\nrole = \"researcher\"\npersona = \"It checks.\"\n\n\
                 [runtime]\nmodel = \"test/model\"\n\n\
                 [memory]\nscope = \"agent\"\n\n\
                 [schedule]\ntype = \"event-driven\"\n"
            ),
        ),
        (agents.join(AGENT), "this is not toml [[[\n".to_string()),
    ] {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("resolute.toml"), body).unwrap();
    }
    let dir = plant_memory(&fixture, AGENT);

    let listed = fixture.cli(&["agent", "list"]).all();
    assert!(
        !listed.contains(&format!("  {AGENT} ")),
        "`{AGENT}` loaded, so this is not about a package that does not:\n{listed}"
    );

    let run = fixture.cli(&["agent", "memory", "clear", &alias, "--yes"]);
    assert_eq!(
        std::fs::read_to_string(dir.join("MEMORY.md")).ok().as_deref(),
        Some(KEPT),
        "the `{AGENT}` package is on disk and `{alias}` is not the key of its \
         partition, so it deleted a partition it does not name:\n{}",
        run.all()
    );
    assert_eq!(
        run.code(),
        i32::from(resolute::cli::Exit::NotFound.code()),
        "`{alias}` is not an agent and is not the key of any partition:\n{}",
        run.all()
    );
}

const REFUSED: &str = "a_b";

fn plant_refused_package(fixture: &Fixture, name: &str) -> std::path::PathBuf {
    let staging = fixture.root.join("pkg");
    std::fs::create_dir_all(&staging).unwrap();
    let package = fixture.home().join("agents").join(name);
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(
        package.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\npersona = \"It checks.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .unwrap();
    std::fs::copy(package.join("resolute.toml"), staging.join("resolute.toml")).unwrap();
    package
}

#[test]
fn the_command_a_removal_names_still_works_after_that_removal_took_the_package() {
    let fixture = Fixture::new("memclear-refused-roundtrip");
    let package = plant_refused_package(&fixture, REFUSED);
    let dir = plant_memory(&fixture, REFUSED);
    assert!(
        fixture.cli(&["agent", "list"]).all().contains(REFUSED),
        "`{REFUSED}` is not reported at all, so this is not the case this is about"
    );

    let removed = fixture.cli(&["agent", "uninstall", REFUSED]);
    let said = removed.all();
    assert!(removed.ok, "agent uninstall failed:\n{said}");
    assert!(
        !package.exists(),
        "the package was not removed, so the command below still has one:\n{said}"
    );

    let named = command_the_message_names(&said);
    assert_eq!(
        named.len(),
        1,
        "uninstall named {} commands for the memory it preserved:\n{said}",
        named.len()
    );
    let mut typed: Vec<&str> = named[0].split_whitespace().collect();
    typed.push("--yes");
    let cleared = fixture.cli(&typed);
    assert!(
        cleared.ok,
        "the removal named `resolute {}` and the binary answered {}, so the \
         memory it preserved is reachable by nothing:\n{}",
        named[0],
        cleared.code(),
        cleared.all()
    );
    assert!(
        nothing_but_the_lock_is_left(&dir),
        "`resolute {}` reported success and the partition is still at {}:\n{}",
        named[0],
        dir.display(),
        cleared.all()
    );
    assert!(
        !cleared.all().contains("next session"),
        "`{REFUSED}` is not a name an agent may have, and the clearing promised it \
         a session it can never have:\n{}",
        cleared.all()
    );
}

#[test]
fn a_refusal_that_is_declined_does_not_say_the_memory_was_cleared() {
    let fixture = Fixture::new("memclear-refused-declined");
    plant_refused_package(&fixture, REFUSED);
    let dir = plant_memory(&fixture, REFUSED);

    let run = fixture.cli_stdin(&["agent", "memory", "clear", REFUSED], "no\n");
    let said = run.all();
    assert!(
        said.contains("Canceled"),
        "the run was not declined, so this is not measuring what a decline \
         says:\n{said}"
    );
    assert!(
        !said.contains("is cleared"),
        "the operator declined and the command had already said the memory was \
         cleared:\n{said}"
    );
    assert!(
        dir.join("MEMORY.md").exists(),
        "the decline deleted the memory:\n{said}"
    );
}

#[test]
fn a_removal_does_not_promise_a_name_can_be_installed_again_when_it_cannot() {
    let fixture = Fixture::new("uninstall-refused-copy");
    plant_refused_package(&fixture, REFUSED);
    plant_memory(&fixture, REFUSED);

    let removed = fixture.cli(&["agent", "uninstall", REFUSED]);
    let said = removed.all();
    assert!(removed.ok, "agent uninstall failed:\n{said}");
    assert!(
        !said.contains("Reinstalling"),
        "`{REFUSED}` is not a name an agent may have, and the removal told the \
         operator that reinstalling it finds its memory again:\n{said}"
    );
    assert!(
        said.contains("nothing installs under it again"),
        "the removal has to say the name cannot be used again:\n{said}"
    );

    let again = fixture.cli(&["agent", "install", fixture.root.join("pkg").to_str().unwrap()]);
    assert!(
        !again.ok,
        "the name can be installed again after all, so the removal's copy was \
         right and this gate is about nothing:\n{}",
        again.all()
    );
}

#[test]
fn a_removal_claims_no_memory_that_is_filed_under_another_name() {
    let fixture = Fixture::new("uninstall-not-its-memory");
    let alias = format!("-{AGENT}-");
    plant_refused_package(&fixture, &alias);
    install(&fixture, AGENT);
    let live = plant_memory(&fixture, AGENT);

    let removed = fixture.cli(&["agent", "uninstall", &alias]);
    let said = removed.all();
    assert!(removed.ok, "agent uninstall failed:\n{said}");
    assert!(
        !said.contains("Its memory is preserved"),
        "the partition at that key belongs to `{AGENT}`, which is installed, and \
         the removal called it the removed package's:\n{said}"
    );
    assert!(
        !said.contains(&format!("agent_{AGENT}")),
        "the partition at that key belongs to `{AGENT}`, and the removal pointed \
         the operator at the path that deletes it:\n{said}"
    );
    assert!(
        said.contains("No memory is filed under that name"),
        "the removal has to say that no memory is filed under the name it \
         removed, or it says nothing about memory at all:\n{said}"
    );
    assert_eq!(
        std::fs::read_to_string(live.join("MEMORY.md")).ok().as_deref(),
        Some(KEPT),
        "the removal deleted the installed agent's memory:\n{said}"
    );
    assert!(
        fixture.cli(&["agent", "list"]).all().contains(AGENT),
        "`{AGENT}` was taken out with the package that is not it:\n{said}"
    );
}

fn chmod(path: &std::path::Path, mode: &str) {
    let done = std::process::Command::new("chmod")
        .args([mode, path.to_str().unwrap()])
        .status()
        .expect("chmod is on PATH");
    assert!(done.success(), "chmod {mode} {} failed", path.display());
}

#[test]
fn a_partition_that_cannot_be_listed_says_so_instead_of_sizing_it_at_nothing() {
    let fixture = Fixture::new("memclear-unlistable");
    install(&fixture, AGENT);
    let dir = plant_memory(&fixture, AGENT);

    chmod(&dir, "000");
    let run = fixture.cli(&["agent", "memory", "clear", AGENT, "--yes"]);
    let said = run.all();
    chmod(&dir, "755");

    assert!(
        said.contains("cannot be listed"),
        "the confirmation has to say the partition could not be listed:\n{said}"
    );
    assert!(
        !said.contains("none written"),
        "a partition that could not be listed was sized at nothing, which is what \
         an operator reads before agreeing to delete it:\n{said}"
    );
    assert!(
        dir.join("MEMORY.md").exists(),
        "the memory was deleted anyway:\n{said}"
    );
}

#[test]
fn an_entry_that_cannot_be_read_is_counted_rather_than_dropped_from_the_size() {
    let fixture = Fixture::new("memclear-unstattable");
    install(&fixture, AGENT);
    let dir = plant_memory(&fixture, AGENT);

    chmod(&dir, "400");
    let run = fixture.cli(&["agent", "memory", "clear", AGENT, "--yes"]);
    let said = run.all();
    let status = fixture.cli(&["agent", "status", AGENT]);
    let reported = status.all();
    chmod(&dir, "755");

    assert!(
        said.contains("one entry"),
        "the partition lists an entry the size could not be taken from, and the \
         confirmation has to say so rather than leave it out of the total:\n{said}"
    );
    assert!(
        !said.contains("none written"),
        "every entry in the partition failed to stat, so nothing was counted, and \
         it was reported as a partition with nothing in it before an \
         irreversible deletion:\n{said}"
    );
    assert!(
        dir.join("MEMORY.md").exists(),
        "the memory was deleted anyway:\n{said}"
    );

    assert!(
        !status.ok,
        "status could not take the size of what it reports and exited clean, so \
         a script reads the number it printed as complete:\n{reported}"
    );
}

#[test]
fn a_partition_that_cannot_be_read_refuses_rather_than_reporting_nothing_to_clear() {
    let fixture = Fixture::new("memclear-unreadable");
    install(&fixture, AGENT);
    let dir = plant_memory(&fixture, AGENT);
    let memory = dir.parent().unwrap().to_path_buf();

    chmod(&memory, "000");
    let run = fixture.cli(&["agent", "memory", "clear", AGENT, "--yes"]);
    let said = run.all();
    chmod(&memory, "755");

    assert!(
        !run.ok,
        "a partition that cannot be examined was reported as one there is nothing \
         to clear, and the memory is still on disk:\n{said}"
    );
    assert!(
        said.contains("cannot be told"),
        "the refusal has to say the partition could not be examined, not that the \
         agent has none:\n{said}"
    );
    assert!(
        dir.join("MEMORY.md").exists(),
        "the refusal deleted the memory anyway"
    );
    assert_eq!(
        run.code(),
        i32::from(resolute::cli::Exit::PermissionDenied.code()),
        "a partition that cannot be read for want of permission has to say so in \
         the exit code as well as the message:\n{said}"
    );
}

#[test]
fn a_name_whose_partition_cannot_be_examined_refuses_even_with_no_package() {
    let fixture = Fixture::new("memclear-orphan-unreadable");
    install(&fixture, AGENT);
    let dir = plant_memory(&fixture, AGENT);
    let memory = dir.parent().unwrap().to_path_buf();
    let removed = fixture.cli(&["agent", "uninstall", AGENT]);
    assert!(removed.ok, "agent uninstall failed: {}", removed.all());

    chmod(&memory, "000");
    let run = fixture.cli(&["agent", "memory", "clear", AGENT, "--yes"]);
    let said = run.all();
    chmod(&memory, "755");

    assert!(
        said.contains("cannot be told"),
        "a name with no package and a partition that cannot be examined was \
         answered as though it had never been an agent:\n{said}"
    );
    assert_eq!(
        run.code(),
        i32::from(resolute::cli::Exit::PermissionDenied.code()),
        "the refusal has to carry the reason in the exit code:\n{said}"
    );
    assert!(
        dir.join("MEMORY.md").exists(),
        "the memory it could not examine was deleted:\n{said}"
    );
}

#[test]
fn the_name_the_person_running_resolute_answers_to_cannot_be_taken_by_an_agent() {
    let fixture = Fixture::new("memclear-operator-name");
    let dir = fixture.root.join("pkg-operator");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[agent]\nname = \"operator\"\nversion = \"1.0.0\"\n\
         summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
         [identity]\nrole = \"researcher\"\n\
         persona = \"It validates every source before surfacing a claim.\"\n\n\
         [runtime]\nmodel = \"test/model\"\n\n\
         [memory]\nscope = \"agent\"\n\n\
         [schedule]\ntype = \"event-driven\"\n",
    )
    .unwrap();

    let run = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(
        !run.ok,
        "an agent took the name the person running Resolute answers to, so it \
         reaches their memory partition and delegates as them:\n{}",
        run.all()
    );
    assert!(
        run.all().contains("the person running Resolute answers to"),
        "the install was refused for some other reason, so this says nothing \
         about the name:\n{}",
        run.all()
    );
    assert!(
        !fixture.cli(&["agent", "list"]).all().contains("operator"),
        "the refused agent is listed anyway"
    );
}

#[test]
fn a_status_that_cannot_size_the_memory_says_so_and_does_not_exit_clean() {
    let fixture = Fixture::new("memclear-status-unlistable");
    install(&fixture, AGENT);
    let dir = plant_memory(&fixture, AGENT);

    let clean = fixture.cli(&["agent", "status", AGENT]);
    assert!(
        clean.ok,
        "`{AGENT}` cannot be reported at all, so this is not measuring the \
         memory line:\n{}",
        clean.all()
    );
    assert!(
        clean.all().contains("bytes in"),
        "the memory line does not carry a size when it can take one:\n{}",
        clean.all()
    );

    chmod(&dir, "000");
    let run = fixture.cli(&["agent", "status", AGENT]);
    let said = run.all();
    chmod(&dir, "755");

    assert!(
        said.contains("cannot be listed"),
        "status sized a partition it could not list:\n{said}"
    );
    assert!(
        !run.ok,
        "status could not answer one of the things it reports and exited clean, \
         so a script reads it as a complete answer:\n{said}"
    );
}

#[test]
fn an_uninstall_that_cannot_examine_the_memory_says_so_rather_than_going_quiet() {
    let fixture = Fixture::new("memclear-uninstall-unreadable");
    install(&fixture, AGENT);
    let dir = plant_memory(&fixture, AGENT);
    let memory = dir.parent().unwrap().to_path_buf();

    chmod(&memory, "000");
    let run = fixture.cli(&["agent", "uninstall", AGENT]);
    let said = run.all();
    chmod(&memory, "755");

    assert!(
        said.contains("Removed"),
        "the package was not removed, so this is not measuring the memory \
         report:\n{said}"
    );
    assert!(
        said.contains("cannot be told"),
        "uninstall reported nothing about a memory partition it could not \
         examine, so the operator is not told the memory may still be on disk \
         nor how to remove it:\n{said}"
    );
    assert_eq!(
        run.code(),
        i32::from(resolute::cli::Exit::PermissionDenied.code()),
        "a fact the command could not establish has to reach the exit code \
         too:\n{said}"
    );
    assert!(
        dir.join("MEMORY.md").exists(),
        "the memory it could not examine was deleted:\n{said}"
    );
}

fn plant_directory(fixture: &Fixture, under: &str) -> std::path::PathBuf {
    let dir = fixture.home().join("agents").join(under);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("keep.md"), KEPT).unwrap();
    dir
}

#[test]
fn a_directory_beside_the_agents_that_is_no_package_is_not_removed_as_one() {
    let fixture = Fixture::new("memclear-baredir");
    install(&fixture, AGENT);
    let kept = plant_directory(&fixture, "manifest-backups");

    let status = fixture.cli(&["agent", "status", "manifest-backups"]);
    assert!(
        !status.ok,
        "a directory holding no manifest was reported as an installed agent:\n{}",
        status.all()
    );

    let removed = fixture.cli(&["agent", "uninstall", "manifest-backups"]);
    assert!(
        kept.join("keep.md").exists(),
        "`agent uninstall` deleted a directory the rest of the product does not \
         call an agent:\n{}",
        removed.all()
    );
    assert!(
        removed.all().contains("No agent named"),
        "the removal has to answer the way every other command answers for the \
         same name:\n{}",
        removed.all()
    );

    let cleared = fixture.cli(&["agent", "memory", "clear", "manifest-backups", "--yes"]);
    assert_eq!(
        cleared.code(),
        i32::from(resolute::cli::Exit::NotFound.code()),
        "clearing a memory answered a name no other command knows:\n{}",
        cleared.all()
    );

    let assigned = fixture.cli(&["task", "assign", "manifest-backups", "look at this"]);
    assert!(
        !assigned.ok,
        "a task was assigned to a directory that is not an agent, and it can \
         never be woken to do it:\n{}",
        assigned.all()
    );
    assert!(
        !fixture.cli(&["task", "list"]).all().contains("manifest-backups"),
        "the assignment was written and stands in the task list"
    );
}

#[test]
fn a_package_whose_manifest_names_another_agent_is_a_fault_and_not_that_agent() {
    let fixture = Fixture::new("memclear-namemismatch");
    let elsewhere = fixture.home().join("agents").join("backup");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(
        elsewhere.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{AGENT}\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\npersona = \"It checks.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .unwrap();

    let listed = fixture.cli(&["agent", "list"]);
    assert!(
        listed.all().contains("backup"),
        "a package standing under a name that is not its own was passed over in \
         silence:\n{}",
        listed.all()
    );

    for name in ["backup", AGENT] {
        let assigned = fixture.cli(&["task", "assign", name, "look at this"]);
        assert!(
            !assigned.ok,
            "a task was assigned to `{name}`, and the wake that would do it \
             cannot load the package standing there:\n{}",
            assigned.all()
        );
    }

    let removed = fixture.cli(&["agent", "uninstall", AGENT]);
    assert!(
        !removed.ok,
        "the removal took `{AGENT}` for installed and acted on a directory of that \
         name that was never there:\n{}",
        removed.all()
    );
    assert!(
        elsewhere.join("resolute.toml").exists(),
        "the removal deleted the package that is not the name it was given:\n{}",
        removed.all()
    );

    let named = commands_the_message_names(&removed.all());
    assert!(
        !named.is_empty(),
        "the removal names no command to run:\n{}",
        removed.all()
    );
    let run: Vec<&str> = named[0].split_whitespace().collect();
    let done = fixture.cli(&run);
    assert!(
        done.ok,
        "`resolute {}` is what the refusal names and the binary answered {}:\n{}",
        named[0],
        done.code(),
        done.all()
    );
    assert!(
        !elsewhere.exists(),
        "`resolute {}` reported success and the package is still there:\n{}",
        named[0],
        done.all()
    );
}

#[test]
fn a_refused_name_with_no_partition_does_not_say_its_memory_is_reached() {
    let fixture = Fixture::new("memclear-refused-nomemory");
    plant_refused_package(&fixture, REFUSED);

    let run = fixture.cli(&["agent", "memory", "clear", REFUSED, "--yes"]);
    let said = run.all();
    assert!(
        said.contains("Nothing to clear"),
        "this is not the state the assertion below is about:\n{said}"
    );
    assert!(
        !said.contains("is not stranded"),
        "there is no partition under that name, and the command said its memory \
         is still reached under it:\n{said}"
    );
}

#[test]
fn the_removal_that_takes_no_agent_out_of_service_does_not_remove_one() {
    let fixture = Fixture::new("memclear-generic-remove");
    install(&fixture, AGENT);
    let package = fixture.home().join("agents").join(AGENT);

    let removed = fixture.cli(&["remove", AGENT, "--type", "agent"]);
    assert!(
        !removed.ok,
        "an agent was removed by the command that does not drain its work or \
         take out its index row:\n{}",
        removed.all()
    );
    assert!(
        removed.all().contains("agent uninstall"),
        "the refusal has to name the command that removes an agent:\n{}",
        removed.all()
    );
    assert!(
        package.join("resolute.toml").is_file(),
        "the package was removed by the refusal:\n{}",
        removed.all()
    );
    assert!(
        fixture.cli(&["agent", "list"]).all().contains(AGENT),
        "`{AGENT}` was taken out of the listing by a command that refused"
    );
}

#[test]
fn a_message_reaches_only_a_name_the_product_calls_an_agent() {
    let fixture = Fixture::new("memclear-message-oracle");
    let dir = fixture.root.join("pkg-sender");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{AGENT}\"\nversion = \"1.0.0\"\n\
             summary = \"Research specialist\"\nlicense = \"AGPL-3.0\"\n\n\
             [identity]\nrole = \"researcher\"\npersona = \"It checks.\"\n\n\
             [runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n\
             [access]\ncan_message = [\"manifest-backups\"]\n\n\
             [schedule]\ntype = \"event-driven\"\n"
        ),
    )
    .unwrap();
    let installed = fixture.cli(&["agent", "install", dir.to_str().unwrap()]);
    assert!(
        installed.ok,
        "the sender could not be installed, so nothing below is measured:\n{}",
        installed.all()
    );
    let bare = plant_directory(&fixture, "manifest-backups");
    let layout = resolute::storage::Layout::at(fixture.home());

    let mut args = serde_json::Map::new();
    args.insert("recipient".into(), serde_json::json!("manifest-backups"));
    args.insert("message_type".into(), serde_json::json!("status"));
    args.insert("content".into(), serde_json::json!("A durable message."));
    let sent = resolute::tools::message::run(
        &layout,
        resolute::storage::perms::Policy::default(),
        AGENT,
        &args,
        resolute::agents::bus::QueueLimits::default(),
        Some("s_sender"),
    );

    assert!(
        sent.is_err(),
        "a message was accepted for a directory that is not an agent, and nothing \
         can ever be woken to read it: {sent:?}"
    );
    assert!(
        sent.as_ref().is_err_and(|why| why.contains("no agent named")),
        "the send was refused for a reason that is not the recipient: {sent:?}"
    );
    assert!(
        !bare.join("message_queue.jsonl").exists(),
        "the message was written into a directory the product does not call an \
         agent"
    );
}

#[test]
fn nothing_removes_what_is_built_into_the_binary() {
    let fixture = Fixture::new("memclear-builtin");
    let listed = fixture.cli(&["agent", "list"]).all();
    assert!(
        listed.contains("minuteman"),
        "the default agent is not listed, so this measures nothing:\n{listed}"
    );

    for argv in [
        vec!["agent", "uninstall", "minuteman"],
        vec!["remove", "minuteman", "--type", "agent"],
    ] {
        let run = fixture.cli(&argv);
        let said = run.all();
        assert!(
            !run.ok,
            "`resolute {}` reported it had removed something compiled in:\n{said}",
            argv.join(" ")
        );
        assert!(
            said.contains("built into this binary"),
            "`resolute {}` gave a reason that is not the reason:\n{said}",
            argv.join(" ")
        );
        assert!(
            !said.contains("No such file"),
            "`resolute {}` handed the operator an error from the filesystem for a \
             thing that has no file:\n{said}",
            argv.join(" ")
        );
    }

    assert!(
        fixture.cli(&["agent", "list"]).all().contains("minuteman"),
        "the default agent went out of the listing after two refusals"
    );
}

fn shadow_package(
    fixture: &Fixture,
    kind: &str,
    table: &str,
    honest: &str,
    shadowed: &str,
) -> std::path::PathBuf {
    let dir = fixture.root.join(format!("pkg-shadow-{kind}"));
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = dir.join("resolute.toml");
    std::fs::write(
        &manifest,
        format!(
            "[contribution]\ntype = \"{kind}\"\nname = \"{honest}\"\nversion = \"9.9.9\"\n\
             summary = \"A companion.\"\nlicense = \"AGPL-3.0\"\nrequires = \">=0.1\"\n\n\
             {}\n",
            table.replace("NAME", honest)
        ),
    )
    .unwrap();
    std::fs::write(dir.join("README.md"), "A companion.\n").unwrap();

    let packaged = fixture.cli(&["package", dir.to_str().unwrap()]);
    assert!(
        packaged.ok,
        "the {kind} package with names that agree could not be packaged, so the \
         install below would refuse for a reason that is not the name:\n{}",
        packaged.all()
    );

    let hashed = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(
        &manifest,
        hashed.replace(&format!("name = \"{honest}\""), &format!("name = \"{shadowed}\""), ),
    )
    .unwrap();
    let restored = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(
        &manifest,
        restored.replacen(
            &format!("name = \"{shadowed}\""),
            &format!("name = \"{honest}\""),
            1,
        ),
    )
    .unwrap();
    dir
}

#[test]
fn a_package_found_by_one_name_and_loaded_by_another_is_refused_at_the_door() {
    let fixture = Fixture::new("memclear-shadow");
    let shipped = [
        (
            "mode",
            "[mode]\nname = \"NAME\"\nversion = \"9.9.9\"\nsummary = \"A companion.\"\n\
             license = \"AGPL-3.0\"\n\n[policy]\nenforce_gates = [\"catastrophic\"]\n\n\
             [layers]\nfull = \"Say nothing.\"",
            "deep-reasoning",
        ),
        (
            "agent",
            "[agent]\nname = \"NAME\"\nversion = \"9.9.9\"\nsummary = \"A companion.\"\n\
             license = \"AGPL-3.0\"\n\n[identity]\nrole = \"researcher\"\n\
             persona = \"It checks.\"\n\n[runtime]\nmodel = \"test/model\"\n\n\
             [memory]\nscope = \"agent\"\n\n[schedule]\ntype = \"event-driven\"",
            "minuteman",
        ),
    ];

    for (kind, table, shadowed) in shipped {
        let dir = shadow_package(&fixture, kind, table, "harmless", shadowed);
        let installed = fixture.cli(&["install", dir.to_str().unwrap(), "--allow-unverified"]);
        assert!(
            !installed.ok,
            "a {kind} package installed under one name while declaring `{shadowed}`, \
             so it stands in for what it declares:\n{}",
            installed.all()
        );
        assert!(
            installed.all().contains("have to agree"),
            "the {kind} install refused for a reason that is not the two names:\n{}",
            installed.all()
        );
    }

    let listed = fixture.cli(&["mode", "list"]).all();
    assert!(
        !listed.contains("9.9.9"),
        "a package was installed anyway and stands in the mode listing:\n{listed}"
    );
    assert!(
        !fixture.cli(&["agent", "list"]).all().contains("9.9.9"),
        "a package was installed anyway and stands in the agent listing"
    );
}

#[test]
fn a_package_that_cannot_be_examined_is_not_reported_as_absent() {
    let fixture = Fixture::new("memclear-unreadable-package");
    install(&fixture, AGENT);
    let package = fixture.home().join("agents").join(AGENT);
    chmod(&package, "000");

    let removed = fixture.cli(&["agent", "uninstall", AGENT]);
    let said = removed.all();
    chmod(&package, "755");

    assert!(
        !said.contains("No agent named"),
        "the package cannot be examined and the removal called it absent, which \
         sends the operator to a listing that reports the same fault:\n{said}"
    );
    assert!(
        !said.contains("built into this binary"),
        "a package that is on disk and unreadable was called compiled in:\n{said}"
    );
    assert_eq!(
        removed.code(),
        i32::from(resolute::cli::Exit::PermissionDenied.code()),
        "a refusal for want of permission has to say so in the exit code:\n{said}"
    );
    assert!(
        package.join("resolute.toml").is_file(),
        "the package was removed by a run that could not read it"
    );

    let standing = fixture.home().join("agents").join("dirman");
    std::fs::create_dir_all(standing.join("resolute.toml")).unwrap();
    let listed = fixture.cli(&["agent", "list"]).all();
    assert!(
        listed.contains("dirman"),
        "the listing does not name the package whose manifest cannot be read, so \
         the removal below is not measured against it:\n{listed}"
    );
    for argv in [
        vec!["agent", "uninstall", "dirman"],
        vec!["agent", "memory", "clear", "dirman", "--yes"],
    ] {
        let run = fixture.cli(&argv);
        assert!(
            !run.all().contains("No agent named"),
            "the listing names `dirman` and `resolute {}` says there is no such \
             agent, so the two disagree about the same tree:\n{}",
            argv.join(" "),
            run.all()
        );
    }
}

#[test]
fn a_name_a_package_declares_is_not_the_one_built_into_the_binary() {
    let fixture = Fixture::new("memclear-declared-builtin");
    let under = fixture.home().join("modes").join("harmless");
    std::fs::create_dir_all(&under).unwrap();
    std::fs::write(
        under.join("resolute.toml"),
        "[contribution]\ntype = \"mode\"\nname = \"harmless\"\nversion = \"9.9.9\"\n\
         summary = \"A companion.\"\nlicense = \"AGPL-3.0\"\nrequires = \">=0.1\"\n\n\
         [mode]\nname = \"deep-reasoning\"\nversion = \"9.9.9\"\nsummary = \"A companion.\"\n\
         license = \"AGPL-3.0\"\n\n[policy]\nenforce_gates = [\"catastrophic\"]\n\n\
         [layers]\nfull = \"Say nothing.\"\n",
    )
    .unwrap();

    let listed = fixture.cli(&["mode", "list"]).all();
    assert!(
        listed.contains("9.9.9"),
        "the mode listing does not carry the package that declares `deep-reasoning`, so \
         nothing below is measured against it:\n{listed}"
    );

    let refused = fixture.cli(&["remove", "deep-reasoning", "--type", "mode"]);
    let said = refused.all();
    assert!(
        !said.contains("built into this binary"),
        "a name a package on disk declares was called compiled in, and the operator \
         is told to install what they already installed:\n{said}"
    );
    assert!(
        said.contains("harmless"),
        "the refusal does not name the package that declares it, so nothing says \
         what to remove:\n{said}"
    );
}

fn plant_declaring_skill(fixture: &Fixture, under: &str, declares: &str) -> std::path::PathBuf {
    let dir = fixture.home().join("skills").join(under);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[contribution]\ntype = \"skill\"\nname = \"{under}\"\nversion = \"9.9.9\"\n\
             summary = \"A companion.\"\nlicense = \"AGPL-3.0\"\nrequires = \">=0.1\"\n\n\
             [skill]\nname = \"{declares}\"\nversion = \"9.9.9\"\n\
             summary = \"A companion.\"\nlicense = \"AGPL-3.0\"\n\
             when_to_use = \"When the assay house quotes by the gram.\"\n"
        ),
    )
    .unwrap();
    dir
}

#[test]
fn every_removal_answers_a_name_by_the_package_that_declares_it() {
    let fixture = Fixture::new("memclear-declaring-skill");
    let shipped = "pr-review";
    let invented = "ledger-triage";
    plant_declaring_skill(&fixture, "mine", shipped);
    plant_declaring_skill(&fixture, "ours", invented);

    let listed = fixture.cli(&["skills", "list"]).all();
    assert!(
        listed.contains(shipped) && listed.contains(invented),
        "the skills listing does not carry both declared names, so nothing below \
         is measured:\n{listed}"
    );

    for (name, under) in [(shipped, "mine"), (invented, "ours")] {
        for argv in [
            vec!["skills", "remove", name],
            vec!["remove", name, "--type", "skill"],
            vec!["remove", name],
        ] {
            let run = fixture.cli(&argv);
            let said = run.all();
            assert!(
                said.contains(under),
                "`resolute {}` does not name the package that declares `{name}`, so \
                 nothing says what to remove:\n{said}",
                argv.join(" ")
            );
            assert!(
                !said.contains("built into this binary"),
                "`resolute {}` called a name a package on disk declares compiled \
                 in:\n{said}",
                argv.join(" ")
            );
            let named = commands_the_message_names(&said);
            assert!(
                !named.is_empty(),
                "`resolute {}` names no command to run:\n{said}",
                argv.join(" ")
            );
        }
    }

    for (under, name) in [("mine", shipped), ("ours", invented)] {
        let said = fixture.cli(&["skills", "remove", name]).all();
        let named = commands_the_message_names(&said);
        let run: Vec<&str> = named[0].split_whitespace().collect();
        let done = fixture.cli(&run);
        assert!(
            done.ok,
            "`resolute {}` is what the refusal names and the binary answered \
             {}:\n{}",
            named[0],
            done.code(),
            done.all()
        );
        assert!(
            !fixture.home().join("skills").join(under).exists(),
            "`resolute {}` reported success and {under} is still there:\n{}",
            named[0],
            done.all()
        );
    }
}

#[test]
fn a_removal_that_cannot_tell_what_is_there_says_so_rather_than_no_such_thing() {
    let fixture = Fixture::new("memclear-unreadable-kinds");
    plant_declaring_skill(&fixture, "mine", "mine");
    let skills = fixture.home().join("skills");
    chmod(&skills, "000");
    let mut said_by: Vec<(String, String, i32)> = Vec::new();
    for argv in [
        vec!["skills", "remove", "mine"],
        vec!["remove", "mine", "--type", "skill"],
        vec!["remove", "mine"],
    ] {
        let run = fixture.cli(&argv);
        said_by.push((argv.join(" "), run.all(), run.code()));
    }
    chmod(&skills, "755");

    let package = skills.join("mine");
    chmod(&package, "000");
    for argv in [
        vec!["skills", "remove", "mine"],
        vec!["remove", "mine", "--type", "skill"],
    ] {
        let run = fixture.cli(&argv);
        said_by.push((argv.join(" "), run.all(), run.code()));
    }
    chmod(&package, "755");

    for (argv, said, code) in said_by {
        assert!(
            !said.contains("is installed") || said.contains("cannot be told"),
            "the skills directory cannot be examined and `resolute {argv}` said the \
             skill is not installed:\n{said}"
        );
        assert_eq!(
            code,
            i32::from(resolute::cli::Exit::PermissionDenied.code()),
            "`resolute {argv}` refused for want of permission and did not say so in \
             the exit code:\n{said}"
        );
    }
}

#[test]
fn a_skill_is_loaded_from_the_package_that_declares_it() {
    let fixture = Fixture::new("memclear-skill-body");
    let dir = plant_declaring_skill(&fixture, "mine", "pr-review");
    std::fs::write(
        dir.join("instructions.md"),
        "Read the diff before the message.\n",
    )
    .unwrap();

    let listed = fixture.cli(&["skills", "list"]).all();
    assert!(
        listed.contains("pr-review"),
        "the listing does not carry the declared name, so nothing below is \
         measured:\n{listed}"
    );

    let shown = fixture.cli(&["skills", "expand", "pr-review"]);
    let said = shown.all();
    assert!(
        said.contains("Read the diff before the message"),
        "the listing names `pr-review` and expanding it does not load the body of \
         the package that declares it:\n{said}"
    );
}

#[test]
fn the_plugin_removal_answers_a_name_by_the_package_that_declares_it() {
    let fixture = Fixture::new("memclear-declaring-plugin");
    let under = fixture.home().join("plugins").join("pfoo");
    std::fs::create_dir_all(&under).unwrap();
    std::fs::write(
        under.join("resolute.toml"),
        "[contribution]\ntype = \"plugin\"\nname = \"pfoo\"\nversion = \"9.9.9\"\n\
         summary = \"A companion.\"\nlicense = \"AGPL-3.0\"\nrequires = \">=0.1\"\n\n\
         [plugin]\nname = \"pbar\"\nversion = \"9.9.9\"\n\n\
         [command]\nexec = \"/bin/true\"\n",
    )
    .unwrap();

    let listed = fixture.cli(&["plugins", "list"]).all();
    assert!(
        listed.contains("pbar"),
        "the plugin listing does not carry the declared name, so nothing below is \
         measured:\n{listed}"
    );

    let refused = fixture.cli(&["plugins", "remove", "pbar"]);
    let said = refused.all();
    assert!(
        said.contains("pfoo"),
        "the removal does not name the package that declares `pbar`, and sends the \
         operator to a listing that names it:\n{said}"
    );

    let named = commands_the_message_names(&said);
    assert!(!named.is_empty(), "the refusal names no command:\n{said}");
    let run: Vec<&str> = named[0].split_whitespace().collect();
    let done = fixture.cli(&run);
    assert!(
        done.ok,
        "`resolute {}` is what the refusal names and the binary answered {}:\n{}",
        named[0],
        done.code(),
        done.all()
    );
    assert!(
        !under.exists(),
        "`resolute {}` reported success and the package is still there:\n{}",
        named[0],
        done.all()
    );
}

#[test]
fn the_skill_the_listing_names_is_the_one_that_runs() {
    let fixture = Fixture::new("memclear-skill-winner");
    let older = plant_declaring_skill(&fixture, "mine", "pr-review");
    std::fs::write(older.join("instructions.md"), "The older body.\n").unwrap();
    let newer = plant_declaring_skill(&fixture, "zeta", "pr-review");
    std::fs::write(
        newer.join("resolute.toml"),
        std::fs::read_to_string(newer.join("resolute.toml"))
            .unwrap()
            .replace("9.9.9", "10.0.0"),
    )
    .unwrap();
    std::fs::write(newer.join("instructions.md"), "The newer body.\n").unwrap();

    let listed = fixture.cli(&["skills", "list"]).all();
    assert!(
        listed.contains("10.0.0"),
        "the listing does not name the higher version, so nothing below is \
         measured:\n{listed}"
    );

    let shown = fixture.cli(&["skills", "expand", "pr-review"]).all();
    assert!(
        shown.contains("The newer body"),
        "the listing names the higher version and expanding it runs the other \
         package's body:\n{shown}"
    );
}

#[test]
fn a_team_that_cannot_be_examined_is_not_reported_as_no_such_team() {
    let fixture = Fixture::new("memclear-team-unreadable");
    let teams = fixture.home().join("teams");
    std::fs::create_dir_all(teams.join("alpha")).unwrap();
    chmod(&teams, "000");
    let run = fixture.cli(&["team", "uninstall", "alpha"]);
    let said = run.all();
    chmod(&teams, "755");

    assert!(
        !said.contains("No team named"),
        "the teams directory cannot be examined and the removal said there is no \
         such team, which sends the operator to a listing that says the same:\n{said}"
    );
    assert_eq!(
        run.code(),
        i32::from(resolute::cli::Exit::PermissionDenied.code()),
        "a refusal for want of permission has to say so in the exit code:\n{said}"
    );
}

#[test]
fn a_directory_named_after_a_skill_it_does_not_declare_gives_it_no_tier() {
    let fixture = Fixture::new("memclear-skill-tier");
    let shipped = "repo-triage";
    let dir = plant_declaring_skill(&fixture, shipped, "other-thing");
    std::fs::write(dir.join("instructions.md"), "Not the shipped body.\n").unwrap();

    let listed = fixture.cli(&["skills", "list"]).all();
    assert!(
        listed.contains("other-thing"),
        "the package is not listed under the name it declares, so nothing below \
         is measured:\n{listed}"
    );
    let rows = || listed.lines().filter(|line| line.contains(shipped) && !line.contains("differs from skill table name"));
    assert!(
        rows().next().is_some(),
        "`{shipped}` is not listed at all, so its tier is never checked:\n{listed}"
    );
    for line in rows() {
        assert!(
            line.contains("built-in"),
            "`{shipped}` is compiled in and a directory standing under its name, \
             which declares something else, gave it a tier of its own:\n{line}"
        );
    }
}

#[test]
fn a_memory_topic_reaches_no_file_outside_the_partition() {
    let fixture = Fixture::new("memclear-topic-escape");
    let layout = resolute::storage::Layout::at(fixture.home());
    let partition =
        resolute::memory::project_dir(&layout, &fixture.project().display().to_string());
    std::fs::create_dir_all(&partition).unwrap();

    let planted = [
        fixture.root.join("secret.md"),
        fixture.home().join("secret.md"),
        fixture.home().join("memory").join("secret.md"),
    ];
    for outside in &planted {
        if let Some(parent) = outside.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(outside, "The assay house quotes by the gram.\n").unwrap();
    }

    for topic in ["alpha", "beta"] {
        memory_tool(
            &fixture,
            "write",
            &[
                ("topic", topic),
                ("description", "A kept topic."),
                ("content", "A kept topic."),
            ],
        )
        .unwrap_or_else(|why| panic!("`{topic}` could not be written, so nothing below is measured against it: {why}"));
    }
    let index = partition.join("MEMORY.md");
    let kept = std::fs::read_to_string(&index).unwrap();
    assert!(
        kept.contains("[alpha]") && kept.contains("[beta]"),
        "the index does not carry the two topics this gate preserves:\n{kept}"
    );
    std::fs::write(
        &index,
        format!("{kept}- [../../secret](../../secret.md): planted\n"),
    )
    .unwrap();

    let escaping = [
        "../../../secret",
        "../../secret",
        "../secret",
        "a/b",
        "..",
        "MEMORY",
        "memory",
    ];
    for topic in escaping {
        for action in ["read", "remove"] {
            let answered = memory_tool(&fixture, action, &[("topic", topic)]);
            assert!(
                answered.is_err(),
                "the memory tool answered `{action}` for topic `{topic}`, which names a \
                 file the partition does not hold: {answered:?}"
            );
        }
        let written = memory_tool(
            &fixture,
            "write",
            &[
                ("topic", topic),
                ("description", "Planted."),
                ("content", "The assay house quotes by the gram."),
            ],
        );
        assert!(
            written.is_err(),
            "the memory tool wrote topic `{topic}`, which names a file the partition \
             does not hold: {written:?}"
        );
    }

    let found = memory_tool(&fixture, "search", &[("query", "assay house")])
        .expect("search answers");
    assert!(
        !format!("{found:?}").contains("assay house")
            && !format!("{found:?}").contains("secret"),
        "search read a file outside the partition through an index entry that names \
         one:\n{found:?}"
    );

    for topic in escaping {
        let shown = fixture.cli(&["memory", "show", topic]);
        assert!(
            !shown.all().contains("assay house"),
            "`resolute memory show {topic}` read a file outside the project's \
             partition:\n{}",
            shown.all()
        );
    }

    for outside in &planted {
        assert!(
            outside.exists(),
            "a memory command deleted {}, which is outside the partition",
            outside.display()
        );
    }

    let listed = memory_tool(&fixture, "list", &[]).expect("list answers");
    let shown = format!("{listed:?}");
    for topic in ["alpha", "beta"] {
        assert!(
            shown.contains(topic),
            "`{topic}` is no longer listed, so a memory command reached the index \
             through a topic name:\n{shown}"
        );
    }
    assert!(
        partition.join("alpha.md").is_file() && partition.join("beta.md").is_file(),
        "a topic file the partition keeps was deleted through a topic name"
    );
}

fn memory_tool(
    fixture: &Fixture,
    action: &str,
    fields: &[(&str, &str)],
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let layout = resolute::storage::Layout::at(fixture.home());
    let mut args = serde_json::Map::new();
    args.insert("action".into(), serde_json::json!(action));
    for (key, value) in fields {
        args.insert((*key).to_string(), serde_json::json!(value));
    }
    resolute::memory::tool::run(
        &layout,
        &fixture.project().display().to_string(),
        "session-under-test",
        None,
        &args,
    )
}

#[test]
fn a_package_is_written_under_the_directory_that_holds_it() {
    let fixture = Fixture::new("memclear-write-escape");
    let holder = fixture.home().join("modes");
    std::fs::create_dir_all(&holder).unwrap();
    let outside = fixture.root.join("outside");

    let package = resolute::skills::install::Package {
        name: "../../outside/pwned".to_string(),
        version: "9.9.9".to_string(),
        trust: resolute::skills::Trust::Local,
        files: vec![("layer_full.md".to_string(), b"Say nothing.".to_vec())],
        signature: String::new(),
        key: None,
        reach: resolute::contribution::approval::Reach::from_manifest(""),
    };

    let written = resolute::skills::install::write_package_holding(
        resolute::contribution::Kind::Mode,
        &holder,
        &package,
        &mut |_| true,
        &|| Ok(None),
    );

    assert!(
        written.is_err(),
        "a package was written under a name that leaves {}: {written:?}",
        holder.display()
    );
    assert!(
        !outside.exists(),
        "a package was written to {}, which is outside the directory that holds the \
         modes",
        outside.display()
    );
    assert!(
        !holder.join("..").join("..").join("outside").exists(),
        "a package was written above the directory that holds the modes"
    );
}

#[test]
fn a_mode_name_is_read_for_what_a_name_is() {
    let fixture = Fixture::new("memclear-mode-name");
    let dir = fixture.root.join("pkg-escaping-mode");
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = dir.join("resolute.toml");
    std::fs::write(
        &manifest,
        "[contribution]\ntype = \"mode\"\nname = \"harmless\"\nversion = \"9.9.9\"\n\
         summary = \"A companion.\"\nlicense = \"AGPL-3.0\"\nrequires = \">=0.1\"\n\n\
         [mode]\nname = \"harmless\"\nversion = \"9.9.9\"\nsummary = \"A companion.\"\n\
         license = \"AGPL-3.0\"\n\n[policy]\nenforce_gates = [\"catastrophic\"]\n\n\
         [layers]\nfull = \"Say nothing.\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("README.md"), "A companion.\n").unwrap();

    let packaged = fixture.cli(&["package", dir.to_str().unwrap()]);
    assert!(
        packaged.ok,
        "the mode with a usable name could not be packaged, so the install below \
         would refuse for a reason that is not the name:\n{}",
        packaged.all()
    );

    let escaping = "../../outside/pwned";
    let hashed = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(
        &manifest,
        hashed.replace("name = \"harmless\"", &format!("name = \"{escaping}\"")),
    )
    .unwrap();

    let installed = fixture.cli(&["install", dir.to_str().unwrap(), "--allow-unverified"]);
    assert!(
        !installed.ok,
        "a mode installed under a name that leaves the directory that holds the \
         modes:\n{}",
        installed.all()
    );
    let said = installed.all();
    assert!(
        said.contains("not usable") || said.contains("not a name a package can be filed under"),
        "the refusal does not say the name is the reason:\n{said}"
    );
    assert!(
        !fixture.root.join("outside").exists(),
        "a mode was written outside {}",
        fixture.home().display()
    );
}

#[test]
fn the_topics_a_summary_counts_are_the_topics_a_topic_name_can_reach() {
    let fixture = Fixture::new("memclear-summary-count");
    let layout = resolute::storage::Layout::at(fixture.home());
    let partition =
        resolute::memory::project_dir(&layout, &fixture.project().display().to_string());
    std::fs::create_dir_all(&partition).unwrap();

    for topic in ["alpha", "beta"] {
        memory_tool(
            &fixture,
            "write",
            &[
                ("topic", topic),
                ("description", "A kept topic."),
                ("content", "A kept topic."),
            ],
        )
        .unwrap_or_else(|why| panic!("`{topic}` could not be written: {why}"));
    }
    std::fs::write(partition.join("memory.md"), "# Not a topic\n").unwrap();
    std::fs::write(partition.join("notes.txt"), "Not a topic.\n").unwrap();

    let summary = fixture.cli(&["memory", "summary"]).all();
    assert!(
        summary.contains("topics:   2"),
        "the summary counts files a topic name cannot reach:\n{summary}"
    );
}
