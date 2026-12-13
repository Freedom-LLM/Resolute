#![allow(dead_code)]
pub fn run(tool: &str, args: &serde_json::Value, cwd: &std::path::Path) -> resolute::tools::exec::Outcome {
    run_with(tool, args, cwd, None)
}

pub fn run_with(tool: &str, args: &serde_json::Value, cwd: &std::path::Path, session: Option<&resolute::tools::exec::SessionContext<'_>>) -> resolute::tools::exec::Outcome {
    resolute::tools::exec::run_on_ticket(resolute::tools::exec::tickets_for(1).pop().unwrap(), tool, args, cwd, session, resolute::sandbox::run::Waiver::None)
}
