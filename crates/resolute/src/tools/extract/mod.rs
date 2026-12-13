mod office;
mod pdf;
mod xml;
mod zip;

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
};
pub(super) const MOST_TEXT: usize = 64 * 1024 * 1024;
pub(super) const MOST_WORK: usize = 4_000_000;
pub(super) const MOST_MAPPED: usize = 65_536;
#[derive(Default)]
struct Budget {
    work: std::cell::Cell<usize>,
    built: std::cell::Cell<usize>,
    mappings: std::cell::Cell<usize>,
}
impl Budget {
    fn charge(
        counter: &std::cell::Cell<usize>,
        amount: usize,
        limit: usize,
        refused: impl FnOnce(usize) -> String,
    ) -> Result<(), String> {
        let next = counter
            .get()
            .checked_add(amount)
            .filter(|n| *n <= limit)
            .ok_or_else(|| refused(limit))?;
        counter.set(next);
        Ok(())
    }
    fn work(&self, amount: usize) -> Result<(), String> {
        Self::charge(&self.work, amount, MOST_WORK, |limit| format!("Read stops after {limit} cumulative parsing steps for one document (the extraction work limit), and this document needs more. Nothing was returned."))
    }
    fn built(&self, amount: usize) -> Result<(), String> {
        Self::charge(&self.built, amount, MOST_TEXT, |limit| format!("Read stops at {limit} cumulative built bytes kept from one document (the extraction output byte limit: its text, font maps, read parts and PDF values), and this document builds more. Nothing was returned."))
    }
    fn mapping(&self, bytes: usize) -> Result<(), String> {
        Self::charge(&self.mappings, 1, MOST_MAPPED, |limit| format!("Read stops at {limit} cumulative mapped entries across one document's font maps (the font map limit, one mapped entry per character code), and this document maps more. Nothing was returned."))?;
        self.built(bytes.saturating_add(64))
    }
}
const NOTE: &str = "Text extracted from the original document; formatting, images and deleted tracked changes are not shown. Edit, Write and Patch do not apply; use Convert to create a new document.";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Docx,
    Docm,
    Xlsx,
    Xlsm,
    Pptx,
    Pptm,
    Odt,
    Ods,
    Odp,
    Pdf,
    Ole,
    Other,
}
impl Kind {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Docx => "docx",
            Self::Docm => "docm",
            Self::Xlsx => "xlsx",
            Self::Xlsm => "xlsm",
            Self::Pptx => "pptx",
            Self::Pptm => "pptm",
            Self::Odt => "odt",
            Self::Ods => "ods",
            Self::Odp => "odp",
            Self::Pdf => "pdf",
            Self::Ole => "OLE container (legacy Office, .msi, .msg or another OLE format)",
            Self::Other => "binary data",
        }
    }
}
pub(crate) struct Extracted {
    pub text: String,
    pub from: &'static str,
    pub note: String,
}
fn kind_in(zip: &zip::Zip) -> Result<Option<Kind>, String> {
    if let Some(mime) = zip.get("mimetype") {
        let kind = match mime {
            b"application/vnd.oasis.opendocument.text" => Some(Kind::Odt),
            b"application/vnd.oasis.opendocument.spreadsheet" => Some(Kind::Ods),
            b"application/vnd.oasis.opendocument.presentation" => Some(Kind::Odp),
            _ => None,
        };
        if kind.is_some() {
            return Ok(kind);
        }
    }
    if let Some(types) = zip.get("[Content_Types].xml") {
        let mut found = None;
        for token in xml::tokens(types)? {
            if let xml::Token::Start(n, a) = token
                && xml::local(&n) == "Override"
            {
                let Some(t) = a.get("ContentType") else {
                    continue;
                };
                let candidate = match t.as_str() {
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml" => {
                        Some(Kind::Docx)
                    }
                    "application/vnd.ms-word.document.macroEnabled.main+xml" => Some(Kind::Docm),
                    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml" => {
                        Some(Kind::Xlsx)
                    }
                    "application/vnd.ms-excel.sheet.macroEnabled.main+xml" => Some(Kind::Xlsm),
                    "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml" => {
                        Some(Kind::Pptx)
                    }
                    "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml" => {
                        Some(Kind::Pptm)
                    }
                    _ => None,
                };
                if let Some(k) = candidate {
                    if found.is_some_and(|old| old != k) {
                        return Err("Ambiguous office document types".into());
                    }
                    found = Some(k);
                }
            }
        }
        return Ok(found);
    }
    Ok(None)
}
#[cfg(test)]
pub(crate) fn sniff(bytes: &[u8]) -> Result<Kind, String> {
    if bytes.starts_with(b"%PDF-") {
        return Ok(Kind::Pdf);
    }
    if bytes.starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1") {
        return Ok(Kind::Ole);
    }
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        return Ok(kind_in(&zip::Zip::read(bytes, MOST_TEXT)?)?.unwrap_or(Kind::Other));
    }
    Ok(Kind::Other)
}
pub(crate) fn identify(file: &mut File) -> Result<(Kind, Option<String>), String> {
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let mut head = [0u8; 8];
    let n = file.read(&mut head).map_err(|e| e.to_string())?;
    if head[..n].starts_with(b"%PDF-") {
        return Ok((Kind::Pdf, None));
    }
    if head[..n].starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1") {
        return Ok((Kind::Ole, None));
    }
    if head[..n].starts_with(b"PK\x03\x04") || head[..n].starts_with(b"PK\x05\x06") {
        return match zip::markers(file).and_then(|zip| kind_in(&zip)) {
            Ok(kind) => Ok((kind.unwrap_or(Kind::Other), None)),
            Err(why) => Ok((
                Kind::Other,
                Some(format!(
                    "ZIP archive; office identification is unavailable ({why})."
                )),
            )),
        };
    }
    Ok((Kind::Other, None))
}
impl Kind {
    pub(crate) fn is_document(self) -> bool {
        !matches!(self, Self::Other | Self::Ole)
    }
}
pub(crate) fn bytes(file: &mut File) -> Result<Vec<u8>, String> {
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(MOST_TEXT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MOST_TEXT {
        return Err("Document exceeds the 64 MiB extraction input limit. The operator can split it before reading.".into());
    }
    Ok(bytes)
}
pub(crate) fn extract(kind: Kind, bytes: &[u8]) -> Result<Extracted, String> {
    let result = match kind {
        Kind::Pdf => pdf::text(bytes),
        Kind::Ole => Err("Legacy OLE .doc, .xls and .ppt are not read. The operator can use Convert to create an OOXML or OpenDocument file.".into()),
        Kind::Other => Err("This file contains binary data; text extraction is unavailable.".into()),
        _ => zip::Zip::read(bytes, MOST_TEXT).and_then(|zip| office::text(kind, &zip)),
    };
    result.map_err(|e| {
        format!(
            "{e} The operator can supply a supported document or use Convert to make a text copy."
        )
    })
}
pub(crate) fn refuse_overwrite(path: &std::path::Path) -> Result<(), String> {
    check_overwrite(path).map_err(|why| format!("{why} The operator can use Convert to create a new document, or supply a readable supported container."))
}
fn check_overwrite(path: &std::path::Path) -> Result<(), String> {
    let mut file = match super::open_checked_file_refusing(path) {
        Ok(f) => f,
        Err(_) => return Ok(()),
    };
    if let Ok((kind, _)) = identify(&mut file)
        && kind.is_document()
    {
        return Err("Nothing was written: this is an office or PDF container.".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests;
#[cfg(test)]
mod amplification;
