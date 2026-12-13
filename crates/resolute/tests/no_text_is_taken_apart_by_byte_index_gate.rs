mod common;

#[path = "common/source.rs"]
mod source;

use std::path::{Path, PathBuf};

fn product_sources() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect(&root, &mut files);
    files.sort();
    files
        .iter()
        .filter_map(|path| {
            let rel = path
                .strip_prefix(&root)
                .ok()?
                .display()
                .to_string()
                .replace('\\', "/");
            Some((rel, source::strip_test_blocks(&common::reads::must_read(path))))
        })
        .collect()
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in common::reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

const BYTE_LENGTH_TEST: &str = ".len() >= 3 &&";

const READ_AND_FOUND_SAFE: [(&str, &str, &str); 48] = [
    ("sandbox/ssh_transport/broker.rs", "&& address[2 + relay.len()] == 0", "address and relay are byte buffers; the preceding address-length bound includes the two-byte family and terminating NUL, so this checks a bounded byte index without slicing text."),
    ("sandbox/ssh_transport/broker.rs", "&& address[2..2 + relay.len()] == *relay", "address and relay are byte buffers; the preceding address-length check bounds the sockaddr family prefix and pathname bytes, and no UTF-8 string is sliced."),
    ("security/ssh_transport/generated.rs", "let mut args = bytes[..bytes.len() - 1]", "bytes is the bounded NUL-separated output of the trusted rsync recorder; the preceding check proves a final NUL exists, and removing that byte cannot split a UTF-8 string because decoding happens afterward."),
    ("security/ssh_transport/generated.rs", "(&value[..authority.len() + 1], path)", "split_once finds the ASCII closing bracket and colon of a bracketed remote authority; the slice ends immediately after that ASCII bracket, which is a UTF-8 boundary."),
    ("sandbox/plain_shape.rs", "&operand[..host.len() + 1]", "Splitting at the closing bracket and colon finds an ASCII closing bracket, so the byte after that bracket is a UTF-8 character boundary."),
    ("security/private_egress.rs", "&value[..host.len() + 1]", "Splitting at the closing bracket and colon finds an ASCII closing bracket, so the byte after that bracket is a UTF-8 character boundary."),
    ("security/injection.rs", "let prefix = &line[..line.len() - words.len()];", "line is a slice of words (&[String]), not text, and words is the suffix program_words keeps, so the difference is the count of leading assignment words; it slices the word list, never a string."),
    ("security/injection.rs", "let handed_by_a_runner = line[..line.len() - words.len()].iter().any(|word| matches!(word.rsplit('/').next(), Some(\"xargs\" | \"parallel\")));", "line is a slice of words (Vec<String>), not text, and words is the suffix program_words keeps by skip_while, so the difference is the count of leading words; it slices the word list, never a string."),
    ("sandbox/spawn.rs", "for index in 0..count { output[prefix.len() + index] = digits[count - index - 1]; }", "output is a 64-byte array, not UTF-8 text. A nonnegative file descriptor has at most ten decimal digits; the fixed ASCII prefix plus those digits and the terminator fit, and count bounds both array indexes."),
    ("sandbox/spawn.rs", "output[prefix.len() + count] = 0;", "output is a 64-byte array containing an ASCII descriptor path. The fixed prefix plus at most ten descriptor digits leaves room for this NUL terminator; no string is sliced."),
    ("sandbox/spawn.rs", "let mut visible_binds = vec![(cwd.to_path_buf(), project_target.clone(), plan.binds.len() + 1)];", "plan.binds is a vector of mount records, not text. Its record count plus one is the project mount ordinal used to order marker projections; it does not index or slice a string."),
    (
        "tools/exec.rs",
        "let mut reached = vec![false; wanted.len() + 1];",
        "`wanted` is a list of glob parts, not text: this sizes a table with one place per part plus the end, and nothing is sliced from it.",
    ),
    (
        "tools/exec.rs",
        "let mut next = vec![false; wanted.len() + 1];",
        "`wanted` is a list of glob parts, not text: this sizes the next step's table with one place per part plus the end, and nothing is sliced from it.",
    ),
    (
        "sandbox/catastrophic/shell_words.rs",
        "read_arithmetic_index(&inner[1..inner.len()-1])",
        "`inner` was just checked to start with `(` and end with `)`, both one byte, and a one-character `(` fails the end check, so both slice ends fall on character boundaries.",
    ),
    (
        "sandbox/catastrophic/shell_words.rs",
        "self.resolve_shell_word(&value[1..value.len()-1], depth+1)",
        "`value` was just checked to start with `(` and end with `)`, both one byte, and a lone `(` fails the end check, so the slice drops exactly those two bytes.",
    ),
    (
        "sandbox/catastrophic/shell_words.rs",
        "let middle = &value[prefix.len()..value.len()-suffix.len()];",
        "the line before returns unless `value` starts with `prefix`, ends with `suffix` and is at least as long as both, so the slice starts where the prefix match ends and stops where the suffix match begins, both character boundaries.",
    ),
    (
        "sandbox/catastrophic/shell_words.rs",
        "let mut reached = vec![false; middle.len()+1];",
        "this sizes a table of byte positions and slices nothing; every slice of `middle` taken from it is guarded by `is_char_boundary` on both ends.",
    ),
    (
        "sandbox/catastrophic/shell_words.rs",
        "!text[1..text.len()-1].contains(first)",
        "`first` is a one-byte quote character that `text` starts with, and `text` is at least two bytes and ends with it, so the slice drops exactly one byte at each end.",
    ),
    (
        "sandbox/redaction.rs",
        ".map(|(at, matched)| (origin[at], origin[at + matched.len()]))",
        "`origin` holds one byte offset per byte of the normalized text plus its end, and `at + matched.len()` is the end of a match in that text, so it indexes `origin` in range; the ranges are kept only where both ends are character boundaries of the original",
    ),
    (
        "modes/gates.rs",
        "content[at + word.len()..]",
        "`at` is where match_indices found `word`, so `at + word.len()` is the end of that match, a character boundary",
    ),
    (
        "tools/inspect.rs",
        "a.len() - tail",
        "slices a list of lines, not text; `head` and `tail` count lines both lists share",
    ),
    (
        "tools/exec.rs",
        "let last = lines[start + wanted.len() - 1];",
        "indexes a Vec of lines at a window the match loop proved fits",
    ),
    (
        "tools/exec.rs",
        "let after: Vec<String> = lines[n + 1..(n + 1 + context).min(lines.len())]",
        "indexes a Vec of lines, and the end is clamped to its length",
    ),
    (
        "skills/fence.rs",
        "Some(at) => glob.split_at(glob[..at].rfind('/').map_or(0, |slash| slash + 1)),",
        "find and rfind return character boundaries, and one past an ASCII slash is one",
    ),
    (
        "main.rs",
        "let (digits, unit) = raw.split_at(raw.find(|c: char| !c.is_ascii_digit())?);",
        "find returns a character boundary",
    ),
    (
        "cli/cabinet_cmd.rs",
        "let (digits, unit) = cleaned.split_at(",
        "find returns a character boundary and the fallback is the whole length",
    ),
    (
        "cli/doctor.rs",
        "let (head, tail) = word.split_at(",
        "char_indices yields character boundaries and the fallback is the whole length",
    ),
    (
        "cli/ui/layout.rs",
        "let (head, tail) = word.split_at(split_at);",
        "split_at comes from char_indices, or from the whole length",
    ),
    (
        "config/schema.rs",
        "vec![0usize; b.len() + 1]",
        "a vector length, not an index into anything",
    ),
    (
        "context/manager.rs",
        "let span = &compactable[..compactable.len() - keep_recent];",
        "a slice of events, and a shorter one has already returned",
    ),
    (
        "context/cabinet_notice.rs",
        "LADDER[LADDER.len() - 1]",
        "a constant array that is never empty",
    ),
    (
        "sandbox/classifier.rs",
        "let last = operands[operands.len() - 1];",
        "fewer than two operands has already returned",
    ),
    (
        "sandbox/classifier.rs",
        "target[1..target.len() - 1]",
        "both ends are a quote character, which is one byte",
    ),
    (
        "sandbox/classifier.rs",
        "words[words.len() - 2]",
        "a vector of words, and fewer than two is refused on the same line",
    ),
    (
        "session/turn.rs",
        "chars[chars.len() - 57..]",
        "a vector of characters, and sixty or fewer has already returned",
    ),
    (
        "plugin/source.rs",
        "return repo(given, &given[given.len() - rest.len()..]);",
        "ascii lowercasing preserves byte length, so the difference is the prefix",
    ),
    (
        "mcp/stdio.rs",
        "let (authority, tail) = rest.split_at(split);",
        "split comes from find, or from the whole length",
    ),
    (
        "reporting/metric.rs",
        "let (digits, unit) = raw.split_at(raw.char_indices().next_back()?.0);",
        "char_indices yields a character boundary",
    ),
    (
        "agents/tasks.rs",
        "Some(zone_at) => rest.split_at(zone_at),",
        "find returns a boundary and the characters it looks for are ascii",
    ),
    (
        "agents/slack.rs",
        "out.push_str(&rest[..at + NEEDLE.len()]);",
        "find returns a boundary and the needle is ascii",
    ),
    (
        "agents/slack.rs",
        "let after = &rest[at + NEEDLE.len()..];",
        "find returns a boundary and the needle is ascii",
    ),
    (
        "reachability.rs",
        "&bytes[*start..*start + needle.len()] == needle",
        "bytes, and the range is the window the finder just bounded",
    ),
    (
        "reporting/history.rs",
        "let (readable, tail) = rest.split_at(why.valid_up_to());",
        "bytes, split where the decoder said the text stops",
    ),
    (
        "sandbox/netns.rs",
        "path[at..at + middle.len()].copy_from_slice(middle);",
        "a byte buffer sized for the whole path before anything is written",
    ),
    (
        "sandbox/netns.rs",
        "path[at..at + which.len()].copy_from_slice(which);",
        "a byte buffer sized for the whole path before anything is written",
    ),
    (
        "storage/archive.rs",
        "block[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());",
        "a fixed-size header block, and the split keeps a prefix within its 155 bytes",
    ),
    (
        "storage/archive.rs",
        "block[157..157 + target.len()].copy_from_slice(target.as_bytes());",
        "a fixed-size header block, and a longer name is refused before this",
    ),
    (
        "storage/archive.rs",
        "field[..take].copy_from_slice(&bytes[bytes.len() - take..]);",
        "bytes, and take is the smaller of the two lengths",
    ),
];

fn takes_text_apart_by_length(line: &str) -> bool {
    if line.contains(".split_at(") {
        return true;
    }
    let bytes = line.as_bytes();
    let mut depth = 0usize;
    let mut opened = 0usize;
    for (at, byte) in bytes.iter().enumerate() {
        match byte {
            b'[' => {
                if depth == 0 {
                    opened = at;
                }
                depth += 1;
            }
            b']' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    let inside = &line[opened + 1..at];
                    if inside.contains("len()")
                        && (inside.contains('-') || inside.contains('+'))
                    {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

fn excused(rel: &str, line: &str) -> bool {
    READ_AND_FOUND_SAFE
        .iter()
        .any(|(file, snippet, _)| rel == *file && line.contains(snippet))
}


#[test]
fn no_text_is_sliced_at_an_index_a_byte_length_was_used_to_justify() {
    let sources = product_sources();
    assert!(
        sources.len() > 200,
        "the walk read {} files, so finding nothing proves nothing",
        sources.len()
    );

    let found: Vec<String> = sources
        .iter()
        .flat_map(|(rel, text)| {
            text.lines()
                .enumerate()
                .filter(|(_, line)| line.contains(BYTE_LENGTH_TEST))
                .map(move |(at, _)| format!("{rel}:{}", at + 1))
        })
        .collect();
    assert!(
        found.is_empty(),
        "a byte length is being used to justify an index into text. `len()` counts \
         BYTES and a slice must land on a character boundary, so the same code is \
         fine for one input and panics on the next - which is exactly why this \
         class hides. Take characters, not bytes: {found:?}"
    );
}

#[test]
fn every_length_derived_index_into_text_has_been_read_and_found_safe() {
    let sources = product_sources();
    assert!(
        sources.len() > 200,
        "the walk read {} files, so finding nothing proves nothing",
        sources.len()
    );

    let mut unread = Vec::new();
    let mut excused_here = 0usize;
    for (rel, text) in &sources {
        for (at, line) in text.lines().enumerate() {
            if !takes_text_apart_by_length(line) {
                continue;
            }
            if excused(rel, line.trim()) {
                excused_here += 1;
                continue;
            }
            unread.push(format!("{rel}:{}  {}", at + 1, line.trim()));
        }
    }

    assert!(
        excused_here >= READ_AND_FOUND_SAFE.len(),
        "the walk matched {excused_here} of the {} sites already read, so it is no \
         longer finding the shape it is named for and its silence means nothing",
        READ_AND_FOUND_SAFE.len()
    );
    assert!(
        unread.is_empty(),
        "a byte offset into text is being derived from a length. `len()` counts \
         BYTES and a slice must land on a character boundary, so the same code is \
         fine for one input and panics on the next. Either take characters instead, \
         or read the site, prove it cannot land inside a character, and add it to \
         READ_AND_FOUND_SAFE with the reason: {unread:#?}"
    );
}

#[test]
fn control_the_length_walk_can_see_the_shape_in_front_of_it() {
    assert!(takes_text_apart_by_length(
        "    let (digits, unit) = raw.split_at(raw.len().checked_sub(1)?);"
    ));
    assert!(takes_text_apart_by_length("    let tail = &raw[raw.len() - 1..];"));
    assert!(takes_text_apart_by_length(
        "    let head = &raw[..raw.len() - keep];"
    ));
    assert!(
        !takes_text_apart_by_length("    let whole = &raw[..];"),
        "the walk calls an ordinary slice a length-derived index, so it will bury \
         the ones that are"
    );
    assert!(
        !takes_text_apart_by_length("    let first = words[0];"),
        "the walk calls a constant index a length-derived one"
    );
}

#[test]
fn control_the_walk_can_see_the_shape_in_front_of_it() {
    let planted = "    if typed.len() >= 3 && known.len() >= 3 && typed[..3] == known[..3] {";
    assert!(
        planted.contains(BYTE_LENGTH_TEST),
        "the walk cannot see the shape even when it is put in front of it, so its \
         silence over the tree says nothing"
    );
}

#[test]
fn text_with_a_multi_byte_character_does_not_panic_anywhere_it_is_taken_apart() {
    let awkward = [
        "\u{e9}\u{e9}",
        "r\u{e9}store",
        "%\u{e9}\u{e9}",
        "%2\u{e9}",
        "\u{65e5}\u{672c}\u{8a9e}",
        "%",
        "%4",
        "%41\u{e9}",
        "\u{1f600}%\u{1f600}",
        "%\u{65e5}\u{672c}",
        "a%\u{65e5}b",
        "%\u{1f600}",
        "%%\u{65e5}",
    ];
    let mut answered = 0;
    for raw in awkward {
        let cleaned = resolute::storage::confine::sanitize_segment(raw);
        let segment = resolute::storage::confine::check_segment(raw);
        println!(
            "{raw:?} -> sanitize {cleaned:?}, check_segment ok={}",
            segment.is_ok()
        );
        answered += 1;
    }
    assert_eq!(
        answered,
        awkward.len(),
        "not every awkward input was put through both readers, so a panic in one of \
         them would not have been reached"
    );
}
