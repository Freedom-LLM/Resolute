mod common;

use common::Fixture;

fn refused_values(key: &str, good: &str, bad: &[String], largest: i64) {
    let fixture = Fixture::new("held-count");
    fixture.write_config(good);
    let accepted = resolute::config::load_for_the_daemon(&fixture.home());
    assert!(accepted.is_ok(), "a representable count was refused: {accepted:?}");
    let mut faults = Vec::new();
    for text in bad {
        fixture.write_config(text);
        match resolute::config::load_for_the_daemon(&fixture.home()) {
            Ok(_) => faults.push(format!("{key} was accepted: {text}")),
            Err(why) => {
                let said = why.to_string();
                if !said.contains(key) || !said.contains(&largest.to_string()) { faults.push(said); }
            }
        }
    }
    assert!(faults.is_empty(), "values were accepted or refused without their held range: {faults:?}");
}

#[test]
fn a_tool_count_cannot_wrap_or_name_the_no_limit_sentinel() {
    refused_values("max_tool_calls_per_turn", "max_tool_calls_per_turn = 4294967294\n", &["max_tool_calls_per_turn = 4294967295\n".into(), "max_tool_calls_per_turn = 4294967296\n".into(), "max_tool_calls_per_turn = 8589934591\n".into()], 4294967294);
}

#[test]
fn a_per_tool_count_cannot_wrap_before_it_is_read() {
    refused_values("tool_budgets.Read", "[tool_budgets]\nRead = 4294967295\n", &["[tool_budgets]\nRead = 4294967296\n".into(), "[tool_budgets]\nRead = 8589934591\n".into()], 4294967295);
}

fn a_context_count_is_held(key: &str) {
    refused_values(&format!("context_management.{key}"), &format!("[context_management]\n{key} = 4294967295\n"), &[format!("[context_management]\n{key} = 4294967296\n"), format!("[context_management]\n{key} = 8589934591\n")], 4294967295);
}

#[test]
fn a_pruning_count_is_held_before_the_context_policy_reads_it() {
    a_context_count_is_held("force_prune_turns");
}

#[test]
fn a_pin_threshold_is_held_before_the_context_policy_reads_it() {
    a_context_count_is_held("pin_threshold");
}

#[test]
fn a_retrieval_count_is_held_before_the_context_policy_reads_it() {
    a_context_count_is_held("retrieval_budget");
}

#[test]
fn a_pin_budget_is_held_by_the_targets_index_width() {
    let largest = if usize::BITS >= 64 { i64::MAX } else { usize::MAX as i64 };
    let fixture = Fixture::new("addressable-context-count");
    fixture.write_config(&format!("[context_management]\npin_budget = {largest}\n"));
    assert!(resolute::config::load_for_the_daemon(&fixture.home()).is_ok(), "an addressable pin budget was refused");
    if usize::BITS < 64 {
        refused_values("context_management.pin_budget", &format!("[context_management]\npin_budget = {largest}\n"), &[format!("[context_management]\npin_budget = {}\n", largest.checked_add(1).unwrap())], largest);
    }
}

#[test]
fn one_sessions_memory_budget_cannot_exceed_the_whole_budget() {
    refused_values("daemon.session_memory_budget_mb", "[daemon]\nsession_memory_budget_mb = 4096\ntotal_memory_budget_mb = 4096\n", &["[daemon]\nsession_memory_budget_mb = 8192\ntotal_memory_budget_mb = 4096\n".into()], 4096);
}

#[test]
fn a_new_schema_count_refuses_a_value_it_cannot_hold() {
    use resolute::config::{diag::Diagnostics, load::parse_str, schema::{Field, Ty}, value::Layer};
    static FIELDS: &[Field] = &[Field { key: "queue_count", ty: Ty::Int { min: Some(0), max: Some(7), unlimited_zero: false, held_count: true }, default: None }];
    let mut diagnostics = Diagnostics::new();
    let mut table = parse_str(Layer::User, std::path::Path::new("configuration.toml"), "queue_count = 8\n", &mut diagnostics).unwrap().table;
    resolute::config::validate::validate(&mut table, FIELDS, &mut diagnostics);
    assert!(diagnostics.has_fatal(), "a schema count added outside the key list was clamped instead of refused: {diagnostics:?}");
    let refused = resolute::config::LoadError { diagnostics }.to_string();
    assert!(refused.contains("queue_count") && refused.contains("largest allowed value is 7"), "the new count's bound was not explained: {refused}");
    for (written, effective) in [("7", 7), ("0", 0), ("-1", 0)] {
        let mut diagnostics = Diagnostics::new();
        let mut table = parse_str(Layer::User, std::path::Path::new("configuration.toml"), &format!("queue_count = {written}\n"), &mut diagnostics).unwrap().table;
        resolute::config::validate::validate(&mut table, FIELDS, &mut diagnostics);
        assert!(!diagnostics.has_fatal(), "an allowed count or preserved lower clamp was refused: {diagnostics:?}");
        assert_eq!(table.get("queue_count").and_then(|entry| entry.node.as_integer()), Some(effective));
    }

}

#[test]
fn a_default_session_budget_is_named_as_the_default() {
    let fixture = Fixture::new("default-session-budget");
    fixture.write_config("[daemon]\ntotal_memory_budget_mb = 256\n");
    let refused = resolute::config::load_for_the_daemon(&fixture.home()).unwrap_err().to_string();
    assert!(refused.contains("(the default)") && refused.contains("512") && refused.contains("256") && refused.contains("daemon.session_memory_budget_mb"), "the unwritten default was not explained: {refused}");
    fixture.write_config("[daemon]\ntotal_memory_budget_mb = 256\nsession_memory_budget_mb = 512\n");
    let refused = resolute::config::load_for_the_daemon(&fixture.home()).unwrap_err().to_string();
    assert!(!refused.contains("(the default)"), "an explicitly supplied value was called the default: {refused}");
}
