use std::path::{Path, PathBuf};
use crate::storage::Layout;

const INTENT_PREFIX: &str = ".agent-uninstall-";
const LEGACY_INTENT_PREFIX: &str = ".agent-uninstall-legacy.";
const INTENT_SUFFIX: &str = ".json";
const MOST_INTENT_BYTES: u64 = 64 * 1024;

#[derive(Clone)]
pub(crate) struct Intent {
    pub agent: String,
    pub remove_folder: bool,
    pub folder_tail: Option<String>,
}

pub(crate) fn uninstall_intent_path(layout: &Layout, agent: &str) -> Result<PathBuf, String> {
    if super::identity::check_agent_name(agent).is_ok() {
        return Ok(layout.root().join(format!("{INTENT_PREFIX}{agent}{INTENT_SUFFIX}")));
    }
    super::identity::install_dir(layout, agent).ok_or_else(|| format!("The uninstall cannot name `{agent}`: it is not a single package directory."))?;
    let encoded: String = agent.as_bytes().iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(layout.root().join(format!("{LEGACY_INTENT_PREFIX}{encoded}{INTENT_SUFFIX}")))
}

pub(crate) fn require_no_uninstall(layout: &Layout, agent: &str) -> Result<(), String> {
    if super::identity::install_dir(layout, agent).is_none() { return Ok(()); }
    let path = uninstall_intent_path(layout, agent)?;
    match std::fs::symlink_metadata(&path) {
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(format!("An uninstall of `{agent}` is in progress or was cut short; its record is {}. It cannot be woken or changed until the removal finishes. The next daemon start finishes it; `resolute agent uninstall {agent}` retries it now. The manual explains this under \"When an agent cannot enter service\".", path.display())),
        Err(why) => Err(format!("The uninstall record for `{agent}` at {} cannot be checked ({why}), so it cannot be woken or changed. The operator must repair that record's permissions before retrying. The manual explains this under \"When an agent cannot enter service\".", path.display())),
    }
}

pub(crate) fn read_uninstall_intent(layout: &Layout, agent: &str) -> Result<Option<Intent>, String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let path = uninstall_intent_path(layout, agent)?;
    let mut file = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path) {
        Ok(file) => file,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(why) => return Err(format!("{} could not be read: {why}. {}", path.display(), damaged_record_step(&path, agent))),
    };
    let meta = file.metadata().map_err(|why| why.to_string())?;
    if !meta.is_file() || meta.len() > MOST_INTENT_BYTES {
        return Err(format!("{} is not a regular uninstall record within {MOST_INTENT_BYTES} bytes. {}", path.display(), damaged_record_step(&path, agent)));
    }
    let mut bytes = Vec::new();
    file.by_ref().take(MOST_INTENT_BYTES + 1).read_to_end(&mut bytes).map_err(|why| why.to_string())?;
    if bytes.len() as u64 > MOST_INTENT_BYTES { return Err(format!("{} grew beyond its uninstall-record limit. {}", path.display(), damaged_record_step(&path, agent))); }
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|why| format!("{} is not a readable uninstall record ({why}). {}", path.display(), damaged_record_step(&path, agent)))?;
    let intent = decode_uninstall_intent(&value).ok_or_else(|| format!("{} does not hold the agent, folder and removal choice of an uninstall. {}", path.display(), damaged_record_step(&path, agent)))?;
    if intent.agent != agent || intent.folder_tail.as_ref().is_some_and(|tail| {
        !crate::cli::team_cmd::is_set_aside_of(agent, tail) || Path::new(tail).file_name().and_then(|name| name.to_str()) != Some(tail.as_str())
    }) {
        return Err(format!("{} names a different agent or an invalid folder. {}", path.display(), damaged_record_step(&path, agent)));
    }
    Ok(Some(intent))
}

fn damaged_record_step(record: &Path, agent: &str) -> String {
    format!("The agent remains held out, and `resolute agent uninstall {agent}` cannot finish from this record. Set it aside with `{}`, then run `resolute agent uninstall {agent}` again, with `--remove-folder` if its working folder should be deleted rather than set aside.", crate::storage::set_aside_step(record))
}

fn decode_uninstall_intent(value: &serde_json::Value) -> Option<Intent> {
    let fields = value.as_object()?;
    if fields.len() != 3 { return None; }
    Some(Intent {
        agent: fields.get("agent")?.as_str()?.to_string(),
        remove_folder: fields.get("remove_folder")?.as_bool()?,
        folder_tail: match fields.get("folder_tail")? {
            serde_json::Value::Null => None,
            serde_json::Value::String(tail) => Some(tail.clone()),
            _ => return None,
        },
    })
}

pub(crate) fn write_uninstall_intent(layout: &Layout, intent: &Intent) -> Result<(), String> {
    write_uninstall_intent_kept_by(layout, intent, sync_uninstall_directory)
}

fn write_uninstall_intent_kept_by(layout: &Layout, intent: &Intent, sync: fn(&Path) -> std::io::Result<()>) -> Result<(), String> {
    let path = uninstall_intent_path(layout, &intent.agent)?;
    let bytes = serde_json::to_vec(&serde_json::json!({"agent":intent.agent,"remove_folder":intent.remove_folder,"folder_tail":intent.folder_tail})).map_err(|why| why.to_string())?;
    crate::storage::atomic::write_new(&path, &bytes, crate::storage::perms::Policy::default(), crate::storage::perms::Class::Private)
        .map_err(|why| format!("The uninstall record at {} could not be published ({why}); nothing was removed. The operator must make the data root writable before retrying.", path.display()))?;
    let Err(why) = sync(layout.root()) else { return Ok(()) };
    match std::fs::remove_file(&path) {
        Ok(()) => {
            let _ = sync(layout.root());
            Err(format!("The uninstall record at {} could not be kept across a restart ({why}), so it was taken back; nothing was removed. The operator checks the data root's disk, then runs the uninstall again.", path.display()))
        }
        Err(left) => Err(format!("The uninstall record at {} could not be kept across a restart ({why}) and could not be taken back ({left}), so the uninstall stays recorded and the next daemon start finishes it. To keep `{}`, the operator deletes {} before the daemon starts.", path.display(), intent.agent, path.display())),
    }
}

pub(crate) fn sync_uninstall_directory(path: &Path) -> std::io::Result<()> {
    std::fs::File::open(path)?.sync_all()
}

pub(crate) fn remove_uninstall_intent(layout: &Layout, agent: &str) -> Result<(), String> {
    let path = uninstall_intent_path(layout, agent)?;
    std::fs::remove_file(&path).map_err(|why| format!("The completed uninstall record at {} could not be removed: {why}. The next start retries that cleanup.", path.display()))?;
    sync_uninstall_directory(layout.root()).map_err(|why| format!("The completed uninstall record's removal could not be kept: {why}"))
}

pub(crate) fn uninstall_intent_names(layout: &Layout) -> Result<(Vec<String>, Vec<String>), String> {
    let listing = match std::fs::read_dir(layout.root()) {
        Ok(listing) => listing,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), Vec::new())),
        Err(why) => return Err(format!("The data root at {} cannot be read for interrupted uninstalls: {why}. Their agents remain held out.", layout.root().display())),
    };
    let mut names = Vec::new();
    let mut notices = Vec::new();
    for entry in listing {
        let entry = entry.map_err(|why| format!("An uninstall record could not be listed: {why}. Its agent remains held out."))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue; };
        if let Some(encoded) = name.strip_prefix(LEGACY_INTENT_PREFIX).and_then(|name| name.strip_suffix(INTENT_SUFFIX)) {
            let decoded = (encoded.len() % 2 == 0).then(|| encoded.as_bytes().as_chunks::<2>().0.iter().map(|pair| std::str::from_utf8(pair).ok().and_then(|pair| u8::from_str_radix(pair, 16).ok())).collect::<Option<Vec<_>>>()).flatten().and_then(|bytes| String::from_utf8(bytes).ok());
            if let Some(agent) = decoded.filter(|agent| super::identity::check_agent_name(agent).is_err())
                && uninstall_intent_path(layout, &agent).is_ok_and(|path| path.file_name() == Some(entry.file_name().as_os_str()))
            {
                names.push(agent);
                continue;
            }
            notices.push(format!("The uninstall record {} has an invalid legacy package name, so no agent's removal can finish from it; other removals are still recovered. Set it aside with `{}`.", entry.path().display(), crate::storage::set_aside_step(&entry.path())));
            continue;
        }
        let Some(agent) = name.strip_prefix(INTENT_PREFIX).and_then(|name| name.strip_suffix(INTENT_SUFFIX)) else { continue; };
        if let Err(why) = super::identity::check_agent_name(agent) {
            notices.push(format!("The uninstall record {} has an invalid agent name: {why}. No agent's removal can finish from it; other removals are still recovered. Set it aside with `{}`.", entry.path().display(), crate::storage::set_aside_step(&entry.path())));
            continue;
        }
        names.push(agent.to_string());
    }
    names.sort();
    Ok((names, notices))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let base = crate::storage::scratch::root().join(format!("uninstall-{tag}-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&base).unwrap();
        base.canonicalize().unwrap()
    }

    fn failing(_: &Path) -> std::io::Result<()> {
        Err(std::io::Error::other("the disk refused the sync"))
    }

    fn kept(_: &Path) -> std::io::Result<()> {
        Ok(())
    }

    #[test]
    fn an_uninstall_record_that_cannot_be_kept_is_taken_back_and_nothing_is_left_to_finish() {
        let layout = Layout::at(scratch("sync"));
        let intent = Intent { agent: "scout".into(), remove_folder: true, folder_tail: None };
        let path = uninstall_intent_path(&layout, "scout").unwrap();
        let refused = write_uninstall_intent_kept_by(&layout, &intent, failing).unwrap_err();
        assert!(refused.contains("taken back") && refused.contains("nothing was removed"), "{refused}");
        assert!(!path.exists(), "a refused uninstall left its record for the next start to finish: {}", path.display());
        let (names, _) = uninstall_intent_names(&layout).unwrap();
        assert!(names.is_empty(), "the next start would still find an uninstall to finish: {names:?}");
        write_uninstall_intent_kept_by(&layout, &intent, kept).unwrap();
        assert!(path.exists(), "the control wrote no record, so the refused case measured nothing");
        let _ = std::fs::remove_dir_all(layout.root());
    }
}
