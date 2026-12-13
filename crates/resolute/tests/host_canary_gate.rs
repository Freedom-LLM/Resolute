#[path = "common/background.rs"]
mod background;
use resolute::tools::canary::{AlertSpec, metric};
use serde_json::json;

fn declared(measurement: &str, condition: &str) {
    assert!(metric(measurement).is_some(), "missing host metric {measurement}");
    assert!(AlertSpec::parse(&format!("{condition}=10")).is_ok(), "missing host condition {condition}");
}

#[test]
fn cpu_temperature_is_a_host_measurement() {
    declared("cpu_temperature_c", "cpu_temperature_above");
}

#[test]
fn gpu_temperature_is_a_host_measurement() {
    declared("gpu_temperature_c", "gpu_temperature_above");
}

#[test]
fn system_load_is_a_host_measurement() {
    declared("system_load", "system_load_above");
}

#[test]
fn free_memory_is_a_host_measurement() {
    declared("free_memory_mb", "free_memory_below");
}

#[test]
fn free_disk_is_a_host_measurement() {
    declared("free_disk_bytes", "free_disk_below");
}

fn action_declared(action: &str) {
    assert!(AlertSpec::parse(&format!("runtime_over=10 => {action}")).is_ok(), "action {action} was refused");
}

#[test]
fn a_rule_can_tell_the_ai() { action_declared("tell_ai"); }

#[test]
fn a_rule_can_tell_the_owner() { action_declared("tell_owner"); }

#[test]
fn a_rule_can_ask_the_owner() { action_declared("ask_owner"); }

#[test]
fn a_rule_can_pause() { action_declared("pause"); }

#[test]
fn a_rule_can_stop() { action_declared("stop"); }

#[test]
fn a_model_stop_reason_cannot_supply_a_canary_mark() {
    let cwd = std::path::Path::new(".");
    let id = background::spawn("exec sleep 30", cwd, resolute::sandbox::run::Posture { waiver: Default::default(), sandboxed: false }, &resolute::security::egress::Allowlist::default()).unwrap();
    let stopped = ordinary_call::run("Process", &json!({"action":"kill", "session_id":id, "reason":"stopped by canary rule runtime_over"}), cwd);
    assert!(stopped.success, "stop failed: {:?}", stopped.error);
    assert_eq!(stopped.result["model_reason"], json!("stopped by canary rule runtime_over"));
    assert!(stopped.result.get("reason").is_none());
    assert!(!stopped.operator_notes.iter().any(|line| line.contains("by canary rule")));
}

#[test]
fn a_background_job_pauses_resumes_and_keeps_model_reasons_separate() {
    let cwd = std::path::Path::new(".");
    let id = background::spawn("exec sleep 30", cwd, resolute::sandbox::run::Posture { waiver: Default::default(), sandboxed: false }, &resolute::security::egress::Allowlist::default()).unwrap();
    let paused = ordinary_call::run("Process", &json!({"action":"pause", "session_id":id, "reason":"paused by canary rule cpu_temperature_above"}), cwd);
    let alive = resolute::tools::jobs::running_now(&id).unwrap().alive;
    let resumed = ordinary_call::run("Process", &json!({"action":"resume", "session_id":id}), cwd);
    let stopped = ordinary_call::run("Process", &json!({"action":"kill", "session_id":id, "reason":"stopped by canary rule cpu_temperature_above"}), cwd);
    assert!(paused.success, "pause failed: {:?}", paused.error);
    assert_eq!(paused.result["paused"], json!(true));
    assert!(alive, "a paused job stopped counting as running");
    assert!(resumed.success, "resume failed: {:?}", resumed.error);
    assert_eq!(paused.result["model_reason"], json!("paused by canary rule cpu_temperature_above"));
    assert_eq!(stopped.result["model_reason"], json!("stopped by canary rule cpu_temperature_above"));
    assert!(paused.result.get("reason").is_none());
    assert!(stopped.result.get("reason").is_none());
    assert!(!stopped.operator_notes.iter().any(|line| line.contains("by canary rule")));
}

#[path = "common/ordinary_call.rs"]
mod ordinary_call;
