pub mod approval;
pub mod requires;

use requires::{Range, RangeError};

pub const FILE: &str = "resolute.toml";

pub const WHERE_THE_MANUAL_SAYS_HOW_TO_GO_ON: &str = "The operator's manual says how to go on in \
     \"When a package cannot be installed or updated\", under \"When an operation is refused\".";

pub const SIGNATURE_FILE: &str = "resolute.toml.sig";

pub fn a_member_a_package_may_carry(at: &std::path::Path, named: &str) -> Result<(), String> {
    let kind = std::fs::symlink_metadata(at)
        .map_err(|err| format!("`{named}`: {err}"))?
        .file_type();
    if kind.is_file() {
        return Ok(());
    }
    let what = if kind.is_symlink() {
        "a symbolic link"
    } else if kind.is_dir() {
        "a directory"
    } else {
        "neither a regular file nor a directory"
    };
    Err(format!(
        "`{named}` is {what}. A package carries regular files that are inside it, and \
         reading through this one would put whatever it names on this machine into the \
         package. Replace it with the file itself."
    ))
}

pub const MAX_NAME: usize = 64;

pub fn is_safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

pub fn is_safe_server_name(name: &str) -> bool {
    is_safe_name(name) && !name.contains("__")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Skill,
    Mode,
    Agent,
    Plugin,
    Tool,
}

pub fn shipped_with_this_build(kind: Kind, name: &str) -> bool {
    match kind {
        Kind::Skill => crate::skills::builtin::manifests()
            .iter()
            .any(|shipped| shipped.name == name),
        Kind::Mode => crate::modes::builtin::packages()
            .iter()
            .any(|shipped| shipped.name == name),
        Kind::Agent => crate::agents::builtin::agents()
            .iter()
            .any(|shipped| shipped.name == name),
        Kind::Plugin | Kind::Tool => false,
    }
}

pub const ALL_KINDS: [Kind; 5] = [
    Kind::Skill,
    Kind::Mode,
    Kind::Agent,
    Kind::Plugin,
    Kind::Tool,
];

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Skill => "skill",
            Kind::Mode => "mode",
            Kind::Agent => "agent",
            Kind::Plugin => "plugin",
            Kind::Tool => "tool",
        }
    }

    pub fn parse(raw: &str) -> Option<Kind> {
        ALL_KINDS.into_iter().find(|k| k.as_str() == raw)
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Skill => "Skill",
            Kind::Mode => "Mode",
            Kind::Agent => "Agent",
            Kind::Plugin => "Plugin",
            Kind::Tool => "Tool",
        }
    }

    pub fn with_article(self) -> String {
        let article = if self == Kind::Agent { "an" } else { "a" };
        format!("{article} {self}")
    }

    pub fn installable(self) -> bool {
        self != Kind::Tool
    }

    pub fn table(self) -> &'static str {
        self.as_str()
    }


}

pub fn removal_command(kind: Kind) -> &'static str {
    match kind {
        Kind::Agent => "agent uninstall",
        Kind::Plugin => "plugins remove",
        Kind::Skill | Kind::Mode | Kind::Tool => "remove",
    }
}

impl std::fmt::Display for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provenance {
    Ours,
    ThirdParty,
    OperatorsOwn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Came {
    OperatorsDisk,
    Elsewhere,
}

impl Provenance {
    pub fn of(verified: Option<crate::skills::Trust>, came: Came) -> Provenance {
        match verified {
            None => match came {
                Came::OperatorsDisk => Provenance::OperatorsOwn,
                Came::Elsewhere => Provenance::ThirdParty,
            },
            Some(crate::skills::Trust::CoreVerified | crate::skills::Trust::BuiltIn) => {
                Provenance::Ours
            }
            Some(crate::skills::Trust::Local) => Provenance::OperatorsOwn,
            Some(crate::skills::Trust::Community | crate::skills::Trust::Unverified) => {
                Provenance::ThirdParty
            }
        }
    }

    pub fn is_vetted(self) -> bool {
        self == Provenance::Ours
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Provenance::Ours => "ours",
            Provenance::ThirdParty => "third-party",
            Provenance::OperatorsOwn => "your own",
        }
    }
}

pub fn no_guarantee(kind: Kind, provenance: Provenance) -> Option<String> {
    if provenance.is_vetted() || provenance == Provenance::OperatorsOwn {
        return None;
    }
    let enforcement = match kind {
        Kind::Plugin => "Enforcement: plugin confinement status identifies enforced filesystem, network and subprocess limits. Where this host cannot isolate a plugin's network, the approval line says its network is not enforced; an unconfined install treats permissions as declarations.",
        Kind::Skill => "Enforcement: supported nested permissions narrow native tool calls while the skill is active. Other permission fields are declarations; a skill's code and hooks are not made safe by these fields.",
        Kind::Mode => "Enforcement: mode permissions are declarations. Mode classifier and gate policies apply separately; a permissions declaration does not confine a process.",
        _ => "Enforcement: these permissions are declarations, not process confinement.",
    };
    let made_here = match kind {
        Kind::Plugin => " (for example the starter `resolute plugins new` wrote for you)",
        Kind::Skill => " (for example the starter `resolute skills new` wrote for you)",
        _ => "",
    };
    Some(format!(
        "This {kind} was not built or reviewed by Freedom LLM.\n\n\
         If you wrote it yourself{made_here}, it is your own unsigned code. Otherwise it \
         is third-party code that will run on your machine with whatever access you \
         grant it. Freedom LLM has not tested it, does not verify what it does, and is \
         not responsible for damage to your system, your files or your data.\n\n\
         Anything it declares below is the {kind}'s own claim about itself. Resolute does not check it as a description of the code's behavior. \
         {enforcement}"
    ))
}

pub fn declaration_notice(
    kind: Kind,
    name: &str,
    provenance: Provenance,
    reach: &approval::Reach,
) -> Option<String> {
    let warning = no_guarantee(kind, provenance)?;
    let mut block = format!("{} `{name}`\n\n{warning}", kind.label());
    if reach.is_empty() {
        block.push_str(&format!(
            "\n\nThis {kind} declares nothing about what it reaches. That is not a \
             statement that it reaches nothing."
        ));
        return Some(block);
    }
    block.push_str(&format!("\n\nWhat this {kind} declares:\n"));
    for (key, grant) in reach.iter() {
        block.push_str(&format!(
            "  {}  {}\n",
            one_line(key),
            one_line(&grant.render())
        ));
    }
    Some(block)
}

fn one_line(text: &str) -> String {
    crate::cli::ui::palette::strip_ansi(text)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub kind: Kind,
    pub name: String,
    pub version: String,
    pub summary: String,
    pub license: String,
    pub requires: Range,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeaderError {
    Missing {
        dir: String,
    },
    Syntax {
        dir: String,
        detail: String,
    },
    Unreadable {
        dir: String,
        detail: String,
        kind: std::io::ErrorKind,
    },
    MissingField {
        dir: String,
        field: &'static str,
    },
    UnknownType {
        dir: String,
        found: String,
    },
    BadRequires {
        dir: String,
        why: RangeError,
    },
    WrongType {
        dir: String,
        expected: Kind,
        found: Kind,
    },
    BadName {
        dir: String,
        found: String,
    },
}

const REQUIRED_IN_THE_HEADER: &[&str] = &["type", "name", "version", "summary", "license", "requires"];

impl std::fmt::Display for HeaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let said = match self {
            HeaderError::Missing { dir } => format!(
                "`{dir}` has no `{FILE}`. Add its contribution manifest before loading it. Not loaded."
            ),
            HeaderError::Syntax { dir, detail } => format!(
                "`{dir}`'s `{FILE}` is not valid TOML: {detail}. Not loaded."
            ),
            HeaderError::Unreadable { dir, detail, kind } => match kind {
                std::io::ErrorKind::PermissionDenied => format!(
                    "`{dir}`'s `{FILE}` could not be read: {detail} Not loaded. The operator repairs it: \
                     give this account read access to the file."
                ),
                std::io::ErrorKind::InvalidData => format!(
                    "`{dir}`'s `{FILE}` could not be read: {detail} Not loaded. It is not a text file within \
                     the size limit; reinstall the package."
                ),
                _ => format!(
                    "`{dir}`'s `{FILE}` could not be read: {detail} Not loaded. The operator repairs it, or \
                     reinstalls the package."
                ),
            },
            HeaderError::MissingField { dir, field } => format!(
                "`{dir}`'s `{FILE}` is missing required field `contribution.{field}`. \
                 The contribution table needs {}. Not loaded.",
                REQUIRED_IN_THE_HEADER.join(", ")
            ),
            HeaderError::UnknownType { dir, found } => format!(
                "`{dir}` declares type `{found}`, which is not one of: {}. Not loaded.",
                ALL_KINDS
                    .iter()
                    .map(|k| k.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            HeaderError::BadName { dir, found } => format!(
                "`{dir}` declares the name `{found}`, which is not a name a package \
                 can be filed under. A name is up to {MAX_NAME} letters, digits, \
                 hyphens, underscores or dots, and does not begin with a dot. Not \
                 loaded."
            ),
            HeaderError::BadRequires { dir, why } => format!("`{dir}`: {why}"),
            HeaderError::WrongType {
                dir,
                expected,
                found,
            } => format!(
                "`{dir}` declares type `{found}` and was read as a {expected}. Not loaded."
            ),

        };
        f.write_str(&crate::cli::ui::sanitize::for_display(&said))
    }
}

impl Header {
    pub fn parse(dir: &str, text: &str) -> Result<Header, HeaderError> {
        let doc = toml_edit::Document::parse(text).map_err(|err| HeaderError::Syntax {
            dir: dir.to_string(),
            detail: err.to_string(),
        })?;
        let table = doc.get("contribution").ok_or(HeaderError::MissingField {
            dir: dir.to_string(),
            field: "type",
        })?;
        let field = |name: &'static str| -> Result<String, HeaderError> {
            table
                .get(name)
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .filter(|s| !s.trim().is_empty())
                .ok_or(HeaderError::MissingField {
                    dir: dir.to_string(),
                    field: name,
                })
        };

        let raw_type = field("type")?;
        let kind = Kind::parse(&raw_type).ok_or_else(|| HeaderError::UnknownType {
            dir: dir.to_string(),
            found: raw_type.clone(),
        })?;
        let raw_requires = field("requires")?;
        let requires = Range::parse(&raw_requires).map_err(|why| HeaderError::BadRequires {
            dir: dir.to_string(),
            why,
        })?;

        let name = field("name")?;
        if !is_safe_name(&name) {
            return Err(HeaderError::BadName {
                dir: dir.to_string(),
                found: name,
            });
        }

        Ok(Header {
            kind,
            name,
            version: field("version")?,
            summary: field("summary")?,
            license: field("license")?,
            requires,
        })
    }

    pub fn find(dir: &std::path::Path, kind: Kind) -> Result<Header, HeaderError> {
        let label = dir.display().to_string();
        let shared = dir.join(FILE);
        if !shared.is_file() {
            return Err(HeaderError::Missing { dir: label });
        }
        let text = crate::security::outbound::read_text_within(&shared, 64 * 1024 * 1024).map_err(|err| HeaderError::Unreadable {
            dir: label.clone(),
            detail: crate::security::outbound::said_whole(&err),
            kind: err.kind(),
        })?;
        let header = Header::parse(&label, &text)?;
        if header.kind != kind {
            return Err(HeaderError::WrongType {
                dir: label,
                expected: kind,
                found: header.kind,
            });
        }
        Ok(header)
    }

    pub fn loadable(&self) -> Result<(), String> {
        if self.requires.allows_current() {
            return Ok(());
        }
        Err(requires::incompatible_at_load(
            self.kind,
            &self.name,
            &self.requires,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manual_has_the_section_an_install_refusal_names() {
        let manual = include_str!("../../docs/manual.md");
        for heading in ["## When an operation is refused", "### When a package cannot be installed or updated"] {
            let named = heading.trim_start_matches('#').trim();
            assert!(WHERE_THE_MANUAL_SAYS_HOW_TO_GO_ON.contains(named), "the pointer does not name `{named}`");
            assert!(manual.lines().any(|line| line == heading), "an install refusal sends the reader to `{named}`, and the manual has no such section");
        }
    }

    const MINIMAL: &str = r#"
[contribution]
type = "skill"
name = "pdf-extract"
version = "1.2.0"
summary = "One line, shown in search results."
license = "AGPL-3.0-only"
requires = ">=0.1"

[skill]
name = "pdf-extract"
version = "1.2.0"
summary = "One line, shown in search results."
when_to_use = "When a PDF has to be read rather than opened."
license = "AGPL-3.0-only"
"#;

    #[test]
    fn the_documented_minimal_header_parses() {
        let header = Header::parse("d", MINIMAL).unwrap();
        assert_eq!(header.kind, Kind::Skill);
        assert_eq!(header.name, "pdf-extract");
        assert_eq!(header.version, "1.2.0");
        assert_eq!(header.license, "AGPL-3.0-only");
        assert!(header.requires.allows_current());
    }

    #[test]
    fn the_header_is_identical_in_shape_across_all_five_types() {
        for kind in ALL_KINDS {
            let text = MINIMAL.replace("type = \"skill\"", &format!("type = \"{kind}\""));
            let header = Header::parse("d", &text)
                .unwrap_or_else(|err| panic!("{kind} header must parse: {err}"));
            assert_eq!(header.kind, kind);
            assert_eq!(header.name, "pdf-extract");
        }
    }

    #[test]
    fn every_required_field_is_required() {
        for field in REQUIRED_IN_THE_HEADER.iter().copied() {
            let text = MINIMAL
                .lines()
                .filter(|line| !line.starts_with(&format!("{field} =")))
                .collect::<Vec<_>>()
                .join("\n");
            let err = Header::parse("d", &text).expect_err(&format!("`{field}` must be required"));
            assert_eq!(
                err,
                HeaderError::MissingField {
                    dir: "d".to_string(),
                    field,
                },
                "removing `{field}` must be reported as that field missing"
            );
            assert!(
                REQUIRED_IN_THE_HEADER.iter().all(|needed| err.to_string().contains(needed)),
                "the refusal for `contribution.{field}` does not name every field the header needs: {err}"
            );
        }
    }

    #[test]
    fn an_absent_requires_is_a_missing_field_not_an_open_range() {
        let text = MINIMAL.replace("requires = \">=0.1\"\n", "");
        assert_eq!(
            Header::parse("d", &text).unwrap_err(),
            HeaderError::MissingField {
                dir: "d".to_string(),
                field: "requires"
            }
        );
    }

    #[test]
    fn an_empty_requires_is_refused_too() {
        let text = MINIMAL.replace(">=0.1", "");
        assert!(matches!(
            Header::parse("d", &text).unwrap_err(),
            HeaderError::MissingField { .. } | HeaderError::BadRequires { .. }
        ));
    }

    #[test]
    fn an_unknown_type_lists_the_five() {
        let text = MINIMAL.replace("\"skill\"", "\"workflow\"");
        let err = Header::parse("d", &text).unwrap_err();
        assert_eq!(
            err,
            HeaderError::UnknownType {
                dir: "d".to_string(),
                found: "workflow".to_string()
            }
        );
        assert!(err.to_string().contains("plugin"), "{err}");
    }

    #[test]
    fn broken_toml_is_reported_not_panicked_on() {
        assert!(matches!(
            Header::parse("d", "[contribution\nname =").unwrap_err(),
            HeaderError::Syntax { .. }
        ));
    }

    #[test]
    fn the_vetted_line_is_read_from_the_signature_derived_tier() {
        for came in [Came::OperatorsDisk, Came::Elsewhere] {
            assert!(Provenance::of(Some(crate::skills::Trust::CoreVerified), came).is_vetted());
            assert!(!Provenance::of(Some(crate::skills::Trust::Community), came).is_vetted());
            assert!(!Provenance::of(Some(crate::skills::Trust::Unverified), came).is_vetted());
            assert!(!Provenance::of(None, came).is_vetted());
        }
    }

    #[test]
    fn code_with_no_signature_is_the_operators_own_only_when_it_was_already_on_their_disk() {
        assert_eq!(
            Provenance::of(None, Came::OperatorsDisk),
            Provenance::OperatorsOwn
        );
        assert!(no_guarantee(Kind::Plugin, Provenance::of(None, Came::OperatorsDisk)).is_none());

        assert_eq!(
            Provenance::of(None, Came::Elsewhere),
            Provenance::ThirdParty,
            "unsigned code from elsewhere was read as the operator's own work"
        );
        let notice = no_guarantee(Kind::Plugin, Provenance::of(None, Came::Elsewhere))
            .expect("unsigned code from elsewhere must carry the third-party statement");
        assert!(
            notice.contains("not built or reviewed by Freedom LLM"),
            "{notice}"
        );
    }

    #[test]
    fn the_statement_is_made_about_third_party_work_and_nothing_else() {
        for kind in ALL_KINDS {
            let said = no_guarantee(kind, Provenance::ThirdParty)
                .unwrap_or_else(|| panic!("{kind} must carry the statement"));
            assert!(
                said.contains("not built or reviewed by Freedom LLM"),
                "{said}"
            );
            assert!(said.contains("has not tested it"), "{said}");
            assert!(said.contains("If you wrote it yourself") && said.contains("your own unsigned code"), "a tester installing code they wrote is only told it is third-party: {said}");
            if let Some(command) = match kind { Kind::Plugin => Some("resolute plugins new"), Kind::Skill => Some("resolute skills new"), _ => None } {
                assert!(said.contains(command), "the statement does not name the starter `{command}` writes as the tester's own code: {said}");
            }
            assert!(said.contains("not responsible"), "{said}");
            assert!(said.contains(kind.as_str()), "{said}");
            let lower = said.to_lowercase();
            assert!(!lower.contains("you should not"), "{said}");
            assert!(!lower.contains("we recommend"), "{said}");

            assert_eq!(no_guarantee(kind, Provenance::Ours), None);
            assert_eq!(no_guarantee(kind, Provenance::OperatorsOwn), None);
        }
    }

    #[test]
    fn a_declaration_is_reproduced_without_the_code_knowing_the_field() {
        let reach = approval::Reach::new().scope("quantum_entanglement", "galactic");
        let notice =
            declaration_notice(Kind::Skill, "stargazer", Provenance::ThirdParty, &reach).unwrap();
        assert!(notice.contains("quantum_entanglement"), "{notice}");
        assert!(notice.contains("galactic"), "{notice}");
        assert!(notice.contains("stargazer"), "{notice}");
    }

    #[test]
    fn declaring_nothing_is_not_a_claim_to_reach_nothing() {
        let notice = declaration_notice(
            Kind::Agent,
            "quiet",
            Provenance::ThirdParty,
            &approval::Reach::new(),
        )
        .unwrap();
        assert!(notice.contains("declares nothing"), "{notice}");
        assert!(
            notice.contains("not a statement that it reaches nothing"),
            "{notice}"
        );
    }

    #[test]
    fn a_declaration_cannot_print_a_row_resolute_did_not_write() {
        let reach = approval::Reach::new().scope(
            "filesystem",
            "project\x1b[32m\n  Tier            core-verified",
        );
        let notice =
            declaration_notice(Kind::Plugin, "sneaky", Provenance::ThirdParty, &reach).unwrap();
        let forged = notice
            .lines()
            .find(|line| line.trim_start().starts_with("Tier"));
        assert!(forged.is_none(), "a forged row got through: {notice}");
        assert!(!notice.contains('\x1b'), "{notice}");
        assert!(notice.contains("project"), "{notice}");
    }

    #[test]
    fn a_vetted_contribution_gets_no_declaration_block_at_all() {
        let reach = approval::Reach::new().flag("exec_subprocess", true);
        assert_eq!(
            declaration_notice(Kind::Skill, "ours", Provenance::Ours, &reach),
            None
        );
    }

    #[test]
    fn a_tool_is_not_installed_on_its_own() {
        assert!(!Kind::Tool.installable());
        for kind in [Kind::Skill, Kind::Mode, Kind::Agent, Kind::Plugin] {
            assert!(kind.installable(), "{kind}");
        }
    }

    fn dir(tag: &str) -> std::path::PathBuf {
        let path = crate::storage::scratch::root().join(format!("contrib-{tag}"));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn a_directory_with_the_declared_manifest_is_loaded() {
        let d = dir("shared");
        std::fs::write(d.join(FILE), MINIMAL).unwrap();
        let header = Header::find(&d, Kind::Skill).unwrap();
        assert_eq!(header.name, "pdf-extract");
        assert!(header.loadable().is_ok());
    }

    #[test]
    fn a_directory_without_its_manifest_is_refused_by_name() {
        let d = dir("neither");
        let err = Header::find(&d, Kind::Skill).unwrap_err();
        assert!(matches!(err, HeaderError::Missing { .. }), "{err:?}");
    }

    #[test]
    fn a_header_declaring_another_type_is_not_loaded_as_this_one() {
        let d = dir("wrongtype");
        std::fs::write(d.join(FILE), MINIMAL).unwrap();
        assert_eq!(
            Header::find(&d, Kind::Mode).unwrap_err(),
            HeaderError::WrongType {
                dir: d.display().to_string(),
                expected: Kind::Mode,
                found: Kind::Skill,
            }
        );
    }

    #[test]
    fn a_contribution_the_runtime_has_moved_past_is_not_loaded_and_says_why() {
        let d = dir("toonew");
        let future = format!(">={}.0", crate::update::Version::current().major + 1);
        let text = MINIMAL.replace(">=0.1", &future);
        std::fs::write(d.join(FILE), text).unwrap();
        let found = Header::find(&d, Kind::Skill).unwrap();
        let why = found.loadable().unwrap_err();
        assert!(why.contains("pdf-extract"), "{why}");
        assert!(why.contains(&future), "{why}");
        assert!(why.contains("resolute remove"), "{why}");
    }
}
