mod common;

use std::path::{Path, PathBuf};

fn ops(script: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("ops").join(script)
}

fn read(script: &str) -> String {
    common::reads::must_read(&ops(script))
}

#[test]
fn no_release_guard_reads_the_exit_code_of_the_command_that_shortened_its_output() {
    let scripts: Vec<String> = common::reads::absent_or_list(&ops(""))
        .into_iter()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".sh"))
        .collect();
    assert!(
        scripts.len() >= 6,
        "the walk found {} release scripts, so finding nothing in them proves \
         nothing",
        scripts.len()
    );
    for script in &scripts {
        let text = read(script);
        assert!(
            text.len() > 200,
            "{script} read as {} bytes, so finding nothing in it proves nothing",
            text.len()
        );
        let piped: Vec<String> = text
            .lines()
            .enumerate()
            .filter(|(_, line)| {
                let held = line.trim();
                (held.starts_with("if ") || held.starts_with("elif "))
                    && held.contains('|')
                    && (held.contains("| tail") || held.contains("| head"))
            })
            .map(|(at, line)| format!("{script}:{} {}", at + 1, line.trim()))
            .collect();
        assert!(
            piped.is_empty(),
            "a release guard decides on the exit code of a PIPELINE ending in \
             `tail` or `head`, which all but always succeed - so the decision is \
             theirs and not the thing being checked, and a suite that failed reads \
             as one that passed. A pipeline ending in `grep -q` is a different \
             thing and is left alone: there the match IS the question: {piped:?}"
        );
    }
}

#[test]
fn control_the_walk_can_see_the_shape_in_front_of_it() {
    let planted = "            if /t/$suite --test-threads=1 2>&1 | tail -3; then :; else failed=1; fi";
    let held = planted.trim();
    assert!(
        held.starts_with("if ") && held.contains('|') && held.contains("| tail"),
        "the walk cannot see the shape even when it is put in front of it, so its \
         silence over the release scripts says nothing"
    );
}

#[test]
fn a_release_guard_refuses_a_host_that_cannot_run_it() {
    let text = read("build-release.sh");
    let checker = text
        .split("assert_static()")
        .nth(1)
        .expect("the static check is there");
    let body: String = checker.chars().take(900).collect();
    assert!(
        body.contains("command -v file") && body.contains("command -v ldd"),
        "the static check no longer names the tools it needs: {body}"
    );
    assert!(
        body.contains("die \"Neither file nor ldd"),
        "a host with neither `file` nor `ldd` can still publish, because the check \
         that decides whether the binary is statically linked simply does not run \
         and says nothing. A release must not be built where its own checks cannot \
         run:\n{body}"
    );
}
