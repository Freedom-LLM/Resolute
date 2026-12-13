use std::path::{Path, PathBuf};

use crate::contribution::{Header, Kind};
use crate::storage::Layout;

fn install_dir(layout: &Layout, kind: Kind) -> Option<PathBuf> {
    Some(match kind {
        Kind::Skill => layout.skills(),
        Kind::Mode => layout.modes(),
        Kind::Agent => layout.agents(),
        Kind::Plugin => layout.plugins(),
        Kind::Tool => return None,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: Kind,
    pub name: String,
    pub version: Option<String>,
    pub summary: Option<String>,
    pub incompatible: Option<String>,
    pub problem: Option<String>,
    pub tier: String,
    pub reach: String,
    pub displaces: Option<String>,
}

pub fn installed(layout: &Layout) -> Vec<Entry> {
    installed_with_faults(layout).0
}

fn installed_with_faults(layout: &Layout) -> (Vec<Entry>, Vec<(Kind, String)>) {
    let mut out = Vec::new();
    let mut unread = Vec::new();
    for kind in crate::contribution::ALL_KINDS {
        let Some(dir) = install_dir(layout, kind) else {
            continue;
        };
        let read = match crate::storage::listing::entries(&dir) {
            Ok(read) => read,
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => continue,
            Err(why) => {
                unread.push((kind, format!("{} cannot be listed ({why}), so this is not everything that is installed", dir.display())));
                continue;
            }
        };
        let mut dirs = Vec::new();
        for entry in read {
            match entry {
                Ok(entry) if entry.path().is_dir() => dirs.push(entry.path()),
                Ok(_) => {},
                Err(why) => unread.push((kind, format!("A directory entry in {} could not be read ({why}), so the remaining installed names are not known", dir.display()))),
            }
        }
        dirs.sort();
        for path in dirs {
            if let Some(entry) = read_entry(layout, &path, kind) {
                out.push(entry);
            }
        }
    }
    for entry in built_in_entries() {
        match out
            .iter_mut()
            .find(|held| held.kind == entry.kind && held.name == entry.name)
        {
            Some(held) => {
                held.displaces = Some(format!(
                    "This one is in force. Without it, the {} `{}` that ships with Resolute \
                     would run instead.",
                    entry.kind, entry.name
                ));
            }
            None => out.push(entry),
        }
    }
    (out, unread)
}

fn built_in_entries() -> Vec<Entry> {
    let built_in = crate::skills::Trust::BuiltIn.as_str();
    let mut out = Vec::new();
    for skill in crate::skills::builtin::manifests() {
        out.push(Entry {
            kind: Kind::Skill,
            name: skill.name,
            version: Some(skill.version),
            summary: Some(skill.summary),
            incompatible: None,
            problem: None,
            tier: built_in.to_string(),
            reach: String::new(),
            displaces: None,
        });
    }
    for mode in crate::modes::builtin::packages() {
        out.push(Entry {
            kind: Kind::Mode,
            name: mode.name,
            version: Some(mode.version),
            summary: Some(mode.summary),
            incompatible: None,
            problem: None,
            tier: built_in.to_string(),
            reach: String::new(),
            displaces: None,
        });
    }
    for agent in crate::agents::builtin::agents() {
        out.push(Entry {
            kind: Kind::Agent,
            name: agent.name,
            version: Some(agent.version),
            summary: Some(agent.summary),
            incompatible: None,
            problem: None,
            tier: built_in.to_string(),
            reach: String::new(),
            displaces: None,
        });
    }
    out.sort_by(|a, b| (a.kind.as_str(), &a.name).cmp(&(b.kind.as_str(), &b.name)));
    out
}

fn read_entry(layout: &Layout, path: &Path, kind: Kind) -> Option<Entry> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    if kind == Kind::Agent && (name == crate::daemon::platforms::THE_OWN_AGENT || holds_only_what_resolute_keeps_beside_an_agent(path)) {
        return None;
    }
    match Header::find(path, kind) {
        Ok(header) => Some(Entry {
            kind,
            name,
            version: Some(header.version.clone()),
            summary: Some(header.summary.clone()),
            incompatible: header.loadable().err(),
            problem: None,
            tier: granted_tier(layout, path),
            reach: declared_reach(path),
            displaces: None,
        }),
        Err(err) => dropped_in(layout, path, kind, &name).or_else(|| Some(Entry {
            kind,
            name,
            version: None,
            summary: None,
            incompatible: None,
            problem: Some(err.to_string()),
            tier: granted_tier(layout, path),
            reach: String::new(),
            displaces: None,
        })),
    }
}

fn holds_only_what_resolute_keeps_beside_an_agent(path: &Path) -> bool {
    let Ok(read) = std::fs::read_dir(path) else {
        return false;
    };
    let mut held = 0;
    for entry in read {
        let Ok(entry) = entry else {
            return false;
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return false;
        };
        if !crate::skills::install::is_an_agents_own_record(name) {
            return false;
        }
        held += 1;
    }
    held > 0
}

fn dropped_in(layout: &Layout, path: &Path, kind: Kind, name: &str) -> Option<Entry> {
    let text = crate::storage::atomic::read_regular_text(path.join(crate::contribution::FILE)).ok()?;
    let (version, summary) = match kind {
        Kind::Skill => {
            let skill = crate::skills::manifest::load(name, &text).ok()?;
            (skill.version, skill.summary)
        }
        Kind::Mode => {
            let (package, _) = crate::modes::package::load(name, &text).ok()?;
            (package.version, package.summary)
        }
        Kind::Agent => {
            let agent = crate::agents::identity::load(name, &text).ok()?;
            (agent.version, agent.summary)
        }
        Kind::Plugin | Kind::Tool => return None,
    };
    Some(Entry {
        kind,
        name: name.to_string(),
        version: Some(version),
        summary: Some(summary),
        incompatible: None,
        problem: None,
        tier: granted_tier(layout, path),
        reach: String::new(),
        displaces: None,
    })
}

fn granted_tier(layout: &Layout, dir: &Path) -> String {
    crate::skills::install::installed_trust(layout, dir)
        .map(|t| t.as_str().to_string())
        .unwrap_or_else(|| crate::skills::Trust::Local.as_str().to_string())
}

fn declared_reach(dir: &Path) -> String {
    let record = match crate::contribution::approval::Approval::read(dir) {
        Ok(Some(record)) => record,
        Ok(None) => return String::new(),
        Err(why) => return format!("(its approval record could not be read: {why})"),
    };
    let parts: Vec<String> = record
        .reach
        .iter()
        .map(|(key, grant)| format!("{key}={}", grant.render()))
        .collect();
    parts.join("  ")
}

pub fn list_json(args: &[&str], home: PathBuf) -> Result<Listing, String> {
    let filter = type_filter(args)?;
    let layout = Layout::at(home);
    let (installed, unread) = installed_with_faults(&layout);
    let entries: Vec<serde_json::Value> = installed
        .into_iter()
        .filter(|e| filter.is_none_or(|k| e.kind == k))
        .map(|e| {
            serde_json::json!({
                "type": e.kind.as_str(),
                "name": e.name,
                "version": e.version,
                "summary": e.summary,
                "tier": e.tier,
                "reach": e.reach,
                "incompatible": e.incompatible,
                "problem": e.problem,
                "displaces": e.displaces,
            })
        })
        .collect();
    let document = serde_json::json!({
        "installed": entries,
        "filter": {"type": filter.map(|k| k.as_str())},
    });
    Ok(Listing::with_faults(
        format!(
            "{}\n",
            serde_json::to_string_pretty(&document)
                .unwrap_or_else(|_| "{\"installed\":[]}".to_string())
        ),
        unread,
        filter,
    ))
}

pub fn list(args: &[&str], home: PathBuf) -> Result<Listing, String> {
    let filter = type_filter(args)?;
    let layout = Layout::at(home);
    let (installed, unread) = installed_with_faults(&layout);
    let entries: Vec<Entry> = installed
        .into_iter()
        .filter(|e| filter.is_none_or(|k| e.kind == k))
        .collect();

    if entries.is_empty() {
        return Ok(Listing::with_faults(
            match filter {
                Some(kind) => format!("No {kind}s are installed.\n"),
                None => "Nothing is installed yet.\n".to_string(),
            },
            unread,
            filter,
        ));
    }

    let width = entries
        .iter()
        .map(|e| crate::cli::table::cell(&e.name).display_columns())
        .max()
        .unwrap_or(4)
        .max(4);
    let mut out = String::new();
    out.push_str(&format!(
        "{:<8}  {:<width$}  {:<10} TIER\n", "TYPE", "NAME", "VERSION"));
    for entry in &entries {
        out.push_str(&format!(
            "{:<8}  {:<width$}  {:<10} {}\n",
            crate::cli::table::cell(entry.kind.as_str() ),
            crate::cli::table::cell(&(entry.name)),
            crate::cli::table::cell(entry.version.as_deref().unwrap_or("-") ),
            crate::cli::table::cell(&(entry.tier))
        ));
        if let Some(summary) = &entry.summary {
            out.push_str(&format!(
                "{:<8}  {:<width$}  {summary}\n",
                "",
                "",
                summary = crate::cli::table::cell(summary)
            ));
        }
        if !entry.reach.is_empty() {
            out.push_str(&format!(
                "{:<8}  {:<width$}  {}\n",
                "",
                "",
                crate::cli::table::cell(&(entry.reach))
            ));
        }
        if let Some(why) = &entry.incompatible {
            out.push_str(&format!(
                "{:<8}  {:<width$}  ! {why}\n",
                "",
                "",
                why = crate::cli::table::cell(why)
            ));
        }
        if let Some(why) = &entry.problem {
            out.push_str(&format!(
                "{:<8}  {:<width$}  ! {why}\n",
                "",
                "",
                why = crate::cli::table::cell(why)
            ));
        }
        if let Some(what) = &entry.displaces {
            out.push_str(&format!(
                "{:<8}  {:<width$}  {what}\n",
                "",
                "",
                what = crate::cli::table::cell(what)
            ));
        }
    }
    Ok(Listing::with_faults(out, unread, filter))
}

pub fn stands_under(kind: Kind, name: &str, under: &str) -> String {
    let command = crate::contribution::removal_command(kind);
    let run = match command {
        "remove" => format!("resolute remove {under} --type {kind}"),
        command => format!("resolute {command} {under}"),
    };
    format!(
        "`{name}` is what the {kind} at {under} declares, and a package is removed by the \
         name it stands under. Run `{run}`."
    )
}

fn declared_by(
    layout: &Layout,
    filter: Option<Kind>,
    name: &str,
) -> Result<Vec<(Kind, String)>, String> {
    let mut out = Vec::new();
    let mut unknown = None;
    for kind in crate::contribution::ALL_KINDS {
        if filter.is_some_and(|only| only != kind) {
            continue;
        }
        match declaring(layout, kind, name) {
            Ok(found) => out.extend(found.into_iter().map(|under| (kind, under))),
            Err(why) => {
                unknown.get_or_insert(why);
            }
        }
    }
    match (out.is_empty(), unknown) {
        (true, Some(why)) => Err(why),
        _ => Ok(out),
    }
}

fn unreadable_package(
    layout: &Layout,
    filter: Option<Kind>,
    name: &str,
) -> Option<(String, std::io::ErrorKind)> {
    for kind in crate::contribution::ALL_KINDS {
        if filter.is_some_and(|only| only != kind) {
            continue;
        }
        let Some(base) = install_dir(layout, kind) else {
            continue;
        };
        let Some(dir) = crate::storage::child_named(&base, name) else {
            continue;
        };
        match std::fs::read_dir(&dir) {
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Some((format!("{}: {err}", dir.display()), err.kind())),
        }
    }
    None
}

#[derive(Debug)]
pub struct Listing {
    pub text: String,
    pub unread: Option<String>,
}

impl std::fmt::Display for Listing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.text)?;
        match &self.unread {
            Some(why) => writeln!(f, "{why}"),
            None => Ok(()),
        }
    }
}

impl Listing {
    fn with_faults(text: String, unread: Vec<(Kind, String)>, filter: Option<Kind>) -> Listing {
        let messages: Vec<String> = unread.into_iter().filter(|(kind, _)| filter.is_none_or(|only| only == *kind)).map(|(_, why)| format!("! {why}")).collect();
        Listing { text, unread: if messages.is_empty() { None } else { Some(messages.join("\n")) } }
    }

    pub fn contains(&self, needle: &str) -> bool {
        self.to_string().contains(needle)
    }

    pub fn to_lowercase(&self) -> String {
        self.to_string().to_lowercase()
    }

    pub fn of(text: String, layout: &Layout, filter: Option<Kind>) -> Listing {
        let unread = crate::contribution::ALL_KINDS
            .iter()
            .filter(|kind| filter.is_none_or(|only| only == **kind))
            .filter_map(|kind| install_dir(layout, *kind))
            .find_map(|dir| unlistable(&dir))
            .map(|why| format!("! {why}"));
        Listing { text, unread }
    }
}

pub fn unlistable(dir: &std::path::Path) -> Option<String> {
    match crate::storage::listing::read_dir(dir) {
        crate::storage::listing::Listing::Unreadable(why) => Some(format!("{} cannot be listed completely ({why}), so what is under this directory is not completely listed here.", dir.display())),
        _ => None,
    }
}

pub fn unreadable_home(
    layout: &Layout,
    filter: Option<Kind>,
) -> Option<(String, std::io::ErrorKind)> {
    for kind in crate::contribution::ALL_KINDS {
        if filter.is_some_and(|only| only != kind) {
            continue;
        }
        let Some(base) = install_dir(layout, kind) else {
            continue;
        };
        match std::fs::read_dir(&base) {
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Some((format!("{}: {err}", base.display()), err.kind())),
        }
    }
    None
}

pub fn declaring(layout: &Layout, kind: Kind, name: &str) -> Result<Vec<String>, String> {
    let Some(base) = install_dir(layout, kind) else {
        return Ok(Vec::new());
    };
    let listing = match crate::storage::listing::entries(&base) {
        Ok(listing) => listing,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => {
            return Err(format!(
                "{} cannot be listed ({err}), so whether a {kind} there declares `{name}` \
                 is not known.",
                base.display()
            ));
        }
    };
    let mut out = Vec::new();
    let mut unread = Vec::new();
    for entry in listing {
        let entry = entry.map_err(|why| format!("A directory entry in {} could not be read ({why}), so whether a {kind} there declares `{name}` is not known", base.display()))?;
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let under = dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let file = dir.join(crate::contribution::FILE);
        let text = match crate::storage::atomic::read_regular_text(&file) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                unread.push(format!("{} ({err})", file.display()));
                continue;
            }
        };
        if crate::skills::install::declared_name(kind, &under, &text).as_deref() == Some(name)
            && under != name
        {
            out.push(under);
        }
    }
    out.sort();
    unread.sort();
    match out.is_empty() && !unread.is_empty() {
        true => Err(format!(
            "{} cannot be read, so whether it declares `{name}` is not known.",
            unread.join(", ")
        )),
        false => Ok(out),
    }
}

fn hold_package_for_reinstall(base: &Path, name: &str) -> Result<Option<crate::storage::lock::Guard>, String> {
    let Some(target) = crate::storage::child_named(base, name).filter(|target| target.is_dir()) else { return Ok(None) };
    let held = crate::storage::lock::exclusive(&target.join(crate::skills::install::UPDATE_GUARD_FILE));
    if !held.was_taken() {
        return Err(format!("Not installed. `{name}` is being installed or removed in another process, and nothing was changed; retry after that finishes."));
    }
    Ok(Some(held))
}

pub(crate) fn remove_package_folder(dir: &Path, base: &Path, kind: &str) -> Result<crate::storage::Removal, crate::storage::NotRemoved> {
    crate::storage::remove_whole(dir, base.parent().unwrap_or(base), kind, &dir.join(crate::skills::install::UPDATE_GUARD_FILE))
}

pub fn remove(args: &[&str], home: PathBuf) -> Result<String, crate::cli::Failure> {
    let filter = type_filter(args)?;
    let name = args
        .iter()
        .find(|a| {
            !a.starts_with("--")
                && !crate::contribution::ALL_KINDS
                    .iter()
                    .any(|k| k.as_str() == **a)
        })
        .ok_or_else(|| {
            crate::cli::Failure::general("usage: resolute remove <name> [--type <kind>]")
        })?;

    let layout = Layout::at(home);
    if let Some((why, kind)) =
        unreadable_home(&layout, filter).or_else(|| unreadable_package(&layout, filter, name))
    {
        let message =
            format!("`{name}` was not removed because what is installed cannot be told: {why}");
        return Err(match kind {
            std::io::ErrorKind::PermissionDenied => crate::cli::Failure::permission_denied(message),
            _ => crate::cli::Failure::general(message),
        });
    }
    let matches: Vec<Entry> = installed(&layout)
        .into_iter()
        .filter(|e| &e.name == name && filter.is_none_or(|k| e.kind == k))
        .collect();

    match matches.as_slice() {
        [] => match declared_by(&layout, filter, name) {
            Err(why) => Err(crate::cli::Failure::general(format!(
                "`{name}` was not removed: no package that could be read is `{name}`, and {why} \
                 Repair its permissions and run this again."
            ))),
            Ok(found) => match found.as_slice() {
                [] => Err(crate::cli::Failure::not_found(format!(
                    "Nothing named `{name}` is installed."
                ))),
                [(kind, under), ..] => Err(crate::cli::Failure::not_found(stands_under(
                    *kind, name, under,
                ))),
            },
        },
        [only] => {
            if only.tier == crate::skills::Trust::BuiltIn.as_str() {
                let declaring = declaring(&layout, only.kind, name)
                    .map_err(|why| crate::cli::Failure::general(format!(
                        "`{name}` was not removed: {why} Repair its permissions and run this again."
                    )))?;
                let Some(under) = declaring.first() else {
                    return Err(crate::cli::Failure::general(format!(
                        "`{name}` is built into this binary and cannot be removed. It has \
                         no directory to delete. Install your own `{name}` to take \
                         precedence over it."
                    )));
                };
                return Err(crate::cli::Failure::not_found(stands_under(
                    only.kind, name, under,
                )));
            }
            let command = crate::contribution::removal_command(only.kind);
            if command != "remove" {
                return Err(crate::cli::Failure::general(format!(
                    "`{name}` is {}, and removing one takes steps this command does \
                     not take. Run `resolute {command} {name}`.",
                    only.kind.with_article()
                )));
            }
            let base = install_dir(&layout, only.kind).ok_or_else(|| {
                crate::cli::Failure::general(format!("`{}` is not an installable type.", only.kind))
            })?;
            let dir = crate::storage::child_named(&base, &only.name).ok_or_else(|| {
                crate::cli::Failure::not_found(format!("Nothing named `{name}` is installed."))
            })?;
            let removed = remove_package_folder(&dir, &base, only.kind.as_str()).map_err(|refused| {
                let message = refused.said(name, &dir);
                match refused.kind() {
                    std::io::ErrorKind::PermissionDenied => crate::cli::Failure::permission_denied(message),
                    _ => crate::cli::Failure::general(message),
                }
            })?;
            if let Some(left) = removed.left(name) {
                return Err(crate::cli::Failure::general(left));
            }
            Ok(format!("Removed {} `{name}`.\n", only.kind))
        }
        several => Err(crate::cli::Failure::general(format!(
            "`{name}` names {} installed contributions ({}). Say which with \
             `--type <kind>`.",
            several.len(),
            several
                .iter()
                .map(|e| e.kind.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

fn type_filter(args: &[&str]) -> Result<Option<Kind>, String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if *arg != "--type" {
            continue;
        }
        let raw = iter
            .next()
            .ok_or_else(|| "`--type` needs a kind: skill, mode, agent or plugin.".to_string())?;
        let kind = Kind::parse(raw).ok_or_else(|| {
            format!("`{raw}` is not a content type. Use skill, mode, agent or plugin.")
        })?;
        if !kind.installable() {
            return Err(format!(
                "A {kind} is not installed on its own - it arrives inside a plugin."
            ));
        }
        return Ok(Some(kind));
    }
    Ok(None)
}

pub fn problem_faults(layout: &Layout) -> Vec<String> {
    installed(layout)
        .into_iter()
        .filter_map(|entry| entry.problem)
        .collect()
}

pub fn incompatible_notices(layout: &Layout) -> Vec<String> {
    installed(layout)
        .into_iter()
        .filter_map(|entry| entry.incompatible)
        .collect()
}

pub fn keys(args: &[&str], home: PathBuf) -> std::process::ExitCode {
    use crate::cli::Exit;

    let layout = Layout::at(home);
    let keys = crate::skills::install::Keys::at(layout.root());
    let json = args.contains(&"--json");
    let args: Vec<&str> = args.iter().copied().filter(|arg| *arg != "--json").collect();
    match args.as_slice() {
        [] | ["list"] if json => {
            let (could_not_look, known) = keys.keys_and_what_stopped_the_read();
            if let Some(why) = could_not_look {
                eprintln!(
                    "{}",
                    crate::storage::listing::could_not_look_notice("The publisher signing keys", &why)
                );
                return Exit::General.into();
            }
            let listed: Vec<serde_json::Value> = known
                .iter()
                .map(|(name, key)| serde_json::json!({"name": name, "key": key}))
                .collect();
            println!(
                "{}",
                serde_json::json!({"keys": listed, "directory": keys.dir().display().to_string()})
            );
            Exit::Success.into()
        }
        [verb, ..] if json => crate::cli::json_not_printed(&format!("keys {verb}"), "`keys list`"),
        [] | ["list"] => {
            let (could_not_look, known) = keys.keys_and_what_stopped_the_read();
            if let Some(why) = could_not_look {
                eprintln!(
                    "{}",
                    crate::storage::listing::could_not_look_notice("The publisher signing keys", &why)
                );
                return Exit::General.into();
            }
            if known.is_empty() {
                println!("No publisher signing keys are known.");
                println!("Keys live in {}.", keys.dir().display());
                println!(
                    "A package signed by a key that is not here is `unverified`, and so is \
                     a package that carries no signature at all. Either one installs only \
                     with --allow-unverified and the confirmation that goes with it."
                );
                return Exit::Success.into();
            }
            println!("{} publisher key(s):\n", known.len());
            for (name, key) in known {
                println!(
                    "  {name:<24} {key}",
                    name = crate::cli::table::cell(&name),
                    key = crate::cli::table::cell(&key)
                );
            }
            Exit::Success.into()
        }
        ["add", name, path] => {
            match crate::cli::require_regular_file(Path::new(path), "public key") {
                Err(message) => {
                    eprintln!("error: {message}");
                    Exit::General.into()
                }
                Ok(()) => match keys.add(name, Path::new(path)) {
                    Ok(None) => {
                        println!("Added publisher key `{name}`.");
                        println!("Packages it signs will install as `community`.");
                        crate::security::trust_log::tell_whoever_acted_if_unkept(crate::security::trust_log::note_a_signing_key(&layout, name, "added"));
                        Exit::Success.into()
                    }
                    Ok(Some(before)) => {
                        println!("Replaced publisher key `{name}`: it was {before}.");
                        println!(
                            "Packages the new key signs will install as `community`; one signed only \
                             by the key it replaced no longer verifies and reads as `unverified`."
                        );
                        crate::security::trust_log::tell_whoever_acted_if_unkept(crate::security::trust_log::note_a_signing_key(&layout, name, "replaced"));
                        Exit::Success.into()
                    }
                    Err(message) => {
                        eprintln!("error: {message}");
                        Exit::General.into()
                    }
                },
            }
        }
        ["remove", name] => match keys.remove(name) {
            Ok(()) => {
                println!("Removed publisher key `{name}`.");
                crate::security::trust_log::tell_whoever_acted_if_unkept(crate::security::trust_log::note_a_signing_key(&layout, name, "removed"));
                Exit::Success.into()
            }
            Err(message) => {
                eprintln!("error: {message}");
                match keys.is_unknown(name) {
                    true => Exit::NotFound.into(),
                    false => Exit::General.into(),
                }
            }
        },
        _ => {
            if let Some(said) = crate::cli::help_cmd::not_a_command("keys", &args) {
                eprintln!("{said}");
            }
            eprintln!(
                "usage: resolute keys add <name> <public-key-path> | resolute keys list | \
                 resolute keys remove <name>"
            );
            Exit::General.into()
        }
    }
}

pub fn search(args: &[&str], home: PathBuf) -> Result<Listing, String> {
    let filter = type_filter(args)?;
    let terms: Vec<&str> = args
        .iter()
        .copied()
        .filter(|a| !a.starts_with("--"))
        .filter(|a| filter.is_none_or(|k| *a != k.as_str()))
        .collect();
    let needle = terms.join(" ").to_lowercase();

    let layout = Layout::at(home);
    let (installed, unread) = installed_with_faults(&layout);
    let mut out = String::new();
    let found: Vec<_> = installed
        .into_iter()
        .filter(|entry| !filter.is_some_and(|k| entry.kind != k))
        .filter(|entry| {
            let summary = entry.summary.clone().unwrap_or_default();
            let haystack = format!("{} {summary}", entry.name).to_lowercase();
            needle.is_empty() || haystack.contains(&needle)
        })
        .collect();
    let rows = found.len();
    let name_width = found
        .iter()
        .map(|entry| crate::cli::table::cell(&(entry.name)).display_columns())
        .chain(std::iter::once("NAME".len()))
        .max()
        .unwrap_or("NAME".len());
    let version_width = found
        .iter()
        .map(|entry| crate::cli::table::cell(entry.version.as_deref().unwrap_or("-") ).display_columns())
        .chain(std::iter::once("VERSION".len()))
        .max()
        .unwrap_or("VERSION".len());
    let tier_width = found
        .iter()
        .map(|entry| crate::cli::table::cell(entry.tier.to_string() ).display_columns())
        .chain(std::iter::once("TIER".len()))
        .max()
        .unwrap_or("TIER".len());
    if rows > 0 {
        out.push_str(&format!(
            "{:<8}  {:<name_width$} {:<version_width$} {:<tier_width$} SUMMARY\n", "TYPE", "NAME", "VERSION", "TIER"));
    }
    for entry in &found {
        let summary = entry.summary.clone().unwrap_or_default();
        out.push_str(&format!(
            "{:<8}  {:<name_width$} {:<version_width$} {:<tier_width$} {summary}\n",
            crate::cli::table::cell(entry.kind.as_str() ),
            crate::cli::table::cell(&(entry.name)),
            crate::cli::table::cell(entry.version.clone().unwrap_or_else(|| "-".to_string()) ),
            crate::cli::table::cell(&(entry.tier)),
            summary = crate::cli::table::cell(&summary)
        ));
    }
    if rows == 0 {
        out.push_str("Nothing matched.\n");
        let where_it_goes = match filter.and_then(|kind| install_dir(&layout, kind)) {
            Some(dir) => format!("put its directory in {}", dir.display()),
            None => format!(
                "put its directory in the one for its type under {}: skills, modes, agents or plugins",
                layout.root().display()
            ),
        };
        out.push_str(&format!(
            "Only what is installed is searchable. Add one with `resolute install <path>`, \
             or {where_it_goes}.\n"
        ));
    }
    Ok(Listing::with_faults(out, unread, filter))
}

pub fn install(args: &[&str], home: PathBuf) -> std::process::ExitCode {
    use crate::cli::Exit;

    for arg in args {
        if let "--confined" | "--unconfined" = *arg {
            eprintln!(
                "error: `{arg}` states how to confine a plugin, and this command asks that \
                 question itself.\nusage: resolute plugins install <path> {arg}"
            );
            return Exit::General.into();
        }
    }
    let filter = match type_filter(args) {
        Ok(filter) => filter,
        Err(message) => {
            eprintln!("{message}");
            return Exit::General.into();
        }
    };
    let Some(raw) = args.iter().find(|a| {
        !a.starts_with("--")
            && !crate::contribution::ALL_KINDS
                .iter()
                .any(|k| k.as_str() == **a)
    }) else {
        eprintln!("usage: resolute install <path> [--allow-unverified]");
        eprintln!(
            "  <path> is the package's directory - the one holding {}.",
            crate::contribution::FILE
        );
        return Exit::General.into();
    };

    let path = PathBuf::from(raw);
    if !path.is_dir() {
        eprintln!(
            "`{raw}` is not a directory. `resolute install` takes the path to a package, \
             which is a directory holding {}.",
            crate::contribution::FILE
        );
        return Exit::NotFound.into();
    }

    let header = match crate::skills::install::describe_local(&path) {
        Ok(header) => header,
        Err(message) => {
            eprintln!("{message}");
            return Exit::General.into();
        }
    };
    if let Some(wanted) = filter
        && header.kind != wanted
    {
        eprintln!(
            "`{raw}` is {} and this asked for {}. Nothing installed.",
            header.kind.with_article(),
            wanted.with_article()
        );
        return Exit::General.into();
    }

    perform_install(
        &Layout::at(home),
        header.kind,
        &path,
        args.contains(&"--allow-unverified"),
    )
}

pub fn perform_install(
    layout: &Layout,
    kind: Kind,
    from: &Path,
    allow_unverified: bool,
) -> std::process::ExitCode {
    perform_install_into(layout, kind, from, allow_unverified, None)
}

pub fn perform_install_into(
    layout: &Layout,
    kind: Kind,
    from: &Path,
    allow_unverified: bool,
    into: Option<PathBuf>,
) -> std::process::ExitCode {
    #[cfg(test)]
    { perform_install_into_observed(layout, kind, from, allow_unverified, into, &|_| {}) }
    #[cfg(not(test))]
    { perform_install_into_observed(layout, kind, from, allow_unverified, into) }
}

fn perform_install_into_observed(layout: &Layout, kind: Kind, from: &Path, allow_unverified: bool, into: Option<PathBuf>, #[cfg(test)] before_status: &dyn Fn(&Path)) -> std::process::ExitCode {
    use crate::cli::Exit;

    let Some(dir) = into.or_else(|| install_dir(layout, kind)) else {
        eprintln!("A {kind} is not installed on its own - it arrives inside a plugin.");
        return Exit::General.into();
    };

    if kind == Kind::Plugin {
        let Some(given) = from.to_str() else {
            eprintln!(
                "`{}` is not a path `resolute plugins install` can be given. Nothing installed.",
                from.display()
            );
            return Exit::General.into();
        };
        return crate::cli::plugins_cmd::run(&["install", given], layout.root().to_path_buf());
    }
    if let Err(message) = crate::skills::install::describe_local(from) {
        eprintln!("{message}");
        return Exit::General.into();
    }

    let (first_party_key, community) = crate::skills::install::key_ring(layout);

    let fetched = crate::skills::install::read_local(from, first_party_key.as_deref(), &community);
    let package = match fetched {
        Ok(package) => package,
        Err(message) => {
            eprintln!("error: {message}");
            return Exit::General.into();
        }
    };

    if !crate::skills::signing::may_install(package.trust, allow_unverified) {
        eprintln!(
            "{}",
            crate::skills::signing::unverified_warning(&package.name)
        );
        eprintln!(
            "Not installed. Re-run with --allow-unverified to install it anyway, or add the \
             publisher's key with `resolute keys add <name> <public-key-path>`."
        );
        return Exit::General.into();
    }

    let declaration_bytes = package
        .files
        .iter()
        .find(|(path, _)| path == crate::contribution::FILE)
        .map(|(_, bytes)| bytes.as_slice());
    let declaration_source = declaration_bytes
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        .unwrap_or_default();
    match reach_the_package_declares(declaration_bytes) {
        Ok(declared) => {
            if let Some(notice) = crate::contribution::declaration_notice(
                kind,
                &package.name,
                crate::contribution::Provenance::of(
                    Some(package.trust),
                    crate::contribution::Came::OperatorsDisk,
                ),
                &declared,
            ) {
                println!("{notice}");
            }
        }
        Err(why) => println!(
            "{} `{}`\n\nIts {} {why}, so what it declares about what it reaches is not \
             known. Nothing here is a statement that it reaches nothing.",
            kind.label(),
            package.name,
            crate::contribution::FILE
        ),
    }

    if crate::contribution::shipped_with_this_build(kind, &package.name) {
        println!(
            "Resolute ships a {kind} called `{}`. Installing this one puts it in force in \
             place of the one that ships, for as long as it is installed. \
             `resolute {} {}` puts the shipped one back.",
            package.name,
            crate::contribution::removal_command(kind),
            package.name
        );
    }

    if package.trust == crate::skills::Trust::Unverified {
        println!(
            "{}",
            crate::skills::signing::unverified_warning(&package.name)
        );
        println!("Type the {kind} name to confirm: ");
        let mut typed = String::new();
        if std::io::stdin().read_line(&mut typed).is_err()
            || !crate::skills::signing::confirmation_accepted(&package.name, &typed)
        {
            eprintln!(
                "Not confirmed. Nothing was installed. To install it, run the same command again and type the {kind} name `{}` when it asks. {}",
                package.name,
                crate::contribution::WHERE_THE_MANUAL_SAYS_HOW_TO_GO_ON
            );
            return Exit::General.into();
        }
    }

    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let config = crate::config::load_for_cwd(&cwd).ok();
    match crate::cli::bundle_cmd::plan(layout, config.as_ref(), &declaration_source) {
        crate::cli::bundle_cmd::Plan::Proceed => {}
        crate::cli::bundle_cmd::Plan::Announce(listing) => print!("{listing}"),
        crate::cli::bundle_cmd::Plan::Refuse(why) => {
            eprintln!("{why}");
            return Exit::General.into();
        }
        crate::cli::bundle_cmd::Plan::Confirm(listing) => {
            print!("{listing}");
            println!("Install `{}` with these companions? Type y to go on: ", package.name);
            let mut typed = String::new();
            let agreed = std::io::stdin().read_line(&mut typed).is_ok()
                && matches!(typed.trim().to_ascii_lowercase().as_str(), "y" | "yes");
            if !agreed {
                eprintln!(
                    "Not confirmed. Nothing was installed. To install it with these companions, run the same command again and type y when it asks. {}",
                    crate::contribution::WHERE_THE_MANUAL_SAYS_HOW_TO_GO_ON
                );
                return Exit::General.into();
            }
        }
    }

    let mut ask = |question: &crate::contribution::approval::Ask| {
        use crate::contribution::approval::Ask;
        match question {
            Ask::Reapproval(stop) => {
                println!("{}", stop.render());
                println!("{}", stop.consequence());
            }
            Ask::Code(code) => {
                println!("{}", code.render());
                println!("{}", code.consequence());
            }
        }
        println!("{}", crate::sandbox::catastrophic::CONFIRM_INSTRUCTION);
        let mut typed = String::new();
        std::io::stdin().read_line(&mut typed).is_ok()
            && crate::sandbox::catastrophic::type_back_accepted(&typed)
    };

    let hold = || match kind {
        Kind::Agent => crate::cli::team_cmd::hold_agent_for_reinstall(layout, &package.name),
        _ => hold_package_for_reinstall(&dir, &package.name),
    };
    let written = crate::skills::install::write_package_holding(kind, &dir, &package, &mut ask, &hold);
    match written {
        Ok(at) => {
            if let Some(key) = &package.key { println!("Signature verified with signing key {key}."); }
            println!(
                "Installed {kind} {} {} [{}] to {}",
                package.name,
                package.version,
                package.trust.as_str(),
                at.display()
            );
            #[cfg(test)]
            before_status(&at);
            if kind == Kind::Skill
                && let Ok(text) = crate::storage::atomic::read_regular_text(at.join(crate::contribution::FILE))
                && let Ok(manifest) = crate::skills::manifest::load(&package.name, &text)
            {
                for line in crate::skills::triggers::status_lines(&manifest, package.trust) {
                    println!("  {line}");
                }
            }
            Exit::Success.into()
        }
        Err(message) => {
            eprintln!("error: {message}");
            Exit::General.into()
        }
    }
}

fn reach_the_package_declares(source: Option<&[u8]>) -> Result<crate::contribution::approval::Reach, String> {
    let Some(bytes) = source else {
        return Ok(crate::contribution::approval::Reach::default());
    };
    let text = std::str::from_utf8(bytes).map_err(|err| format!("is not UTF-8 text ({err})"))?;
    text.parse::<toml_edit::DocumentMut>()
        .map_err(|err| format!("is not valid TOML ({})", err.to_string().lines().next().unwrap_or_default()))?;
    Ok(crate::contribution::approval::Reach::from_manifest(text))
}

#[cfg(test)]
mod tests {
    const PACKAGE_SKILL: &[u8] = b"[skill]\nname=\"example\"\nversion=\"1.0.0\"\nsummary=\"Local work\"\nwhen_to_use=\"For local work\"\nlicense=\"AGPL-3.0\"\n";

    #[test]
    fn package_file_listing_refuses_a_pipe() {
        crate::storage::atomic::regular_file_tests::check_outcome(PACKAGE_SKILL, |fixture, fifo| {
            let layout = crate::storage::Layout::at(fixture.parent().unwrap().join("package-home"));
            let dir = layout.skills().join("example");
            std::fs::create_dir_all(&dir).unwrap();
            let target = dir.join(crate::contribution::FILE);
            std::fs::rename(fixture, &target).unwrap();
            let entry = super::dropped_in(&layout, &dir, super::Kind::Skill, "example");
            assert_eq!(entry.is_some(), !fifo);
            if let Some(entry) = entry { assert_eq!(entry.name, "example"); assert_eq!(entry.version.as_deref(), Some("1.0.0")); }
            std::fs::rename(&target, fixture).unwrap();
            std::fs::remove_dir_all(layout.root()).unwrap();
        });
    }

    #[test]
    fn package_file_declared_names_refuse_a_pipe() {
        crate::storage::atomic::regular_file_tests::check_outcome(PACKAGE_SKILL, |fixture, fifo| {
            let layout = crate::storage::Layout::at(fixture.parent().unwrap().join("declarations-home"));
            let dir = layout.skills().join("alias");
            std::fs::create_dir_all(&dir).unwrap();
            let target = dir.join(crate::contribution::FILE);
            std::fs::rename(fixture, &target).unwrap();
            let result = super::declaring(&layout, super::Kind::Skill, "example");
            if fifo {
                let why = result.unwrap_err();
                assert!(why.contains("not a regular file") && why.contains(&target.display().to_string()), "{why}");
            } else { assert_eq!(result.unwrap(), vec!["alias"]); }
            std::fs::rename(&target, fixture).unwrap();
            std::fs::remove_dir_all(layout.root()).unwrap();
        });
    }

    #[test]
    fn package_file_status_text_refuses_a_pipe() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"", |fixture, fifo| {
            use std::os::fd::AsRawFd;
            let root = fixture.parent().unwrap().join("install-home");
            let layout = crate::storage::Layout::at(root.join("home"));
            let source = root.join("source");
            std::fs::create_dir_all(&source).unwrap();
            let manifest = format!("[contribution]\ntype=\"skill\"\nname=\"example\"\nversion=\"1.0.0\"\nsummary=\"Local work\"\nlicense=\"AGPL-3.0\"\nrequires=\">=0.1\"\n{}\n[triggers]\npaths=[\"*.note\"]\n", std::str::from_utf8(PACKAGE_SKILL).unwrap());
            let instructions = b"Read local notes.\n";
            std::fs::write(source.join("instructions.md"), instructions).unwrap();
            let manifest = format!("{manifest}\n[[files]]\npath=\"instructions.md\"\nsha256=\"{}\"\n", crate::events::log::sha256_hex(instructions));
            std::fs::write(source.join(crate::contribution::FILE), manifest).unwrap();
            let input = root.join("confirmation");
            std::fs::write(&input, "example\n").unwrap();
            let input = std::fs::File::open(input).unwrap();
            // SAFETY: input owns a valid descriptor; this watchdog child runs only this test.
            assert_eq!(unsafe { libc::dup2(input.as_raw_fd(), libc::STDIN_FILENO) }, libc::STDIN_FILENO);
            let output_at = root.join("status-output");
            let output = std::fs::File::create(&output_at).unwrap();
            // SAFETY: output owns a valid descriptor; only this watchdog child changes its stdout.
            assert_eq!(unsafe { libc::dup2(output.as_raw_fd(), libc::STDOUT_FILENO) }, libc::STDOUT_FILENO);
            let reached = std::cell::Cell::new(false);
            let result = super::perform_install_into_observed(&layout, super::Kind::Skill, &source, true, None, &|at| {
                reached.set(true);
                if fifo { std::fs::rename(fixture, at.join(crate::contribution::FILE)).unwrap(); }
            });
            assert!(reached.get(), "the installation never reached its status read");
            assert_eq!(result, std::process::ExitCode::SUCCESS);
            if fifo { std::fs::rename(layout.skills().join("example").join(crate::contribution::FILE), fixture).unwrap(); }
            std::io::Write::flush(&mut std::io::stdout()).unwrap();
            let output = std::fs::read_to_string(output_at).unwrap();
            assert_eq!(output.contains("triggers: *.note"), !fifo, "{output}");
            std::fs::remove_dir_all(root).unwrap();
        });
    }

    #[test]
    fn a_listing_says_which_directory_it_could_not_read_through_and_what_that_means() {
        let root = crate::storage::scratch::root().join(format!("contribution-entry-words-{}-{:?}", std::process::id(), std::thread::current().id()));
        let layout = crate::storage::Layout::at(&root);
        std::fs::create_dir_all(layout.skills()).unwrap();
        let skills = layout.skills().display().to_string();
        let (listed, as_json, searched) = crate::storage::listing::with_entry_error(&layout.skills(), || (super::list(&[], root.clone()).unwrap(), super::list_json(&[], root.clone()).unwrap(), super::search(&["absent-name"], root.clone()).unwrap()));
        std::fs::remove_dir_all(root).unwrap();
        for (road, listing) in [("list", &listed), ("list --json", &as_json), ("search", &searched)] {
            let said = listing.unread.clone().unwrap_or_default();
            assert!(said.contains(&format!("A directory entry in {skills} could not be read")) && said.contains("so the remaining installed names are not known"), "{road}: {said}");
        }
    }

    #[test]
    fn a_directory_entry_failure_is_named_by_list_and_search() {
        let root = crate::storage::scratch::root().join(format!("contribution-entry-error-{}-{:?}", std::process::id(), std::thread::current().id()));
        let layout = crate::storage::Layout::at(&root);
        std::fs::create_dir_all(layout.skills()).unwrap();
        let (listed, searched) = crate::storage::listing::with_entry_error(&layout.skills(), || (super::list(&[], root.clone()).unwrap(), super::search(&["absent-name"], root.clone()).unwrap()));
        std::fs::remove_dir_all(root).unwrap();
        assert!(listed.unread.is_some(), "list silently omitted a failed directory entry: {}", listed.text);
        assert!(searched.unread.is_some(), "search silently omitted a failed directory entry: {}", searched.text);
    }

    #[test]
    fn a_directory_entry_failure_does_not_mean_no_package_declares_a_name() {
        let root = crate::storage::scratch::root().join(format!("declaration-entry-error-{}-{:?}", std::process::id(), std::thread::current().id()));
        let layout = crate::storage::Layout::at(&root);
        std::fs::create_dir_all(layout.skills()).unwrap();
        let result = crate::storage::listing::with_entry_error(&layout.skills(), || super::declaring(&layout, crate::contribution::Kind::Skill, "example"));
        std::fs::remove_dir_all(root).unwrap();
        assert!(result.is_err(), "a failed directory entry was reported as no declaration: {result:?}");
    }

    #[test]
    fn a_listing_names_an_approval_record_it_could_not_read() {
        let dir = crate::storage::scratch::root().join(format!("approval-unread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(declared_reach(&dir), "", "the control failed: no record is no reach");
        std::fs::write(dir.join(crate::contribution::approval::FILE), "this is [not an approval").unwrap();
        let shown = declared_reach(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(shown.contains("could not be read"), "an approval record that could not be read was listed as no reach at all: {shown:?}");
    }

    #[test]
    fn a_package_declaration_that_does_not_parse_is_not_read_as_declaring_nothing() {
        let declared = reach_the_package_declares(Some(b"[permissions]\nnetwork = [\"api.example.com\"]\n")).expect("the control failed");
        assert!(!declared.is_empty(), "the control failed: a readable declaration read as empty");
        assert!(reach_the_package_declares(None).is_ok_and(|reach| reach.is_empty()), "the control failed: no manifest is no declaration");
        for broken in [&b"[permissions\nnetwork = 1\n"[..], &b"\xff\xfe[permissions]"[..]] {
            let answered = reach_the_package_declares(Some(broken));
            assert!(answered.is_err(), "a declaration that cannot be read as TOML was read as declaring nothing: {:?}", String::from_utf8_lossy(broken));
        }
    }

    use super::*;

    fn home(tag: &str) -> PathBuf {
        let path = crate::storage::scratch::root().join(format!("contribcmd-{tag}"));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn install(home: &Path, kind: Kind, name: &str, requires: &str) {
        let layout = Layout::at(home.to_path_buf());
        let dir = install_dir(&layout, kind).unwrap().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(crate::contribution::FILE),
            format!(
                "[contribution]\ntype = \"{kind}\"\nname = \"{name}\"\nversion = \"1.0.0\"\n\
                 summary = \"A test {kind}.\"\nlicense = \"AGPL-3.0-only\"\n\
                 requires = \"{requires}\"\n"
            ),
        )
        .unwrap();
    }

    #[test]
    fn a_search_that_finds_nothing_names_the_directory_for_the_type_it_searched() {
        let root = home("searchwhere");
        let layout = Layout::at(root.clone());
        let agents = search(&["--type", "agent", "nothing-like-this"], root.clone()).unwrap().text;
        let skills = search(&["--type", "skill", "nothing-like-this"], root.clone()).unwrap().text;
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            skills.contains(&layout.skills().display().to_string()),
            "the control failed: a skill search does not name the skills directory: {skills}"
        );
        assert!(
            agents.contains(&layout.agents().display().to_string())
                && !agents.contains(&layout.skills().display().to_string()),
            "an agent search that found nothing sends the operator to the skills directory: {agents}"
        );
    }

    #[test]
    fn list_shows_every_type_without_being_asked_which() {
        let h = home("listall");
        install(&h, Kind::Skill, "pdf-extract", ">=0.1");
        install(&h, Kind::Mode, "strict", ">=0.1");
        install(&h, Kind::Agent, "researcher", ">=0.1");
        let out = list(&[], h).unwrap();
        assert!(out.contains("pdf-extract"), "{out}");
        assert!(out.contains("strict"), "{out}");
        assert!(out.contains("researcher"), "{out}");
        assert!(out.contains("skill") && out.contains("mode") && out.contains("agent"));
    }

    #[test]
    fn the_type_filter_narrows_it() {
        let h = home("listfilter");
        install(&h, Kind::Skill, "pdf-extract", ">=0.1");
        install(&h, Kind::Mode, "strict", ">=0.1");
        let out = list(&["--type", "mode"], h).unwrap();
        assert!(out.contains("strict"), "{out}");
        assert!(!out.contains("pdf-extract"), "{out}");
    }

    #[test]
    fn an_empty_install_says_so_rather_than_printing_a_bare_header() {
        assert!(
            list(&["--type", "plugin"], home("listemptyplugin"))
                .unwrap()
                .contains("No plugins are installed")
        );
        let all = list(&[], home("listbuiltins")).unwrap();
        assert!(!all.contains("Nothing is installed"), "{all}");
        assert!(all.contains("deep-reasoning"), "{all}");
        assert!(all.contains("minuteman"), "{all}");
        assert!(all.contains("debug-flow"), "{all}");
    }

    #[test]
    fn the_listing_shows_the_tier_and_what_was_approved_for_every_type() {
        let h = home("listtier");
        install(&h, Kind::Skill, "pdf-extract", ">=0.1");
        install(&h, Kind::Plugin, "ledger", ">=0.1");
        crate::contribution::approval::Approval {
            kind: Kind::Skill,
            name: "pdf-extract".to_string(),
            version: "1.0.0".to_string(),
            trust: Some(crate::skills::Trust::Community),
            key: Some("RWQkey".to_string()),
            reach: crate::contribution::approval::Reach::new()
                .scope("network", "full")
                .allow("hooks", &["skill_loaded: docker --version".to_string()]),
            approved_at: "2026-08-11T00:00:00Z".to_string(),
        }
        .write(&Layout::at(h.clone()).skills().join("pdf-extract"))
        .unwrap();

        let out = list(&[], h).unwrap();
        assert!(out.contains("TIER"), "{out}");
        assert!(out.contains("unverified"), "{out}");
        assert!(out.contains("local"), "{out}");
        assert!(out.contains("network=full"), "{out}");
        assert!(out.contains("docker --version"), "{out}");
    }

    #[test]
    fn a_dropped_in_package_reads_the_tier_the_resolver_reports() {
        let h = home("droppedintier");
        let dir = Layout::at(h.clone()).skills().join("tidy");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(crate::contribution::FILE),
            "[skill]\nname = \"tidy\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\n\
             summary = \"Tidies the working tree.\"\n\
             when_to_use = \"When the tree needs tidying.\"\n\
             index_line = \"tidy: tidies the tree\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("SKILL.md"), "# tidy\n").unwrap();

        let layout = Layout::at(h.clone());
        let resolver = crate::skills::install::trust_resolver(&layout, None);
        assert_eq!(resolver("tidy"), crate::skills::Trust::Local);
        assert!(
            list(&[], h.clone()).unwrap().contains("local"),
            "a dropped-in package with nothing signed reads as local, which is what the \
             resolver answers for it"
        );

        std::fs::write(
            dir.join(crate::skills::install::TRUST_FILE),
            crate::skills::Trust::CoreVerified.as_str(),
        )
        .unwrap();
        let resolver = crate::skills::install::trust_resolver(&layout, None);
        assert_eq!(
            resolver("tidy"),
            crate::skills::Trust::Unverified,
            "a recorded tier no signature earns is not the tier"
        );
        let out = list(&[], h).unwrap();
        assert!(
            out.contains("unverified"),
            "the listing names a tier the resolver does not, so two surfaces disagree \
             about one package: {out}"
        );
        assert!(
            !out.contains("core-verified"),
            "the recorded tier was taken at its word: {out}"
        );
    }

    #[test]
    fn an_incompatible_contribution_is_flagged_in_the_listing() {
        let h = home("listincompat");
        let future = format!(">={}.0", crate::update::Version::current().major + 1);
        install(&h, Kind::Skill, "from-the-future", &future);
        let out = list(&[], h).unwrap();
        assert!(out.contains("from-the-future"), "{out}");
        assert!(out.contains(&future), "the range must be shown: {out}");
    }

    #[test]
    fn a_tool_cannot_be_asked_for_as_an_installed_type() {
        let err = list(&["--type", "tool"], home("listtool")).unwrap_err();
        assert!(err.contains("inside a plugin"), "{err}");
    }

    #[test]
    fn an_unknown_type_is_refused_by_name() {
        let err = list(&["--type", "workflow"], home("listbadtype")).unwrap_err();
        assert!(err.contains("workflow"), "{err}");
    }

    #[test]
    fn remove_deletes_the_directory_and_names_what_it_removed() {
        let h = home("removeone");
        install(&h, Kind::Mode, "strict", ">=0.1");
        let out = remove(&["strict"], h.clone()).unwrap();
        assert!(out.contains("Removed mode `strict`"), "{out}");
        assert!(!Layout::at(h).modes().join("strict").exists());
    }

    #[test]
    fn removing_a_name_installed_as_two_types_is_refused_rather_than_guessed() {
        let h = home("removeambig");
        install(&h, Kind::Skill, "audit", ">=0.1");
        install(&h, Kind::Mode, "audit", ">=0.1");
        let err = remove(&["audit"], h.clone()).unwrap_err();
        assert!(err.message.contains("--type"), "{err}");
        assert!(
            Layout::at(h.clone()).modes().join("audit").exists(),
            "nothing removed"
        );

        let out = remove(&["audit", "--type", "mode"], h.clone()).unwrap();
        assert!(out.contains("mode"), "{out}");
        assert!(
            Layout::at(h).skills().join("audit").exists(),
            "only the mode goes"
        );
    }

    #[test]
    fn removing_something_absent_says_so() {
        let err = remove(&["nothing-here"], home("removeabsent")).unwrap_err();
        assert!(err.message.contains("nothing-here"), "{err}");
    }

    #[test]
    fn a_package_that_cannot_be_read_is_not_taken_for_one_that_is_absent() {
        use std::os::unix::fs::PermissionsExt;
        let h = home("removeunread");
        install(&h, Kind::Mode, "strict", ">=0.1");
        let absent = remove(&["ghost"], h.clone()).unwrap_err();
        assert_eq!(absent.exit, crate::cli::Exit::NotFound, "{absent}");
        let file = Layout::at(h.clone())
            .modes()
            .join("strict")
            .join(crate::contribution::FILE);
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read_to_string(&file).is_ok();
        let unknown = remove(&["ghost"], h.clone()).unwrap_err();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!readable_anyway, "this account reads a 0000 file, so the case cannot be staged");
        assert_ne!(unknown.exit, crate::cli::Exit::NotFound, "{unknown}");
        assert!(unknown.message.contains("strict"), "{unknown}");
        assert!(unknown.message.contains("is not known"), "{unknown}");
    }

    #[test]
    fn doctor_names_a_missing_manifest_and_stays_quiet_on_a_clean_install() {
        let h = home("doctorproblem");
        let layout = Layout::at(h.clone());
        let dir = layout.modes().join("incomplete-mode");
        std::fs::create_dir_all(&dir).unwrap();
        let notices = problem_faults(&layout);
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(notices[0].contains("resolute.toml"), "{}", notices[0]);

        let clean = home("doctorclean");
        install(&clean, Kind::Mode, "new-mode", ">=0.1");
        assert!(problem_faults(&Layout::at(clean)).is_empty());
    }

    #[test]
    fn a_built_in_agents_message_queue_is_not_a_package_missing_its_manifest() {
        let h = home("doctorqueue");
        let layout = Layout::at(h.clone());
        let queued = layout.agents().join("minuteman");
        std::fs::create_dir_all(&queued).unwrap();
        std::fs::write(queued.join(crate::agents::bus::QUEUE_FILE), "{}\n").unwrap();
        std::fs::write(queued.join(crate::storage::lock::lock_name_of(crate::agents::bus::QUEUE_FILE)), "").unwrap();
        let notices = problem_faults(&layout);
        assert!(notices.is_empty(), "a folder holding only what Resolute keeps beside an agent was read as a broken package: {notices:?}");
        assert!(
            installed(&layout).iter().any(|entry| entry.kind == Kind::Agent && entry.name == "minuteman" && entry.problem.is_none()),
            "the built-in agent left the listing when its message queue was skipped"
        );

        let stray = layout.agents().join("stray");
        std::fs::create_dir_all(&stray).unwrap();
        std::fs::write(stray.join(crate::agents::bus::QUEUE_FILE), "{}\n").unwrap();
        std::fs::write(stray.join("prompt.md"), "hello\n").unwrap();
        let notices = problem_faults(&layout);
        assert_eq!(notices.len(), 1, "the control failed: a folder with a file Resolute does not keep was not named: {notices:?}");
        assert!(notices[0].contains("resolute.toml"), "{}", notices[0]);

        let lost = layout.agents().join("lost");
        std::fs::create_dir_all(&lost).unwrap();
        std::fs::write(lost.join(crate::skills::install::TRUST_FILE), "local\n").unwrap();
        let notices = problem_faults(&layout);
        assert_eq!(notices.len(), 2, "a package that lost its manifest but kept its trust record went silent: {notices:?}");
        assert!(notices.iter().any(|notice| notice.contains("lost")), "{notices:?}");
    }

    #[test]
    fn doctor_names_an_incompatible_contribution() {
        let h = home("doctorincompat");
        install(&h, Kind::Skill, "from-the-future", &format!(">={}.0", crate::update::Version::current().major + 1));
        let notices = incompatible_notices(&Layout::at(h));
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(notices[0].contains("Update Resolute"), "{}", notices[0]);
    }

    #[test]
    fn every_installable_type_has_somewhere_to_be_installed_to() {
        let layout = Layout::at(home("installdirs"));
        for kind in crate::contribution::ALL_KINDS {
            assert_eq!(
                install_dir(&layout, kind).is_some(),
                kind.installable(),
                "{kind}"
            );
        }
    }

    #[test]
    fn the_type_reads_correctly_in_the_middle_of_a_sentence() {
        assert_eq!(Kind::Agent.with_article(), "an agent");
        assert_eq!(Kind::Mode.with_article(), "a mode");
        assert_eq!(Kind::Skill.with_article(), "a skill");
    }

    #[test]
    fn a_search_says_nothing_about_registries() {
        let said = search(&[], home("searchcopy")).expect("a search is not an error");
        for trace in ["[[registry]]", "registry", "github.com", "example.com"] {
            assert!(
                !said.to_lowercase().contains(&trace.to_lowercase()),
                "`resolute search` mentions `{trace}`, and it must not: {said}"
            );
        }
    }

    #[test]
    fn search_rejects_a_type_that_is_not_installed_on_its_own() {
        assert!(
            search(&["--type", "tool"], home("searchtool"))
                .unwrap_err()
                .contains("inside a plugin")
        );
        assert!(
            type_filter(&["--type", "tool"])
                .unwrap_err()
                .contains("inside a plugin")
        );
    }
}
