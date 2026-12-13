use crate::update::Version;

pub const NEW_PACKAGE_REQUIRES: &str = ">=0.1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Greater,
    GreaterEq,
    Less,
    LessEq,
    Exact,
    Caret,
}

impl Op {
    fn as_str(self) -> &'static str {
        match self {
            Op::Greater => ">",
            Op::GreaterEq => ">=",
            Op::Less => "<",
            Op::LessEq => "<=",
            Op::Exact => "=",
            Op::Caret => "^",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Comparator {
    pub op: Op,
    pub version: Version,
}

impl Comparator {
    pub fn allows(&self, candidate: Version) -> bool {
        match self.op {
            Op::Greater => candidate > self.version,
            Op::GreaterEq => candidate >= self.version,
            Op::Less => candidate < self.version,
            Op::LessEq => candidate <= self.version,
            Op::Exact => candidate == self.version,
            Op::Caret => candidate >= self.version && candidate < self.caret_ceiling(),
        }
    }

    fn caret_ceiling(&self) -> Version {
        let v = self.version;
        if v.major > 0 {
            Version {
                major: v.major + 1,
                minor: 0,
                patch: 0,
            }
        } else if v.minor > 0 {
            Version {
                major: 0,
                minor: v.minor + 1,
                patch: 0,
            }
        } else {
            Version {
                major: 0,
                minor: 0,
                patch: v.patch + 1,
            }
        }
    }
}

impl std::fmt::Display for Comparator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{}", self.op.as_str(), self.version)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Range {
    pub comparators: Vec<Comparator>,
    raw: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RangeError {
    Empty,
    UnknownOperator { found: String },
    BadVersion { found: String },
}

impl std::fmt::Display for RangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RangeError::Empty => write!(
                f,
                "`requires` is empty. Declare the oldest Resolute version this works \
                 with, for example `requires = \"{NEW_PACKAGE_REQUIRES}\"`. An unstated range \
                 is not treated as any range."
            ),
            RangeError::UnknownOperator { found } => write!(
                f,
                "`requires` has an operator this daemon does not understand: `{found}`. \
                 Use >=, >, <=, <, = or ^."
            ),
            RangeError::BadVersion { found } => write!(
                f,
                "`requires` names `{found}`, which is not a version. Write \
                 MAJOR.MINOR.PATCH, or MAJOR.MINOR."
            ),
        }
    }
}

impl Range {
    pub fn parse(raw: &str) -> Result<Range, RangeError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(RangeError::Empty);
        }
        let mut comparators = Vec::new();
        for piece in trimmed.split(',') {
            let piece = piece.trim();
            if piece.is_empty() {
                continue;
            }
            comparators.push(parse_comparator(piece)?);
        }
        if comparators.is_empty() {
            return Err(RangeError::Empty);
        }
        Ok(Range {
            comparators,
            raw: trimmed.to_string(),
        })
    }

    pub fn allows(&self, candidate: Version) -> bool {
        self.comparators.iter().all(|c| c.allows(candidate))
    }

    pub fn allows_current(&self) -> bool {
        self.allows(Version::current())
    }

    pub fn as_str(&self) -> &str {
        &self.raw
    }
}

impl std::fmt::Display for Range {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.raw)
    }
}

fn parse_comparator(piece: &str) -> Result<Comparator, RangeError> {
    const OPS: &[(&str, Op)] = &[
        (">=", Op::GreaterEq),
        ("<=", Op::LessEq),
        (">", Op::Greater),
        ("<", Op::Less),
        ("=", Op::Exact),
        ("^", Op::Caret),
    ];
    let (op, rest) = OPS
        .iter()
        .find_map(|(text, op)| piece.strip_prefix(text).map(|rest| (*op, rest)))
        .unwrap_or((Op::Exact, piece));

    let rest = rest.trim();
    if let Some(first) = rest.chars().next()
        && !first.is_ascii_digit()
        && first != 'v'
    {
        return Err(RangeError::UnknownOperator {
            found: first.to_string(),
        });
    }
    let version = Version::parse(rest).ok_or_else(|| RangeError::BadVersion {
        found: rest.to_string(),
    })?;
    Ok(Comparator { op, version })
}

pub fn incompatible_at_load(kind: super::Kind, name: &str, range: &Range) -> String {
    format!(
        "{} `{name}` requires Resolute {range} and this is {}. It was not loaded. \
         Update Resolute, or remove it with `resolute {} {name}`.",
        kind.label(),
        Version::current(),
        super::removal_command(kind)
    )
}

pub fn incompatible_at_install(kind: &str, name: &str, range: &Range) -> String {
    format!(
        "{kind} `{name}` requires Resolute {range} and this is {}. Not installed.",
        Version::current()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(raw: &str) -> Version {
        Version::parse(raw).expect("version")
    }

    #[test]
    fn the_documented_example_parses_and_means_what_it_says() {
        let range = Range::parse(">=0.9, <2.0").unwrap();
        assert!(range.allows(v("0.9.0")));
        assert!(range.allows(v("1.4.7")));
        assert!(!range.allows(v("0.8.9")));
        assert!(!range.allows(v("2.0.0")));
    }

    #[test]
    fn a_comma_is_and_not_or() {
        let range = Range::parse(">=1.0, <1.5").unwrap();
        assert!(!range.allows(v("0.1.0")), "satisfies <1.5 but not >=1.0");
        assert!(!range.allows(v("9.0.0")), "satisfies >=1.0 but not <1.5");
        assert!(range.allows(v("1.2.0")));
    }

    #[test]
    fn a_partial_version_fills_the_missing_components_with_zero() {
        let range = Range::parse(">=0.9").unwrap();
        assert!(range.allows(v("0.9.0")));
        assert!(!range.allows(v("0.8.99")));
    }

    #[test]
    fn a_bare_version_is_an_exact_pin() {
        let range = Range::parse("1.2.0").unwrap();
        assert!(range.allows(v("1.2.0")));
        assert!(!range.allows(v("1.2.1")));
    }

    #[test]
    fn caret_pins_the_leftmost_non_zero_component() {
        let zero = Range::parse("^0.9").unwrap();
        assert!(zero.allows(v("0.9.4")));
        assert!(!zero.allows(v("0.10.0")));
        assert!(!zero.allows(v("0.8.0")));

        let one = Range::parse("^1.2").unwrap();
        assert!(one.allows(v("1.9.0")));
        assert!(!one.allows(v("2.0.0")));
        assert!(!one.allows(v("1.1.0")));
    }

    #[test]
    fn a_two_character_operator_is_not_read_as_a_one_character_one() {
        let range = Range::parse(">=0.9.0").unwrap();
        assert_eq!(range.comparators[0].op, Op::GreaterEq);
        assert!(range.allows(v("0.9.0")), "the bound itself is included");
        assert_eq!(Range::parse("<=1.0").unwrap().comparators[0].op, Op::LessEq);
    }

    #[test]
    fn an_absent_range_is_refused_and_never_read_as_any_range() {
        assert_eq!(Range::parse("").unwrap_err(), RangeError::Empty);
        assert_eq!(Range::parse("   ").unwrap_err(), RangeError::Empty);
        assert_eq!(Range::parse(" , ").unwrap_err(), RangeError::Empty);
        assert!(
            Range::parse("")
                .unwrap_err()
                .to_string()
                .contains("not treated as any range"),
            "the message has to say why an empty range is not permissive"
        );
    }

    #[test]
    fn an_operator_we_do_not_implement_is_named_as_one() {
        let err = Range::parse("~1.2").unwrap_err();
        assert_eq!(
            err,
            RangeError::UnknownOperator {
                found: "~".to_string()
            }
        );
        assert!(err.to_string().contains(">="), "{err}");
    }

    #[test]
    fn a_range_that_is_not_a_version_says_so() {
        assert!(matches!(
            Range::parse(">=latest").unwrap_err(),
            RangeError::UnknownOperator { .. } | RangeError::BadVersion { .. }
        ));
        assert!(matches!(
            Range::parse(">=1.2.3.4").unwrap_err(),
            RangeError::BadVersion { .. }
        ));
    }

    #[test]
    fn the_message_shows_the_authors_own_text_not_a_re_rendering() {
        let range = Range::parse(">=0.9,   <2.0").unwrap();
        assert_eq!(range.as_str(), ">=0.9,   <2.0");
        assert!(incompatible_at_load(crate::contribution::Kind::Mode, "strict", &range).contains(">=0.9,   <2.0"));
    }

    #[test]
    fn both_messages_name_the_thing_the_range_and_the_running_version() {
        let future = format!(">={}.0", Version::current().major + 1);
        let range = Range::parse(&future).unwrap();
        for message in [
            incompatible_at_load(crate::contribution::Kind::Skill, "pdf-extract", &range),
            incompatible_at_install("Skill", "pdf-extract", &range),
        ] {
            assert!(message.contains("pdf-extract"), "{message}");
            assert!(message.contains(&future), "{message}");
            assert!(
                message.contains(&Version::current().to_string()),
                "{message}"
            );
        }
        assert!(incompatible_at_load(crate::contribution::Kind::Skill, "p", &range).contains("resolute remove"));
        assert!(
            incompatible_at_load(crate::contribution::Kind::Agent, "p", &range)
                .contains("resolute agent uninstall p"),
            "an agent is not removed by the command that removes a skill"
        );
        assert!(
            incompatible_at_load(crate::contribution::Kind::Plugin, "p", &range)
                .contains("resolute plugins remove p"),
            "a plugin is not removed by the command that removes a skill"
        );
    }

    #[test]
    fn the_example_an_empty_range_suggests_holds_here_and_after_every_later_release() {
        let said = RangeError::Empty.to_string();
        let example = said
            .split_once("requires = \"")
            .and_then(|(_, rest)| rest.split_once('"'))
            .map(|(range, _)| range)
            .unwrap_or_else(|| panic!("the message names no example range: {said}"));
        let current = Version::current();
        for suggested in [example, NEW_PACKAGE_REQUIRES] {
            let range = Range::parse(suggested).unwrap_or_else(|why| panic!("the suggested `{suggested}` does not parse: {why}"));
            for later in [
                current,
                Version { patch: current.patch + 1, ..current },
                Version { minor: current.minor + 1, patch: 0, ..current },
                Version { major: current.major + 1, minor: 0, patch: 0 },
            ] {
                assert!(range.allows(later), "the suggested `{suggested}` refuses {later}, so an author who copies it ships something that will not load there");
            }
        }
    }

    #[test]
    fn this_binarys_own_version_is_what_a_range_is_measured_against() {
        let current = Version::current();
        let around = Range::parse(&format!(">={current}, <{}.0.0", current.major + 1)).unwrap();
        assert!(around.allows_current(), "{current}");
        let future = Range::parse(&format!(">={}.0.0", current.major + 1)).unwrap();
        assert!(!future.allows_current());
    }
}
