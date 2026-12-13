mod common;

use common::{FakeProvider, Fixture, Reply};

const A_LONG_NAME: &str = "a-name-far-longer-than-any-column-would-have-held";

fn a_skill_called(fixture: &Fixture, name: &str) {
    let dir = fixture.home().join("skills").join(name);
    std::fs::create_dir_all(&dir).expect("a skill directory");
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[skill]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
             summary = \"a summary\"\nwhen_to_use = \"When the column is narrow.\"\n\
             license = \"MIT\"\n"
        ),
    )
    .expect("a skill manifest");
    std::fs::write(dir.join("instructions.md"), "# Instructions\n\nAnswer once.\n").expect("instructions");
}

fn an_agent_called(fixture: &Fixture, name: &str) {
    let dir = fixture.home().join("agents").join(name);
    std::fs::create_dir_all(&dir).expect("an agent directory");
    std::fs::write(
        dir.join("resolute.toml"),
        format!(
            "[agent]\nname = \"{name}\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\n\
             summary = \"Answers in one turn.\"\n\
             [identity]\nrole = \"answers\"\npersona = \"You answer once.\"\n\
             [memory]\nscope = \"agent\"\n\
             [schedule]\ntype = \"event-driven\"\n\
             [runtime]\nallowed_tools = []\n\
             [access]\nprojects = [{project:?}]\n",
            project = fixture.project().display().to_string()
        ),
    )
    .expect("an agent manifest");
}

fn column_of(line: &str, marker: &str) -> Option<usize> {
    line.find(marker).map(|at| unicode_width::UnicodeWidthStr::width(&line[..at]))
}

#[test]
fn a_prompt_category_longer_than_its_column_does_not_move_the_ones_beside_it() {
    let fixture = Fixture::new("widthsprompt");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"probe/model\"\n");
    for (name, category) in [("short", "General"), ("漢字漢字漢字漢字", "漢字漢字漢字漢字漢字漢字漢字")] {
        let made = fixture.cli(&[
            "prompt", "new", name, "--category", category, "--body", "the first line",
        ]);
        assert!(made.ok, "{}", made.all());
    }

    let listed = fixture.cli(&["prompt", "list"]);
    assert!(listed.ok, "{}", listed.all());
    assert!(
        listed.all().contains("漢字漢字"),
        "the long category never reached the listing:\n{}",
        listed.all()
    );
    let starts = |line: &str| -> Vec<usize> {
        let mut out = Vec::new();
        let mut previous = ' ';
        for (byte, c) in line.char_indices() {
            let at = unicode_width::UnicodeWidthStr::width(&line[..byte]);
            if previous == ' ' && c != ' ' {
                out.push(at);
            }
            previous = c;
        }
        out
    };
    let mut rows = listed
        .stdout
        .lines()
        .skip_while(|line| !line.trim_start().starts_with("ID "));
    let heading = rows.next().expect("the listing has a heading row");
    let wanted: Vec<usize> = starts(heading).into_iter().take(4).collect();
    assert_eq!(wanted.len(), 4, "the heading has fewer columns than expected: {heading}");
    let mut seen = 0;
    for row in rows.filter(|row| !row.trim().is_empty()) {
        seen += 1;
        assert_eq!(
            starts(row).into_iter().take(4).collect::<Vec<_>>(),
            wanted,
            "a row's columns do not start where the heading's do, so a long category \
             pushes every value after it under the wrong heading:\n{heading}\n{row}"
        );
    }
    assert!(seen > 1, "the listing printed fewer than two rows:\n{}", listed.stdout);
}

#[test]
fn a_skill_name_longer_than_its_column_does_not_move_what_follows_it() {
    let fixture = Fixture::new("widthsskills");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"probe/model\"\n");
    a_skill_called(&fixture, A_LONG_NAME);

    let listed = fixture.cli(&["skills", "list"]);
    assert!(listed.ok, "{}", listed.all());
    assert!(
        listed.stdout.contains(A_LONG_NAME),
        "the long-named skill never reached the listing, so the rows below are all \
         short ones and this measures nothing:\n{}",
        listed.stdout
    );
    let rows: Vec<&str> = listed
        .stdout
        .lines()
        .filter(|line| {
            line.starts_with("  ") && !line.starts_with("      ") && line.contains('[')
        })
        .collect();
    assert!(
        rows.len() > 2,
        "the listing did not print rows to compare:\n{}",
        listed.stdout
    );
    let first = column_of(rows[0], "[").expect("a tier on the first row");
    for row in &rows {
        assert_eq!(
            column_of(row, "["),
            Some(first),
            "a row's tier does not stand where the others do, so a long name pushes \
             everything after it out of line:\n{}",
            listed.stdout
        );
    }
}

#[test]
fn a_skill_search_and_a_refresh_hold_their_columns_against_a_long_name() {
    let fixture = Fixture::new("widthssearch");
    fixture.write_config("[model]\nbackend = \"custom\"\nid = \"probe/model\"\n");
    a_skill_called(&fixture, A_LONG_NAME);

    let searched = fixture.cli(&["skills", "search", "e"]);
    assert!(searched.ok, "{}", searched.all());
    assert!(
        searched.stdout.contains(A_LONG_NAME),
        "the long-named skill never reached the search:\n{}",
        searched.stdout
    );
    let heading = searched
        .stdout
        .lines()
        .find(|line| line.starts_with("SKILL"))
        .expect("the search prints a heading");
    let rows: Vec<&str> = searched
        .stdout
        .lines()
        .filter(|line| !line.starts_with("SKILL") && !line.trim().is_empty())
        .collect();
    assert!(
        rows.len() > 1,
        "the search matched one skill, so a long name beside shorter ones was never \
         drawn:\n{}",
        searched.stdout
    );
    for row in &rows {
        assert_eq!(
            column_of(row, "1.0.0"),
            column_of(heading, "VERSION"),
            "a row's version does not stand under its heading:\n{heading}\n{row}"
        );
    }

    let refreshed = fixture.cli(&["skills", "refresh"]);
    assert!(refreshed.ok, "{}", refreshed.all());
    let rows: Vec<&str> = refreshed
        .stdout
        .lines()
        .filter(|line| line.starts_with("  ") && !line.trim().is_empty())
        .collect();
    assert!(rows.len() > 2, "the refresh listed too little:\n{}", refreshed.stdout);
    let first = column_of(rows[0], "1.0.0");
    for row in &rows {
        assert_eq!(
            column_of(row, "1.0.0"),
            first,
            "a loaded skill's version does not stand where the others do:\n{}",
            refreshed.stdout
        );
    }
}

#[test]
fn a_session_listing_holds_its_columns_against_a_long_model_name() {
    let long_model = "vendor/漢字漢字漢字漢字漢字漢字漢字";
    let long_agent = "an-agent-with-a-name-longer-than-the-column-holds";
    let provider = FakeProvider::start(vec![Reply::text("Done."), Reply::text("Done.")]);
    let fixture = Fixture::new("widthssessions");
    an_agent_called(&fixture, long_agent);
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"{long_model}\"\nbase_url = \"{}\"\n\
         api_key = \"synthetic-test-key\"\n",
        provider.base_url()
    ));
    let first = fixture.cli(&[
        "run", "--no-setup", "--agent", long_agent, "--max-turns", "1", "one",
    ]);
    assert!(first.ok && first.all().contains("Done."), "{}", first.all());

    let listed = fixture.cli(&["sessions"]);
    assert!(listed.ok, "{}", listed.all());
    let heading = listed
        .stdout
        .lines()
        .find(|line| line.starts_with("SESSION ID"))
        .expect("the listing prints a heading");
    let cells = |line: &str| -> Vec<(String, usize)> {
        let mut out = Vec::new();
        let mut at = 0usize;
        for piece in line.split(' ') {
            at += unicode_width::UnicodeWidthStr::width(piece);
            if !piece.is_empty() {
                out.push((piece.to_string(), at));
            }
            at += 1;
        }
        out
    };
    let want = column_of(heading, "TURNS").map(|at| at + "TURNS".chars().count());
    let mut seen = 0;
    for row in listed.stdout.lines().filter(|line| line.starts_with("s_")) {
        seen += 1;
        let cells = cells(row);
        let named = |at: usize| cells.get(at).map(|(piece, _)| piece.as_str());
        assert_eq!(named(2), Some(long_agent), "{heading}\n{row}");
        assert_eq!(named(3), Some(long_model), "{heading}\n{row}");
        assert_eq!(
            cells.get(4).map(|(_, ends)| *ends),
            want,
            "a row's turn count does not end where its heading does, so a name the \
             operator gave moves every value after it:\n{heading}\n{row}"
        );
    }
    assert!(seen > 0, "the listing printed no rows:\n{}", listed.stdout);
}

#[test]
fn a_grant_listing_holds_its_columns_against_a_long_scope() {
    let dir = "漢字漢字漢字漢字漢字漢字漢字漢字漢字";
    let provider = FakeProvider::start(vec![
        Reply::tool(
            "Write",
            &format!("{{\"path\":\"./{dir}/made.txt\",\"content\":\"hi\"}}"),
        ),
        Reply::text("Done."),
    ]);
    let fixture = Fixture::new("widthsgrants");
    std::fs::create_dir_all(fixture.project().join(dir)).expect("a deep directory");
    fixture.write_config(&format!(
        "[model]\nbackend = \"custom\"\nid = \"probe/model\"\nbase_url = \"{}\"\n\
         api_key = \"synthetic-test-key\"\n",
        provider.base_url()
    ));
    let run = fixture.cli_stdin(&["run", "--no-setup", "write the note"], "s\n");
    assert!(run.ok, "{}", run.all());

    let listed = fixture.cli(&["sessions"]);
    assert!(listed.ok, "{}", listed.all());
    let session = listed
        .stdout
        .lines()
        .find(|line| line.starts_with("s_"))
        .and_then(|line| line.split(' ').next())
        .expect("the listing names the session")
        .to_string();

    let grants = fixture.cli(&["grants", "list", &session]);
    assert!(grants.ok, "{}", grants.all());
    assert!(
        grants.stdout.contains(dir),
        "the long scope never reached the listing:\n{}",
        grants.stdout
    );
    let heading = grants
        .stdout
        .lines()
        .find(|line| line.starts_with("ID "))
        .expect("the listing prints a heading");
    let want = column_of(heading, "GRANTED AT");
    let mut seen = 0;
    for row in grants.stdout.lines().filter(|line| line.contains("write:")) {
        seen += 1;
        let year = row.find(" 20").map(|at| at + 1);
        assert_eq!(
            year.map(|at| unicode_width::UnicodeWidthStr::width(&row[..at])),
            want,
            "a grant's time does not stand under its heading, so a scope \
             the operator wrote moves every value after it:\n{heading}\n{row}"
        );
        let at = year.map(|at| &row[at..]).unwrap_or_default();
        assert!(
            at.len() >= 19 && at.as_bytes()[4] == b'-' && at.as_bytes()[10] == b'T',
            "GRANTED AT does not hold the time the grant was given:\n{heading}\n{row}"
        );
    }
    assert_eq!(seen, 1, "the listing printed no grant:\n{}", grants.stdout);
}
