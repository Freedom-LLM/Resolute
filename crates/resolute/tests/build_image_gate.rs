#[path = "common/enforcement.rs"]
mod enforcement;

#[path = "common/reads.rs"]
mod reads;

const RUN: &str = "crates/resolute/ops/verify-build-image-in-container.sh";
const ROWS: &str = "crates/resolute/ops/MUSL_LIB_ROWS";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn dockerfile() -> String {
    reads::must_read(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Dockerfile"))
}

fn manifest() -> String {
    reads::must_read(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
}

const COMPILES_C: &[(&str, &str)] = &[
    (
        "rusqlite",
        "carries its own copy of the database engine and compiles it from C",
    ),
    (
        "rustls",
        "its cryptography provider compiles from C and assembly",
    ),
];

#[test]
fn the_build_image_carries_a_c_compiler_for_the_target_it_builds() {
    let manifest = manifest();
    let compiles: Vec<&str> = COMPILES_C
        .iter()
        .filter(|(name, _)| manifest.contains(&format!("\n{name} = ")))
        .map(|(name, _)| *name)
        .collect();
    assert!(
        !compiles.is_empty(),
        "no dependency this gate knows to compile C is declared, so it is aimed at \
         nothing. The rows are {COMPILES_C:?}"
    );

    let image = dockerfile();
    assert!(
        image.contains("musl-tools"),
        "{compiles:?} compile C for a musl target and the build image installs no \
         musl C compiler, so building from source stops at the first C dependency"
    );
    assert!(
        image.contains("CC_x86_64_unknown_linux_musl="),
        "the build image installs a musl C compiler and does not tell the build \
         where it is, so the build reaches for a cross compiler that is not there"
    );
    assert!(
        !image.contains("CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER="),
        "the build image names its own linker for the target, and the toolchain \
         then links one C library into a binary that already carries another. That \
         build reports success and what it produces stops on its first instruction"
    );
}

#[test]
fn nothing_git_keeps_out_of_the_repository_reaches_the_build_context() {
    let root = repository_root();
    let kept_out = reads::must_read(&root.join(".gitignore"));
    let context = reads::must_read(&root.join(".dockerignore"));

    let mut named: Vec<String> = Vec::new();
    for line in kept_out.lines() {
        let held = line.trim();
        if held.is_empty() || held.starts_with('#') {
            continue;
        }
        named.push(held.to_string());
    }
    assert!(
        named.len() >= 15,
        "the walk read {} ignored path(s), so it is reading less than the repository \
         declares",
        named.len()
    );

    let mut unguarded: Vec<String> = Vec::new();
    for held in &named {
        let rooted = held.trim_end_matches('/').contains('/');
        let wanted = match rooted {
            true => held.clone(),
            false => format!("**/{held}"),
        };
        if !context.lines().any(|line| line.trim() == wanted) {
            unguarded.push(format!("{held} (name it {wanted})"));
        }
    }
    assert!(
        unguarded.is_empty(),
        "these are paths this repository keeps out of itself and the build context \
         copies them into the image, where scratch, credentials and a build \
         directory holding a binary this image did not produce all reach a reader. \
         A name with no directory in it is matched at any depth by the repository \
         and only at the top by the build context, so it is named for every depth \
         here: {unguarded:?}"
    );

    assert!(
        context.lines().any(|line| line.trim() == ".git/"),
        "the build context carries the repository's own history into the image"
    );
}

#[test]
fn the_script_this_gate_names_is_there_and_runs_the_thing_it_built() {
    let script = reads::must_read(&repository_root().join(RUN));
    assert!(
        script.contains("--version"),
        "{RUN} builds the image and never runs what it built, so a build that \
         succeeds and produces something that cannot start reads as a pass"
    );
    assert!(
        script.contains("podman build"),
        "{RUN} does not build the image"
    );
    let rows = reads::must_read(&repository_root().join(ROWS));
    let rows: Vec<&str> = rows.lines().map(str::trim).filter(|row| !row.is_empty()).collect();
    for row in ["storage::birth::tests::a_birth_time_is_read_the_same_way_in_every_build_and_agrees_with_an_independent_reader", "gateway::error::tests::a_retry_after_date_is_read_in_all_three_http_date_forms"] {
        assert!(rows.contains(&row), "{ROWS} does not name {row}, so {RUN} never runs it in the musl build and what it measures of the C library is measured only on the development build");
    }
    assert!(!a_library_test_is_named(&repository_root(), "storage::birth::tests::a_birth_time_read_the_same_way"), "the control failed: a row naming no test in src/ is taken as a test, so the rows below are checked against nothing");
    let missing: Vec<&&str> = rows.iter().filter(|row| !a_library_test_is_named(&repository_root(), row)).collect();
    assert!(missing.is_empty(), "{ROWS} names {missing:?}, which no test in src/ is called, so {RUN} fails on it or runs nothing. Whoever renamed or removed the test names it again in {ROWS}");
    assert!(
        script.contains("ops/MUSL_LIB_ROWS") && script.contains("RESOLUTE_REQUIRE_SANDBOX=1") && script.contains("--target \"$TARGET\" --lib -- --exact $ROWS") && script.contains("for ROW in $ROWS"),
        "{RUN} does not run every row of {ROWS} in the musl build with standing down refused and check each one ran, so the release binary's C library is measured nowhere"
    );
}

fn a_library_test_is_named(root: &std::path::Path, row: &str) -> bool {
    let Some((module, name)) = row.rsplit_once("::tests::") else { return false };
    let source = root.join("crates/resolute/src").join(module.replace("::", "/"));
    [source.with_extension("rs"), source.join("mod.rs")].iter().any(|file| {
        let text = reads::absent_or_read(file);
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        lines.windows(2).any(|pair| pair[0] == "#[test]" && pair[1].starts_with(&format!("fn {name}(")))
    })
}

#[test]
fn someone_with_nothing_but_this_repository_can_build_the_product() {
    let root = repository_root();
    if std::process::Command::new("podman")
        .arg("--version")
        .output()
        .is_err()
    {
        enforcement::may_stand_down(
            enforcement::REQUIRE_BUILD_IMAGE,
            "building the product from the image this repository ships",
            "this host has no podman, and the image cannot be built without one",
            RUN,
        );
        return;
    }
    if !enforcement::asked_for(enforcement::REQUIRE_BUILD_IMAGE) {
        enforcement::may_stand_down(
            enforcement::REQUIRE_BUILD_IMAGE,
            "building the product from the image this repository ships",
            "a whole release build inside a container takes minutes, so it is asked \
             for rather than run on every sweep",
            RUN,
        );
        return;
    }

    let ran = std::process::Command::new("sh")
        .arg(root.join(RUN))
        .output()
        .expect("the verification script runs");
    let said = String::from_utf8_lossy(&ran.stdout).to_string();
    assert!(
        ran.status.success(),
        "{RUN} failed:\n{said}\n{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    assert!(
        said.contains("statically linked"),
        "{RUN} reported success without reaching the binary it built, so a run that \
         stopped early reads as one that measured the whole path:\n{said}"
    );
}
