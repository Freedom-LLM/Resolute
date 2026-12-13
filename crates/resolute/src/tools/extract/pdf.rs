use super::{Budget, Extracted};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::rc::Rc;

const MOST_OBJECTS: usize = 20000;
const MOST_DEPTH: usize = 64;
const MOST_STREAM: usize = 16 * 1024 * 1024;
#[derive(Clone, Debug)]
enum Value {
    Number(f64),
    Name(String),
    Bytes(Vec<u8>),
    Array(Vec<Value>),
    Dict(BTreeMap<String, Value>),
    Ref(u32, u16),
    Word(String),
}
impl Value {
    fn name(&self) -> Option<&str> {
        if let Self::Name(n) = self {
            Some(n)
        } else {
            None
        }
    }
    fn integer(&self) -> Option<usize> {
        if let Self::Number(n) = self
            && *n >= 0.0
            && n.fract() == 0.0
            && *n <= usize::MAX as f64
        {
            Some(*n as usize)
        } else {
            None
        }
    }
    fn dict(&self) -> Option<&BTreeMap<String, Value>> {
        if let Self::Dict(d) = self {
            Some(d)
        } else {
            None
        }
    }
}
struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
    tokens: usize,
    budget: Option<&'a Budget>,
}
fn white(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}
fn delimiter(b: u8) -> bool {
    white(b) || b"()<>[]{}/%".contains(&b)
}
fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|n| n as u8)
}
impl<'a> Parser<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            at: 0,
            tokens: 0,
            budget: None,
        }
    }
    fn bounded(bytes: &'a [u8], budget: &'a Budget) -> Self {
        Self {
            budget: Some(budget),
            ..Self::new(bytes)
        }
    }
    fn space(&mut self) {
        loop {
            while self.bytes.get(self.at).is_some_and(|b| white(*b)) {
                self.at += 1;
            }
            if self.bytes.get(self.at) != Some(&b'%') {
                break;
            }
            while self
                .bytes
                .get(self.at)
                .is_some_and(|b| !b"\r\n".contains(b))
            {
                self.at += 1;
            }
        }
    }
    fn word(&mut self) -> Result<String, String> {
        self.space();
        let start = self.at;
        while self.bytes.get(self.at).is_some_and(|b| !delimiter(*b)) {
            self.at += 1;
        }
        if start == self.at {
            return Err("Unexpected PDF delimiter".into());
        }
        Ok(String::from_utf8_lossy(&self.bytes[start..self.at]).into_owned())
    }
    fn value(&mut self, depth: usize) -> Result<Value, String> {
        if let Some(budget) = self.budget {
            budget.work(1)?;
            budget.built(std::mem::size_of::<Value>())?;
        }
        let value = self.value_inner(depth)?;
        if let Some(budget) = self.budget {
            let bytes = match &value {
                Value::Name(s) | Value::Word(s) => s.len(),
                Value::Bytes(b) => b.len(),
                _ => 0,
            };
            budget.built(bytes)?;
        }
        Ok(value)
    }
    fn value_inner(&mut self, depth: usize) -> Result<Value, String> {
        self.tokens += 1;
        if depth > MOST_DEPTH || self.tokens > 1_000_000 {
            return Err("PDF nesting or token count exceeds the extraction limit".into());
        }
        self.space();
        let b = *self.bytes.get(self.at).ok_or("Truncated PDF value")?;
        self.at += 1;
        match b {
            b'/' => {
                let mut name = Vec::new();
                while let Some(&c) = self.bytes.get(self.at) {
                    if delimiter(c) {
                        break;
                    }
                    self.at += 1;
                    if c == b'#' {
                        let a = *self.bytes.get(self.at).ok_or("Truncated PDF name escape")?;
                        let b = *self
                            .bytes
                            .get(self.at + 1)
                            .ok_or("Truncated PDF name escape")?;
                        name.push(
                            hex(a).ok_or("Invalid PDF name escape")? * 16
                                + hex(b).ok_or("Invalid PDF name escape")?,
                        );
                        self.at += 2;
                    } else {
                        name.push(c);
                    }
                }
                Ok(Value::Name(
                    String::from_utf8(name).map_err(|_| "PDF name is not UTF-8")?,
                ))
            }
            b'(' => {
                let mut out = Vec::new();
                let mut nesting = 1usize;
                while let Some(&c) = self.bytes.get(self.at) {
                    self.at += 1;
                    match c {
                        b'(' => {
                            nesting += 1;
                            if nesting > MOST_DEPTH {
                                return Err("PDF string depth exceeds the extraction limit".into());
                            }
                            out.push(c);
                        }
                        b')' => {
                            nesting -= 1;
                            if nesting == 0 {
                                return Ok(Value::Bytes(out));
                            }
                            out.push(c);
                        }
                        b'\\' => {
                            let c = *self
                                .bytes
                                .get(self.at)
                                .ok_or("Truncated PDF string escape")?;
                            self.at += 1;
                            match c {
                                b'n' => out.push(b'\n'),
                                b'r' => out.push(b'\r'),
                                b't' => out.push(b'\t'),
                                b'b' => out.push(8),
                                b'f' => out.push(12),
                                b'\r' => {
                                    if self.bytes.get(self.at) == Some(&b'\n') {
                                        self.at += 1;
                                    }
                                }
                                b'\n' => {}
                                b'0'..=b'7' => {
                                    let mut n = (c - b'0') as u16;
                                    for _ in 0..2 {
                                        if let Some(&next @ b'0'..=b'7') = self.bytes.get(self.at) {
                                            n = n * 8 + (next - b'0') as u16;
                                            self.at += 1;
                                        } else {
                                            break;
                                        }
                                    }
                                    out.push(n as u8);
                                }
                                _ => out.push(c),
                            }
                        }
                        _ => out.push(c),
                    }
                }
                Err("Unclosed PDF string".into())
            }
            b'<' if self.bytes.get(self.at) == Some(&b'<') => {
                self.at += 1;
                let mut d = BTreeMap::new();
                loop {
                    self.space();
                    if self.bytes.get(self.at..self.at + 2) == Some(b">>") {
                        self.at += 2;
                        return Ok(Value::Dict(d));
                    }
                    let key = match self.value(depth + 1)? {
                        Value::Name(n) => n,
                        _ => return Err("PDF dictionary key is not a name".into()),
                    };
                    let v = self.value(depth + 1)?;
                    if d.insert(key, v).is_some() {
                        return Err("Duplicate PDF dictionary key".into());
                    }
                }
            }
            b'<' => {
                let mut out = Vec::new();
                let mut high = None;
                loop {
                    let c = *self.bytes.get(self.at).ok_or("Unclosed PDF hex string")?;
                    self.at += 1;
                    if c == b'>' {
                        if let Some(n) = high {
                            out.push(n * 16);
                        }
                        return Ok(Value::Bytes(out));
                    }
                    if white(c) {
                        continue;
                    }
                    let n = hex(c).ok_or("Invalid PDF hex string")?;
                    if let Some(h) = high.take() {
                        out.push(h * 16 + n);
                    } else {
                        high = Some(n);
                    }
                }
            }
            b'[' => {
                let mut a = Vec::new();
                loop {
                    self.space();
                    if self.bytes.get(self.at) == Some(&b']') {
                        self.at += 1;
                        return Ok(Value::Array(a));
                    }
                    a.push(self.value(depth + 1)?);
                }
            }
            _ => {
                self.at -= 1;
                let word = self.word()?;
                if let Ok(n) = word.parse::<f64>() {
                    if !n.is_finite() {
                        return Err("Non-finite PDF number".into());
                    }
                    let saved = self.at;
                    if let Ok(id) = word.parse::<u32>() {
                        let gen_start = self.at;
                        if let Ok(generation) = self
                            .word()
                            .and_then(|w| w.parse::<u16>().map_err(|_| "not generation".into()))
                            && self.word().as_deref() == Ok("R")
                        {
                            return Ok(Value::Ref(id, generation));
                        }
                        self.at = gen_start;
                    }
                    self.at = saved;
                    Ok(Value::Number(n))
                } else {
                    Ok(Value::Word(word))
                }
            }
        }
    }
}
struct Object {
    value: Value,
    stream: Option<Vec<u8>>,
}
struct Document {
    objects: BTreeMap<(u32, u16), Object>,
    root: Option<Value>,
    inflated: usize,
}
impl Document {
    fn resolve<'a>(&'a self, v: &'a Value) -> Result<&'a Value, String> {
        let mut v = v;
        for _ in 0..MOST_DEPTH {
            match v {
                Value::Ref(id, generation) => {
                    v = &self
                        .objects
                        .get(&(*id, *generation))
                        .ok_or("PDF reference is missing")?
                        .value
                }
                _ => return Ok(v),
            }
        }
        Err("PDF reference cycle or depth limit".into())
    }
    fn stream(&self, v: &Value) -> Result<&[u8], String> {
        if let Value::Ref(id, generation) = v {
            self.objects
                .get(&(*id, *generation))
                .and_then(|o| o.stream.as_deref())
                .ok_or_else(|| "PDF stream reference is missing".into())
        } else {
            Err("PDF content is not an indirect stream".into())
        }
    }
    fn decode(&mut self, d: &BTreeMap<String, Value>, raw: &[u8]) -> Result<Vec<u8>, String> {
        if let Some(p) = d.get("DecodeParms")
            && !matches!(p, Value::Word(w) if w == "null")
        {
            return Err("PDF stream DecodeParms is not supported".into());
        }
        let filter = match d.get("Filter") {
            None => None,
            Some(Value::Name(n)) => Some(n.as_str()),
            Some(Value::Array(a)) if a.len() == 1 => {
                Some(a[0].name().ok_or("PDF stream filter is not a name")?)
            }
            _ => return Err("PDF stream filter chain is not supported".into()),
        };
        let out = match filter {
            None => raw.to_vec(),
            Some("FlateDecode" | "Fl") => {
                let mut out = Vec::new();
                let mut decoder = flate2::read::ZlibDecoder::new(raw);
                crate::storage::archive::Within::new(&mut decoder, MOST_STREAM as u64)
                    .read_to_end(&mut out)
                    .map_err(|e| format!("Invalid PDF FlateDecode stream: {e}"))?;
                let consumed = decoder.total_in() as usize;
                if !raw
                    .get(consumed..)
                    .is_some_and(|tail| tail.iter().all(|b| white(*b)))
                {
                    return Err("PDF FlateDecode stream has trailing non-whitespace bytes".into());
                }
                if out.len() > raw.len().saturating_mul(super::zip::MOST_RATIO) {
                    return Err("PDF compression ratio exceeds the extraction limit".into());
                }
                out
            }
            _ => {
                return Err(
                    "PDF stream filter is not supported; only FlateDecode text streams are read"
                        .into(),
                );
            }
        };
        self.inflated = self.inflated.saturating_add(out.len());
        if out.len() > MOST_STREAM || self.inflated > super::MOST_TEXT {
            return Err("PDF inflated bytes exceed the extraction limit".into());
        }
        Ok(out)
    }
    fn parse(bytes: &[u8], budget: &Budget) -> Result<Self, String> {
        let mut doc = Self {
            objects: BTreeMap::new(),
            root: None,
            inflated: 0,
        };
        let mut p = Parser::bounded(bytes, budget);
        while p.at < bytes.len() {
            p.space();
            if p.at == bytes.len() {
                break;
            }
            let saved = p.at;
            if p.bytes.get(p.at..p.at + 2) == Some(b"<<") {
                let v = p.value(0)?;
                if let Some(d) = v.dict() {
                    if d.contains_key("Encrypt") {
                        return Err(
                            "This PDF is encrypted; the operator must supply an unencrypted copy"
                                .into(),
                        );
                    }
                    if let Some(root) = d.get("Root") {
                        doc.root = Some(root.clone());
                    }
                }
                continue;
            }
            let first = match p.word() {
                Ok(w) => w,
                Err(_) => {
                    p.at = saved + 1;
                    continue;
                }
            };
            let Ok(id) = first.parse::<u32>() else {
                continue;
            };
            let generation = p.word().ok().and_then(|w| w.parse::<u16>().ok());
            if generation.is_none() || p.word().as_deref() != Ok("obj") {
                p.at = saved + first.len();
                continue;
            }
            let generation = generation.unwrap();
            let value = p.value(0)?;
            p.space();
            let mut stream = None;
            if bytes.get(p.at..p.at + 6) == Some(b"stream") {
                p.at += 6;
                if bytes.get(p.at) == Some(&b'\r') {
                    p.at += 1;
                }
                if bytes.get(p.at) == Some(&b'\n') {
                    p.at += 1;
                } else {
                    return Err("PDF stream must begin on a new line".into());
                }
                let d = value.dict().ok_or("PDF stream has no dictionary")?;
                let start = p.at;
                let direct_len = d
                    .get("Length")
                    .and_then(|v| doc.resolve(v).ok())
                    .and_then(Value::integer);
                let stop = if let Some(n) = direct_len {
                    start.checked_add(n).ok_or("PDF stream length overflow")?
                } else {
                    bytes[start..]
                        .windows(9)
                        .position(|w| w == b"endstream")
                        .map(|n| start + n)
                        .ok_or("PDF stream end is missing")?
                };
                let raw = bytes
                    .get(start..stop)
                    .ok_or("PDF stream length exceeds input")?;
                p.at = stop;
                p.space();
                if bytes.get(p.at..p.at + 9) != Some(b"endstream") {
                    return Err("PDF stream length disagrees with its end".into());
                }
                p.at += 9;
                let subtype = d.get("Subtype").and_then(Value::name);
                let kind = d.get("Type").and_then(Value::name);
                if d.contains_key("Encrypt") {
                    return Err(
                        "This PDF is encrypted; the operator must supply an unencrypted copy"
                            .into(),
                    );
                }
                if let Some(root) = d.get("Root") {
                    doc.root = Some(root.clone());
                }
                if subtype != Some("Image") && kind != Some("XRef") {
                    stream = Some(raw.to_vec());
                }
            }
            if p.word().as_deref() != Ok("endobj") {
                return Err("PDF object end is missing".into());
            }
            doc.objects
                .insert((id, generation), Object { value, stream });
            if doc.objects.len() > MOST_OBJECTS {
                return Err("PDF object count exceeds the extraction limit".into());
            }
        }
        let keys: Vec<_> = doc.objects.keys().copied().collect();
        for key in keys {
            let mut object = doc.objects.remove(&key).ok_or("PDF object disappeared")?;
            if let Some(raw) = object.stream.take() {
                object.stream = Some(doc.decode(
                    object.value.dict().ok_or("PDF stream has no dictionary")?,
                    &raw,
                )?);
            }
            doc.objects.insert(key, object);
        }
        let compressed: Vec<_> = doc
            .objects
            .values()
            .filter(|o| {
                o.value
                    .dict()
                    .and_then(|d| d.get("Type"))
                    .and_then(Value::name)
                    == Some("ObjStm")
            })
            .map(|o| (o.value.clone(), o.stream.clone()))
            .collect();
        for (value, stream) in compressed {
            let d = value.dict().unwrap();
            let count = d
                .get("N")
                .and_then(Value::integer)
                .ok_or("PDF object stream has no count")?;
            let first = d
                .get("First")
                .and_then(Value::integer)
                .ok_or("PDF object stream has no header length")?;
            if count > MOST_OBJECTS.saturating_sub(doc.objects.len()) {
                return Err("PDF object count exceeds the extraction limit".into());
            }
            let stream = stream.ok_or("PDF object stream is missing")?;
            let mut header = Parser::bounded(
                stream
                    .get(..first)
                    .ok_or("PDF object stream header exceeds its length")?,
                budget,
            );
            let mut offsets = Vec::new();
            for _ in 0..count {
                let id = header
                    .word()?
                    .parse::<u32>()
                    .map_err(|_| "Invalid compressed PDF object number")?;
                let offset = header
                    .word()?
                    .parse::<usize>()
                    .map_err(|_| "Invalid compressed PDF object offset")?;
                offsets.push((id, offset));
            }
            for (i, &(id, offset)) in offsets.iter().enumerate() {
                let start = first
                    .checked_add(offset)
                    .ok_or("PDF object stream offset overflow")?;
                let stop = if let Some((_, next)) = offsets.get(i + 1) {
                    first
                        .checked_add(*next)
                        .ok_or("PDF object stream offset overflow")?
                } else {
                    stream.len()
                };
                let mut parser = Parser::bounded(
                    stream
                        .get(start..stop)
                        .ok_or("PDF compressed object range is invalid")?,
                    budget,
                );
                let value = parser.value(0)?;
                if doc
                    .objects
                    .insert(
                        (id, 0),
                        Object {
                            value,
                            stream: None,
                        },
                    )
                    .is_some()
                {
                    return Err("PDF object stream duplicates an object".into());
                }
            }
        }
        Ok(doc)
    }
    fn pages<'a>(
        &'a self,
        v: &'a Value,
        inherited: Option<&'a Value>,
        seen: &mut BTreeSet<(u32, u16)>,
        out: &mut Vec<(&'a Value, Option<&'a Value>)>,
        depth: usize,
    ) -> Result<(), String> {
        if depth > MOST_DEPTH || out.len() > MOST_OBJECTS {
            return Err("PDF page tree exceeds the extraction limit".into());
        }
        if let Value::Ref(id, generation) = v
            && !seen.insert((*id, *generation))
        {
            return Err("PDF page tree contains a cycle or duplicate page".into());
        }
        let d = self
            .resolve(v)?
            .dict()
            .ok_or("PDF page tree node is not a dictionary")?;
        let resources = d.get("Resources").or(inherited);
        match d.get("Type").and_then(Value::name) {
            Some("Page") => out.push((v, resources)),
            Some("Pages") => {
                let Value::Array(kids) =
                    self.resolve(d.get("Kids").ok_or("PDF page tree has no children")?)?
                else {
                    return Err("PDF page children are not an array".into());
                };
                for kid in kids {
                    self.pages(kid, resources, seen, out, depth + 1)?;
                }
            }
            _ => return Err("PDF page tree node has an unsupported type".into()),
        }
        Ok(())
    }
}

type UnicodeMap = BTreeMap<Vec<u8>, String>;
fn unicode(bytes: &[u8]) -> Result<String, String> {
    if !bytes.len().is_multiple_of(2) {
        return Err("PDF ToUnicode target has an odd byte length".into());
    }
    String::from_utf16(
        &bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
            .collect::<Vec<_>>(),
    )
    .map_err(|_| "PDF ToUnicode target is not valid UTF-16".into())
}
#[cfg(test)]
fn cmap(bytes: &[u8]) -> Result<UnicodeMap, String> {
    cmap_bounded(bytes, &Budget::default())
}
fn cmap_bounded(bytes: &[u8], budget: &Budget) -> Result<UnicodeMap, String> {
    let mut p = Parser::bounded(bytes, budget);
    let mut values = Vec::new();
    while {
        p.space();
        p.at < bytes.len()
    } {
        values.push(p.value(0)?);
    }
    let mut map = BTreeMap::new();
    let mut mapped_bytes = 0usize;
    let mut at = 0;
    while at < values.len() {
        let Value::Word(ref word) = values[at] else {
            at += 1;
            continue;
        };
        if !matches!(word.as_str(), "beginbfchar" | "beginbfrange") {
            at += 1;
            continue;
        }
        let range = word == "beginbfrange";
        let count = at
            .checked_sub(1)
            .and_then(|i| values[i].integer())
            .ok_or("PDF CMap has no mapping count")?;
        if count > 65536 {
            return Err("PDF CMap mapping count exceeds the extraction limit".into());
        }
        at += 1;
        for _ in 0..count {
            let Value::Bytes(start) = values.get(at).ok_or("Truncated PDF CMap")? else {
                return Err("Invalid PDF CMap source".into());
            };
            at += 1;
            if start.is_empty() || start.len() > 4 {
                return Err("Unsupported PDF CMap source width".into());
            }
            if !range {
                let Value::Bytes(dest) = values.get(at).ok_or("Truncated PDF CMap")? else {
                    return Err("Invalid PDF CMap destination".into());
                };
                at += 1;
                budget.work(dest.len().saturating_add(1))?;
                let decoded = unicode(dest)?;
                mapped_bytes = mapped_bytes
                    .saturating_add(decoded.len())
                    .saturating_add(start.len());
                if mapped_bytes > super::MOST_TEXT {
                    return Err("PDF CMap text exceeds the byte limit".into());
                }
                budget.mapping(start.len().saturating_add(decoded.len()))?;
                map.insert(start.clone(), decoded);
            } else {
                let Value::Bytes(end) = values.get(at).ok_or("Truncated PDF CMap")? else {
                    return Err("Invalid PDF CMap range end".into());
                };
                at += 1;
                let number = |b: &[u8]| b.iter().fold(0u32, |n, b| (n << 8) | *b as u32);
                let a = number(start);
                let z = number(end);
                if start.len() != end.len() || z < a || z - a > 65535 {
                    return Err("PDF CMap range exceeds the extraction limit".into());
                }
                let dest = values.get(at).ok_or("Truncated PDF CMap")?;
                at += 1;
                for n in 0..=z - a {
                    let source_offset = 4 - start.len();
                    let source = (a + n).to_be_bytes()[source_offset..].to_vec();
                    budget.work(1)?;
                    let text = match dest {
                        Value::Array(items) => {
                            let Some(Value::Bytes(b)) = items.get(n as usize) else {
                                return Err("Invalid PDF CMap destination array".into());
                            };
                            budget.work(b.len())?;
                            unicode(b)?
                        }
                        Value::Bytes(b) => {
                            budget.work(b.len())?;
                            let mut b = b.clone();
                            let mut carry = n;
                            for part in b.iter_mut().rev() {
                                let added = *part as u32 + (carry & 255);
                                *part = added as u8;
                                carry = (carry >> 8) + (added >> 8);
                            }
                            if carry != 0 {
                                return Err("PDF CMap destination overflow".into());
                            }
                            unicode(&b)?
                        }
                        _ => return Err("Invalid PDF CMap range destination".into()),
                    };
                    mapped_bytes = mapped_bytes
                        .saturating_add(source.len())
                        .saturating_add(text.len());
                    if mapped_bytes > super::MOST_TEXT {
                        return Err("PDF CMap text exceeds the byte limit".into());
                    }
                    budget.mapping(source.len().saturating_add(text.len()))?;
                    map.insert(source, text);
                }
            }
            if map.len() > 65536 {
                return Err("PDF CMap exceeds the extraction limit".into());
            }
        }
    }
    Ok(map)
}
fn decoded(bytes: &[u8], mapping: Option<&UnicodeMap>) -> Result<String, String> {
    if let Some(map) = mapping {
        let mut at = 0;
        let mut out = String::new();
        while at < bytes.len() {
            let found = (1..=4.min(bytes.len() - at))
                .rev()
                .find_map(|n| map.get(&bytes[at..at + n]).map(|s| (n, s)));
            let Some((n, text)) = found else {
                return Err("PDF font ToUnicode map does not cover a text character".into());
            };
            if text.len() > super::MOST_TEXT.saturating_sub(out.len()) {
                return Err("PDF decoded text exceeds the byte limit".into());
            }
            out.push_str(text);
            at += n;
        }
        return Ok(out);
    }
    if bytes.starts_with(&[254, 255]) {
        return unicode(&bytes[2..]);
    }
    let cp1252 = [
        '\u{20ac}', '\u{fffd}', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}', '\u{2021}', '\u{2c6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{fffd}', '\u{17d}',
        '\u{fffd}', '\u{fffd}', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}', '\u{2014}', '\u{2dc}', '\u{2122}', '\u{161}', '\u{203a}', '\u{153}',
        '\u{fffd}', '\u{17e}', '\u{178}',
    ];
    Ok(bytes
        .iter()
        .map(|&b| {
            if (128..160).contains(&b) {
                cp1252[(b - 128) as usize]
            } else {
                b as char
            }
        })
        .collect())
}
fn append(out: &mut String, text: &str) -> Result<(), String> {
    if text.len() > super::MOST_TEXT.saturating_sub(out.len()) {
        return Err("PDF extracted text exceeds the byte limit".into());
    }
    out.push_str(text);
    Ok(())
}
fn content(
    bytes: &[u8],
    fonts: &BTreeMap<String, Rc<UnicodeMap>>,
    out: &mut String,
    budget: &Budget,
) -> Result<(), String> {
    let mut p = Parser::bounded(bytes, budget);
    let mut args = Vec::new();
    let mut font = String::new();
    let mut in_text = false;
    while {
        p.space();
        p.at < bytes.len()
    } {
        let before = out.len();
        match p.value(0)? {
            Value::Word(op) => {
                match op.as_str() {
                    "BT" => in_text = true,
                    "ET" => {
                        in_text = false;
                        if !out.ends_with('\n') {
                            out.push('\n');
                        }
                    }
                    "Tf" => {
                        if let Some(Value::Name(n)) = args.first() {
                            font = n.clone();
                        }
                    }
                    "Td" | "TD" | "T*" if in_text => {
                        if !out.ends_with('\n') {
                            out.push('\n');
                        }
                    }
                    "Tj" | "'" | "\"" if in_text => {
                        if op != "Tj" && !out.ends_with('\n') {
                            out.push('\n');
                        }
                        if let Some(Value::Bytes(b)) = args.last() {
                            append(out, &decoded(b, fonts.get(&font).map(Rc::as_ref))?)?;
                        }
                    }
                    "TJ" if in_text => {
                        if let Some(Value::Array(items)) = args.last() {
                            for item in items {
                                match item {
                                    Value::Bytes(b) => {
                                        append(out, &decoded(b, fonts.get(&font).map(Rc::as_ref))?)?
                                    }
                                    Value::Number(n)
                                        if *n < -120.0 && !out.ends_with([' ', '\n']) =>
                                    {
                                        out.push(' ')
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    "BI" => {
                        return Err("PDF inline images in content streams are not supported".into());
                    }
                    _ => {}
                }
                args.clear();
            }
            value => {
                args.push(value);
                if args.len() > 4096 {
                    return Err("PDF operator operand count exceeds the extraction limit".into());
                }
            }
        }
        budget.built(out.len().saturating_sub(before))?;
        if out.len() > super::MOST_TEXT {
            return Err("PDF extracted text exceeds the byte limit".into());
        }
    }
    Ok(())
}
pub(super) fn text(bytes: &[u8]) -> Result<Extracted, String> {
    text_bounded(bytes, &Budget::default())
}
pub(super) fn text_bounded(bytes: &[u8], budget: &Budget) -> Result<Extracted, String> {
    let doc = match Document::parse(bytes, budget) {
        Ok(doc) => doc,
        Err(why) if why.contains("This PDF is encrypted;") => {
            return Ok(Extracted {
                text: String::new(),
                from: "pdf",
                note: why,
            });
        }
        Err(why) => return Err(why),
    };
    let root = doc
        .root
        .as_ref()
        .and_then(|v| doc.resolve(v).ok())
        .or_else(|| {
            doc.objects.values().map(|o| &o.value).find(|v| {
                v.dict().and_then(|d| d.get("Type")).and_then(Value::name) == Some("Catalog")
            })
        })
        .ok_or("PDF catalog is missing")?;
    let pages = root
        .dict()
        .and_then(|d| d.get("Pages"))
        .ok_or("PDF catalog has no pages")?;
    let mut ordered = Vec::new();
    doc.pages(pages, None, &mut BTreeSet::new(), &mut ordered, 0)?;
    let mut out = String::new();
    let mut processed = 0usize;
    let mut maps = BTreeMap::new();
    for (page, resources) in ordered {
        let mut fonts = BTreeMap::new();
        if let Some(resources) = resources
            && let Some(font_values) = doc.resolve(resources)?.dict().and_then(|d| d.get("Font"))
        {
            let font_values = doc
                .resolve(font_values)?
                .dict()
                .ok_or("PDF font resources are not a dictionary")?;
            for (name, font) in font_values {
                if let Some(to_unicode) = doc.resolve(font)?.dict().and_then(|d| d.get("ToUnicode"))
                {
                    budget.work(1)?;
                    let Value::Ref(id, generation) = to_unicode else {
                        return Err("PDF ToUnicode is not an indirect stream".into());
                    };
                    let key = (*id, *generation);
                    if let std::collections::btree_map::Entry::Vacant(vacant) = maps.entry(key) {
                        let stream = doc.stream(to_unicode)?;
                        vacant.insert(Rc::new(cmap_bounded(stream, budget)?));
                    }
                    budget.built(name.len().saturating_add(64))?;
                    fonts.insert(name.clone(), Rc::clone(&maps[&key]));
                }
            }
        }
        let d = doc.resolve(page)?.dict().unwrap();
        if let Some(contents) = d.get("Contents") {
            match doc.resolve(contents)? {
                Value::Array(parts) => {
                    let mut combined = Vec::new();
                    for part in parts {
                        let stream = doc.stream(part)?;
                        processed = processed.saturating_add(stream.len());
                        if processed > super::MOST_TEXT {
                            return Err("PDF text processing exceeds the byte limit".into());
                        }
                        if combined.len().saturating_add(stream.len()) > super::MOST_TEXT {
                            return Err("PDF page contents exceed the byte limit".into());
                        }
                        combined.extend_from_slice(stream);
                        combined.push(b'\n');
                    }
                    content(&combined, &fonts, &mut out, budget)?;
                }
                _ => {
                    let stream = doc.stream(contents)?;
                    processed = processed.saturating_add(stream.len());
                    if processed > super::MOST_TEXT {
                        return Err("PDF text processing exceeds the byte limit".into());
                    }
                    content(stream, &fonts, &mut out, budget)?;
                }
            }
        }
        if !out.ends_with('\n') {
            budget.built(1)?;
            out.push('\n');
        }
    }
    let note = if out.trim().is_empty() {
        "This PDF is image-only or has no extractable text. Read does not perform OCR; the operator can supply a searchable PDF or text copy.".into()
    } else {
        format!(
            "{} PDF text follows page order; positioned text may lose layout. Fonts without ToUnicode use a basic Latin/Windows encoding.",
            super::NOTE
        )
    };
    Ok(Extracted {
        text: out,
        from: "pdf",
        note,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn document(content: &[u8], compressed: bool, extra: &str) -> Vec<u8> {
        let encoded = if compressed {
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
            z.write_all(content).unwrap();
            z.finish().unwrap()
        } else {
            content.to_vec()
        };
        let mut b = format!("%PDF-1.7\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 /Resources << /Font << /F1 5 0 R >> >> >> endobj\n3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R >> endobj\n4 0 obj << /Length {} {} >> stream\n", encoded.len(), if compressed { "/Filter /FlateDecode" } else { "" }).into_bytes();
        b.extend_from_slice(&encoded);
        b.extend_from_slice(format!("\nendstream\nendobj\n5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica {extra} >> endobj\ntrailer << /Root 1 0 R >>\n%%EOF\n").as_bytes());
        b
    }
    #[test]
    fn pdf_reads_each_text_operator_and_compressed_streams() {
        for compressed in [false, true] {
            let b = document(
                b"BT /F1 12 Tf (alpha) Tj [(be) -200 (ta)] TJ (gamma) ' 1 2 (delta) \" ET",
                compressed,
                "",
            );
            let got = text(&b).unwrap();
            assert!(
                got.text.contains("alphabe ta\ngamma\ndelta"),
                "{}",
                got.text
            );
            assert_eq!(got.from, "pdf");
        }
    }
    #[test]
    fn pdf_unicode_cmaps_cover_char_and_range_encodings() {
        let mapping = cmap(b"3 beginbfchar <0001> <03A9> <0002> <00660069> <0003> <D83DDE00> endbfchar 1 beginbfrange <0010> <0012> <0041> endbfrange 1 beginbfrange <0020> <0021> [<0061> <0062>] endbfrange").unwrap();
        assert_eq!(
            decoded(
                &[0, 1, 0, 2, 0, 3, 0, 16, 0, 17, 0, 18, 0, 32, 0, 33],
                Some(&mapping)
            )
            .unwrap(),
            "Ωfi😀ABCab"
        );
        assert!(decoded(&[0, 99], Some(&mapping)).is_err());
        let mut b = document(b"BT /F1 12 Tf <0001> Tj ET", true, "/ToUnicode 6 0 R");
        let map = b"1 beginbfchar <0001> <03A9> endbfchar";
        b.extend_from_slice(format!("6 0 obj << /Length {} >> stream\n", map.len()).as_bytes());
        b.extend_from_slice(map);
        b.extend_from_slice(b"\nendstream\nendobj\n");
        assert_eq!(text(&b).unwrap().text.trim(), "Ω");
    }
    #[test]
    fn pdf_page_tree_sets_order_and_detects_cycles() {
        let mut b = document(b"BT (last) Tj ET", false, "");
        let s = String::from_utf8(b)
            .unwrap()
            .replace("/Kids [3 0 R]", "/Kids [7 0 R 3 0 R]");
        b = s.into_bytes();
        b.extend_from_slice(b"7 0 obj << /Type /Page /Contents 8 0 R >> endobj\n8 0 obj << /Length 18 >> stream\nBT (alpha) Tj ET\n\n\nendstream\nendobj\n");
        let got = text(&b).unwrap();
        assert!(got.text.contains("alpha") && got.text.contains("last"));
        assert!(
            got.text.find("alpha") < got.text.find("last"),
            "{}",
            got.text
        );
        let cycle = String::from_utf8(document(b"", false, ""))
            .unwrap()
            .replace("/Kids [3 0 R]", "/Kids [2 0 R]");
        assert!(text(cycle.as_bytes()).err().unwrap().contains("cycle"));
    }
    #[test]
    fn pdf_encryption_and_image_only_files_are_explicit() {
        let b = document(b"", false, "");
        assert!(text(&b).unwrap().note.contains("image-only"));
        let encrypted = String::from_utf8(b)
            .unwrap()
            .replace("/Root 1 0 R", "/Root 1 0 R /Encrypt 9 0 R");
        assert!(
            text(encrypted.as_bytes())
                .unwrap()
                .note
                .contains("encrypted")
        );
    }
    #[test]
    fn pdf_bounds_refuse_inflation_depth_and_mapping_bombs() {
        assert!(text(&document(b"BT (alpha) Tj ET", true, "")).is_ok());
        assert!(
            text(&document(&vec![b' '; 100000], true, ""))
                .err()
                .unwrap()
                .contains("ratio")
        );
        let deep = format!(
            "{}0{}",
            "[".repeat(MOST_DEPTH + 2),
            "]".repeat(MOST_DEPTH + 2)
        );
        assert!(Parser::new(deep.as_bytes()).value(0).is_err());
        assert!(cmap(b"1 beginbfrange <00000000> <FFFFFFFF> <0041> endbfrange").is_err());
        assert!(cmap(b"65537 beginbfchar").is_err());
    }
    #[test]
    fn pdf_literal_escapes_and_hex_strings_decode() {
        let got = text(&document(b"BT (a\\(b\\)\\040c) Tj <2064> Tj ET", false, "")).unwrap();
        assert_eq!(got.text.trim(), "a(b) c d");
    }
    #[test]
    fn read_extracts_ascii_pdf_and_refuses_each_text_overwrite() {
        let scratch = crate::storage::scratch::root();
        if crate::enforcement::free_bytes(&scratch)
            < crate::enforcement::SCRATCH_FLOOR + 1024 * 1024
        {
            crate::enforcement::stood_down(
                "PDF Read and overwrite fixtures",
                Some("scratch is below the shared floor plus fixture space"),
                "this document parsing row after the operator frees scratch space",
            );
            return;
        }
        let dir = scratch.join(format!("resolute-pdf-{}", crate::session::live::new_id()));
        std::fs::create_dir(&dir).unwrap();
        let bytes = document(b"BT (alpha) Tj ET", false, "");
        std::fs::write(dir.join("document.bin"), &bytes).unwrap();
        let got =
            super::super::super::run("Read", &serde_json::json!({"path":"document.bin"}), &dir);
        assert!(got.success, "{:?}", got.error);
        assert_eq!(got.result["content"], "alpha");
        assert_eq!(got.result["extracted_from"], "pdf");
        assert_eq!(
            got.result["file_sha256"],
            crate::events::log::sha256_hex(&bytes)
        );
        for (tool, args) in [
            (
                "Write",
                serde_json::json!({"path":"document.bin", "content":"replace"}),
            ),
            (
                "Edit",
                serde_json::json!({"path":"document.bin", "old_string":"alpha", "new_string":"replace"}),
            ),
            (
                "Patch",
                serde_json::json!({"path":"document.bin", "patch":"@@ -1 +1 @@\n-alpha\n+replace\n"}),
            ),
        ] {
            let got = super::super::super::run(tool, &args, &dir);
            assert!(!got.success, "{tool}");
            assert!(got.error.unwrap().contains("Convert"));
            assert_eq!(std::fs::read(dir.join("document.bin")).unwrap(), bytes);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn encryption_is_reported_before_decoding_encrypted_streams() {
        let mut bytes = document(b"BT (alpha) Tj ET", true, "");
        let start = bytes.windows(7).position(|w| w == b"stream\n").unwrap() + 7;
        bytes[start] = 0;
        bytes.extend_from_slice(b"trailer << /Root 1 0 R /Encrypt 9 0 R >>\n");
        assert!(text(&bytes).unwrap().note.contains("encrypted"));
    }
    #[test]
    fn cmap_ranges_and_decoded_text_cannot_amplify_past_the_text_limit() {
        let dest = "0041".repeat(2048);
        let control = format!("1 beginbfrange <0000> <0001> <{dest}> endbfrange");
        assert!(cmap(control.as_bytes()).is_ok());
        let bomb = format!("1 beginbfrange <0000> <FFFF> <{dest}> endbfrange");
        assert!(cmap(bomb.as_bytes()).err().unwrap().contains("limit"));
        let mut map = UnicodeMap::new();
        map.insert(vec![1], "x".repeat(super::super::MOST_TEXT));
        assert!(
            decoded(&[1, 1], Some(&map))
                .err()
                .unwrap()
                .contains("limit")
        );
    }
    fn shared_maps(names: usize, end: &str, destination: &str) -> Vec<u8> {
        let fonts = (0..names)
            .map(|n| format!("/F{n} 5 0 R "))
            .collect::<String>();
        let base = document(b"BT /F0 12 Tf <0000> Tj ET", false, "/ToUnicode 6 0 R");
        let mut bytes = String::from_utf8(base)
            .unwrap()
            .replace("/F1 5 0 R", &fonts)
            .into_bytes();
        let map = format!("1 beginbfrange <0000> <{end}> <{destination}> endbfrange");
        bytes.extend_from_slice(
            format!(
                "6 0 obj << /Length {} >> stream\n{map}\nendstream\nendobj\n",
                map.len()
            )
            .as_bytes(),
        );
        bytes
    }
    #[test]
    fn shared_tounicode_objects_build_one_map_for_many_font_names() {
        let bytes = shared_maps(2_000, "00FF", "0041");
        assert!(bytes.len() < 40_000);
        let budget = Budget::default();
        assert_eq!(text_bounded(&bytes, &budget).unwrap().text.trim(), "A");
        assert_eq!(budget.mappings.get(), 256);
        assert!(budget.built.get() < 2_000_000);
        let mut bytes = document(
            b"BT /F1 12 Tf <0001> Tj /F2 12 Tf <0001> Tj ET",
            false,
            "/ToUnicode 6 0 R",
        );
        bytes = String::from_utf8(bytes)
            .unwrap()
            .replace("/F1 5 0 R", "/F1 5 0 R /F2 7 0 R")
            .into_bytes();
        bytes.extend_from_slice(b"7 0 obj << /Type /Font /ToUnicode 8 0 R >> endobj\n");
        for (id, target) in [(6, "0041"), (8, "03A9")] {
            let map = format!("1 beginbfchar <0001> <{target}> endbfchar");
            bytes.extend_from_slice(
                format!(
                    "{id} 0 obj << /Length {} >> stream\n{map}\nendstream\nendobj\n",
                    map.len()
                )
                .as_bytes(),
            );
        }
        assert_eq!(text(&bytes).unwrap().text.trim(), "AΩ");
    }
    #[test]
    fn small_shared_maps_cannot_expand_past_cumulative_work_or_built_limits() {
        let dest = format!("{}0000", "0041".repeat(1023));
        let bytes = shared_maps(2_000, "7FFF", &dest);
        assert!(bytes.len() < 40_000);
        let budget = Budget::default();
        let why = text_bounded(&bytes, &budget).err().unwrap();
        assert!(why.contains("cumulative"), "{why}");
        assert!(budget.built.get() <= super::super::MOST_TEXT);
        assert!(budget.work.get() <= 4_000_000);
    }
    #[test]
    fn mapping_and_value_budgets_span_distinct_streams() {
        let budget = Budget::default();
        let map = b"1 beginbfrange <0000> <9C3F> <0000> endbfrange";
        assert!(cmap_bounded(map, &budget).is_ok());
        assert!(
            cmap_bounded(map, &budget)
                .err()
                .unwrap()
                .contains("mapped entry")
        );
        let mut bytes = document(b"BT (control) Tj ET", false, "");
        let array = format!("[{}]", "0 ".repeat(600_000));
        for id in 10..14 {
            let header = format!("{} 0 ", id + 100);
            let stream = format!("{header}{array}");
            bytes.extend_from_slice(format!("{id} 0 obj << /Type /ObjStm /N 1 /First {} /Length {} >> stream\n{stream}\nendstream\nendobj\n", header.len(), stream.len()).as_bytes());
        }
        assert!(bytes.len() < 5_000_000);
        assert!(
            text(&bytes)
                .err()
                .unwrap()
                .contains("cumulative built byte")
        );
        assert!(
            text(&document(b"BT (control) Tj ET", false, ""))
                .unwrap()
                .text
                .contains("control")
        );
    }
}
