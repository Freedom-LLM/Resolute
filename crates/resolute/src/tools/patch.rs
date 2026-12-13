use serde_json::{Map, Value, json};
use std::path::Path;

struct Hunk {
    old_start: usize,
    old_len: usize,
    expected: Vec<String>,
    replacement: Vec<String>,
    kept_from: Vec<Option<usize>>,
    old_ends_unterminated: bool,
    new_ends_unterminated: bool,
}

struct Patched {
    full: std::path::PathBuf,
    original: String,
    updated: String,
    applied: u32,
    rejected: Vec<String>,
    moved: Vec<String>,
}

pub(crate) fn a_patchs_text_before_and_after(args: &Map<String, Value>, cwd: &Path) -> Option<(String, String)> {
    patched(args, cwd).ok().map(|patched| (patched.original, patched.updated))
}

pub fn run(args: &Map<String, Value>, cwd: &Path) -> Result<Map<String, Value>, String> {
    let Patched { full, original, updated, applied, rejected, moved } = patched(args, cwd)?;
    let before_hash = crate::events::log::sha256_hex(original.as_bytes());

    if applied > 0 {
        super::beneath::write(cwd, &full, updated.as_bytes())
            .map_err(|e| format!("Patch: cannot write {}: {e}", full.display()))?;
    }

    let after_hash = crate::events::log::sha256_hex(updated.as_bytes());

    let mut out = Map::new();
    out.insert("hunks_applied".into(), json!(applied));
    out.insert("hunks_rejected".into(), json!(rejected.len()));
    out.insert("before_hash".into(), json!(before_hash));
    out.insert("after_hash".into(), json!(after_hash));
    let (verdict, detail) = syntax_check(&full, &updated);
    out.insert("syntax_check".into(), json!(verdict));
    out.insert("syntax_detail".into(), json!(detail));
    if !rejected.is_empty() {
        out.insert("rejected_hunks".into(), json!(rejected));
    }
    if !moved.is_empty() {
        out.insert("hunks_moved".into(), json!(moved));
    }
    Ok(out)
}

fn patched(args: &Map<String, Value>, cwd: &Path) -> Result<Patched, String> {
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or("Patch: `path` is required.")?;
    let patch = args
        .get("patch")
        .and_then(Value::as_str)
        .ok_or("Patch: `patch` is required.")?;

    let full = if Path::new(path).is_absolute() {
        Path::new(path).to_path_buf()
    } else {
        cwd.join(path)
    };

    super::exec::extract::refuse_overwrite(&full)?;
    let headers = file_headers(patch);
    if let Some((_, created)) = headers.iter().find(|(old, _)| old == NO_FILE) {
        return Err(format!(
            "Patch: this patch creates `{created}`, and Patch changes the lines of a file that \
             exists. Nothing was written. Create it with Write."
        ));
    }
    if let Some((deleted, _)) = headers.iter().find(|(_, new)| new == NO_FILE) {
        return Err(format!(
            "Patch: this patch deletes `{deleted}`, and Patch does not delete files. Nothing was \
             written. Delete it with Bash (`rm`), which your permission rules decide."
        ));
    }
    let mut named: Vec<String> = headers.into_iter().map(|(_, new)| new).collect();
    named.dedup();
    if let [only] = named.as_slice()
        && !names_the_same_file(only, path, &full, cwd)
    {
        return Err(format!(
            "Patch: this patch's header names `{only}`, and `path` is `{path}`. Nothing was \
             written. Send it with the path its header names, or correct the header."
        ));
    }

    let original =
        super::exec::path_for_open(cwd, path).and_then(|checked| super::exec::checked_text_within(&checked, 64 * 1024 * 1024)).map_err(|e| format!("Patch: {}: {} Name a regular text file within the size limit.", full.display(), crate::security::outbound::said_whole(&e)))?;

    if named.len() > 1 {
        return Err(format!(
            "Patch: this patch is for {} files ({}), and Patch applies one file's hunks to the one \
             `path` it is given. Nothing was written. Send each file's part with its own path.",
            named.len(),
            named.join(", ")
        ));
    }
    let hunks = parse(patch)?;
    if hunks.is_empty() {
        return Err("Patch: no `@@` hunks found. Expected unified diff format.".into());
    }

    let crlf = original.matches("\r\n").count();
    let usual = if crlf * 2 > original.matches('\n').count() { "\r\n" } else { "\n" };
    let (mut lines, mut endings) = lines_and_endings(&original);
    let mut applied = 0u32;
    let mut rejected: Vec<String> = Vec::new();
    let mut moved: Vec<String> = Vec::new();
    let mut ends_with_newline = original.ends_with('\n');

    let (mut compared, mut moved_lines) = (0usize, 0usize);
    for hunk in hunks.iter().rev() {
        let placed = locate(&lines, hunk, &mut compared);
        moved_lines = moved_lines.saturating_add(lines.len());
        if compared > MOST_LINES_COMPARED || moved_lines > MOST_LINES_MOVED {
            return Err(format!(
                "Patch: placing these {} hunks in a file of {} lines would take more than {MOST_LINES_COMPARED} line \
                 comparisons or {MOST_LINES_MOVED} line moves, so nothing was written. Give each hunk the line number \
                 it applies at, or send fewer hunks per call.",
                hunks.len(),
                lines.len()
            ));
        }
        match placed {
            Some(at) => {
                let hinted = hunk.old_start.saturating_sub(1);
                if at != hinted && !hunk.expected.is_empty() {
                    moved.push(format!(
                        "@@ at line {} applied at line {}, {} line(s) from where it said",
                        hunk.old_start,
                        at + 1,
                        at.abs_diff(hinted)
                    ));
                }
                let kept: Vec<&'static str> = hunk
                    .kept_from
                    .iter()
                    .map(|from| match from {
                        Some(index) => endings[at + index],
                        None => usual,
                    })
                    .collect();
                let reaches_the_end = at + hunk.expected.len() == lines.len();
                lines.splice(at..at + hunk.expected.len(), hunk.replacement.clone());
                if reaches_the_end && (hunk.old_ends_unterminated || hunk.new_ends_unterminated) {
                    ends_with_newline = !hunk.new_ends_unterminated;
                }
                endings.splice(at..at + hunk.expected.len(), kept);
                applied += 1;
            }
            None => rejected.push(format!(
                "@@ at line {}, whose first line is `{}`",
                hunk.old_start,
                hunk.expected.first().map(String::as_str).unwrap_or_default()
            )),
        }
    }

    let last = lines.len().saturating_sub(1);
    let mut updated = String::with_capacity(original.len());
    for (index, (line, ending)) in lines.iter().zip(&endings).enumerate() {
        updated.push_str(line);
        updated.push_str(match (index == last, ends_with_newline, *ending) {
            (true, false, _) => "",
            (_, _, "") => usual,
            (_, _, kept) => kept,
        });
    }

    Ok(Patched { full, original, updated, applied, rejected, moved })
}

const NO_FILE: &str = "/dev/null";

fn lines_and_endings(text: &str) -> (Vec<String>, Vec<&'static str>) {
    text.split_inclusive('\n')
        .map(|piece| match piece.strip_suffix("\r\n") {
            Some(line) => (line.to_string(), "\r\n"),
            None => match piece.strip_suffix('\n') {
                Some(line) => (line.to_string(), "\n"),
                None => (piece.to_string(), ""),
            },
        })
        .unzip()
}

fn header_name(written: &str, side: &str) -> String {
    let name = written.split('\t').next().unwrap_or(written).trim();
    name.strip_prefix(side).unwrap_or(name).to_string()
}

fn hunk_lengths(header: &str) -> (usize, usize) {
    let length = |sign: char| {
        header
            .split_whitespace()
            .find_map(|token| token.strip_prefix(sign))
            .map(|range| range.split_once(',').map_or(Ok(1), |(_, count)| count.parse::<usize>()))
            .and_then(Result::ok)
            .unwrap_or(0)
    };
    (length('-'), length('+'))
}

fn file_headers(patch: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = patch.lines().collect();
    let mut headers = Vec::new();
    let (mut old_left, mut new_left) = (0usize, 0usize);
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at];
        if old_left > 0 || new_left > 0 {
            match line.chars().next() {
                Some('-') => old_left = old_left.saturating_sub(1),
                Some('+') => new_left = new_left.saturating_sub(1),
                Some('\\') => {}
                _ => {
                    old_left = old_left.saturating_sub(1);
                    new_left = new_left.saturating_sub(1);
                }
            }
        } else if line.starts_with("@@") {
            (old_left, new_left) = hunk_lengths(line);
        } else if let (Some(old), Some(new)) = (
            line.strip_prefix("--- "),
            lines.get(at + 1).and_then(|next| next.strip_prefix("+++ ")),
        ) {
            headers.push((header_name(old, "a/"), header_name(new, "b/")));
            at += 1;
        }
        at += 1;
    }
    headers
}

fn names_the_same_file(named: &str, path: &str, full: &Path, cwd: &Path) -> bool {
    let named = Path::new(named);
    cwd.join(named) == full || (named.is_absolute() && named == full) || (!named.is_absolute() && full.ends_with(named) && Path::new(path).ends_with(named))
}

fn parse(patch: &str) -> Result<Vec<Hunk>, String> {
    let mut hunks: Vec<Hunk> = Vec::new();
    let mut current: Option<Hunk> = None;
    let mut previous: Option<&str> = None;

    for line in patch.lines() {
        if line.starts_with("@@") {
            if let Some(hunk) = current.take() {
                hunks.push(hunk);
            }
            current = Some(Hunk {
                old_start: old_start(line)?,
                old_len: hunk_lengths(line).0,
                expected: Vec::new(),
                replacement: Vec::new(),
                kept_from: Vec::new(),
                old_ends_unterminated: false,
                new_ends_unterminated: false,
            });
            previous = None;
            continue;
        }
        let Some(hunk) = current.as_mut() else {
            continue;
        };
        let kind = line.split_at_checked(1).map(|(kind, _)| kind);
        match line.split_at_checked(1) {
            Some((" ", rest)) => {
                hunk.kept_from.push(Some(hunk.expected.len()));
                hunk.expected.push(rest.to_string());
                hunk.replacement.push(rest.to_string());
            }
            Some(("-", rest)) => hunk.expected.push(rest.to_string()),
            Some(("+", rest)) => {
                hunk.kept_from.push(None);
                hunk.replacement.push(rest.to_string());
            }
            Some(("\\", _)) => {
                match previous {
                    Some("-") => hunk.old_ends_unterminated = true,
                    Some("+") => hunk.new_ends_unterminated = true,
                    Some(" ") => {
                        hunk.old_ends_unterminated = true;
                        hunk.new_ends_unterminated = true;
                    }
                    _ => {}
                }
                continue;
            }
            _ => {
                hunk.kept_from.push(Some(hunk.expected.len()));
                hunk.expected.push(String::new());
                hunk.replacement.push(String::new());
            }
        }
        previous = Some(match kind {
            Some("-") => "-",
            Some("+") => "+",
            _ => " ",
        });
    }
    if let Some(hunk) = current.take() {
        hunks.push(hunk);
    }
    Ok(hunks)
}

fn old_start(header: &str) -> Result<usize, String> {
    header
        .split_whitespace()
        .find_map(|token| token.strip_prefix('-'))
        .and_then(|range| range.split(',').next())
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|position| *position <= isize::MAX as usize)
        .ok_or_else(|| format!("Patch: `{header}` has an invalid hunk position or is not a hunk header this can read."))
}

const MOST_LINES_COMPARED: usize = 64 * 1024 * 1024;
const MOST_LINES_MOVED: usize = 256 * 1024 * 1024;

fn locate(lines: &[String], hunk: &Hunk, work: &mut usize) -> Option<usize> {
    if hunk.expected.is_empty() {
        let at = match hunk.old_len {
            0 => hunk.old_start,
            _ => hunk.old_start.saturating_sub(1),
        };
        return (at <= lines.len()).then_some(at);
    }
    let hinted = hunk.old_start.saturating_sub(1);
    if matches_at(lines, hunk, hinted, work) {
        return Some(hinted);
    }
    let max = lines.len();
    for offset in 1..=max {
        if *work > MOST_LINES_COMPARED {
            return None;
        }
        if hinted >= offset && matches_at(lines, hunk, hinted - offset, work) {
            return Some(hinted - offset);
        }
        if let Some(at)=hinted.checked_add(offset)
            && matches_at(lines,hunk,at,work) {
            return Some(at);
        }
    }
    None
}

fn matches_at(lines: &[String], hunk: &Hunk, at: usize, work: &mut usize) -> bool {
    let Some(here) = at.checked_add(hunk.expected.len()).and_then(|end| lines.get(at..end)) else {
        return false;
    };
    let alike = here.iter().zip(&hunk.expected).take_while(|(have, want)| have == want).count();
    *work = work.saturating_add(alike + 1);
    alike == hunk.expected.len()
}

fn syntax_check(path: &Path, content: &str) -> (&'static str, String) {
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let parsed = |result: Result<(), String>, what: &str| match result {
        Ok(()) => ("pass", format!("parses as {what}")),
        Err(why) => ("fail", format!("does not parse as {what}: {why}")),
    };
    match extension {
        "json" => parsed(
            serde_json::from_str::<serde_json::Value>(content)
                .map(|_| ())
                .map_err(|e| e.to_string()),
            "JSON",
        ),
        "toml" => parsed(
            content
                .parse::<toml_edit::DocumentMut>()
                .map(|_| ())
                .map_err(|e| e.to_string().lines().next().unwrap_or_default().to_string()),
            "TOML",
        ),
        "yaml" | "yml" => match crate::tools::convert::load_yaml(content) {
            Ok(_) => parsed(Ok(()), "YAML"),
            Err(crate::tools::convert::YamlRead::Invalid(why)) => parsed(Err(why), "YAML"),
            Err(crate::tools::convert::YamlRead::Refused(why)) => ("skipped", format!("not checked: {why}")),
        },
        "py" => balanced(content, Dialect::Python),
        "rs" => balanced(content, Dialect::Rust),
        "js" | "ts" | "jsx" | "tsx" | "c" | "h" | "cpp" | "go" | "java" => {
            balanced(content, Dialect::CLike)
        }
        _ => (
            "skipped",
            format!("no syntax checker for .{extension} files"),
        ),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dialect {
    Python,
    Rust,
    CLike,
}

fn balanced(content: &str, dialect: Dialect) -> (&'static str, String) {
    let mut stack: Vec<char> = Vec::new();
    let mut in_string: Option<char> = None;
    let mut escaped = false;
    let mut in_comment = false;
    let mut chars = content.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_comment {
            if ch == '\n' {
                in_comment = false;
            }
            continue;
        }
        if let Some(quote) = in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == quote {
                in_string = None;
            }
            continue;
        }
        match ch {
            '#' if dialect == Dialect::Python => in_comment = true,
            '/' if dialect != Dialect::Python && chars.peek() == Some(&'/') => in_comment = true,
            '"' => in_string = Some(ch),
            '\'' if dialect != Dialect::Rust => in_string = Some(ch),
            '(' | '[' | '{' => stack.push(ch),
            ')' if stack.pop() != Some('(') => return ("fail", UNBALANCED.into()),
            ']' if stack.pop() != Some('[') => return ("fail", UNBALANCED.into()),
            '}' if stack.pop() != Some('{') => return ("fail", UNBALANCED.into()),
            _ => {}
        }
    }
    match stack.is_empty() && in_string.is_none() {
        true => ("pass", "brackets and quotes balance; the file was not parsed".into()),
        false => ("fail", UNBALANCED.into()),
    }
}

const UNBALANCED: &str = "brackets or quotes do not balance after the patch";

#[cfg(test)]
mod tests {
    #[test]
    fn a_patched_yaml_file_nested_past_the_limit_is_not_built_to_be_checked() {
        let dir=crate::storage::scratch::root().join(format!("patch-nested-{}",crate::session::live::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("deep.yml"),format!("- 1\n{}x\n","- ".repeat(1_000_000))).unwrap();
        std::fs::write(dir.join("kept.yml"),format!("- 1\n{}x\n","- ".repeat(crate::tools::convert::MAX_YAML_DEPTH))).unwrap();
        let patched=|name:&'static str|{
            let root=dir.clone();
            let (sender,receiver)=std::sync::mpsc::channel();
            std::thread::spawn(move||{let started=crate::enforcement::processor_time();let done=run(json!({"path":name,"patch":"@@ -1,1 +1,1 @@\n-- 1\n+- 2\n"}).as_object().unwrap(),&root).map(|done|serde_json::Value::Object(done).to_string());let _=sender.send((done,crate::enforcement::processor_time().saturating_sub(started)));});
            receiver.recv_timeout(std::time::Duration::from_secs(120)).unwrap_or_else(|_|panic!("patching {name} was still running after two minutes"))
        };
        let (kept,_)=patched("kept.yml");
        let (deep,took)=patched("deep.yml");
        let starts=std::fs::read_to_string(dir.join("deep.yml")).unwrap().starts_with("- 2\n");
        std::fs::remove_dir_all(&dir).unwrap();
        eprintln!("patched a yaml file nested 1000000 deep in {took:?}: {deep:?}");
        let kept=kept.expect("the control failed: the file at the limit was not patched");
        assert!(kept.contains("parses as YAML"),"the control failed: the file at the limit was not checked: {kept}");
        let deep=deep.expect("the patch itself was refused");
        assert!(deep.contains("not checked")&&deep.contains("nests deeper than"),"{deep}");
        assert!(starts,"the patch was not applied");
        assert!(took<std::time::Duration::from_secs(5),"patching took {took:?} of processor time");
    }

    #[test]
    fn placing_hunks_in_a_large_file_is_bounded_and_refused_with_its_size() {
        let dir=crate::storage::scratch::root().join(format!("patch-work-{}",crate::session::live::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("same.txt"),"x\n".repeat(1_000_000)).unwrap();
        std::fs::write(dir.join("small.txt"),"a\nb\nc\n").unwrap();
        let control=run(json!({"path":"small.txt","patch":"@@ -3,1 +3,1 @@\n-b\n+B\n"}).as_object().unwrap(),&dir);
        assert!(control.is_ok()&&std::fs::read_to_string(dir.join("small.txt")).unwrap()=="a\nB\nc\n","the control failed: a hunk away from its line number was not placed: {control:?}");
        let mut failed=Vec::new();
        for (shape,patch) in [
            ("one hunk of 10000 equal lines and a last line that never matches",format!("@@ -1,10001 +1,10002 @@\n{} y\n+z\n"," x\n".repeat(10_000))),
            ("5000 hunks that each insert a line","@@ -1,0 +1,1 @@\n+z\n".repeat(5_000)),
        ] {
            let root=dir.clone();
            let (sender,receiver)=std::sync::mpsc::channel();
            std::thread::spawn(move||{let started=std::time::Instant::now();let prepared=a_patchs_text_before_and_after(json!({"path":"same.txt","patch":patch}).as_object().unwrap(),&root).is_some();let answer=run(json!({"path":"same.txt","patch":patch}).as_object().unwrap(),&root);let _=sender.send((prepared,answer,started.elapsed()));});
            match receiver.recv_timeout(std::time::Duration::from_secs(30)) {
                Err(_)=>failed.push(format!("{shape}: still being placed after 30s")),
                Ok((prepared,answer,took))=>{
                    eprintln!("{shape}: prepared {prepared}, {took:?}: {answer:?}");
                    if prepared {failed.push(format!("{shape}: built while the call was prepared"));}
                    if !answer.as_ref().is_err_and(|why|why.contains("line comparisons")&&why.contains("fewer hunks")) {failed.push(format!("{shape}: not refused with its size: {answer:?}"));}
                    if took>=std::time::Duration::from_secs(10) {failed.push(format!("{shape}: took {took:?}"));}
                }
            }
        }
        let unchanged=std::fs::read_to_string(dir.join("same.txt")).unwrap()=="x\n".repeat(1_000_000);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(unchanged,"the large file was written");
        assert!(failed.is_empty(),"{failed:#?}");
    }

    #[test]
    fn impossible_hunk_positions_are_refused_without_writing() {
        let dir=crate::storage::scratch::root().join(format!("patch-range-{}",crate::session::live::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path=dir.join("sample.txt");
        for count in [1,2] {
            std::fs::write(&path,"old\n").unwrap();
            let patch=format!("@@ -{},{count} +1,1 @@\n-old\n+new\n",usize::MAX);
            let args=json!({"path":"sample.txt","patch":patch});
            let error=run(args.as_object().unwrap(),&dir).unwrap_err();
            assert!(error.contains("position"),"{error}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(),"old\n");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }


    use super::*;

    struct Dir(std::path::PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let root = crate::storage::scratch::root().join(format!(
                "resolute-patch-{}-{}-{:?}",
                name,
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            Dir(root)
        }
        fn write(&self, name: &str, body: &str) {
            std::fs::write(self.0.join(name), body).unwrap();
        }
        fn read(&self, name: &str) -> String {
            std::fs::read_to_string(self.0.join(name)).unwrap()
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn a_single_hunk_applies_and_reports_both_hashes() {
        let dir = Dir::new("single");
        dir.write("a.txt", "one\ntwo\nthree\n");
        let out = run(
            &args(json!({
                "path": "a.txt",
                "patch": "@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n"
            })),
            dir.path(),
        )
        .unwrap();
        assert_eq!(out["hunks_applied"], 1);
        assert_eq!(out["hunks_rejected"], 0);
        assert_eq!(dir.read("a.txt"), "one\nTWO\nthree\n");
        assert_ne!(out["before_hash"], out["after_hash"]);
    }

    #[test]
    fn multiple_hunks_all_apply_without_shifting_each_other() {
        let dir = Dir::new("multi");
        dir.write("a.txt", "1\n2\n3\n4\n5\n6\n7\n8\n");
        let patch = "@@ -2,1 +2,1 @@\n-2\n+TWO\n@@ -7,1 +7,1 @@\n-7\n+SEVEN\n";
        let out = run(&args(json!({"path": "a.txt", "patch": patch})), dir.path()).unwrap();
        assert_eq!(out["hunks_applied"], 2);
        assert_eq!(dir.read("a.txt"), "1\nTWO\n3\n4\n5\n6\nSEVEN\n8\n");
    }

    #[test]
    fn a_hunk_that_drifted_still_applies() {
        let dir = Dir::new("drift");
        dir.write("a.txt", "new\nnew\none\ntwo\nthree\n");
        let out = run(
            &args(json!({
                "path": "a.txt",
                "patch": "@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n"
            })),
            dir.path(),
        )
        .unwrap();
        assert_eq!(out["hunks_applied"], 1);
        assert_eq!(dir.read("a.txt"), "new\nnew\none\nTWO\nthree\n");
    }

    #[test]
    fn a_hunk_that_does_not_match_is_rejected_and_named() {
        let dir = Dir::new("reject");
        dir.write("a.txt", "one\ntwo\n");
        let out = run(
            &args(json!({
                "path": "a.txt",
                "patch": "@@ -1,2 +1,2 @@\n-nothing like this\n+replacement\n"
            })),
            dir.path(),
        )
        .unwrap();
        assert_eq!(out["hunks_applied"], 0);
        assert_eq!(out["hunks_rejected"], 1);
        assert!(
            out["rejected_hunks"][0]
                .as_str()
                .unwrap()
                .contains("line 1")
        );
        assert_eq!(
            dir.read("a.txt"),
            "one\ntwo\n",
            "a rejected patch changed the file"
        );
    }

    #[test]
    fn one_bad_hunk_does_not_stop_a_good_one() {
        let dir = Dir::new("partial");
        dir.write("a.txt", "one\ntwo\nthree\n");
        let patch = "@@ -1,1 +1,1 @@\n-one\n+ONE\n@@ -9,1 +9,1 @@\n-absent\n+never\n";
        let out = run(&args(json!({"path": "a.txt", "patch": patch})), dir.path()).unwrap();
        assert_eq!(out["hunks_applied"], 1);
        assert_eq!(out["hunks_rejected"], 1);
        assert_eq!(dir.read("a.txt"), "ONE\ntwo\nthree\n");
    }

    #[test]
    fn a_file_with_windows_line_endings_keeps_them() {
        let dir = Dir::new("crlf");
        dir.write("a.txt", "one\r\ntwo\r\nthree\r\n");
        run(&args(json!({"path": "a.txt", "patch": "@@ -2,1 +2,1 @@\n-two\n+TWO\n"})), dir.path()).unwrap();
        assert_eq!(dir.read("a.txt"), "one\r\nTWO\r\nthree\r\n", "one hunk rewrote every line ending");
    }

    #[test]
    fn a_patch_for_several_files_is_refused_and_writes_nothing() {
        let dir = Dir::new("several");
        dir.write("a.txt", "one\n");
        let patch = "--- a/a.txt\n+++ b/a.txt\n@@ -1,1 +1,1 @@\n-one\n+ONE\n--- a/b.txt\n+++ b/b.txt\n@@ -1,1 +1,1 @@\n-one\n+ONE\n";
        let said = run(&args(json!({"path": "a.txt", "patch": patch})), dir.path()).unwrap_err();
        assert!(said.contains("2 files") && said.contains("b.txt"), "{said}");
        assert_eq!(dir.read("a.txt"), "one\n");
        let single = "--- a/a.txt\n+++ b/a.txt\n@@ -1,1 +1,1 @@\n-one\n+ONE\n";
        run(&args(json!({"path": "a.txt", "patch": single})), dir.path()).expect("the control: one file's patch with headers applies");
        assert_eq!(dir.read("a.txt"), "ONE\n");
    }

    #[test]
    fn a_hunk_applied_away_from_where_it_said_is_reported() {
        let dir = Dir::new("moved");
        dir.write("a.txt", "x\nx\nx\none\ntwo\n");
        let out = run(&args(json!({"path": "a.txt", "patch": "@@ -1,2 +1,2 @@\n one\n-two\n+TWO\n"})), dir.path()).unwrap();
        assert!(out["hunks_moved"][0].as_str().is_some_and(|said| said.contains("3 line(s)")), "{out:?}");
    }

    #[test]
    fn the_trailing_newline_convention_survives() {
        let dir = Dir::new("newline");
        dir.write("a.txt", "one\ntwo");
        run(
            &args(json!({"path": "a.txt", "patch": "@@ -1,1 +1,1 @@\n-one\n+ONE\n"})),
            dir.path(),
        )
        .unwrap();
        assert_eq!(dir.read("a.txt"), "ONE\ntwo", "a newline was invented");
    }

    #[test]
    fn a_patch_that_unbalances_brackets_is_reported() {
        let dir = Dir::new("syntax");
        dir.write("a.rs", "fn main() {\n    let x = 1;\n}\n");
        let out = run(
            &args(json!({
                "path": "a.rs",
                "patch": "@@ -3,1 +3,1 @@\n-}\n+// oops\n"
            })),
            dir.path(),
        )
        .unwrap();
        assert_eq!(out["syntax_check"], "fail");
    }

    #[test]
    fn a_good_patch_passes_the_check() {
        let dir = Dir::new("syntax-ok");
        dir.write("a.rs", "fn main() {\n    let x = 1;\n}\n");
        let out = run(
            &args(json!({
                "path": "a.rs",
                "patch": "@@ -2,1 +2,1 @@\n-    let x = 1;\n+    let x = 2;\n"
            })),
            dir.path(),
        )
        .unwrap();
        assert_eq!(out["syntax_check"], "pass");
    }

    #[test]
    fn an_unknown_file_type_says_it_was_not_checked() {
        let dir = Dir::new("syntax-none");
        dir.write("a.txt", "one\n");
        let out = run(
            &args(json!({"path": "a.txt", "patch": "@@ -1,1 +1,1 @@\n-one\n+ONE\n"})),
            dir.path(),
        )
        .unwrap();
        assert_eq!(out["syntax_check"], "skipped");
        assert!(out["syntax_detail"].as_str().unwrap().contains(".txt"));
    }

    #[test]
    fn a_brace_inside_a_string_does_not_count() {
        let dir = Dir::new("syntax-string");
        dir.write("a.rs", "fn main() {\n    let s = \"{\";\n}\n");
        let out = run(
            &args(json!({
                "path": "a.rs",
                "patch": "@@ -2,1 +2,1 @@\n-    let s = \"{\";\n+    let s = \"{{\";\n"
            })),
            dir.path(),
        )
        .unwrap();
        assert_eq!(out["syntax_check"], "pass");
    }

    #[test]
    fn json_toml_yaml_and_python_are_checked_and_a_broken_one_fails() {
        let dir = Dir::new("syntax-kinds");
        for (file, good, broken) in [
            ("a.json", "{\"a\": 1}\n", "{\"a\": }\n"),
            ("a.toml", "a = 1\n", "a = = 1\n"),
            ("a.yaml", "a: 1\n", "a: [1\n"),
            ("a.py", "x = (1 # )\n)\n", "x = (1\n"),
        ] {
            dir.write(file, "placeholder\n");
            let fine = run(
                &args(json!({"path": file, "patch": format!("@@ -1,1 +1,1 @@\n-placeholder\n+{}", good)})),
                dir.path(),
            )
            .unwrap();
            assert_eq!(fine["syntax_check"], "pass", "{file}: {}", fine["syntax_detail"]);
            dir.write(file, "placeholder\n");
            let bad = run(
                &args(json!({"path": file, "patch": format!("@@ -1,1 +1,1 @@\n-placeholder\n+{}", broken)})),
                dir.path(),
            )
            .unwrap();
            assert_eq!(bad["syntax_check"], "fail", "{file}: {}", bad["syntax_detail"]);
        }
    }

    #[test]
    fn a_rust_lifetime_is_not_taken_for_a_string() {
        let dir = Dir::new("syntax-lifetime");
        dir.write("a.rs", "fn f<'a>(x: &'a str) -> &'a str {\n    x\n}\n");
        let out = run(
            &args(json!({"path": "a.rs", "patch": "@@ -2,1 +2,1 @@\n-    x\n+    &x[..]\n"})),
            dir.path(),
        )
        .unwrap();
        assert_eq!(out["syntax_check"], "pass", "{}", out["syntax_detail"]);
    }

    #[test]
    fn a_file_with_mixed_line_endings_keeps_each_lines_own() {
        let dir = Dir::new("mixed");
        dir.write("a.txt", "one\ntwo\r\nthree\nfour\n");
        run(&args(json!({"path": "a.txt", "patch": "@@ -2,2 +2,2 @@\n two\n-three\n+THREE\n"})), dir.path()).unwrap();
        assert_eq!(dir.read("a.txt"), "one\ntwo\r\nTHREE\nfour\n");
        run(&args(json!({"path": "a.txt", "patch": "@@ -1,2 +1,3 @@\n one\n+inserted\n two\n"})), dir.path()).unwrap();
        assert_eq!(dir.read("a.txt"), "one\ninserted\ntwo\r\nTHREE\nfour\n", "a line inserted above a CRLF line moved its ending");
    }

    #[test]
    fn a_patch_whose_header_names_another_file_writes_nothing() {
        let dir = Dir::new("othername");
        dir.write("b.txt", "one\ntwo\n");
        let said = run(
            &args(json!({"path": "b.txt", "patch": "--- a/a.txt\n+++ b/a.txt\n@@ -1,1 +1,1 @@\n-one\n+ONE\n"})),
            dir.path(),
        )
        .unwrap_err();
        assert!(said.contains("names `a.txt`") && said.contains("Nothing was written"), "{said}");
        assert_eq!(dir.read("b.txt"), "one\ntwo\n");
        run(
            &args(json!({"path": "b.txt", "patch": "--- a/b.txt\n+++ b/b.txt\n@@ -1,1 +1,1 @@\n-one\n+ONE\n"})),
            dir.path(),
        )
        .unwrap();
        assert_eq!(dir.read("b.txt"), "ONE\ntwo\n", "the control: a header that names the path applies");
        let deeper = run(
            &args(json!({"path": "b.txt", "patch": "--- a/sub/b.txt\n+++ b/sub/b.txt\n@@ -1,1 +1,1 @@\n-ONE\n+one\n"})),
            dir.path(),
        );
        assert!(deeper.is_err(), "a header naming sub/b.txt was applied to b.txt: {deeper:?}");
    }

    #[test]
    fn a_patch_that_creates_or_deletes_a_file_says_what_to_use_instead() {
        let dir = Dir::new("devnull");
        dir.write("a.txt", "one\n");
        let deleting = run(&args(json!({"path": "a.txt", "patch": "--- a/a.txt\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-one\n"})), dir.path()).unwrap_err();
        assert!(deleting.contains("does not delete") && deleting.contains("rm"), "{deleting}");
        assert_eq!(dir.read("a.txt"), "one\n");
        let creating = run(&args(json!({"path": "new.txt", "patch": "--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,1 @@\n+one\n"})), dir.path()).unwrap_err();
        assert!(creating.contains("Write"), "{creating}");
    }

    #[test]
    fn lines_inside_a_hunk_are_never_read_as_a_file_header() {
        let dir = Dir::new("dashes");
        dir.write("a.sql", "-- old note\nselect 1;\n");
        let patch = "--- a/a.sql\n+++ b/a.sql\n@@ -1,2 +1,2 @@\n--- old note\n+++ new note\n select 1;\n";
        run(&args(json!({"path": "a.sql", "patch": patch})), dir.path()).unwrap();
        assert_eq!(dir.read("a.sql"), "++ new note\nselect 1;\n");
    }

    #[test]
    fn a_patch_with_no_hunks_is_an_error() {
        let dir = Dir::new("empty");
        dir.write("a.txt", "one\n");
        let err = run(
            &args(json!({"path": "a.txt", "patch": "not a diff at all"})),
            dir.path(),
        )
        .unwrap_err();
        assert!(err.contains("no `@@` hunks"), "{err}");
    }
}

#[cfg(test)]
mod peer_input_bounds {
    use super::*;
    #[test]
    fn a_peer_patch_original_is_bounded_before_hashing_and_parsing() {
        use std::io::Write;
        let root=crate::storage::scratch::root().join(format!("resolute-patch-peer-bound-{}",std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let file=root.join("original.txt");
        std::fs::write(&file,"before\n").unwrap();
        let args=json!({"path":"original.txt","patch":"@@ -1,1 +1,1 @@\n-before\n+after\n"});
        let control=run(args.as_object().unwrap(),&root).unwrap();
        assert_eq!(control.get("hunks_applied"),Some(&json!(1)));
        assert_eq!(std::fs::read_to_string(&file).unwrap(),"after\n");
        let mut input=std::fs::File::create(&file).unwrap();
        let piece=vec![b'x';1024*1024];
        for _ in 0..64 {input.write_all(&piece).unwrap();}
        input.write_all(b"x").unwrap();drop(input);
        let started=std::time::Instant::now();
        let args=json!({"path":"original.txt","patch":"not a diff"});
        let answer=run(args.as_object().unwrap(),&root);
        eprintln!("peer Patch original: bytes={} elapsed={:?} answer={answer:?}",64*1024*1024+1,started.elapsed());
        let unchanged=std::fs::metadata(&file).unwrap().len();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(unchanged,64*1024*1024+1);
        assert!(answer.as_ref().err().is_some_and(|why|why.contains("byte limit")),"the original was fully read and hashed before Patch looked at the invalid diff: {answer:?}");
    }
}

#[cfg(test)]
mod expansion_bounds {
    use serde_json::json;
    use std::time::{Duration, Instant};

    #[test]
    fn a_patched_alias_chain_is_not_expanded_to_check_its_syntax() {
        let dir = crate::storage::scratch::root().join(format!("resolute-patch-alias-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut doc = String::from("name: old\nl0: &l0 [x, x, x, x, x, x, x, x, x]\n");
        for level in 1..=6 {
            let below = format!("*l{}", level - 1);
            doc.push_str(&format!("l{level}: &l{level} [{}]\n", vec![below; 9].join(", ")));
        }
        std::fs::write(dir.join("chain.yaml"), &doc).unwrap();
        let args = json!({"path": "chain.yaml", "patch": "@@ -1,1 +1,1 @@\n-name: old\n+name: new\n"}).as_object().unwrap().clone();
        let cwd = dir.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        let started = Instant::now();
        std::thread::spawn(move || {
            let _ = sender.send(super::run(&args, &cwd));
        });
        let answer = receiver.recv_timeout(Duration::from_secs(20)).expect("the syntax check was still running after 20s");
        let took = started.elapsed();
        let content = std::fs::read_to_string(dir.join("chain.yaml")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let out = answer.unwrap();
        eprintln!("patched alias chain: {} / {} in {took:?}", out["syntax_check"], out["syntax_detail"]);
        assert!(content.starts_with("name: new\n"));
        assert_eq!(out["syntax_check"], "skipped", "{}", out["syntax_detail"]);
        let detail = out["syntax_detail"].as_str().unwrap();
        assert!(detail.contains("aliases") && detail.contains("When an input or reply fails validation"), "{detail}");
        assert!(took < Duration::from_secs(2), "the check took {took:?}");
    }
}

#[cfg(test)]
mod diff_fidelity {
    use serde_json::json;

    fn patched(label: &str, original: &str, patch: &str) -> (String, serde_json::Map<String, serde_json::Value>) {
        let dir = crate::storage::scratch::root().join(format!("resolute-patch-fidelity-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("f.txt"), original).unwrap();
        let out = super::run(json!({"path": "f.txt", "patch": patch}).as_object().unwrap(), &dir).unwrap();
        let content = std::fs::read_to_string(dir.join("f.txt")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        (content, out)
    }

    #[test]
    fn a_zero_context_addition_goes_after_the_line_its_header_names() {
        let (after, out) = patched("after", "one\ntwo\n", "--- a/f.txt\n+++ b/f.txt\n@@ -1,0 +2 @@\n+inserted\n");
        assert_eq!(after, "one\ninserted\ntwo\n");
        assert_eq!(out["hunks_applied"], 1);
        let (top, _) = patched("top", "one\ntwo\n", "--- a/f.txt\n+++ b/f.txt\n@@ -0,0 +1 @@\n+top\n");
        assert_eq!(top, "top\none\ntwo\n");
        let (end, _) = patched("end", "one\ntwo\n", "--- a/f.txt\n+++ b/f.txt\n@@ -2,0 +3 @@\n+three\n");
        assert_eq!(end, "one\ntwo\nthree\n");
    }

    #[test]
    fn a_diff_that_changes_the_final_newline_changes_it() {
        let (added, out) = patched("add", "one", "--- a/f.txt\n+++ b/f.txt\n@@ -1 +1 @@\n-one\n\\ No newline at end of file\n+one\n");
        assert_eq!(added, "one\n");
        assert_ne!(out["before_hash"], out["after_hash"]);
        let (removed, _) = patched("remove", "one\n", "--- a/f.txt\n+++ b/f.txt\n@@ -1 +1 @@\n-one\n+one\n\\ No newline at end of file\n");
        assert_eq!(removed, "one");
        let (kept, _) = patched("keep", "one\ntwo", "@@ -2 +2 @@\n-two\n+three\n");
        assert_eq!(kept, "one\nthree");
        let (both, _) = patched("both", "one\ntwo", "@@ -2 +2 @@\n-two\n\\ No newline at end of file\n+three\n\\ No newline at end of file\n");
        assert_eq!(both, "one\nthree");
    }
}
