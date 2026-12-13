#[path = "common/source.rs"]
mod source;

use std::path::{Path, PathBuf};
use std::collections::BTreeSet;

use resolute::tools::{Declared, ToolClass};
use serde_json::json;

struct Listed {
    file: &'static str,
    fragment: &'static str,
    class: &'static str,
    reason: &'static str,
}

const DIRECT: &[Listed] = &[
    Listed { file: "tools/report.rs", fragment: "libc::openat(project.as_raw_fd(),", class: "b", reason: "Report opens only its fixed data directory relative to the held project descriptor, with O_DIRECTORY and O_NOFOLLOW before descriptor permission changes" },
    Listed { file: "tools/report.rs", fragment: "libc::openat(self.directory.as_raw_fd(),", class: "b", reason: "Report opens fixed history and companion names relative to its held data directory, refusing links and non-regular files before reads, appends or locking" },
    Listed { file: "tools/mod.rs", fragment: "beneath::stage(root, target, kind)", class: "b", reason: "private staging is created with mkdirat and opened O_NOFOLLOW below a held project directory" },
    Listed { file: "tools/mod.rs", fragment: "beneath::publish_held(&self.1, leaf, root, target)", class: "b", reason: "publication holds both directories and uses renameat" },
    Listed { file: "tools/beneath.rs", fragment: "libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700)", class: "b", reason: "private staging creation is relative to the no-follow parent descriptor" },
    Listed { file: "tools/beneath.rs", fragment: "libc::openat(", class: "b", reason: "a held parent anchors this no-follow directory, entry or regular-file opener" },
    Listed { file: "tools/beneath.rs", fragment: "libc::openat(", class: "b", reason: "a held parent anchors this no-follow directory, entry or regular-file opener" },
    Listed { file: "tools/beneath.rs", fragment: "libc::openat(", class: "b", reason: "a held parent anchors this no-follow directory, entry or regular-file opener" },
    Listed { file: "tools/beneath.rs", fragment: "libc::openat(", class: "b", reason: "a held parent anchors this no-follow directory, entry or regular-file opener" },
    Listed { file: "tools/beneath.rs", fragment: "libc::openat(", class: "b", reason: "a held parent anchors this no-follow directory, entry or regular-file opener" },
    Listed { file: "tools/beneath.rs", fragment: "libc::openat(", class: "b", reason: "a held parent anchors this no-follow directory, entry or regular-file opener" },
    Listed { file: "tools/beneath.rs", fragment: "libc::openat(", class: "b", reason: "a held parent anchors this no-follow directory, entry or regular-file opener" },
    Listed { file: "tools/beneath.rs", fragment: "libc::openat(", class: "b", reason: "beneath::create_new_in makes a new attachment beneath a held folder with O_CREAT|O_EXCL|O_NOFOLLOW, so nothing already at the name is opened or followed" },
    Listed { file: "tools/report.rs", fragment: "std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC).open(project_root)", class: "b", reason: "Report pins the selected project directory before descriptor-relative mkdirat and no-follow openat of its data directory" },
    Listed { file: "tools/report.rs", fragment: "libc::mkdirat(project.as_raw_fd(),", class: "b", reason: "Report creates only the fixed data directory beneath its held project descriptor" },
    Listed { file: "tools/report.rs", fragment: "directory.set_permissions(", class: "b", reason: "Report tightens the directory descriptor opened with O_NOFOLLOW and O_DIRECTORY, using fchmod without reopening its path" },
    Listed { file: "tools/snapshot.rs", fragment: "std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(root)", class: "internal", reason: "snapshot capture and restore pin their root with a read-only directory descriptor before confined reads and writes" },
    Listed { file: "tools/pending.rs", fragment: "std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(layout.root())?;", class: "internal", reason: "pending answers pin the private data root with a read-only directory descriptor before descriptor-relative confined reads" },
    Listed { file: "tools/exec.rs", fragment: "std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(full)?;", class: "internal", reason: "file reads hold a read-only O_NOFOLLOW and O_NONBLOCK descriptor, refuse pipe waits, and verify its resolved destination before reading" },
    Listed { file: "tools/convert.rs", fragment: "let staged_file = std::fs::OpenOptions::new().read(true)", class: "internal", reason: "fresh staged output is opened read-only with O_NOFOLLOW and O_NONBLOCK before regular-file and link-count checks" },
    Listed { file: "tools/mod.rs", fragment: "std::fs::remove_dir_all(beneath::descriptor_path(&self.3).join(name))", class: "b", reason: "staging cleanup stays relative to its held parent and never re-opens a project path" },
    Listed { file: "tools/notebook.rs", fragment: "super::beneath::write(root, path, bytes)", class: "b", reason: "selected cells are written beneath the descriptor-held staging directory without following links" },
    Listed { file: "tools/notebook.rs", fragment: "super::beneath::write(cwd, path, &rendered)", class: "b", reason: "the selected-cell result replaces the notebook through descriptor-relative openat" },
    Listed { file: "tools/convert.rs", fragment: "super::beneath::make_parents(cwd, &target_path)", class: "b", reason: "destination ancestors are walked through descriptor-relative openat and O_NOFOLLOW" },
    Listed { file: "tools/convert.rs", fragment: "staged_file.set_permissions(", class: "internal", reason: "a descriptor opened with O_NOFOLLOW is checked as a regular single-link output before retaining destination permissions" },
    Listed { file: "tools/convert.rs", fragment: "staging.publish(staged_path.file_name().unwrap(), cwd, &target_path)", class: "b", reason: "fresh output is renamed from its held staging descriptor to a no-follow destination directory" },
    Listed { file: "tools/convert.rs", fragment: "super::beneath::rename_into(target.parent().unwrap_or(cwd), &produced, target)", class: "b", reason: "beneath::rename_into holds both parent directories by descriptor and renames with renameat" },
    Listed { file: "tools/convert.rs", fragment: "crate::tools::beneath::write(root, target, written.as_bytes())", class: "b", reason: "built-in conversion writes through descriptor-relative openat" },
    Listed { file: "tools/exec.rs", fragment: "super::beneath::write(cwd, &full, content.as_bytes())", class: "b", reason: "Write uses descriptor-relative openat" },
    Listed { file: "tools/exec.rs", fragment: "super::beneath::write(cwd, &full, updated.as_bytes())", class: "b", reason: "Edit, an exact or a whitespace-tolerant match, writes through descriptor-relative openat" },
    Listed { file: "tools/patch.rs", fragment: "super::beneath::write(cwd, &full, updated.as_bytes())", class: "b", reason: "Patch uses descriptor-relative openat" },
    Listed { file: "tools/notebook.rs", fragment: "super::beneath::write(cwd, path, rendered.as_bytes())", class: "b", reason: "Notebook persistence uses descriptor-relative openat" },
    Listed { file: "tools/snapshot.rs", fragment: "super::beneath::write(&held_root, &held_root.join(&rel), &captured)", class: "b", reason: "Snapshot restore uses descriptor-relative openat beneath the root descriptor held through validation and writing" },
    Listed { file: "tools/beneath.rs", fragment: "file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(", class: "b", reason: "beneath::write gives the file it made with openat O_EXCL and O_NOFOLLOW the permission bits of the one it replaces, on the descriptor it holds" },
    Listed { file: "tools/beneath.rs", fragment: "libc::mkdirat(dir.as_raw_fd(), step.as_ptr(), mode)", class: "b", reason: "beneath makes each missing component relative to the descriptor of the one before it, with the mode its caller names (0777 for tool writes, 0700 for the daemon's attachment folders)" },
    Listed { file: "tools/beneath.rs", fragment: "libc::renameat(dir.as_raw_fd(), from.as_ptr(), dir.as_raw_fd(), to.as_ptr())", class: "b", reason: "beneath moves its staged file into place within one directory descriptor it holds" },
    Listed { file: "tools/beneath.rs", fragment: "libc::renameat(", class: "b", reason: "beneath::rename_into renames between two parent descriptors reached without following a link" },
    Listed { file: "tools/beneath.rs", fragment: "libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0)", class: "b", reason: "beneath removes its own staged file relative to the directory descriptor it holds" },
    Listed { file: "tools/beneath.rs", fragment: "libc::unlinkat(folder.as_raw_fd(), leaf.as_ptr(), 0)", class: "b", reason: "beneath::remove_from removes the attachment the daemon itself just created with O_EXCL, relative to the folder descriptor it holds, when writing its bytes failed" },
    Listed { file: "tools/canary/state.rs", fragment: "create_owner_only_folders(parent)", class: "internal", reason: "canary paths use generated identifiers under the private data root" },
    Listed { file: "tools/canary/state.rs", fragment: "create_owner_only_folders(parent)", class: "internal", reason: "canary report paths use generated identifiers under the private data root" },
    Listed { file: "tools/canary/state.rs", fragment: "std::fs::DirBuilder::new().recursive(true), 0o700).create(path)", class: "internal", reason: "canary folders are made owner-only whatever the umask, and every caller passes the canaries folder or a generated-identifier folder under the private data root" },
    Listed { file: "tools/canary/state.rs", fragment: "atomic::write_replace(&path, &body", class: "internal", reason: "canary state uses a generated identifier under the private data root" },
    Listed { file: "tools/canary/state.rs", fragment: "atomic::write_replace(&path, body.as_bytes()", class: "internal", reason: "canary reports use a generated identifier under the private data root" },
    Listed { file: "tools/canary/state.rs", fragment: "atomic::write_replace(&path, b\"\"", class: "internal", reason: "canary report clearing uses a generated identifier under the private data root" },
    Listed { file: "tools/canary/state.rs", fragment: "std::fs::remove_dir_all(&path)", class: "internal", reason: "canary removal uses a generated identifier under the private data root" },
    Listed { file: "tools/canary/state.rs", fragment: "create_owner_only_folders(&layout.canaries())", class: "internal", reason: "the creation lock lives in the private canaries folder under the data root" },
    Listed { file: "tools/report.rs", fragment: "file.set_permissions(", class: "b", reason: "Report tightens the regular history descriptor opened with openat O_NOFOLLOW beneath the held data directory" },
    Listed { file: "tools/report.rs", fragment: "crate::storage::atomic::write_replace(", class: "b", reason: "Report replaces its scoreboard through the proc fd path of the data directory held for the complete call; temporary creation and rename stay in that directory" },
    Listed { file: "tools/snapshot.rs", fragment: "std::fs::create_dir_all(parent)", class: "internal", reason: "snapshot index storage is fixed under the session data root" },
    Listed { file: "tools/snapshot.rs", fragment: "crate::storage::atomic::write_replace(", class: "internal", reason: "snapshot index storage is fixed under the session data root" },
    Listed { file: "tools/todo.rs", fragment: "std::fs::create_dir_all(parent)", class: "internal", reason: "Todo storage is fixed under the session data root" },
    Listed { file: "tools/todo.rs", fragment: "crate::storage::atomic::write_replace(path", class: "internal", reason: "Todo storage is fixed under the session data root" },
    Listed { file: "tools/pending.rs", fragment: "std::fs::create_dir_all(path.parent().unwrap())", class: "internal", reason: "a pending call's answer is kept under the session's own pending_tools directory, named by a generated id" },
    Listed { file: "tools/pending.rs", fragment: "crate::storage::atomic::write_replace(path, &bytes,", class: "internal", reason: "a pending call's answer is written to its generated record under the session data root, after a disk reserve lease" },
    Listed { file: "tools/pending.rs", fragment: "crate::storage::atomic::write_replace(&path,", class: "internal", reason: "a kept answer's record is rewritten without its events once the session log holds them, under the session data root" },
    Listed { file: "tools/pending.rs", fragment: "std::fs::remove_file(result_path.as_path())", class: "internal", reason: "an answer written just as its notice fell due removes its own generated record" },
    Listed { file: "tools/pending.rs", fragment: "std::fs::remove_file(&result_path)", class: "internal", reason: "an answer received in time removes its own generated record" },
    Listed { file: "tools/pending.rs", fragment: "std::fs::create_dir_all(result_path.parent().unwrap())", class: "internal", reason: "the running record of a backgrounded call is written to its generated path under the session data root" },
    Listed { file: "tools/orchestrate.rs", fragment: "crate::storage::atomic::write_replace(&record,", class: "internal", reason: "the ids of the containers a daemon stop stopped are kept under the session's own data directory, at a fixed name" },
    Listed { file: "tools/orchestrate.rs", fragment: "std::fs::remove_file(&record)", class: "internal", reason: "a resume removes the fixed-name record of the containers it starts again" },
    Listed { file: "memory/tool.rs", fragment: "let source = std::fs::OpenOptions::new().read(true)", class: "internal", reason: "memory notes are opened read-only with O_NOFOLLOW and O_NONBLOCK through a held directory descriptor, then checked as regular UTF-8 files within the byte bound" },
    Listed { file: "memory/tool.rs", fragment: "std::fs::create_dir_all(dir)", class: "internal", reason: "memory partitions are access-checked roots, not agent-selected filesystem paths" },
    Listed { file: "memory/tool.rs", fragment: "crate::storage::atomic::write_replace(", class: "internal", reason: "the memory index has a fixed name inside an access-checked partition" },
    Listed { file: "memory/tool.rs", fragment: "let (rendered, kept) = crate::storage::atomic::update(", class: "internal", reason: "a memory topic is a validated single segment inside an access-checked partition, updated under its lock" },
    Listed { file: "tools/message.rs", fragment: "crate::storage::atomic::append_line(&layout.session(session_id).join(SENT_RECORDS)", class: "internal", reason: "the sent-message record has a fixed name inside the session's own data folder" },
    Listed { file: "tools/notebook.rs", fragment: "write_staged_notebook(&staging.0, &staged_path", class: "b", reason: "the staged copy is written relative to the work-directory descriptor, without following links" },
    Listed { file: "memory/tool.rs", fragment: "std::fs::remove_file(&path)", class: "internal", reason: "memory topics are validated single segments inside an access-checked partition" },
    Listed { file: "tools/todo.rs", fragment: "crate::storage::lock::exclusive(&path)", class: "internal", reason: "the lock companion of the fixed todo.json under the session's own data directory, which the agent's tools cannot write" },
    Listed { file: "tools/snapshot.rs", fragment: "crate::storage::lock::exclusive(&at)", class: "internal", reason: "the lock companion of the snapshot index, a fixed name under the session's own data directory" },
    Listed { file: "tools/canary/state.rs", fragment: "crate::storage::lock::exclusive(&layout.canaries().join(\".creating\"))", class: "internal", reason: "the creation lock is a fixed name in the private canaries folder under the data root" },
    Listed { file: "tools/canary/state.rs", fragment: "crate::storage::lock::exclusive(&path)", class: "internal", reason: "a canary's state lock is .<id>-state in the private canaries folder, named by its generated identifier" },
    Listed { file: "tools/canary/state.rs", fragment: "crate::storage::lock::exclusive(&path)", class: "internal", reason: "appending a canary report locks that canary's reports file, a generated name under the data root" },
    Listed { file: "tools/canary/state.rs", fragment: "crate::storage::lock::exclusive(&path)", class: "internal", reason: "clearing a canary's reports locks the same generated reports file under the data root" },
    Listed { file: "memory/tool.rs", fragment: "crate::storage::lock::exclusive(&dir.join(crate::memory::INDEX_FILE))", class: "internal", reason: "the memory index lock sits in an access-checked partition under Resolute's own data directory" },
    Listed { file: "memory/tool.rs", fragment: "crate::storage::perms::tighten_directory(at)", class: "internal", reason: "each folder of the project memory path under Resolute's own data directory is tightened to the owner as it is prepared" },
    Listed { file: "tools/beneath.rs", fragment: "libc::renameat(", class: "b", reason: "private output publication renames from the held staging descriptor into its held destination" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "std::fs::DirBuilder::new().recursive(true), 0o700).create(dir)", class: "internal", reason: "the Git automation registry makes its private state folder owner-only under Resolute's data root before it records any baseline" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "crate::storage::perms::tighten_directory(dir)", class: "internal", reason: "the Git automation registry makes its private state folder owner-only before it records any baseline" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "crate::storage::atomic::write_replace(&self.file_for(", class: "internal", reason: "the Git automation registry keeps its baselines in Resolute's own private state folder, never in a project; each baseline is replaced whole with the private class" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "self.persist(&baseline)?", class: "internal", reason: "the Git automation registry keeps its baselines in Resolute's own private state folder, never in a project; a recovered baseline is saved back through the same private replace" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "let _ = self.persist(baseline)", class: "internal", reason: "the Git automation registry keeps its baselines in Resolute's own private state folder, never in a project; a held repository's baseline is saved through the same private replace" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "let _ = self.persist(baseline)", class: "internal", reason: "when an approved call replaces a bound entry, the registry records the break in the same private baseline under Resolute's own state folder, never in a project" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "if let Err(error) = self.persist(baseline)", class: "internal", reason: "the Git automation registry keeps its baselines in Resolute's own private state folder, never in a project; a lease's start is saved through the same private replace" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "if let Err(error) = self.persist(baseline)", class: "internal", reason: "the Git automation registry keeps its baselines in Resolute's own private state folder, never in a project; a lease's release is saved through the same private replace" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "libc::openat(git.as_raw_fd(), lock.as_ptr(),", class: "b", reason: "putting HEAD back on its branch writes only HEAD.lock beneath the held .git descriptor, created exclusive and no-follow" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "libc::renameat(git.as_raw_fd(), lock.as_ptr(), git.as_raw_fd(), head.as_ptr())", class: "b", reason: "putting HEAD back on its branch renames HEAD.lock over HEAD within the same held .git descriptor, as git itself does" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "libc::unlinkat(git.as_raw_fd(), lock.as_ptr(), 0)", class: "b", reason: "a HEAD.lock that could not be completed is removed beneath the same held .git descriptor" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "libc::openat(root.as_raw_fd(), name.as_ptr(), libc::O_PATH", class: "internal", reason: "the registry opens a folder it inspects as an O_PATH, O_DIRECTORY descriptor, which writes nothing" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "libc::chmod(held.as_ptr(), mode | 0o700)", class: "b", reason: "moving a planted entry aside lends the owner write on one held folder for the move, through its descriptor's /proc path" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "libc::chmod(held.as_ptr(), mode)", class: "b", reason: "the folder's own mode is put back right after the move, through the same descriptor path" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "libc::mkdirat(git.as_raw_fd(), finding_name.as_ptr(), 0o700)", class: "b", reason: "the quarantine folder for moved-aside entries is made owner-only beneath the held .git descriptor" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "if let Some(record) = self.record.take() { let _ = std::fs::remove_file(record); }", class: "internal", reason: "a call's new-repository census lives in the Git automation registry's own private state folder, never in a project; the watch removes its own record when the call's judgment is done" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "crate::storage::atomic::write_replace(&record, &serde_json::to_vec(&kept)", class: "internal", reason: "a call's new-repository census is kept in the Git automation registry's own private state folder, never in a project, replaced whole with the private class so recover() can judge it after a restart" },
    Listed { file: "tools/paths/git_registry.rs", fragment: "let _judged_once = std::fs::remove_file(record);", class: "internal", reason: "at daemon start recover() removes a call's new-repository census from the Git automation registry's own private state folder once it has judged it" },
];

const KNOWN_ESCAPES: &[(&str, &str)] = &[];

const ESCAPES_OWE: &str = "A tool writer classified as an escape must be fixed with descriptor-relative confinement before it can be accepted as class b";

const INDIRECT: &[Listed] = &[
    Listed { file: "tools/exec.rs", fragment: "crate::sandbox::run::confined(\"bash\"", class: "a", reason: "foreground Bash runs under the permission system's confinement" },
    Listed { file: "tools/process.rs", fragment: "crate::sandbox::run::spawn_long_lived", class: "a", reason: "background Bash runs under the permission system's confinement" },
    Listed { file: "tools/inspect.rs", fragment: "crate::sandbox::run::bounded_in_its_own_tree(command", class: "a", reason: "Git runs under the permission system's confinement" },
    Listed { file: "tools/notebook.rs", fragment: "crate::sandbox::run::bounded_in_its_own_tree(command", class: "a", reason: "notebook cells run under the permission system's confinement" },
    Listed { file: "tools/convert.rs", fragment: "crate::sandbox::run::bounded_in_its_own_tree(", class: "a", reason: "external converters run under the permission system's confinement" },
    Listed { file: "tools/orchestrate.rs", fragment: "run::proxied(program, &args, cwd, timeout)", class: "a", reason: "container runtime requests, a docker build included, go through the permission-controlled proxy" },
    Listed { file: "tools/scan.rs", fragment: "crate::sandbox::run::bounded_in_its_own_tree(command", class: "a", reason: "external analyzers run under the permission system's confinement" },
];

const HOUSE_WRITERS: &[&str] = &[
    "open_regular_for_append",
    "open_regular_for_write",
    "copy_regular",
    "write_regular",
    "copy_regular_replacing",
    "append_record_line",
    "append_line",
    "append_lines",
    "cut_a_torn_tail",
    "write_replace_with_mode_filled",
    "write_replace",
    "write_replace_filled",
    "update",
    "write_new",
    "write_temp_from",
    "create_owner_only_folders",
];

const HOUSE_WRITERS_ONLY_BY_PATH: &[&str] = &["update"];

const QUALIFIED_HOUSE_WRITERS: &[&str] = &[
    "archive::restore_surveyed",
    "archive::restore",
    "archive::unpack",
    "archive::write_dir_checked",
    "drafts::sweep",
    "lock::exclusive",
    "lock::exclusive_within",
    "logrotate::compress_aged",
    "logrotate::delete_expired",
    "logrotate::open_auxiliary",
    "logrotate::rotate",
    "logrotate::rotate_if_oversized",
    "logrotate::sweep",
    "perms::create_with_mode",
    "perms::enforce",
    "perms::prepare_database",
    "perms::sweep",
    "perms::tighten_directory",
    "scratch::root",
    "storage::finish_earlier_removals",
    "stores::initialization_lock",
    "storage::remove_whole",
    "tree::copy_tree",
    "tree::copy_tree_keeping",
    "tree::ensure",
    "tree::publish_tree_keeping",
    "tree::stage_plugin_tree",
    "tree::tighten_dir",
];

fn calls_by_path(line: &str, qualified: &str) -> bool {
    let called = format!("{qualified}(");
    line.match_indices(&called).any(|(at, _)| {
        let before = &line[..at];
        !before.ends_with("fn ") && !before.chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn calls(line: &str, name: &str) -> bool {
    let called = format!("{name}(");
    line.match_indices(&called).any(|(at, _)| {
        let before = &line[..at];
        let qualified = before.ends_with("atomic::");
        !before.ends_with("fn ")
            && !before.chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
            && (qualified || !HOUSE_WRITERS_ONLY_BY_PATH.contains(&name))
    })
}

fn is_writer(line: &str) -> bool {
    HOUSE_WRITERS.iter().any(|name| calls(line, name)) || QUALIFIED_HOUSE_WRITERS.iter().any(|qualified| calls_by_path(line, qualified)) || [
        "std::fs::write(",
        "write_staged_notebook(",
        "std::fs::rename(",
        "std::fs::remove_file(",
        "std::fs::remove_dir(",
        "std::fs::remove_dir_all(",
        "std::fs::set_permissions(",
        "std::fs::copy(",
        "std::fs::hard_link(",
        "std::fs::create_dir(",
        "std::fs::create_dir_all(",
        "std::fs::DirBuilder::new()",
        "std::fs::File::create(",
        "OpenOptions::new()",
        ".persist(",
        ".set_permissions(",
        "beneath::stage(",
        "beneath::publish_held(",
        "staging.publish(",
        "libc::openat(",
        "beneath::write(",
        "beneath::make_parents(",
        "beneath::rename_into(",
        "atomic::write_replace(",
        "libc::mkdir(",
        "libc::mkdirat(",
        "libc::rename(",
        "libc::renameat(",
        "libc::renameat2(",
        "libc::unlink(",
        "libc::unlinkat(",
        "libc::rmdir(",
        "libc::link(",
        "libc::linkat(",
        "libc::symlink(",
        "libc::symlinkat(",
        "libc::chmod(",
        "libc::fchmod(",
        "libc::fchmodat(",
        "libc::truncate(",
        "libc::ftruncate(",
        "std::os::unix::fs::symlink(",
    ]
    .iter()
    .any(|needle| line.contains(needle) && !line.contains(&format!("fn {needle}")))
}

fn production_lines(text: &str) -> impl Iterator<Item = (usize, String)> {
    let product = source::calls_on_one_line(&source::strip_test_blocks(text));
    product
        .lines()
        .map(str::to_string)
        .enumerate()
        .map(|(index, line)| (index + 1, line))
        .collect::<Vec<(usize, String)>>()
        .into_iter()
}

fn source_files(root: &Path) -> Vec<PathBuf> {
    fn visit(dir: &Path, files: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read source directory") {
            let path = entry.expect("read source entry").path();
            if path.is_dir() {
                visit(&path, files);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                files.push(path);
            }
        }
    }
    let mut files = Vec::new();
    visit(&root.join("tools"), &mut files);
    files.push(root.join("memory/tool.rs"));
    files.sort();
    files
}

#[test]
fn every_direct_tool_writer_is_classified_with_a_reason() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    for file in source_files(&root) {
        let relative = file.strip_prefix(&root).expect("source below root");
        let text = std::fs::read_to_string(&file).expect("read source");
        for (line, source) in production_lines(&text).filter(|(_, source)| is_writer(source)) {
            let matching: Vec<&Listed> = DIRECT
                .iter()
                .filter(|listed| relative == Path::new(listed.file) && source.contains(listed.fragment))
                .collect();
            assert!(
                !matching.is_empty(),
                "unclassified writer at {}:{line}: {}",
                relative.display(),
                source.trim()
            );
            assert!(!matching[0].reason.is_empty() && !matching[0].class.is_empty());
            found.push((matching[0].file, matching[0].fragment));
        }
    }
    for listed in DIRECT {
        let expected = DIRECT
            .iter()
            .filter(|entry| entry.file == listed.file && entry.fragment == listed.fragment)
            .count();
        let actual = found
            .iter()
            .filter(|entry| **entry == (listed.file, listed.fragment))
            .count();
        assert_eq!(
            actual,
            expected,
            "listed writer count changed, so its exemption has rotted: {} {} ({})",
            listed.file,
            listed.fragment,
            listed.reason
        );
    }
}

#[test]
fn the_census_records_no_escape_but_the_known_ones_and_each_is_still_there_to_fix() {
    let escapes: BTreeSet<(&str, &str)> = DIRECT.iter().filter(|listed| listed.class == "escape").map(|listed| (listed.file, listed.fragment)).collect();
    let known: BTreeSet<(&str, &str)> = KNOWN_ESCAPES.iter().copied().collect();
    let added: Vec<&(&str, &str)> = escapes.difference(&known).collect();
    let moved: Vec<&(&str, &str)> = known.difference(&escapes).collect();
    assert!(added.is_empty(), "a writer is classified as an escape that is not a known one, so the census would stay green over a new way out of the project: {added:?}. {ESCAPES_OWE}");
    assert!(moved.is_empty(), "a known escape is no longer classified as one: {moved:?}. If it was fixed, its code changed too, so take it off KNOWN_ESCAPES; if it was only relabeled, it still escapes. {ESCAPES_OWE}");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for (file, fragment) in KNOWN_ESCAPES {
        let text = std::fs::read_to_string(root.join(file)).expect("read source");
        assert!(
            production_lines(&text).any(|(_, line)| line.contains(fragment) && is_writer(&line)),
            "the known escape `{fragment}` is gone from {file}, so it was fixed or moved: reclassify its row and take it off KNOWN_ESCAPES. {ESCAPES_OWE}"
        );
    }
}

#[test]
fn every_indirect_writer_still_reaches_the_permission_system() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for listed in INDIRECT {
        let text = std::fs::read_to_string(root.join(listed.file)).expect("read source");
        assert!(
            production_lines(&text).any(|(_, line)| line.contains(listed.fragment)),
            "the permission-system route disappeared from {}: {} ({})",
            listed.file,
            listed.fragment,
            listed.reason
        );
    }
}

const WRITES_IN_A_BODY: &[&str] = &[".write(true)", ".append(true)", ".create(true)", ".create_new(true)", "write_all(", "set_len(", "std::fs::rename(", "std::fs::remove_file(", ".persist(", "std::fs::write(", "std::fs::copy(", "libc::renameat", "libc::linkat", "OpenOptions) ->", "options: &mut OpenOptions", "std::fs::create_dir(", "std::fs::create_dir_all(", "std::fs::remove_dir(", "std::fs::remove_dir_all(", "set_permissions(", "libc::mkdir", "libc::unlink", "libc::rmdir", "libc::fchmod"];

fn writers_defined_in(text: &str) -> Vec<String> {
    writers_defined_in_calling(text, &[])
}

fn after_its_name<'a>(body: &'a str, name: &str) -> &'a str {
    body.split_once(&format!("fn {name}")).map_or(body, |(_, rest)| rest)
}

fn writers_defined_in_calling(text: &str, elsewhere: &[String]) -> Vec<String> {
    let product = source::calls_on_one_line(&source::strip_test_blocks(text));
    let mut defined: Vec<(String, bool, String)> = Vec::new();
    let mut lines = product.lines();
    while let Some(line) = lines.next() {
        let (public, rest) = match line.strip_prefix("pub fn ").or_else(|| line.strip_prefix("pub(crate) fn ")) {
            Some(rest) => (true, rest),
            None => match line.strip_prefix("fn ") { Some(rest) => (false, rest), None => continue },
        };
        let name: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        let mut body = line.to_string();
        if !(line.trim_end().ends_with('}') && line.contains('{')) {
            for inner in lines.by_ref() {
                body.push('\n');
                body.push_str(inner);
                if inner == "}" { break; }
            }
        }
        defined.push((name, public, body));
    }
    let mut writing: Vec<String> = defined.iter().filter(|(name, _, body)| WRITES_IN_A_BODY.iter().any(|marker| body.contains(marker)) || after_its_name(body, name).lines().any(|line| elsewhere.iter().any(|writer| calls_by_path(line, writer)))).map(|(name, _, _)| name.clone()).collect();
    loop {
        let more: Vec<String> = defined
            .iter()
            .filter(|(name, _, body)| !writing.contains(name) && after_its_name(body, name).lines().any(|line| writing.iter().any(|writer| calls(line, writer))))
            .map(|(name, _, _)| name.clone())
            .collect();
        if more.is_empty() { break; }
        writing.extend(more);
    }
    defined.into_iter().filter(|(name, public, _)| *public && writing.contains(name)).map(|(name, _, _)| name).collect()
}

#[test]
fn every_house_writer_the_storage_module_defines_is_a_needle() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let text = std::fs::read_to_string(root.join("storage/atomic.rs")).expect("read the storage writers");
    let writers = writers_defined_in(&text);
    for known in ["write_regular", "append_line", "write_replace", "open_regular_for_write"] {
        assert!(writers.iter().any(|name| name == known), "the definition walk missed {known}, so it measures nothing: {writers:?}");
    }
    let unseen: Vec<&String> = writers.iter().filter(|name| !HOUSE_WRITERS.contains(&name.as_str())).collect();
    assert!(unseen.is_empty(), "storage/atomic.rs defines writers the tool census cannot see; add them to HOUSE_WRITERS: {unseen:?}");
}

#[test]
fn every_house_writer_every_other_storage_module_defines_is_a_needle_by_its_path() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let elsewhere: Vec<String> = HOUSE_WRITERS.iter().map(|name| format!("atomic::{name}")).chain(QUALIFIED_HOUSE_WRITERS.iter().map(|qualified| qualified.to_string())).collect();
    let mut walked = Vec::new();
    let mut found: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(root.join("storage")).expect("read the storage modules") {
        let path = entry.expect("a storage entry").path();
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else { continue };
        if path.extension().is_none_or(|extension| extension != "rs") || stem == "atomic" { continue; }
        let module = if stem == "mod" { "storage".to_string() } else { stem.to_string() };
        let text = std::fs::read_to_string(&path).expect("read a storage module");
        walked.push(module.clone());
        found.extend(writers_defined_in_calling(&text, &elsewhere).into_iter().map(|name| format!("{module}::{name}")));
    }
    walked.sort();
    found.sort();
    assert!(walked.len() > 10 && walked.iter().any(|module| module == "lock") && walked.iter().any(|module| module == "tree"), "the walk did not read the storage modules, so it measures nothing: {walked:?}");
    for known in ["lock::exclusive", "tree::ensure"] {
        assert!(found.iter().any(|name| name == known), "the definition walk missed {known}, so it measures nothing: {found:?}");
    }
    let unseen: Vec<&String> = found.iter().filter(|name| !QUALIFIED_HOUSE_WRITERS.contains(&name.as_str())).collect();
    assert!(unseen.is_empty(), "storage modules define writers the tool census cannot see; add them to QUALIFIED_HOUSE_WRITERS: {unseen:?}");
}

#[test]
fn control_a_house_writer_call_is_detected_and_a_method_of_that_name_is_not() {
    assert!(is_writer("crate::storage::atomic::append_line(&project_path, &text, policy)"), "a house writer call was not detected");
    assert!(is_writer("let wrote = write_new(&path, bytes, policy, class)?;"), "a bare house writer call was not detected");
    assert!(!is_writer("hasher.update(&bytes);"), "a method that shares a house writer's name was taken as a write");
    assert!(is_writer("let (rendered, kept) = crate::storage::atomic::update("), "the storage module's update was not detected");
    assert!(!is_writer("\"update\" => update(layout, policy, scope, args),"), "a local function named update was taken as the storage writer");
    let planted = "let held = crate::storage::lock::exclusive(&project.join(\"x\"));";
    assert!(is_writer(planted), "a lock file a tool makes through the storage lock module was not detected");
    assert!(!DIRECT.iter().any(|listed| planted.contains(listed.fragment)), "the lock control accidentally matched an exemption");
    assert!(!is_writer("let held = mutex.lock();"), "a method named lock was taken as the storage lock writer");
    assert!(!DIRECT.iter().any(|listed| "crate::storage::atomic::append_line(&project_path, &text, policy)".contains(listed.fragment)), "the control accidentally matched an exemption");
}

#[test]
fn a_one_line_forwarding_writer_is_discovered() {
    let elsewhere = vec!["atomic::write_regular".to_string()];
    let forwarding = "pub fn new_writer(path: &Path) { atomic::write_regular(path, b\"x\").unwrap(); }\n";
    assert!(writers_defined_in_calling(forwarding, &elsewhere).iter().any(|name| name == "new_writer"), "a one-line public writer that forwards to a house writer was not discovered");
    let same_module = "fn private_writer(path: &Path) {\n    std::fs::write(path, b\"x\").unwrap();\n}\npub fn new_writer(path: &Path) { private_writer(path); }\n";
    assert!(writers_defined_in_calling(same_module, &[]).iter().any(|name| name == "new_writer"), "a one-line public wrapper around a private writer was not discovered");
    let multiline = "fn private_writer(path: &Path) {\n    std::fs::write(path, b\"x\").unwrap();\n}\npub fn new_writer(path: &Path) {\n    private_writer(path);\n}\n";
    assert!(writers_defined_in_calling(multiline, &[]).iter().any(|name| name == "new_writer"), "the control failed: a multiline wrapper was not discovered");
    let quiet = "pub fn new_reader(path: &Path) -> bool { path.exists() }\n";
    assert!(writers_defined_in_calling(quiet, &elsewhere).is_empty(), "the control failed: a one-line function that writes nothing was taken as a writer");
}

#[test]
fn a_writer_call_spelled_with_space_before_its_parenthesis_is_detected() {
    for planted in ["fn write(path: &Path) { std::fs::write\n(path, b\"x\").unwrap(); }", "fn write(path: &Path) { std::fs::write (path, b\"x\").unwrap(); }", "fn write(path: &Path) { std::fs :: write(path, b\"x\").unwrap(); }"] {
        assert!(production_lines(planted).any(|(_, line)| is_writer(&line)), "the source walk did not detect a writer spelled `{planted}`");
    }
}

#[test]
fn control_an_unlisted_writer_is_detected() {
    let planted = "fn write(path: &Path) { std::fs::write(path, b\"x\").unwrap(); }";
    assert!(
        production_lines(planted).any(|(_, line)| is_writer(&line)),
        "the source walk did not detect an unlisted direct writer"
    );
    assert!(
        !DIRECT.iter().any(|listed| planted.contains(listed.fragment)),
        "the control accidentally matched an exemption"
    );
    let raw = "fn drop_it(dir: i32, name: *const i8) { unsafe { libc::unlinkat(dir, name, 0); } }";
    assert!(
        production_lines(raw).any(|(_, line)| is_writer(&line)),
        "the source walk did not detect a writer that calls the kernel directly"
    );
}

#[test]
fn a_real_write_refuses_a_linked_ancestor_and_leaves_the_outside_file_untouched() {
    let base = resolute::storage::scratch::root().join(format!(
        "resolute-writer-confinement-{}-{}",
        std::process::id(),
        resolute::session::live::new_id()
    ));
    let project = base.join("project");
    let outside = base.join("outside");
    std::fs::create_dir_all(project.join("real")).expect("create project tree");
    std::fs::create_dir_all(&outside).expect("create outside directory");
    std::fs::write(outside.join("file.txt"), "outside").expect("write outside control");
    std::os::unix::fs::symlink(&outside, project.join("linked"))
        .expect("replace ancestor with link");

    let refusal = resolute::tools::beneath::write(
        &project,
        &project.join("linked/file.txt"),
        b"escaped",
    )
    .expect_err("a write through a linked ancestor must be refused");
    assert!(refusal.to_string().contains("link"), "{refusal}");
    assert_eq!(
        std::fs::read_to_string(outside.join("file.txt")).expect("read outside control"),
        "outside",
        "the real write escaped the project root"
    );

    std::fs::remove_dir_all(&base).expect("remove fixture tree");
}

#[test]
fn every_write_class_tool_has_a_named_confinement_route() {
    let write_capable: BTreeSet<&str> = resolute::tools::NATIVE
        .iter()
        .filter(|tool| match tool.declared {
            Declared::Fixed(class) => class == ToolClass::Write,
            Declared::PerArgument => resolute::tools::PER_ARGUMENT
                .iter()
                .find(|actions| actions.tool == tool.name)
                .is_some_and(|actions| !actions.write.is_empty()),
            Declared::SubClassified => true,
        })
        .map(|tool| tool.name)
        .collect();

    let paths_then_beneath: BTreeSet<&str> =
        ["Convert", "Edit", "Notebook", "Patch", "Write"].into_iter().collect();
    let sandboxed_process: BTreeSet<&str> =
        ["Bash", "CodeExec", "Git", "Notebook", "Orchestrate", "Scan"].into_iter().collect();
    let internal_store: BTreeSet<&str> = ["Canary", "Project", "Schedule", "memory"].into_iter().collect();
    let independently_walked: BTreeSet<&str> = ["Snapshot", "Report"].into_iter().collect();
    let classified: BTreeSet<&str> = paths_then_beneath
        .union(&sandboxed_process)
        .copied()
        .chain(internal_store.iter().copied())
        .chain(independently_walked.iter().copied())
        .collect();
    assert_eq!(write_capable, classified, "a write-class tool has no confinement route");

    let root = resolute::storage::scratch::root().join(format!(
        "resolute-write-route-{}-{}",
        std::process::id(),
        resolute::session::live::new_id()
    ));
    std::fs::create_dir_all(&root).expect("create project");
    for (tool, args, affected) in [
        ("Write", json!({"path": "out.txt", "content": "x"}), "path"),
        ("Edit", json!({"path": "out.txt", "old_string": "x", "new_string": "y"}), "path"),
        ("Patch", json!({"path": "out.txt", "patch": "@@ -1 +1 @@\n-x\n+y"}), "path"),
        ("Notebook", json!({"path": "out.ipynb", "action": "edit", "cell_index": 0, "content": "x"}), "path"),
        ("Convert", json!({"source": "in.md", "target_format": "txt", "target_path": "out.txt"}), "target_path"),
    ] {
        let prepared = resolute::tools::call::inspect(tool, &args, &root, None)
            .unwrap_or_else(|error| panic!("{tool} did not prepare: {error}"));
        assert_eq!(prepared.class, Some(ToolClass::Write), "{tool}");
        assert!(
            prepared.resolved_paths.iter().any(|(arg, path)| arg == affected && path == &root.join(args[affected].as_str().expect("path text"))),
            "{tool} did not send its affected path through tools::paths: {:?}",
            prepared.resolved_paths
        );
    }
    std::fs::remove_dir_all(root).expect("remove project");
}
