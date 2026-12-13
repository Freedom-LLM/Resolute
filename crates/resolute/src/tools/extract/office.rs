use super::Budget;
use super::{
    Extracted, Kind,
    xml::{self, Token},
    zip::Zip,
};
use std::collections::BTreeMap;

fn append(out: &mut String, part: &str, budget: &Budget) -> Result<(), String> {
    if part.len() > super::MOST_TEXT.saturating_sub(out.len()) {
        return Err("Extracted text exceeds the byte limit".into());
    }
    budget.built(part.len())?;
    out.push_str(part);
    Ok(())
}

fn xml_in(zip: &Zip, path: &str, budget: &Budget) -> Result<Vec<Token>, String> {
    xml::tokens_bounded(
        zip.get(path)
            .ok_or_else(|| format!("Document part {path} is missing"))?,
        budget,
    )
}
fn attr<'a>(a: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
    a.iter()
        .find(|(k, _)| xml::local(k) == name)
        .map(|(_, v)| v.as_str())
}
fn target(base: &str, path: &str) -> Result<String, String> {
    if path.contains(['\\', ':', '\0', '?', '#']) {
        return Err("Document relationship target is not a local part".into());
    }
    let mut parts: Vec<&str> = if path.starts_with('/') {
        Vec::new()
    } else {
        base.split('/').filter(|s| !s.is_empty()).collect()
    };
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err("Document relationship escapes its container".into());
                }
            }
            _ => parts.push(part),
        }
    }
    Ok(parts.join("/"))
}
fn relationships(
    zip: &Zip,
    path: &str,
    base: &str,
    budget: &Budget,
) -> Result<BTreeMap<String, String>, String> {
    let mut found = BTreeMap::new();
    for token in xml_in(zip, path, budget)? {
        if let Token::Start(name, a) = token
            && xml::local(&name) == "Relationship"
        {
            if attr(&a, "TargetMode") == Some("External") {
                continue;
            }
            if let (Some(id), Some(to)) = (attr(&a, "Id"), attr(&a, "Target"))
                && found.insert(id.into(), target(base, to)?).is_some()
            {
                return Err("Duplicate document relationship identifier".into());
            }
        }
    }
    Ok(found)
}
fn text_runs(tokens: Vec<Token>, odf: bool, budget: &Budget) -> Result<String, String> {
    let mut out = String::new();
    let mut capture = 0usize;
    let mut deleted = 0usize;
    let mut stack = Vec::new();
    for token in tokens {
        budget.work(1)?;
        let before = out.len();
        match token {
            Token::Start(name, a) => {
                let n = xml::local(&name);
                if n == "del" || (odf && matches!(n, "tracked-changes" | "deletion")) {
                    deleted += 1;
                }
                if if odf {
                    matches!(n, "p" | "h")
                } else {
                    n == "t"
                } {
                    capture += 1;
                }
                if deleted == 0 {
                    match n {
                        "tab" => out.push('\t'),
                        "br" | "line-break" => out.push('\n'),
                        "s" if odf => {
                            let count = attr(&a, "c")
                                .unwrap_or("1")
                                .parse::<usize>()
                                .map_err(|_| "Invalid ODF space count")?;
                            if count > 10000 {
                                return Err("ODF space count exceeds the extraction limit".into());
                            }
                            out.extend(std::iter::repeat_n(' ', count));
                        }
                        _ => {}
                    }
                }
                let repeats = if odf && matches!(n, "table-cell" | "table-row") {
                    attr(
                        &a,
                        if n == "table-cell" {
                            "number-columns-repeated"
                        } else {
                            "number-rows-repeated"
                        },
                    )
                    .unwrap_or("1")
                    .parse::<usize>()
                    .map_err(|_| "Invalid ODF repetition count")?
                } else {
                    1
                };
                if repeats == 0 || repeats > 10000 {
                    return Err("ODF repetition count exceeds the extraction limit".into());
                }
                let cached = if odf && n == "table-cell" {
                    attr(&a, "value")
                        .or_else(|| attr(&a, "boolean-value"))
                        .or_else(|| attr(&a, "string-value"))
                        .map(str::to_owned)
                } else {
                    None
                };
                stack.push((out.len(), repeats, cached));
            }
            Token::Text(t) if capture > 0 && deleted == 0 => out.push_str(&t),
            Token::End(name) => {
                let n = xml::local(&name);
                let (start, repeats, cached) = stack.pop().ok_or("Unbalanced document text")?;
                if deleted == 0
                    && out.len() == start
                    && let Some(value) = cached
                {
                    out.push_str(&value);
                }
                if if odf {
                    matches!(n, "p" | "h")
                } else {
                    n == "t"
                } {
                    capture = capture.saturating_sub(1);
                }
                if deleted == 0 && matches!(n, "p" | "h" | "tr" | "table-row") {
                    out.push('\n');
                }
                if deleted == 0 && matches!(n, "tc" | "table-cell") {
                    out.push('\t');
                }
                if n == "del" || (odf && matches!(n, "tracked-changes" | "deletion")) {
                    deleted = deleted.saturating_sub(1);
                }
                if deleted == 0 && repeats > 1 {
                    let segment = out.get(start..).ok_or("Invalid document text range")?;
                    let added = segment
                        .len()
                        .checked_mul(repeats - 1)
                        .ok_or("ODF repeated text exceeds the byte limit")?;
                    if added > super::MOST_TEXT.saturating_sub(out.len()) {
                        return Err("ODF repeated text exceeds the byte limit".into());
                    }
                    let segment = segment.to_string();
                    for _ in 1..repeats {
                        out.push_str(&segment);
                    }
                }
            }
            _ => {}
        }
        budget.built(out.len().saturating_sub(before))?;
        if out.len() > super::MOST_TEXT {
            return Err("Extracted text exceeds the byte limit".into());
        }
    }
    Ok(out)
}
fn shared_strings(zip: &Zip, budget: &Budget) -> Result<Vec<String>, String> {
    let Some(bytes) = zip.get("xl/sharedStrings.xml") else {
        return Ok(Vec::new());
    };
    let mut strings = Vec::new();
    let mut current = String::new();
    let mut in_text = false;
    for token in xml::tokens_bounded(bytes, budget)? {
        match token {
            Token::Start(n, _) if xml::local(&n) == "si" => current.clear(),
            Token::Start(n, _) if xml::local(&n) == "t" => in_text = true,
            Token::End(n) if xml::local(&n) == "t" => in_text = false,
            Token::End(n) if xml::local(&n) == "si" => {
                budget.built(current.len())?;
                strings.push(current.clone());
            }
            Token::Text(t) if in_text => current.push_str(&t),
            _ => {}
        }
    }
    Ok(strings)
}
fn sheet(zip: &Zip, path: &str, shared: &[String], budget: &Budget) -> Result<String, String> {
    let mut out = String::new();
    let mut reference = String::new();
    let mut kind = String::new();
    let mut value = String::new();
    let mut capture = false;
    for token in xml_in(zip, path, budget)? {
        match token {
            Token::Start(n, a) if xml::local(&n) == "c" => {
                reference = attr(&a, "r").unwrap_or("?").to_string();
                kind = attr(&a, "t").unwrap_or("").to_string();
                value.clear();
            }
            Token::Start(n, _) if matches!(xml::local(&n), "v" | "t") => capture = true,
            Token::End(n) if matches!(xml::local(&n), "v" | "t") => capture = false,
            Token::Text(t) if capture => value.push_str(&t),
            Token::End(n) if xml::local(&n) == "c" => {
                let text = if kind == "s" {
                    let index = value
                        .parse::<usize>()
                        .map_err(|_| "Invalid shared string index")?;
                    shared
                        .get(index)
                        .ok_or("Shared string index is out of range")?
                } else {
                    &value
                };
                append(&mut out, &reference, budget)?;
                append(&mut out, ": ", budget)?;
                append(&mut out, text, budget)?;
                append(&mut out, "\n", budget)?;
            }
            _ => {}
        }
    }
    Ok(out)
}
pub(super) fn text(kind: Kind, zip: &Zip) -> Result<Extracted, String> {
    text_bounded(kind, zip, &Budget::default())
}
pub(super) fn text_bounded(kind: Kind, zip: &Zip, budget: &Budget) -> Result<Extracted, String> {
    let mut text = String::new();
    let mut parts = BTreeMap::new();
    match kind {
        Kind::Docx | Kind::Docm => {
            text = text_runs(xml_in(zip, "word/document.xml", budget)?, false, budget)?;
            for name in zip.names().filter(|n| {
                n.starts_with("word/")
                    && n.ends_with(".xml")
                    && (n.starts_with("word/header")
                        || n.starts_with("word/footer")
                        || matches!(
                            *n,
                            "word/footnotes.xml" | "word/endnotes.xml" | "word/comments.xml"
                        ))
            }) {
                append(&mut text, "\n", budget)?;
                append(
                    &mut text,
                    &text_runs(xml_in(zip, name, budget)?, false, budget)?,
                    budget,
                )?;
            }
        }
        Kind::Xlsx | Kind::Xlsm => {
            let shared = shared_strings(zip, budget)?;
            let rels = relationships(zip, "xl/_rels/workbook.xml.rels", "xl", budget)?;
            for token in xml_in(zip, "xl/workbook.xml", budget)? {
                if let Token::Start(n, a) = token
                    && xml::local(&n) == "sheet"
                {
                    let id = attr(&a, "id").ok_or("Workbook sheet has no relationship")?;
                    let path = rels
                        .get(id)
                        .ok_or("Workbook sheet relationship is missing")?;
                    if !path.starts_with("xl/worksheets/") {
                        return Err("Workbook relationship is not a worksheet".into());
                    }
                    append(&mut text, attr(&a, "name").unwrap_or("Sheet"), budget)?;
                    append(&mut text, "\n", budget)?;
                    budget.work(path.len().saturating_add(1))?;
                    if !parts.contains_key(path) {
                        parts.insert(path.clone(), sheet(zip, path, &shared, budget)?);
                    }
                    append(&mut text, &parts[path], budget)?;
                }
            }
        }
        Kind::Pptx | Kind::Pptm => {
            let rels = relationships(zip, "ppt/_rels/presentation.xml.rels", "ppt", budget)?;
            for token in xml_in(zip, "ppt/presentation.xml", budget)? {
                if let Token::Start(n, a) = token
                    && xml::local(&n) == "sldId"
                {
                    let id = a
                        .iter()
                        .find(|(key, _)| key.contains(':') && xml::local(key) == "id")
                        .map(|(_, value)| value)
                        .ok_or("Slide has no relationship")?;
                    let path = rels.get(id).ok_or("Slide relationship is missing")?;
                    if !path.starts_with("ppt/slides/") {
                        return Err("Presentation relationship is not a slide".into());
                    }
                    budget.work(path.len().saturating_add(1))?;
                    if !parts.contains_key(path) {
                        parts.insert(
                            path.clone(),
                            text_runs(xml_in(zip, path, budget)?, false, budget)?,
                        );
                    }
                    append(&mut text, &parts[path], budget)?;
                    append(&mut text, "\n", budget)?;
                }
            }
        }
        Kind::Odt | Kind::Ods | Kind::Odp => {
            text = text_runs(xml_in(zip, "content.xml", budget)?, true, budget)?
        }
        _ => return Err("Unsupported office format".into()),
    }
    if text.len() > super::MOST_TEXT {
        return Err("Extracted text exceeds the byte limit".into());
    }
    Ok(Extracted {
        text,
        from: kind.name(),
        note: super::NOTE.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn workbook(references: usize, elements: usize) -> Vec<u8> {
        let names = "<sheet name=\"s\" r:id=\"one\"/>".repeat(references);
        let workbook = format!("<workbook>{names}</workbook>");
        let body = format!(
            "<worksheet>{}</worksheet>",
            "<x a=\"000000000001\"/>".repeat(elements)
        );
        super::super::tests::archive(&[
            ("xl/workbook.xml", workbook.as_bytes()),
            ("xl/_rels/workbook.xml.rels", b"<Relationships><Relationship Id=\"one\" Target=\"worksheets/one.xml\"/></Relationships>"),
            ("xl/worksheets/one.xml", body.as_bytes()),
        ], false)
    }
    #[test]
    fn repeated_worksheet_parts_are_parsed_once_and_distinct_parts_still_read() {
        let bytes = workbook(10_000, 1_000);
        assert!(bytes.len() < 400_000);
        let zip = Zip::read(&bytes, super::super::MOST_TEXT).unwrap();
        let budget = Budget::default();
        let got = text_bounded(Kind::Xlsx, &zip, &budget).unwrap();
        assert_eq!(got.text, "s\n".repeat(10_000));
        assert!(budget.work.get() < 1_000_000, "{}", budget.work.get());
        let bytes = super::super::tests::archive(&[
            ("xl/workbook.xml", b"<workbook><sheet name=\"first\" r:id=\"one\"/><sheet name=\"second\" r:id=\"two\"/></workbook>"),
            ("xl/_rels/workbook.xml.rels", b"<Relationships><Relationship Id=\"one\" Target=\"worksheets/one.xml\"/><Relationship Id=\"two\" Target=\"worksheets/two.xml\"/></Relationships>"),
            ("xl/worksheets/one.xml", b"<worksheet><c r=\"A1\"><v>7</v></c></worksheet>"),
            ("xl/worksheets/two.xml", b"<worksheet><c r=\"B2\"><v>9</v></c></worksheet>"),
        ], false);
        let got = text(
            Kind::Xlsx,
            &Zip::read(&bytes, super::super::MOST_TEXT).unwrap(),
        )
        .unwrap();
        assert!(got.text.contains("first\nA1: 7"));
        assert!(got.text.contains("second\nB2: 9"));
    }
    #[test]
    fn large_text_free_repeated_worksheet_is_bounded_by_built_values() {
        let bytes = workbook(10_000, 300_000);
        assert!(bytes.len() < 7_000_000);
        let zip = Zip::read(&bytes, super::super::MOST_TEXT).unwrap();
        let budget = Budget::default();
        match text_bounded(Kind::Xlsx, &zip, &budget) {
            Ok(got) => assert_eq!(got.text, "s\n".repeat(10_000)),
            Err(why) => assert!(why.contains("cumulative built byte"), "{why}"),
        }
        assert!(budget.work.get() < 1_000_000, "{}", budget.work.get());
        assert!(budget.built.get() <= super::super::MOST_TEXT);
    }
    #[test]
    fn repeated_slide_parts_are_parsed_once_and_distinct_parts_still_read() {
        let presentation = format!(
            "<presentation>{}<sldId r:id=\"two\"/></presentation>",
            "<sldId r:id=\"one\"/>".repeat(10_000)
        );
        let slide = format!("<slide>{}<p><t>alpha</t></p></slide>", "<x/>".repeat(1_000));
        let bytes = super::super::tests::archive(&[
            ("ppt/presentation.xml", presentation.as_bytes()),
            ("ppt/_rels/presentation.xml.rels", b"<Relationships><Relationship Id=\"one\" Target=\"slides/one.xml\"/><Relationship Id=\"two\" Target=\"slides/two.xml\"/></Relationships>"),
            ("ppt/slides/one.xml", slide.as_bytes()),
            ("ppt/slides/two.xml", b"<slide><p><t>beta</t></p></slide>"),
        ], false);
        let budget = Budget::default();
        let got = text_bounded(
            Kind::Pptx,
            &Zip::read(&bytes, super::super::MOST_TEXT).unwrap(),
            &budget,
        )
        .unwrap();
        assert_eq!(got.text.matches("alpha").count(), 10_000);
        assert!(got.text.ends_with("beta\n\n"));
        assert!(budget.work.get() < 1_000_000);
    }
}
