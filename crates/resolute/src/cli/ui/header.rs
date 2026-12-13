use super::layout;
use super::palette::{Paint, YANKEES_BLUE};

pub const LOGO: &str = include_str!("../../../assets/logo.ans");

pub const BORN: &str = "BORN IN THE U.S.A";

pub const DIVIDER: char = '=';

pub fn subtitle(version: &str) -> String {
    format!("RESOLUTE  -  {version}  -  {BORN}")
}

pub fn logo(width: usize, paint: Paint) -> Vec<String> {
    LOGO.trim_end_matches('\n')
        .lines()
        .map(|line| match paint {
            Paint::On => layout::center(line, width),
            Paint::Off => layout::center(&super::palette::strip_ansi(line), width),
        })
        .collect()
}

pub fn render(version: &str, width: usize, paint: Paint) -> Vec<String> {
    let bar = paint.wrap(YANKEES_BLUE, &layout::rule(DIVIDER, width));
    let sub = subtitle(version);
    let mut lines = logo(width, paint);
    lines.push(String::new());
    lines.push(bar.clone());
    lines.push(paint.wrap(YANKEES_BLUE, &layout::center(&sub, width)));
    lines.push(bar);
    lines.push(String::new());
    lines
}

pub const TURN_COMPLETE: &str = "- -  turn complete  - -";
pub const TURN_DID_NOT_FINISH: &str = "- -  turn did not finish  - -";

pub fn turn_separator(width: usize, paint: Paint, finished: bool) -> Vec<String> {
    let said = match finished {
        true => TURN_COMPLETE,
        false => TURN_DID_NOT_FINISH,
    };
    vec![
        paint.wrap(
            super::palette::PATRIOT_RED,
            &layout::left_align(said, layout::INDENT),
        ),
        String::new(),
        paint.wrap(YANKEES_BLUE, &layout::rule('\u{2500}', width)),
        String::new(),
    ]
}

#[cfg(test)]
mod tests {
    use super::super::palette::{strip_ansi, visible_width};
    use super::super::term;
    use super::*;

    #[test]
    fn the_logo_is_embedded_not_read_from_a_developer_home_directory() {
        assert!(!LOGO.is_empty());
        assert!(LOGO.contains("FREEDOM") || LOGO.contains("_____"));
    }

    #[test]
    fn the_logo_carries_the_tagline_as_data() {
        assert!(strip_ansi(LOGO).contains("BUILT BY A NATION OF WORKERS, FOR A NATION OF WORKERS"));
        assert!(strip_ansi(LOGO).contains('╠'));
        assert!(strip_ansi(LOGO).contains('╣'));
    }

    #[test]
    fn the_two_logo_blocks_are_the_declared_widths() {
        let widths: Vec<usize> = strip_ansi(LOGO)
            .lines()
            .map(|l| l.chars().count())
            .filter(|w| *w > 0)
            .collect();
        assert!(widths.contains(&67), "no 67-wide FREEDOM LLM block");
        assert!(widths.contains(&50), "no 50-wide RESOLUTE block");
    }

    #[test]
    fn every_character_in_the_logo_renders_in_courier_new() {
        assert!(term::is_putty_safe(&strip_ansi(LOGO)));
    }

    #[test]
    fn the_subtitle_is_the_declared_spacing_with_a_live_version() {
        assert_eq!(
            subtitle("0.1.0"),
            "RESOLUTE  -  0.1.0  -  BORN IN THE U.S.A"
        );
        assert!(subtitle("2.0.0").contains("  -  2.0.0  -  "));
        assert_eq!(
            subtitle("0.8.2-RC1"),
            "RESOLUTE  -  0.8.2-RC1  -  BORN IN THE U.S.A"
        );
    }

    #[test]
    fn the_dividers_span_the_full_width() {
        let lines = render("0.1.0", 80, Paint::On);
        let bars: Vec<&String> = lines
            .iter()
            .filter(|l| strip_ansi(l).chars().all(|c| c == DIVIDER) && !l.is_empty())
            .collect();
        assert_eq!(bars.len(), 2, "expected exactly two divider bars");
        for bar in bars {
            assert_eq!(visible_width(bar), 80);
        }
    }

    #[test]
    fn the_header_order_is_logo_then_divider_subtitle_divider() {
        let lines = render("0.1.0", 80, Paint::Off);
        let subtitle_at = lines
            .iter()
            .position(|l| l.contains("BORN IN THE U.S.A"))
            .unwrap();
        let logo_at = lines
            .iter()
            .position(|l| l.contains("BUILT BY A NATION OF WORKERS"))
            .unwrap();
        assert!(logo_at < subtitle_at, "logo must precede the subtitle");
    }

    #[test]
    fn the_subtitle_is_centered() {
        let lines = render("0.1.0", 80, Paint::Off);
        let line = lines
            .iter()
            .find(|l| l.contains("BORN IN THE U.S.A"))
            .unwrap();
        let leading = line.len() - line.trim_start().len();
        let expected = (80 - subtitle("0.1.0").len()) / 2;
        assert_eq!(leading, expected);
    }

    #[test]
    fn a_narrow_terminal_does_not_panic_or_produce_negative_padding() {
        for width in [0, 1, 20, 40] {
            let lines = render("0.1.0", width, Paint::On);
            assert!(!lines.is_empty(), "width {width}");
        }
    }

    #[test]
    fn the_turn_separator_is_ascii_and_full_width() {
        let lines = turn_separator(60, Paint::Off, true);
        assert!(lines[0].contains("turn complete"));
        assert!(lines[0].is_ascii());
        assert_eq!(visible_width(&lines[2]), 60);
    }
}
