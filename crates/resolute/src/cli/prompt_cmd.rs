use crate::cli::Exit;
use crate::storage::Layout;
use crate::storage::prompts::{Error, Library, Prompt};

use std::process::ExitCode;

pub const USAGE: &str = "usage: resolute prompt list [<category>]\n\
     \x20      resolute prompt show <id>\n\
     \x20      resolute prompt new <name> --category <category> [--body <text>]\n\
     \x20      resolute prompt edit <id> [--name <name>] [--body <text>]\n\
     \x20      resolute prompt remove <id>";

pub fn run(args: &[&str], home: std::path::PathBuf) -> ExitCode {
    crate::cli::display_redaction::display_command(|| run_prompt_display(args, home))
}

fn run_prompt_display(args: &[&str], home: std::path::PathBuf) -> ExitCode {
    if let Some(said) = crate::cli::help_cmd::not_a_command("prompt", &split_flags(args).1) {
        eprintln!("{said}\n{USAGE}");
        return Exit::General.into();
    }
    let layout = Layout::at(home);
    let opened = match crate::cli::display_redaction::display_configuration() {
        Ok(config) => Library::open_where_kept(&layout, &config, crate::storage::perms::Policy::configured_in(&config)),
        Err(_) => {
            eprintln!(
                "The configuration did not load, so where the prompt library is kept \
                 (`stores.prompts`) is not known, and nothing was opened. `resolute config check` \
                 names the problem."
            );
            return Exit::Config.into();
        }
    };
    let library = match opened {
        Ok(library) => library,
        Err(err) => {
            eprintln!("error: {err}");
            return Exit::General.into();
        }
    };

    let (flags, rest) = split_flags(args);

    match rest.as_slice() {
        [] | ["list"] if flags.json => listed_json(&library, None),
        ["list", category] if flags.json => listed_json(&library, Some(category)),
        ["show", id] if flags.json => match parse_id(id) {
            Some(id) => match library.get_prompt(id) {
                Ok(prompt) => {
                    println!("{}", prompt_json(&prompt, true));
                    Exit::Success.into()
                }
                Err(err) => exit_for(err),
            },
            None => bad_id(id),
        },
        [verb, ..] if flags.json => crate::cli::json_not_printed(
            &format!("prompt {verb}"),
            "`prompt list` and `prompt show`",
        ),
        [] | ["list"] => list(&library, None),
        ["list", category] => list(&library, Some(category)),
        ["show", id] => match parse_id(id) {
            Some(id) => show(&library, id),
            None => bad_id(id),
        },
        ["new", name] => new(&library, &layout, name, &flags),
        ["edit", id] => match parse_id(id) {
            Some(id) => edit(&library, &layout, id, &flags),
            None => bad_id(id),
        },
        ["remove", id] => match parse_id(id) {
            Some(id) => remove(&library, id),
            None => bad_id(id),
        },
        _ => {
            eprintln!("{USAGE}");
            Exit::General.into()
        }
    }
}

fn split_flags<'a>(args: &[&'a str]) -> (Flags, Vec<&'a str>) {
    let mut flags = Flags::default();
    let mut rest = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match *arg {
            "--name" => flags.name = iter.next().map(|v| (*v).to_string()),
            "--category" => flags.category = iter.next().map(|v| (*v).to_string()),
            "--body" => flags.body = iter.next().map(|v| (*v).to_string()),
            "--json" => flags.json = true,
            other => rest.push(other),
        }
    }
    (flags, rest)
}

#[derive(Default)]
struct Flags {
    name: Option<String>,
    category: Option<String>,
    body: Option<String>,
    json: bool,
}

fn parse_id(raw: &str) -> Option<i64> {
    raw.parse::<i64>().ok().filter(|id| *id > 0)
}

fn bad_id(raw: &str) -> ExitCode {
    eprintln!("`{raw}` is not a prompt id. `resolute prompt list` shows the ids.");
    Exit::General.into()
}

fn prompt_json(prompt: &crate::storage::prompts::Prompt, with_body: bool) -> serde_json::Value {
    let mut row = serde_json::json!({
        "id": prompt.id,
        "name": prompt.name,
        "category": prompt.category,
        "description": prompt.description,
        "favorite": prompt.favorite,
        "uses": prompt.uses,
    });
    if with_body {
        row["body"] = serde_json::Value::from(prompt.body.clone());
    }
    row
}

fn listed_json(library: &Library, category: Option<&str>) -> ExitCode {
    let prompts = match category {
        Some(category) => library.list_prompts(category),
        None => library.all(),
    };
    match prompts {
        Ok(prompts) => {
            let rows: Vec<serde_json::Value> =
                prompts.iter().map(|prompt| prompt_json(prompt, false)).collect();
            println!("{}", serde_json::json!({ "prompts": rows }));
            Exit::Success.into()
        }
        Err(err) => {
            eprintln!("error: {err}");
            Exit::General.into()
        }
    }
}

fn list(library: &Library, category: Option<&str>) -> ExitCode {
    let prompts = match category {
        Some(category) => library.list_prompts(category),
        None => library.all(),
    };
    let prompts = match prompts {
        Ok(prompts) => prompts,
        Err(err) => {
            eprintln!("error: {err}");
            return Exit::General.into();
        }
    };
    if prompts.is_empty() {
        match category {
            Some(category) => println!("No prompts in `{category}`."),
            None => println!(
                "The prompt library is empty. `resolute prompt new <name> --category \
                 <category>` adds one; `/prompt` in a session inserts one."
            ),
        }
        return Exit::Success.into();
    }
    println!("{} prompt(s):\n", prompts.len());
    let id_width = prompts
        .iter()
        .map(|prompt| crate::cli::table::cell(prompt.id.to_string() ).display_columns())
        .chain(std::iter::once("ID".len()))
        .max()
        .unwrap_or("ID".len());
    let category_width = prompts
        .iter()
        .map(|prompt| crate::cli::table::cell(&(prompt.category)).display_columns())
        .chain(std::iter::once("CATEGORY".len()))
        .max()
        .unwrap_or("CATEGORY".len());
    let name_width = prompts
        .iter()
        .map(|prompt| crate::cli::table::cell(&(prompt.name)).display_columns())
        .chain(std::iter::once("NAME".len()))
        .max()
        .unwrap_or("NAME".len());
    println!(
        "  {:<id_width$} {:<category_width$} {:<name_width$} FIRST LINE", "ID", "CATEGORY", "NAME");
    for prompt in &prompts {
        println!(
            "  {:<id_width$} {:<category_width$} {:<name_width$} {}",
            crate::cli::table::cell(prompt.id ),
            crate::cli::table::cell(&(prompt.category)),
            crate::cli::table::cell(&(prompt.name)),
            crate::cli::table::cell(first_line(&prompt.body) )
        );
    }
    Exit::Success.into()
}

fn first_line(body: &str) -> String {
    let clean = crate::cli::display_redaction::redact_display_text(body);
    let body = clean.as_str();
    let line = body.lines().next().unwrap_or("").trim();
    if line.chars().count() <= 48 {
        return line.to_string();
    }
    let kept: String = line.chars().take(45).collect();
    format!("{kept}...")
}

fn show(library: &Library, id: i64) -> ExitCode {
    match library.get_prompt(id) {
        Ok(prompt) => {
            println!("{} [{}]  (id {})", crate::cli::ui::sanitize::for_display(&prompt.name), crate::cli::ui::sanitize::for_display(&prompt.category), prompt.id);
            println!("{}", "-".repeat(60));
            println!("{}", crate::cli::ui::sanitize::for_display(&prompt.body));
            Exit::Success.into()
        }
        Err(err) => exit_for(err),
    }
}

fn new(library: &Library, layout: &Layout, name: &str, flags: &Flags) -> ExitCode {
    let Some(category) = flags.category.as_deref() else {
        eprintln!(
            "error: `--category <category>` is required. Categories are a column on \
             the prompt, not a thing to create first."
        );
        return Exit::General.into();
    };
    let body = match resolve_body(flags, layout, "") {
        Ok(body) => body,
        Err(code) => return code,
    };
    if body.trim().is_empty() {
        eprintln!("Nothing was written, so nothing was saved.");
        return Exit::General.into();
    }
    match library.create_prompt(name, category, &body) {
        Ok(id) => {
            println!("Saved `{name}` in `{category}` as id {id}.");
            Exit::Success.into()
        }
        Err(err) => {
            eprintln!("error: {err}");
            Exit::General.into()
        }
    }
}

fn edit(library: &Library, layout: &Layout, id: i64, flags: &Flags) -> ExitCode {
    let existing: Prompt = match library.get_prompt(id) {
        Ok(prompt) => prompt,
        Err(err) => return exit_for(err),
    };
    let body = match (flags.name.is_some(), flags.body.is_none()) {
        (true, true) => None,
        _ => match resolve_body(flags, layout, &existing.body) {
            Ok(body) => Some(body),
            Err(code) => return code,
        },
    };
    match library.update_prompt_since(id, existing.updated_at, flags.name.as_deref(), body.as_deref()) {
        Ok(updated) => {
            println!(
                "Updated id {id} - `{}` in `{}`.",
                updated.name, updated.category
            );
            Exit::Success.into()
        }
        Err(err) => {
            eprintln!("{}", refused_prompt_edit(&err, &layout.root().join("drafts"), body.as_deref()));
            Exit::General.into()
        }
    }
}

fn remove(library: &Library, id: i64) -> ExitCode {
    let named = library.get_prompt(id).ok().map(|prompt| match prompt.category.is_empty() {
        true => format!("`{}`", prompt.name),
        false => format!("`{}` in {}", prompt.name, prompt.category),
    });
    match library.delete_prompt(id) {
        Ok(()) => {
            match named {
                Some(named) => println!("Deleted prompt {id}, {named}."),
                None => println!("Deleted id {id}."),
            }
            Exit::Success.into()
        }
        Err(err) => exit_for(err),
    }
}

fn exit_for(err: Error) -> ExitCode {
    let code = match err {
        Error::NotFound { .. } => Exit::NotFound,
        _ => Exit::General,
    };
    eprintln!("error: {err}");
    code.into()
}

fn resolve_body(flags: &Flags, layout: &Layout, seed: &str) -> Result<String, ExitCode> {
    if let Some(body) = flags.body.clone() {
        return Ok(body);
    }
    let Some(editor) = crate::install::optional::editor() else {
        eprintln!(
            "{} Or pass `--body <text>`.",
            crate::install::optional::NO_EDITOR
        );
        return Err(Exit::General.into());
    };
    let draft = match crate::storage::drafts::DraftFile::create(&layout.root().join("drafts"), seed) {
        Ok(draft) => draft,
        Err(err) => {
            eprintln!("Cannot create a private prompt draft under {}: {err}.", layout.root().display());
            return Err(Exit::General.into());
        }
    };
    let status = launch_prompt_editor(&editor, &draft);
    let body = match std::fs::read_to_string(draft.path()) {
        Ok(body) => body,
        Err(err) => {
            eprintln!("Cannot read prompt draft {}: {err}. Nothing was saved.", draft.path().display());
            return Err(Exit::General.into());
        }
    };
    match status {
        Ok(status) if status.success() => Ok(body),
        Ok(_) => {
            eprintln!("`{editor}` exited with an error. Nothing was saved.");
            Err(Exit::General.into())
        }
        Err(err) => {
            eprintln!("Cannot run `{editor}`: {err}");
            Err(Exit::General.into())
        }
    }
}

pub(super) fn launch_prompt_editor(editor: &str, draft: &crate::storage::drafts::DraftFile) -> std::io::Result<std::process::ExitStatus> {
    let mut command = if std::path::Path::new(editor).is_file() {
        let mut command = std::process::Command::new(editor);
        command.arg(draft.path());
        command
    } else {
        let mut command = std::process::Command::new("sh");
        command.arg("-c").arg(format!("{editor} {}", super::shell_quote(&draft.path().to_string_lossy())));
        command
    };
    draft.inherit_editor_lease(&mut command);
    let held = [libc::SIGINT, libc::SIGQUIT].map(|signal| (signal, ignored_while_the_editor_runs(signal)));
    {
        use std::os::unix::process::CommandExt;
        let given = held.map(|(signal, before)| (signal, before.sa_sigaction));
        // SAFETY: signal is async-signal-safe; it only gives the editor the dispositions this process had before it waited.
        unsafe {
            command.pre_exec(move || {
                for (signal, before) in given {
                    libc::signal(signal, if before == libc::SIG_IGN { libc::SIG_IGN } else { libc::SIG_DFL });
                }
                Ok(())
            });
        }
    }
    let status = crate::sandbox::exec_format::prepare(&mut command)
        .and_then(|()| command.status())
        .map_err(|error| crate::sandbox::exec_format::refusal(&command, error));
    for (signal, before) in held {
        // SAFETY: putting back the disposition read before the editor started.
        unsafe {
            libc::sigaction(signal, &before, std::ptr::null_mut());
        }
    }
    status
}

fn ignored_while_the_editor_runs(signal: libc::c_int) -> libc::sigaction {
    // SAFETY: a zeroed sigaction this call owns receives the current disposition, and the
    // replacement only ignores the signal, so nothing runs in signal context.
    unsafe {
        let mut before: libc::sigaction = std::mem::zeroed();
        let mut ignore: libc::sigaction = std::mem::zeroed();
        ignore.sa_sigaction = libc::SIG_IGN;
        libc::sigemptyset(&mut ignore.sa_mask);
        libc::sigaction(signal, &ignore, &mut before);
        before
    }
}

pub(super) fn refused_prompt_edit(error: &Error, drafts: &std::path::Path, body: Option<&str>) -> String {
    let notice = format!("error: {error}");
    if !matches!(error, Error::ChangedSinceRead { .. }) {
        return notice;
    }
    let Some(body) = body else { return notice; };
    match crate::storage::drafts::DraftFile::create(drafts, body).and_then(|draft| draft.preserve()) {
        Ok(path) => format!("{notice} Your draft is kept at {}.", path.display()),
        Err(why) => format!("{notice} The edited body could not be kept in {}: {why}.", drafts.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_editor_without_a_shebang_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("editor-format-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let editor = root.join("editor");
        let draft = crate::storage::drafts::DraftFile::create(&root.join("drafts"), "kept").unwrap();
        std::fs::write(&editor, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&editor, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(launch_prompt_editor(editor.to_str().unwrap(), &draft).unwrap().success());
        std::fs::write(&editor, "exit 0\n").unwrap();
        let result = launch_prompt_editor(editor.to_str().unwrap(), &draft);
        drop(draft);
        std::fs::remove_dir_all(&root).unwrap();
        let why = result.expect_err("the editor silently ran through a shell").to_string();
        assert!(why.contains("no `#!` line") && why.contains("#!/bin/sh") && why.contains(editor.to_str().unwrap()), "{why}");
    }

    #[test]
    fn the_usage_names_every_verb() {
        for verb in ["list", "show", "new", "edit", "remove"] {
            assert!(USAGE.contains(verb), "usage does not name `{verb}`");
        }
    }

    #[test]
    fn a_first_line_is_one_line_and_bounded() {
        assert_eq!(first_line("hello\nworld"), "hello");
        assert!(first_line(&"x".repeat(200)).ends_with("..."));
        assert_eq!(first_line(&"x".repeat(200)).chars().count(), 48);
    }

    #[test]
    fn the_editor_refusal_is_the_declared_sentence_plus_this_commands_way_out() {
        let refusal = format!(
            "{} Or pass `--body <text>`.",
            crate::install::optional::NO_EDITOR
        );
        assert!(refusal.contains("Set $EDITOR"), "{refusal}");
        assert!(refusal.contains("--body"), "{refusal}");
        assert!(!crate::install::optional::NO_EDITOR.contains("--body"));
    }

    #[test]
    fn an_explicit_body_skips_the_editor() {
        let flags = Flags {
            body: Some("written".into()),
            ..Flags::default()
        };
        let layout = Layout::at(std::path::PathBuf::from("/nonexistent-on-purpose"));
        assert_eq!(resolve_body(&flags, &layout, "seed").unwrap(), "written");
    }

    #[test]
    fn an_id_must_be_a_positive_number() {
        assert_eq!(parse_id("3"), Some(3));
        assert_eq!(parse_id("0"), None);
        assert_eq!(parse_id("-1"), None);
        assert_eq!(parse_id("three"), None);
    }

    #[test]
    fn only_a_stale_save_keeps_the_draft_whatever_another_refusal_quotes() {
        let dir = crate::storage::scratch::root().join(format!("prompt-refusal-kind-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let library = Library::open_at(&dir.join("prompts.db"), Default::default()).unwrap();
        let category = "changed somewhere else after it was read here";
        library.create_prompt("first", category, "one").unwrap();
        let second = library.create_prompt("second", category, "two").unwrap();
        let read = library.get_prompt(second).unwrap();
        let clash = library.update_prompt_since(second, read.updated_at, Some("first"), None).unwrap_err();
        library.update_prompt_since(second, read.updated_at, None, Some("moved")).unwrap();
        let stale = library.update_prompt_since(second, read.updated_at, None, Some("late")).unwrap_err();
        let drafts = dir.join("drafts");
        let clash_said = refused_prompt_edit(&clash, &drafts, Some("typed"));
        let stale_said = refused_prompt_edit(&stale, &drafts, Some("typed"));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(stale_said.contains("Your draft is kept at"), "the control failed: {stale_said}");
        assert!(!clash_said.contains("Your draft is kept at"), "a name clash whose category quotes the conflict sentence was taken for a stale save: {clash_said}");
    }
}
