use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

const BLOCK: usize = 512;

pub struct Entry {
    pub path: PathBuf,
    pub is_dir: bool,
    pub mode: u32,
    pub data: Vec<u8>,
    pub link: Option<PathBuf>,
}

#[derive(Debug)]
pub enum Error {
    Io(String),
    Malformed(String),
    UnsafePath(String),
    TooLarge(u64),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(err) => write!(f, "{err}"),
            Error::Malformed(what) => write!(f, "the archive is malformed: {what}"),
            Error::UnsafePath(path) => write!(
                f,
                "the archive contains `{path}`, which would write outside the \
                 destination. Refused rather than clamped."
            ),
            Error::TooLarge(ceiling) => write!(
                f,
                "the archive unpacks to more than the {ceiling}-byte ceiling, so it \
                 was not read. A package this large is not one this installs."
            ),
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Error {
        Error::Io(err.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;

fn link_header(name: &str, mode: u32, target: &str) -> Result<[u8; BLOCK]> {
    if target.len() > 100 {
        return Err(Error::Malformed(format!(
            "`{target}` is longer than ustar's 100-byte linkname field"
        )));
    }
    let mut block = header(name, 0, mode, false)?;
    block[156] = b'1';
    block[157..157 + target.len()].copy_from_slice(target.as_bytes());
    block[148..156].fill(b' ');
    let sum: u32 = block.iter().map(|b| u32::from(*b)).sum();
    write_octal(&mut block[148..155], u64::from(sum), 6);
    block[155] = b' ';
    Ok(block)
}

fn ustar_name(name: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(name).ok()?;
    (!text.contains('\\') && split_for_ustar(text).is_some()).then_some(text)
}

fn pax_record(key: &str, value: &[u8]) -> Vec<u8> {
    let body = key.len() + value.len() + 3;
    let mut len = body + 1;
    while body + len.to_string().len() != len {
        len = body + len.to_string().len();
    }
    let mut record = format!("{len} {key}=").into_bytes();
    record.extend_from_slice(value);
    record.push(b'\n');
    record
}

fn pax_header(name: &[u8], link: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut records = pax_record("path", name);
    if let Some(link) = link {
        records.extend(pax_record("linkpath", link));
    }
    let mut block = header("././@PaxHeader", records.len() as u64, 0o644, false)?;
    block[156] = b'x';
    block[148..156].fill(b' ');
    let sum: u32 = block.iter().map(|b| u32::from(*b)).sum();
    write_octal(&mut block[148..155], u64::from(sum), 6);
    block[155] = b' ';
    let mut out = block.to_vec();
    out.extend_from_slice(&records);
    out.extend(std::iter::repeat_n(0u8, (BLOCK - records.len() % BLOCK) % BLOCK));
    Ok(out)
}

fn stand_in(name: &[u8], is_dir: bool) -> String {
    let text = String::from_utf8_lossy(name);
    let last: String = text
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_graphic() && *c != '\\')
        .take(90)
        .collect();
    let last = if last.is_empty() { "member".to_string() } else { last };
    if is_dir { format!("{last}/") } else { last }
}

fn member_header(name: &[u8], size: u64, mode: u32, is_dir: bool) -> Result<Vec<u8>> {
    if let Some(text) = ustar_name(name) {
        return Ok(header(text, size, mode, is_dir)?.to_vec());
    }
    let mut out = pax_header(name, None)?;
    out.extend_from_slice(&header(&stand_in(name, is_dir), size, mode, is_dir)?);
    Ok(out)
}

fn link_member(name: &[u8], mode: u32, target: &[u8]) -> Result<Vec<u8>> {
    if let (Some(text), Some(onto)) = (ustar_name(name), ustar_name(target))
        && onto.len() <= 100
    {
        return Ok(link_header(text, mode, onto)?.to_vec());
    }
    let mut out = pax_header(name, Some(target))?;
    out.extend_from_slice(&link_header(&stand_in(name, false), mode, "")?);
    Ok(out)
}

fn split_for_ustar(name: &str) -> Option<(&str, &str)> {
    if name.len() <= 100 {
        return Some(("", name));
    }
    name.match_indices('/')
        .map(|(at, _)| at)
        .find(|at| *at <= 155 && name.len() - at - 1 <= 100 && at + 1 < name.len())
        .map(|at| (&name[..at], &name[at + 1..]))
}

fn header(name: &str, size: u64, mode: u32, is_dir: bool) -> Result<[u8; BLOCK]> {
    let Some((prefix, rest)) = split_for_ustar(name) else {
        return Err(Error::Malformed(format!(
            "`{name}` does not fit ustar's name fields: 155 bytes of directory and 100 \
             of name, split at a slash"
        )));
    };
    let mut block = [0u8; BLOCK];
    block[..rest.len()].copy_from_slice(rest.as_bytes());
    block[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
    write_octal(&mut block[100..108], u64::from(mode & 0o7777), 7);
    write_octal(&mut block[108..116], 0, 7);
    write_octal(&mut block[116..124], 0, 7);
    write_octal(&mut block[124..136], size, 11);
    write_octal(&mut block[136..148], 0, 11);
    block[148..156].fill(b' ');
    block[156] = if is_dir { b'5' } else { b'0' };
    block[257..262].copy_from_slice(b"ustar");
    block[263..265].copy_from_slice(b"00");
    let sum: u32 = block.iter().map(|b| u32::from(*b)).sum();
    write_octal(&mut block[148..155], u64::from(sum), 6);
    block[155] = b' ';
    Ok(block)
}

fn write_octal(field: &mut [u8], value: u64, digits: usize) {
    let text = format!("{value:0>digits$o}");
    let bytes = text.as_bytes();
    let take = bytes.len().min(digits);
    field[..take].copy_from_slice(&bytes[bytes.len() - take..]);
    if digits < field.len() {
        field[digits] = 0;
    }
}

#[cfg(test)]
fn write_dir_substituting<W: Write>(
    root: &Path,
    out: W,
    keep: &dyn Fn(&Path) -> bool,
    instead: &dyn Fn(&Path) -> Option<Vec<u8>>,
) -> Result<Vec<PathBuf>> {
    write_dir_checked(root, out, keep, instead, &|_, _| Ok(()))
}

pub fn write_dir_checked<W: Write>(
    root: &Path,
    out: W,
    keep: &dyn Fn(&Path) -> bool,
    instead: &dyn Fn(&Path) -> Option<Vec<u8>>,
    check: &dyn Fn(&Path, &[u8]) -> Result<()>,
) -> Result<Vec<PathBuf>> {
    use std::os::unix::fs::OpenOptionsExt;
    let directory = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(root)?;
    let mut encoder = flate2::write::GzEncoder::new(out, flate2::Compression::default());
    let mut written = Vec::new();
    let mut seen = std::collections::HashMap::new();
    walk(
        root,
        root,
        &directory,
        &mut encoder,
        keep,
        instead,
        check,
        &mut written,
        &mut seen,
    )?;
    encoder.write_all(&[0u8; BLOCK * 2])?;
    encoder.finish()?;
    Ok(written)
}

fn export_directory_path(directory: &std::fs::File) -> PathBuf {
    use std::os::fd::AsRawFd;
    PathBuf::from(format!("/proc/{}/fd/{}", std::process::id(), directory.as_raw_fd()))
}

fn open_export_directory(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(path)
}

fn open_export_file(path: &Path, checked: &std::fs::Metadata) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    let opened = file.metadata()?;
    if !opened.is_file() || inode_of(&opened) != inode_of(checked) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "The archive member changed after it was checked. Nothing was copied."));
    }
    Ok(file)
}

fn read_export_file(path: &Path, checked: &std::fs::Metadata) -> std::io::Result<Vec<u8>> {
    let mut file = open_export_file(path, checked)?;
    let mut data = Vec::new();
    file.read_to_end(&mut data)?;
    Ok(data)
}

type Inode = (u64, u64);

#[allow(clippy::too_many_arguments)]
fn walk<W: Write>(
    root: &Path,
    dir: &Path,
    directory: &std::fs::File,
    out: &mut W,
    keep: &dyn Fn(&Path) -> bool,
    instead: &dyn Fn(&Path) -> Option<Vec<u8>>,
    check: &dyn Fn(&Path, &[u8]) -> Result<()>,
    written: &mut Vec<PathBuf>,
    seen: &mut std::collections::HashMap<Inode, Vec<u8>>,
) -> Result<()> {
    let held = export_directory_path(directory);
    let mut entries: Vec<_> = match std::fs::read_dir(&held) {
        Ok(reader) => reader
            .map(|entry| entry.map(|entry| dir.join(entry.file_name())))
            .collect::<std::io::Result<Vec<_>>>()?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound && dir != root => return Ok(()),
        Err(err) => {
            return Err(Error::Io(format!(
                "Export refused: `{}` could not be read ({err}). Nothing was exported.",
                dir.display()
            )));
        }
    };
    entries.sort();
    for path in entries {
        let Ok(relative) = path.strip_prefix(root) else {
            continue;
        };
        if !keep(relative) {
            continue;
        }
        let source = held.join(path.file_name().ok_or_else(|| Error::Io("Export member has no file name".into()))?);
        let meta = match std::fs::symlink_metadata(&source) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(Error::Io(err.to_string())),
        };
        if std::os::unix::fs::FileTypeExt::is_socket(&meta.file_type()) {
            continue;
        }
        if !meta.is_file() && !meta.is_dir() {
            if meta.file_type().is_symlink() && std::fs::metadata(&source).is_ok_and(|target| target.is_dir()) {
                let store = relative.to_str().and_then(crate::storage::stores::Store::parse).map(|store| format!(", or leave it where it is and name it with `stores.{}` in your configuration, which export follows", store.key())).unwrap_or_default();
                return Err(Error::Io(format!("Export refused: `{0}` is a symbolic link to a folder. Move the folder itself to `{0}`{store}. Nothing was exported.", relative.display())));
            }
            let kind = if meta.file_type().is_symlink() { "a symbolic link" } else { "neither a regular file nor a directory" };
            return Err(Error::Io(format!("Export refused: `{}` is {kind}. Replace it with the file itself before exporting. Nothing was exported.", relative.display())));
        }
        check(relative, &[])?;
        let name = name_bytes(relative);
        if meta.is_dir() {
            let child = match open_export_directory(&source) {
                Ok(child) => child,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => return Err(err.into()),
            };
            if inode_of(&child.metadata()?) != inode_of(&meta) {
                return Err(Error::Io(format!("Export refused: `{}` changed after it was checked. Nothing was exported.", relative.display())));
            }
            let mut slashed = name.clone();
            slashed.push(b'/');
            out.write_all(&member_header(&slashed, 0, mode_of(&meta), true)?)?;
            written.push(relative.to_path_buf());
            walk(root, &path, &child, out, keep, instead, check, written, seen)?;
        } else if meta.is_file() {
            if let Some(data) = instead(relative) {
                check(relative, &data)?;
                out.write_all(&member_header(&name, data.len() as u64, mode_of(&meta), false)?)?;
                out.write_all(&data)?;
                let padding = (BLOCK - data.len() % BLOCK) % BLOCK;
                out.write_all(&vec![0u8; padding])?;
                written.push(relative.to_path_buf());
                continue;
            }
            let data = match read_export_file(&source, &meta) {
                Ok(data) => data,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => return Err(Error::Io(err.to_string())),
            };
            check(relative, &data)?;
            if links_of(&meta) > 1 {
                let id = inode_of(&meta);
                if let Some(first) = seen.get(&id) {
                    out.write_all(&link_member(&name, mode_of(&meta), first)?)?;
                    written.push(relative.to_path_buf());
                    continue;
                }
                seen.insert(id, name.clone());
            }
            out.write_all(&member_header(&name, data.len() as u64, mode_of(&meta), false)?)?;
            out.write_all(&data)?;
            let padding = (BLOCK - data.len() % BLOCK) % BLOCK;
            out.write_all(&vec![0u8; padding])?;
            written.push(relative.to_path_buf());
        }
    }
    Ok(())
}

#[cfg(unix)]
fn name_bytes(relative: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    relative.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn name_bytes(relative: &Path) -> Vec<u8> {
    relative.to_string_lossy().replace('\\', "/").into_bytes()
}

#[cfg(unix)]
fn path_of_bytes(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
fn path_of_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

fn pax_records(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    let mut records = Vec::new();
    let mut at = 0;
    while at < data.len() {
        let space = data[at..]
            .iter()
            .position(|b| *b == b' ')
            .ok_or_else(|| Error::Malformed("an extended header record has no length".into()))?;
        let len: usize = std::str::from_utf8(&data[at..at + space])
            .ok()
            .and_then(|digits| digits.parse().ok())
            .filter(|len| *len > space + 1 && at + len <= data.len())
            .ok_or_else(|| Error::Malformed("an extended header record has an unreadable length".into()))?;
        let record = &data[at + space + 1..at + len];
        let record = record.strip_suffix(b"\n").unwrap_or(record);
        let equals = record
            .iter()
            .position(|b| *b == b'=')
            .ok_or_else(|| Error::Malformed("an extended header record has no `=`".into()))?;
        records.push((
            String::from_utf8_lossy(&record[..equals]).into_owned(),
            record[equals + 1..].to_vec(),
        ));
        at += len;
    }
    Ok(records)
}

#[cfg(unix)]
fn mode_of(meta: &std::fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode()
}

#[cfg(not(unix))]
fn mode_of(meta: &std::fs::Metadata) -> u32 {
    if meta.is_dir() { 0o755 } else { 0o644 }
}

pub const UNPACKED_CEILING: u64 = 4 * 1024 * 1024 * 1024;

pub fn safe_mode(mode: u32) -> u32 {
    mode & 0o0777 & !0o0022
}

pub fn read<R: Read>(input: R) -> Result<Vec<Entry>> {
    read_within(input, UNPACKED_CEILING)
}

pub fn read_within<R: Read>(input: R, ceiling: u64) -> Result<Vec<Entry>> {
    read_members(input, ceiling, false)
}

fn read_members<R: Read>(input: R, ceiling: u64, strict: bool) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    each_member(input, ceiling, strict, &mut |member, data| {
        let mut bytes = Vec::new();
        data.read_to_end(&mut bytes)?;
        entries.push(Entry { path: member.path.clone(), is_dir: member.is_dir, mode: member.mode, data: bytes, link: member.link.clone() });
        Ok(())
    })?;
    Ok(entries)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Member {
    pub path: PathBuf,
    pub is_dir: bool,
    pub mode: u32,
    pub link: Option<PathBuf>,
    pub size: u64,
}

const EXTENDED_HEADER_LIMIT: u64 = 1024 * 1024;

pub(crate) struct Within<R> {
    inner: R,
    left: u64,
    exceeded: bool,
}

impl<R> Within<R> {
    pub(crate) fn new(inner: R, ceiling: u64) -> Self {
        Self { inner, left: ceiling, exceeded: false }
    }
}

impl<R: Read> Read for Within<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.left == 0 {
            let mut probe = [0u8; 1];
            if self.inner.read(&mut probe)? == 0 {
                return Ok(0);
            }
            self.exceeded = true;
            return Err(std::io::Error::new(std::io::ErrorKind::FileTooLarge, "the archive unpacks to more than its ceiling"));
        }
        let wanted = buf.len().min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let got = self.inner.read(&mut buf[..wanted])?;
        self.left -= got as u64;
        Ok(got)
    }
}

pub(crate) fn each_member<R: Read>(input: R, ceiling: u64, strict: bool, each: &mut dyn FnMut(&Member, &mut dyn Read) -> Result<()>) -> Result<()> {
    let mut reader = Within { inner: flate2::read::GzDecoder::new(input), left: ceiling, exceeded: false };
    let walked = walk_members(&mut reader, strict, each);
    if reader.exceeded {
        return Err(Error::TooLarge(ceiling));
    }
    walked
}

fn filled(reader: &mut dyn Read, buf: &mut [u8]) -> Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match reader.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(read) => got += read,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(got)
}

fn skipped(reader: &mut dyn Read, count: u64) -> Result<u64> {
    Ok(std::io::copy(&mut (&mut *reader).take(count), &mut std::io::sink())?)
}

fn padding(size: u64) -> u64 {
    size.div_ceil(BLOCK as u64) * BLOCK as u64 - size
}

fn ended(strict: bool) -> Result<()> {
    match strict {
        true => Err(Error::Malformed("the archive has no complete end marker. Nothing was restored.".into())),
        false => Ok(()),
    }
}

fn walk_members(reader: &mut dyn Read, strict: bool, each: &mut dyn FnMut(&Member, &mut dyn Read) -> Result<()>) -> Result<()> {
    let mut block = [0u8; BLOCK];
    let mut named: Option<Vec<u8>> = None;
    let mut linked: Option<Vec<u8>> = None;
    loop {
        if filled(reader, &mut block)? < BLOCK {
            return ended(strict);
        }
        if block.iter().all(|b| *b == 0) {
            let mut rest = [0u8; 8 * BLOCK];
            let mut trailing = 0u64;
            let mut all_zero = true;
            loop {
                let got = filled(reader, &mut rest)?;
                trailing += got as u64;
                all_zero &= rest[..got].iter().all(|byte| *byte == 0);
                if got < rest.len() {
                    break;
                }
            }
            if trailing < BLOCK as u64 || !all_zero {
                return ended(strict);
            }
            return Ok(());
        }
        if &block[257..262] != b"ustar" {
            return Err(Error::Malformed("a header is not ustar".into()));
        }
        verify_checksum(&block)?;
        let name = match field(&block[345..500]) {
            prefix if prefix.is_empty() => field(&block[..100]),
            prefix => format!("{prefix}/{}", field(&block[..100])),
        };
        let mode = u32::from_str_radix(&field(&block[100..108]), 8).unwrap_or(0o644);
        let size = u64::from_str_radix(&field(&block[124..136]), 8)
            .map_err(|_| Error::Malformed(format!("`{name}` has an unreadable size")))?;
        if matches!(block[156], b'x' | b'g') {
            if size > EXTENDED_HEADER_LIMIT {
                return Err(Error::Malformed(format!("an extended header is larger than {EXTENDED_HEADER_LIMIT} bytes")));
            }
            let mut body = Vec::new();
            (&mut *reader).take(size).read_to_end(&mut body)?;
            if (body.len() as u64) < size {
                return Err(Error::Malformed("an extended header is truncated".into()));
            }
            let records = match pax_records(&body) {
                Ok(records) => records,
                Err(err) if strict => return Err(err),
                Err(_) => Vec::new(),
            };
            if block[156] == b'x' {
                for (key, value) in records {
                    match key.as_str() {
                        "path" => named = Some(value),
                        "linkpath" => linked = Some(value),
                        _ => {}
                    }
                }
            }
            if skipped(reader, padding(size))? < padding(size) {
                return ended(strict);
            }
            continue;
        }
        let (named, linked) = (named.take(), linked.take());
        let name_path = match &named {
            Some(raw) => {
                let trimmed = raw.strip_suffix(b"/").unwrap_or(raw);
                path_of_bytes(trimmed)
            }
            None => PathBuf::from(name.trim_end_matches('/')),
        };
        let is_dir = block[156] == b'5'
            || named.as_ref().map_or(name.ends_with('/'), |raw| raw.ends_with(b"/"));
        if !INSTALLABLE_KINDS.contains(&block[156]) {
            if strict {
                let kind = if block[156] == b'2' { "a symbolic link" } else { "an unsupported member type" };
                return Err(Error::Malformed(format!("`{name}` is {kind}. Import accepts regular files, directories and internal hard links. Nothing was restored.")));
            }
            let whole = size + padding(size);
            if skipped(reader, whole)? < whole {
                return ended(strict);
            }
            continue;
        }
        let link = match (block[156], linked) {
            (b'1', Some(raw)) => Some(safe(path_of_bytes(&raw))?),
            (b'1', None) => Some(safe_path(&field(&block[157..257]))?),
            _ => None,
        };
        let held = if is_dir { 0 } else { size };
        let member = Member { path: safe(name_path)?, is_dir, mode, link, size: held };
        let mut data = (&mut *reader).take(held);
        each(&member, &mut data)?;
        skipped(&mut data, u64::MAX)?;
        if data.limit() != 0 {
            return Err(Error::Malformed(format!("`{name}` is truncated")));
        }
        let rest = size - held + padding(size);
        if skipped(reader, rest)? < rest {
            return ended(strict);
        }
    }
}

pub const INSTALLABLE_KINDS: &[u8] = b"015\0";

fn verify_checksum(block: &[u8]) -> Result<()> {
    let claimed = u32::from_str_radix(field(&block[148..156]).trim(), 8)
        .map_err(|_| Error::Malformed("a checksum field is not octal".into()))?;
    let mut copy = [0u8; BLOCK];
    copy.copy_from_slice(block);
    copy[148..156].fill(b' ');
    let actual: u32 = copy.iter().map(|b| u32::from(*b)).sum();
    if actual != claimed {
        return Err(Error::Malformed(
            "a header checksum does not match its contents".into(),
        ));
    }
    Ok(())
}

fn field(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn safe_path(name: &str) -> Result<PathBuf> {
    safe(PathBuf::from(name))
}

fn safe(path: PathBuf) -> Result<PathBuf> {
    for component in path.components() {
        match component {
            Component::Normal(_) => {}
            _ => return Err(Error::UnsafePath(path.display().to_string())),
        }
    }
    if path.as_os_str().is_empty() {
        return Err(Error::UnsafePath(path.display().to_string()));
    }
    Ok(path)
}

pub const INCOMPLETE_RESTORE: &str = ".import-incomplete";

pub(crate) struct RecordDigest(ring::digest::Context);

impl RecordDigest {
    pub(crate) fn new() -> Self {
        Self(ring::digest::Context::new(&ring::digest::SHA256))
    }

    pub(crate) fn begin_member(&mut self, path: &Path, data_len: u64) {
        use std::os::unix::ffi::OsStrExt;
        let name = path.as_os_str().as_bytes();
        self.0.update(&(name.len() as u64).to_le_bytes());
        self.0.update(name);
        self.0.update(&data_len.to_le_bytes());
    }

    pub(crate) fn data(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub(crate) fn end_member(&mut self, is_dir: bool, mode: u32, link: Option<&Path>) {
        use std::os::unix::ffi::OsStrExt;
        self.0.update(&[u8::from(is_dir)]);
        self.0.update(&mode.to_le_bytes());
        self.0.update(&[u8::from(link.is_some())]);
        if let Some(link) = link {
            let bytes = link.as_os_str().as_bytes();
            self.0.update(&(bytes.len() as u64).to_le_bytes());
            self.0.update(bytes);
        }
    }

    pub(crate) fn finish(self, source: &RestoreSource) -> String {
        let fingerprint: String = self.0.finish().as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
        match source {
            RestoreSource::Import => format!("Import incomplete: this directory may contain only part of the archive. {}\nSource: import\nArchive contents: {fingerprint}\n", source.how_to_finish()),
            RestoreSource::Backup { snapshot, folder } => format!("Restore incomplete: this directory may contain only part of backup snapshot {snapshot}. {}\nSource: backup restore {snapshot}{}\nArchive contents: {fingerprint}\n", source.how_to_finish(), folder.as_deref().and_then(quoted_folder).map(|quoted| format!(" --folder {quoted}")).unwrap_or_default()),
        }
    }
}

pub enum RestoreSource {
    Import,
    Backup { snapshot: String, folder: Option<PathBuf> },
}

impl RestoreSource {
    pub fn how_to_finish(&self) -> String {
        match self {
            Self::Import => "Finish it with `resolute import <the same archive> --force`, or restore into an empty directory.".to_string(),
            Self::Backup { snapshot, folder } => match folder.as_deref().and_then(quoted_folder) {
                Some(quoted) => format!("Finish it by running `resolute backup restore {snapshot} --folder {quoted}` again, with the same `--into` if the first run named it; it takes up where the restore stopped."),
                None => format!("Finish it by running `resolute backup restore {snapshot}` again, with the same `--folder` and `--into` if the first run named them; it takes up where the restore stopped."),
            },
        }
    }

    fn what_is_partial(&self) -> &'static str {
        match self {
            Self::Import => "Import",
            Self::Backup { .. } => "Restore",
        }
    }
}

fn quoted_folder(folder: &Path) -> Option<String> {
    folder.to_str().filter(|text| !text.is_empty() && !text.chars().any(char::is_control)).map(crate::cli::shell_quote)
}

fn unquoted_folder(quoted: &str) -> Option<PathBuf> {
    let mut text = String::new();
    let mut rest = quoted.strip_prefix('\'')?;
    loop {
        let (said, after) = rest.split_once('\'')?;
        text.push_str(said);
        if after.is_empty() {
            break;
        }
        rest = after.strip_prefix("\\''")?;
        text.push('\'');
    }
    Some(PathBuf::from(text)).filter(|folder| quoted_folder(folder).as_deref() == Some(quoted))
}

const MARKER_READ_LIMIT: u64 = 16 * 1024;

fn recorded_source(recorded: &str) -> Option<RestoreSource> {
    let said = recorded.lines().find_map(|line| line.strip_prefix("Source: "))?;
    if said == "import" {
        return Some(RestoreSource::Import);
    }
    let named = said.strip_prefix("backup restore ")?;
    let (snapshot, folder) = match named.split_once(" --folder ") {
        Some((snapshot, quoted)) => (snapshot, unquoted_folder(quoted)),
        None => (named, None),
    };
    (!snapshot.is_empty() && snapshot.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'-')).then(|| RestoreSource::Backup { snapshot: snapshot.to_string(), folder })
}

pub fn how_to_finish_the_restore_recorded_at(marker: &Path) -> String {
    let recorded = crate::security::outbound::read_text_within(marker, MARKER_READ_LIMIT).unwrap_or_default();
    match recorded_source(&recorded) {
        Some(source) => source.how_to_finish(),
        None => "Finish it with the command that started it: `resolute import <the same archive> --force` for an import, or `resolute backup restore <the same snapshot>` for a backup restore; or restore into an empty directory.".to_string(),
    }
}

pub(crate) fn the_marker_records_this_backup_restore(marker: &Path, record: &str) -> bool {
    let recorded = crate::security::outbound::read_text_within(marker, MARKER_READ_LIMIT).unwrap_or_default();
    let contents = |text: &str| text.lines().find(|line| line.starts_with("Archive contents: ")).map(str::to_string);
    let snapshot = |text: &str| match recorded_source(text) {
        Some(RestoreSource::Backup { snapshot, .. }) => Some(snapshot),
        _ => None,
    };
    snapshot(&recorded).is_some() && snapshot(&recorded) == snapshot(record) && contents(&recorded).is_some() && contents(&recorded) == contents(record)
}

pub(crate) fn incomplete_restore_record(entries: &[Entry]) -> String {
    let mut digest = RecordDigest::new();
    for entry in entries {
        digest.begin_member(&entry.path, entry.data.len() as u64);
        digest.data(&entry.data);
        digest.end_member(entry.is_dir, entry.mode, entry.link.as_deref());
    }
    digest.finish(&RestoreSource::Import)
}

pub(crate) const KEPT_FOR_REVIEW_LIMIT: u64 = 16 * 1024 * 1024;

pub(crate) struct Survey {
    pub entries: Vec<Entry>,
    contents: Vec<Vec<u8>>,
    record: String,
}

fn content_of(data: &mut dyn Read, digest: &mut RecordDigest, each: &mut dyn FnMut(&[u8]) -> std::io::Result<()>) -> std::io::Result<Vec<u8>> {
    let mut content = ring::digest::Context::new(&ring::digest::SHA256);
    digested(data, digest, &mut |bytes| { content.update(bytes); each(bytes) })?;
    Ok(content.finish().as_ref().to_vec())
}

pub(crate) fn survey_import<R: Read>(input: R, dest: &Path, leave: &dyn Fn(&Member) -> bool, keep: &dyn Fn(&Member) -> bool) -> Result<Survey> {
    let mut validator = RestoreValidator::new(dest, false);
    let mut digest = RecordDigest::new();
    let mut entries = Vec::new();
    let mut contents = Vec::new();
    each_member(input, UNPACKED_CEILING, true, &mut |member, data| {
        if leave(member) {
            return Ok(());
        }
        validator.check(&member.path, member.link.as_deref(), member.is_dir)?;
        let kept = !member.is_dir && keep(member);
        if kept && member.size > KEPT_FOR_REVIEW_LIMIT {
            return Err(Error::Malformed(format!("`{}` is {} bytes, more than the {KEPT_FOR_REVIEW_LIMIT} bytes import reads to say what it would run. Nothing was restored.", member.path.display(), member.size)));
        }
        digest.begin_member(&member.path, member.size);
        let mut held = Vec::new();
        contents.push(content_of(data, &mut digest, &mut |bytes| { if kept { held.extend_from_slice(bytes); } Ok(()) })?);
        digest.end_member(member.is_dir, member.mode, member.link.as_deref());
        entries.push(Entry { path: member.path.clone(), is_dir: member.is_dir, mode: member.mode, data: held, link: member.link.clone() });
        Ok(())
    })?;
    Ok(Survey { entries, contents, record: digest.finish(&RestoreSource::Import) })
}

fn digested(data: &mut dyn Read, digest: &mut RecordDigest, each: &mut dyn FnMut(&[u8]) -> std::io::Result<()>) -> std::io::Result<()> {
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let got = match data.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(got) => got,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        digest.data(&chunk[..got]);
        each(&chunk[..got])?;
    }
}

pub(crate) fn restore_surveyed<R: Read>(input: R, dest: &Path, survey: &Survey, leave: &dyn Fn(&Member) -> bool) -> Result<usize> {
    validate_restore(&survey.entries, dest)?;
    #[cfg(test)]
    let mut run = StreamingRestore::begin(dest, &survey.record, &RestoreSource::Import, false, &|| {})?;
    #[cfg(not(test))]
    let mut run = StreamingRestore::begin(dest, &survey.record, &RestoreSource::Import, false)?;
    let mut digest = RecordDigest::new();
    let mut surveyed = survey.entries.iter().zip(&survey.contents);
    let changed = |what: String| Error::Malformed(format!("the archive changed while it was imported: {what} is not what was checked before anything was written. `{}` records the incomplete import. Import the archive again once nothing is writing to it.", dest.join(INCOMPLETE_RESTORE).display()));
    each_member(input, UNPACKED_CEILING, true, &mut |member, data| {
        if leave(member) {
            return Ok(());
        }
        let Some((_, expected)) = surveyed.next().filter(|(entry, _)| entry.path == member.path && entry.is_dir == member.is_dir && entry.mode == member.mode && entry.link == member.link) else {
            return Err(changed(format!("`{}`", member.path.display())));
        };
        digest.begin_member(&member.path, member.size);
        run.member(&member.path, member.link.as_deref(), member.mode, member.is_dir, &mut |file| {
            let found = content_of(data, &mut digest, &mut |bytes| file.write_all(bytes))?;
            match &found == expected {
                true => Ok(()),
                false => Err(std::io::Error::other(format!("the archive changed while it was imported: `{}` is not what was checked before anything was written, so it was not put in place", member.path.display()))),
            }
        })?;
        digested(data, &mut digest, &mut |_| Ok(()))?;
        digest.end_member(member.is_dir, member.mode, member.link.as_deref());
        Ok(())
    })?;
    if surveyed.next().is_some() || digest.finish(&RestoreSource::Import) != survey.record {
        return Err(changed("what it holds".to_string()));
    }
    run.finish()
}

pub fn validate_restore(entries: &[Entry], dest: &Path) -> Result<()> {
    validate_restore_members(entries, dest, false)
}

fn validate_restore_members(entries: &[Entry], dest: &Path, existing_links: bool) -> Result<()> {
    let mut validator = RestoreValidator::new(dest, existing_links);
    for entry in entries {
        validator.check(&entry.path, entry.link.as_deref(), entry.is_dir)?;
    }
    Ok(())
}

pub(crate) struct RestoreValidator<'a> {
    dest: &'a Path,
    existing_links: bool,
    files: std::collections::HashSet<PathBuf>,
}

impl<'a> RestoreValidator<'a> {
    pub(crate) fn new(dest: &'a Path, existing_links: bool) -> Self {
        Self { dest, existing_links, files: std::collections::HashSet::new() }
    }

    pub(crate) fn check(&mut self, path: &Path, link: Option<&Path>, is_dir: bool) -> Result<()> {
        let dest = self.dest;
        safe(path.to_path_buf())?;
        if let Some(link) = link { safe(link.to_path_buf())?; }
        if path == Path::new(INCOMPLETE_RESTORE) {
            return Err(Error::Malformed(format!("this archive carries `{INCOMPLETE_RESTORE}`, which records an import that was never finished, so the data root it was made from is incomplete. Nothing was restored. Finish that import where the archive was made, then export again.")));
        }
        if let Some(link) = link
            && !self.existing_links && !self.files.contains(link) {
                return Err(Error::Malformed(format!("`{}` links to `{}`, which is not an earlier file in this archive. Nothing was restored.", path.display(), link.display())));
            }
        for parent in path.ancestors().skip(1) {
            if self.files.contains(parent) {
                return Err(Error::Malformed(format!("`{}` needs `{}` to be a directory, but the archive declares a file. Nothing was restored.", path.display(), parent.display())));
            }
        }
        if !is_dir && !self.files.insert(path.to_path_buf()) {
            return Err(Error::Malformed(format!("`{}` appears more than once. Nothing was restored.", path.display())));
        }
        let target = dest.join(path);
        for walked in target.ancestors().take_while(|walked| *walked != dest) {
            match std::fs::symlink_metadata(walked) {
                Ok(meta) if meta.file_type().is_symlink() || (!meta.is_dir() && (walked != target || is_dir)) || (walked == target && !is_dir && !meta.is_file()) => {
                    return Err(Error::Io(format!("`{}` is not the required regular file or directory. Nothing was restored. Move it aside before importing.", walked.display())));
                }
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(Error::Io(format!("`{}` cannot be used for this restore: {err}. Nothing was restored.", walked.display()))),
            }
        }
        Ok(())
    }
}

pub fn restore(entries: &[Entry], dest: &Path) -> Result<usize> {
    #[cfg(test)]
    { restore_checked(entries, dest, &|| {}) }
    #[cfg(not(test))]
    { restore_checked(entries, dest) }
}

fn restore_checked(entries: &[Entry], dest: &Path, #[cfg(test)] checked: &dyn Fn()) -> Result<usize> {
    #[cfg(test)]
    { restore_members(entries, dest, checked, false) }
    #[cfg(not(test))]
    { restore_members(entries, dest, false) }
}

#[cfg(test)]
pub(crate) fn restore_with_modes(entries: &[Entry], dest: &Path) -> Result<usize> {
    #[cfg(test)]
    { restore_members(entries, dest, &|| {}, true) }
    #[cfg(not(test))]
    { restore_members(entries, dest, true) }
}
fn restore_members(entries: &[Entry], dest: &Path, #[cfg(test)] checked: &dyn Fn(), keep_modes: bool) -> Result<usize> {
    validate_restore(entries, dest)?;
    #[cfg(test)]
    let mut run = StreamingRestore::begin(dest, &incomplete_restore_record(entries), &RestoreSource::Import, keep_modes, checked)?;
    #[cfg(not(test))]
    let mut run = StreamingRestore::begin(dest, &incomplete_restore_record(entries), &RestoreSource::Import, keep_modes)?;
    for entry in entries {
        run.member(&entry.path, entry.link.as_deref(), entry.mode, entry.is_dir, &mut |file| file.write_all(&entry.data))?;
    }
    run.finish()
}

pub(crate) struct StreamingRestore<'a> {
    dest: &'a Path,
    directory: std::fs::File,
    marker: PathBuf,
    partial: &'static str,
    how_to_finish: String,
    keep_modes: bool,
    count: usize,
    directories: Vec<(PathBuf, u32)>,
}

impl<'a> StreamingRestore<'a> {
    pub(crate) fn begin(dest: &'a Path, record: &str, source: &RestoreSource, keep_modes: bool, #[cfg(test)] checked: &dyn Fn()) -> Result<Self> {
        let directory = restore_directory(dest)?;
        let root = export_directory_path(&directory);
        #[cfg(test)]
        checked();
        let marker = root.join(INCOMPLETE_RESTORE);
        super::atomic::write_replace(&marker, record.as_bytes(), super::perms::Policy::default(), super::perms::Class::Data)?;
        Ok(Self { dest, directory, marker, partial: source.what_is_partial(), how_to_finish: source.how_to_finish(), keep_modes, count: 0, directories: Vec::new() })
    }

    pub(crate) fn member(&mut self, path: &Path, link: Option<&Path>, mode: u32, is_dir: bool, fill: &mut dyn FnMut(&mut dyn Write) -> std::io::Result<()>) -> Result<()> {
        let held = restore_target(&self.directory, path)?;
        let target = &held.path;
        let result = if is_dir {
            match std::fs::create_dir(target) {
                Ok(()) => Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => open_export_directory(target).map(|_| ()),
                Err(err) => Err(err),
            }
        } else {
            let mut copy_of_the_linked = None;
            if let Some(source) = link {
                let source = restore_target(&self.directory, source)?;
                let meta = std::fs::symlink_metadata(&source.path)?;
                copy_of_the_linked = Some(open_export_file(&source.path, &meta));
            }
            let shown = self.dest.join(path);
            let mut fill_member = |file: &mut std::fs::File| {
                let mut reserved = crate::sandbox::disk::ReservedWrites { into: file, at: &shown, free_at_start: None };
                match &mut copy_of_the_linked {
                    Some(Ok(source)) => std::io::copy(source, &mut reserved).map(|_| ()),
                    Some(Err(err)) => Err(std::io::Error::new(err.kind(), err.to_string())),
                    None => fill(&mut reserved),
                }
            };
            if self.keep_modes { super::atomic::write_replace_with_mode_filled(target, mode, &mut fill_member) }
            else { super::atomic::write_replace_filled(target, super::perms::Policy::new(0o600 | (mode & 0o100)), super::perms::Class::Data, &mut fill_member) }
        };
        if let Err(err) = result {
            return Err(Error::Io(format!("{} is partial: {} files restored; `{}` failed: {err}. `{}` records the incomplete restore. {}", self.partial, self.count, self.dest.join(path).display(), self.dest.join(INCOMPLETE_RESTORE).display(), self.how_to_finish)));
        }
        if is_dir { self.directories.push((path.to_path_buf(), mode)); } else { self.count += 1; }
        Ok(())
    }

    pub(crate) fn finish(self) -> Result<usize> {
        if self.keep_modes {
            use std::os::unix::fs::PermissionsExt;
            for (path, mode) in self.directories.iter().rev() {
                let held = restore_target(&self.directory, path)?;
                open_export_directory(&held.path)?.set_permissions(std::fs::Permissions::from_mode(*mode))?;
            }
        }
        std::fs::remove_file(&self.marker).map_err(|err| Error::Io(format!("All {} files were written, but the incomplete-restore marker `{}` could not be removed: {err}. Check the restored files before removing the marker.", self.count, self.dest.join(INCOMPLETE_RESTORE).display())))?;
        self.directory.sync_all()?;
        Ok(self.count)
    }
}

struct RestoreTarget {
    _directory: std::fs::File,
    path: PathBuf,
}

fn restore_directory(dest: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let named = dest.ancestors().find(|path| path.as_os_str().is_empty() || path.is_dir()).unwrap_or(Path::new(""));
    let mut directory = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY).open(if named.as_os_str().is_empty() { Path::new(".") } else { named })?;
    for component in dest.strip_prefix(named).unwrap_or(dest).components() {
        let name = match component {
            Component::RootDir | Component::CurDir => continue,
            Component::Normal(name) => name,
            _ => return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "The restore directory must not traverse its parents.")),
        };
        let child = export_directory_path(&directory).join(name);
        match std::fs::create_dir(&child) {
            Ok(()) => {},
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {},
            Err(err) => return Err(err),
        }
        directory = open_export_directory(&child)?;
    }
    Ok(directory)
}

fn restore_target(root: &std::fs::File, relative: &Path) -> Result<RestoreTarget> {
    safe(relative.to_path_buf())?;
    let mut directory = root.try_clone()?;
    let mut components = relative.components().peekable();
    while let Some(Component::Normal(name)) = components.next() {
        let child = export_directory_path(&directory).join(name);
        if components.peek().is_none() {
            return Ok(RestoreTarget { _directory: directory, path: child });
        }
        match std::fs::create_dir(&child) {
            Ok(()) => {},
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {},
            Err(err) => return Err(err.into()),
        }
        directory = open_export_directory(&child)?;
    }
    Err(Error::UnsafePath(relative.display().to_string()))
}

pub fn unpack(entries: &[Entry], dest: &Path) -> Result<usize> {
    validate_restore_members(entries, dest, true)?;
    let directory = restore_directory(dest)?;
    let mut count = 0;
    for entry in entries {
        let held = restore_target(&directory, &entry.path)?;
        let target = &held.path;
        if entry.is_dir {
            match std::fs::create_dir(target) {
                Ok(()) => {},
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => { open_export_directory(target)?; },
                Err(err) => return Err(err.into()),
            }
            continue;
        }
        if let Some(source) = &entry.link {
            let source = restore_target(&directory, source)?;
            let meta = std::fs::symlink_metadata(&source.path)?;
            let mut file = open_export_file(&source.path, &meta)?;
            if link_open_member(&file, target).is_err() {
                let mut data = Vec::new();
                file.read_to_end(&mut data)?;
                write_member(target, &data, entry.mode)?;
            } else {
                let linked = open_export_file(target, &file.metadata()?)?;
                use std::os::unix::fs::PermissionsExt;
                linked.set_permissions(std::fs::Permissions::from_mode(safe_mode(entry.mode)))?;
            }
            count += 1;
            continue;
        }
        write_member(target, &entry.data, entry.mode)?;
        count += 1;
    }
    Ok(count)
}

fn link_open_member(file: &std::fs::File, target: &Path) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    let source = std::ffi::CString::new(format!("/proc/{}/fd/{}", std::process::id(), file.as_raw_fd()))?;
    let target = std::ffi::CString::new(target.as_os_str().as_bytes())?;
    // SAFETY: both paths are terminated strings; the source descriptor remains owned and open through this call.
    let linked = unsafe { libc::linkat(libc::AT_FDCWD, source.as_ptr(), libc::AT_FDCWD, target.as_ptr(), libc::AT_SYMLINK_FOLLOW) };
    if linked < 0 { return Err(std::io::Error::last_os_error()); }
    Ok(())
}

fn write_member(path: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mode = safe_mode(mode);
    let mut file = super::atomic::open_regular_for_write(std::fs::OpenOptions::new().write(true).create(true)
        .mode(mode), libc::O_NOFOLLOW, path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "Archive destination is not a regular file"));
    }
    file.set_permissions(std::fs::Permissions::from_mode(mode))?;
    file.set_len(0)?;
    file.write_all(bytes)
}

#[cfg(unix)]
fn links_of(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.nlink()
}

#[cfg(unix)]
fn inode_of(meta: &std::fs::Metadata) -> Inode {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino())
}

#[cfg(not(unix))]
fn links_of(_meta: &std::fs::Metadata) -> u64 {
    1
}

#[cfg(not(unix))]
fn inode_of(_meta: &std::fs::Metadata) -> Inode {
    (0, 0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_member_that_cannot_be_restored_is_named_where_the_operator_finds_it() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("member-named-{}", crate::session::live::new_id()));
        let dest = root.join("restored");
        std::fs::create_dir_all(dest.join("z-blocked")).unwrap();
        std::fs::set_permissions(dest.join("z-blocked"), std::fs::Permissions::from_mode(0o500)).unwrap();
        let entries = ["kept.txt", "z-blocked/late.txt"].map(|path| super::Entry { path: std::path::PathBuf::from(path), is_dir: false, mode: 0o600, data: path.as_bytes().to_vec(), link: None });
        let failed = super::restore(&entries, &dest).map_err(|why| why.to_string());
        std::fs::set_permissions(dest.join("z-blocked"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir_all(root).unwrap();
        let why = failed.expect_err("the control failed: a member under a folder the restore cannot write was restored");
        let member = dest.join("z-blocked/late.txt").display().to_string();
        assert!(why.contains(&format!("`{member}` failed: {member} could not be written")), "the failed member's own error does not name it where it was restored: {why}");
        assert!(!why.contains("/proc/"), "a failed member is named by a descriptor path that is gone once the restore ends: {why}");
    }

    #[test]
    fn write_paths_refuse_pipes_at_archive_members() {
        crate::storage::atomic::regular_file_tests::check(b"old", |path| super::write_member(path, b"new", 0o600).map_err(|why| why.to_string()));
    }



    #[test]
    fn a_checked_restore_parent_is_not_resolved_again_through_a_link() {
        let root = crate::storage::scratch::root().join(format!("archive-parent-hold-{}-{:?}", std::process::id(), std::thread::current().id()));
        let dest = root.join("destination");
        let outside = root.join("outside");
        std::fs::create_dir_all(dest.join("notes")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let entries = [super::Entry { path: "notes/plan.md".into(), is_dir: false, mode: 0o600, data: b"chosen".to_vec(), link: None }];
        let result = super::restore_checked(&entries, &dest, &|| {
            std::fs::rename(dest.join("notes"), dest.join("held")).unwrap();
            std::os::unix::fs::symlink(&outside, dest.join("notes")).unwrap();
        });
        assert!(!outside.join("plan.md").exists(), "{result:?}");
        assert!(result.is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_destination_reached_through_a_linked_folder_restores_and_unpacks() {
        let root = crate::storage::scratch::root().join(format!("archive-linked-home-{}-{:?}", std::process::id(), std::thread::current().id()));
        let real = root.join("var-home");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, root.join("home")).unwrap();
        let entries = [super::Entry { path: "notes/plan.md".into(), is_dir: false, mode: 0o600, data: b"chosen".to_vec(), link: None }];
        let restored = super::restore(&entries, &root.join("home").join("restored"));
        assert_eq!(std::fs::read(real.join("restored/notes/plan.md")).ok(), Some(b"chosen".to_vec()), "a restore into a folder whose path passes through the operator's own link was refused: {restored:?}");
        let modes = super::restore_with_modes(&entries, &root.join("home").join("with-modes").join("deeper"));
        assert_eq!(std::fs::read(real.join("with-modes/deeper/notes/plan.md")).ok(), Some(b"chosen".to_vec()), "a backup restore through the operator's own link was refused: {modes:?}");
        std::fs::create_dir_all(real.join("staging")).unwrap();
        let unpacked = super::unpack(&entries, &root.join("home").join("staging"));
        assert_eq!(std::fs::read(real.join("staging/notes/plan.md")).ok(), Some(b"chosen".to_vec()), "a plugin unpack under a linked home was refused: {unpacked:?}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unpacking_refuses_a_link_on_the_way_to_a_member() {
        let root = crate::storage::scratch::root().join(format!("archive-unpack-hold-{}-{:?}", std::process::id(), std::thread::current().id()));
        let dest = root.join("destination");
        let outside = root.join("outside");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, dest.join("notes")).unwrap();
        let entries = [super::Entry { path: "notes/plan.md".into(), is_dir: false, mode: 0o600, data: b"chosen".to_vec(), link: None }];
        let result = super::unpack(&entries, &dest);
        assert!(!outside.join("plan.md").exists(), "{result:?}");
        assert!(result.is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
    use super::*;

    fn typed(name: &str, kind: u8, target: &str) -> [u8; BLOCK] {
        let mut block = header(name, 0, 0o644, false).expect("a header");
        block[156] = kind;
        block[157..157 + target.len()].copy_from_slice(target.as_bytes());
        block[148..156].fill(b' ');
        let sum: u32 = block.iter().map(|b| u32::from(*b)).sum();
        write_octal(&mut block[148..155], u64::from(sum), 6);
        block[155] = b' ';
        block
    }

    fn squeeze(plain: &[u8]) -> Vec<u8> {
        let mut squeezed = Vec::new();
        {
            let mut encoder =
                flate2::write::GzEncoder::new(&mut squeezed, flate2::Compression::best());
            encoder.write_all(plain).unwrap();
            encoder.finish().unwrap();
        }
        squeezed
    }

    #[test]
    fn a_name_longer_than_a_hundred_bytes_survives_the_round_trip() {
        let long = format!("memory/{}/MEMORY.md", "project-segment-".repeat(9));
        assert!(long.len() > 100 && long.len() < 255, "{}", long.len());
        let mut plain: Vec<u8> = Vec::new();
        plain.extend_from_slice(&header(&long, 2, 0o644, false).expect("a long name is written"));
        plain.extend_from_slice(b"hi");
        plain.extend_from_slice(&[0u8; BLOCK - 2]);
        plain.extend_from_slice(&[0u8; BLOCK * 2]);
        let entries = read_within(&squeeze(&plain)[..], 1024 * 1024).expect("it reads back");
        assert_eq!(entries[0].path.display().to_string(), long);
        assert_eq!(entries[0].data, b"hi");
    }

    #[test]
    fn an_entry_that_is_neither_a_file_a_directory_nor_a_hard_link_is_left_out() {
        for (kind, what) in [
            (b'2', "a symbolic link"),
            (b'3', "a character device"),
            (b'4', "a block device"),
            (b'6', "a named pipe"),
            (b'7', "a contiguous file"),
            (b'g', "a global extended header"),
            (b'x', "an extended header"),
        ] {
            let mut plain: Vec<u8> = Vec::new();
            plain.extend_from_slice(&typed("carried", kind, "../../etc/passwd"));
            plain.extend_from_slice(&header("real.txt", 2, 0o644, false).unwrap());
            plain.extend_from_slice(b"hi");
            plain.extend_from_slice(&[0u8; BLOCK - 2]);
            plain.extend_from_slice(&[0u8; BLOCK * 2]);

            let entries = read_within(&squeeze(&plain)[..], 1024 * 1024)
                .unwrap_or_else(|err| panic!("an archive carrying {what} did not read: {err}"));
            let named: Vec<String> = entries
                .iter()
                .map(|entry| entry.path.display().to_string())
                .collect();
            assert_eq!(
                named,
                vec!["real.txt".to_string()],
                "{what} was taken into the package, where it is unpacked as an empty \
                 file and listed among the files the record holds the package to"
            );
            assert_eq!(
                entries[0].data, b"hi",
                "the file after {what} did not survive, so the reader lost its place \
                 in the archive"
            );
        }
    }

    #[test]
    fn an_entry_left_out_does_not_take_the_bytes_after_it_with_it() {
        let mut plain: Vec<u8> = Vec::new();
        let mut carried = typed("notes", b'x', "");
        write_octal(&mut carried[124..136], BLOCK as u64, 11);
        carried[148..156].fill(b' ');
        let sum: u32 = carried.iter().map(|b| u32::from(*b)).sum();
        write_octal(&mut carried[148..155], u64::from(sum), 6);
        carried[155] = b' ';
        plain.extend_from_slice(&carried);
        plain.extend_from_slice(&[b'p'; BLOCK]);
        plain.extend_from_slice(&header("real.txt", 2, 0o644, false).unwrap());
        plain.extend_from_slice(b"hi");
        plain.extend_from_slice(&[0u8; BLOCK - 2]);
        plain.extend_from_slice(&[0u8; BLOCK * 2]);

        let entries = read_within(&squeeze(&plain)[..], 1024 * 1024)
            .expect("an archive whose skipped entry carries data must still read");
        assert_eq!(entries.len(), 1, "{:?}", entries[0].path);
        assert_eq!(entries[0].path, Path::new("real.txt"));
        assert_eq!(entries[0].data, b"hi");
    }

    #[test]
    fn control_a_file_a_directory_and_a_hard_link_are_all_read() {
        let mut plain: Vec<u8> = Vec::new();
        plain.extend_from_slice(&header("dir", 0, 0o755, true).unwrap());
        plain.extend_from_slice(&header("real.txt", 2, 0o644, false).unwrap());
        plain.extend_from_slice(b"hi");
        plain.extend_from_slice(&[0u8; BLOCK - 2]);
        plain.extend_from_slice(&link_header("again.txt", 0o644, "real.txt").unwrap());
        plain.extend_from_slice(&[0u8; BLOCK * 2]);

        let entries = read_within(&squeeze(&plain)[..], 1024 * 1024)
            .expect("a package of the three kinds this installs must still be read");
        let named: Vec<String> = entries
            .iter()
            .map(|entry| entry.path.display().to_string())
            .collect();
        assert_eq!(
            named,
            vec![
                "dir".to_string(),
                "real.txt".to_string(),
                "again.txt".to_string()
            ],
            "the refusal above refuses a package this build writes itself, so it \
             proves nothing"
        );
        assert_eq!(entries[1].data, b"hi");
        assert_eq!(entries[2].link.as_deref(), Some(Path::new("real.txt")));
    }

    #[test]
    fn no_mode_an_archive_carries_can_make_a_file_setuid_or_writable_by_anyone() {
        for (carried, expected) in [
            (0o4755, 0o755),
            (0o2755, 0o755),
            (0o1777, 0o755),
            (0o0777, 0o755),
            (0o0666, 0o644),
            (0o0644, 0o644),
            (0o0600, 0o600),
            (0o0755, 0o755),
            (0o6777, 0o755),
        ] {
            assert_eq!(
                safe_mode(carried),
                expected,
                "mode {carried:o} is applied as {:o}",
                safe_mode(carried)
            );
        }
        for carried in 0..0o10000u32 {
            let applied = safe_mode(carried);
            assert_eq!(applied & 0o7000, 0, "{carried:o} keeps a setuid bit");
            assert_eq!(applied & 0o0022, 0, "{carried:o} stays writable by others");
        }
    }

    #[test]
    fn an_archive_that_unpacks_past_the_ceiling_is_refused_before_it_is_held() {
        let mut plain: Vec<u8> = Vec::new();
        plain.extend_from_slice(&header("big", 4096, 0o644, false).unwrap());
        plain.extend_from_slice(&[b'x'; 4096]);
        plain.extend_from_slice(&[0u8; BLOCK * 2]);

        let mut squeezed = Vec::new();
        {
            let mut encoder =
                flate2::write::GzEncoder::new(&mut squeezed, flate2::Compression::best());
            encoder.write_all(&plain).unwrap();
            encoder.finish().unwrap();
        }
        assert!(
            (squeezed.len() as u64) < 1024,
            "the fixture does not compress, so it cannot test a ceiling: {} bytes",
            squeezed.len()
        );

        match read_within(&squeezed[..], 1024) {
            Err(Error::TooLarge(1024)) => {
                assert!(
                    Error::TooLarge(1024)
                        .to_string()
                        .contains("1024-byte ceiling"),
                    "the refusal does not say what the ceiling is"
                );
            }
            Err(other) => panic!("refused for the wrong reason: {other}"),
            Ok(entries) => panic!(
                "an archive unpacking past the ceiling was read anyway: {} entries",
                entries.len()
            ),
        }

        let read_within_it = read_within(&squeezed[..], 1024 * 1024)
            .expect("an archive under the ceiling must still be read");
        assert_eq!(read_within_it.len(), 1);
        assert_eq!(read_within_it[0].data.len(), 4096);
    }

    #[test]
    fn the_ceiling_bounds_what_is_held_in_memory_and_not_what_arrived() {
        let mut plain: Vec<u8> = Vec::new();
        plain.extend_from_slice(&header("zeros", 8 * 1024 * 1024, 0o644, false).unwrap());
        plain.extend_from_slice(&vec![0u8; 8 * 1024 * 1024]);
        plain.extend_from_slice(&[0u8; BLOCK * 2]);

        let mut squeezed = Vec::new();
        {
            let mut encoder =
                flate2::write::GzEncoder::new(&mut squeezed, flate2::Compression::best());
            encoder.write_all(&plain).unwrap();
            encoder.finish().unwrap();
        }
        let ratio = plain.len() as f64 / squeezed.len() as f64;
        assert!(
            ratio > 100.0,
            "the fixture compresses only {ratio:.1} times, so it does not stand in \
             for a package that expands"
        );
        assert!(
            (squeezed.len() as u64) < 64 * 1024,
            "the wire size of the fixture is not small: {} bytes",
            squeezed.len()
        );
        assert!(
            matches!(
                read_within(&squeezed[..], 1024 * 1024),
                Err(Error::TooLarge(_))
            ),
            "a small body that expands past the ceiling was read into memory whole"
        );
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-archive-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_shared_document_is_stored_once_and_restores_as_a_link() {
        let dir = scratch("hardlink");
        let src = dir.join("src");
        std::fs::create_dir_all(src.join("cabinet")).unwrap();
        std::fs::create_dir_all(src.join("sessions")).unwrap();
        let document = vec![b'q'; 30_000];
        let filed = src.join("cabinet/doc");
        std::fs::write(&filed, &document).unwrap();
        std::fs::hard_link(&filed, src.join("sessions/one")).unwrap();
        std::fs::hard_link(&filed, src.join("sessions/two")).unwrap();

        let mut buffer = Vec::new();
        let written = write_dir_substituting(&src, &mut buffer, &|_| true, &|_| None).unwrap();
        assert_eq!(written.len(), 5, "{written:?}");

        let entries = read(&buffer[..]).unwrap();
        let carrying: Vec<&Entry> = entries.iter().filter(|e| !e.data.is_empty()).collect();
        assert_eq!(
            carrying.len(),
            1,
            "the document was written {} times",
            carrying.len()
        );
        let links: Vec<&Entry> = entries.iter().filter(|e| e.link.is_some()).collect();
        let named: Vec<&PathBuf> = links.iter().map(|e| &e.path).collect();
        assert_eq!(links.len(), 2, "{named:?}");

        let dest = dir.join("dest");
        unpack(&entries, &dest).unwrap();
        for name in ["cabinet/doc", "sessions/one", "sessions/two"] {
            assert_eq!(
                std::fs::read(dest.join(name)).unwrap(),
                document,
                "{name} did not restore"
            );
        }
        use std::os::unix::fs::MetadataExt;
        let ino = |name: &str| std::fs::metadata(dest.join(name)).unwrap().ino();
        assert_eq!(ino("cabinet/doc"), ino("sessions/one"));
        assert_eq!(ino("cabinet/doc"), ino("sessions/two"));

        std::fs::write(src.join("alone"), b"only one name").unwrap();
        let mut buffer = Vec::new();
        write_dir_substituting(&src, &mut buffer, &|_| true, &|_| None).unwrap();
        let entries = read(&buffer[..]).unwrap();
        let alone = entries
            .iter()
            .find(|e| e.path.ends_with("alone"))
            .expect("the unshared file is missing");
        assert!(alone.link.is_none());
        assert_eq!(alone.data, b"only one name");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_the_product_writes_are_carried_by_its_own_backup_exactly() {
        use std::os::unix::ffi::OsStrExt;
        let dir = scratch("long-names");
        let src = dir.join("src");
        let deep = Path::new("notes").join("a".repeat(60)).join("b".repeat(60)).join("c".repeat(60)).join("d".repeat(60)).join("title.md");
        let hash = "f".repeat(64);
        let filed = Path::new("cabinet/projects/customer-onboarding-portal").join(&hash);
        let cached = Path::new("sessions/s1/cache").join(&hash);
        let latin = PathBuf::from(std::ffi::OsStr::from_bytes(b"caf\xe9.md"));
        let slashed = PathBuf::from("a\\b.md");
        let held: Vec<(&Path, &[u8])> = vec![
            (deep.as_path(), b"deep"),
            (filed.as_path(), b"shared"),
            (latin.as_path(), b"latin"),
            (slashed.as_path(), b"slashed"),
        ];
        for (name, bytes) in &held {
            std::fs::create_dir_all(src.join(name).parent().unwrap()).unwrap();
            std::fs::write(src.join(name), bytes).unwrap();
        }
        std::fs::create_dir_all(src.join(cached.parent().unwrap())).unwrap();
        std::fs::hard_link(src.join(&filed), src.join(&cached)).unwrap();

        let mut buffer = Vec::new();
        let written = write_dir_substituting(&src, &mut buffer, &|_| true, &|_| None).map_err(|err| err.to_string());
        let dest = dir.join("dest");
        let restored = written.as_ref().map_err(String::clone).and_then(|_| {
            let entries = read_members(&buffer[..], UNPACKED_CEILING, true).map_err(|err| err.to_string())?;
            restore(&entries, &dest).map_err(|err| err.to_string())
        });
        let back: Vec<Option<Vec<u8>>> = held.iter().map(|(name, _)| std::fs::read(dest.join(name)).ok()).collect();
        let linked = std::fs::read(dest.join(&cached)).ok();
        let stray_dir = dest.join("a").is_dir();
        let _ = std::fs::remove_dir_all(&dir);

        written.as_ref().expect("the export refused names the product writes");
        restored.as_ref().expect("the backup did not restore");
        for ((name, bytes), came_back) in held.iter().zip(&back) {
            assert_eq!(came_back.as_deref(), Some(*bytes), "{} did not come back under its own name", name.display());
        }
        assert_eq!(linked.as_deref(), Some(&b"shared"[..]), "the shared document's second name did not come back");
        assert!(!stray_dir, "a backslash in a name came back as a directory");
    }

    #[test]
    fn a_tree_round_trips_with_its_contents_and_modes() {
        let dir = scratch("roundtrip");
        let src = dir.join("src");
        std::fs::create_dir_all(src.join("nested")).unwrap();
        std::fs::write(src.join("top.txt"), b"hello").unwrap();
        std::fs::write(src.join("nested/deep.bin"), vec![7u8; 1500]).unwrap();

        let mut buffer = Vec::new();
        let written = write_dir_substituting(&src, &mut buffer, &|_| true, &|_| None).unwrap();
        assert!(written.iter().any(|p| p.ends_with("top.txt")));

        let entries = read(&buffer[..]).unwrap();
        let out = dir.join("out");
        unpack(&entries, &out).unwrap();
        assert_eq!(std::fs::read(out.join("top.txt")).unwrap(), b"hello");
        assert_eq!(
            std::fs::read(out.join("nested/deep.bin")).unwrap().len(),
            1500
        );
    }

    #[test]
    fn a_file_that_is_not_block_aligned_does_not_desynchronize_the_reader() {
        let dir = scratch("align");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a"), vec![1u8; 1]).unwrap();
        std::fs::write(dir.join("b"), vec![2u8; 513]).unwrap();
        std::fs::write(dir.join("c"), b"last").unwrap();
        let mut buffer = Vec::new();
        write_dir_substituting(&dir, &mut buffer, &|_| true, &|_| None).unwrap();
        let entries = read(&buffer[..]).unwrap();
        let names: Vec<String> = entries
            .iter()
            .map(|e| e.path.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["a", "b", "c"]);
        assert_eq!(entries[2].data, b"last");
    }

    #[test]
    fn the_filter_keeps_a_member_out_of_the_archive() {
        let dir = scratch("filter");
        std::fs::write(dir.join("keep.txt"), b"in").unwrap();
        std::fs::write(dir.join("secrets.toml"), b"out").unwrap();
        let mut buffer = Vec::new();
        write_dir_substituting(
            &dir,
            &mut buffer,
            &|p| p != Path::new("secrets.toml"),
            &|_| None,
        )
        .unwrap();
        let entries = read(&buffer[..]).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, Path::new("keep.txt"));
    }

    #[test]
    fn a_traversing_member_is_refused_rather_than_clamped() {
        assert!(matches!(
            safe_path("../../etc/passwd"),
            Err(Error::UnsafePath(_))
        ));
        assert!(matches!(
            safe_path("/etc/passwd"),
            Err(Error::UnsafePath(_))
        ));
        assert!(safe_path("sessions/s_abcd1234/events.jsonl").is_ok());
    }

    #[test]
    fn a_corrupted_header_is_reported_rather_than_read() {
        let dir = scratch("corrupt");
        std::fs::write(dir.join("a"), b"data").unwrap();
        let mut buffer = Vec::new();
        write_dir_substituting(&dir, &mut buffer, &|_| true, &|_| None).unwrap();
        let mut plain = Vec::new();
        flate2::read::GzDecoder::new(&buffer[..])
            .read_to_end(&mut plain)
            .unwrap();
        plain[3] = b'X';
        let mut repacked = Vec::new();
        let mut encoder =
            flate2::write::GzEncoder::new(&mut repacked, flate2::Compression::default());
        encoder.write_all(&plain).unwrap();
        encoder.finish().unwrap();
        assert!(matches!(read(&repacked[..]), Err(Error::Malformed(_))));
    }

    #[test]
    fn an_empty_directory_survives_the_round_trip() {
        let dir = scratch("emptydir");
        std::fs::create_dir_all(dir.join("hollow")).unwrap();
        let mut buffer = Vec::new();
        write_dir_substituting(&dir, &mut buffer, &|_| true, &|_| None).unwrap();
        let out = dir.join("out");
        unpack(&read(&buffer[..]).unwrap(), &out).unwrap();
        assert!(out.join("hollow").is_dir());
    }
}
