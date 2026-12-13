use crate::cli::settings::Ask;
use crate::storage::prompts::Library;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Paste(String),
    Changed(String),
    Closed(String),
}

const NEW_CATEGORY: &str = "NEW CATEGORY";
const NEW_PROMPT: &str = "NEW PROMPT";
const BACK: &str = "BACK";
const NO_CATEGORY: &str = "NO CATEGORY";
const NO_EDITOR_HERE: &str = "This session runs in the daemon, where an editor would open with no terminal of yours to show it, so the prompt body is typed here instead: one line, or Esc to cancel. `resolute prompt new` and `resolute prompt edit` open your $EDITOR at a terminal.";

pub fn open(ask: &mut dyn Ask, layout: &crate::storage::Layout, cwd: &std::path::Path) -> std::io::Result<Outcome> {
    let config = match crate::config::load_for_cwd(cwd) {
        Ok(config) => config,
        Err(err) => {
            return Ok(Outcome::Closed(format!(
                "The configuration did not load, so where the prompt library is kept \
                 (`stores.prompts`) is not known: {err}"
            )));
        }
    };
    let library = match Library::open_where_kept(layout, &config, crate::storage::perms::Policy::configured_in(&config)) {
        Ok(library) => library,
        Err(err) => return Ok(Outcome::Closed(err.to_string())),
    };

    let drafts = layout.root().join("drafts");
    let mut named_here: Vec<String> = Vec::new();
    loop {
        let mut categories = match library.list_categories() {
            Ok(categories) => categories,
            Err(err) => return Ok(Outcome::Closed(format!("The prompt library could not be read: {err}"))),
        };
        let loose = match library.list_prompts("") {
            Ok(prompts) => !prompts.is_empty(),
            Err(err) => return Ok(Outcome::Closed(format!("The prompt library could not be read: {err}"))),
        };
        named_here.retain(|name| !categories.contains(name));
        categories.extend(named_here.iter().cloned());
        let mut options = categories.clone();
        if loose {
            options.push(NO_CATEGORY.to_string());
        }
        options.push(NEW_CATEGORY.to_string());
        let Some(index) = ask.choice("Prompt library", &options)? else {
            return Ok(Outcome::Closed("Prompt library closed.".into()));
        };

        let category = if loose && index == categories.len() {
            String::new()
        } else if index == categories.len() + usize::from(loose) {
            let Some(name) = ask.line("New category", None, false)? else {
                continue;
            };
            if name.trim().is_empty() {
                ask.say("A category needs a name. Nothing was created.")?;
                continue;
            }
            if !categories.iter().any(|held| held == name.trim()) {
                named_here.push(name.trim().to_string());
            }
            continue;
        } else {
            categories[index].clone()
        };

        if let Some(outcome) = browse(ask, &library, &category, &drafts)? {
            return Ok(outcome);
        }
    }
}

fn browse(
    ask: &mut dyn Ask,
    library: &Library,
    category: &str,
    drafts: &std::path::Path,
) -> std::io::Result<Option<Outcome>> {
    loop {
        let prompts = match library.list_prompts(category) {
            Ok(prompts) => prompts,
            Err(err) => {
                return Ok(Some(Outcome::Closed(format!("The prompt library could not be read: {err}"))));
            }
        };
        let mut options: Vec<String> = prompts.iter().map(|p| p.name.clone()).collect();
        options.push(NEW_PROMPT.to_string());
        options.push(BACK.to_string());

        let Some(index) = ask.choice(if category.is_empty() { NO_CATEGORY } else { category }, &options)? else {
            return Ok(Some(Outcome::Closed("Prompt library closed.".into())));
        };
        if index == prompts.len() {
            if let Some(outcome) = new_prompt(ask, library, category, drafts)? {
                return Ok(Some(outcome));
            }
            continue;
        }
        if index == prompts.len() + 1 {
            return Ok(None);
        }

        let prompt = &prompts[index];
        let actions = ["PASTE", "EDIT", "DELETE", BACK].map(str::to_string);
        let Some(action) = ask.choice(&prompt.name, &actions)? else {
            return Ok(Some(Outcome::Closed("Prompt library closed.".into())));
        };
        match action {
            0 => {
                let _ = library.record_use(prompt.id);
                return Ok(Some(Outcome::Paste(prompt.body.clone())));
            }
            1 => {
                let body = match edit(ask, &prompt.body, drafts)? {
                    Some(body) => body,
                    None => continue,
                };
                let Some(name) = ask.line("Name", Some(&prompt.name), false)? else {
                    continue;
                };
                match library.update_prompt_since(prompt.id, prompt.updated_at, Some(&name), Some(&body)) {
                    Ok(saved) => {
                        return Ok(Some(Outcome::Changed(format!(
                            "Saved `{}` in `{}`.",
                            saved.name, saved.category
                        ))));
                    }
                    Err(err) => ask.say(&crate::cli::prompt_cmd::refused_prompt_edit(&err, drafts, Some(&body)))?,
                }
            }
            2 => {
                let question = format!("DELETE \"{}\"? Y/N", prompt.name);
                ask.answer_needs(crate::daemon::levels::Level::Admin);
                let confirmed = ask.confirm_with_one_key(&question);
                ask.answer_needs(crate::daemon::levels::Level::Write);
                if confirmed? != Some(true) {
                    ask.say("Not deleted.")?;
                    continue;
                }
                match library.delete_prompt(prompt.id) {
                    Ok(()) => {
                        return Ok(Some(Outcome::Changed(format!(
                            "Deleted `{}`.",
                            prompt.name
                        ))));
                    }
                    Err(err) => ask.say(&err.to_string())?,
                }
            }
            _ => continue,
        }
    }
}

fn new_prompt(
    ask: &mut dyn Ask,
    library: &Library,
    category: &str,
    drafts: &std::path::Path,
) -> std::io::Result<Option<Outcome>> {
    let Some(body) = edit(ask, "", drafts)? else {
        return Ok(None);
    };
    if body.trim().is_empty() {
        ask.say("An empty prompt was not saved.")?;
        return Ok(None);
    }
    let Some(name) = ask.line("Prompt name", None, false)? else {
        return Ok(None);
    };
    match library.create_prompt(&name, category, &body) {
        Ok(_) => Ok(Some(Outcome::Changed(format!(
            "Saved `{}` in `{category}`.",
            name.trim()
        )))),
        Err(err) => {
            ask.say(&err.to_string())?;
            Ok(None)
        }
    }
}

fn edit(ask: &mut dyn Ask, initial: &str, drafts: &std::path::Path) -> std::io::Result<Option<String>> {
    if !ask.an_editor_reaches_the_operator() {
        ask.say(NO_EDITOR_HERE)?;
        return ask.line("Body", (!initial.is_empty()).then_some(initial), false);
    }
    let Some(editor) = crate::install::optional::editor() else {
        return single_line(ask, initial);
    };

    let draft = match crate::storage::drafts::DraftFile::create(drafts, initial) {
        Ok(draft) => draft,
        Err(_) => return single_line(ask, initial),
    };
    let launched = crate::cli::prompt_cmd::launch_prompt_editor(&editor, &draft);
    let body = match launched {
        Ok(status) if status.success() => Some(std::fs::read_to_string(draft.path())?),
        _ => return single_line(ask, initial),
    };
    Ok(body)
}

fn single_line(ask: &mut dyn Ask, initial: &str) -> std::io::Result<Option<String>> {
    ask.say("No usable $EDITOR. Type the prompt body on one line, or Esc to cancel.")?;
    ask.line("Body", (!initial.is_empty()).then_some(initial), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Script {
        choices: Vec<Option<usize>>,
        lines: Vec<Option<String>>,
        said: Vec<String>,
        titles: Vec<String>,
        offered: Vec<Vec<String>>,
        editor_reaches: bool,
    }

    impl Script {
        fn new(choices: Vec<Option<usize>>, lines: Vec<&str>) -> Script {
            Script {
                choices,
                lines: lines.into_iter().map(|l| Some(l.to_string())).collect(),
                said: Vec::new(),
                titles: Vec::new(),
                offered: Vec::new(),
                editor_reaches: true,
            }
        }
    }

    impl Ask for Script {
        fn choice(&mut self, title: &str, options: &[String]) -> std::io::Result<Option<usize>> {
            self.titles.push(title.to_string());
            self.offered.push(options.to_vec());
            Ok(if self.choices.is_empty() {
                None
            } else {
                self.choices.remove(0)
            })
        }
        fn line(
            &mut self,
            prompt: &str,
            _default: Option<&str>,
            _mask: bool,
        ) -> std::io::Result<Option<String>> {
            self.titles.push(prompt.to_string());
            Ok(if self.lines.is_empty() {
                None
            } else {
                self.lines.remove(0)
            })
        }
        fn an_editor_reaches_the_operator(&self) -> bool {
            self.editor_reaches
        }
        fn say(&mut self, text: &str) -> std::io::Result<()> {
            self.said.push(text.to_string());
            Ok(())
        }
    }

    fn rig(tag: &str) -> (crate::storage::Layout, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "resolute-drawer-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (crate::storage::Layout::at(&dir), dir)
    }

    fn seed(layout: &crate::storage::Layout) {
        let library = Library::open(layout, crate::storage::perms::Policy::default()).unwrap();
        library
            .create_prompt("Summarize arXiv paper", "Research", "Summarize this paper:")
            .unwrap();
        library
            .create_prompt("Review PR checklist", "Research", "Check the diff for:")
            .unwrap();
        library
            .create_prompt("Launch copy", "Marketing", "Write copy:")
            .unwrap();
    }

    #[test]
    fn paste_is_one_keystroke_from_the_prompt_list_and_is_verbatim() {
        let (layout, dir) = rig("paste");
        seed(&layout);
        let mut script = Script::new(vec![Some(1), Some(1), Some(0)], vec![]);
        let outcome = open(&mut script, &layout, &std::env::current_dir().expect("a directory")).unwrap();
        assert_eq!(outcome, Outcome::Paste("Summarize this paper:".into()));
        let used = Library::open(&layout, crate::storage::perms::Policy::default())
            .unwrap()
            .all()
            .unwrap()
            .into_iter()
            .find(|prompt| prompt.body == "Summarize this paper:")
            .map(|prompt| prompt.uses);
        assert_eq!(used, Some(1), "a paste from the drawer was not counted as a use");
        assert_eq!(script.offered.last().unwrap()[0], "PASTE");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_prompt_with_no_category_can_be_reached_and_pasted() {
        let (layout, dir) = rig("loose");
        seed(&layout);
        Library::open(&layout, crate::storage::perms::Policy::default())
            .unwrap()
            .create(&crate::storage::prompts::Draft {
                name: "Loose".into(),
                body: "a prompt in no category".into(),
                ..Default::default()
            })
            .unwrap();
        let mut script = Script::new(vec![Some(2), Some(0), Some(0)], vec![]);
        let outcome = open(&mut script, &layout, &std::env::current_dir().expect("a directory")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(script.offered[0], vec!["Marketing", "Research", NO_CATEGORY, NEW_CATEGORY]);
        assert_eq!(outcome, Outcome::Paste("a prompt in no category".into()));
    }

    #[test]
    fn the_category_list_ends_with_new_category_in_capitals() {
        let (layout, dir) = rig("catlist");
        seed(&layout);
        let mut script = Script::new(vec![None], vec![]);
        open(&mut script, &layout, &std::env::current_dir().expect("a directory")).unwrap();
        let offered = &script.offered[0];
        assert_eq!(offered, &["Marketing", "Research", NEW_CATEGORY]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_prompt_list_ends_with_new_prompt_then_back() {
        let (layout, dir) = rig("promptlist");
        seed(&layout);
        let mut script = Script::new(vec![Some(1), None], vec![]);
        open(&mut script, &layout, &std::env::current_dir().expect("a directory")).unwrap();
        let offered = script.offered.last().unwrap();
        assert_eq!(
            offered,
            &[
                "Review PR checklist",
                "Summarize arXiv paper",
                NEW_PROMPT,
                BACK
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn back_from_a_prompt_list_returns_to_the_categories() {
        let (layout, dir) = rig("back");
        seed(&layout);
        let mut script = Script::new(vec![Some(1), Some(3), None], vec![]);
        open(&mut script, &layout, &std::env::current_dir().expect("a directory")).unwrap();
        assert_eq!(
            script.offered.last().unwrap(),
            &["Marketing", "Research", NEW_CATEGORY],
            "BACK did not return to the category list"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_asks_and_a_no_keeps_the_prompt() {
        let (layout, dir) = rig("delete-no");
        seed(&layout);
        let mut script = Script::new(vec![Some(1), Some(1), Some(2), None], vec!["n"]);
        open(&mut script, &layout, &std::env::current_dir().expect("a directory")).unwrap();
        assert!(
            script.titles.iter().any(|t| t.starts_with("DELETE \"")),
            "{:?}",
            script.titles
        );
        let library = Library::open(&layout, crate::storage::perms::Policy::default()).unwrap();
        assert_eq!(library.list_prompts("Research").unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_with_a_yes_removes_it() {
        let (layout, dir) = rig("delete-yes");
        seed(&layout);
        let mut script = Script::new(vec![Some(1), Some(1), Some(2)], vec!["Y"]);
        let outcome = open(&mut script, &layout, &std::env::current_dir().expect("a directory")).unwrap();
        assert!(matches!(outcome, Outcome::Changed(ref s) if s.contains("Deleted")));
        let library = Library::open(&layout, crate::storage::perms::Policy::default()).unwrap();
        assert_eq!(library.list_prompts("Research").unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_category_returns_to_the_category_list_and_its_first_prompt_defines_it() {
        let (layout, dir) = rig("newcat");
        seed(&layout);
        let mut script = Script::new(
            vec![Some(2), Some(2), Some(0)],
            vec!["Ops", "Check the deploy logs for errors.", "Deploy check"],
        );
        unsafe { std::env::set_var("EDITOR", "/nonexistent/editor") };
        let outcome = open(&mut script, &layout, &std::env::current_dir().expect("a directory")).unwrap();
        assert_eq!(
            script.offered[1],
            ["Marketing", "Research", "Ops", NEW_CATEGORY].map(str::to_string).to_vec(),
            "naming a category did not return to the category list with it in"
        );
        assert!(
            matches!(outcome, Outcome::Changed(ref s) if s.contains("Ops")),
            "{outcome:?}"
        );
        let library = Library::open(&layout, crate::storage::perms::Policy::default()).unwrap();
        assert_eq!(library.list_prompts("Ops").unwrap()[0].name, "Deploy check");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_session_whose_editor_would_reach_nobody_types_the_body_here_and_says_why() {
        let mut script = Script::new(vec![], vec!["typed in the session"]);
        script.editor_reaches = false;
        let (layout, dir) = rig("editor-unseen");
        let body = edit(&mut script, "", &layout.root().join("drafts")).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(body.as_deref(), Some("typed in the session"));
        assert!(
            script.said.iter().any(|said| said.contains("runs in the daemon")),
            "the body was taken without saying why no editor opened: {:?}",
            script.said
        );
    }

    #[test]
    fn a_missing_editor_falls_back_to_a_typed_line_rather_than_refusing() {
        unsafe { std::env::set_var("EDITOR", "/nonexistent/editor") };
        let mut script = Script::new(vec![], vec!["typed body"]);
        let (layout, dir) = rig("editor-fallback");
        let body = edit(&mut script, "", &layout.root().join("drafts")).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(body.as_deref(), Some("typed body"));
        assert!(
            script.said.iter().any(|s| s.contains("No usable $EDITOR")),
            "the fallback was silent: {:?}",
            script.said
        );
    }

    #[test]
    fn an_empty_library_still_offers_a_way_to_start() {
        let (layout, dir) = rig("empty");
        let mut script = Script::new(vec![None], vec![]);
        let outcome = open(&mut script, &layout, &std::env::current_dir().expect("a directory")).unwrap();
        assert_eq!(script.offered[0], vec![NEW_CATEGORY.to_string()]);
        assert!(matches!(outcome, Outcome::Closed(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
