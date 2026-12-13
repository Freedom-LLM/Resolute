#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dependency {
    pub tool: &'static str,
    pub programs: &'static [&'static str],
    pub message: &'static str,
    pub install: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capability {
    pub tool: &'static str,
    pub what: &'static str,
    pub programs: &'static [&'static str],
    pub install: &'static str,
}

pub const CAPABILITIES: &[Capability] = &[
    Capability { tool: "Convert", what: "Markdown, HTML and Word documents", programs: &["pandoc"], install: "sudo apt install pandoc" },
    Capability { tool: "Convert", what: "office documents and PDF", programs: &["libreoffice", "soffice"], install: "sudo apt install libreoffice-writer" },
    Capability { tool: "Convert", what: "images", programs: &["magick", "convert"], install: "sudo apt install imagemagick" },
    Capability { tool: "Convert", what: "audio and video", programs: &["ffmpeg"], install: "sudo apt install ffmpeg" },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lack {
    pub said: String,
    pub programs: &'static [&'static str],
    pub install: &'static str,
}

impl Lack {
    pub fn needs_sudo(&self) -> bool {
        self.install.split_whitespace().next() == Some("sudo")
    }

    pub fn is_met_now(&self) -> bool {
        self.programs.iter().any(|program| on_path(program))
    }
}

pub fn what_this_machine_lacks() -> Vec<Lack> {
    let mut lacking: Vec<Lack> = DEPENDENCIES
        .iter()
        .filter_map(|dependency| dependency.status_message().map(|message| Lack { said: message.trim_end_matches('.').to_string(), programs: dependency.programs, install: dependency.install }))
        .collect();
    lacking.extend(
        CAPABILITIES
            .iter()
            .filter(|capability| !capability.programs.iter().any(|program| on_path(program)))
            .map(|capability| Lack {
                said: format!("{} cannot convert {}: {} was not found as a file on the host PATH", capability.tool, capability.what, capability.programs.join(" or ")),
                programs: capability.programs,
                install: capability.install,
            }),
    );
    lacking
}

pub fn what_this_machine_cannot_do() -> Vec<String> {
    what_this_machine_lacks().iter().map(what_a_lack_says).collect()
}

fn what_a_lack_says(lack: &Lack) -> String {
    match lack.programs.contains(&"jupyter") {
        true => format!("{} (ask the operator to run `{}`; where pip is installed, the agent may instead install into Resolute's tools folder with `python3 -m pip install --user nbconvert ipykernel` after normal write approval; typed in a terminal outside Resolute on a system Python that refuses pip installs, such as Ubuntu 24.04, that command is refused, so there run the operator's command)", lack.said, lack.install),
        false => format!("{} (ask the operator to run `{}`)", lack.said, lack.install),
    }
}

pub const DEPENDENCIES: &[Dependency] = &[
    Dependency {
        tool: "Bash",
        programs: &["bash"],
        message: "Bash tool unavailable: no bash file was found on the host PATH. The operator must check PATH and executable permissions, or install bash if absent (on Alpine: `apk add bash`), then retry. Bash normally launches bash; simple Git reads may use the restricted Git reader.",
        install: "sudo apt install bash",
    },
    Dependency {
        tool: "Git",
        programs: &["git"],
        message: "Git tool unavailable: git was not found on the host PATH. Neither is `git` under Bash - \
                  the operator checks the installation and PATH.",
        install: "sudo apt install git",
    },
    Dependency {
        tool: "Orchestrate",
        programs: &["docker", "podman"],
        message: "Orchestrate tool unavailable: neither docker nor podman was found on the host PATH.",
        install: "sudo apt install podman",
    },
    Dependency {
        tool: "Notebook",
        programs: &["jupyter"],
        message: "Notebook: jupyter was not found on the host PATH, so `execute` is unavailable. Read and \
                  edit work.",
        install: "sudo apt install jupyter-nbconvert python3-ipykernel",
    },
];

pub const NOT_INSTALLED: &str =
    "That tool needs a program this machine does not have. `resolute doctor` names it.";

pub const NO_EDITOR: &str = "No editor available. Set $EDITOR to write a prompt in one.";

pub fn editor() -> Option<String> {
    if let Some(configured) = std::env::var_os("EDITOR")
        && !configured.is_empty()
    {
        return Some(configured.to_string_lossy().into_owned());
    }
    on_path("vi").then(|| "vi".to_string())
}

pub fn on_path(program: &str) -> bool {
    crate::install::tools::managed_program_on_path(program) || std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
}

impl Dependency {
    pub fn satisfied(&self) -> bool {
        self.programs.iter().any(|p| on_path(p))
    }

    pub fn status_message(&self) -> Option<&'static str> {
        (!self.satisfied()).then_some(self.message)
    }
}

pub fn message_for(tool: &str) -> Option<&'static str> {
    DEPENDENCIES
        .iter()
        .find(|d| d.tool == tool)
        .map(|d| d.message)
}

pub fn missing_program_message(tool: &str, program: &str) -> String {
    format!("{tool} unavailable: `{program}` was not found as a file on the host PATH. The operator must check the installation and PATH; file presence alone does not verify executable permissions, interpreters or visibility inside the tool confinement.")
}

pub(crate) fn launch_failure(tool: &str, program: &str, why: &std::io::Error) -> String {
    let present = on_path(program);
    launch_failure_with_presence(tool, program, why, present)
}

fn launch_failure_with_presence(tool: &str, program: &str, why: &std::io::Error, present: bool) -> String {
    if why.kind() == std::io::ErrorKind::NotFound && !present { return missing_program_message(tool, program); }
    format!("{tool}: `{program}` could not be launched: {why}. Host file presence does not prove launchability: the operator must inspect executable permissions, the interpreter or loader, PATH and visibility in the tool confinement before retrying.")
}

pub fn missing() -> Vec<&'static Dependency> {
    DEPENDENCIES.iter().filter(|d| !d.satisfied()).collect()
}

pub fn user_install_policy() -> &'static str {
    "The agent may install Python packages nbconvert and ipykernel with `python3 -m pip install --user nbconvert ipykernel` into Resolute's persistent tools folder from a fresh session that holds no untrusted content. Resolute permits that install only inside its tools folder: typed in a terminal outside Resolute on a system Python that refuses pip installs, such as Ubuntu 24.04, the same command is refused, and the operator's route there is `sudo apt install jupyter-nbconvert python3-ipykernel`. Every install asks, including under Rebel, and its executables and startup hooks are reviewed before publication. Global npm packages use `npm install -g <package>` in that folder. If Python or pip is missing, ask the operator to run `sudo apt install python3 python3-pip`. System packages require the operator: bash (`sudo apt install bash`), git (`sudo apt install git`), podman (`sudo apt install podman`), pandoc (`sudo apt install pandoc`), LibreOffice (`sudo apt install libreoffice-writer`), ImageMagick (`sudo apt install imagemagick`) and ffmpeg (`sudo apt install ffmpeg`). Use the host's package manager when it is not apt."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_messages_are_the_declared_sentences() {
        let by_tool = |name: &str| {
            DEPENDENCIES
                .iter()
                .find(|d| d.tool == name)
                .unwrap_or_else(|| panic!("{name} should be listed"))
        };
        assert_eq!(
            by_tool("Git").message,
            "Git tool unavailable: git was not found on the host PATH. Neither is `git` under Bash - the \
             operator checks the installation and PATH."
        );
        assert_eq!(
            by_tool("Orchestrate").message,
            "Orchestrate tool unavailable: neither docker nor podman was found on the host PATH."
        );
        assert_eq!(
            by_tool("Notebook").message,
            "Notebook: jupyter was not found on the host PATH, so `execute` is unavailable. Read and edit work."
        );
    }

    #[test]
    fn every_declared_dependency_answers_by_tool_name() {
        for dep in DEPENDENCIES {
            assert_eq!(
                message_for(dep.tool),
                Some(dep.message),
                "`{}` is a declared dependency and a tool asking for its sentence by name \
                 gets the stand-in instead",
                dep.tool
            );
        }
        assert_eq!(message_for("NotATool"), None);
    }

    #[test]
    fn orchestrate_accepts_either_container_runtime() {
        let orchestrate = DEPENDENCIES
            .iter()
            .find(|d| d.tool == "Orchestrate")
            .unwrap();
        assert_eq!(orchestrate.programs, &["docker", "podman"]);
    }

    #[test]
    fn no_http_client_is_listed_as_a_dependency() {
        for dep in DEPENDENCIES {
            for program in dep.programs {
                assert!(
                    !matches!(*program, "curl" | "wget"),
                    "{program} must not be a dependency"
                );
            }
        }
    }

    #[test]
    fn a_present_dependency_produces_no_message() {
        let dep = Dependency {
            tool: "Test",
            programs: &["sh"],
            message: "should not appear",
            install: "sudo apt install sh",
        };
        assert!(dep.satisfied());
        assert_eq!(dep.status_message(), None);
    }

    #[test]
    fn an_absent_dependency_produces_its_message() {
        let dep = Dependency {
            tool: "Test",
            programs: &["definitely-not-a-real-program-xyzzy"],
            message: "Test tool unavailable.",
            install: "sudo apt install test",
        };
        assert!(!dep.satisfied());
        assert_eq!(dep.status_message(), Some("Test tool unavailable."));
    }

    #[test]
    fn the_operator_is_offered_commands_the_system_package_manager_runs() {
        let notebook = DEPENDENCIES.iter().find(|dependency| dependency.tool == "Notebook").unwrap();
        assert_eq!(notebook.install, "sudo apt install jupyter-nbconvert python3-ipykernel", "the Notebook offer is not the Ubuntu packages that provide jupyter, nbconvert and the Python kernel");
        let by_pip: Vec<&str> = DEPENDENCIES.iter().map(|dependency| dependency.install).chain(CAPABILITIES.iter().map(|capability| capability.install)).filter(|install| install.split_whitespace().any(|word| word.starts_with("pip"))).collect();
        assert!(by_pip.is_empty(), "the operator is offered a pip install, which an externally managed system Python refuses: {by_pip:?}");
        let said = what_a_lack_says(&Lack { said: notebook.message.trim_end_matches('.').to_string(), programs: notebook.programs, install: notebook.install });
        assert!(said.contains("ask the operator to run `sudo apt install jupyter-nbconvert python3-ipykernel`") && said.contains("`python3 -m pip install --user nbconvert ipykernel` after normal write approval"), "the Notebook note does not give the operator's command and the agent's own install: {said}");
        for told in [said.as_str(), user_install_policy()] {
            assert!(told.contains("typed in a terminal outside Resolute") && told.contains("Ubuntu 24.04") && told.contains("refused"), "a tester who types the agent's pip install in a terminal outside Resolute on Ubuntu 24.04 is not told it is refused there: {told}");
        }
        assert!(user_install_policy().contains("`sudo apt install jupyter-nbconvert python3-ipykernel`"), "the doctor's install policy gives no route that works on a system Python that refuses pip installs");
    }

    #[test]
    fn what_this_machine_cannot_do_names_each_missing_program_and_its_command() {
        let said = what_this_machine_cannot_do();
        for dependency in DEPENDENCIES {
            let named = said.iter().any(|line| line.contains(dependency.install));
            assert_eq!(named, !dependency.satisfied(), "{}: {said:?}", dependency.tool);
        }
        for capability in CAPABILITIES {
            let named = said.iter().any(|line| line.contains(capability.install));
            assert_eq!(named, !capability.programs.iter().any(|program| on_path(program)), "{}: {said:?}", capability.what);
        }
    }

    #[test]
    fn the_editor_falls_back_exactly_once() {
        assert_eq!(
            NO_EDITOR,
            "No editor available. Set $EDITOR to write a prompt in one."
        );

        unsafe { std::env::set_var("EDITOR", "my-editor") };
        assert_eq!(editor().as_deref(), Some("my-editor"));

        unsafe { std::env::remove_var("EDITOR") };
        assert!(matches!(editor().as_deref(), Some("vi") | None));
    }

    #[test]
    fn missing_never_panics_on_this_machine() {
        let _ = missing();
    }
}

#[cfg(test)]
mod statement_guards {
    #[test]
    fn does_the_launch_failure_statement_keep_interpreter_causes_open() {
        let absent = super::launch_failure_with_presence("Scan", "checker", &std::io::Error::from(std::io::ErrorKind::NotFound), false);
        let present = super::launch_failure_with_presence("Scan", "checker", &std::io::Error::from(std::io::ErrorKind::NotFound), true);
        assert!(absent.contains("PATH"));
        assert!(present.contains("interpreter") && present.contains("confinement") && !present.contains("is not installed"), "{present}");
    }
}
