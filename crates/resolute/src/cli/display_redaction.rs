use std::cell::RefCell;
use std::sync::{Arc, OnceLock};

pub const DISPLAY_REDACTION_WARNING: &str = "Warning: configuration could not be loaded. Untrusted fields were withheld. Fix the configuration and try again.";

pub const WITHHELD_DISPLAY_FIELD: &str = "[withheld]";

struct DisplayState {
    config: Result<crate::config::Config, crate::config::LoadError>,
    redactor: crate::sandbox::redaction::Redactor,
}

#[derive(Clone, Default)]
pub struct DisplayContext(Arc<OnceLock<DisplayState>>);

thread_local! {
    static ACTIVE_DISPLAY: RefCell<Option<DisplayContext>> = const { RefCell::new(None) };
}

struct DisplayScope(Option<DisplayContext>);

impl Drop for DisplayScope {
    fn drop(&mut self) {
        ACTIVE_DISPLAY.with(|active| { *active.borrow_mut() = self.0.take(); });
    }
}

impl DisplayContext {
    pub fn reread(&mut self, cwd: &std::path::Path, layout: &crate::storage::Layout) {
        let paths = crate::config::load::Paths {
            system_dir: std::path::PathBuf::from(crate::config::load::SYSTEM_DIR),
            user_dir: layout.root().to_path_buf(),
            project_dir: cwd.join(".resolute"),
        };
        let config = crate::config::load(&paths);
        let redactor = crate::sandbox::redaction::from_config(config.as_ref().ok());
        let state = DisplayState { config, redactor };
        *self = Self(Arc::new(OnceLock::from(state)));
    }

    fn display_state(&self) -> &DisplayState {
        self.0.get_or_init(|| {
            let cwd = std::env::current_dir().unwrap_or_default();
            let paths = match crate::storage::Layout::held_by_this_process() {
                Some(layout) => Ok(crate::config::load::Paths::discover_under(layout.root(), &cwd)),
                None => crate::config::load::Paths::try_discover(std::env::var_os("HOME").map(std::path::PathBuf::from).as_deref(), &cwd),
            };
            let config = paths.map_err(crate::config::LoadError::from_lookup)
                .and_then(|paths| crate::config::load(&paths));
            let redactor = crate::sandbox::redaction::from_config(config.as_ref().ok());
            DisplayState { config, redactor }
        })
    }

    pub fn display_failed(&self) -> bool {
        self.0.get().is_some_and(|held| held.config.is_err())
    }

    pub fn in_display_context<T>(&self, draw: impl FnOnce() -> T) -> T {
        let previous = ACTIVE_DISPLAY.with(|active| active.replace(Some(self.clone())));
        let _scope = DisplayScope(previous);
        draw()
    }
}

pub fn capture_display_context() -> DisplayContext {
    ACTIVE_DISPLAY.with(|active| active.borrow().clone()).unwrap_or_default()
}

pub fn with_display<T>(draw: impl FnOnce() -> T) -> (T, bool) {
    let context = capture_display_context();
    let value = context.in_display_context(draw);
    (value, context.display_failed())
}

fn declared_diagnostic_keys(fields: &[crate::config::schema::Field], prefix: &str, error: &crate::config::LoadError) -> Vec<String> {
    let mut keys = Vec::new();
    for field in fields {
        let key = if prefix.is_empty() { field.key.to_string() } else { format!("{prefix}.{}", field.key) };
        if error.diagnostics.fatals().any(|diagnostic| diagnostic.message.contains(&format!("('{key}')"))) {
            keys.push(key.clone());
        }
        if let crate::config::schema::Ty::Table(children) = &field.ty {
            keys.extend(declared_diagnostic_keys(children, &key, error));
        }
    }
    keys
}

pub fn display_command(command: impl FnOnce() -> std::process::ExitCode) -> std::process::ExitCode {
    let outermost = ACTIVE_DISPLAY.with(|active| active.borrow().is_none());
    let context = capture_display_context();
    let exit = context.in_display_context(command);
    let failed = context.display_failed();
    if failed {
        if outermost {
            eprintln!("{DISPLAY_REDACTION_WARNING}");
            if let Err(error) = &context.display_state().config {
                for key in declared_diagnostic_keys(crate::config::schema::ROOT, "", error) {
                    eprintln!("Configuration error at `{key}`.");
                }
            }
        }
        if exit == std::process::ExitCode::SUCCESS { return crate::cli::Exit::Config.into(); }
    }
    exit
}

pub fn display_lines(draw: impl FnOnce() -> Vec<String>) -> Vec<String> {
    let (mut lines, failed) = with_display(draw);
    if failed && !lines.iter().any(|line| line.contains(DISPLAY_REDACTION_WARNING)) {
        lines.push(DISPLAY_REDACTION_WARNING.to_string());
    }
    lines
}

pub fn display_io<T>(draw: impl FnOnce() -> std::io::Result<T>) -> std::io::Result<T> {
    let (value, failed) = with_display(draw);
    if failed { return Err(std::io::Error::other(DISPLAY_REDACTION_WARNING)); }
    value
}

pub fn display_configuration() -> Result<crate::config::Config, crate::config::LoadError> {
    capture_display_context().display_state().config.clone()
}

pub fn redact_display_text(text: &str) -> String {
    let context = capture_display_context();
    let state = context.display_state();
    if state.config.is_err() { return WITHHELD_DISPLAY_FIELD.to_string(); }
    state.redactor.redact(text).0
}

pub fn redacted_where_it_can_be(text: &str) -> String {
    let context = capture_display_context();
    let state = context.display_state();
    match state.config.is_ok() {
        true => state.redactor.redact(text).0,
        false => format!("{WITHHELD_DISPLAY_FIELD} {DISPLAY_REDACTION_WARNING} The operator can run `resolute config check` and retry."),
    }
}

pub fn fitted_display_lines(draw: impl FnOnce() -> Vec<String>, width: usize) -> Vec<String> {
    display_lines(draw).into_iter().flat_map(|line| {
        if line.contains(DISPLAY_REDACTION_WARNING) {
            crate::cli::ui::layout::wrap_words(DISPLAY_REDACTION_WARNING, width.max(1))
        } else { vec![line] }
    }).collect()
}

#[cfg(test)]
pub(crate) fn with_configuration<T>(config: crate::config::Config, draw: impl FnOnce() -> T) -> T {
    let redactor = crate::sandbox::redaction::from_config(Some(&config));
    DisplayContext(Arc::new(OnceLock::from(DisplayState { config: Ok(config), redactor }))).in_display_context(draw)
}

#[cfg(test)]
mod fallback_gate {
    #[test]
    fn broken_display_policy_withholds_fields_instead_of_using_base_patterns() {
        let root = crate::storage::scratch::root().join(format!("display-policy-failure-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(root.join(".resolute")).unwrap();
        let layout = crate::storage::Layout::at(root.join("home"));
        std::fs::create_dir_all(layout.root()).unwrap();
        std::fs::write(root.join(".resolute/config.toml"), "").unwrap();
        let mut control = super::DisplayContext::default();
        control.reread(&root, &layout);
        assert_eq!(control.in_display_context(|| super::redacted_where_it_can_be("ordinary notice")), "ordinary notice");
        std::fs::write(root.join(".resolute/config.toml"), "sandbox = [\n").unwrap();
        let mut context = super::DisplayContext::default();
        context.reread(&root, &layout);
        let shown = context.in_display_context(|| super::redacted_where_it_can_be("private-project-phrase"));
        let failed = context.display_failed();
        std::fs::remove_dir_all(root).unwrap();
        assert!(failed);
        assert!(shown.contains(super::WITHHELD_DISPLAY_FIELD) && shown.contains("resolute config check"));
        assert!(!shown.contains("private-project-phrase"));
    }
}
