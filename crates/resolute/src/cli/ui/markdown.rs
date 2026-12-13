use std::sync::OnceLock;

use syntect::easy::HighlightLines;
use syntect::highlighting::{Theme, ThemeSet};
use syntect::parsing::SyntaxSet;
use syntect::util::LinesWithEndings;

use super::layout;
use super::palette::{DIM_LINEN, LINEN, Paint, YANKEES_BLUE};

pub const CODE_INDENT: usize = 4;

pub const DEFAULT_THEME: &str = "base16-ocean.dark";

pub const DEFAULT_LINE_NUMBERS: bool = false;

fn syntaxes() -> &'static SyntaxSet {
    static SYNTAXES: OnceLock<SyntaxSet> = OnceLock::new();
    SYNTAXES.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn themes() -> &'static ThemeSet {
    static THEMES: OnceLock<ThemeSet> = OnceLock::new();
    THEMES.get_or_init(ThemeSet::load_defaults)
}

pub fn theme(name: &str) -> &'static Theme {
    let set = themes();
    set.themes
        .get(name)
        .or_else(|| set.themes.get(DEFAULT_THEME))
        .or_else(|| set.themes.values().next())
        .expect("syntect ships at least one default theme")
}

pub fn theme_names() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = themes().themes.keys().map(String::as_str).collect();
    names.sort_unstable();
    names
}

pub fn unknown_theme_notice(name: &str) -> Option<String> {
    if name.is_empty() || themes().themes.contains_key(name) {
        return None;
    }
    Some(format!(
        "`display.code_theme = \"{name}\"` is not an installed theme, so code \
         blocks are drawn with `{DEFAULT_THEME}`. Installed: {}. \
         Set one with `resolute config set display.code_theme <name>`.",
        theme_names().join(", ")
    ))
}

#[derive(Clone, Debug)]
pub struct Options {
    pub paint: Paint,
    pub width: usize,
    pub code_theme: String,
    pub line_numbers: bool,
}

impl Options {
    pub fn new(width: usize, paint: Paint) -> Options {
        Options {
            paint,
            width,
            code_theme: DEFAULT_THEME.to_string(),
            line_numbers: DEFAULT_LINE_NUMBERS,
        }
    }

    pub fn from_config(
        width: usize,
        paint: Paint,
        config: Option<&crate::config::Config>,
    ) -> Options {
        let mut options = Options::new(width, paint);
        let Some(config) = config else {
            return options;
        };
        if let Some(on) = config
            .get("display.line_numbers")
            .and_then(|e| e.node.as_bool())
        {
            options.line_numbers = on;
        }
        if let Some(name) = config
            .get("display.code_theme")
            .and_then(|e| e.node.as_str())
            .map(str::to_string)
            && !name.is_empty()
        {
            options.code_theme = name;
        }
        options
    }
}

pub fn inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut brackets = NextOf::new(']');
    let mut parens = NextOf::new(')');
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '['
            && let Some((label, url, next)) = take_link(&chars, i, &mut brackets, &mut parens)
        {
            out.push_str(&label);
            out.push_str(" (");
            out.push_str(&url);
            out.push(')');
            i = next;
            continue;
        }
        if chars[i] == '*' || chars[i] == '_' {
            let marker = chars[i];
            if i + 1 < chars.len()
                && chars[i + 1] == marker
                && let Some(close) = find_marker(&chars, i + 2, marker, 2)
            {
                out.push_str(&inline(&chars[i + 2..close].iter().collect::<String>()));
                i = close + 2;
                continue;
            }
            if let Some(close) = find_marker(&chars, i + 1, marker, 1)
                && !is_word_internal(&chars, i)
            {
                out.push_str(&inline(&chars[i + 1..close].iter().collect::<String>()));
                i = close + 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn find_marker(chars: &[char], from: usize, marker: char, width: usize) -> Option<usize> {
    let mut i = from;
    while i + width <= chars.len() {
        if chars[i..i + width].iter().all(|c| *c == marker) {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn is_word_internal(chars: &[char], at: usize) -> bool {
    let before = at.checked_sub(1).and_then(|i| chars.get(i));
    let after = chars.get(at + 1);
    matches!(before, Some(c) if c.is_alphanumeric())
        && matches!(after, Some(c) if c.is_alphanumeric())
}

struct NextOf {
    wanted: char,
    searched: Option<(usize, Option<usize>)>,
}

impl NextOf {
    fn new(wanted: char) -> NextOf {
        NextOf { wanted, searched: None }
    }

    fn from(&mut self, chars: &[char], from: usize) -> Option<usize> {
        if let Some((searched, found)) = self.searched
            && from >= searched
            && found.is_none_or(|at| from <= at)
        {
            return found;
        }
        let found = chars.get(from..).and_then(|rest| rest.iter().position(|c| *c == self.wanted)).map(|at| at + from);
        self.searched = Some((from, found));
        found
    }
}

fn take_link(chars: &[char], start: usize, brackets: &mut NextOf, parens: &mut NextOf) -> Option<(String, String, usize)> {
    let close = brackets.from(chars, start)?;
    if chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let end = parens.from(chars, close + 2)?;
    let label: String = chars[start + 1..close].iter().collect();
    let url: String = chars[close + 2..end].iter().collect();
    Some((label, url, end + 1))
}

pub fn code_block(code: &str, language: Option<&str>, options: &Options) -> Vec<String> {
    let numbers = options.line_numbers;
    let total = code.lines().count().max(1);
    let gutter = total.to_string().len();

    let syntax = language.filter(|l| !l.is_empty()).and_then(|l| {
        let set = syntaxes();
        set.find_syntax_by_token(l)
            .or_else(|| set.find_syntax_by_extension(l))
    });

    let mut out = Vec::new();
    match (syntax, options.paint) {
        (None, _) | (_, Paint::Off) => {
            for (index, line) in code.lines().enumerate() {
                out.push(code_line(
                    line.to_string(),
                    index + 1,
                    numbers,
                    gutter,
                    options,
                ));
            }
        }
        (Some(syntax), Paint::On) => {
            let mut highlighter = HighlightLines::new(syntax, theme(&options.code_theme));
            for (index, line) in LinesWithEndings::from(code).enumerate() {
                let painted = match highlighter.highlight_line(line, syntaxes()) {
                    Ok(ranges) => ranges
                        .iter()
                        .map(|(style, text)| {
                            let c = style.foreground;
                            format!(
                                "\x1b[38;2;{};{};{}m{}{}",
                                c.r,
                                c.g,
                                c.b,
                                text.trim_end_matches('\n'),
                                super::palette::RESET
                            )
                        })
                        .collect::<String>(),
                    Err(_) => line.trim_end_matches('\n').to_string(),
                };
                out.push(code_line(painted, index + 1, numbers, gutter, options));
            }
        }
    }
    out
}

fn code_line(
    body: String,
    number: usize,
    numbers: bool,
    gutter: usize,
    options: &Options,
) -> String {
    let indent = " ".repeat(CODE_INDENT);
    if numbers {
        let label = options
            .paint
            .wrap(DIM_LINEN, &format!("{number:>gutter$} "));
        format!("{indent}{label}{body}")
    } else {
        format!("{indent}{body}")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Block {
    Paragraph(Vec<String>),
    Header {
        level: usize,
        text: String,
    },
    Code {
        language: Option<String>,
        body: String,
    },
    ListItem {
        indent: usize,
        marker: String,
        text: String,
    },
    Quote(String),
    Rule,
    Table(Vec<String>),
    Blank,
}

fn parse(input: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut lines = input.lines().peekable();
    let mut paragraph: Vec<String> = Vec::new();

    let flush = |paragraph: &mut Vec<String>, blocks: &mut Vec<Block>| {
        if !paragraph.is_empty() {
            blocks.push(Block::Paragraph(std::mem::take(paragraph)));
        }
    };

    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();

        if let Some(fence) = trimmed.strip_prefix("```") {
            flush(&mut paragraph, &mut blocks);
            let language = fence.trim();
            let language = (!language.is_empty()).then(|| language.to_string());
            let mut body = String::new();
            for line in lines.by_ref() {
                if line.trim_start().starts_with("```") {
                    break;
                }
                body.push_str(line);
                body.push('\n');
            }
            blocks.push(Block::Code { language, body });
            continue;
        }

        if trimmed.is_empty() {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Blank);
            continue;
        }

        if trimmed.len() >= 3
            && (trimmed.chars().all(|c| c == '-')
                || trimmed.chars().all(|c| c == '*')
                || trimmed.chars().all(|c| c == '_'))
        {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Rule);
            continue;
        }

        if let Some(rest) = header(trimmed) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(rest);
            continue;
        }

        if let Some(quoted) = trimmed.strip_prefix("> ").or(trimmed.strip_prefix(">")) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Quote(quoted.to_string()));
            continue;
        }

        if let Some(item) = list_item(line) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(item);
            continue;
        }

        if trimmed.starts_with('|') && trimmed.ends_with('|') {
            flush(&mut paragraph, &mut blocks);
            let mut rows = vec![trimmed.to_string()];
            while let Some(next) = lines.peek() {
                let next = next.trim();
                if next.starts_with('|') && next.ends_with('|') {
                    rows.push(next.to_string());
                    lines.next();
                } else {
                    break;
                }
            }
            blocks.push(Block::Table(rows));
            continue;
        }

        paragraph.push(line.to_string());
    }
    flush(&mut paragraph, &mut blocks);
    blocks
}

fn header(trimmed: &str) -> Option<Block> {
    let hashes = trimmed.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = trimmed[hashes..].strip_prefix(' ')?;
    Some(Block::Header {
        level: hashes,
        text: rest.trim().to_string(),
    })
}

fn list_item(line: &str) -> Option<Block> {
    let indent = line.len() - line.trim_start().len();
    let trimmed = line.trim_start();
    for marker in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(marker) {
            return Some(Block::ListItem {
                indent,
                marker: "*".to_string(),
                text: rest.to_string(),
            });
        }
    }
    let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
    if digits > 0
        && let Some(rest) = trimmed[digits..].strip_prefix(". ")
    {
        return Some(Block::ListItem {
            indent,
            marker: format!("{}.", &trimmed[..digits]),
            text: rest.to_string(),
        });
    }
    None
}

pub fn render(input: &str, options: &Options) -> Vec<String> {
    let mut out = Vec::new();
    let content_width = options.width.saturating_sub(layout::INDENT);
    for block in parse(input) {
        match block {
            Block::Blank => out.push(String::new()),
            Block::Paragraph(lines) => {
                let text = inline(&lines.join(" "));
                out.extend(layout::wrap_left(&text, layout::INDENT, options.width));
            }
            Block::Header { level, text } => {
                let text = inline(&text);
                let bar_width =
                    (content_width / level.max(1)).max(text.chars().count().min(content_width));
                out.push(
                    options
                        .paint
                        .wrap(LINEN, &layout::left_align(&text, layout::INDENT)),
                );
                out.push(options.paint.wrap(
                    YANKEES_BLUE,
                    &layout::left_align(&layout::rule('\u{2500}', bar_width), layout::INDENT),
                ));
            }
            Block::Code { language, body } => {
                out.extend(code_block(&body, language.as_deref(), options));
            }
            Block::ListItem {
                indent,
                marker,
                text,
            } => {
                let lead = layout::INDENT + indent;
                let text = inline(&text);
                let wrapped =
                    layout::wrap_left(&text, lead + marker.chars().count() + 1, options.width);
                let first = wrapped[0].trim_start();
                out.push(format!("{}{} {}", " ".repeat(lead), marker, first));
                out.extend(wrapped.into_iter().skip(1));
            }
            Block::Quote(text) => {
                let bar = options.paint.wrap(DIM_LINEN, "|");
                out.push(format!(
                    "{}{} {}",
                    " ".repeat(layout::INDENT),
                    bar,
                    options.paint.wrap(LINEN, &inline(&text))
                ));
            }
            Block::Rule => {
                out.push(options.paint.wrap(
                    YANKEES_BLUE,
                    &layout::left_align(&layout::rule('\u{2500}', content_width), layout::INDENT),
                ));
            }
            Block::Table(rows) => out.extend(table(&rows, options)),
        }
    }
    out
}

fn table(rows: &[String], options: &Options) -> Vec<String> {
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            row.trim_matches('|')
                .split('|')
                .map(|c| inline(c.trim()))
                .collect()
        })
        .collect();

    let delimiter = cells.iter().position(|row| {
        row.iter()
            .all(|c| !c.is_empty() && c.chars().all(|ch| ch == '-' || ch == ':') && c.contains('-'))
    });
    let aligns: Vec<Align> = delimiter
        .map(|index| cells[index].iter().map(|c| Align::of(c)).collect())
        .unwrap_or_default();

    let columns = cells.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![0usize; columns];
    for (index, row) in cells.iter().enumerate() {
        if Some(index) == delimiter {
            continue;
        }
        for (column, cell) in row.iter().enumerate() {
            widths[column] = widths[column].max(cell.chars().count());
        }
    }

    let mut out = Vec::new();
    for (index, row) in cells.iter().enumerate() {
        if Some(index) == delimiter {
            let divider: Vec<String> = widths.iter().map(|w| "\u{2500}".repeat(*w)).collect();
            out.push(options.paint.wrap(
                DIM_LINEN,
                &layout::left_align(&divider.join("\u{2500}\u{253c}\u{2500}"), layout::INDENT),
            ));
            continue;
        }
        let padded: Vec<String> = row
            .iter()
            .enumerate()
            .map(|(column, cell)| {
                let align = aligns.get(column).copied().unwrap_or(Align::Left);
                align.pad(cell, widths[column])
            })
            .collect();
        out.push(options.paint.wrap(
            LINEN,
            &layout::left_align(&padded.join(" \u{2502} "), layout::INDENT),
        ));
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Align {
    Left,
    Right,
    Center,
}

impl Align {
    fn of(delimiter: &str) -> Align {
        match (delimiter.starts_with(':'), delimiter.ends_with(':')) {
            (true, true) => Align::Center,
            (false, true) => Align::Right,
            _ => Align::Left,
        }
    }

    fn pad(self, text: &str, width: usize) -> String {
        let len = text.chars().count();
        let pad = width.saturating_sub(len);
        match self {
            Align::Left => format!("{text}{}", " ".repeat(pad)),
            Align::Right => format!("{}{text}", " ".repeat(pad)),
            Align::Center => {
                let left = pad / 2;
                format!("{}{text}{}", " ".repeat(left), " ".repeat(pad - left))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::palette::strip_ansi;
    use super::super::term;
    use super::*;

    fn options() -> Options {
        Options::new(72, Paint::On)
    }

    fn plain() -> Options {
        Options::new(72, Paint::Off)
    }

    fn rendered(input: &str, options: &Options) -> Vec<String> {
        render(input, options)
            .into_iter()
            .map(|l| strip_ansi(&l))
            .collect()
    }

    #[test]
    fn bold_and_italic_markers_are_stripped_not_rendered_as_weight() {
        assert_eq!(inline("a **bold** word"), "a bold word");
        assert_eq!(inline("an *italic* word"), "an italic word");
        assert_eq!(inline("__also bold__"), "also bold");
    }

    #[test]
    fn no_ansi_weight_codes_are_ever_emitted() {
        let out = render("**bold** and *italic* text", &options());
        for line in out {
            assert!(!line.contains("\x1b[1m"), "{line:?}");
            assert!(!line.contains("\x1b[3m"), "{line:?}");
        }
    }

    #[test]
    fn an_underscore_inside_a_word_is_not_an_italic_marker() {
        assert_eq!(inline("call read_file now"), "call read_file now");
    }

    #[test]
    fn inline_code_keeps_its_backticks() {
        assert_eq!(inline("run `cargo test` first"), "run `cargo test` first");
    }

    #[test]
    fn links_render_as_text_then_url_in_full() {
        assert_eq!(
            inline("see [the docs](https://example.com/x)"),
            "see the docs (https://example.com/x)"
        );
        assert!(!inline("[a](b)").contains("\x1b]8"));
    }

    #[test]
    fn a_bracket_that_is_not_a_link_is_left_alone() {
        assert_eq!(inline("array[0] and [note]"), "array[0] and [note]");
    }

    #[test]
    fn a_header_loses_its_hashes_and_gains_an_underline_bar() {
        let out = rendered("## Section title", &plain());
        assert_eq!(out[0], "  Section title");
        assert!(out[1].trim_start().chars().all(|c| c == '\u{2500}'));
    }

    #[test]
    fn deeper_headers_get_shorter_bars() {
        let h1 = rendered("# One", &plain());
        let h3 = rendered("### Three", &plain());
        assert!(h1[1].trim().chars().count() > h3[1].trim().chars().count());
    }

    #[test]
    fn all_six_header_levels_are_supported() {
        for level in 1..=6 {
            let input = format!("{} Title", "#".repeat(level));
            let out = rendered(&input, &plain());
            assert_eq!(out[0], "  Title", "level {level}");
        }
        assert_eq!(
            rendered("####### Seven", &plain())[0].trim(),
            "####### Seven"
        );
    }

    #[test]
    fn every_bullet_marker_renders_as_a_bullet() {
        for marker in ["-", "*", "+"] {
            let out = rendered(&format!("{marker} an item"), &plain());
            assert_eq!(out[0], "  * an item", "marker {marker}");
        }
    }

    #[test]
    fn numbered_lists_keep_their_numbers() {
        let out = rendered("1. first\n2. second", &plain());
        assert_eq!(out[0], "  1. first");
        assert_eq!(out[1], "  2. second");
    }

    #[test]
    fn nested_lists_indent_proportionally() {
        let out = rendered("- outer\n  - inner", &plain());
        let outer_indent = out[0].len() - out[0].trim_start().len();
        let inner_indent = out[1].len() - out[1].trim_start().len();
        assert!(inner_indent > outer_indent);
    }

    #[test]
    fn a_blockquote_gets_a_bar_prefix_at_indent_two() {
        let out = rendered("> quoted text", &plain());
        assert_eq!(out[0], "  | quoted text");
    }

    #[test]
    fn a_horizontal_rule_spans_the_content_width() {
        let out = rendered("---", &plain());
        let bar = out[0].trim_start();
        assert!(bar.chars().all(|c| c == '\u{2500}'));
        assert_eq!(bar.chars().count(), 70);
    }

    #[test]
    fn a_table_aligns_its_columns() {
        let input = "| name | count |\n|------|-------|\n| a | 1 |\n| longer | 22 |";
        let out = rendered(input, &plain());
        let widths: Vec<usize> = out.iter().map(|l| l.chars().count()).collect();
        assert!(widths.windows(2).all(|w| w[0] == w[1]), "{out:?}");
    }

    #[test]
    fn table_column_alignment_is_respected() {
        let input = "| l | r | c |\n|:--|--:|:-:|\n| a | b | c |";
        let out = rendered(input, &plain());
        let data = out.last().unwrap();
        assert!(data.contains(" b "), "{data:?}");
    }

    #[test]
    fn the_table_divider_uses_only_putty_safe_box_drawing() {
        let input = "| a | b |\n|---|---|\n| 1 | 2 |";
        for line in rendered(input, &plain()) {
            assert!(term::is_putty_safe(&line), "{line:?}");
        }
    }

    #[test]
    fn a_code_block_is_indented_four() {
        let out = rendered("```\nplain code\n```", &plain());
        assert_eq!(out[0], "    plain code");
    }

    #[test]
    fn an_unlabeled_fence_gets_no_highlighting() {
        let out = render("```\nlet x = 1;\n```", &options());
        assert!(!out[0].contains('\x1b'), "{:?}", out[0]);
    }

    #[test]
    fn a_labeled_fence_is_highlighted() {
        let out = render("```rust\nfn main() {}\n```", &options());
        assert!(out[0].contains('\x1b'), "{:?}", out[0]);
        assert_eq!(strip_ansi(&out[0]), "    fn main() {}");
    }

    #[test]
    fn an_unknown_language_falls_back_to_plain_text_rather_than_failing() {
        let out = render("```klingon\nnuqneH\n```", &options());
        assert_eq!(strip_ansi(&out[0]), "    nuqneH");
        assert!(!out[0].contains('\x1b'));
    }

    #[test]
    fn no_color_disables_highlighting_entirely() {
        let out = render("```rust\nfn main() {}\n```", &plain());
        assert!(!out[0].contains('\x1b'));
        assert_eq!(out[0], "    fn main() {}");
    }

    #[test]
    fn line_numbers_are_off_by_default_and_can_be_turned_on() {
        const { assert!(!DEFAULT_LINE_NUMBERS) };
        let mut opts = plain();
        let without = render("```\na\nb\n```", &opts);
        assert_eq!(without[0], "    a");

        opts.line_numbers = true;
        let with = render("```\na\nb\n```", &opts);
        assert_eq!(with[0], "    1 a");
        assert_eq!(with[1], "    2 b");
    }

    #[test]
    fn line_numbers_are_right_aligned_in_a_gutter_that_fits_the_largest() {
        let mut opts = plain();
        opts.line_numbers = true;
        let body: String = (1..=12).map(|i| format!("line {i}\n")).collect();
        let out = render(&format!("```\n{body}```"), &opts);
        assert_eq!(out[0], "     1 line 1");
        assert_eq!(out[11], "    12 line 12");
    }

    #[test]
    fn the_default_theme_exists_and_an_unknown_one_falls_back() {
        assert!(theme_names().contains(&DEFAULT_THEME));
        let fallback = theme("no-such-theme");
        let default = theme(DEFAULT_THEME);
        assert_eq!(fallback.name, default.name);
    }

    #[test]
    fn code_colors_are_the_theme_and_chrome_colors_are_the_brand() {
        let out = render("```rust\nlet x = 1;\n```", &options());
        let code = out.join("");
        assert!(!code.contains(&super::super::palette::PATRIOT_RED.escape()));
        assert!(!code.contains(&YANKEES_BLUE.escape()));

        let header = render("## Title", &options()).join("");
        assert!(header.contains(&YANKEES_BLUE.escape()));
    }

    #[test]
    fn a_realistic_agent_response_renders_end_to_end() {
        let input = "## Findings\n\nThe **parser** fails on empty input. See [the issue](https://example.com/1).\n\n- reproduces on `main`\n- not on `v0.1`\n\n```rust\nfn parse(s: &str) {}\n```\n\n> This is load-bearing.\n";
        let out = rendered(input, &plain());
        assert!(out.iter().any(|l| l == "  Findings"));
        assert!(out.iter().any(|l| l.contains("The parser fails")));
        let prose = out.join(" ");
        assert!(prose.contains("the issue") && prose.contains("(https://example.com/1)"));
        assert!(out.iter().any(|l| l == "  * reproduces on `main`"));
        assert!(out.iter().any(|l| l == "    fn parse(s: &str) {}"));
        assert!(out.iter().any(|l| l == "  | This is load-bearing."));
    }

    #[test]
    fn plain_prose_with_no_markup_is_wrapped_and_indented_only() {
        let out = rendered("just a sentence", &plain());
        assert_eq!(out, vec!["  just a sentence"]);
    }

    #[test]
    fn an_unterminated_code_fence_does_not_swallow_the_renderer() {
        let out = rendered("```rust\nfn main() {", &plain());
        assert_eq!(out[0], "    fn main() {");
    }

    #[test]
    fn brackets_the_model_never_closes_are_drawn_in_time_linear_in_their_length() {
        let within = std::time::Duration::from_secs(2);
        let ordinary = "[a](b) ".repeat(15_000);
        let started = std::time::Instant::now();
        let drawn = inline(&ordinary);
        let control = started.elapsed();
        assert!(drawn.starts_with("a (b) a (b)") && control < within, "the control failed: {} characters of ordinary links took {control:?}", ordinary.len());
        let mut slow = Vec::new();
        for (what, text) in [
            ("a run of [ with no ]", "[".repeat(100_000)),
            ("links opened with ]( that never close", "[a](".repeat(100_000)),
            ("a run of [ closed once at the very end", format!("{}]", "[".repeat(100_000))),
        ] {
            let started = std::time::Instant::now();
            let drawn = inline(&text);
            let took = started.elapsed();
            assert_eq!(drawn, text, "{what}: text that holds no link was drawn changed");
            if took >= within {
                slow.push(format!("{what}: {} characters took {took:?}, against {control:?} for ordinary links of the same size", text.len()));
            }
        }
        assert!(slow.is_empty(), "the terminal froze on model text while the operator's answer waited:\n{}", slow.join("\n"));
    }

    #[test]
    fn every_rendered_line_stays_within_the_terminal_width() {
        let long = "word ".repeat(200);
        for line in rendered(&long, &plain()) {
            assert!(line.chars().count() <= 72, "{line:?}");
        }
    }
}
