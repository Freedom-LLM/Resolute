use crate::events::Event;
use crate::storage::Layout;

#[derive(Default)]
pub struct Reading {
    pub events: Vec<Event>,
    pub unreadable: usize,
    pub repeated: usize,
    pub foreign: usize,
    pub missing: u64,
}

impl Reading {
    pub fn is_whole(&self) -> bool {
        self.unreadable == 0 && self.repeated == 0 && self.foreign == 0 && self.missing == 0
    }
}

pub fn of_session(layout: &Layout, id: &str) -> std::io::Result<Reading> {
    let path = layout.session_events(id);
    let body = match crate::storage::atomic::read_regular(&path) {
        Ok(body) => body,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Reading {
                events: Vec::new(),
                unreadable: 0,
                repeated: 0,
                foreign: 0,
                missing: 0,
            });
        }
        Err(err) => return Err(err),
    };
    let mut reading = of_bytes(&body);
    let cache = layout.session_cache(id);
    for event in &mut reading.events {
        crate::events::log::hydrate_arguments_in(&cache, event).map_err(|why| std::io::Error::other(format!("{why} {}", why.remedy())))?;
    }
    Ok(reading)
}

pub fn of_bytes(body: &[u8]) -> Reading {
    of_text(&String::from_utf8_lossy(body))
}

pub(crate) fn read_line(line: &str, unreadable: &mut usize) -> Option<Event> {
    if line.trim().is_empty() {
        return None;
    }
    match Event::from_json(line) {
        Ok(event) => Some(event),
        Err(_) => {
            *unreadable += 1;
            None
        }
    }
}

pub fn of_text(body: &str) -> Reading {
    let mut growing = Growing::default();
    growing.read_on(body);
    growing.reading
}

#[derive(Default)]
pub struct Growing {
    pub reading: Reading,
    seen: std::collections::BTreeSet<u64>,
}

impl Growing {
    pub fn read_on(&mut self, text: &str) {
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let Some(event) = read_line(line, &mut self.reading.unreadable) else {
                continue;
            };
            if !self.seen.insert(event.seq) {
                self.reading.repeated += 1;
                continue;
            }
            if crate::events::lookup(&event.event_type).is_none() {
                self.reading.foreign += 1;
            }
            self.reading.events.push(event);
        }
        self.reading.missing = match (self.seen.first(), self.seen.last()) {
            (Some(first), Some(last)) => (last - first + 1).saturating_sub(self.seen.len() as u64),
            _ => 0,
        };
    }
}

pub fn faults_notice(id: &str, reading: &Reading) -> Option<String> {
    if reading.is_whole() {
        return None;
    }
    let mut said =
        format!("`{id}`'s log is not whole, so any figure taken from it is what could be read:");
    if reading.unreadable > 0 {
        said.push_str(&format!(
            " {} line(s) could not be read and are counted nowhere;",
            reading.unreadable
        ));
    }
    if reading.repeated > 0 {
        said.push_str(&format!(
            " {} line(s) repeat a sequence number already used and are counted once;",
            reading.repeated
        ));
    }
    if reading.foreign > 0 {
        said.push_str(&format!(
            " {} event(s) are of a type this version does not know and are shown as written;",
            reading.foreign
        ));
    }
    if reading.missing > 0 {
        said.push_str(&format!(
            " {} sequence number(s) are missing between the first event and the last;",
            reading.missing
        ));
    }
    said.push_str(&format!(" `resolute sessions verify {id}` reads the whole chain."));
    Some(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: &str = r#"{"seq":1,"ts":"t","session":"s","type":"model_turn","payload":{}}"#;

    #[test]
    fn a_log_read_in_two_parts_is_counted_as_the_same_log_read_once() {
        let first = format!("{ONE}\nnot json\n");
        let second = format!("{ONE}\n{{\"seq\":3,\"ts\":\"t\",\"session\":\"s\",\"type\":\"no_such_type\",\"payload\":{{}}}}\n");
        let whole = of_text(&format!("{first}{second}"));
        let mut growing = Growing::default();
        growing.read_on(&first);
        growing.read_on(&second);
        let parts = &growing.reading;
        assert_eq!(
            (parts.events.len(), parts.unreadable, parts.repeated, parts.foreign, parts.missing),
            (whole.events.len(), whole.unreadable, whole.repeated, whole.foreign, whole.missing),
            "a log read on from where it was left counts differently from the same log read whole"
        );
        assert_eq!((whole.unreadable, whole.repeated, whole.foreign, whole.missing), (1, 1, 1, 1), "the control: every count was exercised");
    }
    const TWO: &str = r#"{"seq":2,"ts":"t","session":"s","type":"model_turn","payload":{}}"#;

    #[test]
    fn one_byte_that_is_not_text_costs_its_line_and_not_the_log() {
        let mut body = format!("{ONE}\n").into_bytes();
        body.extend_from_slice(br#"{"seq":2,"ts":"t","session":"s","type":"model_turn","payload":{"text":"a"#);
        body.push(0xff);
        body.extend_from_slice(b"\"}}\n");
        body.extend_from_slice(&[b'{', 0xe2, 0x82]);
        let reading = of_bytes(&body);
        assert_eq!(reading.events.len(), 2, "a byte that is not text took the rest of the log with it");
        assert_eq!(reading.unreadable, 1, "the torn last line was not counted as unreadable");
    }

    #[test]
    fn a_whole_log_reads_whole() {
        let reading = of_text(&format!("{ONE}\n{TWO}\n"));
        assert_eq!(reading.events.len(), 2);
        assert!(reading.is_whole());
        assert_eq!(faults_notice("s", &reading), None);
    }

    #[test]
    fn a_line_that_cannot_be_read_is_counted_rather_than_passed_over() {
        let reading = of_text(&format!("{ONE}\nTHIS IS NOT JSON {{{{\n{TWO}\n"));
        assert_eq!(reading.events.len(), 2);
        assert_eq!(reading.unreadable, 1);
        let said = faults_notice("s_probe", &reading).expect("a notice");
        assert!(said.contains("s_probe"), "{said}");
        assert!(said.contains("could not be read"), "{said}");
    }

    #[test]
    fn a_sequence_number_used_twice_is_counted_once_and_said() {
        let reading = of_text(&format!("{ONE}\n{ONE}\n{ONE}\n"));
        assert_eq!(reading.events.len(), 1, "a repeated line was counted again");
        assert_eq!(reading.repeated, 2);
        let said = faults_notice("s_probe", &reading).expect("a notice");
        assert!(said.contains("repeat a sequence number"), "{said}");
    }

    #[test]
    fn control_events_out_of_order_are_all_kept() {
        let three = ONE.replace("\"seq\":1", "\"seq\":3");
        let two = ONE.replace("\"seq\":1", "\"seq\":2");
        let reading = of_text(&format!("{three}\n{two}\n{ONE}\n"));
        assert_eq!(reading.events.len(), 3);
        assert!(reading.is_whole());
    }

    #[test]
    fn an_event_of_an_unknown_type_and_a_gap_in_the_sequence_are_said() {
        let foreign = r#"{"seq":2,"ts":"t","session":"s","type":"from_a_later_version","payload":{}}"#;
        let reading = of_text(&format!("{ONE}\n{foreign}\n"));
        assert_eq!(reading.foreign, 1);
        let said = faults_notice("s_probe", &reading).expect("a notice");
        assert!(said.contains("does not know"), "{said}");

        let four = r#"{"seq":4,"ts":"t","session":"s","type":"model_turn","payload":{}}"#;
        let gapped = of_text(&format!("{ONE}\n{TWO}\n{four}\n"));
        assert_eq!(gapped.missing, 1);
        let said = faults_notice("s_probe", &gapped).expect("a notice");
        assert!(said.contains("missing between"), "{said}");
    }
}

#[cfg(test)]
mod regular_file_gate {
    use super::*;
    use crate::storage::atomic::regular_file_tests::{check, relocated};

    #[test]
    fn session_history_refuses_a_fifo() {
        check(b"", |path| {
            let layout = Layout::at(path.parent().unwrap());
            relocated(path, &layout.session_events("example"), || of_session(&layout, "example").map(|reading| assert!(reading.events.is_empty())).map_err(|why| why.to_string()))
        });
    }

}
