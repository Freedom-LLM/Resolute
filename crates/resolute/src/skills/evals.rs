use std::path::{Path, PathBuf};

pub const RUNNER: &str = "resolute-eval";

pub const DEFAULT_CASES: &str = "evals/";

#[derive(Clone, Debug, PartialEq)]
pub struct EvalPlan {
    pub cases_dir: PathBuf,
    pub min_pass: f64,
    pub reference_models: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvalCase {
    pub file: String,
    pub prompt: String,
    pub expect: Vec<String>,
}

pub fn eval_plan(package: &Path, manifest: &str) -> Result<EvalPlan, String> {
    let doc: toml_edit::DocumentMut = manifest
        .parse()
        .map_err(|err| format!("{}: {err}", crate::contribution::FILE))?;
    let evals = doc.get("evals");
    let text = |key: &str| evals.and_then(|table| table.get(key)).and_then(|item| item.as_str());

    if let Some(runner) = text("runner")
        && runner != RUNNER
    {
        return Err(format!(
            "[evals] names the runner `{runner}`, and the one this build has is `{RUNNER}`."
        ));
    }
    let cases = text("cases").unwrap_or(DEFAULT_CASES);
    if cases.starts_with('/') || cases.split('/').any(|part| part == "..") {
        return Err(format!(
            "[evals] cases = \"{cases}\" leaves the package directory; name a directory inside it."
        ));
    }
    let min_pass = match evals.and_then(|table| table.get("min_pass")) {
        None => 1.0,
        Some(item) => match item.as_float().or_else(|| item.as_integer().map(|n| n as f64)) {
            Some(value) if (0.0..=1.0).contains(&value) => value,
            _ => {
                return Err(
                    "[evals] min_pass is the share of cases that must pass, a number from 0 to 1."
                        .to_string(),
                );
            }
        },
    };
    let reference_models = evals
        .and_then(|table| table.get("reference_models"))
        .and_then(|item| item.as_array())
        .map(|models| models.iter().filter_map(|m| m.as_str()).map(str::to_string).collect())
        .unwrap_or_default();
    Ok(EvalPlan {
        cases_dir: package.join(cases),
        min_pass,
        reference_models,
    })
}

pub fn read_cases(dir: &Path) -> Result<Vec<EvalCase>, String> {
    let listing = std::fs::read_dir(dir).map_err(|err| {
        format!(
            "{} cannot be read ({err}), so there are no cases to run. Each case is a `.toml` \
             file there with a `prompt` and an `expect` list.",
            dir.display()
        )
    })?;
    let mut files: Vec<PathBuf> = listing
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<PathBuf>, _>>()
        .map_err(|err| {
            format!(
                "{} could not be listed to the end ({err}), so the cases in it are not all known \
                 and none is run.",
                dir.display()
            )
        })?
        .into_iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(format!(
            "{} holds no `.toml` case, so there is nothing to run. Each case is a `.toml` file \
             with a `prompt` and an `expect` list.",
            dir.display()
        ));
    }
    files.iter().map(|path| read_case(path)).collect()
}

fn read_case(path: &Path) -> Result<EvalCase, String> {
    let file = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let text = crate::storage::atomic::read_regular_text(path).map_err(|err| format!("{file}: {err}"))?;
    let doc: toml_edit::DocumentMut = text.parse().map_err(|err| format!("{file}: {err}"))?;
    let prompt = doc
        .get("prompt")
        .and_then(|item| item.as_str())
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
        .ok_or_else(|| format!("{file} has no `prompt`: the task the case gives the agent."))?
        .to_string();
    let expect: Vec<String> = doc
        .get("expect")
        .and_then(|item| item.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str())
                .filter(|phrase| !phrase.trim().is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if expect.is_empty() {
        return Err(format!(
            "{file} has no `expect`: the phrases a passing answer contains. A case that expects \
             nothing passes whatever the agent does."
        ));
    }
    Ok(EvalCase {
        file,
        prompt,
        expect,
    })
}

pub fn unmet_expectations(case: &EvalCase, answer: &str) -> Vec<String> {
    case.expect
        .iter()
        .filter(|phrase| !answer.contains(phrase.as_str()))
        .cloned()
        .collect()
}

pub fn enough_passed(passed: usize, total: usize, min_pass: f64) -> bool {
    total > 0 && passed as f64 >= min_pass * total as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-evals-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_plan_reads_the_declared_block_and_defaults_to_every_case_passing() {
        let dir = scratch("plan");
        let plan = eval_plan(&dir, "[skill]\nname = \"x\"\n").unwrap();
        assert_eq!(plan.cases_dir, dir.join("evals/"));
        assert_eq!(plan.min_pass, 1.0);

        let plan = eval_plan(
            &dir,
            "[evals]\nrunner = \"resolute-eval\"\ncases = \"checks/\"\nmin_pass = 0.5\nreference_models = [\"qwen-class\"]\n",
        )
        .unwrap();
        assert_eq!(plan.cases_dir, dir.join("checks/"));
        assert_eq!(plan.min_pass, 0.5);
        assert_eq!(plan.reference_models, vec!["qwen-class"]);

        assert!(eval_plan(&dir, "[evals]\nrunner = \"other\"\n").is_err());
        assert!(eval_plan(&dir, "[evals]\ncases = \"../elsewhere\"\n").is_err());
        assert!(eval_plan(&dir, "[evals]\nmin_pass = 2\n").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_case_needs_a_prompt_and_something_to_expect() {
        let dir = scratch("cases");
        std::fs::write(dir.join("b.toml"), "prompt = \"second\"\nexpect = [\"two\"]\n").unwrap();
        std::fs::write(dir.join("a.toml"), "prompt = \"first\"\nexpect = [\"one\", \"uno\"]\n").unwrap();
        std::fs::write(dir.join("notes.md"), "not a case").unwrap();
        let cases = read_cases(&dir).unwrap();
        assert_eq!(cases.iter().map(|c| c.file.as_str()).collect::<Vec<_>>(), ["a.toml", "b.toml"]);
        assert_eq!(cases[0].expect, vec!["one", "uno"]);

        std::fs::write(dir.join("c.toml"), "prompt = \"third\"\nexpect = []\n").unwrap();
        assert!(read_cases(&dir).unwrap_err().contains("c.toml"));
        std::fs::write(dir.join("c.toml"), "expect = [\"x\"]\n").unwrap();
        assert!(read_cases(&dir).unwrap_err().contains("prompt"));

        let empty = scratch("empty");
        assert!(read_cases(&empty).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&empty);
    }

    #[test]
    fn an_answer_passes_only_when_it_holds_every_expected_phrase() {
        let case = EvalCase {
            file: "a.toml".into(),
            prompt: "p".into(),
            expect: vec!["alpha".into(), "beta".into()],
        };
        assert!(unmet_expectations(&case, "alpha and beta").is_empty());
        assert_eq!(unmet_expectations(&case, "alpha only"), vec!["beta"]);
        assert!(enough_passed(9, 10, 0.9));
        assert!(!enough_passed(8, 10, 0.9));
        assert!(!enough_passed(0, 0, 0.0));
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn evaluation_cases_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(br#"prompt = "do work"
expect = ["done"]
"#, |path| {
            assert_eq!(read_case(path)?.prompt, "do work");
            Ok(())
        });
    }
}
