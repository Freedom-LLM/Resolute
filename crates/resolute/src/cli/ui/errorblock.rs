use super::layout;
use super::palette::{LINEN, PATRIOT_RED, Paint};

pub const BORDER: char = '=';

const FRAME: usize = 4;

pub fn render(message: &str, width: usize, paint: Paint) -> Vec<String> {
    let inner = width.saturating_sub(FRAME);
    let border = paint.wrap(PATRIOT_RED, &layout::rule(BORDER, width));
    let bar = paint.wrap(PATRIOT_RED, "|");

    let mut out = vec![border.clone()];
    let shown = super::sanitize::for_display(message);
    let laid_out: Vec<String> = shown
        .lines()
        .flat_map(|line| layout::wrap_words(line, inner))
        .collect();
    for text in &laid_out {
        let pad = inner.saturating_sub(text.chars().count());
        let left = pad / 2;
        let right = pad - left;
        out.push(format!(
            "{bar} {} {bar}",
            paint.wrap(
                LINEN,
                &format!("{}{}{}", " ".repeat(left), text, " ".repeat(right))
            )
        ));
    }
    if laid_out.is_empty() {
        out.push(format!(
            "{bar} {} {bar}",
            paint.wrap(LINEN, &" ".repeat(inner))
        ));
    }
    out.push(border);
    out
}

pub fn label(message: &str) -> String {
    format!("Error: {message}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_message_in_wide_characters_keeps_the_box_its_width() {
        let rows = super::render("\u{8fde}\u{63a5}\u{5931}\u{8d25} \u{1f525} timeout", 40, super::Paint::Off);
        for row in &rows {
            assert_eq!(unicode_width::UnicodeWidthStr::width(row.as_str()), 40, "a row tore the box: {row:?}");
        }
    }
    use super::super::palette::{strip_ansi, visible_width};
    use super::*;

    #[test]
    fn the_block_is_three_lines_bordered_top_and_bottom() {
        let lines = render("connection refused", 60, Paint::Off);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], lines[2]);
        assert!(lines[0].chars().all(|c| c == BORDER));
    }

    #[test]
    fn every_line_is_exactly_the_terminal_width() {
        for width in [40, 60, 80, 120] {
            for line in render("timeout after 30s", width, Paint::On) {
                assert_eq!(visible_width(&line), width, "at width {width}");
            }
        }
    }

    #[test]
    fn the_message_is_centered_between_the_side_borders() {
        let lines = render("boom", 24, Paint::Off);
        assert_eq!(lines[1], "| ".to_string() + "        boom        " + " |");
        assert_eq!(lines[1].chars().count(), 24);
    }

    #[test]
    fn a_multi_line_message_keeps_every_line() {
        let message =
            crate::sandbox::catastrophic::hard_blocked_message("rm -rf /", "Recursive delete root");
        let lines = render(&message, 100, Paint::Off);
        assert!(lines.len() >= message.lines().count() + 2, "{lines:#?}");
        let body = lines[1..lines.len() - 1]
            .join("\n")
            .replace('|', "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(body.contains("rm -rf /"), "{body}");
        assert!(
            body.contains("Pattern matched: Recursive delete root"),
            "{body}"
        );
        assert!(body.contains("Use a direct shell"), "{body}");
        for line in &lines {
            assert_eq!(line.chars().count(), 100, "{line}");
        }
    }

    #[test]
    fn a_single_line_message_is_still_three_lines() {
        assert_eq!(render("boom", 24, Paint::Off).len(), 3);
    }

    #[test]
    fn a_message_wider_than_the_box_is_carried_on_as_many_lines_as_it_needs() {
        let said = "The endpoint answered 307 and nothing was sent there because \
                    where a request goes is your decision and not the answer's.";
        let lines = render(said, 40, Paint::Off);
        let body = lines[1..lines.len() - 1]
            .join(" ")
            .replace('|', "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(
            body,
            said.split_whitespace().collect::<Vec<_>>().join(" "),
            "a sentence an operator has to act on lost its end to the width of \
             the box: {lines:#?}"
        );
        for line in &lines {
            assert_eq!(line.chars().count(), 40, "{line}");
        }
    }

    #[test]
    fn a_word_too_long_for_the_box_is_broken_rather_than_dropped() {
        let long = "a".repeat(200);
        let lines = render(&long, 40, Paint::Off);
        let carried: usize = lines[1..lines.len() - 1]
            .iter()
            .map(|line| line.matches('a').count())
            .sum();
        assert_eq!(carried, 200, "{lines:#?}");
        for line in &lines {
            assert_eq!(line.chars().count(), 40, "{line}");
        }
    }

    #[test]
    fn the_borders_are_red_and_the_text_is_white() {
        let lines = render("unauthorized", 40, Paint::On);
        assert!(lines[0].contains(&PATRIOT_RED.escape()));
        assert!(!lines[0].contains(&LINEN.escape()));
        assert!(lines[1].contains(&LINEN.escape()));
        assert!(lines[1].contains(&PATRIOT_RED.escape()));
        let visible = strip_ansi(&lines[1]);
        assert!(visible.starts_with("| ") && visible.ends_with(" |"));
        assert_eq!(visible.trim_matches(['|', ' ']), "unauthorized");
    }

    #[test]
    fn no_color_produces_a_readable_block_with_no_escapes() {
        for line in render("no color here", 40, Paint::Off) {
            assert!(!line.contains('\x1b'));
        }
    }

    #[test]
    fn a_terminal_narrower_than_the_frame_does_not_panic() {
        for width in [0, 1, 3, 4, 5] {
            let lines = render("x", width, Paint::Off);
            assert_eq!(lines.len(), 3, "at width {width}");
        }
    }

    #[test]
    fn the_label_matches_the_non_interactive_prefix() {
        assert_eq!(label("host unreachable"), "Error: host unreachable");
        assert!(label("x").starts_with(crate::cli::ERROR_PREFIX));
    }

    #[test]
    fn the_block_draws_only_in_characters_courier_new_has() {
        let lines = render("provider returned 502", 50, Paint::On);
        for line in &lines {
            assert!(strip_ansi(line).is_ascii(), "{line:?}");
        }
    }
}
