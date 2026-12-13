use serde_json::{Map, Value};

use crate::sandbox::manifest::glob_match;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    pub class: String,
    pub glob: String,
}

impl Scope {
    pub fn new(class: impl Into<String>, glob: impl Into<String>) -> Scope {
        Scope {
            class: class.into(),
            glob: glob.into(),
        }
    }

    pub fn parse(raw: &str) -> Option<Scope> {
        let (class, glob) = raw.split_once(':')?;
        if class.is_empty() || glob.is_empty() {
            return None;
        }
        Some(Scope::new(class, glob))
    }

    pub fn as_str(&self) -> String {
        format!("{}:{}", self.class, self.glob)
    }

    pub fn covers(&self, class: &str, path: &str) -> bool {
        self.covers_when_the_place_is_known(class, path, true)
    }

    pub fn covers_when_the_place_is_known(&self, class: &str, path: &str, placed: bool) -> bool {
        if self.class != class {
            return false;
        }
        if matches!(class, "tool_action" | "bash_command" | "process_job") {
            return placed && self.glob == path;
        }
        if path.is_empty() {
            return placed && names_no_location(&self.glob);
        }
        glob_match(&self.glob, path)
    }
}

pub(crate) fn is_folder_scope(raw: &str) -> bool {
    Scope::parse(raw).is_some_and(|scope| {
        matches!(scope.class.as_str(), "evidence" | "write")
            && scope.glob.strip_suffix("/**").is_some_and(|root| std::path::Path::new(root).is_absolute() && !root.contains(['*', '?', '[', ']']))
    })
}

pub(crate) fn is_filesystem_scope(raw: &str) -> bool {
    Scope::parse(raw).is_some_and(|scope| filesystem_root(&scope).is_some())
}

pub(crate) fn pinned_scope(scope: &Scope, cwd: &std::path::Path) -> Scope {
    if matches!(scope.class.as_str(), "evidence" | "write") && !names_no_location(&scope.glob)
        && std::path::Path::new(&scope.glob).is_relative() && !scope.glob.contains("://") {
        let relative = scope.glob.strip_prefix("./").unwrap_or(&scope.glob);
        let root = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
        return Scope::new(&scope.class, root.join(relative).display().to_string());
    }
    scope.clone()
}

pub(crate) fn pre_granted_reads_at(globs: &[String], seq: u64, cwd: &std::path::Path) -> Vec<Grant> {
    pre_granted_reads(globs, seq).into_iter().map(|mut grant| {
        let scope = pinned_scope(&grant.scope, cwd);
        if scope != grant.scope {
            grant.root_identity = root_identity(&scope);
            grant.scope = scope;
        }
        grant
    }).collect()
}

pub fn pre_granted_reads(globs: &[String], seq: u64) -> Vec<Grant> {
    let mut out = Vec::new();
    for glob in globs {
        let glob = glob.trim();
        if glob.is_empty() {
            continue;
        }
        for tool in crate::tools::NATIVE {
            let Some(perms) = super::manifest::native(tool.name) else {
                continue;
            };
            if perms.filesystem.read.is_empty()
                || !perms.filesystem.write.is_empty()
                || tool.declared != crate::tools::Declared::Fixed(crate::tools::ToolClass::Evidence)
            {
                continue;
            }
            out.push(Grant::session(
                tool.name,
                Scope::new("evidence", glob),
                seq,
                "operator (--yes-fs-read)",
            ));
        }
    }
    out
}

fn filesystem_root(scope: &Scope) -> Option<std::path::PathBuf> {
    if !matches!(scope.class.as_str(), "evidence" | "write") { return None; }
    let spelling = scope.glob.strip_suffix("/**").unwrap_or(&scope.glob);
    let path = if let Some(rest) = spelling.strip_prefix("~/") {
        crate::sandbox::spawn::resolved_home_path(std::path::Path::new(&std::env::var_os("HOME").filter(|home| std::path::Path::new(home).is_absolute())?)).join(rest)
    } else { std::path::PathBuf::from(spelling) };
    if !path.is_absolute() || path.components().any(|part| part == std::path::Component::ParentDir) { return None; }
    let fixed = path.components().take_while(|part| !part.as_os_str().to_string_lossy().contains(['*', '?'])).collect::<std::path::PathBuf>();
    Some(fixed)
}

fn root_identity(scope: &Scope) -> Option<(std::path::PathBuf, String, u64)> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let mut root = filesystem_root(scope)?;
    if !root.is_dir() && !scope.glob.contains(['*', '?']) {
        root = root.parent()?.to_path_buf();
        while !root.exists() { root = root.parent()?.to_path_buf(); }
    }
    if root.canonicalize().ok()? != root { return None; }
    let opened = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC).open(&root).ok()?;
    let metadata = opened.metadata().ok()?;
    if !metadata.is_dir() { return None; }
    let filesystem = crate::storage::filesystem::of_file(&opened, metadata.dev());
    Some((root, filesystem, metadata.ino()))
}

fn materialized_root(grant: &Grant) -> Option<std::path::PathBuf> {
    if grant.filesystem_omission().is_some() { return None; }
    filesystem_root(&grant.scope)
}

pub(crate) fn filesystem_grant_notice_once<'a>(tool: &str, grants: impl Iterator<Item = &'a Grant>, told: &mut std::collections::BTreeSet<(String, String)>) -> Option<String> {
    if tool != "Bash" { return None; }
    let current = grants.filter(|grant| grant.tool == tool)
        .filter_map(|grant| grant.filesystem_omission().map(|why| (grant.scope.as_str(), why)))
        .collect::<Vec<_>>();
    told.retain(|said| current.contains(said));
    let omitted = current.into_iter()
        .filter(|omission| told.insert(omission.clone()))
        .map(|(scope, why)| format!("{scope}: {why}")).collect::<Vec<_>>();
    (!omitted.is_empty()).then(|| format!("Filesystem grants omitted for this call: {}", omitted.join(" ")))
}

pub fn paths_granted_to<'a>(
    tool: &str,
    grants: impl Iterator<Item = &'a Grant>,
) -> Vec<crate::sandbox::spawn::Mount> {
    use crate::sandbox::spawn::{Access, Mount};
    let mut out: Vec<Mount> = Vec::new();
    for grant in grants.filter(|grant| grant.tool == tool) {
        let access = match grant.scope.class.as_str() {
            "evidence" => Access::ReadOnly,
            "write" => Access::ReadWrite,
            _ => continue,
        };
        let Some(fixed) = materialized_root(grant) else { continue; };
        if fixed.parent().is_none()
            || !fixed.exists()
            || crate::sandbox::spawn::would_show_resolute_home(&fixed)
        {
            continue;
        }
        let Some(identity) = grant.root_identity.clone() else { continue; };
        let mut mounts = vec![Mount { approved_roots: vec![identity], source: fixed, access }];
        for permitted in &grant.restrictions {
            let narrower = paths_granted_to(tool, permitted.iter());
            let mut intersection = Vec::new();
            for held in &mounts {
                for next in &narrower {
                    let source = if held.source.starts_with(&next.source) { Some(&held.source) }
                        else if next.source.starts_with(&held.source) { Some(&next.source) }
                        else { None };
                    if let Some(source) = source {
                        let mount = Mount { approved_roots: held.approved_roots.iter().chain(&next.approved_roots).cloned().collect(),
                            source: source.clone(),
                            access: if held.access == Access::ReadOnly || next.access == Access::ReadOnly { Access::ReadOnly } else { Access::ReadWrite },
                        };
                        if !intersection.contains(&mount) { intersection.push(mount); }
                    }
                }
            }
            mounts = intersection;
        }
        for mount in mounts {
            match out.iter_mut().find(|held| held.source == mount.source) {
                Some(held) if mount.access == Access::ReadWrite => held.access = Access::ReadWrite,
                Some(_) => {}
                None => out.push(mount),
            }
        }
    }
    out
}

pub const ANY_TARGET: &str = "**";

pub fn names_no_location(glob: &str) -> bool {
    glob.strip_prefix("./").unwrap_or(glob) == ANY_TARGET
}

pub fn directory_scope_glob(path: &str) -> String {
    let (prefix, body) = match path.strip_prefix('/') {
        Some(rest) => ("/", rest),
        None => ("./", path.strip_prefix("./").unwrap_or(path)),
    };
    match body.rsplit_once('/') {
        Some((dir, _)) if !dir.is_empty() => format!("{prefix}{dir}/*"),
        _ => format!("{prefix}*"),
    }
}

pub(crate) fn session_scope_refusal(path: &str) -> Option<&'static str> {
    path.contains(['*', '?']).then_some("This path contains * or ?, which a session scope would treat as wildcards. The operator can allow this call once, or rename the path before granting a session scope.")
}

fn system_utility_location(path: &std::path::Path) -> bool {
    ["/bin", "/sbin", "/usr/bin", "/usr/sbin", "/usr/local/bin", "/usr/local/sbin"].iter().any(|root| path.starts_with(root))
}

fn executable_for_this_identity(path: &std::path::Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return false; };
    // SAFETY: path is a terminated pathname held for the duration of the access check.
    unsafe { libc::faccessat(libc::AT_FDCWD, path.as_ptr(), libc::X_OK, libc::AT_EACCESS) == 0 }
}

fn trusted_program(program: &str, path: &std::ffi::OsStr) -> bool {
    use std::os::unix::fs::MetadataExt;
    if matches!(program, "echo" | "printf" | "pwd" | "true" | "false" | "test") { return true; }
    let directories = if program == "git" { vec![std::path::PathBuf::from("/usr/bin")] } else { std::env::split_paths(path).collect() };
    for directory in directories {
        if !directory.is_absolute() { return false; }
        let candidate = directory.join(program);
        if !executable_for_this_identity(&candidate) { continue; }
        let metadata = match std::fs::metadata(&candidate) {
            Ok(metadata) => metadata,
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return false,
        };
        if !metadata.is_file() || metadata.mode() & 0o111 == 0 { continue; }
        let Ok(resolved) = candidate.canonicalize() else { return false; };
        if !system_utility_location(&candidate) { return false; }
        return candidate.ancestors().chain(resolved.ancestors()).all(|part| std::fs::metadata(part).is_ok_and(|metadata| metadata.uid() == 0 && metadata.mode() & 0o022 == 0));
    }
    false
}

fn scope_programs(command: &str, path: &std::ffi::OsStr) -> Option<Vec<String>> {
    let programs = super::catastrophic::literal_programs(command)?;
    if !trusted_program("bash", path) { return None; }
    programs.iter().all(|program| trusted_program(program, path)).then_some(programs)
}

#[cfg(test)]
thread_local! { static PROGRAM_PATH: std::cell::RefCell<Option<std::ffi::OsString>> = const { std::cell::RefCell::new(None) }; }

#[cfg(test)]
pub(crate) fn with_program_path<T>(path: &std::ffi::OsStr, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<std::ffi::OsString>);
    impl Drop for Restore {
        fn drop(&mut self) { PROGRAM_PATH.with(|held| *held.borrow_mut() = self.0.take()); }
    }
    let _restore = Restore(PROGRAM_PATH.with(|held| held.replace(Some(path.to_os_string()))));
    run()
}

fn launch_path() -> std::ffi::OsString {
    #[cfg(test)]
    if let Some(path) = PROGRAM_PATH.with(|held| held.borrow().clone()) { return path; }
    let mut command = std::process::Command::new("bash");
    if super::environment::give_a_tool_its_environment(&mut command, None).is_err() { return std::ffi::OsString::new(); }
    if crate::install::tools::environment(&mut command, false).is_err() { return std::ffi::OsString::new(); }
    command.get_envs().find_map(|(name, value)| (name == "PATH").then(|| value.map(std::ffi::OsStr::to_os_string))).flatten()
        .unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".into())
}

pub fn untrusted_program_execution(command: &str) -> bool {
    super::catastrophic::literal_programs(command).is_some() && scope_programs(command, &launch_path()).is_none()
}

pub fn bash_program_scope(command: &str) -> Option<Scope> {
    program_scope_on_path(command, &launch_path())
}

fn program_scope_on_path(command: &str, path: &std::ffi::OsStr) -> Option<Scope> {
    let programs = scope_programs(command, path)?;
    Some(Scope::new("bash_programs", programs.join(",")))
}

pub fn bash_program_stays_in_project(command: &str, cwd: &std::path::Path) -> bool {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let Some(arguments) = super::catastrophic::literal_arguments(command) else { return false; };
    let mut paths = super::classifier::literal_path_operands(command);
    paths.extend(super::classifier::literal_write_targets(command));
    for argument in arguments {
        let value = argument.split_once('=').map_or(argument.as_str(), |(_, value)| value);
        if value.contains("://") { continue; }
        if value.starts_with('-') {
            if value.contains('/') || value.contains('~') || value.contains("..") { return false; }
            continue;
        }
        if value.contains('/') || value.starts_with('~') || value == ".." || cwd.join(value).exists() {
            paths.push(value.to_string());
        }
    }
    paths.iter().all(|path| crate::tools::paths::normalize(path, cwd, home.as_deref()).is_ok())
}

pub fn bash_programs_covered(scope: &Scope, command: &str) -> bool {
    program_scope_covered_on_path(scope, command, &launch_path())
}

fn program_scope_covered_on_path(scope: &Scope, command: &str, path: &std::ffi::OsStr) -> bool {
    scope.class == "bash_programs" && scope_programs(command, path).is_some_and(|programs| programs.iter().all(|program| scope.glob.split(',').any(|held| held == program)))
}

pub fn bash_program_question(scope: &Scope) -> String {
    format!("Bash commands that run only {}", scope.glob.split(',').collect::<Vec<_>>().join(", "))
}

pub fn job_input_scope(session: &str, job: &str) -> Scope {
    Scope::new("process_job",serde_json::to_string(&(session,job)).expect("job identifiers serialize"))
}

pub fn job_input_question(scope: &Scope) -> String {
    let (_,job):(String,String)=serde_json::from_str(&scope.glob).unwrap_or_default();
    format!("Submit lines to this session's job {job}; each line is checked as shell text (catastrophic, target, credential and egress checks), not read in the language of the program that receives it; the sandbox holds what that program does")
}

pub fn test_command_scope(command: &str, project: &std::path::Path) -> Option<Scope> {
    if command.len()>65536 || command.chars().any(char::is_control) || command.contains([';', '|', '&', '$', '`', '\\', '<', '>', '(', ')', '{', '}', '\n', '\r', '*', '?', '[', ']']) { return None; }
    if !crate::taxonomy::allowlist::TEST_RUNNERS.iter().any(|runner|crate::taxonomy::allowlist::pattern_matches(runner,command)) || !bash_program_stays_in_project(command,project) || super::catastrophic::detect(command).is_some() { return None; }
    Some(Scope::new("bash_command",serde_json::to_string(&(command,project)).ok()?))
}

pub fn test_command_question(scope: &Scope) -> String {
    let (command,project):(String,String)=serde_json::from_str(&scope.glob).unwrap_or_default();
    format!("Exactly {command} in {project} for this session; runs project code")
}

pub fn session_action_scope(tool: &str, action: Option<&str>, project: &std::path::Path) -> Option<Scope> {
    let action=match (tool,action) {
        ("Git" | "Orchestrate" | "Project",Some(action))=>action,
        ("Snapshot",Some(action @ ("restore" | "undo")))=>action,
        ("SendMessage",_)=>"send",
        _=>return None,
    };
    Some(Scope::new("tool_action",serde_json::to_string(&(action,project)).ok()?))
}

pub fn session_action_question(tool: &str, scope: &Scope) -> String {
    let (action,project): (String,String)=serde_json::from_str(&scope.glob).unwrap_or_default();
    format!("{tool} {action} in {project} for this session")
}


pub fn derive_scope(class: &str, path: &str) -> Option<Scope> {
    if path.is_empty() || session_scope_refusal(path).is_some() {
        return None;
    }
    Some(Scope::new(class, path.to_string()))
}

pub fn folder_scope(class: &str, manifest_globs: &[String], path: &str) -> Option<Scope> {
    derive_scope(class, path)?;
    let glob = directory_scope_glob(path);
    let held_by_the_manifest = manifest_globs.iter().any(|g| g.contains("**") && glob_match(g, path));
    (held_by_the_manifest && glob != path).then(|| Scope::new(class, glob))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Duration {
    Once,
    Session,
    Standing,
}

impl Duration {
    pub fn decision(self) -> &'static str {
        match self {
            Duration::Once => "granted",
            Duration::Session => "granted_session",
            Duration::Standing => "granted_always",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub tool: String,
    pub scope: Scope,
    pub duration: Duration,
    pub granted_at_seq: Option<u64>,
    pub granted_by: Option<String>,
    pub restrictions: Vec<Vec<Grant>>,
    pub root_identity: Option<(std::path::PathBuf, String, u64)>,
}

impl Grant {
    pub fn session(
        tool: impl Into<String>,
        scope: Scope,
        seq: u64,
        by: impl Into<String>,
    ) -> Grant {
        Grant {
            tool: tool.into(),
            root_identity: root_identity(&scope),
            scope,
            duration: Duration::Session,
            granted_at_seq: Some(seq),
            granted_by: Some(by.into()),
            restrictions: Vec::new(),
        }
    }

    pub fn standing(tool: impl Into<String>, scope: Scope) -> Grant {
        let identity = root_identity(&scope);
        Self::standing_pinned(tool, scope, identity)
    }

    fn standing_pinned(tool: impl Into<String>, scope: Scope, identity: Option<(std::path::PathBuf, String, u64)>) -> Grant {
        Grant {
            tool: tool.into(),
            root_identity: identity,
            scope,
            duration: Duration::Standing,
            granted_at_seq: None,
            granted_by: None,
            restrictions: Vec::new(),
        }
    }

    fn filesystem_refusal(&self) -> Option<String> {
        self.filesystem_refusal_in(None)
    }

    pub(crate) fn filesystem_refusal_in(&self, project: Option<&std::path::Path>) -> Option<String> {
        let root = match filesystem_root(&self.scope) {
            Some(root) => root,
            None if matches!(self.scope.class.as_str(), "evidence" | "write") && !names_no_location(&self.scope.glob) => {
                return Some(format!("Permission `{}` has no approved canonical folder identity. The operator must approve its file or folder at its current canonical location.", self.scope.as_str()));
            }
            None => return None,
        };
        if self.root_identity.is_none() || self.root_identity != root_identity(&self.scope) {
            let cause = match root.canonicalize() {
                Err(why) => format!("the approved directory cannot be resolved: {why}"),
                Ok(resolved) if resolved != root => "the approved directory resolves through a link".to_string(),
                Ok(_) if self.root_identity.is_none() => "no approved folder identity was saved for this scope".to_string(),
                Ok(_) => "Replaced directory identity: its path, filesystem id or inode no longer matches the approval".to_string(),
            };
            return Some(format!("Approved folder `{}`: {cause}. The operator must approve the current safe directory again.", root.display()));
        }
        if let Some(project) = project.and_then(|project| project.canonicalize().ok()).filter(|project| root.starts_with(project)) {
            let refusal = super::protected::protected_place_in_a_project(&root);
            if refusal.is_some() && !crate::tools::call::path_args(&self.tool).is_empty()
                && !self.scope.glob.ends_with("/**") && !self.scope.glob.contains(['*', '?'])
                && super::protected::project_credential_file(&root, &project) { None }
            else { refusal }
        } else { super::protected::grant_refusal(&root) }
    }

    pub(crate) fn filesystem_omission(&self) -> Option<String> {
        if let Some(why) = self.filesystem_refusal() { return Some(why); }
        let path = filesystem_root(&self.scope)?;
        let omitted = |why: &str| format!("Path `{}`: {why}. The operator must choose an exact existing file or approve an explicit /** folder scope again.", path.display());
        match path.canonicalize() {
            Ok(resolved) if resolved == path => {},
            Ok(_) => return Some(omitted("the path resolves through a link")),
            Err(why) => return Some(omitted(&format!("the path cannot be resolved: {why}"))),
        }
        let spelling = self.scope.glob.strip_suffix("/**").unwrap_or(&self.scope.glob);
        if spelling.contains(['*', '?']) { return Some(omitted("a narrow pattern cannot be mounted without widening its permission")); }
        let metadata = match std::fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(why) => return Some(omitted(&format!("the path cannot be inspected: {why}"))),
        };
        if self.scope.glob.ends_with("/**") && !metadata.is_dir() { return Some(omitted("the folder scope no longer names a directory")); }
        if !self.scope.glob.ends_with("/**") && !metadata.is_file() { return Some(omitted("the exact file scope does not name a regular file")); }
        None
    }

    pub(crate) fn filesystem_is_current(&self) -> bool {
        self.filesystem_refusal().is_none()
    }

    pub(crate) fn folder_identity_is_current(&self) -> bool {
        self.root_identity.is_some() && self.root_identity == root_identity(&self.scope)
    }

    pub(crate) fn filesystem_is_current_in(&self, project: &std::path::Path) -> bool {
        self.filesystem_refusal_in(Some(project)).is_none()
    }

    pub(crate) fn covers_a_known_place_in(&self, tool: &str, class: &str, path: &str, placed: bool, project: &std::path::Path) -> bool {
        self.filesystem_is_current_in(project) && self.tool == tool && self.scope.covers_when_the_place_is_known(class, path, placed)
            && self.restrictions.iter().all(|grants| grants.iter().any(|grant| grant.covers_a_known_place_in(tool, class, path, placed, project)))
    }

    pub fn covers(&self, tool: &str, class: &str, path: &str) -> bool {
        self.covers_a_known_place(tool, class, path, true)
    }

    pub fn covers_a_known_place(
        &self,
        tool: &str,
        class: &str,
        path: &str,
        placed: bool,
    ) -> bool {
        self.filesystem_is_current() && self.tool == tool && self.scope.covers_when_the_place_is_known(class, path, placed)
            && self.restrictions.iter().all(|grants| grants.iter().any(|grant| grant.covers_a_known_place(tool, class, path, placed)))
    }

    pub fn to_json(&self) -> Map<String, Value> {
        let mut out = Map::new();
        out.insert("tool".into(), Value::from(self.tool.clone()));
        out.insert("scope".into(), Value::from(self.scope.as_str()));
        if !self.restrictions.is_empty() {
            let restrictions = self.restrictions.iter().map(|grants| {
                Value::Array(grants.iter().map(|grant| Value::Object(grant.to_json())).collect())
            }).collect();
            out.insert("restrictions".into(), Value::Array(restrictions));
        }
        if let Some((root, filesystem, inode)) = &self.root_identity {
            out.insert("folder_root".into(), Value::from(root.display().to_string()));
            out.insert("folder_filesystem".into(), Value::from(filesystem.clone()));
            out.insert("folder_inode".into(), Value::from(inode.to_string()));
        }
        if let Some(seq) = self.granted_at_seq {
            out.insert("granted_at_seq".into(), Value::from(seq));
        }
        if let Some(by) = &self.granted_by {
            out.insert("granted_by".into(), Value::from(by.clone()));
        }
        out
    }

    pub fn from_json(value: &Value, duration: Duration) -> Option<Grant> {
        let obj = value.as_object()?;
        Some(Grant {
            tool: obj.get("tool")?.as_str()?.to_string(),
            root_identity: (|| Some((
                std::path::PathBuf::from(obj.get("folder_root")?.as_str()?),
                obj.get("folder_filesystem")?.as_str()?.to_string(),
                obj.get("folder_inode")?.as_str()?.parse().ok()?,
            )))(),
            scope: Scope::parse(obj.get("scope")?.as_str()?)?,
            duration,
            restrictions: match obj.get("restrictions") {
                None => Vec::new(),
                Some(groups) => groups.as_array()?.iter().map(|group| {
                    group.as_array()?.iter().map(|grant| Self::from_json(grant, duration)).collect::<Option<Vec<_>>>()
                }).collect::<Option<Vec<_>>>()?,
            },
            granted_at_seq: obj.get("granted_at_seq").and_then(Value::as_u64),
            granted_by: obj
                .get("granted_by")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }
}

pub fn narrow_standing(held: &mut Vec<Grant>, fresh: &[Grant]) {
    held.retain_mut(|grant| {
        let narrowed: Vec<Grant> = fresh.iter().filter(|next| next.tool == grant.tool && next.scope.class == grant.scope.class).cloned().collect();
        if narrowed.is_empty() { return false; }
        if !narrowed.iter().any(|next| next.scope == grant.scope && next.root_identity == grant.root_identity && next.restrictions.is_empty())
            && !grant.restrictions.contains(&narrowed) {
            grant.restrictions.push(narrowed);
        }
        true
    });
}

pub fn unreadable_rows(config: &crate::config::Config) -> Vec<String> {
    use crate::config::value::Node;

    let Some(entry) = config.get("grants") else {
        return Vec::new();
    };
    let Node::Array(items) = &entry.node else {
        return vec![String::from(
            "`grants` is not a list of `[[grants]]` rows, so no standing grant in it \
             is in force.",
        )];
    };
    items
        .iter()
        .enumerate()
        .filter_map(|(at, item)| {
            let row = at + 1;
            let Node::Table(fields) = item else {
                return Some(format!("`[[grants]]` row {row} is not a table."));
            };
            let string = |key: &str| fields.get(key).and_then(|e| e.node.as_str());
            let Some(tool) = string("tool") else {
                return Some(format!("`[[grants]]` row {row} names no `tool`."));
            };
            let Some(scope) = string("scope") else {
                return Some(format!(
                    "`[[grants]]` row {row} for `{tool}` names no `scope`."
                ));
            };
            if Scope::parse(scope).is_none() {
                return Some(format!(
                    "`[[grants]]` row {row} for `{tool}` has a `scope` of `{scope}`, \
                     which is not a class and a pattern separated by a colon."
                ));
            }
            if tool.starts_with("mcp__") {
                let parsed = Scope::parse(scope).unwrap();
                let Some(class) = crate::events::ActionClass::parse(&parsed.class) else {
                    return Some(format!("`[[grants]]` row {row} for `{tool}` has scope `{scope}`; `{}` is not a known action class. Use the tool's declared class: evidence, verification, write or neutral.", parsed.class));
                };
                if !matches!(class, crate::events::ActionClass::Evidence | crate::events::ActionClass::Verification) && !names_no_location(&parsed.glob) {
                    return Some(format!("`[[grants]]` row {row} for `{tool}` has scope `{scope}`; an MCP call names no path, so use `{}:**` to cover it.", class.as_str()));
                }
            }
            let a_tool_here = crate::tools::exec::IMPLEMENTED.contains(&tool)
                || tool.starts_with("mcp__")
                || tool.starts_with(crate::skills::invoke::TOOL_PREFIX);
            if a_tool_here {
                return None;
            }
            Some(match crate::tools::exec::IMPLEMENTED.iter().find(|known| known.eq_ignore_ascii_case(tool)) {
                Some(spelled) => format!(
                    "`[[grants]]` row {row} names `{tool}`, and a grant matches a tool by its exact \
                     name, so it grants nothing. Write `tool = \"{spelled}\"`."
                ),
                None => format!(
                    "`[[grants]]` row {row} names `{tool}`, which is not a tool this build has, \
                     so it grants nothing."
                ),
            })
        })
        .collect()
}

pub fn standing_from_layered(config: &crate::config::Config) -> Vec<Grant> {
    use crate::config::value::Node;

    let Some(entry) = config.get("grants") else {
        return Vec::new();
    };
    let Node::Array(items) = &entry.node else {
        return Vec::new();
    };

    items
        .iter()
        .filter_map(|item| {
            let Node::Table(fields) = item else {
                return None;
            };
            let string = |key: &str| fields.get(key).and_then(|e| e.node.as_str());
            let tool = string("tool")?;
            let scope = Scope::parse(string("scope")?)?;
            let identity = (|| Some((
                std::path::PathBuf::from(string("folder_root")?),
                string("folder_filesystem")?.to_string(),
                string("folder_inode")?.parse().ok()?,
            )))();
            Some(Grant::standing_pinned(tool, scope, identity))
        })
        .collect()
}

pub fn standing_from_config(doc: &toml_edit::DocumentMut) -> Vec<Grant> {
    let Some(array) = doc.get("grants").and_then(|g| g.as_array_of_tables()) else {
        return Vec::new();
    };
    array
        .iter()
        .filter_map(|table| {
            let tool = table.get("tool")?.as_str()?;
            let scope = Scope::parse(table.get("scope")?.as_str()?)?;
            let string = |key: &str| table.get(key).and_then(toml_edit::Item::as_str);
            let identity = (|| Some((
                std::path::PathBuf::from(string("folder_root")?),
                string("folder_filesystem")?.to_string(),
                string("folder_inode")?.parse().ok()?,
            )))();
            Some(Grant::standing_pinned(tool, scope, identity))
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    AllowedByStanding {
        notice: String,
        covered_by: String,
        granted_by: Option<String>,
    },
    AllowedBySession {
        covered_by: String,
        granted_by: Option<String>,
    },
    Prompt { scope: Option<Scope>, folder: Option<Scope> },
}

pub fn check_session_scope(tool: &str, scope: Scope, session: &[Grant]) -> Decision {
    match session.iter().find(|grant|grant.covers(tool,&scope.class,&scope.glob)) {
        Some(grant)=>Decision::AllowedBySession { covered_by:grant.scope.as_str(),granted_by:grant.granted_by.clone() },
        None=>Decision::Prompt { scope:Some(scope),folder:None },
    }
}

pub fn check(
    tool: &str,
    class: &str,
    path: &str,
    standing: &[Grant],
    session: &[Grant],
    manifest_globs: &[String],
) -> Decision {
    check_a_known_place(tool, class, path, standing, session, manifest_globs, true)
}

#[allow(clippy::too_many_arguments)]
pub fn check_a_known_place(
    tool: &str,
    class: &str,
    path: &str,
    standing: &[Grant],
    session: &[Grant],
    manifest_globs: &[String],
    placed: bool,
) -> Decision {
    if let Some(held) = standing
        .iter()
        .find(|g| g.covers_a_known_place(tool, class, path, placed))
    {
        return Decision::AllowedByStanding {
            notice: standing_match_notice(tool, path),
            covered_by: held.scope.as_str().to_string(),
            granted_by: held.granted_by.clone(),
        };
    }
    if let Some(held) = session
        .iter()
        .find(|g| g.covers_a_known_place(tool, class, path, placed))
    {
        return Decision::AllowedBySession {
            covered_by: held.scope.as_str().to_string(),
            granted_by: held.granted_by.clone(),
        };
    }
    if let Some(held) = standing.iter().find(|grant| grant.tool == tool
        && is_filesystem_scope(&grant.scope.as_str())
        && grant.scope.covers_when_the_place_is_known(class, path, placed)
        && Grant::session(tool, grant.scope.clone(), 0, "operator").filesystem_is_current()
        && grant.restrictions.iter().all(|grants| grants.iter().any(|grant| grant.scope.covers_when_the_place_is_known(class, path, placed)))) {
        return Decision::Prompt { scope: Some(held.scope.clone()), folder: None };
    }
    Decision::Prompt {
        scope: derive_scope(class, path),
        folder: folder_scope(class, manifest_globs, path).filter(|_| tool != "Bash" || !path.starts_with('/')),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn check_a_known_place_at(
    tool: &str,
    class: &str,
    path: &str,
    standing: &[Grant],
    session: &[Grant],
    manifest_globs: &[String],
    placed: bool,
    cwd: &std::path::Path,
) -> Decision {
    let absolute = (!path.is_empty() && matches!(class, "evidence" | "write") && std::path::Path::new(path).is_relative())
        .then(|| cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf()).join(path.strip_prefix("./").unwrap_or(path)).display().to_string());
    let covers = |grant: &Grant| grant.covers_a_known_place_in(tool, class, path, placed, cwd)
        || absolute.as_ref().is_some_and(|absolute| grant.covers_a_known_place_in(tool, class, absolute, placed, cwd));
    if let Some(held) = standing.iter().find(|grant| covers(grant)) {
        return Decision::AllowedByStanding { notice: standing_match_notice(tool, path), covered_by: held.scope.as_str(), granted_by: held.granted_by.clone() };
    }
    if let Some(held) = session.iter().find(|grant| covers(grant)) {
        return Decision::AllowedBySession { covered_by: held.scope.as_str(), granted_by: held.granted_by.clone() };
    }
    let decision = check_a_known_place(tool, class, path, standing, session, manifest_globs, placed);
    if let Some(absolute) = &absolute {
        let absolute_decision = check_a_known_place(tool, class, absolute, standing, session, manifest_globs, placed);
        if !matches!(absolute_decision, Decision::Prompt { .. }) { return absolute_decision; }
    }
    if let Some(held) = standing.iter().find(|grant| grant.tool == tool
        && matches!(grant.scope.class.as_str(), "evidence" | "write") && !names_no_location(&grant.scope.glob)
        && (grant.scope.covers_when_the_place_is_known(class, path, placed)
            || absolute.as_ref().is_some_and(|absolute| grant.scope.covers_when_the_place_is_known(class, absolute, placed)))
        && grant.restrictions.iter().all(|grants| grants.iter().any(|grant| grant.scope.covers_when_the_place_is_known(class, path, placed)
            || absolute.as_ref().is_some_and(|absolute| grant.scope.covers_when_the_place_is_known(class, absolute, placed))))) {
        let scope = pinned_scope(&held.scope, cwd);
        if is_filesystem_scope(&scope.as_str()) && Grant::session(tool, scope.clone(), 0, "operator").filesystem_is_current_in(cwd) {
            return Decision::Prompt { scope: Some(scope), folder: None };
        }
    }
    decision
}

pub fn standing_match_notice(tool: &str, path: &str) -> String {
    format!("Standing grant matched for {tool} to {path}. No prompt.")
}

pub const PERMISSION_DENIED_ERROR: &str = "permission_denied";

pub const DENIED_TO_THE_AGENT: &str = "The operator denied this call. This was a person's decision, not a fault to retry. Do not reach the same result by another tool, command or form. Ask them what they would prefer, or continue with other work. The manual explains the repair under \"When a permission decision stops a call\".";

pub const PERMISSION_UNANSWERED_ERROR: &str = "permission_unanswered";

pub const UNATTENDED_PERMISSION_UNANSWERED: &str = "unattended_permission_unanswered";

pub const UNANSWERED_TO_THE_AGENT: &str = "This call was put to the operator and nobody answered it: the question was \
     withdrawn, or there was no one at the terminal to take it. Nobody refused it \
     and nobody allowed it, so the call did not run. Treat it as unfinished rather \
     than as a decision. The manual explains the repair under \"When a permission decision stops a call\".";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Once,
    Deny,
    Session,
}

impl Answer {
    pub fn parse(raw: &str) -> Answer {
        match raw.trim().to_lowercase().as_str() {
            "y" => Answer::Once,
            "s" => Answer::Session,
            _ => Answer::Deny,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub tool: String,
    pub action: String,
    pub class: String,
    pub path: String,
}

pub fn may_batch(pending: &[Pending], scope: &Scope) -> bool {
    if pending.len() < 2 {
        return false;
    }
    let first = &pending[0];
    if first.class != "evidence" {
        return false;
    }
    pending
        .iter()
        .all(|p| p.class == first.class && p.tool == first.tool && scope.covers(&p.class, &p.path))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanaryGrant {
    pub canary: String,
    pub targets: Vec<String>,
}

impl CanaryGrant {
    pub fn covers(&self, path: &str) -> bool {
        self.targets
            .iter()
            .any(|t| glob_match(t, path) || t == path)
    }

    pub fn duration(&self) -> Duration {
        Duration::Once
    }
}

#[cfg(test)]
mod tests {

    const HOME_SPELLED: &str = "RESOLUTE_GRANT_HOME_SPELLED";

    #[test]
    fn a_grant_beneath_the_account_home_holds_however_home_spells_it() {
        if std::env::var_os(HOME_SPELLED).is_some() {
            let scope = super::Scope::new("evidence", "~/notes/**");
            let held = super::root_identity(&scope).map(|(root, _, _)| root);
            assert_eq!(held, std::fs::canonicalize(std::path::Path::new(&std::env::var_os("HOME").unwrap()).join("notes")).ok(), "a grant for ~/notes was not held at the folder HOME names: {held:?}");
            println!("held at {held:?}");
            return;
        }
        let base = crate::storage::scratch::root().join(format!("grant-home-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(base.join("account/notes")).unwrap();
        std::os::unix::fs::symlink(base.join("account"), base.join("linked")).unwrap();
        let ran = ["account", "linked"].map(|home| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "sandbox::grants::tests::a_grant_beneath_the_account_home_holds_however_home_spells_it", "--nocapture"])
                .env(HOME_SPELLED, "1")
                .env("HOME", base.join(home))
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap()
        });
        let _ = std::fs::remove_dir_all(&base);
        let said = |at: usize| format!("{}{}", String::from_utf8_lossy(&ran[at].stdout), String::from_utf8_lossy(&ran[at].stderr));
        assert!(ran[0].status.success() && said(0).contains("held at Some"), "the control failed: a grant for ~/notes does not hold with HOME spelled as it is: {}", said(0));
        assert!(ran[1].status.success() && said(1).contains("held at Some"), "a grant for ~/notes does not hold when HOME names the account home through a link, so every such grant is asked again: {}", said(1));
    }

    #[test]
    fn printf_shell_mutations_require_a_separate_question() {
        let scope = bash_program_scope("printf %s ready; mkdir --version").unwrap();
        assert_eq!(scope.glob, "mkdir,printf");
        for command in [
            "printf %n PATH; mkdir --version",
            "printf %10n PATH; mkdir --version",
            "printf %-3n PATH; mkdir --version",
            "printf %+010.3n PATH; mkdir --version",
            "printf %hhn PATH; mkdir --version",
            "printf \"%'n\" PATH; mkdir --version",
            "printf \"%(%Y)T%n\" -1 PATH; mkdir --version",
            "printf \"%-12(%Y)T%n\" -1 PATH; mkdir --version",
            "printf -- %n PATH; mkdir --version",
            "printf -v PATH 0; mkdir --version",
            "printf -vPATH 0; mkdir --version",
        ] {
            assert!(bash_program_scope(command).is_none(), "{command}");
            assert!(!bash_programs_covered(&scope, command), "{command}");
            let found = super::super::catastrophic::detect(command).expect(command);
            assert_eq!(found.pattern, super::super::catastrophic::UNREADABLE_PROGRAM, "{command}");
        }
        for command in ["printf %s ready; mkdir --version", "printf %%n; mkdir --version", "printf %s %n; mkdir --version", r#"printf "100%\n""#, r#"printf 'Coverage 87%\n'"#, r#"printf '50% \n'"#] {
            assert!(bash_programs_covered(&scope, command), "{command}");
        }
        let blocked = super::super::catastrophic::detect("printf %n PATH; rm -rf /").unwrap();
        assert_eq!(blocked.tier, super::super::catastrophic::Tier::HardBlocked);
    }

    #[test]
    fn shell_state_builtins_never_acquire_or_reuse_program_scope() {
        let scope = Scope::new("bash_programs", "alias,builtin,cd,command,declare,enable,eval,exec,export,function,getopts,hash,let,local,mapfile,popd,pushd,read,readarray,readonly,set,shift,shopt,source,trap,typeset,ulimit,umask,unalias,unset,mkdir");
        for prefix in [
            "alias mkdir=true", "builtin printf %n PATH", "cd .", "command -p true",
            "declare PATH=0", "enable -n printf", "eval true", "exec true", "export PATH=0",
            "function mkdir", "getopts a PATH", "hash -p ./replacement mkdir", "let PATH=0",
            "local PATH=0", "mapfile PATH", "popd", "pushd .", "read PATH", "readarray PATH",
            "readonly PATH=0", "set -- ready", "shift", "shopt -s expand_aliases", "source local",
            "trap true DEBUG", "typeset PATH=0", "ulimit -n 64", "umask 077", "unalias mkdir", "unset PATH",
        ] {
            let command = format!("{prefix}; mkdir --version");
            assert!(bash_program_scope(&command).is_none(), "{command}");
            assert!(!bash_programs_covered(&scope, &command), "{command}");
        }
    }

    #[test]
    fn a_program_scope_never_covers_a_project_boundary_crossing() {
        let root = crate::storage::scratch::root().join(format!("program-grant-boundary-{}", std::process::id()));
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let _ = std::fs::remove_file(project.join("outside"));
        std::os::unix::fs::symlink("/tmp", project.join("outside")).unwrap();
        for command in ["git -C /tmp init", "git -C/tmp init", "git --git-dir=/tmp init", "git -C outside init", "touch ../marker", "rm /tmp/marker", "git add 'outside/file'"] {
            assert!(!bash_program_stays_in_project(command, &project), "{command}");
        }
        assert!(bash_program_stays_in_project("git init", &project));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bash_program_grants_cover_only_the_known_program_set() {
        let scope = bash_program_scope("ls && cat notes.txt").unwrap();
        assert_eq!(scope.glob, "cat,ls");
        assert!(bash_programs_covered(&scope, "ls -l"));
        assert!(!bash_programs_covered(&scope, "ls; touch marker"));
        assert!(!bash_programs_covered(&scope, "rm -rf /"));
        for command in ["git status --help", "git commit -m plain", "python3.12 -c pass", "sh -c true", "$PROGRAM file", "ls > outside"] {
            assert!(bash_program_scope(command).is_none(), "{command}");
        }
        let several = bash_program_scope("ls; touch marker").unwrap();
        assert!(bash_programs_covered(&several, "touch another; ls"));
        assert!(!bash_programs_covered(&several, "ls | sort"));
    }

    #[test]
    fn a_read_pregrant_covers_the_tools_that_only_read_and_names_no_other() {
        let tools: Vec<String> = super::pre_granted_reads(&["./**".to_string()], 1).into_iter().map(|grant| grant.tool).collect();
        assert!(tools.iter().any(|tool| tool == "Read") && tools.iter().any(|tool| tool == "Grep"), "the control failed: {tools:?}");
        for not_a_reader in ["Scan", "Process", "Notebook", "Bash", "Write"] {
            assert!(!tools.iter().any(|tool| tool == not_a_reader), "a read pre-grant names `{not_a_reader}`, which does not only read: {tools:?}");
        }
    }

    use super::*;

    #[test]
    fn a_grant_outside_the_project_names_the_directory_a_tool_tree_mounts() {
        use crate::sandbox::spawn::Access;
        struct Public(std::path::PathBuf);
        impl Drop for Public { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let public = Public(std::path::PathBuf::from("/var/tmp").join(format!("grant-public-control-{}", crate::session::live::new_id())));
        std::fs::create_dir(&public.0).unwrap();
        let scope = format!("{}/**", public.0.display());
        let grants = [
            Grant::standing("Bash", Scope::new("evidence", "/usr/share/**")),
            Grant::standing("Bash", Scope::new("write", "./src/**")),
            Grant::standing("Bash", Scope::new("execute", "/usr/**")),
            Grant::standing("Bash", Scope::new("evidence", "/no-such-place-for-a-grant/**")),
            Grant::standing("Bash", Scope::new("evidence", "/**")),
            Grant::standing("Scan", Scope::new("evidence", "/usr/lib/**")),
            Grant::standing("Bash", Scope::new("evidence", &scope)),
        ];
        let mounts = paths_granted_to("Bash", grants.iter());
        assert!(mounts.iter().any(|mount| mount.source == public.0 && mount.access == Access::ReadOnly), "the controlled public folder did not materialize: {mounts:?}");
        assert!(mounts.iter().all(|mount| (mount.source == public.0 || mount.source == std::path::Path::new("/usr/share")) && mount.access == Access::ReadOnly), "{mounts:?}");
        if !mounts.iter().any(|mount| mount.source == std::path::Path::new("/usr/share")) {
            let why = super::super::protected::grant_refusal(std::path::Path::new("/usr/share")).expect("a missing host folder grant needs a protected-path refusal");
            assert!(why.contains("operator"), "{why}");
            eprintln!("the host system-folder grant is refused: {why}");
        }
        let widened = [
            Grant::standing("Bash", Scope::new("evidence", "/usr/share/**")),
            Grant::standing("Bash", Scope::new("write", "/usr/share/*")),
            Grant::standing("Bash", Scope::new("evidence", scope)),
            Grant::standing("Bash", Scope::new("write", format!("{}/*", public.0.display()))),
        ];
        let mounts = paths_granted_to("Bash", widened.iter());
        assert!(mounts.iter().any(|mount| mount.source == public.0 && mount.access == Access::ReadOnly), "the public read-only control was lost: {mounts:?}");
        assert!(mounts.iter().all(|mount| (mount.source == public.0 || mount.source == std::path::Path::new("/usr/share")) && mount.access == Access::ReadOnly), "a narrow write glob widened the read grant: {mounts:?}");
    }
    use serde_json::json;

    fn src_glob() -> Vec<String> {
        vec!["./src/**".to_string()]
    }

    fn pending(tool: &str, class: &str, path: &str) -> Pending {
        Pending {
            tool: tool.into(),
            action: format!("{tool} {path}"),
            class: class.into(),
            path: path.into(),
        }
    }

    #[test]
    fn a_grant_on_a_tools_other_actions_never_covers_the_one_that_runs_code() {
        assert!(
            crate::tools::runs_code("Notebook", Some("execute")),
            "the action that spawns a kernel is not marked as running code"
        );
        let editing = crate::tools::grant_class(
            "Notebook",
            Some("edit"),
            crate::tools::action_class("Notebook", Some("edit")),
        );
        let running = crate::tools::grant_class("Notebook", Some("execute"), None);
        assert_eq!(running, crate::tools::EXECUTE_GRANT_CLASS);
        assert!(
            !Grant::session("Notebook", Scope::new(editing, "./**"), 1, "operator")
                .covers("Notebook", &running, "nb.ipynb"),
            "answering the prompt for a notebook edit authorizes running every cell"
        );

        for (tool, action) in crate::tools::EXECUTING_ACTIONS {
            let running = crate::tools::grant_class(tool, Some(action), None);
            let table = crate::tools::PER_ARGUMENT
                .iter()
                .find(|t| t.tool == *tool)
                .unwrap_or_else(|| panic!("{tool} classifies per argument"));
            let others = table
                .evidence
                .iter()
                .chain(table.write.iter())
                .chain(table.neutral.iter())
                .filter(|a| *a != action);

            let mut compared = 0;
            for other in others {
                let class = crate::tools::grant_class(
                    tool,
                    Some(other),
                    crate::tools::action_class(tool, Some(other)),
                );
                assert_ne!(
                    class, running,
                    "a grant taken on {tool} {other} covers {tool} {action}, which runs code"
                );
                let granted = Grant::session(*tool, Scope::new(class, "./**"), 1, "operator");
                assert!(
                    !granted.covers(tool, &running, "nb.ipynb"),
                    "{tool} {other} authorizes {tool} {action}"
                );
                compared += 1;
            }
            assert!(
                compared > 0,
                "{tool} has no other action, so this proves nothing"
            );
        }
    }

    #[test]
    fn a_scope_round_trips_in_the_declared_form() {
        let scope = Scope::parse("write:./src/**").unwrap();
        assert_eq!(scope.class, "write");
        assert_eq!(scope.glob, "./src/**");
        assert_eq!(scope.as_str(), "write:./src/**");
    }

    #[test]
    fn a_malformed_scope_does_not_parse() {
        for raw in ["write", ":./src/**", "write:", ""] {
            assert_eq!(Scope::parse(raw), None, "{raw:?}");
        }
    }

    #[test]
    fn a_scope_matches_only_its_own_class() {
        let scope = Scope::new("write", "./src/**");
        assert!(scope.covers("write", "src/auth.py"));
        assert!(!scope.covers("evidence", "src/auth.py"), "class must match");
    }

    #[test]
    fn the_derived_scope_is_the_one_file_not_its_directory() {
        let whole_project = vec!["./**".to_string()];
        for manifest in [src_glob(), whole_project.clone(), vec!["./data/*.json".to_string()]] {
            for path in ["./src/auth.py", "./README.md", "./data/a.json"] {
                let Decision::Prompt { scope, .. } = check("Write", "write", path, &[], &[], &manifest) else {
                    panic!("an ungranted write was not put to the operator");
                };
                assert_eq!(
                    scope.unwrap().as_str(),
                    format!("write:{path}"),
                    "a session answer about one file must keep that file and nothing wider"
                );
            }
        }
        let scope = derive_scope("write", "./src/auth.py").unwrap();
        assert!(scope.covers("write", "src/auth.py"), "the control failed: the file itself is not covered");
        assert!(!scope.covers("write", "src/other.rs"), "a sibling in the same directory is covered");
        assert!(!scope.covers("write", "src/sub/deep.rs"));
    }

    #[test]
    fn the_folder_choice_is_the_files_own_directory_and_no_wider() {
        let whole_project = vec!["./**".to_string()];
        let folder = folder_scope("write", &whole_project, "./src/auth.py").unwrap();
        assert_eq!(folder.as_str(), "write:./src/*");
        assert_eq!(folder_scope("write", &whole_project, "./README.md").unwrap().as_str(), "write:./*");
        assert!(folder.covers("write", "src/other.rs"), "the folder choice does not cover a sibling");
        assert!(!folder.covers("write", "src/sub/deep.rs"), "the folder choice reaches a subdirectory");
        assert!(!folder.covers("write", "tests/x.rs"), "the folder choice reaches another directory");
    }

    #[test]
    fn no_folder_choice_is_offered_where_no_recursive_manifest_holds_the_file() {
        assert_eq!(folder_scope("write", &["./data/*.json".to_string()], "./data/a.json"), None);
        assert_eq!(folder_scope("write", &src_glob(), "./tests/x.rs"), None);
        assert_eq!(folder_scope("write", &src_glob(), ""), None);
        assert_eq!(folder_scope("write", &["./**".to_string()], "./src/a*.rs"), None);
        assert!(folder_scope("write", &src_glob(), "./src/a.rs").is_some(), "the control failed");
    }

    #[test]
    fn a_path_outside_every_manifest_glob_derives_the_path_itself() {
        assert_eq!(
            derive_scope("write", "tests/x.rs")
                .unwrap()
                .as_str(),
            "write:tests/x.rs"
        );
        assert_eq!(
            derive_scope("evidence", "/etc/passwd")
                .unwrap()
                .as_str(),
            "evidence:/etc/passwd"
        );
    }

    #[test]
    fn a_derived_exact_path_scope_covers_that_path_and_nothing_else() {
        let scope = derive_scope("evidence", "/home/user/notes/a.md").unwrap();
        assert!(scope.covers("evidence", "/home/user/notes/a.md"));
        assert!(!scope.covers("evidence", "/home/user/notes/b.md"));
        assert!(!scope.covers("write", "/home/user/notes/a.md"));
    }

    #[test]
    fn a_tool_with_no_path_argument_still_derives_no_scope() {
        assert_eq!(derive_scope("evidence", ""), None);
    }

    #[test]
    fn a_scope_naming_a_place_does_not_cover_a_call_that_names_none() {
        let fixture = PinnedFolderFixture::project();
        let narrowed = Grant::standing("Bash", pinned_scope(&Scope::parse("write:./src/**").unwrap(), &fixture.0));
        assert!(
            matches!(check_a_known_place_at("Bash", "write", "./src/main.rs", std::slice::from_ref(&narrowed), &[], &[], true, &fixture.0), Decision::AllowedByStanding { .. }),
            "the grant does not cover what it was scoped to"
        );
        assert!(
            !narrowed.covers("Bash", "write", ""),
            "a scope naming one directory must not cover a call with no target"
        );

        for written in ["write:**", "write:./**"] {
            let any = Grant::standing("Bash", Scope::parse(written).unwrap());
            assert!(
                any.covers("Bash", "write", ""),
                "a scope naming no location must cover a call with no target: {written}"
            );
            assert!(any.covers("Bash", "write", "./anywhere/at/all.txt"));
        }

        let one_segment = Grant::standing("Bash", Scope::parse("write:*").unwrap());
        assert!(
            !one_segment.covers("Bash", "write", ""),
            "a single star matches one segment of a name, so it names a place and \
             must not cover a call with no target"
        );
    }

    #[test]
    fn the_two_spellings_of_no_location_are_one_thing() {
        assert!(names_no_location("**"));
        assert!(names_no_location("./**"));
        for names_a_place in ["*", "./*", "src/**", "./src/**", "**/x.rs", ""] {
            assert!(
                !names_no_location(names_a_place),
                "`{names_a_place}` reads as naming no location, so a grant carrying \
                 it would cover every call whose target cannot be named"
            );
        }
    }

    #[test]
    fn an_explicit_session_grant_stays_session_scoped_for_every_answer_spelling() {
        let scope = Scope::parse("write:./src/**").unwrap();
        let mut checked = 0usize;

        for raw in [
            "y",
            "yes",
            "s",
            "session",
            "a",
            "always",
            "n",
            "no",
            "d",
            "details",
            "",
            "standing",
            "permanent",
            "config",
        ] {
            if let Some(answer) = crate::daemon::protocol::Answer::parse(raw) {
                checked += 1;
                let duration = match answer {
                    crate::daemon::protocol::Answer::Deny => continue,
                    _ => Grant::session("Write", scope.clone(), 1, "operator").duration,
                };
                assert_eq!(duration, Duration::Session, "daemon answer {raw:?}");
            }
            if let Some(answer) = crate::cli::run::PromptAnswer::parse(raw) {
                checked += 1;
                if answer.resolves() && answer != crate::cli::run::PromptAnswer::Deny {
                    assert_eq!(
                        Grant::session("Write", scope.clone(), 1, "operator").duration,
                        Duration::Session,
                        "keypress {raw:?}"
                    );
                }
            }
            if let Some(answer) = crate::cli::ui::permission::waiver_answer("Bash", raw) {
                checked += 1;
                if answer != crate::cli::run::PromptAnswer::Deny {
                    assert_eq!(
                        Grant::session("Bash", scope.clone(), 1, "operator").duration,
                        Duration::Session,
                        "confinement waiver {raw:?}"
                    );
                }
            }
            if let Some(decision) = crate::cli::session::ApproveDecision::parse(raw) {
                checked += 1;
                if decision != crate::cli::session::ApproveDecision::No {
                    assert_eq!(
                        Grant::session("Write", scope.clone(), 1, "operator").duration,
                        Duration::Session,
                        "`resolute session approve` {raw:?}"
                    );
                }
            }
        }

        assert!(
            checked >= 12,
            "only {checked} answers parsed, so this is not walking the surfaces"
        );

        assert_eq!(Grant::standing("Write", scope).duration, Duration::Standing);
    }

    struct PinnedFolderFixture(std::path::PathBuf);

    impl PinnedFolderFixture {
        fn project() -> Self {
            let root = crate::storage::scratch::root().join(format!("grant-project-{}", crate::session::live::new_id()));
            std::fs::create_dir_all(root.join("src")).unwrap();
            Self(root.canonicalize().unwrap())
        }
    }

    impl Drop for PinnedFolderFixture {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    #[test]
    fn folder_identity_legacy_readers_do_not_approve_the_current_folder() {
        use std::os::unix::fs::MetadataExt;
        let fixture = PinnedFolderFixture::project();
        let folder = fixture.0.join("src");
        let file = folder.join("report");
        std::fs::write(&file, "public").unwrap();
        let metadata = std::fs::symlink_metadata(&folder).unwrap();
        let scope = Scope::new("evidence", format!("{}/**", folder.display()));
        let control = Grant::session("Bash", scope.clone(), 0, "operator");
        assert!(control.covers("Bash", "evidence", &file.display().to_string()));
        let mut saved = control.to_json();
        saved.remove("folder_filesystem");
        saved.insert("folder_device".into(), Value::from(metadata.dev().to_string()));
        let row = format!("[[grants]]\ntool='Bash'\nscope={:?}\nfolder_root={:?}\nfolder_device={:?}\nfolder_inode={:?}\n", scope.as_str(), folder.display().to_string(), metadata.dev().to_string(), metadata.ino().to_string());
        let loaded = [
            ("JSON", Grant::from_json(&Value::Object(saved), Duration::Standing).unwrap()),
            ("configuration", standing_from_config(&row.parse().unwrap()).remove(0)),
            ("layered configuration", standing_from_layered(&crate::config::from_str_for_test(&row)).remove(0)),
        ];
        let mut failures = Vec::new();
        for (reader, grant) in loaded {
            let covered = grant.covers("Bash", "evidence", &file.display().to_string());
            let planned = !paths_granted_to("Bash", [&grant].into_iter()).is_empty();
            eprintln!("measured legacy {reader}: covered={covered}, mount_declared={planned}");
            if covered || planned { failures.push(format!("{reader} silently approved a legacy pin")); }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn folder_identity_uses_the_filesystem_id_across_device_renumbering() {
        use std::os::unix::fs::MetadataExt;
        let measured = std::time::Instant::now();
        let fixture = PinnedFolderFixture::project();
        let folder = fixture.0.join("src");
        std::fs::write(folder.join("report"), "public").unwrap();
        let metadata = std::fs::symlink_metadata(&folder).unwrap();
        let filesystem = crate::storage::filesystem::of_path(&folder, metadata.dev());
        if !filesystem.starts_with('f') {
            crate::enforcement::stood_down("folder grant device renumbering", Some("the scratch filesystem reports no nonzero filesystem id"), "cargo test --lib folder_identity_uses_the_filesystem_id_across_device_renumbering -- --nocapture on a scratch filesystem with a nonzero statfs filesystem id");
            return;
        }
        let renumbered = metadata.dev() ^ 1;
        assert_eq!(crate::storage::filesystem::of_path(&folder, renumbered), filesystem);
        let opened = std::fs::File::open(&folder).unwrap();
        assert_eq!(crate::storage::filesystem::of_file(&opened, renumbered), filesystem);
        let scope = Scope::new("evidence", format!("{}/**", folder.display()));
        let grant = Grant::session("Bash", scope.clone(), 0, "operator");
        assert!(grant.folder_identity_is_current());
        let mut saved = grant.to_json();
        saved.insert("folder_filesystem".into(), Value::from(filesystem.clone()));
        saved.insert("folder_device".into(), Value::from(renumbered.to_string()));
        let row = format!("[[grants]]\ntool = 'Bash'\nscope = {:?}\nfolder_root = {:?}\nfolder_filesystem = {:?}\nfolder_device = {:?}\nfolder_inode = {:?}\n", scope.as_str(), folder.display().to_string(), filesystem, renumbered.to_string(), metadata.ino().to_string());
        let doc = row.parse().unwrap();
        let layered = crate::config::from_str_for_test(&row);
        let loaded = [Grant::from_json(&Value::Object(saved.clone()), Duration::Standing).unwrap(), standing_from_config(&doc).remove(0), standing_from_layered(&layered).remove(0)];
        for grant in loaded {
            assert!(grant.folder_identity_is_current(), "a changed device number invalidated the filesystem id and inode");
            assert!(grant.filesystem_is_current());
            assert_eq!(grant.to_json().get("folder_filesystem"), Some(&Value::from(filesystem.clone())));
            assert!(!grant.to_json().contains_key("folder_device"));
            let mounts = paths_granted_to("Bash", [&grant].into_iter());
            assert_eq!(mounts.len(), 1);
            assert!(mounts[0].open_for_grant().is_ok(), "the mount still compares a saved raw device number");
            for field in ["folder_inode", "folder_filesystem"] {
                let mut changed = grant.to_json();
                changed.insert(field.into(), Value::from(if field == "folder_inode" { (metadata.ino() ^ 1).to_string() } else { format!("{filesystem}x") }));
                let changed = Grant::from_json(&Value::Object(changed), Duration::Standing).unwrap();
                assert!(!changed.folder_identity_is_current(), "{field} was ignored");
                assert!(paths_granted_to("Bash", [&changed].into_iter()).is_empty());
            }
        }
        saved.remove("folder_filesystem");
        let legacy = Grant::from_json(&Value::Object(saved), Duration::Standing).unwrap();
        assert!(!legacy.covers("Bash", "evidence", &folder.join("report").display().to_string()), "a legacy device pin bypassed reapproval");
        assert!(!legacy.folder_identity_is_current());
        assert!(paths_granted_to("Bash", [&legacy].into_iter()).is_empty());
        eprintln!("measured changed-device JSON and both config readers, descriptor-backed mounts, changed inode/filesystem refusals and inert legacy pins in {:?}", measured.elapsed());
    }

    #[test]
    fn folder_identity_survives_reload_and_replacement_for_every_tool() {
        let root = std::path::PathBuf::from("/var/tmp").join(format!("grant-pinning-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(root.join("approved")).unwrap();
        let fixture = PinnedFolderFixture(root.canonicalize().unwrap());
        let folder = fixture.0.join("approved");
        std::fs::write(folder.join("note.txt"), "public").unwrap();
        for suffix in ["/**", "/*", "/note.txt", ""] {
            for tool in ["Bash", "Read", "Write", "Edit"] {
                let class = if matches!(tool, "Bash" | "Read") { "evidence" } else { "write" };
                let scope = Scope::new(class, format!("{}{suffix}", folder.display()));
                let grant = Grant::session(tool, scope.clone(), 0, "operator");
                let target = if suffix.is_empty() { folder.clone() } else { folder.join("note.txt") };
                assert!(grant.covers(tool, class, &target.display().to_string()), "control {tool} {suffix}");
                let saved = Value::Object(grant.to_json());
                std::fs::rename(&folder, fixture.0.join("held")).unwrap();
                std::fs::create_dir(&folder).unwrap();
                std::fs::write(folder.join("note.txt"), "replacement").unwrap();
                let loaded = Grant::from_json(&saved, Duration::Standing).unwrap();
                assert!(!loaded.covers(tool, class, &target.display().to_string()), "reload trusted replacement: {tool} {suffix}");
                assert!(paths_granted_to(tool, [&loaded].into_iter()).is_empty(), "replacement mounted: {tool} {suffix}");
                std::fs::remove_dir_all(&folder).unwrap();
                std::fs::rename(fixture.0.join("held"), &folder).unwrap();
                assert!(loaded.covers(tool, class, &target.display().to_string()), "restored control {tool} {suffix}");
            }
        }
    }

    #[test]
    fn folder_identity_equal_scopes_keep_fresh_constraints() {
        let measured_at = std::time::Instant::now();
        let root = std::path::PathBuf::from("/var/tmp").join(format!("equal-scope-pin-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(root.join("broad/allowed")).unwrap();
        let fixture = PinnedFolderFixture(root.canonicalize().unwrap());
        let broad = fixture.0.join("broad");
        let folder = broad.join("allowed");
        let path = folder.join("note.txt");
        let outside = broad.join("other.txt");
        std::fs::write(&path, "public").unwrap();
        std::fs::write(&outside, "public").unwrap();
        let mut failures = Vec::new();
        for tool in ["Read", "Write", "Edit", "Bash"] {
            let class = if matches!(tool, "Read" | "Bash") { "evidence" } else { "write" };
            let base = Grant::standing(tool, Scope::new(class, format!("{}/**", broad.display())));
            assert!(base.covers(tool, class, &path.display().to_string()) && base.covers(tool, class, &outside.display().to_string()), "wide control: {tool}");
            let child = Grant::standing(tool, Scope::new(class, format!("{}/**", folder.display())));
            let mut fresh = base.clone();
            fresh.restrictions.push(vec![child]);
            assert!(fresh.covers(tool, class, &path.display().to_string()) && !fresh.covers(tool, class, &outside.display().to_string()), "fresh nested control: {tool}");
            let mut held = vec![base.clone()];
            narrow_standing(&mut held, &[fresh]);
            let loaded = Grant::from_json(&Value::Object(held[0].to_json()), Duration::Standing).unwrap();
            for grant in [&held[0], &loaded] {
                assert!(grant.covers(tool, class, &path.display().to_string()), "unchanged narrow control: {tool}");
                if grant.covers(tool, class, &outside.display().to_string()) { failures.push(format!("same-scope narrowing dropped the child restriction: {tool}")); }
            }
            for missing in [true, false] {
                let mut invalid = base.clone();
                if missing { invalid.root_identity = None; } else { invalid.root_identity.as_mut().unwrap().2 ^= 1; }
                assert!(!invalid.covers(tool, class, &path.display().to_string()), "fresh invalid pin control: {tool}");
                let mut same = vec![base.clone()];
                narrow_standing(&mut same, &[invalid]);
                if same[0].covers(tool, class, &path.display().to_string()) || !paths_granted_to(tool, same.iter()).is_empty() {
                    failures.push(format!("same-scope narrowing ignored a fresh invalid pin: {tool}, missing={missing}"));
                }
            }
            std::fs::rename(&folder, broad.join("held")).unwrap();
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(&path, "replacement").unwrap();
            for grant in [&held[0], &loaded] {
                if grant.covers(tool, class, &path.display().to_string()) || !paths_granted_to(tool, [grant].into_iter()).is_empty() {
                    failures.push(format!("same-scope narrowing discarded the child pin: {tool}"));
                }
            }
            std::fs::remove_dir_all(&folder).unwrap();
            std::fs::rename(broad.join("held"), &folder).unwrap();
        }
        eprintln!("measured same-scope nested restrictions, missing/stale fresh pins, JSON reload and replaced child coverage/mounts across four tools in {:?}", measured_at.elapsed());
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn folder_identity_narrowing_retains_each_approved_child_folder() {
        let root = std::path::PathBuf::from("/var/tmp").join(format!("narrowed-folder-pin-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(root.join("broad/allowed")).unwrap();
        let fixture = PinnedFolderFixture(root.canonicalize().unwrap());
        let broad = fixture.0.join("broad");
        let folder = broad.join("allowed");
        let path = folder.join("note.txt");
        std::fs::write(&path, "public").unwrap();
        for tool in ["Read", "Write", "Edit", "Bash"] {
            let class = if matches!(tool, "Read" | "Bash") { "evidence" } else { "write" };
            let mut held = vec![Grant::standing(tool, Scope::new(class, format!("{}/**", broad.display())))];
            let fresh = vec![Grant::standing(tool, Scope::new(class, format!("{}/**", folder.display())))];
            narrow_standing(&mut held, &fresh);
            let loaded = Grant::from_json(&Value::Object(held[0].to_json()), Duration::Standing).unwrap();
            assert!(held[0].covers(tool, class, &path.display().to_string()), "unchanged narrowing control: {tool}");
            assert!(!held[0].covers(tool, class, &broad.join("other.txt").display().to_string()), "narrowing did not remove the other path: {tool}");
            if tool == "Bash" { assert!(!paths_granted_to(tool, held.iter()).is_empty(), "unchanged mount control"); }
            std::fs::rename(&folder, broad.join("held")).unwrap();
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(&path, "replacement").unwrap();
            assert!(!held[0].covers(tool, class, &path.display().to_string()), "a narrowed grant approved the replacement child: {tool}");
            assert!(!loaded.covers(tool, class, &path.display().to_string()), "reloading rebound the narrowed child: {tool}");
            assert!(paths_granted_to(tool, [&loaded].into_iter()).is_empty(), "reloading rebound the narrowed mount: {tool}");
            assert!(paths_granted_to(tool, held.iter()).is_empty(), "a narrowed mount approved the replacement child: {tool}");
            std::fs::remove_dir_all(&folder).unwrap();
            std::fs::rename(broad.join("held"), &folder).unwrap();
            assert!(held[0].covers(tool, class, &path.display().to_string()), "restored narrowing control: {tool}");
            assert!(loaded.covers(tool, class, &path.display().to_string()), "restored reload control: {tool}");
            assert!(!loaded.covers(tool, class, &broad.join("other.txt").display().to_string()), "reloading discarded the narrower scope: {tool}");
        }
    }

    #[test]
    fn folder_identity_for_a_missing_parent_keeps_the_existing_ancestor() {
        let fixture = PinnedFolderFixture::project();
        let target = fixture.0.join("src/new/nested/note.txt");
        let grant = Grant::session("Write", Scope::new("write", target.display().to_string()), 0, "operator");
        assert!(grant.covers_a_known_place_in("Write", "write", &target.display().to_string(), true, &fixture.0));
        assert_eq!(grant.root_identity.as_ref().map(|(root, _, _)| root), Some(&fixture.0.join("src")));
        std::fs::rename(fixture.0.join("src"), fixture.0.join("held")).unwrap();
        std::fs::create_dir(fixture.0.join("src")).unwrap();
        assert!(!grant.covers_a_known_place_in("Write", "write", &target.display().to_string(), true, &fixture.0));
        std::fs::remove_dir(fixture.0.join("src")).unwrap();
        std::fs::rename(fixture.0.join("held"), fixture.0.join("src")).unwrap();
        assert!(grant.covers_a_known_place_in("Write", "write", &target.display().to_string(), true, &fixture.0));
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        assert!(!grant.covers_a_known_place_in("Write", "write", &target.display().to_string(), true, &fixture.0), "new parents require their own folder identity");
    }

    #[test]
    fn folder_identity_serialized_approval_round_trips_through_configuration() {
        fn value(raw: &Value) -> toml_edit::Value {
            match raw {
                Value::String(text) => toml_edit::Value::from(text.as_str()),
                Value::Number(number) => toml_edit::Value::from(number.as_i64().unwrap()),
                Value::Array(items) => {
                    let mut array = toml_edit::Array::new();
                    for item in items { array.push(value(item)); }
                    toml_edit::Value::Array(array)
                }
                _ => panic!("the approval emitted an unsupported configuration value"),
            }
        }
        let fixture = PinnedFolderFixture::project();
        let folder = fixture.0.join("src");
        let grant = Grant::standing("Write", Scope::new("write", format!("{}/**", folder.display())));
        assert!(grant.covers("Write", "write", &folder.join("note.txt").display().to_string()));
        let mut row = toml_edit::Table::new();
        for (key, raw) in grant.to_json() { row.insert(&key, toml_edit::Item::Value(value(&raw))); }
        let mut entries = toml_edit::ArrayOfTables::new();
        entries.push(row);
        let mut doc = toml_edit::DocumentMut::new();
        doc.insert("grants", toml_edit::Item::ArrayOfTables(entries));
        let held = [standing_from_config(&doc), standing_from_layered(&crate::config::from_str_for_test(&doc.to_string()))];
        for loaded in &held {
            assert_eq!(loaded[0].root_identity, grant.root_identity, "serialized approval lost its config pin");
            assert!(loaded[0].covers("Write", "write", &folder.join("note.txt").display().to_string()));
        }
        std::fs::rename(&folder, fixture.0.join("held")).unwrap();
        std::fs::create_dir(&folder).unwrap();
        for loaded in held { assert!(!loaded[0].covers("Write", "write", &folder.join("note.txt").display().to_string())); }
    }

    #[test]
    fn folder_identity_inside_a_project_keeps_protected_places_refused() {
        if std::env::var_os("RESOLUTE_PROTECTED_GRANT_WORKER").as_deref() == Some(std::ffi::OsStr::new("run")) {
            protected_project_grant_worker();
            return;
        }
        let root = std::path::PathBuf::from("/var/tmp").join(format!("protected-grant-home-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(root.join("data")).unwrap();
        let fixture = PinnedFolderFixture(root);
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "sandbox::grants::tests::folder_identity_inside_a_project_keeps_protected_places_refused", "--nocapture"])
            .env("RESOLUTE_HOME", fixture.0.join("data")).env("RESOLUTE_PROTECTED_GRANT_WORKER", "run").output().unwrap();
        assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        eprintln!("protected project grant worker measured: {}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    }

    #[test]
    fn with_the_operators_home_unknown_a_place_inside_the_project_is_still_grantable_and_credentials_are_not() {
        let fixture = PinnedFolderFixture::project();
        let elsewhere = PinnedFolderFixture::project();
        let project = fixture.0.clone();
        std::fs::create_dir_all(project.join(".ssh/public")).unwrap();
        std::fs::write(project.join("allowed.txt"), "").unwrap();
        std::fs::write(elsewhere.0.join("allowed.txt"), "").unwrap();
        let a_write_to = |target: std::path::PathBuf| Grant::session("Write", Scope::new("write", target.display().to_string()), 0, "operator");
        let folder_write_to = |folder: std::path::PathBuf| Grant::session("Write", Scope::new("write", format!("{}/**", folder.display())), 0, "operator");
        let with_a_home = a_write_to(project.join("allowed.txt")).filesystem_refusal_in(Some(&project));
        let env_with_a_home = a_write_to(project.join(".env")).filesystem_refusal_in(Some(&project));
        let unknown_here = super::super::protected::the_operators_home_is_unknown_here();
        let home_unknown = super::super::protected::operator_home().is_none();
        let inside = a_write_to(project.join("allowed.txt")).filesystem_refusal_in(Some(&project));
        let outside = a_write_to(elsewhere.0.join("allowed.txt")).filesystem_refusal_in(Some(&project));
        let credentials_inside = folder_write_to(project.join(".ssh/public")).filesystem_refusal_in(Some(&project));
        let env_inside = a_write_to(project.join(".env")).filesystem_refusal_in(Some(&project));
        drop(unknown_here);
        assert_eq!(with_a_home, None, "the control failed: with the operator's home known, a write inside the project is not grantable");
        assert!(home_unknown, "the control failed: the operator's home is still known, so the row does not measure an unknown home");
        assert_eq!(env_with_a_home, None, "the control failed: with the operator's home known, the project's own exact .env file is not grantable");
        assert_eq!(inside, None, "with the operator's home unknown, a place inside the session's own project was refused");
        assert_eq!(env_inside, None, "with the operator's home unknown, the project's own exact .env file was refused");
        assert!(outside.as_ref().is_some_and(|why| why.contains("the operator's home is unknown")), "with the operator's home unknown, a place outside the project was not refused for it: {outside:?}");
        assert!(credentials_inside.as_ref().is_some_and(|why| why.contains(".ssh")), "with the operator's home unknown, a credential folder inside the project became grantable: {credentials_inside:?}");
    }

    fn protected_project_grant_worker() {
        let root = std::path::PathBuf::from("/var/tmp").join(format!("protected-project-grant-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(root.join(".ssh/public")).unwrap();
        std::fs::create_dir_all(root.join("ordinary")).unwrap();
        let fixture = PinnedFolderFixture(root.canonicalize().unwrap());
        let data = std::path::PathBuf::from(std::env::var_os("RESOLUTE_HOME").unwrap()).canonicalize().unwrap();
        let data_child = data.join(format!("grant-probe-{}", crate::session::live::new_id()));
        std::fs::create_dir(&data_child).unwrap();
        let data_fixture = PinnedFolderFixture(data_child);
        let config = fixture.0.join("settings.toml");
        std::fs::write(&config, "").unwrap();
        let original = std::fs::read(&config).unwrap();
        let mut failures = Vec::new();
        for (project, folder) in [(fixture.0.as_path(), fixture.0.join(".ssh/public")), (data.parent().unwrap(), data_fixture.0.clone())] {
            for tool in ["Read", "Write", "Edit", "Bash"] {
                let class = if matches!(tool, "Read" | "Bash") { "evidence" } else { "write" };
                for exact in [false, true] {
                    let target = folder.join("note.txt").display().to_string();
                    let scope = Scope::new(class, if exact { target.clone() } else { format!("{}/**", folder.display()) });
                    let grant = Grant::session(tool, scope, 0, "operator");
                    assert!(grant.root_identity.is_some(), "the protected control must have a real pin");
                    if grant.filesystem_is_current_in(project) || grant.covers_a_known_place_in(tool, class, &target, true, project) {
                        failures.push(format!("Session trusted protected {tool} scope {}", grant.scope.as_str()));
                    }
                    if crate::config::edit::remember_folder_grant_in(&config, &grant, project).is_ok() {
                        failures.push(format!("Always saved protected {tool} scope {}", grant.scope.as_str()));
                    }
                }
                let target = folder.join("credentials.json").display().to_string();
                let grant = Grant::session(tool, Scope::new(class, target.clone()), 0, "operator");
                if grant.filesystem_is_current_in(project) || grant.covers_a_known_place_in(tool, class, &target, true, project) {
                    failures.push(format!("Session trusted a credential filename inside a protected parent: {tool}"));
                }
                if crate::config::edit::remember_folder_grant_in(&config, &grant, project).is_ok() {
                    failures.push(format!("Always saved a credential filename inside a protected parent: {tool}"));
                }
            }
        }
        if std::fs::read(&config).unwrap() != original { failures.push("protected permissions changed the saved configuration".into()); }
        let folder = fixture.0.join("ordinary");
        let grant = Grant::session("Write", Scope::new("write", format!("{}/**", folder.display())), 0, "operator");
        assert!(grant.root_identity.is_some());
        assert!(grant.covers_a_known_place_in("Write", "write", &folder.join("note.txt").display().to_string(), true, &fixture.0));
        crate::config::edit::remember_folder_grant_in(&config, &grant, &fixture.0).unwrap();
        let saved = standing_from_config(&std::fs::read_to_string(&config).unwrap().parse().unwrap());
        assert!(saved.iter().any(|saved| saved.covers_a_known_place_in("Write", "write", &folder.join("note.txt").display().to_string(), true, &fixture.0)));
        let credential = folder.join(".env");
        for existing in [false, true] {
            if existing { std::fs::write(&credential, "MODE=local").unwrap(); }
            for tool in ["Read", "Write", "Edit", "Bash"] {
                let class = if matches!(tool, "Read" | "Bash") { "evidence" } else { "write" };
                let grant = Grant::session(tool, Scope::new(class, credential.display().to_string()), 0, "operator");
                assert_eq!(grant.covers_a_known_place_in(tool, class, &credential.display().to_string(), true, &fixture.0), tool != "Bash", "native exact credential file control: {tool}, existing={existing}");
                let broad = Grant::session(tool, Scope::new(class, format!("{}/**", credential.display())), 0, "operator");
                assert!(!broad.filesystem_is_current_in(&fixture.0), "a credential filename became a folder grant: {tool}");
            }
        }
        std::fs::remove_file(&credential).unwrap();
        std::fs::create_dir(&credential).unwrap();
        let directory = Grant::session("Write", Scope::new("write", credential.display().to_string()), 0, "operator");
        assert!(!directory.filesystem_is_current_in(&fixture.0));
        std::fs::remove_dir(&credential).unwrap();
        let socket = std::os::unix::net::UnixListener::bind(&credential).unwrap();
        let socket_grant = Grant::session("Write", Scope::new("write", credential.display().to_string()), 0, "operator");
        assert!(!socket_grant.filesystem_is_current_in(&fixture.0));
        drop(socket);
        std::fs::remove_file(&credential).unwrap();
        std::os::unix::fs::symlink(folder.join("missing"), &credential).unwrap();
        let link = Grant::session("Write", Scope::new("write", credential.display().to_string()), 0, "operator");
        assert!(!link.filesystem_is_current_in(&fixture.0));
        eprintln!("measured twenty-four protected exact/folder scopes across four tools and two project layouts, Session coverage, Always persistence, and the ordinary pin/save/reload control");
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn folder_identity_legacy_grant_is_reasked_then_pinned_in_config() {
        let root = std::path::PathBuf::from("/var/tmp").join(format!("grant-migration-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(root.join("approved")).unwrap();
        let fixture = PinnedFolderFixture(root.canonicalize().unwrap());
        let folder = fixture.0.join("approved");
        let scope = Scope::new("evidence", format!("{}/**", folder.display()));
        let config = fixture.0.join("settings.toml");
        std::fs::write(&config, format!("[[grants]]\ntool = \"Read\"\nscope = {:?}\n", scope.as_str())).unwrap();
        let parse = || standing_from_config(&std::fs::read_to_string(&config).unwrap().parse().unwrap());
        let path = folder.join("note.txt").display().to_string();
        assert!(!parse()[0].covers("Read", "evidence", &path), "legacy grant rebound without approval");
        let approved = Grant::session("Read", scope, 0, "operator");
        crate::config::edit::remember_folder_grant(&config, &approved).unwrap();
        assert!(parse()[0].covers("Read", "evidence", &path), "reapproved grant was not saved");
        let layered = || standing_from_layered(&crate::config::from_str_for_test(&std::fs::read_to_string(&config).unwrap()));
        assert!(layered()[0].covers("Read", "evidence", &path), "layered approval was not saved");
        std::fs::rename(&folder, fixture.0.join("held")).unwrap();
        std::fs::create_dir(&folder).unwrap();
        assert!(!parse()[0].covers("Read", "evidence", &path), "config rebound to replacement");
        assert!(!layered()[0].covers("Read", "evidence", &path), "layered config rebound to replacement");
    }

    #[test]
    fn the_standing_grant_constructor_remains_in_the_config_parsers() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut sites: Vec<String> = Vec::new();
        let mut files = 0usize;
        let mut walk = vec![src.clone()];
        while let Some(dir) = walk.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                files += 1;
                let Ok(body) = std::fs::read_to_string(&path) else {
                    continue;
                };
                if path.ends_with("sandbox/grants.rs") {
                    continue;
                }
                for (number, line) in body.lines().enumerate() {
                    if line.contains("Grant::standing(") {
                        sites.push(format!("{}:{}", path.display(), number + 1));
                    }
                }
            }
        }
        assert!(files > 100, "only {files} files walked");
        assert!(
            sites.is_empty(),
            "the standing constructor must remain in config parsing; explicit folder approvals set the duration on an identity-checked grant, and these sites construct one directly:\n{}",
            sites.join("\n")
        );
        let own = std::fs::read_to_string(src.join("sandbox/grants.rs")).unwrap();
        let product = crate::reachability::strip_test_blocks(&own);
        assert_eq!(
            product
                .match_indices("Some(Grant::standing_pinned(tool, scope, identity))")
                .count(),
            2,
            "the config parsers no longer build standing grants the way this \
             scan assumes, so its exclusion of this file hides something"
        );
    }

    #[test]
    fn standing_grants_parse_from_config() {
        let doc: toml_edit::DocumentMut = r#"
[[grants]]
tool = "Write"
scope = "write:./src/**"

[[grants]]
tool = "Bash"
scope = "evidence:./**"
"#
        .parse()
        .unwrap();
        let grants = standing_from_config(&doc);
        assert_eq!(grants.len(), 2);
        assert_eq!(grants[0].tool, "Write");
        assert_eq!(grants[1].scope.class, "evidence");
        assert!(grants.iter().all(|g| g.duration == Duration::Standing));
    }

    #[test]
    fn a_malformed_standing_grant_is_skipped_not_widened() {
        let doc: toml_edit::DocumentMut = "[[grants]]\ntool = \"Write\"\n".parse().unwrap();
        assert!(standing_from_config(&doc).is_empty());
    }

    #[test]
    fn no_grants_in_config_is_not_an_error() {
        let doc: toml_edit::DocumentMut = "default_mode = \"deep-reasoning\"\n".parse().unwrap();
        assert!(standing_from_config(&doc).is_empty());
    }

    fn standing(project: &std::path::Path) -> Vec<Grant> {
        vec![Grant::standing("Write", pinned_scope(&Scope::new("write", "./src/**"), project))]
    }

    #[test]
    fn a_standing_grant_short_circuits_the_prompt_and_says_so() {
        let fixture = PinnedFolderFixture::project();
        match check_a_known_place_at(
            "Write",
            "write",
            "src/auth.py",
            &standing(&fixture.0),
            &[],
            &src_glob(),
            true,
            &fixture.0,
        ) {
            Decision::AllowedByStanding {
                notice,
                covered_by,
                granted_by,
            } => {
                assert_eq!(
                    granted_by, None,
                    "a standing grant names a person who answered a question nobody asked"
                );
                assert_eq!(
                    notice,
                    "Standing grant matched for Write to src/auth.py. No prompt."
                );
                assert_eq!(
                    covered_by, format!("write:{}/src/**", fixture.0.display()),
                    "a call allowed without a prompt does not name the grant that \
                     allowed it, so the log cannot say what covered it"
                );
            }
            other => panic!("expected AllowedByStanding, got {other:?}"),
        }
    }

    #[test]
    fn a_session_grant_allows_without_a_prompt() {
        let fixture = PinnedFolderFixture::project();
        let session = vec![Grant::session(
            "Write",
            pinned_scope(&Scope::new("write", "./src/**"), &fixture.0),
            7,
            "owner",
        )];
        assert_eq!(
            check_a_known_place_at("Write", "write", "src/auth.py", &[], &session, &src_glob(), true, &fixture.0),
            Decision::AllowedBySession {
                covered_by: format!("write:{}/src/**", fixture.0.display()),
                granted_by: Some("owner".to_string()),
            },
            "a call allowed by a grant given earlier in the session does not name \
             that grant or who gave it, so the log cannot say what covered it"
        );
    }

    #[test]
    fn no_matching_grant_prompts_with_the_derived_scope() {
        match check("Write", "write", "./src/auth.py", &[], &[], &src_glob()) {
            Decision::Prompt { scope, folder } => {
                assert_eq!(scope.unwrap().as_str(), "write:./src/auth.py");
                assert_eq!(folder.unwrap().as_str(), "write:./src/*");
            }
            other => panic!("expected Prompt, got {other:?}"),
        }
    }

    #[test]
    fn a_grant_for_another_tool_does_not_apply() {
        let session = vec![Grant::session(
            "Edit",
            Scope::new("write", "./src/**"),
            7,
            "owner",
        )];
        assert!(matches!(
            check("Write", "write", "src/auth.py", &[], &session, &src_glob()),
            Decision::Prompt { .. }
        ));
    }

    #[test]
    fn a_grant_does_not_widen_beyond_the_path_pattern_shown() {
        let session = vec![Grant::session(
            "Write",
            Scope::new("write", "./src/**"),
            7,
            "owner",
        )];
        assert!(
            matches!(
                check("Write", "write", "tests/x.rs", &[], &session, &src_glob()),
                Decision::Prompt { .. }
            ),
            "a src-scoped grant must not cover tests/"
        );
    }

    #[test]
    fn a_grant_of_one_class_does_not_authorize_another() {
        let session = vec![Grant::session(
            "Bash",
            Scope::new("evidence", "./**"),
            7,
            "owner",
        )];
        assert!(matches!(
            check("Bash", "write", "src/x.rs", &[], &session, &["./**".into()]),
            Decision::Prompt { .. }
        ));
    }

    #[test]
    fn deny_is_the_default_and_anything_unrecognized_denies() {
        assert_eq!(Answer::parse(""), Answer::Deny);
        assert_eq!(Answer::parse("N"), Answer::Deny);
        assert_eq!(Answer::parse("maybe"), Answer::Deny);
        assert_eq!(Answer::parse("yes"), Answer::Deny, "only a bare y grants");
        assert_eq!(Answer::parse("y"), Answer::Once);
        assert_eq!(Answer::parse("Y"), Answer::Once);
        assert_eq!(Answer::parse("s"), Answer::Session);
    }

    #[test]
    fn parallel_evidence_reads_of_the_same_scope_batch() {
        let scope = Scope::new("evidence", "./src/**");
        let batch = vec![
            pending("Read", "evidence", "src/auth.py"),
            pending("Read", "evidence", "src/config.py"),
            pending("Read", "evidence", "src/utils.py"),
        ];
        assert!(may_batch(&batch, &scope));
    }

    #[test]
    fn writes_are_never_batched() {
        let scope = Scope::new("write", "./src/**");
        let batch = vec![
            pending("Write", "write", "src/a.py"),
            pending("Write", "write", "src/b.py"),
        ];
        assert!(!may_batch(&batch, &scope));
    }

    #[test]
    fn a_mixed_batch_does_not_batch() {
        let scope = Scope::new("evidence", "./src/**");
        let batch = vec![
            pending("Read", "evidence", "src/a.py"),
            pending("Write", "write", "src/b.py"),
        ];
        assert!(!may_batch(&batch, &scope));
    }

    #[test]
    fn a_read_outside_the_shared_scope_breaks_the_batch() {
        let scope = Scope::new("evidence", "./src/**");
        let batch = vec![
            pending("Read", "evidence", "src/a.py"),
            pending("Read", "evidence", "tests/b.py"),
        ];
        assert!(!may_batch(&batch, &scope));
    }

    #[test]
    fn a_single_pending_read_is_not_a_batch() {
        let scope = Scope::new("evidence", "./src/**");
        assert!(!may_batch(
            &[pending("Read", "evidence", "src/a.py")],
            &scope
        ));
    }

    #[test]
    fn a_session_grant_round_trips_through_meta_json() {
        let grant = Grant::session("Write", Scope::new("write", "./src/**"), 7, "owner");
        let json = Value::Object(grant.to_json());
        assert_eq!(json["scope"], "write:./src/**");
        assert_eq!(json["granted_at_seq"], 7);
        assert_eq!(Grant::from_json(&json, Duration::Session), Some(grant));
    }

    #[test]
    fn a_standing_grant_carries_no_seq_or_grantee() {
        let json = Value::Object(Grant::standing("Write", Scope::new("write", "./**")).to_json());
        assert!(json.get("granted_at_seq").is_none());
        assert!(json.get("granted_by").is_none());
    }

    #[test]
    fn a_malformed_stored_grant_does_not_parse() {
        assert_eq!(
            Grant::from_json(&json!({"tool": "Write"}), Duration::Session),
            None
        );
        assert_eq!(
            Grant::from_json(
                &json!({"tool": "Write", "scope": "nonsense"}),
                Duration::Session
            ),
            None
        );
    }

    #[test]
    fn the_decision_values_match_the_event_schema() {
        assert_eq!(Duration::Once.decision(), "granted");
        assert_eq!(Duration::Session.decision(), "granted_session");
        assert_eq!(Duration::Standing.decision(), "granted_always");
    }

    #[test]
    fn a_canary_grant_is_always_once_type() {
        let canary = CanaryGrant {
            canary: "build_watch".into(),
            targets: vec!["/proc/12345".into(), "/path/to/output.log".into()],
        };
        assert_eq!(canary.duration(), Duration::Once);
        assert!(canary.covers("/proc/12345"));
        assert!(canary.covers("/path/to/output.log"));
    }

    #[test]
    fn a_canary_grant_covers_only_its_declared_targets() {
        let canary = CanaryGrant {
            canary: "build_watch".into(),
            targets: vec!["/proc/12345".into()],
        };
        assert!(!canary.covers("/proc/999"));
        assert!(!canary.covers("/etc/passwd"));
    }
}

#[cfg(test)]
mod literal_path_scope_rows {
    #[test]
    fn session_scope_metacharacters_cannot_be_remembered() {
        for (path, other) in [("src/a*/file", "src/another/file"), ("src/a?/file", "src/ab/file"), ("src/a*.txt", "src/another.txt"), ("src/a?.txt", "src/ab.txt"), ("/tmp/a*/file", "/tmp/another/file")] {
            for manifest in [vec![], vec!["./**".into()], vec!["/**".into()]] {
                let scope = super::derive_scope("write", path);
                assert!(scope.is_none(), "session grant can widen {path} into {other}: {scope:?}");
                let reason = super::session_scope_refusal(path).expect("session grant refusal lacks a reason");
                assert!(reason.contains("wildcards") && reason.contains("once"), "{reason}");
                assert!(matches!(super::check("Write", "write", path, &[], &[], &manifest), super::Decision::Prompt { scope: None, folder: None }));
            }
        }
    }
}

#[cfg(test)]
mod sibling_grant_gates {
    #[test]
    fn a_parent_component_never_becomes_a_mount_target() {
        let grants = [super::Grant::standing("Bash", super::Scope::new("write", "/usr/share/../share/**"))];
        assert!(super::paths_granted_to("Bash", grants.iter()).is_empty(), "a parent component survives in a mount target");
    }

    #[test]
    fn a_bash_write_glob_cannot_select_a_child_but_grant_its_parent() {
        let grants = [super::Grant::standing("Bash", super::Scope::new("write", "/usr/share/*/selected/**"))];
        assert!(super::paths_granted_to("Bash", grants.iter()).is_empty(), "a narrow wildcard became recursive write on /usr/share");
    }
}

#[cfg(test)]
mod grant_subject_gates {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct Fixture(std::path::PathBuf);
    impl Fixture {
        fn new(label: &str) -> Self {
            let path = crate::storage::scratch::root().join(format!("grant-subject-{label}-{}", crate::session::live::new_id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    #[test]
    fn protected_folder_grants_never_materialize_credential_files() {
        let root = std::path::PathBuf::from("/var/tmp").join(format!("folder-credential-grants-{}", crate::session::live::new_id()));
        std::fs::create_dir(&root).unwrap();
        let fixture = Fixture(root.canonicalize().unwrap());
        let ordinary = fixture.0.join("public.txt");
        std::fs::write(&ordinary, "public").unwrap();
        let control = Grant::standing("Bash", Scope::new("evidence", ordinary.display().to_string()));
        assert_eq!(paths_granted_to("Bash", [&control].into_iter()).len(), 1);
        for name in [".env", ".netrc", "credentials.json"] {
            let path = fixture.0.join(name);
            std::fs::write(&path, "fixture").unwrap();
            for duration in [Duration::Once, Duration::Session, Duration::Standing] {
                let mut grant = Grant::standing("Bash", Scope::new("evidence", path.display().to_string()));
                grant.duration = duration;
                assert!(paths_granted_to("Bash", [&grant].into_iter()).is_empty(), "{name}: {duration:?} exposed a credential file");
            }
        }
        let folder = Grant::standing("Bash", Scope::new("evidence", format!("{}/**", fixture.0.display())));
        assert!(paths_granted_to("Bash", [&folder].into_iter()).is_empty(), "a folder grant exposed its credential files");
    }

    #[test]
    fn a_system_folder_is_granted_for_write_like_any_other_folder() {
        let system = ["/etc/cron.d", "/etc/logrotate.d", "/etc/profile.d", "/usr/local/share", "/var/lib/misc"].into_iter()
            .find(|folder| std::path::Path::new(folder).is_dir() && super::super::protected::grant_refusal(std::path::Path::new(folder)).is_none())
            .expect("no system folder on this machine could be measured: each candidate is absent or holds protected data");
        let read = Grant::standing("Bash", Scope::new("evidence", format!("{system}/**")));
        assert!(paths_granted_to("Bash", [&read].into_iter()).iter().any(|mount| mount.access == crate::sandbox::spawn::Access::ReadOnly), "an approved read of {system} was refused");
        let write = Grant::standing("Bash", Scope::new("write", format!("{system}/**")));
        assert!(paths_granted_to("Bash", [&write].into_iter()).iter().any(|mount| mount.access == crate::sandbox::spawn::Access::ReadWrite), "an approved write to {system} was refused, so the operator cannot get work done there");
    }

    #[test]
    fn a_folder_holding_a_socket_is_never_granted() {
        let root = std::path::PathBuf::from("/var/tmp").join(format!("folder-socket-grants-{}", crate::session::live::new_id()));
        std::fs::create_dir(&root).unwrap();
        let fixture = Fixture(root.canonicalize().unwrap());
        for name in ["plain", "terminal"] { std::fs::create_dir(fixture.0.join(name)).unwrap(); }
        std::fs::write(fixture.0.join("plain/notes.txt"), "public").unwrap();
        let _listening = std::os::unix::net::UnixListener::bind(fixture.0.join("terminal/default")).unwrap();
        let control = Grant::standing("Bash", Scope::new("evidence", format!("{}/plain/**", fixture.0.display())));
        assert_eq!(paths_granted_to("Bash", [&control].into_iter()).len(), 1, "the ordinary folder control did not materialize");
        let socketed = Grant::standing("Bash", Scope::new("evidence", format!("{}/terminal/**", fixture.0.display())));
        assert!(paths_granted_to("Bash", [&socketed].into_iter()).is_empty(), "a folder holding a listening socket was granted, so a confined command could drive whatever listens there");
        let why = super::super::protected::grant_refusal(&fixture.0.join("terminal")).expect("a folder holding a socket needs a refusal");
        assert!(why.contains("socket") && why.contains("operator"), "{why}");
        assert!(super::super::protected::grant_refusal(&fixture.0.join("terminal/default")).is_some(), "the socket itself was grantable");
    }

    #[test]
    fn browser_profiles_stay_protected_when_config_home_is_overridden() {
        const CHILD: &str = "RESOLUTE_BROWSER_FOLDER_GATE";
        if std::env::var_os(CHILD).is_none() {
            let root = std::path::PathBuf::from("/var/tmp").join(format!("browser-folder-grants-{}", crate::session::live::new_id()));
            std::fs::create_dir(&root).unwrap();
            let fixture = Fixture(root);
            for part in ["ordinary", ".config/chromium", "alternate/chromium"] { std::fs::create_dir_all(fixture.0.join(part)).unwrap(); }
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "sandbox::grants::grant_subject_gates::browser_profiles_stay_protected_when_config_home_is_overridden", "--nocapture"])
                .env(CHILD, "1").env("HOME", &fixture.0).env("XDG_CONFIG_HOME", fixture.0.join("alternate")).env_remove("RESOLUTE_HOME")
                .output().unwrap();
            eprint!("{}", String::from_utf8_lossy(&output.stderr));
            print!("{}", String::from_utf8_lossy(&output.stdout));
            assert!(output.status.success());
            return;
        }
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
        let control = Grant::standing("Bash", Scope::new("evidence", format!("{}/ordinary/**", home.display())));
        assert_eq!(paths_granted_to("Bash", [&control].into_iter()).len(), 1);
        for part in [".config/chromium", "alternate/chromium"] {
            for duration in [Duration::Once, Duration::Session, Duration::Standing] {
                let mut grant = Grant::standing("Bash", Scope::new("evidence", format!("{}/{part}/**", home.display())));
                grant.duration = duration;
                assert!(grant.root_identity.is_some());
                assert!(paths_granted_to("Bash", [&grant].into_iter()).is_empty(), "{duration:?} exposed the browser profile {part}");
            }
        }
    }

    #[test]
    fn folder_protection_uses_passwd_home_with_no_home_environment() {
        const CHILD: &str = "RESOLUTE_PASSWD_FOLDER_GATE";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "sandbox::grants::grant_subject_gates::folder_protection_uses_passwd_home_with_no_home_environment", "--nocapture"])
                .env(CHILD, "1").env_remove("HOME").env_remove("RESOLUTE_HOME").env_remove("XDG_CONFIG_HOME")
                .output().unwrap();
            eprint!("{}", String::from_utf8_lossy(&output.stderr));
            print!("{}", String::from_utf8_lossy(&output.stdout));
            assert!(output.status.success());
            return;
        }
        // SAFETY: getuid reads the process identity without pointers.
        let uid = unsafe { libc::getuid() };
        let home = crate::setup::credentials::the_home_of(uid).expect("the account needs a passwd home for this gate");
        let grant = Grant::standing("Bash", Scope::new("evidence", format!("{}/**", home.display())));
        assert!(grant.root_identity.is_some(), "the gate must see the real home directory");
        assert!(paths_granted_to("Bash", [&grant].into_iter()).is_empty(), "an unset HOME made the operator's private home grantable");
    }

    #[test]
    fn custom_data_tools_and_home_ancestors_cannot_be_folder_grants() {
        let root = std::path::PathBuf::from("/var/tmp").join(format!("protected-layout-grants-{}", crate::session::live::new_id()));
        std::fs::create_dir(&root).unwrap();
        let fixture = Fixture(root);
        let data = fixture.0.join("custom-data");
        let held = crate::install::tools::for_call(&data, false).unwrap();
        let ordinary = fixture.0.join("ordinary");
        std::fs::create_dir(&ordinary).unwrap();
        let control = Grant::standing("Bash", Scope::new("evidence", format!("{}/**", ordinary.display())));
        assert_eq!(paths_granted_to("Bash", [&control].into_iter()).len(), 1);
        let home = super::super::protected::operator_home().unwrap();
        let ancestor = home.parent().unwrap().to_path_buf();
        for path in [&data, &data.join("tools"), &fixture.0, &home, &ancestor] {
            for duration in [Duration::Once, Duration::Session, Duration::Standing] {
                let mut grant = Grant::standing("Bash", Scope::new("write", format!("{}/**", path.display())));
                grant.duration = duration;
                assert!(grant.root_identity.is_some(), "the protected path control must exist: {}", path.display());
                assert!(paths_granted_to("Bash", [&grant].into_iter()).is_empty(), "{duration:?} materialized {}", path.display());
            }
        }
        drop(held);
    }

    #[test]
    fn exact_file_session_grants_survive_creation_and_atomic_replacement() {
        let fixture = Fixture::new("file-session");
        for existing in [false, true] {
            let path = fixture.0.join(if existing { "existing.txt" } else { "new.txt" });
            if existing { std::fs::write(&path, "old").unwrap(); }
            let spelling = path.display().to_string();
            let decision = check("Write", "write", &spelling, &[], &[], &["/**".into()]);
            let Decision::Prompt { scope: Some(scope), .. } = decision else { panic!("{decision:?}"); };
            let grant = Grant::session("Write", scope, 1, "operator");
            assert_eq!(grant.root_identity.as_ref().map(|(root, _, _)| root.as_path()), path.parent());
            crate::storage::atomic::write_replace(&path, b"first", crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data).unwrap();
            let retained = std::fs::File::open(&path).unwrap();
            crate::storage::atomic::write_replace(&path, b"second", crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data).unwrap();
            use std::os::unix::fs::MetadataExt;
            assert_ne!(retained.metadata().unwrap().ino(), std::fs::metadata(&path).unwrap().ino());
            assert!(matches!(check("Write", "write", &spelling, &[], std::slice::from_ref(&grant), &["/**".into()]), Decision::AllowedBySession { .. }));
            let mounts = paths_granted_to("Write", std::iter::once(&grant));
            assert_eq!(mounts.len(), 1);
            assert_eq!(mounts[0].source, path);
        }
    }

    #[test]
    fn a_materialized_directory_is_checked_again_on_the_opened_descriptor() {
        use std::os::unix::fs::MetadataExt;
        for symlink in [false, true] {
            let fixture = Fixture::new("grant-rule-open");
            let root = fixture.0.join("approved");
            std::fs::create_dir(&root).unwrap();
            let grant = Grant::standing("Bash", Scope::new("evidence", format!("{}/**", root.display())));
            let mounts = paths_granted_to("Bash", std::iter::once(&grant));
            assert_eq!(mounts.len(), 1);
            let opened = mounts[0].open_for_grant().unwrap();
            let before = opened.metadata().unwrap().ino();
            std::fs::rename(&root, fixture.0.join("retained")).unwrap();
            if symlink {
                let replacement = fixture.0.join("other");
                std::fs::create_dir(&replacement).unwrap();
                std::os::unix::fs::symlink(&replacement, &root).unwrap();
            } else { std::fs::create_dir(&root).unwrap(); }
            assert_eq!(opened.metadata().unwrap().ino(), before);
            assert!(mounts[0].open_for_grant().is_err());
        }
    }

    #[test]
    fn dropped_grants_name_each_cause_budget() { dropped_grant_row("budget", "too many entries"); }
    #[test]
    fn dropped_grants_name_each_cause_credential() { dropped_grant_row("credential", "credential"); }
    #[test]
    fn dropped_grants_name_each_cause_socket() { dropped_grant_row("socket", "socket"); }
    #[test]
    fn dropped_grants_name_each_cause_identity() { dropped_grant_row("identity", "filesystem id or inode"); }

    #[test]
    fn a_dropped_grant_that_mounted_again_is_told_again_when_its_cause_returns() {
        let dir = std::path::PathBuf::from("/var/tmp").join(format!("told-again-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let folder = dir.canonicalize().unwrap();
        let grant = Grant::session("Bash", Scope::new("evidence", format!("{}/**", folder.display())), 0, "operator");
        let mut told = std::collections::BTreeSet::new();
        let tell = |told: &mut std::collections::BTreeSet<(String, String)>| filesystem_grant_notice_once("Bash", [&grant].into_iter(), told);
        assert!(tell(&mut told).is_none(), "the control: a clean folder was reported dropped");
        std::fs::write(folder.join(".netrc"), "machine example").unwrap();
        assert!(tell(&mut told).is_some(), "a folder that gained a credential file was not reported dropped");
        assert!(tell(&mut told).is_none(), "the same dropped grant was told twice");
        std::fs::remove_file(folder.join(".netrc")).unwrap();
        assert!(tell(&mut told).is_none(), "a folder that mounts again was reported dropped");
        std::fs::write(folder.join(".netrc"), "machine example").unwrap();
        let again = tell(&mut told);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(again.is_some(), "a cause that came back after the folder mounted again was dropped silently");
    }

    fn dropped_grant_row(cause: &str, expected: &str) {
        let fixture = Fixture::new(cause);
        let root = fixture.0.join("approved");
        let clean = fixture.0.join("clean");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&clean).unwrap();
        let grant = Grant::session("Bash", Scope::new("write", format!("{}/**", root.display())), 0, "operator");
        let control = Grant::session("Bash", Scope::new("write", format!("{}/**", clean.display())), 0, "operator");
        let approved = paths_granted_to("Bash", std::iter::once(&grant));
        assert_eq!(approved.len(), 1);
        assert!(approved[0].open_for_grant().unwrap().metadata().unwrap().is_dir());
        let _socket = match cause {
            "budget" => { for entry in 0..8193 { std::fs::write(root.join(format!("item-{entry}")), b"").unwrap(); } None },
            "credential" => { std::fs::write(root.join(".netrc"), b"fixture").unwrap(); None },
            "socket" => Some(std::os::unix::net::UnixListener::bind(root.join("channel")).unwrap()),
            "identity" => { std::fs::rename(&root, fixture.0.join("retained")).unwrap(); std::fs::create_dir(&root).unwrap(); None },
            _ => unreachable!(),
        };
        assert!(paths_granted_to("Bash", std::iter::once(&grant)).is_empty());
        let retained = paths_granted_to("Bash", std::iter::once(&control));
        assert_eq!(retained.len(), 1);
        assert!(retained[0].open_for_grant().unwrap().metadata().unwrap().is_dir());
        let notice = filesystem_grant_notice_once("Bash", [&grant, &control].into_iter(), &mut Default::default()).unwrap();
        let folder = root.display().to_string();
        assert!(notice.contains(&folder), "{cause}: {notice}");
        assert!(notice.replace(&folder, "").contains(expected), "{cause}: {notice}");
        assert!(!notice.contains(&clean.display().to_string()), "{notice}");
        println!("measured {cause}: approved mount, dropped mount, clean control, concrete notice");
    }

    #[test]
    fn omitted_grant_notices_are_said_for_bash_only() {
        let fixture = Fixture::new("notices");
        let root = fixture.0.join("folder");
        std::fs::create_dir(&root).unwrap();
        let grant = Grant::standing("Bash", Scope::new("write", format!("{}/*", root.display())));
        assert!(filesystem_grant_notice_once("Bash", std::iter::once(&grant), &mut Default::default()).is_some());
        for tool in ["Write", "Edit", "Read"] {
            let native = Grant::standing(tool, grant.scope.clone());
            assert!(filesystem_grant_notice_once(tool, std::iter::once(&native), &mut Default::default()).is_none());
        }
    }

    #[test]
    fn outside_bash_writes_do_not_offer_unmountable_folder_answers() {
        let fixture = Fixture::new("folder-answer");
        let path = fixture.0.join("new.txt").display().to_string();
        let manifest = vec!["/**".into()];
        assert!(matches!(check("Bash", "write", &path, &[], &[], &manifest), Decision::Prompt { scope: Some(_), folder: None }));
        assert!(matches!(check("Bash", "evidence", &path, &[], &[], &manifest), Decision::Prompt { scope: Some(_), folder: None }));
        std::fs::write(&path, "ordinary").unwrap();
        let Decision::Prompt { scope: Some(scope), .. } = check("Bash", "evidence", &path, &[], &[], &manifest) else { panic!("an exact file scope was not offered"); };
        let grant = Grant::session("Bash", scope, 1, "operator");
        let mounts = paths_granted_to("Bash", std::iter::once(&grant));
        assert_eq!(mounts.len(), 1);
        assert_eq!(mounts[0].source, std::path::PathBuf::from(&path));
        assert!(matches!(check("Bash", "evidence", &path, &[], &[grant], &manifest), Decision::AllowedBySession { .. }));
        assert!(matches!(check("Write", "write", &path, &[], &[], &manifest), Decision::Prompt { folder: Some(_), .. }));
        assert!(matches!(check("Bash", "write", "./src/new.txt", &[], &[], &["./**".into()]), Decision::Prompt { folder: Some(_), .. }));
    }

    #[test]
    fn separate_bin_and_sbin_are_system_utility_locations() {
        for path in ["/bin/touch", "/sbin/ip", "/usr/bin/touch", "/usr/sbin/ip"] {
            assert!(system_utility_location(std::path::Path::new(path)), "{path}");
        }
        for path in ["/home/bin/touch", "/opt/tools/touch", "/binary/touch"] {
            assert!(!system_utility_location(std::path::Path::new(path)), "{path}");
        }
        assert!(trusted_program("touch", std::ffi::OsStr::new("/bin:/usr/bin")));
    }

    #[test]
    fn narrow_globs_never_become_ancestor_mounts() {
        let fixture = Fixture::new("patterns");
        let directory = fixture.0.join("reviewed");
        std::fs::create_dir(&directory).unwrap();
        let exact = directory.join("report[1].txt");
        std::fs::write(&exact, "public").unwrap();
        for access in ["evidence", "write"] {
            for tail in ["*", "*.txt", "?/selected/**", "**/selected/**"] {
                let grant = Grant::standing("Bash", Scope::new(access, format!("{}/{tail}", directory.display())));
                assert!(paths_granted_to("Bash", std::iter::once(&grant)).is_empty(), "{tail}");
                assert!(filesystem_grant_notice_once("Bash", std::iter::once(&grant), &mut Default::default()).is_some(), "{tail}");
            }
            let file = Grant::standing("Bash", Scope::new(access, exact.display().to_string()));
            let mounts = paths_granted_to("Bash", std::iter::once(&file));
            assert_eq!(mounts.len(), 1);
            assert_eq!(mounts[0].source, exact);
            let recursive = Grant::standing("Bash", Scope::new(access, format!("{}/**", directory.display())));
            let mounts = paths_granted_to("Bash", std::iter::once(&recursive));
            assert_eq!(mounts.len(), 1);
            assert_eq!(mounts[0].source, directory);
            let directory_only = Grant::standing("Bash", Scope::new(access, directory.display().to_string()));
            assert!(paths_granted_to("Bash", std::iter::once(&directory_only)).is_empty());
        }
    }

    #[test]
    fn replaced_roots_lose_mounts_and_permission_coverage() {
        for symlink in [false, true] {
            let fixture = Fixture::new("replacement");
            let approved = fixture.0.join("approved");
            let retained = fixture.0.join("retained");
            let other = fixture.0.join("other");
            std::fs::create_dir(&approved).unwrap();
            std::fs::create_dir(&other).unwrap();
            let grant = Grant::session("Bash", Scope::new("evidence", format!("{}/**", approved.display())), 1, "operator");
            assert_eq!(paths_granted_to("Bash", std::iter::once(&grant)).len(), 1);
            assert!(grant.covers("Bash", "evidence", &approved.join("file").display().to_string()));
            std::fs::rename(&approved, &retained).unwrap();
            if symlink { std::os::unix::fs::symlink(&other, &approved).unwrap(); }
            else { std::fs::create_dir(&approved).unwrap(); }
            assert!(paths_granted_to("Bash", std::iter::once(&grant)).is_empty());
            assert!(!grant.covers("Bash", "evidence", &approved.join("file").display().to_string()));
            let notice = filesystem_grant_notice_once("Bash", std::iter::once(&grant), &mut Default::default()).unwrap();
            assert!(notice.contains(if symlink { "resolves through a link" } else { "filesystem id or inode" }), "{notice}");
        }
    }

    #[test]
    fn path_search_skips_entries_the_effective_identity_cannot_execute() {
        const FIXTURE: &str = "RESOLUTE_PROGRAM_ACCESS_FIXTURE";
        let check = |directory: &std::path::Path| {
            let candidate = directory.join("touch");
            assert!(std::fs::metadata(&candidate).unwrap().permissions().mode() & 0o111 != 0);
            assert!(!executable_for_this_identity(&candidate));
            let system = std::ffi::OsStr::new("/usr/bin:/bin");
            let control = program_scope_on_path("touch --version", system).unwrap();
            let path = std::env::join_paths([directory.to_path_buf(), "/usr/bin".into(), "/bin".into()]).unwrap();
            assert!(program_scope_on_path("touch --version", &path).is_some(), "PATH search stopped at an inaccessible candidate");
            assert!(program_scope_covered_on_path(&control, "touch --version", &path));
            let project_path = std::env::join_paths([directory.to_path_buf(), directory.join("project"), "/usr/bin".into(), "/bin".into()]).unwrap();
            assert!(program_scope_on_path("touch --version", &project_path).is_none());
            assert!(!program_scope_covered_on_path(&control, "touch --version", &project_path));
        };
        if let Some(directory) = std::env::var_os(FIXTURE) { check(std::path::Path::new(&directory)); return; }
        let directory = std::path::PathBuf::from("/tmp").join(format!("program-access-{}", crate::session::live::new_id()));
        std::fs::create_dir(&directory).unwrap();
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755)).unwrap();
        let candidate = directory.join("touch");
        std::fs::write(&candidate, "fixture").unwrap();
        let project = directory.join("project");
        std::fs::create_dir(&project).unwrap();
        std::fs::set_permissions(&project, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(project.join("touch"), "fixture").unwrap();
        std::fs::set_permissions(project.join("touch"), std::fs::Permissions::from_mode(0o755)).unwrap();
        // SAFETY: geteuid reads the calling identity without accessing borrowed memory.
        let root = unsafe { libc::geteuid() } == 0;
        std::fs::set_permissions(&candidate, std::fs::Permissions::from_mode(if root { 0o100 } else { 0o010 })).unwrap();
        if root {
            use std::os::unix::process::CommandExt;
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "sandbox::grants::grant_subject_gates::path_search_skips_entries_the_effective_identity_cannot_execute", "--nocapture"])
                .env(FIXTURE, &directory).gid(65534).uid(65534).status().unwrap();
            std::fs::remove_dir_all(&directory).unwrap();
            assert!(status.success(), "effective non-root access probe failed");
        } else {
            check(&directory);
            std::fs::remove_dir_all(&directory).unwrap();
        }
    }

    #[test]
    fn program_scopes_require_system_utilities_on_the_launch_path() {
        let fixture = Fixture::new("programs");
        let system_path = std::ffi::OsStr::new("/usr/bin:/bin");
        let scope = program_scope_on_path("touch -c", system_path).unwrap();
        assert!(program_scope_covered_on_path(&scope, "touch -c", system_path));
        for name in ["project", "home", "tools"] {
            let directory = fixture.0.join(name);
            std::fs::create_dir(&directory).unwrap();
            let path = std::env::join_paths([directory.clone(), "/usr/bin".into(), "/bin".into()]).unwrap();
            assert!(program_scope_covered_on_path(&scope, "touch -c", &path));
            let replacement = directory.join("touch");
            std::fs::write(&replacement, "replacement").unwrap();
            std::fs::set_permissions(&replacement, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(program_scope_on_path("touch -c", &path).is_none());
            assert!(!program_scope_covered_on_path(&scope, "touch -c", &path));
            std::fs::remove_file(&replacement).unwrap();
            std::os::unix::fs::symlink("/usr/bin/touch", &replacement).unwrap();
            assert!(program_scope_on_path("touch -c", &path).is_none());
            assert!(!program_scope_covered_on_path(&scope, "touch -c", &path));
        }
        assert!(program_scope_on_path("touch", std::ffi::OsStr::new("/missing-utility-directory")).is_none());
        assert!(program_scope_on_path("printf %s ready; mkdir --version", system_path).is_some());
    }
}
