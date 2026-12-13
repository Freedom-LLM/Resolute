mod license_support;

use license_support::*;

mod installed_text {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const PROPRIETARY: &str = "All rights reserved. No permission to redistribute is granted.\n";
    const THIRD: &str = "Fixture third-party notices\n";
    const SEPARATOR: &str = "\n\n================================================================\nThird-party notices for the code compiled into this binary.\n\n";

    struct Fixture {
        root: PathBuf,
        canonical: String,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            let root = super::scratch(label);
            let canonical = std::fs::read_to_string(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("LICENSE"),
            )
            .expect("read the complete shipped license; unreadable text cannot be authenticated");
            let fixture = Self { root, canonical };
            fixture.reset();
            fixture
        }

        fn write(&self, relative: &str, body: &str) {
            super::write(&self.root.join(relative), body);
        }

        fn install(&self, text: &str) {
            self.write("usr/share/licenses/resolute/LICENSE", text);
            self.write(
                "usr/share/doc/resolute/copyright",
                &format!("{text}{SEPARATOR}{THIRD}"),
            );
        }

        fn reset(&self) {
            self.write("expected/LICENSE", &self.canonical);
            self.write("expected/THIRD-PARTY-LICENSES", THIRD);
            self.write("usr/share/licenses/resolute/THIRD-PARTY-LICENSES", THIRD);
            self.write("usr/share/doc/resolute/THIRD-PARTY-LICENSES", THIRD);
            self.install(&self.canonical);
        }

        fn check(&self, kind: &str, status: i32, finding: &str) {
            let output = Command::new("sh")
                .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("ops/check-installed-licenses.sh"))
                .arg(kind)
                .arg(self.root.join("expected"))
                .arg(&self.root)
                .output()
                .expect("run the installed license checker with a POSIX shell");
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.code() == Some(status) && stdout.contains(finding),
                "{kind} installed license control expected exit {status} naming {finding:?}; actual {:?}:\n{stdout}\n{}",
                output.status.code(),
                String::from_utf8_lossy(&output.stderr)
            );
            println!("{kind} exit={status}: {finding}");
        }

        fn both(&self, status: i32, finding: &str) {
            for kind in ["deb", "rpm"] {
                self.check(kind, status, finding);
            }
        }
    }

    #[test]
    fn shipped_and_installed_text_match_the_pinned_upstream_agpl() {
        Fixture::new("canonical").both(0, "PASS installed canonical AGPL-3.0");
    }

    #[test]
    fn matching_proprietary_inputs_do_not_authenticate_each_other() {
        let fixture = Fixture::new("substitution");
        let original = fixture.root.join("expected/LICENSE");
        let snapshot = fixture.root.join("license.snapshot");
        super::copy(&original, &snapshot);
        fixture.write("expected/LICENSE", PROPRIETARY);
        fixture.install(PROPRIETARY);
        fixture.both(1, "FAIL installed AGPL text");
        super::copy(&snapshot, &original);
        assert!(
            Command::new("cmp")
                .arg(&snapshot)
                .arg(&original)
                .status()
                .expect("compare restored bytes")
                .success()
        );
        fixture.install(&fixture.canonical);
        fixture.both(0, "PASS installed canonical AGPL-3.0");
    }

    #[test]
    fn identifiers_and_equal_length_clause_changes_cannot_replace_canonical_text() {
        let fixture = Fixture::new("impostors");
        let edited = fixture.canonical.replacen("must", "may ", 1);
        assert_ne!(
            edited, fixture.canonical,
            "the clause plant must change an obligation"
        );
        assert_eq!(
            edited.len(),
            fixture.canonical.len(),
            "the clause plant must preserve length"
        );
        for text in [
            edited,
            format!("SPDX-License-Identifier: AGPL-3.0-only\n{PROPRIETARY}"),
        ] {
            fixture.write("expected/LICENSE", &text);
            fixture.install(&text);
            fixture.both(1, "FAIL installed AGPL text");
            fixture.reset();
            fixture.both(0, "PASS installed canonical AGPL-3.0");
        }
        fixture.write("expected/LICENSE", PROPRIETARY);
        fixture.both(1, "FAIL shipped LICENSE is not canonical AGPL-3.0");
        fixture.reset();
        fixture.install(PROPRIETARY);
        fixture.both(1, "FAIL installed AGPL text");
        fixture.reset();
        fixture.both(0, "PASS installed canonical AGPL-3.0");
    }

    #[test]
    fn canonical_prefixes_do_not_hide_inserted_or_appended_terms() {
        let fixture = Fixture::new("composition");
        fixture.install(&format!("{}{PROPRIETARY}", fixture.canonical));
        fixture.check("rpm", 1, "is not canonical AGPL-3.0");
        fixture.check("deb", 1, "FAIL installed copyright composition differs");
        fixture.reset();
        fixture.write(
            "usr/share/doc/resolute/copyright",
            &format!("{}{SEPARATOR}{THIRD}{PROPRIETARY}", fixture.canonical),
        );
        fixture.check("deb", 1, "FAIL installed copyright composition differs");
        fixture.reset();
        fixture.both(0, "PASS installed canonical AGPL-3.0");
    }

    #[test]
    fn missing_source_and_installed_text_refuse_instead_of_becoming_empty_input() {
        let fixture = Fixture::new("missing");
        std::fs::remove_file(fixture.root.join("expected/LICENSE"))
            .expect("remove only the isolated fixture license");
        fixture.both(1, "FAIL shipped LICENSE missing or unreadable");
        fixture.reset();
        std::fs::remove_file(fixture.root.join("usr/share/doc/resolute/copyright"))
            .expect("remove only the isolated installed notice");
        fixture.check("deb", 1, "missing or unreadable");
        fixture.reset();
        fixture.both(0, "PASS installed canonical AGPL-3.0");
    }
}

const OUTSTANDING: &[(&str, &str, &str, &str)] = &[
    (
        "arraydeque",
        "0.5.1",
        "MIT/Apache-2.0",
        "Legacy slash alternatives; strict SPDX requires OR, not an incompatibility finding",
    ),
    (
        "asn1-rs-impl",
        "0.2.0",
        "MIT/Apache-2.0",
        "Legacy slash alternatives; strict SPDX requires OR, not an incompatibility finding",
    ),
    (
        "bitflags",
        "1.3.2",
        "MIT/Apache-2.0",
        "Legacy slash alternatives; strict SPDX requires OR, not an incompatibility finding",
    ),
    (
        "curve25519-dalek-derive",
        "0.1.1",
        "MIT/Apache-2.0",
        "Legacy slash alternatives; strict SPDX requires OR, not an incompatibility finding",
    ),
    (
        "fallible-iterator",
        "0.3.0",
        "MIT/Apache-2.0",
        "Legacy slash alternatives; strict SPDX requires OR, not an incompatibility finding",
    ),
    (
        "fallible-streaming-iterator",
        "0.1.9",
        "MIT/Apache-2.0",
        "Legacy slash alternatives; strict SPDX requires OR, not an incompatibility finding",
    ),
    (
        "fnv",
        "1.0.7",
        "Apache-2.0 / MIT",
        "Legacy slash alternatives; strict SPDX requires OR, not an incompatibility finding",
    ),
    (
        "linked-hash-map",
        "0.5.6",
        "MIT/Apache-2.0",
        "Legacy slash alternatives; strict SPDX requires OR, not an incompatibility finding",
    ),
    (
        "minimal-lexical",
        "0.2.1",
        "MIT/Apache-2.0",
        "Legacy slash alternatives; strict SPDX requires OR, not an incompatibility finding",
    ),
    (
        "rusticata-macros",
        "4.1.0",
        "MIT/Apache-2.0",
        "Legacy slash alternatives; strict SPDX requires OR, not an incompatibility finding",
    ),
    (
        "same-file",
        "1.0.6",
        "Unlicense/MIT",
        "Legacy slash alternatives; strict SPDX requires OR, not an incompatibility finding",
    ),
    (
        "serde_urlencoded",
        "0.7.1",
        "MIT/Apache-2.0",
        "Legacy slash alternatives; strict SPDX requires OR, not an incompatibility finding",
    ),
    (
        "siphasher",
        "1.0.3",
        "MIT/Apache-2.0",
        "Legacy slash alternatives; strict SPDX requires OR, not an incompatibility finding",
    ),
    (
        "vcpkg",
        "0.2.15",
        "MIT/Apache-2.0",
        "Legacy slash alternatives; strict SPDX requires OR, not an incompatibility finding",
    ),
    (
        "version_check",
        "0.9.5",
        "MIT/Apache-2.0",
        "Legacy slash alternatives; strict SPDX requires OR, not an incompatibility finding",
    ),
    (
        "walkdir",
        "2.5.0",
        "Unlicense/MIT",
        "Legacy slash alternatives; strict SPDX requires OR, not an incompatibility finding",
    ),
    (
        "yaml-rust",
        "0.4.5",
        "MIT/Apache-2.0",
        "Legacy slash alternatives; strict SPDX requires OR, not an incompatibility finding",
    ),
];

#[test]
fn full_rust_graph_rejects_missing_incompatible_or_unparseable_license_metadata() {
    let packages = cargo_metadata(&workspace())
        .expect("cargo metadata must resolve the full graph; restore Cargo access and rerun");
    let failed = ratcheted_findings(&packages, "rust", OUTSTANDING);
    assert!(
        failed.is_empty(),
        "Rust license ratchet failed; correct new metadata or remove stale entries: {}",
        failed.join("\n")
    );
}

#[test]
fn ratchet_rejects_an_unlisted_expression_missing_metadata_and_stale_exceptions() {
    let mut packages: Vec<Package> = OUTSTANDING
        .iter()
        .map(|(name, version, expression, _)| Package {
            name: format!("{name}@{version}"),
            license: Some(expression.to_string()),
            location: "ratchet fixture".to_string(),
        })
        .collect();
    assert!(ratcheted_findings(&packages, "control", OUTSTANDING).is_empty());
    packages.push(Package {
        name: "new-transitive@0.1.0".into(),
        license: Some("MIT/Apache-2.0".into()),
        location: "fixture".into(),
    });
    for expression in [Some("MIT/Apache-2.0"), None, Some(""), Some("GPL-2.0-only")] {
        packages.last_mut().unwrap().license = expression.map(str::to_string);
        let failures = ratcheted_findings(&packages, "plant", OUTSTANDING);
        assert_eq!(failures.len(), 1, "new dependency must fail: {failures:?}");
        assert!(failures[0].contains("new-transitive@0.1.0"));
        println!("DETECTED {}", failures[0]);
    }
    packages.pop();
    packages[0].license = Some("MIT OR Apache-2.0".into());
    let failures = ratcheted_findings(&packages, "resolved", OUTSTANDING);
    assert_eq!(failures.len(), 1);
    assert!(failures[0].contains("STALE resolved arraydeque@0.5.1"));
    println!("DETECTED {}", failures[0]);
    packages[0].license = Some(OUTSTANDING[0].2.into());
    assert!(ratcheted_findings(&packages, "restored", OUTSTANDING).is_empty());
}

#[test]
fn spdx_operators_parentheses_and_exceptions_are_evaluated_without_skipping_operands() {
    for expression in [
        "MIT",
        "MIT OR Apache-2.0",
        "(MIT OR GPL-2.0-only) AND Apache-2.0",
        "MIT OR GPL-2.0-only AND Apache-2.0",
        "Apache-2.0 WITH LLVM-exception",
        "GPL-2.0+",
    ] {
        assert!(
            compatible(Some(expression)).is_ok(),
            "compatible SPDX expression rejected: {expression}"
        );
    }
    for expression in [
        None,
        Some(""),
        Some("   "),
        Some("GPL-2.0-only"),
        Some("UNLICENSED"),
        Some("MIT AND GPL-2.0-only"),
        Some("(MIT OR GPL-2.0-only) AND GPL-2.0-only"),
        Some("MIT OR"),
        Some("MIT OR made-up-license"),
        Some("MIT/Apache-2.0"),
        Some("MIT WITH LLVM-exception"),
        Some("MIT WITH unknown-exception"),
        Some("(MIT OR Apache-2.0"),
        Some("MIT OR (Apache-2.0 WITH unknown-exception)"),
    ] {
        assert!(
            compatible(expression).is_err(),
            "missing, malformed or incompatible license passed: {expression:?}"
        );
    }
}

#[test]
fn transitive_empty_and_gpl_only_plants_turn_the_real_cargo_walk_red_then_restore_green() {
    let root = scratch("rust-mutations");
    write(
        &root.join("Cargo.toml"),
        "[workspace]\n[package]\nname = \"license-graph-root\"\nversion = \"0.1.0\"\nedition = \"2024\"\nlicense = \"AGPL-3.0-only\"\n[dependencies]\nlicense-graph-middle = { path = \"middle\" }\n",
    );
    write(&root.join("src/lib.rs"), "pub fn root() {}\n");
    write(
        &root.join("middle/Cargo.toml"),
        "[package]\nname = \"license-graph-middle\"\nversion = \"0.1.0\"\nedition = \"2024\"\nlicense = \"MIT\"\n[dependencies]\nlicense-graph-leaf = { path = \"../leaf\" }\n",
    );
    write(&root.join("middle/src/lib.rs"), "pub fn middle() {}\n");
    let leaf = root.join("leaf/Cargo.toml");
    let original = "[package]\nname = \"license-graph-leaf\"\nversion = \"0.1.0\"\nedition = \"2024\"\nlicense = \"MIT\"\n";
    write(&leaf, original);
    write(&root.join("leaf/src/lib.rs"), "pub fn leaf() {}\n");
    write(
        &root.join("Cargo.lock"),
        "version = 4\n[[package]]\nname = \"license-graph-leaf\"\nversion = \"0.1.0\"\n[[package]]\nname = \"license-graph-middle\"\nversion = \"0.1.0\"\ndependencies = [\"license-graph-leaf\"]\n[[package]]\nname = \"license-graph-root\"\nversion = \"0.1.0\"\ndependencies = [\"license-graph-middle\"]\n",
    );
    assert!(findings(&cargo_metadata(&root).unwrap(), "rust-control").is_empty());
    let snapshot = root.join("leaf.snapshot.toml");
    for value in ["", "GPL-2.0-only"] {
        copy(&leaf, &snapshot);
        write(
            &leaf,
            &original.replace("license = \"MIT\"", &format!("license = {value:?}")),
        );
        println!("PLANT transitive leaf license={value:?}");
        let packages = cargo_metadata(&root).unwrap();
        let failures = ratcheted_findings(&packages, "rust-mutation", &[]);
        for failure in &failures {
            println!("{failure}");
        }
        copy(&snapshot, &leaf);
        assert_eq!(
            std::fs::read(&leaf).unwrap(),
            std::fs::read(&snapshot).unwrap(),
            "restore must be byte-identical"
        );
        assert_eq!(failures.len(), 1, "plant must produce exactly one failure");
        assert!(
            failures[0].contains("license-graph-leaf@0.1.0"),
            "plant failure must name the transitive crate"
        );
        assert!(findings(&cargo_metadata(&root).unwrap(), "rust-restored").is_empty());
        println!("PASS mutation detected; restored byte-identical and green");
    }
}
