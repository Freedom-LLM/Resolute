use std::path::{Path, PathBuf};

use crate::storage::Layout;
use crate::storage::atomic;
use crate::storage::perms::{Class, Policy};

pub const USER_TERM: &str = "file cabinet";

pub fn cabinets_root(layout: &Layout) -> PathBuf {
    layout.root().join("cabinet")
}

pub fn all(layout: &Layout, policy: Policy) -> std::io::Result<Vec<Cabinet>> {
    let (cabinets, refused) = inspect_the_drawers(layout, policy)?;
    for why in refused { crate::output::tell_whoever_acted(&why.to_string()); }
    Ok(cabinets)
}

pub fn inspect_the_drawers(layout: &Layout, policy: Policy) -> std::io::Result<(Vec<Cabinet>, Vec<String>)> {
    let general = Cabinet::open(layout, Which::General, policy).map_err(|err| {
        std::io::Error::other(format!(
            "the general {USER_TERM} at {} could not be opened ({err})",
            cabinets_root(layout).join("general").display()
        ))
    })?;
    let mut out = vec![general];
    let mut refused = Vec::new();
    let projects = cabinets_root(layout).join("projects");
    let listing = match std::fs::read_dir(&projects) {
        Ok(listing) => listing,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok((out, refused)),
        Err(err) => return Err(unlisted(&projects, err)),
    };
    let mut names: Vec<String> = Vec::new();
    for entry in listing {
        let entry = entry.map_err(|err| unlisted(&projects, err))?;
        if let Some(name) = entry.file_name().to_str() {
            names.push(name.to_string());
        } else {
            refused.push(format!("The project {USER_TERM} entry {} has an unreadable name. Back it up and move it aside; other drawers remain available.", entry.path().display()));
        }
    }
    names.sort();
    for name in names {
        match Cabinet::open(layout, Which::Project(name.clone()), policy) {
            Ok(cabinet) => out.push(cabinet),
            Err(err) => refused.push(format!("The project {USER_TERM} at {} could not be opened ({err}). Move the unreadable entry aside after backing it up; other drawers remain available.", projects.join(&name).display())),
        }
    }
    Ok((out, refused))
}

fn unlisted(dir: &Path, err: std::io::Error) -> std::io::Error {
    std::io::Error::other(format!(
        "{} could not be listed ({err}), so which project {USER_TERM}s it holds is not known",
        dir.display()
    ))
}

pub fn notice_state(layout: &Layout) -> std::io::Result<super::cabinet_notice::Shown> {
    let path = cabinets_root(layout).join(".notice");
    match crate::storage::atomic::read_regular_text(&path) {
        Ok(text) => Ok(super::cabinet_notice::Shown::decode(&text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok(super::cabinet_notice::Shown::default())
        }
        Err(err) => Err(std::io::Error::other(format!(
            "{} could not be read ({err}), so whether you asked not to be told about the \
             size of your {USER_TERM} is not known, and it was left as it is",
            path.display()
        ))),
    }
}

pub fn set_notice_state(
    layout: &Layout,
    policy: Policy,
    shown: super::cabinet_notice::Shown,
) -> std::io::Result<()> {
    let root = cabinets_root(layout);
    std::fs::create_dir_all(&root)?;
    atomic::write_replace(
        &root.join(".notice"),
        shown.encode().as_bytes(),
        policy,
        Class::Data,
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Which {
    General,
    Project(String),
}

impl Which {
    pub fn label(&self) -> String {
        match self {
            Which::General => "General cabinet".to_string(),
            Which::Project(name) => format!("Project: {name}"),
        }
    }

    fn dir_name(&self) -> PathBuf {
        match self {
            Which::General => PathBuf::from("general"),
            Which::Project(name) => Path::new("projects").join(slug(name)),
        }
    }
}

pub fn names_a_document(relative: &Path) -> bool {
    let under_the_cabinet = relative
        .components()
        .next()
        .is_some_and(|first| first.as_os_str() == "cabinet");
    let filed = relative
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(is_a_filed_name);
    under_the_cabinet && filed
}

fn is_a_filed_name(name: &str) -> bool {
    name.len() == 64 && name.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

pub fn drawer_for(project_path: &str) -> String {
    use sha2::Digest;
    let path = Path::new(project_path);
    let whole = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let digest = sha2::Sha256::digest(whole.to_string_lossy().as_bytes());
    let short: String = digest.iter().take(4).map(|byte| format!("{byte:02x}")).collect();
    format!("{}-{short}", slug(project_path))
}

fn valid_drawer(drawer: &str) -> bool {
    drawer == slug(drawer) && drawer.rsplit_once('-').is_some_and(|(name, tail)| !name.is_empty() && tail.len() == 8 && tail.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')))
}

pub fn slug(name: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(name);
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "unnamed".to_string()
    } else {
        trimmed
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filed {
    pub hash: String,
    pub bytes: usize,
    pub stored_new_bytes: bool,
    pub link: LinkKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkKind {
    Shared,
    Copied,
}

pub struct Cabinet {
    root: PathBuf,
    which: Which,
    policy: Policy,
    pub(crate) reserve: u64,
}

impl Cabinet {
    pub fn open(layout: &Layout, which: Which, policy: Policy) -> std::io::Result<Cabinet> {
        let root = cabinets_root(layout).join(which.dir_name());
        if let Which::Project(name) = &which
            && !valid_drawer(name) {
                return Err(std::io::Error::other(format!("{} has no project path key. Move this directory out of the file cabinet and refile its documents from their project.", root.display())));
            }
        std::fs::create_dir_all(&root)?;
        tighten(&root)?;
        Ok(Cabinet {
            root,
            which,
            policy,
            reserve: DISK_RESERVE_BYTES,
        })
    }

    pub fn which(&self) -> &Which {
        &self.which
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn path(&self, hash: &str) -> PathBuf {
        self.root.join(hash)
    }

    pub fn file(
        &self,
        layout: &Layout,
        session_id: &str,
        content: &[u8],
    ) -> std::io::Result<Filed> {
        if let Some(free) = free_space(&self.root)
            && free < self.reserve.saturating_add(content.len() as u64)
        {
            return Err(std::io::Error::from_raw_os_error(libc::ENOSPC));
        }
        let hash = crate::events::log::sha256_hex(content);
        let cabinet_copy = self.path(&hash);

        let held = self.tally_lock();
        let stored_new_bytes = !cabinet_copy.exists();
        if stored_new_bytes {
            atomic::write_replace(&cabinet_copy, content, self.policy, Class::Data)?;
            self.adjust_tally(content.len() as i64, 1);
        } else if crate::events::log::sha256_hex(&atomic::read_regular(&cabinet_copy).map_err(|err| unreadable_copy(&cabinet_copy, err))?) != hash {
            let damaged = std::fs::metadata(&cabinet_copy).map(|kept| kept.len() as i64).unwrap_or(0);
            atomic::write_replace(&cabinet_copy, content, self.policy, Class::Data)?;
            self.adjust_tally(content.len() as i64 - damaged, 0);
        }
        let session_copy = layout.session_blob(session_id, &hash);
        let link = self.reference(&cabinet_copy, &session_copy, content)?;
        drop(held);

        Ok(Filed {
            hash,
            bytes: content.len(),
            stored_new_bytes,
            link,
        })
    }

    fn reference(
        &self,
        cabinet_copy: &Path,
        session_copy: &Path,
        content: &[u8],
    ) -> std::io::Result<LinkKind> {
        if let Some(parent) = session_copy.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if session_copy.exists() {
            if same_inode(cabinet_copy, session_copy) {
                return Ok(LinkKind::Shared);
            }
            match atomic::read_regular(session_copy) {
                Ok(kept) if kept == content => return Ok(LinkKind::Copied),
                Err(why) if why.kind() == std::io::ErrorKind::InvalidData => return Err(why),
                Err(why) => match std::fs::metadata(session_copy) {
                    Ok(metadata) if metadata.is_file() => {}
                    Err(missing) if missing.kind() == std::io::ErrorKind::NotFound => {}
                    Ok(_) => return Err(atomic::not_a_regular_file(session_copy)),
                    Err(_) => return Err(why),
                },
                _ => {}
            }
            match std::fs::remove_file(session_copy) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
        }
        match std::fs::hard_link(cabinet_copy, session_copy) {
            Ok(()) => Ok(LinkKind::Shared),
            Err(err) if err.raw_os_error() == Some(libc::EXDEV) => {
                atomic::write_replace(session_copy, content, self.policy, Class::Data)?;
                Ok(LinkKind::Copied)
            }
            Err(err) => Err(err),
        }
    }

    pub fn holders(&self, hash: &str) -> std::io::Result<u64> {
        links_of(&self.path(hash))
    }

    pub fn clearing_frees(&self, layout: &Layout, sessions: &[String], hash: &str) -> bool {
        let holding: usize = sessions
            .iter()
            .filter(|id| layout.session_blob(id, hash).exists())
            .count();
        if holding == 0 {
            return false;
        }
        match links_of(&self.path(hash)) {
            Ok(links) => links.saturating_sub(1) <= holding as u64,
            Err(_) => false,
        }
    }

    pub fn release(&self, layout: &Layout, session_id: &str, hash: &str) -> std::io::Result<()> {
        let session_copy = layout.session_blob(session_id, hash);
        match std::fs::remove_file(&session_copy) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }

    pub fn forget(&self, hash: &str) -> std::io::Result<Forgotten> {
        let path = self.path(hash);
        let held = self.tally_lock();
        if !path.exists() {
            return Ok(Forgotten::NotFiled);
        }
        let holding = links_of(&path)?;
        if holding > 1 {
            return Ok(Forgotten::StillHeld { sessions: holding - 1 });
        }
        let bytes = std::fs::metadata(&path)?.len();
        std::fs::remove_file(&path)?;
        self.adjust_tally(-(bytes as i64), -1);
        drop(held);
        Ok(Forgotten::Removed { bytes })
    }

    pub fn forget_what_no_session_holds(&self) -> std::io::Result<(usize, u64)> {
        let mut removed = (0, 0);
        for entry in self.contents()? {
            if entry.held_by_sessions > 0 {
                continue;
            }
            if let Forgotten::Removed { bytes } = self.forget(&entry.hash)? {
                removed.0 += 1;
                removed.1 += bytes;
            }
        }
        Ok(removed)
    }

    pub fn contents(&self) -> std::io::Result<Vec<Entry>> {
        let mut out = Vec::new();
        let dir = match std::fs::read_dir(&self.root) {
            Ok(dir) => dir,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(err) => return Err(err),
        };
        for item in dir.flatten() {
            let meta = item.metadata()?;
            if !meta.is_file() {
                continue;
            }
            let Some(hash) = item.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if hash.starts_with('.') || hash.len() != 64 {
                continue;
            }
            out.push(Entry {
                bytes: meta.len(),
                held_by_sessions: links(&meta).saturating_sub(1),
                hash,
            });
        }
        out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.hash.cmp(&b.hash)));
        Ok(out)
    }

    pub fn total_bytes(&self) -> std::io::Result<u64> {
        Ok(self.contents()?.iter().map(|e| e.bytes).sum())
    }

    fn tally_path(&self) -> PathBuf {
        self.root.join(".tally")
    }

    fn tally_lock(&self) -> crate::storage::lock::Guard {
        let held = crate::storage::lock::exclusive(&self.tally_path());
        if !held.was_taken() {
            crate::daemon::log::note(
                &crate::storage::Layout::at(&self.root),
                "the cabinet tally could not be opened or claimed. The tally is read, \
                 added to and written back, so a change beside it is lost and the total \
                 stays wrong until something makes the file unreadable, because a wrong \
                 number still parses.",
            );
        }
        held
    }

    pub fn weight(&self) -> std::io::Result<u64> {
        match self.stored_tally() {
            Some((bytes, documents)) if documents == self.documents_held()? => Ok(bytes),
            _ => self.retally(),
        }
    }

    pub fn retally(&self) -> std::io::Result<u64> {
        let contents = self.contents()?;
        let total = contents.iter().map(|entry| entry.bytes).sum();
        self.write_tally(total, contents.len() as u64)?;
        Ok(total)
    }

    fn documents_held(&self) -> std::io::Result<u64> {
        let (folder, names) = match crate::storage::listing::HeldFolder::opened_and_listed(&self.root) {
            Ok(listed) => listed,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(err) => return Err(err),
        };
        let mut held = 0;
        for named in names.into_iter().flatten() {
            let Some(hash) = named.to_str() else {
                continue;
            };
            if !hash.starts_with('.') && hash.len() == 64 && folder.kind_of_entry(&named)?.is_file() {
                held += 1;
            }
        }
        Ok(held)
    }

    fn write_tally(&self, bytes: u64, documents: u64) -> std::io::Result<()> {
        atomic::write_replace(
            &self.tally_path(),
            format!("{bytes} {documents}").as_bytes(),
            self.policy,
            Class::Data,
        )
    }

    fn stored_tally(&self) -> Option<(u64, u64)> {
        let text = crate::storage::atomic::read_regular_text(self.tally_path()).ok()?;
        let (bytes, documents) = text.trim().split_once(' ')?;
        Some((bytes.parse().ok()?, documents.parse().ok()?))
    }

    fn adjust_tally(&self, bytes: i64, documents: i64) {
        let Some((held_bytes, held_documents)) = self.stored_tally() else {
            let _ = self.retally();
            return;
        };
        let moved = |held: u64, by: i64| {
            if by >= 0 {
                held.saturating_add(by as u64)
            } else {
                held.saturating_sub(by.unsigned_abs())
            }
        };
        let _ = self.write_tally(moved(held_bytes, bytes), moved(held_documents, documents));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Forgotten {
    Removed { bytes: u64 },
    StillHeld { sessions: u64 },
    NotFiled,
}

impl Forgotten {
    pub fn message(&self) -> String {
        match self {
            Forgotten::Removed { bytes } => format!(
                "Removed from the {USER_TERM}, freeing {}.",
                crate::context::stubs::human_bytes(*bytes as usize)
            ),
            Forgotten::StillHeld { sessions } => format!(
                "Kept: {sessions} other session{} still {} this document, and \
                 clearing it would leave {} unable to read {} own history. It \
                 will go when the last one does.",
                if *sessions == 1 { "" } else { "s" },
                if *sessions == 1 { "has" } else { "have" },
                if *sessions == 1 { "it" } else { "them" },
                if *sessions == 1 { "its" } else { "their" },
            ),
            Forgotten::NotFiled => {
                format!("Not in the {USER_TERM}, so there was nothing to remove.")
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub hash: String,
    pub bytes: u64,
    pub held_by_sessions: u64,
}

pub const DISK_RESERVE_BYTES: u64 = 64 * 1024 * 1024;

pub fn free_space(path: &Path) -> Option<u64> {
    let c_path = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    Some(stat.f_bavail as u64 * stat.f_frsize as u64)
}

fn unreadable_copy(path: &Path, err: std::io::Error) -> std::io::Error {
    if err.kind() == std::io::ErrorKind::InvalidData {
        return err;
    }
    std::io::Error::new(err.kind(), format!(
        "the file cabinet copy {} could not be read ({err}), so filing stopped. Make it a readable regular file again (chmod 600 {}), or remove it (rm {}) so the document is filed again.",
        path.display(),
        path.display(),
        path.display()
    ))
}

pub fn out_of_space(err: &std::io::Error) -> bool {
    err.raw_os_error() == Some(libc::ENOSPC) || err.kind() == std::io::ErrorKind::StorageFull
}

fn links_of(path: &Path) -> std::io::Result<u64> {
    Ok(links(&std::fs::metadata(path)?))
}

fn links(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.nlink()
}

fn same_inode(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => a.ino() == b.ino() && a.dev() == b.dev(),
        _ => false,
    }
}

fn tighten(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(dir)?.permissions();
    if perms.mode() & 0o077 != 0 {
        perms.set_mode(0o700);
        std::fs::set_permissions(dir, perms)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_document_filed_while_another_process_forgets_it_is_still_filed() {
        let layout = layout("file-forget-race");
        let cabinet = Cabinet::open(&layout, Which::General, Policy::default()).unwrap();
        let content = "a document two processes reach for at once\n".repeat(150);
        let hash = crate::events::log::sha256_hex(content.as_bytes());
        cabinet.file(&layout, "s_race", content.as_bytes()).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let forgetter = {
            let cabinet = Cabinet::open(&layout, Which::General, Policy::default()).unwrap();
            let stop = std::sync::Arc::clone(&stop);
            let hash = hash.clone();
            std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    let _ = cabinet.forget(&hash);
                }
            })
        };
        let mut failures = Vec::new();
        for _ in 0..4000 {
            let _ = cabinet.release(&layout, "s_race", &hash);
            if let Err(err) = cabinet.file(&layout, "s_race", content.as_bytes()) {
                failures.push(err.to_string());
            }
        }
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        forgetter.join().unwrap();
        let _ = std::fs::remove_dir_all(layout.root());
        assert!(
            failures.is_empty(),
            "filing failed {} time(s) because a clearing removed the cabinet copy between the \
             decision and the link: {:?}",
            failures.len(),
            failures.first()
        );
    }

    use super::*;

    fn layout(tag: &str) -> Layout {
        let root = crate::storage::scratch::root().join(format!(
            "resolute-cabinet-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Layout::at(root)
    }

    fn cabinet(l: &Layout) -> Cabinet {
        Cabinet::open(l, Which::General, Policy::default()).unwrap()
    }

    const DOC: &[u8] = b"the quarterly report, which two sessions both read\n";

    #[test]
    fn an_unreadable_regular_session_reference_is_repaired() {
        use std::os::unix::fs::PermissionsExt;
        let l = layout("unreadable-reference");
        let cabinet = cabinet(&l);
        let original = cabinet.file(&l, "s_reference", DOC).unwrap();
        let path = l.session_blob("s_reference", &original.hash);
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, b"damaged reference").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        assert_eq!(atomic::read_regular(&path).unwrap_err().kind(), std::io::ErrorKind::PermissionDenied, "the unreadable fixture must enforce its file mode");
        let result = cabinet.file(&l, "s_reference", DOC);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_dir_all(l.root()).unwrap();
        assert!(result.is_ok(), "a replaceable unreadable session reference blocked filing: {result:?}");
        assert_eq!(result.unwrap().link, LinkKind::Shared);
        assert_eq!(bytes, DOC);
    }


    #[test]
    fn filing_refuses_an_unreadable_regular_cabinet_copy_and_names_it() {
        use std::os::unix::fs::PermissionsExt;
        let l = layout("unreadable-cabinet-copy");
        let c = cabinet(&l);
        let control = c.file(&l, "s_first", DOC).map(|filed| filed.stored_new_bytes);
        let copy = c.path(&crate::events::log::sha256_hex(DOC));
        std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read(&copy).is_ok();
        let result = c.file(&l, "s_second", DOC).map(|_| ()).map_err(|why| why.to_string());
        std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o600)).unwrap();
        let again = c.file(&l, "s_third", DOC).map(|filed| filed.stored_new_bytes);
        std::fs::remove_dir_all(l.root()).unwrap();
        assert_eq!(control.as_ref().ok(), Some(&true), "the control failed: {control:?}");
        assert_eq!(again.as_ref().ok(), Some(&false), "a readable cabinet copy no longer files: {again:?}");
        if readable_anyway {
            crate::enforcement::stood_down(
                "a cabinet copy this account cannot read",
                Some("this account reads a mode-0000 file, as root does"),
                "this test as an account other than root",
            );
            return;
        }
        let why = result.expect_err("an unreadable cabinet copy was filed against");
        assert!(why.contains(&copy.display().to_string()), "the refusal does not name the cabinet copy: {why}");
        assert!(why.contains("filing stopped") && why.contains("chmod 600") && why.contains("remove it"), "the refusal gives no repair: {why}");
    }

    #[test]
    fn reference_repair_still_refuses_an_unreadable_pipe() {
        use std::os::unix::fs::PermissionsExt;
        crate::storage::atomic::regular_file_tests::check(b"", |fixture| {
            let l = Layout::at(fixture.parent().unwrap().join("reference-home"));
            let c = cabinet(&l);
            let original = c.file(&l, "s_original", DOC).unwrap();
            let target = l.session_blob("s_repair", &original.hash);
            let result = crate::storage::atomic::regular_file_tests::relocated(fixture, &target, || {
                std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o000)).unwrap();
                let result = c.file(&l, "s_repair", DOC).map(|_| ()).map_err(|why| why.to_string());
                std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
                result
            });
            std::fs::remove_dir_all(l.root()).unwrap();
            result
        });
    }

    #[test]
    fn filing_refuses_a_pipe_in_the_cabinet_copy() {
        crate::storage::atomic::regular_file_tests::check(DOC, |fixture| {
            let root = fixture.parent().unwrap().join("cabinet-home");
            let l = Layout::at(&root);
            let c = cabinet(&l);
            let target = c.path(&crate::events::log::sha256_hex(DOC));
            let result = crate::storage::atomic::regular_file_tests::relocated(fixture, &target, || {
                c.file(&l, "s_example", DOC).map(|filed| assert!(!filed.stored_new_bytes)).map_err(|why| why.to_string())
            });
            std::fs::remove_dir_all(root).unwrap();
            result
        });
    }

    #[test]
    fn filing_refuses_a_pipe_in_the_session_reference() {
        crate::storage::atomic::regular_file_tests::check(DOC, |fixture| {
            let root = fixture.parent().unwrap().join("reference-home");
            let l = Layout::at(&root);
            let c = cabinet(&l);
            let original = c.file(&l, "s_source", DOC).unwrap();
            let target = l.session_blob("s_target", &original.hash);
            let result = crate::storage::atomic::regular_file_tests::relocated(fixture, &target, || {
                c.file(&l, "s_target", DOC).map(|filed| assert_eq!(filed.link, LinkKind::Copied)).map_err(|why| why.to_string())
            });
            std::fs::remove_dir_all(root).unwrap();
            result
        });
    }

    #[test]
    fn a_projects_directory_that_cannot_be_listed_is_not_read_as_no_projects() {
        use std::os::unix::fs::PermissionsExt;
        let l = layout("unlisted-projects");
        Cabinet::open(&l, Which::Project(drawer_for("/projects/alpha")), Policy::default()).unwrap();
        let control = all(&l, Policy::default()).map(|found| found.len());
        assert_eq!(control.as_ref().ok(), Some(&2), "the control failed: {control:?}");
        let projects = cabinets_root(&l).join("projects");
        std::fs::set_permissions(&projects, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable_anyway = std::fs::read_dir(&projects).is_ok();
        let unread = all(&l, Policy::default()).map(|found| found.len());
        std::fs::set_permissions(&projects, std::fs::Permissions::from_mode(0o700)).unwrap();
        if readable_anyway {
            crate::enforcement::stood_down(
                "a cabinet directory this account may not list",
                Some("this account opened a mode-000 path, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert!(
            unread.as_ref().is_err_and(|err| err.to_string().contains(&projects.display().to_string())),
            "a projects directory that could not be listed answered {unread:?}"
        );
    }

    #[test]
    fn clearing_one_session_does_not_gut_another_holding_the_same_document() {
        let l = layout("share");
        let c = cabinet(&l);

        let first = c.file(&l, "s_aaaa", DOC).unwrap();
        let second = c.file(&l, "s_bbbb", DOC).unwrap();
        assert_eq!(first.hash, second.hash, "identical content, two hashes");
        assert!(first.stored_new_bytes);
        assert!(
            !second.stored_new_bytes,
            "the same document was stored twice, which is the thing the cabinet exists to stop"
        );

        c.release(&l, "s_aaaa", &first.hash).unwrap();

        assert!(
            !l.session_blob("s_aaaa", &first.hash).exists(),
            "the cleared session kept its copy"
        );
        let survivor = l.session_blob("s_bbbb", &first.hash);
        assert!(survivor.exists(), "clearing one session gutted the other");
        assert_eq!(
            std::fs::read(&survivor).unwrap(),
            DOC,
            "the surviving session's document is not the document"
        );
    }

    #[test]
    fn the_reference_count_is_the_filesystems_and_moves_with_the_links() {
        let l = layout("count");
        let c = cabinet(&l);
        let filed = c.file(&l, "s_aaaa", DOC).unwrap();
        assert_eq!(filed.link, LinkKind::Shared, "not one inode, so not shared");
        assert_eq!(c.holders(&filed.hash).unwrap(), 2, "cabinet + one session");

        c.file(&l, "s_bbbb", DOC).unwrap();
        assert_eq!(c.holders(&filed.hash).unwrap(), 3);

        c.release(&l, "s_bbbb", &filed.hash).unwrap();
        assert_eq!(c.holders(&filed.hash).unwrap(), 2);
    }

    #[test]
    fn a_copy_that_no_longer_holds_its_bytes_is_not_handed_to_the_next_session() {
        let l = layout("damaged-copy");
        let c = cabinet(&l);
        let first = c.file(&l, "s_aaaa", DOC).unwrap();
        let kept = c.path(&first.hash);
        std::fs::remove_file(l.session_blob("s_aaaa", &first.hash)).unwrap();
        std::fs::write(&kept, b"truncated by a disk fault").unwrap();
        let second = c.file(&l, "s_bbbb", DOC);
        let read_back = std::fs::read(l.session_blob("s_bbbb", &first.hash)).unwrap_or_default();
        let _ = std::fs::remove_dir_all(l.root());
        assert!(second.is_ok(), "{second:?}");
        assert_eq!(read_back, DOC, "a session was filed against a cabinet copy that no longer holds the bytes its hash names");
    }

    #[test]
    fn a_session_copy_sharing_a_damaged_inode_is_whole_again_once_the_document_is_filed_again() {
        let l = layout("damaged-shared");
        let c = cabinet(&l);
        let first = c.file(&l, "s_aaaa", DOC).unwrap();
        assert_eq!(first.link, LinkKind::Shared, "the control failed: the session copy was not a shared link");
        std::fs::write(c.path(&first.hash), b"truncated by a disk fault").unwrap();
        let again = c.file(&l, "s_aaaa", DOC);
        let session_copy = std::fs::read(l.session_blob("s_aaaa", &first.hash)).unwrap_or_default();
        let cabinet_copy = std::fs::read(c.path(&first.hash)).unwrap_or_default();
        let holders = c.holders(&first.hash);
        let _ = std::fs::remove_dir_all(l.root());
        assert!(again.is_ok(), "{again:?}");
        assert_eq!(cabinet_copy, DOC, "the cabinet copy was not rewritten");
        assert_eq!(session_copy, DOC, "the session kept a copy that no longer holds the bytes its hash names");
        assert_eq!(holders.unwrap(), 2);
    }

    #[test]
    fn filing_the_same_document_twice_in_one_session_is_idempotent() {
        let l = layout("idem");
        let c = cabinet(&l);
        let once = c.file(&l, "s_aaaa", DOC).unwrap();
        let twice = c.file(&l, "s_aaaa", DOC).unwrap();
        assert_eq!(once.hash, twice.hash);
        assert_eq!(
            c.holders(&once.hash).unwrap(),
            2,
            "a repeated file grew the reference count, which would make it \
             unclearable"
        );
    }

    #[test]
    fn releasing_something_the_session_never_held_is_quiet() {
        let l = layout("release-twice");
        let c = cabinet(&l);
        let filed = c.file(&l, "s_aaaa", DOC).unwrap();
        c.release(&l, "s_aaaa", &filed.hash).unwrap();
        c.release(&l, "s_aaaa", &filed.hash).unwrap();
        c.release(&l, "s_never", &filed.hash).unwrap();
    }

    #[test]
    fn holding_and_freeing_are_different_numbers_once_a_document_is_shared() {
        let l = layout("figures");
        let c = cabinet(&l);
        let shared = c.file(&l, "s_aaaa", DOC).unwrap();
        c.file(&l, "s_bbbb", DOC).unwrap();
        let alone = c
            .file(&l, "s_aaaa", b"only this session ever read this\n")
            .unwrap();

        let one = vec!["s_aaaa".to_string()];
        assert!(
            !c.clearing_frees(&l, &one, &shared.hash),
            "a document another session holds was counted as recoverable space"
        );
        assert!(
            c.clearing_frees(&l, &one, &alone.hash),
            "a document only this session holds was not counted"
        );

        let both = vec!["s_aaaa".to_string(), "s_bbbb".to_string()];
        assert!(
            c.clearing_frees(&l, &both, &shared.hash),
            "clearing every session that holds it still promised nothing"
        );
    }

    #[test]
    fn a_document_the_session_does_not_hold_frees_nothing() {
        let l = layout("frees-nothing");
        let c = cabinet(&l);
        let filed = c.file(&l, "s_aaaa", DOC).unwrap();
        assert!(!c.clearing_frees(&l, &["s_bbbb".to_string()], &filed.hash));
        assert!(!c.clearing_frees(&l, &["s_aaaa".to_string()], &"0".repeat(64)));
    }

    #[test]
    fn the_cabinet_refuses_to_forget_a_document_a_session_is_still_holding() {
        let l = layout("forget-held");
        let c = cabinet(&l);
        let filed = c.file(&l, "s_aaaa", DOC).unwrap();

        assert_eq!(
            c.forget(&filed.hash).unwrap(),
            Forgotten::StillHeld { sessions: 1 }
        );
        assert!(c.path(&filed.hash).exists(), "it was removed anyway");

        c.release(&l, "s_aaaa", &filed.hash).unwrap();
        assert_eq!(
            c.forget(&filed.hash).unwrap(),
            Forgotten::Removed {
                bytes: DOC.len() as u64
            }
        );
        assert!(!c.path(&filed.hash).exists());
    }

    #[test]
    fn the_refusal_explains_itself_in_plain_words_and_singular_reads_correctly() {
        let held = Forgotten::StillHeld { sessions: 1 }.message();
        assert!(
            held.contains("1 other session still has this document"),
            "{held}"
        );
        assert!(held.contains("its own history"), "{held}");

        let many = Forgotten::StillHeld { sessions: 3 }.message();
        assert!(many.contains("3 other sessions still have"), "{many}");
        assert!(many.contains("their own history"), "{many}");
    }

    #[test]
    fn the_general_and_project_cabinets_are_separate_stores() {
        let l = layout("both");
        let general = Cabinet::open(&l, Which::General, Policy::default()).unwrap();
        let project =
            Cabinet::open(&l, Which::Project(drawer_for("/projects/resolute")), Policy::default()).unwrap();
        assert_ne!(general.root(), project.root());

        general.file(&l, "s_aaaa", DOC).unwrap();
        assert_eq!(general.contents().unwrap().len(), 1);
        assert_eq!(
            project.contents().unwrap().len(),
            0,
            "a document filed in the general cabinet showed up in a project's"
        );
    }

    #[test]
    fn a_project_path_cannot_escape_the_cabinet_through_its_name() {
        assert_eq!(slug("../../etc"), "etc");
        assert_eq!(slug("/home/user/Resolute"), "resolute");
        assert_eq!(slug("My Project!"), "my-project");
        assert_eq!(slug("///"), "unnamed");
    }

    #[test]
    fn a_label_names_the_general_cabinet_or_the_project_it_belongs_to() {
        assert_eq!(Which::General.label(), "General cabinet");
        assert_eq!(
            Which::Project(drawer_for("/srv/work/resolute")).label(),
            format!("Project: {}", drawer_for("/srv/work/resolute"))
        );
    }

    #[test]
    fn two_projects_with_one_folder_name_get_two_drawers() {
        let one = drawer_for("/srv/one/resolute");
        let other = drawer_for("/srv/other/resolute");
        assert_ne!(one, other, "two folders called resolute share a drawer");
        assert_eq!(one, drawer_for("/srv/one/resolute"), "one folder got two drawers");
        assert!(one.starts_with("resolute-"), "the drawer does not carry the folder's readable name: {one}");
        assert!(valid_drawer(&one) && valid_drawer(&other));
        assert!(!valid_drawer("resolute") && !valid_drawer("my-project"));
    }

    #[test]
    fn the_cabinet_is_locked_to_the_users_own_account() {
        use std::os::unix::fs::PermissionsExt;
        let l = layout("perms");
        let c = cabinet(&l);
        let mode = std::fs::metadata(c.root()).unwrap().permissions().mode();
        assert_eq!(
            mode & 0o077,
            0,
            "a permanent record of everything an agent has read is readable by \
             another local account: {mode:o}"
        );
    }

    #[test]
    fn contents_are_largest_first_and_say_how_many_sessions_hold_each() {
        let l = layout("contents");
        let c = cabinet(&l);
        let small = c.file(&l, "s_aaaa", b"small\n").unwrap();
        let big = c.file(&l, "s_aaaa", &vec![b'x'; 4000]).unwrap();
        c.file(&l, "s_bbbb", &vec![b'x'; 4000]).unwrap();

        let listed = c.contents().unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].hash, big.hash, "not sorted largest first");
        assert_eq!(listed[0].held_by_sessions, 2);
        assert_eq!(listed[1].hash, small.hash);
        assert_eq!(listed[1].held_by_sessions, 1);
        assert_eq!(c.total_bytes().unwrap(), 4000 + 6);
    }

    #[test]
    fn the_weight_is_a_running_counter_and_agrees_with_the_walk() {
        let l = layout("weight");
        let c = cabinet(&l);
        assert_eq!(c.weight().unwrap(), 0);

        c.file(&l, "s_aaaa", &vec![b'x'; 4000]).unwrap();
        c.file(&l, "s_aaaa", &vec![b'y'; 1000]).unwrap();
        assert_eq!(c.weight().unwrap(), 5000);
        assert_eq!(c.weight().unwrap(), c.total_bytes().unwrap());
    }

    #[test]
    fn a_second_session_filing_the_same_document_does_not_grow_the_weight() {
        let l = layout("weight-share");
        let c = cabinet(&l);
        c.file(&l, "s_aaaa", DOC).unwrap();
        let after_first = c.weight().unwrap();
        c.file(&l, "s_bbbb", DOC).unwrap();
        assert_eq!(c.weight().unwrap(), after_first);
        assert_eq!(c.weight().unwrap(), c.total_bytes().unwrap());
    }

    #[test]
    fn forgetting_a_document_takes_its_bytes_off_the_counter() {
        let l = layout("weight-forget");
        let c = cabinet(&l);
        let filed = c.file(&l, "s_aaaa", DOC).unwrap();
        c.release(&l, "s_aaaa", &filed.hash).unwrap();
        c.forget(&filed.hash).unwrap();
        assert_eq!(c.weight().unwrap(), 0);
        assert_eq!(c.weight().unwrap(), c.total_bytes().unwrap());
    }

    #[test]
    fn a_document_filed_without_its_count_is_still_weighed() {
        let l = layout("weight-crash");
        let c = cabinet(&l);
        c.file(&l, "s_aaaa", &vec![b'x'; 4000]).unwrap();
        let landed = c.path(&crate::events::log::sha256_hex(b"filed before the count"));
        std::fs::write(&landed, vec![b'y'; 24]).unwrap();
        assert_eq!(
            c.weight().unwrap(),
            4024,
            "a document that reached the cabinet before its count was updated weighs \
             nothing for as long as the count stands, and filing it again does not help"
        );
        std::fs::remove_file(&landed).unwrap();
        assert_eq!(c.weight().unwrap(), 4000, "a document gone before its count was updated still weighs");
    }

    #[test]
    fn a_lost_or_corrupt_counter_is_rebuilt_by_walking_rather_than_read_as_zero() {
        let l = layout("weight-rebuild");
        let c = cabinet(&l);
        c.file(&l, "s_aaaa", &vec![b'x'; 4000]).unwrap();

        std::fs::write(c.root().join(".tally"), b"not a number").unwrap();
        assert_eq!(
            c.weight().unwrap(),
            4000,
            "a corrupt counter read as itself"
        );

        std::fs::remove_file(c.root().join(".tally")).unwrap();
        assert_eq!(c.weight().unwrap(), 4000, "a missing counter read as zero");
    }

    #[test]
    fn the_counter_is_not_counted_as_a_document() {
        let l = layout("weight-self");
        let c = cabinet(&l);
        c.file(&l, "s_aaaa", DOC).unwrap();
        assert_eq!(
            c.contents().unwrap().len(),
            1,
            "the tally was listed as a document"
        );
    }

    #[test]
    fn an_empty_cabinet_weighs_nothing_rather_than_erroring() {
        let l = layout("empty");
        let c = cabinet(&l);
        assert_eq!(c.total_bytes().unwrap(), 0);
        assert!(c.contents().unwrap().is_empty());
    }

    #[test]
    fn every_user_facing_string_in_this_module_says_file_cabinet() {
        let body = crate::reachability::strip_test_blocks(include_str!("cabinet.rs"));
        let read = crate::call_text::live_string_literals(&body);
        let said = jargon_said(&read);
        assert!(said.is_empty(), "a string in this module says what only the code calls it: {said:?}");
        assert!(read.len() >= 20, "only {} strings were found to read, so the walk no longer reaches them", read.len());
        assert_eq!(USER_TERM, "file cabinet");
    }

    fn jargon_said(strings: &[String]) -> Vec<String> {
        strings
            .iter()
            .filter(|text| {
                let lower = text.to_lowercase();
                ["blob", "artifact store", "cache entry", "inode"]
                    .iter()
                    .any(|jargon| lower.contains(jargon))
            })
            .cloned()
            .collect()
    }

    #[test]
    fn a_string_of_any_shape_on_any_line_is_read_for_jargon() {
        let shapes = [
            "fn f() -> String {\n    \"the blob was filed\".to_string()\n}\n",
            "fn f() -> String {\n    String::from(\"Blob filed\")\n}\n",
            "const SAID: &str = \"kept in the artifact store\";\n",
            "fn f() -> Result<(), String> {\n    Err(\"no cache entry\".into())\n}\n",
            "fn f() -> String {\n    format!(\n        \"{} is one inode\",\n        x\n    )\n}\n",
            "fn f() -> String {\n    format!(\"the file is filed as an \\\n         artifact store entry\")\n}\n",
            "fn f() -> &'static str {\n    r#\"the \"blob\" kept\"#\n}\n",
        ];
        for shape in shapes {
            let read = crate::call_text::live_string_literals(shape);
            assert_eq!(jargon_said(&read).len(), 1, "jargon in {shape:?} was not read: {read:?}");
        }
        let not_said = "fn same_inode(a: &Path) -> bool {\n    // a blob\n    layout.session_blob(\"s_a\", &h).exists()\n}\n";
        assert!(jargon_said(&crate::call_text::live_string_literals(not_said)).is_empty());
    }

    #[test]
    fn the_running_total_agrees_with_the_walk_when_nothing_is_concurrent() {
        let l = layout("tally-sequential");
        let cab = cabinet(&l);
        for n in 0..8u32 {
            let content = format!("document number {n}\n").repeat(4);
            cab.file(&l, &format!("s_{n:04}"), content.as_bytes())
                .expect("filing failed");
        }
        let counted = cab.weight().expect("weight");
        let walked = cab.retally().expect("retally");
        assert_eq!(
            counted, walked,
            "the counter and the walk disagree with no concurrency"
        );
        let _ = std::fs::remove_dir_all(l.root());
    }

    #[test]
    fn two_sessions_filing_at_once_both_reach_the_running_total() {
        let l = layout("tally-race");
        let cab = cabinet(&l);
        let mut threads = Vec::new();
        for n in 0..8u32 {
            let l = l.clone();
            threads.push(std::thread::spawn(move || {
                let cab = cabinet(&l);
                let content = format!("document number {n}\n").repeat(4);
                cab.file(&l, &format!("s_{n:04}"), content.as_bytes())
                    .expect("filing failed");
            }));
        }
        for thread in threads {
            thread.join().expect("a filer panicked");
        }

        let counted = cab.weight().expect("weight");
        let walked = cab.retally().expect("retally");
        assert_eq!(
            counted, walked,
            "the running total drifted from what is on disk: an increment was lost"
        );
        let _ = std::fs::remove_dir_all(l.root());
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn cabinet_notice_settings_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| {
            let layout = Layout::at(path.parent().unwrap().join("data"));
            crate::storage::atomic::regular_file_tests::relocated(path, &cabinets_root(&layout).join(".notice"), || notice_state(&layout).map(|_| ()).map_err(|why| why.to_string()))
        });
    }

    #[test]
    fn cabinet_tallies_finish_on_a_fifo() {
        crate::storage::atomic::regular_file_tests::check_outcome(b"4096 1", |path, fifo| {
            let layout = Layout::at(path.parent().unwrap().join("data"));
            let cabinet = Cabinet::open(&layout, Which::General, Policy::default()).unwrap();
            crate::storage::atomic::regular_file_tests::relocated(path, &cabinet.tally_path(), || {
                assert_eq!(cabinet.stored_tally(), if fifo { None } else { Some((4096, 1)) });
                Ok(())
            }).unwrap();
        });
    }
}
