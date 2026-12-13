use std::io::{self, BufRead, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    pub id: &'static str,
    pub label: &'static str,
    pub note: Option<&'static str>,
}

impl Choice {
    pub const fn new(id: &'static str, label: &'static str) -> Choice {
        Choice {
            id,
            label,
            note: None,
        }
    }

    pub const fn noted(id: &'static str, label: &'static str, note: &'static str) -> Choice {
        Choice {
            id,
            label,
            note: Some(note),
        }
    }
}

pub trait Prompt {
    fn select(&mut self, title: &str, choices: &[Choice]) -> io::Result<&'static str>;
    fn input(&mut self, question: &str, secret: bool) -> io::Result<String>;
    fn confirm(&mut self, question: &str, default_yes: bool) -> io::Result<bool>;
    fn say(&mut self, line: &str);
}

pub struct Terminal<R: BufRead, W: Write> {
    input: R,
    output: W,
    hides_secrets: bool,
    at_a_terminal: bool,
    answers_read: usize,
    step: String,
    asked: String,
}

impl Terminal<io::BufReader<io::Stdin>, io::Stdout> {
    pub fn stdio() -> Self {
        let at_a_terminal = io::IsTerminal::is_terminal(&io::stdin());
        Terminal {
            input: io::BufReader::new(io::stdin()),
            output: io::stdout(),
            hides_secrets: at_a_terminal,
            at_a_terminal,
            answers_read: 0,
            step: String::new(),
            asked: String::new(),
        }
    }
}

impl<R: BufRead, W: Write> Terminal<R, W> {
    pub fn new(input: R, output: W) -> Self {
        Terminal {
            input,
            output,
            hides_secrets: false,
            at_a_terminal: false,
            answers_read: 0,
            step: String::new(),
            asked: String::new(),
        }
    }

    pub fn ended_part_way(&self, continue_with: &str) -> Option<String> {
        if !self.at_a_terminal && self.answers_read == 0 {
            return None;
        }
        let in_step = match self.step.is_empty() {
            true => String::new(),
            false => format!(" ({})", self.step),
        };
        Some(format!(
            "Input ended at \"{}\"{in_step}; that question and every one after it were left unanswered. Continue: {continue_with}",
            self.asked
        ))
    }

    fn read_line(&mut self) -> io::Result<String> {
        self.read_line_as_typed().map(|line| line.trim().to_string())
    }

    fn read_line_as_typed(&mut self) -> io::Result<String> {
        let mut line = String::new();
        let read = self.input.read_line(&mut line)?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "input ended while the wizard was waiting for an answer",
            ));
        }
        self.answers_read += 1;
        Ok(line.trim_end_matches(['\r', '\n']).to_string())
    }
}

impl<R: BufRead, W: Write> Prompt for Terminal<R, W> {
    fn select(&mut self, title: &str, choices: &[Choice]) -> io::Result<&'static str> {
        self.asked = title.to_string();
        loop {
            writeln!(self.output, "\n{title}\n")?;
            for (n, choice) in choices.iter().enumerate() {
                writeln!(self.output, "  {}. {}", n + 1, choice.label)?;
                if let Some(note) = choice.note {
                    writeln!(self.output, "     {note}")?;
                }
            }
            write!(self.output, "\nSelect [1-{}]: ", choices.len())?;
            self.output.flush()?;

            let answer = self.read_line()?;
            match answer.parse::<usize>() {
                Ok(n) if n >= 1 && n <= choices.len() => return Ok(choices[n - 1].id),
                _ => writeln!(
                    self.output,
                    "'{answer}' is not one of the options. Enter a number from 1 to {}.",
                    choices.len()
                )?,
            }
        }
    }

    fn input(&mut self, question: &str, secret: bool) -> io::Result<String> {
        self.asked = question.to_string();
        if secret && self.hides_secrets {
            self.output.flush()?;
            return match crate::cli::secret::read_hidden_line(question)? {
                Some(line) => {
                    self.answers_read += 1;
                    Ok(line.trim_end_matches(['\r', '\n']).to_string())
                }
                None => Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "input ended while the wizard was waiting for an answer",
                )),
            };
        }
        if secret {
            writeln!(
                self.output,
                "\n(Input is visible as you type.)"
            )?;
        }
        write!(self.output, "{question}: ")?;
        self.output.flush()?;
        if secret {
            return self.read_line_as_typed();
        }
        self.read_line()
    }

    fn confirm(&mut self, question: &str, default_yes: bool) -> io::Result<bool> {
        self.asked = question.to_string();
        let hint = if default_yes { "[Y/n]" } else { "[y/N]" };
        loop {
            write!(self.output, "{question} {hint} ")?;
            self.output.flush()?;
            let answer = self.read_line()?.to_lowercase();
            match answer.as_str() {
                "" => return Ok(default_yes),
                "y" | "yes" => return Ok(true),
                "n" | "no" => return Ok(false),
                _ => writeln!(self.output, "Answer y or n.")?,
            }
        }
    }

    fn say(&mut self, line: &str) {
        if line.starts_with("Step ") {
            self.step = line.split(" - ").next().unwrap_or(line).to_string();
        }
        let _ = writeln!(self.output, "{line}");
    }
}

pub struct Scripted {
    answers: Vec<String>,
    next: usize,
    pub transcript: Vec<String>,
}

impl Scripted {
    pub fn new(answers: &[&str]) -> Scripted {
        Scripted {
            answers: answers.iter().map(|s| s.to_string()).collect(),
            next: 0,
            transcript: Vec::new(),
        }
    }

    fn take(&mut self) -> io::Result<String> {
        let answer = self.answers.get(self.next).cloned().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("the script ran out after {} answers", self.next),
            )
        })?;
        self.next += 1;
        Ok(answer)
    }

    pub fn output(&self) -> String {
        self.transcript.join("\n")
    }

    pub fn exhausted(&self) -> bool {
        self.next == self.answers.len()
    }
}

impl Prompt for Scripted {
    fn select(&mut self, title: &str, choices: &[Choice]) -> io::Result<&'static str> {
        self.transcript.push(title.to_string());
        for choice in choices {
            self.transcript.push(format!("  {}", choice.label));
        }
        let answer = self.take()?;
        choices
            .iter()
            .find(|c| c.id == answer)
            .map(|c| c.id)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("'{answer}' is not one of the offered ids"),
                )
            })
    }

    fn input(&mut self, question: &str, _secret: bool) -> io::Result<String> {
        self.transcript.push(question.to_string());
        self.take()
    }

    fn confirm(&mut self, question: &str, default_yes: bool) -> io::Result<bool> {
        self.transcript.push(question.to_string());
        let answer = self.take()?.to_lowercase();
        Ok(match answer.as_str() {
            "" => default_yes,
            "y" | "yes" => true,
            _ => false,
        })
    }

    fn say(&mut self, line: &str) {
        self.transcript.push(line.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MENU: &[Choice] = &[Choice::new("a", "Alpha"), Choice::new("b", "Bravo")];

    macro_rules! terminal {
        ($input:expr) => {
            Terminal::new(io::BufReader::new($input.as_bytes()), Vec::new())
        };
    }

    #[test]
    fn terminal_select_maps_a_number_to_an_id() {
        let mut t = terminal!("2\n");
        assert_eq!(t.select("Pick", MENU).unwrap(), "b");
    }

    #[test]
    fn terminal_select_reprompts_on_a_bad_answer() {
        let mut t = terminal!("9\nzero\n1\n");
        assert_eq!(t.select("Pick", MENU).unwrap(), "a");
        let shown = String::from_utf8(t.output).unwrap();
        assert!(shown.contains("is not one of the options"));
    }

    #[test]
    fn terminal_confirm_honors_the_default_on_a_bare_enter() {
        let mut t = terminal!("\n");
        assert!(!t.confirm("Enable?", false).unwrap());
        let mut t = terminal!("\n");
        assert!(t.confirm("Enable?", true).unwrap());
    }

    #[test]
    fn terminal_confirm_accepts_long_and_short_forms() {
        for (answer, expected) in [("y", true), ("yes", true), ("n", false), ("no", false)] {
            let line = format!("{answer}\n");
            let mut t = terminal!(line);
            assert_eq!(t.confirm("Enable?", false).unwrap(), expected);
        }
    }

    #[test]
    fn terminal_reprompts_on_an_unparseable_confirm() {
        let mut t = terminal!("maybe\ny\n");
        assert!(t.confirm("Enable?", false).unwrap());
        let shown = String::from_utf8(t.output).unwrap();
        assert!(shown.contains("Answer y or n."));
    }

    #[test]
    fn eof_is_an_error_not_a_silent_run_of_defaults() {
        let mut t = terminal!("");
        let err = t.confirm("Enable?", false).expect_err("EOF should fail");
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn an_input_that_ends_after_an_answer_names_where_it_ended_and_how_to_continue() {
        let mut t = terminal!("2\n");
        t.say("Step 1: model");
        assert_eq!(t.select("Pick", MENU).unwrap(), "b");
        assert!(t.confirm("Enable?", false).is_err());
        let said = t.ended_part_way("`resolute setup`").expect("an input that ended after an answer was taken for no input at all");
        assert!(said.contains("Input ended at \"Enable?\"") && said.contains("(Step 1: model)") && said.ends_with("Continue: `resolute setup`"), "{said}");
    }

    #[test]
    fn an_input_with_no_answer_at_all_off_a_terminal_is_not_an_input_that_ended_part_way() {
        let mut t = terminal!("");
        assert!(t.confirm("Enable?", false).is_err());
        assert_eq!(t.ended_part_way("`resolute setup`"), None);
    }

    #[test]
    fn a_secret_input_warns_that_it_will_be_visible() {
        let mut t = terminal!("tk-test\n");
        assert_eq!(t.input("API key", true).unwrap(), "tk-test");
        let shown = String::from_utf8(t.output).unwrap();
        assert!(shown.contains("visible as you type"));
    }

    #[test]
    fn scripted_select_addresses_options_by_id() {
        let mut s = Scripted::new(&["b"]);
        assert_eq!(s.select("Pick", MENU).unwrap(), "b");
        assert!(s.exhausted());
    }

    #[test]
    fn scripted_rejects_an_id_that_is_not_offered() {
        let mut s = Scripted::new(&["zulu"]);
        assert!(s.select("Pick", MENU).is_err());
    }

    #[test]
    fn scripted_running_out_is_an_error() {
        let mut s = Scripted::new(&[]);
        assert!(s.confirm("Enable?", true).is_err());
    }
}
