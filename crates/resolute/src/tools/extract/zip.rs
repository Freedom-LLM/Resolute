use std::collections::BTreeMap;
use std::io::Read;

pub(super) const MOST_ENTRIES: usize = 4096;
pub(super) const MOST_ENTRY: usize = 16 * 1024 * 1024;
pub(super) const MOST_RATIO: usize = 200;

pub(super) struct Zip {
    entries: BTreeMap<String, Vec<u8>>,
}

fn u16_at(b: &[u8], at: usize) -> Result<usize, String> {
    let s = b.get(at..at + 2).ok_or("Truncated ZIP field")?;
    Ok(u16::from_le_bytes(s.try_into().unwrap()) as usize)
}
fn u32_at(b: &[u8], at: usize) -> Result<usize, String> {
    let s = b.get(at..at + 4).ok_or("Truncated ZIP field")?;
    Ok(u32::from_le_bytes(s.try_into().unwrap()) as usize)
}
fn signature(b: &[u8], at: usize, sig: &[u8]) -> bool {
    b.get(at..at + 4) == Some(sig)
}

fn validate_extra(bytes: &[u8]) -> Result<(), String> {
    let mut at = 0;
    while at < bytes.len() {
        let kind = u16_at(bytes, at)?;
        let size = u16_at(bytes, at + 2)?;
        if kind == 1 {
            return Err("ZIP64 extra fields are not supported".into());
        }
        at = at.checked_add(4 + size).ok_or("ZIP extra field overflow")?;
        if at > bytes.len() {
            return Err("Truncated ZIP extra field".into());
        }
    }
    Ok(())
}

impl Zip {
    pub(super) fn read(b: &[u8], most: usize) -> Result<Self, String> {
        let end = (b.len().saturating_sub(65557)..b.len().saturating_sub(21))
            .rev()
            .find(|&at| {
                signature(b, at, b"PK\x05\x06")
                    && u16_at(b, at + 20).is_ok_and(|n| at + 22 + n == b.len())
            })
            .ok_or("ZIP central directory is missing or truncated")?;
        if u16_at(b, end + 4)? != 0 || u16_at(b, end + 6)? != 0 {
            return Err("Multi-volume ZIP is not supported".into());
        }
        let count = u16_at(b, end + 10)?;
        if count == 65535
            || u32_at(b, end + 12)? == 0xffffffff
            || u32_at(b, end + 16)? == 0xffffffff
        {
            return Err("ZIP64 is not supported".into());
        }
        if count > MOST_ENTRIES {
            return Err("ZIP entry count exceeds the extraction limit".into());
        }
        if u16_at(b, end + 8)? != count {
            return Err("ZIP directory counts disagree".into());
        }
        let mut at = u32_at(b, end + 16)?;
        let directory = at;
        if at.checked_add(u32_at(b, end + 12)?) != Some(end) {
            return Err("ZIP central directory range is invalid".into());
        }
        let mut entries = BTreeMap::new();
        let mut ranges = Vec::new();
        let mut total = 0usize;
        for _ in 0..count {
            if !signature(b, at, b"PK\x01\x02") {
                return Err("Invalid ZIP central directory entry".into());
            }
            let flags = u16_at(b, at + 8)?;
            if flags & (1 | 64 | 8192) != 0 {
                return Err("Encrypted ZIP entries are not supported".into());
            }
            let method = u16_at(b, at + 10)?;
            if ![0, 8].contains(&method) {
                return Err(
                    "ZIP compression method is not supported; only stored and deflate are read"
                        .into(),
                );
            }
            let crc = u32_at(b, at + 16)? as u32;
            let packed = u32_at(b, at + 20)?;
            let unpacked = u32_at(b, at + 24)?;
            if method == 0 && packed != unpacked {
                return Err("Stored ZIP entry has unequal packed and inflated sizes".into());
            }
            let name_len = u16_at(b, at + 28)?;
            let extra = u16_at(b, at + 30)?;
            let comment = u16_at(b, at + 32)?;
            let local = u32_at(b, at + 42)?;
            validate_extra(
                b.get(at + 46 + name_len..at + 46 + name_len + extra)
                    .ok_or("Truncated ZIP central extra field")?,
            )?;
            if [packed, unpacked, local].contains(&0xffffffff) || u16_at(b, at + 34)? != 0 {
                return Err("ZIP64 or multi-volume entry is not supported".into());
            }
            if unpacked > MOST_ENTRY || unpacked > most.saturating_sub(total) {
                return Err("ZIP inflated bytes exceed the extraction limit".into());
            }
            if unpacked > packed.saturating_mul(MOST_RATIO) {
                return Err("ZIP compression ratio exceeds the extraction limit".into());
            }
            let name = std::str::from_utf8(
                b.get(at + 46..at + 46 + name_len)
                    .ok_or("Truncated ZIP entry name")?,
            )
            .map_err(|_| "ZIP entry name is not UTF-8")?
            .to_owned();
            if name.is_empty()
                || name.starts_with('/')
                || name.contains(['\\', ':', '\0'])
                || name.split('/').any(|s| s == ".." || s == ".")
            {
                return Err("ZIP entry name escapes its container".into());
            }
            if entries.contains_key(&name) {
                return Err("ZIP contains duplicate entry names".into());
            }
            if !signature(b, local, b"PK\x03\x04")
                || u16_at(b, local + 6)? != flags
                || u16_at(b, local + 8)? != method
            {
                return Err("ZIP local header disagrees with its directory".into());
            }
            let local_name = u16_at(b, local + 26)?;
            let local_extra = u16_at(b, local + 28)?;
            validate_extra(
                b.get(local + 30 + local_name..local + 30 + local_name + local_extra)
                    .ok_or("Truncated ZIP local extra field")?,
            )?;
            if b.get(local + 30..local + 30 + local_name) != Some(name.as_bytes()) {
                return Err("ZIP local entry name disagrees with its directory".into());
            }
            if flags & 8 == 0
                && (u32_at(b, local + 14)? as u32 != crc
                    || u32_at(b, local + 18)? != packed
                    || u32_at(b, local + 22)? != unpacked)
            {
                return Err("ZIP local sizes or CRC disagree with its directory".into());
            }
            let start = local
                .checked_add(30 + local_name + local_extra)
                .ok_or("ZIP entry range overflow")?;
            let stop = start
                .checked_add(packed)
                .ok_or("ZIP entry range overflow")?;
            let mut range_stop = stop;
            if flags & 8 != 0 {
                let descriptor = stop
                    + if signature(b, stop, b"PK\x07\x08") {
                        4
                    } else {
                        0
                    };
                if u32_at(b, descriptor)? as u32 != crc
                    || u32_at(b, descriptor + 4)? != packed
                    || u32_at(b, descriptor + 8)? != unpacked
                {
                    return Err("ZIP data descriptor disagrees with its directory".into());
                }
                range_stop = descriptor + 12;
            }
            if range_stop > directory || ranges.iter().any(|&(a, z)| local < z && range_stop > a) {
                return Err("ZIP entry ranges overlap or escape the data area".into());
            }
            ranges.push((local, range_stop));
            let input = b.get(start..stop).ok_or("Truncated ZIP entry")?;
            let out = inflate(input, method, unpacked, crc)?;
            total += out.len();
            entries.insert(name, out);
            at = at
                .checked_add(46 + name_len + extra + comment)
                .ok_or("ZIP directory overflow")?;
            if at > end {
                return Err("ZIP directory entry escapes its directory".into());
            }
        }
        if at != end {
            return Err("ZIP central directory has unaccounted bytes".into());
        }
        Ok(Self { entries })
    }
    pub(super) fn get(&self, name: &str) -> Option<&[u8]> {
        self.entries.get(name).map(Vec::as_slice)
    }
    pub(super) fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }
}

fn inflate(input: &[u8], method: usize, unpacked: usize, crc: u32) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    if method == 0 {
        if input.len() != unpacked {
            return Err("Stored ZIP sizes disagree".into());
        }
        out.extend_from_slice(input);
    } else if method == 8 {
        let mut decoder = flate2::read::DeflateDecoder::new(input);
        crate::storage::archive::Within::new(&mut decoder, unpacked as u64)
            .read_to_end(&mut out)
            .map_err(|e| format!("Invalid ZIP deflate stream: {e}"))?;
        if decoder.total_in() != input.len() as u64 {
            return Err("ZIP deflate stream has trailing bytes".into());
        }
    } else {
        return Err("ZIP marker compression method is not supported".into());
    }
    if out.len() != unpacked {
        return Err("ZIP inflated size disagrees with its directory".into());
    }
    let mut check = flate2::Crc::new();
    check.update(&out);
    if check.sum() != crc {
        return Err("ZIP CRC check failed".into());
    }
    Ok(out)
}

pub(super) fn markers(file: &mut std::fs::File) -> Result<Zip, String> {
    use std::io::{Seek, SeekFrom};
    const MOST_DIRECTORY: usize = 4 * 1024 * 1024;
    const MOST_MARKER: usize = 1024 * 1024;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    let tail_start = size.saturating_sub(65557);
    file.seek(SeekFrom::Start(tail_start))
        .map_err(|e| e.to_string())?;
    let mut tail = Vec::new();
    (&mut *file)
        .take(65558)
        .read_to_end(&mut tail)
        .map_err(|e| e.to_string())?;
    let end = (0..tail.len().saturating_sub(21))
        .rev()
        .find(|&at| {
            signature(&tail, at, b"PK\x05\x06")
                && u16_at(&tail, at + 20).is_ok_and(|n| at + 22 + n == tail.len())
        })
        .ok_or("ZIP central directory is missing")?;
    if u16_at(&tail, end + 4)? != 0 || u16_at(&tail, end + 6)? != 0 {
        return Err("Multi-volume ZIP is not supported".into());
    }
    let count = u16_at(&tail, end + 10)?;
    let directory_size = u32_at(&tail, end + 12)?;
    let directory_start = u32_at(&tail, end + 16)? as u64;
    if count == 65535 || directory_size == 0xffffffff || directory_start == 0xffffffff {
        return Err("ZIP64 is not supported".into());
    }
    if count > MOST_ENTRIES || directory_size > MOST_DIRECTORY {
        return Err("ZIP identification directory exceeds the limit".into());
    }
    if count != u16_at(&tail, end + 8)?
        || directory_start.checked_add(directory_size as u64) != Some(tail_start + end as u64)
    {
        return Err("ZIP identification directory range is invalid".into());
    }
    file.seek(SeekFrom::Start(directory_start))
        .map_err(|e| e.to_string())?;
    let mut directory = vec![0; directory_size];
    file.read_exact(&mut directory).map_err(|e| e.to_string())?;
    let mut at = 0;
    let mut entries = BTreeMap::new();
    for _ in 0..count {
        if !signature(&directory, at, b"PK\x01\x02") {
            return Err("Invalid ZIP central entry".into());
        }
        let name_len = u16_at(&directory, at + 28)?;
        let extra = u16_at(&directory, at + 30)?;
        let comment = u16_at(&directory, at + 32)?;
        let name = directory
            .get(at + 46..at + 46 + name_len)
            .ok_or("Truncated ZIP marker name")?;
        if matches!(name, b"[Content_Types].xml" | b"mimetype") {
            let name = std::str::from_utf8(name)
                .map_err(|_| "Invalid ZIP marker name")?
                .to_owned();
            if entries.contains_key(&name) {
                return Err("Duplicate ZIP document marker".into());
            }
            let flags = u16_at(&directory, at + 8)?;
            let method = u16_at(&directory, at + 10)?;
            let crc = u32_at(&directory, at + 16)? as u32;
            let packed = u32_at(&directory, at + 20)?;
            let unpacked = u32_at(&directory, at + 24)?;
            let local = u32_at(&directory, at + 42)? as u64;
            if flags & (1 | 64 | 8192) != 0 || ![0, 8].contains(&method) {
                return Err("Encrypted or unsupported ZIP document marker".into());
            }
            if unpacked > MOST_MARKER
                || packed > MOST_MARKER * 2
                || unpacked > packed.saturating_mul(MOST_RATIO)
            {
                return Err("ZIP document marker exceeds the identification limit".into());
            }
            file.seek(SeekFrom::Start(local))
                .map_err(|e| e.to_string())?;
            let mut header = [0u8; 30];
            file.read_exact(&mut header).map_err(|e| e.to_string())?;
            if !signature(&header, 0, b"PK\x03\x04")
                || u16_at(&header, 6)? != flags
                || u16_at(&header, 8)? != method
            {
                return Err("ZIP document marker header disagrees".into());
            }
            let local_name = u16_at(&header, 26)?;
            let local_extra = u16_at(&header, 28)?;
            let data = local
                .checked_add((30 + local_name + local_extra) as u64)
                .ok_or("ZIP document marker offset overflow")?;
            if data
                .checked_add(packed as u64)
                .is_none_or(|stop| stop > directory_start)
            {
                return Err("ZIP document marker escapes its data area".into());
            }
            let mut held_name = vec![0; local_name];
            file.read_exact(&mut held_name).map_err(|e| e.to_string())?;
            if held_name != name.as_bytes() {
                return Err("ZIP document marker name disagrees".into());
            }
            file.seek(SeekFrom::Start(data))
                .map_err(|e| e.to_string())?;
            let mut input = vec![0; packed];
            file.read_exact(&mut input).map_err(|e| e.to_string())?;
            entries.insert(name, inflate(&input, method, unpacked, crc)?);
        }
        at = at
            .checked_add(46 + name_len + extra + comment)
            .ok_or("ZIP identification directory overflow")?;
        if at > directory.len() {
            return Err("ZIP identification entry escapes its directory".into());
        }
    }
    if at != directory.len() {
        return Err("ZIP identification directory has unaccounted bytes".into());
    }
    Ok(Zip { entries })
}
