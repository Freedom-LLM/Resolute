mod common;

use common::Fixture;

const OUTSIDE: &str = "outside";

const NOT_FOUND: i32 = 5;

const SPELLINGS: &[&str] = &[
    "../memory",
    "../../etc",
    "./mine",
    "mine/",
    "a/b",
    "..",
    ".",
    "",
];

const HELD: &str = "[held]\n";

const A_SKILL: &str = "[contribution]\ntype = \"skill\"\nname = \"mine\"\nversion = \"1.0.0\"\n\
                       summary = \"A companion.\"\nlicense = \"AGPL-3.0\"\nrequires = \">=0.1\"\n\n\
                       [skill]\nname = \"mine\"\nversion = \"1.0.0\"\n\
                       summary = \"A companion.\"\nlicense = \"AGPL-3.0\"\n";

struct Removal {
    argv: &'static [&'static str],
    home: &'static str,
    refuses: &'static str,
    manifest: &'static str,
}

const REMOVALS: &[Removal] = &[
    Removal {
        argv: &["agent", "uninstall"],
        home: "agents",
        refuses: "No agent named",
        manifest: HELD,
    },
    Removal {
        argv: &["team", "uninstall"],
        home: "teams",
        refuses: "No team named",
        manifest: HELD,
    },
    Removal {
        argv: &["skills", "remove"],
        home: "skills",
        refuses: "No skill named",
        manifest: HELD,
    },
    Removal {
        argv: &["plugins", "remove"],
        home: "plugins",
        refuses: "No plugin named",
        manifest: HELD,
    },
    Removal {
        argv: &["remove", "--type", "skill"],
        home: "skills",
        refuses: "Nothing named",
        manifest: A_SKILL,
    },
];

fn plant(fixture: &Fixture, under: &str, manifest: &str) -> std::path::PathBuf {
    let dir = fixture.home().join(under).join("mine");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("resolute.toml"), manifest).unwrap();
    dir
}

#[test]
fn no_removal_reaches_a_directory_that_is_not_a_child_of_the_one_it_names() {
    let fixture = Fixture::new("named-directory");
    let outside = fixture.root.join(OUTSIDE);
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("file"), "kept").unwrap();
    let memory = fixture.home().join("memory").join("agent_scout");
    std::fs::create_dir_all(&memory).unwrap();
    std::fs::write(memory.join("MEMORY.md"), "kept").unwrap();

    let mut checked = 0;
    for removal in REMOVALS {
        let held = plant(&fixture, removal.home, removal.manifest);
        for spelling in SPELLINGS
            .iter()
            .copied()
            .chain(std::iter::once(outside.to_str().unwrap()))
        {
            let mut argv: Vec<&str> = removal.argv.to_vec();
            argv.push(spelling);
            let run = fixture.cli(&argv);
            checked += 1;
            assert!(
                run.all().contains(removal.refuses),
                "`resolute {}` was taken for something it could remove rather than \
                 refused:\n{}",
                argv.join(" "),
                run.all()
            );
            assert_eq!(
                run.code(),
                NOT_FOUND,
                "`resolute {}` answered a name nothing stands under with an exit code \
                 that is not the one the other removals answer it with:\n{}",
                argv.join(" "),
                run.all()
            );
            assert!(
                outside.join("file").exists(),
                "`{spelling}` reached a directory outside the one the command \
                 names, and it was deleted"
            );
            assert!(
                memory.join("MEMORY.md").exists(),
                "`{spelling}` reached the memory tree and deleted it"
            );
            assert!(
                held.exists(),
                "`{spelling}` removed something the command does not name"
            );
        }

        let mut argv: Vec<&str> = removal.argv.to_vec();
        argv.push("mine");
        let removed = fixture.cli(&argv);
        assert!(
            removed.ok,
            "the refusals above also refused the name that is a child:\n{}",
            removed.all()
        );
        assert!(
            !held.exists(),
            "`resolute {}` reported success and the directory is still there:\n{}",
            argv.join(" "),
            removed.all()
        );
    }

    assert_eq!(
        checked,
        REMOVALS.len() * (SPELLINGS.len() + 1),
        "not every command was tried with every spelling"
    );
}

#[test]
fn control_a_child_is_named_and_anything_else_is_not() {
    let base = std::path::Path::new("/tmp/rt/agents");
    assert_eq!(
        resolute::storage::child_named(base, "scout"),
        Some(base.join("scout")),
        "an ordinary name is a child"
    );
    for refused in SPELLINGS.iter().copied().chain([
        "/tmp/anywhere",
        "scout/..",
        ".//scout",
        "//",
        "/",
    ]) {
        assert_eq!(
            resolute::storage::child_named(base, refused),
            None,
            "`{refused}` was taken for a child of {}",
            base.display()
        );
    }
}

#[test]
fn every_file_an_agent_keeps_is_named_under_the_directory_that_holds_the_agents() {
    let fixture = Fixture::new("named-agent-files");
    let layout = resolute::storage::Layout::at(fixture.home());
    let agents = layout.agents();
    std::fs::create_dir_all(&agents).unwrap();

    assert_eq!(
        resolute::agents::identity::install_dir(&layout, "scout"),
        Some(agents.join("scout")),
        "an ordinary agent name does not reach its own package"
    );
    assert_eq!(
        resolute::agents::bus::queue_path(&layout, "scout"),
        Some(
            agents
                .join("scout")
                .join(resolute::agents::bus::QUEUE_FILE)
        ),
        "an ordinary agent name does not reach its own message queue"
    );

    let outside = fixture.root.join(OUTSIDE);
    std::fs::create_dir_all(&outside).unwrap();
    let escapes: Vec<String> = SPELLINGS
        .iter()
        .map(|s| (*s).to_string())
        .chain(std::iter::once(
            format!("../{OUTSIDE}/reached"),
        ))
        .chain(std::iter::once(outside.display().to_string()))
        .collect();

    for spelling in &escapes {
        assert_eq!(
            resolute::agents::identity::install_dir(&layout, spelling),
            None,
            "`{spelling}` was taken for an agent package under {}",
            agents.display()
        );
        assert_eq!(
            resolute::agents::bus::queue_path(&layout, spelling),
            None,
            "`{spelling}` was taken for a message queue under {}",
            agents.display()
        );

        resolute::agents::notices::raise(
            &layout,
            spelling,
            "at the wake threshold",
            resolute::storage::perms::Policy::default(),
        );
        assert!(
            resolute::agents::notices::take_for(
                &layout,
                spelling,
                resolute::storage::perms::Policy::default()
            ).unwrap()
            .is_empty(),
            "`{spelling}` was filed a governance flag under a name no agent stands under"
        );
    }

    let strays: Vec<String> = std::fs::read_dir(&outside)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        strays.is_empty(),
        "an agent's own files were written to {}, which is outside the directory that \
         holds the agents: {strays:?}",
        outside.display()
    );
}
