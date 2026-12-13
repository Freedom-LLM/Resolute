#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub name: &'static str,
    pub hex: &'static str,
    pub rgb: (u8, u8, u8),
}

pub const YANKEES_BLUE: Color = Color {
    name: "Yankees Blue",
    hex: "#10263E",
    rgb: (16, 38, 62),
};

pub const PATRIOT_RED: Color = Color {
    name: "Patriot Red",
    hex: "#771012",
    rgb: (119, 16, 18),
};

pub const LINEN: Color = Color {
    name: "Linen",
    hex: "#F2EBE1",
    rgb: (242, 235, 225),
};

pub const DIM_LINEN: Color = Color {
    name: "Dim Linen",
    hex: "#B4ACA2",
    rgb: (180, 172, 162),
};

pub static BRAND: &[Color] = &[YANKEES_BLUE, PATRIOT_RED, LINEN, DIM_LINEN];

pub const RESET: &str = "\x1b[0m";

impl Color {
    pub fn escape(self) -> String {
        let (r, g, b) = self.rgb;
        format!("\x1b[38;2;{r};{g};{b}m")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    On,
    Off,
}

pub const NO_COLOR_VAR: &str = "NO_COLOR";

impl Paint {
    pub fn from_no_color(no_color: bool) -> Paint {
        if no_color || no_color_in_env() {
            Paint::Off
        } else {
            Paint::On
        }
    }
}

fn no_color_in_env() -> bool {
    std::env::var_os(NO_COLOR_VAR).is_some_and(|value| !value.is_empty())
}

impl Paint {
    pub fn wrap(self, color: Color, text: &str) -> String {
        match self {
            Paint::Off => text.to_string(),
            Paint::On => format!("{}{}{}", color.escape(), text, RESET),
        }
    }

    pub fn wrap_char(self, color: Color, ch: char) -> String {
        match self {
            Paint::Off => ch.to_string(),
            Paint::On => format!("{}{}{}", color.escape(), ch, RESET),
        }
    }
}

#[cfg(test)]
mod no_color_tests {
    use super::*;

    #[test]
    fn no_color_turns_color_off_whatever_its_value_and_the_flag_still_wins() {
        let restore = std::env::var_os(NO_COLOR_VAR);
        unsafe { std::env::remove_var(NO_COLOR_VAR) };
        assert_eq!(Paint::from_no_color(false), Paint::On, "unset means color");
        assert_eq!(
            Paint::from_no_color(true),
            Paint::Off,
            "the flag still works"
        );

        for value in ["1", "0", "true", "false", "yes"] {
            unsafe { std::env::set_var(NO_COLOR_VAR, value) };
            assert_eq!(
                Paint::from_no_color(false),
                Paint::Off,
                "NO_COLOR={value} did not disable color"
            );
        }

        unsafe { std::env::set_var(NO_COLOR_VAR, "") };
        assert_eq!(Paint::from_no_color(false), Paint::On, "empty means unset");

        match restore {
            Some(value) => unsafe { std::env::set_var(NO_COLOR_VAR, value) },
            None => unsafe { std::env::remove_var(NO_COLOR_VAR) },
        }
    }
}

fn skip_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match chars.peek() {
        Some('[') => {
            chars.next();
            while chars.peek().is_some_and(|c| ('\x20'..='\x3f').contains(c)) {
                chars.next();
            }
            if chars.peek().is_some_and(|c| ('\x40'..='\x7e').contains(c)) {
                chars.next();
            }
        }
        Some(']') => {
            chars.next();
            while let Some(&c) = chars.peek() {
                if c == '\n' {
                    break;
                }
                chars.next();
                if c == '\x07' {
                    break;
                }
                if c == '\x1b' && chars.peek() == Some(&'\\') {
                    chars.next();
                    break;
                }
            }
        }
        _ => {}
    }
}

pub fn visible_width(text: &str) -> usize {
    let mut width = 0usize;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            skip_escape(&mut chars);
            continue;
        }
        width += 1;
    }
    width
}

pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            skip_escape(&mut chars);
            continue;
        }
        out.push(ch);
    }
    out
}

#[derive(Debug, Default)]
pub struct ColorStripper {
    held: Vec<u8>,
}

impl ColorStripper {
    pub fn pass(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            if self.held.is_empty() {
                if byte == 0x1b {
                    self.held.push(byte);
                } else {
                    out.push(byte);
                }
                continue;
            }
            self.held.push(byte);
            if self.held.len() == 2 {
                if byte != b'[' {
                    out.append(&mut self.held);
                }
                continue;
            }
            if (0x40..=0x7e).contains(&byte) {
                if byte == b'm' {
                    self.held.clear();
                } else {
                    out.append(&mut self.held);
                }
            } else if !(0x20..=0x3f).contains(&byte) {
                out.append(&mut self.held);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_escape_with_an_unusual_final_byte_takes_no_words_after_it() {
        assert_eq!(super::strip_ansi("\x1b[3~ 42 apples"), " 42 apples");
        assert_eq!(super::strip_ansi("\x1b[200~pasted\x1b[201~"), "pasted");
        assert_eq!(super::strip_ansi("before \x1b]unterminated title\nthe rest of the answer"), "before \nthe rest of the answer");
        assert_eq!(super::strip_ansi("\x1b[1;31mred\x1b[0m"), "red", "the control: an ordinary color is stripped");
    }

    use super::*;

    #[test]
    fn the_stripper_drops_color_and_keeps_every_other_sequence_even_split_across_reads() {
        let painted = format!(
            "{}RESOLUTE{}\x1b[2J\x1b[H\x1b[?2004h> ready\x1b(B",
            YANKEES_BLUE.escape(),
            RESET
        );
        let whole = ColorStripper::default().pass(painted.as_bytes());
        assert_eq!(
            String::from_utf8(whole).unwrap(),
            "RESOLUTE\x1b[2J\x1b[H\x1b[?2004h> ready\x1b(B"
        );
        for split in 0..painted.len() {
            let mut stripper = ColorStripper::default();
            let mut out = stripper.pass(&painted.as_bytes()[..split]);
            out.extend(stripper.pass(&painted.as_bytes()[split..]));
            assert_eq!(
                String::from_utf8(out).unwrap(),
                "RESOLUTE\x1b[2J\x1b[H\x1b[?2004h> ready\x1b(B",
                "split at {split}"
            );
        }
    }

    #[test]
    fn the_palette_is_the_four_declared_colors_with_the_declared_values() {
        assert_eq!(BRAND.len(), 4);
        assert_eq!(YANKEES_BLUE.rgb, (16, 38, 62));
        assert_eq!(PATRIOT_RED.rgb, (119, 16, 18));
        assert_eq!(LINEN.rgb, (242, 235, 225));
        assert_eq!(DIM_LINEN.rgb, (180, 172, 162));
    }

    #[test]
    fn each_hex_matches_its_rgb() {
        for color in BRAND {
            let (r, g, b) = color.rgb;
            assert_eq!(
                color.hex.to_ascii_uppercase(),
                format!("#{r:02X}{g:02X}{b:02X}"),
                "{}",
                color.name
            );
        }
    }

    #[test]
    fn escapes_are_twenty_four_bit_foreground() {
        assert_eq!(YANKEES_BLUE.escape(), "\x1b[38;2;16;38;62m");
        assert_eq!(PATRIOT_RED.escape(), "\x1b[38;2;119;16;18m");
    }

    #[test]
    fn every_colored_run_closes_with_reset() {
        let painted = Paint::On.wrap(LINEN, "FREEDOM");
        assert!(painted.starts_with(&LINEN.escape()));
        assert!(painted.ends_with(RESET));
    }

    #[test]
    fn no_color_emits_no_escapes_at_all() {
        let plain = Paint::Off.wrap(PATRIOT_RED, "> ");
        assert_eq!(plain, "> ");
        assert!(!plain.contains('\x1b'));
    }

    #[test]
    fn visible_width_ignores_color_escapes() {
        let painted = Paint::On.wrap(LINEN, "RESOLUTE");
        assert_eq!(visible_width(&painted), 8);
        assert_eq!(visible_width("RESOLUTE"), 8);
    }

    #[test]
    fn visible_width_handles_several_runs_on_one_line() {
        let line = format!(
            "{}{}",
            Paint::On.wrap(YANKEES_BLUE, "Mode"),
            Paint::On.wrap(LINEN, " Deep Reasoning")
        );
        assert_eq!(visible_width(&line), "Mode Deep Reasoning".len());
    }

    #[test]
    fn stripping_leaves_exactly_the_visible_text() {
        let line = format!(
            "{}{}",
            Paint::On.wrap(YANKEES_BLUE, "Cost"),
            Paint::On.wrap(LINEN, " $0.04")
        );
        assert_eq!(strip_ansi(&line), "Cost $0.04");
        assert_eq!(strip_ansi(&line).len(), visible_width(&line));
    }

    #[test]
    fn a_lone_escape_byte_does_not_run_off_the_end() {
        assert_eq!(visible_width("abc\x1b"), 3);
        assert_eq!(visible_width("abc\x1b["), 3);
        assert_eq!(strip_ansi("abc\x1b[38;2;1"), "abc");
    }

    #[test]
    fn there_is_no_bold_escape_in_this_module() {
        let painted = Paint::On.wrap(PATRIOT_RED, "user text");
        assert!(!painted.contains("\x1b[1m"));
    }
}

#[cfg(test)]
mod escape_tests {
    use super::*;

    #[test]
    fn a_title_set_is_neither_shown_nor_counted() {
        let osc = "before\u{1b}]0;title\u{7}after";
        assert_eq!(strip_ansi(osc), "beforeafter");
        assert_eq!(visible_width(osc), "beforeafter".chars().count());
    }

    #[test]
    fn a_title_set_terminated_the_other_way_is_read_the_same() {
        let osc = "before\u{1b}]0;title\u{1b}\\after";
        assert_eq!(strip_ansi(osc), "beforeafter");
        assert_eq!(visible_width(osc), "beforeafter".chars().count());
    }

    #[test]
    fn a_color_change_is_neither_shown_nor_counted() {
        let csi = "before\u{1b}[31mred\u{1b}[0mafter";
        assert_eq!(strip_ansi(csi), "beforeredafter");
        assert_eq!(visible_width(csi), "beforeredafter".chars().count());
    }

    #[test]
    fn what_is_not_an_escape_is_left_alone() {
        let plain = "a [bracketed] word and a ]closing one";
        assert_eq!(strip_ansi(plain), plain);
        assert_eq!(visible_width(plain), plain.chars().count());
    }
}
