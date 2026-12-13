mod common;

use std::path::{Path, PathBuf};

fn ops() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("ops")
}

fn installs_by_pip(line: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    words.windows(2).any(|pair| matches!(pair[0], "pip" | "pip3") && pair[1] == "install")
}

fn the_requirements_file(line: &str) -> Option<String> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let at = words.iter().position(|word| matches!(*word, "-r" | "--requirement"))?;
    let named = words.get(at + 1)?;
    Some(named.rsplit('/').next().unwrap_or(named).to_string())
}

fn unpinned_requirements(text: &str) -> Vec<String> {
    let joined = text.replace("\\\n", " ");
    let mut wrong = Vec::new();
    for line in joined.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let mut words = line.split_whitespace();
        let requirement = words.next().unwrap_or_default();
        let pinned = requirement.split_once("==").is_some_and(|(name, version)| !name.is_empty() && !version.is_empty() && !version.contains(['*', ',', ';']));
        let hashes: Vec<&str> = words.collect();
        let hashed = !hashes.is_empty() && hashes.iter().all(|word| word.strip_prefix("--hash=sha256:").is_some_and(|digest| digest.len() == 64 && digest.chars().all(|c| c.is_ascii_hexdigit())));
        if !pinned || !hashed {
            wrong.push(line.to_string());
        }
    }
    wrong
}

fn unstaged_requirements(requirements: &str, wheels: &str) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut digests = Vec::new();
    for line in wheels.lines().filter(|line| !line.trim().is_empty()) {
        let mut words = line.split_whitespace();
        let (Some(digest), Some(address), None) = (words.next(), words.next(), words.next()) else {
            wrong.push(line.to_string());
            continue;
        };
        if digest.len() != 64 || !digest.chars().all(|c| c.is_ascii_hexdigit()) || !address.starts_with("https://") || !address.ends_with(".whl") {
            wrong.push(line.to_string());
        }
        digests.push(digest.to_string());
    }
    for line in requirements.replace("\\\n", " ").lines().map(str::trim).filter(|line| !line.is_empty()) {
        if !line.split_whitespace().filter_map(|word| word.strip_prefix("--hash=sha256:")).any(|digest| digests.iter().any(|fetched| fetched == digest)) {
            wrong.push(line.to_string());
        }
    }
    wrong
}

#[test]
fn every_python_package_a_container_check_installs_is_pinned_by_version_and_hash() {
    let mut scripts: Vec<PathBuf> = common::reads::absent_or_list(&ops()).into_iter().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|extension| extension == "sh" || extension == "py")).collect();
    scripts.sort();
    let mut installs = 0;
    let mut wrong = Vec::new();
    for script in &scripts {
        let text = common::reads::must_read(script);
        for line in text.lines().filter(|line| installs_by_pip(line)) {
            installs += 1;
            let shown = format!("{}: {}", script.file_name().unwrap().to_string_lossy(), line.trim());
            let Some(named) = the_requirements_file(line).filter(|_| line.contains("--require-hashes") && line.contains("--no-index")) else {
                wrong.push(format!("{shown}: installs without --require-hashes and --no-index from a requirements file"));
                continue;
            };
            let requirements = common::reads::absent_or_read(&ops().join(&named));
            if requirements.is_empty() {
                wrong.push(format!("{shown}: its requirements file {named} is not in ops/"));
                continue;
            }
            wrong.extend(unpinned_requirements(&requirements).into_iter().map(|line| format!("{named}: not pinned with == and sha256 hashes: {line}")));
            let fetched = named.strip_suffix("-requirements.txt").map(|stem| format!("{stem}-wheels.txt"));
            let Some(fetched) = fetched else {
                wrong.push(format!("{named}: no list of the wheels the host fetches for it sits beside it in ops/"));
                continue;
            };
            let wheels = common::reads::absent_or_read(&ops().join(&fetched));
            if wheels.is_empty() {
                wrong.push(format!("{named}: no list of the wheels the host fetches for it sits beside it in ops/"));
                continue;
            }
            wrong.extend(unstaged_requirements(&requirements, &wheels).into_iter().map(|line| format!("{named}: no wheel in the fetched list carries one of its hashes, or the list names an address that is not a pinned https wheel: {line}")));
        }
    }
    eprintln!("pip installs read in ops/: {installs}");
    assert!(installs > 0, "no pip install was found in ops/, so this gate read nothing");
    assert!(wrong.is_empty(), "a container check installs a Python package whose version or bytes are not fixed, so a new upload to the index changes what the check runs. A maintainer pins every package with == and its sha256 hashes in a requirements file under ops/ and installs it with --require-hashes and --no-index from the wheels listed beside it, which the host fetches and checks by sha256: {wrong:#?}");
}

#[test]
fn control_an_unpinned_or_unhashed_requirement_is_caught() {
    assert_eq!(unpinned_requirements("mcp\n").len(), 1);
    assert_eq!(unpinned_requirements("mcp>=1.2,<2 \\\n    --hash=sha256:0000000000000000000000000000000000000000000000000000000000000000\n").len(), 1);
    assert_eq!(unpinned_requirements("mcp==1.2.0\n").len(), 1);
    assert_eq!(unpinned_requirements("mcp==1.2.0 \\\n    --hash=sha256:0000000000000000000000000000000000000000000000000000000000000000\n").len(), 0);
    assert!(installs_by_pip("python3 -m pip install --target /work/sdk mcp"));
    let hash = "0000000000000000000000000000000000000000000000000000000000000000";
    let pinned = format!("mcp==1.2.0 \\\n    --hash=sha256:{hash}\n");
    assert!(unstaged_requirements(&pinned, &format!("{hash}  https://files.example/mcp-1.2.0-py3-none-any.whl\n")).is_empty());
    assert_eq!(unstaged_requirements(&pinned, "").len(), 1);
    assert_eq!(unstaged_requirements(&pinned, &format!("{hash}  http://files.example/mcp-1.2.0-py3-none-any.whl\n")).len(), 1);
    assert_eq!(the_requirements_file("python3 -m pip install --no-index --require-hashes -r /t/plugin-sdk-requirements.txt"), Some("plugin-sdk-requirements.txt".to_string()));
}
