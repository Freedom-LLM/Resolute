use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_with_ms() -> (String, u64) {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    (iso8601((ms / 1000) as i64), ms)
}

pub fn now_iso8601() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    iso8601(secs)
}

pub fn iso8601(epoch_secs: i64) -> String {
    let days = epoch_secs.div_euclid(86_400);
    let rem = epoch_secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let (hh, mm, ss) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn epoch_from_iso8601(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() != 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
        || bytes[19] != b'Z'
    {
        return None;
    }
    let num = |from: usize, to: usize| {
        let digits = bytes.get(from..to)?;
        if !digits.iter().all(u8::is_ascii_digit) { return None; }
        text.get(from..to)?.parse::<i64>().ok()
    };
    let (y, m, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (hh, mm, ss) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    let days_in_month = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        _ => return None,
    };
    if !(1..=days_in_month).contains(&d)
        || !(0..=23).contains(&hh)
        || !(0..=59).contains(&mm)
        || !(0..=60).contains(&ss)
    {
        return None;
    }
    let days = days_from_civil(y, m as u32, d as u32);
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
}

pub(crate) fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsing_is_the_exact_inverse_of_rendering() {
        for secs in [
            0,
            1_784_297_002,
            1_709_164_800,
            951_782_400,
            -2_203_891_200,
            1_735_689_599,
        ] {
            assert_eq!(
                epoch_from_iso8601(&iso8601(secs)),
                Some(secs),
                "round trip failed for {secs}"
            );
        }
    }

    #[test]
    fn a_timestamp_in_any_other_shape_is_none_not_a_guess() {
        for bad in [
            "",
            "2026-07-17",
            "2026-07-17 14:03:22Z",
            "2026-07-17T14:03:22+01:00",
            "2026-13-17T14:03:22Z",
            "2026-07-17T25:03:22Z",
            "not a timestamp at all",
        ] {
            assert_eq!(epoch_from_iso8601(bad), None, "{bad} should not parse");
        }
    }

    #[test]
    fn matches_the_declared_timestamp() {
        assert_eq!(iso8601(1_784_297_002), "2026-07-17T14:03:22Z");
    }

    #[test]
    fn the_epoch_itself() {
        assert_eq!(iso8601(0), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn leap_days_are_not_off_by_one() {
        assert_eq!(iso8601(1_709_164_800), "2024-02-29T00:00:00Z");
        assert_eq!(iso8601(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(iso8601(-2_203_891_200), "1900-03-01T00:00:00Z");
    }

    #[test]
    fn year_and_month_boundaries_roll_correctly() {
        assert_eq!(iso8601(1_735_689_599), "2024-12-31T23:59:59Z");
        assert_eq!(iso8601(1_735_689_600), "2025-01-01T00:00:00Z");
    }

    #[test]
    fn dates_before_the_epoch_do_not_wrap() {
        assert_eq!(iso8601(-1), "1969-12-31T23:59:59Z");
    }

    #[test]
    fn every_rendering_is_fixed_width_and_sortable() {
        for secs in [0, 1_784_297_002, 951_782_400, 253_402_300_799] {
            let t = iso8601(secs);
            assert_eq!(t.len(), 20, "{t}");
            assert!(t.ends_with('Z'));
        }
    }

    #[test]
    fn now_is_in_this_decade_and_well_formed() {
        let now = now_iso8601();
        assert_eq!(now.len(), 20, "{now}");
        assert!(now.starts_with("202"), "{now}");
    }
}
