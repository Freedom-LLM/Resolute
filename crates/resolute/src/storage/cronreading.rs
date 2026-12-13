use crate::events::clock;

pub const SEARCH_DAYS: i64 = 1461;

pub static WEEKDAYS: &[&str] = &[
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

static MONTHS: &[&str] = &[
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expanded {
    minutes: Vec<u32>,
    hours: Vec<u32>,
    days: Vec<u32>,
    months: Vec<u32>,
    weekdays: Vec<u32>,
    day_is_star: bool,
    weekday_is_star: bool,
}

impl Expanded {
    pub fn parse(expression: &str) -> Option<Expanded> {
        let fields: Vec<&str> = expression.split_whitespace().collect();
        if fields.len() != 5 {
            return None;
        }
        let minutes = expand_field(fields[0], 0, 0, 59)?;
        let hours = expand_field(fields[1], 1, 0, 23)?;
        let days = expand_field(fields[2], 2, 1, 31)?;
        let months = expand_field(fields[3], 3, 1, 12)?;
        let weekdays: Vec<u32> = expand_field(fields[4], 4, 0, 7)?
            .into_iter()
            .map(|d| if d == 7 { 0 } else { d })
            .collect();
        let mut weekdays = weekdays;
        weekdays.sort_unstable();
        weekdays.dedup();
        Some(Expanded {
            minutes,
            hours,
            days,
            months,
            weekdays,
            day_is_star: fields[2].starts_with('*'),
            weekday_is_star: fields[4].starts_with('*'),
        })
    }

    pub fn matches_day(&self, year: i64, month: u32, day: u32, weekday: u32) -> bool {
        if !self.months.contains(&month) {
            return false;
        }
        let _ = year;
        let by_day = self.days.contains(&day);
        let by_weekday = self.weekdays.contains(&weekday);
        if self.day_is_star || self.weekday_is_star {
            return by_day && by_weekday;
        }
        by_day || by_weekday
    }

    pub fn fires_after(&self, after_epoch: i64, count: usize) -> Vec<i64> {
        let mut out = Vec::with_capacity(count);
        if count == 0 || self.minutes.is_empty() || self.hours.is_empty() {
            return out;
        }
        let start = after_epoch.div_euclid(60) * 60 + 60;
        let start_day = start.div_euclid(86_400);
        for offset in 0..SEARCH_DAYS {
            let day_number = start_day + offset;
            let (year, month, day) = clock::civil_from_days(day_number);
            let weekday = (day_number + 4).rem_euclid(7) as u32;
            if !self.matches_day(year, month, day, weekday) {
                continue;
            }
            for hour in &self.hours {
                for minute in &self.minutes {
                    let at =
                        day_number * 86_400 + i64::from(*hour) * 3600 + i64::from(*minute) * 60;
                    if at < start {
                        continue;
                    }
                    out.push(at);
                    if out.len() == count {
                        return out;
                    }
                }
            }
        }
        out
    }
}

pub fn civil_seconds(epoch: i64, zone: &jiff::tz::TimeZone) -> Option<i64> {
    let civil = jiff::Timestamp::from_second(epoch).ok()?.to_zoned(zone.clone()).datetime();
    Some(civil.to_zoned(jiff::tz::TimeZone::UTC).ok()?.timestamp().as_second())
}

pub fn instants_of_civil(civil: i64, zone: &jiff::tz::TimeZone, both_of_a_fold: bool) -> Vec<i64> {
    let Some(at) = jiff::Timestamp::from_second(civil).ok().map(|held| held.to_zoned(jiff::tz::TimeZone::UTC).datetime()) else { return Vec::new() };
    let ambiguous = zone.to_ambiguous_timestamp(at);
    let second = |held: Result<jiff::Timestamp, jiff::Error>| held.ok().map(|held| held.as_second());
    match ambiguous.offset() {
        jiff::tz::AmbiguousOffset::Gap { .. } => Vec::new(),
        jiff::tz::AmbiguousOffset::Fold { .. } if both_of_a_fold => second(ambiguous.earlier()).into_iter().chain(second(ambiguous.later())).collect(),
        jiff::tz::AmbiguousOffset::Fold { .. } => second(ambiguous.earlier()).into_iter().collect(),
        jiff::tz::AmbiguousOffset::Unambiguous { .. } => second(ambiguous.compatible()).into_iter().collect(),
    }
}

fn runs_through_every_hour(expression: &str) -> bool {
    expression.split_whitespace().nth(1).is_some_and(|hour| hour.starts_with('*'))
}

pub fn fires_at_in(expression: &str, epoch: i64, zone: &jiff::tz::TimeZone) -> bool {
    let Some(civil) = civil_seconds(epoch, zone) else { return false };
    let minute = |seconds: i64| seconds.div_euclid(60) * 60;
    crate::agents::schedule::fires_at(expression, civil) && instants_of_civil(minute(civil), zone, runs_through_every_hour(expression)).contains(&minute(epoch))
}

pub fn next_fires_in(expression: &str, after_epoch: i64, count: usize, zone: &jiff::tz::TimeZone) -> Vec<i64> {
    let Some(expanded) = Expanded::parse(expression) else { return Vec::new() };
    let Some(civil_after) = civil_seconds(after_epoch, zone) else { return Vec::new() };
    let mut asked = count + 2 * 60 + 2;
    loop {
        let candidates = expanded.fires_after(civil_after - 2 * 3600, asked);
        let mut out: Vec<i64> = candidates
            .iter()
            .flat_map(|civil| instants_of_civil(*civil, zone, runs_through_every_hour(expression)))
            .filter(|at| *at > after_epoch)
            .collect();
        out.sort_unstable();
        out.dedup();
        if out.len() >= count || candidates.len() < asked {
            out.truncate(count);
            return out;
        }
        asked *= 2;
    }
}

fn expand_field(field: &str, index: usize, lo: u32, hi: u32) -> Option<Vec<u32>> {
    let value = |raw: &str| crate::agents::schedule::cron_value(raw, index, lo, hi);
    let mut out = Vec::new();
    for part in field.split(',') {
        let (range, step, stepped) = match part.split_once('/') {
            Some((range, step)) => (range, step.parse::<u32>().ok().filter(|s| *s > 0)?, true),
            None => (part, 1, false),
        };
        let (from, to) = if range == "*" {
            (lo, hi)
        } else if let Some((a, b)) = range.split_once('-') {
            (value(a)?, value(b)?)
        } else {
            let one: u32 = value(range)?;
            if stepped { (one, hi) } else { (one, one) }
        };
        if from < lo || to > hi || from > to {
            return None;
        }
        let mut at = from;
        while at <= to {
            out.push(at);
            at += step;
        }
    }
    if out.is_empty() {
        return None;
    }
    out.sort_unstable();
    out.dedup();
    Some(out)
}

pub fn sentence_in(expression: &str, zone: &str) -> String {
    let fields: Vec<&str> = expression.split_whitespace().collect();
    if fields.len() != 5 || Expanded::parse(expression).is_none() {
        return format!("`{expression}` is not a schedule this build can read.");
    }
    let (minute, hour, day, month, weekday) =
        (fields[0], fields[1], fields[2], fields[3], fields[4]);

    if let Some(step) = minute.strip_prefix("*/")
        && hour == "*"
        && day == "*"
        && month == "*"
        && weekday == "*"
    {
        return format!("Every {} minutes", plural_number(step));
    }
    if let Some(step) = hour.strip_prefix("*/")
        && day == "*"
        && month == "*"
        && weekday == "*"
        && let Ok(m) = minute.parse::<u32>()
    {
        return format!("Every {} hours, at {m} minutes past", plural_number(step));
    }
    if minute == "*" && hour == "*" && day == "*" && month == "*" && weekday == "*" {
        return "Every minute".to_string();
    }

    let Some(at) = clock_time(minute, hour, zone) else {
        return descriptive(&fields, zone);
    };

    match (day, month, weekday) {
        ("*", "*", "*") => format!("Every day at {at}"),
        ("*", "*", days) => match weekday_names(days) {
            Some(names) => format!("Every {names} at {at}"),
            None => descriptive(&fields, zone),
        },
        (dom, "*", "*") => match dom.parse::<u32>() {
            Ok(n) => format!("On the {} of every month at {at}", ordinal(n)),
            Err(_) => descriptive(&fields, zone),
        },
        (dom, mon, "*") => match (dom.parse::<u32>(), month_names(mon)) {
            (Ok(n), Some(names)) => format!("On {names} {}, at {at}", ordinal(n)),
            _ => descriptive(&fields, zone),
        },
        _ => descriptive(&fields, zone),
    }
}

fn descriptive(fields: &[&str], zone: &str) -> String {
    let zone = if fields[1] == "*" { String::new() } else { format!(" {zone}") };
    format!(
        "At minute {}, hour {}{zone}, day of month {}, month {}, day of week {}",
        fields[0], fields[1], fields[2], fields[3], fields[4]
    )
}

fn plural_number(step: &str) -> String {
    step.to_string()
}

fn clock_time(minute: &str, hour: &str, zone: &str) -> Option<String> {
    let m: u32 = minute.parse().ok()?;
    let h: u32 = hour.parse().ok()?;
    if m > 59 || h > 23 {
        return None;
    }
    Some(format!("{h:02}:{m:02} {zone}"))
}

fn weekday_names(field: &str) -> Option<String> {
    let mut names = Vec::new();
    for part in field.split(',') {
        let n: u32 = part.parse().ok()?;
        let index = if n == 7 { 0 } else { n } as usize;
        names.push(*WEEKDAYS.get(index)?);
    }
    Some(join(&names))
}

fn month_names(field: &str) -> Option<String> {
    let mut names = Vec::new();
    for part in field.split(',') {
        let n: u32 = part.parse().ok()?;
        names.push(*MONTHS.get(n.checked_sub(1)? as usize)?);
    }
    Some(join(&names))
}

fn join(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => one.to_string(),
        [first, second] => format!("{first} and {second}"),
        _ => {
            let (last, rest) = names.split_last().unwrap();
            format!("{} and {last}", rest.join(", "))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Every {
    Hourly,
    Daily,
    Weekdays,
    Weekly,
    Monthly,
}

pub static EVERY: &[Every] = &[
    Every::Hourly,
    Every::Daily,
    Every::Weekdays,
    Every::Weekly,
    Every::Monthly,
];

impl Every {
    pub fn as_str(self) -> &'static str {
        match self {
            Every::Hourly => "hourly",
            Every::Daily => "daily",
            Every::Weekdays => "weekdays",
            Every::Weekly => "weekly",
            Every::Monthly => "monthly",
        }
    }

    pub fn parse(raw: &str) -> Option<Every> {
        let raw = raw.trim().to_ascii_lowercase();
        EVERY.iter().copied().find(|every| every.as_str() == raw)
    }
}

pub fn compose(every: Every, hour: u32, minute: u32, weekday: u32, day: u32) -> Option<String> {
    if hour > 23 || minute > 59 {
        return None;
    }
    Some(match every {
        Every::Hourly => format!("{minute} * * * *"),
        Every::Daily => format!("{minute} {hour} * * *"),
        Every::Weekdays => format!("{minute} {hour} * * 1-5"),
        Every::Weekly => {
            if weekday > 6 {
                return None;
            }
            format!("{minute} {hour} * * {weekday}")
        }
        Every::Monthly => {
            if !(1..=31).contains(&day) {
                return None;
            }
            format!("{minute} {hour} {day} * *")
        }
    })
}

pub fn clock(raw: &str) -> Option<(u32, u32)> {
    let (hour, minute) = raw.trim().split_once(':')?;
    let hour: u32 = hour.trim().parse().ok()?;
    let minute: u32 = minute.trim().parse().ok()?;
    (hour <= 23 && minute <= 59).then_some((hour, minute))
}

pub fn ordinal(n: u32) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sentence(expression: &str) -> String {
        sentence_in(expression, "UTC")
    }

    fn next_fires(expression: &str, after_epoch: i64, count: usize) -> Vec<i64> {
        next_fires_in(expression, after_epoch, count, &jiff::tz::TimeZone::UTC)
    }

    #[test]
    fn a_zone_reads_the_fields_in_its_own_clock_and_a_daylight_saving_change_skips_or_repeats_a_minute_once() {
        let denver = jiff::tz::TimeZone::get("America/Denver").unwrap();
        let at = |iso: &str| iso.parse::<jiff::Timestamp>().unwrap().as_second();
        assert!(fires_at_in("0 9 * * *", at("2026-07-01T15:00:00Z"), &denver), "09:00 in Denver in summer is 15:00 UTC");
        assert!(fires_at_in("0 9 * * *", at("2026-12-01T16:00:00Z"), &denver), "09:00 in Denver in winter is 16:00 UTC");
        assert!(!fires_at_in("0 9 * * *", at("2026-07-01T09:00:00Z"), &denver), "the control failed: 09:00 UTC is not 09:00 in Denver");
        let spring: Vec<i64> = (0..24 * 60).map(|minute| at("2026-03-08T06:00:00Z") + minute * 60).filter(|epoch| fires_at_in("30 2 * * *", *epoch, &denver)).collect();
        assert!(spring.is_empty(), "02:30 does not exist in Denver on the spring change and must not fire: {spring:?}");
        let autumn: Vec<i64> = (0..24 * 60).map(|minute| at("2026-11-01T06:00:00Z") + minute * 60).filter(|epoch| fires_at_in("30 1 * * *", *epoch, &denver)).collect();
        assert_eq!(autumn, vec![at("2026-11-01T07:30:00Z")], "01:30 happens twice in Denver on the autumn change and must fire once, at the first");
        assert_eq!(next_fires_in("* * * * *", at("2026-03-08T08:58:00Z"), 3, &denver), vec![at("2026-03-08T08:59:00Z"), at("2026-03-08T09:00:00Z"), at("2026-03-08T09:01:00Z")], "an every-minute schedule across the spring change lost runs");
        assert_eq!(next_fires_in("* * * * *", at("2026-11-01T08:10:00Z"), 3, &denver), vec![at("2026-11-01T08:11:00Z"), at("2026-11-01T08:12:00Z"), at("2026-11-01T08:13:00Z")], "an every-minute schedule stopped running through the repeated hour");
        let repeated: Vec<i64> = (0..24 * 60).map(|minute| at("2026-11-01T06:00:00Z") + minute * 60).filter(|epoch| fires_at_in("15 * * * *", *epoch, &denver)).collect();
        assert_eq!(repeated.len(), 24, "an hourly schedule does not run once in every real hour, both passes of the repeated hour as cron runs it: {repeated:?}");
        assert_eq!(next_fires_in("0 9 * * *", at("2026-07-01T00:00:00Z"), 1, &denver), vec![at("2026-07-01T15:00:00Z")]);
    }

    fn at(text: &str) -> i64 {
        clock::epoch_from_iso8601(text).expect("a fixture timestamp")
    }

    #[test]
    fn a_daily_expression_reads_as_a_sentence() {
        assert_eq!(sentence("30 15 * * *"), "Every day at 15:30 UTC");
        assert_eq!(sentence("0 6 * * *"), "Every day at 06:00 UTC");
    }

    #[test]
    fn a_weekly_expression_names_the_day() {
        assert_eq!(sentence("30 15 * * 4"), "Every Thursday at 15:30 UTC");
        assert_eq!(
            sentence("0 9 * * 1,3,5"),
            "Every Monday, Wednesday and Friday at 09:00 UTC"
        );
        assert_eq!(sentence("0 9 * * 0"), "Every Sunday at 09:00 UTC");
        assert_eq!(sentence("0 9 * * 7"), "Every Sunday at 09:00 UTC");
    }

    #[test]
    fn a_monthly_expression_uses_an_ordinal() {
        assert_eq!(sentence("0 8 1 * *"), "On the 1st of every month at 08:00 UTC");
        assert_eq!(
            sentence("0 8 22 * *"),
            "On the 22nd of every month at 08:00 UTC"
        );
        assert_eq!(
            sentence("0 8 13 * *"),
            "On the 13th of every month at 08:00 UTC"
        );
    }

    #[test]
    fn a_yearly_expression_names_the_month() {
        assert_eq!(sentence("0 8 4 7 *"), "On July 4th, at 08:00 UTC");
    }

    #[test]
    fn every_clock_time_a_schedule_reads_as_says_which_clock_it_is_on() {
        for expression in [
            "30 15 * * *",
            "0 9 * * 1,3,5",
            "30 15 * * 4",
            "0 8 1 * *",
            "0 8 4 7 *",
        ] {
            let said = sentence(expression);
            assert!(
                said.contains(" UTC"),
                "`{expression}` reads as `{said}`, which names a time of day and \
                 leaves the reader to guess whose clock it is on"
            );
        }
        for expression in ["*/15 * * * *", "* * * * *"] {
            let said = sentence(expression);
            assert!(
                !said.contains("UTC"),
                "`{expression}` names no time of day and is labeled as though it did: \
                 {said}"
            );
        }
    }

    #[test]
    fn a_step_expression_reads_as_an_interval() {
        assert_eq!(sentence("*/15 * * * *"), "Every 15 minutes");
        assert_eq!(sentence("0 */6 * * *"), "Every 6 hours, at 0 minutes past");
        assert_eq!(sentence("* * * * *"), "Every minute");
    }

    #[test]
    fn an_expression_this_build_cannot_read_says_so_rather_than_guessing() {
        let unreadable = sentence("bogus");
        assert!(unreadable.contains("not a schedule"), "{unreadable}");
        let odd = sentence("0 8 15 * 3");
        assert!(odd.starts_with("At minute 0, hour 8 UTC,"), "an hour was named without its zone: {odd}");
        let hourless = sentence("5 * 1-3 * *");
        assert!(hourless.starts_with("At minute 5, hour *,"), "{hourless}");
    }

    #[test]
    fn the_next_three_fires_of_a_daily_schedule_are_a_day_apart() {
        let from = at("2026-08-29T10:00:00Z");
        let fires = next_fires("30 15 * * *", from, 3);
        assert_eq!(
            fires.iter().map(|f| clock::iso8601(*f)).collect::<Vec<_>>(),
            vec![
                "2026-08-29T15:30:00Z".to_string(),
                "2026-08-30T15:30:00Z".to_string(),
                "2026-08-31T15:30:00Z".to_string(),
            ]
        );
    }

    #[test]
    fn a_fire_time_already_passed_today_rolls_to_tomorrow() {
        let from = at("2026-08-29T16:00:00Z");
        let fires = next_fires("30 15 * * *", from, 1);
        assert_eq!(clock::iso8601(fires[0]), "2026-08-30T15:30:00Z");
    }

    #[test]
    fn a_weekly_schedule_lands_on_the_named_weekday() {
        let from = at("2026-08-29T00:00:00Z");
        let fires = next_fires("0 9 * * 1", from, 2);
        for fire in &fires {
            let weekday = (fire.div_euclid(86_400) + 4).rem_euclid(7);
            assert_eq!(weekday, 1, "{}", clock::iso8601(*fire));
        }
        assert_eq!(fires[1] - fires[0], 7 * 86_400);
    }

    #[test]
    fn a_february_29th_schedule_finds_the_next_leap_year_rather_than_hanging() {
        let from = at("2026-03-01T00:00:00Z");
        let fires = next_fires("0 12 29 2 *", from, 1);
        assert_eq!(fires.len(), 1);
        assert_eq!(clock::iso8601(fires[0]), "2028-02-29T12:00:00Z");
    }

    #[test]
    fn an_impossible_schedule_returns_nothing_rather_than_searching_for_ever() {
        assert!(next_fires("0 12 30 2 *", at("2026-01-01T00:00:00Z"), 1).is_empty());
    }

    #[test]
    fn a_step_schedule_fires_at_the_declared_interval() {
        let from = at("2026-08-29T10:00:00Z");
        let fires = next_fires("*/15 * * * *", from, 4);
        assert_eq!(
            fires.iter().map(|f| clock::iso8601(*f)).collect::<Vec<_>>(),
            vec![
                "2026-08-29T10:15:00Z".to_string(),
                "2026-08-29T10:30:00Z".to_string(),
                "2026-08-29T10:45:00Z".to_string(),
                "2026-08-29T11:00:00Z".to_string(),
            ]
        );
    }

    #[test]
    fn the_next_fire_agrees_with_the_matcher_the_daemon_already_uses() {
        for expression in [
            "30 15 * * *",
            "0 9 * * 1",
            "*/15 * * * *",
            "0 8 1 * *",
            "0 0 * * 0",
        ] {
            let from = at("2026-08-29T10:00:00Z");
            for fire in next_fires(expression, from, 3) {
                assert!(
                    crate::agents::schedule::fires_at(expression, fire),
                    "{expression} claims a fire at {} the daemon would not take",
                    clock::iso8601(fire)
                );
            }
        }
    }

    #[test]
    fn nothing_between_two_fires_is_a_fire_the_matcher_would_take() {
        let expression = "30 15 * * *";
        let from = at("2026-08-29T10:00:00Z");
        let fires = next_fires(expression, from, 2);
        let mut at_minute = fires[0] + 60;
        while at_minute < fires[1] {
            assert!(
                !crate::agents::schedule::fires_at(expression, at_minute),
                "a fire at {} was skipped",
                clock::iso8601(at_minute)
            );
            at_minute += 60;
        }
    }

    #[test]
    fn an_ordinal_is_right_at_the_teens_and_the_twenties() {
        assert_eq!(ordinal(1), "1st");
        assert_eq!(ordinal(2), "2nd");
        assert_eq!(ordinal(3), "3rd");
        assert_eq!(ordinal(4), "4th");
        assert_eq!(ordinal(11), "11th");
        assert_eq!(ordinal(12), "12th");
        assert_eq!(ordinal(13), "13th");
        assert_eq!(ordinal(21), "21st");
        assert_eq!(ordinal(31), "31st");
    }
}

#[cfg(test)]
mod what_the_page_says_is_what_fires {
    #[test]
    fn the_next_runs_the_page_shows_are_the_minutes_the_daemon_fires() {
        let from = 1_791_331_200_i64;
        for expression in ["0/1 9 * * *", "5/1 * * * *", "*/15 * * * *", "5/10 * * * *", "0 9 * * 1-5", "30 8 1 * *", "0 0/6 * * *", "0 9 * * mon-fri", "0 9 1 jan,jul *", "30 7 * * SUN", "0 9 */2 * 1", "0 9 1 * */1"] {
            let shown = super::next_fires_in(expression, from, 8, &jiff::tz::TimeZone::UTC);
            assert!(!shown.is_empty(), "the control failed: the page reads nothing for `{expression}`");
            let last = *shown.last().unwrap();
            let fired: Vec<i64> = (from / 60 + 1..=last / 60).map(|minute| minute * 60).filter(|at| crate::agents::schedule::fires_at(expression, *at)).collect();
            assert_eq!(shown, fired, "`{expression}`: the page shows one set of next runs and the daemon fires another");
        }
    }
}
