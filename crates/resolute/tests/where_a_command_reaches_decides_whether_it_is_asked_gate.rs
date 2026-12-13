#[path = "common/reads.rs"]
mod reads;
#[path = "common/source.rs"]
mod source;

const TURN: &str = "crates/resolute/src/session/turn.rs";
const SETTINGS: &str = "crates/resolute/src/cli/settings.rs";

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    source::strip_test_blocks(&reads::must_read(&repository_root().join(rel)))
}

fn body_of(source: &str, named: &str, what: &str) -> String {
    let at = source
        .find(named)
        .unwrap_or_else(|| panic!("`{what}` carries no `{named}`"));
    let tail = &source[at..];
    let opens = tail
        .find('{')
        .unwrap_or_else(|| panic!("`{named}` in `{what}` never opens"));
    let mut depth = 0i32;
    for (index, ch) in tail[opens..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return tail[..=opens + index].to_string();
                }
            }
            _ => {}
        }
    }
    panic!("`{named}` in `{what}` never closes")
}

fn one_line(source: &str) -> String {
    source.split_whitespace().collect::<Vec<&str>>().join(" ")
}

fn table_of(source: &str, named: &str, what: &str) -> String {
    let at = source
        .find(named)
        .unwrap_or_else(|| panic!("`{what}` carries no `{named}`"));
    let tail = &source[at..];
    let assigned = tail
        .find('=')
        .unwrap_or_else(|| panic!("`{named}` in `{what}` is assigned nothing"));
    let opens = assigned
        + tail[assigned..]
            .find('[')
            .unwrap_or_else(|| panic!("`{named}` in `{what}` opens no table"));
    let mut depth = 0i32;
    for (index, ch) in tail[opens..].char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return tail[..=opens + index].to_string();
                }
            }
            _ => {}
        }
    }
    panic!("`{named}` in `{what}` never closes")
}

fn statement_after(source: &str, opener: &str, what: &str) -> String {
    let at = source
        .find(opener)
        .unwrap_or_else(|| panic!("`{what}` carries no `{opener}`"));
    let tail = &source[at..];
    let ends = tail
        .find(';')
        .unwrap_or_else(|| panic!("`{opener}` in `{what}` never ends"));
    tail[..ends].to_string()
}

#[test]
fn what_a_command_reaches_is_looked_at_whatever_the_classifier_called_it() {
    let source = read(TURN);
    let decided = statement_after(&source, "\n        reaches_outside =", TURN);
    assert!(
        decided.contains("bash_reaches_outside(command, cwd)"),
        "nothing looks at where a command reaches, so a command the classifier calls \
         a read has its paths never examined:\n{decided}"
    );
    assert!(
        decided.contains("!grants.rebel.is_active()"),
        "where a command reaches is looked at even in rebel mode, which the mode says \
         it turns off:\n{decided}"
    );
    let at_read = source
        .find("\n        reaches_outside =")
        .expect("nothing decides whether a command reaches outside");
    let at_prompts = source
        .find("if !crate::sandbox::classifier::prompts_with_filesystem_isolation(&verdict")
        .expect("nothing asks the classifier whether to prompt");
    assert!(
        at_read < at_prompts,
        "where a command reaches is looked at only after the classifier has already \
         decided not to ask, so the branch that carries a read never reaches it"
    );
}

#[test]
fn reaching_outside_the_project_is_a_reason_to_ask_on_its_own() {
    let source = read(TURN);
    let asked = statement_after(&source, "let must_ask = ", TURN);
    assert!(
        asked.contains("reaches_outside"),
        "a command that reaches outside the project is not a reason to ask by itself, \
         so whether the operator is asked turns on what the command does rather than \
         where it goes:\n{asked}"
    );
    assert!(
        asked.contains("tainted.is_some()"),
        "the walk is pointed at the wrong decision: this one does not carry the other \
         reasons to ask:\n{asked}"
    );
}

#[test]
fn what_the_operator_is_told_a_command_is_is_what_the_pipeline_decided() {
    let source = read(TURN);
    let decided = statement_after(&source, "let decided = pipeline_class", TURN);
    assert!(
        decided.contains("tool_class_of_command"),
        "what the classifier decided about a command is not carried into what the \
         operator is told:\n{decided}"
    );
    assert!(
        source.contains("let class = crate::tools::class_token(decided);"),
        "the question shows a class the pipeline did not decide, so a command read as \
         evidence is put to the operator as a write and they learn to wave the \
         question through"
    );
    assert!(
        source
            .contains("crate::tools::grant_class(&call.tool, action.as_deref(), decided)"),
        "what a grant is remembered against is a class the pipeline did not decide, so \
         answering once for a read grants a write"
    );
}

#[test]
fn the_mode_that_says_it_stops_asking_about_outside_reads_is_the_one_that_does() {
    let settings = read(SETTINGS);
    let said = table_of(&settings, "const REBEL_NOTES", SETTINGS);
    assert!(
        said.contains("reads outside the project are not put to you"),
        "the mode no longer says what it does about reads outside the project, so the \
         assertion below holds nothing:\n{said}"
    );
    let turn = one_line(&read(TURN));
    assert!(
        turn.contains(&one_line(
            "reaches_outside = !grants.rebel.is_active() && !bash_reaches_outside("
        )),
        "the mode says it stops putting outside reads to the operator and something \
         else decides it, so the two can disagree"
    );
}

#[test]
fn control_a_walk_over_a_decision_that_does_not_carry_the_step_finds_nothing() {
    let without = "    let must_ask = tainted.is_some()\n        || false;\n";
    let found = statement_after(without, "let must_ask = ", "a decision");
    assert!(
        !found.contains("reaches_outside"),
        "the walk reports a reason to ask that is not there"
    );
    assert!(
        found.contains("tainted.is_some()"),
        "the walk cannot read the decision it is pointed at: {found}"
    );
    let held = table_of(
        "const REBEL_NOTES: &[(&str, &str)] = &[(\"a; b\", \"c\")];\nlet x = 1;\n",
        "const REBEL_NOTES",
        "a table",
    );
    assert!(
        held.contains("\"c\"") && !held.contains("let x"),
        "the walk stops at a semicolon inside the table it is pointed at, so a row \
         written after one is never read: {held}"
    );
    let bodied = body_of("fn held() {\n  one();\n}\nfn after() {}\n", "fn held", "a file");
    assert_eq!(bodied, "fn held() {\n  one();\n}");
    assert_eq!(
        one_line("a  =\n        b  &&\n   c"),
        "a = b && c",
        "the walk reads the source as written rather than as one line, so any change \
         to how it is wrapped moves the gate"
    );
}
