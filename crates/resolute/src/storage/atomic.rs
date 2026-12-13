use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use super::perms::{Class, Policy};

pub fn open_regular_file(path: &Path, nofollow: bool) -> io::Result<File> {
    let flags = libc::O_NONBLOCK | if nofollow { libc::O_NOFOLLOW } else { 0 };
    let file = OpenOptions::new().read(true).custom_flags(flags).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{} is not a regular file", path.display())));
    }
    Ok(file)
}

pub fn open_regular_for_append(options: &mut OpenOptions, flags: libc::c_int, path: &Path) -> io::Result<File> {
    open_regular_for_write(options, flags, path)
}

pub fn open_regular_for_write(options: &mut OpenOptions, flags: libc::c_int, path: &Path) -> io::Result<File> {
    let file = options.custom_flags(flags | libc::O_NONBLOCK).open(path).map_err(|err| match err.raw_os_error() {
        Some(libc::ENXIO) => not_a_regular_file(path),
        Some(libc::ELOOP) if flags & libc::O_NOFOLLOW != 0 => super::obstacle::refuse(err),
        _ => err,
    })?;
    if !file.metadata()?.is_file() {
        return Err(not_a_regular_file(path));
    }
    Ok(file)
}

pub(crate) fn not_a_regular_file(path: &Path) -> io::Error {
    use std::os::unix::fs::FileTypeExt;
    let kind = std::fs::symlink_metadata(path).map(|metadata| {
        let kind = metadata.file_type();
        if kind.is_fifo() { "FIFO" }
        else if kind.is_dir() { "directory" }
        else if kind.is_symlink() { "symbolic link" }
        else if kind.is_socket() { "socket" }
        else if kind.is_char_device() { "character device" }
        else if kind.is_block_device() { "block device" }
        else { "non-regular node" }
    }).unwrap_or("non-regular node");
    super::obstacle::refuse(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "{} is not a regular file ({kind}), so nothing was written to it. Remove what is there; \
             the file is made again on the next write.",
            path.display()
        ),
    ))
}

pub fn read_regular(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    open_regular_file(path.as_ref(), false)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub fn read_regular_text(path: impl AsRef<Path>) -> io::Result<String> {
    use std::io::Read;
    let mut text = String::new();
    open_regular_file(path.as_ref(), false)?.read_to_string(&mut text)?;
    Ok(text)
}

pub fn copy_regular(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<u64> {
    let mut source = open_regular_file(from.as_ref(), false)?;
    let permissions = source.metadata()?.permissions();
    let mut destination = OpenOptions::new().write(true).create_new(true).open(to)?;
    destination.set_permissions(permissions)?;
    io::copy(&mut source, &mut destination)
}

pub fn write_regular(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
    let path = path.as_ref();
    let mut file = open_regular_for_write(OpenOptions::new().create(true).write(true), 0, path)?;
    file.set_len(0)?;
    file.write_all(contents.as_ref())
}

pub fn copy_regular_replacing(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<u64> {
    let mut source = open_regular_file(from.as_ref(), false)?;
    let permissions = source.metadata()?.permissions();
    let mut destination = open_regular_for_write(OpenOptions::new().create(true).write(true), 0, to.as_ref())?;
    destination.set_permissions(permissions)?;
    destination.set_len(0)?;
    io::copy(&mut source, &mut destination)
}

pub const MOST_RECORD_FILE_BYTES: u64 = 1024 * 1024 * 1024;

#[cfg(test)]
thread_local! {
    static RECORD_FILE_TEST_BUDGET: std::cell::Cell<u64> = const { std::cell::Cell::new(MOST_RECORD_FILE_BYTES) };
}

fn record_file_budget() -> u64 {
    #[cfg(test)]
    { RECORD_FILE_TEST_BUDGET.with(std::cell::Cell::get) }
    #[cfg(not(test))]
    { MOST_RECORD_FILE_BYTES }
}

#[cfg(test)]
pub(crate) struct RecordFileTestBudget(u64);

#[cfg(test)]
impl Drop for RecordFileTestBudget {
    fn drop(&mut self) { RECORD_FILE_TEST_BUDGET.with(|budget| budget.set(self.0)); }
}

#[cfg(test)]
pub(crate) fn record_file_test_budget(bytes: u64) -> RecordFileTestBudget {
    RecordFileTestBudget(RECORD_FILE_TEST_BUDGET.with(|budget| budget.replace(bytes)))
}

pub(crate) fn record_file_size(path: &Path, bytes: u64, action: &str) -> io::Result<()> {
    let budget = record_file_budget();
    if bytes > budget {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{} exceeds the {budget} byte limit for a record file, so it was not {action}. No records were discarded. Its size exceeds what the whole-file reader can safely hold. The owner must keep this file intact and investigate its size before retrying. The manual explains record-file repair under \"When a record file exceeds 1 GiB\".", path.display())));
    }
    Ok(())
}

pub(crate) fn read_record_bytes(file: &mut File, path: &Path) -> io::Result<Vec<u8>> {
    use std::io::Read;
    record_file_size(path, file.metadata()?.len(), "read")?;
    let mut bytes = Vec::new();
    file.take(record_file_budget() + 1).read_to_end(&mut bytes)?;
    record_file_size(path, bytes.len() as u64, "read")?;
    Ok(bytes)
}

pub(crate) fn read_record_file(path: &Path) -> io::Result<Vec<u8>> {
    read_record_bytes(&mut open_regular_file(path, false)?, path)
}

pub(crate) fn read_record_text(path: &Path) -> io::Result<String> {
    String::from_utf8(read_record_file(path)?).map_err(|why| io::Error::new(io::ErrorKind::InvalidData, why))
}

pub(crate) fn append_record_line(path: &Path, line: &str, policy: Policy) -> io::Result<()> {
    debug_assert!(!line.contains('\n'), "a record is one line");
    append_lines_with_budget(path, &[line], policy, true)
}

pub fn append_line(path: &Path, line: &str, policy: Policy) -> io::Result<()> {
    debug_assert!(!line.contains('\n'), "an event is one line");
    append_lines(path, std::slice::from_ref(&line), policy)
}

pub fn append_lines(path: &Path, lines: &[&str], policy: Policy) -> io::Result<()> {
    append_lines_with_budget(path, lines, policy, false)
}

fn append_lines_with_budget(path: &Path, lines: &[&str], policy: Policy, bounded: bool) -> io::Result<()> {
    append_lines_unnamed(path, lines, policy, bounded).map_err(|err| named(path, err))
}

pub(crate) fn where_the_operator_finds(path: &Path) -> std::path::PathBuf {
    let held = Path::new("/proc").join(std::process::id().to_string()).join("fd");
    let mut rest = match path.strip_prefix(&held) {
        Ok(rest) => rest.components(),
        Err(_) => return path.to_path_buf(),
    };
    let Some(descriptor) = rest.next() else { return path.to_path_buf() };
    match std::fs::read_link(held.join(descriptor)) {
        Ok(folder) if folder.is_absolute() && !folder.starts_with("/proc") => folder.join(rest.as_path()),
        _ => path.to_path_buf(),
    }
}

fn named(path: &Path, err: io::Error) -> io::Error {
    let shown = where_the_operator_finds(path);
    if shown != path {
        let held = path.parent().map(|folder| format!("{}/", folder.display())).unwrap_or_default();
        let found = shown.parent().map(|folder| format!("{}/", folder.display())).unwrap_or_default();
        let said = err.to_string().replace(&held, &found);
        return named(&shown, io::Error::new(err.kind(), said));
    }
    let said = err.to_string();
    if said.contains(&path.display().to_string()) {
        return err;
    }
    let repair = match err.kind() {
        io::ErrorKind::PermissionDenied => " It or its folder may belong to another account, which a command once run with sudo leaves behind: give them back to this account, or make them writable by it.",
        io::ErrorKind::ReadOnlyFilesystem => " The disk it is on is mounted read-only.",
        io::ErrorKind::StorageFull => " The disk it is on is full: free space on it.",
        _ => "",
    };
    io::Error::new(err.kind(), format!("{} could not be written ({said}).{repair}", path.display()))
}

fn append_lines_unnamed(path: &Path, lines: &[&str], policy: Policy, bounded: bool) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let mut file = open_regular_for_append(
        OpenOptions::new().create(true).append(true).read(true).mode(policy.mode_for(Class::Data)),
        libc::O_NOFOLLOW,
        path,
    )
        .map_err(|err| {
            if err.raw_os_error() == Some(libc::ELOOP) {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "{} is a symbolic link. Appending would write through it to \
                         somewhere this never chose. Remove the link.",
                        path.display()
                    ),
                )
            } else {
                err
            }
        })?;

    let mut buf = String::new();
    if ends_mid_line(&file)? {
        buf.push('\n');
    }
    for line in lines {
        buf.push_str(line);
        buf.push('\n');
    }
    if bounded {
        record_file_size(path, file.metadata()?.len().saturating_add(buf.len() as u64), "appended")?;
    }
    file.write_all(buf.as_bytes())?;

    file.sync_all()
}

pub(crate) enum TornTail {
    None,
    Cut { bytes: u64, not_kept: Option<String> },
}

const MOST_TORN_BYTES_KEPT: u64 = 1024 * 1024;

pub(crate) fn cut_a_torn_tail(path: &Path) -> io::Result<TornTail> {
    use std::os::unix::fs::{FileExt, OpenOptionsExt, PermissionsExt};
    let file = match open_regular_for_write(std::fs::OpenOptions::new().read(true).write(true), libc::O_NOFOLLOW, path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(TornTail::None),
        Err(err) => return Err(err),
    };
    if !ends_mid_line(&file)? {
        return Ok(TornTail::None);
    }
    let whole = file.metadata()?.len();
    let mut end = whole;
    let mut chunk = vec![0u8; 64 * 1024];
    let cut_from = loop {
        let start = end.saturating_sub(chunk.len() as u64);
        let held = &mut chunk[..(end - start) as usize];
        file.read_exact_at(held, start)?;
        if let Some(at) = held.iter().rposition(|byte| *byte == b'\n') {
            break start + at as u64 + 1;
        }
        if start == 0 {
            break 0;
        }
        end = start;
    };
    let keep_from = cut_from.max(whole.saturating_sub(MOST_TORN_BYTES_KEPT));
    let mut torn = vec![0u8; (whole - keep_from) as usize];
    file.read_exact_at(&mut torn, keep_from)?;
    let mode = file.metadata()?.permissions().mode() & 0o777;
    let kept = open_regular_for_append(std::fs::OpenOptions::new().create(true).append(true).mode(mode), libc::O_NOFOLLOW, &torn_tail_path(path)).and_then(|mut kept| {
        kept.set_permissions(std::fs::Permissions::from_mode(kept.metadata()?.permissions().mode() & mode))?;
        if keep_from > cut_from {
            kept.write_all(format!("[{} bytes before this point were not kept]", keep_from - cut_from).as_bytes())?;
        }
        kept.write_all(&torn)?;
        kept.write_all(b"\n")?;
        kept.sync_all()
    });
    let not_kept = match kept {
        Ok(()) => None,
        Err(why) => {
            use base64::Engine;
            const MOST_FRAGMENT_TEXT: usize = 64 * 1024;
            const MOST_FRAGMENT_BYTES: usize = ((MOST_FRAGMENT_TEXT - 128) / 4) * 3;
            let length = (whole - cut_from).min(MOST_FRAGMENT_BYTES as u64) as usize;
            let mut fragment = vec![0; length];
            file.read_exact_at(&mut fragment, cut_from)?;
            let encoded = base64::engine::general_purpose::STANDARD.encode(&fragment);
            let omitted = whole - cut_from - length as u64;
            let marker = if omitted == 0 { "complete".to_string() } else { format!("truncated; omitted {omitted} bytes") };
            Some(format!("{}: {why}; fragment base64: {encoded}; {marker}", torn_tail_path(path).display()))
        }
    };
    file.set_len(cut_from)?;
    file.sync_all()?;
    Ok(TornTail::Cut { bytes: whole - cut_from, not_kept })
}

pub(crate) fn torn_tail_path(path: &Path) -> std::path::PathBuf {
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!("{name}.torn"))
}

pub(crate) fn ends_mid_line(file: &File) -> io::Result<bool> {
    use std::os::unix::fs::FileExt;
    let length = file.metadata()?.len();
    if length == 0 {
        return Ok(false);
    }
    let mut last = [0u8; 1];
    file.read_exact_at(&mut last, length - 1)?;
    Ok(last[0] != b'\n')
}

pub struct Scan {
    pub torn_tail: bool,
}

pub fn scan_lines<F>(path: &Path, mut on_line: F) -> io::Result<Scan>
where
    F: FnMut(usize, &str),
{
    use std::io::BufRead;

    let file = match open_regular_file(path, false) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(Scan { torn_tail: false });
        }
        Err(e) => return Err(e),
    };

    let mut reader = std::io::BufReader::new(file);
    let mut raw: Vec<u8> = Vec::new();
    let mut index = 0usize;
    let mut torn_tail = false;

    loop {
        raw.clear();
        let read = reader.read_until(b'\n', &mut raw)?;
        if read == 0 {
            break;
        }
        if raw.last() == Some(&b'\n') {
            raw.pop();
            let line = String::from_utf8_lossy(&raw);
            on_line(index, &line);
            index += 1;
        } else {
            torn_tail = true;
            break;
        }
    }

    Ok(Scan { torn_tail })
}

pub fn read_lines(path: &Path) -> io::Result<ReadResult> {
    read_lines_with_budget(path, false)
}

pub(crate) fn read_record_lines(path: &Path) -> io::Result<ReadResult> {
    read_lines_with_budget(path, true)
}

fn read_lines_with_budget(path: &Path, bounded: bool) -> io::Result<ReadResult> {
    let bytes = match if bounded { read_record_file(path) } else { read_regular(path) } {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(ReadResult {
                lines: Vec::new(),
                torn_tail: false,
            });
        }
        Err(e) => return Err(e),
    };

    if bytes.is_empty() {
        return Ok(ReadResult {
            lines: Vec::new(),
            torn_tail: false,
        });
    }

    let complete = bytes.ends_with(b"\n");

    let mut lines: Vec<String> = bytes
        .split(|b| *b == b'\n')
        .map(|raw| String::from_utf8_lossy(raw).into_owned())
        .collect();

    let tail = lines.pop().unwrap_or_default();
    let torn_tail = !complete && !tail.is_empty();

    Ok(ReadResult { lines, torn_tail })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadResult {
    pub lines: Vec<String>,
    pub torn_tail: bool,
}

pub(crate) fn write_replace_with_mode_filled(path: &Path, mode: u32, fill: &mut dyn FnMut(&mut File) -> io::Result<()>) -> io::Result<()> {
    write_replace_with_mode_unnamed(path, mode, fill).map_err(|err| named(path, err))
}

fn write_replace_with_mode_unnamed(path: &Path, mode: u32, fill: &mut dyn FnMut(&mut File) -> io::Result<()>) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let temporary = write_temp_with(parent, path, Policy::default(), Class::Data, &mut |file| {
        fill(file)?;
        file.set_permissions(std::fs::Permissions::from_mode(mode))
    })?;
    if let Err(err) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(err);
    }
    File::open(parent)?.sync_all()
}

pub fn write_replace(path: &Path, contents: &[u8], policy: Policy, class: Class) -> io::Result<()> {
    write_replace_filled(path, policy, class, &mut |file| file.write_all(contents))
}

pub(crate) fn write_replace_filled(path: &Path, policy: Policy, class: Class, fill: &mut dyn FnMut(&mut File) -> io::Result<()>) -> io::Result<()> {
    write_replace_unnamed(path, policy, class, fill).map_err(|err| named(path, err))
}

fn write_replace_unnamed(path: &Path, policy: Policy, class: Class, fill: &mut dyn FnMut(&mut File) -> io::Result<()>) -> io::Result<()> {
    let parent = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let tmp = write_temp_with(parent, path, policy, class, fill)?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    match File::open(parent) {
        Ok(dir) => dir.sync_all(),
        Err(_) => Ok(()),
    }
}

pub fn update<T>(
    path: &Path,
    policy: Policy,
    class: Class,
    change: impl FnOnce(&str) -> io::Result<(String, T)>,
) -> io::Result<T> {
    let guard = super::lock::exclusive(path);
    if !guard.was_taken() {
        return Err(io::Error::new(
            guard.refused_kind(),
            format!(
                "cannot take a write lock beside {}, so this change is not safe to \
                 make: another writer could overwrite it or leave the file unreadable. \
                 Make the directory writable by your account and run this again.",
                path.display()
            ),
        ));
    }
    let held = match read_regular_text(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err),
    };
    let (next, out) = change(&held)?;
    write_replace(path, next.as_bytes(), policy, class)?;
    Ok(out)
}

pub fn write_new(path: &Path, contents: &[u8], policy: Policy, class: Class) -> io::Result<()> {
    write_new_linking(path, contents, policy, class, |from, to| {
        std::fs::hard_link(from, to)
    })
    .map_err(|err| named(path, err))
}

fn write_new_linking(
    path: &Path,
    contents: &[u8],
    policy: Policy,
    class: Class,
    link: impl Fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let tmp = write_temp(parent, path, contents, policy, class)?;
    match link(&tmp, path) {
        Ok(()) => {
            let _ = std::fs::remove_file(&tmp);
        }
        Err(err) if links_unsupported(&err) => {
            let _ = std::fs::remove_file(&tmp);
            let mut file = open_exclusive(path, policy, class)?;
            if let Err(err) = file.write_all(contents).and_then(|()| file.sync_all()) {
                let _ = std::fs::remove_file(path);
                return Err(err);
            }
        }
        Err(err) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
    }
    let _ = File::open(parent).and_then(|dir| dir.sync_all());
    Ok(())
}

fn links_unsupported(err: &io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        Some(libc::EPERM) | Some(libc::EOPNOTSUPP) | Some(libc::ENOSYS)
    )
}

fn open_exclusive(path: &Path, policy: Policy, class: Class) -> io::Result<File> {
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(policy.mode_for(class))
        .open(path)
}

fn remove_what_dead_writers_left(parent: &Path, stem: &str) {
    let prefix = format!(".{stem}.tmp");
    let Ok(listing) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in listing.flatten() {
        let name = entry.file_name();
        let Some(writer) = name
            .to_str()
            .and_then(|name| name.strip_prefix(&prefix))
            .and_then(|rest| rest.split_once('-'))
            .and_then(|(pid, _)| pid.parse::<u32>().ok())
        else {
            continue;
        };
        if writer != std::process::id() && !Path::new(&format!("/proc/{writer}")).exists() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn write_temp(
    parent: &Path,
    path: &Path,
    contents: &[u8],
    policy: Policy,
    class: Class,
) -> io::Result<std::path::PathBuf> {
    write_temp_with(parent, path, policy, class, &mut |file| file.write_all(contents))
}

pub fn write_temp_from(
    parent: &Path,
    path: &Path,
    source: &mut dyn io::Read,
    policy: Policy,
    class: Class,
) -> io::Result<std::path::PathBuf> {
    std::fs::create_dir_all(parent)?;
    write_temp_with(parent, path, policy, class, &mut |file| io::copy(source, file).map(|_| ()))
}

fn write_temp_with(
    parent: &Path,
    path: &Path,
    policy: Policy,
    class: Class,
    fill: &mut dyn FnMut(&mut File) -> io::Result<()>,
) -> io::Result<std::path::PathBuf> {
    let stem = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    remove_what_dead_writers_left(parent, stem);
    let mut attempt = 0u32;
    loop {
        let tmp = parent.join(format!(
            ".{stem}.tmp{}-{}-{attempt}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(0)
        ));
        match open_exclusive(&tmp, policy, class) {
            Ok(mut file) => {
                if let Err(err) = fill(&mut file).and_then(|()| file.sync_all()) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(err);
                }
                return Ok(tmp);
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists && attempt < 32 => {
                attempt += 1;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                return Err(io::Error::other(format!(
                    "no unused temporary name beside {}",
                    path.display()
                )));
            }
            Err(err) => return Err(err),
        }
    }
}

pub(crate) fn refuse_linked_configuration(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(linked_configuration_error(path)),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn linked_configuration_error(path: &Path) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is a symbolic link, so it was not replaced. The operator must edit its target directly or replace the link with a regular file before retrying.", path.display()))
}

pub(crate) fn refuse_linked_configuration_at(directory: &std::fs::File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let mut metadata = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: the held directory and terminated name are valid and metadata is writable.
    if unsafe { libc::fstatat(directory.as_raw_fd(), c"config.toml".as_ptr(), metadata.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(error) };
    }
    // SAFETY: successful fstatat initialized metadata.
    let metadata = unsafe { metadata.assume_init() };
    if metadata.st_mode & libc::S_IFMT == libc::S_IFLNK {
        Err(linked_configuration_error(Path::new("project .resolute/config.toml")))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_write_through_a_held_folder_is_named_by_the_folder_the_operator_finds() {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::PermissionsExt;
        let dir = a_dir_of_our_own("held-folder-named");
        let blocked = dir.join("blocked");
        std::fs::create_dir(&blocked).unwrap();
        let blocked = blocked.canonicalize().unwrap();
        let held = std::fs::File::open(&blocked).unwrap();
        let through = std::path::PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), held.as_raw_fd()));
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o500)).unwrap();
        let refused = super::write_replace(&through.join("late.txt"), b"late", super::Policy::default(), super::Class::Data).map_err(|why| why.to_string());
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let why = refused.expect_err("the control failed: a write into a folder this account cannot write was made");
        assert!(why.starts_with(&format!("{} could not be written", blocked.join("late.txt").display())), "a write through a held folder is not named by the folder the operator finds: {why}");
        assert!(!why.contains("/proc/"), "a write through a held folder names a descriptor path that is gone once the process ends: {why}");
    }

    #[test]
    fn regular_open_preserves_the_requested_link_policy_and_names_non_files() {
        use std::io::Read;
        let dir = a_dir_of_our_own("regular-open");
        let original = dir.join("original");
        let linked = dir.join("linked");
        std::fs::write(&original, b"kept").unwrap();
        std::os::unix::fs::symlink(&original, &linked).unwrap();
        let mut text = String::new();
        super::open_regular_file(&linked, false).unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "kept");
        assert_eq!(super::open_regular_file(&linked, true).unwrap_err().raw_os_error(), Some(libc::ELOOP));
        let refused = super::open_regular_file(&dir, false).unwrap_err().to_string();
        assert!(refused.contains("not a regular file") && refused.contains(&dir.display().to_string()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_write_into_a_folder_this_account_cannot_write_names_the_file_and_the_repair() {
        use std::os::unix::fs::PermissionsExt;
        let dir = a_dir_of_our_own("unwritable");
        let held = dir.join("held");
        std::fs::create_dir_all(&held).unwrap();
        std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o500)).unwrap();
        let target = held.join("a.pub");
        let replaced = super::write_replace(&target, b"key\n", super::Policy::default(), super::Class::Data);
        let made = super::write_new(&target, b"key\n", super::Policy::default(), super::Class::Data);
        let appended = super::append_line(&target, "a line", super::Policy::default());
        std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o700)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        for (road, outcome) in [("write_replace", replaced), ("write_new", made), ("append_line", appended)] {
            let err = outcome.expect_err("the control failed: a folder this account cannot write took the write");
            assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{road} lost the kind of its error: {err}");
            let said = err.to_string();
            assert!(said.contains(&target.display().to_string()) && said.contains("another account"), "{road} says only the operating system's words, with no file and no repair: {said}");
        }
    }

    #[test]
    fn a_full_disk_is_still_known_as_full_once_the_file_is_named() {
        let named = super::named(std::path::Path::new("/data/blob"), std::io::Error::from_raw_os_error(libc::ENOSPC));
        assert!(crate::context::cabinet::out_of_space(&named), "a write that ran out of space is no longer known as one: {named}");
        assert!(named.to_string().contains("/data/blob"), "{named}");
    }

    #[test]
    fn a_torn_fragment_keeps_the_mode_of_the_record_it_came_from() {
        use std::os::unix::fs::PermissionsExt;
        let dir = a_dir_of_our_own("fragment-mode");
        let mut modes = Vec::new();
        for mode in [0o640, 0o600] {
            let path = dir.join(format!("record-{mode:o}"));
            super::write_replace(&path, b"complete\nfragment", crate::storage::perms::Policy::new(mode), crate::storage::perms::Class::Data).unwrap();
            if mode == 0o600 {
                std::fs::write(super::torn_tail_path(&path), b"previous fragment\n").unwrap();
                std::fs::set_permissions(super::torn_tail_path(&path), std::fs::Permissions::from_mode(0o640)).unwrap();
            }
            super::cut_a_torn_tail(&path).unwrap();
            modes.push(std::fs::metadata(super::torn_tail_path(&path)).unwrap().permissions().mode() & 0o777);
        }
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(modes, vec![0o640, 0o600], "recovery fragments must follow their data record without widening an authority record");
    }

    #[test]
    fn a_write_that_landed_is_not_reported_as_failed_when_its_folder_cannot_be_read() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::storage::scratch::root().join(format!("atomic-unreadable-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("held.toml");
        std::fs::write(&path, "before").unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o333)).unwrap();
        let written = super::write_replace(&path, b"after", crate::storage::perms::Policy::default(), crate::storage::perms::Class::Data);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let now = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(now, "after", "the control: the write did not land");
        assert!(written.is_ok(), "a write that landed was reported as failed, so its caller says nothing was saved: {written:?}");
    }

    #[test]
    fn a_temp_a_killed_writer_left_is_cleared_by_the_next_write_and_a_live_ones_is_kept() {
        let dir = crate::storage::scratch::root().join(format!(
            "atomic-leftover-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut gone = std::process::Command::new("true").spawn().unwrap();
        let dead = gone.id();
        gone.wait().unwrap();
        let mut running = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let live = running.id();
        let left = dir.join(format!(".state.json.tmp{dead}-123-0"));
        let held = dir.join(format!(".state.json.tmp{live}-456-0"));
        let other = dir.join(format!(".other.json.tmp{dead}-789-0"));
        for path in [&left, &held, &other] {
            std::fs::write(path, "whole content").unwrap();
        }
        super::write_replace(
            &dir.join("state.json"),
            b"{}",
            crate::storage::perms::Policy::default(),
            crate::storage::perms::Class::Data,
        )
        .unwrap();
        let _ = running.kill();
        let _ = running.wait();
        let (left_gone, held_kept, other_kept) = (!left.exists(), held.exists(), other.exists());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(left_gone, "a dead writer's temp was left beside the file");
        assert!(held_kept, "a live writer's temp was removed under it");
        assert!(other_kept, "a temp for another file was touched");
    }


    #[test]
    fn a_line_appended_after_a_torn_tail_is_a_line_of_its_own() {
        let dir = a_dir_of_our_own("torn-tail");
        let path = dir.join("events.jsonl");
        std::fs::write(&path, "{\"seq\":0}\n{\"seq\":1,\"to").unwrap();

        super::append_line(&path, "{\"seq\":1}", crate::storage::perms::Policy::default()).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            text.lines().last(),
            Some("{\"seq\":1}"),
            "the acknowledged line was joined onto the torn one:\n{text}"
        );
        assert!(text.starts_with("{\"seq\":0}\n"), "the intact line changed:\n{text}");
    }
    fn a_dir_of_our_own(tag: &str) -> std::path::PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "atomic-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn concurrent_updates_each_read_what_the_one_before_it_wrote() {
        let dir = a_dir_of_our_own("update-race");
        let store = dir.join("store.txt");
        std::fs::write(&store, "held\n").unwrap();
        let writers = 8;
        std::thread::scope(|scope| {
            for n in 0..writers {
                let store = store.clone();
                scope.spawn(move || {
                    update(&store, Policy::default(), Class::Data, |held| {
                        Ok((format!("{held}line {n}\n"), ()))
                    })
                    .unwrap();
                });
            }
        });
        let text = std::fs::read_to_string(&store).unwrap();
        assert_eq!(
            text.lines().count(),
            writers + 1,
            "a writer read the file before another had landed and wrote that stale \
             copy back, so one update is gone: {text}"
        );
        assert!(text.contains("held"), "the held line was lost: {text}");
        for n in 0..writers {
            assert!(
                text.contains(&format!("line {n}\n")),
                "`line {n}` was written and then overwritten: {text}"
            );
        }
    }

    #[test]
    fn an_update_that_cannot_be_locked_refuses_rather_than_writing() {
        let dir = a_dir_of_our_own("update-unlockable");
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"a file where a directory would have to be\n").unwrap();
        let target = blocker.join("store.txt");

        let outcome = update(&target, Policy::default(), Class::Data, |_held| {
            Ok((String::from("written\n"), ()))
        });

        assert!(
            outcome.is_err(),
            "the file was written without the lock that makes the change safe"
        );
        assert!(
            !target.exists(),
            "the lock was refused and the write went ahead anyway"
        );
        let message = outcome.unwrap_err().to_string();
        assert!(
            message.contains("write lock") && message.contains("writable by your account"),
            "the refusal does not say what was refused or who can fix it: {message}"
        );
    }

    #[test]
    fn appending_where_a_symlink_stands_refuses_rather_than_writing_through_it() {
        let dir = crate::storage::scratch::root().join(format!(
            "atomic-symlink-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let elsewhere = dir.join("elsewhere.txt");
        std::fs::write(&elsewhere, b"untouched\n").unwrap();
        let log = dir.join("events.jsonl");
        std::os::unix::fs::symlink(&elsewhere, &log).unwrap();

        let outcome = append_line(&log, "{\"seq\":1}", Policy::default());

        assert!(
            outcome.is_err(),
            "an append through a symlink succeeded, so anything that can plant a \
             link in the data directory chooses where the log goes"
        );
        assert_eq!(
            std::fs::read_to_string(&elsewhere).unwrap(),
            "untouched\n",
            "the append reached the symlink's target"
        );
        let message = outcome.unwrap_err().to_string();
        assert!(
            message.contains("symbolic link"),
            "the refusal does not say what is wrong: {message}"
        );

        let plain = dir.join("plain.jsonl");
        append_line(&plain, "{\"seq\":1}", Policy::default())
            .expect("an ordinary append still works");
        assert_eq!(std::fs::read_to_string(&plain).unwrap(), "{\"seq\":1}\n");

        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-atomic-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_exclusive_open_refuses_a_symlink_standing_at_the_path() {
        let dir = scratch("open-symlink");
        let victim = dir.join("victim");
        std::fs::write(&victim, b"not yours").unwrap();
        let planted = dir.join("planted");
        std::os::unix::fs::symlink(&victim, &planted).unwrap();

        let refused = open_exclusive(&planted, Policy::default(), Class::Data);
        assert!(
            refused.is_err(),
            "a symlink standing at the path was opened for writing"
        );
        assert_eq!(
            refused.unwrap_err().kind(),
            io::ErrorKind::AlreadyExists,
            "the symlink was refused for the wrong reason"
        );
        assert_eq!(
            std::fs::read_to_string(&victim).unwrap(),
            "not yours",
            "the file a planted symlink pointed at was written through"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_filesystem_without_hard_links_is_told_apart_from_an_occupied_target() {
        let dir = scratch("occupied-vs-unsupported");
        assert!(links_unsupported(&io::Error::from_raw_os_error(
            libc::EPERM
        )));
        assert!(links_unsupported(&io::Error::from_raw_os_error(
            libc::EOPNOTSUPP
        )));
        assert!(links_unsupported(&io::Error::from_raw_os_error(
            libc::ENOSYS
        )));
        assert!(
            !links_unsupported(&io::Error::from_raw_os_error(libc::EEXIST)),
            "an occupied target was read as a filesystem without hard links, so it \
             would take the fallback path and re-open the target it should refuse"
        );
        let taken = dir.join("taken.json");
        write_new(&taken, b"first", Policy::default(), Class::Data).unwrap();
        let again = write_new(&taken, b"second", Policy::default(), Class::Data);
        assert_eq!(
            again.unwrap_err().kind(),
            io::ErrorKind::AlreadyExists,
            "a new write on an occupied path was refused for the wrong reason"
        );
        assert_eq!(
            std::fs::read_to_string(&taken).unwrap(),
            "first",
            "a refused write changed the bytes already at the path"
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!links_unsupported(&io::Error::from_raw_os_error(
            libc::ENOSPC
        )));
    }

    #[test]
    fn a_filesystem_that_cannot_link_still_gets_the_bytes_and_no_temporary() {
        let dir = scratch("link-refused");
        let target = dir.join("out.json");
        let refuse = |_: &Path, _: &Path| Err(io::Error::from_raw_os_error(libc::EOPNOTSUPP));

        write_new_linking(
            &target,
            b"the record",
            Policy::default(),
            Class::Data,
            refuse,
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "the record");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o600,
            "the fallback wrote a file the whole machine can read"
        );
        let left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name != "out.json")
            .collect();
        assert!(
            left.is_empty(),
            "the fallback left its temporary in the operator's directory: {left:?}"
        );

        let again = write_new_linking(&target, b"second", Policy::default(), Class::Data, refuse);
        assert!(
            again.is_err(),
            "the fallback wrote over a path that was already taken"
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "the record");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_replacing_write_lands_the_bytes_and_leaves_no_temporary_behind() {
        let dir = scratch("temp-residue");
        let target = dir.join("out.json");
        let victim = dir.join("victim");
        std::fs::write(&victim, b"not yours").unwrap();
        std::os::unix::fs::symlink(&victim, &target).unwrap();

        write_replace(&target, b"the record", Policy::default(), Class::Data).unwrap();

        assert_eq!(
            std::fs::read_to_string(&victim).unwrap(),
            "not yours",
            "a replacing write followed a symlink standing at its target"
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "the record");
        assert!(
            !std::fs::symlink_metadata(&target)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the file that landed is a symbolic link"
        );
        let left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name != "out.json" && name != "victim")
            .collect();
        assert!(
            left.is_empty(),
            "a temporary file was left behind: {left:?}"
        );

        let blocked = dir.join("blocked.json");
        std::fs::create_dir(&blocked).unwrap();
        assert!(
            write_replace(&blocked, b"x", Policy::default(), Class::Data).is_err(),
            "a replacing write onto a directory reported success"
        );
        let residue: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".blocked.json.tmp"))
            .collect();
        assert!(
            residue.is_empty(),
            "a replacing write that could not land left its temporary behind, and the \
             name is unique per attempt so every retry leaves another: {residue:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_write_refuses_a_target_that_is_already_there() {
        let dir = scratch("write-new");
        let target = dir.join("once.json");
        write_new(&target, b"first", Policy::default(), Class::Data).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "first");

        let again = write_new(&target, b"second", Policy::default(), Class::Data);
        assert!(again.is_err(), "a new write landed on an occupied path");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "first");
        assert!(
            std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .all(|entry| entry.file_name() == "once.json"),
            "a temporary file was left behind"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_write_refuses_a_symlink_standing_where_the_file_would_go() {
        let dir = scratch("write-new-symlink");
        let victim = dir.join("victim");
        std::fs::write(&victim, b"not yours").unwrap();
        let target = dir.join("out.json");
        std::os::unix::fs::symlink(&victim, &target).unwrap();

        assert!(write_new(&target, b"the record", Policy::default(), Class::Data).is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "not yours");
        let _ = std::fs::remove_dir_all(&dir);
    }
    use std::path::PathBuf;

    fn temp(name: &str) -> PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-atomic-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn appends_do_not_replace() {
        let path = temp("events.jsonl");
        let _ = std::fs::remove_file(&path);

        append_line(&path, r#"{"seq":1}"#, Policy::default()).unwrap();
        append_line(&path, r#"{"seq":2}"#, Policy::default()).unwrap();
        append_line(&path, r#"{"seq":3}"#, Policy::default()).unwrap();

        let result = read_lines(&path).unwrap();
        assert_eq!(
            result.lines.len(),
            3,
            "every event must survive: {result:?}"
        );
        assert_eq!(result.lines[0], r#"{"seq":1}"#);
        assert_eq!(result.lines[2], r#"{"seq":3}"#);
        assert!(!result.torn_tail);
    }

    #[test]
    fn the_event_log_is_created_owner_only() {
        let path = temp("perm.jsonl");
        let _ = std::fs::remove_file(&path);
        append_line(&path, "x", Policy::default()).unwrap();

        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn a_torn_trailing_line_is_discarded_and_reported() {
        let path = temp("torn.jsonl");
        std::fs::write(&path, "{\"seq\":1}\n{\"seq\":2}\n{\"seq\":3").unwrap();

        let result = read_lines(&path).unwrap();
        assert_eq!(result.lines, vec![r#"{"seq":1}"#, r#"{"seq":2}"#]);
        assert!(
            result.torn_tail,
            "the caller must be able to say an event was lost"
        );
    }

    #[test]
    fn only_the_last_line_can_be_torn() {
        let path = temp("intact.jsonl");
        std::fs::write(&path, "a\nb\nc\n").unwrap();
        let result = read_lines(&path).unwrap();
        assert_eq!(result.lines, vec!["a", "b", "c"]);
        assert!(!result.torn_tail);
    }

    #[test]
    fn a_missing_log_reads_as_empty_not_an_error() {
        let result = read_lines(&temp("never-written.jsonl")).unwrap();
        assert!(result.lines.is_empty());
        assert!(!result.torn_tail);
    }

    #[test]
    fn appending_after_a_torn_line_still_recovers_the_earlier_events() {
        let path = temp("recover.jsonl");
        std::fs::write(&path, "a\nb\nhalf-writ").unwrap();
        let result = read_lines(&path).unwrap();
        assert_eq!(result.lines, vec!["a", "b"]);
        assert!(result.torn_tail);
    }

    #[test]
    fn write_replace_swaps_content_wholesale() {
        let path = temp("meta.json");
        write_replace(
            &path,
            br#"{"state":"running"}"#,
            Policy::default(),
            Class::Data,
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"state":"running"}"#
        );

        write_replace(
            &path,
            br#"{"state":"completed"}"#,
            Policy::default(),
            Class::Data,
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"state":"completed"}"#
        );
    }

    #[test]
    fn write_replace_leaves_no_temp_file_behind() {
        let path = temp("clean.json");
        write_replace(&path, b"x", Policy::default(), Class::Data).unwrap();

        let dir = path.parent().unwrap();
        let strays: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(strays.is_empty(), "temp files left behind: {strays:?}");
    }

    #[test]
    fn write_replace_honors_the_permission_class() {
        use std::os::unix::fs::PermissionsExt;
        let data = temp("data.json");
        write_replace(&data, b"x", Policy::default(), Class::Data).unwrap();
        assert_eq!(
            std::fs::metadata(&data).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let shareable = temp("config.toml");
        write_replace(&shareable, b"x", Policy::default(), Class::Shareable).unwrap();
        assert_eq!(
            std::fs::metadata(&shareable).unwrap().permissions().mode() & 0o777,
            0o644
        );
    }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;

    #[test]
    fn scanned_lines_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"one\ntwo\n", |path| {
            let mut lines = Vec::new();
            scan_lines(path, |_, line| lines.push(line.to_string())).map_err(|why| why.to_string())?;
            assert_eq!(lines, ["one", "two"]);
            Ok(())
        });
    }

    #[test]
    fn unbounded_lines_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"one\ntwo\n", |path| {
            let read = read_lines(path).map_err(|why| why.to_string())?;
            assert_eq!(read.lines, ["one", "two"]);
            Ok(())
        });
    }

    #[test]
    fn bounded_lines_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"one\ntwo\n", |path| {
            let read = read_record_lines(path).map_err(|why| why.to_string())?;
            assert_eq!(read.lines, ["one", "two"]);
            Ok(())
        });
    }

    #[test]
    fn record_bytes_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"one\ntwo\n", |path| {
            let read = read_record_file(path).map_err(|why| why.to_string())?;
            assert_eq!(read, b"one\ntwo\n");
            Ok(())
        });
    }

    #[test]
    fn locked_updates_refuse_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"one\n", |path| {
            update(path, Policy::default(), Class::Data, |text| {
                assert_eq!(text, "one\n");
                Ok((String::from("two\n"), ()))
            }).map_err(|why| why.to_string())
        });
    }
}

#[cfg(test)]
pub(crate) mod regular_file_tests {
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    fn waits_on(pid: u32, fifo: &Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        let Ok(node) = std::fs::metadata(fifo).map(|held| (held.dev(), held.ino())) else { return false };
        let holds = std::fs::read_dir(format!("/proc/{pid}/fd")).into_iter().flatten().flatten()
            .any(|open| std::fs::metadata(open.path()).is_ok_and(|held| (held.dev(), held.ino()) == node));
        std::fs::read_dir(format!("/proc/{pid}/task")).into_iter().flatten().flatten().any(|task| {
            let channel = std::fs::read_to_string(task.path().join("wchan")).unwrap_or_default();
            matches!(channel.as_str(), "wait_for_partner" | "fifo_open")
                || (holds && matches!(channel.as_str(), "pipe_wait_readable" | "pipe_wait_writable" | "pipe_read" | "pipe_write"))
        })
    }

    pub(crate) fn check(contents: &[u8], read: impl Fn(&Path) -> Result<(), String>) {
        check_outcome(contents, |path, fifo| {
            let result = read(path);
            if fifo {
                let why = result.expect_err("a FIFO was accepted as a regular file");
                assert!(why.contains("not a regular file") && why.contains(&path.display().to_string()), "the refusal must name the non-regular path: {why}");
            } else {
                result.expect("the regular-file control was refused");
            }
        });
    }

    pub(crate) fn check_outcome(contents: &[u8], read: impl Fn(&Path, bool)) {
        check_outcome_with_output(contents, read, |_, _, _| {});
    }

    const A_READER_IS_GIVEN_UP_ON_AFTER: Duration = Duration::from_secs(120);

    pub(crate) fn check_outcome_with_output(contents: &[u8], read: impl Fn(&Path, bool), inspect: impl Fn(&Path, bool, &str)) {
        check_outcome_within(contents, read, inspect, A_READER_IS_GIVEN_UP_ON_AFTER);
    }

    fn check_outcome_within(contents: &[u8], read: impl Fn(&Path, bool), inspect: impl Fn(&Path, bool, &str), give_up_after: Duration) {
        if let Some(path) = std::env::var_os("REGULAR_READER_CHILD_PATH") {
            read(Path::new(&path), std::env::var_os("REGULAR_READER_FIFO").is_some());
            std::fs::write(Path::new(&path).with_extension("ran"), b"").unwrap();
            return;
        }
        let current = std::thread::current();
        let name = current.name().expect("a named test");
        let root = crate::storage::scratch::root().join(format!("regular-reader-{}-{}", std::process::id(), crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("record");
        for fifo in [false, true] {
            if fifo {
                std::fs::remove_file(&path).unwrap();
                use std::os::unix::ffi::OsStrExt;
                let named = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
                // SAFETY: named is terminated and remains valid throughout mkfifo.
                assert_eq!(unsafe { libc::mkfifo(named.as_ptr(), 0o600) }, 0);
            } else {
                std::fs::write(&path, contents).unwrap();
            }
            let mut command = Command::new(std::env::current_exe().unwrap());
            command.args(["--exact", name, "--nocapture"]).env("REGULAR_READER_CHILD_PATH", &path).stdout(Stdio::piped()).stderr(Stdio::piped());
            if fifo { command.env("REGULAR_READER_FIFO", "1"); } else { command.env_remove("REGULAR_READER_FIFO"); }
            let mut child = command.spawn().unwrap();
            let started = std::time::Instant::now();
            let stopped = loop {
                if child.try_wait().unwrap().is_some() { break None; }
                if fifo && waits_on(child.id(), &path) {
                    child.kill().unwrap();
                    break Some("the reader blocked on a FIFO: the kernel showed it waiting there".to_string());
                }
                if started.elapsed() >= give_up_after {
                    child.kill().unwrap();
                    break Some(format!("the reader neither finished nor showed a FIFO wait the kernel names within {} s, so it was given up on", give_up_after.as_secs()));
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            let output = child.wait_with_output().unwrap();
            if stopped.is_some() || !output.status.success() {
                std::fs::remove_dir_all(&root).unwrap();
                if let Some(why) = stopped { panic!("{why}"); }
                panic!("reader child failed: {}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            }
            let ran = path.with_extension("ran");
            if !ran.exists() {
                std::fs::remove_dir_all(&root).unwrap();
                panic!("the reader child ran no test named `{name}`, so nothing was read: {}", String::from_utf8_lossy(&output.stdout));
            }
            std::fs::remove_file(&ran).unwrap();
            inspect(&path, fifo, &String::from_utf8_lossy(&output.stderr));
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_reader_child_that_ran_no_test_is_not_counted_as_a_read() {
        let outside = std::thread::Builder::new().name("no-test-is-named-this".into()).spawn(|| {
            check_outcome(b"kept", |path, _| {
                let _ = std::fs::metadata(path);
            });
        }).unwrap();
        assert!(outside.join().is_err(), "a child that matched no test and read nothing was taken as both halves passing");
    }

    #[test]
    fn a_slow_reader_is_not_taken_for_one_blocked_on_a_fifo() {
        check_outcome(b"kept", |path, fifo| {
            if !fifo {
                std::thread::sleep(Duration::from_millis(3500));
            }
            let _ = std::fs::symlink_metadata(path);
        });
    }

    #[test]
    fn a_reader_that_waits_on_the_fifo_is_still_caught() {
        let read = || {
            check_outcome(b"kept", |path, fifo| {
                let opened = std::fs::File::open(path);
                if !fifo {
                    opened.expect("the regular-file control opens");
                }
            })
        };
        if std::env::var_os("REGULAR_READER_CHILD_PATH").is_some() {
            return read();
        }
        let caught = std::panic::catch_unwind(read);
        let why = caught.expect_err("a reader that waited on the FIFO was let through");
        let said = why.downcast_ref::<String>().cloned().or_else(|| why.downcast_ref::<&str>().map(|said| said.to_string())).unwrap_or_default();
        assert!(said.contains("blocked on a FIFO"), "the reader that waited on the FIFO was caught for another reason: {said}");
    }

    #[test]
    fn a_reader_waiting_where_the_kernel_names_no_fifo_wait_is_still_given_up_on() {
        let read = || {
            check_outcome_within(b"kept", |_, fifo| {
                if fifo {
                    let mut ends = [0; 2];
                    // SAFETY: ends has room for the two descriptors pipe writes.
                    assert_eq!(unsafe { libc::pipe(ends.as_mut_ptr()) }, 0);
                    let mut byte = [0u8; 1];
                    // SAFETY: ends[0] is the read end just made and byte has room for the one byte asked for.
                    unsafe { libc::read(ends[0], byte.as_mut_ptr().cast(), 1) };
                }
            }, |_, _, _| {}, Duration::from_secs(2))
        };
        if std::env::var_os("REGULAR_READER_CHILD_PATH").is_some() {
            return read();
        }
        let caught = std::panic::catch_unwind(read);
        let why = caught.expect_err("a reader that never finished was let through");
        let said = why.downcast_ref::<String>().cloned().or_else(|| why.downcast_ref::<&str>().map(|said| said.to_string())).unwrap_or_default();
        assert!(said.contains("given up on"), "the reader that never finished was stopped for another reason: {said}");
    }

    pub(crate) fn relocated(path: &Path, target: &Path, read: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::rename(path, target).unwrap();
        let result = read();
        std::fs::rename(target, path).unwrap();
        result.map_err(|why| why.replace(&target.display().to_string(), &path.display().to_string()))
    }
}

#[cfg(test)]
mod snapshot_destination_gate {
    use super::*;

    #[test]
    fn copying_refuses_existing_files_and_links_without_changing_their_contents() {
        let root = crate::storage::scratch::root().join(format!("copy-destination-{}", crate::session::live::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("source");
        let destination = root.join("destination");
        let target = root.join("target");
        std::fs::write(&source, b"source bytes").unwrap();
        let mut failures = Vec::new();
        for linked in [false, true] {
            std::fs::write(&target, b"kept bytes").unwrap();
            if linked { std::os::unix::fs::symlink(&target, &destination).unwrap(); }
            else { std::fs::write(&destination, b"kept bytes").unwrap(); }
            let result = copy_regular(&source, &destination);
            let held = if linked { std::fs::read(&target).unwrap() } else { std::fs::read(&destination).unwrap() };
            if !result.is_err_and(|why| why.kind() == std::io::ErrorKind::AlreadyExists) || held != b"kept bytes" {
                failures.push(linked);
            }
            std::fs::remove_file(&destination).unwrap();
        }
        std::fs::remove_dir_all(root).unwrap();
        assert!(failures.is_empty(), "copying overwrote an occupied snapshot destination; linked cases: {failures:?}");
    }

    #[test]
    fn copying_refuses_a_fifo_destination_without_waiting_for_a_reader() {
        regular_file_tests::check_outcome(b"placeholder", |path, fifo| {
            let source = path.with_file_name("source");
            std::fs::write(&source, b"source bytes").unwrap();
            if !fifo { std::fs::remove_file(path).unwrap(); }
            let result = copy_regular(&source, path);
            if fifo {
                assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
                assert!(!std::fs::symlink_metadata(path).unwrap().is_file());
            } else {
                assert_eq!(result.unwrap(), 12);
                assert_eq!(std::fs::read(path).unwrap(), b"source bytes");
            }
        });
    }
}

#[cfg(test)]
mod appending_to_a_pipe {
    #[test]
    fn write_paths_refuse_pipes_during_tail_repair() {
        super::regular_file_tests::check(b"whole\n", |path| super::cut_a_torn_tail(path).map(|_| ()).map_err(|why| { let said = why.to_string(); assert!(said.contains("FIFO"), "{said}"); said }));
    }


    use std::os::unix::fs::OpenOptionsExt;
    use std::time::Duration;

    fn pipe_at(label: &str) -> std::path::PathBuf {
        let dir = crate::storage::scratch::root().join(format!("resolute-append-pipe-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let at = dir.join("events.jsonl");
        let named = std::ffi::CString::new(at.to_string_lossy().as_bytes()).unwrap();
        // SAFETY: a valid C string and a literal mode; the call only creates a filesystem node and reports failure through its return value.
        assert_eq!(unsafe { libc::mkfifo(named.as_ptr(), 0o600) }, 0, "the control failed: no FIFO was made");
        at
    }

    #[test]
    fn an_append_to_a_pipe_is_refused_instead_of_waiting_for_a_reader() {
        let at = pipe_at("shared");
        let target = at.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(super::append_line(&target, "{\"seq\":0}", super::Policy::default()).map_err(|e| e.to_string()));
        });
        let answer = receiver.recv_timeout(Duration::from_secs(5)).expect("an append to a pipe with no reader was still waiting after 5s");
        let _ = std::fs::remove_dir_all(at.parent().unwrap());
        let why = answer.expect_err("a line was appended to a pipe");
        assert!(why.contains("not a regular file") && why.contains(&at.display().to_string()), "{why}");
    }

    #[test]
    fn an_append_to_a_pipe_with_a_reader_is_refused_too() {
        let at = pipe_at("read");
        let reader_at = at.clone();
        std::thread::spawn(move || {
            if let Ok(held) = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&reader_at) {
                std::thread::sleep(Duration::from_secs(10));
                drop(held);
            }
        });
        std::thread::sleep(Duration::from_millis(200));
        let target = at.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(super::append_line(&target, "{\"seq\":0}", super::Policy::default()).map_err(|e| e.to_string()));
        });
        let answer = receiver.recv_timeout(Duration::from_secs(5)).expect("an append to a read pipe was still waiting after 5s");
        let _ = std::fs::remove_dir_all(at.parent().unwrap());
        let why = answer.expect_err("a line was written into a pipe someone was reading");
        assert!(why.contains("not a regular file"), "{why}");
    }
}
