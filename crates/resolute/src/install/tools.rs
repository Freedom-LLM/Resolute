use std::path::{Path, PathBuf};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::fd::{AsRawFd, FromRawFd};

pub const SCOPE: &str = "managed_tools";
pub const QUESTION: &str = "install into Resolute's tools folder";

const BOOTSTRAP: &str = r#"import os,sys,site,stat,importlib.machinery
_tools_dir=os.path.realpath(os.path.dirname(__file__))
_tools_user=site.getusersitepackages()
_tools_demoted=([_tools_user] if isinstance(_tools_user,str) else list(_tools_user))
_tools_base=os.environ.get('RESOLUTE_TOOLS_PYTHON')
if _tools_base:
 _tools_demoted.append(os.path.join(_tools_base,'lib','python%d.%d'%sys.version_info[:2],'site-packages'))
for _tools_path in _tools_demoted:
 while _tools_path in sys.path: sys.path.remove(_tools_path)
 sys.path.append(_tools_path)
def _tools_trusted_system(path):
 path=os.path.realpath(path)
 if not path.startswith('/usr/'): return False
 while path!='/':
  try: info=os.stat(path)
  except OSError: return False
  if info.st_uid!=0 or info.st_mode&0o022: return False
  path=os.path.dirname(path)
 return True
_tools_system=[p for p in sys.path if p and os.path.realpath(p)!=_tools_dir and _tools_trusted_system(p)]
_tools_spec=importlib.machinery.PathFinder.find_spec('sitecustomize',_tools_system)
if _tools_spec is not None and _tools_spec.origin and _tools_trusted_system(_tools_spec.origin) and _tools_spec.origin.endswith('.py'):
 _tools_origin=os.path.realpath(_tools_spec.origin)
 with open(_tools_origin,'rb') as _tools_file:
  _tools_info=os.fstat(_tools_file.fileno())
  if _tools_info.st_uid==0 and not _tools_info.st_mode&0o022 and stat.S_ISREG(_tools_info.st_mode):
   exec(compile(_tools_file.read(),_tools_origin,'exec'),globals())
"#;
const PREVIOUS_BOOTSTRAP: &str = "import sys,importlib.machinery\n_tools_dir=__file__.rsplit('/',1)[0]\n_tools_spec=importlib.machinery.PathFinder.find_spec('sitecustomize',[p for p in sys.path if p!=_tools_dir])\nif _tools_spec is not None and _tools_spec.origin!=__file__ and _tools_spec.loader is not None and hasattr(_tools_spec.loader,'get_code'):\n _tools_code=_tools_spec.loader.get_code('sitecustomize')\n if _tools_code is not None: exec(_tools_code,globals())\nimport site,sys\n_tools_user=site.getusersitepackages()\nfor _tools_path in ([_tools_user] if isinstance(_tools_user,str) else _tools_user):\n while _tools_path in sys.path: sys.path.remove(_tools_path)\n sys.path.append(_tools_path)\nimport os\n_tools_base=os.environ.get('RESOLUTE_TOOLS_PYTHON')\nif _tools_base:\n _tools_site=os.path.join(_tools_base,'lib','python%d.%d'%sys.version_info[:2],'site-packages')\n while _tools_site in sys.path: sys.path.remove(_tools_site)\n sys.path.append(_tools_site)\n";
const REPLACED_BOOTSTRAP: &str = "import sys,importlib.machinery\n_tools_dir=__file__.rsplit('/',1)[0]\n_tools_spec=importlib.machinery.PathFinder.find_spec('sitecustomize',[p for p in sys.path if p!=_tools_dir])\nif _tools_spec is not None and _tools_spec.origin!=__file__ and _tools_spec.loader is not None and hasattr(_tools_spec.loader,'get_code'):\n _tools_code=_tools_spec.loader.get_code('sitecustomize')\n if _tools_code is not None: exec(_tools_code,globals())\nimport site,sys\n_tools_user=site.getusersitepackages()\nfor _tools_path in ([_tools_user] if isinstance(_tools_user,str) else _tools_user):\n while _tools_path in sys.path: sys.path.remove(_tools_path)\n sys.path.append(_tools_path)\n";

#[derive(Clone, Debug)]
pub struct Store { pub root: PathBuf, identity: (u64, u64), runtime:PathBuf, runtime_identity:(u64,u64), npm_configuration_identity:[(u64,u64);2] }

const NPM_CONFIGURATION_FILES: [&str; 2] = ["npm-user.npmrc", "npm-global.npmrc"];

fn empty_npm_configuration(runtime: &Path, name: &str, create: bool) -> std::io::Result<(u64, u64)> {
    let path = runtime.join(name);
    let checked = || -> std::io::Result<(u64, u64)> {
        let file = if create {
            match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path) {
                Ok(file) => { file.sync_all()?; file }
                Err(why) if why.kind() == std::io::ErrorKind::AlreadyExists => std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path)?,
                Err(why) => return Err(why),
            }
        } else { std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path)? };
        let metadata = file.metadata()?;
        let named = std::fs::symlink_metadata(&path)?;
        if !metadata.is_file() || metadata.len() != 0 || metadata.nlink() != 1 || metadata.mode() & 0o022 != 0 || metadata.uid() != std::fs::metadata(runtime)?.uid() || (named.dev(), named.ino()) != (metadata.dev(), metadata.ino()) {
            return Err(std::io::Error::other("the configuration is not an owned, private, unlinked empty regular file"));
        }
        Ok((metadata.dev(), metadata.ino()))
    };
    checked().map_err(|why| std::io::Error::other(format!("The trusted npm configuration {} is invalid: {why}. The operator must restore an owned empty regular file without links or group/other write access in tools-runtime, then retry from a fresh session. Nothing ran.", path.display())))
}

fn directory(parent: &Path, name: &str) -> std::io::Result<PathBuf> {
    let path = parent.join(name);
    let opened_parent = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC).open(parent)?;
    let name = std::ffi::CString::new(name).map_err(std::io::Error::other)?;
    #[cfg(test)]
    BEFORE_CREATE.with(|held| { if let Some(before) = held.borrow_mut().take() { before(); } });
    // SAFETY: the directory descriptor is held open and name is a NUL-terminated child name.
    if unsafe { libc::mkdirat(opened_parent.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
        let why = std::io::Error::last_os_error();
        if why.kind() != std::io::ErrorKind::AlreadyExists { return Err(why); }
    }
    // SAFETY: openat borrows a live parent descriptor and a valid child name and returns a new descriptor.
    let descriptor = unsafe { libc::openat(opened_parent.as_raw_fd(), name.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    if descriptor < 0 { return Err(std::io::Error::last_os_error()); }
    // SAFETY: the successful openat returned one newly owned descriptor.
    let opened = unsafe { std::fs::File::from_raw_fd(descriptor) };
    let metadata = opened.metadata()?;
    if std::fs::read_link(format!("/proc/self/fd/{}", opened.as_raw_fd()))? != path { return Err(std::io::Error::other("The managed tools directory moved during preparation.")); }
    // SAFETY: geteuid reads the calling account without accessing borrowed memory.
    let uid = unsafe { libc::geteuid() };
    if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o022 != 0 || path.canonicalize()? != path {
        return Err(std::io::Error::other("Resolute's tools folder must be an owned directory without links or group/other write access."));
    }
    Ok(path)
}

fn publication_intent(home: &Path) -> PathBuf { home.join("tools-publication-intent.json") }

fn refuse_interrupted_publication(home: &Path) -> std::io::Result<()> {
    let intent = publication_intent(home);
    if intent.try_exists()? {
        let mut file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(&intent)?;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(&mut file, 4096), &mut bytes)?;
        let stage = serde_json::from_slice::<serde_json::Value>(&bytes).ok().and_then(|value| value["stage"].as_str().map(str::to_owned)).unwrap_or_else(|| "unknown".into());
        let stage = if stage.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') { stage } else { "unknown".into() };
        return Err(std::io::Error::other(format!("Managed tools publication was interrupted. The operator must inspect {}/{stage} and {} before running tools, restore or complete bin, python and npm consistently, then remove {}. The stage and originals are preserved; no automatic retry is safe.", home.join("tools-staging").display(), home.join(format!("tools-recovery-{stage}")).display(), intent.display())));
    }
    Ok(())
}

fn sync_staged_tools(root: &Path) -> std::io::Result<()> {
    sync_staged_folder(&crate::storage::listing::HeldFolder::opened_at(root)?)
}

fn sync_staged_folder(folder: &crate::storage::listing::HeldFolder) -> std::io::Result<()> {
    for name in folder.names_listed()? {
        let name = name?;
        let kind = folder.kind_of_entry(&name)?;
        if kind.is_dir() { sync_staged_folder(&folder.opened_inside(&name)?)?; }
        else if kind.is_file() { folder.file_inside(&name)?.sync_all()?; }
    }
    folder.flushed_to_disk()
}

fn begin_publication(home: &Path, path: &Path, stage: &str) -> std::io::Result<()> {
    sync_staged_tools(&path.join("tools"))?;
    let _space = crate::sandbox::disk::reserve_write(home, 8192, None)?;
    let marker = path.join("recovery-needed");
    let file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&marker)?;
    file.sync_all()?;
    std::fs::File::open(path)?.sync_all()?;
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(publication_intent(home))?;
    let bytes = serde_json::to_vec(&serde_json::json!({"stage":stage,"parts":["bin","python","npm"]})).map_err(std::io::Error::other)?;
    std::io::Write::write_all(&mut file, &bytes)?;
    file.sync_all()?;
    std::fs::File::open(home)?.sync_all()
}

fn finish_publication(home: &Path, path: &Path, root: &Path) -> std::io::Result<()> {
    std::fs::File::open(root)?.sync_all()?;
    std::fs::File::open(path.join("tools"))?.sync_all()?;
    std::fs::remove_file(path.join("recovery-needed"))?;
    std::fs::File::open(path)?.sync_all()?;
    std::fs::remove_file(publication_intent(home))?;
    std::fs::File::open(home)?.sync_all()
}

impl Store {
    pub fn prepare_tools_store(home: &Path) -> std::io::Result<Self> {
        std::fs::create_dir_all(home)?;
        let home = home.canonicalize()?;
        refuse_interrupted_publication(&home)?;
        let root = directory(&home, "tools")?;
        directory(&root, "bin")?;
        let python = directory(&root, "python")?;
        directory(&python, "bin")?;
        let npm = directory(&root, "npm")?;
        directory(&npm, "bin")?;
        let runtime = directory(&home, "tools-runtime")?;
        let preparation = std::fs::File::open(&runtime)?;
        preparation.lock()?;
        let npm_configuration_identity = [empty_npm_configuration(&runtime, NPM_CONFIGURATION_FILES[0], true)?, empty_npm_configuration(&runtime, NPM_CONFIGURATION_FILES[1], true)?];
        let startup = runtime.join("sitecustomize.py");
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&startup) {
            Ok(mut file) => { std::io::Write::write_all(&mut file, BOOTSTRAP.as_bytes())?; file.sync_all()?; }
            Err(why) if why.kind()==std::io::ErrorKind::AlreadyExists => {
                let mut file=std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW).open(&startup)?;
                let metadata=file.metadata()?;
                let mut text=String::new();std::io::Read::read_to_string(&mut file,&mut text)?;
                if !metadata.is_file() || metadata.nlink()!=1 || metadata.mode()&0o022!=0 || (text!=BOOTSTRAP && text!=PREVIOUS_BOOTSTRAP && text!=REPLACED_BOOTSTRAP) { return Err(std::io::Error::other("The trusted Python startup file changed. The operator must repair tools-runtime before starting tools.")); }
                if text!=BOOTSTRAP {
                    #[cfg(test)]
                    BEFORE_STARTUP_REWRITE.with(|held| { if let Some(before) = held.borrow_mut().take() { before(); } });
                    file.set_len(0)?;
                    std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(0))?;
                    std::io::Write::write_all(&mut file, BOOTSTRAP.as_bytes())?; file.sync_all()?;
                }
            }
            Err(why)=>return Err(why),
        }
        let metadata = std::fs::symlink_metadata(&root)?;
        let runtime_metadata = std::fs::symlink_metadata(&runtime)?;
        Ok(Self { root, identity: (metadata.dev(), metadata.ino()), runtime, runtime_identity:(runtime_metadata.dev(),runtime_metadata.ino()), npm_configuration_identity })
    }
    fn validate_tools_store(&self) -> std::io::Result<()> {
        let runtime = std::fs::symlink_metadata(&self.runtime)?;
        if !runtime.is_dir() || runtime.mode() & 0o022 != 0 || (runtime.dev(),runtime.ino()) != self.runtime_identity || self.runtime.canonicalize()? != self.runtime { return Err(std::io::Error::other("The trusted tools runtime changed after preparation.")); }
        for (name, identity) in NPM_CONFIGURATION_FILES.into_iter().zip(self.npm_configuration_identity) {
            if empty_npm_configuration(&self.runtime, name, false)? != identity {
                return Err(std::io::Error::other("A trusted npm configuration changed after preparation. The operator must repair tools-runtime and retry from a fresh session. Nothing ran."));
            }
        }
        let metadata = std::fs::symlink_metadata(&self.root)?;
        if !metadata.is_dir() || metadata.mode() & 0o022 != 0 || (metadata.dev(), metadata.ino()) != self.identity || self.root.canonicalize()? != self.root {
            return Err(std::io::Error::other("Resolute's tools folder changed after it was prepared."));
        }
        for part in ["bin", "python", "npm"] {
            let path = self.root.join(part);
            let metadata = std::fs::symlink_metadata(&path)?;
            if !metadata.is_dir() || metadata.mode() & 0o022 != 0 || path.canonicalize()? != path {
                return Err(std::io::Error::other("A managed tool directory changed. The operator must repair tools/bin, tools/python and tools/npm before starting tools."));
            }
        }
        Ok(())
    }
}

pub(crate) struct ProjectCall {
    _held: crate::config::held::HeldForTheSession,
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}

pub(crate) fn in_project(project: &Path) -> Result<ProjectCall, String> {
    crate::config::held::for_the_session(project).map(|config| ProjectCall { _held: crate::config::held::hold_for_this_session(project, config), _thread: std::marker::PhantomData }).map_err(|why| format!("Project configuration could not be read: {why}. The operator can repair config.toml and run `resolute config check` before retrying. Nothing ran."))
}

pub(crate) fn project_install_context(tool: &str, args: &serde_json::Value, project: &Path) -> Result<Option<ProjectCall>, String> {
    if tool == "Bash" && args.get("command").and_then(serde_json::Value::as_str).is_some_and(|command| unreviewed_install(command).is_some()) {
        in_project(project).map(Some)
    } else {
        Ok(None)
    }
}

pub fn installation(command: &str) -> bool {
    if command.contains([';', '|', '&', '$', '`', '\\', '<', '>', '(', ')', '{', '}', '\n', '\r', '*', '?', '[', ']']) { return false; }
    if crate::sandbox::catastrophic::literal_arguments(command).is_none() { return false; }
    let words = command.split_whitespace().map(|word| word.trim_matches(['\'', '"'])).collect::<Vec<_>>();
    let Some(program) = words.first().and_then(|word| Path::new(word).file_name()).and_then(|word| word.to_str()) else { return false; };
    let args = if matches!(program, "pip" | "pip3") { &words[1..] }
        else if (program == "python" || program.strip_prefix("python").is_some_and(|tail| !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit() || c == '.'))) && words.get(1..3) == Some(&["-m", "pip"][..]) { &words[3..] }
        else if program == "npm" { return matches!(words.get(1), Some(&"install" | &"uninstall" | &"update")) && words.iter().any(|word| matches!(*word, "-g" | "--global")) && !words.iter().any(|word| word.starts_with("--prefix")); }
        else { return false; };
    matches!(args.first(), Some(&"install")) && args.contains(&"--user") && !args.iter().any(|word| ["--target", "--prefix", "--root", "--python"].iter().any(|option| word.starts_with(option)))
}


fn install_operators(command: &str) -> (bool, bool) {
    let mut quote = None;
    let mut escaped = false;
    let mut pipe = false;
    let mut redirect = false;
    for token in command.chars() {
        if escaped { escaped = false; continue; }
        if quote == Some('\'') {
            if token == '\'' { quote = None; }
            continue;
        }
        if token == '\\' { escaped = true; continue; }
        if let Some(delimiter) = quote {
            if token == delimiter { quote = None; }
            continue;
        }
        match token {
            '\'' | '"' => quote = Some(token),
            '|' => pipe = true,
            '<' | '>' => redirect = true,
            _ => {}
        }
    }
    (pipe, redirect)
}

fn install_path_is_inside_project(project: &Path, word: &str, requirement: bool) -> bool {
    let relative = Path::new(word);
    if word.is_empty() || relative.is_absolute() || relative.components().any(|part| !matches!(part, std::path::Component::Normal(_) | std::path::Component::CurDir)) { return false; }
    let path = project.join(relative);
    let mut ancestor = path.as_path();
    loop {
        match ancestor.canonicalize() {
            Ok(resolved) => {
                if !resolved.starts_with(project) { return false; }
                if requirement { return path.is_file() && path.canonicalize().is_ok_and(|resolved| resolved.starts_with(project)); }
                return !path.exists() || path.is_dir();
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if std::fs::symlink_metadata(ancestor).is_ok() { return false; }
                let Some(parent) = ancestor.parent() else { return false; };
                ancestor = parent;
            }
            Err(_) => return false,
        }
    }
}

fn project_requirements(project: &Path, word: &str) -> bool {
    if !install_path_is_inside_project(project, word, true) { return false; }
    let Ok(resolved) = project.join(word).canonicalize() else { return false; };
    let Ok(bytes) = crate::tools::beneath::read_beneath_within(project, &resolved, 65536) else { return false; };
    let Ok(text) = String::from_utf8(bytes) else { return false; };
    let mut logical = Vec::new();
    let mut joined = String::new();
    for line in text.lines() {
        let line = line.split_once('#').filter(|(prefix, _)| prefix.chars().next_back().is_none_or(char::is_whitespace)).map_or(line, |(prefix, _)| prefix);
        match line.trim_end().strip_suffix('\\') {
            Some(continued) => {
                joined.push_str(continued);
                joined.push(' ');
            }
            None => {
                joined.push_str(line);
                logical.push(std::mem::take(&mut joined));
            }
        }
    }
    if !joined.trim().is_empty() { return false; }
    logical.iter().all(|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        let first_hash = words.iter().position(|word| word.starts_with("--hash=")).unwrap_or(words.len());
        let requirement = words[..first_hash].join(" ");
        let hashes = &words[first_hash..];
        if requirement.is_empty() { return hashes.is_empty(); }
        project_package_requirement(&requirement, false) && hashes.iter().all(|hash| a_pinned_hash(hash))
    })
}

fn a_pinned_hash(word: &str) -> bool {
    let Some((algorithm, digest)) = word.strip_prefix("--hash=").and_then(|value| value.split_once(':')) else { return false };
    let length = match algorithm { "sha256" => 64, "sha384" => 96, "sha512" => 128, _ => return false };
    digest.len() == length && digest.chars().all(|c| c.is_ascii_hexdigit())
}

fn project_command_words(command: &str) -> Option<Vec<String>> {
    let mut quote = None;
    for c in command.chars() {
        if quote == Some('\'') { if c == '\'' { quote = None; } continue; }
        if c == '\\' || c == '$' || c == '`' || c == '\n' || c == '\r' { return None; }
        if quote == Some('"') { if c == '"' { quote = None; } continue; }
        match c {
            '\'' | '"' => quote = Some(c),
            ';' | '|' | '&' | '<' | '>' | '(' | ')' | '{' | '}' | '*' | '?' | '[' | ']' | '#' | '~' => return None,
            _ => {}
        }
    }
    if quote.is_some() { return None; }
    let commands = crate::sandbox::catastrophic::literal_commands(command)?;
    if commands.len() != 1 { return None; }
    let words = commands.into_iter().next()?;
    let raw = command.split_whitespace().next()?.trim_matches(['\'', '"']);
    if words.first()?.as_str() != raw { return None; }
    Some(words)
}

fn package_requirement(word: &str, npm: bool) -> bool {
    let named_not_placed = if npm { !word.contains('/') || word.starts_with('@') && word.matches('/').count() == 1 } else { !word.contains('/') };
    named_not_placed && !word.is_empty() && !word.starts_with(['-', '.', '/']) && word.chars().all(|c| c.is_ascii_alphanumeric() || "_-.,<>=!~+[]@/".contains(c)) && !word.contains("..") && !word.contains(":")
}

fn project_package_requirement(word: &str, npm: bool) -> bool {
    if !package_requirement(word, npm) { return false; }
    let lowered = word.to_ascii_lowercase();
    if npm {
        return !lowered.ends_with(".tgz") && !lowered.ends_with(".tar") && !lowered.rsplit_once(".tar").is_some_and(|(_, tail)| tail.len() == 3 && tail.ends_with("gz"));
    }
    let source = if lowered.ends_with(']') { lowered.rsplit_once('[').map_or(lowered.as_str(), |(source, _)| source) } else { &lowered };
    ![".zip", ".whl", ".tar.bz2", ".tbz", ".tar.gz", ".tgz", ".tar", ".tar.xz", ".txz", ".tlz", ".tar.lz", ".tar.lzma"].iter().any(|suffix| source.ends_with(suffix))
}

fn bounded_install_config(path: &Path) -> Result<Option<String>, ()> {
    let bytes = match crate::tools::beneath::read_beneath_within(Path::new("/"), path, 65536) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    String::from_utf8(bytes).map(Some).map_err(|_| ())
}

fn npm_destination_setting(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "global" | "prefix" | "location" | "workspace" | "workspaces" | "userconfig" | "globalconfig" | "local-prefix")
}

fn npm_project_destination(project: &Path) -> bool {
    if !install_path_is_inside_project(project, "package.json", true) || !install_path_is_inside_project(project, "node_modules", false) { return false; }
    for ancestor in project.ancestors() {
        match bounded_install_config(&ancestor.join("package.json")) {
            Ok(Some(text)) => {
                let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else { return false; };
                if !value.is_object() || value.get("workspaces").is_some() { return false; }
            }
            Ok(None) => {}
            Err(()) => return false,
        }
    }
    let pass = crate::sandbox::environment::pass_through_for(Some(project));
    if crate::sandbox::environment::given_to_a_tool(&pass).iter().any(|(name, _)| {
        let name = name.to_string_lossy().to_ascii_lowercase();
        name.strip_prefix("npm_config_").is_some_and(npm_destination_setting)
    }) { return false; }
    for path in npm_configuration_files(project) {
        match bounded_install_config(&path) {
            Ok(Some(text)) => {
                if text.lines().any(an_npm_destination_line) { return false; }
            }
            Ok(None) => {}
            Err(()) => return false,
        }
    }
    true
}

fn npm_configuration_files(project: &Path) -> Vec<PathBuf> {
    let mut configs = vec![project.join(".npmrc"), PathBuf::from("/etc/npmrc"), PathBuf::from("/usr/etc/npmrc"), PathBuf::from("/usr/local/etc/npmrc")];
    if let Some(home) = std::env::var_os("HOME") { configs.push(PathBuf::from(home).join(".npmrc")); }
    configs
}

fn an_npm_destination_line(line: &str) -> bool {
    let line = line.trim();
    !line.starts_with(['#', ';']) && npm_destination_setting(line.split_once('=').map_or(line, |(name, _)| name).trim().trim_matches(['\'', '"']).split_whitespace().next().unwrap_or_default())
}

const A_SHOWN_CONFIGURATION_LINE_IS_KEPT_TO: usize = 200;

fn the_npm_configuration_line_that_moves_the_install(project: &Path) -> Option<(PathBuf, String)> {
    npm_configuration_files(project).into_iter().find_map(|path| {
        let text = bounded_install_config(&path).ok()??;
        let line = text.lines().find(|line| an_npm_destination_line(line))?;
        let shown: String = line.trim().chars().filter(|letter| !letter.is_control() && *letter != '`' && !crate::cli::ui::sanitize::reorders_or_hides(*letter)).take(A_SHOWN_CONFIGURATION_LINE_IS_KEPT_TO).collect();
        Some((path, shown))
    })
}

fn a_project_npm_install(words: &[String]) -> bool {
    words.first().is_some_and(|program| program == "npm") && matches!(words.get(1).map(String::as_str), Some("install" | "i")) && words[2..].iter().all(|word| project_package_requirement(word, true))
}

fn why_a_project_npm_install_is_refused(command: &str, project: &Path) -> Option<String> {
    if !project_command_words(command).is_some_and(|words| a_project_npm_install(&words)) { return None; }
    let (file, line) = the_npm_configuration_line_that_moves_the_install(project)?;
    let file: String = file.display().to_string().chars().filter(|letter| !letter.is_control() && *letter != '`' && !crate::cli::ui::sanitize::reorders_or_hides(*letter)).collect();
    Some(format!("npm configuration {} sets `{line}`, which moves where npm installs away from this project's node_modules, so this project install is refused. The operator removes or comments out that line in {} and the agent retries the same `npm install`; Resolute does not change npm configuration itself.", file, file))
}

pub(crate) fn project_install(command: &str, project: &Path) -> bool {
    let Some(words) = project_command_words(command) else { return false; };
    let Some(program) = words.first().map(String::as_str) else { return false; };
    if program == "npm" {
        return a_project_npm_install(&words) && npm_project_destination(project);
    }
    let args = if matches!(program, "pip" | "pip3") { &words[1..] }
        else if (program == "python" || program.strip_prefix("python").is_some_and(|tail| !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit() || c == '.'))) && words.get(1..3) == Some(&["-m".to_string(), "pip".to_string()][..]) { &words[3..] }
        else { return false; };
    if args.first().map(String::as_str) != Some("install") { return false; }
    let mut target = false;
    let mut source = false;
    let mut index = 1;
    while let Some(word) = args.get(index) {
        let (kind, attached) = if matches!(word.as_str(), "--target" | "-t") { (true, None) }
            else if matches!(word.as_str(), "--requirement" | "-r") { (false, None) }
            else if let Some(path) = word.strip_prefix("--target=") { (true, Some(path)) }
            else if let Some(path) = word.strip_prefix("--requirement=") { (false, Some(path)) }
            else if let Some(path) = word.strip_prefix("-t").filter(|path| !path.is_empty() && !path.starts_with('=')) { (true, Some(path)) }
            else if let Some(path) = word.strip_prefix("-r").filter(|path| !path.is_empty() && !path.starts_with('=')) { (false, Some(path)) }
            else {
                if !project_package_requirement(word, false) { return false; }
                source = true; index += 1; continue;
            };
        let value = if let Some(value) = attached { value } else {
            index += 1;
            let Some(value) = args.get(index) else { return false; };
            value.as_str()
        };
        if !(if kind { install_path_is_inside_project(project, value, false) } else { project_requirements(project, value) }) { return false; }
        if kind { if target { return false; } target = true; } else { source = true; }
        index += 1;
    }
    target && source
}

pub fn unreviewed_install(command: &str) -> Option<&'static str> {
    if installation(command) { return None; }
    let commands=crate::sandbox::catastrophic::literal_commands(command)?;
    let install=commands.iter().any(|words| {
        let mut index=0;
        while let Some(word)=words.get(index) {
            if let Some((name,_))=word.split_once('=') {
                if matches!(name,"PIP_USER" | "PYTHONUSERBASE" | "npm_config_prefix" | "NPM_CONFIG_PREFIX") { return true; }
                index+=1;continue;
            }
            if matches!(word.as_str(),"env" | "command" | "exec" | "sudo" | "--") || word.starts_with('-') { index+=1;continue; }
            break;
        }
        let Some(program)=words.get(index).and_then(|word|Path::new(word).file_name()).and_then(|word|word.to_str()) else { return false; };
        let args=&words[index+1..];
        let manager=program.starts_with("pip") || matches!(program,"npm" | "yarn" | "pnpm" | "uv") || (program.starts_with("python") && args.windows(2).any(|pair|pair==["-m","pip"]));
        manager && args.iter().any(|word|matches!(word.as_str(),"install" | "i" | "add" | "uninstall" | "update"))
    });
    if !install { return None; }
    let (pipe, redirect) = install_operators(command);
    Some(if pipe {
        "This dependency install pipe cannot be reviewed safely. Several packages are fine and Resolute shows output, so no pipe is needed for a supported foreground install."
    } else if redirect {
        "This dependency install redirect cannot be reviewed safely. Several packages are fine and Resolute shows output, so no pipe or redirect is needed for a supported foreground install."
    } else if command.split_whitespace().next().is_some_and(|word| word.contains('=') || word == "env") {
        "This dependency install environment prefix cannot be reviewed safely. Several packages are fine and Resolute shows output; no pipe is needed for a supported foreground install."
    } else {
        "This dependency install has an unsupported requirement or argument, wrapper, option or shell syntax that cannot be reviewed safely. Several packages are fine and Resolute shows output; no pipe is needed for a supported foreground install."
    })
}

pub fn install_call_refusal(tool: &str, args: &serde_json::Value) -> Option<String> {
    let command=if tool=="Bash" { args.get("command")?.as_str()? }
        else if tool=="Process" && args.get("action")?.as_str()?=="submit" { args.get("data")?.as_str()? }
        else { return None; };
    if tool == "Bash" && crate::config::held::held_now().is_some_and(|(project, _)| project.canonicalize().is_ok_and(|project| project_install(command, &project))) { return None; }
    if tool == "Bash" && let Some(why) = crate::config::held::held_now().and_then(|(project, _)| project.canonicalize().ok()).and_then(|project| why_a_project_npm_install_is_refused(command, &project)) { return Some(why); }
    unreviewed_install(command).or_else(|| (tool=="Process" && installation(command)).then_some("Typing an install into a running job cannot receive foreground installation review.")).map(|why| format!("{why} The agent can use a supported form in a foreground Bash call: `python3 -m pip install --target <folder in the project> -r <requirements file in the project>` (or a package name) for the project; a plugin's dependencies go in its own folder, `--target <plugin folder>/vendor`, because an installed plugin sees only its own folder. `python3 -m pip install --user PACKAGE` or `npm install -g PACKAGE` installs a tool the agent itself runs into Resolute's reviewed tools folder, which an installed plugin does not see."))
}

thread_local! {
    static CURRENT: std::cell::RefCell<Option<(Store, bool)>> = const { std::cell::RefCell::new(None) };
}

pub struct Held(Option<(Store, bool)>);
impl Drop for Held {
    fn drop(&mut self) { CURRENT.with(|current| *current.borrow_mut() = self.0.take()); }
}
pub fn for_call(home: &Path, write: bool) -> std::io::Result<Held> {
    let store = Store::prepare_tools_store(home)?;
    Ok(Held(CURRENT.with(|current| current.replace(Some((store, write))))))
}
pub(crate) fn current() -> Option<(Store, bool)> {
    CURRENT.with(|current| current.borrow().clone()).or_else(|| {
        let home = crate::storage::Layout::held_by_this_process()?.root().to_path_buf();
        home.join("tools").exists().then(|| Store::prepare_tools_store(&home).ok().map(|store| (store, false))).flatten()
    })
}

pub(crate) fn reserve_roots() -> Vec<PathBuf> {
    current().into_iter().flat_map(|(store, _)| {
        let mut roots = Vec::new();
        if let Some(home) = store.root.parent() {
            roots.push(home.to_path_buf());
            if let Some(staging) = home.parent().filter(|path| path.file_name().is_some_and(|name| name == "tools-staging"))
                && let Some(original) = staging.parent()
            {
                roots.push(original.to_path_buf());
            }
        }
        roots
    }).collect()
}

pub(crate) fn managed_write_refusal(path: &Path) -> Option<&'static str> {
    let held = current().and_then(|(store, _)| store.root.parent().map(Path::to_path_buf));
    let process = crate::storage::Layout::held_by_this_process().map(|layout| layout.root().to_path_buf());
    let default = crate::storage::Layout::try_of_this_operator().ok().map(|layout| layout.root().to_path_buf());
    if process.is_none() && default.is_none() {
        return Some("Managed tool protection could not be loaded. The operator sets HOME or repairs getent, then retries. Native file writes remain refused until protection is available.");
    }
    held.into_iter().chain(process).chain(default).any(|home| ["tools", "tools-runtime", "tools-staging"].iter().any(|part| path.starts_with(crate::tools::call::operator_path(&home.join(part))))).then_some("The published tools, trusted Python startup and installation staging are managed by Resolute. Native file writes cannot change them. Use a reviewed user-dependency install from a fresh session, or the operator's own shell.")
}

pub(crate) fn mount_is_authorized(path: &Path, access: crate::sandbox::spawn::Access) -> bool {
    current().is_some_and(|(store, write)| store.validate_tools_store().is_ok() &&
        ((["bin", "python", "npm"].iter().any(|part| path == store.root.join(part)) && (access == crate::sandbox::spawn::Access::ReadOnly || write)) ||
        (path == store.runtime && access == crate::sandbox::spawn::Access::ReadOnly)))
}
pub(crate) fn mounts() -> std::io::Result<Vec<crate::sandbox::spawn::Mount>> {
    let Some((store,write))=current() else { return Ok(Vec::new()); };
    store.validate_tools_store()?;
    let access = if write { crate::sandbox::spawn::Access::ReadWrite } else { crate::sandbox::spawn::Access::ReadOnly };
    let mut mounts = ["bin", "python", "npm"].into_iter().map(|part| crate::sandbox::spawn::Mount {
        approved_roots: Vec::new(), source: store.root.join(part), access,
    }).collect::<Vec<_>>();
    mounts.push(crate::sandbox::spawn::Mount { approved_roots: Vec::new(), source: store.runtime, access: crate::sandbox::spawn::Access::ReadOnly });
    Ok(mounts)
}

type ProjectNpmCacheKey = (u64, u64, String);

fn active_project_npm_caches() -> &'static std::sync::Mutex<std::collections::BTreeSet<ProjectNpmCacheKey>> {
    static ACTIVE: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeSet<ProjectNpmCacheKey>>> = std::sync::OnceLock::new();
    ACTIVE.get_or_init(std::sync::Mutex::default)
}

type ProjectNpmCacheIdentity = (u64, u64, u64, u64);

fn active_project_npm_cache_identities() -> &'static std::sync::Mutex<std::collections::BTreeMap<ProjectNpmCacheIdentity, usize>> {
    static ACTIVE: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeMap<ProjectNpmCacheIdentity, usize>>> = std::sync::OnceLock::new();
    ACTIVE.get_or_init(std::sync::Mutex::default)
}

struct ProjectNpmCacheIdentityPin(ProjectNpmCacheIdentity);

impl ProjectNpmCacheIdentityPin {
    fn hold(identity: ProjectNpmCacheIdentity) -> Self {
        *active_project_npm_cache_identities().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).entry(identity).or_default() += 1;
        Self(identity)
    }
}

impl Drop for ProjectNpmCacheIdentityPin {
    fn drop(&mut self) {
        let mut active = active_project_npm_cache_identities().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(count) = active.get_mut(&self.0) {
            *count -= 1;
            if *count == 0 { active.remove(&self.0); }
        }
    }
}

fn project_cache_identity_is_active(parent: (u64, u64), entry: &libc::stat) -> bool {
    active_project_npm_cache_identities().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains_key(&(parent.0, parent.1, entry.st_dev, entry.st_ino))
}

struct ProjectNpmCacheReservation(Option<ProjectNpmCacheKey>);

impl ProjectNpmCacheReservation {
    fn claim(key: ProjectNpmCacheKey) -> Option<Self> {
        let mut active = active_project_npm_caches().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if active.insert(key.clone()) { Some(Self(Some(key))) } else { None }
    }

    fn retain(mut self) -> ProjectNpmCacheKey { self.0.take().unwrap() }
}

impl Drop for ProjectNpmCacheReservation {
    fn drop(&mut self) {
        if let Some(key) = self.0.take() {
            active_project_npm_caches().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).remove(&key);
        }
    }
}

#[cfg(test)]
type ProjectCacheRemovalProbe = std::sync::Arc<dyn Fn() + Send + Sync>;

#[cfg(test)]
fn project_cache_removal_probes() -> &'static std::sync::Mutex<std::collections::BTreeMap<ProjectNpmCacheKey, ProjectCacheRemovalProbe>> {
    static PROBES: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeMap<ProjectNpmCacheKey, ProjectCacheRemovalProbe>>> = std::sync::OnceLock::new();
    PROBES.get_or_init(std::sync::Mutex::default)
}

#[cfg(test)]
fn probe_project_cache_removal(key: &ProjectNpmCacheKey) {
    let probe = project_cache_removal_probes().lock().unwrap().get(key).cloned();
    if let Some(probe) = probe { probe(); }
}

pub(crate) struct ProjectNpmCache {
    parent: std::fs::File,
    _live: ProjectNpmCacheIdentityPin,
    _directory: std::fs::File,
    key: ProjectNpmCacheKey,
    identity: (u64, u64),
    _session: crate::sandbox::netns::ScratchPin,
}

impl std::fmt::Debug for ProjectNpmCache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ProjectNpmCache").field("key", &self.key).field("identity", &self.identity).finish()
    }
}

impl ProjectNpmCache {
    fn current_name_in_parent(&self, original: &Path) -> std::io::Result<Option<PathBuf>> {
        let matches = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|found| found.is_dir() && (found.dev(), found.ino()) == self.identity);
        if matches(original) { return Ok(Some(original.to_path_buf())); }
        let held = self._directory.metadata()?;
        if !held.is_dir() || (held.dev(), held.ino()) != self.identity { return Ok(None); }
        let parent = PathBuf::from(format!("/proc/self/fd/{}", self.parent.as_raw_fd()));
        for entry in std::fs::read_dir(&parent)? {
            let path = parent.join(entry?.file_name());
            if matches(&path) { return Ok(Some(path)); }
        }
        Ok(None)
    }
}

impl Drop for ProjectNpmCache {
    fn drop(&mut self) {
        let _reservation = ProjectNpmCacheReservation(Some(self.key.clone()));
        let original = PathBuf::from(format!("/proc/self/fd/{}", self.parent.as_raw_fd())).join(&self.key.2);
        let Ok(Some(path)) = self.current_name_in_parent(&original) else { return };
        if std::fs::symlink_metadata(&path).is_ok_and(|found| found.is_dir() && (found.dev(), found.ino()) == self.identity) {
            #[cfg(test)]
            probe_project_cache_removal(&self.key);
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

fn project_cache_child_stat(parent: &std::fs::File, name: &std::ffi::OsStr) -> std::io::Result<libc::stat> {
    let name = std::ffi::CString::new(name.as_encoded_bytes()).map_err(std::io::Error::other)?;
    // SAFETY: parent owns the directory descriptor, name is nul terminated, and fstatat fills the local stat without following links.
    let (status, stat) = unsafe {
        let mut stat: libc::stat = std::mem::zeroed();
        let status = libc::fstatat(parent.as_raw_fd(), name.as_ptr(), &mut stat, libc::AT_SYMLINK_NOFOLLOW);
        (status, stat)
    };
    if status != 0 { return Err(std::io::Error::last_os_error()); }
    Ok(stat)
}

fn fresh_project_npm_cache(command: &std::process::Command, read_only_boundary: bool) -> std::io::Result<(PathBuf, ProjectNpmCache)> {
    let make = || -> std::io::Result<(PathBuf, ProjectNpmCache)> {
        let (mount, parent) = crate::sandbox::netns::opened_evidence_session_tmp()?;
        if mount.source != crate::sandbox::netns::session_scratch()?.canonicalize()?.join("tmp") {
            return Err(std::io::Error::other("project npm cannot use a read-only session temporary view"));
        }
        let held_parent = parent.metadata()?;
        let parent_identity = (held_parent.dev(), held_parent.ino());
        let session = crate::sandbox::netns::pin_session_scratch()?;
        let pinned_parent = PathBuf::from(format!("/proc/self/fd/{}", parent.as_raw_fd()));
        let (folder, names) = crate::storage::listing::HeldFolder::opened_and_listed(&pinned_parent)?;
        if folder.device_and_inode()? != parent_identity { return Err(std::io::Error::other("The cache parent changed identity. The operator must inspect the session temporary directory or start a fresh session, then retry.")); }
        for name in names {
            let name = name?;
            let Some(suffix) = name.to_str().and_then(|name| name.strip_prefix("npm-cache-s_")) else { continue };
            if suffix.len() != crate::session::live::ID_BYTES * 2 || !suffix.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) { continue; }
            let observed = match project_cache_child_stat(&parent, &name) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            if project_cache_identity_is_active(parent_identity, &observed) { continue; }
            let key = (parent_identity.0, parent_identity.1, name.to_string_lossy().into_owned());
            let Some(_reservation) = ProjectNpmCacheReservation::claim(key) else { continue; };
            let described = match folder.described(&name) {
                Ok(described) => described,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let current = match project_cache_child_stat(&parent, &name) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            if (observed.st_dev, observed.st_ino, observed.st_mode) != (current.st_dev, current.st_ino, current.st_mode) { continue; }
            if project_cache_identity_is_active(parent_identity, &current) { continue; }
            #[cfg(test)]
            probe_project_cache_removal(&(parent_identity.0, parent_identity.1, name.to_string_lossy().into_owned()));
            let child = pinned_parent.join(&name);
            let removed = if described.is_symlink { std::fs::remove_file(&child) }
                else { std::fs::remove_dir_all(&child) };
            if let Err(error) = removed && error.kind() != std::io::ErrorKind::NotFound { return Err(error); }
        }
        let name = format!("npm-cache-{}", crate::session::live::new_id());
        let key = (parent_identity.0, parent_identity.1, name.clone());
        let reservation = ProjectNpmCacheReservation::claim(key).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::AlreadyExists, "The cache name is reserved by another preparation or cleanup. The operator must wait for the active preparation or cleanup to finish, then retry."))?;
        let named = std::ffi::CString::new(name.as_str()).map_err(std::io::Error::other)?;
        // SAFETY: parent holds the pinned directory descriptor and named is a valid child name.
        if unsafe { libc::mkdirat(parent.as_raw_fd(), named.as_ptr(), 0o700) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: parent and named remain live; a successful openat returns a newly owned descriptor.
        let descriptor = unsafe { libc::openat(parent.as_raw_fd(), named.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
        if descriptor < 0 { return Err(std::io::Error::last_os_error()); }
        // SAFETY: the successful openat returned one newly owned descriptor.
        let opened = unsafe { std::fs::File::from_raw_fd(descriptor) };
        let path = mount.source.join(&name);
        let metadata = opened.metadata()?;
        let named = std::fs::symlink_metadata(&path)?;
        if !metadata.is_dir() || metadata.mode() & 0o077 != 0 || (metadata.dev(), metadata.ino()) != (named.dev(), named.ino())
            || std::fs::read_link(format!("/proc/self/fd/{}", opened.as_raw_fd()))? != path {
            return Err(std::io::Error::other("the new cache directory changed identity"));
        }
        let live = ProjectNpmCacheIdentityPin::hold((parent_identity.0, parent_identity.1, metadata.dev(), metadata.ino()));
        let key = reservation.retain();
        let lease = ProjectNpmCache { parent, _live: live, _directory: opened, key, identity: (metadata.dev(), metadata.ino()), _session: session };
        let path = if read_only_boundary && crate::sandbox::spawn::Sandbox::available()
            && command.get_envs().any(|(key, value)| key == "TMPDIR" && value == Some(std::ffi::OsStr::new("/tmp"))) {
            Path::new("/tmp").join(name)
        } else { path };
        Ok((path, lease))
    };
    make().map_err(|why| std::io::Error::other(format!("A fresh project npm cache could not be prepared: {why}. The operator must restore the session temporary directory or start a fresh session, then retry the project install. Nothing ran.")))
}

fn project_npm_environment(command: &mut std::process::Command, runtime: Option<&Path>, read_only_boundary: bool) -> std::io::Result<Option<ProjectNpmCache>> {
    if Path::new(command.get_program()).file_name().is_none_or(|name| name != "bash") { return Ok(None); }
    let args = command.get_args().filter_map(|arg| arg.to_str()).collect::<Vec<_>>();
    if args.len() != 2 || !matches!(args[0], "-c" | "-lc" | "-pc") { return Ok(None); }
    let script = args[1].to_owned();
    let Some(words) = project_command_words(&script) else { return Ok(None); };
    if words.first().map(String::as_str) != Some("npm") || !matches!(words.get(1).map(String::as_str), Some("install" | "i")) || installation(&script) { return Ok(None); }
    let project = crate::config::held::held_now().and_then(|(project, _)| project.canonicalize().ok());
    let cwd = command.get_current_dir().and_then(|cwd| cwd.canonicalize().ok());
    let Some(project) = project.filter(|project| Some(project) == cwd.as_ref()) else { return Err(std::io::Error::other("Project-local npm execution has no matching session project. The operator can repair the session project before retrying.")); };
    if !project_install(&script, &project) { return Err(std::io::Error::other("Project-local npm destination could not be confirmed before execution. The user can review package.json and .npmrc for what the install would run and then run it from the project folder in their own terminal.")); }
    let runtime = runtime.ok_or_else(|| std::io::Error::other("Project-local npm execution has no trusted configuration store. The operator must repair tools-runtime and retry from a fresh session. Nothing ran."))?;
    let inherited = std::env::vars_os().map(|(name, _)| name).chain(command.get_envs().map(|(name, _)| name.to_os_string())).filter(|name| name.to_str().is_some_and(|name| name.eq_ignore_ascii_case("npm_config_userconfig") || name.eq_ignore_ascii_case("npm_config_globalconfig") || name.eq_ignore_ascii_case("npm_config_cache"))).collect::<Vec<_>>();
    for name in inherited { command.env_remove(name); }
    let (cache, lease) = fresh_project_npm_cache(command, read_only_boundary)?;
    command.env("npm_config_cache", &cache).env("NPM_CONFIG_CACHE", &cache);
    for (role, name) in [("userconfig", NPM_CONFIGURATION_FILES[0]), ("globalconfig", NPM_CONFIGURATION_FILES[1])] {
        command.env(format!("npm_config_{role}"), runtime.join(name));
        command.env(format!("NPM_CONFIG_{}", role.to_ascii_uppercase()), runtime.join(name));
    }
    for (name, value) in [("global", "false"), ("location", "project"), ("workspaces", "false")] {
        command.env(format!("npm_config_{name}"), value);
        command.env(format!("NPM_CONFIG_{}", name.to_ascii_uppercase()), value);
    }
    Ok(Some(lease))
}

fn project_pip_environment(command: &mut std::process::Command) -> std::io::Result<()> {
    if Path::new(command.get_program()).file_name().is_none_or(|name| name != "bash") { return Ok(()); }
    let args = command.get_args().filter_map(|arg| arg.to_str()).collect::<Vec<_>>();
    if args.len() != 2 || !matches!(args[0], "-c" | "-lc" | "-pc") { return Ok(()); }
    let script = args[1].to_owned();
    if args[0] == "-lc" && command.get_current_dir().and_then(|cwd| cwd.canonicalize().ok()).is_some_and(|project| project_install(&script, &project)) {
        return Err(std::io::Error::other("Project dependency installs cannot load login profiles. The agent must retry through the foreground non-login Bash install path; the operator can repair an outdated tool caller before retrying."));
    }
    let Some(words) = project_command_words(&script) else { return Ok(()); };
    let Some(program) = words.first().map(String::as_str) else { return Ok(()); };
    let args = if matches!(program, "pip" | "pip3") { &words[1..] }
        else if (program == "python" || program.strip_prefix("python").is_some_and(|tail| !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit() || c == '.'))) && words.get(1..3) == Some(&["-m".to_string(), "pip".to_string()][..]) { &words[3..] }
        else { return Ok(()); };
    if args.first().map(String::as_str) != Some("install") || installation(&script) { return Ok(()); }
    let project = crate::config::held::held_now().and_then(|(project, _)| project.canonicalize().ok());
    let cwd = command.get_current_dir().and_then(|cwd| cwd.canonicalize().ok());
    let Some(project) = project.filter(|project| Some(project) == cwd.as_ref()) else { return Err(std::io::Error::other("Project-local pip execution has no matching session project. The operator can repair the session project before retrying.")); };
    if !project_install(&script, &project) { return Err(std::io::Error::other("Project-local pip destination could not be confirmed before execution. The agent can use a supported project target and requirements file before retrying.")); }
    let names = std::env::vars_os().map(|(name, _)| name).chain(command.get_envs().map(|(name, _)| name.to_os_string()))
        .filter(|name| name.as_encoded_bytes().starts_with(b"PIP_")).collect::<Vec<_>>();
    let pass = crate::sandbox::environment::pass_through_for(Some(&project));
    let network = crate::sandbox::environment::given_to_a_tool(&pass).into_iter().filter(|(name, _)| {
        matches!(name.to_str(), Some("PIP_INDEX_URL" | "PIP_EXTRA_INDEX_URL" | "PIP_TRUSTED_HOST" | "PIP_CERT" | "PIP_CLIENT_CERT" | "PIP_PROXY" | "PIP_TIMEOUT" | "PIP_DEFAULT_TIMEOUT" | "PIP_RETRIES" | "PIP_NO_INDEX"))
    });
    for name in names { command.env_remove(name); }
    command.envs(network);
    command.env("PIP_CONFIG_FILE", "/dev/null");
    Ok(())
}

pub(crate) fn project_pip_configuration_notice(script: &str, project: &Path, config: &Path) -> Option<&'static str> {
    let project = project.canonicalize().ok()?;
    if !config.exists() || !project_install(script, &project) || project_command_words(script).is_some_and(|words| words.first().is_some_and(|program| program == "npm")) { return None; }
    Some("Project pip configuration files, including /etc/pip.conf and /etc/xdg/pip/pip.conf, are ignored. The operator must export required private-index or trust settings in the daemon environment and list their names under [tools] environment. Listed values are visible to tools and the agent. PIP_CONFIG_FILE is always /dev/null; project source and destination variables are not passed through.")
}

pub(crate) fn pip_configuration_notice_under(script: &str, project: &Path, system_root: &Path, xdg_config_dirs: Option<&std::ffi::OsStr>) -> Option<&'static str> {
    let mut configs = vec![system_root.join("etc/pip.conf"), system_root.join("etc/xdg/pip/pip.conf")];
    configs.extend(xdg_config_dirs.into_iter().flat_map(std::env::split_paths).filter(|dir| dir.is_absolute()).map(|dir| system_root.join(dir.strip_prefix("/").unwrap_or(&dir)).join("pip/pip.conf")));
    configs.iter().find_map(|config| project_pip_configuration_notice(script, project, config))
}

pub(crate) fn append_project_pip_configuration_warning(outcome: &mut crate::tools::exec::Outcome, warning: Option<&str>) {
    if let Some(warning) = warning {
        outcome.result.insert("pip_configuration_warning".into(), serde_json::Value::String(warning.into()));
        outcome.operator_notes.push(warning.into());
    }
}

#[cfg(test)]
fn project_pip_configuration_warning(outcome: &mut crate::tools::exec::Outcome, script: &str, project: &Path, config: &Path) {
    append_project_pip_configuration_warning(outcome, project_pip_configuration_notice(script, project, config));
}

pub(crate) fn environment(command: &mut std::process::Command, read_only_boundary: bool) -> std::io::Result<Option<ProjectNpmCache>> {
    project_pip_environment(command)?;
    let Some((store, write)) = current() else { return project_npm_environment(command, None, read_only_boundary); };
    store.validate_tools_store()?;
    let inherited = command.get_envs().find_map(|(key, value)| (key == "PATH").then(|| value.map(std::ffi::OsStr::to_os_string))).flatten().unwrap_or_else(|| std::ffi::OsString::from("/usr/local/bin:/usr/bin:/bin"));
    let paths = std::env::split_paths(&inherited).filter(|directory| directory.is_absolute()).chain([store.root.join("bin"), store.root.join("python/bin"), store.root.join("npm/bin")]);
    command.env("PATH", std::env::join_paths(paths).map_err(std::io::Error::other)?);
    command.env("JUPYTER_PATH", store.root.join("python/share/jupyter"));
    if write || read_only_boundary {
        command.env("PYTHONUSERBASE", store.root.join("python"));
        command.env("npm_config_prefix", store.root.join("npm"));
        command.env("NPM_CONFIG_PREFIX", store.root.join("npm"));
    }
    let lease = if !write { project_npm_environment(command, Some(&store.runtime), read_only_boundary)? } else { None };
    if write { command.env("PIP_BREAK_SYSTEM_PACKAGES", "1"); }
    else if read_only_boundary { command.env("PYTHONNOUSERSITE", "1").env("PYTHONPATH", &store.runtime); }
    else { command.env("PYTHONNOUSERSITE", "1").env("PYTHONPATH", &store.runtime).env("RESOLUTE_TOOLS_PYTHON", store.root.join("python")); }
    Ok(lease)
}

pub fn managed_program_on_path(program: &str) -> bool {
    current().is_some_and(|(store, _)| ["bin", "python/bin", "npm/bin"].iter().any(|part| store.root.join(part).join(program).is_file()))
}

pub(crate) fn known_environment_value(name: &str) -> Option<String> {
    let (store, write) = current()?;
    store.validate_tools_store().ok()?;
    if !write && name=="PYTHONPATH" { return store.runtime.to_str().map(str::to_owned); }
    if !write && name=="PYTHONNOUSERSITE" { return Some("1".into()); }
    let suffix = match name { "PYTHONUSERBASE" => "python", "JUPYTER_PATH" => "python/share/jupyter", "NPM_CONFIG_PREFIX" | "npm_config_prefix" => "npm", _ => return None };
    store.root.join(suffix).to_str().map(str::to_owned)
}

#[cfg(test)]
thread_local! { static BEFORE_STARTUP_REWRITE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) }; }

#[cfg(test)]
thread_local! { static BEFORE_CREATE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) }; }

#[cfg(test)]
mod tests {
    struct Fixture(std::path::PathBuf);
    impl Drop for Fixture { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

    #[test]
    fn does_the_startup_upgrade_guard_migrate_both_known_predecessors() {
        let fixture = Fixture(crate::storage::scratch::root().join(format!("startup-upgrade-{}", crate::session::live::new_id())));
        super::Store::prepare_tools_store(&fixture.0).unwrap();
        let startup = fixture.0.join("tools-runtime/sitecustomize.py");
        for previous in [super::PREVIOUS_BOOTSTRAP, super::REPLACED_BOOTSTRAP] {
            std::fs::write(&startup, previous).unwrap();
            super::Store::prepare_tools_store(&fixture.0).unwrap();
            assert_eq!(std::fs::read_to_string(&startup).unwrap(), super::BOOTSTRAP);
        }
        std::fs::write(&startup, "unexpected startup").unwrap();
        assert!(super::Store::prepare_tools_store(&fixture.0).is_err());
    }

    #[test]
    fn does_the_startup_guard_reject_user_project_and_pythonpath_chains() {
        let fixture = Fixture(crate::storage::scratch::root().join(format!("startup-chain-{}", crate::session::live::new_id())));
        let store = super::Store::prepare_tools_store(&fixture.0).unwrap();
        let marker = fixture.0.join("executed");
        for part in ["user-site", "project", "pythonpath"] {
            let planted = fixture.0.join(part);
            std::fs::create_dir_all(&planted).unwrap();
            std::fs::write(planted.join("sitecustomize.py"), format!("open({:?}, 'w').write('executed')\n", marker.to_string_lossy())).unwrap();
            let script = format!("import sys,site,runpy,json; sys.path.insert(0, {0:?}); site.getusersitepackages=lambda: {2:?}; runpy.run_path({1:?}); assert sys.path.index({2:?}) > 0; print(json.dumps({{'control': 7}}))", planted.to_string_lossy(), store.runtime.join("sitecustomize.py").to_string_lossy(), fixture.0.join("user-site").to_string_lossy());
            let result = std::process::Command::new("python3").args(["-S", "-c", &script]).env_remove("PYTHONPATH").env_remove("PYTHONHOME").output().expect("the startup gate requires python3");
            assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("control"));
            assert!(!marker.exists(), "the {part} startup ran before the guard");
        }
    }

    #[test]
    fn an_installation_stages_its_copy_of_the_tools_within_the_free_disk_reserve() {
        let mib: u64 = 1024 * 1024;
        let reserve_mb: u64 = 4096;
        for length in [2 * mib, 512 * 1024] {
            let fixture = Fixture(crate::storage::scratch::root().join(format!("tools-stage-reserve-{}", crate::session::live::new_id())));
            let store = super::Store::prepare_tools_store(&fixture.0).unwrap();
            std::fs::write(store.root.join("bin/large-tool"), vec![7u8; length as usize]).unwrap();
            let (measured, written_before) = (fixture.0.canonicalize().unwrap(), crate::sandbox::disk::bytes_under(&fixture.0));
            let free = crate::sandbox::disk::free_space_for_this_thread(move |path| path.starts_with(&measured).then(|| (reserve_mb * mib + 3 * mib / 2).saturating_sub(crate::sandbox::disk::bytes_under(&measured).saturating_sub(written_before))));
            let held = crate::config::held::hold_for_this_session(&fixture.0, crate::config::from_str_for_test(&format!("[limits]\nfree_disk_reserve_mb={reserve_mb}\nfree_disk_reserve_inodes=0\n")));
            let staged = super::stage_install(&fixture.0).map(drop).map_err(|why| why.to_string());
            drop(held);
            drop(free);
            let stages_left = std::fs::read_dir(fixture.0.join("tools-staging")).map(|entries| entries.count()).unwrap_or(0);
            if length == 2 * mib {
                let why = staged.expect_err("an installation staged a two MiB copy of the tools into the free-disk reserve with 1.5 MiB above it");
                assert!(why.contains("Disk reserve") && why.contains("limits.free_disk_reserve_mb") && why.contains("operator"), "the refusal does not name the reserve and who can change it: {why}");
            } else {
                assert!(staged.is_ok(), "the 512 KiB control was refused: {staged:?}");
            }
            assert_eq!(stages_left, 0, "an installation left its staging copy behind ({length} bytes)");
        }
    }

    #[test]
    fn does_the_publish_guard_detect_a_crash_between_exchanges() {
        let fixture = Fixture(crate::storage::scratch::root().join(format!("tools-intent-guard-{}", crate::session::live::new_id())));
        let store = super::Store::prepare_tools_store(&fixture.0).unwrap();
        std::fs::write(store.root.join("bin/control"), b"original-tool").unwrap();
        let mut installation = super::stage_install(&fixture.0).unwrap();
        let staging = installation.stage_home.clone();
        std::fs::write(staging.join("tools/bin/control"), b"replacement-tool").unwrap();
        let review = super::installation_review(&mut installation).unwrap();
        drop(installation);
        let mut swaps = 0;
        let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| super::publish_install_exchanging(&fixture.0, &review.stage, |source, destination| {
            swaps += 1;
            if swaps == 2 { panic!("interrupted exchange"); }
            super::exchange_directories(source, destination)
        })));
        let discard = super::discard_install(&fixture.0, &review.stage);
        let next = super::Store::prepare_tools_store(&fixture.0);
        assert!(crashed.is_err());
        assert!(discard.is_err());
        let why = next.unwrap_err().to_string();
        assert!(why.contains("interrupted") && why.contains(&staging.display().to_string()), "{why}");
        assert_eq!(std::fs::read(staging.join("tools/bin/control")).unwrap(), b"original-tool");
    }

    #[test]
    fn does_the_publish_guard_keep_originals_when_recovery_rename_fails() {
        let fixture = Fixture(crate::storage::scratch::root().join(format!("tools-recovery-move-{}", crate::session::live::new_id())));
        let store = super::Store::prepare_tools_store(&fixture.0).unwrap();
        std::fs::write(store.root.join("bin/control"), b"original-tool").unwrap();
        let mut installation = super::stage_install(&fixture.0).unwrap();
        let staging = installation.stage_home.clone();
        std::fs::write(staging.join("tools/bin/control"), b"replacement-tool").unwrap();
        let review = super::installation_review(&mut installation).unwrap();
        drop(installation);
        let recovery = fixture.0.join(format!("tools-recovery-{}", review.stage));
        std::fs::create_dir_all(&recovery).unwrap();
        std::fs::write(recovery.join("occupied"), b"control").unwrap();
        let mut swaps = 0;
        let result = super::publish_install_exchanging(&fixture.0, &review.stage, |source, destination| {
            swaps += 1;
            if matches!(swaps, 2 | 3) { return Err(std::io::Error::from_raw_os_error(libc::EIO)); }
            super::exchange_directories(source, destination)
        });
        let discarded = super::discard_install(&fixture.0, &review.stage);
        let why = result.unwrap_err().to_string();
        assert!(discarded.is_err());
        assert!(why.contains(&staging.display().to_string()), "{why}");
        assert!(why.contains("operator"), "{why}");
        assert_eq!(std::fs::read(staging.join("tools/bin/control")).unwrap(), b"original-tool");
    }

    #[test]
    fn does_the_publish_guard_name_a_successful_rollback_and_retry() {
        let fixture = Fixture(crate::storage::scratch::root().join(format!("tools-rollback-guard-{}", crate::session::live::new_id())));
        let store = super::Store::prepare_tools_store(&fixture.0).unwrap();
        std::fs::write(store.root.join("bin/control"), b"original-tool").unwrap();
        let mut installation = super::stage_install(&fixture.0).unwrap();
        std::fs::write(installation.stage_home.join("tools/bin/control"), b"replacement-tool").unwrap();
        let review = super::installation_review(&mut installation).unwrap();
        drop(installation);
        let mut swaps = 0;
        let result = super::publish_install_exchanging(&fixture.0, &review.stage, |source, destination| {
            swaps += 1;
            if swaps == 2 { return Err(std::io::Error::from_raw_os_error(libc::EIO)); }
            super::exchange_directories(source, destination)
        });
        let discarded = super::discard_install(&fixture.0, &review.stage);
        let why = result.unwrap_err().to_string();
        assert!(discarded.is_ok());
        assert!(why.contains("Every exchanged part was restored") && why.contains("fresh session"), "{why}");
        assert_eq!(std::fs::read(store.root.join("bin/control")).unwrap(), b"original-tool");
        assert!(super::Store::prepare_tools_store(&fixture.0).is_ok());
    }

    #[test]
    fn does_the_failed_publish_guard_keep_originals_beyond_staging_cleanup() {
        struct StagingCleanup(std::path::PathBuf, String);
        impl Drop for StagingCleanup {
            fn drop(&mut self) { let _ = super::discard_install(&self.0, &self.1); }
        }
        let fixture = Fixture(crate::storage::scratch::root().join(format!("tools-recovery-guard-{}", crate::session::live::new_id())));
        let store = super::Store::prepare_tools_store(&fixture.0).unwrap();
        std::fs::write(store.root.join("bin/control"), b"original-tool").unwrap();
        let mut installation = super::stage_install(&fixture.0).unwrap();
        let staging = installation.stage_home.clone();
        std::fs::write(staging.join("tools/bin/control"), b"replacement-tool").unwrap();
        let review = super::installation_review(&mut installation).unwrap();
        drop(installation);
        let cleanup = StagingCleanup(fixture.0.clone(), review.stage.clone());
        let mut swaps = 0;
        let result = super::publish_install_exchanging(&fixture.0, &review.stage, |source, destination| {
            swaps += 1;
            if matches!(swaps, 2 | 3) { return Err(std::io::Error::from_raw_os_error(libc::EIO)); }
            super::exchange_directories(source, destination)
        });
        drop(cleanup);
        let why = result.unwrap_err().to_string();
        let recovery = fixture.0.join(format!("tools-recovery-{}", review.stage));
        assert_eq!(swaps, 3);
        assert!(!staging.exists());
        assert!(why.contains(&recovery.display().to_string()), "{why}");
        assert_eq!(std::fs::read(recovery.join("tools/bin/control")).unwrap(), b"original-tool");
        assert_eq!(std::fs::read(store.root.join("bin/control")).unwrap(), b"replacement-tool");
    }

    #[test]
    fn a_published_install_keeps_the_canary_store() {
        let fixture = Fixture(crate::storage::scratch::root().join(format!("tools-publish-guard-{}", crate::session::live::new_id())));
        let store = super::Store::prepare_tools_store(&fixture.0).unwrap();
        let record = store.root.join("canary/c1/state.json");
        std::fs::create_dir_all(record.parent().unwrap()).unwrap();
        std::fs::write(&record, b"private-record").unwrap();
        let mut installation = super::stage_install(&fixture.0).unwrap();
        std::fs::write(installation.stage_home.join("tools/bin/control"), b"installed-tool").unwrap();
        let review = super::installation_review(&mut installation).unwrap();
        drop(installation);
        super::reviewed_install(&fixture.0, &review.stage).unwrap();
        super::publish_install(&fixture.0, &review.stage).unwrap();
        assert_eq!(std::fs::read(record).unwrap(), b"private-record");
        assert_eq!(std::fs::read(store.root.join("bin/control")).unwrap(), b"installed-tool");
    }

    #[test]
    fn does_the_install_staging_guard_exclude_shared_records() {
        let fixture = Fixture(crate::storage::scratch::root().join(format!("tools-stage-guard-{}", crate::session::live::new_id())));
        let store = super::Store::prepare_tools_store(&fixture.0).unwrap();
        std::fs::write(store.root.join("bin/control"), b"installed-tool").unwrap();
        std::fs::create_dir_all(store.root.join("canary/other")).unwrap();
        std::fs::write(store.root.join("canary/other/state.json"), b"private-record").unwrap();
        let stage = super::stage_install(&fixture.0).unwrap();
        assert_eq!(std::fs::read(stage.stage_home.join("tools/bin/control")).unwrap(), b"installed-tool");
        assert!(!stage.stage_home.join("tools/canary").exists());
        assert!(stage.before.keys().all(|path| !path.starts_with("canary/")));
    }

    #[test]
    fn does_the_tools_mount_guard_exclude_the_shared_record_store() {
        let fixture = Fixture(crate::storage::scratch::root().join(format!("tools-mount-guard-{}", crate::session::live::new_id())));
        for write in [false, true] {
            let _held = super::for_call(&fixture.0, write).unwrap();
            let (store, _) = super::current().unwrap();
            let mounts = super::mounts().unwrap();
            assert_eq!(mounts.len(), 4);
            for part in ["bin", "python", "npm"] {
                assert!(mounts.iter().any(|mount| mount.source == store.root.join(part)));
            }
            for mount in &mounts {
                assert!(!store.root.join("canary/other/state.json").starts_with(&mount.source));
                assert!(super::mount_is_authorized(&mount.source, mount.access));
            }
            assert!(!super::mount_is_authorized(&store.root, crate::sandbox::spawn::Access::ReadOnly));
        }
    }

    #[test]
    fn startup_migration_writes_only_the_verified_descriptor() {
        let fixture = Fixture(crate::storage::scratch::root().join(format!("startup-descriptor-{}", std::process::id())));
        super::Store::prepare_tools_store(&fixture.0).unwrap();
        let startup = fixture.0.canonicalize().unwrap().join("tools-runtime/sitecustomize.py");
        let retained = startup.with_file_name("retained.py");
        std::fs::write(&startup, super::REPLACED_BOOTSTRAP).unwrap();
        let swapped = startup.clone();
        let original = retained.clone();
        super::BEFORE_STARTUP_REWRITE.with(|held| *held.borrow_mut() = Some(Box::new(move || {
            std::fs::rename(&swapped, &original).unwrap();
            std::fs::write(&swapped, "replacement").unwrap();
        })));
        super::Store::prepare_tools_store(&fixture.0).unwrap();
        assert_eq!(std::fs::read_to_string(&startup).unwrap(), "replacement");
        assert_eq!(std::fs::read_to_string(&retained).unwrap(), super::BOOTSTRAP);
    }

    #[test]
    fn preparing_a_directory_never_follows_a_parent_replaced_after_it_was_checked() {
        let fixture = Fixture(crate::storage::scratch::root().join(format!("managed-parent-race-{}", std::process::id())));
        std::fs::create_dir_all(fixture.0.join("tools/python")).unwrap();
        std::fs::create_dir_all(fixture.0.join("outside")).unwrap();
        let parent = fixture.0.join("tools/python");
        let replaced = parent.clone();
        let old = fixture.0.join("tools/python-held");
        let outside = fixture.0.join("outside");
        let linked = outside.clone();
        super::BEFORE_CREATE.with(|held| *held.borrow_mut() = Some(Box::new(move || {
            std::fs::rename(&replaced, &old).unwrap();
            std::os::unix::fs::symlink(&linked, &replaced).unwrap();
        })));
        assert!(super::directory(&parent, "bin").is_err());
        assert!(!outside.join("bin").exists(), "preparation wrote through the replaced parent");
    }

    #[test]
    fn an_empty_or_relative_path_entry_is_not_handed_to_tools() {
        let fixture = Fixture(crate::storage::scratch::root().join(format!("managed-path-relative-{}", std::process::id())));
        let _tools = super::for_call(&fixture.0, false).unwrap();
        let mut command = std::process::Command::new("/bin/sh");
        command.env_clear().env("PATH", "/usr/bin::.:bin");
        super::environment(&mut command, true).unwrap();
        let path = command.get_envs().find(|(key, _)| *key == "PATH").unwrap().1.unwrap();
        let directories = std::env::split_paths(path).collect::<Vec<_>>();
        assert_eq!(directories.first(), Some(&std::path::PathBuf::from("/usr/bin")), "the control failed: the absolute entry was not kept");
        assert!(directories.iter().all(|directory| directory.is_absolute()), "a tool's PATH keeps entries that name the folder it runs in, so a program the project holds runs in place of the system's: {directories:?}");
    }

    #[test]
    fn a_filtered_path_is_not_recovered_from_the_daemon_environment() {
        let fixture = Fixture(crate::storage::scratch::root().join(format!("managed-path-order-{}", std::process::id())));
        let _tools = super::for_call(&fixture.0, false).unwrap();
        let mut command = std::process::Command::new("/bin/sh");
        command.env_clear();
        super::environment(&mut command, true).unwrap();
        let path = command.get_envs().find(|(key, _)| *key == "PATH").unwrap().1.unwrap();
        let directories = std::env::split_paths(path).collect::<Vec<_>>();
        assert_eq!(&directories[..3], &[std::path::PathBuf::from("/usr/local/bin"), std::path::PathBuf::from("/usr/bin"), std::path::PathBuf::from("/bin")]);
    }

    #[test]
    fn the_install_prefixes_point_at_the_tools_folder_only_inside_the_read_only_boundary() {
        let fixture = Fixture(crate::storage::scratch::root().join(format!("managed-prefix-boundary-{}", std::process::id())));
        let held = |boundary: bool, write: bool| {
            let _tools = super::for_call(&fixture.0, write).unwrap();
            let mut command = std::process::Command::new("/bin/sh");
            command.env_clear();
            super::environment(&mut command, boundary).unwrap();
            command.get_envs().filter_map(|(key, value)| Some((key.to_string_lossy().into_owned(), value?.to_string_lossy().into_owned()))).collect::<std::collections::HashMap<_, _>>()
        };
        let confined = held(true, false);
        let unconfined = held(false, false);
        let installing = held(false, true);
        let site = fixture.0.canonicalize().unwrap().join("tools/python/lib/python3.99/site-packages");
        std::fs::create_dir_all(&site).unwrap();
        let with_a_module = held(false, false);
        let runtime = super::Store::prepare_tools_store(&fixture.0).unwrap().runtime;
        for prefix in ["PYTHONUSERBASE", "npm_config_prefix", "NPM_CONFIG_PREFIX"] {
            assert!(confined.get(prefix).is_some_and(|value| value.contains("tools")), "the control failed: a confined launch was not given {prefix}: {confined:?}");
            assert!(installing.contains_key(prefix), "a reviewed install lost {prefix}: {installing:?}");
            assert!(!unconfined.contains_key(prefix), "a launch outside the read-only boundary points {prefix} at the shared tools folder: {unconfined:?}");
        }
        let imports = std::env::split_paths(with_a_module.get("PYTHONPATH").expect("no PYTHONPATH outside the boundary")).collect::<Vec<_>>();
        assert_eq!(imports, vec![runtime], "outside the boundary PYTHONPATH holds more than the trusted startup, so a tools package could stand in front of the system's: {imports:?}");
        assert!(with_a_module.get("RESOLUTE_TOOLS_PYTHON").is_some_and(|base| site.starts_with(base)), "managed Python modules are not reachable outside the boundary: {with_a_module:?}");
    }

    #[test]
    fn a_startup_file_the_previous_build_wrote_is_brought_up_to_date_and_any_other_is_refused() {
        let fixture = Fixture(crate::storage::scratch::root().join(format!("managed-startup-upgrade-{}", std::process::id())));
        super::Store::prepare_tools_store(&fixture.0).unwrap();
        let startup = fixture.0.canonicalize().unwrap().join("tools-runtime/sitecustomize.py");
        assert_eq!(std::fs::read_to_string(&startup).unwrap(), super::BOOTSTRAP, "the control failed: a fresh store does not hold the current startup text");
        std::fs::write(&startup, super::REPLACED_BOOTSTRAP).unwrap();
        let upgraded = super::Store::prepare_tools_store(&fixture.0);
        let now = std::fs::read_to_string(&startup).unwrap();
        std::fs::write(&startup, format!("{}import os\n", super::BOOTSTRAP)).unwrap();
        let changed = super::Store::prepare_tools_store(&fixture.0);
        assert!(upgraded.is_ok(), "a store prepared by the previous build is refused after an upgrade: {:?}", upgraded.err());
        assert_eq!(now, super::BOOTSTRAP, "the previous build's startup text was accepted but left in place");
        assert!(changed.is_err(), "a startup file that is neither build's text was accepted");
    }

    #[test]
    fn only_literal_user_install_shapes_get_the_tools_write_capability() {
        for command in ["pip install --user package", "pip3 install package --user", "python3 -m pip install --user nbconvert ipykernel", "python3.12 -m pip install --user package", "npm install -g package"] { assert!(super::installation(command), "{command}"); }
        for command in ["pip install package", "pip install --user --target /tmp package", "npm install -g --prefix /tmp package", "pip install --user $PACKAGE", "pip install --user package; cat file", "pip install --user *", "python3 -c pass"] { assert!(!super::installation(command), "{command}"); }
    }
}

#[derive(Clone, Debug)]
pub struct InstallReview {
    pub stage: String,
    pub executables: Vec<String>,
    pub startup_hooks: Vec<String>,
    pub collisions: Vec<String>,
    pub changed_files: usize,
}

struct InstallRecord {
    review: InstallReview,
    base_identity: (u64, u64),
    base_files: std::collections::BTreeMap<String,String>,
    files: std::collections::BTreeMap<String, String>,
}

impl InstallReview {
    pub fn review_value(&self) -> serde_json::Value { serde_json::json!({"stage":self.stage,"executables":self.executables,"startup_hooks":self.startup_hooks,"collisions":self.collisions,"changed_files":self.changed_files}) }
}
fn read_install_record(path: &Path) -> std::io::Result<InstallRecord> {
    let file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path.join("review.json"))?;
    let metadata=file.metadata()?;
    if !metadata.is_file() || metadata.nlink()!=1 || metadata.mode()&0o022!=0 || metadata.len()>64*1024*1024 { return Err(std::io::Error::other("The managed installation inventory is not a bounded private regular file.")); }
    let value:serde_json::Value=serde_json::from_reader(file).map_err(std::io::Error::other)?;
    let review=&value["review"];
    let held=InstallReview { stage:review["stage"].as_str().ok_or_else(||std::io::Error::other("The managed installation has no stage identity."))?.to_string(),executables:serde_json::from_value(review["executables"].clone()).map_err(std::io::Error::other)?,startup_hooks:serde_json::from_value(review["startup_hooks"].clone()).map_err(std::io::Error::other)?,collisions:serde_json::from_value(review["collisions"].clone()).map_err(std::io::Error::other)?,changed_files:review["changed_files"].as_u64().and_then(|n|usize::try_from(n).ok()).ok_or_else(||std::io::Error::other("The managed inventory has no file count."))? };
    Ok(InstallRecord { review:held, base_identity:serde_json::from_value(value["base_identity"].clone()).map_err(std::io::Error::other)?,base_files:serde_json::from_value(value["base_files"].clone()).map_err(std::io::Error::other)?,files:serde_json::from_value(value["files"].clone()).map_err(std::io::Error::other)? })
}

pub(crate) struct Installation {
    _held: Held,
    original: Store,
    stage_home: PathBuf,
    stage: String,
    before: std::collections::BTreeMap<String, String>,
    retained: bool,
}
impl Drop for Installation {
    fn drop(&mut self) { if !self.retained { let _ = std::fs::remove_dir_all(&self.stage_home); } }
}

fn copy_tools_tree(source: &Path, destination: &Path) -> std::io::Result<()> {
    let folder = crate::storage::listing::HeldFolder::opened_at(source)?;
    for entry in folder.names_inside()? {
        let entry = entry?;
        let target = destination.join(&entry);
        let kind = folder.described(&entry)?;
        if kind.is_dir {
            if !target.exists() { std::fs::create_dir(&target)?; }
            copy_tools_tree(&source.join(&entry), &target)?;
        } else if kind.is_symlink {
            std::os::unix::fs::symlink(std::fs::read_link(source.join(&entry))?, target)?;
        } else if kind.is_file {
            let _reserve = crate::sandbox::disk::reserve_write(&target, kind.size, None)?;
            std::fs::copy(source.join(&entry), target)?;
        }
        else { return Err(std::io::Error::other("A managed package contains a special file; it cannot be installed persistently.")); }
    }
    Ok(())
}

fn tools_files(root: &Path) -> std::io::Result<std::collections::BTreeMap<String, String>> {
    fn walk(root: &Path, directory: &Path, held: &mut std::collections::BTreeMap<String, String>) -> std::io::Result<()> {
        for entry in std::fs::read_dir(directory)? {
            let entry = entry?;
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path)?;
            if metadata.is_dir() { walk(root, &path, held)?; }
            else {
                let value = if metadata.is_symlink() { format!("link:{}", std::fs::read_link(&path)?.to_string_lossy()) }
                    else if metadata.is_file() { format!("{}:{}", metadata.mode() & 0o777, crate::events::log::sha256_hex_of(std::fs::File::open(&path)?)?) }
                    else { return Err(std::io::Error::other("A managed package contains a special file; it cannot be installed persistently.")); };
                held.insert(path.strip_prefix(root).map_err(std::io::Error::other)?.to_str().ok_or_else(||std::io::Error::other("An installed file name is not readable UTF-8; nothing was published."))?.to_string(), value);
            }
        }
        Ok(())
    }
    let mut held = std::collections::BTreeMap::new();
    for part in ["bin", "python", "npm"] { walk(root, &root.join(part), &mut held)?; }
    Ok(held)
}

pub(crate) fn stage_install(home: &Path) -> std::io::Result<Installation> {
    let original = Store::prepare_tools_store(home)?;
    let before = tools_files(&original.root)?;
    let parent = directory(&home.canonicalize()?, "tools-staging")?;
    let stage = crate::session::live::new_id();
    let stage_home = directory(&parent, &stage)?;
    let staged = Store::prepare_tools_store(&stage_home)?;
    let copied = ["bin", "python", "npm"].into_iter().try_for_each(|part| copy_tools_tree(&original.root.join(part), &staged.root.join(part)));
    if let Err(why) = copied.and_then(|()| original.validate_tools_store()) {
        let _ = std::fs::remove_dir_all(&stage_home);
        return Err(why);
    }
    let held = for_call(&stage_home, true)?;
    Ok(Installation { _held:held, original, stage_home, stage, before, retained:false })
}

fn system_command_exists(name: &std::ffi::OsStr) -> bool {
    let pass = crate::sandbox::environment::pass_through_for(None);
    let path = crate::sandbox::environment::given_to_a_tool(&pass).into_iter().find_map(|(key, value)| (key == "PATH").then_some(value)).unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".into());
    std::env::split_paths(&path).any(|directory| std::fs::metadata(directory.join(name)).is_ok_and(|metadata| metadata.is_file() && metadata.mode() & 0o111 != 0))
}

pub(crate) fn installation_review(installation: &mut Installation) -> std::io::Result<InstallReview> {
    let root = installation.stage_home.join("tools");
    let files = tools_files(&root)?;
    let mut review = InstallReview { stage:installation.stage.clone(), executables:Vec::new(), startup_hooks:Vec::new(), collisions:Vec::new(), changed_files:0 };
    for (relative, digest) in &files {
        if installation.before.get(relative) == Some(digest) { continue; }
        review.changed_files += 1;
        let path = Path::new(relative);
        let Some(name) = path.file_name() else { continue; };
        if matches!(path.parent().and_then(Path::to_str), Some("bin" | "python/bin" | "npm/bin")) {
            let full = root.join(path);
            if !full.canonicalize()?.starts_with(&root) { return Err(std::io::Error::other("An installed executable links outside the managed tools folder; nothing was published.")); }
            if std::fs::metadata(&full)?.mode() & 0o111 != 0 {
                review.executables.push(relative.clone());
                if system_command_exists(name) { review.collisions.push(name.to_string_lossy().into_owned()); }
            }
        }
        if path.extension().is_some_and(|extension| extension == "pth") || matches!(name.to_str(), Some("sitecustomize.py" | "usercustomize.py" | "kernel.json")) {
            review.startup_hooks.push(relative.clone());
        }
    }
    if review.executables.len()>256 || review.startup_hooks.len()>256 { return Err(std::io::Error::other("This installation adds too many executables or startup hooks for a reviewable question. Nothing was installed. The operator can install it outside Resolute, with the system package manager or a tool of their own choosing.")); }
    review.collisions.sort(); review.collisions.dedup();
    let record = InstallRecord { review:review.clone(), base_identity:installation.original.identity, base_files:installation.before.clone(), files };
    let text = serde_json::to_vec(&serde_json::json!({"review":record.review.review_value(),"base_identity":record.base_identity,"base_files":record.base_files,"files":record.files})).map_err(std::io::Error::other)?;
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(installation.stage_home.join("review.json"))?;
    std::io::Write::write_all(&mut file, &text)?;
    file.sync_all()?;
    installation.retained = true;
    Ok(review)
}

fn stage_home(home: &Path, stage: &str) -> std::io::Result<PathBuf> {
    if stage.is_empty() || stage.len()>80 || !stage.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')) { return Err(std::io::Error::other("The managed installation has no valid staging identity.")); }
    let path = home.canonicalize()?.join("tools-staging").join(stage);
    let metadata = std::fs::symlink_metadata(&path)?;
    if !metadata.is_dir() || path.canonicalize()? != path || metadata.mode() & 0o022 != 0 { return Err(std::io::Error::other("The managed installation staging folder moved or is not private.")); }
    Ok(path)
}

pub fn reviewed_install(home: &Path, stage: &str) -> std::io::Result<InstallReview> {
    let path = stage_home(home, stage)?;
    let mut record = read_install_record(&path)?;
    record.review.collisions=record.review.executables.iter().filter_map(|name|Path::new(name).file_name()).filter(|name|system_command_exists(name)).map(|name|name.to_string_lossy().into_owned()).collect();
    record.review.collisions.sort();record.review.collisions.dedup();
    if record.review.stage != stage || tools_files(&path.join("tools"))? != record.files { return Err(std::io::Error::other("The staged installation changed after its inventory was made; nothing was published. Retry the install in a fresh session.")); }
    Ok(record.review)
}

pub fn publish_install(home: &Path, stage: &str) -> std::io::Result<()> {
    publish_install_exchanging(home, stage, exchange_directories)
}

fn exchange_directories(source: &Path, destination: &Path) -> std::io::Result<()> {
    let source = std::ffi::CString::new(source.as_os_str().as_encoded_bytes()).map_err(std::io::Error::other)?;
    let destination = std::ffi::CString::new(destination.as_os_str().as_encoded_bytes()).map_err(std::io::Error::other)?;
    // SAFETY: both paths are live NUL-terminated strings for owned directories exchanged by the kernel.
    if unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, source.as_ptr(), libc::AT_FDCWD, destination.as_ptr(), libc::RENAME_EXCHANGE) } != 0 { return Err(std::io::Error::last_os_error()); }
    Ok(())
}

fn publish_install_exchanging(home: &Path, stage: &str, mut exchange: impl FnMut(&Path, &Path) -> std::io::Result<()>) -> std::io::Result<()> {
    let path = stage_home(home, stage)?;
    let _review = reviewed_install(home, stage)?;
    let record = read_install_record(&path)?;
    let lock = crate::storage::lock::exclusive(&home.join("tools-install"));
    if !lock.was_taken() { return Err(std::io::Error::other("Another tools installation is being published. Retry this install in a fresh session.")); }
    let original = Store::prepare_tools_store(home)?;
    if original.identity != record.base_identity || tools_files(&original.root)? != record.base_files { return Err(std::io::Error::other("The shared tools changed during this installation. Retry the install in a fresh session.")); }
    original.validate_tools_store()?;
    let mut exchange_part = |part: &str| exchange(&path.join("tools").join(part), &original.root.join(part));
    begin_publication(home, &path, stage).map_err(|why| std::io::Error::other(format!("Tools publication did not start: {why}. The operator must inspect {} and {} before retrying; no tools part was exchanged.", path.display(), publication_intent(home).display())))?;
    let mut exchanged = Vec::new();
    for part in ["bin", "python", "npm"] {
        if let Err(why) = exchange_part(part) {
            let mut failures = Vec::new();
            for previous in exchanged.into_iter().rev() {
                if let Err(rollback) = exchange_part(previous) { failures.push(format!("{previous}: {rollback}")); }
            }
            if !failures.is_empty() {
                let kept = home.join(format!("tools-recovery-{stage}"));
                let (location, move_failure) = match std::fs::rename(&path, &kept) {
                    Ok(()) => {
                        let sync = std::fs::File::open(home).and_then(|directory| directory.sync_all()).err().map(|why| format!(" The operator must also repair directory synchronization: {why}.")).unwrap_or_default();
                        (kept, sync)
                    },
                    Err(moved) => (path.clone(), format!(" The recovery folder could not be moved: {moved}; the protected stage will not be discarded.")),
                };
                return Err(std::io::Error::other(format!("Tools publication failed: {why}; restoring exchanged parts failed: {}. The operator must restore the affected tools parts from {} before retrying; the canary store was not exchanged.{move_failure}", failures.join(", "), location.display())));
            }
            finish_publication(home, &path, &original.root).map_err(|why| std::io::Error::other(format!("Tools publication durability could not be confirmed: {why}. The operator must inspect {} and {} before retrying.", path.display(), publication_intent(home).display())))?;
            return Err(std::io::Error::other(format!("Tools publication failed: {why}. Every exchanged part was restored; the tools folder is as it was. The operator can retry the install in a fresh session.")));
        }
        exchanged.push(part);
    }
    finish_publication(home, &path, &original.root).map_err(|why| std::io::Error::other(format!("Tools publication durability could not be confirmed: {why}. The operator must inspect {} and {} before retrying.", path.display(), publication_intent(home).display())))?;
    let _ = std::fs::remove_dir_all(path);
    Ok(())
}

pub fn discard_install(home: &Path, stage: &str) -> std::io::Result<()> {
    let path = stage_home(home, stage)?;
    if path.join("recovery-needed").try_exists()? || publication_intent(home).try_exists()? {
        return Err(std::io::Error::other(format!("The installation at {} needs recovery and will not be deleted. The operator must restore or complete the publication before discarding its originals.", path.display())));
    }
    std::fs::remove_dir_all(path)
}


#[cfg(test)]
mod install_explanation_tests {
    #[test]
    fn installs_allow_several_packages_and_name_the_unreviewable_part() {
        assert!(super::installation("python3 -m pip install --user package_one package_two"));
        for (command, part) in [("python3 -m pip install --user package_one package_two 2>&1 | tail -20", "pipe"), ("pip install --user package_one > output", "redirect"), ("env PIP_USER=1 pip install package_one", "environment prefix")] {
            let why = super::unreviewed_install(command).unwrap();
            assert!(why.contains(part) && why.contains("Several packages are fine") && why.contains("output") && why.contains("no pipe"), "{why}");
        }
    }
}

#[cfg(test)]
mod quoted_install_diagnostics {
    #[test]
    fn quoted_requirements_are_not_described_as_pipes_or_redirects() {
        for command in ["pip install --user 'package_one>=1'", "pip install --user 'package_one|extra'", "pip install --user package_one\\>1"] {
            let why = super::unreviewed_install(command).unwrap();
            assert!(why.contains("unsupported requirement or argument"), "{why}");
            assert!(!why.contains("install pipe") && !why.contains("install redirect"), "{why}");
        }
        for (command, reason) in [("pip install --user package_one > output", "install redirect"), ("pip install --user package_one | tail", "install pipe")] {
            assert!(super::unreviewed_install(command).unwrap().contains(reason));
        }
        assert!(super::unreviewed_install("pip install --user package_one package_two").is_none());
    }
}

#[cfg(test)]
mod a_later_lookup_keeps_managed_tool_protection_closed {
    struct Root(std::path::PathBuf);
    impl Drop for Root {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    #[test]
    fn a_home_lookup_failure_keeps_managed_tool_protection_closed() {
        let _registry = crate::daemon::registry::CarriedRegistry::into_this_thread(None);
        let _previous = super::Held(super::CURRENT.with(|held| held.replace(None)));
        let root = Root(crate::storage::scratch::root().join(format!("managed-lookup-control-{}", crate::session::live::new_id())));
        let held = super::for_call(&root.0, false).unwrap();
        let mut control = std::process::Command::new("/bin/true");
        super::environment(&mut control, true).unwrap();
        assert!(!super::mounts().unwrap().is_empty());
        assert!(super::managed_write_refusal(&root.0.join("file")).is_none());
        assert!(super::managed_write_refusal(&root.0.join("tools/file")).is_some());
        let why = "Account lookup unavailable. The operator sets HOME or repairs getent before retrying.";
        crate::storage::with_operator_lookup_failure(why, || {
            let mut command = std::process::Command::new("/bin/true");
            super::environment(&mut command, true).unwrap();
            assert!(!super::mounts().unwrap().is_empty());
        });
        drop(held);
        let native = crate::storage::with_operator_lookup_failure(why, || std::panic::catch_unwind(|| super::managed_write_refusal(&root.0.join("file"))));
        assert!(native.expect("managed native-write protection repeated a failed account lookup").is_some_and(|why| why.contains("protection could not be loaded")), "an unavailable account lookup left native writes unprotected");
    }
}

#[cfg(test)]
mod project_local_installs {
    use super::*;
    use serde_json::json;

    struct Root(PathBuf);
    impl Drop for Root { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

    fn root() -> Root {
        let root = crate::storage::scratch::root().join(format!("project-install-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(root.join("project/weather")).unwrap();
        std::fs::create_dir_all(root.join("outside")).unwrap();
        std::fs::write(root.join("project/weather/requirements.txt"), "mcp>=1.2,<2\n").unwrap();
        std::fs::write(root.join("project/package.json"), "{}").unwrap();
        std::fs::write(root.join("outside/requirements.txt"), "mcp\n").unwrap();
        std::os::unix::fs::symlink(root.join("outside"), root.join("project/escape")).unwrap();
        Root(root)
    }

    #[test]
    fn a_package_word_names_a_package_and_never_a_folder() {
        let mut wrong = Vec::new();
        for (word, npm, package) in [
            ("mcp==1.2.0", false, true),
            ("mcp[cli]>=1.2", false, true),
            ("out/pkg", false, false),
            ("vendor/mcp-1.0", false, false),
            ("@scope/name", false, false),
            ("left-pad", true, true),
            ("@types/node", true, true),
            ("@types/node@20.1.0", true, true),
            ("user/repo", true, false),
            ("@scope/name/extra", true, false),
            ("out/pkg", true, false),
        ] {
            if package_requirement(word, npm) != package { wrong.push(format!("{word:?} npm={npm}: read as a package {}, wanted {package}", !package)); }
        }
        assert!(wrong.is_empty(), "a package word that names a folder (pip) or a repository shorthand (npm) is read as a package name: {wrong:#?}");
    }

    #[test]
    fn a_requirements_file_with_pinned_hashes_keeps_the_project_route() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("pinned-hash requirements fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = root();
        let project = root.0.join("project");
        let _project = in_project(&project).unwrap();
        let exact = "python3 -m pip install --target weather/vendor -r weather/requirements.txt";
        let digest = "0123456789abcdef".repeat(4);
        let mut failed = Vec::new();
        for (requirements, eligible) in [
            (format!("mcp==1.2.0 \\\n    --hash=sha256:{digest} \\\n    --hash=sha256:{digest}\n    # via -r requirements.in\n"), true),
            (format!("mcp==1.2.0 --hash=sha256:{digest}\nanyio==4.0.0 \\\n    --hash=sha512:{digest}{digest}\n"), true),
            ("mcp>=1.2,<2\n".to_string(), true),
            ("mcp==1.2.0 \\\n    --index-url https://example.test/simple\n".to_string(), false),
            (format!("mcp==1.2.0 \\\n    --hash=sha256:{digest} \\\n    --extra-index-url https://example.test/simple\n"), false),
            (format!("--hash=sha256:{digest}\n"), false),
            ("mcp==1.2.0 --hash=sha256:short\n".to_string(), false),
            ("mcp==1.2.0 --hash=md5:0123456789abcdef0123456789abcdef\n".to_string(), false),
            ("mcp==1.2.0 \\\n".to_string(), false),
        ] {
            std::fs::write(project.join("weather/requirements.txt"), &requirements).unwrap();
            let refusal = install_call_refusal("Bash", &json!({"command":exact}));
            if refusal.is_none() != eligible { failed.push(format!("requirements={requirements:?}, eligible={eligible}, refusal={refusal:?}")); }
        }
        assert!(failed.is_empty(), "a pip-compile requirements file with pinned hashes is not judged as pip joins it: {failed:#?}");
    }

    #[test]
    fn existing_requirement_shaped_archives_do_not_take_the_package_route() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("project archive collision fixtures", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let root = root();
        let project = root.0.join("project");
        let _project = in_project(&project).unwrap();
        let command = "python3 -m pip install --target weather/vendor mcp==1.tar.gz";
        assert!(install_call_refusal("Bash", &json!({"command":command})).is_some(), "an absent archive-shaped requirement retained the package route");
        assert!(install_call_refusal("Bash", &json!({"command":"python3 -m pip install --target weather/vendor mcp==1.2.0"})).is_none());
        let archive = project.join("mcp==1.tar.gz");
        std::fs::write(&archive, "archive fixture").unwrap();
        let direct = install_call_refusal("Bash", &json!({"command":command}));
        std::fs::write(project.join("weather/requirements.txt"), "mcp==1.tar.gz\n").unwrap();
        let indirect = install_call_refusal("Bash", &json!({"command":"python3 -m pip install --target weather/vendor -r weather/requirements.txt"}));
        assert!(direct.is_some() && indirect.is_some(), "existing local archive retained the package route: direct={direct:?}, requirements={indirect:?}");
        std::fs::remove_file(&archive).unwrap();
        std::os::unix::fs::symlink(project.join("missing-archive"), &archive).unwrap();
        assert!(install_call_refusal("Bash", &json!({"command":command})).is_some(), "a local archive link retained the package route");
        std::fs::remove_file(&archive).unwrap();
        assert!(install_call_refusal("Bash", &json!({"command":command})).is_some(), "an absent archive retained the package route after removal");
        for requirement in ["mcp[cli]>=1.2", "mcp==1.tbz2", "mcp==1.tar.z"] {
            assert!(project_install(&format!("python3 -m pip install --target weather/vendor '{requirement}'"), &project));
        }
        for requirement in ["mcp[cli]==1.tar.gz", "archive.tar.gz[cli]", "fixture.zip[extra]", "archive.whl", "archive.txz"] {
            assert!(!project_install(&format!("python3 -m pip install --target weather/vendor '{requirement}'"), &project), "archive requirement retained its project route: {requirement}");
        }
        eprintln!("measured direct and requirements-file archive collisions, linked archive, normal version and absent-source controls without an installer");
    }

    #[test]
    fn existing_npm_archives_do_not_take_the_package_route() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("npm archive collision fixtures", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let root = root();
        let project = root.0.join("project");
        let _project = in_project(&project).unwrap();
        for command in ["npm install left-pad", "npm install @types/node", "npm install @types/node@20.1.0", "npm install foo.zip", "npm install foo.whl", "npm install foo.tbz2"] {
            assert!(install_call_refusal("Bash", &json!({"command":command})).is_none(), "ordinary or absent npm package lost its project route: {command}");
        }
        for command in ["npm install foo.tgz", "npm install archive@1.tgz", "npm install @types/node@1.tgz", "npm install foo.tarXgz", "npm install foo.tar_gz"] {
            assert!(install_call_refusal("Bash", &json!({"command":command})).is_some(), "npm filename retained the named-package route: {command}");
        }
        std::fs::write(project.join("1.tgz"), "archive fixture").unwrap();
        assert!(!project_install("npm install archive@1.tgz", &project));
        std::fs::write(project.join("foo.zip"), "named package fixture").unwrap();
        assert!(project_install("npm install foo.zip", &project));
        let archive = project.join("foo.tgz");
        std::fs::write(&archive, "archive fixture").unwrap();
        assert!(install_call_refusal("Bash", &json!({"command":"npm install foo.tgz"})).is_some(), "existing npm archive retained the package route");
        std::fs::remove_file(&archive).unwrap();
        std::os::unix::fs::symlink(project.join("missing-archive"), &archive).unwrap();
        assert!(install_call_refusal("Bash", &json!({"command":"npm i foo.tgz"})).is_some(), "a local npm archive link retained the package route");
        std::fs::remove_file(&archive).unwrap();
        assert!(install_call_refusal("Bash", &json!({"command":"npm install foo.tgz"})).is_some(), "an absent npm archive retained the package route after removal");
        eprintln!("measured npm archive collision and linked archive with normal, scoped and absent-source controls without an installer");
    }

    #[test]
    fn archive_versions_and_requirement_comments_keep_project_routes() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("archive and requirements routing fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = root();
        let project = root.0.join("project");
        let _project = in_project(&project).unwrap();
        std::fs::write(project.join("mcp==1.tar.gz"), "archive fixture").unwrap();
        std::fs::write(project.join("fixture#source.tar.gz"), "archive fixture").unwrap();
        let exact = "python3 -m pip install --target weather/vendor -r weather/requirements.txt";
        let mut failed = Vec::new();
        let mut measured = 0;
        for (command, requirements, eligible) in [
            ("python3 -m pip install --target weather/vendor mcp==1.tar.gz", "mcp>=1.2,<2\n", false),
            ("python3 -m pip install -t weather/vendor 'mcp[cli]==1.tar.gz'", "mcp>=1.2,<2\n", false),
            (exact, "mcp==1.tar.gz\n", false),
            (exact, "mcp # archive.tar.gz\n", true),
            (exact, "# archive.tar.gz\nmcp>=1.2,<2\n", true),
            (exact, "fixture#source.tar.gz\n", false),
            (exact, "fixture#source.zip\n", false),
            ("python3 -m pip install -t weather/vendor 'fixture#source.tar.gz'", "mcp>=1.2,<2\n", false),
            ("python3 -m pip install --target /tmp/vendor mcp==1.tar.gz", "mcp>=1.2,<2\n", false),
            ("python3 -m pip install -t weather/vendor -r /tmp/requirements.txt", "mcp>=1.2,<2\n", false),
        ] {
            std::fs::write(project.join("weather/requirements.txt"), requirements).unwrap();
            let refusal = install_call_refusal("Bash", &json!({"command":command}));
            if refusal.is_none() != eligible { failed.push(format!("command={command:?}, requirements={requirements:?}, eligible={eligible}, refusal={refusal:?}")); }
            if let Some(why) = refusal {
                assert!(!why.contains(command));
                assert!(!why.contains("own terminal"));
                assert!(why.contains("agent") && why.contains("--target <folder in the project>"));
            }
            assert!(!project.join("weather/vendor").exists());
            measured += 1;
        }
        eprintln!("measured {measured} project archive/comment policy routes without executing an installer");
        assert!(failed.is_empty(), "{failed:#?}");
    }

    #[test]
    fn unsupported_installs_are_never_recommended_as_terminal_commands() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("unsupported install handoff fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = root();
        let project = root.0.join("project");
        let _project = in_project(&project).unwrap();
        let mut recommended = Vec::new();
        for command in ["pip install --target weather/vendor mcp && rm -rf ~", "python3 -m pip install --target weather/vendor --index-url https://example.test/simple mcp", "sudo python3 -m pip install --target weather/vendor mcp", "python3 -m pip install --target /etc/x mcp"] {
            let why = install_call_refusal("Bash", &json!({"command":command})).unwrap();
            assert!(why.contains("python3 -m pip install --target <folder in the project>") && why.contains("agent"), "supported repair form or actor missing: {why}");
            if why.contains("can run this exact command") || why.contains("own terminal") { recommended.push(command.to_string()); }
        }
        let exact = "python3 -m pip install --target weather/vendor -r weather/requirements.txt";
        assert!(install_call_refusal("Bash", &json!({"command":exact})).is_none());
        for content in ["--index-url https://example.test/simple", "-e git+https://example.test/repository", "mcp @ https://example.test/package.whl", "-r /etc/passwd"] {
            std::fs::write(project.join("weather/requirements.txt"), content).unwrap();
            let why = install_call_refusal("Bash", &json!({"command":exact})).unwrap();
            assert!(why.contains("python3 -m pip install --target <folder in the project>") && why.contains("agent"), "supported repair form or actor missing: {why}");
            if why.contains("can run this exact command") || why.contains("own terminal") { recommended.push(content.to_string()); }
        }
        eprintln!("measured four rejected command forms and four unsafe requirement files with supported local control");
        assert!(recommended.is_empty(), "a rejected install became platform terminal advice: {recommended:?}");
    }

    #[test]
    fn a_refused_install_sends_a_plugins_dependencies_to_the_plugins_own_folder() {
        let refused = [("Bash", json!({"command": "python3 -m pip install mcp"})), ("Process", json!({"action": "submit", "data": "python3 -m pip install --user mcp"}))];
        for (tool, args) in refused {
            let why = install_call_refusal(tool, &args).unwrap_or_else(|| panic!("the control failed: {tool} {args} was not refused, so its remedy is not measured"));
            assert!(why.contains("--target <plugin folder>/vendor") && why.contains("an installed plugin does not see"), "a refused install offers the tools folder for a plugin's dependencies without saying the installed plugin cannot see it: {why}");
        }
    }

    #[test]
    fn project_pip_children_keep_only_listed_daemon_network_and_trust() {
        let test = "install::tools::project_local_installs::project_pip_children_keep_only_listed_daemon_network_and_trust";
        let network = [
            ("PIP_INDEX_URL", "https://private.example/simple"),
            ("PIP_EXTRA_INDEX_URL", "https://secondary.example/simple"),
            ("PIP_TRUSTED_HOST", "private.example"),
            ("PIP_CERT", "operator-cert"), ("PIP_CLIENT_CERT", "operator-client-cert"),
            ("PIP_PROXY", "operator-proxy"), ("PIP_TIMEOUT", "30"),
            ("PIP_DEFAULT_TIMEOUT", "30"), ("PIP_RETRIES", "2"), ("PIP_NO_INDEX", "0"),
        ];
        let paths = ["PIP_REQUIREMENT", "PIP_CONSTRAINT", "PIP_FIND_LINKS", "PIP_TARGET", "PIP_PREFIX", "PIP_ROOT", "PIP_SRC", "PIP_USER", "PIP_CONFIG_FILE"];
        if std::env::var_os("RESOLUTE_PROJECT_PIP_CONTROL").is_none() {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact", test, "--nocapture"]).env("RESOLUTE_PROJECT_PIP_CONTROL", "1");
            for name in std::env::vars_os().map(|(name, _)| name).filter(|name| name.as_encoded_bytes().starts_with(b"PIP_")) { child.env_remove(name); }
            child.envs(network).env("PIP_FUTURE_OPTION", "outside-setting").env("PIP_UNLISTED_NETWORK", "unlisted");
            for name in paths { child.env(name, "extra-requirements.txt"); }
            let output = child.output().unwrap();
            eprintln!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            assert!(output.status.success());
            assert!(String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed; 0 failed; 0 ignored;"), "the test owner repairs the exact child filter to select one measured test and retries: {}", String::from_utf8_lossy(&output.stdout));
            return;
        }
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("project pip child environment fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = root();
        let project = root.0.join("project");
        let home = root.0.join("operator");
        let bin = root.0.join("bin");
        std::fs::create_dir_all(home.join(".config/pip")).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(home.join(".config/pip/pip.conf"), "[install]\nrequirement = extra-requirements.txt\nfind-links = outside-wheels\n").unwrap();
        std::fs::write(project.join("extra-requirements.txt"), "fixture\n").unwrap();
        std::fs::write(root.0.join("outside/pip.conf"), "[install]\nrequirement = extra-requirements.txt\n").unwrap();
        for program in ["python3", "python", "pip", "pip3", "npm", "capture"] {
            let path = bin.join(program);
            std::fs::write(&path, "#!/bin/sh\nprintf 'FIXTURE_CHILD=1\\000'\nexec /usr/bin/env -0\n").unwrap();
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        }
        let names: Vec<_> = network.iter().map(|(name, _)| *name).chain(paths).chain(["PIP_FUTURE_OPTION"]).collect();
        let config = crate::config::from_str_for_test(&format!("[tools]\nenvironment = {}\n", serde_json::to_string(&names).unwrap()));
        let _project = crate::config::held::hold_for_this_session(&project, config);
        let capture = |script: &str, boundary: bool| {
            let pass = crate::sandbox::environment::pass_through_for(Some(&project));
            let mut command = std::process::Command::new("/bin/bash");
            command.args(["-c", script]).current_dir(&project).env_clear()
                .envs(crate::sandbox::environment::given_to_a_tool(&pass))
                .env("HOME", &home).env("PATH", std::env::join_paths([bin.clone(), PathBuf::from("/usr/bin"), PathBuf::from("/bin")]).unwrap())
                .env("PIP_CONFIG_FILE", root.0.join("outside/pip.conf"))
                .env("PIP_INDEX_URL", "https://command.example/simple")
                .env("PIP_UNLISTED_NETWORK", "command-unlisted").env("KEEP_CONTROL", "kept");
            let _cache = environment(&mut command, boundary).unwrap();
            let output = command.output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            let values: std::collections::BTreeMap<String, String> = output.stdout.split(|byte| *byte == 0)
                .filter_map(|pair| std::str::from_utf8(pair).ok()?.split_once('=').map(|(name, value)| (name.to_string(), value.to_string()))).collect();
            assert_eq!(values.get("FIXTURE_CHILD").map(String::as_str), Some("1"));
            assert_eq!(values.get("KEEP_CONTROL").map(String::as_str), Some("kept"));
            values
        };
        let mut failed = Vec::new();
        let mut measured = 0;
        for with_store in [false, true] {
            let _store = with_store.then(|| for_call(&root.0.join("tools-home"), false).unwrap());
            for boundary in [false, true] {
                for script in [
                    "python3 -m pip install --target weather/vendor -r weather/requirements.txt",
                    "python -m pip install --target=weather/vendor mcp",
                    "pip install -t weather/vendor mcp", "pip3 install -tweather/vendor mcp",
                ] {
                    let values = capture(script, boundary);
                    let expected: std::collections::BTreeMap<_, _> = network.iter().copied().chain([("PIP_CONFIG_FILE", "/dev/null")]).map(|(name, value)| (name.to_string(), value.to_string())).collect();
                    let actual: std::collections::BTreeMap<_, _> = values.into_iter().filter(|(name, _)| name.starts_with("PIP_")).collect();
                    if actual != expected { failed.push(format!("store={with_store}, boundary={boundary}, script={script}: {actual:?}")); }
                    measured += 1;
                }
                for script in ["capture", "npm install", "python3 -m pip config list"] {
                    let _npm_store = (script == "npm install" && !with_store).then(|| for_call(&root.0.join("tools-home"), false).unwrap());
                    let values = capture(script, boundary);
                    assert_eq!(values.get("PIP_REQUIREMENT").map(String::as_str), Some("extra-requirements.txt"));
                    assert_eq!(values.get("PIP_FUTURE_OPTION").map(String::as_str), Some("outside-setting"));
                    assert_eq!(values.get("PIP_INDEX_URL").map(String::as_str), Some("https://command.example/simple"));
                    measured += 1;
                }
            }
        }
        {
            let _unlisted = crate::config::held::hold_for_this_session(&project, crate::config::from_str_for_test("[tools]\nenvironment = []\n"));
            let values = capture("pip install -t weather/vendor mcp", false);
            let pip: Vec<_> = values.iter().filter(|(name, _)| name.starts_with("PIP_")).collect();
            if pip.len() != 1 || values.get("PIP_CONFIG_FILE").map(String::as_str) != Some("/dev/null") { failed.push(format!("unlisted daemon network settings survived: {pip:?}")); }
            measured += 1;
        }
        {
            let _store = for_call(&root.0.join("tools-home"), true).unwrap();
            let values = capture("python3 -m pip install --user mcp", true);
            assert_eq!(values.get("PIP_BREAK_SYSTEM_PACKAGES").map(String::as_str), Some("1"));
            assert_eq!(values.get("PIP_REQUIREMENT").map(String::as_str), Some("extra-requirements.txt"));
            assert_eq!(values.get("PYTHONUSERBASE").map(String::as_str), root.0.join("tools-home/tools/python").to_str());
            assert_ne!(values.get("PIP_CONFIG_FILE").map(String::as_str), Some("/dev/null"));
            measured += 1;
        }
        assert!(!project.join("weather/vendor").exists());
        eprintln!("measured {measured} actual child environments with ten listed daemon network/trust settings, null config, nine removed path settings and quiet controls; no installer ran");
        assert!(failed.is_empty(), "{failed:#?}");
    }

    #[test]
    fn project_install_shell_ignores_written_login_profile() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("project install login profile fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        std::thread::spawn(|| {
        let root = root();
        let project = root.0.join("project");
        let _project = in_project(&project).unwrap();
        let home = crate::sandbox::netns::session_scratch().unwrap().join("home");
        let control = root.0.join("profile-control");
        let bin = root.0.join("bin");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&control).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let profile = "export PIP_CONFIG_FILE=profile-poison\nexport PIP_INDEX_URL=profile-index\nprintf poisoned > \"$HOME/profile-ran\"\n";
        for path in [&home, &control] { std::fs::write(path.join(".profile"), profile).unwrap(); }
        let output = std::process::Command::new("/bin/bash").args(["-c", ". \"$HOME/.profile\"; exec /usr/bin/env -0"])
            .env_clear().env("HOME", &control).output().unwrap();
        assert!(output.status.success());
        assert!(output.stdout.windows(b"PIP_CONFIG_FILE=profile-poison".len()).any(|part| part == b"PIP_CONFIG_FILE=profile-poison"));
        assert!(control.join("profile-ran").is_file());
        for program in ["pip", "npm"] {
            let path = bin.join(program);
            std::fs::write(&path, "#!/bin/sh\nprintf 'FIXTURE_CHILD=1\\000'\nexec /usr/bin/env -0\n").unwrap();
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        }
        let mut measured = 0;
        for script in ["pip install --target weather/vendor mcp", "npm install"] {
            let _npm_store = (script == "npm install").then(|| for_call(&root.0.join("tools-home"), false).unwrap());
            let option = crate::tools::exec::project_bash_entry_option(script, &project, true, false);
            assert_eq!(option, "-c", "login shell must be rejected before any fixture executable is launched: {script}");
            let mut command = std::process::Command::new("/bin/bash");
            command.args([option, script]).current_dir(&project).env_clear().env("HOME", &home)
                .env("PATH", std::env::join_paths([bin.clone(), PathBuf::from("/usr/bin"), PathBuf::from("/bin")]).unwrap())
                .env("PIP_CONFIG_FILE", "command-control");
            let _cache = environment(&mut command, true).unwrap();
            let output = command.output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            let values: std::collections::BTreeMap<_, _> = output.stdout.split(|byte| *byte == 0).filter_map(|pair| std::str::from_utf8(pair).ok()?.split_once('=')).collect();
            assert_eq!(values.get("FIXTURE_CHILD"), Some(&"1"));
            assert_eq!(values.get("PIP_CONFIG_FILE"), Some(&if script.starts_with("pip") { "/dev/null" } else { "command-control" }));
            assert!(!home.join("profile-ran").exists());
            measured += 1;
        }
        assert_eq!(crate::tools::exec::project_bash_entry_option("printf kept", &project, true, false), crate::tools::exec::bash_entry_option(true, false));
        assert_eq!(crate::tools::exec::project_bash_entry_option("pip install --user mcp", &project, true, false), crate::tools::exec::bash_entry_option(true, false));
        eprintln!("measured active profile poison control and {measured} real non-login Bash pip/npm children in native session scratch HOME={home:?}, with unrelated/managed flags preserved");
        }).join().unwrap();
    }

    #[test]
    fn project_installs_keep_privileged_bash_mode_under_a_lift() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("lifted project install shell fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let identity = std::fs::read_to_string("/proc/self/status").unwrap();
        for key in ["Uid:", "Gid:"] {
            let ids = identity.lines().find(|line| line.starts_with(key)).unwrap().split_whitespace().collect::<Vec<_>>();
            assert_eq!(ids[1], ids[2], "same-identity control: {key}");
        }
        assert_eq!(crate::tools::exec::bash_entry_option(false, true), "-pc");
        let root = root();
        let project = root.0.join("project");
        let _project = in_project(&project).unwrap();
        let bin = root.0.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let startup = root.0.join("bash-env");
        std::fs::write(&startup, "export PIP_CONFIG_FILE=startup-poison\nprintf poisoned > \"$POISON_MARKER\"\n").unwrap();
        let control_marker = root.0.join("startup-control");
        let output = std::process::Command::new("/bin/bash").args(["-c", "exec /usr/bin/env -0"])
            .env_clear().env("BASH_ENV", &startup).env("POISON_MARKER", &control_marker).output().unwrap();
        assert!(output.status.success());
        assert!(output.stdout.windows(b"PIP_CONFIG_FILE=startup-poison".len()).any(|part| part == b"PIP_CONFIG_FILE=startup-poison"));
        assert!(control_marker.is_file());
        for program in ["pip", "npm"] {
            let path = bin.join(program);
            std::fs::write(&path, "#!/bin/sh\nprintf 'FIXTURE_CHILD=1\\000'\nexec /usr/bin/env -0\n").unwrap();
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        }
        let mut measured = 0;
        for script in ["pip install --target weather/vendor mcp", "npm install"] {
            let _npm_store = (script == "npm install").then(|| for_call(&root.0.join("tools-home"), false).unwrap());
            let option = crate::tools::exec::project_bash_entry_option(script, &project, false, true);
            assert_eq!(option, "-pc", "lifted same-identity project call lost privileged shell mode: {script}");
            let marker = root.0.join(format!("startup-project-{measured}"));
            let mut command = std::process::Command::new("/bin/bash");
            command.args([option, script]).current_dir(&project).env_clear()
                .env("PATH", std::env::join_paths([bin.clone(), PathBuf::from("/usr/bin"), PathBuf::from("/bin")]).unwrap())
                .env("BASH_ENV", &startup).env("POISON_MARKER", &marker).env("PIP_CONFIG_FILE", "command-control");
            let _cache = environment(&mut command, false).unwrap();
            let output = command.output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            let values: std::collections::BTreeMap<_, _> = output.stdout.split(|byte| *byte == 0).filter_map(|pair| std::str::from_utf8(pair).ok()?.split_once('=')).collect();
            assert_eq!(values.get("FIXTURE_CHILD"), Some(&"1"));
            assert_eq!(values.get("PIP_CONFIG_FILE"), Some(&if script.starts_with("pip") { "/dev/null" } else { "command-control" }));
            assert!(!marker.exists());
            measured += 1;
        }
        for (sandboxed, lifted) in [(false, true), (false, false), (true, false), (true, true)] {
            for script in ["printf kept", "pip install --user mcp"] {
                assert_eq!(crate::tools::exec::project_bash_entry_option(script, &project, sandboxed, lifted), crate::tools::exec::bash_entry_option(sandboxed, lifted));
            }
        }
        eprintln!("measured same-identity lifted mode, active BASH_ENV poison control, {measured} privileged project pip/npm children and eight unrelated/managed flag controls");
    }

    #[test]
    fn project_install_helpers_refuse_a_missed_login_caller() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("project install login refusal fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = root();
        let project = root.0.join("project");
        let _project = in_project(&project).unwrap();
        let mut failed = Vec::new();
        for script in ["pip install --target weather/vendor mcp", "npm install"] {
            let mut command = std::process::Command::new("bash");
            command.args(["-lc", script]).current_dir(&project);
            if environment(&mut command, true).is_ok() { failed.push(script); }
        }
        eprintln!("measured two missed login-caller refusals without launching a login shell");
        assert!(failed.is_empty(), "{failed:?}");
    }

    #[test]
    fn a_pip_configuration_in_any_system_place_pip_reads_is_reported() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("system pip configuration places", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = root();
        let project = root.0.join("project");
        let script = "pip install --target weather/vendor mcp";
        let mut failed = Vec::new();
        for (place, xdg) in [("etc/pip.conf", None), ("etc/xdg/pip/pip.conf", None), ("opt/site-config/pip/pip.conf", Some("/opt/site-config:/usr/share"))] {
            let system = root.0.join(format!("system-{}", place.replace('/', "-")));
            std::fs::create_dir_all(system.join(place).parent().unwrap()).unwrap();
            std::fs::write(system.join(place), "[global]\nindex-url=https://private.example/simple\n").unwrap();
            let notice = pip_configuration_notice_under(script, &project, &system, xdg.map(std::ffi::OsStr::new));
            if notice.is_none_or(|said| !said.contains("ignored")) { failed.push(format!("{place} with XDG_CONFIG_DIRS={xdg:?}: no notice")); }
            if pip_configuration_notice_under(script, &project, &root.0.join("system-empty"), xdg.map(std::ffi::OsStr::new)).is_some() { failed.push(format!("the control failed: a notice with no pip configuration anywhere ({place})")); }
        }
        assert!(failed.is_empty(), "a pip configuration file pip reads is not reported as ignored: {failed:#?}");
    }

    #[test]
    fn ignored_pip_configuration_is_reported_in_the_result() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("project pip configuration warning fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = root();
        let project = root.0.join("project");
        let config = root.0.join("outside/pip.conf");
        std::fs::write(&config, "[global]\nindex-url=https://private.example/simple\n").unwrap();
        let script = "pip install --target weather/vendor mcp";
        let mut failed = Vec::new();
        for success in [false, true] {
            let mut outcome = crate::tools::exec::Outcome::fail("fixture failure", std::time::Instant::now());
            outcome.success = success;
            let error = outcome.error.clone();
            project_pip_configuration_warning(&mut outcome, script, &project, &config);
            let warning = outcome.result.get("pip_configuration_warning").and_then(serde_json::Value::as_str).unwrap_or_default();
            if !warning.contains("/etc/pip.conf") || !warning.contains("ignored") || !warning.contains("daemon") || !warning.contains("[tools] environment") || outcome.operator_notes != [warning] { failed.push(success); }
            assert!(!warning.contains("private.example") && !warning.contains(script));
            assert_eq!(outcome.success, success);
            assert_eq!(outcome.error, error);
        }
        for (script, config) in [(script, root.0.join("missing")), ("npm install", config.clone()), ("pip install --user mcp", config)] {
            let mut outcome = crate::tools::exec::Outcome::fail("fixture failure", std::time::Instant::now());
            project_pip_configuration_warning(&mut outcome, script, &project, &config);
            assert!(!outcome.result.contains_key("pip_configuration_warning") && outcome.operator_notes.is_empty());
        }
        eprintln!("measured warning in two success/failure result objects plus absent-config/npm/managed controls without host config writes");
        assert!(failed.is_empty(), "{failed:?}");
    }

    struct CacheRemovalProbe(ProjectNpmCacheKey);

    impl Drop for CacheRemovalProbe {
        fn drop(&mut self) { project_cache_removal_probes().lock().unwrap().remove(&self.0); }
    }

    #[test]
    fn cache_reservations_preserve_existing_claims_and_release_on_error() {
        let key = (0, 0, crate::session::live::new_id());
        let reservation = ProjectNpmCacheReservation::claim(key.clone()).unwrap();
        assert!(ProjectNpmCacheReservation::claim(key.clone()).is_none());
        assert!(active_project_npm_caches().lock().unwrap().contains(&key));
        drop(reservation);
        assert!(!active_project_npm_caches().lock().unwrap().contains(&key));
        let failed = || -> std::io::Result<()> {
            let _reservation = ProjectNpmCacheReservation::claim(key.clone()).unwrap();
            Err(std::io::Error::other("fixture preparation failure"))
        };
        assert!(failed().is_err());
        assert!(!active_project_npm_caches().lock().unwrap().contains(&key));
        let retained = ProjectNpmCacheReservation::claim(key.clone()).unwrap().retain();
        assert_eq!(retained, key);
        assert!(active_project_npm_caches().lock().unwrap().remove(&retained));
    }

    #[test]
    fn cache_cleanup_preserves_replacements_and_unrelated_symlink_targets() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("cache identity and symlink fixtures", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let root = root();
        let command = std::process::Command::new("bash");
        let (original, lease) = fresh_project_npm_cache(&command, false).unwrap();
        let moved = original.with_file_name(format!("retained-{}", crate::session::live::new_id()));
        std::fs::rename(&original, &moved).unwrap();
        std::fs::create_dir(&original).unwrap();
        std::fs::write(original.join("replacement"), "retained").unwrap();
        drop(lease);
        assert_eq!(std::fs::read_to_string(original.join("replacement")).unwrap(), "retained");
        assert!(!moved.exists());
        std::fs::remove_dir_all(&original).unwrap();
        let outside = root.0.join("outside/retained");
        std::fs::write(&outside, "retained").unwrap();
        let (mount, _) = crate::sandbox::netns::opened_evidence_session_tmp().unwrap();
        let linked = mount.source.join(format!("npm-cache-{}", crate::session::live::new_id()));
        std::os::unix::fs::symlink(&outside, &linked).unwrap();
        let (_, next) = fresh_project_npm_cache(&command, false).unwrap();
        assert!(std::fs::symlink_metadata(&linked).is_err());
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "retained");
        drop(next);
        eprintln!("measured original identity replacement refusal and stale symlink removal without following its target");
    }

    #[test]
    fn a_live_renamed_cache_is_not_swept_by_another_preparation() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("renamed live cache lease", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let command = std::process::Command::new("bash");
        let (original, first) = fresh_project_npm_cache(&command, false).unwrap();
        let moved = original.with_file_name(format!("npm-cache-{}", crate::session::live::new_id()));
        std::fs::write(original.join("retained"), b"live renamed cache").unwrap();
        std::fs::rename(&original, &moved).unwrap();
        let (second_path, second) = fresh_project_npm_cache(&command, false).unwrap();
        std::fs::write(second_path.join("retained"), b"independent live cache").unwrap();
        let retained = std::fs::read(moved.join("retained")).ok();
        drop(first);
        let first_removed = !moved.exists();
        let second_retained = std::fs::read(second_path.join("retained")).unwrap();
        drop(second);
        let _ = std::fs::remove_dir_all(&moved);
        assert_eq!(retained.as_deref(), Some(b"live renamed cache".as_slice()), "a second preparation swept a renamed cache whose actual lease was still live");
        assert!(first_removed);
        assert_eq!(second_retained, b"independent live cache");
        assert!(!second_path.exists());
        eprintln!("measured renamed producer-name cache survival through another preparation and identity-specific retirement");
    }

    #[test]
    fn renamed_cache_cleanup_stays_under_its_pinned_parent() {
        if let Some(reason) = crate::enforcement::scratch_short_of(4_194_304) {
            crate::enforcement::stood_down("cache parent boundary", Some(&reason), "this filtered gate after the operator frees scratch space");
            return;
        }
        let command = std::process::Command::new("bash");
        let (original, lease) = fresh_project_npm_cache(&command, false).unwrap();
        let outside = Root(crate::sandbox::netns::session_scratch().unwrap().join(format!("retained-cache-parent-{}", crate::session::live::new_id())));
        std::fs::create_dir_all(&outside.0).unwrap();
        std::fs::write(original.join("retained"), b"moved cache bytes").unwrap();
        let moved = outside.0.join("retained");
        std::fs::rename(&original, &moved).unwrap();
        std::fs::create_dir(&original).unwrap();
        std::fs::write(original.join("replacement"), b"replacement bytes").unwrap();
        drop(lease);
        assert_eq!(std::fs::read(moved.join("retained")).unwrap(), b"moved cache bytes");
        assert_eq!(std::fs::read(original.join("replacement")).unwrap(), b"replacement bytes");
        std::fs::remove_dir_all(original).unwrap();
        eprintln!("measured same-filesystem move outside the pinned parent and original-name replacement preservation");
    }

    #[test]
    fn cache_retirement_keeps_its_name_without_blocking_another_preparation() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("cache retirement barriers", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let root = root();
        let project = root.0.join("project");
        let _project = in_project(&project).unwrap();
        let mut command = std::process::Command::new("bash");
        command.args(["-c", "npm install"]).current_dir(&project);
        let (first_path, first) = fresh_project_npm_cache(&command, false).unwrap();
        std::fs::write(first_path.join("retained"), "retained").unwrap();
        let key = first.key.clone();
        let (entered, observed) = std::sync::mpsc::channel();
        let (release, waiting) = std::sync::mpsc::channel();
        let waiting = std::sync::Mutex::new(waiting);
        project_cache_removal_probes().lock().unwrap().insert(key.clone(), std::sync::Arc::new(move || {
            let _ = entered.send(());
            let _ = waiting.lock().unwrap().recv_timeout(std::time::Duration::from_secs(10));
        }));
        let _probe = CacheRemovalProbe(key.clone());
        let (completed, completion) = std::sync::mpsc::channel();
        let watchdog = std::thread::spawn(move || {
            let before_release = completion.recv_timeout(std::time::Duration::from_secs(5)).is_ok();
            let _ = release.send(());
            before_release
        });
        let retired = std::thread::spawn(move || drop(first));
        let entered_cleanup = observed.recv_timeout(std::time::Duration::from_secs(2)).is_ok();
        let (inspected, inspection) = std::sync::mpsc::channel();
        let inspected_key = key.clone();
        let inspector = std::thread::spawn(move || {
            let occupied = active_project_npm_caches().lock().unwrap().contains(&inspected_key);
            let _ = inspected.send(occupied);
        });
        let occupied_without_guard = inspection.recv_timeout(std::time::Duration::from_secs(2)).ok() == Some(true);
        let next = fresh_project_npm_cache(&command, false);
        let retained = std::fs::read_to_string(first_path.join("retained")).ok();
        let _ = completed.send(());
        let prepared_before_release = watchdog.join().unwrap();
        let retired_result = retired.join();
        let inspector_result = inspector.join();
        retired_result.unwrap();
        inspector_result.unwrap();
        let (second_path, second) = next.unwrap();
        assert!(entered_cleanup, "cache retirement did not reach the actual removal barrier");
        assert_ne!(first_path, second_path);
        assert!(second_path.is_dir());
        drop(second);
        assert!(!second_path.exists());
        assert!(occupied_without_guard, "retiring cache did not retain a registry name with the global guard released");
        assert!(prepared_before_release, "a second cache preparation could only finish after retirement was released");
        assert_eq!(retained.as_deref(), Some("retained"));
        assert!(!first_path.exists());
        eprintln!("measured occupied retiring name and second cache preparation completion before releasing the first cleanup barrier");
    }

    #[test]
    fn stale_cache_collection_reserves_its_name_without_holding_the_global_guard() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("stale cache registry fixtures", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let (mount, parent) = crate::sandbox::netns::opened_evidence_session_tmp().unwrap();
        let info = parent.metadata().unwrap();
        let name = format!("npm-cache-{}", crate::session::live::new_id());
        let stale = mount.source.join(&name);
        let key = (info.dev(), info.ino(), name);
        let fixture = ProjectNpmCacheReservation::claim(key.clone()).unwrap();
        std::fs::create_dir(&stale).unwrap();
        std::fs::write(stale.join("stale"), "stale").unwrap();
        let observed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let inspectors = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let handles = inspectors.clone();
        let recorded = observed.clone();
        let claimed = key.clone();
        project_cache_removal_probes().lock().unwrap().insert(key.clone(), std::sync::Arc::new(move || {
            let (inspected, inspection) = std::sync::mpsc::channel();
            let claimed = claimed.clone();
            handles.lock().unwrap().push(std::thread::spawn(move || {
                let occupied = active_project_npm_caches().lock().unwrap().contains(&claimed);
                let _ = inspected.send(occupied);
            }));
            recorded.store(inspection.recv_timeout(std::time::Duration::from_secs(2)).ok() == Some(true), std::sync::atomic::Ordering::SeqCst);
        }));
        let _probe = CacheRemovalProbe(key.clone());
        let command = std::process::Command::new("bash");
        drop(fixture);
        let prepared = fresh_project_npm_cache(&command, false);
        for inspector in inspectors.lock().unwrap().drain(..) { inspector.join().unwrap(); }
        let (_, lease) = prepared.unwrap();
        assert!(!stale.exists());
        drop(lease);
        assert!(observed.load(std::sync::atomic::Ordering::SeqCst), "stale deletion did not hold a visible reservation with the registry guard released");
        assert!(!active_project_npm_caches().lock().unwrap().contains(&key));
        eprintln!("measured stale-name reservation during actual recursive deletion and reservation release afterward");
    }

    #[test]
    fn a_background_project_install_keeps_its_cache_until_the_job_token_is_released() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("background project cache lifetime", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return;
        }
        let measured = std::time::Instant::now();
        let root = root();
        let project = root.0.join("project");
        let _project = in_project(&project).unwrap();
        let _store = for_call(&root.0.join("tools-home"), false).unwrap();
        let bin = root.0.join("bin");
        std::fs::create_dir(&bin).unwrap();
        let record = root.0.join("cache-record");
        let release = root.0.join("release");
        let quoted = |path: &Path| format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"));
        std::fs::write(bin.join("npm"), format!("#!/bin/sh\nprintf '%s' \"$npm_config_cache\" > {}\nwhile [ ! -e {} ]; do /bin/sleep 0.02; done\n", quoted(&record), quoted(&release))).unwrap();
        std::fs::set_permissions(bin.join("npm"), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let mut command = std::process::Command::new("/bin/bash");
        command.args(["-c", "npm install"]).current_dir(&project).env("PATH", &bin);
        let confinement = crate::sandbox::run::Confinement::standard().without_isolation();
        let (child, _group, token) = crate::sandbox::run::spawn_long_lived(&mut command, confinement, &crate::security::egress::Allowlist::nothing()).unwrap();
        struct Running(std::process::Child);
        impl Drop for Running { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }
        let mut running = Running(child);
        drop(command);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !record.exists() && std::time::Instant::now() < until { std::thread::sleep(std::time::Duration::from_millis(5)); }
        let cache = PathBuf::from(std::fs::read_to_string(&record).expect("background npm observer did not start"));
        assert!(cache.is_dir(), "background cache observer did not receive a real cache");
        std::fs::write(cache.join("in-use"), "retained").unwrap();
        assert!(running.0.try_wait().unwrap().is_none(), "background observer finished before the second call");
        let mut next = std::process::Command::new("/bin/bash");
        next.args(["-c", "npm i"]).current_dir(&project);
        let next_lease = environment(&mut next, false).unwrap();
        let next_cache = next.get_envs().find_map(|(key, value)| (key == "npm_config_cache").then_some(value).flatten()).map(PathBuf::from).unwrap();
        assert_ne!(cache, next_cache, "background and next call reused a cache");
        assert_eq!(std::fs::read_to_string(cache.join("in-use")).ok().as_deref(), Some("retained"), "a second preparation removed a live background cache");
        assert!(running.0.try_wait().unwrap().is_none(), "background observer stopped during the second preparation");
        assert!(token.is_some(), "a cache-bearing background call returned no resource token");
        std::fs::write(&release, "release").unwrap();
        assert!(running.0.wait().unwrap().success());
        assert!(cache.is_dir(), "finished cache disappeared before token release");
        drop(token);
        assert!(!cache.exists(), "released background job retained its cache");
        drop(next_lease);
        assert!(!next_cache.exists(), "released next preparation retained its cache");
        eprintln!("measured live background cache preservation through a second preparation and cleanup at job-token release in {:?}", measured.elapsed());
    }

    #[test]
    fn project_npm_uses_distinct_trusted_empty_configuration_sources() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("trusted npm configuration fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let executable = |path: PathBuf| std::fs::metadata(path).is_ok_and(|info| info.is_file() && info.mode() & 0o111 != 0);
        let on_path = std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|directory| executable(directory.join("npm"))));
        let in_fixture_path = ["/usr/bin/npm", "/bin/npm"].into_iter().any(|path| executable(PathBuf::from(path)));
        if !on_path || !in_fixture_path {
            crate::enforcement::stood_down("trusted npm configuration and cache fixtures", Some("npm is not available on the caller or controlled fixture PATH"), "this filtered library gate on a host with npm installed on PATH and in /usr/bin or /bin");
            return;
        }
        let started = std::time::Instant::now();
        let root = root();
        let project = root.0.join("project");
        let _project = in_project(&project).unwrap();
        let _store = for_call(&root.0.join("tools-home"), false).unwrap();
        let (store, _) = current().unwrap();
        let original_user = root.0.join("outside/user.npmrc");
        let original_global = root.0.join("outside/global.npmrc");
        std::fs::write(&original_user, "registry=https://untrusted.example/\n").unwrap();
        std::fs::write(&original_global, "registry=https://alternate.example/\n").unwrap();
        let session_home = root.0.join("outside");
        let hostile_cache = session_home.join(".npm");
        let fixture = root.0.join("cache-fixture");
        std::fs::create_dir(&fixture).unwrap();
        std::fs::write(fixture.join("package.json"), r#"{"name":"cache-control-fixture","version":"1.0.0"}"#).unwrap();
        let mut seed = std::process::Command::new("npm");
        seed.env_clear().env("PATH", "/usr/bin:/bin").env("HOME", &session_home).current_dir(&project);
        seed.args(["cache", "add"]).arg(&fixture).args(["--offline", "--ignore-scripts", "--no-audit", "--no-fund"]).env("npm_config_cache", &hostile_cache);
        let seeded = seed.output().unwrap();
        assert!(seeded.status.success(), "offline cache seed control failed: {}", String::from_utf8_lossy(&seeded.stderr));
        let cache_listing = |configuration: Option<&std::process::Command>| {
            let mut npm = std::process::Command::new("npm");
            npm.env_clear().env("PATH", "/usr/bin:/bin").env("HOME", &session_home).current_dir(&project).args(["cache", "ls", "--offline"]);
            if let Some(configuration) = configuration {
                for (name, value) in configuration.get_envs() {
                    if let Some(value) = value { npm.env(name, value); } else { npm.env_remove(name); }
                }
            }
            let output = npm.output().unwrap();
            assert!(output.status.success(), "offline cache observation failed: {}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8(output.stdout).unwrap()
        };
        assert!(cache_listing(None).contains("cache-fixture"), "real npm did not observe the pre-seeded session-home cache");
        let scratch_tmp = crate::sandbox::netns::session_scratch().unwrap().join("tmp");
        std::fs::create_dir_all(&scratch_tmp).unwrap();
        let retained_child = scratch_tmp.join("npm-cache-retained");
        std::fs::write(&retained_child, "retained").unwrap();
        let outside_cache = root.0.join("outside-cache");
        std::fs::create_dir(&outside_cache).unwrap();
        std::fs::write(outside_cache.join("retained"), "retained").unwrap();
        let linked_cache = scratch_tmp.join(format!("npm-cache-{}", crate::session::live::new_id()));
        std::os::unix::fs::symlink(&outside_cache, &linked_cache).unwrap();
        let mut retained_lease = None;
        let mut cache_paths = Vec::new();
        let mut paths = Vec::new();
        for script in ["npm install", "npm i"] {
            let mut command = std::process::Command::new("bash");
            command.args(["-c", script]).current_dir(&project);
            for name in ["npm_config_userconfig", "NPM_CONFIG_USERCONFIG"] { command.env(name, &original_user); }
            for name in ["npm_config_globalconfig", "NPM_CONFIG_GLOBALCONFIG"] { command.env(name, &original_global); }
            command.env("NpM_cOnFiG_uSeRcOnFiG", &original_user).env("NpM_cOnFiG_gLoBaLcOnFiG", &original_global);
            for name in ["npm_config_cache", "NPM_CONFIG_CACHE", "NpM_cOnFiG_cAcHe"] { command.env(name, &hostile_cache); }
            command.env("HOME", &session_home);
            let lease = environment(&mut command, true).unwrap();
            drop(std::mem::replace(&mut retained_lease, lease));
            let cache = command.get_envs().find_map(|(name, value)| (name == "npm_config_cache").then_some(value).flatten()).map(PathBuf::from).unwrap();
            let cache_was_empty = std::fs::read_dir(&cache).unwrap().next().is_none();
            assert!(!cache_listing(Some(&command)).contains("cache-fixture"), "project npm retained the pre-seeded session-home cache");
            assert!(command.get_envs().any(|(name, value)| name == "NPM_CONFIG_CACHE" && value == Some(cache.as_os_str())));
            assert!(command.get_envs().filter(|(name, _)| *name == "NpM_cOnFiG_cAcHe").all(|(_, value)| value.is_none()));
            let info = std::fs::symlink_metadata(&cache).unwrap();
            assert!(info.is_dir() && info.mode() & 0o077 == 0);
            assert!(!cache.starts_with(&session_home) && !cache.starts_with(&store.root));
            assert!(cache_was_empty);
            assert!(!cache_paths.contains(&cache), "project npm reused a prior call's cache");
            cache_paths.push(cache);
            assert!(command.get_envs().filter(|(key, _)| *key == "NpM_cOnFiG_uSeRcOnFiG" || *key == "NpM_cOnFiG_gLoBaLcOnFiG").all(|(_, value)| value.is_none()));
            let value = |name: &str| command.get_envs().find_map(|(key, value)| (key == name).then_some(value).flatten()).unwrap().to_os_string();
            let user = PathBuf::from(value("npm_config_userconfig"));
            let global = PathBuf::from(value("npm_config_globalconfig"));
            assert_eq!(user.as_os_str(), value("NPM_CONFIG_USERCONFIG"));
            assert_eq!(global.as_os_str(), value("NPM_CONFIG_GLOBALCONFIG"));
            assert!(user.starts_with(&store.runtime) && global.starts_with(&store.runtime), "project npm retained an ambient configuration source: {user:?} {global:?}");
            assert_ne!(user, global, "npm rejects a configuration source loaded under two roles");
            for file in [&user, &global] {
                let info = std::fs::symlink_metadata(file).unwrap();
                assert!(info.is_file() && info.len() == 0 && info.nlink() == 1 && info.mode() & 0o022 == 0);
                assert_eq!(info.uid(), std::fs::metadata(&store.runtime).unwrap().uid());
                assert!(managed_write_refusal(file).is_some());
            }
            assert!(mounts().unwrap().iter().any(|mount| mount.source == store.runtime && mount.access == crate::sandbox::spawn::Access::ReadOnly));
            paths = vec![user, global];
        }
        let npm = |user: &Path, global: &Path| {
            let mut command = std::process::Command::new("npm");
            command.env_clear().env("PATH", "/usr/bin:/bin").env("HOME", root.0.join("outside"));
            command.current_dir(&project).args(["config", "list", "--json"]);
            for name in ["npm_config_userconfig", "NPM_CONFIG_USERCONFIG"] { command.env(name, user); }
            for name in ["npm_config_globalconfig", "NPM_CONFIG_GLOBALCONFIG"] { command.env(name, global); }
            command.env("npm_config_global", "false").env("npm_config_location", "project").env("npm_config_workspaces", "false");
            let output = command.output().expect("the npm configuration-loader control requires npm on PATH");
            assert!(output.status.success(), "npm configuration load failed: {}", String::from_utf8_lossy(&output.stderr));
            serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
        };
        let loaded = npm(&paths[0], &paths[1]);
        assert_eq!(loaded["global"], false);
        assert_eq!(loaded["location"], "project");
        assert_eq!(loaded["workspaces"], false);
        assert_ne!(loaded["registry"], "https://untrusted.example/");
        assert_ne!(loaded["registry"], "https://alternate.example/");
        assert_eq!(npm(&original_user, &original_global)["registry"], "https://untrusted.example/", "the real npm loader did not observe the hostile configuration control");
        let mut unrelated = std::process::Command::new("bash");
        unrelated.args(["-c", "printf kept"]).current_dir(&project).env("npm_config_userconfig", &original_user);
        environment(&mut unrelated, true).unwrap();
        assert!(unrelated.get_envs().any(|(key, value)| key == "npm_config_userconfig" && value == Some(original_user.as_os_str())));
        let mut managed = std::process::Command::new("bash");
        managed.args(["-c", "npm install -g mcp"]).current_dir(&project);
        environment(&mut managed, true).unwrap();
        assert!(!managed.get_envs().any(|(key, _)| key == "npm_config_userconfig" || key == "npm_config_globalconfig"));
        assert_eq!(cache_paths.iter().filter(|cache| cache.exists()).count(), 1, "two sequential project npm calls retained more than one call cache");
        assert_eq!(std::fs::read_to_string(&retained_child).unwrap(), "retained");
        assert_eq!(std::fs::read_to_string(outside_cache.join("retained")).unwrap(), "retained");
        assert!(std::fs::symlink_metadata(&linked_cache).is_err(), "prior cache symlink was retained");
        for cache in cache_paths.into_iter().filter(|cache| cache.exists()) { std::fs::remove_dir_all(cache).unwrap(); }
        drop(retained_lease);
        eprintln!("measured offline pre-seeded npm cache control and distinct fresh call caches; two project npm environment routes, distinct trusted empty configurations, real npm loader isolation and hostile-source control, unrelated/managed controls in {:?}", started.elapsed());
    }

    #[test]
    fn project_npm_rejects_changed_trusted_configuration_sources() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("changed npm configuration fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        use std::os::unix::fs::PermissionsExt;
        let mut released = Vec::new();
        for name in ["npm-user.npmrc", "npm-global.npmrc"] {
            for changed in ["content", "link", "hardlink", "replacement", "permissions", "directory"] {
                let root = root();
                let project = root.0.join("project");
                let _project = in_project(&project).unwrap();
                let _store = for_call(&root.0.join("tools-home"), false).unwrap();
                let (store, _) = current().unwrap();
                let file = store.runtime.join(name);
                if !file.exists() { std::fs::write(&file, "").unwrap(); }
                match changed {
                    "content" => std::fs::write(&file, "registry=https://untrusted.example/\n").unwrap(),
                    "permissions" => std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o622)).unwrap(),
                    _ => {
                        let outside = root.0.join("outside/config");
                        std::fs::write(&outside, "").unwrap();
                        std::fs::remove_file(&file).unwrap();
                        match changed {
                            "link" => std::os::unix::fs::symlink(&outside, &file).unwrap(),
                            "hardlink" => std::fs::hard_link(&outside, &file).unwrap(),
                            "replacement" => std::fs::rename(&outside, &file).unwrap(),
                            "directory" => std::fs::create_dir(&file).unwrap(),
                            _ => unreachable!(),
                        }
                    }
                }
                let mut command = std::process::Command::new("bash");
                command.args(["-c", "npm install"]).current_dir(&project);
                if mounts().is_ok() || mount_is_authorized(&store.runtime, crate::sandbox::spawn::Access::ReadOnly) { released.push(format!("{name}/{changed}/mount")); }
                match environment(&mut command, true) {
                    Ok(_) => released.push(format!("{name}/{changed}")),
                    Err(why) => assert!(why.to_string().contains("operator"), "missing configuration repair owner: {why}"),
                }
            }
        }
        eprintln!("measured twelve changed trusted npm configuration sources without executing an install");
        assert!(released.is_empty(), "project npm accepted changed configuration sources: {released:?}");
    }

    #[test]
    fn project_npm_refuses_when_fallback_store_preparation_fails() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("npm fallback configuration fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = root();
        let project = root.0.join("project");
        let _project = in_project(&project).unwrap();
        let home = root.0.join("tools-home");
        let store = Store::prepare_tools_store(&home).unwrap();
        let _layout = crate::storage::Layout::hold_for_this_thread(&home);
        let before = CURRENT.with(|held| held.replace(None));
        let _restore = Held(before);
        for name in ["npm-user.npmrc", "npm-global.npmrc"] {
            let file = store.runtime.join(name);
            std::fs::write(&file, "registry=https://untrusted.example/\n").unwrap();
            assert!(current().is_none(), "fallback control did not fail trusted store preparation");
            let mut command = std::process::Command::new("bash");
            command.args(["-c", "npm install"]).current_dir(&project);
            let why = environment(&mut command, true).expect_err("npm ran without a trusted fallback configuration store").to_string();
            assert!(why.contains("operator") && why.contains("Nothing ran"), "{why}");
            std::fs::write(file, "").unwrap();
        }
        assert!(current().is_some(), "repaired fallback store did not prepare");
        eprintln!("measured both corrupt fallback sources, fail-closed npm execution and repaired-store control without an installer");
    }

    #[test]
    fn project_npm_execution_pins_local_mode_over_configuration() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("npm local mode execution fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = root();
        let project = root.0.join("project");
        let _project = in_project(&project).unwrap();
        let _store = for_call(&root.0.join("tools-home"), false).unwrap();
        std::fs::write(root.0.join("outside/npmrc"), "global=true\nworkspace=../outside\n").unwrap();
        let mut command = std::process::Command::new("bash");
        command.args(["-c", "npm install"]).current_dir(&project);
        command.env("npm_config_global", "true").env("NPM_CONFIG_GLOBAL", "true").env("npm_config_location", "global").env("NPM_CONFIG_LOCATION", "global").env("npm_config_workspaces", "true").env("NPM_CONFIG_WORKSPACES", "true");
        command.env("NPM_CONFIG_GLOBALCONFIG", root.0.join("outside/npmrc"));
        environment(&mut command, true).unwrap();
        for (key, value) in [("npm_config_global", "false"), ("NPM_CONFIG_GLOBAL", "false"), ("npm_config_location", "project"), ("NPM_CONFIG_LOCATION", "project"), ("npm_config_workspaces", "false"), ("NPM_CONFIG_WORKSPACES", "false")] {
            assert!(command.get_envs().any(|(held_key, held_value)| held_key == key && held_value == Some(std::ffi::OsStr::new(value))), "{key} did not override lower-precedence npm configuration");
        }
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["-c", "npm install"]);
        let mut unrelated = std::process::Command::new("bash");
        unrelated.args(["-c", "printf kept"]).current_dir(&project).env("npm_config_global", "true");
        environment(&mut unrelated, true).unwrap();
        assert!(unrelated.get_envs().any(|(key, value)| key == "npm_config_global" && value == Some(std::ffi::OsStr::new("true"))));
        let mut managed = std::process::Command::new("bash");
        managed.args(["-c", "npm install -g mcp"]).current_dir(&project);
        environment(&mut managed, true).unwrap();
        assert!(!managed.get_envs().any(|(key, _)| key == "npm_config_global"));
        let mut wrong = std::process::Command::new("bash");
        wrong.args(["-c", "npm install"]).current_dir(root.0.join("outside"));
        assert!(environment(&mut wrong, true).is_err());
    }

    #[test]
    fn attached_short_option_values_are_not_reinterpreted() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("pip attached option destination fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = root();
        let project = root.0.join("project");
        std::os::unix::fs::symlink(root.0.join("outside"), project.join("=weather")).unwrap();
        let _project = in_project(&project).unwrap();
        let mut released = Vec::new();
        for command in ["python3 -m pip install -t=weather/vendor mcp", "python3 -m pip install -t weather/vendor -r=weather/requirements.txt"] {
            if install_call_refusal("Bash", &json!({"command":command})).is_none() { released.push(command); }
        }
        assert!(install_call_refusal("Bash", &json!({"command":"python3 -m pip install -tweather/vendor -rweather/requirements.txt"})).is_none());
        assert!(install_call_refusal("Bash", &json!({"command":"python3 -m pip install --target=weather/vendor --requirement=weather/requirements.txt"})).is_none());
        eprintln!("measured short-equals policy/executor spelling controls with real inside and outside requirement files, plus attached/long-equals positives");
        assert!(released.is_empty(), "the policy rewrote the installer's actual option value: {released:?}");
    }

    #[test]
    fn ambient_npm_destination_modes_stay_refused() {
        let test = "install::tools::project_local_installs::ambient_npm_destination_modes_stay_refused";
        let settings = ["NPM_CONFIG_GLOBAL", "npm_config_prefix", "NPM_CONFIG_LOCATION", "NPM_CONFIG_WORKSPACE", "NPM_CONFIG_WORKSPACES", "NPM_CONFIG_USERCONFIG", "NPM_CONFIG_GLOBALCONFIG"];
        if std::env::var_os("RESOLUTE_NPM_DESTINATION_CONTROL").is_none() {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact", test, "--nocapture"]).env("RESOLUTE_NPM_DESTINATION_CONTROL", "1");
            for name in settings { child.env(name, "outside"); }
            let output = child.output().unwrap();
            eprintln!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            assert!(output.status.success());
            assert!(String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed; 0 failed; 0 ignored;"), "the test owner repairs the exact child filter to select one measured test and retries: {}", String::from_utf8_lossy(&output.stdout));
            return;
        }
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("npm destination environment fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = root();
        let project = root.0.join("project");
        {
            let _held = crate::config::held::hold_for_this_session(&project, crate::config::built_in().clone());
            assert!(install_call_refusal("Bash", &json!({"command":"npm install mcp"})).is_none(), "environment withheld from a tool changed its classification");
        }
        for name in settings {
            let config = crate::config::from_str_for_test(&format!("[tools]\nenvironment = [\"{name}\"]\n"));
            let _held = crate::config::held::hold_for_this_session(&project, config);
            assert!(install_call_refusal("Bash", &json!({"command":"npm install mcp"})).is_some(), "passed {name} selected an unproved destination");
        }
        eprintln!("measured seven effective passed npm destination modes and withheld environment control");
    }

    #[test]
    fn a_project_npm_install_refused_for_its_npmrc_names_the_line_that_moves_it() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("a project npm install refused for its .npmrc", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = root();
        let project = root.0.join("project");
        let _project = in_project(&project).unwrap();
        assert!(install_call_refusal("Bash", &json!({"command":"npm install mcp"})).is_none(), "the control failed: a plain project npm install was refused before any .npmrc");
        let mut unnamed = Vec::new();
        for (setting, shown) in [("prefix=../outside", "prefix=../outside"), ("; a comment\nglobal=true", "global=true"), ("location = global", "location = global"), ("userconfig=../outside/npmrc\u{1b}[2J", "userconfig=../outside/npmrc[2J")] {
            std::fs::write(project.join(".npmrc"), setting).unwrap();
            let why = install_call_refusal("Bash", &json!({"command":"npm install mcp"})).unwrap_or_default();
            if !why.contains(".npmrc") || !why.contains(&format!("`{shown}`")) || why.contains('\u{1b}') || why.contains("pip install") { unnamed.push((setting, why)); }
        }
        std::fs::write(project.join(".npmrc"), "prefix=../outside").unwrap();
        let other = install_call_refusal("Bash", &json!({"command":"npm install ../outside/pkg.tgz"})).unwrap_or_default();
        std::fs::remove_file(project.join(".npmrc")).unwrap();
        assert!(!other.is_empty() && !other.contains("prefix=../outside"), "the control failed: an install refused for its own argument was blamed on the .npmrc line: {other}");
        assert!(unnamed.is_empty(), "a project npm install refused because an npm configuration moves where it installs did not name that file and line, or showed a control character: {unnamed:#?}");
    }

    #[test]
    fn project_dependencies_use_ordinary_bash_without_releasing_other_installs() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("project dependency routing fixtures", Some(&reason), "this library gate after the operator frees scratch space");
            return;
        }
        let root = root();
        let project = root.0.join("project");
        let exact = "python3 -m pip install --target weather/vendor -r weather/requirements.txt";
        assert!(install_call_refusal("Bash", &json!({"command":exact})).is_some(), "an install without an explicit project context was released");
        let _project = in_project(&project).unwrap();
        {
            let _elsewhere = in_project(&root.0.join("outside")).unwrap();
            assert!(install_call_refusal("Bash", &json!({"command":exact})).is_some());
        }
        assert!(install_call_refusal("Bash", &json!({"command":exact})).is_none());
        assert!(std::thread::spawn(move || install_call_refusal("Bash", &json!({"command":exact}))).join().unwrap().is_some(), "an unrelated worker inherited project authority");
        let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _elsewhere = in_project(&root.0.join("outside")).unwrap();
            panic!("project scope unwind control");
        }));
        assert!(unwind.is_err() && install_call_refusal("Bash", &json!({"command":exact})).is_none());
        let refused = [
            "python3 -m pip install --target /tmp/vendor mcp",
            "python3 -m pip install --target /etc mcp",
            "python3 -m pip install --target ~/.local/lib mcp",
            "python3 -m pip install --target=~/vendor mcp",
            "python3 -m pip install -t~other/vendor mcp",
            "python3 -m pip install -t ../outside mcp",
            "python3 -m pip install -t=/tmp/vendor mcp",
            "python3 -m pip install -t escape/vendor mcp",
            "python3 -m pip install -t weather/vendor -r ../outside/requirements.txt",
            "python3 -m pip install -t weather/vendor -r escape/requirements.txt",
            "python3 -m pip install --prefix weather/vendor mcp",
            "python3 -m pip install --root weather/vendor mcp",
            "env X=1 python3 -m pip install -t weather/vendor mcp",
            "command python3 -m pip install -t weather/vendor mcp",
            "python3 -m pip install -t weather/vendor mcp | cat",
            "python3 -m pip install -t weather/vendor mcp > output",
            "npm install -g mcp", "npm install --prefix ../outside mcp",
        ];
        for command in refused {
            if command == "npm install -g mcp" { assert!(installation(command)); continue; }
            assert!(install_call_refusal("Bash", &json!({"command":command})).is_some(), "an unsupported destination or wrapper was released: {command}");
        }
        let ordinary = [exact, "python3 -m pip install --target weather/vendor 'mcp>=1.2,<2'", "python3 -m pip install --target=weather/vendor -r weather/requirements.txt", "python3 -m pip install -t weather/vendor -r weather/requirements.txt", "pip install -t weather/vendor mcp", "pip3 install --target=weather/vendor mcp", "python3 -m pip install -tweather/vendor -rweather/requirements.txt", "npm install", "npm install mcp"];
        let held: Vec<_> = ordinary.iter().filter_map(|command| install_call_refusal("Bash", &json!({"command":command})).map(|why| format!("{command}: {why}"))).collect();
        assert!(install_call_refusal("Process", &json!({"action":"submit","data":exact})).is_some(), "typing an install into a job gained the foreground project exception");
        for setting in ["global=true", "prefix=../outside", "location=global", "workspace=../outside", "userconfig=../outside/npmrc"] {
            std::fs::write(project.join(".npmrc"), setting).unwrap();
            assert!(install_call_refusal("Bash", &json!({"command":"npm install mcp"})).is_some(), "npm configuration selected an unproved destination: {setting}");
        }
        std::fs::remove_file(project.join(".npmrc")).unwrap();
        std::fs::write(root.0.join("package.json"), r#"{"workspaces":["project"]}"#).unwrap();
        assert!(install_call_refusal("Bash", &json!({"command":"npm install"})).is_some());
        std::fs::remove_file(root.0.join("package.json")).unwrap();
        std::fs::write(project.join("package.json"), r#"{"workspaces":["../outside"]}"#).unwrap();
        assert!(install_call_refusal("Bash", &json!({"command":"npm install"})).is_some());
        std::fs::write(project.join("package.json"), "{}").unwrap();
        std::os::unix::fs::symlink(root.0.join("outside"), project.join("workspace-link")).unwrap();
        std::fs::write(project.join("package.json"), r#"{"workspaces":["workspace-link"]}"#).unwrap();
        assert!(install_call_refusal("Bash", &json!({"command":"npm install"})).is_some());
        std::fs::write(project.join("package.json"), "{}").unwrap();
        std::os::unix::fs::symlink(root.0.join("outside"), project.join("node_modules")).unwrap();
        assert!(install_call_refusal("Bash", &json!({"command":"npm install mcp"})).is_some());
        std::fs::remove_file(project.join("node_modules")).unwrap();
        std::fs::remove_file(project.join("package.json")).unwrap();
        std::fs::write(root.0.join("package.json"), "{}").unwrap();
        assert!(install_call_refusal("Bash", &json!({"command":"npm install mcp"})).is_some());
        std::fs::remove_file(root.0.join("package.json")).unwrap();
        std::fs::write(project.join("package.json"), "{}").unwrap();
        for requirement in ["-e git+https://example.test/repository", "--index-url https://example.test/simple", "--extra-index-url https://example.test/simple", "--trusted-host example.test", "-r ../outside/requirements.txt", "mcp @ https://example.test/package.whl", "../outside/package"] {
            std::fs::write(project.join("weather/requirements.txt"), requirement).unwrap();
            assert!(install_call_refusal("Bash", &json!({"command":exact})).is_some(), "requirements content changed install policy: {requirement}");
        }
        std::fs::write(project.join("weather/requirements.txt"), "mcp>=1.2,<2\n").unwrap();
        for command in refused {
            if installation(command) { continue; }
            let why = install_call_refusal("Bash", &json!({"command":command})).unwrap();
            assert!(!why.contains("can run this exact command") && !why.contains("own terminal") && why.contains("--target <folder in the project>"));
        }
        eprintln!("measured exact manual line, pip target forms, inline/bare requirements, anchored project npm, seven unsafe requirement directives/sources, and preserved destination/wrapper/job controls");
        assert!(held.is_empty(), "project-local dependencies still took the managed-install refusal: {held:#?}");
    }
}

#[cfg(test)]
mod project_npm_cache_namespace_lifetime {
    use super::*;

    #[test]
    fn a_live_cache_lease_keeps_files_without_retaining_the_namespace_holder() {
        if let Some(reason) = crate::enforcement::scratch_short_of(1024 * 1024) {
            crate::enforcement::stood_down("project npm cache namespace lifetime", Some(&reason), "this filtered library gate after the operator frees scratch space");
            return;
        }
        std::thread::spawn(|| {
            crate::sandbox::netns::with_scratch_holder_probe(|holder, scratch| {
                let started = std::time::Instant::now();
                let mut command = std::process::Command::new("bash");
                command.args(["-c", "npm install"]);
                let (path, lease) = fresh_project_npm_cache(&command, false).unwrap();
                assert_eq!(path, scratch.canonicalize().unwrap().join("tmp").join(&lease.key.2));
                let marker = path.join("retained");
                std::fs::write(&marker, "cache payload").unwrap();
                let holder_live_control = holder.upgrade().is_some();
                let cache_live_control = std::fs::read_to_string(&marker).unwrap() == "cache payload";
                assert!(holder_live_control && cache_live_control, "the actual Holder/cache controls were not live before release");
                crate::sandbox::netns::release_session_namespaces();
                let holder_released = holder.upgrade().is_none();
                let namespace_cleared = crate::sandbox::netns::session_namespace_id() == 0;
                let files_kept = std::fs::read_to_string(&marker).unwrap() == "cache payload" && scratch.is_dir();
                drop(lease);
                let cache_cleaned = !path.exists();
                let scratch_cleaned = !scratch.exists();
                eprintln!("cache_namespace_lifetime_row={}", serde_json::json!({"holder_live_control":holder_live_control,"cache_live_control":cache_live_control,"holder_released":holder_released,"namespace_cleared":namespace_cleared,"files_kept":files_kept,"cache_cleaned":cache_cleaned,"scratch_cleaned":scratch_cleaned}));
                eprintln!("measured actual cache lease, Holder release and scratch cleanup in {:?}", started.elapsed());
                assert!(holder_released && namespace_cleared && files_kept && cache_cleaned && scratch_cleaned, "a cache lease retained namespace authority or lost its useful files/cleanup");
            }).unwrap();
        }).join().unwrap();
    }
}
