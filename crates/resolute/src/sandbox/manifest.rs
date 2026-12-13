use crate::sandbox::policy::{DEFAULT_LIMITS, ResourceLimits};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Egress {
    #[default]
    None,
    Allowlist,
    Full,
}

impl Egress {
    pub fn as_str(self) -> &'static str {
        match self {
            Egress::None => "none",
            Egress::Allowlist => "allowlist",
            Egress::Full => "full",
        }
    }

    pub fn parse(raw: &str) -> Option<Egress> {
        Some(match raw {
            "none" => Egress::None,
            "allowlist" => Egress::Allowlist,
            "full" => Egress::Full,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filesystem {
    pub read: Vec<String>,
    pub write: Vec<String>,
    pub temp: bool,
}

pub const TEMP_DEFAULT_NOTE: &str = "An absent `filesystem.temp` means no /tmp access. Nothing is granted by \
     default, so a manifest that wants a scratch directory has to say \
     `temp = true`; seeing that line in an example does not make it the default.";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Network {
    pub egress: Egress,
    pub domains: Vec<String>,
    pub justification: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Exec {
    pub can_exec: bool,
    pub allowed_binaries: Vec<String>,
}

impl Exec {
    pub fn may_exec(&self, binary: &str) -> bool {
        if !self.can_exec {
            return false;
        }
        self.allowed_binaries
            .iter()
            .any(|b| b == "*" || b == binary)
    }

    pub fn describe(&self) -> String {
        if !self.can_exec {
            return "it declares `exec.can_exec = false`".to_string();
        }
        if self.allowed_binaries.is_empty() {
            return "its `exec.allowed_binaries` list is empty, which the \
                    fail-safe rule reads as no binaries at all"
                .to_string();
        }
        format!(
            "it may run only {}",
            self.allowed_binaries
                .iter()
                .map(|b| format!("`{b}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

pub fn check_exec(tool: &str, binary: &str) -> Result<(), String> {
    let Some(permissions) = native(tool) else {
        return Ok(());
    };
    if permissions.exec.may_exec(binary) {
        return Ok(());
    }
    Err(format!(
        "Refused: `{binary}` is not a binary the {tool} tool may run. Its permission \
         manifest is the outer boundary and {}. You must use an allowed binary. If the tool needs another binary, the package author must repair exec.allowed_binaries in the tool permission manifest. The manual explains the repair under \"When an input or reply fails validation\".",
        permissions.exec.describe()
    ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permissions {
    pub filesystem: Filesystem,
    pub network: Network,
    pub exec: Exec,
    pub resources: ResourceLimits,
}

impl Default for Permissions {
    fn default() -> Permissions {
        Permissions {
            filesystem: Filesystem::default(),
            network: Network::default(),
            exec: Exec::default(),
            resources: DEFAULT_LIMITS,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestError {
    UnjustifiedFullEgress { tool: String },
    BadEgress { tool: String, found: String },
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ManifestError::UnjustifiedFullEgress { tool } => write!(
                f,
                "Tool `{tool}` declares network.egress = \"full\" with no justification. \
                 The package author must add network.justification to the permission manifest or narrow network.egress. The manual explains the repair under \"When an input or reply fails validation\"."
            ),
            ManifestError::BadEgress { tool, found } => write!(
                f,
                "Tool `{tool}` declares network.egress = \"{found}\"; expected none, \
                 allowlist or full. The package author must repair network.egress in the permission manifest. The manual explains the repair under \"When an input or reply fails validation\"."
            ),
        }
    }
}

impl std::error::Error for ManifestError {}

impl Permissions {
    pub fn validate(&self, tool: &str) -> Result<(), ManifestError> {
        if self.network.egress == Egress::Full
            && self
                .network
                .justification
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
        {
            return Err(ManifestError::UnjustifiedFullEgress {
                tool: tool.to_string(),
            });
        }
        Ok(())
    }
}

pub fn scale_down_notice(cpu: &str, memory: &str) -> String {
    format!(
        "Tool resource limits exceed session budget. Scaling down proportionally. \
         Effective limits: CPU `{cpu}`, memory `{memory}`."
    )
}

pub fn session_limits(
    tool: &str,
    session_memory_mb: u64,
) -> Option<(ResourceLimits, Option<String>)> {
    let declared = native(tool)?.resources;
    let (scaled, changed) = scale_to_session(&[declared], session_memory_mb);
    let effective = *scaled.first()?;
    let notice = changed.then(|| {
        scale_down_notice(
            &format!("{}%", effective.cpu_percent),
            &format!("{}MiB", effective.memory_mb),
        )
    });
    Some((effective, notice))
}

pub fn scale_to_session(
    per_tool: &[ResourceLimits],
    session_memory_mb: u64,
) -> (Vec<ResourceLimits>, bool) {
    let total: u64 = per_tool.iter().map(|l| l.memory_mb).sum();
    if total <= session_memory_mb || total == 0 {
        return (per_tool.to_vec(), false);
    }
    let scaled = per_tool
        .iter()
        .map(|l| ResourceLimits {
            memory_mb: (l.memory_mb * session_memory_mb) / total,
            ..*l
        })
        .collect();
    (scaled, true)
}

pub const MAX_GLOB_BYTES: usize = 4096;

pub fn glob_match(pattern: &str, path: &str) -> bool {
    if pattern.len() > MAX_GLOB_BYTES || path.len() > MAX_GLOB_BYTES { return false; }
    let pattern_absolute = pattern.starts_with('/');
    let path_absolute = path.starts_with('/');
    if pattern_absolute != path_absolute {
        return false;
    }

    let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
    let path = path.strip_prefix("./").unwrap_or(path);
    match_here(pattern.as_bytes(), path.as_bytes())
}

fn match_here(pattern: &[u8], path: &[u8]) -> bool {
    if !pattern.iter().any(|byte| matches!(byte, b'*' | b'?')) { return pattern == path; }
    let width = path.len() + 1;
    let mut previous = vec![false; width];
    previous[0] = true;
    let mut at = 0;
    while at < pattern.len() {
        let token = pattern[at];
        let deep = pattern[at..].starts_with(b"**");
        let star = token == b'*';
        at += if deep { 2 } else { 1 };
        if deep && pattern.get(at) == Some(&b'/') { at += 1; }
        let mut next = vec![false; width];
        if star { next[0] = previous[0]; }
        for position in 1..=path.len() {
            #[cfg(test)]
            glob_worked();
            next[position] = if star {
                previous[position] || (next[position - 1] && (deep || path[position - 1] != b'/'))
            } else {
                previous[position - 1] && if token == b'?' { path[position - 1] != b'/' } else { token == path[position - 1] }
            };
        }
        previous = next;
    }
    previous[path.len()]
}

pub fn any_match(patterns: &[String], path: &str) -> bool {
    patterns.iter().any(|p| glob_match(p, path))
}

impl Permissions {
    pub fn may_read(&self, resolved_path: &str) -> bool {
        any_match(&self.filesystem.read, resolved_path)
    }

    pub fn may_write(&self, resolved_path: &str) -> bool {
        any_match(&self.filesystem.write, resolved_path)
    }
}

pub fn describe_native(tool: &str, data_root: &std::path::Path, stores: &crate::storage::stores::Roots) -> String {
    let Some(permissions) = native(tool) else {
        return format!("no manifest declared for `{tool}`");
    };
    let list = |globs: &[String]| -> String {
        if globs.is_empty() {
            "none".to_string()
        } else {
            globs.iter().map(|glob| placed(glob, data_root, stores)).collect::<Vec<_>>().join(", ")
        }
    };
    let network = match permissions.network.egress {
        Egress::None => "no network".to_string(),
        Egress::Allowlist => format!("network: {}", list(&permissions.network.domains)),
        Egress::Full => "network: full".to_string(),
    };
    format!(
        "writes {}; reads {}; {}; {}",
        list(&permissions.filesystem.write),
        list(&permissions.filesystem.read),
        network,
        permissions.exec.describe()
    )
}

fn placed(glob: &str, data_root: &std::path::Path, stores: &crate::storage::stores::Roots) -> String {
    let Some(under) = glob.strip_prefix("~/.resolute/") else {
        return glob.to_string();
    };
    let (first, rest) = under.split_once('/').unwrap_or((under, ""));
    let folder = match crate::storage::stores::Store::parse(first) {
        Some(store) => stores.get(store).to_path_buf(),
        None => data_root.join(first),
    };
    match rest {
        "" => folder.display().to_string(),
        _ => format!("{}/{rest}", folder.display()),
    }
}

pub fn native(tool: &str) -> Option<Permissions> {
    let all = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();

    let reader = |read: &[&str]| Permissions {
        filesystem: Filesystem {
            read: all(read),
            write: Vec::new(),
            temp: false,
        },
        ..Permissions::default()
    };

    let writer = || Permissions {
        filesystem: Filesystem {
            read: all(&["./**"]),
            write: all(&["./**"]),
            temp: true,
        },
        ..Permissions::default()
    };

    let exec_writer = |binaries: &[&str]| Permissions {
        exec: Exec {
            can_exec: true,
            allowed_binaries: all(binaries),
        },
        resources: ResourceLimits {
            wall_time_secs: crate::sandbox::kill::EXEC_TOOL_WALL_TIME.as_secs(),
            ..DEFAULT_LIMITS
        },
        ..writer()
    };

    let proxied = |read: &[&str], write: &[&str]| Permissions {
        filesystem: Filesystem {
            read: all(read),
            write: all(write),
            temp: false,
        },
        ..Permissions::default()
    };

    Some(match tool {
        "Bash" => Permissions {
            network: Network {
                egress: Egress::Allowlist,
                ..Network::default()
            },
            resources: ResourceLimits {
                wall_time_secs: 120,
                ..DEFAULT_LIMITS
            },
            ..exec_writer(&["*"])
        },
        "Offer" | "Read" | "Grep" | "Glob" => reader(&["./**"]),
        "Write" | "Edit" => writer(),
        "WebSearch" => Permissions {
            network: Network {
                egress: Egress::Full,
                domains: Vec::new(),
                justification: Some("WebSearch queries search engines".into()),
            },
            ..Permissions::default()
        },
        "WebFetch" => Permissions {
            network: Network {
                egress: Egress::Full,
                domains: Vec::new(),
                justification: Some("WebFetch fetches arbitrary URLs per operator request".into()),
            },
            ..Permissions::default()
        },
        "AskUser" => Permissions::default(),
        "memory" => proxied(&["~/.resolute/memory/**"], &["~/.resolute/memory/**"]),
        "Spawn" => Permissions::default(),
        "SendMessage" => Permissions::default(),
        "Retrieve" => proxied(&["~/.resolute/sessions/**"], &[]),
        "FindTools" => Permissions::default(),

        "Patch" => writer(),
        "Tree" | "Diff" => reader(&["./**"]),
        "Git" => exec_writer(&["git"]),
        "Process" => reader(&["/proc"]),
        "Notebook" => exec_writer(&["jupyter"]),
        "CodeExec" => exec_writer(&["python3", "python", "node", "ruby"]),
        "Todo" => proxied(&["~/.resolute/sessions/**"], &["~/.resolute/sessions/**"]),
        "Snapshot" => Permissions {
            filesystem: Filesystem {
                read: all(&["./**"]),
                write: all(&["./**", "~/.resolute/sessions/**"]),
                temp: false,
            },
            exec: Exec {
                can_exec: true,
                allowed_binaries: vec!["git".to_string()],
            },
            resources: ResourceLimits {
                wall_time_secs: crate::sandbox::kill::EXEC_TOOL_WALL_TIME.as_secs(),
                ..DEFAULT_LIMITS
            },
            ..Permissions::default()
        },
        "Convert" => exec_writer(&[
            "pandoc",
            "ffmpeg",
            "convert",
            "magick",
            "libreoffice",
            "soffice",
        ]),
        "Scan" => Permissions {
            exec: Exec {
                can_exec: true,
                allowed_binaries: all(&[
                    "pylint",
                    "mypy",
                    "ruff",
                    "eslint",
                    "tsc",
                    "cargo",
                    "clippy",
                    "cargo-audit",
                    "pip-audit",
                    "npm",
                    "audit",
                ]),
            },
            resources: ResourceLimits {
                wall_time_secs: crate::sandbox::kill::EXEC_TOOL_WALL_TIME.as_secs(),
                ..DEFAULT_LIMITS
            },
            ..reader(&["./**"])
        },
        "Orchestrate" => Permissions {
            filesystem: Filesystem {
                read: all(&["./**"]),
                write: all(&["./**"]),
                temp: false,
            },
            exec: Exec {
                can_exec: true,
                allowed_binaries: all(&["docker", "podman"]),
            },
            resources: ResourceLimits {
                wall_time_secs: 900,
                ..DEFAULT_LIMITS
            },
            ..Permissions::default()
        },
        "Canary" => proxied(
            &["~/.resolute/tools/canary/**"],
            &["~/.resolute/tools/canary/**"],
        ),

        "Report" => Permissions::default(),
        "Project" => Permissions::default(),
        "Schedule" => Permissions::default(),

        "prompts" | "notes" | "automations" | "schedule" => {
            let store = crate::storage::stores::Store::parse(tool)?;
            proxied(&[store.manifest_glob().as_str()], &[])
        }

        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_manifest_grants_nothing() {
        let p = Permissions::default();
        assert!(p.filesystem.read.is_empty(), "no reads");
        assert!(p.filesystem.write.is_empty(), "no writes");
        assert!(!p.filesystem.temp, "no /tmp");
        assert_eq!(p.network.egress, Egress::None, "no network");
        assert!(!p.exec.can_exec, "no subprocesses");
        assert!(p.exec.allowed_binaries.is_empty(), "no binaries");
        assert_eq!(
            p.resources, DEFAULT_LIMITS,
            "daemon defaults, not unlimited"
        );
    }

    #[test]
    fn the_report_tool_is_granted_nothing_because_the_daemon_proxies_every_write() {
        let report = native("Report").expect("the tool table declares Report");
        for path in [
            "./.resolute/scoreboard.json",
            "./.resolute/metrics.jsonl",
            "./.resolute/project.toml",
            "/etc/passwd",
        ] {
            assert!(!report.may_read(path), "Report may read {path}");
            assert!(!report.may_write(path), "Report may write {path}");
        }
        assert_eq!(report.network.egress, Egress::None, "Report has no network");
        assert!(!report.exec.can_exec, "Report may exec");
        assert!(!report.filesystem.temp, "Report has /tmp");

        let canary = native("Canary").expect("Canary is tabulated");
        assert!(
            canary.may_write("~/.resolute/tools/canary/x.json"),
            "the control tool cannot write its own storage, so `may_write` says no to everything and the assertions above read nothing"
        );
    }

    #[test]
    fn a_default_manifest_can_read_and_write_nothing_at_all() {
        let p = Permissions::default();
        for path in ["./src/main.rs", "/etc/passwd", "anything"] {
            assert!(!p.may_read(path), "{path}");
            assert!(!p.may_write(path), "{path}");
        }
    }

    #[test]
    fn an_empty_binary_allowlist_blocks_exec_even_when_can_exec_is_true() {
        let exec = Exec {
            can_exec: true,
            allowed_binaries: Vec::new(),
        };
        assert!(!exec.may_exec("sh"));
        assert!(!exec.may_exec("anything"));
    }

    #[test]
    fn the_wildcard_is_the_explicit_allow_anything() {
        let exec = Exec {
            can_exec: true,
            allowed_binaries: vec!["*".into()],
        };
        assert!(exec.may_exec("sh"));
        assert!(exec.may_exec("python3"));
    }

    #[test]
    fn a_specific_allowlist_admits_only_those_binaries() {
        let exec = Exec {
            can_exec: true,
            allowed_binaries: vec!["git".into(), "rg".into()],
        };
        assert!(exec.may_exec("git"));
        assert!(!exec.may_exec("sh"), "not on the list");
    }

    #[test]
    fn can_exec_false_blocks_everything_regardless_of_the_allowlist() {
        let exec = Exec {
            can_exec: false,
            allowed_binaries: vec!["*".into()],
        };
        assert!(!exec.may_exec("sh"));
    }

    #[test]
    fn full_egress_without_justification_is_rejected() {
        let p = Permissions {
            network: Network {
                egress: Egress::Full,
                ..Network::default()
            },
            ..Permissions::default()
        };
        assert_eq!(
            p.validate("SomePlugin"),
            Err(ManifestError::UnjustifiedFullEgress {
                tool: "SomePlugin".into()
            })
        );
    }

    #[test]
    fn a_blank_justification_does_not_count() {
        let p = Permissions {
            network: Network {
                egress: Egress::Full,
                justification: Some("   ".into()),
                ..Network::default()
            },
            ..Permissions::default()
        };
        assert!(p.validate("SomePlugin").is_err());
    }

    #[test]
    fn justified_full_egress_validates() {
        assert_eq!(native("WebFetch").unwrap().validate("WebFetch"), Ok(()));
        assert_eq!(native("WebSearch").unwrap().validate("WebSearch"), Ok(()));
    }

    #[test]
    fn narrower_egress_needs_no_justification() {
        for egress in [Egress::None, Egress::Allowlist] {
            let p = Permissions {
                network: Network {
                    egress,
                    ..Network::default()
                },
                ..Permissions::default()
            };
            assert_eq!(p.validate("T"), Ok(()), "{egress:?}");
        }
    }

    #[test]
    fn every_egress_value_round_trips() {
        for e in [Egress::None, Egress::Allowlist, Egress::Full] {
            assert_eq!(Egress::parse(e.as_str()), Some(e));
        }
        assert_eq!(Egress::parse("partial"), None);
    }

    #[test]
    fn the_native_manifests_match_the_declared_table() {
        type Row = (
            &'static str,
            &'static [&'static str],
            &'static [&'static str],
            Egress,
            bool,
        );
        let cases: &[Row] = &[
            ("Read", &["./**"], &[], Egress::None, false),
            ("Write", &["./**"], &["./**"], Egress::None, false),
            ("Edit", &["./**"], &["./**"], Egress::None, false),
            ("Grep", &["./**"], &[], Egress::None, false),
            ("Glob", &["./**"], &[], Egress::None, false),
            ("Bash", &["./**"], &["./**"], Egress::Allowlist, true),
            ("WebSearch", &[], &[], Egress::Full, false),
            ("WebFetch", &[], &[], Egress::Full, false),
            ("Spawn", &[], &[], Egress::None, false),
            ("CodeExec", &["./**"], &["./**"], Egress::None, true),
        ];
        for (tool, read, write, egress, can_exec) in cases {
            let p = native(tool).unwrap_or_else(|| panic!("{tool} should have a manifest"));
            assert_eq!(p.filesystem.read, *read, "{tool} read");
            assert_eq!(p.filesystem.write, *write, "{tool} write");
            assert_eq!(p.network.egress, *egress, "{tool} egress");
            assert_eq!(p.exec.can_exec, *can_exec, "{tool} can_exec");
        }
    }

    #[test]
    fn every_native_manifest_validates() {
        for tool in [
            "Read",
            "Write",
            "Edit",
            "Grep",
            "Glob",
            "Bash",
            "WebSearch",
            "WebFetch",
            "Spawn",
            "CodeExec",
        ] {
            assert_eq!(native(tool).unwrap().validate(tool), Ok(()), "{tool}");
        }
    }

    #[test]
    fn the_read_only_tools_really_cannot_write() {
        for tool in ["Offer", "Read", "Grep", "Glob"] {
            let p = native(tool).unwrap();
            assert!(p.may_read("src/main.rs"), "{tool} should read");
            assert!(!p.may_write("src/main.rs"), "{tool} must not write");
            assert!(!p.exec.may_exec("sh"), "{tool} must not exec");
        }
    }

    #[test]
    fn the_web_tools_touch_no_files_at_all() {
        for tool in ["WebSearch", "WebFetch"] {
            let p = native(tool).unwrap();
            assert!(!p.may_read("src/main.rs"), "{tool}");
            assert!(!p.may_write("src/main.rs"), "{tool}");
        }
    }

    #[test]
    fn an_unknown_tool_has_no_native_manifest() {
        assert_eq!(native("SomePluginTool"), None);
    }

    #[test]
    fn double_star_spans_directories() {
        assert!(glob_match("./**", "src/main.rs"));
        assert!(glob_match("./**", "a/b/c/d.txt"));
        assert!(glob_match("./src/**", "src/config/mod.rs"));
        assert!(!glob_match("./src/**", "tests/main.rs"));
    }

    #[test]
    fn a_single_star_does_not_cross_a_separator() {
        assert!(glob_match("src/*.rs", "src/main.rs"));
        assert!(!glob_match("src/*.rs", "src/config/mod.rs"));
    }

    #[test]
    fn question_mark_matches_one_character_but_not_a_separator() {
        assert!(glob_match("a?c", "abc"));
        assert!(!glob_match("a?c", "ac"));
        assert!(!glob_match("a?c", "a/c"));
    }

    #[test]
    fn the_dot_slash_prefix_is_project_relative_on_both_sides() {
        assert!(glob_match("./src/**", "./src/main.rs"));
        assert!(glob_match("src/**", "./src/main.rs"));
    }

    #[test]
    fn an_absolute_glob_matches_an_absolute_path() {
        assert!(glob_match("/tmp/**", "/tmp/scratch/x"));
        assert!(!glob_match("/tmp/**", "/etc/passwd"));
    }

    #[test]
    fn a_resolved_symlink_target_outside_the_glob_is_refused() {
        let read = vec!["./**".to_string()];
        assert!(any_match(&read, "src/main.rs"));
        assert!(!any_match(&read, "/etc/passwd"));
    }

    #[test]
    fn a_project_relative_glob_never_matches_an_absolute_path() {
        for path in ["/etc/passwd", "/root/.ssh/id_rsa", "/proc/self/environ"] {
            assert!(!glob_match("./**", path), "{path}");
            assert!(!glob_match("**", path), "{path}");
            assert!(!glob_match("./src/**", path), "{path}");
        }
    }

    #[test]
    fn an_absolute_glob_never_matches_a_relative_path() {
        assert!(!glob_match("/tmp/**", "tmp/scratch"));
        assert!(!glob_match("/tmp/**", "./tmp/scratch"));
    }

    #[test]
    fn an_empty_pattern_list_matches_nothing() {
        assert!(!any_match(&[], "anything"));
    }

    #[test]
    fn limits_within_the_session_budget_are_left_alone() {
        let tools = vec![DEFAULT_LIMITS; 2];
        let (scaled, changed) = scale_to_session(&tools, 2048);
        assert!(!changed);
        assert_eq!(scaled, tools);
    }

    #[test]
    fn limits_over_budget_scale_down_proportionally() {
        let tools = vec![
            ResourceLimits {
                memory_mb: 512,
                ..DEFAULT_LIMITS
            },
            ResourceLimits {
                memory_mb: 512,
                ..DEFAULT_LIMITS
            },
            ResourceLimits {
                memory_mb: 512,
                ..DEFAULT_LIMITS
            },
        ];
        let (scaled, changed) = scale_to_session(&tools, 768);
        assert!(changed);
        assert_eq!(scaled.iter().map(|l| l.memory_mb).sum::<u64>(), 768);
        assert!(scaled.iter().all(|l| l.memory_mb == 256));
    }

    #[test]
    fn scaling_never_rounds_back_over_the_ceiling() {
        let tools = vec![
            ResourceLimits {
                memory_mb: 100,
                ..DEFAULT_LIMITS
            },
            ResourceLimits {
                memory_mb: 100,
                ..DEFAULT_LIMITS
            },
            ResourceLimits {
                memory_mb: 100,
                ..DEFAULT_LIMITS
            },
        ];
        let (scaled, _) = scale_to_session(&tools, 100);
        assert!(scaled.iter().map(|l| l.memory_mb).sum::<u64>() <= 100);
    }

    #[test]
    fn a_tool_declaring_more_memory_than_the_session_has_is_scaled_and_says_so() {
        let (limits, notice) = session_limits("Bash", 128).expect("Bash has a built-in manifest");
        assert_eq!(limits.memory_mb, 128, "the session budget is the ceiling");
        let notice = notice.expect("scaling happened and nobody was told");
        assert!(notice.contains("Scaling down proportionally"), "{notice}");
        assert!(notice.contains("memory `128MiB`"), "the scale-down notice does not give the limit in MiB, the unit a breach reports: {notice}");

        let (unchanged, quiet) =
            session_limits("Bash", 4096).expect("Bash has a built-in manifest");
        assert_eq!(unchanged.memory_mb, DEFAULT_LIMITS.memory_mb);
        assert!(quiet.is_none(), "warned about a limit that fits: {quiet:?}");

        assert!(session_limits("some-plugin-tool", 128).is_none());
    }

    #[test]
    fn the_scale_down_notice_names_the_effective_limits() {
        let notice = scale_down_notice("50%", "256MB");
        assert!(notice.contains("Scaling down proportionally"));
        assert!(notice.contains("CPU `50%`"));
        assert!(notice.contains("memory `256MB`"));
    }

    #[test]
    fn an_absent_temp_flag_grants_no_tmp_access() {
        assert!(!Filesystem::default().temp);
        assert!(TEMP_DEFAULT_NOTE.contains("no /tmp access"));
    }
}

#[cfg(test)]
mod described_where_it_is {
    #[test]
    fn a_moved_store_is_named_where_it_was_moved_and_the_rest_under_the_data_root() {
        let root = std::path::Path::new("/srv/held/data");
        let layout = crate::storage::Layout::at(root.to_path_buf());
        let config = crate::config::from_str_for_test("[stores]\nnotes = \"/srv/elsewhere/notes\"\n");
        let roots = crate::storage::stores::Roots::resolve(&layout, &config);
        let notes = super::describe_native("notes", root, &roots);
        assert!(notes.contains("/srv/elsewhere/notes/**") && !notes.contains("~/.resolute"), "{notes}");
        let snapshot = super::describe_native("Snapshot", root, &roots);
        assert!(snapshot.contains("/srv/held/data/sessions/**") && !snapshot.contains("~/.resolute"), "{snapshot}");
    }
}

#[cfg(test)]
thread_local! {
    static GLOB_WORK: std::cell::Cell<Option<(usize, usize)>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn glob_worked() {
    GLOB_WORK.with(|work| {
        if let Some((steps, limit)) = work.get() {
            assert!(steps < limit, "glob matching exceeded its polynomial work bound of {limit} steps");
            work.set(Some((steps + 1, limit)));
        }
    });
}

#[cfg(test)]
mod glob_work_gates {
    #[test]
    fn glob_matching_has_a_polynomial_work_bound() {
        let measured = std::time::Instant::now();
        struct Reset;
        impl Drop for Reset { fn drop(&mut self) { super::GLOB_WORK.with(|work| work.set(None)); } }
        let _reset = Reset;
        let pattern = format!("{}b", "*a".repeat(10));
        let path = "a".repeat(32);
        let budget = (pattern.len() + 1) * (path.len() + 2) * 2;
        super::GLOB_WORK.with(|work| work.set(Some((0, budget))));
        assert!(!super::glob_match(&pattern, &path));
        let refused_work = super::GLOB_WORK.with(|work| work.get().unwrap().0);
        super::GLOB_WORK.with(|work| work.set(Some((0, budget))));
        assert!(super::glob_match(&pattern, &format!("{path}b")));
        let accepted_work = super::GLOB_WORK.with(|work| work.get().unwrap().0);
        assert!(refused_work > 0 && accepted_work > 0, "the work counter did not observe matching");
        eprintln!("measured adversarial glob refusal in {refused_work} steps and accepted control in {accepted_work} steps, budget {budget}, elapsed {:?}", measured.elapsed());
    }
}
