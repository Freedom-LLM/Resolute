#[path = "common/source.rs"]
mod source;

mod common;

use common::Fixture;

use resolute::cli::ui::term::is_putty_safe;

const PROBE: &str = "__probe_unknown__";

const MUST_BE_REFUSED: &[(&str, char)] = &[
    ("block character", '\u{2588}'),
    ("block character", '\u{2591}'),
    ("block character", '\u{2593}'),
    ("box-drawing diagonal", '\u{2571}'),
    ("box-drawing diagonal", '\u{2572}'),
    ("Dingbat", '\u{2714}'),
    ("em dash", '\u{2014}'),
    ("ellipsis", '\u{2026}'),
    ("smart quote", '\u{2019}'),
];

#[test]
fn control_the_predicate_refuses_what_is_declared_and_accepts_the_safe_set() {
    for (why, ch) in MUST_BE_REFUSED {
        assert!(
            !is_putty_safe(&format!("border {ch} border")),
            "`is_putty_safe` accepts {ch:?} ({why}), so every assertion in this \
             file is vacuous"
        );
    }
    assert!(
        is_putty_safe(resolute::cli::ui::term::SAFE_BOX_DRAWING),
        "`is_putty_safe` refuses the declared safe set"
    );
    assert!(is_putty_safe("plain ASCII, - and ... and 'quotes'"));
}

#[test]
fn nothing_the_binary_prints_needs_a_font_putty_does_not_have() {
    let fixture = Fixture::new("putty-surface");
    let mut scanned = 0usize;
    let mut answered = 0usize;
    let mut offenders: Vec<String> = Vec::new();

    let mut probes: Vec<Vec<&str>> = vec![vec!["help"], vec!["version"]];
    for group in resolute::cli::GROUPS {
        probes.push(vec!["help", group.name]);
        for command in group.commands {
            probes.push(vec![command, PROBE]);
        }
    }

    for probe in &probes {
        let run = fixture.cli(probe);
        let text = run.all();
        scanned += text.len();
        if !text.trim().is_empty() {
            answered += 1;
        }
        if is_putty_safe(&text) {
            continue;
        }
        let where_ = probe.join(" ");
        for line in text.lines() {
            if is_putty_safe(line) {
                continue;
            }
            let bad: Vec<String> = line
                .chars()
                .filter(|ch| !is_putty_safe(&ch.to_string()))
                .map(|ch| format!("{ch:?} U+{:04X}", ch as u32))
                .collect();
            offenders.push(format!("resolute {where_}: {} in {line:?}", bad.join(", ")));
        }
    }

    assert!(
        answered >= probes.len(),
        "only {answered} of {} probes printed anything",
        probes.len()
    );
    assert!(
        scanned > 10_000,
        "only {scanned} bytes of output were scanned"
    );

    assert!(
        offenders.is_empty(),
        "the interface must not draw characters that render as empty \
         boxes in Courier New:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn no_string_the_product_can_print_needs_a_font_putty_does_not_have() {
    let src_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect_rs(&src_root, &mut files);
    assert!(
        files.len() > 100,
        "only {} source files found under {}",
        files.len(),
        src_root.display()
    );

    let mut offenders: Vec<String> = Vec::new();
    let mut lines_read = 0usize;
    for path in &files {
        let raw = common::reads::must_read(path);
        let name = path
            .strip_prefix(&src_root)
            .unwrap_or(path)
            .display()
            .to_string();
        for (number, line) in source::strip_test_blocks(&raw).lines().enumerate() {
            lines_read += 1;
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") {
                continue;
            }
            if is_putty_safe(line) {
                continue;
            }
            let bad: Vec<String> = line
                .chars()
                .filter(|ch| !is_putty_safe(&ch.to_string()))
                .map(|ch| format!("U+{:04X} {ch:?}", ch as u32))
                .collect();
            offenders.push(format!(
                "{name}:{}: {} in {}",
                number + 1,
                bad.join(", "),
                trimmed.trim_end()
            ));
        }
    }

    assert!(
        lines_read > 50_000,
        "only {lines_read} lines were read, so this gate saw almost nothing"
    );
    assert!(
        offenders.is_empty(),
        "these do not render in PuTTY's default font, Courier New, and come out \
         as empty boxes. Interface copy \
         is ours to write, so the answer is to write it in ASCII, not to \
         launder it through the sanitizer.\n{}",
        offenders.join("\n")
    );
}

#[test]
fn no_shipped_asset_the_product_prints_needs_a_font_putty_does_not_have() {
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    let mut files = Vec::new();
    collect_assets(&assets, &mut files);
    files.retain(|path| !path.starts_with(assets.join("modes")));
    files.sort();
    assert!(
        files.len() >= 20,
        "only {} asset files were read, so this gate saw almost nothing",
        files.len()
    );

    let mut offenders = Vec::new();
    for path in &files {
        let raw = common::reads::must_read(path);
        let name = path
            .strip_prefix(&assets)
            .unwrap_or(path)
            .display()
            .to_string();
        for (number, line) in raw.lines().enumerate() {
            if path.extension().is_some_and(|e| e == "toml") && line.trim_start().starts_with('#') {
                continue;
            }
            if is_putty_safe(line) {
                continue;
            }
            let bad: Vec<String> = line
                .chars()
                .filter(|ch| !is_putty_safe(&ch.to_string()))
                .map(|ch| format!("U+{:04X} {ch:?}", ch as u32))
                .collect();
            offenders.push(format!("{name}:{}: {}", number + 1, bad.join(", ")));
        }
    }

    assert!(
        offenders.is_empty(),
        "these shipped assets are printed to the terminal and carry characters \
         render as empty boxes in PuTTY's default font. `resolute \
         skills expand <name>` prints a skill body verbatim, so it is interface \
         copy and the answer is to write it in ASCII.\n{}",
        offenders.join("\n")
    );
}

fn collect_assets(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in common::reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            collect_assets(&path, out);
        } else if path.extension().is_some_and(|e| e == "md" || e == "toml" || e == "ans") {
            out.push(path);
        }
    }
}

#[test]
fn the_original_arrow_is_still_understood_where_it_is_read() {
    let layer = "You are always at exactly one gate: \
                 SCOPE \u{2192} INTEL \u{2192} ATTACK \u{2192} VERIFY \u{2192} REPORT.";
    let gates = resolute::modes::gates::gate_list(layer);
    assert_eq!(
        gates.len(),
        5,
        "the arrow-joined gate chain no longer parses: {gates:?}"
    );
}

fn collect_rs(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in common::reads::absent_or_list(dir) {
        let path = entry.path();
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn no_slash_command_answers_with_a_character_putty_cannot_draw() {
    use resolute::cli::slash::Effect;
    use resolute::cli::ui::statusbar::{Menu, ModeEntry};

    let declared = resolute::cli::slash_commands();
    assert!(
        declared.len() >= 19,
        "only {} slash commands were found, so this walk is reading the wrong list",
        declared.len()
    );

    let mut menu = Menu::new(
        vec![ModeEntry::new("sentinel", &[]), ModeEntry::new("code", &[])],
        vec!["vendor/one".to_string(), "vendor/two".to_string()],
        Vec::new(),
    );

    let mut answered: Vec<&str> = Vec::new();
    let mut offenders: Vec<String> = Vec::new();
    for command in &declared {
        let text = match resolute::cli::slash::run(command, &mut menu, &[], &[]) {
            Effect::Say(text) => text,
            Effect::RebuildPrefix { text, .. } => text,
            _ => continue,
        };
        if text.trim().is_empty() {
            continue;
        }
        answered.push(command);
        if !is_putty_safe(&text) {
            offenders.push(format!("{command}: {text:?}"));
        }
    }

    assert_eq!(
        answered, ANSWER_IN_TEXT,
        "a different set of slash commands answers with text than this walk was \
         written against, so one of them goes unchecked"
    );
    assert!(
        offenders.is_empty(),
        "these slash commands draw characters Courier New has no glyph for:\n{}",
        offenders.join("\n")
    );
}

const ANSWER_IN_TEXT: &[&str] = &["/model", "/skills", "/mode", "/agent", "/mcp-auth", "/mcp-prompt", "/help"];

#[test]
fn search_reports_what_is_on_the_machine_and_names_no_registry() {
    let fixture = Fixture::new("search-local");
    fixture.write_config("[model]\nbackend = \"openai\"\nid = \"test/model\"\n");
    let run = fixture.cli(&["search", "widget"]);
    let screen = run.all();

    assert!(
        screen.contains("Nothing matched"),
        "`resolute search` did not run, or ran and said nothing:\n{screen}"
    );
    assert!(
        screen.contains("resolute install") || screen.contains("skills"),
        "the empty result does not say how to add anything:\n{screen}"
    );
    for trace in [
        "registry",
        "registries",
        "repository",
        "github.com",
        "independent",
    ] {
        assert!(
            !screen.to_lowercase().contains(trace),
            "`resolute search` says `{trace}`:\n{screen}"
        );
    }
}
