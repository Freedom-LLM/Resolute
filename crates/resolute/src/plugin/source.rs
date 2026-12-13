use std::fmt;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Path(PathBuf),
    Named(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    Empty,
    AnAddress {
        given: String,
    },
    NameNotAddressable {
        name: String,
    },
    Unreadable {
        given: String,
    },
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Empty => write!(
                f,
                "Name what to install: a directory or a `.tar.gz` archive on this \
                 machine."
            ),
            Refusal::AnAddress { given } => write!(
                f,
                "`{given}` is an address, and Resolute does not download plugins: it \
                 installs a directory or a `.tar.gz` archive on this machine. Download \
                 it first, for example with `git clone <address>` or `curl -LO \
                 <address>`, then run `resolute plugins install <path>` with the path it \
                 was saved to."
            ),
            Refusal::Unreadable { given } => write!(
                f,
                "`{given}` is not something this reads. Name a directory or a `.tar.gz` \
                 archive on this machine."
            ),
            Refusal::NameNotAddressable { name } => write!(
                f,
                "`{name}` is a bare name and there is nowhere to look it up. Set \
                 `{SOURCES_KEY}` to the directories to look in, or name a directory or \
                 a `.tar.gz` archive on this machine."
            ),
        }
    }
}

fn is_plain(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

pub fn is_an_address(given: &str) -> bool {
    let lowered = given.trim().to_ascii_lowercase();
    if lowered.starts_with("github:") {
        return true;
    }
    lowered.split_once("://").is_some_and(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '.' || c == '-')
    })
}

pub fn parse(given: &str) -> Result<Source, Refusal> {
    let given = given.trim();
    if given.is_empty() {
        return Err(Refusal::Empty);
    }
    if is_an_address(given) {
        return Err(Refusal::AnAddress {
            given: given.to_string(),
        });
    }
    if given.starts_with('/') || given.starts_with('.') || given.starts_with('~') {
        return Ok(Source::Path(PathBuf::from(given)));
    }
    if given.contains('/') {
        return Ok(Source::Path(PathBuf::from(given)));
    }
    if !is_plain(given) {
        return Err(Refusal::Unreadable {
            given: given.to_string(),
        });
    }
    Ok(Source::Named(given.to_string()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unusable {
    NotAnAbsolutePath,
    AnAddress,
    NotADirectory,
    NotExaminable { why: String },
}

impl fmt::Display for Unusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unusable::NotAnAbsolutePath => write!(f, "not an absolute path"),
            Unusable::AnAddress => write!(
                f,
                "an address, and a place to look is a directory on this machine"
            ),
            Unusable::NotADirectory => write!(f, "not a directory on this machine"),
            Unusable::NotExaminable { why } => write!(f, "cannot be examined: {why}"),
        }
    }
}

pub fn look_in(configured: &[String]) -> (Vec<PathBuf>, Vec<(String, Unusable)>) {
    let mut usable = Vec::new();
    let mut refused = Vec::new();
    for entry in configured {
        let trimmed = match entry.trim_end_matches('/') {
            "" => entry.as_str(),
            trimmed => trimmed,
        };
        match parse(trimmed) {
            Ok(Source::Path(path)) if path.is_absolute() => match std::fs::metadata(&path) {
                Ok(found) if !found.is_dir() => {
                    refused.push((entry.clone(), Unusable::NotADirectory));
                }
                Ok(_) => usable.push(path),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    refused.push((entry.clone(), Unusable::NotADirectory));
                }
                Err(err) => refused.push((
                    entry.clone(),
                    Unusable::NotExaminable {
                        why: plain(&err.to_string(), REASON_SHOWN),
                    },
                )),
            },
            Err(Refusal::AnAddress { .. }) => {
                refused.push((entry.clone(), Unusable::AnAddress));
            }
            _ => refused.push((entry.clone(), Unusable::NotAnAbsolutePath)),
        }
    }
    (usable, refused)
}

pub fn places_line(places: &[PathBuf]) -> String {
    let shown = places.len().min(ENTRIES_SHOWN);
    let named: Vec<String> = places[..shown]
        .iter()
        .map(|place| quoted(&place.display().to_string()))
        .collect();
    let mut line = named.join(", ");
    if places.len() > shown {
        line.push_str(&format!(" and {} more", places.len() - shown));
    }
    line
}

const ENTRY_SHOWN: usize = 120;
const REASON_SHOWN: usize = 120;
const ENTRIES_SHOWN: usize = 10;

fn plain(text: &str, room: usize) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if out.len() == room {
            break;
        }
        out.push(if c == ' ' || c.is_ascii_graphic() {
            c
        } else {
            '?'
        });
    }
    out
}

fn quoted(entry: &str) -> String {
    let mut out = String::from("\"");
    let mut room = ENTRY_SHOWN;
    let mut clipped = false;
    for c in entry.chars() {
        let rendered: &str = match c {
            '"' => "\\\"",
            '\\' => "\\\\",
            c if c == ' ' || c.is_ascii_graphic() => {
                out.push(c);
                room -= 1;
                if room == 0 {
                    clipped = entry.chars().count() > ENTRY_SHOWN;
                    break;
                }
                continue;
            }
            _ => "?",
        };
        if rendered.len() > room {
            clipped = true;
            break;
        }
        room -= rendered.len();
        out.push_str(rendered);
    }
    out.push('"');
    if clipped {
        out.push_str(" (clipped)");
    }
    out
}

pub fn unusable_line(refused: &[(String, Unusable)]) -> Option<String> {
    if refused.is_empty() {
        return None;
    }
    let shown = refused.len().min(ENTRIES_SHOWN);
    let named: Vec<String> = refused[..shown]
        .iter()
        .map(|(entry, why)| format!("{} ({why})", quoted(entry)))
        .collect();
    let mut line = format!(
        "`{SOURCES_KEY}` is a list of directories on this machine to look in, and \
         these entries are not used: {}.",
        named.join(", ")
    );
    if refused.len() > shown {
        line.push_str(&format!(" And {} more.", refused.len() - shown));
    }
    Some(line)
}

pub fn resolve(given: &str, places: &[PathBuf]) -> Result<Vec<Source>, Refusal> {
    let Source::Named(name) = parse(given)? else {
        return parse(given).map(|source| vec![source]);
    };
    if places.is_empty() {
        return Err(Refusal::NameNotAddressable { name });
    }
    let addressed: Vec<Source> = places
        .iter()
        .filter_map(|place| {
            crate::storage::child_named(place, &name).map(Source::Path)
        })
        .collect();
    match addressed.is_empty() {
        true => Err(Refusal::NameNotAddressable { name }),
        false => Ok(addressed),
    }
}

pub const SOURCES_KEY: &str = "plugins.sources";

pub fn configured(cfg: Option<&crate::config::Config>) -> Vec<String> {
    cfg.and_then(|c| c.get(SOURCES_KEY))
        .and_then(|entry| entry.node.as_array())
        .map(|array| {
            array
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_on_this_machine_is_read_as_a_path() {
        for given in [
            "/srv/plugins/one",
            "./one",
            "../one",
            "~/plugins/one",
            "a/b",
        ] {
            assert_eq!(
                parse(given),
                Ok(Source::Path(PathBuf::from(given))),
                "{given}"
            );
        }
    }

    #[test]
    fn an_address_is_refused_and_told_to_download_it_first() {
        for given in [
            "https://example.test/one.tar.gz",
            "HTTPS://example.test/one.tar.gz",
            "https://",
            "http://example.test/one.tar.gz",
            "HtTp://x",
            "ftp://example.test/one",
            "file://tmp/one",
            "git://x/y",
            "ssh://x/y",
            "github:someone/a-plugin@v1.2.0",
            "GitHub:someone/a-plugin@v1",
            "github:someone/a-plugin",
            "github:some one/a@v1",
            "github:",
            "  https://example.test/padded.tar.gz  ",
        ] {
            let Err(refused) = parse(given) else {
                panic!("{given} is an address and was read as something to install");
            };
            assert_eq!(
                refused,
                Refusal::AnAddress {
                    given: given.trim().to_string()
                },
                "{given}"
            );
            let said = refused.to_string();
            for told in [
                "does not download",
                "a directory or a `.tar.gz` archive on this machine",
                "git clone",
                "curl",
                "resolute plugins install <path>",
            ] {
                assert!(said.contains(told), "{given}: {said}");
            }
        }
    }

    #[test]
    fn something_that_only_looks_like_an_address_is_still_a_path_or_a_name() {
        for given in ["/srv/x://y", "./https://x", "~/github:one", "1http://x"] {
            assert!(
                matches!(parse(given), Ok(Source::Path(_))),
                "{given} is a path on this machine"
            );
        }
        for given in ["githubber", "github-tools", "https"] {
            assert_eq!(
                parse(given),
                Ok(Source::Named(given.to_string())),
                "{given} is a bare name"
            );
        }
        for given in ["weird:name", "http:x"] {
            assert!(
                matches!(parse(given), Err(Refusal::Unreadable { .. })),
                "{given} is no address and no name"
            );
        }
    }

    #[test]
    fn nothing_named_at_all_says_what_to_name() {
        assert_eq!(parse("   "), Err(Refusal::Empty));
        assert!(
            parse("")
                .unwrap_err()
                .to_string()
                .contains("Name what to install")
        );
    }

    #[test]
    fn a_bare_name_with_nowhere_to_look_is_refused_naming_what_this_build_installs() {
        assert_eq!(parse("one"), Ok(Source::Named("one".to_string())));

        let Err(refused) = resolve("one", &[]) else {
            panic!("a bare name with nowhere to look resolves to nothing");
        };
        let said = refused.to_string();
        assert!(said.contains("bare name"), "{said}");
        assert!(said.contains(SOURCES_KEY), "{said}");
        assert!(said.contains("a `.tar.gz` archive"), "{said}");
        assert!(!said.contains("https://"), "{said}");
    }

    #[test]
    fn every_refusal_offers_only_forms_this_build_installs() {
        for refusal in every_refusal() {
            let said = refusal.to_string();
            assert!(
                said.contains("directory") && said.contains("`.tar.gz` archive"),
                "a refusal names no form this build installs: {said}"
            );
            for refused in ["https://", "http://", "ftp://", "file://", "git://", "ssh://", "github:"] {
                assert!(
                    !said.contains(&format!("Name {refused}"))
                        && !said.contains(&format!("Write {refused}"))
                        && !said.contains(&format!("or {refused}"))
                        && !said.contains(&format!("an `{refused}")),
                    "a refusal offers `{refused}`, which the installer refuses: {said}"
                );
            }
        }
    }

    #[test]
    fn no_refusal_names_a_place_that_hands_out_plugins() {
        for refusal in every_refusal() {
            let said = refusal.to_string().to_ascii_lowercase();
            for forbidden in ["registry", "registries", "repository", "index"] {
                assert!(
                    !said.contains(forbidden),
                    "a refusal names {forbidden}: {said}"
                );
            }
            assert!(said.is_ascii(), "a refusal is not plain ascii: {said}");
        }
    }

    fn every_refusal() -> Vec<Refusal> {
        vec![
            Refusal::Empty,
            Refusal::AnAddress {
                given: "https://example.test/a.tar.gz".to_string(),
            },
            Refusal::NameNotAddressable {
                name: "one".to_string(),
            },
            Refusal::Unreadable {
                given: "a b".to_string(),
            },
        ]
    }

    #[test]
    fn a_bare_name_resolves_against_every_place_the_operator_set_and_nowhere_else() {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-places-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let first = dir.join("first");
        let second = dir.join("second");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let file = dir.join("a-file");
        std::fs::write(&file, b"x").unwrap();

        let (usable, refused) = look_in(&[
            first.display().to_string(),
            format!("{}/", second.display()),
        ]);
        assert_eq!(usable, vec![first.clone(), second.clone()]);
        assert!(refused.is_empty());
        assert_eq!(
            resolve("one", &usable),
            Ok(vec![
                Source::Path(first.join("one")),
                Source::Path(second.join("one")),
            ]),
            "every place the operator lists is offered, in the order they wrote them"
        );

        let (usable, refused) = look_in(&[
            first.display().to_string(),
            "https://example.test/p".to_string(),
            "relative/here".to_string(),
            "~/plugins".to_string(),
            file.display().to_string(),
            "/definitely/not/here".to_string(),
            "/".to_string(),
            String::new(),
        ]);
        assert_eq!(
            usable,
            vec![first.clone(), PathBuf::from("/")],
            "a good entry is still used, and the root is an absolute directory"
        );
        let named: Vec<&str> = refused.iter().map(|(entry, _)| entry.as_str()).collect();
        assert_eq!(
            named,
            vec![
                "https://example.test/p",
                "relative/here",
                "~/plugins",
                file.display().to_string().as_str(),
                "/definitely/not/here",
                "",
            ],
            "an entry that cannot be used is not passed over"
        );
        assert_eq!(refused[0].1, Unusable::AnAddress);
        assert_eq!(refused[1].1, Unusable::NotAnAbsolutePath);
        assert_eq!(refused[3].1, Unusable::NotADirectory);
        assert_eq!(refused[4].1, Unusable::NotADirectory);
        assert_eq!(refused[5].1, Unusable::NotAnAbsolutePath);

        let written_as_addresses = [
            "github:someone/one@v1",
            "github:someone/one",
            "github:some one/a@v1",
            "GitHub:someone/one@v1",
            "http://example.test/p",
            "ftp://example.test/p",
        ];
        let (_, addresses) = look_in(
            &written_as_addresses
                .iter()
                .map(|entry| entry.to_string())
                .collect::<Vec<String>>(),
        );
        assert_eq!(
            addresses.len(),
            written_as_addresses.len(),
            "an address was taken as a place to look"
        );
        for (entry, why) in &addresses {
            assert_eq!(*why, Unusable::AnAddress, "{entry}");
        }

        let said = unusable_line(&refused).expect("entries that cannot be used are named");
        for entry in &named {
            assert!(said.contains(entry), "{entry:?} is not named: {said}");
        }
        assert!(said.contains("not an absolute path"), "{said}");
        assert!(
            said.contains("a place to look is a directory on this machine"),
            "{said}"
        );
        assert!(said.contains("not a directory on this machine"), "{said}");
        assert!(
            said.contains("\"\""),
            "an empty entry is not visible: {said}"
        );
        assert!(unusable_line(&[]).is_none());

        let hostile = vec![
            "\u{1b}[31mred\u{1b}[0m\nsecond line".to_string(),
            "/\u{1b}[incomplete-then-more-text".to_string(),
            "/a\" (not a directory), \"/etc/passwd".to_string(),
            "/\u{202e}gpj.exe".to_string(),
            "/\u{2028}split".to_string(),
            format!("/{}", "x".repeat(400)),
        ];
        let (_, refused) = look_in(&hostile);
        assert_eq!(refused.len(), hostile.len());
        let said = unusable_line(&refused).expect("a hostile entry is still named");
        assert_eq!(said.lines().count(), 1, "an entry forged a line: {said}");
        assert!(
            said.is_ascii(),
            "a non-ascii entry reached the terminal: {said}"
        );
        assert!(
            !said.contains('\u{1b}'),
            "an entry carried an escape: {said}"
        );
        let bytes: Vec<char> = said.chars().collect();
        let unescaped = bytes
            .iter()
            .enumerate()
            .filter(|(at, c)| **c == '"' && (*at == 0 || bytes[at - 1] != '\\'))
            .count();
        assert_eq!(
            unescaped,
            hostile.len() * 2,
            "an entry opened or closed a quote of its own, so it can forge another \
             entry: {said}"
        );
        assert!(
            said.contains("(clipped)"),
            "a long entry is not bounded: {said}"
        );
        assert!(
            said.contains("incomplete-then-more-text"),
            "an unfinished escape swallowed the path the operator wrote: {said}"
        );
        let long = format!("/{}", "\\".repeat(400));
        let (_, refused) = look_in(&[long]);
        let said = unusable_line(&refused).unwrap();
        assert!(said.contains("(clipped)"), "{said}");
        assert!(
            said.len() < 300,
            "an entry that renders two characters per character escapes the bound: {} \
             characters",
            said.len()
        );

        let many: Vec<String> = (0..3000).map(|at| format!("bad-{at}")).collect();
        let (_, refused) = look_in(&many);
        assert_eq!(refused.len(), 3000);
        let said = unusable_line(&refused).unwrap();
        assert!(said.contains("And 2990 more."), "{said}");
        assert!(
            said.len() < 900,
            "a config with many bad entries has no bound on the line: {} characters",
            said.len()
        );

        assert_eq!(
            resolve("one", &[]),
            Err(Refusal::NameNotAddressable {
                name: "one".to_string()
            })
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn something_that_is_no_shape_at_all_is_not_called_a_name() {
        for given in ["C:\\plugins\\one", "one two", "\u{e9}clair", "a|b", "a;b"] {
            let Err(refused) = parse(given) else {
                panic!("{given} is not a shape this reads");
            };
            assert!(
                matches!(refused, Refusal::Unreadable { .. }),
                "{given}: {refused}"
            );
        }
    }

    #[test]
    fn the_places_to_look_are_read_from_the_key_the_operator_writes() {
        let text = format!(
            "[plugins]\n{} = [\"/srv/plugins\", \"https://example.test/p\"]\n",
            SOURCES_KEY.rsplit('.').next().unwrap()
        );
        let cfg = crate::config::from_str_for_test(&text);
        assert_eq!(
            configured(Some(&cfg)),
            vec![
                "/srv/plugins".to_string(),
                "https://example.test/p".to_string()
            ],
            "the key the operator writes does not reach the resolver"
        );
        assert!(configured(None).is_empty());
    }

    #[test]
    fn a_name_cannot_walk_out_of_the_place_it_is_looked_up_in() {
        let base = vec![PathBuf::from("/srv/plugins")];
        for escape in ["..", "../..", "../etc", "/etc", "a/../..", ".", "./x"] {
            if let Ok(found) = resolve(escape, &base) {
                for source in found {
                    let Source::Path(path) = source else {
                        panic!("{escape} resolved to something that is not a path");
                    };
                    assert!(
                        !path.starts_with("/srv/plugins"),
                        "{escape} was treated as a name inside the place to look: {}",
                        path.display()
                    );
                }
            }
        }
        assert_eq!(
            resolve("a..b", &base),
            Ok(vec![Source::Path(PathBuf::from("/srv/plugins/a..b"))])
        );
    }
}

#[cfg(test)]
mod addressable_name_tests {
    use super::*;

    fn places() -> Vec<PathBuf> {
        vec![
            PathBuf::from("/home/anybody/.resolute/plugins"),
            PathBuf::from("/usr/share/resolute/plugins"),
        ]
    }

    #[test]
    fn anything_shaped_like_a_path_is_read_as_one_and_never_as_a_name() {
        for spelling in ["../escaped", "../../escaped", "./escaped", "..", "."] {
            assert!(
                matches!(parse(spelling), Ok(Source::Path(_))),
                "`{spelling}` is read as a name, and a name is joined onto every \
                 place that is searched"
            );
        }
    }

    #[test]
    fn a_source_addressed_from_a_name_is_a_child_of_the_place_it_was_found_in() {
        let places = places();
        let found = resolve("probe", &places).expect("a real name addresses a source");
        assert_eq!(
            found.len(),
            places.len(),
            "a real name does not reach every place, so this measures nothing"
        );
        for (source, place) in found.iter().zip(places.iter()) {
            let Source::Path(path) = source else {
                panic!("a name addressed something that is not a path in a place");
            };
            assert_eq!(
                path.parent(),
                Some(place.as_path()),
                "{} is not a child of {}, so a name addressed a source outside \
                 the place it was searched in",
                path.display(),
                place.display()
            );
        }
    }
}
