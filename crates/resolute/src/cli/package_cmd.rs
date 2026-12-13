use std::path::{Path, PathBuf};

use crate::contribution::Kind;

fn skipped(name: &str) -> bool {
    name.starts_with('.')
}

pub fn contents(root: &Path) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    walk(root, root, &mut out)?;
    out.sort();
    Ok(out)
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), String> {
    let listing = crate::storage::listing::entries(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    for entry in listing {
        let entry = entry.map_err(|why| format!("An entry in {} could not be read ({why}). The operator must repair its filesystem and retry; no complete package file list was returned.", dir.display()))?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if skipped(&name) {
            continue;
        }
        let relative = path
            .strip_prefix(root)
            .map_err(|_| format!("{} is not inside the package", path.display()))?
            .to_string_lossy()
            .replace('\\', "/");
        if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
            walk(root, &path, out)?;
            continue;
        }
        crate::contribution::a_member_a_package_may_carry(&path, &relative)?;
        if relative == crate::contribution::FILE || relative == crate::contribution::SIGNATURE_FILE
        {
            continue;
        }
        out.push(relative);
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hashed {
    pub path: String,
    pub sha256: String,
}

pub fn hash_all(root: &Path, files: &[String]) -> Result<Vec<Hashed>, String> {
    files
        .iter()
        .map(|path| {
            let bytes = std::fs::read(root.join(path)).map_err(|err| format!("{path}: {err}"))?;
            Ok(Hashed {
                path: path.clone(),
                sha256: crate::events::log::sha256_hex(&bytes),
            })
        })
        .collect()
}

pub fn rewrite_files_table(manifest: &str, hashed: &[Hashed]) -> Result<String, String> {
    let mut doc: toml_edit::DocumentMut = manifest
        .parse()
        .map_err(|err| format!("{}: {err}", crate::contribution::FILE))?;
    let mut array = toml_edit::ArrayOfTables::new();
    for file in hashed {
        let mut table = toml_edit::Table::new();
        table.insert("path", toml_edit::value(file.path.clone()));
        table.insert("sha256", toml_edit::value(file.sha256.clone()));
        array.push(table);
    }
    doc.insert("files", toml_edit::Item::ArrayOfTables(array));
    Ok(doc.to_string())
}

#[derive(Debug)]
pub struct Packaged {
    pub kind: Kind,
    pub name: String,
    pub version: String,
    pub files: Vec<Hashed>,
    pub unchanged: bool,
}

pub fn package(root: &Path, check_only: bool) -> Result<Packaged, String> {
    let manifest_path = root.join(crate::contribution::FILE);
    let manifest = std::fs::read_to_string(&manifest_path).map_err(|err| {
        format!(
            "{}: {err}. Every contribution is described by `{}` at the root of its directory.",
            manifest_path.display(),
            crate::contribution::FILE
        )
    })?;

    let label = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string());

    let header =
        crate::contribution::Header::parse(&label, &manifest).map_err(|err| format!("{err}"))?;

    let files = contents(root)?;
    if files.is_empty() {
        return Err(format!(
            "`{}` carries no files besides `{}`, so its signature would cover a manifest \
             and nothing else.",
            label,
            crate::contribution::FILE
        ));
    }
    let hashed = hash_all(root, &files)?;

    let updated = rewrite_files_table(&manifest, &hashed)?;
    let unchanged = updated == manifest;

    crate::skills::install::validate(header.kind, &header.name, &updated)?;
    crate::skills::install::declared_files(&updated)?;

    if !check_only && !unchanged {
        crate::storage::atomic::write_replace(
            &manifest_path,
            updated.as_bytes(),
            crate::storage::perms::Policy::default(),
            crate::storage::perms::Class::Shareable,
        )
        .map_err(|err| format!("{}: {err}", manifest_path.display()))?;
    }
    if check_only && !unchanged {
        return Err(format!(
            "`{}`'s `{}` does not declare what is on disk. Run `resolute package` without \
             --check to bring it up to date.",
            label,
            crate::contribution::FILE
        ));
    }

    Ok(Packaged {
        kind: header.kind,
        name: header.name,
        version: header.version,
        files: hashed,
        unchanged,
    })
}

pub fn next_steps(root: &Path, packaged: &Packaged) -> String {
    let manifest = root.join(crate::contribution::FILE);
    let signature = root.join(crate::contribution::SIGNATURE_FILE);
    format!(
        "Sign it yourself - Resolute never handles your private key:\n\n  \
         minisign -S -s <your-secret-key> -m {} -x {}\n\n\
         Then hand over the whole directory, signature included. Whoever receives it runs:\n\n  \
         resolute install {}\n\n\
         It installs as `{}` {}. A package gets its trust tier on the operator's machine, from \
         whichever key verified this signature - so give them your public key too, and they add \
         it with `resolute keys add`.\n",
        manifest.display(),
        signature.display(),
        root.display(),
        packaged.name,
        packaged.version,
    )
}

pub fn run(args: &[&str]) -> std::process::ExitCode {
    use crate::cli::Exit;
    let check_only = args.contains(&"--check");
    let Some(dir) = args.iter().find(|a| !a.starts_with("--")) else {
        eprintln!("usage: resolute package <directory> [--check]");
        return Exit::General.into();
    };
    let root = PathBuf::from(dir);
    match package(&root, check_only) {
        Ok(packaged) => {
            println!(
                "{} `{}` {} - {} file(s) hashed{}",
                packaged.kind.label(),
                packaged.name,
                packaged.version,
                packaged.files.len(),
                if packaged.unchanged {
                    ", already up to date"
                } else if check_only {
                    ""
                } else {
                    ", manifest updated"
                }
            );
            for file in &packaged.files {
                println!(
                    "  {:<48} {}",
                    crate::cli::table::cell(&(file.path)),
                    crate::cli::table::cell(&file.sha256[..16] )
                );
            }
            if !check_only {
                println!();
                print!("{}", next_steps(&root, &packaged));
            }
            Exit::Success.into()
        }
        Err(message) => {
            eprintln!("error: {message}");
            Exit::General.into()
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_directory_entry_failure_does_not_produce_a_complete_package() {
        let root = crate::storage::scratch::root().join(format!("package-entry-error-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("kept.txt"), "kept").unwrap();
        let result = crate::storage::listing::with_entry_error(&root, || super::contents(&root));
        std::fs::remove_dir_all(root).unwrap();
        assert!(result.is_err(), "a failed directory entry was omitted from the signed package list: {result:?}");
    }

    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let at = crate::storage::scratch::root().join(format!(
            "package-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).unwrap();
        at
    }

    const MANIFEST: &str = r#"# A comment the author wrote.
[contribution]
type = "skill"
name = "greeter"
version = "1.0.0"
summary = "Greets a stranger."
license = "AGPL-3.0-only"
requires = ">=0.1"

[skill]
name = "greeter"
version = "1.0.0"
summary = "Greets a stranger."
when_to_use = "When somebody says hello."
license = "AGPL-3.0-only"
"#;

    fn skill(tag: &str) -> PathBuf {
        let root = scratch(tag);
        std::fs::write(root.join(crate::contribution::FILE), MANIFEST).unwrap();
        std::fs::write(root.join("SKILL.md"), "# Greeter\n").unwrap();
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::write(root.join("scripts").join("run.sh"), "echo hi\n").unwrap();
        root
    }

    #[test]
    fn every_file_is_hashed_including_one_in_a_subdirectory() {
        let root = skill("hashes");
        let packaged = package(&root, false).expect("it packages");
        let paths: Vec<&str> = packaged.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["SKILL.md", "scripts/run.sh"]);
        assert_eq!(packaged.files[0].sha256.len(), 64);
    }

    #[test]
    fn the_manifest_and_the_signature_are_not_hashed_into_the_manifest() {
        let root = skill("selfref");
        std::fs::write(root.join(crate::contribution::SIGNATURE_FILE), "sig").unwrap();
        let packaged = package(&root, false).unwrap();
        for file in &packaged.files {
            assert_ne!(file.path, crate::contribution::FILE);
            assert_ne!(file.path, crate::contribution::SIGNATURE_FILE);
        }
    }

    #[test]
    fn install_time_records_are_never_packaged() {
        let root = skill("records");
        std::fs::write(root.join(".trust"), "core-verified").unwrap();
        std::fs::write(root.join(crate::contribution::approval::FILE), "x").unwrap();
        let packaged = package(&root, false).unwrap();
        let paths: Vec<&str> = packaged.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["SKILL.md", "scripts/run.sh"]);
    }

    #[test]
    fn the_authors_own_formatting_survives_being_packaged() {
        let root = skill("formatting");
        package(&root, false).unwrap();
        let written = std::fs::read_to_string(root.join(crate::contribution::FILE)).unwrap();
        assert!(
            written.starts_with("# A comment the author wrote."),
            "{written}"
        );
        assert!(written.contains("[[files]]"), "{written}");
        assert!(written.contains("SKILL.md"), "{written}");
    }

    #[test]
    fn a_manifest_that_is_a_link_is_refused_and_what_it_points_at_is_not_rewritten() {
        let root = skill("linked");
        let elsewhere = scratch("linked-target").join("shared-manifest.toml");
        std::fs::rename(root.join(crate::contribution::FILE), &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join(crate::contribution::FILE)).unwrap();
        let before = std::fs::read(&elsewhere).unwrap();
        let packaged = package(&root, false);
        assert_eq!(
            std::fs::read(&elsewhere).unwrap(),
            before,
            "packaging wrote the manifest through a link, so a file outside the package folder was rewritten"
        );
        let refused = packaged.err().unwrap_or_default();
        assert!(refused.contains("link"), "a linked manifest was not refused: {refused}");
    }

    #[test]
    fn a_second_run_changes_nothing() {
        let root = skill("idempotent");
        package(&root, false).unwrap();
        let first = std::fs::read_to_string(root.join(crate::contribution::FILE)).unwrap();
        let again = package(&root, false).unwrap();
        assert!(again.unchanged);
        assert_eq!(
            first,
            std::fs::read_to_string(root.join(crate::contribution::FILE)).unwrap()
        );
    }

    #[test]
    fn check_refuses_a_stale_manifest_and_writes_nothing() {
        let root = skill("check");
        package(&root, false).unwrap();
        assert!(package(&root, true).is_ok(), "a fresh package checks out");

        std::fs::write(root.join("SKILL.md"), "# Greeter, edited\n").unwrap();
        let before = std::fs::read_to_string(root.join(crate::contribution::FILE)).unwrap();
        let err = package(&root, true).unwrap_err();
        assert!(err.contains("does not declare what is on disk"), "{err}");
        assert_eq!(
            before,
            std::fs::read_to_string(root.join(crate::contribution::FILE)).unwrap(),
            "--check wrote to the manifest"
        );
    }

    #[test]
    fn a_package_that_would_not_load_is_refused_before_it_is_published() {
        let root = scratch("unloadable");
        std::fs::write(
            root.join(crate::contribution::FILE),
            MANIFEST.replace("when_to_use = \"When somebody says hello.\"\n", ""),
        )
        .unwrap();
        std::fs::write(root.join("SKILL.md"), "# Greeter\n").unwrap();
        let err = package(&root, false).unwrap_err();
        assert!(err.contains("when_to_use"), "{err}");
    }

    #[test]
    fn a_directory_with_nothing_but_a_manifest_is_refused() {
        let root = scratch("empty");
        std::fs::write(root.join(crate::contribution::FILE), MANIFEST).unwrap();
        let err = package(&root, false).unwrap_err();
        assert!(err.contains("nothing else"), "{err}");
    }

    #[test]
    fn a_directory_with_no_manifest_says_which_file_it_wanted() {
        let err = package(&scratch("nomanifest"), false).unwrap_err();
        assert!(err.contains(crate::contribution::FILE), "{err}");
    }

    #[test]
    fn the_next_steps_never_touch_a_private_key() {
        let root = skill("nextsteps");
        let packaged = package(&root, false).unwrap();
        let said = next_steps(&root, &packaged);
        assert!(said.contains("minisign -S -s <your-secret-key>"), "{said}");
        assert!(said.contains("never handles your private key"), "{said}");
        assert!(said.contains("resolute install "), "{said}");
        assert!(said.contains("resolute keys add"), "{said}");
        assert!(
            said.contains("gets its trust tier on the operator's machine"),
            "{said}"
        );
        for trace in ["registry", "index", "publish"] {
            assert!(
                !said.to_lowercase().contains(trace),
                "`resolute package` says `{trace}`: {said}"
            );
        }
    }
}
