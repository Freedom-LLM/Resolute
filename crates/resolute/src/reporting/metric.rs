use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetricType {
    Number,
    Percent,
    Enum,
    Text,
    Boolean,
    Timestamp,
}

impl MetricType {
    pub fn as_str(self) -> &'static str {
        match self {
            MetricType::Number => "number",
            MetricType::Percent => "percent",
            MetricType::Enum => "enum",
            MetricType::Text => "text",
            MetricType::Boolean => "boolean",
            MetricType::Timestamp => "timestamp",
        }
    }

    pub fn parse(raw: &str) -> Option<MetricType> {
        Some(match raw {
            "number" => MetricType::Number,
            "percent" => MetricType::Percent,
            "enum" => MetricType::Enum,
            "text" => MetricType::Text,
            "boolean" => MetricType::Boolean,
            "timestamp" => MetricType::Timestamp,
            _ => return None,
        })
    }
}

pub static METRIC_TYPES: &[&str] = &["number", "percent", "enum", "text", "boolean", "timestamp"];

fn days_in(year: i64, month: i64) -> i64 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

pub fn timestamp_epoch(raw: &str) -> Option<i64> {
    let raw = raw.trim();
    let date = raw.get(0..10)?;
    let number = |text: &str| -> Option<i64> {
        text.bytes().all(|b| b.is_ascii_digit()).then(|| text.parse().ok())?
    };
    let (year, month, day) = (
        number(date.get(0..4)?)?,
        number(date.get(5..7)?)?,
        number(date.get(8..10)?)?,
    );
    if date.get(4..5)? != "-" || date.get(7..8)? != "-" {
        return None;
    }
    if !(1..=12).contains(&month) || day < 1 || day > days_in(year, month) {
        return None;
    }
    let midnight = crate::events::clock::days_from_civil(year, month as u32, day as u32) * 86_400;
    let rest = raw.strip_prefix(date)?;
    if rest.is_empty() {
        return Some(midnight);
    }
    let time = rest.strip_prefix('T')?;
    let clock = time.get(0..8)?;
    if clock.get(2..3)? != ":" || clock.get(5..6)? != ":" {
        return None;
    }
    let (hour, minute, second) = (
        number(clock.get(0..2)?)?,
        number(clock.get(3..5)?)?,
        number(clock.get(6..8)?)?,
    );
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let mut zone = time.strip_prefix(clock)?;
    if let Some(fraction) = zone.strip_prefix('.') {
        let after = fraction.trim_start_matches(|c: char| c.is_ascii_digit());
        if after.len() == fraction.len() {
            return None;
        }
        zone = after;
    }
    let offset = match zone {
        "Z" => 0,
        _ => {
            let sign = match zone.get(0..1)? {
                "+" => 1,
                "-" => -1,
                _ => return None,
            };
            if zone.len() != 6 || zone.get(3..4)? != ":" {
                return None;
            }
            let (hours, minutes) = (number(zone.get(1..3)?)?, number(zone.get(4..6)?)?);
            if hours > 23 || minutes > 59 {
                return None;
            }
            sign * (hours * 3600 + minutes * 60)
        }
    };
    Some(midnight + hour * 3600 + minute * 60 + second - offset)
}

fn how_long_ago(then: i64, now: i64) -> String {
    let (seconds, ahead) = match now >= then {
        true => (now - then, false),
        false => (then - now, true),
    };
    let span = match seconds {
        0..=59 => return "just now".to_string(),
        60..=3_599 => format!("{}m", seconds / 60),
        3_600..=86_399 => format!("{}h", seconds / 3_600),
        _ => format!("{}d", seconds / 86_400),
    };
    match ahead {
        true => format!("in {span}"),
        false => format!("{span} ago"),
    }
}

pub fn valid_value(metric_type: MetricType, enum_values: &[String], value: &Value) -> bool {
    match metric_type {
        MetricType::Number => value.is_number(),
        MetricType::Percent => value.as_f64().is_some_and(|n| (0.0..=100.0).contains(&n)),
        MetricType::Enum => value
            .as_str()
            .is_some_and(|s| enum_values.iter().any(|allowed| allowed == s)),
        MetricType::Text => value.is_string(),
        MetricType::Boolean => value.is_boolean(),
        MetricType::Timestamp => value.as_str().and_then(timestamp_epoch).is_some(),
    }
}

pub fn type_error(metric: &str, metric_type: MetricType, value: &Value) -> String {
    format!(
        "Value '{value}' does not match type '{}' for metric '{metric}'.",
        metric_type.as_str()
    )
}

pub fn display_value(metric_type: MetricType, value: Option<&Value>) -> String {
    let Some(value) = value else {
        return "(not yet reported)".into();
    };
    match metric_type {
        MetricType::Boolean => match value.as_bool() {
            Some(true) => "yes".into(),
            Some(false) => "no".into(),
            None => value.to_string(),
        },
        MetricType::Percent => match value.as_f64() {
            Some(n) if n.fract() == 0.0 => format!("{}%", n as i64),
            Some(n) => format!("{n}%"),
            None => value.to_string(),
        },
        MetricType::Timestamp => match value.as_str() {
            Some(raw) => match (
                timestamp_epoch(raw),
                crate::events::clock::epoch_from_iso8601(&crate::events::clock::now_iso8601()),
            ) {
                (Some(then), Some(now)) => format!("{raw} ({})", how_long_ago(then, now)),
                _ => raw.to_string(),
            },
            None => value.to_string(),
        },
        MetricType::Text | MetricType::Enum => value
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| value.to_string()),
        MetricType::Number if value.is_i64() || value.is_u64() => value.to_string(),
        MetricType::Number => match value.as_f64() {
            Some(n) if n.fract() == 0.0 => format!("{n:.0}"),
            _ => value.to_string(),
        },
    }
}

pub fn parse_duration(raw: &str) -> Option<u64> {
    let (digits, unit) = raw.split_at(raw.char_indices().next_back()?.0);
    let amount: u64 = digits.parse().ok()?;
    if amount == 0 {
        return None;
    }
    let seconds = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3_600,
        "d" => 86_400,
        "w" => 604_800,
        _ => return None,
    };
    Some(amount.saturating_mul(seconds))
}

pub fn is_stale(stale_after_secs: Option<u64>, reported_ts: Option<u64>, now: u64) -> bool {
    let (Some(window), Some(reported)) = (stale_after_secs, reported_ts) else {
        return false;
    };
    now.saturating_sub(reported) > window
}

pub fn stale_label(reported_ts: u64, now: u64) -> String {
    let age = now.saturating_sub(reported_ts);
    let hours = age / 3_600;
    if hours >= 48 {
        format!("YES ({}d)", age / 86_400)
    } else if hours >= 1 {
        format!("YES ({hours}h)")
    } else if age >= 60 {
        format!("YES ({}m)", age / 60)
    } else {
        format!("YES ({age}s)")
    }
}

pub const STALENESS_DOES_NOT_ALERT: &str = "The scoreboard shows STALE beside a stale metric and nothing else happens. No notification is \
     sent, no alert fires. The operator reads the board; the board is honest about age.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timestamp_is_a_real_instant_and_shows_how_long_ago_it_was() {
        for fine in ["1999-12-31", "2004-02-29T12:30:00.125+02:00", "1998-12-31T23:59:60Z"] {
            assert!(timestamp_epoch(fine).is_some(), "{fine}");
        }
        for broken in [
            "2003-02-29T00:00:00Z",
            "1999-99-99 not a date",
            "2010-04-31T00:00:00Z",
            "1999-12-31T24:00:00Z",
            "1999-12-31T10:00:00",
            "1999-12-31T10:00:00+2",
        ] {
            assert!(timestamp_epoch(broken).is_none(), "{broken}");
        }
        assert_eq!(
            timestamp_epoch("1999-12-31T12:00:00+02:00"),
            timestamp_epoch("1999-12-31T10:00:00Z")
        );
        assert_eq!(how_long_ago(0, 7_200), "2h ago");
        assert_eq!(how_long_ago(0, 30), "just now");
        assert_eq!(how_long_ago(172_800, 0), "in 2d");
        let shown = display_value(MetricType::Timestamp, Some(&serde_json::json!("1999-01-01")));
        assert!(shown.starts_with("1999-01-01 (") && shown.ends_with("d ago)"), "{shown}");
    }
    use serde_json::json;

    #[test]
    fn the_six_types_round_trip() {
        assert_eq!(METRIC_TYPES.len(), 6);
        for raw in METRIC_TYPES {
            assert_eq!(MetricType::parse(raw).unwrap().as_str(), *raw);
        }
        assert_eq!(MetricType::parse("duration"), None);
    }

    #[test]
    fn a_number_must_be_a_number() {
        assert!(valid_value(MetricType::Number, &[], &json!(5)));
        assert!(valid_value(MetricType::Number, &[], &json!(5.5)));
        assert!(!valid_value(MetricType::Number, &[], &json!("5")));
        assert!(!valid_value(MetricType::Number, &[], &json!(true)));
    }

    #[test]
    fn a_percent_stays_inside_its_range() {
        assert!(valid_value(MetricType::Percent, &[], &json!(0)));
        assert!(valid_value(MetricType::Percent, &[], &json!(100)));
        assert!(valid_value(MetricType::Percent, &[], &json!(43.5)));
        assert!(!valid_value(MetricType::Percent, &[], &json!(101)));
        assert!(!valid_value(MetricType::Percent, &[], &json!(-1)));
    }

    #[test]
    fn an_enum_must_be_one_of_its_declared_values() {
        let values = vec!["on_track".to_string(), "at_risk".to_string()];
        assert!(valid_value(MetricType::Enum, &values, &json!("on_track")));
        assert!(!valid_value(MetricType::Enum, &values, &json!("fine")));
        assert!(!valid_value(MetricType::Enum, &[], &json!("on_track")));
    }

    #[test]
    fn text_takes_any_string_and_nothing_else() {
        assert!(valid_value(
            MetricType::Text,
            &[],
            &json!("anything at all")
        ));
        assert!(valid_value(MetricType::Text, &[], &json!("")));
        assert!(!valid_value(MetricType::Text, &[], &json!(5)));
    }

    #[test]
    fn a_boolean_is_a_boolean_not_a_word() {
        assert!(valid_value(MetricType::Boolean, &[], &json!(true)));
        assert!(!valid_value(MetricType::Boolean, &[], &json!("true")));
        assert!(!valid_value(MetricType::Boolean, &[], &json!(1)));
    }

    #[test]
    fn a_timestamp_has_to_look_like_one() {
        assert!(valid_value(
            MetricType::Timestamp,
            &[],
            &json!(crate::events::clock::iso8601(1_000_000_000))
        ));
        assert!(valid_value(
            MetricType::Timestamp,
            &[],
            &json!(crate::events::clock::iso8601(1_000_000_000)[..10])
        ));
        assert!(!valid_value(
            MetricType::Timestamp,
            &[],
            &json!("yesterday")
        ));
        assert!(!valid_value(MetricType::Timestamp, &[], &json!(1753800000)));
    }

    #[test]
    fn the_type_error_is_the_declared_sentence() {
        assert_eq!(
            type_error("campaigns_active", MetricType::Number, &json!("five")),
            "Value '\"five\"' does not match type 'number' for metric 'campaigns_active'."
        );
    }

    #[test]
    fn a_boolean_displays_as_yes_or_no() {
        assert_eq!(
            display_value(MetricType::Boolean, Some(&json!(true))),
            "yes"
        );
        assert_eq!(
            display_value(MetricType::Boolean, Some(&json!(false))),
            "no"
        );
    }

    #[test]
    fn a_percent_carries_its_sign() {
        assert_eq!(display_value(MetricType::Percent, Some(&json!(43))), "43%");
        assert_eq!(
            display_value(MetricType::Percent, Some(&json!(43.5))),
            "43.5%"
        );
    }

    #[test]
    fn a_whole_number_does_not_grow_a_decimal_point() {
        assert_eq!(display_value(MetricType::Number, Some(&json!(5))), "5");
        assert_eq!(display_value(MetricType::Number, Some(&json!(5.5))), "5.5");
    }

    #[test]
    fn a_text_value_shows_without_its_json_quotes() {
        assert_eq!(
            display_value(MetricType::Text, Some(&json!("Competitor A: $29.99"))),
            "Competitor A: $29.99"
        );
    }

    #[test]
    fn an_unreported_metric_says_so() {
        assert_eq!(
            display_value(MetricType::Number, None),
            "(not yet reported)"
        );
    }

    #[test]
    fn the_duration_units_are_the_ones_operators_write() {
        assert_eq!(parse_duration("30m"), Some(1_800));
        assert_eq!(parse_duration("24h"), Some(86_400));
        assert_eq!(parse_duration("7d"), Some(604_800));
        assert_eq!(parse_duration("45s"), Some(45));
    }

    #[test]
    fn a_bare_number_is_refused_rather_than_guessed() {
        assert_eq!(parse_duration("24"), None);
        assert_eq!(parse_duration("24x"), None);
        assert_eq!(parse_duration(""), None);
        assert_eq!(parse_duration("h"), None);
    }

    #[test]
    fn a_window_ending_in_a_multi_byte_character_is_refused_rather_than_panicking() {
        assert_eq!(
            parse_duration("30m"),
            Some(1_800),
            "the control stopped working, so the refusals below prove nothing"
        );
        for raw in [
            "30\u{e9}",
            "30\u{65e5}",
            "\u{1f600}",
            "3\u{1f600}0h\u{e9}",
            "\u{e9}h",
            "\u{e9}",
        ] {
            assert_eq!(
                parse_duration(raw),
                None,
                "a window ending in a character wider than one byte was read as a \
                 duration rather than refused: {raw:?}"
            );
        }
    }

    #[test]
    fn a_zero_window_is_refused() {
        assert_eq!(parse_duration("0h"), None);
    }

    #[test]
    fn a_metric_without_a_window_is_never_stale() {
        assert!(!is_stale(None, Some(0), 10_000_000));
    }

    #[test]
    fn an_unreported_metric_is_not_stale() {
        assert!(!is_stale(Some(3_600), None, 10_000_000));
    }

    #[test]
    fn a_metric_goes_stale_only_past_its_window() {
        let day = 86_400;
        assert!(!is_stale(Some(day), Some(0), day), "exactly at the window");
        assert!(is_stale(Some(day), Some(0), day + 1));
    }

    #[test]
    fn the_stale_label_carries_the_age() {
        assert_eq!(stale_label(0, 43 * 3_600), "YES (43h)");
        assert_eq!(stale_label(0, 5 * 86_400), "YES (5d)");
        assert_eq!(stale_label(0, 1_800), "YES (30m)");
    }

    #[test]
    fn staleness_never_notifies_anyone() {
        assert!(STALENESS_DOES_NOT_ALERT.contains("no alert fires"));

        use crate::agents::schedule::Wake;
        let every = [
            Wake::PlatformMessage {
                platform: "telegram".into(),
                from: "chat".into(),
            },
            Wake::AgentMessage { from: "coo".into(), depth: 0 },
            Wake::TaskAssigned { by: "operator".into(), depth: 0 },
            Wake::HookFired {
                hook: "skill_loaded".into(),
            },
            Wake::SkillTriggered {
                skill: "rustdoc".into(),
                path: "src/main.rs".into(),
            },
            Wake::CronFired {
                expression: "0 9 * * *".into(),
            },
        ];
        for wake in &every {
            let name = wake.as_str();
            assert!(
                !name.contains("metric") && !name.contains("stale"),
                "`{name}` wakes an agent about a metric, so staleness does alert somebody and this constant is wrong"
            );
        }
        assert_eq!(every.len(), 6, "there are six wake sources");
    }
}

#[cfg(test)]
mod exact_number_display_gate {
    use super::*;

    #[test]
    fn every_stored_signed_and_unsigned_integer_is_shown_exactly() {
        let values = [serde_json::json!(42), serde_json::json!(9_007_199_254_740_993u64), serde_json::json!(i64::MAX), serde_json::json!(i64::MIN), serde_json::json!(u64::MAX)];
        let wrong: Vec<_> = values.iter().filter_map(|value| {
            let displayed = display_value(MetricType::Number, Some(value));
            let exact = value.to_string();
            (displayed != exact).then_some((exact, displayed))
        }).collect();
        assert!(wrong.is_empty(), "the text display changed exactly stored whole numbers: {wrong:?}");
    }

    #[test]
    fn ordinary_numbers_and_integral_floats_keep_their_display() {
        for (value, expected) in [(serde_json::json!(42.0), "42"), (serde_json::json!(1.25), "1.25"), (serde_json::json!(-12.0), "-12")] {
            assert_eq!(display_value(MetricType::Number, Some(&value)), expected);
        }
    }
}
