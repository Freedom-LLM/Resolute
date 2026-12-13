use crate::cli::Exit;
use crate::skills::manifest::SHIPPED_WITH_RESOLUTE;
use crate::storage::Layout;

use std::process::ExitCode;

fn authorship(created_by: Option<&str>, modified_by: Option<&str>) -> String {
    match (created_by, modified_by) {
        (Some(SHIPPED_WITH_RESOLUTE), None)
        | (Some(SHIPPED_WITH_RESOLUTE), Some(SHIPPED_WITH_RESOLUTE)) => String::new(),
        (Some(SHIPPED_WITH_RESOLUTE), Some(_)) => " (edited here)".to_string(),
        (Some(other), _) => format!(" by {other}"),
        (None, _) => String::new(),
    }
}

fn project_layout() -> Option<crate::storage::ProjectLayout> {
    let cwd = std::env::current_dir().ok()?;
    Some(crate::storage::ProjectLayout::for_project(&cwd))
}

pub fn skills(args: &[&str], home: std::path::PathBuf) -> ExitCode {
    let layout = Layout::at(home);
    let project = project_layout();
    let installed = crate::context::load::skills(&layout, project.as_ref());
    let trust_of = crate::skills::install::trust_resolver(&layout, project.as_ref());

    let faults = crate::context::load::skill_faults(&layout, project.as_ref());
    let listed_whole = match crate::context::load::unreadable_skills(&layout, project.as_ref())
        .is_empty()
    {
        true => Exit::Success,
        false => Exit::General,
    };
    let json = args.contains(&"--json");
    let args: Vec<&str> = args.iter().copied().filter(|arg| *arg != "--json").collect();
    let skill_json = |skill: &crate::skills::manifest::SkillManifest| {
        serde_json::json!({
            "name": skill.name,
            "version": skill.version,
            "tier": trust_of(&skill.name).as_str(),
            "license": skill.license,
            "summary": skill.summary.trim(),
            "when_to_use": skill.when_to_use.trim(),
            "user_invocable": skill.user_invocable,
            "model_invocable": skill.model_invocable,
            "created_by": skill.created_by,
            "modified_by": skill.modified_by,
        })
    };

    match args.as_slice() {
        [] | ["list"] if json => {
            let listed: Vec<serde_json::Value> = installed.iter().map(skill_json).collect();
            println!(
                "{}",
                serde_json::json!({
                    "skills": listed,
                    "not_loaded": faults,
                    "directory": layout.skills().display().to_string(),
                })
            );
            listed_whole.into()
        }
        ["inspect", name] | ["show", name] if json => {
            match installed.iter().find(|s| s.name == *name) {
                Some(skill) => {
                    println!("{}", skill_json(skill));
                    Exit::Success.into()
                }
                None => {
                    eprintln!("No skill named `{name}`. Run `resolute skills list`.");
                    Exit::NotFound.into()
                }
            }
        }
        [verb, ..] if json => crate::cli::json_not_printed(
            &format!("skills {verb}"),
            "`skills list` and `skills inspect`",
        ),
        [] | ["list"] => {
            for fault in &faults {
                println!("! {fault}");
            }
            if installed.is_empty() {
                if faults.is_empty() {
                    println!("No skills installed.");
                }
                println!("Skills live in {}.", layout.skills().display());
                return listed_whole.into();
            }
            println!("{} skill(s) installed:\n", installed.len());
            let name_width = installed
                .iter()
                .map(|skill| crate::cli::table::cell(&(skill.name)).display_columns())
                .max()
                .unwrap_or(0);
            let version_width = installed
                .iter()
                .map(|skill| crate::cli::table::cell(&(skill.version)).display_columns())
                .max()
                .unwrap_or(0);
            for skill in &installed {
                let tier = trust_of(&skill.name).as_str();
                let authorship = match skill.claims_to_be_shipped() {
                    true => format!(" (declares itself shipped with Resolute and is not; it answers as `{}`)", skill.qualified_name()),
                    false => authorship(skill.created_by.as_deref(), skill.modified_by.as_deref()),
                };
                println!(
                    "  {:<name_width$} {:<version_width$} [{}]{}",
                    crate::cli::table::cell(&(skill.name)),
                    crate::cli::table::cell(&(skill.version)),
                    crate::cli::table::cell(tier ),
                    crate::cli::table::cell(&(authorship))
                );
                if !skill.summary.trim().is_empty() {
                    println!("      {}", crate::cli::table::cell(skill.summary.trim()));
                }
                for line in crate::skills::triggers::status_lines(skill, trust_of(&skill.name)) {
                    println!("      {line}");
                }
            }
            listed_whole.into()
        }
        ["inspect", name] | ["show", name] => match installed.iter().find(|s| s.name == *name) {
            Some(skill) => {
                println!("{} {}", crate::cli::table::cell(&skill.name), crate::cli::table::cell(&skill.version));
                println!("license:       {}", crate::cli::table::cell(&skill.license));
                println!("summary:       {}", crate::cli::table::cell(skill.summary.trim()));
                println!("when to use:   {}", crate::cli::table::cell(skill.when_to_use.trim()));
                println!(
                    "invocable by:  {}",
                    match (skill.user_invocable, skill.model_invocable) {
                        (true, true) => "user, model",
                        (true, false) => "user",
                        (false, true) => "model",
                        (false, false) => "nobody",
                    }
                );
                for line in crate::skills::triggers::status_lines(skill, trust_of(&skill.name)) {
                    println!("{line}");
                }
                Exit::Success.into()
            }
            None => {
                eprintln!("No skill named `{name}`. Run `resolute skills list`.");
                Exit::NotFound.into()
            }
        },
        ["expand", name] => match installed.iter().find(|s| s.name == *name) {
            Some(skill) => {
                println!("{}", crate::cli::table::cell(skill.index_line.trim()));
                println!();
                if let Some(notice) = crate::skills::invoke::spawn_notice(skill) {
                    println!("{notice}");
                    println!();
                }
                match crate::skills::invoke::instructions(&layout, project.as_ref(), &skill.name) {
                    Ok(body) => {
                        println!("{}", crate::cli::ui::sanitize::for_display(&body));
                        Exit::Success.into()
                    }
                    Err(message) => {
                        eprintln!("{message}");
                        Exit::General.into()
                    }
                }
            }
            None => {
                eprintln!("No skill named `{name}`. Run `resolute skills list`.");
                Exit::NotFound.into()
            }
        },
        ["search", terms @ ..] => {
            for fault in &faults {
                eprintln!("! {fault}");
            }
            let searched = search_command(&layout, terms);
            match listed_whole {
                Exit::General => Exit::General.into(),
                _ => searched,
            }
        }
        ["refresh"] => refresh_command(&layout),
        ["install", rest @ ..] => install_command(&layout, rest),
        ["remove", name] => remove_command(&layout, name),
        ["pin", spec, rest @ ..] => pin_command(&layout, spec, rest.contains(&"--project")),
        ["unpin", name, rest @ ..] => unpin_command(&layout, name, rest.contains(&"--project")),
        ["new", name] => new_skill_command(name, &layout),
        ["test", path] => test_skill_command(path),
        _ => {
            if let Some(said) = crate::cli::help_cmd::not_a_command("skills", &args) {
                eprintln!("{said}");
            }
            eprintln!("{SKILLS_USAGE}");
            Exit::General.into()
        }
    }
}

const SKILLS_USAGE: &str = "usage: resolute skills list | inspect <name> (or show <name>) | expand <name>\n       \
     resolute skills search <term> | install <path> [--allow-unverified]\n       \
     resolute skills remove <name> | refresh\n       \
     resolute skills pin <name>@<version> | unpin <name> [--project]\n       \
     resolute skills new <name> | test <path>";

fn search_command(layout: &Layout, terms: &[&str]) -> ExitCode {
    let project = project_layout();
    let needle = terms.join(" ").to_lowercase();
    let installed = crate::context::load::skills(layout, project.as_ref());
    let trust_of = crate::skills::install::trust_resolver(layout, project.as_ref());

    let found: Vec<_> = installed
        .iter()
        .filter(|skill| {
            let haystack = format!("{} {}", skill.name, skill.summary).to_lowercase();
            needle.is_empty() || haystack.contains(&needle)
        })
        .collect();
    let hits = found.len();
    let name_width = found
        .iter()
        .map(|skill| crate::cli::table::cell(&(skill.name)).display_columns())
        .chain(std::iter::once("SKILL".len()))
        .max()
        .unwrap_or_default();
    let version_width = found
        .iter()
        .map(|skill| crate::cli::table::cell(&(skill.version)).display_columns())
        .chain(std::iter::once("VERSION".len()))
        .max()
        .unwrap_or_default();
    let tier_width = found
        .iter()
        .map(|skill| crate::cli::table::cell(trust_of(&skill.name).as_str() ).display_columns())
        .chain(std::iter::once("TIER".len()))
        .max()
        .unwrap_or_default();
    if hits > 0 {
        println!(
            "{:<name_width$} {:<version_width$} {:<tier_width$} SUMMARY", "SKILL", "VERSION", "TIER");
    }
    for skill in &found {
        println!(
            "{:<name_width$} {:<version_width$} {:<tier_width$} {}",
            crate::cli::table::cell(&(skill.name)),
            crate::cli::table::cell(&(skill.version)),
            crate::cli::table::cell(trust_of(&skill.name).as_str() ),
            crate::cli::table::cell(skill.summary.trim() )
        );
    }
    if hits == 0 {
        println!("Nothing matched.");
        println!(
            "Only installed skills are searchable. Add one with `resolute skills install <path>`, \
             or put its directory in {}.",
            layout.skills().display()
        );
    }
    Exit::Success.into()
}

fn scaffold_manifest(name: &str) -> String {
    format!(
        "[contribution]\ntype = \"skill\"\nname = \"{name}\"\nversion = \"0.1.0\"\n\
         summary = \"Say in one line what {name} does\"\nlicense = \"AGPL-3.0\"\n\
         requires = \"{requires}\"\n\n\
         [skill]\nname = \"{name}\"\nversion = \"0.1.0\"\n\
         summary = \"Say in one line what {name} does\"\n\
         when_to_use = \"Use this skill when the task is one {name} is for.\"\n\
         license = \"AGPL-3.0\"\n\n\
         [execution]\ncontext = \"inline\"\n\n\
         [evals]\nrunner = \"{runner}\"\ncases = \"{cases}\"\nmin_pass = 1.0\n",
        requires = crate::contribution::requires::NEW_PACKAGE_REQUIRES,
        runner = crate::skills::evals::RUNNER,
        cases = crate::skills::evals::DEFAULT_CASES,
    )
}

fn new_skill_command(name: &str, layout: &Layout) -> ExitCode {
    let manifest = scaffold_manifest(name);
    if let Err(err) = crate::skills::manifest::load(name, &manifest) {
        eprintln!(
            "{}",
            crate::cli::Message::error(
                "resolute skills new",
                &format!("`{name}` cannot name a skill: {err}"),
                "Choose a name of lowercase letters, digits and hyphens that no slash command uses.",
            )
        );
        return Exit::General.into();
    }
    let root = std::path::PathBuf::from(name);
    if std::fs::symlink_metadata(&root).is_ok() {
        eprintln!(
            "{}",
            crate::cli::Message::error(
                "resolute skills new",
                &format!("`{name}` already exists here, and nothing was written over it"),
                "Run it from a directory without one, or choose another name.",
            )
        );
        return Exit::General.into();
    }
    let files = [
        (crate::contribution::FILE.to_string(), manifest),
        (
            "instructions.md".to_string(),
            format!(
                "# {name}\n\nWrite here what the agent does when this skill is invoked: the \
                 steps, what to check, and what a finished answer contains.\n"
            ),
        ),
        (
            format!("{}first-case.toml", crate::skills::evals::DEFAULT_CASES),
            "prompt = \"A task this skill should handle\"\n\
             expect = [\"a phrase a good answer to it contains\"]\n"
                .to_string(),
        ),
    ];
    for (relative, body) in &files {
        let path = root.join(relative);
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, body));
        if let Err(err) = written {
            let cleared = std::fs::remove_dir_all(&root);
            let left = match cleared {
                Ok(()) => "Nothing was left behind. Check that this directory is writable.".to_string(),
                Err(why) => format!("What was made could not be removed ({why}); delete {} by hand, and check that this directory is writable.", root.display()),
            };
            eprintln!(
                "{}",
                crate::cli::Message::error(
                    "resolute skills new",
                    &format!("{} could not be written: {err}", path.display()),
                    &left,
                )
            );
            return Exit::General.into();
        }
    }
    println!("Wrote {name}/ with {}.", files.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>().join(", "));
    println!(
        "Fill in the summary, the instructions and the case. `resolute skills test {name}` \
         runs the case against your model. To install, run `resolute package {name}` then \
         `resolute skills install {name} --allow-unverified` and confirm its name. \
         A directory you copy into `{}` loads as local. An unsigned copy in a project's \
         `.resolute/skills/` is not offered to the model; invoke it explicitly by name.",
        layout.skills().display()
    );
    Exit::Success.into()
}

fn test_skill_command(raw: &str) -> ExitCode {
    let package = std::path::PathBuf::from(raw);
    let refused = |problem: String, next: &str| -> ExitCode {
        eprintln!("{}", crate::cli::Message::error("resolute skills test", &problem, next));
        Exit::General.into()
    };
    let manifest = match crate::security::outbound::read_text_within(&package.join(crate::contribution::FILE), 64 * 1024 * 1024) {
        Ok(text) => text,
        Err(err) => {
            return refused(
                format!("{raw} has no readable {} ({err})", crate::contribution::FILE),
                "Give the directory of a skill package; `resolute skills new <name>` makes one.",
            );
        }
    };
    let skill = match crate::skills::manifest::load(raw, &manifest) {
        Ok(skill) => skill,
        Err(err) => return refused(format!("{err}"), "Fix the manifest and run it again."),
    };
    let plan = match crate::skills::evals::eval_plan(&package, &manifest) {
        Ok(plan) => plan,
        Err(why) => return refused(why, "Fix the [evals] block and run it again."),
    };
    let cases = match crate::skills::evals::read_cases(&plan.cases_dir) {
        Ok(cases) => cases,
        Err(why) => return refused(why, ""),
    };
    let project = std::env::temp_dir().join(format!("resolute-skill-test-{}-{}-{}", skill.name, std::process::id(), crate::session::live::new_id()));
    if let Err(err) = std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).create(&project) {
        return refused(
            format!("The scratch project {} could not be made: {err}", project.display()),
            "Free space in the temporary directory, or set TMPDIR to a folder this account may write, and run it again.",
        );
    }
    let copied = crate::storage::ProjectLayout::for_project(&project)
        .root()
        .join("skills")
        .join(&skill.name);
    if let Err(why) = copy_package(&package, &copied) {
        let _ = std::fs::remove_dir_all(&project);
        return refused(why, "");
    }

    println!(
        "Running {} case(s) of `{}` against your configured model, each as `/{}` with the \
         case's prompt, in a scratch project.",
        cases.len(),
        skill.name,
        skill.name
    );
    let mut passed = 0;
    for case in &cases {
        match run_case(&project, &skill.name, case) {
            Ok(()) => {
                passed += 1;
                println!("  PASS  {}", case.file);
            }
            Err(why) => println!("  FAIL  {}: {why}", case.file),
        }
    }
    let _ = std::fs::remove_dir_all(&project);

    let enough = crate::skills::evals::enough_passed(passed, cases.len(), plan.min_pass);
    println!(
        "{passed} of {} passed; the skill asks for {:.0}%.",
        cases.len(),
        plan.min_pass * 100.0
    );
    if !plan.reference_models.is_empty() {
        println!(
            "It names {} as reference models. These cases ran on the model you run, which is \
             the one that decides whether the skill helps you.",
            plan.reference_models.join(", ")
        );
    }
    match enough {
        true => Exit::Success.into(),
        false => Exit::General.into(),
    }
}

fn copy_package(from: &std::path::Path, to: &std::path::Path) -> Result<(), String> {
    let mut members = crate::cli::package_cmd::contents(from)?;
    members.push(crate::contribution::FILE.to_string());
    for member in members {
        let target = to.join(&member);
        target
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| crate::storage::atomic::copy_regular_replacing(from.join(&member), &target).map(|_| ()))
            .map_err(|err| format!("{member} could not be copied into the scratch project: {err}"))?;
    }
    Ok(())
}

fn run_case(
    project: &std::path::Path,
    skill: &str,
    case: &crate::skills::evals::EvalCase,
) -> Result<(), String> {
    use std::io::{BufRead, Write};
    let binary = std::env::current_exe().map_err(|err| format!("this binary cannot find itself: {err}"))?;
    let mut child = std::process::Command::new(&binary)
        .args(["run", "--json"])
        .current_dir(project)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|err| format!("the session did not start: {err}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let invocation = format!("/{skill} {}\n", case.prompt.split_whitespace().collect::<Vec<_>>().join(" "));
        stdin
            .write_all(invocation.as_bytes())
            .map_err(|err| format!("the case could not be typed into the session: {err}"))?;
    }
    let said_on_stderr = child.stderr.take().map(|mut stderr| {
        std::thread::spawn(move || {
            let mut said = Vec::new();
            let _ = std::io::Read::read_to_end(&mut stderr, &mut said);
            said
        })
    });
    let mut answer = String::new();
    let mut asked = None;
    let mut session = None;
    if let Some(stdout) = child.stdout.take() {
        for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
            let Ok(event) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            if session.is_none() {
                session = event["session"].as_str().map(str::to_string);
            }
            match event["type"].as_str() {
                Some("model_turn") => {
                    answer.push_str(event["payload"]["content"].as_str().unwrap_or_default());
                    answer.push('\n');
                }
                Some("perm_request") => {
                    asked = Some(event["payload"]["tool"].as_str().unwrap_or("a tool").to_string());
                    let _ = child.kill();
                    break;
                }
                _ => {}
            }
        }
    }
    let ended = child.wait().map_err(|err| format!("the session could not be waited on: {err}"))?;
    let stderr = said_on_stderr.and_then(|reader| reader.join().ok()).unwrap_or_default();
    if let Some(id) = &session {
        let verb = if asked.is_some() { "kill" } else { "end" };
        let _ = std::process::Command::new(&binary)
            .args([verb, id.as_str(), "--quiet"])
            .current_dir(project)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    if let Some(tool) = asked {
        return Err(format!(
            "the agent asked permission to use `{tool}`, which a test run cannot give"
        ));
    }
    if !ended.success() {
        let said = String::from_utf8_lossy(&stderr);
        return Err(format!(
            "the session failed: {}",
            said.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("no reason given")
        ));
    }
    match crate::skills::evals::unmet_expectations(case, &answer).as_slice() {
        [] => Ok(()),
        missing => Err(format!(
            "the answer is missing {}",
            missing.iter().map(|phrase| format!("`{phrase}`")).collect::<Vec<_>>().join(", ")
        )),
    }
}

fn refresh_command(layout: &Layout) -> ExitCode {
    let project = project_layout();
    let loaded = crate::context::load::skills(layout, project.as_ref());
    let names: Vec<&str> = loaded.iter().map(|s| s.name.as_str()).collect();

    let mut skipped = Vec::new();
    for root in [
        Some(layout.skills()),
        project.as_ref().map(|p| p.root().join("skills")),
    ]
    .into_iter()
    .flatten()
    {
        let listing = match crate::storage::listing::entries(&root) {
            Ok(listing) => listing,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                skipped.push(format!("{}: could not be listed ({err}), so no skill in it was checked", root.display()));
                continue;
            }
        };
        for entry in listing {
            let entry = match entry {
                Ok(entry) => entry,
                Err(why) => {
                    skipped.push(format!("{}: a directory entry could not be read ({why}), so the rest of its skills were not checked", root.display()));
                    continue;
                }
            };
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if names.contains(&name.as_str()) {
                continue;
            }
            match crate::contribution::Header::find(&path, crate::contribution::Kind::Skill) {
                Ok(_) => skipped.push(format!("{name}: its manifest loads but the skill does not")),
                Err(err) => skipped.push(format!("{name}: {err}")),
            }
        }
    }

    println!(
        "{} skill(s) loaded from {}.",
        loaded.len(),
        layout.skills().display()
    );
    let loaded_width = loaded
        .iter()
        .map(|skill| crate::cli::table::cell(&(skill.name)).display_columns())
        .max()
        .unwrap_or(0);
    for skill in &loaded {
        println!(
            "  {:<loaded_width$} {}",
            crate::cli::table::cell(&(skill.name)),
            crate::cli::table::cell(&(skill.version))
        );
    }
    if skipped.is_empty() {
        return Exit::Success.into();
    }
    eprintln!("\n{} directory/ies did not load:", skipped.len());
    for why in &skipped {
        eprintln!("  {why}");
    }
    Exit::General.into()
}

fn install_command(layout: &Layout, args: &[&str]) -> ExitCode {
    let Some(raw) = args.iter().find(|arg| !arg.starts_with("--")) else {
        eprintln!("usage: resolute skills install <path> [--allow-unverified] [--project]");
        eprintln!(
            "  <path> is the skill's directory - the one holding {}.",
            crate::contribution::FILE
        );
        return Exit::General.into();
    };
    let path = std::path::PathBuf::from(raw);
    if !path.is_dir() {
        eprintln!(
            "`{raw}` is not a directory. A skill is a directory holding {}.",
            crate::contribution::FILE
        );
        return Exit::NotFound.into();
    }
    let into = match args.contains(&"--project") {
        true => {
            let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
            Some(crate::storage::ProjectLayout::for_project(&cwd).root().join("skills"))
        }
        false => None,
    };
    crate::cli::contribution_cmd::perform_install_into(
        layout,
        crate::contribution::Kind::Skill,
        &path,
        args.contains(&"--allow-unverified"),
        into,
    )
}

fn the_layer(layout: &Layout, project: bool) -> std::path::PathBuf {
    match project {
        true => {
            let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
            crate::storage::ProjectLayout::for_project(&cwd).root().join("skills")
        }
        false => layout.skills(),
    }
}

fn pin_command(layout: &Layout, spec: &str, project: bool) -> ExitCode {
    let Some((name, version)) = spec.split_once('@').filter(|(n, v)| !n.is_empty() && !v.is_empty())
    else {
        eprintln!("usage: resolute skills pin <name>@<version> [--project]");
        return Exit::General.into();
    };
    let root = the_layer(layout, project);
    let held: Vec<String> = crate::context::load::versions_installed_in(&root, name);
    if !held.iter().any(|v| v == version) {
        eprintln!(
            "`{name}` {version} is not installed in {}, so there is nothing to pin. {}",
            root.display(),
            match held.is_empty() {
                true => format!("No version of `{name}` is installed there."),
                false => format!("Installed there: {}.", held.join(", ")),
            }
        );
        return Exit::NotFound.into();
    }
    match crate::skills::pins::pin_version(&root, name, version) {
        Ok(()) => {
            println!(
                "Pinned `{name}` to {version} in {}. That version is used there whatever \
                 newer ones are installed, until `resolute skills unpin {name}{}`.",
                root.join(crate::skills::pins::PINS_FILE).display(),
                if project { " --project" } else { "" }
            );
            Exit::Success.into()
        }
        Err(err) => {
            eprintln!("could not write the pin: {err}");
            Exit::General.into()
        }
    }
}

fn unpin_command(layout: &Layout, name: &str, project: bool) -> ExitCode {
    let root = the_layer(layout, project);
    match crate::skills::pins::unpin_version(&root, name) {
        Ok(true) => {
            println!("Released the pin on `{name}`. The highest installed version is used again.");
            Exit::Success.into()
        }
        Ok(false) => {
            eprintln!("`{name}` is not pinned in {}.", root.display());
            Exit::NotFound.into()
        }
        Err(err) => {
            eprintln!("could not release the pin: {err}");
            Exit::General.into()
        }
    }
}

fn remove_command(layout: &Layout, name: &str) -> ExitCode {
    let Some(at) = crate::storage::child_named(&layout.skills(), name) else {
        eprintln!("No skill named `{name}` is installed.");
        return Exit::NotFound.into();
    };
    match std::fs::metadata(&at) {
        Ok(held) if held.is_dir() => {}
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            eprintln!(
                "`{name}` was not removed because what is at {} cannot be told: {err}",
                at.display()
            );
            return match err.kind() {
                std::io::ErrorKind::PermissionDenied => Exit::PermissionDenied.into(),
                _ => Exit::General.into(),
            };
        }
        _ => {}
    }
    if !at.is_dir() {
        let declaring = match crate::cli::contribution_cmd::declaring(
            layout,
            crate::contribution::Kind::Skill,
            name,
        ) {
            Ok(declaring) => declaring,
            Err(why) => {
                eprintln!("`{name}` was not removed: {why} Repair its permissions and run this again.");
                return Exit::General.into();
            }
        };
        if let Some(under) = declaring.first() {
            eprintln!(
                "`{name}` is what the skill at {under} declares, and a package is removed \
                 by the name it stands under. Run `resolute skills remove {under}`."
            );
            return Exit::NotFound.into();
        }
        if crate::skills::builtin::instructions_for(name).is_some() {
            eprintln!(
                "`{name}` is built into this binary and cannot be removed. It has no directory to delete."
            );
            eprintln!();
            eprintln!(
                "To replace it, put your own `{name}` in {} - a skill of the same name on disk takes precedence over the built-in, and `resolute skills list` will show yours.",
                layout.skills().display()
            );
            return Exit::General.into();
        }
        eprintln!("No skill named `{name}` is installed.");
        return Exit::NotFound.into();
    }
    match crate::cli::contribution_cmd::remove_package_folder(&at, &layout.skills(), crate::contribution::Kind::Skill.as_str()) {
        Ok(removed) => match removed.left(name) {
            None => {
                println!("Removed {name}.");
                Exit::Success.into()
            }
            Some(left) => {
                eprintln!("{left}");
                Exit::General.into()
            }
        },
        Err(refused) => {
            eprintln!("{}", refused.said(name, &at));
            match refused.kind() {
                std::io::ErrorKind::PermissionDenied => Exit::PermissionDenied.into(),
                _ => Exit::General.into(),
            }
        }
    }
}

pub fn mode(args: &[&str], home: std::path::PathBuf) -> ExitCode {
    let layout = Layout::at(home);
    let (installed, faults) = crate::context::load::modes_and_faults(&layout);
    for fault in &faults {
        eprintln!("{fault}");
    }
    let answered: ExitCode = if faults.is_empty() { Exit::Success.into() } else { Exit::General.into() };
    let json = args.contains(&"--json");
    let args: Vec<&str> = args.iter().copied().filter(|arg| *arg != "--json").collect();

    match args.as_slice() {
        [] | ["list"] if json => {
            let listed: Vec<serde_json::Value> = installed
                .iter()
                .map(|package| {
                    serde_json::json!({
                        "name": package.name,
                        "version": package.version,
                        "summary": package.summary.trim(),
                        "gates": crate::modes::gates::gate_list(&package.layer_full),
                    })
                })
                .collect();
            println!(
                "{}",
                serde_json::json!({
                    "modes": listed,
                    "directory": layout.modes().display().to_string(),
                })
            );
            answered
        }
        [] | ["list"] => {
            if installed.is_empty() {
                println!("No modes installed.");
                println!("Modes live in {}.", layout.modes().display());
                return answered;
            }
            println!("{} mode(s) installed:\n", installed.len());
            for package in &installed {
                println!(
                    "  {:<20} {}",
                    crate::cli::table::cell(&(package.name)),
                    crate::cli::table::cell(&(package.version))
                );
                if !package.summary.trim().is_empty() {
                    println!("      {}", crate::cli::table::cell(package.summary.trim()));
                }
                let gates = crate::modes::gates::gate_list(&package.layer_full);
                if !gates.is_empty() {
                    println!("      gates: {}", gates.join(" -> "));
                }
            }
            println!(
                "\nModes are activated inside a session with `/mode <name>`; they stack, \
                 and `/mode none` clears them."
            );
            answered
        }
        [verb @ ("on" | "off"), ..] => {
            eprintln!(
                "`resolute mode {verb}` is not a shell command: a mode is activated on a \
                 running session. Use `/mode <name>` in the session, or `/mode none` to clear."
            );
            Exit::General.into()
        }
        _ => {
            if let Some(said) = crate::cli::help_cmd::not_a_command("mode", &args) {
                eprintln!("{said}");
            }
            eprintln!(
                "usage: resolute mode list\n       \
                 modes go on and off in a session: `/mode <name>` turns one on, \
                 `/mode off <name>` turns one off, `/mode none` clears them all"
            );
            Exit::General.into()
        }
    }
}

pub(crate) fn holds_more_than_its_lock(dir: &std::path::Path) -> bool {
    let lock_name = crate::storage::lock::lock_name_of(crate::memory::INDEX_FILE);
    std::fs::read_dir(dir).is_ok_and(|mut entries| entries.any(|entry| entry.is_ok_and(|entry| entry.file_name().to_str() != Some(lock_name.as_str()))))
}

pub(crate) enum Cleared {
    Done,
    NotHeld(std::io::ErrorKind),
    Failed(std::io::Error),
}

pub(crate) fn clear_under_index_lock(dir: &std::path::Path) -> Cleared {
    let lock_name = crate::storage::lock::lock_name_of(crate::memory::INDEX_FILE);
    let held = crate::storage::lock::exclusive(&dir.join(crate::memory::INDEX_FILE));
    if !held.was_taken() {
        return Cleared::NotHeld(held.refused_kind());
    }
    let cleared = std::fs::read_dir(dir).and_then(|entries| {
        for entry in entries {
            let entry = entry?;
            if entry.file_name().to_str() == Some(lock_name.as_str()) {
                continue;
            }
            match entry.file_type()?.is_dir() {
                true => std::fs::remove_dir_all(entry.path())?,
                false => std::fs::remove_file(entry.path())?,
            }
        }
        Ok(())
    });
    drop(held);
    match cleared {
        Ok(()) => Cleared::Done,
        Err(err) => Cleared::Failed(err),
    }
}

pub fn memory(args: &[&str], home: std::path::PathBuf) -> ExitCode {
    let layout = Layout::at(home);
    let cwd = std::env::current_dir().unwrap_or_default();
    let project_path = crate::config::load::nearest_project(&cwd, layout.root()).to_string_lossy().to_string();
    if let Err(why) = crate::memory::check_project_location(&layout, &project_path) { eprintln!("{why}"); return Exit::General.into(); }
    let sanitized = crate::projects::identity::id_of(layout.root(), std::path::Path::new(&project_path)).ok().flatten().map(|id|id.id_text().to_string()).unwrap_or_else(|| crate::memory::SHARED_PARTITION.into());
    let json = args.contains(&"--json");
    let shared = args.contains(&"--shared");
    let args: Vec<&str> = args.iter().copied().filter(|arg| *arg != "--json" && *arg != "--shared").collect();
    let shared_index = crate::memory::shared_dir(&layout).join(crate::memory::INDEX_FILE);
    let index_path = if shared { shared_index.clone() } else { crate::memory::index_path(&layout, &project_path) };
    let shelf = if shared { SHARED_SHELF.to_string() } else { project_path.clone() };
    let in_a_project = crate::memory::has_a_project(&layout, &project_path);

    match args.as_slice() {
        [verb, ..] if shared && !matches!(*verb, "list" | "show" | "remove") => {
            eprintln!("`--shared` goes with `resolute memory list`, `show <topic>` and `remove <topic>`.");
            Exit::General.into()
        }
        [verb, ..] if json && !matches!(*verb, "list" | "show" | "summary") => {
            crate::cli::json_not_printed(&format!("memory {verb}"), "`memory list`, `memory show` and `memory summary`")
        }
        [] | ["list"] => {
            let text = match crate::security::outbound::read_text_within(&index_path, crate::memory::MOST_FILE_BYTES) {
                Ok(text) => Some(text),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
                Err(err) => {
                    eprintln!(
                        "{}",
                        crate::storage::listing::could_not_look_notice(
                            "This project's memory index",
                            &format!("{}: {err}", index_path.display())
                        )
                    );
                    return Exit::General.into();
                }
            };
            if json {
                let index = crate::memory::Index::parse(text.as_deref().unwrap_or_default());
                let topics: Vec<serde_json::Value> = index
                    .entries
                    .iter()
                    .map(|entry| serde_json::json!({"topic": entry.topic, "description": entry.description}))
                    .collect();
                let (label, named) = if shared { ("shelf", "shared".to_string()) } else { ("project", project_path.clone()) };
                println!(
                    "{}",
                    serde_json::json!({
                        label: named,
                        "index": index_path.display().to_string(),
                        "index_exists": text.is_some(),
                        "topics": topics,
                    })
                );
                return Exit::Success.into();
            }
            if !shared && in_a_project {
                print!("{}", the_shared_shelf_listed(&shared_index));
            }
            let Some(text) = text else {
                println!("No memory for {shelf} yet.");
                println!("Index would be at {}.", index_path.display());
                return Exit::Success.into();
            };
            let index = crate::memory::Index::parse(&text);
            let topics = index.topics();
            if topics.is_empty() {
                println!("MEMORY.md exists for {shelf} but records no topics.");
                return Exit::Success.into();
            }
            println!("{} topic(s) for {shelf}:\n", topics.len());
            for entry in &index.entries {
                println!(
                    "  {:<28} {}",
                    crate::cli::table::cell(&(entry.topic)),
                    crate::cli::table::cell(&(entry.description))
                );
            }
            println!("\nRead one with `resolute memory show <topic>`.");
            Exit::Success.into()
        }
        ["show", topic] => {
            let found = match shared {
                true => crate::memory::is_a_topic(topic).then(|| crate::storage::child_named(&crate::memory::shared_dir(&layout), &crate::memory::topic_file_name(topic))).flatten(),
                false => crate::memory::topic_path(&layout, &project_path, topic),
            };
            let Some(path) = found else {
                eprintln!(
                    "{}",
                    crate::cli::Message::error(
                        "resolute memory show",
                        &format!("`{topic}` is not a topic name"),
                        "A topic is one word or phrase with no path separator. Run \
                         `resolute memory list` to see this project's topics.",
                    )
                );
                return Exit::General.into();
            };
            match crate::memory::tool::read_file(layout.root(), &path) {
                Ok(body) if json => {
                    println!("{}", serde_json::json!({"topic": topic, "body": body.trim_end()}));
                    Exit::Success.into()
                }
                Ok(body) => {
                    println!("{}", crate::cli::ui::sanitize::for_display(body.trim_end()));
                    Exit::Success.into()
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    eprintln!(
                        "{}",
                        crate::cli::Message::error(
                            "resolute memory show",
                            &format!("no memory topic `{topic}` for {shelf}"),
                            "Run `resolute memory list` to see this project's topics and the shared ones.",
                        )
                    );
                    Exit::NotFound.into()
                }
                Err(err) => {
                    eprintln!(
                        "{}",
                        crate::cli::Message::error(
                            "resolute memory show",
                            &format!(
                                "the memory topic `{topic}` at {} could not be read: {err}",
                                path.display()
                            ),
                            "Check that file's permissions; the topic is there.",
                        )
                    );
                    Exit::General.into()
                }
            }
        }
        ["summary"] => {
            let dir = crate::memory::project_dir(&layout, &project_path);
            let count = match topics_in(&dir) {
                Ok(count) => count,
                Err(err) => {
                    eprintln!(
                        "{}",
                        crate::storage::listing::could_not_look_notice(
                            "This project's memory store",
                            &format!("{}: {err}", dir.display())
                        )
                    );
                    return Exit::General.into();
                }
            };
            if json {
                println!(
                    "{}",
                    serde_json::json!({
                        "project": project_path,
                        "id": sanitized,
                        "store": dir.display().to_string(),
                        "topics": count,
                    })
                );
                return Exit::Success.into();
            }
            println!("project:  {project_path}");
            println!("id:       {sanitized}");
            println!("store:    {}", dir.display());
            println!("topics:   {count}");
            Exit::Success.into()
        }
        ["remove", topic] => {
            let mut asked = serde_json::Map::new();
            asked.insert("action".into(), serde_json::Value::from("remove"));
            asked.insert("topic".into(), serde_json::Value::from(*topic));
            if shared {
                asked.insert("partition".into(), serde_json::Value::from("shared"));
            }
            match crate::memory::tool::run(&layout, &project_path, "operator", None, &asked) {
                Ok(_) => {
                    println!("Removed memory topic `{topic}` from {shelf}. Sessions started from now on do not load it.");
                    Exit::Success.into()
                }
                Err(why) => {
                    eprintln!("{why}");
                    if !shared && in_a_project && crate::memory::is_a_topic(topic) && crate::storage::child_named(&crate::memory::shared_dir(&layout), &crate::memory::topic_file_name(topic)).is_some_and(|held| held.is_file()) {
                        eprintln!("`{topic}` is in the memory every session shares, not this project's. Remove it there: resolute memory remove --shared {topic}");
                    }
                    let mut listing = serde_json::Map::new();
                    listing.insert("action".into(), serde_json::Value::from("list"));
                    let listed = crate::memory::tool::run(&layout, &project_path, "operator", None, &listing).ok();
                    let known = listed.as_ref().and_then(|out| out.get("results")).and_then(serde_json::Value::as_array)
                        .map(|rows| rows.iter().any(|row| row["topic"].as_str() == Some(*topic)));
                    match known {
                        Some(false) if crate::memory::is_a_topic(topic) => Exit::NotFound.into(),
                        _ => Exit::General.into(),
                    }
                }
            }
        }
        ["clear", ..] if !in_a_project => {
            eprintln!("This folder has no project id, so its shared memory was not cleared as project memory. The operator removes a shared topic with resolute memory remove --shared <topic>, or selects a project Resolute lists before clearing that project's memory.");
            Exit::General.into()
        }
        ["clear", rest @ ..] if rest.iter().all(|flag| *flag == "--yes") => {
            let dir = crate::memory::project_dir(&layout, &project_path);
            if !dir.starts_with(layout.memory()) || dir == layout.memory() {
                eprintln!("{} is not one project's memory, so nothing was cleared.", dir.display());
                return Exit::General.into();
            }
            let holds_anything = holds_more_than_its_lock(&dir);
            if !dir.exists() || !holds_anything {
                println!("No memory for this project, so there is nothing to clear.");
                return Exit::Success.into();
            }
            let topics = topics_in(&dir).unwrap_or_else(|_| {
                crate::security::outbound::read_text_within(&index_path, crate::memory::MOST_FILE_BYTES)
                    .map(|text| crate::memory::Index::parse(&text).topics().len())
                    .unwrap_or(0)
            });
            if !rest.contains(&"--yes") {
                println!(
                    "This deletes all {topics} memory topic(s) kept for {project_path}, and the \
                     index every session here loads. Type y to clear them, or anything else to \
                     keep them:"
                );
                let mut answer = String::new();
                if std::io::stdin().read_line(&mut answer).is_err()
                    || !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
                {
                    println!("Canceled. This project's memory is kept as it was.");
                    return Exit::Success.into();
                }
            }
            let cleared = match clear_under_index_lock(&dir) {
                Cleared::NotHeld(kind) => {
                    eprintln!(
                        "This project's memory index could not be held while it was cleared, so nothing was cleared rather than cleared under a write: {}. Try it again.",
                        std::io::Error::from(kind)
                    );
                    return Exit::General.into();
                }
                Cleared::Done => Ok(()),
                Cleared::Failed(err) => Err(err),
            };
            match cleared {
                Ok(()) => {
                    println!("Cleared {topics} memory topic(s) for {project_path}.");
                    Exit::Success.into()
                }
                Err(err) => {
                    eprintln!(
                        "This project's memory at {} was not cleared, or not all of it: {err}. \
                         `resolute memory list` shows what is left.",
                        dir.display()
                    );
                    Exit::General.into()
                }
            }
        }
        _ => {
            if let Some(said) = crate::cli::help_cmd::not_a_command("memory", &args) {
                eprintln!("{said}");
            }
            eprintln!("usage: resolute memory list [--shared] | show [--shared] <topic> | summary | remove [--shared] <topic> | clear [--yes]");
            Exit::General.into()
        }
    }
}

const SHARED_SHELF: &str = "the memory every session shares";

fn the_shared_shelf_listed(index: &std::path::Path) -> String {
    let read = match crate::security::outbound::read_text_within(index, crate::memory::MOST_FILE_BYTES) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return format!("Shared memory (every session loads it): {} could not be read: {err}\n\n", index.display()),
    };
    let held = crate::memory::Index::parse(&read);
    if held.entries.is_empty() {
        return "Shared memory (every session loads it): none.\n\n".to_string();
    }
    let mut out = format!("Shared memory (every session loads it), {} topic(s); show or remove one with --shared:\n\n", held.entries.len());
    for entry in &held.entries {
        out.push_str(&format!("  {:<28} {}\n", crate::cli::table::cell(&(entry.topic)), crate::cli::table::cell(&(entry.description))));
    }
    out.push('\n');
    out
}

fn topics_in(dir: &std::path::Path) -> std::io::Result<usize> {
    match std::fs::read_dir(dir) {
        Ok(listing) => Ok(listing
            .flatten()
            .filter(|item| {
                item.file_name()
                    .to_str()
                    .and_then(crate::memory::topic_of_file)
                    .is_some()
            })
            .count()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn write_paths_refuse_pipes_at_project_skill_copies() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            let source = path.with_file_name("source");
            let destination = path.parent().unwrap().join("project/.resolute/skills/package");
            std::fs::create_dir_all(&source).unwrap();
            std::fs::create_dir_all(&destination).unwrap();
            std::fs::write(source.join(crate::contribution::FILE), "manifest").unwrap();
            std::fs::write(source.join("member.txt"), "package").unwrap();
            let target = destination.join("member.txt");
            std::fs::hard_link(path, &target).unwrap();
            let result = super::copy_package(&source, &destination).map_err(|why| why.replace(&target.display().to_string(), &path.display().to_string()));
            std::fs::remove_dir_all(&source).unwrap();
            std::fs::remove_dir_all(path.parent().unwrap().join("project")).unwrap();
            result
        });
    }


    #[test]
    #[ignore = "run by a_refresh_names_the_folder_whose_entry_it_could_not_read in its own process, whose output it reads"]
    fn refresh_under_an_unreadable_entry() {
        let root = std::path::PathBuf::from(std::env::var_os("REFRESH_ENTRY_ROOT").unwrap());
        let layout = crate::storage::Layout::at(&root);
        let _ = crate::storage::listing::with_entry_error(&layout.skills(), || super::refresh_command(&layout));
    }

    #[test]
    fn a_refresh_names_the_folder_whose_entry_it_could_not_read() {
        let root = tmp("entry-error-words");
        let layout = crate::storage::Layout::at(&root);
        std::fs::create_dir_all(layout.skills()).unwrap();
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "cli::catalog_cmd::tests::refresh_under_an_unreadable_entry", "--ignored", "--nocapture"])
            .env("REFRESH_ENTRY_ROOT", &root)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&ran.stdout), String::from_utf8_lossy(&ran.stderr));
        std::fs::remove_dir_all(&root).unwrap();
        assert!(said.contains(&format!("{}: a directory entry could not be read", layout.skills().display())) && said.contains("so the rest of its skills were not checked"), "{said}");
    }

    #[test]
    fn a_directory_entry_failure_does_not_report_a_complete_refresh() {
        let root = tmp("entry-error");
        let layout = crate::storage::Layout::at(&root);
        std::fs::create_dir_all(layout.skills()).unwrap();
        let result = crate::storage::listing::with_entry_error(&layout.skills(), || super::refresh_command(&layout));
        std::fs::remove_dir_all(root).unwrap();
        assert_ne!(result, std::process::ExitCode::SUCCESS, "refresh silently omitted a failed directory entry");
    }

    use super::*;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-catalog-{tag}-{:?}-{}",
            std::thread::current().id(),
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn every_declared_subcommand_is_answered_or_refused_never_silently_accepted() {
        for verb in crate::cli::subcommands("skills").iter().copied() {
            let known = matches!(
                verb,
                "list"
                    | "inspect"
                    | "show"
                    | "expand"
                    | "install"
                    | "remove"
                    | "search"
                    | "refresh"
                    | "pin"
                    | "unpin"
                    | "new"
                    | "test"
            );
            assert!(known, "`skills {verb}` is declared and nothing handles it");
        }
        let offered: Vec<&str> = SKILLS_USAGE
            .split(['\n', '|'])
            .filter_map(|part| {
                let part = part.trim().trim_start_matches("usage:").trim();
                let part = part.strip_prefix("resolute skills ").unwrap_or(part);
                part.split_whitespace().next()
            })
            .collect();
        assert!(offered.len() >= 11 && offered.contains(&"refresh"), "the usage was not read: {offered:?}");
        for verb in offered {
            assert!(
                crate::cli::subcommands("skills").contains(&verb),
                "`skills {verb}` is answered and not declared, so help and completion do not offer it"
            );
        }
        for verb in crate::cli::subcommands("mode").iter().copied() {
            assert!(
                matches!(verb, "list" | "on" | "off"),
                "`mode {verb}` is declared and nothing handles it"
            );
        }
        for verb in crate::cli::subcommands("memory").iter().copied() {
            assert!(
                matches!(verb, "list" | "show" | "summary"),
                "`memory {verb}` is declared and nothing handles it"
            );
        }
    }

    #[test]
    fn a_store_or_a_skills_directory_that_cannot_be_listed_is_not_reported_as_empty() {
        use std::os::unix::fs::PermissionsExt;
        let home = tmp("unlisted");
        let layout = Layout::at(home.clone());
        assert_eq!(topics_in(&home.join("absent")).ok(), Some(0), "the control failed: no store is no topics");
        let store = home.join("memory-store");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::create_dir_all(layout.skills()).unwrap();
        assert_eq!(refresh_command(&layout), Exit::Success.into(), "the control failed: a readable empty skills directory refreshes");
        assert_eq!(skills(&["search", "anything"], home.clone()), Exit::Success.into(), "the control failed: a readable search succeeds");
        std::fs::create_dir_all(layout.skills().join("locked")).unwrap();

        std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o000)).unwrap();
        std::fs::set_permissions(layout.skills().join("locked"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let topics = topics_in(&store);
        let searched = skills(&["search", "anything"], home.clone());
        std::fs::set_permissions(layout.skills().join("locked"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(layout.skills(), std::fs::Permissions::from_mode(0o000)).unwrap();
        let refreshed = refresh_command(&layout);
        std::fs::set_permissions(layout.skills(), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(&home);

        assert!(topics.is_err(), "a memory store that could not be listed was counted as {topics:?} topics");
        assert_eq!(searched, Exit::General.into(), "a search over skills it could not read reported a clean answer");
        assert_eq!(refreshed, Exit::General.into(), "a skills directory that could not be listed was refreshed as empty");
    }

    #[test]
    fn an_empty_install_reports_empty_and_succeeds() {
        let home = tmp("empty");
        assert_eq!(skills(&["list"], home.clone()), Exit::Success.into());
        assert_eq!(mode(&["list"], home), Exit::Success.into());
    }

    #[test]
    fn an_unknown_subcommand_fails_rather_than_listing() {
        let home = tmp("unknown");
        assert_eq!(skills(&["nonsense"], home.clone()), Exit::General.into());
        assert_eq!(mode(&["nonsense"], home.clone()), Exit::General.into());
        assert_eq!(memory(&["nonsense"], home), Exit::General.into());
    }

    #[test]
    fn mode_on_and_off_are_refused_with_the_in_session_alternative() {
        let home = tmp("modeon");
        assert_eq!(
            mode(&["on", "deep-reasoning"], home.clone()),
            Exit::General.into()
        );
        assert_eq!(mode(&["off", "deep-reasoning"], home), Exit::General.into());
    }

    #[test]
    fn a_missing_memory_topic_is_an_error_not_an_empty_success() {
        let home = tmp("notopic");
        assert_eq!(
            memory(&["show", "nothing-here"], home),
            Exit::NotFound.into()
        );
    }

    #[test]
    fn a_skill_the_product_ships_is_placed_by_its_tier_rather_than_by_a_marker() {
        assert_eq!(
            authorship(Some(SHIPPED_WITH_RESOLUTE), None),
            "",
            "a skill the product ships is labeled with the marker its manifest \
             carries, which an operator cannot expand and which the tier already says"
        );
        assert_eq!(
            authorship(Some(SHIPPED_WITH_RESOLUTE), Some(SHIPPED_WITH_RESOLUTE)),
            ""
        );
        assert_eq!(
            authorship(Some(SHIPPED_WITH_RESOLUTE), Some("someone")),
            " (edited here)",
            "a shipped skill that was edited reads the same as one that was not, so \
             the operator cannot tell which body they are about to load"
        );
        assert_eq!(
            authorship(Some("a-publisher"), None),
            " by a-publisher",
            "a skill somebody else wrote does not say who"
        );
        assert_eq!(authorship(None, None), "");
    }
}
