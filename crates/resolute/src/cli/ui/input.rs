use super::layout;
use super::palette::{LINEN, PATRIOT_RED, Paint};
use super::sanitize;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Backspace,
    Left,
    Right,
    Up,
    Down,
    Tab,
    Escape,
    Alt(char),
    Interrupt,
    EndOfFile,
    PasteStart,
    PasteEnd,
    Unbound,
}

#[derive(Clone, Debug, Default)]
pub struct Decoder {
    pending: Vec<u8>,
    after_a_carriage_return: bool,
}

impl Decoder {
    pub fn new() -> Decoder {
        Decoder::default()
    }

    pub fn is_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Key> {
        self.pending.extend_from_slice(bytes);
        let mut keys = Vec::new();
        while let Some(key) = self.take() {
            keys.push(key);
        }
        keys
    }

    pub fn flush_escape(&mut self) -> Option<Key> {
        if self.pending == [0x1b] {
            self.pending.clear();
            return Some(Key::Escape);
        }
        None
    }

    fn take(&mut self) -> Option<Key> {
        if self.pending.is_empty() {
            return None;
        }
        if self.pending[0] != b'\n' {
            self.after_a_carriage_return = false;
        }
        match self.pending[0] {
            0x03 => {
                self.pending.drain(..1);
                Some(Key::Interrupt)
            }
            0x04 => {
                self.pending.drain(..1);
                Some(Key::EndOfFile)
            }
            b'\n' if self.after_a_carriage_return => {
                self.pending.drain(..1);
                self.after_a_carriage_return = false;
                self.take()
            }
            b'\r' => {
                self.pending.drain(..1);
                self.after_a_carriage_return = true;
                Some(Key::Enter)
            }
            b'\n' => {
                self.pending.drain(..1);
                Some(Key::Enter)
            }
            b'\t' => {
                self.pending.drain(..1);
                Some(Key::Tab)
            }
            0x7f | 0x08 => {
                self.pending.drain(..1);
                Some(Key::Backspace)
            }
            0x1b => self.take_escape(),
            byte if byte < 0x20 => {
                self.pending.drain(..1);
                Some(Key::Unbound)
            }
            _ => self.take_char(),
        }
    }

    fn take_char(&mut self) -> Option<Key> {
        let len = utf8_len(self.pending[0]);
        if self.pending.len() < len {
            return None;
        }
        let bytes: Vec<u8> = self.pending.drain(..len).collect();
        match std::str::from_utf8(&bytes) {
            Ok(text) => text.chars().next().map(Key::Char),
            Err(_) => Some(Key::Unbound),
        }
    }

    fn take_escape(&mut self) -> Option<Key> {
        if self.pending.len() < 2 {
            return None;
        }
        match self.pending[1] {
            b'[' => self.take_csi(),
            b'O' => {
                if self.pending.len() < 3 {
                    return None;
                }
                self.pending.drain(..3);
                Some(Key::Unbound)
            }
            _ => {
                let len = utf8_len(self.pending[1]);
                if self.pending.len() < 1 + len {
                    return None;
                }
                let bytes: Vec<u8> = self.pending.drain(..1 + len).skip(1).collect();
                match std::str::from_utf8(&bytes) {
                    Ok(text) => text.chars().next().map(Key::Alt),
                    Err(_) => Some(Key::Unbound),
                }
            }
        }
    }

    fn take_csi(&mut self) -> Option<Key> {
        let end = self.pending[2..]
            .iter()
            .position(|b| b.is_ascii_alphabetic() || *b == b'~')?;
        let seq: Vec<u8> = self.pending.drain(..3 + end).collect();
        let body = &seq[2..];
        match body {
            b"A" => Some(Key::Up),
            b"B" => Some(Key::Down),
            b"C" => Some(Key::Right),
            b"D" => Some(Key::Left),
            b"200~" => Some(Key::PasteStart),
            b"201~" => Some(Key::PasteEnd),
            _ => Some(Key::Unbound),
        }
    }
}

fn utf8_len(first: u8) -> usize {
    match first {
        0x00..=0x7f => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => 1,
    }
}

#[derive(Clone, Debug, Default)]
pub struct Buffer {
    chars: Vec<char>,
    cursor: usize,
}

impl Buffer {
    pub fn new() -> Buffer {
        Buffer::default()
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.chars.is_empty()
    }

    pub fn clear(&mut self) {
        self.chars.clear();
        self.cursor = 0;
    }

    pub fn insert(&mut self, ch: char) {
        self.chars.insert(self.cursor, ch);
        self.cursor += 1;
    }

    pub fn insert_str(&mut self, text: &str) {
        for ch in text.chars() {
            self.insert(ch);
        }
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.chars.remove(self.cursor);
        }
    }

    pub fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn right(&mut self) {
        if self.cursor < self.chars.len() {
            self.cursor += 1;
        }
    }

    pub fn key(&mut self, key: &Key) -> bool {
        match key {
            Key::Char(ch) => {
                self.insert(*ch);
                true
            }
            Key::Backspace => {
                self.backspace();
                true
            }
            Key::Left => {
                self.left();
                true
            }
            Key::Right => {
                self.right();
                true
            }
            _ => false,
        }
    }
}

pub const PROMPT: &str = "> ";
pub const PROMPT_WIDTH: usize = 2;

pub fn field_rule(width: usize, paint: Paint) -> String {
    paint.wrap(
        super::palette::YANKEES_BLUE,
        &layout::rule('\u{2500}', width),
    )
}

pub fn redraw_line(buffer: &Buffer, paint: Paint, badge: Option<&str>) -> String {
    use super::term::ansi;
    use unicode_width::UnicodeWidthStr;
    let text = sanitize::fold_lookalikes(&buffer.text());
    let lead = match badge {
        Some(badge) => format!("{} ", paint.wrap(PATRIOT_RED, badge)),
        None => String::new(),
    };
    let mut out = format!(
        "{}{}{}{}{}",
        ansi::COLUMN_ZERO,
        ansi::CLEAR_TO_EOL,
        lead,
        paint.wrap(PATRIOT_RED, PROMPT),
        paint.wrap(LINEN, &text)
    );
    if buffer.cursor() < buffer.len() {
        let badge_width = badge.map(|b| super::palette::strip_ansi(b).width() + 1).unwrap_or(0);
        out.push_str(ansi::COLUMN_ZERO);
        let before: String = buffer.text().chars().take(buffer.cursor()).collect();
        let cursor_width = sanitize::fold_lookalikes(&before).width();
        out.push_str(&ansi::right(badge_width + PROMPT_WIDTH + cursor_width));
    }
    out
}

pub const FIELD_LINES: usize = 6;

pub fn erase_field() -> String {
    use super::term::ansi;
    let mut out = ansi::up(FIELD_LINES);
    for _ in 0..FIELD_LINES {
        out.push_str(ansi::CLEAR_LINE);
        out.push_str(&ansi::down(1));
    }
    out.push_str(&ansi::up(FIELD_LINES));
    out
}

pub const SESSION_ENDED: &str = "Session ended.";

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(bytes: &[u8]) -> Vec<Key> {
        Decoder::new().feed(bytes)
    }

    #[test]
    fn printable_characters_decode_to_themselves() {
        assert_eq!(
            keys(b"abc"),
            vec![Key::Char('a'), Key::Char('b'), Key::Char('c')]
        );
    }

    #[test]
    fn both_newline_conventions_are_enter() {
        assert_eq!(keys(b"\r"), vec![Key::Enter]);
        assert_eq!(keys(b"\n"), vec![Key::Enter]);
    }

    #[test]
    fn ctrl_c_and_ctrl_d_arrive_as_keys_not_signals() {
        assert_eq!(keys(b"\x03"), vec![Key::Interrupt]);
        assert_eq!(keys(b"\x04"), vec![Key::EndOfFile]);
    }

    #[test]
    fn backspace_accepts_both_bytes_terminals_send() {
        assert_eq!(keys(b"\x7f"), vec![Key::Backspace]);
        assert_eq!(keys(b"\x08"), vec![Key::Backspace]);
    }

    #[test]
    fn the_four_arrow_keys_decode() {
        assert_eq!(keys(b"\x1b[A"), vec![Key::Up]);
        assert_eq!(keys(b"\x1b[B"), vec![Key::Down]);
        assert_eq!(keys(b"\x1b[C"), vec![Key::Right]);
        assert_eq!(keys(b"\x1b[D"), vec![Key::Left]);
    }

    #[test]
    fn alt_m_decodes_in_both_cases() {
        assert_eq!(keys(b"\x1bm"), vec![Key::Alt('m')]);
        assert_eq!(keys(b"\x1bM"), vec![Key::Alt('M')]);
    }

    #[test]
    fn tab_is_its_own_key_and_not_an_arrow() {
        assert_eq!(keys(b"\t"), vec![Key::Tab]);
    }

    #[test]
    fn a_lone_escape_byte_stays_pending_until_flushed() {
        let mut decoder = Decoder::new();
        assert!(decoder.feed(b"\x1b").is_empty());
        assert!(decoder.is_pending());
        assert_eq!(decoder.flush_escape(), Some(Key::Escape));
        assert!(!decoder.is_pending());
    }

    #[test]
    fn an_escape_sequence_split_across_reads_still_decodes() {
        let mut decoder = Decoder::new();
        assert!(decoder.feed(b"\x1b").is_empty());
        assert!(decoder.feed(b"[").is_empty());
        assert_eq!(decoder.feed(b"A"), vec![Key::Up]);
    }

    #[test]
    fn flush_escape_does_not_fire_on_a_partial_sequence() {
        let mut decoder = Decoder::new();
        decoder.feed(b"\x1b[");
        assert_eq!(decoder.flush_escape(), None);
        assert_eq!(decoder.feed(b"B"), vec![Key::Down]);
    }

    #[test]
    fn an_unbound_sequence_is_swallowed_not_typed_into_the_prompt() {
        assert_eq!(keys(b"\x1b[3~"), vec![Key::Unbound]);
        assert_eq!(keys(b"\x1b[1;5C"), vec![Key::Unbound]);
    }

    #[test]
    fn bracketed_paste_markers_decode_to_their_own_keys() {
        assert_eq!(keys(b"\x1b[200~"), vec![Key::PasteStart]);
        assert_eq!(keys(b"\x1b[201~"), vec![Key::PasteEnd]);
    }

    #[test]
    fn a_paste_between_the_markers_decodes_as_its_characters() {
        let decoded = keys(b"\x1b[200~hi\x1b[201~");
        assert_eq!(
            decoded,
            vec![
                Key::PasteStart,
                Key::Char('h'),
                Key::Char('i'),
                Key::PasteEnd
            ]
        );
    }

    #[test]
    fn multibyte_utf8_split_across_reads_decodes_as_one_character() {
        let mut decoder = Decoder::new();
        let bytes = "é".as_bytes();
        assert!(decoder.feed(&bytes[..1]).is_empty());
        assert_eq!(decoder.feed(&bytes[1..]), vec![Key::Char('é')]);
    }

    #[test]
    fn a_malformed_byte_does_not_wedge_the_decoder() {
        let mut decoder = Decoder::new();
        decoder.feed(&[0x80]);
        assert_eq!(decoder.feed(b"a"), vec![Key::Char('a')]);
    }

    #[test]
    fn typing_appends_and_moves_the_cursor() {
        let mut buffer = Buffer::new();
        buffer.insert_str("hello");
        assert_eq!(buffer.text(), "hello");
        assert_eq!(buffer.cursor(), 5);
    }

    #[test]
    fn backspace_deletes_before_the_cursor() {
        let mut buffer = Buffer::new();
        buffer.insert_str("hello");
        buffer.backspace();
        assert_eq!(buffer.text(), "hell");
        assert_eq!(buffer.cursor(), 4);
    }

    #[test]
    fn backspace_at_the_start_is_a_no_op() {
        let mut buffer = Buffer::new();
        buffer.backspace();
        assert_eq!(buffer.text(), "");
        assert_eq!(buffer.cursor(), 0);
    }

    #[test]
    fn arrows_move_within_the_line_and_stop_at_the_ends() {
        let mut buffer = Buffer::new();
        buffer.insert_str("abc");
        buffer.left();
        buffer.left();
        assert_eq!(buffer.cursor(), 1);
        buffer.left();
        buffer.left();
        assert_eq!(buffer.cursor(), 0, "must not run past the start");
        for _ in 0..10 {
            buffer.right();
        }
        assert_eq!(buffer.cursor(), 3, "must not run past the end");
    }

    #[test]
    fn insertion_happens_at_the_cursor_not_the_end() {
        let mut buffer = Buffer::new();
        buffer.insert_str("ac");
        buffer.left();
        buffer.insert('b');
        assert_eq!(buffer.text(), "abc");
        assert_eq!(buffer.cursor(), 2);
    }

    #[test]
    fn the_cursor_is_a_character_index_so_multibyte_text_is_safe() {
        let mut buffer = Buffer::new();
        buffer.insert_str("café");
        buffer.left();
        buffer.insert('X');
        assert_eq!(buffer.text(), "cafXé");
    }

    #[test]
    fn the_buffer_only_claims_the_keys_that_are_its_own() {
        let mut buffer = Buffer::new();
        assert!(buffer.key(&Key::Char('x')));
        assert!(buffer.key(&Key::Left));
        assert!(!buffer.key(&Key::Enter));
        assert!(!buffer.key(&Key::Alt('m')));
        assert!(!buffer.key(&Key::Up));
    }

    #[test]
    fn the_redraw_clears_the_line_before_rewriting_it() {
        let mut buffer = Buffer::new();
        buffer.insert_str("hi");
        let out = redraw_line(&buffer, Paint::Off, None);
        assert!(out.starts_with("\r\x1b[K"));
        assert!(out.contains("> hi"));
    }

    #[test]
    fn the_redraw_repositions_the_cursor_only_when_it_is_not_at_the_end() {
        let mut buffer = Buffer::new();
        buffer.insert_str("hello");
        assert!(!redraw_line(&buffer, Paint::Off, None).contains("\x1b[7C"));
        buffer.left();
        assert!(redraw_line(&buffer, Paint::Off, None).contains("\x1b[6C"));
    }

    #[test]
    fn the_badge_is_counted_when_the_cursor_is_repositioned() {
        let mut buffer = Buffer::new();
        buffer.insert_str("hello");
        buffer.left();
        let badge = "[TELEMETRY ON]";
        let out = redraw_line(&buffer, Paint::Off, Some(badge));
        let column = badge.chars().count() + 1 + PROMPT_WIDTH + buffer.cursor();
        assert!(out.contains(&format!("\x1b[{column}C")), "{out:?}");
    }

    #[test]
    fn the_cursor_lands_after_a_character_that_is_drawn_wider_than_it_was_typed() {
        let mut plain = Buffer::new();
        plain.insert_str("ax");
        plain.left();
        assert!(redraw_line(&plain, Paint::Off, None).contains(&super::super::term::ansi::right(PROMPT_WIDTH + 1)), "the control failed: the cursor is not drawn before the last of two typed characters");
        let mut folded = Buffer::new();
        folded.insert('\u{2026}');
        folded.insert('x');
        folded.left();
        let out = redraw_line(&folded, Paint::Off, None);
        assert!(out.contains("> ...x"), "the control failed: the ellipsis is not drawn as three dots: {out:?}");
        assert!(out.ends_with(&super::super::term::ansi::right(PROMPT_WIDTH + 3)), "the cursor was drawn inside the three dots an ellipsis is shown as, not before the x: {out:?}");
    }

    #[test]
    fn typed_text_is_sanitized_on_the_way_to_the_terminal() {
        let mut buffer = Buffer::new();
        buffer.insert_str("say \u{201C}hi\u{201D}");
        let out = redraw_line(&buffer, Paint::Off, None);
        assert!(out.contains("say \"hi\""));
        assert!(!out.contains('\u{201C}'));
    }

    #[test]
    fn the_erase_returns_to_where_it_started() {
        let out = erase_field();
        let ups: usize = out.matches("\x1b[6A").count();
        let downs: usize = out.matches("\x1b[1B").count();
        assert_eq!(ups, 2);
        assert_eq!(downs, FIELD_LINES);
    }

    #[test]
    fn the_field_rules_span_the_width_in_yankees_blue() {
        use super::super::palette::{YANKEES_BLUE, visible_width};
        let rule = field_rule(40, Paint::On);
        assert_eq!(visible_width(&rule), 40);
        assert!(rule.contains(&YANKEES_BLUE.escape()));
    }
    #[test]
    fn cursor_columns_follow_rendered_badges_and_folded_text() {
        use super::super::term::ansi;
        for paint in [Paint::Off, Paint::On] {
            for (typed, badge, columns) in [
                ("ax", None, 3),
                ("\u{4E2D}x", None, 3),
                ("\u{2026}x", None, 5),
                ("ax", Some("\u{4E2D}"), 6),
                ("ax", Some("e\u{301}"), 5),
                ("ax", Some("\u{1b}[31m\u{4E2D}\u{1b}[0m"), 6),
            ] {
                let mut buffer = Buffer::new();
                buffer.insert_str(typed);
                buffer.left();
                let out = redraw_line(&buffer, paint, badge);
                assert!(out.ends_with(&ansi::right(columns)), "typed={typed:?} badge={badge:?} expected={columns} output={out:?}");
                if typed == "\u{4E2D}x" {
                    assert!(super::super::palette::strip_ansi(&out).contains("> ?x"));
                }
            }
        }
    }

}
