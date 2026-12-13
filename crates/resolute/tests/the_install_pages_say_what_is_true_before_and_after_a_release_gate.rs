use std::path::{Path, PathBuf};

fn crate_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn page(relative: &str) -> String {
    let path = crate_root().join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{} cannot be read: {err}", path.display()))
}

fn section<'a>(text: &'a str, heading: &str) -> &'a str {
    let after = text
        .split_once(heading)
        .unwrap_or_else(|| panic!("the page has no `{heading}` section"))
        .1;
    match after.find("\n## ") {
        Some(end) => &after[..end],
        None => after,
    }
}

fn joined(text: &str) -> String {
    text.split_whitespace().collect::<Vec<&str>>().join(" ")
}

fn releases_on_github(script: &str) -> String {
    page(script)
        .lines()
        .find_map(|line| line.strip_prefix("RELEASES_ON_GITHUB=\""))
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or_else(|| panic!("{script} does not name its default release location on a RELEASES_ON_GITHUB= line"))
        .to_string()
}

const UNTIL_A_RELEASE: &str = "The one command works once a release is published at";

#[test]
fn the_one_command_and_the_build_from_source_say_the_same_thing_about_a_release() {
    let install = page("docs/install.md");
    let location = releases_on_github("ops/sign-release.sh");
    let said = format!(
        "{UNTIL_A_RELEASE} {location}. Before a release is published, the latest installer asset may return 404; building from source (method 3) is the way in."
    );
    assert!(
        joined(section(&install, "## 1. One command")).contains(&said),
        "install.md's one command does not say `{said}`, so the method the page recommends and the one that works before a release disagree"
    );
    let way_in = format!("Until a release is published at {location}, building from source here is the way in.");
    assert!(
        joined(section(&install, "## 3. Manual binary")).contains(&way_in),
        "install.md's manual binary does not say `{way_in}`, so the method the page recommends and the one that works before a release disagree"
    );
    assert_eq!(
        joined(&install).matches(UNTIL_A_RELEASE).count(),
        1,
        "install.md says when the one command works somewhere other than once, in the method it belongs to"
    );
    assert_eq!(
        joined(section(&install, "## 3. Manual binary")).matches("detached `.minisig`").count(),
        1,
        "install.md's manual binary says what a release publishes beside each artifact other than once"
    );
    for stale in ["there is no published download yet", "for everyone, because"] {
        assert!(!joined(&install).contains(stale), "install.md contains `{stale}`, which contradicts method 1");
    }
}

#[test]
fn the_dependency_helper_is_said_to_travel_in_the_source_tree() {
    let install = joined(&page("docs/install.md"));
    assert!(
        install.contains("A release does not publish it as an asset: it travels in the source tree, so read and run it from a checkout (method 3)."),
        "install.md does not say where deps.sh comes from"
    );
    assert!(
        !install.contains("for the reason at the top"),
        "install.md points at an absent reason at the top of the page"
    );
    assert!(crate_root().join("install/deps.sh").is_file(), "the control failed: install/deps.sh is not in the source tree the page sends the reader to");
}

#[test]
fn the_build_image_is_named_where_it_is() {
    assert!(crate_root().join("Dockerfile").is_file(), "the control failed: crates/resolute/Dockerfile is not there");
    let root = crate_root();
    let repository = root.parent().and_then(Path::parent).expect("the crate lives at <repo>/crates/resolute");
    assert!(
        !repository.join("Dockerfile").exists(),
        "the control failed: a Dockerfile exists at the repository root, so the pages' wording about it cannot be checked"
    );
    for (name, text) in [("install.md", page("docs/install.md")), ("releasing.md", page("docs/releasing.md"))] {
        let text = joined(&text);
        assert!(!text.contains("the repository's `Dockerfile`"), "{name} sends the reader to a Dockerfile at the repository root, where there is none");
        assert!(!text.contains("(`Dockerfile`)") && !text.contains("The Dockerfile is"), "{name} names the build image without its path");
        assert!(text.contains("`crates/resolute/Dockerfile`"), "{name} does not name crates/resolute/Dockerfile");
    }
}

#[test]
fn the_signing_key_is_described_as_the_signer_reads_it() {
    let releasing = joined(&page("docs/releasing.md"));
    let signer = page("ops/sign-release.sh");
    let default = signer
        .lines()
        .find_map(|line| line.strip_prefix("SECRET_KEY=\"${RESOLUTE_SECRET_KEY:-"))
        .and_then(|rest| rest.strip_suffix("}\""))
        .expect("sign-release.sh reads its key from RESOLUTE_SECRET_KEY with a default")
        .replace("$HOME", "~");
    assert!(
        releasing.contains(&format!("reads it from `RESOLUTE_SECRET_KEY` (default `{default}`)")),
        "releasing.md does not name RESOLUTE_SECRET_KEY and the default ({default}) sign-release.sh reads the key from"
    );
    assert!(
        releasing.contains("passphrase-protected in a root-only directory") && releasing.contains("run by the key's owner, who types the passphrase"),
        "releasing.md does not say how the key is kept and who runs the signing"
    );
    assert!(
        releasing.contains("generated once (`minisign -G -s <the root-only key file>`)") && !releasing.contains("generated once (`minisign -G`)"),
        "releasing.md tells the maintainer to generate the key with `minisign -G` alone, which writes ~/.minisign/minisign.key, not the file sign-release.sh reads"
    );
    assert!(!releasing.contains("keep the secret half off this machine"), "releasing.md tells the maintainer to keep the key off the signing machine");
    for named in ["/etc/", "build server"] {
        assert!(!releasing.contains(named), "releasing.md exposes a host-specific signing location ({named})");
    }
}

#[test]
fn the_quickstart_says_a_binary_it_builds_does_not_ask_about_updates() {
    let quickstart = joined(&page("docs/quickstart.md"));
    let opening = resolute::setup::updates::NOWHERE_TO_LOOK
        .split(". ")
        .take(2)
        .collect::<Vec<&str>>()
        .join(". ");
    let quoted = opening.trim_end_matches(", so it has nowhere to look for a new version");
    assert!(
        quickstart.contains(&format!("(\"{quoted} ...\")")),
        "quickstart.md does not quote what setup says to a binary built without a release location (`{quoted}`)"
    );
    assert!(
        quickstart.contains("A binary you built, as on this page, has no release location, so setup leaves update.mode unset"),
        "quickstart.md describes the updates question to a reader whose binary setup never asks it of"
    );
    assert!(
        quickstart.contains("Build from source") || quickstart.contains("builds from source"),
        "the control failed: the quickstart does not offer building from source"
    );
    assert!(
        !quickstart.contains("that path is below"),
        "the quickstart presents building from source as the only route, contradicting install.md method 1"
    );
    assert!(quickstart.contains("install.md#1-one-command-recommended"), "the quickstart does not point at install.md method 1");
}

#[test]
fn the_front_page_names_where_a_release_is_published() {
    let readme = std::fs::read_to_string(crate_root().join("../../README.md")).expect("the README");
    let readme = joined(&readme);
    for script in ["ops/build-release.sh", "ops/sign-release.sh", "ops/publish-release.sh"] {
        let location = releases_on_github(script);
        assert!(
            readme.contains(&format!("**A release is published on GitHub**, at {location}.")),
            "the README does not name {location}, the release location {script} defaults to"
        );
    }
    assert!(
        !readme.contains("supplied at release time, not written down here"),
        "the README says the release location is not written down, while every release script defaults to it"
    );
    assert!(
        readme.contains("`crates/resolute/ops/publish-release.sh` publishes them as the GitHub release"),
        "the README's account of what gets published leaves out the publish step"
    );
}
