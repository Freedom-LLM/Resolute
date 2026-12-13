use super::palette::{Color, DIM_LINEN, LINEN, PATRIOT_RED, Paint, YANKEES_BLUE};

pub const BAR_WIDTH: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Band {
    Nominal,
    Warning,
    Critical,
}

impl Band {
    pub fn of(percent: u32) -> Band {
        if percent >= 65 {
            Band::Critical
        } else if percent >= 40 {
            Band::Warning
        } else {
            Band::Nominal
        }
    }

    pub fn label_color(self) -> Color {
        match self {
            Band::Nominal => YANKEES_BLUE,
            Band::Warning => LINEN,
            Band::Critical => PATRIOT_RED,
        }
    }
}

pub fn percent(used: u64, total: u64) -> u32 {
    if total == 0 {
        return 0;
    }
    let raw = (used as f64 / total as f64) * 100.0;
    (raw.round() as i64).clamp(0, 100) as u32
}

pub fn format_tokens(value: u64) -> String {
    if value < 1_000 {
        return value.to_string();
    }
    let (scaled, suffix) = if value < 1_000_000 {
        (value as f64 / 1_000.0, "K")
    } else {
        (value as f64 / 1_000_000.0, "M")
    };
    let text = format!("{scaled:.1}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    format!("{trimmed}{suffix}")
}

pub fn token_label(used: u64, total: u64) -> String {
    match total {
        0 => format!("{}/?", format_tokens(used)),
        _ => format!("{}/{}", format_tokens(used), format_tokens(total)),
    }
}

fn filled_cells(percent: u32) -> usize {
    let safe = percent.min(100) as f64;
    let filled = ((safe / 100.0) * BAR_WIDTH as f64).round() as usize;
    filled.min(BAR_WIDTH)
}

pub fn bar(percent: u32, paint: Paint) -> String {
    let filled = filled_cells(percent);
    let empty = BAR_WIDTH - filled;
    match Band::of(percent) {
        Band::Nominal => paint.wrap(
            YANKEES_BLUE,
            &format!("[{}{}]", "#".repeat(filled), ".".repeat(empty)),
        ),
        Band::Critical => paint.wrap(
            PATRIOT_RED,
            &format!("[{}{}]", "#".repeat(filled), ".".repeat(empty)),
        ),
        Band::Warning => {
            let mut out = String::from("[");
            for cell in 0..filled {
                let color = if cell % 2 == 0 { PATRIOT_RED } else { LINEN };
                out.push_str(&paint.wrap_char(color, '#'));
            }
            out.push_str(&paint.wrap(DIM_LINEN, &".".repeat(empty)));
            out.push(']');
            out
        }
    }
}

pub const ESTIMATED_MARK: &str = "~";

pub fn render(used: u64, total: u64, estimated: bool, paint: Paint) -> String {
    let pct = percent(used, total);
    let band = Band::of(pct);
    let label = match estimated {
        true => format!("{ESTIMATED_MARK}{}", token_label(used, total)),
        false => token_label(used, total),
    };
    let share = match total {
        0 => "?".to_string(),
        _ => format!("{pct}%"),
    };
    format!(
        "{} {} {}",
        paint.wrap(DIM_LINEN, &label),
        bar(pct, paint),
        paint.wrap(band.label_color(), &share)
    )
}

#[cfg(test)]
mod tests {
    use super::super::palette::{strip_ansi, visible_width};
    use super::*;

    #[test]
    fn a_figure_the_provider_did_not_count_is_marked_as_an_estimate() {
        let counted = strip_ansi(&render(14_200, 128_000, false, Paint::Off));
        let estimated = strip_ansi(&render(14_200, 128_000, true, Paint::Off));
        assert!(!counted.starts_with(ESTIMATED_MARK), "{counted}");
        assert!(estimated.starts_with(ESTIMATED_MARK), "{estimated}");
        assert!(estimated.is_ascii());
    }

    #[test]
    fn the_bar_is_always_ten_cells_plus_two_brackets() {
        for pct in [0, 1, 33, 50, 64, 65, 99, 100] {
            let plain = bar(pct, Paint::Off);
            assert_eq!(plain.chars().count(), BAR_WIDTH + 2, "at {pct}%");
            assert!(plain.starts_with('[') && plain.ends_with(']'));
        }
    }

    #[test]
    fn the_colored_bar_has_the_same_visible_width_in_every_band() {
        for pct in [10, 50, 90] {
            assert_eq!(
                visible_width(&bar(pct, Paint::On)),
                BAR_WIDTH + 2,
                "at {pct}%"
            );
        }
    }

    #[test]
    fn fill_tracks_the_percentage() {
        assert_eq!(bar(0, Paint::Off), "[..........]");
        assert_eq!(bar(50, Paint::Off), "[#####.....]");
        assert_eq!(bar(100, Paint::Off), "[##########]");
        assert_eq!(bar(11, Paint::Off), "[#.........]");
    }

    #[test]
    fn the_bands_are_the_declared_thresholds() {
        assert_eq!(Band::of(0), Band::Nominal);
        assert_eq!(Band::of(39), Band::Nominal);
        assert_eq!(Band::of(40), Band::Warning);
        assert_eq!(Band::of(64), Band::Warning);
        assert_eq!(Band::of(65), Band::Critical);
        assert_eq!(Band::of(100), Band::Critical);
    }

    #[test]
    fn the_nominal_band_is_blue_and_the_critical_band_is_red() {
        assert!(bar(10, Paint::On).contains(&YANKEES_BLUE.escape()));
        assert!(!bar(10, Paint::On).contains(&PATRIOT_RED.escape()));
        assert!(bar(90, Paint::On).contains(&PATRIOT_RED.escape()));
        assert!(!bar(90, Paint::On).contains(&YANKEES_BLUE.escape()));
    }

    #[test]
    fn the_warning_band_alternates_red_and_white_per_cell() {
        let painted = bar(50, Paint::On);
        let reds = painted.matches(&PATRIOT_RED.escape()).count();
        let whites = painted.matches(&LINEN.escape()).count();
        assert_eq!(reds, 3);
        assert_eq!(whites, 2);
        assert_eq!(strip_ansi(&painted), "[#####.....]");
    }

    #[test]
    fn token_counts_use_the_declared_compact_format() {
        assert_eq!(format_tokens(999), "999");
        assert_eq!(format_tokens(14_200), "14.2K");
        assert_eq!(format_tokens(128_000), "128K");
        assert_eq!(format_tokens(1_000_000), "1M");
        assert_eq!(token_label(14_200, 128_000), "14.2K/128K");
        assert_eq!(token_label(1_000_000, 1_000_000), "1M/1M");
    }

    #[test]
    fn compact_counts_carry_no_thousands_separators() {
        for value in [1_000u64, 12_345, 999_999, 1_500_000] {
            assert!(!format_tokens(value).contains(','), "{value}");
        }
    }

    #[test]
    fn percent_is_rounded_and_clamped() {
        assert_eq!(percent(14_200, 128_000), 11);
        assert_eq!(percent(0, 128_000), 0);
        assert_eq!(percent(128_000, 128_000), 100);
        assert_eq!(percent(200_000, 128_000), 100);
    }

    #[test]
    fn an_unreported_context_length_does_not_divide_by_zero() {
        assert_eq!(percent(500, 0), 0);
        assert_eq!(token_label(500, 0), "500/?", "a window nobody measured is shown as a measured zero");
        assert_eq!(strip_ansi(&render(500, 0, false, Paint::On)), "500/? [..........] ?");
    }

    #[test]
    fn the_whole_field_reads_as_declared() {
        assert_eq!(
            strip_ansi(&render(14_200, 128_000, false, Paint::On)),
            "14.2K/128K [#.........] 11%"
        );
    }

    #[test]
    fn the_field_is_pure_ascii_so_courier_new_can_draw_it() {
        assert!(strip_ansi(&render(64_000, 128_000, false, Paint::On)).is_ascii());
        assert!(!bar(50, Paint::Off).contains('\u{2588}'));
    }
}
