#[path = "common/enforcement.rs"]
mod enforcement;

#[path = "common/reads.rs"]
mod reads;

use regex::Regex;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn a_decimal_listener_port(value: &str) -> bool {
    value.bytes().all(|byte| byte.is_ascii_digit())
        && value.parse::<u16>().is_ok_and(|port| port > 0 && port.to_string() == value)
}

fn private_terms(group: &str) -> Option<Vec<String>> {
    let path = std::env::var("RESOLUTE_PRIVATE_TERMS").ok()?;
    let body = reads::must_read(std::path::Path::new(&path));
    let mut out = Vec::new();
    let mut current = String::new();
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            current = name.to_string();
            continue;
        }
        if current == group {
            if group == "port" {
                assert!(a_decimal_listener_port(line), "The operator must replace each private port term with a nonzero canonical decimal listener port.");
            }
            out.push(regex::escape(line));
        }
    }
    if out.is_empty() { None } else { Some(out) }
}

fn private_template_rule(
    name: &'static str,
    why: &'static str,
    group: &str,
    template: &str,
) -> Option<Rule> {
    let terms = private_terms(group)?;
    let joined = terms
        .iter()
        .map(|t| t.trim_end_matches("\\*").to_string())
        .collect::<Vec<_>>()
        .join("|");
    let pattern = template.replace("{name}", &format!("(?:{joined})"));
    Some(Rule {
        name,
        why,
        pattern: Regex::new(&pattern).expect("private-template pattern"),
    })
}

fn private_rule(name: &'static str, why: &'static str, group: &str) -> Option<Rule> {
    let terms = private_terms(group)?;
    let (loose, tight): (Vec<&String>, Vec<&String>) =
        terms.iter().partition(|t| t.ends_with("\\*"));
    let mut parts: Vec<String> = Vec::new();
    if !tight.is_empty() {
        let joined = tight
            .iter()
            .map(|term| {
                let word = |ch: char| ch.is_alphanumeric() || ch == '_';
                let before = if term.chars().next().is_some_and(word) { r"\b" } else { "" };
                let after = if term.chars().next_back().is_some_and(word) { r"\b" } else { "" };
                format!("{before}(?:{term}){after}")
            })
            .collect::<Vec<_>>()
            .join("|");
        parts.push(format!(r"(?:{joined})"));
    }
    if !loose.is_empty() {
        parts.push(
            loose
                .iter()
                .map(|t| t.trim_end_matches("\\*").to_string())
                .collect::<Vec<_>>()
                .join("|"),
        );
    }
    let pattern = format!("(?i)(?:{})", parts.join("|"));
    Some(Rule {
        name,
        why,
        pattern: Regex::new(&pattern).expect("private-term pattern"),
    })
}

fn a_term_list_is_named() -> bool {
    std::env::var("RESOLUTE_PRIVATE_TERMS").is_ok()
}

fn no_term_list_is_named(what: &str) {
    assert!(
        !a_term_list_is_named(),
        "a term list is named and {what}, so this run is reporting on rules it \
         did not apply. Every group the rules read has to carry terms."
    );
    enforcement::may_stand_down(
        enforcement::REQUIRE_PRIVATE_TERMS,
        "a control that plants a private term",
        "RESOLUTE_PRIVATE_TERMS names no file, so there is no term to plant",
        "the suite again with RESOLUTE_PRIVATE_TERMS naming a term file",
    );
}

const CONDITIONAL_RULES: [&str; 7] = [
    "internal-person",
    "internal-doc-name",
    "private-spec",
    "internal-host",
    "internal-port",
    "competitor",
    "named-colleague",
];

struct Rule {
    name: &'static str,
    why: &'static str,
    pattern: Regex,
}

fn rules() -> Vec<Rule> {
    let mut rules = vec![
        Rule {
            name: "advisory",
            why: "a published security advisory identifier. \
                  Citing a published vulnerability in the source reads as a \
                  competitive attack and invites the same treatment back.",
            pattern: Regex::new(r"(?i)\b(?:GHSA-[0-9a-z]{4}-[0-9a-z]{4}-[0-9a-z]{4}|CVE-\d{4}-\d{4,7})\b")
                .expect("advisory pattern"),
        },
        Rule {
            name: "tracker-id",
            why: "an internal tracker identifier. It means nothing to a reader \
                  outside this project and it advertises that a private record \
                  exists. Write the reason it stood for instead.",
            pattern: Regex::new(
                r"\b(?:(?i:[TQ])-?\d{3}(?:[^0-9A-Z]|$)|(?i:ADR)-\d{4}(?:[^0-9A-Z]|$)|(?i:R)\d{3}(?:[^0-9A-Z]|$))",
            )
            .expect("tracker pattern"),
        },
        Rule {
            name: "session-marker",
            why: "a build-session marker. It dates the work to a private \
                  history and says nothing about the code.",
            pattern: Regex::new(r"(?i)\bS\d{2,3}\b").expect("session pattern"),
        },
        Rule {
            name: "internal-doc",
            why: "the name of a document that is not published. It points a \
                  reader at something they cannot have and confirms it exists.",
            pattern: Regex::new(
                r"\b(?:the tracker|pm status|[Tt]he decision record|ADR-\d+|[Tt]he ADR|[Tt]he deferred list|[Tt]he worklist|[Tt]he sweep entry|[Tt]he private pointer)\b",
            )
            .expect("document pattern"),
        },
        Rule {
            name: "attributed-rule",
            why: "a design decision attributed to a person rather than stated \
                  with its reason. \"He ruled X\" becomes \"X, because …\".",
            pattern: Regex::new(
                r"(?i)(?:\b(?:his words|he ruled|his rulings?|as he put it|he said|his own instruction|I asked him|asked him|ask him|he asked|his call|his instruction|go to him|drawer rows?|drawer walk)\b|\bhis\b|\b(?:he|she) (?:has now ruled|signed off|approved|removed|cut|killed|scrapped|dropped|struck|deferred|un-deferred|overruled|reversed|rejected|insisted|preferred|objected|confirmed|clarified|wants|needs|wanted|chose|picked|named|gave|hit|asked for)\b|\bwe (?:agreed|decided|ruled|chose|settled|concluded|determined|picked|resolved|judged|established)\b|\bquestions?\s+\d{1,2}(?:\.\d+)?[a-z]\b|\bquestion 0\.\d)",
            )
            .expect("attribution pattern"),
        },
        Rule {
            name: "first-person",
            why: "first-person narration. A comment documents the code, not the \
                  person who wrote it, and an admission about a past mistake \
                  belongs in the change that fixed it.",
            pattern: Regex::new(r"(?:^|[^\w'’])(?:I |I'd|I've|I'm|I'll|I’d|I’ve|I’m|I’ll|I[,;:.)]|my |myself\b|by me\b|(?:cost|took|bit|showed|taught|surprised|forced|told) me\b)")
                .expect("first-person pattern"),
        },
        Rule {
            name: "build-date",
            why: "a date in prose. It says WHEN in a private history something \
                  was decided or found, which is not a fact about the software \
                  and points at a record the reader cannot have.",
            pattern: Regex::new(r"\b20\d\d-\d\d-\d\d\b|\b20\d\d/[01]\d/[0-3]\d\b|\b[0-3]?\d/[01]?\d/20\d\d\b|\b\d{1,2}(?:st|nd|rd|th)? (?:of )?(?:January|February|March|April|May|June|July|August|September|October|November|December),? 20\d\d\b|\b(?:January|February|March|April|May|June|July|August|September|October|November|December) \d{1,2}(?:st|nd|rd|th)?, 20\d\d\b").expect("date pattern"),
        },
        Rule {
            name: "proposal-item",
            why: "an identifier from the private design record — a drawer row, \
                  or one of its sub-items. It means nothing outside this \
                  project; write the thing it stands for.",
            pattern: Regex::new(r"(?:^|[^0-9A-Za-z_])(?:(?:D1[0-9]|D[1-9]|[SC][1-9]|E[1-7]|H[1-9]|W[1-9])(?:[^0-9A-Za-z_]|$)|(?:d1[0-9]|d[1-9])[-_])")
                .expect("proposal pattern"),
        },
        Rule {
            name: "build-history",
            why: "a private build history measured in working sessions. How long \
                  a defect went unnoticed here is not a fact about the software.",
            pattern: Regex::new(
                r"(?i)\b(?:cost|carried|took|spent|stayed|hid|lasted|invisible|unnoticed|undetected|persisted|lingered|no caller|unread)\b[^.\n]{0,45}\b(?:two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|[2-9]|\d\d+)\s+(?:whole\s+|working\s+|build\s+)?sessions\b|\bfor a long time\b|\btook (?:months|weeks)\b|\bcosts? (?:a|an|us|me)(?: an?)? (?:whole )?(?:session|evening|afternoon)\b|\bbitten this build\b|\b(?:across|over) (?:two|three|four|five|several|many) sessions\b|\bevery session since\b|\brefused by the harness\b",
            )
            .expect("history pattern"),
        },
        Rule {
            name: "private-proposal",
            why: "a private design document, named. **Not a bare `proposal`**: \
                  the context-clearing screen draws a PROPOSAL of rows for the \
                  user to pick from, which is the product's own word for its own \
                  object. What is refused is the shape that can only mean the \
                  document — it SAYING something, being BROKEN by an audit, being \
                  CITED by number, or owning a noun.",
            pattern: Regex::new(
                r"(?i)\b(?:the|this|that) (?:[\w-]+ )?proposal(?:'s|’s)? (?:said|says|say|calls? for|called for|asked|wanted|requires?|required|declares?|declared|names?|named|puts?|has|had|gave|gives?|condensed|original|describes?|described|specifies|specified|defines?|defined|sets? out|states?|stated|mandates?|mandated|ruled|rules|expects?|expected|assumes?|assumed|forbids?|forbade|allows?|allowed|treats?|treated|leaves?|left|asserts?|asserted|claims?|claimed|prescribes?|stipulates?|demands?|insists?|intends?|intended|meant|reads?|lists?|listed|is silent|does not|never)\b|\bbroke the proposal\b|\b(?:version \w+|\d+) of the (?:[\w-]+ )?proposal\b|\bthe proposal(?:'s|’s) \w+|\b(?:per|under|against|according to) the (?:[\w-]+ )?proposal\b|\bthe (?:original|design|accepted|private|internal|earlier|first|attack-surface|ecosystem) proposal\b|\bcontradicts? the proposal\b|\bsee the proposal\b|\bwritten against the proposal\b|\bproposal section \d|\bthe proposal was broken\b",
            )
            .expect("private-proposal pattern"),
        },
        Rule {
            name: "private-mock",
            why: "a private design artifact — a UI mock, a wireframe, a written \
                  description — cited as the authority for a number or a layout. \
                  A reader has none of them, so the citation explains nothing \
                  and the value it justifies reads as arbitrary. State what the \
                  code does and why the number is the number.",
            pattern: Regex::new(
                r"(?i)\b(?:the mock(?:'s|’s)? (?:says|shows|uses|writes|renders|supplies|loads|sleeps|puts|cycles|reserves|own|version|order|choice|cap|number|value|layout|arithmetic|demonstration|table|colour|color|spacing|padding|margin|width|height|gap|alignment|indent|position)|mock: `|mock: [a-z]|the mockup|the wireframe|the written description|the design file|worked examples?)\b",
            )
            .expect("private-mock pattern"),
        },
        Rule {
            name: "worded-step",
            why: "a numbered step from the design document, spelled as a word. \
                  Every chapter rule needs a digit, so `step eight` walks past \
                  all of them, and `step_eights` inside an identifier has no \
                  word boundary in front of it either. Write the rule the step \
                  stood for.",
            pattern: Regex::new(
                r"(?i)(?:(?:step|phase|section|chapter|part|decision)_(?:one|two|three|four|five|six|seven|eight|nine|ten|\d{1,2})s?(?:[^A-Za-z]|$)|\b(?:step|phase|section|chapter|part|decision) (?:one|two|three|four|five|six|seven|eight|nine|ten)(?:'|\u{2019})?s\b|\b(?:per|under|from|see|in|against|by) (?:step|phase|section|chapter) (?:one|two|three|four|five|six|seven|eight|nine|ten)\b|\b(?:step|phase|section|chapter|part|decision) (?:one|two|three|four|five|six|seven|eight|nine|ten|\d{1,2}) (?:said|says|settled|settles|decided|decides|ruled|rules|required|requires|calls for|called for|is where|was where|gave|gives|declared|declares|specified|specifies|left|leaves|built|introduced)\b)",
            )
            .expect("worded-step pattern"),
        },
        Rule {
            name: "numbered-phase",
            why: "a numbered phase of a build plan. `Phase 2` groups things \
                  without saying what the group IS, and a reader with no plan \
                  cannot look it up, so it is a chapter citation wearing a \
                  different word. `worded-step` cannot see it: its identifier \
                  form needs an underscore and its spaced forms need a word \
                  spelling or a following decision verb, so bare `Phase 2` and \
                  the run-together `phase2` in a FILE NAME both walk past it. \
                  Name the area the group stands for.",
            pattern: Regex::new(
                r"(?i)phase[ _-]?\d{1,2}(?:[^0-9]|$)",
            )
            .expect("numbered-phase pattern"),
        },
        Rule {
            name: "dedotted-citation",
            why: "a chapter citation that lost its dot. Stripping `13.2` to \
                  `132`, or spelling it out, leaves a number every chapter \
                  rule walks past: they all need a DOTTED number, and the \
                  worded rule needs the noun in front of the word form. \
                  Narrow and measured: the digit branch fires only where the \
                  number modifies a following noun, so an HTTP status, a file \
                  mode and a bit count stay quiet, and the word branch stops \
                  at nineteen because twenty-and-a-unit is a real compound. \
                  The third branch catches a citation that BEGINS an \
                  identifier, which has neither the trailing `s` the word \
                  branch wants nor the leading underscore both want; a real \
                  value list carries the pair in the middle instead. \
                  Write the rule the citation stood for.",
            pattern: Regex::new(
                r"(?i)(?:_\d{1,3}_(?:name|section|step|table|list|rule|gate|flag|column|row|field)s?|_(?:one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen)_(?:one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen)s(?:[^a-z]|$)|(?:^|[^a-z0-9_])(?:one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen)_(?:one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen)_)",
            )
            .expect("dedotted-citation pattern"),
        },
        Rule {
            name: "worded-decimal-citation",
            why: "a chapter citation spelled as a decimal in words. Writing \
                  `2.1` as `two point one` keeps the citation and loses every \
                  character the other chapter rules key on: the de-dotted rule \
                  wants the two number words adjacent, the worded rule wants \
                  the noun in front, and the rest all want a digit. The number word \
                  must sit immediately before `point`, so `a five point plan` and `checkpoint one` \
                  stay quiet. Write the rule the citation stood for.",
            pattern: Regex::new(
                r"(?i)(?:^|[^A-Za-z])(?:one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen)[ _-]point[ _-](?:zero|one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen)(?:[^A-Za-z]|$)",
            )
            .expect("worded-decimal-citation pattern"),
        },
        Rule {
            name: "spec-reference",
            why: "the private design document, in prose. \"The spec says\" tells \
                  a reader that an authority exists which they cannot consult, \
                  and it explains nothing: write the rule it stands for, so the \
                  claim can be checked against the code beside it.",
            pattern: Regex::new(
                r"(?i:\bthe specs?\b|\bthe specification\b|\bspec section\b|\bthe spec's\b|\bthe specification's\b)|(?:^|[\s(*/>])Spec:",
            )
            .expect("spec-reference pattern"),
        },
    ];
    rules.extend(private_template_rule(
        "named-colleague",
        "a name used as the source of a decision. What the reader needs is the \
         reason, and a name is not one. The shape is what this looks for: an \
         agent is asked to do work and is never asked what it thinks.",
        "colleague",
        r"(?i)\b(?:{name}(?:'s|’s)? (?:said|says|ruled|asked|wrote|agreed|agrees|thinks|thought|wanted|wants|reckons|suggested|ruling|rulings|opinion|opinions|view|views|call|instruction|instructions|decided|decides|overruled|overrules|vetoed|insisted|insists|objected|objects|objection|objections|disagreed|disagrees|preferred|prefers|preference|preferences|approved|approves|rejected|rejects|believes|believed|verdict|judgement|judgment|blessing|complaint|concern|concerns|reservation|reservations|signed off)|ask(?:ed)? {name}|per {name}|according to {name}|at {name}(?:'s|’s) request|{name} and i|i and {name}|{name} (?:was|were|has been|had been) (?:asked|overruled|right|wrong|consulted))\b",
    ));
    rules.extend(private_rule(
        "competitor",
        "a competitor's product named in the source. The engineering reasoning \
         stays; whose product it is not, goes.",
        "competitor",
    ));
    rules.extend(private_rule(
        "internal-host",
        "a home directory or an account on the machine this was built on. A \
         path from one machine is worth nothing on another, and it publishes a \
         layout nobody outside can use. The account names live in the term \
         file: a rule that catches a build host cannot spell one.",
        "account",
    ));
    rules.extend(private_template_rule(
        "internal-port",
        "a private console port. Configure the listener in local operator settings instead of publishing a private endpoint.",
        "port",
        r"\b{name}\b",
    ));
    rules.extend(private_rule(
        "internal-person",
        "a person's name. A decision attributed to a person is weaker \
         documentation than the reason behind it, and a colleague's name in \
         shipped source is not the colleague's choice.",
        "person",
    ));
    rules.extend(private_rule(
        "internal-doc-name",
        "the literal name of a document that is not published. It points a \
         reader at something they cannot have and confirms it exists.",
        "document",
    ));
    rules.extend(private_rule(
        "private-spec",
        "the private design document, named. A published file whose subject is \
         a document the reader can never obtain is the same fault as publishing \
         the document: it advertises that a private record exists and gives \
         them no way in. The software stands on its own or it does not ship.",
        "spec",
    ));
    rules
}

fn unquoted(line: &str, carried: Option<char>) -> (String, Option<char>) {
    let mut out = String::with_capacity(line.len());
    let mut closer = carried;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match closer {
            Some(end) => {
                if ch == '\\' && end == '"' && chars.peek().is_some() {
                    chars.next();
                    out.push_str("  ");
                    continue;
                }
                if ch == end {
                    closer = None;
                }
                out.push(' ');
            }
            None => match ch {
                '"' | '`' => {
                    closer = Some(ch);
                    out.push(' ');
                }
                '\u{201C}' => {
                    closer = Some('\u{201D}');
                    out.push(' ');
                }
                _ => out.push(ch),
            },
        }
    }
    let carry = match closer {
        Some('"') if line.trim_end().ends_with('\\') => Some('"'),
        _ => None,
    };
    (out, carry)
}

fn strip_date_data(line: &str) -> String {
    static SHAPES: std::sync::OnceLock<Vec<Regex>> = std::sync::OnceLock::new();
    let shapes = SHAPES.get_or_init(|| {
        vec![
            Regex::new(r"20\d\d-\d\d-\d\d[T ]\d").expect("timestamp"),
            Regex::new(r#"['"]20\d\d-\d\d-\d\d['"]"#).expect("hugged"),
        ]
    });
    let mut out = line.to_string();
    for rx in shapes {
        out = rx.replace_all(&out, "  ").into_owned();
    }
    let mut cleaned = String::with_capacity(out.len());
    let mut inside = false;
    for ch in out.chars() {
        if ch == '`' {
            inside = !inside;
            cleaned.push(' ');
        } else if inside {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }
    cleaned
}

fn is_calendar_fact(line: &str) -> bool {
    static WEEKDAY: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let weekday = WEEKDAY.get_or_init(|| {
        Regex::new(
            r"(?i)\b20\d\d-\d\d-\d\d\b[^.]{0,24}\b(?:mon|tues|wednes|thurs|fri|satur|sun)day\b",
        )
        .expect("weekday pattern")
    });
    weekday.is_match(line) || line.contains("-02-29")
}

fn is_markdown_display(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with('>')
        || t.starts_with('|')
        || t.starts_with("- ")
        || t.starts_with("* ")
        || t.starts_with("+ ")
        || t.chars().next().is_some_and(|c| c.is_ascii_digit()) && t.contains(". ")
}

fn scan(files: &[(String, String)]) -> BTreeMap<(String, &'static str), usize> {
    let rules = rules();
    let mut counts: BTreeMap<(String, &'static str), usize> = BTreeMap::new();
    for (rel, text) in files {
        let machine = machine_written(rel);
        let markdown = rel.ends_with(".md");
        let mut fenced = false;
        let mut carried: Option<char> = None;
        for line in text.lines() {
            if markdown && line.trim_start().starts_with("```") {
                fenced = !fenced;
                continue;
            }
            let (reported_speech_removed, carry) = unquoted(line, carried);
            carried = carry;
            let date_prose = strip_date_data(line);
            let displayed = markdown && (fenced || is_markdown_display(line));
            for rule in rules.iter().filter(|rule| !is_rule_source(rel) || CONDITIONAL_RULES.contains(&rule.name)) {
                if machine && NARRATION_RULES.contains(&rule.name) {
                    continue;
                }
                let hay: &str = match rule.name {
                    "first-person" if displayed => continue,
                    "first-person" => &reported_speech_removed,
                    "build-date" if is_calendar_fact(line) => continue,
                    "build-date" => &date_prose,
                    _ => line,
                };
                let hits = rule.pattern.find_iter(hay).count();
                if hits > 0 {
                    *counts.entry((rel.clone(), rule.name)).or_insert(0) += hits;
                }
            }
        }
    }
    counts
}

fn scan_wrapped(files: &[(String, String)]) -> BTreeMap<(String, &'static str), usize> {
    let rules = rules();
    let mut counts: BTreeMap<(String, &'static str), usize> = BTreeMap::new();
    for (rel, text) in files {
        if rel.ends_with(".md") {
            continue;
        }
        let is_comment = |line: &str| {
            let t = line.trim_start();
            t.starts_with("//") || t.starts_with('#')
        };
        fn strip(line: &str) -> &str {
            let t = line.trim_start();
            let t = t
                .strip_prefix("///")
                .or_else(|| t.strip_prefix("//!"))
                .or_else(|| t.strip_prefix("//"))
                .or_else(|| t.strip_prefix('#'))
                .unwrap_or(t);
            t.trim()
        }
        let lines: Vec<&str> = text.lines().collect();
        let mut start = 0usize;
        while start < lines.len() {
            if !is_comment(lines[start]) {
                start += 1;
                continue;
            }
            let mut end = start;
            while end < lines.len() && is_comment(lines[end]) {
                end += 1;
            }
            let run = &lines[start..end];
            start = end;
            if run.len() < 2 {
                continue;
            }
            let joined = run.iter().map(|l| strip(l)).collect::<Vec<_>>().join(" ");
            let (joined_unquoted, _) = unquoted(&joined, None);
            let joined_dateless = strip_date_data(&joined);
            for rule in rules.iter().filter(|rule| !is_rule_source(rel) || CONDITIONAL_RULES.contains(&rule.name)) {
                let hay: &str = match rule.name {
                    "first-person" => &joined_unquoted,
                    "build-date" => &joined_dateless,
                    _ => &joined,
                };
                let visible_per_line = run.iter().any(|line| {
                    let per_line: &str = match rule.name {
                        "first-person" => return rule.pattern.is_match(&unquoted(line, None).0),
                        "build-date" => return rule.pattern.is_match(&strip_date_data(line)),
                        _ => line,
                    };
                    rule.pattern.is_match(per_line)
                });
                if visible_per_line {
                    continue;
                }
                let hits = rule.pattern.find_iter(hay).count();
                if hits > 0 {
                    *counts.entry((rel.clone(), rule.name)).or_insert(0) += hits;
                }
            }
        }
    }
    counts
}

pub fn word_boundaries_of(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 8);
    let mut previous: Option<char> = None;
    for held in line.chars() {
        let boundary = held.is_ascii_uppercase()
            && previous
                .is_some_and(|before| before.is_ascii_lowercase() || before.is_ascii_digit());
        if boundary {
            out.push(' ');
        }
        out.push(held);
        previous = Some(held);
    }
    out
}

fn scan_camel_case(files: &[(String, String)]) -> BTreeMap<(String, &'static str), usize> {
    let rules = rules();
    let mut counts: BTreeMap<(String, &'static str), usize> = BTreeMap::new();
    for (rel, text) in files {
        for line in text.lines() {
            let joined = word_boundaries_of(line);
            if joined == line {
                continue;
            }
            for rule in rules.iter().filter(|rule| !is_rule_source(rel) || CONDITIONAL_RULES.contains(&rule.name)) {
                if !CONDITIONAL_RULES.contains(&rule.name) {
                    continue;
                }
                let before = rule.pattern.find_iter(line).count();
                let after = rule.pattern.find_iter(joined.as_str()).count();
                if after > before {
                    *counts.entry((rel.clone(), rule.name)).or_insert(0) += after - before;
                }
            }
        }
    }
    counts
}

fn scan_identifiers(files: &[(String, String)]) -> BTreeMap<(String, &'static str), usize> {
    let rules = rules();
    let mut counts: BTreeMap<(String, &'static str), usize> = BTreeMap::new();
    for (rel, text) in files {
        for line in text.lines() {
            if !line.contains('_') {
                continue;
            }
            let joined = line.replace('_', " ");
            for rule in rules.iter().filter(|rule| !is_rule_source(rel) || CONDITIONAL_RULES.contains(&rule.name)) {
                if rule.name == "first-person" || rule.name == "build-date" {
                    continue;
                }
                let before = rule.pattern.find_iter(line).count();
                let after = rule.pattern.find_iter(joined.as_str()).count();
                if after > before {
                    *counts.entry((rel.clone(), rule.name)).or_insert(0) += after - before;
                }
            }
        }
    }
    counts
}

fn scan_normalized(files: &[(String, String)]) -> BTreeMap<(String, &'static str), usize> {
    let rules = rules();
    let placeholder = Regex::new(r"<[A-Za-z0-9_ -]{1,12}>").expect("placeholder pattern");
    let mut counts: BTreeMap<(String, &'static str), usize> = BTreeMap::new();
    for (rel, text) in files {
        for line in text.lines() {
            let stripped: String = line
                .chars()
                .filter(|c| {
                    !matches!(
                        c,
                        '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}' | '\u{ad}'
                    )
                })
                .collect();
            let normalized = placeholder.replace_all(&stripped, "").into_owned();
            if normalized == line {
                continue;
            }
            for rule in rules.iter().filter(|rule| !is_rule_source(rel) || CONDITIONAL_RULES.contains(&rule.name)) {
                let before = rule.pattern.find_iter(line).count();
                let after = rule.pattern.find_iter(normalized.as_str()).count();
                if after > before {
                    *counts.entry((rel.clone(), rule.name)).or_insert(0) += after - before;
                }
            }
        }
    }
    counts
}

const ALLOWED: &[(&str, &str, usize, &str)] = &[
    (
        "AUTHORS.md",
        "internal-person",
        6,
        "the credit roster is the one file whose purpose is naming people, and \
         being listed in it is the consent the rule elsewhere protects",
    ),
    (
        "LICENSE",
        "build-date",
        2,
        "the same license, reproduced VERBATIM at the repository root where \
         readers and forges look for it. Its two dates are the license's own \
         publication date and patent clause date, not a record of this project",
    ),
    (
        "crates/resolute/LICENSE",
        "build-date",
        2,
        "the license is reproduced VERBATIM and carries its own publication \
         date in its heading and one more in its patent clause. Editing either \
         would change the text of the license this software is released under, \
         which is the one file in the tree nobody may rewrite. These dates \
         belong to third-party license text",
    ),
    (
        "crates/resolute/THIRD-PARTY-LICENSES",
        "build-date",
        1,
        "generated from the crates cargo links and the assets the binary \
         embeds. Every line is somebody else's license prose reproduced \
         verbatim because their terms require it, and the date the rule finds \
         is the publication date in a font license's own heading. Nobody \
         writes this file and nothing in it may be reworded without breaking \
         the license it reproduces",
    ),
    (
        "crates/resolute/assets/dashboard/",
        "build-date",
        2,
        "the license texts the web build copies in beside the bundle, \
         reproduced verbatim because their terms require it. The date is the \
         publication date in the font license's own heading, and editing it \
         would change the text of somebody else's license",
    ),
    (
        "dashboard/public/",
        "build-date",
        1,
        "the font license, reproduced VERBATIM because its terms require it. \
         The date is the publication date in its own heading, and editing it \
         would change the text of a license nobody here may rewrite. Vite \
         copies this directory into the bundle, so the same file is allowed \
         twice: once as source and once as build output",
    ),
    (
        "dashboard/src/fonts/",
        "build-date",
        1,
        "the font's license, kept beside the font so the terms it ships under \
         are readable next to bytes no text scanner can open. It is the same \
         verbatim text as the copy the build output carries",
    ),
    (
        "dashboard/src/fonts/",
        "proposal-item",
        1,
        "a woff2 font, read as printable runs because it is not text. The \
         rule looks for a letter followed by a digit and a compressed font is \
         full of byte pairs of that shape. It is the same file the build \
         output carries",
    ),
    (
        "dashboard/src/components/Notes.tsx",
        "proposal-item",
        3,
        "the heading buttons of a markdown editor's toolbar. They are labeled \
         H1, H2 and H3 because that is what a markdown heading is called, and \
         the rule looks for a letter followed by a digit. The row dies if the \
         toolbar loses them",
    ),
];

const NARRATION_RULES: &[&str] = &[
    "first-person",
    "build-date",
    "build-history",
    "proposal-item",
];

const NOT_WRITTEN_BY_A_PERSON: &[&str] = &["crates/resolute/assets/dashboard/assets/"];

fn machine_written(rel: &str) -> bool {
    NOT_WRITTEN_BY_A_PERSON
        .iter()
        .any(|prefix| rel.starts_with(prefix))
}

const SHORTEST_RUN: usize = 4;

fn printable_runs(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for byte in bytes {
        if byte.is_ascii_graphic() || *byte == b' ' {
            current.push(*byte as char);
        } else {
            if current.len() >= SHORTEST_RUN {
                out.push(std::mem::take(&mut current));
            } else {
                current.clear();
            }
        }
    }
    if current.len() >= SHORTEST_RUN {
        out.push(current);
    }
    out
}

fn allowance_covers(entry: &str, rel: &str) -> bool {
    if let Some(prefix) = entry.strip_suffix('/') {
        rel.starts_with(prefix) && rel.as_bytes().get(prefix.len()) == Some(&b'/')
    } else {
        entry == rel
    }
}

fn violations(
    counts: &BTreeMap<(String, &'static str), usize>,
    allowed: &[(&str, &str, usize, &str)],
) -> Vec<String> {
    let reasons: BTreeMap<&'static str, &'static str> =
        rules().into_iter().map(|r| (r.name, r.why)).collect();
    let mut out = Vec::new();
    for ((rel, category), found) in counts {
        let permitted = allowed
            .iter()
            .find(|(path, cat, ..)| allowance_covers(path, rel) && cat == category)
            .map(|(.., count, _)| *count)
            .unwrap_or(0);
        if *found > permitted {
            let why = reasons.get(category).copied().unwrap_or("");
            out.push(format!(
                "{rel}: {found} {category} reference(s), permitted {permitted}.\n    {why}"
            ));
        }
    }
    out
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the crate lives at <repo>/crates/resolute")
        .to_path_buf()
}

fn is_rule_source(rel: &str) -> bool {
    rel == "crates/resolute/tests/internal_reference_gate.rs"
}

const UNWALKED: &[&str] = &[
    ".git",
    "target",
    "dist",
    "work",
    "node_modules",
    "__pycache__",
    ".venv",
];

fn repository_text(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
    for entry in reads::absent_or_list(dir) {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name == ".git" { continue; }
        if path.is_dir() {
            if UNWALKED.contains(&name.as_str()) {
                continue;
            }
            repository_text(&path, root, out);
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.len() > 8 * 1024 * 1024 {
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(text) => out.push((rel, text)),
            Err(_) => {
                let runs = printable_runs(&crate::reads::must_read_bytes(&path));
                if !runs.is_empty() {
                    out.push((rel, runs.join("\n")));
                }
            }
        }
    }
}

fn repository_files() -> Vec<(String, String)> {
    let root = repo_root();
    let mut out = Vec::new();
    repository_text(&root, &root, &mut out);
    out.sort();
    assert!(
        out.len() >= 400,
        "the walk came to {} readable files, which cannot be the whole \
         repository — it has stopped seeing something",
        out.len()
    );
    for required in [
        "README.md",
        "AUTHORS.md",
        "SECURITY.md",
        "crates/resolute/src/daemon/webhook.rs",
        "crates/resolute/docs/releasing.md",
        "crates/resolute/assets/modes/deep-reasoning/resolute.toml",
        "crates/resolute/Cargo.toml",
    ] {
        assert!(
            out.iter().any(|(rel, _)| rel == required),
            "{required} is not in the walk, so this gate cannot see it"
        );
    }
    out
}

#[test]
fn nothing_internal_is_in_this_repository() {
    let files = repository_files();
    let counts = scan(&files);
    let found = violations(&counts, ALLOWED);
    assert!(
        found.is_empty(),
        "\n\nInternal references in the tree:\n\n{}\n\n\
         Rewrite the line so it still says WHAT the code does and WHY, without \
         saying WHO decided it, WHEN in a private history, or WHAT went wrong. \
         A comment reduced to nothing is a regression, not a fix.\n",
        found.join("\n\n")
    );
}

#[test]
fn no_rule_hides_inside_a_camel_case_identifier() {
    let files = repository_files();
    let found = violations(&scan_camel_case(&files), ALLOWED);
    assert!(
        found.is_empty(),
        "\n\nA name a private term is spelled into, with a capital letter where its \
         word boundary should be, is still that term:\n\n{}\n",
        found.join("\n")
    );
}

#[test]
fn control_the_camel_case_walk_reads_a_term_spelled_into_a_name() {
    let Some(terms) = private_terms("competitor") else {
        no_term_list_is_named("the competitor group carries no terms");
        return;
    };
    let term = terms[0].replace('\\', "");
    let planted = format!("export function {term}Icon() {{}}");
    let files = vec![("probe.tsx".to_string(), planted.clone())];

    assert!(
        !scan_camel_case(&files).is_empty(),
        "a private term with a capital letter where its word boundary should be is \
         read as no term at all, so the walk above passes for everything: {planted}"
    );
    let plain = vec![(
        "probe.tsx".to_string(),
        "export function ClipIcon() {}".to_string(),
    )];
    assert!(
        scan_camel_case(&plain).is_empty(),
        "the walk reports a name carrying no term at all, so what it reports cannot \
         be acted on"
    );
}

#[test]
fn no_rule_hides_across_a_wrapped_comment() {
    let files = repository_files();
    let counts = scan_wrapped(&files);
    let found = violations(&counts, &[]);
    assert!(
        found.is_empty(),
        "\n\nInternal references that only appear once a wrapped comment is \
         read as one sentence:\n\n{}\n\n\
         These are invisible to a line-by-line read. Rewrite the sentence, do \
         not simply re-wrap it.\n",
        found.join("\n\n")
    );
}

#[test]
fn no_rule_hides_inside_an_identifier() {
    let files = repository_files();
    let found = violations(&scan_identifiers(&files), ALLOWED);
    assert!(
        found.is_empty(),
        "\n\nA reference with an underscore where its word boundary should be \
         is still a reference:\n\n{}\n",
        found.join("\n")
    );
}

#[test]
fn no_rule_hides_behind_a_placeholder() {
    let files = repository_files();
    let found = violations(&scan_normalized(&files), ALLOWED);
    assert!(
        found.is_empty(),
        "\n\nA reference with a placeholder or a zero-width character through \
         the middle of it is still a reference:\n\n{}\n",
        found.join("\n")
    );
}

#[test]
fn control_a_reference_broken_by_a_placeholder_is_reported() {
    let Some(terms) = private_terms("person") else {
        no_term_list_is_named("the person group carries no terms");
        return;
    };
    let term = terms[0].replace('\\', "");
    let (head, tail) = term.split_at(3);
    let planted = vec![(
        "src/x.rs".to_string(),
        format!("// The zero-width form renders as {head}\u{200b}{tail} to any reader.\n"),
    )];
    assert!(
        !violations(&scan_normalized(&planted), &[]).is_empty(),
        "a name broken by a zero-width character went unreported"
    );
    assert!(
        violations(&scan(&planted), &[]).is_empty(),
        "the per-line scan already saw it, so this pass proves nothing"
    );

    let bracketed = vec![(
        "src/y.rs".to_string(),
        format!("// Written {head}<ZWSP>{tail} it matches no pattern at all.\n"),
    )];
    assert!(
        !violations(&scan_normalized(&bracketed), &[]).is_empty(),
        "a name broken by an inline placeholder went unreported"
    );
    assert!(
        violations(&scan(&bracketed), &[]).is_empty(),
        "the per-line scan already saw the bracketed form"
    );
}

#[test]
fn control_a_reference_inside_an_identifier_is_reported() {
    let files = vec![(
        "planted/env.rs".to_string(),
        "        let n = std::env::var(\"S404_THREADS\");".to_string(),
    )];
    assert!(
        scan(&files).is_empty(),
        "the per-line scan saw the planted identifier, so this control proves \
         nothing about the pass that exists to catch it"
    );
    assert!(
        !scan_identifiers(&files).is_empty(),
        "the identifier scan did not report a tracker id inside a name"
    );
}

#[test]
fn control_an_identifier_reference_is_not_counted_twice() {
    let files = vec![(
        "planted/plain.rs".to_string(),
        "        // closed under T904, with an under_scored name beside it".to_string(),
    )];
    assert!(
        !scan(&files).is_empty(),
        "the plant must be visible per line"
    );
    assert!(
        scan_identifiers(&files).is_empty(),
        "the identifier scan double-counted a reference the line scan already \
         reports"
    );
}

#[test]
fn control_a_reference_split_across_two_lines_is_reported() {
    let planted = vec![(
        "planted.rs".to_string(),
        "// a sentence that names the
// spec across a line break
"
        .to_string(),
    )];
    let wrapped = scan_wrapped(&planted);
    assert_eq!(
        wrapped
            .get(&("planted.rs".to_string(), "spec-reference"))
            .copied(),
        Some(1),
        "the wrapped scan did not see a reference split across the break"
    );
    assert!(
        scan(&planted).is_empty(),
        "the line scan saw it, so this control proves nothing about wrapping"
    );
}

#[test]
fn control_an_unwrapped_reference_is_not_counted_twice() {
    let planted = vec![(
        "planted.rs".to_string(),
        "// a sentence that names the spec
// and then carries on
"
        .to_string(),
    )];
    assert!(
        scan_wrapped(&planted).is_empty(),
        "a reference a single line already carries was counted a second time"
    );
    assert!(
        !scan(&planted).is_empty(),
        "the line scan missed it, so this control is aimed at nothing"
    );
}

#[test]
fn control_a_reference_inside_a_binary_is_seen() {
    let planted = b"\x00\x01OpenType\x00T904 rail\x00\xff\xfe";
    let runs = printable_runs(planted).join("\n");
    let counts = scan(&[("some/font.woff2".to_string(), runs)]);
    let found = violations(&counts, ALLOWED);
    assert!(
        !found.is_empty(),
        "a tracker identifier sits in this binary's printable runs and the walk \
         reports nothing. A file that ships unread is where a finding hides \
         for ever."
    );
}

#[test]
fn control_printable_runs_ignores_noise_too_short_to_hold_a_word() {
    assert!(printable_runs(&[0x00, b'a', 0x00, b'b', 0xff]).is_empty());
    assert_eq!(printable_runs(b"\x00hello\x00"), vec!["hello".to_string()]);
}

#[test]
fn every_allowance_is_still_needed_and_still_explained() {
    let counts = scan(&repository_files());
    for (path, category, permitted, why) in ALLOWED {
        let found: usize = counts
            .iter()
            .filter(|((rel, cat), _)| allowance_covers(path, rel) && cat == category)
            .map(|(_, n)| *n)
            .sum();
        assert!(
            !why.trim().is_empty(),
            "{path} is excused from {category} with no reason written down"
        );
        let rule_is_live = rules().iter().any(|r| r.name == *category);
        assert!(
            found > 0 || !rule_is_live,
            "{path} is excused from {category} and no longer matches it. \
             Delete the row; an exception nobody needs is a hole nobody sees."
        );
        assert!(
            found <= *permitted,
            "{path} has {found} {category} reference(s) against {permitted} \
             permitted. An allowance may only shrink."
        );
    }
    for (_, category, ..) in ALLOWED {
        assert!(
            rules().iter().any(|r| r.name == *category) || CONDITIONAL_RULES.contains(category),
            "{category} is excused but no rule defines it"
        );
    }
}

fn plants() -> Vec<(&'static str, String)> {
    vec![
        (
            "advisory",
            "// see GHSA-0000-0000-0000 for the shape of it".into(),
        ),
        (
            "tracker-id",
            "// closed under T000, which is a tracker identifier".into(),
        ),
        (
            "session-marker",
            "// found in S00 while walking the tree".into(),
        ),
        (
            "internal-doc",
            "// the rest of it is on the deferred list".into(),
        ),
        (
            "attributed-rule",
            "// he ruled that the gate comes first".into(),
        ),
        ("first-person", "// I had this wrong the first time".into()),
        (
            "build-date",
            "// settled on 2000-01-01 after the walk".into(),
        ),
        (
            "proposal-item",
            "// D11 W9: the confinement row, from the drawer".into(),
        ),
        ("proposal-item", "let dir = tmp(\"d17-setup\");".into()),
        ("proposal-item", "let rig = rig(\"d9_gate\");".into()),
        (
            "build-history",
            "// this cost two whole sessions to find".into(),
        ),
        (
            "competitor",
            format!(
                "// {} solves this a different way",
                private_terms("competitor")
                    .and_then(|terms| terms.first().cloned())
                    .map(|term| term.replace('\\', ""))
                    .unwrap_or_else(|| "a competitor".to_string())
            ),
        ),
        ("named-colleague", {
            let who = private_terms("colleague")
                .and_then(|terms| terms.first().cloned())
                .map(|term| term.replace('\\', ""))
                .unwrap_or_else(|| "a colleague".to_string());
            format!("// {who} asked for this and {who}'s ruling was to keep it")
        }),
        (
            "private-proposal",
            "//! **The proposal said this machinery already existed.**".into(),
        ),
        (
            "private-proposal",
            "//! This is the control the proposal calls for, and it exists".into(),
        ),
        (
            "private-proposal",
            "/// The choice is not final - 7 of the proposal: the operator can".into(),
        ),
        (
            "private-proposal",
            "//! and it broke the proposal. This suite is that audit".into(),
        ),
        (
            "private-proposal",
            "//! the proposal's condensed blocks are a separate step".into(),
        ),
        (
            "private-mock",
            "/// The divider character. The mock uses `=`, full width.".into(),
        ),
        (
            "private-mock",
            "/// The right margin when right-aligning. Mock: `width - len - 2`.".into(),
        ),
        (
            "worded-step",
            "// what step eight settled, and step_eights in a name too".into(),
        ),
        (
            "numbered-phase",
            "// cleared in phase 2, and phase_1 of the plan before it".into(),
        ),
        (
            "dedotted-citation",
            "// x_four_eights_plan is one, and so is a_31_name".into(),
        ),
        (
            "worded-decimal-citation",
            "// the two point one payload tables are where the fields come from".into(),
        ),
        (
            "spec-reference",
            "// the spec says the daemon retries once before falling back".into(),
        ),
    ]
}

#[test]
fn control_every_category_fires_on_a_planted_line() {
    let mut dead = Vec::new();
    for (category, line) in plants() {
        let files = vec![(format!("planted/{category}.rs"), line.clone())];
        let counts = scan(&files);
        let hit = counts
            .iter()
            .any(|((_, name), count)| *name == category && *count > 0);
        if !hit {
            if CONDITIONAL_RULES.contains(&category)
                && rules().iter().all(|rule| rule.name != category)
            {
                continue;
            }
            dead.push(format!("{category} did not fire on {line:?}"));
        }
    }
    assert!(
        dead.is_empty(),
        "\n\nA check with nothing to catch is a comment that compiles:\n  {}\n",
        dead.join("\n  ")
    );
    for (category, line) in plants() {
        if CONDITIONAL_RULES.contains(&category) && rules().iter().all(|rule| rule.name != category)
        {
            continue;
        }
        let counts = scan(&[(format!("planted/{category}.rs"), line.clone())]);
        let fired: Vec<&str> = counts.keys().map(|(_, name)| *name).collect();
        assert!(
            fired.contains(&category),
            "{category} is not among {fired:?} for {line:?}"
        );
    }
    for rule in rules() {
        if CONDITIONAL_RULES.contains(&rule.name) {
            continue;
        }
        assert!(
            plants().iter().any(|(name, _)| *name == rule.name),
            "the {} rule has no planted line, so nothing proves it fires",
            rule.name
        );
    }
}

#[test]
fn control_every_build_date_alternative_fires() {
    for line in [
        "// settled on 2000-01-01 after the walk",
        "// last touched 2000/01/01",
        "// 01/01/2000: the order changed",
        "// decided 1 January 2000",
        "// decided on the 1st of January 2000",
        "// changed January 1, 2000",
    ] {
        let counts = scan(&[("planted/date.rs".to_string(), line.to_string())]);
        assert!(
            counts
                .iter()
                .any(|((_, name), count)| *name == "build-date" && *count > 0),
            "no build-date branch fired on {line:?}"
        );
    }
    for line in [
        "// the 1st of the month, which was a Saturday in August 2026",
        "// free tier withdrawn Feb 2026",
    ] {
        let counts = scan(&[("planted/ok.rs".to_string(), line.to_string())]);
        assert!(
            !counts
                .iter()
                .any(|((_, name), count)| *name == "build-date" && *count > 0),
            "build-date is a wall: it fired on {line:?}"
        );
    }
}

#[test]
fn control_the_hyphenated_tracker_form_is_reported() {
    for line in [
        "// closed under T-000",
        "// filed as Q-000",
        "// see ADR-0000 for the shape",
        "// recorded as R000",
    ] {
        let counts = scan(&[("planted/tracker.rs".to_string(), line.to_string())]);
        assert!(
            counts
                .iter()
                .any(|((_, name), count)| *name == "tracker-id" && *count > 0),
            "the hyphenated tracker form went unreported: {line:?}"
        );
    }
}

#[test]
fn control_every_spec_reference_alternative_fires() {
    for line in [
        "// the spec says the daemon retries once before falling back",
        "// the specs disagree about which side owns the timeout",
        "// the specification requires a reply within the grace period",
        "// spec section 4 is where the ordering comes from",
        "// the spec's wording is what settled the default",
        "// the specification's own table gives 300 as the ceiling",
        "/// Seconds before detach. Spec: default 30, range 0-300.",
    ] {
        let counts = scan(&[("planted/spec.rs".to_string(), line.to_string())]);
        assert!(
            counts
                .iter()
                .any(|((_, name), count)| *name == "spec-reference" && *count > 0),
            "no spec-reference branch fired on {line:?}"
        );
    }
    for line in [
        "// the HTTP spec puts the header here",
        "// the JSON-RPC specification calls this a notification",
        "// warns on under-spec hardware and proceeds anyway",
        "fn add(spec: &NewServer) -> Result<(), String> {",
        "    cat > \"$TOP/SPECS/resolute.spec\" <<EOF",
    ] {
        let counts = scan(&[("planted/ok.rs".to_string(), line.to_string())]);
        assert!(
            !counts
                .iter()
                .any(|((_, name), count)| *name == "spec-reference" && *count > 0),
            "spec-reference is a wall: it fired on {line:?}"
        );
    }
}

#[test]
fn control_the_lower_case_form_is_caught_too() {
    for line in [
        "let dir = tmp(\"t000-worker\");",
        "let rig = rig(\"q000-wait\");",
        "# HIS RULING, 2000-01-01: the gate comes first",
    ] {
        let counts = scan(&[("planted/lower.rs".to_string(), line.to_string())]);
        assert!(
            !counts.is_empty(),
            "the lower-case or upper-case form went unseen: {line:?}"
        );
    }
}

#[test]
fn control_a_tracker_id_run_together_with_a_word_is_caught() {
    for line in [
        "        let rig = rig(\"t334release\");",
        "        let home = tmp(\"t313write\");",
        "        let n = std::env::var(\"T904_THREADS\");",
        "        let dir = fixtures.join(\"q039wait\");",
    ] {
        let counts = scan(&[("planted/runtogether.rs".to_string(), line.to_string())]);
        assert!(
            counts
                .iter()
                .any(|((_, name), count)| *name == "tracker-id" && *count > 0),
            "a tracker id with a letter run together behind it went unseen: {line:?}"
        );
    }
}

#[test]
fn control_a_vendor_workspace_id_is_not_a_tracker_id() {
    for line in [
        "const WORKSPACE: &str = \"T024BE7LD\";",
        "            \"team_id\": \"T024BE7LD\",",
        "        assert_eq!(message.team.as_deref(), Some(\"T024BE7LD\"));",
    ] {
        let counts = scan(&[("planted/vendor.rs".to_string(), line.to_string())]);
        assert!(
            !counts
                .iter()
                .any(|((_, name), count)| *name == "tracker-id" && *count > 0),
            "tracker-id is a wall: it fired on a vendor workspace identifier: {line:?}"
        );
    }
}

#[test]
fn control_ordinary_engineering_prose_is_left_alone() {
    let clean = "\
// The permission prompt asks before the first write in a session, because an
// operator who has not been asked cannot have consented. The threshold is
// configurable and the owner of the machine may lift it; it asks, it does not
// wall. Reads are exempt: nothing is destroyed by looking, and prompting on
// every read trains the operator to answer yes without reading the question.
// Rate limited to ten a second so a runaway loop cannot bury the terminal.
// The health tracker was built and nothing pinged anything, which is why the
// probe below drives it rather than asserting on the type.";
    let counts = scan(&[("clean/example.rs".to_string(), clean.to_string())]);
    assert!(
        counts.is_empty(),
        "the scanner fired on prose that is exactly what it must permit: {counts:?}"
    );
}

#[test]
fn control_reported_speech_is_not_narration() {
    let quoted = "\
    Reply::text(\"I should not be here.\"),
    const CLEAR_CONFIRMATION: &str = \"I understand\";
    \"I could not record that, so I may ask again. The reason given \\
     was: {reason}\",
    /// \"I am finished with this — take it back.\" The content leaves the window";
    let counts = scan(&[("quoted/example.rs".to_string(), quoted.to_string())]);
    assert!(
        counts.is_empty(),
        "reported speech was read as narration: {counts:?}"
    );

    let mixed = "// the message says \"I could not\" and I had that wrong";
    let counts = scan(&[("mixed/example.rs".to_string(), mixed.to_string())]);
    assert!(
        counts.iter().any(|((_, name), _)| *name == "first-person"),
        "narration beside a quotation was not caught: {counts:?}"
    );
}

#[test]
fn control_a_planted_reference_is_reported() {
    let files = vec![(
        "crates/resolute/src/brand/new.rs".to_string(),
        "// he ruled this in S000, see T000".to_string(),
    )];
    let found = violations(&scan(&files), ALLOWED);
    assert!(
        !found.is_empty(),
        "a reference in a file nothing excuses was not reported"
    );
    assert!(
        found.iter().any(|v| v.contains("brand/new.rs")),
        "the finding does not name the file: {found:?}"
    );

    let over = vec![(
        "AUTHORS.md".to_string(),
        "| the tracker | closed under T000 | see S000 |".to_string(),
    )];
    let found = violations(&scan(&over), ALLOWED);
    assert!(
        !found.is_empty(),
        "an excused file was silent past its own allowance"
    );
}

mod coverage {
    use super::{UNWALKED, repo_root, repository_files};
    use std::process::Command;

    fn tracked() -> Vec<String> {
        let out = Command::new("git")
            .args(["ls-files", "-z"])
            .current_dir(repo_root())
            .output()
            .expect(
                "`git ls-files` could not be run. This assertion measures the walk against \
                 what git publishes, and without git there is no definition of that.",
            );
        assert!(
            out.status.success(),
            "`git ls-files` failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8_lossy(&out.stdout);
        let files: Vec<String> = text
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect();
        assert!(
            files.len() >= 400,
            "git reports {} tracked files, which cannot be this repository",
            files.len()
        );
        files
    }

    fn why_unread(rel: &str) -> Option<String> {
        let mut parts: Vec<&str> = rel.split('/').collect();
        parts.pop();
        for (index, segment) in parts.iter().enumerate() {
            if UNWALKED.contains(segment) {
                return Some(format!(
                    "tracked, but it sits inside {}/, which the walk refuses to enter. \
                     A directory is refused because nothing in it is authored — so a \
                     TRACKED file in one is either misfiled or the refusal is wrong.",
                    parts[..=index].join("/")
                ));
            }
        }
        let full = repo_root().join(rel);
        let Ok(meta) = std::fs::metadata(&full) else {
            return Some(
                "tracked by git and not on disk. Nothing can scan a file that is not here."
                    .to_string(),
            );
        };
        if meta.len() > 8 * 1024 * 1024 {
            return Some(format!(
                "over the 8 MiB ceiling at {} bytes, so the walk steps over it",
                meta.len()
            ));
        }
        if std::fs::read_to_string(&full).is_err() {
            if super::printable_runs(&crate::reads::must_read_bytes(&full)).is_empty() {
                return Some(
                    "does not read back as UTF-8 and carries no printable run long \
                     enough to hold a word, so there is no text in it to read."
                        .to_string(),
                );
            }
            return None;
        }
        None
    }

    fn names_carrying_a_reference(paths: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        for path in paths {
            let separated = path.replace(['/', '_', '-', '.'], " ");
            for rule in super::rules() {
                if rule.name == "build-date" {
                    continue;
                }
                if rule.pattern.is_match(path) || rule.pattern.is_match(&separated) {
                    out.push(format!("{path}: {} in the NAME", rule.name));
                }
            }
        }
        out
    }

    #[test]
    fn no_tracked_file_is_empty() {
        let listing = std::process::Command::new("git")
            .args(["ls-files", "-s", "-z"])
            .current_dir(super::repo_root())
            .output()
            .expect("git should list the index");
        let mut empty: Vec<String> = Vec::new();
        for entry in String::from_utf8_lossy(&listing.stdout).split('\0') {
            let Some((meta, path)) = entry.split_once('\t') else {
                continue;
            };
            let Some(blob) = meta.split_whitespace().nth(1) else {
                continue;
            };
            let size = std::process::Command::new("git")
                .args(["cat-file", "-s", blob])
                .current_dir(super::repo_root())
                .output()
                .expect("git should size a blob");
            if String::from_utf8_lossy(&size.stdout).trim() == "0" {
                empty.push(path.to_string());
            }
        }
        assert!(
            empty.is_empty(),
            "\n\nThese ship as zero bytes:\n\n  {}\n\n\
             A placeholder that holds a directory open, or a file a shell left \
             behind, reads to a stranger as a thing with a purpose. Delete it.\n\
             This reads the INDEX, because the index is what a push uploads: a \
             file staged empty and then written to on disk publishes zero bytes.\n",
            empty.join("\n  ")
        );
    }

    #[test]
    fn no_file_is_named_after_something_internal() {
        let found = names_carrying_a_reference(&tracked());
        assert!(
            found.is_empty(),
            "\n\nA path publishes as surely as the bytes inside it:\n\n{}\n",
            found.join("\n")
        );
    }

    #[test]
    fn control_a_name_carrying_a_reference_is_reported() {
        for planted in [
            "crates/resolute/tests/fixtures/t904_conflict/mod.rs",
            "crates/resolute/tests/s904-regression.rs",
        ] {
            assert!(
                !names_carrying_a_reference(&[planted.to_string()]).is_empty(),
                "{planted} was not reported, so this check cannot see its own class"
            );
        }
        assert!(
            names_carrying_a_reference(&["crates/resolute/src/mcp/stdio.rs".to_string()])
                .is_empty(),
            "an ordinary module path was reported"
        );
    }

    #[test]
    fn a_binary_whose_text_no_scanner_can_reach_ships_its_license_in_plain_sight() {
        let root = super::repo_root();
        let mut unaccompanied = Vec::new();
        for rel in tracked() {
            let full = root.join(&rel);
            let bytes = crate::reads::absent_or_read_bytes(&full);
            if std::str::from_utf8(&bytes).is_ok() {
                continue;
            }
            let Some(dir) = std::path::Path::new(&rel).parent() else {
                continue;
            };
            let parent = dir.parent();
            let siblings: Vec<String> = tracked()
                .into_iter()
                .filter(|other| {
                    let held = std::path::Path::new(other).parent();
                    held == Some(dir) || (parent.is_some() && held == parent)
                })
                .collect();
            let has_license = siblings.iter().any(|other| {
                let name = other.rsplit('/').next().unwrap_or(other).to_uppercase();
                (name.contains("LICEN") || name.contains("OFL") || name.contains("COPYING"))
                    && std::fs::read_to_string(root.join(other)).is_ok()
            });
            if !has_license {
                unaccompanied.push(rel);
            }
        }
        assert!(
            unaccompanied.is_empty(),
            "\n\nThese ship as bytes no text scanner can read as prose, and no \
             readable license sits beside them:\n\n  {}\n\n\
             A font stores its family name, its copyright and its vendor in a \
             table this walk cannot open. The cheap guarantee is that whatever \
             those bytes say, the terms they ship under are readable next to \
             them and are read by this walk. Put the license beside the asset.\n",
            unaccompanied.join("\n  ")
        );
    }

    #[test]
    fn every_file_that_publishes_is_read_by_the_walk() {
        let holes: Vec<String> = tracked()
            .iter()
            .filter_map(|rel| why_unread(rel).map(|why| format!("  {rel}\n      {why}")))
            .collect();
        assert!(
            holes.is_empty(),
            "\n\nThese files publish and no content scanner reads them:\n\n{}\n\n\
             Either bring the file inside the walk, or establish that it does not \
             publish. A file that ships unread is where a finding hides for ever.\n",
            holes.join("\n")
        );
    }

    #[test]
    fn the_walk_reads_the_repository_and_not_the_leftovers() {
        let tracked = tracked();
        let read: std::collections::BTreeSet<String> =
            repository_files().into_iter().map(|(rel, _)| rel).collect();
        let both = tracked.iter().filter(|rel| read.contains(*rel)).count();
        assert!(
            both >= 400,
            "the walk reads {both} of the {} files git tracks, which is too few to be \
             the repository — it has stopped seeing something",
            tracked.len()
        );
    }

    #[test]
    fn the_walk_has_no_whole_file_exemption() {
        assert!(why_unread("crates/resolute/tests/internal_reference_gate.rs").is_none());
    }

    #[test]
    fn control_a_file_the_walk_cannot_read_is_reported() {
        for (planted, expected) in [
            ("crates/resolute/dist/install.sh", "refuses to enter"),
            ("crates/resolute/src/nothing-is-here.rs", "not on disk"),
        ] {
            let why = why_unread(planted)
                .unwrap_or_else(|| panic!("{planted} was reported as readable by the walk"));
            assert!(
                why.contains(expected),
                "{planted} was reported unread for the wrong reason: {why}"
            );
        }
    }
}

mod artifacts {
    use super::{CONDITIONAL_RULES, Rule, enforcement, no_term_list_is_named, private_terms, rules};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    const RULES_FOR_COMPILED_OUTPUT: &[&str] = &[
        "advisory",
        "internal-person",
        "named-colleague",
        "internal-host",
        "internal-port",
        "internal-doc",
        "attributed-rule",
        "build-history",
        "private-spec",
        "spec-reference",
    ];

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Surface {
        Authored,
        Compiled,
    }

    struct Channel {
        name: &'static str,
        surface: Surface,
        text: String,
    }

    fn dist_dir() -> PathBuf {
        super::repo_root().join("crates/resolute/dist")
    }

    fn stdout_of(program: &str, args: &[&str]) -> Option<String> {
        let out = Command::new(program)
            .args(args)
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    const ELF_64_BIT_LITTLE_ENDIAN: [u8; 2] = [2, 1];
    const SECTION_WITHOUT_BYTES: u64 = 8;
    const SECTION_OF_INSTRUCTIONS: u64 = 4;
    const SHORTEST_STRING: usize = 6;

    fn strings_in(bytes: &[u8]) -> String {
        super::printable_runs(bytes).into_iter().filter(|run| run.len() >= SHORTEST_STRING).map(|run| run + "\n").collect()
    }

    fn outside_the_instructions(bytes: &[u8]) -> Option<String> {
        if bytes.get(4..6) != Some(&ELF_64_BIT_LITTLE_ENDIAN[..]) {
            return None;
        }
        let field = |at: usize, width: usize| {
            bytes.get(at..at.checked_add(width)?).map(|held| held.iter().rev().fold(0u64, |sum, byte| sum << 8 | u64::from(*byte)))
        };
        let index = |at: usize, width: usize| field(at, width).and_then(|value| usize::try_from(value).ok());
        let (table, size, count) = (index(0x28, 8)?, index(0x3a, 2)?, index(0x3c, 2)?);
        if count == 0 {
            return None;
        }
        let mut text = String::new();
        for section in 0..count {
            let at = table.checked_add(section.checked_mul(size)?)?;
            let (kind, flags) = (field(at + 4, 4)?, field(at + 8, 8)?);
            if kind == SECTION_WITHOUT_BYTES || flags & SECTION_OF_INSTRUCTIONS != 0 {
                continue;
            }
            let (offset, length) = (index(at + 0x18, 8)?, index(at + 0x20, 8)?);
            text.push_str(&strings_in(bytes.get(offset..offset.checked_add(length)?)?));
        }
        Some(text)
    }

    #[test]
    fn a_binary_is_read_outside_its_instructions_and_its_data_still_reads() {
        let Some(binary) = artifacts().into_iter().find(|path| crate::reads::must_read_bytes(path).starts_with(b"\x7fELF")) else {
            crate::enforcement::may_stand_down(
                crate::enforcement::REQUIRE_PACKAGES,
                "reading a released binary outside its instructions",
                &format!("there is no released binary in {}", dist_dir().display()),
                "crates/resolute/ops/build-release.sh, then this gate",
            );
            return;
        };
        let bytes = std::fs::read(&binary).unwrap();
        let outside = outside_the_instructions(&bytes).unwrap_or_else(|| panic!("{} was not read as a 64-bit little-endian ELF", binary.display()));
        let whole = strings_in(&bytes);
        assert!(
            outside.contains("is not a configuration key, and the loader drops keys it does not"),
            "the control failed: a sentence the binary carries as data was not read from {}",
            binary.display()
        );
        assert!(whole.len() > outside.len(), "the control failed: the whole file read no more than its data sections, so nothing was left out");
        for split in whole.lines().filter(|line| line.starts_with("his once") || line.starts_with("his call")) {
            assert!(!outside.lines().any(|line| line == split), "`{split}` was read from {}'s instructions as if it were text", binary.display());
        }
    }

    fn channels(path: &Path) -> Vec<Channel> {
        let name = path.to_string_lossy().to_string();
        let mut magic = [0u8; 4];
        let is_elf = std::fs::File::open(path)
            .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut magic).map(|()| f))
            .is_ok()
            && magic == *b"\x7fELF";
        let mut out = Vec::new();
        if is_elf {
            let outside = outside_the_instructions(&crate::reads::must_read_bytes(path));
            if let Some(text) = outside.or_else(|| stdout_of("strings", &["-n", "6", &name])) {
                out.push(Channel {
                    name: "the binary's sections outside its instructions",
                    surface: Surface::Compiled,
                    text,
                });
            }
            if let Some(text) = stdout_of("readelf", &["-p", ".comment", &name]) {
                out.push(Channel {
                    name: "the binary's comment section",
                    surface: Surface::Compiled,
                    text,
                });
            }
        } else if name.ends_with(".deb") {
            if let Some(text) = stdout_of("dpkg-deb", &["-f", &name]) {
                out.push(Channel {
                    name: "the package control fields",
                    surface: Surface::Authored,
                    text,
                });
            }
            for script in ["preinst", "postinst", "prerm", "postrm", "config"] {
                if let Some(text) = stdout_of("dpkg-deb", &["-I", &name, script]) {
                    out.push(Channel {
                        name: "a maintainer script",
                        surface: Surface::Authored,
                        text,
                    });
                }
            }
            if let Some(text) = stdout_of("dpkg-deb", &["-c", &name]) {
                out.push(Channel {
                    name: "the installed file listing",
                    surface: Surface::Compiled,
                    text,
                });
            }
        } else if name.ends_with(".tar.gz") {
            if let Some(text) = stdout_of("tar", &["-tzf", &name]) {
                out.push(Channel {
                    name: "the archive's file listing",
                    surface: Surface::Compiled,
                    text,
                });
            }
        } else if name.ends_with(".rpm") {
            if let Some(text) = stdout_of("rpm", &["-qip", &name]) {
                out.push(Channel {
                    name: "the package header",
                    surface: Surface::Authored,
                    text,
                });
            }
            if let Some(text) = stdout_of("rpm", &["-q", "--scripts", "-p", &name]) {
                out.push(Channel {
                    name: "the package scriptlets",
                    surface: Surface::Authored,
                    text,
                });
            }
            if let Some(text) = stdout_of("rpm", &["-qlp", &name]) {
                out.push(Channel {
                    name: "the installed file listing",
                    surface: Surface::Compiled,
                    text,
                });
            }
        } else {
            out.push(Channel {
                name: "the file itself",
                surface: Surface::Authored,
                text: crate::reads::must_read(path),
            });
        }
        out
    }

    fn applicable(surface: Surface) -> Vec<Rule> {
        rules()
            .into_iter()
            .filter(|rule| {
                surface == Surface::Authored || RULES_FOR_COMPILED_OUTPUT.contains(&rule.name)
            })
            .collect()
    }

    fn read_back(path: &Path) -> Vec<String> {
        let mut found = Vec::new();
        let channels = channels(path);
        assert!(
            !channels.is_empty(),
            "no reader produced any text for {}, so nothing about it was \
             checked. Either the tool for its kind is missing or the kind is \
             one this gate does not recognize — both are holes, not passes.",
            path.display()
        );
        for channel in channels {
            assert!(
                !channel.text.trim().is_empty(),
                "{} came back empty for {}, so this scan read nothing",
                channel.name,
                path.display()
            );
            for rule in applicable(channel.surface) {
                for line in channel.text.lines() {
                    if let Some(hit) = rule.pattern.find(line) {
                        found.push(format!(
                            "  {} [{}] via {}: {:?}\n      in: {}",
                            path.file_name().unwrap_or_default().to_string_lossy(),
                            rule.name,
                            channel.name,
                            hit.as_str(),
                            line.trim().chars().take(120).collect::<String>()
                        ));
                    }
                }
            }
        }
        found
    }

    fn newest_source() -> Option<std::time::SystemTime> {
        fn walk(dir: &Path, newest: &mut Option<std::time::SystemTime>) {
            for entry in crate::reads::absent_or_list(dir) {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, newest);
                } else if let Ok(modified) = entry.metadata().and_then(|m| m.modified())
                    && newest.is_none_or(|current| modified > current) {
                        *newest = Some(modified);
                    }
            }
        }
        let crate_root = super::repo_root().join("crates/resolute");
        let mut newest = None;
        for under in ["src", "assets"] {
            walk(&crate_root.join(under), &mut newest);
        }
        newest
    }

    fn artifacts() -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = crate::reads::absent_or_list(&dist_dir())
            .into_iter()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        out.sort();
        out
    }

    #[test]
    fn every_release_artifact_reads_back_clean() {
        if !dist_dir().is_dir() {
            crate::enforcement::may_stand_down(
                crate::enforcement::REQUIRE_PACKAGES,
                "reading back the release artifacts",
                &format!("there is no release directory at {}", dist_dir().display()),
                "crates/resolute/ops/build-release.sh, then this gate",
            );
            return;
        }
        let artifacts = artifacts();
        assert!(
            !artifacts.is_empty(),
            "{} exists and is empty. A release directory with nothing in \
             it is a build that half-ran, and this check would otherwise \
             report it as clean.",
            dist_dir().display()
        );
        for suffix in [".deb", ".rpm"] {
            assert!(
                artifacts
                    .iter()
                    .any(|p| p.to_string_lossy().ends_with(suffix)),
                "{} holds no {suffix}. The packages are read by different \
                 tools than the binary is, so a missing one is a whole \
                 channel unread rather than a channel that came back \
                 clean.",
                dist_dir().display()
            );
        }
        if let Some(newest) = artifacts.first().and(newest_source()) {
            for artifact in &artifacts {
                let built = std::fs::metadata(artifact).and_then(|m| m.modified()).ok();
                if built.is_some_and(|b| b < newest) {
                    panic!(
                        "\n\n{} is older than the source it was built from. Reading \
                         it back tells you about a product that no longer exists. \
                         Rebuild it, or remove {} — an absent release directory is \
                         honest and a stale one is not.\n",
                        artifact.display(),
                        dist_dir().display()
                    );
                }
            }
        }
        let found: Vec<String> = artifacts.iter().flat_map(|p| read_back(p)).collect();
        assert!(
            found.is_empty(),
            "\n\nInternal material in a built artifact:\n\n{}\n\nThe source \
             cannot show these: a compiler and a packager write them. Fix the \
             build that produced them, then rebuild — editing the artifact is \
             not a fix, because the next build undoes it.\n",
            found.join("\n")
        );
    }

    #[test]
    fn the_reading_tools_are_present() {
        for tool in ["strings", "readelf", "dpkg-deb", "rpm"] {
            let found = std::env::var_os("PATH")
                .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(tool).is_file()))
                .unwrap_or(false);
            assert!(
                found,
                "{tool} is not on PATH. Without it a whole channel of the \
                 artifact goes unread and the scan of it passes silently."
            );
        }
    }

    #[test]
    fn control_the_discovery_finds_a_file_that_is_there() {
        if let Some(reason) = enforcement::scratch_short_of(1024 * 1024) {
            enforcement::stood_down(
                "artifact discovery fixtures",
                Some(&reason),
                "cargo test --test internal_reference_gate after the operator frees scratch space",
            );
            return;
        }
        let dir = resolute::storage::scratch::root().join(format!("resolute-artifact-discovery-control-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        std::fs::write(
            dir.join("resolute_0.0.0_amd64.deb"),
            b"not really a package",
        )
        .expect("the plant is written");
        let entries: Vec<PathBuf> = std::fs::read_dir(&dir)
            .expect("the directory reads")
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(
            entries.len(),
            1,
            "the same walk `artifacts` performs found {} files where one was \
             planted",
            entries.len()
        );
    }

    #[test]
    fn control_a_planted_artifact_is_reported() {
        if let Some(reason) = enforcement::scratch_short_of(1024 * 1024) {
            enforcement::stood_down(
                "artifact readback fixtures",
                Some(&reason),
                "cargo test --test internal_reference_gate after the operator frees scratch space",
            );
            return;
        }
        let dir = resolute::storage::scratch::root().join(format!("resolute-artifact-readback-control-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        let planted = dir.join("install.sh");
        let Some(account) = private_terms("account") else {
            std::fs::remove_dir_all(&dir).ok();
            no_term_list_is_named("the account group carries no terms");
            return;
        };
        let needle = account[0].replace('\\', "");
        std::fs::write(
            &planted,
            format!("#!/bin/sh\n# rendered from {needle}/Resolute at build time\nexit 0\n"),
        )
        .expect("the plant is written");
        let found = read_back(&planted);
        std::fs::remove_dir_all(&dir).ok();
        assert!(
            found.iter().any(|f| f.contains("internal-host")),
            "a planted build-host path in a rendered artifact was not reported: {found:?}"
        );
    }

    #[test]
    fn private_console_ports_are_checked_in_compiled_output() {
        use std::io::Write;
        let Some(terms) = private_terms("port") else {
            no_term_list_is_named("the port group carries no terms");
            return;
        };
        let unavailable = |reason: &str| {
            enforcement::stood_down("private-port compiled artifact", Some(reason), "this gate with a C compiler and sufficient scratch space");
            enforcement::may_stand_down(enforcement::REQUIRE_PRIVATE_TERMS, "private-port compiled artifact", reason, "this gate with a C compiler and sufficient scratch space");
        };
        if let Some(reason) = enforcement::scratch_short_of(1024 * 1024) {
            unavailable(&reason);
            return;
        }
        if Command::new("cc").arg("--version").output().is_err() {
            unavailable("a C compiler is absent");
            return;
        }
        struct Artifact(PathBuf);
        impl Drop for Artifact {
            fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
        }
        let room = Artifact(resolute::storage::scratch::root().join(format!("private-port-artifact-{}", std::process::id())));
        std::fs::create_dir_all(&room.0).unwrap();
        let binary = room.0.join("listener");
        let mut data = String::from("fixture-marker");
        for term in &terms {
            assert!(term.parse::<u16>().is_ok_and(|port| port > 0), "private ports must be decimal listener ports");
            data.push_str(&format!("\\nlistener=http://localhost:{term}/\\ncount=9{term}0"));
        }
        let source = format!("#include <stdio.h>\nint main(void) {{ puts(\"{data}\"); return 0; }}\n");
        let mut child = Command::new("cc").args(["-x", "c", "-o"]).arg(&binary).arg("-").stdin(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(source.as_bytes()).unwrap();
        assert!(child.wait().unwrap().success(), "the artifact compiler failed");
        assert!(channels(&binary).iter().any(|channel| channel.surface == Surface::Compiled && channel.text.contains("fixture-marker")), "the compiled reader did not see its ordinary control");
        let found = read_back(&binary);
        assert_eq!(found.iter().filter(|finding| finding.contains("[internal-port]")).count(), terms.len(), "a planted private port escaped the compiled channel or matched a larger number");
    }

    #[test]
    fn control_every_compiled_rule_name_matches_a_real_rule() {
        let names: Vec<&str> = rules().iter().map(|r| r.name).collect();
        for wanted in RULES_FOR_COMPILED_OUTPUT {
            if CONDITIONAL_RULES.contains(wanted) && !names.contains(wanted) {
                no_term_list_is_named(&format!("`{wanted}` is not among the rules"));
                continue;
            }
            assert!(
                names.contains(wanted),
                "{wanted} is applied to compiled output and is not a rule. The \
                 compiled surface has been enforcing one rule fewer than it reads."
            );
        }
        let expected = RULES_FOR_COMPILED_OUTPUT
            .iter()
            .filter(|w| names.contains(w))
            .count();
        assert!(
            applicable(Surface::Compiled).len() == expected,
            "the compiled surface resolved to {} rules for {} names",
            applicable(Surface::Compiled).len(),
            expected
        );
        assert!(
            applicable(Surface::Authored).len() > applicable(Surface::Compiled).len(),
            "authored text takes every rule and compiled output takes a subset; \
             they have become the same list"
        );
    }
}

#[test]
fn every_rule_that_reads_a_term_list_is_loaded_wherever_one_is_named() {
    let live: Vec<&str> = rules()
        .iter()
        .map(|r| r.name)
        .filter(|n| CONDITIONAL_RULES.contains(n))
        .collect();
    let missing: Vec<&str> = CONDITIONAL_RULES
        .iter()
        .filter(|name| !live.contains(name))
        .copied()
        .collect();

    if !a_term_list_is_named() {
        assert!(
            live.is_empty(),
            "no term list is named and {} of these rules loaded anyway, so they \
             are reading terms from somewhere this gate does not know about: \
             {live:?}",
            live.len()
        );
        enforcement::may_stand_down(
            enforcement::REQUIRE_PRIVATE_TERMS,
            &format!("{} rules that read a term list", CONDITIONAL_RULES.len()),
            "RESOLUTE_PRIVATE_TERMS names no file, so those rules hold no terms \
             and every other test here reports green over the rules that are left",
            "the suite again with RESOLUTE_PRIVATE_TERMS naming a term file",
        );
        return;
    }

    assert!(
        missing.is_empty(),
        "a term list is named and {} of {} rules that read it did not load, so \
         every other test in this gate is reporting green over a smaller set of \
         rules than it names. Each group a rule reads has to carry terms: \
         {missing:?}",
        missing.len(),
        CONDITIONAL_RULES.len()
    );
}

#[test]
fn private_console_port_terms_require_canonical_decimal_listener_values() {
    for port in [1, u16::MAX] {
        let term = port.to_string();
        assert!(a_decimal_listener_port(&term));
        for invalid in [format!("+{term}"), format!("0{term}"), format!("{term}*"), format!("{term}.0")] {
            assert!(!a_decimal_listener_port(&invalid));
        }
    }
    for invalid in [String::new(), "listener".to_string(), 0.to_string(), (u32::from(u16::MAX) + 1).to_string()] {
        assert!(!a_decimal_listener_port(&invalid));
    }
}

#[test]
fn private_console_ports_are_reported_without_matching_larger_numbers() {
    let Some(terms) = private_terms("port") else {
        no_term_list_is_named("the port group carries no terms");
        return;
    };
    let rules = rules();
    let rule = rules.iter().find(|rule| rule.name == "internal-port").expect("private console ports need an authored rule");
    for term in terms {
        let port: u16 = term.parse().expect("private ports must be decimal ports");
        assert_ne!(port, 0, "private ports must name a real listener");
        for text in [format!("http://localhost:{term}/console"), format!("console port {term}"), format!("--port={term}")] {
            assert!(rule.pattern.is_match(&text), "a private console port escaped authored text");
            let files = vec![("crates/resolute/src/listener.rs".to_string(), text)];
            assert!(scan(&files).keys().any(|(_, category)| *category == "internal-port"), "the authored scanner dropped a private console port");
        }
        for text in [format!("9{term}0"), format!("count_{term}_items")] {
            assert!(!rule.pattern.is_match(&text), "a private console port matched a larger value");
            let files = vec![("crates/resolute/src/listener.rs".to_string(), text)];
            assert!(!scan(&files).keys().any(|(_, category)| *category == "internal-port"), "the authored scanner mistook a larger value for a port");
        }
    }
}

#[test]
fn a_private_term_is_reported() {
    let mut proved = 0;
    for group in ["person", "document", "spec", "account", "competitor", "port"] {
        let Some(terms) = private_terms(group) else {
            no_term_list_is_named(&format!("the {group} group carries no terms"));
            continue;
        };
        for term in &terms {
            let term = term.replace('\\', "");
            let files = vec![(
                "crates/resolute/src/brand/new.rs".to_string(),
                format!("// {term} settled this"),
            )];
            assert!(
                !violations(&scan(&files), ALLOWED).is_empty(),
                "{group} term {term:?} in a file nothing excuses was not reported"
            );
            proved += 1;
        }
    }
    assert_eq!(
        proved > 0,
        a_term_list_is_named(),
        "a term list is named by {} and {proved} terms were proved to fire; a \
         run with a list proves at least one, and a run without a list proves \
         none, or this count is coming from somewhere nothing here accounts for",
        match a_term_list_is_named() {
            true => "this run",
            false => "nothing in this run",
        }
    );
}

#[cfg(test)]
mod machine_written_output {
    use super::{NARRATION_RULES, machine_written, rules, scan};

    fn scanned(rel: &str, line: &str) -> Vec<&'static str> {
        let files = vec![(rel.to_string(), line.to_string())];
        scan(&files)
            .into_keys()
            .map(|(_, category)| category)
            .collect()
    }

    #[test]
    fn the_bundle_is_still_read_for_everything_that_is_not_narration() {
        let bundle = "crates/resolute/assets/dashboard/assets/index.js";
        assert!(
            machine_written(bundle),
            "the prefix does not cover the bundle"
        );

        for named in [
            "tracker-id",
            "session-marker",
            "internal-doc",
            "attributed-rule",
            "advisory",
            "private-proposal",
        ] {
            assert!(
                rules().iter().any(|rule| rule.name == named),
                "`{named}` is named here as a rule that must keep reading the bundle \
                 and no such rule exists, so this asserts nothing"
            );
            assert!(
                !NARRATION_RULES.contains(&named),
                "`{named}` is skipped for machine-written output. A minifier cannot \
                 invent one of these: whatever it matches was in the source and \
                 ships in the binary."
            );
        }

        let skipped = NARRATION_RULES.len();
        assert!(
            skipped <= 4,
            "{skipped} rules are skipped for machine-written output. The list is the \
             ones a minifier trips by construction, not a place to put a rule that \
             is inconvenient."
        );
    }

    #[test]
    fn a_line_of_narration_in_the_front_end_source_is_still_caught() {
        let said = "const NOTE = 'I found this and it cost me three sessions'";
        let source = "dashboard/src/components/Probe.tsx";
        assert!(
            !machine_written(source),
            "the skip covers the front-end SOURCE, so the prose this rule exists for \
             is read by nothing"
        );
        let found = scanned(source, said);
        assert!(
            found.contains(&"first-person"),
            "a first-person line in the front-end source is not caught: {found:?}"
        );
        assert!(
            found.contains(&"build-history"),
            "a build-history line in the front-end source is not caught: {found:?}"
        );
    }

    #[test]
    fn the_same_line_in_the_bundle_is_read_for_the_rules_that_still_apply() {
        let bundle = "crates/resolute/assets/dashboard/assets/index.js";
        let narrated = "var I=1,t={a:\"I found this\"}";
        assert!(
            scanned(bundle, narrated).is_empty(),
            "a mangled identifier in the bundle is still read as a person speaking"
        );

        let internal = "var t={a:\"see T000 for why\"}";
        let found = scanned(bundle, internal);
        assert!(
            found.contains(&"tracker-id"),
            "an identifier from the private record survives into the bundle unread, \
             which is the whole reason the bundle is walked: {found:?}"
        );
    }
}

#[test]
fn the_variable_that_asks_for_the_full_strength_run_keeps_its_name() {
    assert_eq!(
        enforcement::REQUIRE_PRIVATE_TERMS,
        "RESOLUTE_REQUIRE_PRIVATE_TERMS",
        "a run asks for the rules that read a term list by name, so renaming the \
         constant leaves every caller asking for a variable nothing reads"
    );
}

fn commit_messages() -> Vec<(String, String)> {
    commit_messages_at(&repo_root())
}

fn commit_messages_at(root: &Path) -> Vec<(String, String)> {
    let root = root.to_path_buf();
    assert!(
        root.join(".git").exists(),
        "there is no repository history at {}, so what every commit message \
         publishes is audited by nothing",
        root.display()
    );
    let out = std::process::Command::new("git")
        .args(["log", "--format=%H%x1f%B%x1e"])
        .current_dir(&root)
        .output()
        .expect("git did not run, so the history this gate reads cannot be read");
    assert!(
        out.status.success(),
        "git refused to list the history: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut messages = Vec::new();
    for record in text.split('\u{1e}') {
        let mut halves = record.splitn(2, '\u{1f}');
        let Some(sha) = halves.next().map(str::trim) else {
            continue;
        };
        let Some(body) = halves.next() else { continue };
        if sha.is_empty() {
            continue;
        }
        let short = &sha[..7.min(sha.len())];
        messages.push((format!("the message of commit {short}"), body.to_string()));
        messages.push((
            format!("the message of commit {short}, read as one passage"),
            body.split_whitespace().collect::<Vec<&str>>().join(" "),
        ));
    }
    messages
}

fn the_whole_history_at(root: &Path) -> Result<usize, String> {
    let shallow = std::process::Command::new("git")
        .args(["rev-parse", "--is-shallow-repository"])
        .current_dir(root)
        .output()
        .expect("git did not run, so whether this history is whole cannot be told");
    if String::from_utf8_lossy(&shallow.stdout).trim() != "false" {
        return Err(format!(
            "{} is a shallow clone (git says `{}`): it holds only the newest commits, so the \
             messages before them are read by nothing. Fetch the whole history with \
             `git fetch --unshallow` and run this gate again.",
            root.display(),
            String::from_utf8_lossy(&shallow.stdout).trim()
        ));
    }
    let counted = std::process::Command::new("git")
        .args(["rev-list", "--count", "HEAD"])
        .current_dir(root)
        .output()
        .expect("git did not run, so the history this gate reads cannot be counted");
    let commits: usize = String::from_utf8_lossy(&counted.stdout)
        .trim()
        .parse()
        .expect("git counted the history as a number");
    Ok(commits)
}

fn a_history(dir: &Path, commits: usize) {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).unwrap();
    let git = |args: &[&str]| {
        let ran = std::process::Command::new("git")
            .args(["-c", "user.name=Resolute", "-c", "user.email=resolute@example.invalid", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .output()
            .expect("git did not run");
        assert!(ran.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&ran.stderr));
    };
    git(&["init", "-q", "-b", "main"]);
    for at in 0..commits {
        std::fs::write(dir.join("notes.txt"), format!("{at}\n")).unwrap();
        git(&["add", "notes.txt"]);
        git(&["commit", "-q", "-m", &format!("Adds note {at}")]);
    }
}

#[test]
fn a_shallow_clone_is_refused_as_a_whole_history_and_a_one_commit_history_is_not() {
    if let Some(reason) = enforcement::scratch_short_of(1024 * 1024) {
        enforcement::stood_down(
            "history depth fixtures",
            Some(&reason),
            "cargo test --test internal_reference_gate after the operator frees scratch space",
        );
        return;
    }
    let scratch = resolute::storage::scratch::root().join(format!("resolute-history-depth-{}", std::process::id()));
    let long = scratch.join("long");
    a_history(&long, 3);
    let one = scratch.join("one");
    a_history(&one, 1);
    let shallow = scratch.join("shallow");
    let cloned = std::process::Command::new("git")
        .args(["clone", "-q", "--depth", "1", &format!("file://{}", long.display()), &shallow.display().to_string()])
        .output()
        .expect("git did not run");
    assert!(cloned.status.success(), "the control failed: a shallow clone could not be made: {}", String::from_utf8_lossy(&cloned.stderr));

    assert_eq!(the_whole_history_at(&long), Ok(3), "the control failed: a full three-commit history is not read whole");
    assert_eq!(commit_messages_at(&long).len(), 6, "the control failed: three commits did not give six readings");
    assert_eq!(the_whole_history_at(&one), Ok(1), "a history of one commit, which is not shallow, is refused");
    let refused = the_whole_history_at(&shallow);
    let _ = std::fs::remove_dir_all(&scratch);
    assert!(
        refused.as_ref().is_err_and(|said| said.contains("shallow")),
        "a depth-one clone of a three-commit history was taken for the whole history: {refused:?}"
    );
}

#[test]
fn nothing_internal_is_in_the_history_this_repository_publishes() {
    let messages = commit_messages();
    let commits = the_whole_history_at(&repo_root()).unwrap_or_else(|refused| panic!("{refused}"));
    assert!(commits >= 1, "the repository has no commit, so no message is read");
    assert_eq!(
        messages.len(),
        2 * commits,
        "{} message readings came back for {commits} commits, so this gate is not \
         seeing every commit in the history",
        messages.len()
    );
    let found = violations(&scan(&messages), &[]);
    assert!(
        found.is_empty(),
        "\n\nA commit message publishes with the first push and no later edit \
         reaches it:\n\n{}\n\n\
         Write what the code does, present tense, without saying who decided it, \
         when in a private history, or what went wrong.\n",
        found.join("\n\n")
    );
}

#[test]
fn control_the_history_walk_reads_a_planted_reference() {
    let Some(terms) = private_terms("competitor") else {
        no_term_list_is_named("the competitor group carries no terms");
        return;
    };
    let planted = vec![(
        "the message of commit 0000000".to_string(),
        format!("Adds a shim for {}\n", terms[0].replace('\\', "")),
    )];
    assert!(
        !violations(&scan(&planted), &[]).is_empty(),
        "a planted reference in a commit message is not reported, so the walk above \
         passes over whatever is really there"
    );
}

#[test]
fn every_commit_is_signed_by_the_project_rather_than_by_a_person() {
    let root = repo_root();
    let out = std::process::Command::new("git")
        .args(["log", "--format=%an <%ae>%n%cn <%ce>"])
        .current_dir(&root)
        .output()
        .expect("git did not run");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut named: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    named.sort_unstable();
    named.dedup();
    assert!(
        !named.is_empty(),
        "no author or committer came back, so this gate reads nothing"
    );
    assert_eq!(
        named,
        vec![AUTHORED_BY],
        "a name and an address ride on every commit and publish with it, and these \
         are not the one this project signs with"
    );
}

const AUTHORED_BY: &str = "Freedom LLM <noreply@freedomllm.ai>";

#[test]
fn private_terms_can_reach_the_gates_own_source() {
    let own = "crates/resolute/tests/internal_reference_gate.rs";
    assert!(repository_files().iter().any(|(rel, _)| rel == own), "the private-term rules cannot read their own gate source");
    let structural = plants().into_iter().find(|(name, _)| *name == "tracker-id").expect("structural control").1;
    let patterns = vec![(own.to_string(), structural)];
    assert!(scan(&patterns).is_empty(), "the gate mistook a structural control for a private term");
    if let Some(terms) = private_terms("account") {
        for term in terms {
            let needle = term.replace('\\', "");
            let planted = vec![(own.to_string(), format!("a path is {needle}/fixture"))];
            assert!(!scan(&planted).is_empty(), "a private term in the rule source was exempted");
        }
    } else {
        no_term_list_is_named("the account group carries no terms");
    }
}
