#[path = "common/enforcement.rs"]
mod enforcement;

const HALF: &str = "the namespace half";

const REASON: &str = "this host restricts unprivileged namespaces";

const RUN: &str = "crates/resolute/ops/verify-sandbox-in-container.sh";

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use syn::visit::Visit;

#[derive(Default)]
struct Body {
    bindings: BTreeMap<String, syn::Expr>,
    calls: Vec<syn::ExprCall>,
    strings: Vec<String>,
}

impl<'ast> Visit<'ast> for Body {
    fn visit_local(&mut self, local: &'ast syn::Local) {
        if let (syn::Pat::Ident(name), Some(init)) = (&local.pat, &local.init) {
            self.bindings.insert(name.ident.to_string(), (*init.expr).clone());
        }
        syn::visit::visit_local(self, local);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        self.calls.push(call.clone());
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_lit_str(&mut self, value: &'ast syn::LitStr) {
        self.strings.push(value.value());
    }
}

struct Function {
    name: String,
    test: bool,
    ignored: bool,
    body: Body,
}

#[derive(Default)]
struct Functions {
    functions: Vec<Function>,
    constants: BTreeMap<String, syn::Expr>,
}

impl<'ast> Visit<'ast> for Functions {
    fn visit_item_const(&mut self, item: &'ast syn::ItemConst) {
        self.constants.insert(item.ident.to_string(), (*item.expr).clone());
    }

    fn visit_impl_item_fn(&mut self, function: &'ast syn::ImplItemFn) {
        let mut body = Body::default();
        body.visit_block(&function.block);
        self.functions.push(Function { name: function.sig.ident.to_string(), test: false, ignored: false, body });
    }

    fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
        let mut body = Body::default();
        body.visit_block(&function.block);
        self.functions.push(Function {
            name: function.sig.ident.to_string(),
            test: function.attrs.iter().any(|attr| attr.path().is_ident("test")),
            ignored: function.attrs.iter().any(|attr| attr.path().is_ident("ignore")),
            body,
        });
    }
}

fn called(call: &syn::ExprCall) -> Option<String> {
    match &*call.func {
        syn::Expr::Path(path) => path.path.segments.last().map(|part| part.ident.to_string()),
        _ => None,
    }
}

fn string_value(expr: &syn::Expr, bindings: &BTreeMap<String, syn::Expr>, depth: usize) -> Option<String> {
    if depth > 20 { return None; }
    match expr {
        syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(value), .. }) => Some(value.value()),
        syn::Expr::Reference(value) => string_value(&value.expr, bindings, depth + 1),
        syn::Expr::Paren(value) => string_value(&value.expr, bindings, depth + 1),
        syn::Expr::Path(path) => bindings.get(&path.path.segments.last()?.ident.to_string())
            .and_then(|value| string_value(value, bindings, depth + 1)),
        _ => None,
    }
}

#[derive(Clone, Debug)]
struct Referral {
    suite: String,
    function: String,
    run: String,
    rows: BTreeSet<String>,
}

fn reaches(functions: &[Function], from: usize, target: usize, visited: &mut BTreeSet<usize>) -> bool {
    if from == target { return true; }
    if !visited.insert(from) { return false; }
    functions.iter().enumerate().any(|(index, candidate)| {
        (functions[from].body.calls.iter().any(|call| called(call).as_deref() == Some(&candidate.name))
            || functions[from].body.strings.contains(&candidate.name))
            && reaches(functions, index, target, visited)
    })
}

fn referrals(suite: &str, source: &str) -> Result<Vec<Referral>, String> {
    let file = syn::parse_file(source).map_err(|error| error.to_string())?;
    let mut parsed = Functions::default();
    parsed.visit_file(&file);
    let mut all = Body::default();
    all.visit_file(&file);
    let total = all.calls.iter().filter(|call| called(call).as_deref() == Some("stood_down")).count();
    let owned = parsed.functions.iter().flat_map(|function| &function.body.calls)
        .filter(|call| called(call).as_deref() == Some("stood_down")).count();
    if total != owned { return Err(format!("{suite}: {total} stand-downs but only {owned} have a function owner")); }
    let mut out = Vec::new();
    for (index, function) in parsed.functions.iter().enumerate() {
        let mut bindings = parsed.constants.clone();
        bindings.extend(function.body.bindings.clone());
        for call in &function.body.calls {
            if called(call).as_deref() != Some("stood_down") { continue; }
            let expr = call.args.iter().nth(2).ok_or("stood_down has no run argument")?;
            let run = string_value(expr, &bindings, 0).ok_or_else(|| format!("{suite}::{}: cannot resolve stood_down's run argument", function.name))?;
            let rows = parsed.functions.iter().enumerate().filter(|(test, row)| {
                row.test && !row.ignored && reaches(&parsed.functions, *test, index, &mut BTreeSet::new())
            }).map(|(_, row)| row.name.clone()).collect();
            out.push(Referral { suite: suite.into(), function: function.name.clone(), run, rows });
        }
    }
    Ok(out)
}

fn captures(pattern: &str, text: &str) -> Vec<String> {
    regex::Regex::new(pattern).unwrap().captures_iter(text).map(|capture| capture[1].to_string()).collect()
}

fn script_of(run: &str) -> Option<String> {
    captures(r"(crates/resolute/ops/[A-Za-z0-9_-]+\.(?:sh|py))", run).into_iter().next()
}

fn executable_lines(source: &str) -> String {
    source.lines().filter(|line| !line.trim_start().starts_with('#')).collect::<Vec<_>>().join("\n")
}

fn selected(root: &Path, script: &str, suite: &str, row: &str, run: &str, visited: &mut BTreeSet<String>) -> Result<bool, String> {
    if !visited.insert(script.into()) { return Ok(false); }
    let source = std::fs::read_to_string(root.join(script)).map_err(|error| format!("{script}: {error}"))?;
    let source = executable_lines(&source);
    let children = captures(r"for script in ([^;\n]+); do", &source);
    if !children.is_empty() {
        if !source.contains("\"$interpreter\" \"$OPS/$script\"") {
            return Err(format!("{script}: script list has no executable dispatch"));
        }
        for child in children.iter().flat_map(|children| children.split_whitespace()) {
            let path = format!("crates/resolute/ops/{child}");
            if !root.join(&path).is_file() { return Err(format!("{script}: missing child drive {path}")); }
            if selected(root, &path, suite, row, run, visited)? { return Ok(true); }
        }
        return Ok(false);
    }
    let mut suites = captures(r#"(?m)^(?:SUITES|SUITE|suite)=["']?([A-Za-z0-9_ ]+)"#, &source);
    suites.extend(captures(r#"(?m)^suite = "([A-Za-z0-9_]+)""#, &source));
    if source.contains("/t/$suite") || source.contains("/t/'\"$SUITE\"'") {
        if !suites.iter().any(|list| list.split_whitespace().any(|name| name == suite)) { return Ok(false); }
        let branch = regex::Regex::new(r#"(?s)(?:if|elif) \[ "\$suite" = ([A-Za-z0-9_]+) \]; then(.*?)(?:\n\s*(?:elif|else|fi))"#).unwrap();
        for case in branch.captures_iter(&source) {
            if &case[1] != suite { continue; }
            let body = &case[2];
            let exact = captures(r"--exact ([A-Za-z0-9_]+)", body);
            if !exact.is_empty() { return Ok(exact.iter().any(|name| name == row)); }
            let filters = captures(r"/t/\$suite ([A-Za-z0-9_]+)", body);
            return Ok(filters.iter().any(|filter| row.contains(filter)));
        }
        return Ok(regex::Regex::new(r"(?m)^\s*(?:if )?/t/\$suite --test-threads").unwrap().is_match(&source)
            || source.lines().any(|line| line.trim_start().starts_with("/t/'\"$SUITE\"' --test-threads")));
    }
    let built = captures(r#"--test[ ,]+["']?([A-Za-z0-9_]+)"#, &source);
    let python_built = captures(r#"['"]--test['"], ['"]([A-Za-z0-9_]+)['"]"#, &source);
    if !built.iter().chain(&python_built).any(|name| name == suite) && !suites.iter().any(|name| name == suite) { return Ok(false); }
    if source.contains("/t/gate") {
        let exact = captures(r"/t/gate --exact ([A-Za-z0-9_]+)", &source);
        if !exact.is_empty() { return Ok(exact.iter().any(|name| name == row)); }
        if source.contains("$RESOLUTE_RECOVERY_GATE") {
            let requested = captures(r"RESOLUTE_RECOVERY_GATE=([A-Za-z0-9_]+)", run);
            let default = captures(r"RESOLUTE_RECOVERY_GATE:-([A-Za-z0-9_]+)", &source);
            return Ok(requested.first().or(default.first()).is_some_and(|filter| row.contains(filter)));
        }
        let filters = captures(r"/t/gate ([A-Za-z0-9_]+)", &source);
        if !filters.is_empty() { return Ok(filters.iter().any(|filter| row.contains(filter))); }
        if source.contains("--exact") {
            return Ok(captures(r#"\("([A-Za-z0-9_]+)","#, &source).iter().any(|name| name == row)
                || captures(r#"'([A-Za-z0-9_]+)',\s*\n"#, &source).iter().any(|name| name == row));
        }
    }
    let cargo_runs = regex::Regex::new(r#"(?m)^(?:[A-Z_][A-Z0-9_]*=(?:"[^"]*"|'[^']*'|[^\s]+)\s+)*(?:timeout(?:[ \t]+--kill-after(?:=|[ \t]+)[0-9]+(?:\.[0-9]+)?[smhd]?)?[ \t]+[0-9]+(?:\.[0-9]+)?[smhd]?[ \t]+)?cargo test[^\n]*$"#).unwrap();
    for command in cargo_runs.find_iter(&source).map(|found| found.as_str()) {
        if command.contains("--no-run") || !command.contains(suite) { continue; }
        let after = command.split(suite).nth(1).unwrap_or_default();
        let arguments = after.split(['<', '>', ';']).next().unwrap_or_default();
        let exact = captures(r"--exact ([A-Za-z0-9_]+)", arguments);
        if !exact.is_empty() { return Ok(exact.iter().any(|name| name == row)); }
        let filters: Vec<_> = arguments.split_whitespace().filter(|word| !word.starts_with('-')).collect();
        return Ok(filters.is_empty() || filters.iter().any(|filter| row.contains(filter)));
    }
    Ok(false)
}

fn verify(root: &Path, references: &[Referral]) -> Vec<String> {
    let mut errors = Vec::new();
    for reference in references {
        let Some(script) = script_of(&reference.run) else {
            if reference.run.contains(".sh") || reference.run.contains(".py") {
                errors.push(format!("{}::{}: unrecognized script path {}", reference.suite, reference.function, reference.run));
            }
            continue;
        };
        if reference.rows.is_empty() {
            errors.push(format!("{}::{} has no test row reaching its stand-down", reference.suite, reference.function));
        }
        for row in &reference.rows {
            match selected(root, &script, &reference.suite, row, &reference.run, &mut BTreeSet::new()) {
                Ok(true) => {}
                Ok(false) => errors.push(format!("{}::{row}: {} does not run this row", reference.suite, reference.run)),
                Err(error) => errors.push(format!("{}::{row}: {error}", reference.suite)),
            }
        }
    }
    errors.sort(); errors.dedup(); errors
}

fn repository() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf() }

fn rust_files(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() { rust_files(&path, files); }
        else if path.extension().is_some_and(|extension| extension == "rs") { files.push(path); }
    }
}

#[test]
fn every_stand_downs_named_drive_runs_its_referring_test() {
    let root = repository();
    let mut references = Vec::new();
    let mut files = Vec::new();
    rust_files(&root.join("crates/resolute/tests"), &mut files);
    files.sort();
    for path in files {
        let source = std::fs::read_to_string(&path).unwrap();
        references.extend(referrals(path.file_stem().unwrap().to_str().unwrap(), &source).unwrap());
    }
    assert!(references.len() > 60, "the source walk measured too little");
    for reference in &references {
        eprintln!("{}::{} -> {} [{}]", reference.suite, reference.function, reference.run, reference.rows.iter().cloned().collect::<Vec<_>>().join(", "));
    }
    let errors = verify(&root, &references);
    assert!(errors.is_empty(), "Stand-downs without their named measurement:\n{}", errors.join("\n"));
}

#[test]
fn a_planted_stand_down_for_a_row_no_drive_runs_is_refused() {
    let source = r#"#[test] fn a_row_no_drive_runs() { enforcement::stood_down("probe", Some("not available"), "crates/resolute/ops/verify-sandbox-in-container.sh"); }"#;
    let references = referrals("sandbox_escape_gate", source).unwrap();
    let errors = verify(&repository(), &references);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("a_row_no_drive_runs") && errors[0].contains("does not run this row"), "{errors:?}");
}

#[test]
fn a_missing_drive_and_a_compile_only_drive_cannot_cover_a_row() {
    let root = resolute::storage::scratch::root().join(format!("drive-referrals-{}", std::process::id()));
    std::fs::create_dir_all(root.join("crates/resolute/ops")).unwrap();
    let script = "crates/resolute/ops/verify-probe.sh";
    let reference = Referral { suite: "probe".into(), function: "probe_row".into(), run: script.into(), rows: BTreeSet::from(["probe_row".into()]) };
    let missing = verify(&root, std::slice::from_ref(&reference));
    std::fs::write(root.join(script), "cargo test --test probe --no-run\n").unwrap();
    let compile_only = verify(&root, std::slice::from_ref(&reference));
    std::fs::write(root.join(script), "cargo test --test probe -- --exact another_row --nocapture\n").unwrap();
    let another_row = verify(&root, std::slice::from_ref(&reference));
    std::fs::write(root.join(script), "cargo test --test probe -- --nocapture\n").unwrap();
    let whole_suite = verify(&root, std::slice::from_ref(&reference));
    std::fs::write(root.join(script), "echo cargo test --test probe -- --nocapture\n").unwrap();
    let echoed = verify(&root, std::slice::from_ref(&reference));
    std::fs::write(root.join(script), "cargo test --test probe -- --exact probe_row --nocapture\n").unwrap();
    let exact_row = verify(&root, std::slice::from_ref(&reference));
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(missing.len(), 1, "{missing:?}");
    assert!(missing[0].contains(script), "{missing:?}");
    assert_eq!(compile_only.len(), 1, "{compile_only:?}");
    assert_eq!(another_row.len(), 1, "{another_row:?}");
    assert!(whole_suite.is_empty(), "{whole_suite:?}");
    assert_eq!(echoed.len(), 1, "{echoed:?}");
    assert!(exact_row.is_empty(), "{exact_row:?}");
}

#[test]
fn a_timeout_wrapped_drive_runs_only_its_selected_rows() {
    if let Some(reason) = enforcement::scratch_short_of(65_536) {
        enforcement::stood_down("timeout-wrapped stand-down drive selection", Some(&reason), "cargo test --test sandbox_enforcement_gate a_timeout_wrapped_drive_runs_only_its_selected_rows -- --exact --nocapture after the operator frees scratch space");
        return;
    }
    let root = resolute::storage::scratch::root().join(format!("timed-drive-referrals-{}", std::process::id()));
    std::fs::create_dir_all(root.join("crates/resolute/ops")).unwrap();
    let script = "crates/resolute/ops/verify-probe.sh";
    let reference = Referral { suite: "probe".into(), function: "probe_row".into(), run: script.into(), rows: BTreeSet::from(["probe_row".into()]) };
    let cases = [
        ("cargo test --test probe -- --exact probe_row --nocapture\n", true),
        ("timeout --kill-after=10s 1800s cargo test --test probe -- --exact probe_row --nocapture\n", true),
        ("timeout 30s cargo test --test probe -- --nocapture\n", true),
        ("timeout --kill-after 2s 30s cargo test --test probe -- --exact probe_row --nocapture\n", true),
        ("timeout 0.5s cargo test --test probe -- --exact probe_row --nocapture\n", true),
        ("RESOLUTE_REQUIRE_SANDBOX=1 timeout --kill-after=2s 30s cargo test --test probe -- --exact probe_row --nocapture\n", true),
        ("timeout --kill-after=2s 30s cargo test --test probe -- --exact another_row --nocapture\n", false),
        ("timeout --kill-after=2s 30s cargo test --test probe --no-run\n", false),
        ("echo timeout --kill-after=2s 30s cargo test --test probe -- --nocapture\n", false),
        ("timeout --kill-after=2s 30s echo cargo test --test probe -- --nocapture\n", false),
        ("not-timeout 30s cargo test --test probe -- --nocapture\n", false),
        ("timeout --kill-after=2s 30s cargo test --test another_probe -- --nocapture\n", false),
        ("timeout --kill-after=2s cargo test --test probe -- --nocapture\n", false),
        ("timeout forever cargo test --test probe -- --nocapture\n", false),
    ];
    let results: Vec<_> = cases.iter().map(|(source, expected)| {
        std::fs::write(root.join(script), source).unwrap();
        (*source, *expected, verify(&root, std::slice::from_ref(&reference)))
    }).collect();
    std::fs::remove_dir_all(&root).unwrap();
    assert!(results[0].2.is_empty(), "the ordinary cargo drive control was not recognized: {:?}", results[0]);
    for (source, expected, errors) in results {
        assert_eq!(errors.is_empty(), expected, "a timeout-wrapped drive must select only its executed rows: {source:?}: {errors:?}");
    }
}

#[test]
fn a_helpers_referral_is_checked_for_each_test_that_calls_it() {
    let source = r#"
    const DRIVE: &str = "crates/resolute/ops/verify-sandbox-in-container.sh";
    fn check() { let run = DRIVE; enforcement::stood_down("probe", Some("unavailable"), run); }
    #[test] fn first_row() { check(); }
    #[test] fn second_row() { check(); }
    "#;
    let references = referrals("sandbox_escape_gate", source).unwrap();
    assert_eq!(references.len(), 1);
    assert_eq!(references[0].rows, BTreeSet::from(["first_row".into(), "second_row".into()]));
    assert_eq!(verify(&repository(), &references).len(), 2);
}

fn refusal(body: impl FnOnce()) -> String {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(body));
    let panic = outcome.expect_err(
        "standing down was accepted, so a run that measured nothing reports the \
         same as one that measured the enforcement",
    );
    match panic.downcast_ref::<String>() {
        Some(said) => said.clone(),
        None => match panic.downcast_ref::<&str>() {
            Some(said) => said.to_string(),
            None => panic!("the refusal carries no message this test can read"),
        },
    }
}

#[test]
fn a_half_that_stands_down_without_a_reason_is_refused() {
    for asked in [false, true] {
        let said = refusal(|| enforcement::stand_down(HALF, None, RUN, asked));
        assert!(
            said.contains("gives no reason"),
            "the refusal does not say the host gave no reason: {said}"
        );
        assert!(
            said.contains(HALF),
            "the refusal does not name what stood down: {said}"
        );
    }
}

#[test]
fn a_run_that_asks_for_the_enforcement_refuses_to_stand_down_from_it() {
    let said = refusal(|| enforcement::stand_down(HALF, Some(REASON), RUN, true));
    assert!(
        said.contains(enforcement::REQUIRE),
        "the refusal does not name what asked for it: {said}"
    );
    assert!(
        said.contains(HALF) && said.contains(REASON),
        "the refusal does not name the half and the reason: {said}"
    );
}

#[test]
fn a_run_that_asks_for_nothing_stands_down_on_a_stated_reason() {
    enforcement::stand_down(HALF, Some(REASON), RUN, false);
}

#[test]
fn what_a_run_is_asked_to_measure_is_read_from_one_name() {
    assert_eq!(enforcement::REQUIRE, "RESOLUTE_REQUIRE_SANDBOX");
    let held = std::env::var(enforcement::REQUIRE).ok();
    assert_eq!(
        enforcement::required(),
        matches!(held.as_deref(), Some(set) if set != "0"),
        "what this run reports it must measure is not what the environment asked \
         for: {held:?}"
    );
}

#[test]
fn the_script_a_stand_down_names_is_one_the_checkout_carries() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .expect("a checkout");
    for named in [
        "crates/resolute/ops/verify-sandbox-in-container.sh",
        "crates/resolute/ops/verify-egress-bridge-in-container.sh",
        "crates/resolute/ops/verify-plugin-egress-in-container.sh",
    ] {
        let script = root.join(named);
        assert!(
            script.is_file(),
            "a check that stands down points at {named}, which is not in the \
             checkout, so the way to measure it is a name with nothing behind it"
        );
    }
}
