use quick_xml::{Reader, events::Event};
use std::collections::BTreeMap;

pub(super) const MOST_DEPTH: usize = 64;
pub(super) const MOST_PART_HELD: usize = super::MOST_TEXT;
#[derive(Debug)]
pub(super) enum Token {
    Start(String, BTreeMap<String, String>),
    End(String),
    Text(String),
}
pub(super) fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

pub(super) fn tokens(bytes: &[u8]) -> Result<Vec<Token>, String> {
    tokens_bounded(bytes, &super::Budget::default())
}
pub(super) fn tokens_bounded(bytes: &[u8], budget: &super::Budget) -> Result<Vec<Token>, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "Document XML must be UTF-8")?;
    let mut reader = Reader::from_str(text);
    let mut out = Vec::new();
    let mut stack = Vec::new();
    let mut held = 0usize;
    let mut hold = |bytes: usize| -> Result<(), String> {
        held = held.saturating_add(bytes);
        if held > MOST_PART_HELD {
            return Err(format!("Read stops at {MOST_PART_HELD} bytes of parsed XML held for one document part (the part parsing limit), and this part needs more. Nothing was returned."));
        }
        Ok(())
    };
    loop {
        if out.len() > 1_000_000 {
            return Err("Document XML token count exceeds the extraction limit".into());
        }
        budget.work(1)?;
        let before = out.len();
        let event = reader
            .read_event()
            .map_err(|e| format!("Invalid document XML: {e}"))?;
        match event {
            Event::Start(ref e) | Event::Empty(ref e) => {
                if stack.len() >= MOST_DEPTH {
                    return Err("Document XML depth exceeds the extraction limit".into());
                }
                let name = e.name().as_ref().to_owned();
                let mut attrs = BTreeMap::new();
                for a in e.attributes() {
                    budget.work(1)?;
                    let a = a.map_err(|e| format!("Invalid XML attribute: {e}"))?;
                    let key = a.key.as_ref().to_owned();
                    let value = a
                        .normalized_value_with(
                            quick_xml::XmlVersion::Implicit1_0,
                            1,
                            quick_xml::escape::resolve_xml_entity,
                        )
                        .map_err(|e| format!("Invalid XML entity: {e}"))?
                        .into_owned();
                    hold(key.len().saturating_add(value.len()).saturating_add(64))?;
                    attrs.insert(key, value);
                }
                out.push(Token::Start(name.clone(), attrs));
                if matches!(event, Event::Empty(_)) {
                    out.push(Token::End(name));
                } else {
                    stack.push(name);
                }
            }
            Event::End(e) => {
                let name = e.name().as_ref().to_owned();
                if stack.pop().as_deref() != Some(&name) {
                    return Err("Unbalanced document XML".into());
                }
                out.push(Token::End(name));
            }
            Event::Text(e) => out.push(Token::Text(e.xml10_content().into_owned())),
            Event::GeneralRef(e) => {
                let value = e.as_ref();
                let escaped = format!("&{value};");
                out.push(Token::Text(
                    quick_xml::escape::unescape_with(
                        &escaped,
                        quick_xml::escape::resolve_xml_entity,
                    )
                    .map_err(|e| format!("Invalid XML entity: {e}"))?
                    .into_owned(),
                ));
            }
            Event::CData(e) => out.push(Token::Text(e.as_ref().to_owned())),
            Event::DocType(_) => return Err("Document XML DOCTYPE is not allowed".into()),
            Event::Eof => break,
            _ => {}
        }
        for token in &out[before..] {
            let bytes = match token {
                Token::Start(name, _) | Token::End(name) | Token::Text(name) => name.len(),
            };
            hold(std::mem::size_of::<Token>().saturating_add(bytes))?;
        }
    }
    if !stack.is_empty() {
        return Err("Unclosed document XML element".into());
    }
    Ok(out)
}
