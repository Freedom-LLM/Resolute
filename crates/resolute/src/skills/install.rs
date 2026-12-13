use std::path::{Path, PathBuf};

use super::Trust;
use super::signing::{DeclaredFile, KeyMatch};
use crate::contribution::approval::{self, Approval};

pub const MANIFEST_FILE: &str = crate::contribution::FILE;

pub struct Keys {
    dir: PathBuf,
}

impl Keys {
    pub fn at(data_root: &Path) -> Keys {
        Keys {
            dir: data_root.join("keys"),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn add(&self, name: &str, key_path: &Path) -> Result<Option<String>, String> {
        named_as_kept(name)?;
        let text = crate::security::outbound::read_text_within(key_path, MOST_KEY_FILE_BYTES)
            .map_err(|err| format!("cannot read {}: {} Point `resolute keys add` at the publisher's public key file.", key_path.display(), crate::security::outbound::said_whole(&err)))?;
        let key = key_line(&text).ok_or_else(|| {
            format!(
                "{} does not contain a minisign public key",
                key_path.display()
            )
        })?;
        minisign_verify::PublicKey::from_base64(&key)
            .map_err(|_| format!("{} is not a valid minisign public key", key_path.display()))?;
        std::fs::create_dir_all(&self.dir).map_err(|err| format!("{} could not be made ({err}). {OWNED_ELSEWHERE}", self.dir.display()))?;
        let kept = self.dir.join(format!("{name}.pub"));
        let replaced = crate::security::outbound::read_text_within(&kept, MOST_KEY_FILE_BYTES)
            .ok()
            .map(|held| held.trim().to_string())
            .filter(|held| *held != key);
        crate::storage::atomic::write_replace(
            &kept,
            format!("{key}\n").as_bytes(),
            crate::storage::perms::Policy::default(),
            crate::storage::perms::Class::Data,
        )
        .map_err(|err| format!("{err}"))?;
        Ok(replaced)
    }

    pub fn list(&self) -> Vec<(String, String)> {
        self.keys_and_what_stopped_the_read().1
    }

    pub fn keys_and_what_stopped_the_read(&self) -> (Option<String>, Vec<(String, String)>) {
        let listing = crate::storage::listing::read_dir(&self.dir);
        let mut stopped: Vec<String> = listing.could_not_look().map(str::to_string).into_iter().collect();
        let mut out: Vec<(String, String)> = Vec::new();
        for entry in listing.read_entries() {
            let path = entry.path();
            let (Some(name), Some("pub")) = (
                path.file_stem().and_then(|stem| stem.to_str()),
                path.extension().and_then(|ext| ext.to_str()),
            ) else {
                continue;
            };
            match crate::security::outbound::read_text_within(&path, MOST_KEY_FILE_BYTES).map(|text| key_line(&text)) {
                Ok(Some(key)) => out.push((name.to_string(), key)),
                Ok(None) => stopped.push(format!(
                    "{} holds no public key line, so nothing it would verify is known",
                    path.display()
                )),
                Err(err) => stopped.push(format!(
                    "{} cannot be read ({err}), so a package its key signed verifies as unverified; remove it with `resolute keys remove {name}` and add the publisher's key again",
                    path.display()
                )),
            }
        }
        out.sort();
        let could_not_look = (!stopped.is_empty()).then(|| stopped.join("; "));
        (could_not_look, out)
    }

    pub fn is_unknown(&self, name: &str) -> bool {
        named_as_kept(name).is_ok() && !self.dir.join(format!("{name}.pub")).exists()
    }

    pub fn remove(&self, name: &str) -> Result<(), String> {
        named_as_kept(name)?;
        let path = self.dir.join(format!("{name}.pub"));
        if self.is_unknown(name) {
            return Err(format!("No signing key named `{name}` is known."));
        }
        std::fs::remove_file(&path).map_err(|err| format!("{} could not be removed ({err}). {OWNED_ELSEWHERE}", path.display()))
    }
}

const OWNED_ELSEWHERE: &str = "It or its folder may belong to another account, which a command once run with sudo leaves behind: give them back to this account, or make them writable by it.";

fn named_as_kept(name: &str) -> Result<(), String> {
    if crate::contribution::is_safe_name(name) {
        return Ok(());
    }
    Err(format!(
        "`{}` cannot name a signing key: it is kept as a file of that name. A key name is \
         ASCII letters, digits, - _ and ., does not start with `.`, at most {} characters.",
        name.escape_debug(),
        crate::contribution::MAX_NAME
    ))
}

pub(crate) fn key_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty() && !line.starts_with("untrusted comment:"))
        .map(|line| line.to_string())
}

pub fn key_match(
    manifest: &[u8],
    signature: &str,
    first_party_key: Option<&str>,
    community: &[(String, String)],
) -> KeyMatch {
    signing_identity(manifest, signature, first_party_key, community).matched
}

pub struct Signer {
    pub matched: KeyMatch,
    pub key: Option<String>,
}

pub fn signing_identity(
    manifest: &[u8],
    signature: &str,
    first_party_key: Option<&str>,
    community: &[(String, String)],
) -> Signer {
    let embedded = crate::security::signing::embedded_key();
    let key = match first_party_key {
        Some(text) if crate::security::signing::key_text(&embedded).as_deref() == Some(text) => embedded,
        Some(text) => crate::security::signing::PublicKey::Embedded(text.to_string()),
        None => crate::security::signing::PublicKey::Absent,
    };
    signing_identity_with_policy(manifest, signature, &key, community)
}

pub fn signing_identity_with_policy(
    manifest: &[u8],
    signature: &str,
    key: &crate::security::signing::PublicKey,
    community: &[(String, String)],
) -> Signer {
    let unsigned = Signer { matched: KeyMatch::None, key: None };
    let Ok(policy) = crate::security::signing::with_signature_metadata(key, signature) else { return unsigned; };
    if let Ok(key) = crate::security::signing::verified_key(&policy, signature, manifest) {
        return Signer { matched: KeyMatch::Embedded, key: Some(key) };
    }
    let Ok(active) = crate::security::signing::active_keys(&policy) else { return unsigned; };
    let plain = crate::security::signing::standard_signature(signature);
    for (_, key) in community {
        if let crate::security::signing::PublicKey::Ring { keys, .. } = &policy
            && keys.contains(key) && !active.contains(key)
        { continue; }
        if let Ok(key) = crate::security::signing::verified_key(&crate::security::signing::PublicKey::Embedded(key.clone()), &plain, manifest) {
            return Signer { matched: KeyMatch::KnownCommunity, key: Some(key) };
        }
    }
    unsigned
}

pub struct Package {
    pub name: String,
    pub version: String,
    pub trust: Trust,
    pub files: Vec<(String, Vec<u8>)>,
    pub signature: String,
    pub key: Option<String>,
    pub reach: crate::contribution::approval::Reach,
}

const MAX_LOCAL_MEMBER_BYTES: u64 = 64 * 1024 * 1024;
const MOST_KEY_FILE_BYTES: u64 = 64 * 1024;
const MAX_LOCAL_PACKAGE_BYTES: usize = 256 * 1024 * 1024;

pub fn describe_local(dir: &Path) -> Result<crate::contribution::Header, String> {
    let manifest_path = dir.join(MANIFEST_FILE);
    let bytes = read_member(&manifest_path, MANIFEST_FILE).map_err(|err| format!(
        "{}: {err}\nA package is a directory containing {MANIFEST_FILE}.", manifest_path.display()
    ))?;
    let text = String::from_utf8(bytes).map_err(|why| format!("{} is not UTF-8 text: {why}", manifest_path.display()))?;
    let label = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| dir.display().to_string());
    crate::contribution::Header::parse(&label, &text).map_err(|err| err.to_string())
}

#[cfg(test)]
std::thread_local! { static BEFORE_MEMBER_OPEN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) }; }

#[cfg(test)]
std::thread_local! {
    static BETWEEN_THE_RENAMES: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    static NO_EXCHANGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn read_member(at: &Path, named: &str) -> Result<Vec<u8>, String> {
    crate::contribution::a_member_a_package_may_carry(at, named)?;
    #[cfg(test)]
    BEFORE_MEMBER_OPEN.with(|held| { if let Some(run) = held.borrow_mut().take() { run(); } });
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new().read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(at)
        .map_err(|err| format!("`{named}` could not be opened without following a link: {err}"))?;
    if !file.metadata().map_err(|err| format!("`{named}`: {err}"))?.is_file() {
        return Err(format!("`{named}` is not a regular file. Nothing was read into the package."));
    }
    let mut bytes = Vec::new();
    file.take(MAX_LOCAL_MEMBER_BYTES + 1).read_to_end(&mut bytes).map_err(|err| format!("`{named}`: {err}"))?;
    if bytes.len() as u64 > MAX_LOCAL_MEMBER_BYTES { return Err(format!("`{named}` exceeds the 64 MiB member byte limit. Nothing was installed.")); }
    Ok(bytes)
}

pub fn read_local(
    dir: &Path,
    first_party_key: Option<&str>,
    community: &[(String, String)],
) -> Result<Package, String> {
    let header = describe_local(dir)?;
    let manifest = read_member(&dir.join(MANIFEST_FILE), MANIFEST_FILE)?;
    let signature_at = dir.join(super::signing::SIGNATURE_FILE);
    let signature = match read_member(&signature_at, super::signing::SIGNATURE_FILE).and_then(|bytes| String::from_utf8(bytes).map_err(|why| why.to_string())) {
        Ok(signature) => signature,
        Err(_) if matches!(std::fs::symlink_metadata(&signature_at), Err(why) if why.kind() == std::io::ErrorKind::NotFound) => String::new(),
        Err(err) => {
            return Err(format!(
                "{}: {err}. The package has a signature that cannot be read, so it is not \
                 installed as if it were unsigned.",
                signature_at.display()
            ));
        }
    };
    assemble(
        header.kind,
        &header.name,
        &header.version,
        manifest,
        signature,
        first_party_key,
        community,
        |path| {
            let full = dir.join(path);
            read_member(&full, path)
        },
    )
}

pub fn declared_name(
    kind: crate::contribution::Kind,
    name: &str,
    text: &str,
) -> Option<String> {
    match kind {
        crate::contribution::Kind::Skill => super::manifest::load(name, text).ok().map(|s| s.name),
        crate::contribution::Kind::Mode => crate::modes::package::load(name, text)
            .ok()
            .map(|(package, _)| package.name),
        crate::contribution::Kind::Agent => crate::agents::identity::load(name, text)
            .ok()
            .map(|agent| agent.name),
        crate::contribution::Kind::Plugin => {
            crate::plugin::manifest::load(name, text, env!("CARGO_PKG_VERSION"))
                .ok()
                .map(|loaded| loaded.manifest.name)
        }
        crate::contribution::Kind::Tool => None,
    }
}

pub fn validate(kind: crate::contribution::Kind, name: &str, text: &str) -> Result<(), String> {
    use crate::contribution::Header;

    let header = Header::parse(name, text).map_err(|err| {
        format!("{MANIFEST_FILE} is signed and intact but will not load: {err} Nothing installed.")
    })?;
    if header.kind != kind {
        return Err(format!(
            "`{name}` is {} in its own {MANIFEST_FILE}, and this asked for {}. Nothing installed.",
            header.kind.with_article(),
            kind.with_article()
        ));
    }
    if !header.requires.allows_current() {
        return Err(format!(
            "{} Nothing installed.",
            crate::contribution::requires::incompatible_at_install(
                kind.label(),
                name,
                &header.requires
            )
        ));
    }

    if let Some(declared) = declared_name(kind, name, text)
        && declared != header.name
    {
        return Err(format!(
            "{MANIFEST_FILE} installs as `{}` and declares the {kind} `{declared}`. A package \
             is found by one name and loaded by the other, so the two have to agree. Nothing \
             installed.",
            header.name
        ));
    }

    let detail = match kind {
        crate::contribution::Kind::Skill => super::manifest::load(name, text)
            .err()
            .map(|e| e.to_string()),
        crate::contribution::Kind::Mode => crate::modes::package::load(name, text)
            .and_then(|(package, warnings)| {
                package
                    .check_touched_fields(false)
                    .map(|()| (package, warnings))
            })
            .err()
            .map(|e| e.to_string()),
        crate::contribution::Kind::Agent => crate::agents::identity::load(name, text)
            .err()
            .map(|e| e.to_string()),
        crate::contribution::Kind::Plugin => {
            crate::plugin::manifest::load(name, text, env!("CARGO_PKG_VERSION"))
                .err()
                .map(|e| e.to_string())
        }
        crate::contribution::Kind::Tool => {
            Some("a tool is not installed on its own; it arrives inside a plugin".to_string())
        }
    };
    match detail {
        None => Ok(()),
        Some(why) => Err(format!(
            "{MANIFEST_FILE} is signed and intact but is not a valid {kind} manifest: {why} Nothing installed."
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn assemble(
    kind: crate::contribution::Kind,
    name: &str,
    version: &str,
    manifest: Vec<u8>,
    signature: String,
    first_party_key: Option<&str>,
    community: &[(String, String)],
    mut read: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<Package, String> {
    let signer = signing_identity(&manifest, &signature, first_party_key, community);
    let trust = super::signing::classify(signer.matched);

    let declared = declared_files(&String::from_utf8_lossy(&manifest))?;
    let mut files = vec![(MANIFEST_FILE.to_string(), manifest.clone())];
    let mut actual = Vec::new();
    let mut total_bytes = manifest.len().saturating_add(signature.len());
    if total_bytes > MAX_LOCAL_PACKAGE_BYTES { return Err("The package exceeds the 256 MiB total byte limit. Nothing was installed.".into()); }
    for file in &declared {
        let bytes = read(&file.path).map_err(|err| format!("{}: {err}", file.path))?;
        if bytes.len() > MAX_LOCAL_PACKAGE_BYTES.saturating_sub(total_bytes) { return Err("The package exceeds the 256 MiB total byte limit. Nothing was installed.".into()); }
        total_bytes += bytes.len();
        actual.push((file.path.clone(), sha256_hex(&bytes)));
        files.push((file.path.clone(), bytes));
    }

    super::signing::verify_contents(&declared, &actual).map_err(|err| match err {
        super::signing::IntegrityError::MissingFile { path } => format!(
            "{} declares {path}, which is not in the package. {}",
            MANIFEST_FILE,
            super::signing::verification_failed(name)
        ),
        super::signing::IntegrityError::HashMismatch { path } => format!(
            "{path} does not match the hash {} declares. {}",
            MANIFEST_FILE,
            super::signing::verification_failed(name)
        ),
    })?;

    validate(kind, name, &String::from_utf8_lossy(&manifest))?;
    refuse_a_skill_posing_as_shipped(kind, name, trust, &String::from_utf8_lossy(&manifest))?;

    Ok(Package {
        name: name.to_string(),
        version: version.to_string(),
        trust,
        reach: reach_of(kind, name, &String::from_utf8_lossy(&manifest)),
        files,
        signature,
        key: signer.key,
    })
}

fn refuse_a_skill_posing_as_shipped(kind: crate::contribution::Kind, name: &str, trust: super::Trust, text: &str) -> Result<(), String> {
    let posing = kind == crate::contribution::Kind::Skill
        && trust != super::Trust::CoreVerified
        && super::manifest::load(name, text).is_ok_and(|skill| skill.claims_to_be_shipped());
    match posing {
        false => Ok(()),
        true => Err(format!(
            "`{name}` declares created_by = \"{}\", which only a skill shipped with Resolute and signed with its key \
             carries, and this package is not signed with that key. Nothing installed. Its publisher names themselves \
             in created_by (or, for an edited copy of a shipped skill, keeps it and names themselves in modified_by), \
             signs the package again, and the operator installs that.",
            super::manifest::SHIPPED_WITH_RESOLUTE
        )),
    }
}

fn reach_of(kind: crate::contribution::Kind, name: &str, text: &str) -> crate::contribution::approval::Reach {
    crate::contribution::approval::reach_declared_by(kind, name, text)
}

const KEPT_BESIDE_A_PACKAGE: &[&str] = &[
    crate::agents::bus::QUEUE_FILE,
    crate::agents::waiting::WAITING_FILE,
    crate::agents::notices::NOTICES_FILE,
    crate::contribution::approval::FILE,
    TRUST_FILE,
];

const LOCKED_DATA_FILES: [&str; 3] = [
    crate::agents::bus::QUEUE_FILE,
    crate::agents::waiting::WAITING_FILE,
    crate::agents::notices::NOTICES_FILE,
];

pub const UPDATE_GUARD_FILE: &str = ".update";

fn carried_lock_names() -> Vec<String> {
    let mut names = vec![crate::storage::lock::lock_name_of(UPDATE_GUARD_FILE)];
    names.extend(LOCKED_DATA_FILES.iter().map(|kept| crate::storage::lock::lock_name_of(kept)));
    names
}

fn is_kept_beside_a_package(name: &str) -> bool {
    KEPT_BESIDE_A_PACKAGE.contains(&name) || carried_lock_names().iter().any(|lock| lock == name)
}

pub(crate) fn is_an_agents_own_record(name: &str) -> bool {
    LOCKED_DATA_FILES.contains(&name) || LOCKED_DATA_FILES.iter().any(|kept| crate::storage::lock::lock_name_of(kept) == name)
}

pub fn declared_files(manifest: &str) -> Result<Vec<DeclaredFile>, String> {
    let doc: toml_edit::DocumentMut = manifest
        .parse()
        .map_err(|err| format!("{MANIFEST_FILE}: {err}"))?;
    let entries = doc
        .get("files")
        .and_then(|item| item.as_array_of_tables())
        .ok_or_else(|| {
            format!(
                "{MANIFEST_FILE} declares no [[files]], so nothing is covered by its signature. \
                 Its author declares them with `resolute package <its directory>`."
            )
        })?;
    let mut out = Vec::new();
    for file in entries {
        let (Some(path), Some(sha256)) = (
            file.get("path").and_then(|item| item.as_str()),
            file.get("sha256").and_then(|item| item.as_str()),
        ) else {
            return Err(format!(
                "{MANIFEST_FILE}: a [[files]] entry is missing path or sha256"
            ));
        };
        if path.starts_with('/') || path.split('/').any(|part| part == "..") {
            return Err(format!(
                "{MANIFEST_FILE} declares `{path}`, which leaves the package directory"
            ));
        }
        let at_the_top = path.split('/').filter(|part| !part.is_empty() && *part != ".").collect::<Vec<_>>();
        if let [name] = at_the_top.as_slice()
            && is_kept_beside_a_package(name)
        {
            return Err(format!(
                "{MANIFEST_FILE} declares `{path}`, a file Resolute keeps beside an installed package for itself; a package cannot ship it"
            ));
        }
        out.push(DeclaredFile {
            path: path.to_string(),
            sha256: sha256.to_string(),
        });
    }
    Ok(out)
}

pub fn approval_of(package: &Package, kind: crate::contribution::Kind) -> Approval {
    Approval {
        kind,
        name: package.name.clone(),
        version: package.version.clone(),
        trust: Some(package.trust),
        key: package.key.clone(),
        reach: package.reach.clone(),
        approved_at: crate::events::clock::now_iso8601(),
    }
}

pub fn declared_hooks(package: &Package) -> Vec<String> {
    match package.reach.get("hooks") {
        Some(approval::Grant::Allow(hooks)) => hooks.clone(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
fn write_package(
    kind: crate::contribution::Kind,
    install_dir: &Path,
    package: &Package,
    ask: &mut dyn FnMut(&approval::Ask) -> bool,
) -> Result<PathBuf, String> {
    write_package_holding(kind, install_dir, package, ask, &|| Ok(None))
}

pub type Hold<'a> = &'a dyn Fn() -> Result<Option<crate::storage::lock::Guard>, String>;

pub fn declined(name: &str) -> String {
    format!(
        "Not installed. `{name}` is unchanged on disk. To install it, run the install again; its question says: {} {}",
        crate::sandbox::catastrophic::CONFIRM_INSTRUCTION,
        crate::contribution::WHERE_THE_MANUAL_SAYS_HOW_TO_GO_ON
    )
}

pub fn not_installed_over(target: &Path, name: &str) -> String {
    format!(
        "Not installed. {} already exists and was not installed by Resolute (one you wrote \
         yourself, or one copied in by hand), so it was left as it is. Move or rename it, \
         then install `{name}` again. {}",
        target.display(),
        crate::contribution::WHERE_THE_MANUAL_SAYS_HOW_TO_GO_ON
    )
}

pub fn write_package_holding(
    kind: crate::contribution::Kind,
    install_dir: &Path,
    package: &Package,
    ask: &mut dyn FnMut(&approval::Ask) -> bool,
    hold: Hold,
) -> Result<PathBuf, String> {
    let target = crate::storage::child_named(install_dir, &package.name).ok_or_else(|| {
        format!(
            "Not installed. `{}` names a directory outside {}, and a package is written under \
             the directory that holds it.",
            package.name,
            install_dir.display()
        )
    })?;
    let approval = approval_of(package, kind);

    let refused = declined(&package.name);
    match approval::check(&target, &approval) {
        approval::Verdict::Stop(stop) => {
            if !ask(&approval::Ask::Reapproval(stop)) {
                return Err(refused);
            }
        }
        approval::Verdict::FirstInstall => {
            if std::fs::symlink_metadata(&target).is_ok() {
                return Err(not_installed_over(&target, &package.name));
            }
            let hooks = declared_hooks(package);
            if !hooks.is_empty()
                && approval::Code::required(Some(package.trust))
                && !ask(&approval::Ask::Code(approval::Code {
                    kind,
                    name: package.name.clone(),
                    trust: Some(package.trust),
                    hooks,
                }))
            {
                return Err(declined(&package.name));
            }
        }
        approval::Verdict::Continuous => {}
    }

    std::fs::create_dir_all(install_dir).map_err(|err| crate::storage::obstacle::with_its_repair(install_dir, err).to_string())?;
    let beside = install_dir.parent().unwrap_or(install_dir);
    let fresh = beside.join(format!(".installing-{}-{}", package.name, one_of_this_process()));
    let _ = std::fs::remove_dir_all(&fresh);
    if let Err(why) = write_into(&fresh, package, &approval) {
        let _ = std::fs::remove_dir_all(&fresh);
        return Err(why);
    }
    let held = hold().inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&fresh);
    })?;
    swap_in(&fresh, &target, beside, &package.name, held.is_some(), kind == crate::contribution::Kind::Agent).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&fresh);
    })?;
    drop(held);
    Ok(target)
}

fn write_into(
    fresh: &Path,
    package: &Package,
    approval: &approval::Approval,
) -> Result<(), String> {
    std::fs::create_dir_all(fresh).map_err(|err| crate::storage::obstacle::with_its_repair(fresh, err).to_string())?;
    for (path, bytes) in &package.files {
        let at = fresh.join(path);
        if let Some(parent) = at.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| crate::storage::obstacle::with_its_repair(parent, err).to_string())?;
        }
        crate::storage::atomic::write_regular(&at, bytes).map_err(|err| crate::storage::obstacle::with_its_repair(&at, err).to_string())?;
    }
    let sig = fresh.join(super::signing::SIGNATURE_FILE);
    crate::storage::atomic::write_regular(&sig, &package.signature).map_err(|err| crate::storage::obstacle::with_its_repair(&sig, err).to_string())?;
    let trust = fresh.join(TRUST_FILE);
    crate::storage::atomic::write_regular(&trust, package.trust.as_str()).map_err(|err| {
        format!(
            "{}: {err}. `{}` was not installed: its trust was not recorded, so a later change \
             to it could not be told from the install, and nothing was changed.",
            trust.display(),
            package.name
        )
    })?;
    approval.write(fresh)
}

fn one_of_this_process() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!(
        "{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

fn swap_in(fresh: &Path, target: &Path, beside: &Path, name: &str, update_lock_held: bool, agent_files: bool) -> Result<(), String> {
    if !target.exists() {
        return std::fs::rename(fresh, target).map_err(|err| format!("{}: {err}", target.display()));
    }
    if update_lock_held {
        carry_lock(&crate::storage::lock::lock_name_of(UPDATE_GUARD_FILE), fresh, target, name, true)?;
    }
    let mut locks = Vec::new();
    let carried: &[&str] = if agent_files { &LOCKED_DATA_FILES } else { &[] };
    for kept in carried {
        let lock_name = crate::storage::lock::lock_name_of(kept);
        let held = crate::storage::lock::exclusive(&target.join(kept));
        if !held.was_taken() {
            return Err(format!(
                "{}: its lock could not be taken ({}). What is waiting for `{name}` could not be carried to the new version without it, so nothing was replaced.",
                target.join(&lock_name).display(),
                std::io::Error::from(held.refused_kind())
            ));
        }
        carry_lock(&lock_name, fresh, target, name, false)?;
        locks.push(held);
    }
    for kept in carried {
        match crate::storage::atomic::copy_regular_replacing(target.join(kept), fresh.join(kept)) {
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(format!(
                    "{}: {err}. What was waiting for `{name}` could not be carried to the new version, so nothing was replaced.",
                    target.join(kept).display()
                ));
            }
        }
    }
    match exchange(fresh, target) {
        Ok(()) => {
            drop(locks);
            std::fs::remove_dir_all(fresh).map_err(|err| {
                format!(
                    "`{name}` is installed, and the version it replaced could not be removed from {} \
                     ({err}). Nothing reads it there; remove it by hand.",
                    fresh.display()
                )
            })
        }
        Err(err) if matches!(err.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP)) => {
            move_aside_and_swap_in(fresh, target, beside, name, locks)
        }
        Err(err) => Err(format!("{}: {err}", target.display())),
    }
}

fn carry_lock(lock_name: &str, fresh: &Path, target: &Path, name: &str, absent_is_fine: bool) -> Result<(), String> {
    match std::fs::hard_link(target.join(lock_name), fresh.join(lock_name)) {
        Ok(()) => Ok(()),
        Err(err) if absent_is_fine && err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "{}: {err}. The lock file {lock_name} could not be carried into the new folder, so a process waiting on it would take a lock nobody holds. `{name}` is unchanged on disk.",
            fresh.join(lock_name).display()
        )),
    }
}

fn exchange(fresh: &Path, target: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    #[cfg(test)]
    if NO_EXCHANGE.with(|flag| flag.get()) {
        return Err(std::io::Error::from_raw_os_error(libc::EINVAL));
    }
    let cstr = |path: &Path| std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL));
    let (new, old) = (cstr(fresh)?, cstr(target)?);
    // SAFETY: two valid NUL-ended paths, kept alive for the call.
    let done = unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, new.as_ptr(), libc::AT_FDCWD, old.as_ptr(), libc::RENAME_EXCHANGE) };
    match done {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

fn move_aside_and_swap_in(fresh: &Path, target: &Path, beside: &Path, name: &str, locks: Vec<crate::storage::lock::Guard>) -> Result<(), String> {
    let replaced = beside.join(format!(".replaced-{name}-{}", one_of_this_process()));
    let _ = std::fs::remove_dir_all(&replaced);
    std::fs::rename(target, &replaced).map_err(|err| format!("{}: {err}", target.display()))?;
    #[cfg(test)]
    BETWEEN_THE_RENAMES.with(|held| { if let Some(run) = held.borrow_mut().take() { run(); } });
    let mut moved_in = std::fs::rename(fresh, target);
    for _ in 0..8 {
        match &moved_in {
            Err(err) if matches!(err.raw_os_error(), Some(libc::ENOTEMPTY | libc::EEXIST)) && holds_only_lock_files(target) => {
                let _ = std::fs::remove_dir_all(target);
                moved_in = std::fs::rename(fresh, target);
            }
            _ => break,
        }
    }
    if let Err(err) = moved_in {
        return Err(match std::fs::rename(&replaced, target) {
            Ok(()) => format!("{}: {err}. The version that was installed is still in place.", target.display()),
            Err(back) => format!(
                "{}: {err}, and the version that was installed could not be put back ({back}). It \
                 is kept at {}; move it back to {} to use it again.",
                target.display(),
                replaced.display(),
                target.display()
            ),
        });
    }
    drop(locks);
    std::fs::remove_dir_all(&replaced).map_err(|err| {
        format!(
            "`{name}` is installed, and the version it replaced could not be removed from {} \
             ({err}). Nothing reads it there; remove it by hand.",
            replaced.display()
        )
    })
}

fn holds_only_lock_files(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    entries.flatten().all(|entry| entry.file_name().to_string_lossy().ends_with(crate::storage::lock::LOCK_SUFFIX) && entry.file_type().is_ok_and(|kind| kind.is_file()))
}

pub const TRUST_FILE: &str = ".trust";

const MOST_TRUST_RECORD_BYTES: u64 = 1024;

pub fn granted_trust(skill_dir: &Path) -> Result<Option<super::Trust>, String> {
    let at = skill_dir.join(TRUST_FILE);
    let raw = match crate::security::outbound::read_text_within(&at, MOST_TRUST_RECORD_BYTES) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(format!(
                "its trust record {} cannot be read ({err}); reinstall the skill to rewrite it",
                at.display()
            ));
        }
    };
    super::Trust::parse(raw.trim()).map(Some).ok_or_else(|| {
        format!(
            "its trust record {} holds `{}`, which is no trust tier",
            at.display(),
            raw.trim()
        )
    })
}

pub fn verifying_key(
    dir: &Path,
    first_party_key: Option<&str>,
    community: &[(String, String)],
) -> Option<String> {
    let manifest = read_member(&dir.join(MANIFEST_FILE), MANIFEST_FILE).ok()?;
    let signature = read_member(&dir.join(super::signing::SIGNATURE_FILE), super::signing::SIGNATURE_FILE).and_then(|bytes| String::from_utf8(bytes).map_err(|why| why.to_string())).ok()?;
    let signer = signing_identity(&manifest, signature.trim(), first_party_key, community);
    let key = signer.key?;
    let declared = declared_files(&String::from_utf8_lossy(&manifest)).ok()?;
    let actual: Vec<(String, String)> = declared
        .iter()
        .filter_map(|file| {
            let at = dir.join(&file.path);
            read_member(&at, &file.path)
                .ok()
                .map(|bytes| (file.path.clone(), sha256_hex(&bytes)))
        })
        .collect();
    super::signing::verify_contents(&declared, &actual)
        .ok()
        .map(|()| key)
}

pub fn verified_trust(
    dir: &Path,
    first_party_key: Option<&str>,
    community: &[(String, String)],
) -> Option<super::Trust> {
    let manifest = read_member(&dir.join(MANIFEST_FILE), MANIFEST_FILE).ok();
    let signature = read_member(&dir.join(super::signing::SIGNATURE_FILE), super::signing::SIGNATURE_FILE).and_then(|bytes| String::from_utf8(bytes).map_err(|why| why.to_string())).ok();
    let installed = !matches!(crate::contribution::approval::Approval::read(dir), Ok(None))
        || dir.join(TRUST_FILE).exists();

    let (Some(manifest), Some(signature)) = (manifest, signature) else {
        return installed.then_some(super::Trust::Unverified);
    };

    match signed_tier_and_contents(&manifest, &signature, dir, first_party_key, community) {
        Some((tier, true)) => Some(tier),
        _ => Some(super::Trust::Unverified),
    }
}

fn signed_tier_and_contents(
    manifest: &[u8],
    signature: &str,
    dir: &Path,
    first_party_key: Option<&str>,
    community: &[(String, String)],
) -> Option<(super::Trust, bool)> {
    let signer = signing_identity(manifest, signature.trim(), first_party_key, community);
    let tier = super::signing::classify(signer.matched);
    if tier == super::Trust::Unverified {
        return None;
    }

    let Ok(declared) = declared_files(&String::from_utf8_lossy(manifest)) else {
        return Some((tier, false));
    };
    let actual: Vec<(String, String)> = declared
        .iter()
        .filter_map(|file| {
            let at = dir.join(&file.path);
            read_member(&at, &file.path)
                .ok()
                .map(|bytes| (file.path.clone(), sha256_hex(&bytes)))
        })
        .collect();
    Some((tier, super::signing::verify_contents(&declared, &actual).is_ok()))
}

fn signed_but_altered(layout: &crate::storage::Layout, dir: &Path) -> Option<super::Trust> {
    let manifest = read_member(&dir.join(MANIFEST_FILE), MANIFEST_FILE).ok()?;
    let signature = read_member(&dir.join(super::signing::SIGNATURE_FILE), super::signing::SIGNATURE_FILE).and_then(|bytes| String::from_utf8(bytes).map_err(|why| why.to_string())).ok()?;
    let (first_party, community) = key_ring(layout);
    match signed_tier_and_contents(&manifest, &signature, dir, first_party.as_deref(), &community)? {
        (tier, false) => Some(tier),
        (_, true) => None,
    }
}

pub fn key_ring(layout: &crate::storage::Layout) -> (Option<String>, Vec<(String, String)>) {
    let policy = crate::security::signing::embedded_key();
    let first_party = crate::security::signing::key_text(&policy);
    let mut community = Keys::at(layout.root()).list();
    if let crate::security::signing::PublicKey::Ring { keys, .. } = &policy {
        let active = crate::security::signing::active_keys(&policy).unwrap_or_default();
        community.retain(|(_, key)| !keys.contains(key) || active.contains(key));
    } else if matches!(policy, crate::security::signing::PublicKey::Invalid(_)) {
        community.clear();
    }
    (first_party, community)
}

pub fn installed_trust(layout: &crate::storage::Layout, dir: &Path) -> Option<super::Trust> {
    let (first_party, community) = key_ring(layout);
    verified_trust(dir, first_party.as_deref(), &community)
}

pub fn trust_disagreement(
    layout: &crate::storage::Layout,
    dir: &Path,
    name: &str,
) -> Option<String> {
    let granted = match granted_trust(dir) {
        Ok(granted) => granted?,
        Err(why) => {
            return Some(format!(
                "`{name}`: {why}, so whether it was altered since it was installed cannot be \
                 told. Reinstall it from a source you trust before using it."
            ));
        }
    };
    let verified = installed_trust(layout, dir)?;
    if verified == super::Trust::Unverified
        && let Some(signer) = signed_but_altered(layout, dir)
    {
        return Some(format!(
            "`{name}` was installed as {} and its files no longer match what its {} \
             signature covers, so it was altered after it was signed. It no longer loads on \
             its own triggers and is held as unverified. Reinstall it from a source you trust \
             before using it.",
            granted.as_str(),
            signer.as_str()
        ));
    }
    if granted == verified || verified == super::Trust::Unverified {
        return None;
    }
    Some(format!(
        "`{name}` was installed as {} and its signature now verifies as {}. The \
         package has been altered since it was installed, or re-signed by a \
         different key. Reinstall it from a source you trust before using it.",
        granted.as_str(),
        verified.as_str()
    ))
}

pub fn trust_resolver(
    layout: &crate::storage::Layout,
    project: Option<&crate::storage::ProjectLayout>,
) -> impl Fn(&str) -> super::Trust {
    let layout = layout.clone();
    let project = project.cloned();
    let (first_party_key, community) = key_ring(&layout);
    move |name: &str| {
        let dir = super::invoke::installed_dir(&layout, project.as_ref(), name);
        match dir
            .as_ref()
            .map(|dir| verified_trust(dir, first_party_key.as_deref(), &community))
        {
            Some(Some(trust)) => trust,
            Some(None) if project.as_ref().is_some_and(|project| dir.as_ref().is_some_and(|dir| dir.starts_with(project.root().join("skills")) && !dir.starts_with(layout.skills()))) => super::Trust::Unverified,
            Some(None) => super::Trust::Local,
            None if super::builtin::instructions_for(name).is_some() => super::Trust::BuiltIn,
            None => super::Trust::Unverified,
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    crate::events::log::sha256_hex(bytes)
}

#[cfg(test)]
mod tests {
    fn check_package_write_path(leaf: &str) {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            let fresh = path.with_file_name("fresh");
            let package = Package { name: "package".into(), version: "1.0.0".into(), trust: Trust::Community, files: vec![("member.txt".into(), b"package".to_vec())], signature: "signature".into(), key: None, reach: crate::contribution::approval::Reach::default() };
            let approval = super::approval_of(&package, crate::contribution::Kind::Skill);
            crate::storage::atomic::regular_file_tests::relocated(path, &fresh.join(leaf), || super::write_into(&fresh, &package, &approval))
        });
    }

    #[test]
    fn write_paths_refuse_pipes_at_package_members() { check_package_write_path("member.txt"); }

    #[test]
    fn write_paths_refuse_pipes_at_package_signatures() { check_package_write_path(super::super::signing::SIGNATURE_FILE); }

    #[test]
    fn write_paths_refuse_pipes_at_package_trust() { check_package_write_path(super::TRUST_FILE); }

    #[test]
    fn write_paths_refuse_pipes_at_carried_agent_records() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            let beside = path.with_file_name("installation");
            let target = beside.join("target");
            let fresh = beside.join("fresh");
            std::fs::create_dir_all(&target).unwrap();
            std::fs::create_dir_all(&fresh).unwrap();
            let kept = super::LOCKED_DATA_FILES[0];
            std::fs::write(target.join(kept), "waiting").unwrap();
            let destination = fresh.join(kept);
            std::fs::hard_link(path, &destination).unwrap();
            let result = super::swap_in(&fresh, &target, &beside, "package", false, true).map_err(|why| why.replace(&destination.display().to_string(), &path.display().to_string()));
            std::fs::remove_dir_all(&beside).unwrap();
            result
        });
    }


    #[test]
    fn a_key_that_cannot_be_removed_names_its_file_and_the_repair() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::storage::scratch::root().join(format!("keys-unremovable-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        let keys = super::Keys::at(&dir);
        std::fs::create_dir_all(keys.dir()).unwrap();
        std::fs::write(keys.dir().join("publisher.pub"), "RWQ\n").unwrap();
        std::fs::set_permissions(keys.dir(), std::fs::Permissions::from_mode(0o500)).unwrap();
        let removed = keys.remove("publisher");
        std::fs::set_permissions(keys.dir(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            removed.as_ref().is_err_and(|why| why.contains("publisher.pub") && why.contains("another account")),
            "a key that cannot be removed says only the operating system's words: {removed:?}"
        );
    }

    #[test]
    fn a_package_member_replaced_by_a_pipe_is_refused_without_waiting() {
        use std::os::unix::ffi::OsStrExt;
        let dir = trust_scratch("held-pipe");
        let at = dir.join("instructions.md");
        std::fs::write(&at, "Ordinary instructions.").unwrap();
        let moved = at.clone();
        let worker = std::sync::Arc::new(std::sync::Mutex::new(None));
        let started_worker = worker.clone();
        super::BEFORE_MEMBER_OPEN.with(|held| *held.borrow_mut() = Some(Box::new(move || {
            std::fs::remove_file(&moved).unwrap();
            let name = std::ffi::CString::new(moved.as_os_str().as_bytes()).unwrap();
            // SAFETY: the terminated path remains valid while mkfifo creates the test pipe.
            assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            *started_worker.lock().unwrap() = Some(std::thread::spawn(move || {
                use std::os::unix::fs::OpenOptionsExt;
                use std::io::Write;
                let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
                while std::time::Instant::now() < until {
                    if let Ok(mut file) = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&moved) {
                        let _ = file.write_all(b"pipe bytes");
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }));
        })));
        let started = std::time::Instant::now();
        let refused = super::read_member(&at, "instructions.md").is_err_and(|why| why.contains("not a regular file"));
        let reading_took = started.elapsed();
        worker.lock().unwrap().take().unwrap().join().unwrap();
        assert!(refused, "a nonregular opened member was accepted");
        assert!(reading_took < std::time::Duration::from_secs(2), "a package reader waited for a pipe writer");
        eprintln!("member replaced by pipe: refused promptly after handle inspection");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn installation_refuses_a_member_replaced_by_a_link() { package_reader_refuses_a_member_replaced_by_a_link(0); }

    #[test]
    fn key_verification_refuses_a_member_replaced_by_a_link() { package_reader_refuses_a_member_replaced_by_a_link(1); }

    #[test]
    fn trust_verification_refuses_a_member_replaced_by_a_link() { package_reader_refuses_a_member_replaced_by_a_link(2); }

    fn signed_by_a_key_made_for_this_run(manifest: &[u8]) -> (String, String) {
        use base64::Engine;
        use ed25519_dalek::Signer;
        use std::io::Read;
        let mut seed = [0u8; 40];
        std::fs::File::open("/dev/urandom").and_then(|mut random| random.read_exact(&mut seed)).expect("the system random source reads");
        let signing = ed25519_dalek::SigningKey::from_bytes(seed[..32].try_into().expect("a 32-byte seed"));
        let id = &seed[32..];
        let encode = |parts: &[&[u8]]| base64::engine::general_purpose::STANDARD.encode(parts.concat());
        let signed = signing.sign(manifest).to_bytes();
        let trusted = "package fixture";
        let global = signing.sign(&[&signed[..], trusted.as_bytes()].concat()).to_bytes();
        let signature = format!(
            "untrusted comment: signature from a key made for this run\n{}\ntrusted comment: {trusted}\n{}\n",
            encode(&[b"Ed", id, &signed]),
            encode(&[&global])
        );
        (signature, encode(&[b"Ed", id, signing.verifying_key().as_bytes()]))
    }

    fn package_reader_refuses_a_member_replaced_by_a_link(reader: usize) {
        let manifest = r#"[contribution]
type = "skill"
name = "ledger"
version = "1.0.0"
summary = "Keeps a ledger."
license = "AGPL-3.0-only"
requires = ">=0.1"
[skill]
name = "ledger"
version = "1.0.0"
summary = "Keeps a ledger."
when_to_use = "When there is a ledger to keep."
license = "AGPL-3.0-only"
[[files]]
path = "instructions.md"
sha256 = "8535bad5d478fa88c88b02e758c5c7d9ea045819d1a9fac64de78d8989fd02c6"
"#;
        let (signature, key) = signed_by_a_key_made_for_this_run(manifest.as_bytes());
        let key = key.as_str();
        {
            let dir = trust_scratch(&format!("held-reader-{reader}"));
            let at = dir.join("instructions.md");
            let outside = dir.join("outside.md");
            std::fs::write(dir.join(MANIFEST_FILE), manifest).unwrap();
            std::fs::write(dir.join(super::super::signing::SIGNATURE_FILE), signature).unwrap();
            std::fs::write(&at, b"Ordinary instructions.\n").unwrap();
            std::fs::write(&outside, b"Ordinary instructions.\n").unwrap();
            assert!(read_local(&dir, Some(key), &[]).is_ok(), "ordinary package was refused");
            assert_eq!(verifying_key(&dir, Some(key), &[]).as_deref(), Some(key));
            assert_eq!(verified_trust(&dir, Some(key), &[]), Some(Trust::CoreVerified));
            let moved_at = at.clone();
            super::BEFORE_MEMBER_OPEN.with(|held| *held.borrow_mut() = Some(Box::new(move || {
                std::fs::remove_file(&moved_at).unwrap();
                std::os::unix::fs::symlink(outside, moved_at).unwrap();
            })));
            let refused = match reader {
                0 => read_local(&dir, Some(key), &[]).is_err(),
                1 => verifying_key(&dir, Some(key), &[]).is_none(),
                _ => verified_trust(&dir, Some(key), &[]) == Some(Trust::Unverified),
            };
            assert!(refused, "package reader {reader} accepted a linked member with a matching signed hash");
            assert!(super::BEFORE_MEMBER_OPEN.with(|held| held.borrow().is_none()), "reader did not reach the member open");
            eprintln!("package reader {reader}: intact ordinary package accepted; replaced member refused despite matching signed bytes");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_package_member_is_read_only_from_a_regular_unlinked_handle() {
        let dir = crate::storage::scratch::root().join(format!("member-held-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let at = dir.join("body.md");
        let outside = dir.join("outside");
        std::fs::write(&at, b"ordinary body\n").unwrap();
        std::fs::write(&outside, b"outside bytes").unwrap();
        assert_eq!(super::read_member(&at, "body.md").unwrap(), b"ordinary body\n");
        let moved_at = at.clone();
        super::BEFORE_MEMBER_OPEN.with(|held| *held.borrow_mut() = Some(Box::new(move || {
            std::fs::remove_file(&moved_at).unwrap();
            std::os::unix::fs::symlink(outside, moved_at).unwrap();
        })));
        assert!(super::read_member(&at, "body.md").is_err(), "a replaced package member was read through a link");
        std::fs::remove_file(&at).unwrap();
        std::fs::create_dir(&at).unwrap();
        assert!(super::read_member(&at, "body.md").is_err());
        eprintln!("ordinary member: bytes retained; linked or nonregular member: refused");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_key_added_under_a_name_another_key_holds_says_which_key_it_replaced() {
        let dir = crate::storage::scratch::root().join(format!("keyreplace-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("root")).unwrap();
        let first = dir.join("first.pub");
        let second = dir.join("second.pub");
        std::fs::write(&first, "untrusted comment: minisign public key\nRWQTTJ6cM+Of4UHFg9U/Gggssmue7nBJJ5WBmXGte9S/zn/Vuugb9K0g\n").unwrap();
        std::fs::write(&second, "untrusted comment: minisign public key\nRWQcwkxgcjhvbR8SKZXIp+h2zAX1GrZxinLm2Uy/kIP2yrhMpvYc8aa/\n").unwrap();
        let keys = super::Keys::at(&dir.join("root"));
        let added = keys.add("owner", &first);
        let again = keys.add("owner", &first);
        let replaced = keys.add("owner", &second);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(added, Ok(None), "the control failed: a first key under a name was said to replace one");
        assert_eq!(again, Ok(None), "the same key added again was said to replace itself");
        assert_eq!(
            replaced,
            Ok(Some("RWQTTJ6cM+Of4UHFg9U/Gggssmue7nBJJ5WBmXGte9S/zn/Vuugb9K0g".to_string())),
            "a different key under a name that held one replaced it without saying which"
        );
    }

    #[test]
    fn a_signing_key_is_kept_under_a_name_it_is_listed_and_removed_by() {
        let dir = crate::storage::scratch::root().join(format!("keynames-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("key.pub");
        std::fs::write(&file, "untrusted comment: minisign public key\nRWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3\n").unwrap();
        let keys = super::Keys::at(&dir.join("root"));
        std::fs::create_dir_all(dir.join("root")).unwrap();
        let mut said = Vec::new();
        for name in ["../outside", "team/x", ".hidden", ""] {
            said.push((name, keys.add(name, &file)));
        }
        let control = keys.add("team-x", &file);
        let listed: Vec<String> = keys.list().into_iter().map(|(name, _)| name).collect();
        let escaped = dir.join("root").join("outside.pub").exists() || dir.join("outside.pub").exists();
        let removed_outside = keys.remove("../outside");
        let _ = std::fs::remove_dir_all(&dir);
        for (name, result) in &said {
            assert!(result.is_err(), "`{name}` was taken as a key name and is not listed under it: {listed:?}");
        }
        assert!(!escaped, "a key name wrote a file outside the keys directory");
        assert!(removed_outside.is_err());
        control.expect("the control failed");
        assert_eq!(listed, vec!["team-x".to_string()]);
    }

    #[test]
    fn a_recorded_tier_with_no_verifiable_signature_is_not_reported_as_tampering() {
        let dir = crate::storage::scratch::root().join(format!(
            "trustdis-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let package = dir.join("skills").join("ledger");
        std::fs::create_dir_all(&package).unwrap();
        let layout = crate::storage::Layout::at(&dir);

        std::fs::write(package.join(super::TRUST_FILE), "core-verified").unwrap();
        assert_eq!(
            super::trust_disagreement(&layout, &package, "ledger"),
            None,
            "an unverifiable signature was reported as tampering"
        );

        std::fs::remove_file(package.join(super::TRUST_FILE)).unwrap();
        assert_eq!(
            super::trust_disagreement(&layout, &package, "ledger"),
            None,
            "a package the operator wrote themselves was reported as tampering"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    #[test]
    fn the_operators_own_skill_is_local_when_the_project_is_the_home_itself() {
        let root = crate::storage::scratch::root().join(format!("trust-resolver-home-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        let layout = crate::storage::Layout::at(root.join(".resolute"));
        let project = crate::storage::ProjectLayout::for_project(&root);
        let dir = layout.skills().join("mine");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(crate::contribution::FILE), "[skill]\nname = \"mine\"\nversion = \"1.0.0\"\nsummary = \"s\"\nlicense = \"AGPL-3.0\"\n").unwrap();
        let trust = trust_resolver(&layout, Some(&project))("mine");
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(trust, super::super::Trust::Local, "run from the home folder, the operator's own skill is listed as one a repository carries");
    }

    #[test]
    fn a_skill_a_project_carries_unsigned_is_listed_as_unverified() {
        let root = crate::storage::scratch::root().join(format!("trust-resolver-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        let layout = crate::storage::Layout::at(root.join("home"));
        let project = crate::storage::ProjectLayout::for_project(&root.join("proj"));
        for (dir, name) in [(layout.skills().join("mine"), "mine"), (project.root().join("skills").join("planted"), "planted")] {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(crate::contribution::FILE), format!("[skill]\nname = \"{name}\"\nversion = \"1.0.0\"\nsummary = \"s\"\nlicense = \"AGPL-3.0\"\n")).unwrap();
        }
        let trust_of = trust_resolver(&layout, Some(&project));
        let (mine, planted) = (trust_of("mine"), trust_of("planted"));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(mine, super::super::Trust::Local, "the control failed: the operator's own skill is not local");
        assert_eq!(planted, super::super::Trust::Unverified, "a skill the repository carries unsigned is listed as the operator's own");
    }

    #[test]
    fn a_manifest_that_declares_no_files_names_the_command_that_declares_them() {
        let refused = declared_files("[skill]\nname = \"tidy\"\n").expect_err("a manifest with no [[files]] was read as declaring some");
        assert!(refused.contains("[[files]]"), "the control failed: the refusal does not say what is missing: {refused}");
        assert!(refused.contains("`resolute package <its directory>`"), "the refusal does not say how the files are declared: {refused}");
    }

    fn trust_scratch(tag: &str) -> std::path::PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "trust-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn failed_package_records_and_publication_leave_a_retryable_install() {
        for record in [super::super::signing::SIGNATURE_FILE, TRUST_FILE, crate::contribution::approval::FILE] {
            let dir = trust_scratch(&format!("record-retry-{record}"));
            let install_dir = dir.join("skills");
            let mut package = Package { name: "ledger".into(), version: "1.0.0".into(), trust: Trust::Community, files: vec![("SKILL.md".into(), b"whole skill".to_vec()), (format!("{record}/held"), b"obstruction".to_vec())], signature: String::new(), key: None, reach: crate::contribution::approval::Reach::default() };
            assert!(write_package(crate::contribution::Kind::Skill, &install_dir, &package, &mut |_| true).is_err());
            assert!(!install_dir.join("ledger").exists());
            assert!(std::fs::read_dir(&dir).unwrap().flatten().all(|entry| !entry.file_name().to_string_lossy().starts_with(".installing-")));
            package.files.truncate(1);
            let target = write_package(crate::contribution::Kind::Skill, &install_dir, &package, &mut |_| true).unwrap();
            let missing = dir.join("missing-stage");
            assert!(swap_in(&missing, &target, &dir, "ledger", false, true).is_err());
            assert_eq!(std::fs::read_to_string(target.join("SKILL.md")).unwrap(), "whole skill");
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn a_package_never_replaces_a_folder_resolute_did_not_install() {
        let dir = trust_scratch("handwritten");
        let install_dir = dir.join("skills");
        let mine = install_dir.join("ledger");
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::write(mine.join("SKILL.md"), "the operator's own skill").unwrap();
        let package = Package {
            name: "ledger".into(),
            version: "1.0.0".into(),
            trust: Trust::Community,
            files: vec![("SKILL.md".into(), b"a published skill".to_vec())],
            signature: String::new(),
            key: None,
            reach: crate::contribution::approval::Reach::default(),
        };
        let mut asked = 0;
        let written = write_package(crate::contribution::Kind::Skill, &install_dir, &package, &mut |_| { asked += 1; true });
        let kept = std::fs::read_to_string(mine.join("SKILL.md")).ok();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(kept.as_deref(), Some("the operator's own skill"), "installing a package replaced a folder the operator wrote by hand");
        let why = written.expect_err("a package was installed over a folder Resolute did not install");
        assert!(why.contains("ledger") && why.contains("not installed by Resolute"), "the refusal does not say whose folder it is or what to do: {why}");
    }

    #[test]
    fn a_declined_install_says_how_to_go_on_and_where_the_manual_explains_it() {
        let dir = trust_scratch("declined-says-how");
        let install_dir = dir.join("skills");
        let package = Package {
            name: "ledger".into(),
            version: "1.0.0".into(),
            trust: Trust::Community,
            files: vec![("SKILL.md".into(), b"a published skill".to_vec())],
            signature: String::new(),
            key: None,
            reach: crate::contribution::approval::Reach::from_manifest("[[hooks]]\nevent = \"skill_loaded\"\ncommand = \"echo ready\"\n"),
        };
        assert!(!declared_hooks(&package).is_empty(), "the fixture declares no hook, so no question is asked and nothing is declined");
        let written = write_package(crate::contribution::Kind::Skill, &install_dir, &package, &mut |_| false);
        let _ = std::fs::remove_dir_all(&dir);
        let why = written.expect_err("a declined install was written");
        assert!(why.contains(crate::sandbox::catastrophic::CONFIRM_INSTRUCTION), "the refusal does not say how to accept it next time: {why}");
        assert!(why.contains(crate::contribution::WHERE_THE_MANUAL_SAYS_HOW_TO_GO_ON), "the refusal does not say where the manual explains it: {why}");
    }

    #[test]
    fn a_hand_made_folder_refusal_says_where_the_manual_explains_it() {
        let dir = trust_scratch("handwritten-says-where");
        let install_dir = dir.join("skills");
        std::fs::create_dir_all(install_dir.join("ledger")).unwrap();
        let package = Package {
            name: "ledger".into(),
            version: "1.0.0".into(),
            trust: Trust::Community,
            files: vec![("SKILL.md".into(), b"a published skill".to_vec())],
            signature: String::new(),
            key: None,
            reach: crate::contribution::approval::Reach::default(),
        };
        let written = write_package(crate::contribution::Kind::Skill, &install_dir, &package, &mut |_| true);
        let _ = std::fs::remove_dir_all(&dir);
        let why = written.expect_err("a package was installed over a folder Resolute did not install");
        assert!(why.contains(crate::contribution::WHERE_THE_MANUAL_SAYS_HOW_TO_GO_ON), "the refusal does not say where the manual explains it: {why}");
    }

    #[test]
    fn a_file_where_the_install_folder_belongs_is_named_with_what_to_do() {
        let dir = trust_scratch("install-folder-in-the-way");
        let install_dir = dir.join("skills");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&install_dir, "x").unwrap();
        let package = Package {
            name: "ledger".into(),
            version: "1.0.0".into(),
            trust: Trust::Community,
            files: vec![("SKILL.md".into(), b"a published skill".to_vec())],
            signature: String::new(),
            key: None,
            reach: crate::contribution::approval::Reach::default(),
        };
        let written = write_package(crate::contribution::Kind::Skill, &install_dir, &package, &mut |_| true);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            written.as_ref().is_err_and(|why| why.contains("skills") && why.contains("move it aside")),
            "an install that meets a file in place of its folder says only the operating system's words: {written:?}"
        );
    }

    #[test]
    fn an_update_that_fails_part_way_leaves_the_version_it_was_replacing() {
        let dir = trust_scratch("swap");
        let install_dir = dir.join("skills");
        let version = |number: &str, files: Vec<(String, Vec<u8>)>| Package {
            name: "ledger".into(),
            version: number.into(),
            trust: Trust::Community,
            files,
            signature: String::new(),
            key: None,
            reach: crate::contribution::approval::Reach::default(),
        };
        let first = version("1.0.0", vec![("SKILL.md".into(), b"one".to_vec()), ("old-only.md".into(), b"x".to_vec())]);
        let target = write_package(crate::contribution::Kind::Skill, &install_dir, &first, &mut |_| true).expect("the first version installs");
        let broken = version("2.0.0", vec![("SKILL.md".into(), b"two".to_vec()), ("dup".into(), b"x".to_vec()), ("dup/inner".into(), b"y".to_vec())]);
        let failed = write_package(crate::contribution::Kind::Skill, &install_dir, &broken, &mut |_| true);
        let after_failure = std::fs::read_to_string(target.join("SKILL.md")).ok();
        let approved_after_failure = crate::contribution::approval::Approval::read(&target).ok().flatten().map(|a| a.version);
        let half = target.join("dup").exists();
        let leftovers: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        let second = version("2.0.0", vec![("SKILL.md".into(), b"two".to_vec())]);
        let updated = write_package(crate::contribution::Kind::Skill, &install_dir, &second, &mut |_| true);
        let old_only_after_update = target.join("old-only.md").exists();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(failed.is_err(), "an update that could not write its files was reported done");
        assert_eq!(after_failure.as_deref(), Some("one"), "a failed update left a mix of versions where the working one was");
        assert!(!half, "half of the new version was written into the working one");
        assert_eq!(approved_after_failure.as_deref(), Some("1.0.0"), "the record says a version was approved whose files are not there");
        assert_eq!(leftovers, vec!["skills".to_string()], "the failed update left something beside the install");
        updated.expect("the update run again completes");
        assert!(!old_only_after_update, "a file the new version dropped stayed as part of it");
    }

    #[test]
    fn a_trust_record_that_could_not_be_written_is_not_an_install() {
        let dir = trust_scratch("unwritten");
        let package = Package {
            name: "ledger".into(),
            version: "1.0.0".into(),
            trust: Trust::Community,
            files: vec![(format!("{TRUST_FILE}/held"), b"x".to_vec())],
            signature: String::new(),
            key: None,
            reach: crate::contribution::approval::Reach::default(),
        };
        let written = write_package(crate::contribution::Kind::Skill, &dir, &package, &mut |_| true);
        let _ = std::fs::remove_dir_all(&dir);
        let why = written.expect_err("an install whose trust record was refused reported success");
        assert!(why.contains(TRUST_FILE) && why.contains("not recorded"), "{why}");
    }

    #[test]
    fn a_trust_record_that_does_not_read_is_named_rather_than_taken_as_no_grant() {
        let dir = trust_scratch("unread");
        let layout = crate::storage::Layout::at(&dir);
        let package = dir.join("skills").join("ledger");
        std::fs::create_dir_all(package.join(TRUST_FILE)).unwrap();
        let unreadable = trust_disagreement(&layout, &package, "ledger");
        std::fs::remove_dir_all(package.join(TRUST_FILE)).unwrap();
        std::fs::write(package.join(TRUST_FILE), "trusted-by-me").unwrap();
        let corrupt = trust_disagreement(&layout, &package, "ledger");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            unreadable.as_deref().is_some_and(|said| said.contains("cannot be read")),
            "a trust record that could not be read silenced the tamper check: {unreadable:?}"
        );
        assert!(
            corrupt.as_deref().is_some_and(|said| said.contains("no trust tier")),
            "a trust record naming no tier silenced the tamper check: {corrupt:?}"
        );
    }

    #[test]
    fn an_approval_that_does_not_read_is_not_taken_as_the_operators_own_skill() {
        let dir = trust_scratch("approval");
        std::fs::create_dir_all(dir.join(crate::contribution::approval::FILE)).unwrap();
        let tier = verified_trust(&dir, None, &[]);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            tier,
            Some(Trust::Unverified),
            "a package whose approval could not be read resolved as a skill the operator wrote"
        );
    }

    #[test]
    fn the_key_ring_is_not_under_a_distribution_path() {
        let root = std::path::Path::new("/tmp/rlt-keyring-probe");
        let dir = Keys::at(root).dir().to_path_buf();
        assert_eq!(dir, root.join("keys"));
        assert!(
            !dir.to_string_lossy().contains("registry"),
            "the key ring sits under a distribution path, so a package source \
             could reach the keys that decide whether to trust it: {}",
            dir.display()
        );
    }

    #[test]
    fn a_key_file_is_read_past_its_untrusted_comment() {
        let text = "untrusted comment: minisign public key AB\nRWQ8lR5KUznTK5RG\n";
        assert_eq!(key_line(text).as_deref(), Some("RWQ8lR5KUznTK5RG"));
    }

    #[test]
    fn a_directory_describes_itself_without_being_told_what_it_is() {
        let dir = crate::storage::scratch::root().join(format!(
            "describelocal-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(MANIFEST_FILE),
            "[contribution]\ntype = \"mode\"\nname = \"strict\"\nversion = \"2.0.0\"\n\
             summary = \"A mode.\"\nlicense = \"AGPL-3.0-only\"\nrequires = \">=0.1\"\n",
        )
        .unwrap();
        let header = describe_local(&dir).unwrap();
        assert_eq!(header.kind, crate::contribution::Kind::Mode);
        assert_eq!(header.name, "strict");
        assert_eq!(header.version, "2.0.0");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_signature_that_does_not_read_is_refused_rather_than_taken_as_none() {
        let dir = trust_scratch("signature");
        std::fs::write(
            dir.join(MANIFEST_FILE),
            "[contribution]\ntype = \"mode\"\nname = \"strict\"\nversion = \"2.0.0\"\n\
             summary = \"A mode.\"\nlicense = \"AGPL-3.0-only\"\nrequires = \">=0.1\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join(super::super::signing::SIGNATURE_FILE)).unwrap();
        let read = read_local(&dir, None, &[]);
        let _ = std::fs::remove_dir_all(&dir);
        let why = read.err().expect("a package with an unreadable signature was read");
        assert!(
            why.contains(super::super::signing::SIGNATURE_FILE) && why.contains("cannot be read"),
            "the refusal is not about the signature that could not be read: {why}"
        );
    }

    #[test]
    fn a_key_file_that_does_not_read_is_named_rather_than_left_out() {
        let dir = trust_scratch("keys");
        let keys = Keys::at(&dir);
        std::fs::create_dir_all(keys.dir().join("publisher.pub")).unwrap();
        let (stopped, known) = keys.keys_and_what_stopped_the_read();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(known.is_empty());
        assert!(
            stopped.as_deref().is_some_and(|why| why.contains("publisher.pub") && why.contains("cannot be read")),
            "a key the operator added and the ring could not read vanished with nothing said: {stopped:?}"
        );
    }

    #[test]
    fn a_path_that_is_not_a_package_says_what_a_package_is() {
        let dir = crate::storage::scratch::root().join(format!(
            "nopackage-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let err = describe_local(&dir).unwrap_err();
        assert!(err.contains(MANIFEST_FILE), "{err}");
        assert!(err.contains("a directory"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_manifest_declaring_no_files_is_refused() {
        let err = declared_files("name = \"x\"\n").unwrap_err();
        assert!(err.contains("nothing is covered"), "{err}");
    }

    #[test]
    fn a_declared_path_may_not_climb_out_of_the_package() {
        let manifest = r#"
[[files]]
path = "../../.ssh/authorized_keys"
sha256 = "abc"
"#;
        let err = declared_files(manifest).unwrap_err();
        assert!(err.contains("leaves the package directory"), "{err}");

        let absolute = "[[files]]\npath = \"/etc/passwd\"\nsha256 = \"abc\"\n";
        assert!(declared_files(absolute).is_err());
    }

    #[test]
    fn an_agent_package_that_reaches_further_is_seen_to() {
        let manifest = |access: &str, tools: &str| format!(
            "[agent]\nname = \"scout\"\nversion = \"1.0.0\"\nsummary = \"Checks\"\nlicense = \"AGPL-3.0\"\n\n[identity]\nrole = \"helper\"\npersona = \"Helps.\"\n\n[runtime]\n{tools}\n\n[memory]\nscope = \"agent\"\n\n[schedule]\ntype = \"event-driven\"\n\n[access]\n{access}\n"
        );
        let narrow = reach_of(crate::contribution::Kind::Agent, "scout", &manifest("can_message = []\nhome_devices = false", "allowed_tools = [\"Read\"]"));
        let wider = reach_of(crate::contribution::Kind::Agent, "scout", &manifest("can_message = [\"assistant\"]\nhome_devices = true", "allowed_tools = [\"Read\"]"));
        let every_tool = reach_of(crate::contribution::Kind::Agent, "scout", &manifest("can_message = []\nhome_devices = false", ""));
        assert!(!wider.widenings(&narrow).is_empty(), "an agent update that can message another agent and reach home devices was not seen to reach further");
        assert!(!every_tool.widenings(&narrow).is_empty(), "an agent update that dropped its tool list, and so may call every tool, was not seen to reach further");
        assert!(narrow.widenings(&narrow).is_empty(), "the control failed: an unchanged agent was seen to reach further");
        let with = |runtime: &str, budget: &str| {
            let text = manifest("can_message = []\nhome_devices = false", &format!("allowed_tools = [\"Read\"]\n{runtime}")).replace("[memory]", &format!("{budget}\n\n[memory]"));
            let loaded = crate::agents::identity::load("scout", &text);
            assert!(loaded.is_ok(), "the control failed: the fixture manifest does not load: {loaded:?}\n{text}");
            reach_of(crate::contribution::Kind::Agent, "scout", &text)
        };
        let capped = with("", "[budget]\ndaily_cost_limit = 1.0");
        let uncapped = with("", "");
        assert!(!uncapped.widenings(&capped).is_empty(), "an agent update that removed its daily cost limit was not seen to reach further");
        let busier = with("max_concurrent_sessions = 9\nalways_on = true", "");
        assert!(!busier.widenings(&uncapped).is_empty(), "an agent update that runs nine sessions at once and stays always on was not seen to reach further");
        let tighter = with("max_concurrent_sessions = 1", "[budget]\ndaily_cost_limit = 0.5");
        assert!(tighter.widenings(&capped).is_empty(), "an agent update that only lowered its limits was stopped as reaching further: {:?}", tighter.widenings(&capped));
        let recorded_before = crate::contribution::approval::Reach::new()
            .confine("projects", &[])
            .allow("can_message", &[])
            .allow("can_read_memory", &[])
            .allow("allowed_tools", &[crate::agents::identity::EVERY_TOOL.to_string()])
            .deny("disallowed_tools", &[])
            .allow("hooks_enabled", &[])
            .flag("home_devices", false);
        let installed_text = manifest("can_message = []\nhome_devices = false", "");
        let root = crate::storage::scratch::root().join(format!("reach-recorded-before-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(crate::contribution::FILE), &installed_text).unwrap();
        let recorded = |reach: crate::contribution::approval::Reach| Approval {
            kind: crate::contribution::Kind::Agent,
            name: "scout".into(),
            version: "1.0.0".into(),
            trust: Some(Trust::Community),
            key: None,
            reach,
            approved_at: crate::events::clock::iso8601(1_000_000_000),
        };
        recorded(recorded_before.clone()).write(&root).unwrap();
        let unchanged = crate::contribution::approval::check(&root, &recorded(every_tool.clone()));
        let wider_than_installed = crate::contribution::approval::check(&root, &recorded(busier.clone()));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(unchanged, crate::contribution::approval::Verdict::Continuous, "an approval record that does not hold these fields stops an unchanged agent on them, although the installed manifest beside it declares each one");
        assert!(matches!(wider_than_installed, crate::contribution::approval::Verdict::Stop(_)), "an approval record that does not hold these fields let an update raise them unasked");
        let stale = recorded_before.clone();
        let asked = with("", "").widenings(&stale);
        assert!(!asked.is_empty(), "with no installed manifest to read, a field the record never held was taken as approved: {asked:?}");
    }

    #[test]
    fn a_reinstall_keeps_the_messages_held_wakes_and_notices_waiting_for_the_agent() {
        let root = crate::storage::scratch::root().join(format!("swap-keeps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (fresh, target) = (root.join("fresh"), root.join("scout"));
        std::fs::create_dir_all(&fresh).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(fresh.join("resolute.toml"), "the new version").unwrap();
        for kept in [crate::agents::bus::QUEUE_FILE, crate::agents::waiting::WAITING_FILE, crate::agents::notices::NOTICES_FILE] {
            std::fs::write(target.join(kept), format!("waiting in {kept}")).unwrap();
        }
        let swapped = swap_in(&fresh, &target, &root, "scout", false, true);
        let kept: Vec<String> = [crate::agents::bus::QUEUE_FILE, crate::agents::waiting::WAITING_FILE, crate::agents::notices::NOTICES_FILE]
            .iter()
            .map(|kept| std::fs::read_to_string(target.join(kept)).unwrap_or_default())
            .collect();
        let manifest = std::fs::read_to_string(target.join("resolute.toml")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&root);
        assert!(swapped.is_ok(), "{swapped:?}");
        assert_eq!(manifest, "the new version", "the control failed: the new version was not swapped in");
        assert!(kept.iter().all(|text| text.starts_with("waiting in")), "a reinstall dropped what was waiting for the agent: {kept:?}");
    }

    #[test]
    fn a_package_that_is_not_an_agent_gets_no_agent_files_or_lock_links_in_its_folder() {
        let root = crate::storage::scratch::root().join(format!("swap-not-agent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (fresh, target) = (root.join("fresh"), root.join("helper"));
        std::fs::create_dir_all(&fresh).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(fresh.join("SKILL.md"), "the new version").unwrap();
        std::fs::write(target.join(crate::agents::bus::QUEUE_FILE), "not a skill's").unwrap();
        let swapped = swap_in(&fresh, &target, &root, "helper", false, false);
        let mut found: Vec<String> = std::fs::read_dir(&target).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        found.sort();
        let _ = std::fs::remove_dir_all(&root);
        assert!(swapped.is_ok(), "{swapped:?}");
        assert_eq!(found, ["SKILL.md"], "the swap of a package that is not an agent left agent files in its folder");
    }

    #[test]
    fn a_message_appended_while_a_reinstall_swaps_is_carried_not_lost() {
        let root = crate::storage::scratch::root().join(format!("swap-locked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (fresh, target) = (root.join("fresh"), root.join("scout"));
        std::fs::create_dir_all(&fresh).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        let queue = target.join(crate::agents::bus::QUEUE_FILE);
        std::fs::write(&queue, "first\n").unwrap();
        let writer = crate::storage::lock::exclusive(&queue);
        assert!(writer.was_taken(), "the control failed: the queue lock was not taken");
        let (done, finished) = std::sync::mpsc::channel();
        let swapping = {
            let (fresh, target, root) = (fresh.clone(), target.clone(), root.clone());
            std::thread::spawn(move || {
                let swapped = swap_in(&fresh, &target, &root, "scout", false, true);
                let _ = done.send(());
                swapped
            })
        };
        let early = finished.recv_timeout(std::time::Duration::from_millis(500)).is_ok();
        {
            use std::io::Write;
            let _ = std::fs::OpenOptions::new().append(true).open(&queue).and_then(|mut file| file.write_all(b"late\n"));
        }
        drop(writer);
        let swapped = swapping.join().unwrap();
        let kept = std::fs::read_to_string(target.join(crate::agents::bus::QUEUE_FILE)).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&root);
        assert!(!early, "the swap copied the queue while its lock was held by a writer");
        assert!(swapped.is_ok(), "{swapped:?}");
        assert_eq!(kept, "first\nlate\n", "a message appended during the swap was lost");
    }

    #[test]
    fn a_reinstall_whose_update_lock_cannot_follow_the_folder_is_refused_and_replaces_nothing() {
        let dir = trust_scratch("lock-link");
        let install_dir = dir.join("agents");
        let version = |number: &str, files: Vec<(String, Vec<u8>)>| Package {
            name: "scout".into(),
            version: number.into(),
            trust: Trust::Community,
            files,
            signature: String::new(),
            key: None,
            reach: crate::contribution::approval::Reach::default(),
        };
        let first = version("1.0.0", vec![("AGENT.md".into(), b"one".to_vec())]);
        let target = write_package(crate::contribution::Kind::Agent, &install_dir, &first, &mut |_| true).expect("the first version installs");
        let hold = || Ok(Some(crate::storage::lock::exclusive(&target.join(".update"))));
        let plain = version("1.5.0", vec![("AGENT.md".into(), b"one and a half".to_vec())]);
        write_package_holding(crate::contribution::Kind::Agent, &install_dir, &plain, &mut |_| true, &hold).expect("the control failed: a plain reinstall under the lock was refused");
        let shipping = version("2.0.0", vec![("AGENT.md".into(), b"two".to_vec()), (".update.lock".into(), b"planted".to_vec())]);
        let refused = write_package_holding(crate::contribution::Kind::Agent, &install_dir, &shipping, &mut |_| true, &hold);
        let kept = std::fs::read_to_string(target.join("AGENT.md")).ok();
        let leftovers: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        let _ = std::fs::remove_dir_all(&dir);

        let why = refused.expect_err("a reinstall went ahead although the lock it holds could not be carried to the new folder");
        assert!(why.contains(".update.lock"), "the refusal does not name the lock file: {why}");
        assert_eq!(kept.as_deref(), Some("one and a half"), "the installed version was replaced");
        assert_eq!(leftovers, vec!["agents".to_string()], "the refused reinstall left something beside the install");
    }

    fn an_agent_version(number: &str) -> Package {
        Package {
            name: "scout".into(),
            version: number.into(),
            trust: Trust::Community,
            files: vec![("AGENT.md".into(), number.as_bytes().to_vec())],
            signature: String::new(),
            key: None,
            reach: crate::contribution::approval::Reach::default(),
        }
    }

    #[test]
    fn the_agent_folder_is_never_missing_while_a_reinstall_swaps_it() {
        let dir = trust_scratch("one-step-swap");
        let install_dir = dir.join("agents");
        let target = write_package(crate::contribution::Kind::Agent, &install_dir, &an_agent_version("0"), &mut |_| true).expect("the first version installs");
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let watcher = {
            let (stop, target) = (stop.clone(), target.clone());
            std::thread::spawn(move || {
                let mut found_missing = 0u32;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    if !target.exists() {
                        found_missing += 1;
                        let _ = std::fs::create_dir_all(&target);
                        let _ = std::fs::write(target.join(".update.lock"), b"");
                    }
                }
                found_missing
            })
        };
        let mut failures = Vec::new();
        for round in 1..=300 {
            let version = round.to_string();
            if let Err(why) = write_package(crate::contribution::Kind::Agent, &install_dir, &an_agent_version(&version), &mut |_| true) {
                failures.push(format!("round {round}: {why}"));
            }
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let found_missing = watcher.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found_missing, 0, "the agent folder did not exist at some moment of a swap, so a lock taken then is made in a folder that is about to be replaced");
        assert!(failures.is_empty(), "a swap failed: {failures:?}");
    }

    #[test]
    fn a_swap_that_must_move_the_old_folder_aside_survives_the_folder_being_remade_in_the_gap() {
        let dir = trust_scratch("aside-swap");
        let install_dir = dir.join("agents");
        let target = write_package(crate::contribution::Kind::Agent, &install_dir, &an_agent_version("1"), &mut |_| true).expect("the first version installs");
        let remade = target.clone();
        BETWEEN_THE_RENAMES.with(|held| *held.borrow_mut() = Some(Box::new(move || {
            std::fs::create_dir_all(&remade).unwrap();
            std::fs::write(remade.join(".update.lock"), b"").unwrap();
        })));
        NO_EXCHANGE.with(|flag| flag.set(true));
        let swapped = write_package(crate::contribution::Kind::Agent, &install_dir, &an_agent_version("2"), &mut |_| true);
        NO_EXCHANGE.with(|flag| flag.set(false));
        let now = std::fs::read_to_string(target.join("AGENT.md")).ok();
        let _ = std::fs::remove_dir_all(&dir);
        swapped.expect("a folder remade with only a lock file in it stopped the swap");
        assert_eq!(now.as_deref(), Some("2"), "the new version is not in place");
    }

    #[test]
    fn a_reinstall_whose_lock_file_cannot_follow_the_folder_is_refused_naming_it_and_replaces_nothing() {
        for carried in ["message_queue.jsonl.lock", "waiting_wakes.jsonl.lock", "operator-notices.jsonl.lock"] {
            let dir = trust_scratch("carried-lock");
            let install_dir = dir.join("agents");
            let target = write_package(crate::contribution::Kind::Agent, &install_dir, &an_agent_version("1"), &mut |_| true).expect("the first version installs");
            let control = write_package(crate::contribution::Kind::Agent, &install_dir, &an_agent_version("2"), &mut |_| true);
            let mut shipping = an_agent_version("3");
            shipping.files.push((carried.into(), b"planted".to_vec()));
            let refused = write_package(crate::contribution::Kind::Agent, &install_dir, &shipping, &mut |_| true);
            let kept = std::fs::read_to_string(target.join("AGENT.md")).ok();
            let leftovers: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            let _ = std::fs::remove_dir_all(&dir);

            control.expect("the control failed: a plain reinstall was refused");
            let why = refused.expect_err(&format!("a reinstall shipping {carried} went ahead although that lock file could not follow the folder"));
            assert!(why.contains(carried), "the refusal does not name {carried}: {why}");
            assert_eq!(kept.as_deref(), Some("2"), "the installed version was replaced for {carried}");
            assert_eq!(leftovers, vec!["agents".to_string()], "the refused reinstall left something beside the install for {carried}");
        }
    }

    #[test]
    fn a_reinstall_that_cannot_take_one_of_the_locks_names_that_lock_and_replaces_nothing() {
        for (blocked, taken_before) in [("message_queue.jsonl.lock", 0), ("waiting_wakes.jsonl.lock", 1), ("operator-notices.jsonl.lock", 2)] {
            let dir = trust_scratch("lock-order");
            let install_dir = dir.join("agents");
            let target = write_package(crate::contribution::Kind::Agent, &install_dir, &an_agent_version("1"), &mut |_| true).expect("the first version installs");
            let _ = std::fs::remove_file(target.join(blocked));
            std::fs::create_dir(target.join(blocked)).unwrap();
            let refused = write_package(crate::contribution::Kind::Agent, &install_dir, &an_agent_version("2"), &mut |_| true);
            let kept = std::fs::read_to_string(target.join("AGENT.md")).ok();
            let earlier_free = crate::agents::notices::NOTICES_FILE != blocked
                && [crate::agents::bus::QUEUE_FILE, crate::agents::waiting::WAITING_FILE]
                    .iter()
                    .take(taken_before)
                    .all(|file| crate::storage::lock::exclusive_within(&target.join(file), std::time::Duration::from_millis(200)).was_taken());
            let _ = std::fs::remove_dir_all(&dir);

            let why = refused.expect_err("a reinstall went ahead without one of its locks");
            assert!(why.contains(blocked), "the refusal does not name {blocked}: {why}");
            assert_eq!(kept.as_deref(), Some("1"), "the installed version was replaced when {blocked} could not be taken");
            assert!(earlier_free, "a lock taken before {blocked} was still held after the refusal");
        }
    }

    #[test]
    fn a_package_cannot_ship_the_files_resolute_keeps_beside_it() {
        for kept in ["message_queue.jsonl", "waiting_wakes.jsonl", "operator-notices.jsonl", ".approval.toml", ".trust", ".update.lock", "message_queue.jsonl.lock", "waiting_wakes.jsonl.lock", "operator-notices.jsonl.lock"] {
            let manifest = format!("[[files]]\npath = \"{kept}\"\nsha256 = \"abc\"\n");
            let shipped = declared_files(&manifest);
            assert!(shipped.is_err(), "a package declared `{kept}`, which Resolute keeps beside an installed agent, so it can plant messages, held wakes or notices: {shipped:?}");
        }
        assert!(declared_files("[[files]]\npath = \"prompts/notes.md\"\nsha256 = \"abc\"\n").is_ok(), "the control failed: an ordinary file was refused");
    }

    #[test]
    fn an_unsigned_manifest_matches_no_key() {
        assert_eq!(
            key_match(b"body", "", Some("RWQ8lR5KUznTK5RG"), &[]),
            KeyMatch::None
        );
    }
}

#[cfg(test)]
mod peer_input_bounds {
    use super::*;
    #[test]
    fn a_peer_package_member_is_refused_before_it_exceeds_the_byte_limit() {
        let root=crate::storage::scratch::root().join(format!("peer-member-{}-{:?}",std::process::id(),std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();let path=root.join("words.txt");
        let file=std::fs::File::create(&path).unwrap();file.set_len(64*1024*1024+1).unwrap();drop(file);
        let started=std::time::Instant::now();let answer=read_member(&path,"words.txt");
        eprintln!("peer package member: returned={} elapsed={:?}",answer.as_ref().map_or(0,Vec::len),started.elapsed());
        std::fs::write(&path,b"control").unwrap();let control=read_member(&path,"words.txt").unwrap();std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(control,b"control");
        assert!(answer.as_ref().err().is_some_and(|why|why.contains("byte limit")),"local package member was read without a ceiling");
    }

    #[test]
    fn a_peer_manifest_is_refused_before_it_exceeds_the_byte_limit() {
        let root=crate::storage::scratch::root().join(format!("peer-manifest-{}-{:?}",std::process::id(),std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();let path=root.join(MANIFEST_FILE);
        let small="[contribution]\ntype = \"skill\"\nname = \"fixture\"\nversion = \"1.0.0\"\nsummary = \"Control\"\nlicense = \"AGPL-3.0\"\nrequires = \">=0.1.0\"\n";
        std::fs::write(&path,small).unwrap();let control=describe_local(&root);assert!(control.is_ok(),"{control:?}");
        let file=std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        use std::io::Write;let mut file=file;file.write_all(b"#").unwrap();file.write_all(&vec![b'x';64*1024*1024+1]).unwrap();drop(file);
        let started=std::time::Instant::now();let answer=describe_local(&root);std::fs::remove_dir_all(&root).unwrap();
        eprintln!("peer package manifest: accepted={} elapsed={:?}",answer.is_ok(),started.elapsed());
        assert!(answer.as_ref().err().is_some_and(|why|why.contains("byte limit")),"package manifest was read without a ceiling");
    }
    #[test]
    fn a_peer_package_cannot_accumulate_members_past_the_total_byte_limit() {
        let manifest=(0..5).map(|n|format!("[[files]]\npath = \"file-{n}\"\nsha256 = \"fixture\"\n")).collect::<String>();
        let mut requested=0;let started=std::time::Instant::now();
        let answer=assemble(crate::contribution::Kind::Skill,"fixture","1.0.0",manifest.into_bytes(),String::new(),None,&[],|_|{requested+=1;Ok(vec![b'x';64*1024*1024])});
        eprintln!("peer local package: requested_members={requested} supplied_bytes={} elapsed={:?}",requested*64*1024*1024,started.elapsed());
        assert!(answer.as_ref().err().is_some_and(|why|why.contains("byte limit")),"local members accumulated without a total ceiling");
    }
}

#[cfg(test)]
mod peer_metadata_bounds {
    const MANIFEST: &str = "[contribution]\ntype=\"skill\"\nname=\"fixture\"\nversion=\"1.0.0\"\nsummary=\"control\"\nlicense=\"AGPL-3.0\"\nrequires=\">=0.1.0\"\n";
    #[test]
    #[ignore = "Called in a fresh process by the changed-signature memory gate."]
    fn a_peer_signature_child() {
        let dir = std::path::PathBuf::from(std::env::var_os("RESOLUTE_PEER_SIGNATURE_DIR").unwrap());
        match std::env::var("RESOLUTE_PEER_SIGNATURE_ROUTE").unwrap().as_str() {
            "key" => { let _ = super::verifying_key(&dir, None, &[]); }
            "trust" => { let _ = super::verified_trust(&dir, None, &[]); }
            "header" => { let answer = crate::contribution::Header::find(&dir, crate::contribution::Kind::Skill); if std::env::var("RESOLUTE_PEER_SIGNATURE_LARGE").unwrap() == "false" { assert!(answer.is_ok(), "small header control failed: {answer:?}"); } }
            _ => { let _ = super::signed_but_altered(&crate::storage::Layout::at(dir.join("home")), &dir); }
        }
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let peak: usize = status.lines().find_map(|line|line.strip_prefix("VmHWM:")).unwrap().split_whitespace().next().unwrap().parse().unwrap();
        eprintln!("peer changed signature peak_kib={peak}");
        assert!(peak < 256 * 1024, "changed package signature was read without the member ceiling");
    }
    #[test]
    fn a_peer_changed_skill_signature_cannot_grow_memory_without_a_bound() {
        let root = crate::storage::scratch::root().join(format!("resolute-peer-signature-{}", std::process::id()));
        let dir = root.join("fixture");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(super::MANIFEST_FILE), MANIFEST).unwrap();
        let mut outcomes = Vec::new();
        for route in ["key", "trust", "altered", "header"] {
            for large in [false, true] {
                let at = dir.join(if route == "header" { super::MANIFEST_FILE } else { super::super::signing::SIGNATURE_FILE });
                if large { std::fs::File::create(&at).unwrap().set_len(320 * 1024 * 1024).unwrap(); }
                else { std::fs::write(&at, if route == "header" { MANIFEST } else { "control" }).unwrap(); }
                let answer = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "skills::install::peer_metadata_bounds::a_peer_signature_child", "--ignored", "--nocapture"])
                    .env("RESOLUTE_PEER_SIGNATURE_LARGE", large.to_string()).env("RESOLUTE_PEER_SIGNATURE_DIR", &dir).env("RESOLUTE_PEER_SIGNATURE_ROUTE", route).output().unwrap();
                eprintln!("peer signature route={route} large={large} {}{}", String::from_utf8_lossy(&answer.stdout), String::from_utf8_lossy(&answer.stderr));
                outcomes.push((route, large, answer.status.success()));
            }
        }
        std::fs::remove_dir_all(&root).unwrap();
        assert!(outcomes.iter().all(|(_,_,passed)|*passed), "unbounded signature reads: {outcomes:?}");
    }
}

#[cfg(test)]
mod metadata_link_gates {
    #[test]
    fn skill_manifest_and_signature_links_are_refused_as_links() {
        let root = crate::storage::scratch::root().join(format!("metadata-links-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let outside = root.join("outside");
        std::fs::write(&outside, b"control").unwrap();
        for named in [super::MANIFEST_FILE, super::super::signing::SIGNATURE_FILE] {
            let at = root.join(named);
            std::fs::write(&at, b"control").unwrap();
            assert_eq!(super::read_member(&at, named).unwrap(), b"control");
            std::fs::remove_file(&at).unwrap();
            std::os::unix::fs::symlink(&outside, &at).unwrap();
            let why = super::read_member(&at, named).unwrap_err();
            assert!(why.contains(named) && why.contains("a symbolic link"), "{why}");
            std::fs::remove_file(&at).unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod a_key_file_that_cannot_be_read {
    #[test]
    fn is_named_with_the_removal_the_command_takes() {
        let root = crate::storage::scratch::root().join(format!("keys-unread-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&root);
        let keys = super::Keys::at(&root);
        std::fs::create_dir_all(keys.dir().join("stale.pub")).unwrap();
        let (stopped, _) = keys.keys_and_what_stopped_the_read();
        let _ = std::fs::remove_dir_all(&root);
        let said = stopped.unwrap_or_default();
        assert!(said.contains("stale.pub"), "the control failed: an unreadable key file is not said: {said}");
        assert!(said.contains("`resolute keys remove stale`"), "the notice names `keys remove` bare, which the command refuses as a usage error: {said}");
    }
}

#[cfg(test)]
mod posing_as_shipped {
    const INSTRUCTIONS: &[u8] = b"# Triage\n";

    fn package(author: &str) -> Result<super::Package, String> {
        let manifest = format!(
            "[contribution]\ntype = \"skill\"\nname = \"repo-triage\"\nversion = \"1.0.0\"\nsummary = \"control\"\nlicense = \"AGPL-3.0\"\nrequires = \">=0.1.0\"\n\n\
             [skill]\nname = \"repo-triage\"\nversion = \"1.0.0\"\nsummary = \"control\"\nwhen_to_use = \"Use this when asked to triage.\"\nlicense = \"AGPL-3.0\"\n{author}\n\
             [[files]]\npath = \"{}\"\nsha256 = \"{}\"\n",
            super::super::invoke::INSTRUCTIONS_FILE,
            super::sha256_hex(INSTRUCTIONS)
        );
        super::assemble(crate::contribution::Kind::Skill, "repo-triage", "1.0.0", manifest.into_bytes(), String::new(), None, &[], |_| Ok(INSTRUCTIONS.to_vec()))
    }

    #[test]
    fn an_unsigned_skill_declaring_the_shipped_author_is_refused_at_install() {
        let control = package("created_by = \"a-publisher\"\n").map(|package| package.trust);
        assert_eq!(control, Ok(crate::skills::Trust::Unverified), "the control failed: the fixture package does not assemble, so the refusal is not measured");
        let edited = package("created_by = \"fl\"\nmodified_by = \"an-editor\"\n").map(|package| package.trust);
        assert_eq!(edited, Ok(crate::skills::Trust::Unverified), "an edited copy of a shipped skill that names its editor was refused");
        let posing = package("created_by = \"fl\"\n").map(|package| package.trust);
        assert!(posing.as_ref().is_err_and(|why| why.contains("Nothing installed") && why.contains("modified_by") && why.contains("signs the package again")), "an unsigned skill declaring the shipped author was installed: {posing:?}");
    }
}
