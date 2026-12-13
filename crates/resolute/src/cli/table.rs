use std::fmt::{Alignment, Display, Formatter, Result};
use unicode_width::UnicodeWidthStr;

pub struct Cell(String);

impl std::ops::Deref for Cell {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl Cell {
    pub fn display_columns(&self) -> usize {
        self.0.width()
    }
}

impl Display for Cell {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result {
        let padding = f.width().unwrap_or(0).saturating_sub(self.display_columns());
        let left = match f.align().unwrap_or(Alignment::Left) {
            Alignment::Left => 0,
            Alignment::Right => padding,
            Alignment::Center => padding / 2,
        };
        for _ in 0..left {
            write!(f, "{}", f.fill())?;
        }
        f.write_str(&self.0)?;
        for _ in left..padding {
            write!(f, "{}", f.fill())?;
        }
        Ok(())
    }
}

pub fn cell(value: impl Display) -> Cell {
    Cell(
        value
            .to_string()
            .chars()
            .map(|ch| match ch {
                ch if ch.is_control() => ' ',
                ch if crate::cli::ui::sanitize::reorders_or_hides(ch) => '?',
                ch => ch,
            })
            .collect(),
    )
}

pub fn fit_table_cell(value: &str, width: usize) -> String {
    let clean = cell(value);
    if clean.display_columns() <= width {
        return clean.to_string();
    }
    let suffix = ".".repeat(width.min(3));
    let room = width.saturating_sub(suffix.len());
    let mut end = 0;
    for (at, ch) in clean.char_indices() {
        let next = at + ch.len_utf8();
        if clean[..next].width() > room {
            break;
        }
        end = next;
    }
    format!("{}{suffix}", &clean[..end])
}
