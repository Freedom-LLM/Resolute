mod license_support;

use std::path::Path;

const FIXTURE_VERSION: &str = "1.0.0";

use license_support::*;
use serde_json::json;

const BUNDLE: &str = "crates/resolute/assets/dashboard/assets/index.js";
const BESIDE_THE_BUNDLE: &str = "crates/resolute/assets/dashboard";

fn legal_comments(bundle: &str) -> Vec<String> {
    regex::Regex::new(r"(?s)/\*[*!].*?\*/")
        .unwrap()
        .find_iter(bundle)
        .map(|found| found.as_str().to_string())
        .filter(|comment| comment.starts_with("/*!") || comment.contains("@license"))
        .collect()
}

fn bundled_license_findings(bundle: &str, beside: &Path) -> Vec<String> {
    let under = regex::Regex::new(r"(?i)licensed under the ([A-Za-z0-9.+-]+) licen[sc]e").unwrap();
    let named = regex::Regex::new(r"@license ([A-Za-z0-9.+-]+)").unwrap();
    let mut failures = Vec::new();
    for comment in legal_comments(bundle) {
        let shown: String = comment.split_whitespace().collect::<Vec<_>>().join(" ");
        let Some(license) = under.captures(&comment).map(|c| c[1].to_string()) else {
            failures.push(format!("a legal comment in the bundle names no license: {shown}"));
            continue;
        };
        if let Err(why) = compatible(Some(&license)) {
            failures.push(format!("{license} in the bundle: {why}: {shown}"));
            continue;
        }
        let Some(project) = named.captures(&comment).map(|c| c[1].to_lowercase()) else {
            failures.push(format!("a legal comment in the bundle names no project: {shown}"));
            continue;
        };
        let notice = beside.join(format!("LICENSE-{project}.txt"));
        match std::fs::read_to_string(&notice) {
            Ok(text) if text.contains(&format!("{license} License")) => {}
            Ok(_) => failures.push(format!(
                "{} does not carry the {license} License the bundle's {project} header names",
                notice.display()
            )),
            Err(e) => failures.push(format!(
                "the bundle's {project} header points at a LICENSE file and {} is not shipped beside it: {e}",
                notice.display()
            )),
        }
    }
    failures
}

#[test]
fn every_license_the_shipped_bundle_carries_is_accepted_and_its_notice_ships() {
    let bundle = std::fs::read_to_string(workspace().join(BUNDLE)).expect("the shipped bundle reads");
    let comments = legal_comments(&bundle);
    assert!(
        !comments.is_empty(),
        "no license header was found in {BUNDLE}, so finding nothing wrong in them proves nothing"
    );
    println!("{} license header(s) in the shipped bundle", comments.len());
    let failures = bundled_license_findings(&bundle, &workspace().join(BESIDE_THE_BUNDLE));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn control_a_bundled_header_the_policy_refuses_or_that_ships_no_notice_is_found() {
    let beside = scratch("bundle-notices");
    write(&beside.join("LICENSE-kept.txt"), "MIT License\n");
    let header = |project: &str, license: &str| {
        format!("var a=1;/**\n * @license {project}\n * This source code is licensed under the {license} license found in the\n * LICENSE file.\n */var b=2;")
    };
    assert!(bundled_license_findings(&header("Kept", "MIT"), &beside).is_empty());
    for (planted, expect) in [
        (header("Kept", "GPL-2.0-only"), "GPL-2.0-only"),
        (header("Absent", "MIT"), "LICENSE-absent.txt"),
        (header("Kept", "ISC"), "does not carry the ISC License"),
        ("/*! no terms here */".to_string(), "names no license"),
    ] {
        let found = bundled_license_findings(&planted, &beside);
        assert_eq!(found.len(), 1, "{planted}: {found:?}");
        assert!(found[0].contains(expect), "{planted}: {found:?}");
    }
}

#[test]
fn embedded_npm_tree_rejects_missing_incompatible_or_unparseable_license_metadata() {
    let packages = npm_packages(&workspace().join("dashboard")).expect(
        "read the complete installed and locked npm tree; restore missing packages and rerun",
    );
    let failures = ratcheted_findings(&packages, "npm", &[]);
    assert!(
        failures.is_empty(),
        "embedded npm license findings; correct the named packages: {}",
        failures.join("\n")
    );
}

#[test]
fn deprecated_npm_alternatives_do_not_override_unlicensed_or_hide_missing_fields() {
    assert!(
        compatible(
            npm_expression(&json!({"licenses":[{"type":"GPL-2.0-only"},{"type":"MIT"}]}))
                .as_deref()
        )
        .is_ok()
    );
    for package in [
        json!({}),
        json!({"license":""}),
        json!({"license":"UNLICENSED","licenses":[{"type":"MIT"}]}),
        json!({"licenses":[{"type":""},{"type":"MIT"}]}),
    ] {
        assert!(
            compatible(npm_expression(&package).as_deref()).is_err(),
            "npm metadata wrongly passed: {package}"
        );
    }
}

#[test]
fn transitive_npm_missing_and_proprietary_plants_turn_red_and_restore_green() {
    let root = scratch("npm-mutations");
    write(
        &root.join("package.json"),
        &json!({"name":"license-npm-root","version":"1.0.0","license":"AGPL-3.0-only"}).to_string(),
    );
    write(&root.join("package-lock.json"), &json!({"lockfileVersion":3,"packages":{"":{"name":"license-npm-root","version":"1.0.0"},"node_modules/license-npm-middle":{"version":"1.0.0"},"node_modules/license-npm-middle/node_modules/license-npm-leaf":{"version":"1.0.0"}}}).to_string());
    write(
        &root.join("node_modules/license-npm-middle/package.json"),
        &json!({"name":"license-npm-middle","version":"1.0.0","license":"MIT"}).to_string(),
    );
    let leaf =
        root.join("node_modules/license-npm-middle/node_modules/license-npm-leaf/package.json");
    let original = json!({"name":"license-npm-leaf","version":"1.0.0","licenses":[{"type":"GPL-2.0-only"},{"type":"MIT"}]});
    write(&leaf, &original.to_string());
    assert!(findings(&npm_packages(&root).unwrap(), "npm-control").is_empty());
    let snapshot = root.join("leaf.snapshot.json");
    for value in [
        None,
        Some(""),
        Some("UNLICENSED"),
        Some("GPL-2.0-only"),
        Some("MIT OR"),
    ] {
        copy(&leaf, &snapshot);
        let mut plant = json!({"name":"license-npm-leaf","version":"1.0.0"});
        if let Some(value) = value {
            plant["license"] = json!(value);
        }
        write(&leaf, &plant.to_string());
        println!("PLANT transitive npm leaf license={value:?}");
        let failures = ratcheted_findings(&npm_packages(&root).unwrap(), "npm-mutation", &[]);
        for failure in &failures {
            println!("{failure}");
        }
        copy(&snapshot, &leaf);
        assert_eq!(
            std::fs::read(&leaf).unwrap(),
            std::fs::read(&snapshot).unwrap(),
            "npm restore must be byte-identical"
        );
        assert_eq!(
            failures.len(),
            1,
            "npm plant must produce exactly one failure"
        );
        assert!(
            failures[0].contains("license-npm-leaf@") && failures[0].contains(FIXTURE_VERSION),
            "npm mutation must name the transitive leaf"
        );
        assert!(findings(&npm_packages(&root).unwrap(), "npm-restored").is_empty());
        println!("PASS npm mutation detected; restored byte-identical and green");
    }
}
