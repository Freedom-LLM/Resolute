#[path = "common/reads.rs"]
mod reads;

#[path = "common/source.rs"]
mod source;

use std::collections::BTreeSet;

fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crate sits two directories below the repository root")
        .to_path_buf()
}

static SHIPPED_DOCUMENTS: &[&str] = &[
    "crates/resolute/docs/manual.md",
    "crates/resolute/docs/quickstart.md",
    "crates/resolute/docs/install.md",
    "crates/resolute/docs/api.md",
    "README.md",
    "crates/resolute/README.md",
    "ARCHITECTURE.md",
    "SECURITY.md",
];

fn shipped_prose() -> String {
    let root = repository_root();
    let mut out = String::new();
    let mut found = 0usize;
    for relative in SHIPPED_DOCUMENTS {
        let path = root.join(relative);
        match std::fs::read_to_string(&path) {
            Ok(body) => {
                found += 1;
                out.push_str(&body);
                out.push('\n');
            }
            Err(why) => panic!(
                "`{relative}` is listed as shipped documentation and could not be read, so this \
                 gate would measure coverage against prose that is not there: {why}"
            ),
        }
    }
    assert!(
        found == SHIPPED_DOCUMENTS.len(),
        "not every shipped document was read, so a key could read as documented because the \
         document naming it was missing rather than because it is described"
    );
    assert!(
        out.len() > 20_000,
        "the shipped documentation read as {} bytes, which is too little to be the real corpus, \
         and a coverage walk over an empty corpus reports everything undocumented",
        out.len()
    );
    out
}

fn fenced_blocks(prose: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut current: Option<String> = None;
    for line in prose.lines() {
        if line.trim_start().starts_with("```") {
            match current.take() {
                Some(block) => blocks.push(block),
                None => current = Some(String::new()),
            }
            continue;
        }
        if let Some(block) = current.as_mut() {
            block.push_str(line);
            block.push('\n');
        }
    }
    blocks
}

const SCHEMA_KEYS_AT_LEAST: usize = 171;

fn rows_the_schema_lists() -> usize {
    resolute::config::schema::declared_listing()
        .lines()
        .filter(|line| line.starts_with(|c: char| c.is_ascii_lowercase()) && line.contains(" = "))
        .count()
}

fn declared_keys() -> Vec<String> {
    let schema = schema_keys();
    let listed = rows_the_schema_lists();
    assert_eq!(
        schema.len(),
        listed,
        "the configuration listing has {listed} key rows and {} were read from it, so the \
         documentation gates would measure a different inventory than the one an operator can set",
        schema.len()
    );
    assert!(
        schema.len() >= SCHEMA_KEYS_AT_LEAST,
        "{} configuration keys were read from the schema and at least {SCHEMA_KEYS_AT_LEAST} are \
         declared, so the documentation gates would pass over keys they never saw. If keys were \
         removed on purpose, lower the floor to the new count",
        schema.len()
    );
    let mut keys: BTreeSet<String> = schema.into_iter().collect();
    for tool in resolute::tools::NATIVE {
        keys.insert(format!("tool_budgets.{}", tool.name));
    }
    keys.into_iter().collect()
}

fn schema_keys() -> Vec<String> {
    resolute::config::schema::declared_listing()
        .lines()
        .filter_map(|line| {
            let key = line.split_once(" = ")?.0;
            if key.is_empty() || !key.starts_with(|c: char| c.is_ascii_lowercase()) {
                return None;
            }
            if !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '<' | '>'))
            {
                return None;
            }
            Some(key.to_string())
        })
        .collect::<BTreeSet<String>>()
        .into_iter()
        .collect()
}

const WORDS_AROUND_A_MENTION: usize = 8;

fn a_sentence_carries_it(base: &str, prose: &str) -> bool {
    prose.lines().any(|line| {
        if !line.contains(base) {
            return false;
        }
        let around = line
            .split_whitespace()
            .filter(|word| !word.contains(base))
            .filter(|word| word.chars().any(|c| c.is_ascii_alphabetic()))
            .count();
        around >= WORDS_AROUND_A_MENTION
    })
}

fn a_document_describes(key: &str, prose: &str, blocks: &[String]) -> bool {
    let base = key.replace(".<name>", "");
    if a_sentence_carries_it(&base, prose) {
        return true;
    }
    let Some((section, leaf)) = base.rsplit_once('.') else {
        return false;
    };
    let heading = format!("[{section}]");
    let assignment = format!("{leaf} =");
    blocks
        .iter()
        .any(|block| block.contains(&heading) && block.contains(&assignment))
}

static KEYS_NO_DOCUMENT_DESCRIBES: &[&str] = &[
];

#[test]
fn every_configuration_key_an_operator_can_set_is_described_somewhere_they_can_read() {
    let prose = shipped_prose();
    let blocks = fenced_blocks(&prose);
    let mut undescribed = Vec::new();
    for key in declared_keys() {
        if a_document_describes(&key, &prose, &blocks) {
            continue;
        }
        if KEYS_NO_DOCUMENT_DESCRIBES.contains(&key.as_str()) {
            continue;
        }
        undescribed.push(key);
    }
    assert!(
        undescribed.is_empty(),
        "these keys are declared, an operator can set them, and no shipped document says what \
         happens when they do: {}",
        undescribed.join(", ")
    );
}

#[test]
fn a_key_listed_as_undescribed_that_a_document_now_describes_is_removed() {
    let prose = shipped_prose();
    let blocks = fenced_blocks(&prose);
    let declared = declared_keys();
    let mut stale = Vec::new();
    for key in KEYS_NO_DOCUMENT_DESCRIBES {
        if !declared.iter().any(|candidate| candidate == key) {
            stale.push(format!("{key} is listed and is no longer declared"));
            continue;
        }
        if a_document_describes(key, &prose, &blocks) {
            stale.push(format!("{key} is listed and is now described"));
        }
    }
    assert!(
        stale.is_empty(),
        "these entries outlived the gap they recorded and must be deleted, or the list stops \
         being a backlog and becomes a place undescribed keys hide: {}",
        stale.join(", ")
    );
}

#[test]
fn the_backlog_only_shrinks() {
    let prose = shipped_prose();
    let blocks = fenced_blocks(&prose);
    let undescribed = declared_keys()
        .into_iter()
        .filter(|key| !a_document_describes(key, &prose, &blocks))
        .count();
    assert!(
        undescribed <= KEYS_NO_DOCUMENT_DESCRIBES.len(),
        "{undescribed} declared keys are described nowhere and the recorded backlog is {}, so a \
         key was added without a sentence saying what it does",
        KEYS_NO_DOCUMENT_DESCRIBES.len()
    );
}

fn source_without_test_modules(path: &std::path::Path) -> String {
    source::strip_test_blocks(&reads::must_read(path))
}

fn flags_the_binary_parses() -> BTreeSet<String> {
    let root = repository_root().join("crates/resolute/src");
    let mut found = BTreeSet::new();
    let mut stack = vec![root];
    while let Some(directory) = stack.pop() {
        let entries = std::fs::read_dir(&directory).unwrap_or_else(|why| {
            panic!(
                "`{}` could not be listed, so the flags below it would be missing from this \
                 walk and a flag a document names would read as one the binary does not \
                 parse: {why}",
                directory.display()
            )
        });
        for entry in entries {
            let entry = entry.unwrap_or_else(|why| {
                panic!(
                    "an entry of `{}` could not be read, so this walk would be missing part \
                     of the source it is measuring against: {why}",
                    directory.display()
                )
            });
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            for token in source_without_test_modules(&path).split(|c: char| {
                !(c.is_ascii_alphanumeric() || c == '-' || c == '_')
            }) {
                if !token.starts_with("--") || token.len() <= 2 {
                    continue;
                }
                if token[2..]
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                {
                    found.insert(token.to_string());
                }
            }
        }
    }
    found
}

fn flags_the_documents_name() -> BTreeSet<String> {
    let prose = shipped_prose();
    let mut named = BTreeSet::new();
    for line in prose.lines() {
        if !line.contains("resolute ") {
            continue;
        }
        for token in line.split_whitespace() {
            let token = token.trim_matches(|c: char| {
                !(c.is_ascii_alphanumeric() || c == '-')
            });
            if !token.starts_with("--") || token.len() <= 2 {
                continue;
            }
            if token[2..]
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            {
                named.insert(token.to_string());
            }
        }
    }
    named
}

static FLAGS_NAMED_IN_PROSE_THE_BINARY_DOES_NOT_PARSE: &[&str] = &[];

#[test]
fn every_flag_a_document_tells_an_operator_to_type_is_one_the_binary_parses() {
    let parsed = flags_the_binary_parses();
    assert!(
        parsed.len() > 40,
        "only {} flags were read out of the source, which is too few to be the real surface, and \
         a walk over an empty set finds nothing wrong with any document",
        parsed.len()
    );
    let named = flags_the_documents_name();
    assert!(
        !named.is_empty(),
        "no flag was read out of any shipped document, so this gate measured nothing"
    );
    let mut invented: Vec<String> = named
        .iter()
        .filter(|flag| !parsed.contains(*flag))
        .filter(|flag| {
            !FLAGS_NAMED_IN_PROSE_THE_BINARY_DOES_NOT_PARSE.contains(&flag.as_str())
        })
        .cloned()
        .collect();
    invented.sort();
    assert!(
        invented.is_empty(),
        "a shipped document tells an operator to type these and the binary parses none of them, \
         so following the documentation produces a refusal: {}",
        invented.join(", ")
    );
}

#[test]
fn a_listed_flag_the_binary_now_parses_is_removed() {
    let parsed = flags_the_binary_parses();
    let still: Vec<&str> = FLAGS_NAMED_IN_PROSE_THE_BINARY_DOES_NOT_PARSE
        .iter()
        .filter(|flag| parsed.contains(**flag))
        .copied()
        .collect();
    assert!(
        still.is_empty(),
        "these are listed as named in prose and unparsed, and the binary parses them now, so the \
         entries outlived the gap they recorded: {}",
        still.join(", ")
    );
}
