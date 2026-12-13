#[path = "common/shipping.rs"]
mod shipping;

#[path = "common/reads.rs"]
mod reads;

const THE_ONE_PLACE: &str = "common/shipping.rs";
const ASKS_GIT: &str = "\"ls-files\"";

const ASKS_GIT_FOR_ITS_OWN_REASON: &[(&str, &str)] = &[
    (
        "internal_reference_gate.rs",
        "its own walk reads the filesystem, so it already sees a file arriving; \
         this call is the control that measures that walk against what git \
         publishes, and it needs the tracked set exactly",
    ),
    (
        "release_signing.rs",
        "it asks what has been committed, which is a narrower question than what \
         ships and is answered by the tracked set alone",
    ),
];

fn gate_sources() -> Vec<(String, String)> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut out = Vec::new();
    for entry in reads::absent_or_list(&dir) {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "rs") {
            let named = path
                .file_name()
                .expect("a file the walk just listed")
                .to_string_lossy()
                .to_string();
            out.push((named, reads::must_read(&path)));
        }
    }
    out
}

#[test]
fn a_gate_that_asks_what_publishes_asks_the_one_place_that_answers() {
    let sources = gate_sources();
    assert!(
        sources.len() > 50,
        "the walk read {} test files, so it is not reading the suite",
        sources.len()
    );

    let mut offenders = Vec::new();
    for (named, text) in &sources {
        if !text.contains(ASKS_GIT) {
            continue;
        }
        if ASKS_GIT_FOR_ITS_OWN_REASON
            .iter()
            .any(|(file, _)| named == file)
        {
            continue;
        }
        offenders.push(named.clone());
    }

    assert!(
        offenders.is_empty(),
        "these ask git which files publish rather than asking {THE_ONE_PLACE}, so \
         each carries its own answer and a file that has never been tracked is \
         invisible to it until the commit that adds it has already landed: \
         {offenders:?}"
    );
}

#[test]
fn every_reason_for_asking_git_directly_still_names_a_file_that_does() {
    let sources = gate_sources();
    for (file, why) in ASKS_GIT_FOR_ITS_OWN_REASON {
        let (_, text) = sources
            .iter()
            .find(|(named, _)| named == file)
            .unwrap_or_else(|| {
                panic!("`{file}` is written up as asking git directly and is not in the suite")
            });
        assert!(
            text.contains(ASKS_GIT),
            "`{file}` is excused from asking {THE_ONE_PLACE} and no longer asks git \
             at all, so the excuse has outlived the thing it excused: {why}"
        );
        assert!(why.len() > 40, "`{file}` is excused without a reason");
    }
}

#[test]
fn control_the_one_place_asks_git_for_both_the_tracked_and_the_arriving() {
    let text = reads::must_read(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join(THE_ONE_PLACE),
    );
    assert!(
        text.contains(ASKS_GIT),
        "the walk above matches a spelling the one place does not use, so it \
         would report zero however many gates asked git themselves"
    );
    assert!(
        text.contains("--untracked-files=all"),
        "the one place asks git only what it already tracks, so a file arriving \
         is invisible to every gate that asks it"
    );
}
