use unicode_normalization::UnicodeNormalization;

pub static REPLACEMENTS: &[(char, &str)] = &[
    ('\u{2010}', "-"),
    ('\u{2011}', "-"),
    ('\u{2012}', "-"),
    ('\u{2013}', "-"),
    ('\u{2014}', "-"),
    ('\u{2015}', "-"),
    ('\u{2018}', "'"),
    ('\u{2019}', "'"),
    ('\u{201A}', "'"),
    ('\u{201B}', "'"),
    ('\u{201C}', "\""),
    ('\u{201D}', "\""),
    ('\u{201E}', "\""),
    ('\u{201F}', "\""),
    ('\u{2026}', "..."),
    ('\u{00A0}', " "),
    ('\u{202F}', " "),
    ('\u{2002}', " "),
    ('\u{2003}', " "),
    ('\u{2004}', " "),
    ('\u{2005}', " "),
    ('\u{2006}', " "),
    ('\u{2007}', " "),
    ('\u{2008}', " "),
    ('\u{2009}', " "),
    ('\u{200A}', " "),
    ('\u{2022}', "*"),
    ('\u{00B7}', "*"),
    ('\u{2212}', "-"),
    ('\u{2032}', "'"),
    ('\u{2033}', "\""),
];

fn replacement(ch: char) -> Option<&'static str> {
    REPLACEMENTS
        .iter()
        .find(|(from, _)| *from == ch)
        .map(|(_, to)| *to)
}

pub fn moves_the_cursor(ch: char) -> bool {
    ch.is_control() && ch != '\n' && ch != '\t'
}

pub fn first_cursor_mover(text: &str) -> Option<String> {
    let ch = text.chars().find(|c| moves_the_cursor(*c))?;
    Some(match ch {
        '\u{1b}' => "an escape character (U+001B)".to_string(),
        '\r' => "a carriage return (U+000D)".to_string(),
        '\u{7f}' => "a delete character (U+007F)".to_string(),
        other => format!("a control character (U+{:04X})", other as u32),
    })
}

pub fn strip_control(text: &str) -> String {
    super::palette::strip_ansi(text)
        .chars()
        .map(|c| match c {
            '\t' => ' ',
            '\n' => c,
            c if c.is_control() || reorders_or_hides(c) => '?',
            c => c,
        })
        .collect()
}

pub fn reorders_or_hides(c: char) -> bool {
    matches!(
        c,
        '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206f}'
            | '\u{feff}'
            | '\u{061c}'
    )
}

pub fn extends_a_cluster(c: char) -> bool {
    unicode_normalization::char::is_combining_mark(c)
        || c == '\u{200D}'
        || ('\u{FE00}'..='\u{FE0F}').contains(&c)
        || ('\u{1F3FB}'..='\u{1F3FF}').contains(&c)
        || ('\u{E0020}'..='\u{E007F}').contains(&c)
}

fn regional_indicator(c: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&c)
}

fn virama(c: char) -> bool {
    matches!(
        c,
        '\u{094D}' | '\u{09CD}' | '\u{0A4D}' | '\u{0ACD}' | '\u{0B4D}' | '\u{0BCD}' | '\u{0C4D}'
            | '\u{0CCD}' | '\u{0D4D}' | '\u{0DCA}' | '\u{1039}' | '\u{17D2}' | '\u{1A60}' | '\u{A8C4}'
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Jamo {
    Leading,
    Vowel,
    Trailing,
    SyllableOpen,
    SyllableClosed,
}

fn jamo(c: char) -> Option<Jamo> {
    match c {
        '\u{1100}'..='\u{115F}' | '\u{A960}'..='\u{A97C}' => Some(Jamo::Leading),
        '\u{1160}'..='\u{11A7}' | '\u{D7B0}'..='\u{D7C6}' => Some(Jamo::Vowel),
        '\u{11A8}'..='\u{11FF}' | '\u{D7CB}'..='\u{D7FB}' => Some(Jamo::Trailing),
        '\u{AC00}'..='\u{D7A3}' if (c as u32 - 0xAC00).is_multiple_of(28) => Some(Jamo::SyllableOpen),
        '\u{AC00}'..='\u{D7A3}' => Some(Jamo::SyllableClosed),
        _ => None,
    }
}

fn joins(before: &str, next: char) -> bool {
    let Some(last) = before.chars().next_back() else {
        return false;
    };
    if extends_a_cluster(next) || last == '\u{200D}' || (last == '\r' && next == '\n') {
        return true;
    }
    if regional_indicator(next) && regional_indicator(last) {
        return before.chars().rev().take_while(|c| regional_indicator(*c)).count() % 2 == 1;
    }
    if virama(last) && next.is_alphabetic() {
        return true;
    }
    matches!(
        (jamo(last), jamo(next)),
        (Some(Jamo::Leading), Some(Jamo::Leading | Jamo::Vowel | Jamo::SyllableOpen | Jamo::SyllableClosed))
            | (Some(Jamo::Vowel | Jamo::SyllableOpen), Some(Jamo::Vowel | Jamo::Trailing))
            | (Some(Jamo::Trailing | Jamo::SyllableClosed), Some(Jamo::Trailing))
    )
}

pub fn cluster_start_at_or_before(text: &str, at: usize) -> usize {
    let mut end = at.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    loop {
        let next = text[end..].chars().next();
        let before = text[..end].chars().next_back();
        let inside = next.is_some_and(|next| joins(&text[..end], next));
        match (inside, before) {
            (true, Some(before)) => end -= before.len_utf8(),
            _ => return end,
        }
    }
}

pub fn cluster_start_at_or_after(text: &str, at: usize) -> usize {
    let mut start = at.min(text.len());
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    loop {
        let next = text[start..].chars().next();
        let inside = next.is_some_and(|next| joins(&text[..start], next));
        match (inside, next) {
            (true, Some(next)) => start += next.len_utf8(),
            _ => return start,
        }
    }
}

fn without_commands(text: &str) -> String {
    super::palette::strip_ansi(text)
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

pub fn for_display(text: &str) -> String {
    fold_lookalikes(&without_commands(text))
}

pub fn for_approval(text: &str) -> String {
    fold_keeping_names_apart(&without_commands(text))
}

pub fn fold_lookalikes(text: &str) -> String {
    fold_with(text, |_, out| out.push('?'))
}

fn fold_keeping_names_apart(text: &str) -> String {
    fold_with(text, |ch, out| out.push_str(&format!("\\u{{{:04X}}}", ch as u32)))
}

fn fold_with(text: &str, no_ascii_form: impl Fn(char, &mut String)) -> String {
    if text.is_ascii() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_ascii() {
            out.push(ch);
        } else if let Some(ascii) = replacement(ch) {
            out.push_str(ascii);
        } else {
            let decomposed: String = ch.nfkd().filter(char::is_ascii).collect();
            if decomposed.is_empty() {
                no_ascii_form(ch, &mut out);
            } else {
                out.push_str(&decomposed);
            }
        }
    }
    out
}

pub fn is_clean(text: &str) -> bool {
    text.is_ascii()
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_cut_never_splits_a_joined_emoji_or_a_vowel_sign() {
        let family = "ab\u{1F469}\u{200D}\u{1F469}\u{200D}\u{1F467}cd";
        for at in 2..=family.len() - 2 {
            let end = cluster_start_at_or_before(family, at);
            assert!(end == 2 || end == family.len() - 2, "a cut at {at} landed inside the family at {end}");
            let start = cluster_start_at_or_after(family, at);
            assert!(start == 2 || start == family.len() - 2, "a tail from {at} began inside the family at {start}");
        }
        let hindi = "\u{0915}\u{093F}x";
        assert_eq!(cluster_start_at_or_before(hindi, 3), 0, "the vowel sign was cut from its consonant");
        assert_eq!(cluster_start_at_or_before("plain", 3), 3, "the control failed: plain text moved");
        let syllables = "\u{0915}\u{093F}\u{0915}\u{093F}\u{0915}\u{093F}";
        assert_eq!(super::super::layout::truncate(syllables, 5), "\u{0915}\u{093F}...", "the control failed: a cut between clusters moved");
        assert_eq!(super::super::layout::truncate(syllables, 4), "...", "a truncation kept a consonant without its vowel sign");
    }

    #[test]
    fn a_cut_never_splits_a_flag_a_conjunct_a_line_break_or_a_hangul_syllable() {
        for whole in ["\u{1F1FA}\u{1F1F8}", "\u{0915}\u{094D}\u{0937}", "\r\n", "\u{1112}\u{1161}\u{11AB}", "\u{D55C}\u{11AB}"] {
            let text = format!("ab{whole}cd");
            for at in (3..text.len() - 2).filter(|at| text.is_char_boundary(*at)) {
                assert_eq!(cluster_start_at_or_before(&text, at), 2, "a cut at {at} landed inside {whole:?}");
                assert_eq!(cluster_start_at_or_after(&text, at), text.len() - 2, "a tail from {at} began inside {whole:?}");
            }
        }
        let flags = "\u{1F1FA}\u{1F1F8}\u{1F1EB}\u{1F1F7}";
        assert_eq!(cluster_start_at_or_before(flags, 8), 8, "the control failed: the cut between two flags moved");
        assert_eq!(cluster_start_at_or_before(flags, 12), 8, "a cut inside the second flag kept half of it");
        assert_eq!(cluster_start_at_or_after(flags, 4), 8, "a tail from inside the first flag began inside it");
    }

    use super::*;

    #[test]
    fn ascii_passes_through_untouched() {
        let line = "fn main() { println!(\"hello\"); }";
        assert_eq!(fold_lookalikes(line), line);
        assert!(is_clean(line));
    }

    #[test]
    fn every_dash_in_the_declared_range_becomes_a_hyphen() {
        for ch in '\u{2010}'..='\u{2015}' {
            assert_eq!(fold_lookalikes(&ch.to_string()), "-", "U+{:04X}", ch as u32);
        }
        assert_eq!(fold_lookalikes("\u{2212}"), "-");
    }

    #[test]
    fn single_quotes_and_double_quotes_map_to_their_own_kind() {
        assert_eq!(fold_lookalikes("\u{2018}word\u{2019}"), "'word'");
        assert_eq!(fold_lookalikes("\u{201C}word\u{201D}"), "\"word\"");
        assert_eq!(fold_lookalikes("\u{201A}"), "'");
        assert_eq!(fold_lookalikes("\u{201E}"), "\"");
    }

    #[test]
    fn the_ellipsis_becomes_three_dots_not_one() {
        assert_eq!(fold_lookalikes("wait\u{2026}"), "wait...");
    }

    #[test]
    fn every_exotic_space_becomes_a_plain_space() {
        for ch in ['\u{00A0}', '\u{202F}', '\u{2002}', '\u{2009}', '\u{200A}'] {
            assert_eq!(fold_lookalikes(&ch.to_string()), " ", "U+{:04X}", ch as u32);
        }
    }

    #[test]
    fn bullets_become_asterisks() {
        assert_eq!(fold_lookalikes("\u{2022} item"), "* item");
        assert_eq!(fold_lookalikes("\u{00B7}"), "*");
    }

    #[test]
    fn accented_letters_decompose_to_their_base_letter() {
        assert_eq!(fold_lookalikes("café"), "cafe");
        assert_eq!(fold_lookalikes("naïve"), "naive");
    }

    #[test]
    fn compatibility_forms_decompose_rather_than_becoming_question_marks() {
        assert_eq!(fold_lookalikes("\u{FB01}le"), "file");
        assert_eq!(fold_lookalikes("x\u{00B2}"), "x2");
    }

    #[test]
    fn an_undecomposable_character_becomes_a_visible_question_mark() {
        assert_eq!(fold_lookalikes("\u{4E2D}"), "?");
        assert_eq!(fold_lookalikes("\u{1F600}"), "?");
    }

    #[test]
    fn two_approval_names_differing_only_in_a_character_without_an_ascii_form_render_differently() {
        let first = for_approval("\u{0444}\u{0430}.txt");
        let second = for_approval("\u{0444}\u{0435}.txt");
        assert_ne!(first, second, "two names differing only in their second character rendered alike in an approval");
        assert_eq!(for_approval("\u{0444}.txt"), "\\u{0444}.txt");
        assert_eq!(for_approval("\u{0444}\u{0430}\u{0439}\u{043B}.txt"), "\\u{0444}\\u{0430}\\u{0439}\\u{043B}.txt", "a name was not escaped character by character");
        assert_eq!(for_approval("\u{1F600}"), "\\u{1F600}");
        assert!(first.is_ascii() && second.is_ascii(), "{first:?} {second:?}");
        assert_eq!(for_approval("caf\u{00E9} \u{2014} x"), "cafe - x", "a character with an ASCII form was escaped instead of folded");
    }

    #[test]
    fn output_is_always_pure_ascii() {
        for input in [
            "café \u{2014} \u{201C}quoted\u{201D}\u{2026}",
            "\u{4E2D}\u{6587} mixed with ASCII",
            "\u{1F680} emoji \u{2022} bullet",
        ] {
            let out = fold_lookalikes(input);
            assert!(out.is_ascii(), "{input:?} produced {out:?}");
        }
    }

    #[test]
    fn a_realistic_model_line_survives_legibly() {
        let model_output =
            "The function\u{2019}s return type \u{2014} an Option\u{2026} \u{2022} see docs";
        assert_eq!(
            fold_lookalikes(model_output),
            "The function's return type - an Option... * see docs"
        );
    }

    #[test]
    fn the_replacement_table_has_no_duplicate_sources() {
        let mut seen: Vec<char> = REPLACEMENTS.iter().map(|(from, _)| *from).collect();
        let before = seen.len();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), before);
    }

    #[test]
    fn every_replacement_target_is_itself_ascii() {
        for (from, to) in REPLACEMENTS {
            assert!(to.is_ascii(), "U+{:04X} maps to non-ASCII", *from as u32);
        }
    }
}

#[cfg(test)]
mod display_tests {
    use super::*;

    #[test]
    fn text_a_terminal_would_obey_is_not_passed_through() {
        for command in [
            "\u{1b}[2J",
            "\u{1b}[31m",
            "\u{1b}]0;title\u{7}",
            "\u{7}",
            "\r",
            "\u{8}",
            "\u{1b}[6n",
        ] {
            let shown = for_display(&format!("before{command}after"));
            assert!(
                !shown.contains('\u{1b}') && !shown.contains('\u{7}'),
                "an escape or a bell reached the terminal in {shown:?}"
            );
            assert_eq!(
                shown, "beforeafter",
                "what a terminal would have obeyed left something on the screen \
                 that is neither the words around it nor nothing"
            );
        }
    }

    #[test]
    fn the_shape_of_a_code_block_survives() {
        let block = "fn main() {\n\tlet x = 1;\n\treturn x;\n}";
        assert_eq!(
            for_display(block),
            block,
            "indentation or line breaks a model wrote were changed, so code an \
             operator copies is not the code they were shown"
        );
    }

    #[test]
    fn a_look_alike_is_still_folded() {
        assert_eq!(for_display("\u{2018}word\u{2019}"), "'word'");
    }

    #[test]
    fn ordinary_text_is_untouched() {
        let line = "The pricing table is ready for review.";
        assert_eq!(for_display(line), line);
    }
}
