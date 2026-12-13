#[path = "common/source.rs"]
mod source;

const OPEN_FILES: &[(&str, &str, &str)] = &[
    ("src/security/host_key_offer.rs", "let metadata = file.metadata().map_err(|_| {", "fstat on the held O_NOFOLLOW host-key offer descriptor; regular-file type and account ownership describe the exact file that receives the captured public key"),
    ("src/setup/systemd.rs", "Ok(metadata) if metadata.file_type().is_symlink() => return Err(format!(\"Skipped linked user unit {}. Its owner can replace it with an owned regular unit before retrying resolute setup systemd-refresh.\", fragment.display())),", "type of metadata already obtained from symlink_metadata on the account's own unit file at its daemon's start; the daemon runs as that account and the check only refuses a link"),
    ("src/setup/systemd.rs", "let owned = held.metadata()?.uid() == uid;", "fstat on the held O_NOFOLLOW home directory descriptor the root checker opened"),
    ("src/setup/systemd.rs", "let kind = entry.file_type()?;", "type of an entry listed through the held unit-folder descriptor path (/proc/self/fd), never the home path again"),
    ("src/tools/extract/zip.rs", "let size = file.metadata().map_err(|e| e.to_string())?.len();", "fstat on the held input document descriptor; ZIP marker recognition seeks and reads this same opened file"),
    ("src/context/manual_command.rs", "let image = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_PATH | libc::O_CLOEXEC).open(\"/proc/self/exe\").ok()?.metadata().ok()?;", "fstat on the O_PATH descriptor of the kernel running image; device and inode are compared with the named executable, without reading file contents"),
    ("src/session/provider_replay.rs", "let stamp = a_private_replay_record(&file.metadata()?).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, \"The signed replay must be a regular single-link file owned by this account with mode 0600.\"))?;", "fstat of the held nofollow replay descriptor; regular type, account ownership, private mode, one link and the cache stamp describe the exact object read"),
    ("src/security/bridge.rs", "let metadata = file.metadata()?;", "fstat on the held network-namespace descriptor (SIOCGSKNS or /proc/thread-self/ns/net) after its CLONE_NEWNET type check; identity is the opened object's dev and ino"),
    ("src/security/bridge.rs", "let inode = std::fs::File::from(listener.as_fd().try_clone_to_owned()?).metadata()?.ino();", "fstat on a duplicate of the held listening socket; its inode is matched in the per-thread TCP table"),
    ("src/sandbox/spawn.rs", "let metadata = opened.metadata().map_err(|why| automation_alias_error(path, why))?;", "fstat on the held nofollow descriptor opened relative to the retained automation directory"),
    ("src/sandbox/spawn.rs", "let metadata = child.metadata().map_err(|why| automation_alias_error(&path.join(entry.file_name()), why))?;", "fstat on the held nofollow descriptor opened relative to the retained automation directory"),
    ("src/sandbox/spawn.rs", "let metadata = next.metadata()?;", "fstat on the nofollow descriptor opened relative to the held configuration parent"),
    ("src/sandbox/spawn.rs", "if metadata.file_type().is_symlink() { return Err(io::Error::from_raw_os_error(libc::ELOOP)); }", "type of metadata already obtained from the held nofollow configuration descriptor"),
    ("src/sandbox/spawn.rs", "if !opened.metadata()?.is_dir() { return Err(io::Error::other(\"A Git configuration ancestor is no longer a directory. The operator must restore stable configuration directories before retrying.\")); }", "fstat on the held nofollow configuration ancestor descriptor"),
    ("src/tools/paths.rs", "Ok(entry) if entry.file_type().is_symlink() => {", "type of metadata already obtained from symlink_metadata during the bounded path component walk"),

    ("src/sandbox/spawn.rs", "if let Some((_,target,opened,_)) = &plan.marker { targets.push((path(target), opened.metadata()?.is_dir())); }", "fstat on the held marker descriptor to preserve its file or directory mountpoint type"),
    ("src/sandbox/spawn.rs", "for (_,target,opened) in &plan.automation { targets.push((path(target), opened.metadata()?.is_dir())); }", "fstat on each held automation descriptor to preserve its file or directory mountpoint type"),
    ("src/sandbox/run.rs", "let held = self.opened.metadata().map_err(&refused)?;", "fstat on the held selected repository metadata descriptor; the configuration reader grants that exact directory inode"),
    ("src/sandbox/spawn.rs", "if metadata.file_type().is_symlink() {", "the type of Metadata already obtained from a held no-follow descriptor"),
    ("src/sandbox/spawn.rs", "if opened.metadata()?.is_file() { protected_files.push(PathBuf::from(std::ffi::OsStr::from_bytes(source.to_bytes()))); }", "fstat on the held O_PATH descriptor while the bounded inode-alias census checks its identity"),
    ("src/tools/orchestrate.rs", "self.opened.metadata().is_ok_and(|held| (held.dev(), held.ino()) == (metadata.dev(), metadata.ino()))", "fstat on the project-volume source file it holds open; the identity check compares opened objects"),
    ("src/tools/orchestrate.rs", ".or_else(|_| super::beneath::open_read_beneath(&root, &full)) .and_then(|opened| opened.metadata()).is_ok_and(|metadata| self.matches(&metadata))", "fstat on the file opened beneath the project root; the identity check compares opened objects"),
    ("src/tools/retrieve.rs", "if file.metadata()?.len() > crate::tools::exec::MAX_TOOL_FILE_BYTES {", "fstat on the file opened beneath the project or as a regular file; the size check uses the opened object"),
    ("src/sandbox/netns.rs", "let metadata = held.tmp.metadata()?;", "fstat on the pinned O_PATH scratch directory descriptor; identity and directory checks use the opened object"),
    ("src/sandbox/netns.rs", "let metadata = opened.metadata()?;", "fstat on the pinned O_PATH scratch directory descriptor; identity and directory checks use the opened object"),
    ("src/sandbox/netns.rs", "let previous = opened.metadata()?.permissions();", "fstat on the quarantine directory opened O_NOFOLLOW beneath the held scratch descriptor"),
    ("src/sandbox/spawn.rs", "match opened.metadata() { Ok(metadata) if metadata.is_dir() => {}, _ => return Some(path.to_path_buf()) }", "fstat on the opened O_PATH source descriptor; the namespace bind retains that exact descriptor"),
    ("src/sandbox/spawn.rs", "if opened.metadata()?.file_type().is_symlink() { return Err(io::Error::other(\"Git automation changed while its read-only boundary was prepared. The operator must inspect the repository links and retry.\")); }", "fstat on the opened O_PATH source descriptor; the namespace bind retains that exact descriptor"),
    ("src/sandbox/spawn.rs", "if opened.metadata()?.is_dir() { std::fs::create_dir_all(&target)?; }", "fstat on the opened O_PATH source descriptor; the namespace bind retains that exact descriptor"),
    ("src/agents/uninstall.rs", "let meta = file.metadata().map_err(|why| why.to_string())?;", "fstat on a file or folder it opened"),
    ("src/backup/mod.rs", "let meta = file.metadata().map_err(|e| e.to_string())?;", "fstat on a file or folder it opened"),
    ("src/backup/mod.rs", "if !file.metadata().map_err(|err| err.to_string())?.is_file() { return Err(\"A backup member is not a regular file.\".into()); }", "fstat on a file or folder it opened"),
    ("src/cli/backup_cmd.rs", "let opened = file.metadata()?;", "fstat on a file or folder it opened"),
    ("src/cli/backup_cmd.rs", "if backup_inode(&child.metadata().map_err(|err| err.to_string())?) != backup_inode(&meta) {", "fstat on a file or folder it opened"),
    ("src/cli/plugins_cmd.rs", "let Ok(size) = file.metadata().map(|found| found.len()) else {", "fstat on a file or folder it opened"),
    ("src/config/edit.rs", "if !lock.metadata().map_err(|err| fail(err.to_string()))?.is_file() {", "fstat on a file or folder it opened"),
    ("src/config/edit.rs", "let metadata = file.metadata().map_err(|err| fail(err.to_string()))?;", "fstat on a file or folder it opened"),
    ("src/config/load.rs", "if !file.metadata()?.is_file() { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, \"it is not a regular file\")); }", "fstat on a file or folder it opened"),
    ("src/daemon/canaries.rs", "let size = file.metadata().map(|meta| meta.len()).unwrap_or(0);", "fstat on a file or folder it opened"),
    ("src/daemon/conn.rs", "let Ok(meta) = file.metadata() else { return false };", "fstat on a file or folder it opened"),
    ("src/daemon/conn.rs", "let meta = file.metadata()?;", "fstat on a file or folder it opened"),
    ("src/daemon/dashboard_tls.rs", "let metadata = file.metadata().map_err(|why| format!(\"{} cannot be inspected: {why}\", path.display()))?;", "fstat on a file or folder it opened"),
    ("src/daemon/device_door.rs", "let metadata=file.metadata()?;if inode!=metadata.ino()||metadata.len()<offset{offset=0;inode=metadata.ino();}", "fstat on a file or folder it opened"),
    ("src/daemon/device_record.rs", "if !file.metadata()?.is_file() {", "fstat on a file or folder it opened"),
    ("src/daemon/files.rs", "let length = file.metadata().map_err(|why| why.to_string())?.len();", "fstat on a file or folder it opened"),
    ("src/daemon/files.rs", "let metadata = file.metadata().map_err(|why| why.to_string())?;", "fstat on a file or folder it opened"),
    ("src/daemon/pidfile.rs", "let Ok(metadata) = file.metadata() else { return false; };", "fstat on a file or folder it opened"),
    ("src/daemon/pidfile.rs", "let metadata = file.metadata()?;", "fstat on a file or folder it opened"),
    ("src/daemon/platforms.rs", "let length = file.metadata().map_err(|why| why.to_string())?.len();", "fstat on a file or folder it opened"),
    ("src/daemon/registry.rs", "if !file.metadata().map_err(|why| why.to_string())?.is_file() {", "fstat on a file or folder it opened"),
    ("src/daemon/sessionctl.rs", "let Ok(meta) = file.metadata() else { return false };", "fstat on a file or folder it opened"),
    ("src/daemon/sessionctl.rs", "let meta = file.metadata()?;", "fstat on a file or folder it opened"),
    ("src/daemon/settings.rs", "if !file.metadata().is_ok_and(|metadata| metadata.is_file()) { return Err(Refusal::of_the_caller(format!(\"{} is not a regular file, so the project's settings were not read. Move it aside and set the project's settings again.\", path.display()))); }", "fstat on a file or folder it opened"),
    ("src/events/auth.rs", "let metadata = file.metadata()?;", "fstat on a file or folder it opened"),
    ("src/events/chain.rs", "let held = file.metadata()?;", "fstat on a file or folder it opened"),
    ("src/events/chain.rs", "Ok(file) if file.metadata()?.is_file() => file,", "fstat on a file or folder it opened"),
    ("src/events/log.rs", "let meta = file.metadata()?;", "fstat on a file or folder it opened"),
    ("src/events/log.rs", "let metadata = file.metadata()?;", "fstat on a file or folder it opened"),
    ("src/install/tools.rs", "let metadata = opened.metadata()?;", "fstat on a file or folder it opened"),
    ("src/install/tools.rs", "let held_parent = parent.metadata()?;", "fstat on the pinned session temporary directory descriptor that keys active cache ownership"),
    ("src/install/tools.rs", "let held = self._directory.metadata()?;", "fstat on the cache directory descriptor the lease holds open, compared by device and inode before removal"),
    ("src/install/tools.rs", "let metadata=file.metadata()?;", "fstat on a file or folder it opened"),
    ("src/mcp/admission.rs", "let metadata = file.metadata().map_err(|why| why.to_string())?;", "fstat on a file or folder it opened"),
    ("src/mcp/provider.rs", "if !file.metadata()?.is_file() { return Err(std::io::Error::other(\"the global RPC rate record is not a regular file\")); }", "fstat on a file or folder it opened"),
    ("src/mcp/stdio.rs", "let held = recipe.generation.as_ref().and_then(|generation| generation.metadata().ok());", "fstat on a file or folder it opened"),
    ("src/mcp/tokens.rs", "let metadata = file.metadata()?;", "fstat on a file or folder it opened"),
    ("src/mcp/wire.rs", "let metadata = file.metadata().map_err(|why| format!(\"The MCP encryption file cannot be inspected: {why}. {MANUAL}\"))?;", "fstat on a file or folder it opened"),
    ("src/memory/tool.rs", "if !source.metadata()?.is_file() {", "fstat on a file or folder it opened"),
    ("src/projects/identity.rs", "if !file.metadata().is_ok_and(|found| found.is_file()) {", "fstat on a file or folder it opened"),
    ("src/projects/lifecycle.rs", "let metadata = held.metadata().map_err(|err| refused(err.to_string()))?;", "fstat on a file or folder it opened"),
    ("src/projects/lifecycle.rs", "let opened = inner.metadata().map_err(|err| unread(&at, err))?;", "fstat on a file or folder it opened"),
    ("src/projects/lifecycle.rs", ".open(Path::new(&format!(\"/proc/self/fd/{}\", held.parent.as_raw_fd())).join(&held.name)) .and_then(|entry| entry.metadata())", "fstat on an O_PATH descriptor opened beneath the held parent"),
    ("src/projects/mod.rs", "let mode = directory.metadata()?.permissions().mode() & 0o777;", "fstat on a file or folder it opened"),
    ("src/projects/mod.rs", "let size = file.metadata()?.len();", "fstat on a file or folder it opened"),
    ("src/projects/mod.rs", "if file.metadata().map(|held| std::os::unix::fs::MetadataExt::nlink(&held) > 1).unwrap_or(true) {", "fstat on a file or folder it opened"),
    ("src/projects/mod.rs", "let before = file .metadata()", "fstat on a file or folder it opened"),
    ("src/projects/repo.rs", "if !file.metadata().is_ok_and(|found| found.len() == expected.len() as u64) {", "fstat on a file or folder it opened"),
    ("src/reporting/history.rs", "if std::os::unix::fs::MetadataExt::nlink(&file.metadata()?) > 1 {", "fstat on a file or folder it opened"),
    ("src/reporting/history.rs", "file.set_permissions(std::fs::Permissions::from_mode(file.metadata()?.permissions().mode() & policy.mode_for(crate::storage::perms::Class::Data)))?;", "fstat on a file or folder it opened"),
    ("src/reporting/history.rs", "crate::storage::atomic::record_file_size(&aside, file.metadata()?.len().saturating_add(kept.len() as u64), \"appended\")?;", "fstat on a file or folder it opened"),
    ("src/sandbox/disk.rs", "let metadata = directory.metadata()?;", "fstat on a file or folder it opened"),
    ("src/sandbox/disk.rs", "let metadata = opened.metadata()?;", "fstat on a file or folder it opened"),
    ("src/sandbox/grants.rs", "let metadata = opened.metadata().ok()?;", "fstat on a file or folder it opened"),
    ("src/sandbox/landlock.rs", "let is_dir = opened.metadata()?.is_dir();", "fstat on a file or folder it opened"),
    ("src/sandbox/recovery.rs", "if !file.metadata()?.is_file() { return Err(io::Error::other(\"the recovery record is not a regular file. The operator should inspect the recorded tools and move the invalid recovery record aside after stopping them.\")); }", "fstat on a file or folder it opened"),
    ("src/sandbox/recovery.rs", "let held = directory.metadata()?;", "fstat on a file or folder it opened"),
    ("src/sandbox/redaction.rs", "let length = file.metadata()?.len();", "fstat on a file or folder it opened"),
    ("src/sandbox/spawn.rs", "let metadata = opened.metadata()?;", "fstat on a file or folder it opened"),
    ("src/sandbox/spawn.rs", "let meta = opened.metadata()?;", "fstat on a file or folder it opened"),
    ("src/sandbox/spawn.rs", "if !opened.metadata()?.is_dir() { return Err(io::Error::from_raw_os_error(libc::ENOTDIR)); }", "fstat on a file or folder it opened"),
    ("src/sandbox/spawn.rs", "let metadata = approved.metadata()?;", "fstat on a file or folder it opened"),
    ("src/sandbox/spawn.rs", "let metadata = checked.opened.metadata()?;", "fstat on a file or folder it opened"),
    ("src/security/outbound.rs", "if !file.metadata()?.is_file() { return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, \"The input is not a regular file.\")); }", "fstat on a file or folder it opened"),
    ("src/security/signing.rs", "if !file.metadata().map_err(|why| why.to_string())?.is_file() { return Err(\"The saved signing-key revocations are not an ordinary file. Nothing is trusted; the operator must restore the authenticated revocation file before retrying.\".into()); }", "fstat on a file or folder it opened"),
    ("src/security/signing.rs", "if !file.metadata().map_err(|why| why.to_string())?.is_file() { return Err(\"The installed signature metadata is not an ordinary file. The operator must restore the publisher's signature file before retrying.\".into()); }", "fstat on a file or folder it opened"),
    ("src/session/history.rs", "let Ok(meta) = source.metadata() else { return None };", "fstat on a file or folder it opened"),
    ("src/setup/credentials.rs", "Ok(file) => file.metadata()?,", "fstat on a file or folder it opened"),
    ("src/skills/install.rs", "if !file.metadata().map_err(|err| format!(\"`{named}`: {err}\"))?.is_file() {", "fstat on a file or folder it opened"),
    ("src/skills/invoke.rs", "if !file.metadata().map_err(|e|e.to_string())?.is_file() { return Err(\"The skill input is not a regular file.\".into()); }", "fstat on a file or folder it opened"),
    ("src/storage/archive.rs", "let opened = file.metadata()?;", "fstat on a file or folder it opened"),
    ("src/storage/archive.rs", "if inode_of(&child.metadata()?) != inode_of(&meta) {", "fstat on a file or folder it opened"),
    ("src/storage/archive.rs", "let linked = open_export_file(target, &file.metadata()?)?;", "fstat on a file or folder it opened"),
    ("src/storage/archive.rs", "if !file.metadata()?.is_file() {", "fstat on a file or folder it opened"),
    ("src/storage/atomic.rs", "if !file.metadata()?.is_file() {", "fstat on a file or folder it opened"),
    ("src/storage/atomic.rs", "let permissions = source.metadata()?.permissions();", "fstat on a file or folder it opened"),
    ("src/storage/atomic.rs", "record_file_size(path, file.metadata()?.len(), \"read\")?;", "fstat on a file or folder it opened"),
    ("src/storage/atomic.rs", "record_file_size(path, file.metadata()?.len().saturating_add(buf.len() as u64), \"appended\")?;", "fstat on a file or folder it opened"),
    ("src/storage/atomic.rs", "let whole = file.metadata()?.len();", "fstat on a file or folder it opened"),
    ("src/storage/atomic.rs", "let mode = file.metadata()?.permissions().mode() & 0o777;", "fstat on a file or folder it opened"),
    ("src/storage/atomic.rs", "kept.set_permissions(std::fs::Permissions::from_mode(kept.metadata()?.permissions().mode() & mode))?;", "fstat on a file or folder it opened"),
    ("src/storage/atomic.rs", "let length = file.metadata()?.len();", "fstat on a file or folder it opened"),
    ("src/storage/listing.rs", "let kind = self.opened_beneath(name, libc::O_PATH)?.metadata().map(|found| found.file_type());", "fstat on an entry the held folder opened"),
    ("src/storage/listing.rs", "match file.metadata()?.is_file() {", "fstat on a file or folder it opened"),
    ("src/storage/listing.rs", "self.held.metadata().map(|found| (found.dev(), found.ino()))", "fstat on an entry the held folder opened"),
    ("src/storage/logrotate.rs", "if file.metadata()?.len() >= cfg.max_size_mb.saturating_mul(1024 * 1024) {", "fstat on a file or folder it opened"),
    ("src/storage/logrotate.rs", "let metadata = file.metadata()?;", "fstat on a file or folder it opened"),
    ("src/storage/notes.rs", "let meta = open_note(held)?.metadata()?;", "fstat on a file or folder it opened"),
    ("src/storage/notes.rs", "if !file.metadata()?.is_file() {", "fstat on a file or folder it opened"),
    ("src/storage/perms.rs", "let metadata = file.metadata()?;", "fstat on a file or folder it opened"),
    ("src/storage/tree.rs", "let meta = directory.metadata()?;", "fstat on a file or folder it opened"),
    ("src/storage/tree.rs", "let opened = source.metadata()?;", "fstat on a file or folder it opened"),
    ("src/tools/beneath.rs", "let held = file.metadata()?;", "fstat on a file or folder it opened"),
    ("src/tools/beneath.rs", "if !file.metadata()?.is_file() {", "fstat on a file or folder it opened"),
    ("src/daemon/registry.rs", "if metadata.file_type().is_symlink() {", "an lstat of the restart-held folder the daemon itself owns, only after creating it reported it exists, to refuse a link in its place"),
    ("src/daemon/registry.rs", "if std::fs::symlink_metadata(&folder).map_or(true, |metadata| metadata.file_type().is_symlink()) { return; }", "an lstat of the restart-held expired folder the daemon itself owns, to refuse a link in its place before an old held request is removed from it"),
    ("src/daemon/sessionctl.rs", "let held = entry.metadata()?;", "an entry listed through a descriptor path of the held attachments folder; a size total, an error fails it closed"),
    ("src/daemon/sessionctl.rs", "if std::fs::symlink_metadata(project).is_ok_and(|held| held.file_type().is_symlink()) {", "names why a no-follow open of the working folder already failed; it chooses only the refusal's wording"),
    ("src/tools/beneath.rs", "if !file.metadata()?.is_file() { return Err(crate::storage::obstacle::refuse(io::Error::new(io::ErrorKind::PermissionDenied, format!(\"{} is not a regular file, so nothing was read. Replace it with a regular file.\", full.display())))); }", "fstat on a file or folder it opened"),
    ("src/tools/beneath.rs", "if !file.metadata()?.is_file() { return Err(crate::storage::atomic::not_a_regular_file(full)); }", "fstat on a file or folder it opened"),
    ("src/tools/canary/sample.rs", "let meta = file.metadata().ok()?;", "fstat on a file or folder it opened"),
    ("src/tools/convert.rs", "let metadata = staged_file.metadata().map_err(|error| format!(\"Convert: cannot inspect fresh output: {error}\"))?;", "fstat on a file or folder it opened"),
    ("src/tools/exec.rs", "if !file.metadata()?.is_file() { return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, \"The source is not a regular file. Nothing was read.\")); }", "fstat on a file or folder it opened"),
    ("src/tools/exec.rs", "let metadata = file.metadata().map_err(|why| why.to_string())?;", "fstat on a file or folder it opened"),
    ("src/tools/exec.rs", "if file.metadata().is_ok_and(|meta| meta.len() > file_cap) {", "fstat on a file or folder it opened"),
    ("src/tools/inspect.rs", "if one.metadata()?.len() != other.metadata()?.len() {", "fstat length comparison on both checked opened regular files"),
    ("src/tools/notebook.rs", "if file.metadata().map_err(|error| format!(\"Notebook: cannot inspect the executed notebook: {error}. The operator inspects the jupyter install. Do not retry.\"))?.nlink() > 1 {", "fstat on a file or folder it opened"),
    ("src/tools/report.rs", "let mode = directory.metadata().map_err(|why| format!(\"Report: could not examine {}: {why}. Check who owns it and whether this account may read it.\", path.display()))?.permissions().mode() & 0o700;", "fstat on a file or folder it opened"),
    ("src/tools/report.rs", "let held = file.metadata()?;", "fstat on a file or folder it opened"),
    ("src/tools/report.rs", "let current = named.metadata().map_err(&fault)?;", "fstat on a file or folder it opened"),
    ("src/tools/report.rs", "let held = self.directory.metadata().map_err(&fault)?;", "fstat on a file or folder it opened"),
    ("src/tools/report.rs", "match directory.open_held_entry(c\"metrics.jsonl\", libc::O_RDONLY, 0).and_then(|file| file.metadata()) {", "fstat on a file or folder it opened"),
    ("src/tools/report.rs", "file.set_permissions(std::fs::Permissions::from_mode(file.metadata().map_err(|err| format!(\"Report permissions could not be read: {err}\"))?.permissions().mode() & policy.mode_for(crate::storage::perms::Class::Data))).map_err(|err| format!(\"Report permissions could not be set: {err}\"))?;", "fstat on a file or folder it opened"),
    ("src/tools/report.rs", "let before = file.metadata().map(|meta| meta.len()).ok();", "fstat on a file or folder it opened"),
    ("src/tools/report.rs", "crate::storage::atomic::record_file_size(&path, file.metadata().map_err(|why| why.to_string())?.len().saturating_add(line.len() as u64), \"appended\").map_err(|why| why.to_string())?;", "fstat on a file or folder it opened"),
    ("src/update/apply.rs", "if !file.metadata().map_err(|why| format!(\"The updater could not inspect or preserve its installation file: {why}. The operator should repair the installation path and its ownership and permissions before retrying.\"))?.is_file() {", "fstat on a file or folder it opened"),
    ("src/update/apply.rs", "if !file.metadata().map_err(|why| format!(\"The update recovery record metadata could not be read: {why}. The operator should repair the record ownership and permissions before starting.\"))?.is_file() { return Err(\"The update recovery record is not an ordinary file; the release remains unconfirmed. The operator should restore a trusted release and move the invalid recovery record aside before starting.\".into()); }", "fstat on a file or folder it opened"),
    ("src/update/apply.rs", "let mode = original.metadata().map(|held| held.permissions().mode() & 0o777).unwrap_or(0o755) | 0o100;", "fstat on a file or folder it opened"),
    ("src/update/apply.rs", "let mode = original.metadata().map_err(|why| format!(\"The updater could not inspect or preserve its installation file: {why}. The operator should repair the installation path and its ownership and permissions before retrying.\"))?.permissions().mode();", "fstat on a file or folder it opened"),
    ("src/update/apply.rs", "let file_metadata = file.metadata().map_err(|why| format!(\"The held update file could not be inspected: {why}. The operator should inspect the installation file's permissions and retry.\"))?;", "fstat on a file or folder it opened"),
    ("src/update/apply.rs", "let metadata = file.metadata().map_err(|why| format!(\"The update file at {} could not be inspected: {why}. The operator should repair its permissions and retry.\", path.display()))?;", "fstat on a file or folder it opened"),
    ("src/update/apply.rs", "let after = file.metadata().map_err(|why| format!(\"The update file at {} could not be inspected after reading: {why}. The operator should repair its permissions and retry.\", path.display()))?;", "fstat on a file or folder it opened"),
    ("src/update/apply.rs", "let original = original_file.metadata().map_err(|why| format!(\"The installed binary could not be read: {why}. The operator should repair the installed binary path and its ownership and permissions, then retry.\"))?;", "fstat on a file or folder it opened"),
    ("src/update/apply.rs", "if !placement.metadata().map_err(|why| format!(\"The placement record metadata could not be read: {why}. Nothing was replaced. The operator should repair the record ownership and permissions and retry.\"))?.is_file() { return Err(\"The placement record is not an ordinary file. Nothing was replaced. The operator should restore a trusted release and move the invalid placement record aside before retrying.\".into()); }", "fstat on a file or folder it opened"),
];

const THROUGH_THE_FOLDER: &[(&str, &str, &str)] = &[
    ("src/backup/mod.rs", "if !backup_safe_name(&name) || !entry.file_type().map_err(|e| e.to_string())?.is_file() { strangers.push(name); continue; }", "an entry listed through the held folder's /proc descriptor path"),
    ("src/projects/repo.rs", "let kind = entry.file_type().map_err(|err| unread(&git.join(&name), err))?;", "an entry listed through the held folder's descriptor path"),
];

const METADATA_IN_HAND: &[(&str, &str, &str)] = &[
    ("src/sandbox/ssh_transport.rs", "path.is_absolute() && std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_socket() && metadata.uid() == uid)", "lstat preflight of the exact daemon-created relay under the private call material directory, not a directory walk; the broker independently restricts connects to that exact relay path"),
    ("src/sandbox/ssh_transport.rs", "|| offer.parent() != Some(material) || !key_offer.file_type().is_file() || key_offer.uid() != uid", "type and owner of Metadata already returned by symlink_metadata for the exact host-key offer under the private call material directory; no directory enumeration is involved"),
    ("src/daemon/carried.rs", "let fresh = file.metadata().ok().filter(std::fs::Metadata::is_file).and_then(|found| found.modified().ok()).and_then(|at| at.elapsed().ok()).is_some_and(|age| age < A_RESTART_IS_STALE_AFTER);", "fstat on a file or folder it opened"),
    ("src/tools/paths.rs", "Ok(found) if found.file_type().is_file() => {}", "the type of Metadata returned by one symlink_metadata of the work tree's .gitmodules before git reads it; not a walk"),
    ("src/projects/credentials.rs", "resolved: metadata .file_type()", "the type of Metadata returned by symlink_metadata for cache identity and link-target invalidation; the collector describes directory entries through its held folder"),
    ("src/sandbox/spawn.rs", "&& std::fs::symlink_metadata(&marker)?.file_type().is_symlink()", "lstat of the working marker while selecting a verified repository alias view; path metadata has the same semantics on every build"),
    ("src/tools/paths.rs", "Ok(metadata) if metadata.file_type().is_symlink() => match marker.canonicalize() {", "Metadata already returned by symlink_metadata; skip only a dangling Git marker link while refusing valid links"),
    ("src/session/live.rs", "Ok(held) => held.file_type().is_symlink(),", "a path lstat of each ancestor of the project folder; any error but NotFound counts as a link, so a step it cannot inspect fails closed"),
    ("src/agents/identity.rs", "Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {", "the type of a Metadata already in hand"),
    ("src/chronicle/export.rs", "Ok(meta) if !meta.file_type().is_file() => {", "the type of a Metadata already in hand"),
    ("src/chronicle/export.rs", "Ok(found) if found.file_type().is_file() => {", "the type of a Metadata already in hand"),
    ("src/chronicle/export.rs", "Ok(found) if found.file_type().is_dir() => {", "the type of a Metadata already in hand"),
    ("src/cli/backup_cmd.rs", "if meta.file_type().is_socket() {", "the type of a Metadata already in hand"),
    ("src/cli/backup_cmd.rs", "if meta.file_type().is_symlink() {", "the type of a Metadata already in hand"),
    ("src/cli/grants_cmd.rs", "let Ok(modified) = events.metadata().and_then(|m| m.modified()) else {", "a path stat, the same system call on every build"),
    ("src/context/load.rs", ".map(|file| dir.join(file)) .find(|at| std::fs::symlink_metadata(at).is_ok_and(|held| held.file_type().is_symlink()))", "a path stat, the same system call on every build"),
    ("src/context/load.rs", "let a_link = |at: &std::path::Path| std::fs::symlink_metadata(at).is_ok_and(|held| held.file_type().is_symlink());", "a path stat, the same system call on every build"),
    ("src/contribution/mod.rs", ".map_err(|err| format!(\"`{named}`: {err}\"))? .file_type();", "the type of the symlink_metadata two lines up"),
    ("src/daemon/device_record.rs", "if std::fs::symlink_metadata(&path).is_ok_and(|found| found.file_type().is_symlink()) {", "a path stat, the same system call on every build"),
    ("src/daemon/pidfile.rs", "let kind = meta.file_type();", "the type of a Metadata already in hand"),
    ("src/daemon/pidfile.rs", "if metadata.file_type().is_socket() {", "the type of a Metadata already in hand"),
    ("src/daemon/pidfile.rs", "if !metadata.is_file() || metadata.file_type().is_symlink() {", "the type of a Metadata already in hand"),
    ("src/daemon/settings.rs", "if std::fs::symlink_metadata(held).is_ok_and(|found| found.file_type().is_symlink()) {", "a path stat, the same system call on every build"),
    ("src/daemon/settings.rs", "let directory = crate::config::edit::open_relative(&folder, c\".resolute\", libc::O_RDONLY | libc::O_DIRECTORY, 0) .map_err(|err| project_io_refusal(&root.join(\".resolute\"), &err, std::fs::symlink_metadata(root.join(\".resolute\")).is_ok_and(|meta| meta.file_type().is_symlink())))?;", "a path stat, the same system call on every build"),
    ("src/daemon/socket.rs", "if !metadata.file_type().is_socket() {", "the type of a Metadata already in hand"),
    ("src/mcp/listen.rs", "Ok(found) if std::os::unix::fs::FileTypeExt::is_socket(&found.file_type()) => {", "the type of a Metadata already in hand"),
    ("src/mcp/stdio.rs", "if !metadata.file_type().is_dir() {", "the type of a Metadata already in hand"),
    ("src/memory/project.rs", "Ok(meta) if !meta.is_dir() || meta.file_type().is_symlink() => {", "the type of a Metadata already in hand"),
    ("src/memory/project.rs", "if !meta.is_dir() || meta.file_type().is_symlink() {", "the type of a Metadata already in hand"),
    ("src/memory/project.rs", "if std::fs::symlink_metadata(&parent) .is_ok_and(|meta| !meta.is_dir() || meta.file_type().is_symlink())", "a path stat, the same system call on every build"),
    ("src/projects/identity.rs", "Ok(found) if found.file_type().is_symlink() => return Err(format!(\"{} is a symbolic link, and a project moves only to a real folder. {nothing} The operator gives the folder the link points at.\", new.display())),", "the type of a Metadata already in hand"),
    ("src/projects/mod.rs", "Ok(found) if found.file_type().is_symlink() => Err(crate::storage::obstacle::refuse(format!(", "the type of a Metadata already in hand"),
    ("src/projects/mod.rs", "publication = Some(PendingProject { stage: stage.clone(), permissions: root.metadata().ok().map(|m| m.permissions()), target: root, _guard: guard });", "a path stat, the same system call on every build"),
    ("src/projects/repo.rs", "Ok(found) if found.file_type().is_dir() => Ok(()),", "the type of a Metadata already in hand"),
    ("src/projects/repo.rs", "} else if found.file_type().is_symlink() {", "the type of a Metadata already in hand"),
    ("src/sandbox/classifier.rs", "Ok(metadata) => return metadata.file_type().is_symlink() || !metadata.is_dir(),", "the type of a Metadata already in hand"),
    ("src/sandbox/protected.rs", "Ok(metadata) if std::os::unix::fs::FileTypeExt::is_socket(&metadata.file_type()) => Some(a_socket(path, &source)),", "the type of a Metadata already in hand"),
    ("src/sandbox/recovery.rs", "if !metadata.is_dir() || metadata.file_type().is_symlink() { return Err(io::Error::other(\"the tool cgroup is not a directory. The operator should run `resolute doctor` and repair the delegated cgroup directory before retrying.\")); }", "the type of a Metadata already in hand"),
    ("src/sandbox/recovery.rs", "if !metadata.is_dir() || metadata.file_type().is_symlink() { return Err(io::Error::other(\"Tool recovery refused: tool-lifetimes is not a directory owned here. The operator should restore the tool-lifetimes directory under the configured data home with ownership and permissions for the daemon account.\")); }", "the type of a Metadata already in hand"),
    ("src/sandbox/recovery.rs", "std::fs::symlink_metadata(&group.path).is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink() && metadata.dev() == group.device && metadata.ino() == group.inode)", "a path stat, the same system call on every build"),
    ("src/sandbox/spawn.rs", "if metadata.file_type().is_symlink() { return Err(changed()); }", "the type of a Metadata already in hand"),
    ("src/storage/archive.rs", "if std::os::unix::fs::FileTypeExt::is_socket(&meta.file_type()) {", "the type of a Metadata already in hand"),
    ("src/storage/archive.rs", "if meta.file_type().is_symlink() && std::fs::metadata(&source).is_ok_and(|target| target.is_dir()) {", "a path stat, the same system call on every build"),
    ("src/storage/archive.rs", "let kind = if meta.file_type().is_symlink() { \"a symbolic link\" } else { \"neither a regular file nor a directory\" };", "the type of a Metadata already in hand"),
    ("src/storage/archive.rs", "Ok(meta) if meta.file_type().is_symlink() || (!meta.is_dir() && (walked != target || is_dir)) || (walked == target && !is_dir && !meta.is_file()) => {", "the type of a Metadata already in hand"),
    ("src/storage/atomic.rs", "let kind = metadata.file_type();", "the type of a Metadata already in hand"),
    ("src/storage/atomic.rs", "Ok(metadata) if metadata.file_type().is_symlink() => Err(linked_configuration_error(path)),", "the type of a Metadata already in hand"),
    ("src/storage/confine.rs", "Ok(meta) if meta.file_type().is_symlink() => return Err(Refusal::Symlink),", "the type of a Metadata already in hand"),
    ("src/storage/notes.rs", "if meta.file_type().is_symlink() || !meta.is_dir() || named_with_a_dot(&path) {", "the type of a Metadata already in hand"),
    ("src/storage/notes.rs", "if meta.file_type().is_symlink() || named_with_a_dot(&path) {", "the type of a Metadata already in hand"),
    ("src/storage/scratch.rs", "is_symlink: meta.file_type().is_symlink(),", "the type of a Metadata already in hand"),
    ("src/storage/tree.rs", "if metadata.dev() != opened.dev() || metadata.ino() != opened.ino() || metadata.file_type() != opened.file_type() {", "the type of a Metadata already in hand"),
    ("src/tools/paths.rs", "if std::fs::symlink_metadata(&out).is_ok_and(|meta| meta.file_type().is_symlink()) {", "a path stat, the same system call on every build"),
    ("src/tools/scan.rs", "if metadata.file_type().is_symlink() {", "the type of a Metadata already in hand"),
    ("src/tools/snapshot.rs", "Ok(meta) if meta.file_type().is_symlink() => {", "the type of a Metadata already in hand"),
    ("src/update/apply.rs", "if std::fs::symlink_metadata(path).is_ok_and(|found| found.file_type().is_file()) {", "a path stat, the same system call on every build"),
    ("src/update/service.rs", "Ok(found) if found.is_file() && !found.file_type().is_symlink() => {}", "the type of a Metadata already in hand"),
];

const NOT_GUARDING: &[(&str, &str, &str)] = &[
    ("src/cli/audit_cmd.rs", "let kind = entry.file_type().map_err(|_| format!(\"{} could not be inspected\", path.display()))?;", "lists memory notes for an audit report; an entry it cannot type fails the audit with its path"),
    ("src/cli/cabinet_cmd.rs", "let meta = match entry.metadata() {", "sizes cached files for a report"),
    ("src/cli/catalog_cmd.rs", "match entry.file_type()?.is_dir() {", "clears the skills index folder under its lock and removes by path; a link is removed as a file, never followed"),
    ("src/cli/package_cmd.rs", "if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {", "lists the publisher's own folder to declare its files; the signature then covers the bytes that were read"),
    ("src/cli/sessions_cmd.rs", "if item.file_type()?.is_dir() {", "session identifiers and size totals for display"),
    ("src/cli/sessions_cmd.rs", "let Ok(meta) = entry.metadata() else { continue };", "session identifiers and size totals for display"),
    ("src/cli/team_cmd.rs", "match item.file_type() {", "byte counts for a report; an unreadable entry is counted as unread"),
    ("src/cli/team_cmd.rs", "Ok(kind) if kind.is_file() => match item.metadata() {", "byte counts for a report; an unreadable entry is counted as unread"),
    ("src/cli/usage_cmd.rs", "let modified = e.metadata().ok()?.modified().ok()?;", "orders by modification time for display"),
    ("src/context/cabinet.rs", "let meta = item.metadata()?;", "sizes and link counts for the cabinet's report; an entry it cannot describe fails the listing"),
    ("src/context/review.rs", "if !dir.file_type().map_err(|err| could_not_read(&dir.path(), err))?.is_dir() {", "review of cached holdings; a type it cannot read fails the review with its path"),
    ("src/context/review.rs", "if !entry.file_type().map_err(|err| could_not_read(&entry.path(), err))?.is_file() {", "review of cached holdings; a type it cannot read fails the review with its path"),
    ("src/memory/tool.rs", "match entry.file_type() {", "recovery of unindexed notes; it skips what is not a file and warns on an error"),
    ("src/projects/mod.rs", "if !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_hexdigit()) && entry.file_type().is_ok_and(|kind| kind.is_dir()) {", "removes a stale creation stage this process names, under the creation lock"),
    ("src/skills/install.rs", "entries.flatten().all(|entry| entry.file_name().to_string_lossy().ends_with(crate::storage::lock::LOCK_SUFFIX) && entry.file_type().is_ok_and(|kind| kind.is_file()))", "fails closed: an entry it cannot type keeps the folder"),
    ("src/storage/listing.rs", "pub(crate) fn entry_type(entry: &std::fs::DirEntry) -> std::io::Result<std::fs::FileType> {", "entry_type's own body, kept for the fault hook of listings that guard nothing"),
    ("src/storage/listing.rs", "entry.file_type()", "entry_type's own body, kept for the fault hook of listings that guard nothing"),
    ("src/storage/mod.rs", "if !name.to_str().is_some_and(left_by_an_ended_removal) || !listing::entry_type(&entry).is_ok_and(|kind| kind.is_dir()) {", "finishes the remover's own aside folders and removes by path"),
    ("src/storage/perms.rs", "match entry.file_type() {", "lists data files whose permissions are tightened; the change is by path on every build"),
    ("src/storage/scratch.rs", "if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {", "fails closed: an entry it cannot type is not entered and the age check decides"),
    ("src/tools/canary/sample.rs", "let Ok(meta) = entry.metadata() else {", "a sampling walk"),
    ("src/tools/inspect.rs", "totals.size += unlisted.metadata().map(|m| m.len()).unwrap_or(0);", "tree sizes for display; link decisions go through tools::paths"),
    ("src/tools/inspect.rs", "let size = entry.metadata().map(|m| m.len()).unwrap_or(0);", "tree sizes for display; link decisions go through tools::paths"),
    ("src/tools/paths.rs", "!self.first_time(&entry.path()) && entry.file_type().is_ok_and(|kind| kind.is_symlink())", "Inspect and exec link decisions: each is followed by canonicalize(entry.path()) and a re-entry by path, which are path-based on every build"),
    ("src/tools/paths.rs", "entries.sort_by_key(|entry| (entry.file_type().is_ok_and(|kind| kind.is_symlink()), entry.file_name()));", "Inspect and exec link decisions: each is followed by canonicalize(entry.path()) and a re-entry by path, which are path-based on every build"),
    ("src/install/tools.rs", "let metadata = file.metadata()?;", "the empty npm configuration it just created or opened, described through that descriptor (fstat), then matched to the named path's lstat by device and inode"),
    ("src/tools/paths.rs", "entry.file_type().is_ok_and(|kind| kind.is_symlink())", "Inspect and exec link decisions: each is followed by canonicalize(entry.path()) and a re-entry by path, which are path-based on every build"),
];

fn described_by_path(source: &str) -> Vec<String> {
    let stripped = source::strip_test_blocks(source);
    let lines: Vec<&str> = stripped.lines().map(str::trim).collect();
    lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.contains(".metadata()") || line.contains(".file_type()") || line.contains("entry_type("))
        .map(|(at, line)| match line.starts_with('.') && at > 0 {
            true => format!("{} {line}", lines[at - 1]),
            false => line.to_string(),
        })
        .collect()
}

fn sources_under(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<(String, String)>) {
    let mut listed: Vec<_> = std::fs::read_dir(dir).unwrap_or_else(|why| panic!("{}: {why}", dir.display())).map(|entry| entry.unwrap_or_else(|why| panic!("{}: {why}", dir.display())).path()).collect();
    listed.sort();
    for path in listed {
        if path.is_dir() {
            sources_under(&path, root, out);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let named = path.strip_prefix(root).unwrap_or(&path).display().to_string();
            out.push((named, std::fs::read_to_string(&path).unwrap_or_else(|why| panic!("{}: {why}", path.display()))));
        }
    }
}

#[test]
fn every_walk_describes_its_entries_through_the_open_folder_or_says_why_not() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sources = Vec::new();
    sources_under(&root.join("src"), root, &mut sources);
    let named = || OPEN_FILES.iter().chain(THROUGH_THE_FOLDER).chain(METADATA_IN_HAND).chain(NOT_GUARDING);
    let mut unnamed = Vec::new();
    let mut found = Vec::new();
    for (file, source) in &sources {
        for line in described_by_path(source) {
            match named().any(|(at, said, _)| at == file && *said == line) {
                true => found.push((file.clone(), line)),
                false => unnamed.push(format!("{file}: {line}")),
            }
        }
    }
    let stale: Vec<_> = named().filter(|(at, said, _)| !found.iter().any(|(file, line)| file == at && line == said)).map(|(at, said, _)| format!("{at}: {said}")).collect();
    assert!(sources.len() > 100 && found.len() > 100, "the control failed: the census read {} source files and named {} lines, so it is not reading the crate", sources.len(), found.len());
    assert!(unnamed.is_empty(), "a line in src/ describes a directory entry by its path; a DirEntry::metadata, and a DirEntry::file_type whose listing gave no type, lstat() the whole path from the root again on musl (past PATH_MAX it fails, and a parent swapped for a link is followed). Whoever wrote the line lists the folder with storage::listing::HeldFolder::opened_and_listed, describes the entry with described or kind_of_entry and descends with opened_inside; or, if it is an fstat on a file it opened, an entry listed through a descriptor path, a Metadata already in hand, or a walk that guards nothing, names the line in this gate's table with why:\n  {}", unnamed.join("\n  "));
    assert!(stale.is_empty(), "a named line is no longer in its file, so this list says more than the code does; whoever changed the line names it again or drops it:\n  {}", stale.join("\n  "));
}

#[test]
fn control_an_entry_typed_by_its_path_is_found() {
    let planted = "fn walk() {\n    for entry in std::fs::read_dir(dir)? {\n        let kind = entry?.file_type()?;\n        let other = crate::storage::listing::entry_type(&entry)?;\n    }\n}\n";
    assert_eq!(described_by_path(planted), vec!["let kind = entry?.file_type()?;".to_string(), "let other = crate::storage::listing::entry_type(&entry)?;".to_string()], "the line finder missed a planted DirEntry::file_type, so the census reads no entry types");
}

#[test]
fn control_an_entry_described_by_its_path_is_found() {
    let planted = "fn walk() {\n    for entry in std::fs::read_dir(dir)? {\n        let meta = entry?.metadata()?;\n        let name = entry.file_name();\n    }\n}\n";
    assert_eq!(described_by_path(planted), vec!["let meta = entry?.metadata()?;".to_string()], "the line finder missed a planted DirEntry::metadata, so the census reads nothing");
}
