#[path = "common/source.rs"]
mod source;

use std::path::{Path, PathBuf};

const THE_RULE: &str = "a flag the product tells an operator to type, anywhere it says `resolute <command> ... --flag`, is one that command takes";

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("the source tree reads") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

fn is_a_word(token: &str) -> bool {
    token.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && token.chars().all(|c| c.is_ascii_lowercase() || c == '-')
}

fn named_flags(line: &str) -> Vec<(Vec<String>, String)> {
    let mut found = Vec::new();
    let mut rest = line;
    while let Some(at) = rest.find("resolute ") {
        let after = &rest[at + "resolute ".len()..];
        let segment_end = after
            .find(['`', '"', '|', '\\', '(', ')', ';', ','])
            .unwrap_or(after.len());
        let segment = &after[..segment_end];
        let tokens: Vec<&str> = segment.split_whitespace().collect();
        let words: Vec<String> = tokens.iter().take_while(|token| is_a_word(token)).map(|token| token.to_string()).collect();
        if !words.is_empty() {
            for token in &tokens[words.len()..] {
                let flag = token.trim_matches(|c: char| matches!(c, '[' | ']' | '.' | ':' | '\''));
                let flag = flag.split('=').next().unwrap_or(flag);
                if flag.starts_with("--") && flag.len() > 2 && flag[2..].chars().all(|c| c.is_ascii_lowercase() || c == '-') {
                    found.push((words.clone(), flag.to_string()));
                }
            }
        }
        rest = &after[segment_end.min(after.len())..];
    }
    found
}

fn taken(words: &[String], flag: &str) -> Result<(), String> {
    let mut args: Vec<&str> = words.iter().map(String::as_str).collect();
    args.push(flag);
    match resolute::cli::parse_globals(&args) {
        Ok(_) => Ok(()),
        Err(why) if why.contains("needs a value") => {
            args.push("a-value");
            resolute::cli::parse_globals(&args).map(|_| ())
        }
        Err(why) => Err(why),
    }
}

#[test]
fn every_flag_a_message_names_for_a_command_is_one_that_command_takes() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&root, &mut files);
    let mut checked = 0usize;
    let mut refused = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).expect("a source file reads");
        let shipping = source::strip_test_blocks(&text);
        for (number, line) in shipping.lines().enumerate() {
            for (words, flag) in named_flags(line) {
                checked += 1;
                if let Err(why) = taken(&words, &flag) {
                    refused.push(format!(
                        "{}:{}: `resolute {} {flag}`: {why}",
                        file.strip_prefix(&root).unwrap_or(&file).display(),
                        number + 1,
                        words.join(" ")
                    ));
                }
            }
        }
    }
    println!("checked {checked} flags named after a command");
    assert!(checked > 40, "{THE_RULE}; only {checked} named flags were found, so the walk is not reading what it should");
    assert!(refused.is_empty(), "{THE_RULE}; the product names flags its commands refuse:\n  {}", refused.join("\n  "));
}

#[test]
fn control_a_flag_no_command_takes_is_caught_by_the_same_reading() {
    let line = r#"eprintln!("usage: resolute agent install <name> [--a-flag-nothing-takes]");"#;
    let named = named_flags(line);
    assert_eq!(named, vec![(vec!["agent".to_string(), "install".to_string()], "--a-flag-nothing-takes".to_string())]);
    assert!(taken(&named[0].0, &named[0].1).is_err(), "{THE_RULE}; an invented flag was accepted, so the check measures nothing");
    assert!(taken(&["agent".to_string(), "install".to_string()], "--allow-unverified").is_ok(), "the control: a flag the command does take is refused");
}

#[test]
fn the_test_code_stripper_reads_a_nested_block_comment_to_its_own_end() {
    let control = "#[cfg(test)]\nmod tests { fn test_only() {} }\npub fn production() {}\n";
    let kept = source::strip_test_blocks(control);
    assert!(kept.contains("production") && !kept.contains("test_only"), "the control failed: a plain test module was not stripped: {kept}");
    let nested = "#[cfg(test)]\nmod tests {\n    /* outer /* inner */ } */\n    fn test_only() {}\n}\npub fn production() {}\n";
    let kept = source::strip_test_blocks(nested);
    assert!(
        kept.contains("production") && !kept.contains("test_only"),
        "a brace inside a nested block comment closed the test module, so test-only code reads as shipping code: {kept}"
    );
}
