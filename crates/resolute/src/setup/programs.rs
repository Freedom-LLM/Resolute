use std::io;

use crate::install::optional::Lack;

use super::prompt::Prompt;

pub const STEP: &str = "Step 6: optional programs";

pub const NOTHING_MISSING: &str = "Step 6: optional programs - every tool has what it needs.";

pub const ASKED_FIRST: &str = "Some tools need programs this machine does not have. Each one is offered below; nothing is installed unless you say yes.";

pub const RUNS_WITH_SUDO: &str = "It runs with sudo, so it asks for your password.";

pub trait Installer {
    fn install(&mut self, command: &str) -> io::Result<bool>;
}

pub struct Shell;

impl Installer for Shell {
    fn install(&mut self, command: &str) -> io::Result<bool> {
        std::process::Command::new("sh").arg("-c").arg(command).status().map(|status| status.success())
    }
}

pub struct NothingRuns;

impl Installer for NothingRuns {
    fn install(&mut self, command: &str) -> io::Result<bool> {
        Err(io::Error::other(format!("nothing is installed here, and `{command}` was asked for")))
    }
}

pub fn for_the_unattended(lacking: &[Lack]) -> Vec<String> {
    if lacking.is_empty() {
        return Vec::new();
    }
    let mut said = vec!["Some tools need programs this machine does not have. From a terminal, run each command you want:".to_string()];
    said.extend(lacking.iter().map(|lack| format!("  {}: {}", lack.said, lack.install)));
    said
}

pub fn offer(p: &mut dyn Prompt, lacking: &[Lack], installer: &mut dyn Installer) -> io::Result<Vec<&'static str>> {
    if lacking.is_empty() {
        p.say("");
        p.say(NOTHING_MISSING);
        return Ok(Vec::new());
    }
    p.say("");
    p.say(STEP);
    p.say(ASKED_FIRST);
    let mut ran = Vec::new();
    let mut offered: Vec<&'static str> = Vec::new();
    for lack in lacking {
        p.say("");
        p.say(&format!("{}.", lack.said));
        if offered.contains(&lack.install) {
            p.say(&format!("The command offered above covers it: {}", lack.install));
            continue;
        }
        offered.push(lack.install);
        p.say(&format!("Command: {}", lack.install));
        if lack.needs_sudo() {
            p.say(RUNS_WITH_SUDO);
        }
        if !p.confirm("Run it now?", false)? {
            p.say(&format!("Not installed. Later: {}", lack.install));
            continue;
        }
        ran.push(lack.install);
        match installer.install(lack.install) {
            Ok(true) if lack.is_met_now() => p.say("Installed. A new session offers the tool."),
            Ok(true) => p.say(&format!("The command finished, and {} is still not on this PATH. Open a new terminal, or check what it installed.", lack.programs.join(" or "))),
            Ok(false) => p.say(&format!("The command failed; nothing else was changed. Run it yourself to see why: {}", lack.install)),
            Err(why) => p.say(&format!("The command could not be started ({why}). Run it yourself: {}", lack.install)),
        }
    }
    Ok(ran)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::prompt::Scripted;

    struct Recorded {
        asked: Vec<String>,
        answer: io::Result<bool>,
    }

    impl Installer for Recorded {
        fn install(&mut self, command: &str) -> io::Result<bool> {
            self.asked.push(command.to_string());
            match &self.answer {
                Ok(done) => Ok(*done),
                Err(why) => Err(io::Error::other(why.to_string())),
            }
        }
    }

    fn lack(said: &str, program: &'static [&'static str], install: &'static str) -> Lack {
        Lack { said: said.to_string(), programs: program, install }
    }

    fn missing() -> Vec<Lack> {
        vec![
            lack("Notebook: jupyter is not installed, so `execute` is unavailable", &["resolute-no-such-jupyter"], "sudo apt install jupyter-nbconvert python3-ipykernel"),
            lack("Convert cannot convert images: magick or convert is not installed", &["resolute-no-such-magick"], "sudo apt install imagemagick"),
            lack("A user-level helper is missing", &["sh"], "pip install --user helper"),
        ]
    }

    #[test]
    fn setup_offers_each_missing_program_and_runs_only_the_ones_the_operator_says_yes_to() {
        let mut p = Scripted::new(&["n", "y", "y"]);
        let mut installer = Recorded { asked: Vec::new(), answer: Ok(true) };
        let ran = offer(&mut p, &missing(), &mut installer).unwrap();
        let said = p.output();
        assert_eq!(installer.asked, vec!["sudo apt install imagemagick", "pip install --user helper"], "a command was run that the operator did not choose, or one chosen was not run");
        assert_eq!(ran, vec!["sudo apt install imagemagick", "pip install --user helper"]);
        assert!(said.contains(STEP) && said.contains(ASKED_FIRST), "the step does not say nothing is installed unasked: {said}");
        for line in ["Command: sudo apt install jupyter-nbconvert python3-ipykernel", "Not installed. Later: sudo apt install jupyter-nbconvert python3-ipykernel", "Command: pip install --user helper"] {
            assert!(said.contains(line), "setup does not say `{line}`: {said}");
        }
        assert_eq!(said.matches(RUNS_WITH_SUDO).count(), 2, "a command needing sudo is not said to, or one that does not is: {said}");
        assert!(said.contains("The command finished, and resolute-no-such-magick is still not on this PATH"), "a command that left the program missing is reported installed: {said}");
        assert!(said.contains("Installed. A new session offers the tool."), "a command that put its program on PATH is not reported installed: {said}");
    }

    #[test]
    fn no_answer_installs_nothing_and_a_failed_command_says_how_to_see_why() {
        let mut quiet = Scripted::new(&["", "", ""]);
        let mut untouched = Recorded { asked: Vec::new(), answer: Ok(true) };
        offer(&mut quiet, &missing(), &mut untouched).unwrap();
        assert!(untouched.asked.is_empty(), "pressing Enter installed something: {:?}", untouched.asked);
        let mut p = Scripted::new(&["y", "n", "n"]);
        let mut failing = Recorded { asked: Vec::new(), answer: Ok(false) };
        offer(&mut p, &missing(), &mut failing).unwrap();
        assert!(p.output().contains("The command failed; nothing else was changed. Run it yourself to see why: sudo apt install jupyter-nbconvert python3-ipykernel"));
        let mut none = Scripted::new(&[]);
        let ran = offer(&mut none, &[], &mut NothingRuns).unwrap();
        assert!(ran.is_empty() && none.output().contains(NOTHING_MISSING), "a machine with everything is not told so");
    }

    #[test]
    fn a_setup_with_no_terminal_prints_the_list_with_each_command() {
        let printed = for_the_unattended(&missing()).join("\n");
        assert!(printed.contains("Notebook: jupyter is not installed, so `execute` is unavailable: sudo apt install jupyter-nbconvert python3-ipykernel"), "{printed}");
        assert!(printed.contains("Convert cannot convert images: magick or convert is not installed: sudo apt install imagemagick"), "{printed}");
        assert!(for_the_unattended(&[]).is_empty(), "a machine with everything prints a list");
    }
}
