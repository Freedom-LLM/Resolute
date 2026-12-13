pub const INDENT: usize = 2;

pub const RIGHT_MARGIN: usize = 2;

pub fn right_align(text: &str, width: usize) -> String {
    let pad = width
        .saturating_sub(text.chars().count())
        .saturating_sub(RIGHT_MARGIN);
    format!("{}{}", " ".repeat(pad), text)
}

pub fn left_align(text: &str, indent: usize) -> String {
    format!("{}{}", " ".repeat(indent), text)
}

pub fn wrap_words(text: &str, max_len: usize) -> Vec<String> {
    if max_len == 0 {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let mut word = word;
        let mut left = word.chars().count();
        while left > max_len {
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            let split_at = word
                .char_indices()
                .nth(max_len)
                .map(|(i, _)| i)
                .unwrap_or(word.len());
            let (head, tail) = word.split_at(split_at);
            lines.push(head.to_string());
            word = tail;
            left -= max_len;
        }
        let candidate = if line.is_empty() {
            left
        } else {
            line.chars().count() + 1 + left
        };
        if candidate <= max_len {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        } else {
            lines.push(std::mem::take(&mut line));
            line.push_str(word);
        }
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

pub fn wrap_left(text: &str, indent: usize, width: usize) -> Vec<String> {
    let max_len = width.saturating_sub(indent).saturating_sub(1);
    wrap_words(text, max_len)
        .into_iter()
        .map(|line| left_align(&line, indent))
        .collect()
}

pub fn wrap_right(text: &str, width: usize) -> Vec<String> {
    let max_len = width.saturating_sub(4);
    wrap_words(text, max_len)
        .into_iter()
        .map(|line| right_align(&line, width))
        .collect()
}

pub fn center(text: &str, width: usize) -> String {
    let visible = super::palette::visible_width(text);
    let pad = width.saturating_sub(visible) / 2;
    format!("{}{}", " ".repeat(pad), text)
}

pub fn rule(ch: char, width: usize) -> String {
    ch.to_string().repeat(width)
}

pub fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    if max <= 3 {
        return ".".repeat(max);
    }
    let cut = text.char_indices().nth(max - 3).map_or(text.len(), |(at, _)| at);
    let keep = &text[..super::sanitize::cluster_start_at_or_before(text, cut)];
    format!("{keep}...")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn right_alignment_leaves_the_margin_clear() {
        let line = right_align("hello", 20);
        assert_eq!(line.chars().count(), 18);
        assert!(line.ends_with("hello"));
        assert_eq!(&line[..13], " ".repeat(13));
    }

    #[test]
    fn a_line_too_wide_to_align_keeps_all_of_its_text() {
        let long = "x".repeat(40);
        assert_eq!(right_align(&long, 20), long);
    }

    #[test]
    fn left_alignment_indents_by_two() {
        assert_eq!(left_align("agent output", INDENT), "  agent output");
    }

    #[test]
    fn wrapping_breaks_on_words_and_never_exceeds_the_width() {
        let text = "the quick brown fox jumps over the lazy dog again and again";
        let lines = wrap_left(text, INDENT, 24);
        assert!(lines.len() > 1);
        for line in &lines {
            assert!(line.chars().count() <= 24, "{line:?}");
            assert!(line.starts_with("  "));
        }
        let rejoined: String = lines
            .iter()
            .map(|l| l.trim_start())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(rejoined, text);
    }

    #[test]
    fn one_long_unbreakable_word_is_chopped_in_time_linear_in_its_length() {
        let within = std::time::Duration::from_secs(2);
        let ordinary = "word ".repeat(400_000);
        let started = std::time::Instant::now();
        let control = wrap_words(&ordinary, 69);
        let ordinary_took = started.elapsed();
        assert!(control.len() > 1000 && ordinary_took < within, "the control failed: {} characters of ordinary words took {ordinary_took:?}", ordinary.len());
        let word = "a".repeat(2_000_000);
        let started = std::time::Instant::now();
        let lines = wrap_words(&word, 69);
        let took = started.elapsed();
        assert_eq!(lines.concat(), word, "the chopped word lost or gained text");
        assert!(lines.iter().all(|line| line.chars().count() <= 69), "a chopped piece overflows the width");
        assert!(took < within, "one unbreakable word of {} characters took {took:?} to wrap, against {ordinary_took:?} for ordinary words of the same size; the terminal froze while the operator's answer waited", word.len());
    }

    #[test]
    fn an_unbreakable_word_is_chopped_rather_than_allowed_to_overflow() {
        let url = format!("https://example.com/{}", "a".repeat(90));
        let lines = wrap_left(&url, INDENT, 40);
        for line in &lines {
            assert!(line.chars().count() <= 40, "{line:?}");
        }
        let rejoined: String = lines.iter().map(|l| l.trim_start()).collect();
        assert_eq!(rejoined, url);
    }

    #[test]
    fn right_wrapped_lines_are_each_right_aligned() {
        let lines = wrap_right("one two three four five six seven eight", 30);
        assert!(lines.len() > 1);
        for line in &lines {
            assert!(line.starts_with(' '), "{line:?}");
            assert!(!line.ends_with(' '), "{line:?}");
        }
    }

    #[test]
    fn wrapping_an_empty_string_yields_one_empty_line_not_zero() {
        assert_eq!(wrap_left("", INDENT, 40).len(), 1);
        assert_eq!(wrap_right("", 40).len(), 1);
    }

    #[test]
    fn centering_measures_visible_width_not_bytes() {
        use super::super::palette::{LINEN, Paint};
        let painted = Paint::On.wrap(LINEN, "RESOLUTE");
        let plain_pad = center("RESOLUTE", 40).len() - "RESOLUTE".len();
        let painted_pad = center(&painted, 40).len() - painted.len();
        assert_eq!(plain_pad, painted_pad);
        assert_eq!(plain_pad, 16);
    }

    #[test]
    fn a_rule_spans_exactly_the_width() {
        assert_eq!(rule('=', 12).chars().count(), 12);
        assert_eq!(
            rule('\u{2500}', 5),
            "\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}"
        );
    }

    #[test]
    fn truncation_marks_the_cut() {
        assert_eq!(truncate("short", 10), "short");
        assert_eq!(truncate("truncate me please", 11), "truncate...");
        assert_eq!(truncate("truncate me please", 11).chars().count(), 11);
    }

    #[test]
    fn truncating_to_almost_nothing_does_not_panic() {
        assert_eq!(truncate("abcdef", 2), "..");
        assert_eq!(truncate("abcdef", 0), "");
    }

    #[test]
    fn a_zero_width_terminal_does_not_panic_anywhere() {
        assert_eq!(right_align("x", 0), "x");
        assert_eq!(rule('-', 0), "");
        assert_eq!(center("x", 0), "x");
        assert_eq!(wrap_left("some text", INDENT, 0).len(), 1);
    }
}
