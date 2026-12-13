#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub event: Option<String>,
    pub data: String,
}

#[derive(Debug, Default)]
pub struct FrameParser {
    buf: Vec<u8>,
    done: bool,
    scanned: usize,
    exceeded: bool,
    last_was_cr: bool,
}

pub const DONE: &str = "[DONE]";
const MAX_VALUE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_STREAM_BYTES: usize = 64 * 1024 * 1024;

impl FrameParser {
    pub fn new() -> FrameParser {
        FrameParser::default()
    }

    pub fn saw_done(&self) -> bool {
        self.done
    }

    pub fn push(&mut self, mut bytes: &[u8]) -> Vec<Frame> {
        let mut out = Vec::new();
        while !bytes.is_empty() && !self.exceeded {
            let room = MAX_VALUE_BYTES.saturating_sub(self.buf.len());
            if room == 0 { self.exceeded = true; self.buf.clear(); break; }
            let take = room.min(bytes.len());
            out.extend(self.push_piece(&bytes[..take]));
            bytes = &bytes[take..];
        }
        out
    }

    fn push_piece(&mut self, bytes: &[u8]) -> Vec<Frame> {
        let mut normalized = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            if byte != b'\n' || !self.last_was_cr {
                normalized.push(if byte == b'\r' { b'\n' } else { byte });
            }
            self.last_was_cr = byte == b'\r';
        }
        let bytes = normalized.as_slice();
        if self.exceeded || bytes.len() > MAX_VALUE_BYTES.saturating_sub(self.buf.len()) {
            self.exceeded = true; self.buf.clear(); return Vec::new();
        }
        self.buf.extend_from_slice(bytes);
        let mut frames = Vec::new();

        while let Some((end, skip)) = next_boundary(&self.buf[self.scanned..]) {
            let end = end + self.scanned;
            self.scanned = 0;
            let raw = self.buf.drain(..end + skip).collect::<Vec<u8>>();
            let block = &raw[..end];
            if let Some(frame) = self.parse_block(block) {
                frames.push(frame);
            }
        }
        self.scanned = self.buf.len().saturating_sub(2);
        frames
    }

    pub fn frame_within_byte_limit(&self) -> Result<(), String> {
        if self.exceeded { Err("The provider event exceeds the 16 MiB byte limit.".into()) } else { Ok(()) }
    }

    pub fn finish(&mut self) -> Option<Frame> {
        self.scanned = 0;
        self.last_was_cr = false;
        let rest = std::mem::take(&mut self.buf);
        if rest.iter().all(|b| b.is_ascii_whitespace()) {
            return None;
        }
        self.parse_block(&rest)
    }

    fn parse_block(&mut self, block: &[u8]) -> Option<Frame> {
        let text = String::from_utf8_lossy(block);
        let mut frame = Frame::default();
        let mut data_lines: Vec<&str> = Vec::new();

        for line in text.lines() {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.is_empty() || line.starts_with(':') {
                continue;
            }
            if let Some(rest) = line.strip_prefix("event:") {
                frame.event = Some(rest.trim().to_string());
            } else if let Some(rest) = line.strip_prefix("data:") {
                data_lines.push(rest.strip_prefix(' ').unwrap_or(rest));
            }
        }

        if data_lines.is_empty() && frame.event.is_none() {
            return None;
        }
        frame.data = data_lines.join("\n");
        if frame.data.trim() == DONE {
            self.done = true;
            return None;
        }
        Some(frame)
    }
}

fn next_boundary(buf: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i < buf.len() {
        if buf[i] == b'\n' {
            if buf.get(i + 1) == Some(&b'\n') {
                return Some((i, 2));
            }
            if buf.get(i + 1) == Some(&b'\r') && buf.get(i + 2) == Some(&b'\n') {
                return Some((i, 3));
            }
        }
        i += 1;
    }
    None
}

#[derive(Debug, Default)]
pub struct JsonStreamParser {
    buf: Vec<u8>,
    scanned: usize,
    start: Option<usize>,
    depth: usize,
    quoted: bool,
    escaped: bool,
    exceeded: bool,
}

impl JsonStreamParser {
    pub fn new() -> JsonStreamParser { JsonStreamParser::default() }

    pub fn push(&mut self, mut bytes: &[u8]) -> Vec<String> {
        let mut out = Vec::new();
        while !bytes.is_empty() && !self.exceeded {
            let room = MAX_VALUE_BYTES.saturating_sub(self.buf.len());
            if room == 0 { self.exceeded = true; self.buf.clear(); break; }
            let take = room.min(bytes.len());
            out.extend(self.push_piece(&bytes[..take]));
            bytes = &bytes[take..];
        }
        out
    }

    fn push_piece(&mut self, bytes: &[u8]) -> Vec<String> {
        if self.exceeded || bytes.len() > MAX_VALUE_BYTES.saturating_sub(self.buf.len()) {
            self.exceeded = true; self.buf.clear(); return Vec::new();
        }
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut at = self.scanned;
        while at < self.buf.len() {
            let byte = self.buf[at];
            if self.start.is_none() {
                if byte == b'{' { self.start = Some(at); self.depth = 1; }
            } else if self.quoted {
                if self.escaped { self.escaped = false; }
                else if byte == b'\\' { self.escaped = true; }
                else if byte == b'"' { self.quoted = false; }
            } else {
                match byte {
                    b'"' => self.quoted = true,
                    b'{' => self.depth += 1,
                    b'}' => {
                        self.depth -= 1;
                        if self.depth == 0 {
                            let start = self.start.take().unwrap_or(0);
                            out.push(String::from_utf8_lossy(&self.buf[start..=at]).into_owned());
                            self.buf.drain(..=at);
                            at = 0;
                            continue;
                        }
                    }
                    _ => {}
                }
            }
            at += 1;
        }
        self.scanned = self.buf.len();
        let separators = self.buf.iter().position(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b',' | b'[' | b']')).unwrap_or(self.buf.len());
        self.buf.drain(..separators);
        self.scanned = self.scanned.saturating_sub(separators);
        self.start = self.start.map(|start| start.saturating_sub(separators));
        out
    }

    pub fn value_within_byte_limit(&self) -> Result<(), String> {
        if self.exceeded { Err("The provider JSON value exceeds the 16 MiB byte limit.".into()) } else { Ok(()) }
    }

    pub fn finish(&mut self) -> Option<String> {
        self.scanned = 0;
        self.start = None;
        self.depth = 0;
        self.quoted = false;
        self.escaped = false;
        let rest = std::mem::take(&mut self.buf);
        let text = String::from_utf8_lossy(&rest);
        let text = text.trim().trim_matches(|c| c == ',' || c == ']' || c == '[');
        (!text.trim().is_empty()).then(|| text.trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_whole(input: &str) -> (Vec<Frame>, bool) {
        let mut p = FrameParser::new();
        let mut frames = p.push(input.as_bytes());
        frames.extend(p.finish());
        (frames, p.saw_done())
    }

    fn parse_byte_by_byte(input: &str) -> (Vec<Frame>, bool) {
        let mut p = FrameParser::new();
        let mut frames = Vec::new();
        for b in input.as_bytes() {
            frames.extend(p.push(&[*b]));
        }
        frames.extend(p.finish());
        (frames, p.saw_done())
    }

    fn parse_split_at(input: &str, at: usize) -> (Vec<Frame>, bool) {
        let bytes = input.as_bytes();
        let mut p = FrameParser::new();
        let mut frames = p.push(&bytes[..at]);
        frames.extend(p.push(&bytes[at..]));
        frames.extend(p.finish());
        (frames, p.saw_done())
    }

    const OPENAI: &str = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n",
        "data: [DONE]\n\n",
    );

    #[test]
    fn a_simple_stream_parses() {
        let (frames, done) = parse_whole(OPENAI);
        assert_eq!(frames.len(), 2);
        assert!(frames[0].data.contains("Hel"));
        assert!(done, "the sentinel must be recognized");
    }

    #[test]
    fn the_sentinel_is_not_delivered_as_a_frame() {
        let (frames, _) = parse_whole(OPENAI);
        assert!(frames.iter().all(|f| f.data != DONE));
    }

    #[test]
    fn splitting_at_every_single_offset_gives_the_identical_result() {
        let (whole, whole_done) = parse_whole(OPENAI);
        for at in 0..OPENAI.len() {
            let (split, done) = parse_split_at(OPENAI, at);
            assert_eq!(split, whole, "a split at byte {at} changed the frames");
            assert_eq!(
                done, whole_done,
                "a split at byte {at} changed the sentinel"
            );
        }
    }

    #[test]
    fn one_byte_at_a_time_gives_the_identical_result() {
        assert_eq!(parse_byte_by_byte(OPENAI), parse_whole(OPENAI));
    }

    #[test]
    fn a_frame_boundary_split_across_reads_is_still_one_boundary() {
        let bytes = OPENAI.as_bytes();
        let first_boundary = OPENAI.find("\n\n").unwrap();
        let (frames, _) = parse_split_at(OPENAI, first_boundary + 1);
        assert_eq!(frames.len(), 2);
        assert!(frames[0].data.contains("Hel") && !frames[0].data.contains("lo"));
        let _ = bytes;
    }

    #[test]
    fn a_multibyte_character_split_across_reads_survives_intact() {
        let text = "héllo wörld — 日本語 🇺🇸 café";
        let input = format!("data: {{\"t\":\"{text}\"}}\n\ndata: [DONE]\n\n");
        for at in 0..input.len() {
            let (frames, done) = parse_split_at(&input, at);
            assert_eq!(frames.len(), 1, "split at {at} lost a frame");
            assert!(
                frames[0].data.contains(text),
                "split at byte {at} corrupted the text: {}",
                frames[0].data
            );
            assert!(done);
            assert!(
                !frames[0].data.contains('\u{FFFD}'),
                "split at {at} produced U+FFFD"
            );
        }
    }

    #[test]
    fn crlf_framing_is_recognized() {
        let input = "data: {\"a\":1}\r\n\r\ndata: {\"a\":2}\r\n\r\ndata: [DONE]\r\n\r\n";
        let (frames, done) = parse_whole(input);
        assert_eq!(
            frames.len(),
            2,
            "CRLF frames must not be buffered into one lump"
        );
        assert_eq!(frames[0].data, "{\"a\":1}");
        assert!(done);
    }

    #[test]
    fn crlf_split_at_every_offset_is_stable() {
        let input = "data: {\"a\":1}\r\n\r\ndata: {\"a\":2}\r\n\r\ndata: [DONE]\r\n\r\n";
        let whole = parse_whole(input);
        for at in 0..input.len() {
            assert_eq!(parse_split_at(input, at), whole, "CRLF split at {at}");
        }
    }

    #[test]
    fn an_event_line_is_carried_for_anthropic() {
        let input = "event: content_block_delta\ndata: {\"x\":1}\n\n";
        let (frames, _) = parse_whole(input);
        assert_eq!(frames[0].event.as_deref(), Some("content_block_delta"));
        assert_eq!(frames[0].data, "{\"x\":1}");
    }

    #[test]
    fn comment_keepalives_are_ignored() {
        let input = ": ping\n\ndata: {\"a\":1}\n\n";
        let (frames, _) = parse_whole(input);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].data, "{\"a\":1}");
    }

    #[test]
    fn multi_line_data_is_joined_with_newlines() {
        let input = "data: line one\ndata: line two\n\n";
        let (frames, _) = parse_whole(input);
        assert_eq!(frames[0].data, "line one\nline two");
    }

    #[test]
    fn exactly_one_leading_space_is_stripped() {
        let (frames, _) = parse_whole("data:  x\n\n");
        assert_eq!(frames[0].data, " x");
        let (frames, _) = parse_whole("data:x\n\n");
        assert_eq!(frames[0].data, "x");
    }

    #[test]
    fn a_final_frame_without_a_trailing_blank_line_is_not_dropped() {
        let (frames, done) = parse_whole("data: {\"a\":1}");
        assert_eq!(frames.len(), 1);
        assert!(!done, "no sentinel arrived, so the stream was truncated");
    }

    #[test]
    fn a_truncated_stream_is_distinguishable_from_a_finished_one() {
        let (_, done) = parse_whole("data: {\"a\":1}\n\n");
        assert!(!done);
        let (_, done) = parse_whole("data: {\"a\":1}\n\ndata: [DONE]\n\n");
        assert!(done);
    }

    #[test]
    fn empty_input_produces_nothing() {
        let (frames, done) = parse_whole("");
        assert!(frames.is_empty());
        assert!(!done);
    }

    #[test]
    fn blank_frames_are_not_emitted() {
        let (frames, _) = parse_whole("\n\n\n\ndata: {\"a\":1}\n\n\n\n");
        assert_eq!(frames.len(), 1);
    }

    fn json_whole(input: &str) -> Vec<String> {
        let mut p = JsonStreamParser::new();
        let mut out = p.push(input.as_bytes());
        out.extend(p.finish());
        out
    }

    fn json_split_is_stable(input: &str) {
        let whole = json_whole(input);
        for at in 0..input.len() {
            let mut p = JsonStreamParser::new();
            let mut out = p.push(&input.as_bytes()[..at]);
            out.extend(p.push(&input.as_bytes()[at..]));
            out.extend(p.finish());
            assert_eq!(out, whole, "split at byte {at} of {input:?}");
            assert!(!out.iter().any(|l| l.contains('\u{FFFD}')));
        }
    }

    #[test]
    fn newline_delimited_json_parses_exactly_as_described() {
        let input = "{\"a\":1}\n{\"b\":\"日本\"}\n{\"c\":3}\n";
        assert_eq!(json_whole(input).len(), 3);
        json_split_is_stable(input);
    }

    #[test]
    fn a_json_value_without_a_trailing_newline_is_not_dropped() {
        assert_eq!(json_whole("{\"a\":1}"), vec!["{\"a\":1}".to_string()]);
    }

    #[test]
    fn a_pretty_printed_json_array_parses_into_its_elements() {
        let input = "[{\n  \"a\": 1\n}\n,\n{\n  \"b\": 2\n}\n]";
        assert_eq!(json_whole(input).len(), 2);
        json_split_is_stable(input);
    }

    #[test]
    fn a_brace_inside_a_string_does_not_close_a_value_early() {
        let input = "{\"text\":\"a } and a \\\" then {\"}\n{\"text\":\"next\"}\n";
        let out = json_whole(input);
        assert_eq!(out.len(), 2, "{out:?}");
        assert!(out[0].contains("a } and a"));
        json_split_is_stable(input);
    }

    #[test]
    fn nested_objects_are_one_value() {
        let out = json_whole("{\"a\":{\"b\":{\"c\":1}}}\n{\"d\":2}\n");
        assert_eq!(out.len(), 2);
        assert!(out[0].contains("\"c\":1"));
    }

    #[test]
    fn array_punctuation_alone_is_not_a_value() {
        let mut p = JsonStreamParser::new();
        assert!(p.push(b"[").is_empty(), "the array open is framing");
        assert_eq!(p.push(b"{\"a\":1}").len(), 1);
        assert!(p.push(b",\n]").is_empty());
        assert!(p.finish().is_none(), "only separators were left");
    }
}

#[cfg(test)]
mod peer_input_bounds {
    use super::*;
    #[test]
    fn a_peer_event_without_a_boundary_never_grows_past_the_byte_limit() {
        let started=std::time::Instant::now();
        let mut parser=FrameParser::new();
        let mut bytes=b"data: ".to_vec();bytes.extend(vec![b'x';16*1024*1024+1]);
        parser.push(&bytes);
        eprintln!("peer unfinished SSE event: supplied={} buffered={} elapsed={:?}",bytes.len(),parser.buf.len(),started.elapsed());
        assert!(parser.buf.len()<=16*1024*1024,"unbounded peer event grew the parser buffer");
        let mut control=FrameParser::new();assert_eq!(control.push(b"data: control\n\n")[0].data,"control");
    }
    #[test]
    fn a_peer_json_value_without_a_boundary_never_grows_past_the_byte_limit() {
        let started=std::time::Instant::now();
        let mut parser=JsonStreamParser::new();
        let mut bytes=b"{\"text\":\"".to_vec();bytes.extend(vec![b'x';16*1024*1024+1]);
        parser.push(&bytes);
        eprintln!("peer unfinished JSON value: supplied={} buffered={} elapsed={:?}",bytes.len(),parser.buf.len(),started.elapsed());
        assert!(parser.buf.len()<=16*1024*1024,"unbounded peer value grew the parser buffer");
        let mut control=JsonStreamParser::new();assert_eq!(control.push(b"{\"text\":\"control\"}").len(),1);
    }
}

#[cfg(test)]
mod coalesced_peer_frames {
    #[test]
    fn transport_chunk_size_does_not_change_per_value_limits() {
        let padding = "x".repeat(8 * 1024 * 1024);
        let event = format!("data: {padding}\n\n");
        let mut parser = super::FrameParser::new();
        assert_eq!(parser.push(event.repeat(3).as_bytes()).len(), 3);
        parser.frame_within_byte_limit().unwrap();
        let value = format!("{{\"value\":\"{padding}\"}}");
        let mut parser = super::JsonStreamParser::new();
        assert_eq!(parser.push(value.repeat(3).as_bytes()).len(), 3);
        parser.value_within_byte_limit().unwrap();
    }
}

#[cfg(test)]
mod finish_gates {
    use super::*;
    #[test]
    fn frame_finish_resets_the_scan_before_reuse() {
        let mut parser = FrameParser::new();
        parser.push(b"data: a long unfinished first event");
        assert_eq!(parser.finish().unwrap().data, "a long unfinished first event");
        assert_eq!(parser.push(b"data: x\n\n")[0].data, "x");
        assert!(parser.finish().is_none());
    }
    #[test]
    fn json_finish_resets_partial_quote_and_depth_before_reuse() {
        let mut parser = JsonStreamParser::new();
        parser.push(br#"{"unfinished":"escaped\"#);
        assert!(parser.finish().is_some());
        assert_eq!(parser.push(br#"{"next":1}"#), vec![r#"{"next":1}"#]);
        assert!(parser.finish().is_none());
    }
}
