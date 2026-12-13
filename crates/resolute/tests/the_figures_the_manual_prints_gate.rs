#[path = "common/reads.rs"]
mod reads;

use std::path::PathBuf;

struct Printed {
    says: &'static str,
    word: &'static str,
    carries: u64,
}

fn manual() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs/manual.md");
    let text = reads::must_read(&path);
    let mut flowed = String::new();
    for line in text.lines() {
        flowed.push_str(line.trim_end());
        flowed.push(' ');
    }
    flowed
}

fn spellings(number: u64) -> &'static [&'static str] {
    match number {
        1 => &["one", "once"],
        2 => &["two", "twice"],
        3 => &["three"],
        4 => &["four"],
        5 => &["five"],
        8 => &["eight"],
        10 => &["ten"],
        16 => &["sixteen"],
        25 => &["25"],
        32768 => &["32768"],
        _ => &[],
    }
}

fn declared_number(dotted: &str) -> u64 {
    let table = resolute::config::validate::defaults();
    let held = resolute::config::value::get(&table, dotted)
        .and_then(|entry| entry.node.as_integer())
        .unwrap_or_else(|| panic!("`{dotted}` declares no default, so the row is empty"));
    u64::try_from(held).expect("a declared default is not negative")
}

fn rows() -> Vec<Printed> {
    use resolute::gateway::error::AdapterError;
    let rate = resolute::gateway::fallback::policy_for(&AdapterError::RateLimitError {
        retry_after: None,
        detail: String::new(),
    });
    let overloaded =
        resolute::gateway::fallback::policy_for(&AdapterError::ModelOverloaded(String::new()));
    vec![
        Printed {
            says: "conservative 32768-token limit",
            word: "32768",
            carries: u64::from(resolute::context::fit::UNKNOWN_WINDOW),
        },
        Printed {
            says: "sends SIGTERM to the session's process tree, gives it five seconds to finish",
            word: "five",
            carries: resolute::sandbox::kill::SIGKILL_GRACE.as_secs(),
        },
        Printed {
            says: "Resolute waits ten seconds for a reply",
            word: "ten",
            carries: resolute::hooks::runner::HOOK_TIMEOUT.as_secs(),
        },
        Printed {
            says: "restarted with backoff, and after three failed restarts it is marked dead",
            word: "three",
            carries: resolute::hooks::runner::MAX_RESTARTS as u64,
        },
        Printed {
            says: "three failed health checks in a row mark a configured server dead",
            word: "three",
            carries: u64::from(resolute::mcp::limits::HEALTH_FAILURES_TO_DEAD),
        },
        Printed {
            says: "which defaults to 25 percent of the model window",
            word: "25",
            carries: declared_number("context_management.pin_share"),
        },
        Printed {
            says: "A result retrieved twice",
            word: "twice",
            carries: declared_number("context_management.pin_threshold"),
        },
        Printed {
            says: "gets three attempts in total",
            word: "three",
            carries: u64::from(resolute::plugin::supervisor::DEFAULT_MAX_RETRIES),
        },
        Printed {
            says: "A rate limit retries the same model up to three times",
            word: "three",
            carries: u64::from(rate.retries),
        },
        Printed {
            says: "An overloaded model gets one two-second retry",
            word: "one",
            carries: u64::from(overloaded.retries),
        },
        Printed {
            says: "An overloaded model gets one two-second retry",
            word: "two",
            carries: overloaded
                .backoff
                .expect("an overloaded model waits before it is asked again")
                .as_secs(),
        },
    ]
}

#[test]
fn every_number_the_manual_spells_out_is_the_number_the_build_carries() {
    let flowed = manual();
    for row in rows() {
        let admitted = spellings(row.carries);
        assert!(
            admitted.contains(&row.word),
            "the build carries {} where the manual writes `{}`, so an operator plans \
             against a figure this build does not use:\n  {}",
            row.carries,
            row.word,
            row.says
        );
        assert!(
            row.says.contains(row.word),
            "this row watches a word its own sentence does not use, so it can never \
             fail:\n  {}",
            row.says
        );
        assert!(
            flowed.contains(row.says),
            "no sentence in the manual reads like this, so the figure beside \
             it is watched by nothing:\n  {}",
            row.says
        );
    }
}

#[test]
fn the_lists_the_manual_prints_are_the_lists_the_build_restarts_on() {
    let flowed = manual();
    for (says, carried) in [
        (
            "waiting 1, 2 and 4 seconds between attempts",
            resolute::mcp::client::RECONNECT_BACKOFF_SECS,
        ),
        (
            "backoff_seconds = [4, 8, 16]",
            resolute::plugin::supervisor::DEFAULT_BACKOFF_SECONDS,
        ),
    ] {
        assert!(
            flowed.contains(says),
            "no sentence in the manual reads like this:\n  {says}"
        );
        let printed: Vec<String> = says
            .split(|c: char| !c.is_ascii_digit())
            .filter(|number| !number.is_empty())
            .map(str::to_string)
            .collect();
        let taken: Vec<String> = carried.iter().map(|step| step.to_string()).collect();
        assert_eq!(
            printed, taken,
            "the manual prints these waits and the build takes others:\n  {says}"
        );
    }
}

#[test]
fn control_a_figure_that_moves_is_caught_and_a_sentence_that_goes_is_caught() {
    let flowed = manual();
    assert!(
        !spellings(11).contains(&"five"),
        "the spelling table admits a word for a number it is not, so a figure that \
         moved would still match"
    );
    assert!(
        !flowed.contains("gives it eleven seconds to finish"),
        "the walk finds a sentence the manual does not carry, so every row passes"
    );
    assert!(
        spellings(5).contains(&"five"),
        "the spelling table refuses the word it is written for, so every row fails \
         for the wrong reason"
    );
}

#[test]
fn the_conservative_context_window_has_a_row_tied_to_the_build() {
    let row = rows().into_iter().find(|row| row.says.contains("conservative"))
        .expect("the conservative window printed in the manual is not watched");
    assert_eq!(row.carries, u64::from(resolute::context::fit::UNKNOWN_WINDOW));
}

#[test]
fn the_context_length_setting_uses_the_operator_ownership_form() {
    let text = manual();
    let paragraph = text.split("`model.context_length` bounds").nth(1).unwrap().split("A model manifest").next().unwrap();
    assert!(paragraph.contains("Only you may set it; a project cannot."), "{paragraph}");
}
