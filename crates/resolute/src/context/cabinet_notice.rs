use super::cabinet::{USER_TERM, Which};

pub const DEFAULT_THRESHOLD_BYTES: u64 = 5 * 1024 * 1024 * 1024;

pub const THRESHOLD_KEY: &str = "context_management.file_cabinet_notify_bytes";

pub const TREND_WINDOW_SECS: i64 = 7 * 24 * 60 * 60;

pub struct Rung {
    pub multiple: f64,
    pub line: &'static str,
}

pub static LADDER: &[Rung] = &[
    Rung {
        multiple: 1.0,
        line: "Nothing has been thrown away, and nothing will be unless you \
               say so. Right now this is five minutes of tidying. Left long \
               enough it becomes an archaeology project.",
    },
    Rung {
        multiple: 1.5,
        line: "Still nothing deleted, still entirely your call. The cabinet now \
               weighs more than the computer it's on.",
    },
    Rung {
        multiple: 2.0,
        line: "This is the part where I mention it and you carry on regardless. \
               Honestly, I respect the consistency.",
    },
    Rung {
        multiple: 3.0,
        line: "Your agent will need a snorkel to be able to continue breathing.",
    },
];

pub static OPTIONS: &[(&str, &str, &str)] = &[
    ("R", "Review it", "see what's in there, keep what matters"),
    ("L", "Later", "ask me again at {next}"),
    ("T", "Threshold", "pick your own number"),
    ("S", "Stop asking", "I'll leave you to it"),
];

pub fn rung_for(total: u64, threshold: u64) -> Option<usize> {
    if threshold == 0 {
        return None;
    }
    let ratio = total as f64 / threshold as f64;
    LADDER.iter().rposition(|rung| ratio >= rung.multiple)
}

pub fn next_crossing(threshold: u64, rung: usize) -> u64 {
    let next = LADDER
        .get(rung + 1)
        .map(|r| r.multiple)
        .unwrap_or_else(|| LADDER[LADDER.len() - 1].multiple * 2.0);
    (threshold as f64 * next) as u64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub at_epoch: i64,
    pub bytes: u64,
}

pub fn growth_per_week(samples: &[Sample]) -> Option<u64> {
    let first = samples.first()?;
    let last = samples.last()?;
    let elapsed = last.at_epoch - first.at_epoch;
    if elapsed < 24 * 60 * 60 {
        return None;
    }
    let grown = last.bytes.saturating_sub(first.bytes);
    if grown == 0 {
        return None;
    }
    Some(((grown as i128 * TREND_WINDOW_SECS as i128) / elapsed as i128) as u64)
}

pub const SAMPLE_EVERY_SECS: i64 = 24 * 60 * 60;

pub const RETAIN_SECS: i64 = 4 * 7 * 24 * 60 * 60;

pub struct Ledger {
    path: std::path::PathBuf,
    policy: crate::storage::perms::Policy,
}

impl Ledger {
    pub fn at(dir: &std::path::Path, policy: crate::storage::perms::Policy) -> Ledger {
        Ledger {
            path: dir.join(".sizes"),
            policy,
        }
    }

    pub fn samples(&self) -> std::io::Result<Vec<Sample>> {
        let text = match crate::storage::atomic::read_regular_text(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => {
                return Err(std::io::Error::other(format!(
                    "{} could not be read ({err}), so the history of its size is not \
                     known and was not written over",
                    self.path.display()
                )));
            }
        };
        let mut out: Vec<Sample> = text
            .lines()
            .filter_map(|line| {
                let (at, bytes) = line.split_once(' ')?;
                Some(Sample {
                    at_epoch: at.trim().parse().ok()?,
                    bytes: bytes.trim().parse().ok()?,
                })
            })
            .collect();
        out.sort_by_key(|s| s.at_epoch);
        Ok(out)
    }

    pub fn record(&self, now: i64, bytes: u64) -> std::io::Result<Vec<Sample>> {
        let mut samples = self.samples()?;
        if let Some(last) = samples.last()
            && now - last.at_epoch < SAMPLE_EVERY_SECS
        {
            return Ok(samples);
        }
        samples.push(Sample {
            at_epoch: now,
            bytes,
        });
        let kept = retained(&samples, now);
        let text: String = kept
            .iter()
            .map(|s| format!("{} {}\n", s.at_epoch, s.bytes))
            .collect();
        crate::storage::atomic::write_replace(
            &self.path,
            text.as_bytes(),
            self.policy,
            crate::storage::perms::Class::Data,
        )
        .map_err(|err| {
            std::io::Error::other(format!(
                "{} could not be written ({err}), so today's size is not in its history",
                self.path.display()
            ))
        })?;
        Ok(kept)
    }

    pub fn trend(&self, now: i64) -> std::io::Result<Option<u64>> {
        Ok(growth_per_week(&retained(&self.samples()?, now)))
    }
}

fn retained(samples: &[Sample], now: i64) -> Vec<Sample> {
    let cutoff = now - RETAIN_SECS;
    let inside: Vec<Sample> = samples
        .iter()
        .copied()
        .filter(|s| s.at_epoch >= cutoff)
        .collect();
    if inside.len() >= 2 {
        return inside;
    }
    let anchor = samples.iter().copied().rfind(|s| s.at_epoch < cutoff);
    match anchor {
        Some(anchor) => std::iter::once(anchor).chain(inside).collect(),
        None => inside,
    }
}

pub struct Row {
    pub which: Which,
    pub bytes: u64,
}

pub fn render(rows: &[Row], threshold: u64, rung: usize, growth: Option<u64>) -> String {
    let total: u64 = rows.iter().map(|r| r.bytes).sum();
    let label_width = rows
        .iter()
        .map(|r| r.which.label().chars().count())
        .chain(std::iter::once("Total".len()))
        .max()
        .unwrap_or(8)
        .max(20);

    let mut out = format!("  Your {USER_TERM} is getting full.\n\n");
    for row in rows {
        out.push_str(&format!(
            "    {:<label_width$} {:>8}\n",
            row.which.label(),
            gigabytes(row.bytes)
        ));
    }
    out.push_str(&format!("    {}\n", "─".repeat(label_width + 9)));
    out.push_str(&format!(
        "    {:<label_width$} {:>8}\n",
        "Total",
        gigabytes(total)
    ));
    if let Some(rate) = growth {
        out.push_str(&format!(
            "    Growing by roughly {} a week\n",
            user_size(rate)
        ));
    }

    out.push('\n');
    for line in crate::cli::ui::layout::wrap_left(LADDER[rung].line, 2, LINE_WIDTH) {
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out.push('\n');

    let next = user_size(next_crossing(threshold, rung));
    let key_width = OPTIONS
        .iter()
        .map(|(_, name, _)| name.chars().count())
        .max()
        .unwrap_or(11);
    for (key, name, detail) in OPTIONS {
        out.push_str(&format!(
            "    [{key}]  {:<key_width$}  -  {}\n",
            name,
            detail.replace("{next}", &next)
        ));
    }
    out
}

pub const LINE_WIDTH: usize = 64;

pub fn user_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let bytes = bytes as f64;
    if (bytes / MB).round() >= KB {
        format!("{:.1} GB", bytes / GB)
    } else if (bytes / KB).round() >= KB {
        format!("{} MB", (bytes / MB).round() as u64)
    } else if bytes >= KB {
        format!("{} KB", (bytes / KB).round() as u64)
    } else {
        format!("{} B", bytes as u64)
    }
}

pub fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    pub rung: Option<usize>,
    pub silenced: bool,
}

impl Shown {
    pub fn encode(&self) -> String {
        format!(
            "rung:{} silenced:{}\n",
            self.rung
                .map(|r| r.to_string())
                .unwrap_or_else(|| "none".into()),
            self.silenced
        )
    }

    pub fn decode(text: &str) -> Shown {
        let mut out = Shown::default();
        for field in text.split_whitespace() {
            match field.split_once(':') {
                Some(("rung", value)) => out.rung = value.parse().ok(),
                Some(("silenced", value)) => out.silenced = value == "true",
                _ => {}
            }
        }
        out
    }
}

pub fn due(total: u64, threshold: u64, shown: Shown) -> Option<usize> {
    if shown.silenced {
        return None;
    }
    let rung = rung_for(total, threshold)?;
    match shown.rung {
        Some(already) if rung <= already => None,
        _ => Some(rung),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<Row> {
        vec![
            Row {
                which: Which::General,
                bytes: 4_402_341_478,
            },
            Row {
                which: Which::Project("resolute-1a2b3c4d".into()),
                bytes: 966_367_641,
            },
        ]
    }

    fn flat(screen: &str) -> String {
        screen.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn user_size_rolls_up_at_a_rung_boundary_instead_of_naming_1024_of_the_smaller_unit() {
        assert_eq!(super::user_size(1023), "1023 B");
        assert_eq!(super::user_size(1024), "1 KB");
        assert_eq!(super::user_size(1048575), "1 MB");
        assert_eq!(super::user_size(1048576), "1 MB");
        assert_eq!(super::user_size(1073741823), "1.0 GB");
        assert_eq!(super::user_size(1073741824), "1.0 GB");
        assert_eq!(super::user_size(1536), "2 KB");
    }

    #[test]
    fn the_screen_carries_every_word_it_is_meant_to() {
        let rendered = render(&rows(), DEFAULT_THRESHOLD_BYTES, 0, Some(199_229_440));
        let screen = flat(&rendered);
        for expected in [
            "Your file cabinet is getting full.",
            "General cabinet",
            "Project: resolute-1a2b3c4d",
            "Total",
            "Growing by roughly",
            "a week",
            "Nothing has been thrown away, and nothing will be unless you say so.",
            "it becomes an archaeology project.",
            "[R] Review it",
            "[L] Later",
            "[T] Threshold",
            "[S] Stop asking",
            "see what's in there, keep what matters",
            "pick your own number",
            "I'll leave you to it",
        ] {
            assert!(
                screen.contains(expected),
                "missing {expected:?}:\n{rendered}"
            );
        }
    }

    #[test]
    fn the_prose_is_wrapped_and_indented_rather_than_running_to_the_edge() {
        let screen = render(&rows(), DEFAULT_THRESHOLD_BYTES, 0, Some(199_229_440));
        let prose: Vec<&str> = screen
            .lines()
            .filter(|l| l.contains("thrown away") || l.contains("archaeology"))
            .collect();
        assert!(
            prose.len() > 1,
            "the line is one unwrapped paragraph:\n{screen}"
        );
        for line in screen.lines() {
            assert!(
                line.chars().count() <= LINE_WIDTH,
                "a line runs past {LINE_WIDTH} columns: {line:?}"
            );
            if !line.trim().is_empty() {
                assert!(
                    line.starts_with("  "),
                    "the screen is not indented: {line:?}"
                );
            }
        }
    }

    #[test]
    fn the_column_the_user_adds_up_shares_one_unit() {
        let screen = render(&rows(), DEFAULT_THRESHOLD_BYTES, 0, Some(199_229_440));
        let column: Vec<&str> = screen
            .lines()
            .filter(|l| l.contains("General cabinet") || l.contains("Project:") || l.contains("Total"))
            .collect();
        assert_eq!(
            column.len(),
            rows().len() + 1,
            "the rows and the total were not all found, so the unit was checked on fewer: {screen}"
        );
        for row in column {
            assert!(
                row.contains(" GB"),
                "a row is not in the column's unit: {row:?}"
            );
        }
        assert!(screen.contains("0.9 GB"), "{screen}");
        assert!(screen.contains("roughly 190 MB a week"), "{screen}");
    }

    #[test]
    fn sizes_are_written_the_way_a_person_writes_them() {
        assert_eq!(user_size(199_229_440), "190 MB");
        assert_eq!(user_size(4_402_341_478), "4.1 GB");
        assert_eq!(user_size(5 * 1024 * 1024 * 1024), "5.0 GB");
        let screen = render(&rows(), DEFAULT_THRESHOLD_BYTES, 0, Some(199_229_440));
        assert!(screen.contains("roughly 190 MB a week"), "{screen}");
        assert!(!screen.contains("190.0MB"), "{screen}");
    }

    #[test]
    fn later_names_the_number_it_will_ask_at() {
        let screen = render(&rows(), DEFAULT_THRESHOLD_BYTES, 0, None);
        assert!(screen.contains("ask me again at 7.5 GB"), "{screen}");
    }

    #[test]
    fn a_users_own_threshold_moves_the_whole_ladder_with_it() {
        let twenty_gb = 20 * 1024 * 1024 * 1024;
        let screen = render(&rows(), twenty_gb, 0, None);
        assert!(screen.contains("ask me again at 30.0 GB"), "{screen}");
    }

    #[test]
    fn the_numbers_and_the_options_are_identical_on_every_crossing() {
        let first = render(&rows(), DEFAULT_THRESHOLD_BYTES, 0, None);
        let last = render(&rows(), DEFAULT_THRESHOLD_BYTES, 3, None);
        for shared in ["General cabinet", "[R]  Review it", "[S]  Stop asking"] {
            assert!(first.contains(shared) && last.contains(shared));
        }
        assert_ne!(
            first.lines().find(|l| l.contains("archaeology")),
            last.lines().find(|l| l.contains("archaeology")),
            "the line did not change between crossings"
        );
        assert!(last.contains("snorkel"), "{last}");
    }

    #[test]
    fn the_ladder_is_the_four_declared_lines_in_order() {
        assert_eq!(LADDER.len(), 4);
        assert!(LADDER[0].line.contains("archaeology project"));
        assert!(
            LADDER[1]
                .line
                .contains("weighs more than the computer it's on")
        );
        assert!(!LADDER[1].line.contains("laptop"), "the copy drifted");
        assert!(LADDER[2].line.contains("I respect the consistency"));
        assert_eq!(
            LADDER[3].line,
            "Your agent will need a snorkel to be able to continue breathing."
        );
    }

    #[test]
    fn the_joke_is_never_at_the_users_expense() {
        for rung in LADDER {
            let line = rung.line.to_lowercase();
            for jab in [
                "you should have",
                "your fault",
                "you never",
                "you failed",
                "hoarder",
            ] {
                assert!(
                    !line.contains(jab),
                    "the copy needles the user: {}",
                    rung.line
                );
            }
        }
        assert!(
            LADDER[2]
                .line
                .contains("This is the part where I mention it")
        );
    }

    #[test]
    fn the_wit_is_in_the_line_and_never_in_the_options() {
        for (_, name, detail) in OPTIONS {
            assert!(
                name.chars().count() <= 12,
                "an option name is a sentence: {name}"
            );
            for joke in ["snorkel", "archaeology", "consistency", "weighs more"] {
                assert!(
                    !detail.contains(joke) && !name.contains(joke),
                    "the wit leaked into the options: {name} — {detail}"
                );
            }
        }
    }

    #[test]
    fn there_is_no_jargon_anywhere_on_the_screen() {
        let screen = render(&rows(), DEFAULT_THRESHOLD_BYTES, 2, Some(199_229_440));
        for jargon in [
            "blob",
            "cache",
            "artifact",
            "inode",
            "sha256",
            "hash",
            "spilled",
            "threshold bytes",
            "refcount",
        ] {
            assert!(
                !screen.to_lowercase().contains(jargon),
                "the screen says {jargon:?}:\n{screen}"
            );
        }
    }

    #[test]
    fn nothing_on_the_screen_threatens_to_delete_anything() {
        let screen = render(&rows(), DEFAULT_THRESHOLD_BYTES, 0, None);
        assert!(screen.contains("Nothing has been thrown away"), "{screen}");
        for threat in ["will be deleted", "will be removed", "automatically delete"] {
            assert!(!screen.contains(threat), "the screen threatens: {screen}");
        }
    }

    #[test]
    fn nothing_is_said_below_the_threshold() {
        assert_eq!(
            rung_for(4 * 1024 * 1024 * 1024, DEFAULT_THRESHOLD_BYTES),
            None
        );
        assert_eq!(rung_for(0, DEFAULT_THRESHOLD_BYTES), None);
    }

    #[test]
    fn each_crossing_moves_one_rung_up() {
        let t = DEFAULT_THRESHOLD_BYTES;
        assert_eq!(rung_for(t, t), Some(0));
        assert_eq!(rung_for(t + t / 2, t), Some(1));
        assert_eq!(rung_for(t * 2, t), Some(2));
        assert_eq!(rung_for(t * 3, t), Some(3));
        assert_eq!(rung_for(t * 100, t), Some(3), "the ladder ends, quietly");
    }

    #[test]
    fn a_threshold_of_zero_says_nothing_rather_than_dividing_by_it() {
        assert_eq!(rung_for(u64::MAX, 0), None);
    }

    #[test]
    fn the_trend_is_a_rate_and_not_a_guess_from_two_close_readings() {
        let close = [
            Sample {
                at_epoch: 0,
                bytes: 1_000_000,
            },
            Sample {
                at_epoch: 3600,
                bytes: 2_000_000,
            },
        ];
        assert_eq!(growth_per_week(&close), None);

        let fortnight = [
            Sample {
                at_epoch: 0,
                bytes: 1_000_000_000,
            },
            Sample {
                at_epoch: 14 * 24 * 3600,
                bytes: 1_400_000_000,
            },
        ];
        assert_eq!(growth_per_week(&fortnight), Some(200_000_000));
    }

    #[test]
    fn a_cabinet_that_has_not_grown_reports_no_rate_rather_than_zero() {
        let flat = [
            Sample {
                at_epoch: 0,
                bytes: 5_000,
            },
            Sample {
                at_epoch: 14 * 24 * 3600,
                bytes: 5_000,
            },
        ];
        assert_eq!(growth_per_week(&flat), None);

        let shrunk = [
            Sample {
                at_epoch: 0,
                bytes: 9_000,
            },
            Sample {
                at_epoch: 14 * 24 * 3600,
                bytes: 1_000,
            },
        ];
        assert_eq!(growth_per_week(&shrunk), None);
    }

    #[test]
    fn the_screen_omits_the_trend_rather_than_printing_an_unknown_one() {
        let screen = render(&rows(), DEFAULT_THRESHOLD_BYTES, 0, None);
        assert!(!screen.contains("Growing by"), "{screen}");
        assert!(
            screen.contains("Total"),
            "the rest of the screen went with it"
        );
    }

    fn ledger_dir(tag: &str) -> std::path::PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-ledger-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_trend_line_appears_once_there_is_history_to_support_it() {
        let dir = ledger_dir("appears");
        let ledger = Ledger::at(&dir, crate::storage::perms::Policy::default());
        let day = SAMPLE_EVERY_SECS;

        assert_eq!(ledger.trend(0).unwrap(), None, "a rate out of no readings at all");
        ledger.record(0, 1_000_000_000).unwrap();
        assert_eq!(ledger.trend(0).unwrap(), None, "a rate out of one reading");

        ledger.record(14 * day, 1_400_000_000).unwrap();
        let rate = ledger.trend(14 * day).unwrap().expect("two weeks of history");
        assert_eq!(rate, 200_000_000);

        let screen = render(&rows(), DEFAULT_THRESHOLD_BYTES, 0, Some(rate));
        assert!(
            screen.contains("Growing by roughly 191 MB a week"),
            "{screen}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reading_is_taken_once_a_day_however_often_a_session_starts() {
        let dir = ledger_dir("daily");
        let ledger = Ledger::at(&dir, crate::storage::perms::Policy::default());
        ledger.record(0, 100).unwrap();
        for minute in 1..10 {
            ledger.record(minute * 60, 100 + minute as u64).unwrap();
        }
        assert_eq!(ledger.samples().unwrap().len(), 1, "{:?}", ledger.samples().unwrap());
        ledger.record(SAMPLE_EVERY_SECS, 500).unwrap();
        assert_eq!(ledger.samples().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_older_than_the_window_is_dropped_but_never_all_of_it() {
        let dir = ledger_dir("window");
        let ledger = Ledger::at(&dir, crate::storage::perms::Policy::default());
        let day = SAMPLE_EVERY_SECS;
        for n in 0..40 {
            ledger.record(n * day, 1_000_000 * (n as u64 + 1)).unwrap();
        }
        let kept = ledger.samples().unwrap();
        assert!(kept.len() <= 29, "the file grows without bound: {kept:?}");
        assert!(
            kept.first().unwrap().at_epoch >= 39 * day - RETAIN_SECS,
            "a reading older than the window survived: {kept:?}"
        );

        let quiet = ledger_dir("burst");
        let ledger = Ledger::at(&quiet, crate::storage::perms::Policy::default());
        ledger.record(0, 1_000_000_000).unwrap();
        let sixty_days = 60 * day;
        ledger.record(sixty_days, 2_000_000_000).unwrap();
        assert!(
            ledger.trend(sixty_days).unwrap().is_some(),
            "the only reading it had to compare against was thrown away"
        );
        let _ = std::fs::remove_dir_all(&quiet);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_ledger_costs_a_reading_rather_than_a_session() {
        let dir = ledger_dir("damaged");
        let ledger = Ledger::at(&dir, crate::storage::perms::Policy::default());
        std::fs::write(dir.join(".sizes"), "not a reading\n\n7 oops\n100 4096\n").unwrap();
        assert_eq!(
            ledger.samples().unwrap(),
            vec![Sample {
                at_epoch: 100,
                bytes: 4096
            }]
        );
        ledger.record(100 + SAMPLE_EVERY_SECS, 8192).unwrap();
        assert_eq!(ledger.samples().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn readings_written_out_of_order_are_not_read_as_a_shrinking_cabinet() {
        let dir = ledger_dir("order");
        let ledger = Ledger::at(&dir, crate::storage::perms::Policy::default());
        std::fs::write(
            dir.join(".sizes"),
            format!("{} 2000000000\n0 1000000000\n", 14 * SAMPLE_EVERY_SECS),
        )
        .unwrap();
        assert_eq!(ledger.trend(14 * SAMPLE_EVERY_SECS).unwrap(), Some(500_000_000));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_sample_is_not_a_trend() {
        assert_eq!(
            growth_per_week(&[Sample {
                at_epoch: 0,
                bytes: 1
            }]),
            None
        );
        assert_eq!(growth_per_week(&[]), None);
    }

    #[test]
    fn a_rung_is_shown_once_and_not_every_session_afterwards() {
        let t = DEFAULT_THRESHOLD_BYTES;
        assert_eq!(due(t, t, Shown::default()), Some(0));
        assert_eq!(
            due(
                t,
                t,
                Shown {
                    rung: Some(0),
                    silenced: false
                }
            ),
            None
        );
        assert_eq!(
            due(
                t * 2,
                t,
                Shown {
                    rung: Some(0),
                    silenced: false
                }
            ),
            Some(2)
        );
    }

    #[test]
    fn a_cabinet_hovering_at_the_threshold_does_not_re_prompt() {
        let t = DEFAULT_THRESHOLD_BYTES;
        let seen = Shown {
            rung: Some(2),
            silenced: false,
        };
        assert_eq!(due(t, t, seen), None, "it dropped back and asked again");
        assert_eq!(due(t * 2, t, seen), None);
        assert_eq!(due(t * 3, t, seen), Some(3));
    }

    #[test]
    fn stop_asking_means_it() {
        let t = DEFAULT_THRESHOLD_BYTES;
        let quiet = Shown {
            rung: None,
            silenced: true,
        };
        assert_eq!(due(t, t, quiet), None);
        assert_eq!(due(t * 100, t, quiet), None);
    }

    #[test]
    fn nothing_is_said_below_the_threshold_however_long_it_has_been_quiet() {
        assert_eq!(due(1, DEFAULT_THRESHOLD_BYTES, Shown::default()), None);
    }

    #[test]
    fn what_was_shown_survives_a_round_trip_and_a_missing_file() {
        let state = Shown {
            rung: Some(2),
            silenced: true,
        };
        assert_eq!(Shown::decode(&state.encode()), state);
        assert_eq!(Shown::decode(&Shown::default().encode()), Shown::default());
        assert_eq!(Shown::decode(""), Shown::default());
        assert_eq!(Shown::decode("garbage"), Shown::default());
    }

    #[test]
    fn a_size_renders_in_gigabytes_to_one_decimal_place() {
        assert_eq!(gigabytes(4_402_341_478), "4.1 GB");
        assert_eq!(gigabytes(5 * 1024 * 1024 * 1024), "5.0 GB");
    }
}

#[cfg(test)]
mod census_regular_file_gate {
    use super::*;

    #[test]
    fn size_history_refuses_a_fifo() {
        crate::storage::atomic::regular_file_tests::check(b"100 4096\n", |path| {
            let ledger = Ledger { path: path.to_path_buf(), policy: crate::storage::perms::Policy::default() };
            assert_eq!(ledger.samples().map_err(|why| why.to_string())?, vec![Sample { at_epoch: 100, bytes: 4096 }]);
            Ok(())
        });
    }
}
