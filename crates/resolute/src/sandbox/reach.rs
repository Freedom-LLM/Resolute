use std::path::Path;

use super::classifier::{self, Layer};
use crate::tools::paths::{self, PathError};

fn is_harmless_device(resolved: &str) -> bool {
    const HARMLESS: &[&str] = &[
        "/dev/full",
        "/dev/null",
        "/dev/random",
        "/dev/stderr",
        "/dev/stdin",
        "/dev/stdout",
        "/dev/tty",
        "/dev/urandom",
        "/dev/zero",
    ];
    HARMLESS.contains(&resolved) || resolved.strip_prefix("/dev/fd/").is_some_and(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
}

fn network_redirect_refusal(resolved: &str) -> Option<String> {
    if !resolved.starts_with("/dev/tcp/") && !resolved.starts_with("/dev/udp/") {
        return None;
    }
    Some(format!(
        "Refused: `{resolved}` is not a file - it is bash's syntax for opening a network \
         connection. Tool network access goes through the egress bridge, which checks every \
         host and port against `egress_allowlist`, so a connection opened this way would \
         bypass the list rather than be checked against it. You must use a client that honors the \
         proxy environment (curl, wget, git, pip and most others do); a host it needs that \
         the bridge refuses is added to `[network] egress_allowlist`. The manual explains the refusal under \"When network access is refused\"."
    ))
}

pub(crate) fn outside(target: &str, cwd: &Path, home: Option<&Path>) -> Option<String> {
    if target.starts_with('~') && target != "~" && !target.starts_with("~/") {
        return Some(target.to_string());
    }
    match paths::normalize(target, cwd, home) {
        Err(PathError::Escape { resolved, .. }) => {
            if super::policy::declared_as_scratch(Path::new(&resolved))
                || is_harmless_device(target)
                || is_harmless_device(&resolved)
            {
                None
            } else {
                Some(resolved)
            }
        }
        _ => None,
    }
}

pub fn shell_write_refusal(command: &str, cwd: &Path, home: Option<&Path>) -> Option<String> {
    let targets = classifier::literal_write_targets_read_through_subshells(command);
    if let Some(target) = targets.iter().find(|target| target.starts_with('~') && target.as_str() != "~" && !target.starts_with("~/")) {
        return Some(format!("Refused: `{target}` uses a shell directory or user expansion whose destination is not known inside the project. You must write the full path inside the project. The operator can run the command directly if an outside destination is intended. The manual explains the refusal under \"When a file or project path is refused\"."));
    }
    let resolved = targets
        .iter()
        .find_map(|target| outside(target, cwd, home))?;
    Some(network_redirect_refusal(&resolved).unwrap_or_else(|| {
        format!(
            "Refused: this command writes to `{resolved}`, which is outside the project \
             and outside the scratch space Bash declares. Tools are confined to the \
             project directory. The operator must run the command directly if intended. The manual explains the refusal under \"When a file or project path is refused\"."
        )
    }))
}

pub fn reaches_outside(command: &str, cwd: &Path, home: Option<&Path>) -> Vec<String> {
    let mut out: Vec<String> = classifier::literal_path_operands(command)
        .iter()
        .filter_map(|target| outside(target, cwd, home))
        .collect();
    out.sort();
    out.dedup();
    out
}

pub fn shell_write_place_known(command: &str, layer: Option<Layer>, cwd: &Path, home: Option<&Path>, confined: bool) -> bool {
    shell_place_known_with_isolation(command, layer, cwd, home, classifier::filesystem_held(confined))
}

pub fn shell_place_known_with_isolation(command: &str, layer: Option<Layer>, cwd: &Path, home: Option<&Path>, filesystem_held: bool) -> bool {
    if !filesystem_held && classifier::runs_interpreter_code(command) {
        return false;
    }
    match layer {
        Some(Layer::Model | Layer::DefaultWrite) => return false,
        Some(Layer::StructuralWrite) => {}
        _ => return true,
    }
    let targets = classifier::literal_write_targets(command);
    !targets.is_empty()
        && classifier::every_write_target_is_literal(command)
        && !targets.iter().any(|target| {
            paths::normalize(target, cwd, home).is_ok_and(|path| paths::has_shared_file_name(&path))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_only_the_model_or_the_default_classified_names_no_known_place() {
        let cwd = Path::new("/proj");
        for layer in [Layer::Model, Layer::DefaultWrite] {
            assert!(
                !shell_write_place_known("frobnicate --all", Some(layer), cwd, None, true),
                "{layer:?}: a command the reader could not read was taken to name where it writes"
            );
        }
        assert!(
            shell_write_place_known("echo hi > notes.txt", Some(Layer::StructuralWrite), cwd, None, true),
            "the control: a literal redirect inside the project is a known place"
        );
        assert!(
            shell_write_place_known("ls", Some(Layer::Allowlist), cwd, None, true),
            "the control: an allowlisted command needs no place"
        );
    }

    #[test]
    fn a_session_whose_tools_are_not_confined_is_not_read_as_holding_the_filesystem() {
        let cwd = Path::new("/proj");
        assert!(
            !shell_write_place_known("python3 -c 'print(1)'", Some(Layer::Allowlist), cwd, None, false),
            "a session running its tools unconfined let a project grant cover interpreter-run code"
        );
        assert!(
            shell_write_place_known("ls", Some(Layer::Allowlist), cwd, None, false),
            "the control: a command that runs no interpreter still needs no place when unconfined"
        );
    }
}
