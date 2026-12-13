#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Schedule {
    EventDriven,
    Cron { expression: String },
    Both { expression: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduleError {
    UnknownType(String),
    MissingCron,
    InvalidCron(String),
}

impl Schedule {
    pub fn parse(kind: &str, cron: Option<&str>) -> Result<Schedule, ScheduleError> {
        if kind == "event-driven" {
            return Ok(Schedule::EventDriven);
        }
        if !matches!(kind, "cron" | "both") {
            return Err(ScheduleError::UnknownType(kind.to_string()));
        }
        let expression = cron.ok_or(ScheduleError::MissingCron)?;
        if !valid_cron(expression) {
            return Err(ScheduleError::InvalidCron(expression.to_string()));
        }
        let expression = expression.to_string();
        Ok(if kind == "cron" {
            Schedule::Cron { expression }
        } else {
            Schedule::Both { expression }
        })
    }

    pub fn cron_expression(&self) -> Option<&str> {
        match self {
            Schedule::Cron { expression } | Schedule::Both { expression } => Some(expression),
            Schedule::EventDriven => None,
        }
    }
}

static CRON_FIELDS: &[(&str, u32, u32)] = &[
    ("minute", 0, 59),
    ("hour", 0, 23),
    ("day-of-month", 1, 31),
    ("month", 1, 12),
    ("day-of-week", 0, 7),
];

static MONTH_NAMES: &[&str] = &[
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
static DAY_NAMES: &[&str] = &["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

pub(crate) fn cron_value(raw: &str, index: usize, lo: u32, hi: u32) -> Option<u32> {
    let lowered = raw.to_ascii_lowercase();
    let named = match index {
        3 => MONTH_NAMES
            .iter()
            .position(|n| *n == lowered)
            .map(|i| i as u32 + 1),
        4 => DAY_NAMES
            .iter()
            .position(|n| *n == lowered)
            .map(|i| i as u32),
        _ => None,
    };
    let value = match named {
        Some(value) => value,
        None => raw.parse::<u32>().ok()?,
    };
    (lo..=hi).contains(&value).then_some(value)
}

fn cron_field_matches(raw: &str, index: usize, lo: u32, hi: u32, value: u32) -> bool {
    raw.split(',').any(|item| {
        let (range, step) = match item.split_once('/') {
            Some((range, step)) => match step.parse::<u32>() {
                Ok(step) if step > 0 => (range, step),
                _ => return false,
            },
            None => (item, 1),
        };
        let (start, end) = match range {
            "*" => (lo, hi),
            _ => match range.split_once('-') {
                Some((from, to)) => {
                    match (
                        cron_value(from, index, lo, hi),
                        cron_value(to, index, lo, hi),
                    ) {
                        (Some(from), Some(to)) if from <= to => (from, to),
                        _ => return false,
                    }
                }
                None => match cron_value(range, index, lo, hi) {
                    Some(only) if item.contains('/') => (only, hi),
                    Some(only) => (only, only),
                    None => return false,
                },
            },
        };
        value >= start && value <= end && (value - start).is_multiple_of(step)
    })
}

fn cron_field(raw: &str, index: usize, lo: u32, hi: u32) -> bool {
    if raw.is_empty() {
        return false;
    }
    raw.split(',').all(|item| {
        if item.is_empty() {
            return false;
        }
        let (range, step) = match item.split_once('/') {
            Some((range, step)) => match step.parse::<u32>() {
                Ok(step) if step > 0 => (range, Some(step)),
                _ => return false,
            },
            None => (item, None),
        };
        if range == "*" {
            return true;
        }
        match range.split_once('-') {
            Some((start, end)) => {
                match (
                    cron_value(start, index, lo, hi),
                    cron_value(end, index, lo, hi),
                ) {
                    (Some(start), Some(end)) => start <= end,
                    _ => false,
                }
            }
            None => cron_value(range, index, lo, hi).is_some() || (step.is_some() && range == "*"),
        }
    })
}

pub fn valid_cron(expression: &str) -> bool {
    let fields: Vec<&str> = expression.split_whitespace().collect();
    if fields.len() != CRON_FIELDS.len() {
        return false;
    }
    let syntax_valid = fields
        .iter()
        .zip(CRON_FIELDS)
        .enumerate()
        .all(|(index, (raw, (_, lo, hi)))| cron_field(raw, index, *lo, *hi));
    if !syntax_valid { return false; }
    if !fields[2].starts_with('*') && !fields[4].starts_with('*') { return true; }
    (1..=12).any(|month| {
        let last = match month { 2 => 29, 4 | 6 | 9 | 11 => 30, _ => 31 };
        cron_field_matches(fields[3], 3, 1, 12, month)
            && (1..=last).any(|day| cron_field_matches(fields[2], 2, 1, 31, day))
    })
}

pub fn fires_at(expression: &str, epoch_secs: i64) -> bool {
    let fields: Vec<&str> = expression.split_whitespace().collect();
    if fields.len() != CRON_FIELDS.len() {
        return false;
    }
    let days = epoch_secs.div_euclid(86_400);
    let rem = epoch_secs.rem_euclid(86_400);
    let (_, month, day) = crate::events::clock::civil_from_days(days);
    let minute = (rem % 3600) / 60;
    let hour = rem / 3600;
    let weekday = (days + 4).rem_euclid(7) as u32;

    let at = |index: usize, value: u32| {
        let (_, lo, hi) = CRON_FIELDS[index];
        cron_field_matches(fields[index], index, lo, hi, value)
    };

    if !at(0, minute as u32) || !at(1, hour as u32) || !at(3, month) {
        return false;
    }
    let dow = at(4, weekday) || (weekday == 0 && at(4, 7));
    let dom = at(2, day);
    if fields[2].starts_with('*') || fields[4].starts_with('*') {
        return dom && dow;
    }
    dom || dow
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wake {
    PlatformMessage { platform: String, from: String },
    AgentMessage { from: String, depth: u32 },
    TaskAssigned { by: String, depth: u32 },
    HookFired { hook: String },
    SkillTriggered { skill: String, path: String },
    CronFired { expression: String },
    ExternalEvent { producer: String },
}

impl Wake {
    pub const PLATFORM_MESSAGE: &'static str = "platform_message";

    pub fn as_str(&self) -> &'static str {
        match self {
            Wake::PlatformMessage { .. } => Wake::PLATFORM_MESSAGE,
            Wake::AgentMessage { .. } => "agent_message",
            Wake::TaskAssigned { .. } => "task_assigned",
            Wake::HookFired { .. } => "hook_fired",
            Wake::SkillTriggered { .. } => "skill_triggered",
            Wake::CronFired { .. } => "cron_fired",
            Wake::ExternalEvent { .. } => "external_event",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::scheduler::{Pending, WakePriority};

    fn pending(wake: Wake) -> Pending {
        Pending {
            wake,
            priority: 0,
            timestamp_ms: 0,
        }
    }

    fn at(iso: &str) -> i64 {
        crate::events::clock::epoch_from_iso8601(iso).expect("a well-formed timestamp")
    }

    #[test]
    fn a_weekday_range_fires_at_that_hour_monday_to_friday_only() {
        let weekdays = "0 9 * * 1-5";
        assert!(fires_at(weekdays, at(&crate::events::clock::iso8601(1_597_395_600))));
        assert!(!fires_at(weekdays, at(&crate::events::clock::iso8601(1_597_395_660))));
        assert!(!fires_at(weekdays, at(&crate::events::clock::iso8601(1_597_392_000))));
        assert!(!fires_at(weekdays, at(&crate::events::clock::iso8601(1_597_482_000))));
        assert!(!fires_at(weekdays, at(&crate::events::clock::iso8601(1_597_568_400))));
        assert!(fires_at(weekdays, at(&crate::events::clock::iso8601(1_597_654_800))));
    }

    #[test]
    fn every_minute_fires_every_minute() {
        for iso in [
            &crate::events::clock::iso8601(1_597_395_600),
            &crate::events::clock::iso8601(1_597_395_660),
            &crate::events::clock::iso8601(1_577_923_200),
            &crate::events::clock::iso8601(1_609_459_140),
        ] {
            assert!(fires_at("* * * * *", at(iso)), "{iso}");
        }
    }

    #[test]
    fn a_step_fires_on_its_multiples_and_nothing_between() {
        assert!(fires_at("*/15 * * * *", at(&crate::events::clock::iso8601(1_597_395_600))));
        assert!(fires_at("*/15 * * * *", at(&crate::events::clock::iso8601(1_597_396_500))));
        assert!(fires_at("*/15 * * * *", at(&crate::events::clock::iso8601(1_597_398_300))));
        assert!(!fires_at("*/15 * * * *", at(&crate::events::clock::iso8601(1_597_396_560))));
    }

    #[test]
    fn sunday_fires_as_both_zero_and_seven() {
        assert!(fires_at("0 9 * * 0", at(&crate::events::clock::iso8601(1_597_568_400))));
        assert!(fires_at("0 9 * * 7", at(&crate::events::clock::iso8601(1_597_568_400))));
        assert!(!fires_at("0 9 * * 7", at(&crate::events::clock::iso8601(1_597_654_800))));
    }

    #[test]
    fn day_of_month_and_day_of_week_are_an_or_when_both_are_named() {
        let both = "0 9 1 * 1";
        assert!(fires_at(both, at(&crate::events::clock::iso8601(1_596_272_400))));
        assert!(fires_at(both, at(&crate::events::clock::iso8601(1_597_654_800))));
        assert!(!fires_at(both, at(&crate::events::clock::iso8601(1_597_741_200))));
        assert!(!fires_at("0 9 1 * *", at(&crate::events::clock::iso8601(1_597_654_800))));
        assert!(!fires_at("0 9 * * 1", at(&crate::events::clock::iso8601(1_596_272_400))));
    }

    #[test]
    fn a_stepped_star_day_with_a_weekday_is_an_and_as_in_standard_cron() {
        let odd_mondays = "0 9 */2 * 1";
        assert!(fires_at(odd_mondays, at(&crate::events::clock::iso8601(1_597_654_800))));
        assert!(fires_at(odd_mondays, at(&crate::events::clock::iso8601(1_596_445_200))));
        assert!(!fires_at(odd_mondays, at(&crate::events::clock::iso8601(1_598_259_600))));
        assert!(!fires_at(odd_mondays, at(&crate::events::clock::iso8601(1_596_618_000))));
        let mondays_in_steps = "0 9 1 * */1";
        assert!(fires_at(mondays_in_steps, at(&crate::events::clock::iso8601(1_596_272_400))));
        assert!(!fires_at(mondays_in_steps, at(&crate::events::clock::iso8601(1_597_654_800))));
    }

    #[test]
    fn a_month_or_day_name_fires_like_its_number() {
        assert!(fires_at("0 9 * aug fri", at(&crate::events::clock::iso8601(1_597_395_600))));
        assert!(!fires_at("0 9 * jul fri", at(&crate::events::clock::iso8601(1_597_395_600))));
    }

    #[test]
    fn an_expression_that_is_not_one_fires_never() {
        for bad in ["", "0 9 * *", "not a cron", "99 9 * * *"] {
            assert!(!fires_at(bad, at(&crate::events::clock::iso8601(1_597_395_600))), "{bad}");
        }
    }

    #[test]
    fn everything_the_validator_accepts_is_something_the_matcher_can_answer() {
        for expression in [
            "* * * * *",
            "0 9 * * 1-5",
            "*/15 * * * *",
            "0 0 1 1 *",
            "30 2,14 * * *",
            "0 9 * aug fri",
            "5/10 * * * *",
        ] {
            assert!(valid_cron(expression), "{expression}");
            let start = at(&crate::events::clock::iso8601(1_597_363_200));
            let hit = (0..(60 * 24 * 366)).any(|n| fires_at(expression, start + n * 60));
            assert!(hit, "`{expression}` fires on no minute of the next year");
        }
    }

    #[test]
    fn the_three_schedule_kinds_parse() {
        assert_eq!(
            Schedule::parse("event-driven", None),
            Ok(Schedule::EventDriven)
        );
        assert_eq!(
            Schedule::parse("cron", Some("0 9 * * 1-5")),
            Ok(Schedule::Cron {
                expression: "0 9 * * 1-5".into()
            })
        );
        assert!(matches!(
            Schedule::parse("both", Some("0 9 * * 1-5")),
            Ok(Schedule::Both { .. })
        ));
    }

    #[test]
    fn a_cron_schedule_with_no_expression_is_refused() {
        assert_eq!(
            Schedule::parse("cron", None),
            Err(ScheduleError::MissingCron)
        );
        assert_eq!(
            Schedule::parse("both", None),
            Err(ScheduleError::MissingCron)
        );
    }

    #[test]
    fn an_unknown_type_is_told_apart_from_a_missing_expression() {
        assert_eq!(
            Schedule::parse("whenever", None),
            Err(ScheduleError::UnknownType("whenever".into()))
        );
    }

    #[test]
    fn an_expression_that_parses_nowhere_is_refused_at_load() {
        assert_eq!(
            Schedule::parse("cron", Some("0 9 * *")),
            Err(ScheduleError::InvalidCron("0 9 * *".into()))
        );
    }

    #[test]
    fn the_cron_forms_operators_actually_write_are_accepted() {
        for expression in [
            "0 9 * * 1-5",
            "* * * * *",
            "*/15 * * * *",
            "0 0 1 1 *",
            "30 6,18 * * *",
            "0 9 * * mon-fri",
            "0 0 1 jan *",
            "0 0 * * 7",
        ] {
            assert!(valid_cron(expression), "{expression}");
        }
    }

    #[test]
    fn an_out_of_range_field_is_not_a_schedule() {
        for expression in [
            "60 9 * * *",
            "0 24 * * *",
            "0 9 0 * *",
            "0 9 * 13 *",
            "0 9 * * 8",
            "0 9 * * 5-1",
            "*/0 * * * *",
            "0 9 * * mon,",
            "",
            "@daily",
        ] {
            assert!(!valid_cron(expression), "{expression} should be refused");
        }
    }

    #[test]
    fn sunday_is_both_zero_and_seven() {
        assert!(valid_cron("0 0 * * 0"));
        assert!(valid_cron("0 0 * * 7"));
    }

    #[test]
    fn there_is_no_polling_tick() {
        let wakes = [
            Wake::PlatformMessage {
                platform: "telegram".into(),
                from: "peer".into(),
            },
            Wake::AgentMessage { from: "analyst".into(), depth: 0 },
            Wake::TaskAssigned { by: "coo".into(), depth: 0 },
            Wake::HookFired {
                hook: "on_file_changed".into(),
            },
            Wake::SkillTriggered {
                skill: "repo-triage".into(),
                path: "src/main.rs".into(),
            },
        ];
        assert_eq!(wakes.len(), 5, "there are five event causes");
        for wake in &wakes {
            let pending = pending(wake.clone());
            assert_ne!(
                pending.wake_priority(),
                WakePriority::Cron,
                "{wake:?} is something that happened, not a tick"
            );
        }
    }

    #[test]
    fn a_cron_fire_is_the_only_wake_that_is_not_an_event() {
        assert_eq!(
            pending(Wake::CronFired {
                expression: "0 9 * * *".into()
            })
            .wake_priority(),
            WakePriority::Cron
        );
    }

    #[test]
    fn every_wake_names_itself_for_the_log() {
        for wake in [
            Wake::PlatformMessage {
                platform: "t".into(),
                from: "f".into(),
            },
            Wake::CronFired {
                expression: "x".into(),
            },
        ] {
            assert!(!wake.as_str().is_empty());
        }
    }
}

#[cfg(test)]
mod calendar_schedule_gate {
    use super::*;

    #[test]
    fn month_day_combinations_that_never_exist_are_refused() {
        let impossible = ["0 9 30 2 *", "0 9 31 feb *", "0 9 31 4,6,9,11 *", "0 9 30-31 feb *", "0 9 30 2/12 *"];
        let accepted: Vec<_> = impossible.into_iter().filter(|expression| Schedule::parse("cron", Some(expression)).is_ok()).collect();
        assert!(accepted.is_empty(), "schedules naming no real date were accepted: {accepted:?}");
    }

    #[test]
    fn leap_days_mixed_months_and_weekday_alternatives_remain_schedulable() {
        for expression in ["0 9 29 feb *", "0 9 31 feb,mar *", "0 9 30 feb mon", "0 9 */30 feb *", "0 9 * feb mon", "0 9 1-31/30 feb,apr,mar *"] {
            assert!(Schedule::parse("cron", Some(expression)).is_ok(), "a schedule with a real occurrence was refused: {expression}");
        }
    }
}
