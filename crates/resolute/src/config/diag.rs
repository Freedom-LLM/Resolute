use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Warning,
    Fatal,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub message: String,
}

pub const MAX_DIAGNOSTIC: usize = 512;

fn printable(message: impl Into<String>) -> String {
    let text = crate::cli::ui::sanitize::strip_control(&message.into()).replace('\n', "?");
    let length = text.chars().count();
    if length <= MAX_DIAGNOSTIC {
        return text;
    }
    let keep = (MAX_DIAGNOSTIC - 3) / 2;
    let head: String = text.chars().take(keep).collect();
    let tail: String = text.chars().skip(length - keep).collect();
    format!("{head}...{tail}")
}

impl Diagnostic {
    pub fn warn(message: impl Into<String>) -> Self {
        Diagnostic {
            severity: Severity::Warning,
            message: printable(message),
        }
    }

    pub fn fatal(message: impl Into<String>) -> Self {
        Diagnostic {
            severity: Severity::Fatal,
            message: printable(message),
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tag = match self.severity {
            Severity::Warning => "warning",
            Severity::Fatal => "error",
        };
        write!(f, "{tag}: {}", self.message)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Diagnostics {
    items: Vec<Diagnostic>,
}

#[allow(dead_code)]
impl Diagnostics {
    pub fn new() -> Self {
        Diagnostics::default()
    }

    pub fn push(&mut self, d: Diagnostic) {
        self.items.push(d);
    }

    pub fn warn(&mut self, message: impl Into<String>) {
        self.push(Diagnostic::warn(message));
    }

    pub fn fatal(&mut self, message: impl Into<String>) {
        self.push(Diagnostic::fatal(message));
    }

    pub(crate) fn redact_with(&mut self, redactor: &crate::sandbox::redaction::Redactor) {
        for item in &mut self.items { item.message = redactor.redact(&item.message).0; }
    }

    pub fn items(&self) -> &[Diagnostic] {
        &self.items
    }

    pub fn warnings(&self) -> impl Iterator<Item = &Diagnostic> {
        self.items
            .iter()
            .filter(|d| d.severity == Severity::Warning)
    }

    pub fn fatals(&self) -> impl Iterator<Item = &Diagnostic> {
        self.items.iter().filter(|d| d.severity == Severity::Fatal)
    }

    pub fn has_fatal(&self) -> bool {
        self.items.iter().any(|d| d.severity == Severity::Fatal)
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn extend(&mut self, other: Diagnostics) {
        self.items.extend(other.items);
    }
}
