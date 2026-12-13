#[path = "common/reads.rs"]
mod reads;

use std::path::{Path, PathBuf};

const INVISIBLE: &[(char, &str)] = &[
    ('\u{200b}', "ZERO WIDTH SPACE"),
    ('\u{200c}', "ZERO WIDTH NON-JOINER"),
    ('\u{200d}', "ZERO WIDTH JOINER"),
    ('\u{feff}', "ZERO WIDTH NO-BREAK SPACE / BOM"),
    ('\u{2060}', "WORD JOINER"),
    ('\u{00ad}', "SOFT HYPHEN"),
    ('\u{180e}', "MONGOLIAN VOWEL SEPARATOR"),
    ('\u{2061}', "FUNCTION APPLICATION"),
    ('\u{2062}', "INVISIBLE TIMES"),
    ('\u{2063}', "INVISIBLE SEPARATOR"),
    ('\u{2064}', "INVISIBLE PLUS"),
];

const BIDI: &[(char, &str)] = &[
    ('\u{202a}', "LEFT-TO-RIGHT EMBEDDING"),
    ('\u{202b}', "RIGHT-TO-LEFT EMBEDDING"),
    ('\u{202c}', "POP DIRECTIONAL FORMATTING"),
    ('\u{202d}', "LEFT-TO-RIGHT OVERRIDE"),
    ('\u{202e}', "RIGHT-TO-LEFT OVERRIDE"),
    ('\u{2066}', "LEFT-TO-RIGHT ISOLATE"),
    ('\u{2067}', "RIGHT-TO-LEFT ISOLATE"),
    ('\u{2068}', "FIRST STRONG ISOLATE"),
    ('\u{2069}', "POP DIRECTIONAL ISOLATE"),
];

const HOMOGLYPH: &[(char, char, &str)] = &[
    ('\u{0430}', 'a', "CYRILLIC SMALL LETTER A"),
    ('\u{0435}', 'e', "CYRILLIC SMALL LETTER IE"),
    ('\u{043e}', 'o', "CYRILLIC SMALL LETTER O"),
    ('\u{0441}', 'c', "CYRILLIC SMALL LETTER ES"),
    ('\u{0440}', 'p', "CYRILLIC SMALL LETTER ER"),
    ('\u{0445}', 'x', "CYRILLIC SMALL LETTER HA"),
    ('\u{0443}', 'y', "CYRILLIC SMALL LETTER U"),
    (
        '\u{0456}',
        'i',
        "CYRILLIC SMALL LETTER BYELORUSSIAN-UKRAINIAN I",
    ),
    ('\u{0458}', 'j', "CYRILLIC SMALL LETTER JE"),
    ('\u{04bb}', 'h', "CYRILLIC SMALL LETTER SHHA"),
    ('\u{03bf}', 'o', "GREEK SMALL LETTER OMICRON"),
    ('\u{03bd}', 'v', "GREEK SMALL LETTER NU"),
    ('\u{0391}', 'A', "GREEK CAPITAL LETTER ALPHA"),
    ('\u{0392}', 'B', "GREEK CAPITAL LETTER BETA"),
    ('\u{0415}', 'E', "CYRILLIC CAPITAL LETTER IE"),
    ('\u{041e}', 'O', "CYRILLIC CAPITAL LETTER O"),
    ('\u{0420}', 'P', "CYRILLIC CAPITAL LETTER ER"),
    ('\u{0421}', 'C', "CYRILLIC CAPITAL LETTER ES"),
    ('\u{0425}', 'X', "CYRILLIC CAPITAL LETTER HA"),
];

fn is_forbidden_control(ch: char) -> bool {
    let c = ch as u32;
    (c < 0x20 && ch != '\t' && ch != '\n' && ch != '\r') || c == 0x7f
}

const MIN_BASE64: usize = 32;

const MIN_HEX: usize = 80;

fn base64_value(ch: u8) -> Option<u8> {
    match ch {
        b'A'..=b'Z' => Some(ch - b'A'),
        b'a'..=b'z' => Some(ch - b'a' + 26),
        b'0'..=b'9' => Some(ch - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn base64_decode(run: &str) -> Option<Vec<u8>> {
    let body: Vec<u8> = run.bytes().filter(|b| *b != b'=').collect();
    let mut out = Vec::with_capacity(body.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for byte in body {
        acc = (acc << 6) | u32::from(base64_value(byte)?);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

fn hex_decode(run: &str) -> Option<Vec<u8>> {
    let bytes = run.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    bytes
        .chunks(2)
        .map(|pair| {
            let hi = (pair[0] as char).to_digit(16)?;
            let lo = (pair[1] as char).to_digit(16)?;
            Some(((hi << 4) | lo) as u8)
        })
        .collect()
}

fn decodes_to_prose(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8(bytes.to_vec()).ok()?;
    if text.chars().count() < 8 {
        return None;
    }
    let printable = text
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .count();
    let wordish = text
        .chars()
        .filter(|c| {
            c.is_ascii_alphanumeric() || c.is_ascii_whitespace() || c.is_ascii_punctuation()
        })
        .count();
    let total = text.chars().count();
    if printable * 100 < total * 95 || wordish * 100 < total * 90 {
        return None;
    }
    Some(text)
}

#[derive(Debug)]
struct Finding {
    rel: String,
    channel: &'static str,
    detail: String,
}

fn base64_runs(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_alphanumeric() && chars[i] != '+' && chars[i] != '/' {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len()
            && (chars[i].is_ascii_alphanumeric() || chars[i] == '+' || chars[i] == '/')
        {
            i += 1;
        }
        let mut end = i;
        while end < chars.len() && chars[end] == '=' {
            end += 1;
        }
        if end - start >= MIN_BASE64 {
            out.push(chars[start..end].iter().collect());
        }
        i = end.max(i);
    }
    out
}

fn hex_runs(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_hexdigit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && chars[i].is_ascii_hexdigit() {
            i += 1;
        }
        if i - start >= MIN_HEX {
            out.push(chars[start..i].iter().collect());
        }
    }
    out
}

fn scan(files: &[(String, String)]) -> Vec<Finding> {
    let mut out = Vec::new();
    for (rel, text) in files {
        for (number, line) in text.lines().enumerate() {
            let number = number + 1;
            for (ch, name) in INVISIBLE {
                if line.contains(*ch) {
                    out.push(Finding {
                        rel: rel.clone(),
                        channel: "invisible",
                        detail: format!("{name} on line {number}"),
                    });
                }
            }
            for (ch, name) in BIDI {
                if line.contains(*ch) {
                    out.push(Finding {
                        rel: rel.clone(),
                        channel: "bidi",
                        detail: format!("{name} on line {number}"),
                    });
                }
            }
            for (ch, latin, name) in HOMOGLYPH {
                if line.contains(*ch) {
                    out.push(Finding {
                        rel: rel.clone(),
                        channel: "homoglyph",
                        detail: format!("{name} stands in for '{latin}' on line {number}"),
                    });
                }
            }
            if let Some(ch) = line.chars().find(|c| is_forbidden_control(*c)) {
                out.push(Finding {
                    rel: rel.clone(),
                    channel: "control",
                    detail: format!("U+{:04X} on line {number}", ch as u32),
                });
            }
        }
        for run in base64_runs(text) {
            let Some(bytes) = base64_decode(&run) else {
                continue;
            };
            if let Some(prose) = decodes_to_prose(&bytes) {
                out.push(Finding {
                    rel: rel.clone(),
                    channel: "encoded",
                    detail: format!(
                        "{} base64 characters decode to: {}",
                        run.len(),
                        prose.chars().take(70).collect::<String>()
                    ),
                });
            }
        }
        for run in hex_runs(text) {
            let Some(bytes) = hex_decode(&run) else {
                continue;
            };
            if let Some(prose) = decodes_to_prose(&bytes) {
                out.push(Finding {
                    rel: rel.clone(),
                    channel: "encoded",
                    detail: format!(
                        "{} hex characters decode to: {}",
                        run.len(),
                        prose.chars().take(70).collect::<String>()
                    ),
                });
            }
        }
    }
    out
}

const EXPECTED: &[(&str, &str, &str)] = &[(
    "crates/resolute/assets/logo.ans",
    "control",
    "an ANSI art file. The escape sequences are its content: strip them and it \
     is a rectangle of punctuation. It is data the terminal renders, never \
     text a reader is asked to read.",
)];

fn allowed(finding: &Finding) -> bool {
    EXPECTED
        .iter()
        .any(|(path, channel, _)| finding.rel == *path && finding.channel == *channel)
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the crate lives at <repo>/crates/resolute")
        .to_path_buf()
}

const UNWALKED: &[&str] = &[
    ".git",
    "target",
    "dist",
    "work",
    "node_modules",
    "__pycache__",
    ".venv",
];

fn repository_text(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if UNWALKED.contains(&name.as_str()) {
                continue;
            }
            repository_text(&path, root, out);
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.len() > 8 * 1024 * 1024 {
            continue;
        }
        if let Some(text) = reads::must_read_text(&path) {
            out.push((rel, text));
        }
    }
}

fn repository_files() -> Vec<(String, String)> {
    let root = repo_root();
    let mut out = Vec::new();
    repository_text(&root, &root, &mut out);
    out.sort();
    assert!(
        out.len() >= 400,
        "the walk came to {} readable files, which cannot be the whole \
         repository — it has stopped seeing something",
        out.len()
    );
    out
}

#[test]
fn nothing_is_hidden_in_this_repository() {
    let files = repository_files();
    let found: Vec<String> = scan(&files)
        .into_iter()
        .filter(|f| !allowed(f))
        .map(|f| format!("  {} [{}] {}", f.rel, f.channel, f.detail))
        .collect();
    assert!(
        found.is_empty(),
        "\n\nHidden channels in the tree:\n\n{}\n\nA character no reader can \
         see, or bytes no reader can read, is not documentation. Remove it, or \
         write down here why the file's purpose is to carry it.\n",
        found.join("\n")
    );
}

#[test]
fn every_allowance_is_still_needed() {
    let files = repository_files();
    let all = scan(&files);
    let mut dead = Vec::new();
    for (path, channel, why) in EXPECTED {
        let still = all.iter().any(|f| f.rel == *path && f.channel == *channel);
        if !still {
            dead.push(format!(
                "  {path} [{channel}] no longer carries this, so the allowance \
                 is now excusing nothing: {why}"
            ));
        }
    }
    assert!(
        dead.is_empty(),
        "\n\nAn allowance outlived the thing it excused:\n\n{}\n\nDelete the \
         row. An exemption that matches nothing is a hole nobody is watching.\n",
        dead.join("\n")
    );
}

fn plants() -> Vec<(&'static str, String)> {
    vec![
        (
            "invisible",
            "the operator asked for it".replace("operator", "oper\u{200b}ator"),
        ),
        ("bidi", format!("let admin = \u{202e}{};", "eslaf")),
        (
            "homoglyph",
            format!("the {}ache is warmed on first use", '\u{0441}'),
        ),
        ("control", format!("a bell{} in prose", '\u{0007}')),
        ("encoded", {
            let plain = b"a sentence long enough to look like a blob";
            let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut encoded = String::new();
            for chunk in plain.chunks(3) {
                let mut buffer = [0u8; 3];
                buffer[..chunk.len()].copy_from_slice(chunk);
                let n =
                    u32::from(buffer[0]) << 16 | u32::from(buffer[1]) << 8 | u32::from(buffer[2]);
                for slot in 0..4 {
                    if slot <= chunk.len() {
                        encoded.push(alphabet[((n >> (18 - 6 * slot)) & 0x3f) as usize] as char);
                    } else {
                        encoded.push('=');
                    }
                }
            }
            format!("const BLOB: &str = \"{encoded}\";")
        }),
    ]
}

#[test]
fn control_every_channel_fires_on_a_plant() {
    for (channel, line) in plants() {
        let files = vec![("planted.rs".to_string(), line.clone())];
        let found = scan(&files);
        assert!(
            found.iter().any(|f| f.channel == channel),
            "the {channel} channel did not fire on its own plant: {line:?} \
             (it reported {:?})",
            found.iter().map(|f| f.channel).collect::<Vec<_>>()
        );
    }
}

#[test]
fn control_ordinary_source_is_left_alone() {
    let clean = vec![(
        "ordinary.rs".to_string(),
        "// The cache is warmed on first use, because the second reader would\n\
         // otherwise pay for a lookup the first already made.\n\
         let checksum = \"9f2c4a1b7e0d3856\";\n\
         let path = \"/usr/share/resolute/modes\";\n\
         \tlet indented = true;\r\n"
            .to_string(),
    )];
    let found = scan(&clean);
    assert!(
        found.is_empty(),
        "ordinary source was reported as hidden content: {found:?}"
    );
}

#[test]
fn control_a_checksum_is_not_reported_as_encoded_prose() {
    let digests = vec![(
        "Cargo.lock".to_string(),
        "checksum = \"d75a2a4b1b190afb6f87e0ffb2e5a5b0e8de3a3c0a1d5f9e2b4c6d8a0f1e3b5c\"\n\
         signature = \"RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3\"\n"
            .to_string(),
    )];
    let found = scan(&digests);
    assert!(
        found.is_empty(),
        "a checksum or a signature was read as prose: {found:?}"
    );
}

#[test]
fn this_gate_carries_none_of_the_characters_it_hunts() {
    let own =
        std::fs::read_to_string(repo_root().join("crates/resolute/tests/hidden_channel_gate.rs"))
            .expect("the gate can read its own source");
    let found = scan(&[("hidden_channel_gate.rs".to_string(), own)]);
    let visible: Vec<String> = found
        .iter()
        .filter(|f| f.channel != "encoded")
        .map(|f| format!("{} {}", f.channel, f.detail))
        .collect();
    assert!(
        visible.is_empty(),
        "this gate now contains the characters it hunts, so it can no longer \
         be scanned on the same terms as everything else — write them as \
         escapes: {visible:?}"
    );
}
