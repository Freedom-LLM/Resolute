use super::*;
use std::io::Write;

#[cfg(test)]
fn put16(b: &mut Vec<u8>, n: usize) {
    b.extend_from_slice(&(n as u16).to_le_bytes());
}
#[cfg(test)]
fn put32(b: &mut Vec<u8>, n: usize) {
    b.extend_from_slice(&(n as u32).to_le_bytes());
}
#[cfg(test)]
pub(crate) fn archive(entries: &[(&str, &[u8])], deflate: bool) -> Vec<u8> {
    let mut b = Vec::new();
    let mut central = Vec::new();
    for &(name, data) in entries {
        let offset = b.len();
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let packed = if deflate {
            let mut e =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(data).unwrap();
            e.finish().unwrap()
        } else {
            data.to_vec()
        };
        b.extend_from_slice(b"PK\x03\x04");
        for n in [20, 0, if deflate { 8 } else { 0 }, 0, 0] {
            put16(&mut b, n);
        }
        for n in [crc.sum() as usize, packed.len(), data.len()] {
            put32(&mut b, n);
        }
        put16(&mut b, name.len());
        put16(&mut b, 0);
        b.extend_from_slice(name.as_bytes());
        b.extend_from_slice(&packed);
        central.extend_from_slice(b"PK\x01\x02");
        for n in [20, 20, 0, if deflate { 8 } else { 0 }, 0, 0] {
            put16(&mut central, n);
        }
        for n in [crc.sum() as usize, packed.len(), data.len()] {
            put32(&mut central, n);
        }
        for n in [name.len(), 0, 0, 0, 0] {
            put16(&mut central, n);
        }
        put32(&mut central, 0);
        put32(&mut central, offset);
        central.extend_from_slice(name.as_bytes());
    }
    let start = b.len();
    b.extend_from_slice(&central);
    b.extend_from_slice(b"PK\x05\x06");
    for n in [0, 0, entries.len(), entries.len()] {
        put16(&mut b, n);
    }
    put32(&mut b, central.len());
    put32(&mut b, start);
    put16(&mut b, 0);
    b
}
#[cfg(test)]
fn office(kind: Kind, deflate: bool) -> Vec<u8> {
    let (mime, path, body) = match kind {
        Kind::Docx => (
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
            "word/document.xml",
            "<w:document><w:p><w:t>alpha &amp; beta</w:t></w:p><w:tbl><w:tr><w:tc><w:p><w:t>table</w:t></w:p></w:tc></w:tr></w:tbl><w:del><w:t>deleted</w:t></w:del></w:document>",
        ),
        Kind::Docm => (
            "application/vnd.ms-word.document.macroEnabled.main+xml",
            "word/document.xml",
            "<w:document><w:p><w:t>alpha</w:t></w:p></w:document>",
        ),
        Kind::Xlsx => (
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml",
            "xl/workbook.xml",
            "<workbook><sheets><sheet name=\"alpha\" r:id=\"sheet\"/></sheets></workbook>",
        ),
        Kind::Xlsm => (
            "application/vnd.ms-excel.sheet.macroEnabled.main+xml",
            "xl/workbook.xml",
            "<workbook><sheet name=\"alpha\" r:id=\"sheet\"/></workbook>",
        ),
        Kind::Pptx => (
            "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml",
            "ppt/presentation.xml",
            "<p:presentation><p:sldIdLst><p:sldId id=\"2\" r:id=\"second\"/><p:sldId id=\"1\" r:id=\"first\"/></p:sldIdLst></p:presentation>",
        ),
        Kind::Pptm => (
            "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml",
            "ppt/presentation.xml",
            "<p:presentation><p:sldId r:id=\"second\"/><p:sldId r:id=\"first\"/></p:presentation>",
        ),
        Kind::Odt | Kind::Ods | Kind::Odp => {
            let mime = match kind {
                Kind::Odt => "application/vnd.oasis.opendocument.text",
                Kind::Ods => "application/vnd.oasis.opendocument.spreadsheet",
                _ => "application/vnd.oasis.opendocument.presentation",
            };
            return archive(&[("mimetype", mime.as_bytes()), ("content.xml", b"<office:document><text:p>alpha<text:tab/>beta<text:s text:c=\"2\"/>gamma &#65;</text:p></office:document>")], deflate);
        }
        _ => unreachable!(),
    };
    let types = format!("<Types><Override PartName=\"/{path}\" ContentType=\"{mime}\"/></Types>");
    archive(&[("[Content_Types].xml", types.as_bytes()), (path, body.as_bytes()),
        ("word/header1.xml", b"<w:hdr><w:p><w:t>header</w:t></w:p></w:hdr>"),
        ("xl/_rels/workbook.xml.rels", b"<Relationships><Relationship Id=\"sheet\" Target=\"worksheets/sheet7.xml\"/></Relationships>"),
        ("xl/sharedStrings.xml", b"<sst><si><t>shared alpha</t></si></sst>"),
        ("xl/worksheets/sheet7.xml", b"<worksheet><row><c r=\"B3\" t=\"s\"><v>0</v></c><c r=\"F3\"><v>42</v></c></row></worksheet>"),
        ("ppt/_rels/presentation.xml.rels", b"<Relationships><Relationship Id=\"first\" Target=\"slides/slide1.xml\"/><Relationship Id=\"second\" Target=\"slides/slide2.xml\"/></Relationships>"),
        ("ppt/slides/slide1.xml", b"<p:sld><a:p><a:t>last</a:t></a:p></p:sld>"),
        ("ppt/slides/slide2.xml", b"<p:sld><a:p><a:t>alpha</a:t></a:p></p:sld>")], deflate)
}
#[cfg(test)]
#[test]
fn every_office_format_is_detected_from_content_and_extracts_text() {
    for kind in [
        Kind::Docx,
        Kind::Docm,
        Kind::Xlsx,
        Kind::Xlsm,
        Kind::Pptx,
        Kind::Pptm,
        Kind::Odt,
        Kind::Ods,
        Kind::Odp,
    ] {
        for deflate in [false, true] {
            let bytes = office(kind, deflate);
            assert_eq!(sniff(&bytes).unwrap(), kind);
            let got = extract(kind, &bytes).unwrap();
            assert!(got.text.contains("alpha"), "{kind:?}: {}", got.text);
            assert_eq!(got.from, kind.name());
            assert!(!got.text.contains("deleted"));
            if matches!(kind, Kind::Xlsx | Kind::Xlsm) {
                assert!(got.text.contains("B3: shared alpha\nF3: 42"));
            }
            if matches!(kind, Kind::Pptx | Kind::Pptm) {
                assert!(got.text.find("alpha") < got.text.find("last"));
            }
        }
    }
    assert_eq!(sniff(b"plain docx").unwrap(), Kind::Other);
    assert_eq!(
        sniff(&archive(&[("word/document.xml", b"<p>alpha</p>")], false)).unwrap(),
        Kind::Other
    );
}
#[cfg(test)]
#[test]
fn zip_caps_refuse_bombs_and_accept_controls() {
    assert!(zip::Zip::read(&archive(&[("a", b"alpha")], true), 100).is_ok());
    let bomb = vec![b'a'; 100000];
    assert!(
        zip::Zip::read(&archive(&[("a", &bomb)], true), MOST_TEXT)
            .err()
            .unwrap()
            .contains("ratio")
    );
    let names: Vec<_> = (0..zip::MOST_ENTRIES + 1)
        .map(|n| format!("entry{n}"))
        .collect();
    let entries: Vec<_> = names.iter().map(|n| (n.as_str(), b"".as_slice())).collect();
    assert!(
        zip::Zip::read(&archive(&entries, false), MOST_TEXT)
            .err()
            .unwrap()
            .contains("count")
    );
    assert!(
        zip::Zip::read(&archive(&[("a", b"alpha")], false), 4)
            .err()
            .unwrap()
            .contains("bytes")
    );
    let too_big = vec![b'a'; zip::MOST_ENTRY + 1];
    assert!(
        zip::Zip::read(&archive(&[("a", &too_big)], false), MOST_TEXT)
            .err()
            .unwrap()
            .contains("bytes")
    );
}
#[cfg(test)]
#[test]
fn zip_refuses_ambiguous_unsafe_and_corrupt_entries() {
    for name in [
        "../escape",
        "/absolute",
        "a/../escape",
        "a\\escape",
        "C:escape",
    ] {
        assert!(
            zip::Zip::read(&archive(&[(name, b"x")], false), MOST_TEXT).is_err(),
            "{name}"
        );
    }
    assert!(
        zip::Zip::read(&archive(&[("a", b"x"), ("a", b"y")], false), MOST_TEXT)
            .err()
            .unwrap()
            .contains("duplicate")
    );
    let good = archive(&[("a", b"alpha")], false);
    for (local, central, value, reason) in [
        (6, 8, 1, "Encrypted"),
        (6, 8, 64, "Encrypted"),
        (7, 9, 32, "Encrypted"),
        (8, 10, 9, "method"),
        (8, 10, 12, "method"),
        (8, 10, 14, "method"),
        (8, 10, 93, "method"),
    ] {
        let mut b = good.clone();
        let cd = b.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        b[local] = value;
        b[cd + central] = value;
        assert!(
            zip::Zip::read(&b, MOST_TEXT)
                .err()
                .unwrap()
                .contains(reason)
        );
    }
    let mut crc = good.clone();
    crc[31] ^= 1;
    assert!(
        zip::Zip::read(&crc, MOST_TEXT)
            .err()
            .unwrap()
            .contains("CRC")
    );
    let mut zip64 = good.clone();
    let end = zip64.len() - 22;
    zip64[end + 10..end + 12].fill(255);
    assert!(
        zip::Zip::read(&zip64, MOST_TEXT)
            .err()
            .unwrap()
            .contains("ZIP64")
    );
    let nested = archive(&[("b", b"beta")], false);
    let mut overlap = archive(&[("a", &nested), ("b", b"beta")], false);
    let outer_directory = 31 + nested.len() + 31 + 4;
    overlap[outer_directory + 47 + 42..outer_directory + 47 + 46]
        .copy_from_slice(&31u32.to_le_bytes());
    assert!(
        zip::Zip::read(&overlap, MOST_TEXT)
            .err()
            .unwrap()
            .contains("overlap")
    );
    let mut extra = good.clone();
    let directory = 36;
    extra[directory + 30..directory + 32].copy_from_slice(&4u16.to_le_bytes());
    extra.splice(directory + 47..directory + 47, [1, 0, 0, 0]);
    let end = extra.len() - 22;
    extra[end + 12..end + 16].copy_from_slice(&51u32.to_le_bytes());
    assert!(
        zip::Zip::read(&extra, MOST_TEXT)
            .err()
            .unwrap()
            .contains("ZIP64")
    );
}
#[cfg(test)]
#[test]
fn xml_refuses_doctype_unknown_entities_and_depth_bombs() {
    assert!(xml::tokens(b"<p>&amp;&lt;&gt;&apos;&quot;&#65;&#x42;</p>").is_ok());
    for bad in [
        "<!DOCTYPE p><p>x</p>".to_string(),
        "<p>&secret;</p>".into(),
        format!(
            "{}x{}",
            "<p>".repeat(xml::MOST_DEPTH + 1),
            "</p>".repeat(xml::MOST_DEPTH + 1)
        ),
    ] {
        assert!(xml::tokens(bad.as_bytes()).is_err(), "{bad}");
    }
    assert!(
        xml::tokens(
            format!(
                "{}x{}",
                "<p>".repeat(xml::MOST_DEPTH),
                "</p>".repeat(xml::MOST_DEPTH)
            )
            .as_bytes()
        )
        .is_ok()
    );
}
#[cfg(test)]
#[test]
fn read_pages_extracted_lines_and_preserves_original_identity() {
    let scratch = crate::storage::scratch::root();
    if crate::enforcement::free_bytes(&scratch) < crate::enforcement::SCRATCH_FLOOR + 1024 * 1024 {
        crate::enforcement::stood_down(
            "document Read and overwrite fixtures",
            Some("scratch has less than the shared 10.5 GiB floor plus fixture space"),
            "this document parsing row after the operator frees scratch space",
        );
        return;
    }
    let d = scratch.join(format!(
        "resolute-extract-{}",
        crate::session::live::new_id()
    ));
    std::fs::create_dir(&d).unwrap();
    let bytes = office(Kind::Docx, false);
    std::fs::write(d.join("misleading.bin"), &bytes).unwrap();
    let result = super::super::run(
        "Read",
        &serde_json::json!({"path":"misleading.bin", "limit":1}),
        &d,
    );
    assert!(result.success, "{:?}", result.error);
    assert_eq!(result.result["content"], "alpha & beta");
    assert_eq!(result.result["extracted_from"], "docx");
    assert_eq!(result.result["is_binary"], false);
    assert_eq!(result.result["file_size"], bytes.len());
    assert_eq!(
        result.result["file_sha256"],
        crate::events::log::sha256_hex(&bytes)
    );
    assert_eq!(result.result["next_offset"], 2);
    for kind in [Kind::Docx, Kind::Odt, Kind::Xlsx] {
        let bytes = office(kind, false);
        std::fs::write(d.join("misleading.bin"), &bytes).unwrap();
        for (tool, args) in [
            (
                "Write",
                serde_json::json!({"path":"misleading.bin", "content":"replace"}),
            ),
            (
                "Edit",
                serde_json::json!({"path":"misleading.bin", "old_string":"alpha", "new_string":"replace"}),
            ),
            (
                "Patch",
                serde_json::json!({"path":"misleading.bin", "patch":"@@ -1 +1 @@\n-alpha\n+replace\n"}),
            ),
        ] {
            let result = super::super::run(tool, &args, &d);
            assert!(!result.success, "{tool}");
            assert!(result.error.unwrap().contains("Convert"), "{tool}");
            assert_eq!(std::fs::read(d.join("misleading.bin")).unwrap(), bytes);
        }
    }
    let malformed = b"PK\x03\x04\0not-a-directory";
    std::fs::write(d.join("misleading.bin"), malformed).unwrap();
    let refusal = super::super::run(
        "Write",
        &serde_json::json!({"path":"misleading.bin", "content":"replace"}),
        &d,
    );
    assert!(refusal.success, "{:?}", refusal.error);
    assert_eq!(std::fs::read(d.join("misleading.bin")).unwrap(), b"replace");
    std::fs::write(d.join("plain.docx"), "plain text").unwrap();
    assert!(
        super::super::run(
            "Write",
            &serde_json::json!({"path":"plain.docx", "content":"updated"}),
            &d
        )
        .success
    );
    std::fs::remove_dir_all(d).unwrap();
}

#[cfg(test)]
#[test]
fn open_document_repetition_and_cached_values_are_bounded() {
    let bytes = archive(&[("mimetype", b"application/vnd.oasis.opendocument.spreadsheet"), ("content.xml", b"<office:document><table:table><table:table-row table:number-rows-repeated=\"2\"><table:table-cell table:number-columns-repeated=\"2\" office:value=\"42\"/></table:table-row></table:table><text:tracked-changes><text:p>deleted</text:p></text:tracked-changes></office:document>")], false);
    let got = extract(Kind::Ods, &bytes).unwrap();
    assert_eq!(got.text.matches("42").count(), 4);
    assert!(!got.text.contains("deleted"));
    let bad = archive(&[("mimetype", b"application/vnd.oasis.opendocument.spreadsheet"), ("content.xml", b"<table:table-row table:number-rows-repeated=\"10001\"><text:p>alpha</text:p></table:table-row>")], false);
    assert!(
        extract(Kind::Ods, &bad)
            .err()
            .unwrap()
            .contains("repetition")
    );
}

#[cfg(test)]
#[test]
fn office_relationship_order_and_ancillary_text_are_visible() {
    let got = extract(Kind::Docx, &office(Kind::Docx, false)).unwrap();
    assert!(got.text.contains("header"));
    let types = b"<Types><Override ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/></Types>";
    let bytes = archive(&[("[Content_Types].xml", types), ("xl/workbook.xml", b"<workbook><sheet name=\"second\" r:id=\"b\"/><sheet name=\"first\" r:id=\"a\"/></workbook>"), ("xl/_rels/workbook.xml.rels", b"<Relationships><Relationship Id=\"a\" Target=\"worksheets/a.xml\"/><Relationship Id=\"b\" Target=\"worksheets/b.xml\"/></Relationships>"), ("xl/worksheets/a.xml", b"<worksheet><c r=\"A1\" t=\"inlineStr\"><is><t>last</t></is></c></worksheet>"), ("xl/worksheets/b.xml", b"<worksheet><c r=\"B7\"><v>42</v></c></worksheet>")], false);
    let got = extract(Kind::Xlsx, &bytes).unwrap();
    assert!(got.text.contains("B7: 42") && got.text.contains("A1: last"));
    assert!(got.text.find("B7: 42") < got.text.find("A1: last"));
}

#[cfg(test)]
#[test]
fn zip_data_descriptors_are_verified_with_or_without_signatures() {
    for signed in [false, true] {
        let mut bytes = archive(&[("a", b"alpha")], false);
        let directory = 36;
        let crc = bytes[14..18].to_vec();
        bytes[6] = 8;
        bytes[14..26].fill(0);
        bytes[directory + 8] = 8;
        let mut descriptor = Vec::new();
        if signed {
            descriptor.extend_from_slice(b"PK\x07\x08");
        }
        descriptor.extend_from_slice(&crc);
        put32(&mut descriptor, 5);
        put32(&mut descriptor, 5);
        bytes.splice(directory..directory, descriptor.clone());
        let end = bytes.len() - 22;
        bytes[end + 16..end + 20]
            .copy_from_slice(&((directory + descriptor.len()) as u32).to_le_bytes());
        assert!(zip::Zip::read(&bytes, MOST_TEXT).is_ok());
        let last_descriptor_byte = directory + descriptor.len() - 1;
        bytes[last_descriptor_byte] ^= 1;
        assert!(
            zip::Zip::read(&bytes, MOST_TEXT)
                .err()
                .unwrap()
                .contains("descriptor")
        );
    }
}

#[cfg(test)]
#[test]
fn shared_string_references_cannot_amplify_past_the_text_limit() {
    let shared = format!("<sst><si><t>{}</t></si></sst>", "x".repeat(1024 * 1024));
    let cell = "<c r=\"A1\" t=\"s\"><v>0</v></c>";
    let sheet = format!("<worksheet>{}</worksheet>", cell.repeat(65));
    let bytes = archive(&[("[Content_Types].xml", b"<Types><Override ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/></Types>"), ("xl/workbook.xml", b"<workbook><sheet name=\"alpha\" r:id=\"a\"/></workbook>"), ("xl/_rels/workbook.xml.rels", b"<Relationships><Relationship Id=\"a\" Target=\"worksheets/a.xml\"/></Relationships>"), ("xl/sharedStrings.xml", shared.as_bytes()), ("xl/worksheets/a.xml", sheet.as_bytes())], false);
    assert!(
        extract(Kind::Xlsx, &bytes)
            .err()
            .unwrap()
            .contains("byte limit")
    );
}

#[cfg(test)]
fn fixture_directory(label: &str, bytes: u64) -> Option<std::path::PathBuf> {
    let root = crate::storage::scratch::root();
    if crate::enforcement::free_bytes(&root)
        < crate::enforcement::SCRATCH_FLOOR.saturating_add(bytes)
    {
        crate::enforcement::stood_down(
            "binary classification fixtures",
            Some("scratch is below the shared floor plus fixture space"),
            "these document parsing rows after the operator frees scratch space",
        );
        return None;
    }
    let dir = root.join(format!(
        "resolute-{label}-{}",
        crate::session::live::new_id()
    ));
    std::fs::create_dir(&dir).unwrap();
    Some(dir)
}
#[cfg(test)]
fn check_archive_replacement(bytes: &[u8], label: &str) {
    let Some(dir) = fixture_directory(label, bytes.len() as u64) else {
        return;
    };
    let path = dir.join("archive.jar");
    std::fs::write(&path, bytes).unwrap();
    let mut failures = Vec::new();
    let read = super::super::run("Read", &serde_json::json!({"path":"archive.jar"}), &dir);
    if !read.success {
        failures.push(format!("binary Read failed: {:?}", read.error));
    } else {
        if read.result["is_binary"] != true
            || read.result["file_size"] != bytes.len()
            || read.result["file_sha256"] != crate::events::log::sha256_hex(bytes)
        {
            failures.push(format!("binary metadata changed: {:?}", read.result));
        }
    }
    let write = super::super::run(
        "Write",
        &serde_json::json!({"path":"archive.jar", "content":"replacement"}),
        &dir,
    );
    if !write.success {
        failures.push(format!("archive Write refused: {:?}", write.error));
    }
    let document = office(Kind::Docx, false);
    std::fs::write(dir.join("document.docx"), &document).unwrap();
    let protected = super::super::run(
        "Write",
        &serde_json::json!({"path":"document.docx", "content":"replacement"}),
        &dir,
    );
    if protected.success || std::fs::read(dir.join("document.docx")).unwrap() != document {
        failures.push("the office control was overwritten".into());
    }
    std::fs::remove_dir_all(dir).unwrap();
    assert!(failures.is_empty(), "{label}: {failures:?}");
}
#[cfg(test)]
fn zip64_archive() -> Vec<u8> {
    let mut bytes = archive(&[("payload.bin", b"archive data")], false);
    let end = bytes.len() - 22;
    let directory_size = u32::from_le_bytes(bytes[end + 12..end + 16].try_into().unwrap());
    let directory_start = u32::from_le_bytes(bytes[end + 16..end + 20].try_into().unwrap());
    let mut footer = bytes[end..].to_vec();
    footer[8..12].fill(255);
    footer[12..20].fill(255);
    bytes.truncate(end);
    bytes.extend_from_slice(b"PK\x06\x06");
    bytes.extend_from_slice(&44u64.to_le_bytes());
    put16(&mut bytes, 45);
    put16(&mut bytes, 45);
    put32(&mut bytes, 0);
    put32(&mut bytes, 0);
    bytes.extend_from_slice(&1u64.to_le_bytes());
    bytes.extend_from_slice(&1u64.to_le_bytes());
    bytes.extend_from_slice(&(directory_size as u64).to_le_bytes());
    bytes.extend_from_slice(&(directory_start as u64).to_le_bytes());
    bytes.extend_from_slice(b"PK\x06\x07");
    put32(&mut bytes, 0);
    bytes.extend_from_slice(&(end as u64).to_le_bytes());
    put32(&mut bytes, 1);
    bytes.extend_from_slice(&footer);
    bytes
}
#[cfg(test)]
fn crypto_crc(mut value: u32, byte: u8) -> u32 {
    value ^= byte as u32;
    for _ in 0..8 {
        value = if value & 1 != 0 {
            (value >> 1) ^ 0xedb88320
        } else {
            value >> 1
        };
    }
    value
}
#[cfg(test)]
fn crypto_update(keys: &mut [u32; 3], byte: u8) {
    keys[0] = crypto_crc(keys[0], byte);
    keys[1] = keys[1]
        .wrapping_add(keys[0] & 255)
        .wrapping_mul(134775813)
        .wrapping_add(1);
    keys[2] = crypto_crc(keys[2], (keys[1] >> 24) as u8);
}
#[cfg(test)]
fn encrypted_archive() -> Vec<u8> {
    let mut bytes = archive(&[("payload.bin", b"archive data")], false);
    let data = 30 + "payload.bin".len();
    let packed = u32::from_le_bytes(bytes[18..22].try_into().unwrap()) as usize;
    let mut header = [0u8; 12];
    header[11] = bytes[17];
    let mut keys = [0x12345678, 0x23456789, 0x34567890];
    for byte in b"fixture" {
        crypto_update(&mut keys, *byte);
    }
    let mut encrypted = Vec::new();
    for byte in header.iter().chain(bytes[data..data + packed].iter()) {
        let key = (keys[2] | 2) & 65535;
        encrypted.push(*byte ^ ((key.wrapping_mul(key ^ 1) >> 8) as u8));
        crypto_update(&mut keys, *byte);
    }
    bytes.splice(data..data + packed, encrypted);
    let directory = data + packed + 12;
    bytes[6] |= 1;
    bytes[directory + 8] |= 1;
    bytes[18..22].copy_from_slice(&((packed + 12) as u32).to_le_bytes());
    bytes[directory + 20..directory + 24].copy_from_slice(&((packed + 12) as u32).to_le_bytes());
    let offset = bytes.len() - 6;
    bytes[offset..offset + 4].copy_from_slice(&(directory as u32).to_le_bytes());
    bytes
}
#[cfg(test)]
#[test]
fn plain_archives_keep_binary_metadata_and_can_be_replaced() {
    check_archive_replacement(
        &archive(
            &[("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\n")],
            true,
        ),
        "plain-archive",
    );
}
#[cfg(test)]
#[test]
fn encrypted_archives_keep_binary_metadata_and_can_be_replaced() {
    check_archive_replacement(&encrypted_archive(), "encrypted-archive");
}
#[cfg(test)]
#[test]
fn zip64_archives_keep_binary_metadata_and_can_be_replaced() {
    check_archive_replacement(&zip64_archive(), "zip64-archive");
}
#[cfg(test)]
#[test]
fn a_sparse_binary_past_the_document_limit_keeps_its_identity() {
    let size = 65 * 1024 * 1024;
    let Some(dir) = fixture_directory("large-binary", size) else {
        return;
    };
    let path = dir.join("weights.bin");
    std::fs::File::create(&path).unwrap().set_len(size).unwrap();
    let hash = crate::events::log::sha256_hex_of(std::fs::File::open(&path).unwrap()).unwrap();
    let read = super::super::run("Read", &serde_json::json!({"path":"weights.bin"}), &dir);
    std::fs::remove_dir_all(dir).unwrap();
    assert!(read.success, "{:?}", read.error);
    assert_eq!(read.result["is_binary"], true);
    assert_eq!(read.result["file_size"], size);
    assert_eq!(read.result["file_sha256"], hash);
}
#[cfg(test)]
fn sparse_archive(path: &std::path::Path, size: u64) {
    use std::io::{Seek, SeekFrom};
    let template = archive(&[("payload.bin", b"")], false);
    let data = 30 + "payload.bin".len();
    let mut prefix = template[..data].to_vec();
    let mut footer = template[data..].to_vec();
    let mut crc = flate2::Crc::new();
    let zeros = [0u8; 65536];
    let mut left = size;
    while left > 0 {
        let n = left.min(zeros.len() as u64) as usize;
        crc.update(&zeros[..n]);
        left -= n as u64;
    }
    prefix[14..18].copy_from_slice(&crc.sum().to_le_bytes());
    prefix[18..22].copy_from_slice(&(size as u32).to_le_bytes());
    prefix[22..26].copy_from_slice(&(size as u32).to_le_bytes());
    footer[16..20].copy_from_slice(&crc.sum().to_le_bytes());
    footer[20..24].copy_from_slice(&(size as u32).to_le_bytes());
    footer[24..28].copy_from_slice(&(size as u32).to_le_bytes());
    let directory = data as u64 + size;
    let end_offset = footer.len() - 6;
    footer[end_offset..end_offset + 4].copy_from_slice(&(directory as u32).to_le_bytes());
    let mut file = std::fs::File::create(path).unwrap();
    file.write_all(&prefix).unwrap();
    file.seek(SeekFrom::Start(directory)).unwrap();
    file.write_all(&footer).unwrap();
}
#[cfg(test)]
#[test]
fn an_archive_past_the_document_limit_is_binary_and_can_be_replaced() {
    let size = 65 * 1024 * 1024;
    let Some(dir) = fixture_directory("large-archive", size + 1024) else {
        return;
    };
    let path = dir.join("release.zip");
    sparse_archive(&path, size);
    let hash = crate::events::log::sha256_hex_of(std::fs::File::open(&path).unwrap()).unwrap();
    let length = std::fs::metadata(&path).unwrap().len();
    let read = super::super::run("Read", &serde_json::json!({"path":"release.zip"}), &dir);
    let write = super::super::run(
        "Write",
        &serde_json::json!({"path":"release.zip", "content":"replacement"}),
        &dir,
    );
    std::fs::remove_dir_all(dir).unwrap();
    assert!(
        read.success && write.success,
        "Read: {:?}; Write: {:?}",
        read.error,
        write.error
    );
    assert_eq!(read.result["is_binary"], true);
    assert_eq!(read.result["file_size"], length);
    assert_eq!(read.result["file_sha256"], hash);
}
#[cfg(test)]
#[test]
fn a_pdf_header_in_plain_text_does_not_change_text_read() {
    let Some(dir) = fixture_directory("pdf-header-notes", 1024) else {
        return;
    };
    let text = "%PDF-1.7 header example\nordinary notes\n";
    std::fs::write(dir.join("notes.txt"), text).unwrap();
    let read = super::super::run("Read", &serde_json::json!({"path":"notes.txt"}), &dir);
    std::fs::remove_dir_all(dir).unwrap();
    assert!(read.success, "{:?}", read.error);
    assert_eq!(read.result["is_binary"], false);
    assert_eq!(read.result["content"], text.trim_end());
    assert_eq!(read.result["total_lines"], 2);
}
#[cfg(test)]
#[test]
fn ole_containers_are_not_mistaken_for_supported_office_files() {
    let Some(dir) = fixture_directory("ole-container", 1024) else {
        return;
    };
    let mut bytes = vec![0; 512];
    bytes[..8].copy_from_slice(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1");
    std::fs::write(dir.join("installer.msi"), &bytes).unwrap();
    let read = super::super::run("Read", &serde_json::json!({"path":"installer.msi"}), &dir);
    let write = super::super::run(
        "Write",
        &serde_json::json!({"path":"installer.msi", "content":"replacement"}),
        &dir,
    );
    std::fs::remove_dir_all(dir).unwrap();
    assert!(
        read.success && write.success,
        "Read: {:?}; Write: {:?}",
        read.error,
        write.error
    );
    assert!(
        read.result["content"]
            .as_str()
            .unwrap()
            .contains("OLE container")
    );
}

#[cfg(test)]
#[test]
fn recognized_office_documents_still_refuse_excessive_expansion() {
    let Some(dir) = fixture_directory("office-expansion", 1024 * 1024) else {
        return;
    };
    let body = format!(
        "<w:document><w:p><w:t>{}</w:t></w:p></w:document>",
        "a".repeat(100000)
    );
    let bytes = archive(&[("[Content_Types].xml", b"<Types><Override ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/></Types>"), ("word/document.xml", body.as_bytes())], true);
    std::fs::write(dir.join("document.docx"), &bytes).unwrap();
    let read = super::super::run("Read", &serde_json::json!({"path":"document.docx"}), &dir);
    let write = super::super::run(
        "Write",
        &serde_json::json!({"path":"document.docx", "content":"replacement"}),
        &dir,
    );
    let unchanged = std::fs::read(dir.join("document.docx")).unwrap() == bytes;
    std::fs::remove_dir_all(dir).unwrap();
    assert!(!read.success);
    let why = read.error.unwrap();
    assert!(
        why.contains("ratio") && why.contains("operator") && why.contains("Convert"),
        "{why}"
    );
    assert!(!write.success && write.error.unwrap().contains("Convert") && unchanged);
}

#[cfg(test)]
#[test]
fn large_plain_text_with_a_pdf_header_stays_a_text_read() {
    let size = 65 * 1024 * 1024;
    let Some(dir) = fixture_directory("large-pdf-header-text", size + 1024) else {
        return;
    };
    let path = dir.join("notes.txt");
    let header = "%PDF-1.7 header example\n";
    let mut file = std::fs::File::create(&path).unwrap();
    file.write_all(header.as_bytes()).unwrap();
    let line = format!("{}\n", "x".repeat(4095));
    for _ in 0..size / line.len() as u64 {
        file.write_all(line.as_bytes()).unwrap();
    }
    drop(file);
    let hash = crate::events::log::sha256_hex_of(std::fs::File::open(&path).unwrap()).unwrap();
    let length = std::fs::metadata(&path).unwrap().len();
    let read = super::super::run(
        "Read",
        &serde_json::json!({"path":"notes.txt", "limit":1}),
        &dir,
    );
    std::fs::remove_dir_all(dir).unwrap();
    assert!(read.success, "{:?}", read.error);
    assert_eq!(read.result["is_binary"], false);
    assert_eq!(read.result["content"], header.trim_end());
    assert_eq!(read.result["file_size"], length);
    assert_eq!(read.result["file_sha256"], hash);
}
