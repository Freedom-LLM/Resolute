mod common;

use common::Fixture;

const HOSTILE: &[&str] = &[
    "../escaped",
    "../../escaped",
    "./escaped",
    "a/b",
    "..",
    ".",
    "",
];

fn outside(fixture: &Fixture) -> std::path::PathBuf {
    fixture.root.join("outside")
}

#[test]
fn a_package_declaring_a_name_that_is_not_one_installs_nowhere() {
    let fixture = Fixture::new("declared-name");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    let escape = outside(&fixture);
    std::fs::create_dir_all(&escape).unwrap();
    std::fs::write(escape.join("kept"), "kept").unwrap();

    for spelling in HOSTILE {
        let dir = fixture.root.join("pkg");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("resolute.toml"),
            format!(
                "[contribution]\ntype = \"agent\"\nname = \"{spelling}\"\n\
                 version = \"1.0.0\"\nsummary = \"A probe.\"\n\
                 license = \"AGPL-3.0\"\nrequires = \">=0.1\"\n\n\
                 [agent]\nname = \"scout\"\nversion = \"1.0.0\"\n\
                 summary = \"A probe.\"\nlicense = \"AGPL-3.0\"\n\n\
                 [identity]\nrole = \"researcher\"\npersona = \"It checks.\"\n\n\
                 [memory]\nscope = \"agent\"\n\n\
                 [schedule]\ntype = \"event-driven\"\n"
            ),
        )
        .unwrap();

        let run = fixture.cli(&["install", dir.to_str().unwrap()]);
        assert!(
            !run.ok,
            "a package declaring `{spelling}` installed, so the name it was filed \
             under is not a name:\n{}",
            run.all()
        );
        let said = run.all();
        assert!(
            said.contains("not a name a package can be filed under")
                || said.contains("missing required field `contribution.name`"),
            "`{spelling}` was refused for some other reason, so nothing here says \
             the name was read:\n{said}"
        );
        assert!(
            escape.join("kept").exists(),
            "`{spelling}` reached a directory outside the Resolute home"
        );
        assert!(
            !fixture.root.join("escaped").exists()
                && !fixture.home().join("escaped").exists(),
            "`{spelling}` wrote a package outside the directory that holds its kind"
        );
    }
}

#[test]
fn control_a_package_declaring_a_name_installs_under_it() {
    let fixture = Fixture::new("declared-name-ok");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    let dir = fixture.root.join("pkg-ok");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("resolute.toml"),
        "[contribution]\ntype = \"agent\"\nname = \"scout\"\nversion = \"1.0.0\"\n\
         summary = \"A probe.\"\nlicense = \"AGPL-3.0\"\nrequires = \">=0.1\"\n\n\
         [agent]\nname = \"scout\"\nversion = \"1.0.0\"\n\
         summary = \"A probe.\"\nlicense = \"AGPL-3.0\"\n\n\
         [identity]\nrole = \"researcher\"\npersona = \"It checks.\"\n\n\
         [memory]\nscope = \"agent\"\n\n\
         [schedule]\ntype = \"event-driven\"\n",
    )
    .unwrap();

    let run = fixture.cli(&["install", dir.to_str().unwrap()]);
    assert!(
        !run.all().contains("not a name a package can be filed under"),
        "a package declaring a real name was refused for its name, so the refusals \
         above prove nothing:\n{}",
        run.all()
    );
    assert!(
        run.all().contains("signature"),
        "a real name did not reach the check that comes after the name, so this \
         does not show the name was read and accepted:\n{}",
        run.all()
    );
}

#[test]
fn a_session_id_that_is_not_one_is_refused_where_it_would_be_written_through() {
    let fixture = Fixture::new("session-id");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"test/model\"\n");
    let escape = outside(&fixture);
    std::fs::create_dir_all(&escape).unwrap();
    std::fs::write(escape.join("kept"), "kept").unwrap();

    for spelling in HOSTILE {
        let run = fixture.cli(&["undo", "1", "--session", spelling]);
        let said = run.all();
        assert!(!run.ok, "`{spelling}` was taken for a session id:\n{said}");
        assert!(
            said.contains("is not a session id"),
            "`{spelling}` was refused for some other reason, so nothing here says \
             the id was read for what an id is:\n{said}"
        );
        assert!(
            escape.join("kept").exists(),
            "`{spelling}` reached a directory outside the Resolute home"
        );
    }
    assert!(
        !fixture.root.join("escaped").exists(),
        "a session id that is not one created a directory outside the home"
    );
}
