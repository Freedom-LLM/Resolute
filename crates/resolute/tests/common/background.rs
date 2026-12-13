pub fn spawn(
    command: &str,
    cwd: &std::path::Path,
    posture: resolute::sandbox::run::Posture,
    egress: &resolute::security::egress::Allowlist,
) -> Result<String, String> {
    resolute::security::door_server::with_executable(std::path::Path::new(env!("CARGO_BIN_EXE_resolute")), || {
        resolute::tools::process::spawn(command, cwd, posture, egress)
    })
}
