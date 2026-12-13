use std::path::{Component, Path, PathBuf};

pub const MAX_SEGMENT_BYTES: usize = 96;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Empty,
    Absolute,
    Traversal,
    EncodedSeparator,
    NullByte,
    Control,
    ReservedName,
    Hidden,
    TooLong,
    Symlink,
    Escapes,
    Unexaminable,
}

impl Refusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Refusal::Empty => "empty",
            Refusal::Absolute => "absolute",
            Refusal::Traversal => "traversal",
            Refusal::EncodedSeparator => "encoded-separator",
            Refusal::NullByte => "null-byte",
            Refusal::Control => "control-character",
            Refusal::ReservedName => "reserved-name",
            Refusal::Hidden => "hidden",
            Refusal::TooLong => "too-long",
            Refusal::Symlink => "symlink",
            Refusal::Escapes => "escapes-root",
            Refusal::Unexaminable => "unexaminable",
        }
    }

    pub fn message(self, subject: &str) -> String {
        match self {
            Refusal::Empty => format!("The {subject} is empty."),
            Refusal::Absolute => format!(
                "The {subject} is an absolute path. Names are relative to the store and \
                 cannot select a location on the filesystem."
            ),
            Refusal::Traversal => format!(
                "The {subject} walks out of the store with `..`. Names stay inside the store."
            ),
            Refusal::EncodedSeparator => format!(
                "The {subject} contains a percent-encoded path separator. Send the name \
                 decoded; the daemon does not decode it for you."
            ),
            Refusal::NullByte => format!("The {subject} contains a null byte."),
            Refusal::Control => format!("The {subject} contains a control character."),
            Refusal::ReservedName => format!("`.` and `..` are not usable as a {subject}."),
            Refusal::Hidden => {
                format!("The {subject} starts with a dot, which would create a hidden entry.")
            }
            Refusal::TooLong => {
                format!("The {subject} is longer than {MAX_SEGMENT_BYTES} bytes in one segment.")
            }
            Refusal::Symlink => format!(
                "The {subject} resolves through a symbolic link. The store follows no links."
            ),
            Refusal::Escapes => format!("The {subject} resolves outside the store."),
            Refusal::Unexaminable => format!(
                "The {subject} could not be examined on disk, so whether it stays inside the \
                 store is not known. Check the permissions of the store directory."
            ),
        }
    }
}

pub fn sanitize_segment(raw: &str) -> String {
    let decoded = decode_percent_escapes(raw);
    let mut kept: Vec<String> = Vec::new();
    for part in decoded.split(['/', '\\']) {
        let cleaned = scrub_segment(part);
        if cleaned.is_empty() {
            continue;
        }
        kept.push(cleaned);
    }
    let mut out = kept.join("-");
    while out.len() > MAX_SEGMENT_BYTES {
        out.pop();
    }
    out.trim_matches(|c: char| c == '.' || c == '-' || c.is_whitespace())
        .to_string()
}

fn scrub_segment(part: &str) -> String {
    let trimmed = part.trim();
    if trimmed.is_empty() || trimmed.chars().all(|c| c == '.') {
        return String::new();
    }
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if ch.is_control() || ch == '\0' {
            continue;
        }
        if matches!(ch, ':' | '*' | '?' | '"' | '<' | '>' | '|' | '%') {
            out.push('-');
        } else {
            out.push(ch);
        }
    }
    let mut collapsed = String::with_capacity(out.len());
    let mut previous_dash = false;
    for ch in out.chars() {
        if ch == '-' {
            if previous_dash {
                continue;
            }
            previous_dash = true;
        } else {
            previous_dash = false;
        }
        collapsed.push(ch);
    }
    collapsed
        .trim_matches(|c: char| c == '.' || c == '-' || c.is_whitespace())
        .to_string()
}

fn decode_percent_escapes(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' && at + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[at + 1..at + 3]).unwrap_or("");
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte);
                at += 3;
                continue;
            }
        }
        out.push(bytes[at]);
        at += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_string())
}

pub fn check_segment(raw: &str) -> Result<&str, Refusal> {
    if raw.is_empty() {
        return Err(Refusal::Empty);
    }
    if raw == "." || raw == ".." {
        return Err(Refusal::ReservedName);
    }
    if raw.starts_with('.') {
        return Err(Refusal::Hidden);
    }
    if raw.len() > MAX_SEGMENT_BYTES {
        return Err(Refusal::TooLong);
    }
    if raw.contains('\0') {
        return Err(Refusal::NullByte);
    }
    if raw.chars().any(char::is_control) {
        return Err(Refusal::Control);
    }
    if has_encoded_separator(raw) {
        return Err(Refusal::EncodedSeparator);
    }
    if raw.contains('/') || raw.contains('\\') {
        return Err(Refusal::Traversal);
    }
    Ok(raw)
}

pub fn check_relative(raw: &str) -> Result<Vec<&str>, Refusal> {
    if raw.trim().is_empty() {
        return Err(Refusal::Empty);
    }
    if raw.contains('\0') {
        return Err(Refusal::NullByte);
    }
    if has_encoded_separator(raw) {
        return Err(Refusal::EncodedSeparator);
    }
    if raw.starts_with('/') || raw.starts_with('\\') {
        return Err(Refusal::Absolute);
    }
    if raw.len() > 2 && raw.as_bytes()[1] == b':' {
        return Err(Refusal::Absolute);
    }
    let mut parts = Vec::new();
    for part in raw.split(['/', '\\']) {
        if part.is_empty() {
            continue;
        }
        if part == "." {
            continue;
        }
        if part == ".." {
            return Err(Refusal::Traversal);
        }
        check_segment(part)?;
        parts.push(part);
    }
    if parts.is_empty() {
        return Err(Refusal::Empty);
    }
    Ok(parts)
}

fn has_encoded_separator(raw: &str) -> bool {
    let lowered = raw.to_ascii_lowercase();
    ["%2f", "%5c", "%2e%2e", "%00", "%252f"]
        .iter()
        .any(|needle| lowered.contains(needle))
}

pub fn resolve(root: &Path, relative: &str) -> Result<PathBuf, Refusal> {
    let parts = check_relative(relative)?;
    let mut path = root.to_path_buf();
    for part in &parts {
        path.push(part);
    }
    confirm_within(root, &path)?;
    Ok(path)
}

pub fn confirm_within(root: &Path, candidate: &Path) -> Result<(), Refusal> {
    if candidate
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(Refusal::Traversal);
    }
    if !candidate.starts_with(root) {
        return Err(Refusal::Escapes);
    }

    no_link_on_the_way(root, candidate)?;
    resolves_inside(root, candidate)
}

fn no_link_on_the_way(root: &Path, candidate: &Path) -> Result<(), Refusal> {
    let mut walked = root.to_path_buf();
    let tail = candidate
        .strip_prefix(root)
        .map_err(|_| Refusal::Escapes)?
        .to_path_buf();
    for part in tail.components() {
        let Component::Normal(name) = part else {
            return Err(Refusal::Traversal);
        };
        walked.push(name);
        match std::fs::symlink_metadata(&walked) {
            Ok(meta) if meta.file_type().is_symlink() => return Err(Refusal::Symlink),
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(Refusal::Unexaminable),
        }
    }
    Ok(())
}

fn resolves_inside(root: &Path, candidate: &Path) -> Result<(), Refusal> {
    let anchor = match std::fs::canonicalize(root) {
        Ok(anchor) => anchor,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(Refusal::Unexaminable),
    };
    let mut deepest = candidate.to_path_buf();
    let real = loop {
        match std::fs::canonicalize(&deepest) {
            Ok(real) => break real,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => match deepest.parent() {
                Some(parent) if parent.starts_with(root) => {
                    deepest = parent.to_path_buf();
                }
                _ => return Err(Refusal::Unexaminable),
            },
            Err(_) => return Err(Refusal::Unexaminable),
        }
    };
    if real.starts_with(&anchor) {
        Ok(())
    } else {
        Err(Refusal::Escapes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = crate::storage::scratch::root().join(format!(
            "resolute-confine-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_path_the_check_cannot_examine_is_refused_rather_than_let_through() {
        use std::os::unix::fs::PermissionsExt;
        let root = scratch("unexaminable");
        std::fs::create_dir_all(root.join("open")).unwrap();
        std::fs::create_dir_all(root.join("sealed")).unwrap();
        let missing_root = root.join("not-made-yet");
        assert_eq!(no_link_on_the_way(&root, &root.join("open/new.md")), Ok(()), "the control failed");
        assert_eq!(resolves_inside(&root, &root.join("open/new.md")), Ok(()), "the control failed");
        assert_eq!(resolves_inside(&missing_root, &missing_root.join("new.md")), Ok(()), "the control failed: an absent store");

        let inner = root.join("sealed").join("store");
        std::fs::create_dir_all(&inner).unwrap();
        let sealed = root.join("sealed");
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o000)).unwrap();
        let examinable_anyway = std::fs::symlink_metadata(sealed.join("store")).is_ok();
        let through_a_sealed_component = no_link_on_the_way(&root, &sealed.join("x.md"));
        let resolved_under_a_sealed_component = resolves_inside(&root, &sealed.join("x.md"));
        let under_a_root_it_cannot_resolve = resolves_inside(&inner, &inner.join("x.md"));
        let whole = confirm_within(&root, &sealed.join("x.md"));
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o700)).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        if examinable_anyway {
            crate::enforcement::stood_down(
                "a store path this account may not examine",
                Some("this account looked inside a mode-000 directory, so it bypasses file permissions"),
                "a run as an ordinary account",
            );
            return;
        }
        assert_eq!(through_a_sealed_component, Err(Refusal::Unexaminable), "a component that could not be looked at was taken for one that is not a link");
        assert_eq!(resolved_under_a_sealed_component, Err(Refusal::Unexaminable), "a path that could not be resolved was walked up and let through");
        assert_eq!(under_a_root_it_cannot_resolve, Err(Refusal::Unexaminable), "a store root that could not be resolved let everything through");
        assert_eq!(whole, Err(Refusal::Unexaminable), "confirm_within let an unexaminable path through");
    }

    #[test]
    fn a_plain_name_lands_inside_the_root() {
        let root = scratch("plain");
        let path = resolve(&root, "Weekly standup.md").unwrap();
        assert_eq!(path, root.join("Weekly standup.md"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_name_in_a_subdirectory_lands_inside_the_root() {
        let root = scratch("nested");
        let path = resolve(&root, "Work/Notes/standup.md").unwrap();
        assert_eq!(path, root.join("Work").join("Notes").join("standup.md"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn traversal_is_refused_in_every_position() {
        let root = scratch("traversal");
        for raw in [
            "../escape.md",
            "a/../../escape.md",
            "a/b/../../../escape.md",
            "..",
            "./../escape.md",
        ] {
            assert_eq!(
                resolve(&root, raw).unwrap_err(),
                Refusal::Traversal,
                "{raw} was not refused as traversal"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_absolute_path_is_refused() {
        let root = scratch("absolute");
        for raw in ["/etc/passwd", "//etc/passwd", "\\etc\\passwd"] {
            assert_eq!(
                resolve(&root, raw).unwrap_err(),
                Refusal::Absolute,
                "{raw} was not refused as absolute"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_percent_encoded_separator_is_refused_rather_than_decoded() {
        let root = scratch("encoded");
        for raw in [
            "..%2fescape.md",
            "a%2F..%2Fescape.md",
            "%2e%2e/escape.md",
            "a%252f..%252fb",
        ] {
            assert_eq!(
                resolve(&root, raw).unwrap_err(),
                Refusal::EncodedSeparator,
                "{raw} was not refused"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_null_byte_is_refused() {
        let root = scratch("null");
        assert_eq!(resolve(&root, "note\0.md").unwrap_err(), Refusal::NullByte);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_leading_dot_is_refused_so_no_hidden_entry_is_created() {
        let root = scratch("hidden");
        assert_eq!(resolve(&root, ".ssh/config").unwrap_err(), Refusal::Hidden);
        assert_eq!(check_segment(".hidden").unwrap_err(), Refusal::Hidden);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_symlink_in_the_path_is_refused_even_when_it_points_inside() {
        let root = scratch("symlink");
        std::fs::create_dir_all(root.join("real")).unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("link")).unwrap();
        assert_eq!(
            resolve(&root, "link/note.md").unwrap_err(),
            Refusal::Symlink
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_symlink_pointing_out_of_the_root_is_refused() {
        let root = scratch("symlink-out");
        std::os::unix::fs::symlink("/etc", root.join("out")).unwrap();
        assert_eq!(resolve(&root, "out/passwd").unwrap_err(), Refusal::Symlink);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_empty_name_is_refused() {
        let root = scratch("empty");
        for raw in ["", "   ", "/", "./"] {
            assert!(resolve(&root, raw).is_err(), "{raw} was accepted");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_overlong_segment_is_refused() {
        let root = scratch("long");
        let long = "a".repeat(MAX_SEGMENT_BYTES + 1);
        assert_eq!(resolve(&root, &long).unwrap_err(), Refusal::TooLong);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn sanitizing_turns_a_hostile_title_into_one_safe_segment() {
        assert_eq!(sanitize_segment("../../etc/passwd"), "etc-passwd");
        assert_eq!(sanitize_segment(".hidden"), "hidden");
        assert_eq!(sanitize_segment("a/b"), "a-b");
        assert_eq!(sanitize_segment("  spaced  "), "spaced");
        assert_eq!(sanitize_segment("a:b*c?d\"e<f>g|h"), "a-b-c-d-e-f-g-h");
    }

    #[test]
    fn a_sanitized_title_always_passes_the_check_or_is_empty() {
        for hostile in [
            "../../etc/passwd",
            ".ssh",
            "..",
            "a/b/c",
            "..%2fescape",
            "\u{7}bell",
        ] {
            let cleaned = sanitize_segment(hostile);
            if cleaned.is_empty() {
                continue;
            }
            assert!(
                check_segment(&cleaned).is_ok(),
                "sanitizing `{hostile}` produced `{cleaned}`, which the check still refuses"
            );
        }
    }

    #[test]
    fn confirm_within_refuses_a_sibling_directory_sharing_a_prefix() {
        let base = scratch("prefix");
        let root = base.join("store");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(base.join("store-other")).unwrap();
        assert!(confirm_within(&root, &base.join("store-other").join("x")).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }
}
