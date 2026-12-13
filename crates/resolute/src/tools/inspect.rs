use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

fn resolve(cwd: &Path, raw: &str) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

pub fn tree(args: &Map<String, Value>, cwd: &Path) -> Result<Map<String, Value>, String> {
    let path = args.get("path").and_then(Value::as_str).unwrap_or(".");
    let depth = args
        .get("depth")
        .and_then(Value::as_i64)
        .unwrap_or(3)
        .clamp(1, 10) as usize;
    let include_files = args
        .get("include_files")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let root = resolve(cwd, path);
    if !root.is_dir() {
        return Err(format!("Tree: {} is not a directory.", root.display()));
    }

    let mut out = String::new();
    let mut totals = Totals {
        may_follow: super::paths::walk_may_follow(&root, cwd),
        entered: super::paths::DirectoriesEntered::starting_at(&root),
        ..Totals::default()
    };
    out.push_str(&format!("{}\n", display_root(&root, cwd)));
    walk(
        &root,
        depth,
        1,
        &mut String::new(),
        include_files,
        &mut out,
        &mut totals,
    )?;
    if crate::sandbox::kill::this_thread_is_told_to_stop() {
        return Err("Tree was stopped before it finished.".into());
    }

    let mut result = Map::new();
    result.insert("tree".into(), json!(out));
    result.insert("total_files".into(), json!(totals.files));
    result.insert("total_dirs".into(), json!(totals.dirs));
    result.insert("total_size".into(), json!(totals.size));
    if totals.links_leading_out > 0 {
        result.insert("links_outside_the_project_not_followed".into(), json!(totals.links_leading_out));
    }
    if totals.links_already_walked > 0 {
        result.insert("links_to_directories_already_walked".into(), json!(totals.links_already_walked));
    }
    if totals.out_of_time {
        result.insert("stopped_when_the_turn_ran_out_of_time".into(), json!(true));
    }
    if totals.unopened > 0 {
        result.insert("directories_below_the_depth_not_opened".into(), json!(totals.unopened));
    }
    Ok(result)
}

#[derive(Default)]
struct Totals {
    files: u64,
    dirs: u64,
    size: u64,
    may_follow: Vec<PathBuf>,
    entered: super::paths::DirectoriesEntered,
    links_leading_out: u64,
    links_already_walked: u64,
    out_of_time: bool,
    unopened: u64,
}

fn display_root(root: &Path, cwd: &Path) -> String {
    root.strip_prefix(cwd)
        .ok()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| format!("./{}", p.display()))
        .unwrap_or_else(|| root.display().to_string())
}

pub(crate) const SKIP: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "__pycache__",
    ".venv",
    "venv",
    ".mypy_cache",
    ".pytest_cache",
];

fn checked_listing(dir: &Path, may_follow: &[PathBuf]) -> std::io::Result<(crate::storage::listing::HeldFolder, Vec<std::fs::DirEntry>, Option<std::io::Error>)> {
    let real = dir.canonicalize()?;
    if !may_follow.iter().any(|root| real.starts_with(root)) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "The directory moved outside the approved roots; the operator must restore its destination before retrying"));
    }
    #[cfg(test)]
    crate::storage::listing::a_change_due_after_typing(dir);
    let held = if real == Path::new("/") {
        crate::storage::listing::HeldFolder::opened_at_without_following(&real)?
    } else {
        crate::storage::listing::HeldFolder::opened_down_from(Path::new("/"), &real)?
    };
    let mut entries = Vec::new();
    let mut failed = None;
    for entry in held.entries_listed()? {
        match entry {
            Ok(entry) => entries.push(entry),
            Err(why) => { failed = Some(why); break; }
        }
    }
    Ok((held, entries, failed))
}

#[allow(clippy::too_many_arguments)]
fn walk(
    dir: &Path,
    max_depth: usize,
    depth: usize,
    prefix: &mut String,
    include_files: bool,
    out: &mut String,
    totals: &mut Totals,
) -> Result<(), String> {
    #[cfg(test)]
    while_a_directory_is_listed(dir);
    let (_held, mut entries, failed) = match checked_listing(dir, &totals.may_follow) {
        Ok(listed) => listed,
        Err(why) => {
            out.push_str(&format!("{prefix}└── [unreadable: {why}]\n"));
            return Ok(());
        }
    };
    entries.sort_by_key(|e| {
        let is_dir = e.path().is_dir();
        (!is_dir, e.file_name().to_string_lossy().to_lowercase())
    });

    let shown: Vec<&std::fs::DirEntry> = entries
        .iter()
        .filter(|e| include_files || e.path().is_dir())
        .collect();
    if !include_files {
        for unlisted in entries.iter().filter(|e| !e.path().is_dir()) {
            if !super::paths::a_link_leading_out(unlisted, &totals.may_follow) {
                totals.files += 1;
                totals.size += unlisted.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }

    for (index, entry) in shown.iter().enumerate() {
        if crate::sandbox::kill::this_thread_is_told_to_stop() {
            return Ok(());
        }
        if crate::sandbox::kill::this_turn_has_run_out() {
            totals.out_of_time = true;
            return Ok(());
        }
        let path = dir.join(entry.file_name());
        let name = entry.file_name().to_string_lossy().to_string();
        let is_dir = path.is_dir();
        let last = index + 1 == shown.len() && failed.is_none();
        let branch = if last { "└── " } else { "├── " };

        if super::paths::a_link_leading_out(entry, &totals.may_follow) {
            totals.links_leading_out += 1;
            out.push_str(&format!("{prefix}{branch}{name} [a link outside the project, not followed]\n"));
            continue;
        }

        if is_dir {
            totals.dirs += 1;
            if SKIP.contains(&name.as_str()) {
                out.push_str(&format!("{prefix}{branch}{name}/ [skipped]\n"));
                continue;
            }
            if depth < max_depth && totals.entered.a_link_to_one_already_entered(entry) {
                totals.links_already_walked += 1;
                out.push_str(&format!("{prefix}{branch}{name}/ [a link to a directory already listed, not followed again]\n"));
                continue;
            }
            out.push_str(&format!("{prefix}{branch}{name}/\n"));
            if depth < max_depth {
                let mut deeper = prefix.clone();
                deeper.push_str(if last { "    " } else { "│   " });
                walk(
                    &path,
                    max_depth,
                    depth + 1,
                    &mut deeper,
                    include_files,
                    out,
                    totals,
                )?;
            } else {
                totals.unopened += 1;
            }
        } else {
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            totals.files += 1;
            totals.size += size;
            out.push_str(&format!("{prefix}{branch}{name}  {}\n", human(size)));
        }
    }
    if let Some(why) = failed {
        out.push_str(&format!("{prefix}└── [unreadable entry: {why}; what the folder holds after it is not listed]\n"));
    }
    Ok(())
}

fn human(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes}{}", UNITS[0])
    } else {
        format!("{value:.1}{}", UNITS[unit])
    }
}

pub fn diff(
    args: &Map<String, Value>,
    cwd: &Path,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
) -> Result<Map<String, Value>, super::Failed> {
    let source = args
        .get("source")
        .and_then(Value::as_str)
        .ok_or("Diff: `source` is required.")?;
    let target = args
        .get("target")
        .and_then(Value::as_str)
        .ok_or("Diff: `target` is required.")?;
    let context = args
        .get("context_lines")
        .and_then(Value::as_i64)
        .unwrap_or(3)
        .max(0) as usize;

    let source_path = super::exec::path_for_open(cwd, source).map_err(|e| super::said_for_io("Diff", &resolve(cwd, source), &e))?;
    let target_path = super::exec::path_for_open(cwd, target).map_err(|e| super::said_for_io("Diff", &resolve(cwd, target), &e))?;

    if !target_path.exists() && looks_like_revision(target) {
        let named = format!("{target}^{{commit}}");
        if let Err(unknown) = run_git(cwd, &["rev-parse", "--verify", "--quiet", &named], posture, egress, false, false) {
            if unknown.stopped_before_it_answered {
                return Err(super::Failed {
                    message: format!(
                        "Diff: whether `{target}` is a revision is not known, because git was stopped \
                         before it answered. {}",
                        unknown.message.trim_start_matches("Git: ")
                    ),
                    ..unknown
                });
            }
            let git_said = match unknown.message.trim() {
                "Git:" | "" => String::new(),
                said => format!(" ({said})"),
            };
            return Err(format!(
                "Diff: `{target}` is not a file at {} and not a revision git knows here{git_said}, \
                 so there is nothing to compare `{source}` with. Check the name of the file.",
                target_path.display()
            )
            .into());
        }
        return git_diff(cwd, source, target, context, posture, egress);
    }

    if source_path.is_dir() && target_path.is_dir() {
        return dir_diff(&source_path, &target_path, cwd).map_err(Into::into);
    }

    let too_large = [&source_path, &target_path].into_iter().find(|path| {
        std::fs::metadata(path).is_ok_and(|meta| meta.len() > MOST_DIFF_FILE_BYTES)
    });
    if let Some(large) = too_large {
        let identical = same_bytes_opened(&source_path, &target_path, super::exec::open_checked_file_refusing)
            .map_err(|e| format!("Diff: comparing {} with {}: {e}", source_path.display(), target_path.display()))?;
        let mut out = Map::new();
        out.insert("is_identical".into(), json!(identical));
        out.insert(
            "diff".into(),
            json!(format!(
                "{} is larger than {} MiB, so the two files were compared byte for byte, not line \
                 by line: they are {}. Use Bash (`diff`, `cmp -l`) for where they differ.",
                display_root(large, cwd),
                MOST_DIFF_FILE_BYTES / (1024 * 1024),
                if identical { "identical" } else { "different" }
            )),
        );
        out.insert("entries".into(), json!(Vec::<Value>::new()));
        return Ok(out);
    }

    let left = read_text(&source_path)?;
    let right = read_text(&target_path)?;
    let text = unified(
        &left,
        &right,
        &display_root(&source_path, cwd),
        &display_root(&target_path, cwd),
        context,
    );

    let mut out = Map::new();
    out.insert("is_identical".into(), json!(left == right));
    out.insert("diff".into(), json!(text));
    out.insert("entries".into(), json!(Vec::<Value>::new()));
    Ok(out)
}

const MOST_DIFF_FILE_BYTES: u64 = 8 * 1024 * 1024;

#[cfg(test)]
fn same_bytes(one: &Path, other: &Path) -> std::io::Result<bool> {
    same_bytes_opened(one, other, super::exec::open_checked_file_refusing)
}

fn same_bytes_opened(one: &Path, other: &Path, open: fn(&Path) -> std::io::Result<std::fs::File>) -> std::io::Result<bool> {
    same_opened_bytes(open(one)?, open(other)?)
}

fn same_opened_bytes(mut one: std::fs::File, mut other: std::fs::File) -> std::io::Result<bool> {
    use std::io::Read;
    if one.metadata()?.len() != other.metadata()?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (vec![0u8; 64 * 1024], vec![0u8; 64 * 1024]);
    loop {
        let got = one.read(&mut a)?;
        if got == 0 {
            return Ok(other.read(&mut b[..1])? == 0);
        }
        other.read_exact(&mut b[..got])?;
        if a[..got] != b[..got] {
            return Ok(false);
        }
    }
}

fn looks_like_revision(target: &str) -> bool {
    !target.contains('/') || target.starts_with("HEAD")
}

fn read_text(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    super::exec::open_checked_file_refusing(path)
        .and_then(|file| file.take(MOST_DIFF_FILE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| super::said_for_io("Diff", path, &e))?;
    if bytes.len() as u64 > MOST_DIFF_FILE_BYTES {
        return Err(format!(
            "Diff: {} grew past {} MiB while it was read, so it was not compared line by line. Run the Diff again.",
            path.display(),
            MOST_DIFF_FILE_BYTES / (1024 * 1024)
        ));
    }
    if bytes.contains(&0) {
        return Err(format!("Diff: {} is binary.", path.display()));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn checked_diff_file(path: &Path, approved: &[PathBuf]) -> std::io::Result<Option<std::fs::File>> {
    let mut ancestor = path;
    let mut missing = Vec::new();
    let mut real = loop {
        match ancestor.canonicalize() {
            Ok(real) => break real,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.push(ancestor.file_name().ok_or_else(|| std::io::Error::other("the compared path has no existing ancestor"))?);
                ancestor = ancestor.parent().ok_or_else(|| std::io::Error::other("the compared path has no parent"))?;
            }
            Err(error) => return Err(error),
        }
    };
    for name in missing.into_iter().rev() { real.push(name); }
    if !approved.iter().any(|root| real.starts_with(root)) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "The compared file moved outside the approved roots; the operator must restore its destination before retrying"));
    }
    let parent = real.parent().ok_or_else(|| std::io::Error::other("the compared path has no parent"))?;
    let opened = (|| {
        let folder = if parent == Path::new("/") {
            crate::storage::listing::HeldFolder::opened_at_without_following(parent)?
        } else {
            crate::storage::listing::HeldFolder::opened_down_from(Path::new("/"), parent)?
        };
        folder.file_inside(real.file_name().ok_or_else(|| std::io::Error::other("the compared path has no file name"))?)
    })();
    match opened {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn dir_diff(left: &Path, right: &Path, cwd: &Path) -> Result<Map<String, Value>, String> {
    let mut approved = super::paths::walk_may_follow(left, cwd);
    approved.extend(super::paths::walk_may_follow(right, cwd));
    let mut entries: Vec<Value> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for root in [left, right] {
        let mut entered = super::paths::DirectoriesEntered::starting_at(root);
        collect_names(root, root, &approved, &mut entered, &mut names, &mut entries);
    }
    if crate::sandbox::kill::this_thread_is_told_to_stop() {
        return Err("Diff was stopped before it finished.".into());
    }
    names.sort_unstable();
    names.dedup();

    let mut out_of_time = crate::sandbox::kill::this_turn_has_run_out();
    for name in &names {
        if out_of_time || crate::sandbox::kill::this_turn_has_run_out() {
            out_of_time = true;
            break;
        }
        let a = left.join(name);
        let b = right.join(name);
        #[cfg(test)]
        crate::storage::listing::a_change_due_after_typing(&a);
        let compared = (|| -> std::io::Result<Option<&str>> {
            match (checked_diff_file(&a, &approved)?, checked_diff_file(&b, &approved)?) {
                (Some(_), None) => Ok(Some("removed")),
                (None, Some(_)) => Ok(Some("added")),
                (Some(one), Some(other)) => same_opened_bytes(one, other).map(|same| if same { None } else { Some("changed") }),
                (None, None) => Ok(None),
            }
        })();
        let status = match compared {
            Ok(Some(status)) => status,
            Ok(None) => continue,
            Err(e) => {
                entries.push(json!({
                    "path": name,
                    "status": "unreadable",
                    "reason": format!("{e}, so whether it changed is not known. The operator must restore stable readable files before retrying"),
                }));
                continue;
            }
        };
        entries.push(json!({"path": name, "status": status}));
    }

    let mut out = Map::new();
    out.insert("is_identical".into(), json!(entries.is_empty() && !out_of_time));
    out.insert("diff".into(), json!(""));
    out.insert("entries".into(), Value::Array(entries));
    if out_of_time {
        out.insert("stopped_when_the_turn_ran_out_of_time".into(), json!(true));
    }
    Ok(out)
}

fn collect_names(
    root: &Path,
    dir: &Path,
    may_follow: &[PathBuf],
    entered: &mut super::paths::DirectoriesEntered,
    out: &mut Vec<String>,
    unreadable: &mut Vec<Value>,
) {
    let at = Some(dir.strip_prefix(root).unwrap_or(dir).to_string_lossy().to_string()).filter(|at| !at.is_empty()).unwrap_or_else(|| ".".to_string());
    let (_held, mut listed, failed) = match checked_listing(dir, may_follow) {
        Ok(listed) => listed,
        Err(e) => {
            unreadable.push(json!({
                "path": at,
                "status": "unreadable",
                "reason": format!("{e}: this directory in {} could not be listed, so nothing under it was compared. The operator must restore stable readable folders before retrying", root.display()),
            }));
            return;
        }
    };
    if let Some(e) = failed {
        unreadable.push(json!({
            "path": at,
            "status": "unreadable",
            "reason": format!("{e}: an entry of this directory in {} could not be read, so what the directory holds after it was not compared. The operator must restore stable readable folders before retrying", root.display()),
        }));
    }
    super::paths::directories_before_links(&mut listed);
    for entry in listed {
        if crate::sandbox::kill::this_turn_has_run_out() || crate::sandbox::kill::this_thread_is_told_to_stop() {
            return;
        }
        let path = dir.join(entry.file_name());
        let name = entry.file_name().to_string_lossy().to_string();
        if SKIP.contains(&name.as_str()) {
            continue;
        }
        if super::paths::a_link_leading_out(&entry, may_follow) {
            let at = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().to_string();
            unreadable.push(json!({
                "path": at,
                "status": "not_followed",
                "reason": "a link to somewhere outside the project, so it was not followed and nothing under it was compared",
            }));
            continue;
        }
        if path.is_dir() {
            if entered.a_link_to_one_already_entered(&entry) {
                let at = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().to_string();
                unreadable.push(json!({
                    "path": at,
                    "status": "not_followed",
                    "reason": "a link to a directory already compared under another name, so it was not followed again",
                }));
                continue;
            }
            collect_names(root, &path, may_follow, entered, out, unreadable);
        } else if let Ok(rel) = path.strip_prefix(root) {
            out.push(rel.to_string_lossy().to_string());
        }
    }
}

fn git_diff(
    cwd: &Path,
    source: &str,
    revision: &str,
    context: usize,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
) -> Result<Map<String, Value>, super::Failed> {
    let output = run_git(
        cwd,
        &[
            "diff",
            &format!("--unified={context}"),
            revision,
            "--",
            source,
        ],
        posture,
        egress,
        false,
        false,
    )?;
    let mut out = Map::new();
    out.insert("is_identical".into(), json!(output.trim().is_empty()));
    out.insert("diff".into(), json!(output));
    out.insert("entries".into(), json!(Vec::<Value>::new()));
    Ok(out)
}

fn unified(left: &str, right: &str, left_name: &str, right_name: &str, context: usize) -> String {
    let a: Vec<&str> = left.lines().collect();
    let b: Vec<&str> = right.lines().collect();
    if a == b {
        return String::new();
    }

    let ops = lcs_ops(&a, &b);
    let mut out = format!("--- {left_name}\n+++ {right_name}\n");

    let mut index = 0;
    while index < ops.len() {
        if matches!(ops[index], Op::Same(_)) {
            index += 1;
            continue;
        }
        let start = index.saturating_sub(context);
        let mut end = index;
        while end < ops.len() {
            let run = ops[end..]
                .iter()
                .take_while(|o| matches!(o, Op::Same(_)))
                .count();
            if run > context * 2 && end > index {
                break;
            }
            end += 1;
        }
        let end = (end + context).min(ops.len());

        let (mut a_start, mut b_start) = (0, 0);
        for op in ops.iter().take(start) {
            match op {
                Op::Same(_) => {
                    a_start += 1;
                    b_start += 1;
                }
                Op::Del(_) => a_start += 1,
                Op::Ins(_) => b_start += 1,
            }
        }
        let slice = &ops[start..end];
        let a_len = slice
            .iter()
            .filter(|o| matches!(o, Op::Same(_) | Op::Del(_)))
            .count();
        let b_len = slice
            .iter()
            .filter(|o| matches!(o, Op::Same(_) | Op::Ins(_)))
            .count();
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            a_start + 1,
            a_len,
            b_start + 1,
            b_len
        ));
        for op in slice {
            match op {
                Op::Same(line) => out.push_str(&format!(" {line}\n")),
                Op::Del(line) => out.push_str(&format!("-{line}\n")),
                Op::Ins(line) => out.push_str(&format!("+{line}\n")),
            }
        }
        index = end;
    }
    out
}

enum Op<'a> {
    Same(&'a str),
    Del(&'a str),
    Ins(&'a str),
}

const MOST_DIFF_CELLS: usize = 16 * 1024 * 1024;

fn lcs_ops<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<Op<'a>> {
    let head = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let tail = a[head..]
        .iter()
        .rev()
        .zip(b[head..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let mut ops: Vec<Op<'a>> = a[..head].iter().map(|l| Op::Same(l)).collect();
    let (middle_a, middle_b) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    if (middle_a.len() + 1).saturating_mul(middle_b.len() + 1) > MOST_DIFF_CELLS {
        ops.extend(middle_a.iter().map(|l| Op::Del(l)));
        ops.extend(middle_b.iter().map(|l| Op::Ins(l)));
    } else {
        ops.extend(table_ops(middle_a, middle_b));
    }
    ops.extend(a[a.len() - tail..].iter().map(|l| Op::Same(l)));
    ops
}

fn table_ops<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<Op<'a>> {
    let (n, m) = (a.len(), b.len());
    let mut table = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i][j] = if a[i] == b[j] {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut ops = Vec::new();
    while i < n && j < m {
        if a[i] == b[j] {
            ops.push(Op::Same(a[i]));
            i += 1;
            j += 1;
        } else if table[i + 1][j] >= table[i][j + 1] {
            ops.push(Op::Del(a[i]));
            i += 1;
        } else {
            ops.push(Op::Ins(b[j]));
            j += 1;
        }
    }
    ops.extend(a[i..].iter().map(|l| Op::Del(l)));
    ops.extend(b[j..].iter().map(|l| Op::Ins(l)));
    ops
}

pub const GIT_COMMANDS: &[&str] = &[
    "status", "log", "diff", "branch", "add", "commit", "checkout", "merge", "stash",
];

const READING_COMMANDS: &[&str] = &["status", "log", "diff", "branch"];

const BRANCH_READS: &[&str] = &[
    "--all",
    "--remotes",
    "--verbose",
    "--list",
    "--show-current",
    "--no-color",
    "--no-column",
    "--ignore-case",
    "--omit-empty",
    "--no-abbrev",
];

const BRANCH_READS_WITH_A_VALUE: &[&str] = &[
    "--contains",
    "--no-contains",
    "--merged",
    "--no-merged",
    "--points-at",
    "--sort",
    "--format",
];

const BRANCH_READS_WITH_AN_ATTACHED_VALUE: &[&str] = &["--abbrev", "--color", "--column"];

pub(crate) fn writes_under_a_reading_command(command: &str, args: &[String]) -> Option<String> {
    if !READING_COMMANDS.contains(&command) {
        return None;
    }
    if let Some(arg) = args.iter().find(|arg| {
        *arg == "--output"
            || arg.starts_with("--output=")
            || arg.starts_with("--ext-diff")
            || *arg == "--textconv"
            || *arg == "--show-signature"
    }) {
        return Some(arg.clone());
    }
    if command != "branch" {
        return None;
    }
    let listing = args.iter().any(|arg| arg == "--list");
    let mut value_may_follow = false;
    for arg in args {
        let follows_a_flag = std::mem::take(&mut value_may_follow);
        if !arg.starts_with('-') && (listing || follows_a_flag) {
            continue;
        }
        if BRANCH_READS.contains(&arg.as_str()) || BRANCH_READS_WITH_AN_ATTACHED_VALUE.contains(&arg.as_str()) {
            continue;
        }
        if BRANCH_READS_WITH_AN_ATTACHED_VALUE.iter().any(|flag| arg.starts_with(&format!("{flag}="))) {
            continue;
        }
        if BRANCH_READS_WITH_A_VALUE.contains(&arg.as_str()) {
            value_may_follow = true;
            continue;
        }
        if BRANCH_READS_WITH_A_VALUE
            .iter()
            .any(|flag| arg.starts_with(&format!("{flag}=")))
        {
            continue;
        }
        let short_reads = arg
            .strip_prefix('-')
            .is_some_and(|flags| !flags.is_empty() && !flags.starts_with('-') && flags.chars().all(|c| "arvi".contains(c)));
        if short_reads {
            continue;
        }
        return Some(arg.clone());
    }
    None
}

pub fn git(
    args: &Map<String, Value>,
    cwd: &Path,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
) -> Result<Map<String, Value>, super::Failed> {
    git_as_called(args, cwd, posture, egress, false)
}

pub fn git_as_called(
    args: &Map<String, Value>,
    cwd: &Path,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
    unanswered: bool,
) -> Result<Map<String, Value>, super::Failed> {
    let command = args
        .get("command")
        .and_then(Value::as_str)
        .ok_or("Git: `command` is required.")?;

    if !GIT_COMMANDS.contains(&command) {
        return Err(format!(
            "Git: `{command}` is not one of the nine commands allowed: {}.",
            GIT_COMMANDS.join(", ")
        )
        .into());
    }

    let mut argv: Vec<String> = vec![command.to_string()];
    if let Some(extra) = args.get("args").and_then(Value::as_array) {
        for value in extra {
            let arg = value
                .as_str()
                .ok_or("Git: every entry in `args` must be a string.")?;
            if matches!(arg, "--help" | "-h") {
                return Err("Git: help viewers run programs; read the command's documentation instead.".into());
            }
            if command == "branch" && arg.split('=').next().is_some_and(|option| option.len() > 2 && option.starts_with("--") && "--edit-description".starts_with(option)) {
                return Err("Git: branch --edit-description opens an editor program. Use an explicit Bash command with its normal permissions if editing the description is intended.".into());
            }
            if arg.starts_with("--upload-pack") || arg.starts_with("--exec") {
                return Err(format!("Git: `{arg}` can execute an arbitrary program.").into());
            }
            if crate::sandbox::git_read::shows_what_the_work_tree_can_rewrite(arg) {
                return Err(format!("Git: `{arg}` shows notes or .mailmap identities, which any write in the project can plant, so the Git tool does not show them. Use `%an`, `%ae`, `%cn` or `%ce` for the recorded names and addresses; to see notes or the mailmap, the operator runs git in their own terminal.").into());
            }
            if matches!(command, "diff" | "log") && (arg.starts_with("--relative") || arg.starts_with("--no-relative")) {
                return Err(format!("Git: `{arg}` is refused: the Git tool shows only changes inside the project this session works in. To compare the whole repository, ask the operator to open a session at the repository's root.").into());
            }
            argv.push(arg.to_string());
        }
    }
    if let Some(arg) = a_path_outside_the_project(command, &argv[1..], cwd) {
        return Err(format!(
            "Refused: `{arg}` is outside the project this session works in ({}), and `git {command}` would change files there. Name a path inside the project, or ask the operator to open a session at that repository's root. Do not reach outside the project by another command.",
            cwd.display()
        )
        .into());
    }
    if let Some(arg) = a_pathspec_read_from_the_repository_top(command, &argv[1..]) {
        return Err(format!(
            "Refused: `{arg}` is Git pathspec magic, which names files from the repository's top, and that may be outside the project this session works in ({}), so `git {command}` could change files there. Name the files by their paths inside the project, or ask the operator to open a session at the repository's root.",
            cwd.display()
        )
        .into());
    }
    if let Some(arg) = a_file_an_option_reads_outside_the_project(command, &argv[1..], cwd) {
        return Err(format!(
            "Refused: `{arg}` names a file outside the project this session works in ({}), and `git {command}` would read it into the repository, where the log shows it. Name a file inside the project, or use Bash, whose question names any file outside the project before it is read.",
            cwd.display()
        )
        .into());
    }
    if let Some(arg) = pathspecs_read_from_a_file(command, &argv[1..]) {
        return Err(format!(
            "Refused: `{arg}` reads pathspecs from a file, and Git reads pathspec magic there too, which names files from the repository's top, and that may be outside the project this session works in ({}). Name the files by their paths inside the project, or ask the operator to open a session at the repository's root.",
            cwd.display()
        )
        .into());
    }
    if let Some(arg) = a_file_a_diff_reads_outside_the_project(command, &argv[1..], cwd) {
        return Err(format!(
            "Refused: `{arg}` is outside the project this session works in ({}), and `git diff` would read it and show its contents. Compare files inside the project, or use Bash, whose question names any file outside the project before it is read.",
            cwd.display()
        )
        .into());
    }
    if let Some(arg) = writes_under_a_reading_command(command, &argv[1..])
        && (command != "branch" || arg.starts_with("--output") || arg.starts_with("--ext-diff") || matches!(arg.as_str(), "--textconv" | "--show-signature"))
    {
        return Err(format!(
            "Refused: `git {command} {arg}` writes a file or runs an external reader through a reading action. Use the Git tool's add/commit/checkout/merge/stash or a branch mutation for repository changes; for this output or reader, use Bash with a project-local path; whether Bash asks the operator depends on this session's permissions."
        )
        .into());
    }

    let output = run_git(
        cwd,
        &argv.iter().map(String::as_str).collect::<Vec<_>>(),
        posture,
        egress,
        unanswered && !posture.sandboxed,
        !unanswered,
    )?;
    let mut out = Map::new();
    if command == "diff" && compares_the_work_tree_with_the_index(&argv[1..]) {
        let withheld = text_diffs_an_attribute_withholds(&output, cwd, posture, egress);
        if !withheld.is_empty() {
            out.insert("diff_withheld".into(), json!(withheld));
        }
    }
    out.insert("output".into(), json!(output));
    Ok(out)
}

const BYTES_READ_TO_TELL_TEXT_FROM_BINARY: u64 = 8192;

fn the_file_a_binary_line_names(line: &str) -> Option<&str> {
    let pair = line.strip_prefix("Binary files ")?.strip_suffix(" differ")?;
    if let Some(added) = pair.strip_prefix("/dev/null and b/") {
        return Some(added).filter(|path| !path.is_empty());
    }
    pair.match_indices(" and ").find_map(|(at, _)| {
        let (before, rest) = (pair.get(..at)?, pair.get(at..)?);
        let before = before.strip_prefix("a/")?;
        let after = rest.strip_prefix(" and ")?.strip_prefix("b/")?;
        (before == after && !before.is_empty()).then_some(before)
    })
}

fn text_files_git_printed_as_binary(output: &str, cwd: &Path) -> Vec<String> {
    use std::io::Read;
    let mut named: Vec<String> = Vec::new();
    for line in output.lines() {
        let Some(path) = the_file_a_binary_line_names(line) else { continue };
        if path.contains('`') || path.chars().any(char::is_control) || named.iter().any(|seen| seen == path) {
            continue;
        }
        let Ok(file) = crate::tools::beneath::open_read_beneath(cwd, &cwd.join(path)) else { continue };
        let mut head = Vec::new();
        if file.take(BYTES_READ_TO_TELL_TEXT_FROM_BINARY).read_to_end(&mut head).is_err() || head.contains(&0) {
            continue;
        }
        if std::str::from_utf8(&head).is_err_and(|cut| cut.error_len().is_some()) {
            continue;
        }
        named.push(path.to_string());
    }
    named
}

fn compares_the_work_tree_with_the_index(args: &[String]) -> bool {
    args.iter()
        .take_while(|arg| arg.as_str() != "--")
        .all(|arg| arg.starts_with('-') && !matches!(arg.as_str(), "--cached" | "--staged" | "--no-index") && !arg.starts_with("--merge-base"))
}

fn marked_not_diffable(said: &str) -> Vec<&str> {
    let fields: Vec<&str> = said.split('\0').collect();
    fields
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|row| matches!((row[1], row[2]), ("diff", "unset") | ("binary", "set")))
        .map(|row| row[0])
        .collect()
}

fn text_diffs_an_attribute_withholds(
    output: &str,
    cwd: &Path,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
) -> Vec<String> {
    let text = text_files_git_printed_as_binary(output, cwd);
    if text.is_empty() {
        return Vec::new();
    }
    let mut argv = vec!["check-attr", "-z", "diff", "binary", "--"];
    argv.extend(text.iter().map(String::as_str));
    let Ok(said) = run_git(cwd, &argv, posture, egress, false, false) else { return Vec::new() };
    let marked = marked_not_diffable(&said);
    text.iter()
        .filter(|path| marked.contains(&path.as_str()))
        .map(|path| format!(
            "`{path}` changed, but git printed it as binary although it is text: a git attribute (in a .gitattributes file or the repository's own attributes) marks it not diffable (`-diff` or `binary`), so its change is not shown here. Read the file to see it, or run `git diff --text -- {}` in a terminal; removing that attribute shows it here.",
            crate::daemon::credentials::as_a_shell_word(path)
        ))
        .collect()
}

fn a_path_outside_the_project<'a>(command: &str, args: &'a [String], cwd: &Path) -> Option<&'a str> {
    if READING_COMMANDS.contains(&command) {
        return None;
    }
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let mut after_separator = false;
    args.iter().map(String::as_str).find(|arg| {
        if *arg == "--" {
            after_separator = true;
            return false;
        }
        let names_a_path = after_separator
            || arg.starts_with('/')
            || arg.starts_with('~')
            || std::path::Path::new(arg).components().any(|part| part == std::path::Component::ParentDir);
        names_a_path
            && !arg.starts_with('-')
            && matches!(
                super::paths::normalize(arg, cwd, home.as_deref()),
                Err(super::paths::PathError::Escape { .. })
            )
    })
}

const OPTIONS_THAT_READ_A_FILE: &[&str] = &["--file", "--template", "--pathspec-from-file"];

fn the_file_an_option_names(command: &str, arg: &str) -> Option<String> {
    if let Some((option, value)) = arg.split_once('=')
        && OPTIONS_THAT_READ_A_FILE.iter().any(|named| *named == option || option.len() >= 5 && named.starts_with(option))
    {
        return Some(value.to_string());
    }
    let cluster = arg.strip_prefix('-').filter(|_| command == "commit" && !arg.starts_with("--"))?;
    for (at, flag) in cluster.char_indices() {
        match flag {
            'F' | 't' => return Some(cluster[at + flag.len_utf8()..].to_string()).filter(|value| !value.is_empty()),
            'm' | 'c' | 'C' | 'u' | 'S' => return None,
            _ => {}
        }
    }
    None
}

fn a_file_an_option_reads_outside_the_project<'a>(command: &str, args: &'a [String], cwd: &Path) -> Option<&'a str> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    args.iter().take_while(|arg| arg.as_str() != "--").map(String::as_str).find(|arg| {
        the_file_an_option_names(command, arg).is_some_and(|file| {
            matches!(super::paths::normalize(&file, cwd, home.as_deref()), Err(super::paths::PathError::Escape { .. }))
        })
    })
}

fn a_pathspec_read_from_the_repository_top<'a>(command: &str, args: &'a [String]) -> Option<&'a str> {
    if READING_COMMANDS.contains(&command) {
        return None;
    }
    args.iter().map(String::as_str).find(|arg| arg.starts_with(':'))
}

fn pathspecs_read_from_a_file<'a>(command: &str, args: &'a [String]) -> Option<&'a str> {
    if READING_COMMANDS.contains(&command) {
        return None;
    }
    args.iter().take_while(|arg| arg.as_str() != "--").map(String::as_str).find(|arg| {
        let option = arg.split_once('=').map_or(*arg, |(option, _)| option);
        option.len() >= 5 && "--pathspec-from-file".starts_with(option)
    })
}

fn a_file_a_diff_reads_outside_the_project<'a>(command: &str, args: &'a [String], cwd: &Path) -> Option<&'a str> {
    if command != "diff" {
        return None;
    }
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let mut after_separator = false;
    args.iter().map(String::as_str).find(|arg| {
        if *arg == "--" && !after_separator {
            after_separator = true;
            return false;
        }
        (after_separator || !arg.starts_with('-'))
            && *arg != "/dev/null"
            && matches!(super::paths::normalize(arg, cwd, home.as_deref()), Err(super::paths::PathError::Escape { .. }))
    })
}

#[derive(Default)]
pub(crate) struct RepositorySettings {
    pub(crate) arguments: Vec<String>,
    pub(crate) resource_limits: Vec<Value>,
    pub(crate) notes: Vec<String>,
}

pub(crate) fn no_repository_programs(
    cwd: &Path,
    wall: std::time::Duration,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
) -> Result<RepositorySettings, super::Failed> {
    let mut settings: Vec<String> = ["-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null", "-c", "log.showSignature=false"]
        .into_iter()
        .map(str::to_string)
        .collect();
    let (drivers, observed) = repository_filter_drivers(cwd, wall, posture, egress)?;
    for driver in drivers {
        for (key, value) in [("clean", ""), ("smudge", ""), ("process", ""), ("required", "false")] {
            settings.push("-c".to_string());
            settings.push(format!("filter.{driver}.{key}={value}"));
        }
    }
    Ok(RepositorySettings {
        arguments: settings,
        resource_limits: observed.resource_limit_receipt().into_iter().collect(),
        notes: observed.limit_note().map(|note| format!("Git settings: {note}")).into_iter().collect(),
    })
}

fn repository_filter_drivers(
    cwd: &Path,
    wall: std::time::Duration,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
) -> Result<(Vec<String>, crate::sandbox::run::Completed), super::Failed> {
    let mut command = std::process::Command::new("/usr/bin/git");
    command
        .args(["config", "--local", "--includes", "--null", "--name-only", "--get-regexp", "^filter\\."])
        .env("GIT_TERMINAL_PROMPT", "0")
        .current_dir(cwd);
    let unread = |why: String| -> super::Failed {
        format!(
            "Git: the repository's filter settings could not be read ({why}), so a read that \
             could run a program they name was not started. Check `git config --local --list` \
             in the project, or read the files with Read or Diff."
        )
        .into()
    };
    let output = crate::sandbox::run::bounded_in_its_own_tree(command, wall, posture, egress)
        .map_err(|e| unread(e.to_string()))?;
    if output.timed_out || output.confinement_note().is_some() {
        return Err(unread("the settings read was stopped".to_string()));
    }
    if output.exit_code != Some(0) {
        return Ok((Vec::new(), output));
    }
    let mut drivers: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter_map(|name| name.strip_prefix("filter."))
        .filter_map(|rest| rest.rsplit_once('.').map(|(driver, _)| driver.to_string()))
        .collect();
    drivers.sort();
    drivers.dedup();
    Ok((drivers, output))
}

fn reads_repository(argv: &[&str]) -> bool {
    matches!(argv.first(), Some(&"rev-parse" | &"check-attr")) || argv.first().is_some_and(|name| READING_COMMANDS.contains(name))
        && !(argv.first() == Some(&"branch") && writes_under_a_reading_command("branch", &argv[1..].iter().map(|word| word.to_string()).collect::<Vec<_>>()).is_some())
}

fn git_command(cwd: &Path, argv: &[&str], settings: &[String]) -> std::process::Command {
    let reading = reads_repository(argv);
    let mut command = std::process::Command::new(if reading { "/usr/bin/git" } else { "git" });
    command.arg("--no-pager");
    command.args(settings);
    if let Some((subcommand, rest)) = argv.split_first() {
        command.arg(subcommand);
        if matches!(*subcommand, "diff" | "log") { command.args(["--no-ext-diff", "--no-textconv", "--relative"]); }
        command.args(rest);
    }
    command
        .env("GIT_PAGER", "cat")
        .env("GIT_TERMINAL_PROMPT", "0")
        .current_dir(cwd);
    if reads_repository(argv) {
        command.env("GIT_OPTIONAL_LOCKS", "0");
    }
    command
}

fn run_git(
    cwd: &Path,
    argv: &[&str],
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
    automatic: bool,
    answered: bool,
) -> Result<String, super::Failed> {
    crate::sandbox::manifest::check_exec("Git", "git")?;

    let wall = crate::sandbox::kill::tool_timeout_in(cwd, "Git", None);
    let settings = match reads_repository(argv) {
        true => no_repository_programs(cwd, wall, posture, egress)?,
        false => RepositorySettings::default(),
    };
    let command = git_command(cwd, argv, &settings.arguments);
    let writes = !reads_repository(argv);
    let git_lease = if writes { super::paths::git_registry::lease_for_a_write_that_keeps_git_read_only(cwd, answered).map_err(|why| super::Failed::from(format!("Git: {why}")))? } else { None };
    let output =
        (if !writes {
            crate::sandbox::run::bounded_git_read(command, wall, posture, egress)
        } else if automatic {
            crate::sandbox::run::bounded_in_its_own_tree_automatic(command, cwd, wall, posture, egress)
        } else {
            crate::sandbox::run::bounded_in_its_own_tree(command, wall, posture, egress)
        }).map_err(|e| {
            if e.kind() == std::io::ErrorKind::Interrupted
                && (crate::sandbox::kill::this_thread_is_told_to_stop() || crate::sandbox::kill::stopped_by_resolute())
            {
                return super::Failed {
                    message: format!(
                        "Git: `git {}` was not started because the turn it belonged to was interrupted \
                         or its session was told to stop. {e}", argv.join(" ")
                    ),
                    ended_by_sigsys: false,
                    stopped_before_it_answered: true,
                    partial: None,
                };
            }
            if writes && automatic {
                return super::Failed::from(format!(
                    "The automatic filesystem boundary could not be built or installed for `git {}`: {e}. Nothing ran. The operator must repair isolation with resolute setup and resolute doctor, or review and explicitly approve a fresh call.",
                    argv.join(" ")
                ));
            }
            super::Failed::from(match e.kind() {
                std::io::ErrorKind::NotFound => crate::install::optional::message_for("Git")
                    .unwrap_or(crate::install::optional::NOT_INSTALLED)
                    .to_string(),
                _ => format!("Git: {e}"),
            })
        })?;

    if let Some(note) = output.confinement_note() {
        return Err(super::Failed::stopped(
            format!(
                "Git: `git {}` was stopped by the sandbox. {note}",
                argv.join(" ")
            ),
            &output,
        ));
    }
    if output.timed_out {
        return Err(super::Failed::stopped(
            format!(
                "Git: `git {}` exceeded {} and was killed.",
                argv.join(" "),
                output.what_it_ran_past(wall.as_secs())
            ),
            &output,
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let mut stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if let Some(note) = output.limit_note() { stderr.push_str(&format!("\n{note}")); }
    for note in &settings.notes { stderr.push_str(&format!("\n{note}")); }
    if let Some(notice) = git_lease.and_then(|lease| lease.finish().notice()) { stderr.push_str(&format!("\n{notice}")); }
    if output.exit_code != Some(0) {
        let said = if stderr.trim().is_empty() { stdout.trim().to_string() } else { stderr.trim().to_string() };
        let mid_merge = argv.first() == Some(&"merge") && format!("{stdout}{stderr}").contains("CONFLICT");
        return Err(match mid_merge {
            false => format!("Git: {said}"),
            true => format!(
                "Git: {said}\nThe repository is now in the middle of a merge, with conflict markers in the \
                 files named above. Resolve them and commit, or back out with `git merge --abort` through \
                 Bash; the Git tool does not run that."
            ),
        }
        .into());
    }
    Ok(if stderr.trim().is_empty() {
        stdout
    } else {
        format!("{stdout}{stderr}")
    })
}

#[cfg(test)]
mod a_settings_read_at_a_limit {
    use super::*;

    #[test]
    fn a_git_read_whose_settings_read_meets_the_process_limit_says_so_in_its_output() {
        let dir = crate::storage::scratch::root().join(format!("git-settings-limit-{}", crate::session::live::new_id()));
        std::fs::create_dir(&dir).unwrap();
        assert!(std::process::Command::new("git").args(["init", "-q"]).current_dir(&dir).status().unwrap().success());
        let posture = crate::sandbox::run::Posture { sandboxed: false, waiver: Default::default() };
        let status = |inject: bool| {
            if inject {
                crate::sandbox::run::INJECTED_BREACH.with(|held| *held.borrow_mut() = Some(crate::sandbox::cgroup::Breach { limit: crate::sandbox::cgroup::Limit::Pids, limit_value: "16".into(), current_value: "1".into() }));
            }
            let said = git(&json!({"command":"status"}).as_object().unwrap().clone(), &dir, posture, &crate::security::egress::Allowlist::default());
            crate::sandbox::run::INJECTED_BREACH.with(|held| held.borrow_mut().take());
            said.map(|out| out["output"].as_str().unwrap_or_default().to_string()).map_err(|why| why.message)
        };
        let control = status(false).expect("the ordinary status read failed");
        assert!(!control.contains("Git settings"), "the control already carries a settings note: {control}");
        let measured = status(true).expect("the status read failed when its settings read met the limit");
        assert!(measured.contains("Git settings") && measured.contains("process-count"), "the settings read's limit was not said where the model reads it: {measured}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
struct SlowListing {
    root: PathBuf,
    began: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(test)]
static LISTED_SLOWLY_UNDER: std::sync::Mutex<Option<SlowListing>> = std::sync::Mutex::new(None);

#[cfg(test)]
fn while_a_directory_is_listed(dir: &Path) {
    let began = LISTED_SLOWLY_UNDER.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        .filter(|listed| dir.starts_with(&listed.root)).map(|listed| listed.began.clone());
    if let Some(began) = began {
        began.store(true, std::sync::atomic::Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[cfg(test)]
pub(crate) fn list_slowly_under(root: Option<PathBuf>) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
    let began = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    *LISTED_SLOWLY_UNDER.lock().unwrap_or_else(|e| e.into_inner()) = root.map(|root| SlowListing { root, began: began.clone() });
    began
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_explicitly_selected_link_root_keeps_its_original_walk_allowance() {
        if !checked_walk_fixture_has_space("explicitly selected link-root control") { return; }
        let dir = Dir::new("selected-root-link");
        dir.write("outside/ordinary", "kept");
        dir.write("project/peer/ordinary", "kept");
        let project = dir.path().join("project");
        let selected = project.join("selected");
        std::os::unix::fs::symlink(dir.path().join("outside"), &selected).unwrap();
        let drawn = super::tree(json!({"path":"selected"}).as_object().unwrap(), &project).unwrap();
        assert!(drawn["tree"].as_str().unwrap().contains("ordinary"), "the selected-root allowance changed: {drawn:?}");
        let compared = super::dir_diff(&selected, &project.join("peer"), &project).unwrap();
        assert_eq!(compared["is_identical"], json!(true), "the explicitly selected source was refused: {compared:?}");
    }

    fn checked_walk_fixture_has_space(half: &str) -> bool {
        let free = crate::sandbox::disk::free_bytes_near(&crate::storage::scratch::root()).unwrap_or(0);
        if free < 21 * 1024 * 1024 * 1024 / 2 + 65536 {
            crate::enforcement::stood_down(half, Some("the fixture filesystem needs 10.5 GiB free; the operator frees scratch space or repairs filesystem access before retrying"), "cargo test --lib tools::inspect::tests:: -- --nocapture on a filesystem with 10.5 GiB free");
            return false;
        }
        true
    }

    #[test]
    fn a_directory_diff_refuses_a_swapped_directory_destination_even_for_missing_peers() {
        if !checked_walk_fixture_has_space("a_directory_diff_refuses_a_swapped_directory_destination_even_for_missing_peers") { return; }
        for existing_parent in [true, false] {
            let dir = Dir::new(&format!("diff-missing-swap-{existing_parent}"));
            dir.write("project/right/sub/deep/item", "ordinary");
            std::fs::create_dir_all(dir.path().join("project/left/sub/deep")).unwrap();
            let project = dir.path().join("project");
            let left = project.join("left");
            let right = project.join("right");
            let outside = dir.path().join("outside");
            std::fs::create_dir_all(if existing_parent { outside.join("deep") } else { outside.clone() }).unwrap();
            let ordinary = super::dir_diff(&left, &right, &project).unwrap();
            assert_eq!(ordinary["entries"], json!([{"path":"sub/deep/item","status":"added"}]));
            let at = left.join("sub/deep/item");
            let swap = left.join("sub");
            let moved = dir.path().join("kept");
            let measured = crate::storage::listing::with_a_change_after_typing(&at, move || {
                std::fs::rename(&swap, moved).unwrap();
                std::os::unix::fs::symlink(outside, swap).unwrap();
            }, || super::dir_diff(&left, &right, &project).unwrap());
            assert!(measured["entries"].as_array().unwrap().iter().any(|entry| entry["path"] == "sub/deep/item" && entry["status"] == "unreadable"), "outside parent existing={existing_parent}: {measured:?}");
        }
    }

    #[test]
    fn a_tree_refuses_a_swapped_directory_destination_at_its_root_or_parent() {
        if !checked_walk_fixture_has_space("a_tree_refuses_a_swapped_directory_destination_at_its_root_or_parent") { return; }
        for suffix in ["", "deep"] {
            let dir = Dir::new(&format!("tree-root-swap-{suffix}"));
            dir.write("project/inner/deep/ordinary", "kept");
            dir.write("outside/deep/hidden-marker", "hidden");
            dir.write("outside/hidden-marker", "hidden");
            let project = dir.path().join("project");
            let parent = project.join("inner");
            let target = parent.join(suffix);
            assert!(super::tree(json!({"path": target, "depth":3}).as_object().unwrap(), &project).unwrap()["tree"].as_str().unwrap().contains("ordinary"));
            let moved = dir.path().join("kept");
            let outside = dir.path().join("outside");
            let measured = crate::storage::listing::with_a_change_after_typing(&target, move || {
                std::fs::rename(&parent, moved).unwrap();
                std::os::unix::fs::symlink(outside, parent).unwrap();
            }, || super::tree(json!({"path":target,"depth":3}).as_object().unwrap(), &project).unwrap());
            assert!(!measured["tree"].as_str().unwrap().contains("hidden-marker"), "{suffix}: {measured:?}");
            assert!(measured["tree"].as_str().unwrap().contains("unreadable"), "{suffix}: {measured:?}");
        }
    }

    #[test]
    fn a_directory_diff_refuses_a_swapped_directory_destination_before_file_status() {
        if !checked_walk_fixture_has_space("a_directory_diff_refuses_a_swapped_directory_destination_before_file_status") { return; }
        let dir = Dir::new("diff-status-swap");
        dir.write("project/left/item", "same");
        dir.write("project/right/item", "same");
        dir.write("outside/item", "hidden-longer");
        let project = dir.path().join("project");
        let left = project.join("left");
        let right = project.join("right");
        assert_eq!(super::dir_diff(&left, &right, &project).unwrap()["is_identical"], json!(true));
        let at = left.join("item");
        let swap = left.clone();
        let moved = dir.path().join("kept");
        let outside = dir.path().join("outside");
        let measured = crate::storage::listing::with_a_change_after_typing(&at, move || {
            std::fs::rename(&swap, moved).unwrap();
            std::os::unix::fs::symlink(outside, swap).unwrap();
        }, || super::dir_diff(&left, &right, &project).unwrap());
        let entries = measured["entries"].as_array().unwrap();
        assert!(entries.iter().any(|entry| entry["path"] == "item" && entry["status"] == "unreadable"), "the swapped file's length or existence was compared: {measured:?}");
    }

    #[test]
    fn a_tree_never_lists_a_swapped_directory_destination() {
        if !checked_walk_fixture_has_space("a_tree_never_lists_a_swapped_directory_destination") { return; }
        let dir = Dir::new("tree-directory-swap");
        dir.write("project/inner/ordinary", "kept");
        dir.write("outside/hidden-marker", "hidden");
        let project = dir.path().join("project");
        let child = project.join("inner");
        let ordinary = super::tree(json!({"depth": 3}).as_object().unwrap(), &project).unwrap();
        assert!(ordinary["tree"].as_str().unwrap().contains("ordinary"));
        let moved = project.join("kept");
        let outside = dir.path().join("outside");
        let swap = child.clone();
        let measured = crate::storage::listing::with_a_change_after_typing(&child, move || {
            std::fs::rename(&swap, moved).unwrap();
            std::os::unix::fs::symlink(outside, swap).unwrap();
        }, || super::tree(json!({"depth":3}).as_object().unwrap(), &project).unwrap());
        assert!(!measured["tree"].as_str().unwrap().contains("hidden-marker"), "{measured:?}");
        assert!(measured["tree"].as_str().unwrap().contains("unreadable"), "{measured:?}");
    }

    #[test]
    fn a_directory_diff_never_lists_a_swapped_directory_destination() {
        if !checked_walk_fixture_has_space("a_directory_diff_never_lists_a_swapped_directory_destination") { return; }
        let dir = Dir::new("diff-directory-swap");
        for side in ["left", "right"] { dir.write(&format!("project/{side}/inner/ordinary"), "kept"); }
        dir.write("outside/hidden-marker", "hidden");
        let project = dir.path().join("project");
        let left = project.join("left");
        let right = project.join("right");
        let ordinary = super::dir_diff(&left, &right, &project).unwrap();
        assert_eq!(ordinary["is_identical"], json!(true));
        let child = left.join("inner");
        let swap = child.clone();
        let moved = project.join("kept");
        let outside = dir.path().join("outside");
        let measured = crate::storage::listing::with_a_change_after_typing(&child, move || {
            std::fs::rename(&swap, moved).unwrap();
            std::os::unix::fs::symlink(outside, swap).unwrap();
        }, || super::dir_diff(&left, &right, &project).unwrap());
        assert!(!serde_json::to_string(&measured).unwrap().contains("hidden-marker"), "{measured:?}");
        assert!(measured["entries"].as_array().unwrap().iter().any(|entry| entry["status"] == "unreadable"), "{measured:?}");
    }

    #[test]
    fn directory_diff_compares_only_checked_opened_files_even_when_lengths_differ() {
        if !checked_walk_fixture_has_space("directory_diff_compares_only_checked_opened_files_even_when_lengths_differ") { return; }
        let dir = Dir::new("diff-file-swap");
        dir.write("project/left/item", "same");
        dir.write("project/right/item", "same");
        dir.write("outside/item", "hidden-longer");
        let left = dir.path().join("project/left");
        let right = dir.path().join("project/right");
        assert!(super::same_bytes(&left.join("item"), &right.join("item")).unwrap());
        dir.write("project/right/item", "changed");
        assert!(!super::same_bytes(&left.join("item"), &right.join("item")).unwrap());
        std::fs::rename(&left, dir.path().join("kept")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("outside"), &left).unwrap();
        assert!(super::same_bytes(&left.join("item"), &right.join("item")).is_err(), "a differing file length bypassed the checked opener");
    }

    #[test]
    fn a_directory_entry_failure_is_named_in_the_tree() {
        if !checked_walk_fixture_has_space("a tree naming a failed entry") { return; }
        let root = crate::storage::scratch::root().join(format!("tree-entry-error-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&root).unwrap();
        let result = crate::storage::listing::with_entry_error(&root, || super::tree(&serde_json::Map::new(), &root).unwrap());
        std::fs::remove_dir_all(root).unwrap();
        assert!(result["tree"].as_str().unwrap().contains("unreadable"), "tree silently omitted a failed directory entry: {result:?}");
    }

    #[test]
    fn a_tree_keeps_the_entries_read_before_one_that_could_not_be_read() {
        if !checked_walk_fixture_has_space("a tree keeping the entries read before a failed one") { return; }
        let root = crate::storage::scratch::root().join(format!("tree-late-entry-error-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(root.join("gamma")).unwrap();
        std::fs::write(root.join("alpha.txt"), "a").unwrap();
        std::fs::write(root.join("beta.txt"), "b").unwrap();
        let args = serde_json::json!({"include_files": true}).as_object().unwrap().clone();
        let whole = super::tree(&args, &root).unwrap();
        let result = crate::storage::listing::with_entry_error_after_the_entries(&root, || super::tree(&args, &root).unwrap());
        std::fs::remove_dir_all(root).unwrap();
        let (whole, tree) = (whole["tree"].as_str().unwrap().to_string(), result["tree"].as_str().unwrap().to_string());
        assert!(["alpha.txt", "beta.txt", "gamma/"].iter().all(|name| whole.contains(name)) && !whole.contains("unreadable entry"), "the control failed: the folder read whole is not listed: {whole}");
        assert!(["alpha.txt", "beta.txt", "gamma/"].iter().all(|name| tree.contains(name)), "one entry that could not be read hid the entries read before it: {tree}");
        assert!(tree.contains("unreadable entry"), "the entry that could not be read was not named: {tree}");
    }

    #[test]
    fn a_diff_compares_what_was_read_before_an_entry_that_could_not_be_read() {
        if !checked_walk_fixture_has_space("a diff comparing what was read before a failed entry") { return; }
        let root = crate::storage::scratch::root().join(format!("diff-late-entry-error-{}-{:?}", std::process::id(), std::thread::current().id()));
        let (left, right) = (root.join("left"), root.join("right"));
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();
        std::fs::write(left.join("item"), "before").unwrap();
        std::fs::write(right.join("item"), "after").unwrap();
        let whole = super::dir_diff(&left, &right, &root).unwrap();
        let result = crate::storage::listing::with_entry_error_after_the_entries(&left, || super::dir_diff(&left, &right, &root).unwrap());
        let failed_root = crate::storage::listing::with_entry_error(&left, || super::dir_diff(&left, &right, &root).unwrap());
        std::fs::remove_dir_all(root).unwrap();
        let named = |result: &serde_json::Map<String, serde_json::Value>, path: &str, status: &str| result["entries"].as_array().unwrap().iter().any(|entry| entry["path"] == path && entry["status"] == status);
        assert!(named(&whole, "item", "changed"), "the control failed: the changed file is not reported when both folders read whole: {whole:?}");
        assert!(named(&result, "item", "changed"), "a changed file read before an entry that could not be read was not compared: {result:?}");
        assert!(named(&result, ".", "unreadable") && result["is_identical"] == serde_json::json!(false), "the entry that could not be read was not named on the folder, or the diff was called whole: {result:?}");
        assert!(failed_root["entries"].as_array().unwrap().iter().all(|entry| entry["path"] != ""), "a root that could not be listed was reported as an entry with no path: {failed_root:?}");
    }

    #[test]
    fn a_directory_entry_failure_prevents_an_identical_diff() {
        if !checked_walk_fixture_has_space("a diff refusing to call a partial comparison identical") { return; }
        let root = crate::storage::scratch::root().join(format!("diff-entry-error-{}-{:?}", std::process::id(), std::thread::current().id()));
        let (left, right) = (root.join("left"), root.join("right"));
        std::fs::create_dir_all(&left).unwrap();
        std::fs::create_dir_all(&right).unwrap();
        let result = crate::storage::listing::with_entry_error(&left, || super::dir_diff(&left, &right, &root).unwrap());
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(result["is_identical"], serde_json::json!(false), "diff called an incomplete comparison identical");
        assert!(result["entries"].as_array().unwrap().iter().any(|entry| entry["status"] == "unreadable"), "diff did not name its unreadable entry: {result:?}");
    }

    use super::*;
    use std::os::unix::fs::OpenOptionsExt;

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Dir {
            let root = crate::storage::scratch::root().join(format!(
                "resolute-inspect-{}-{}-{:?}",
                name,
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            Dir(root)
        }
        fn write(&self, rel: &str, body: &str) {
            let path = self.0.join(rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(path, body).unwrap();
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

    fn within_a_turn_deadline<T: Send + 'static>(run: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _turn = crate::sandbox::kill::hold_to_the_turn_scoped(Some(std::time::Instant::now() + std::time::Duration::from_secs(3)));
            let _ = tx.send(run());
        });
        rx.recv_timeout(std::time::Duration::from_secs(30)).expect("the walk kept going past its turn deadline")
    }

    fn links_back_to_itself(dir: &Path, count: usize) {
        for n in 0..count {
            std::os::unix::fs::symlink(".", dir.join(format!("again{n}"))).unwrap();
        }
    }

    #[test]
    fn a_tree_walks_each_linked_directory_once() {
        let dir = Dir::new("tree-self-links");
        dir.write("inner/kept.txt", "kept\n");
        links_back_to_itself(dir.path(), 8);
        links_back_to_itself(&dir.path().join("inner"), 8);
        let root = dir.path().to_path_buf();
        let started = std::time::Instant::now();
        let result = within_a_turn_deadline(move || tree(json!({"depth": 10}).as_object().unwrap(), &root).unwrap());
        eprintln!("Tree answered in {:?}: {} dirs, {} files, {} links not walked again", started.elapsed(), result["total_dirs"], result["total_files"], result.get("links_to_directories_already_walked").cloned().unwrap_or_default());
        assert!(result.get("stopped_when_the_turn_ran_out_of_time").is_none(), "Tree walked self-links until the turn ran out");
        assert_eq!(result["total_files"], json!(1), "Tree counted a file more than once");
        assert_eq!(result["links_to_directories_already_walked"], json!(16));
        assert_eq!(result["tree"].as_str().unwrap().matches("already listed, not followed again").count(), 16);
    }

    #[test]
    fn a_directory_diff_walks_each_linked_directory_once() {
        let dir = Dir::new("diff-self-links");
        for side in ["left", "right"] {
            dir.write(&format!("{side}/inner/kept.txt"), "kept\n");
            links_back_to_itself(&dir.path().join(side), 2);
            links_back_to_itself(&dir.path().join(side).join("inner"), 2);
        }
        dir.write("left/inner/changed.txt", "one\n");
        dir.write("right/inner/changed.txt", "two\n");
        let (left, right, cwd) = (dir.path().join("left"), dir.path().join("right"), dir.path().to_path_buf());
        let started = std::time::Instant::now();
        let result = within_a_turn_deadline(move || dir_diff(&left, &right, &cwd).unwrap());
        let entries = result["entries"].as_array().cloned().unwrap_or_default();
        eprintln!("Diff answered in {:?}: {} entries", started.elapsed(), entries.len());
        assert!(result.get("stopped_when_the_turn_ran_out_of_time").is_none(), "Diff walked self-links until the turn ran out");
        assert_eq!(entries.iter().filter(|entry| entry["status"] == "changed").map(|entry| entry["path"].clone()).collect::<Vec<_>>(), vec![json!("inner/changed.txt")]);
        assert_eq!(entries.iter().filter(|entry| entry["status"] == "not_followed").count(), 8, "{entries:?}");
    }

    fn a_real_directory_reached_first_through_a_link(dir: &Path) {
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::create_dir_all(dir.join("x/deep")).unwrap();
        std::fs::write(dir.join("x/deep/kept.txt"), "kept\n").unwrap();
        std::os::unix::fs::symlink("../x/deep", dir.join("a/l")).unwrap();
    }

    #[test]
    fn a_tree_walks_a_real_directory_it_first_reached_through_a_link() {
        let dir = Dir::new("tree-real-after-link");
        a_real_directory_reached_first_through_a_link(dir.path());
        let result = tree(json!({"depth": 10}).as_object().unwrap(), dir.path()).unwrap();
        let drawn = result["tree"].as_str().unwrap();
        assert!(result.get("links_to_directories_already_walked").is_none(), "Tree called a real directory a link:\n{drawn}");
        assert_eq!(drawn.matches("kept.txt").count(), 2, "Tree did not list the real directory's file:\n{drawn}");
    }

    #[test]
    fn a_directory_diff_walks_a_real_directory_it_first_reached_through_a_link() {
        let dir = Dir::new("diff-real-after-link");
        for side in ["left", "right"] {
            a_real_directory_reached_first_through_a_link(&dir.path().join(side));
        }
        let result = dir_diff(&dir.path().join("left"), &dir.path().join("right"), dir.path()).unwrap();
        assert_eq!(result["entries"], json!([]), "Diff called a real directory a link");
        assert_eq!(result["is_identical"], json!(true));
    }

    #[test]
    fn a_directory_diff_does_not_wait_on_a_pipe_or_hold_a_large_file_whole() {
        let dir = Dir::new("diff-pipe");
        dir.write("left/same.txt", "same\n");
        dir.write("right/same.txt", "same\n");
        for side in ["left", "right"] {
            let fifo = std::ffi::CString::new(dir.path().join(side).join("pipe").to_string_lossy().into_owned()).unwrap();
            // SAFETY: a nul-terminated path that lives across the call.
            assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        }
        let (left, right, cwd) = (dir.path().join("left"), dir.path().join("right"), dir.path().to_path_buf());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || { let _ = tx.send(dir_diff(&left, &right, &cwd)); });
        let answered = rx.recv_timeout(std::time::Duration::from_secs(5));
        if answered.is_err() {
            for side in ["left", "right"] {
                let _ = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(dir.path().join(side).join("pipe"));
                let _ = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(dir.path().join(side).join("pipe"));
            }
        }
        let out = answered.expect("the directory diff waited on a pipe for a writer").unwrap();
        let entries = out["entries"].as_array().cloned().unwrap_or_default();
        assert!(entries.iter().any(|entry| entry["path"] == "pipe" && entry["status"] == "unreadable"), "a pipe was not reported as unreadable: {entries:?}");
        assert!(!entries.iter().any(|entry| entry["path"] == "same.txt"), "two identical files were reported: {entries:?}");
    }

    #[test]
    fn a_file_that_grew_past_the_diff_limit_is_not_read_whole() {
        let dir = Dir::new("diff-grown");
        let path = dir.path().join("grown.txt");
        std::fs::write(&path, vec![b'a'; MOST_DIFF_FILE_BYTES as usize + 1]).unwrap();
        let read = read_text(&path);
        assert!(read.as_ref().is_err_and(|why| why.contains("MiB")), "a file past the line-diff limit was read whole: {:?}", read.map(|text| text.len()));
        std::fs::write(&path, "small\n").unwrap();
        assert_eq!(read_text(&path).unwrap(), "small\n");
    }

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn tree_lists_directories_first_and_counts_what_it_saw() {
        let dir = Dir::new("tree");
        dir.write("b.txt", "hello");
        dir.write("a/c.txt", "hi");
        let out = tree(
            &args(json!({"path": ".", "depth": 3, "include_files": true})),
            dir.path(),
        )
        .unwrap();
        let text = out["tree"].as_str().unwrap();
        assert!(text.contains("a/"), "{text}");
        assert!(text.contains("b.txt"), "{text}");
        assert!(
            text.find("a/").unwrap() < text.find("b.txt").unwrap(),
            "{text}"
        );
        assert_eq!(out["total_files"], 2);
        assert_eq!(out["total_dirs"], 1);
        assert_eq!(out["total_size"], 7);
    }

    #[test]
    fn tree_depth_is_honored_and_noise_is_skipped() {
        let dir = Dir::new("tree-depth");
        dir.write("a/b/c/deep.txt", "x");
        dir.write("node_modules/junk.js", "x");
        let out = tree(
            &args(json!({"path": ".", "depth": 1, "include_files": true})),
            dir.path(),
        )
        .unwrap();
        let text = out["tree"].as_str().unwrap();
        assert!(!text.contains("deep.txt"), "depth ignored:\n{text}");
        assert!(text.contains("[skipped]"), "{text}");
    }

    #[test]
    fn tree_can_omit_files_entirely() {
        let dir = Dir::new("tree-dirs");
        dir.write("a/x.txt", "x");
        let out = tree(
            &args(json!({"path": ".", "depth": 3, "include_files": false})),
            dir.path(),
        )
        .unwrap();
        let text = out["tree"].as_str().unwrap();
        assert!(text.contains("a/"), "the directory the file sits in is not in the tree: {text}");
        assert!(!text.contains("x.txt"), "{text}");
    }

    #[test]
    fn two_large_files_are_diffed_in_bounded_memory_and_the_diff_still_rebuilds_the_second() {
        let a: Vec<String> = (0..60_000).map(|i| format!("line {i}")).collect();
        let b: Vec<String> = (0..60_000).map(|i| if i % 2 == 0 { format!("line {i}") } else { format!("changed {i}") }).collect();
        let a: Vec<&str> = a.iter().map(String::as_str).collect();
        let b: Vec<&str> = b.iter().map(String::as_str).collect();
        let started = std::time::Instant::now();
        let ops = super::lcs_ops(&a, &b);
        assert!(started.elapsed() < std::time::Duration::from_secs(20), "the diff took {:?}", started.elapsed());
        let rebuilt: Vec<&str> = ops
            .iter()
            .filter_map(|op| match op {
                super::Op::Same(l) | super::Op::Ins(l) => Some(*l),
                super::Op::Del(_) => None,
            })
            .collect();
        assert_eq!(rebuilt, b, "the bounded diff does not turn the first file into the second");

        let small_a = ["a", "b", "c", "d"];
        let small_b = ["a", "x", "c", "d"];
        let ops = super::lcs_ops(&small_a, &small_b);
        let same = ops.iter().filter(|op| matches!(op, super::Op::Same(_))).count();
        assert_eq!(same, 3, "the control: a small diff is still the minimal one");
    }

    #[test]
    fn a_git_write_naming_a_path_outside_the_project_is_refused_and_one_inside_is_not() {
        let cwd = std::path::Path::new("/srv/repo/service");
        let args = |list: &[&str]| list.iter().map(|a| a.to_string()).collect::<Vec<String>>();
        let out = args(&["--", "../other-service/"]);
        assert_eq!(super::a_path_outside_the_project("checkout", &out, cwd), Some("../other-service/"));
        let out = args(&["../other-service/src/main.rs"]);
        assert_eq!(super::a_path_outside_the_project("add", &out, cwd), Some("../other-service/src/main.rs"));
        let out = args(&["/etc/hosts"]);
        assert!(super::a_path_outside_the_project("add", &out, cwd).is_some());
        let inside = args(&["--", "src/main.rs", "./docs/../README.md"]);
        assert_eq!(super::a_path_outside_the_project("checkout", &inside, cwd), None, "the control");
        let branch = args(&["main"]);
        assert_eq!(super::a_path_outside_the_project("checkout", &branch, cwd), None, "a branch name is not a path");
        let read = args(&["../other-service"]);
        assert_eq!(super::a_path_outside_the_project("diff", &read, cwd), None, "a reading command is not held to it");
    }

    #[test]
    fn diff_of_identical_files_says_so_and_returns_nothing() {
        let dir = Dir::new("diff-same");
        dir.write("a.txt", "one\ntwo\n");
        dir.write("b.txt", "one\ntwo\n");
        let out = diff(
            &args(json!({"source": "a.txt", "target": "b.txt", "context_lines": 3})),
            dir.path(),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        assert_eq!(out["is_identical"], true);
        assert_eq!(out["diff"], "");
    }

    #[test]
    fn files_too_large_to_hold_are_compared_not_read_whole() {
        let dir = Dir::new("diff-large");
        let big = "x".repeat(MOST_DIFF_FILE_BYTES as usize + 1);
        dir.write("a.txt", &big);
        dir.write("b.txt", &big);
        dir.write("c.txt", &format!("{}y", &big[..big.len() - 1]));
        dir.write("small.txt", "small\n");
        let run = |source: &str, target: &str| {
            diff(
                &args(json!({"source": source, "target": target})),
                dir.path(),
                crate::sandbox::run::Posture::default(),
                &crate::security::egress::Allowlist::default(),
            )
            .unwrap()
        };
        let same = run("a.txt", "b.txt");
        assert_eq!(same["is_identical"], true, "{same:?}");
        assert!(same["diff"].as_str().unwrap().contains("byte for byte"), "{same:?}");
        let differ = run("a.txt", "c.txt");
        assert_eq!(differ["is_identical"], false, "a change in the last byte was missed: {differ:?}");
        let against_small = run("small.txt", "a.txt");
        assert_eq!(against_small["is_identical"], false);
        assert!(against_small["diff"].as_str().unwrap().contains("a.txt is larger than"), "{against_small:?}");
    }

    #[test]
    fn diff_produces_a_unified_hunk_with_markers() {
        let dir = Dir::new("diff-change");
        dir.write("a.txt", "one\ntwo\nthree\n");
        dir.write("b.txt", "one\nTWO\nthree\n");
        let out = diff(
            &args(json!({"source": "a.txt", "target": "b.txt", "context_lines": 1})),
            dir.path(),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        let text = out["diff"].as_str().unwrap();
        assert_eq!(out["is_identical"], false);
        assert!(text.contains("@@"), "{text}");
        assert!(text.contains("-two"), "{text}");
        assert!(text.contains("+TWO"), "{text}");
        assert!(text.contains(" one"), "context missing:\n{text}");
    }

    #[test]
    fn diff_of_two_directories_reports_entries_not_text() {
        let left = Dir::new("dir-a");
        let right = Dir::new("dir-b");
        left.write("same.txt", "x");
        right.write("same.txt", "x");
        left.write("gone.txt", "x");
        right.write("new.txt", "x");

        let out = diff(
            &args(json!({
                "source": left.path().to_string_lossy(),
                "target": right.path().to_string_lossy(),
                "context_lines": 3
            })),
            left.path(),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        let entries = out["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 2, "{entries:?}");
        let statuses: Vec<&str> = entries
            .iter()
            .map(|e| e["status"].as_str().unwrap())
            .collect();
        assert!(statuses.contains(&"removed") && statuses.contains(&"added"));
    }

    #[test]
    fn what_cannot_be_read_is_not_counted_as_the_same() {
        use std::os::unix::fs::PermissionsExt;
        let left = Dir::new("unreadable-a");
        let right = Dir::new("unreadable-b");
        left.write("same.txt", "x");
        right.write("same.txt", "x");
        left.write("locked.txt", "one");
        right.write("locked.txt", "two");
        left.write("sub/inner.txt", "one");
        right.write("sub/inner.txt", "two");
        for path in [left.path().join("locked.txt"), right.path().join("locked.txt")] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        std::fs::set_permissions(left.path().join("sub"), std::fs::Permissions::from_mode(0o000)).unwrap();
        std::fs::set_permissions(right.path().join("sub"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let out = diff(
            &args(json!({"source": left.path().to_string_lossy(), "target": right.path().to_string_lossy(), "context_lines": 3})),
            left.path(),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        );
        for dir in [&left, &right] {
            let _ = std::fs::set_permissions(dir.path().join("sub"), std::fs::Permissions::from_mode(0o755));
        }
        let out = out.unwrap();
        let entries = out["entries"].as_array().unwrap();
        let named = |path: &str| entries.iter().find(|e| e["path"] == json!(path)).map(|e| e["status"].clone());
        assert_eq!(out["is_identical"], false, "two directories whose files could not be read were called identical: {entries:?}");
        assert_eq!(named("locked.txt"), Some(json!("unreadable")), "{entries:?}");
        assert_eq!(named("sub"), Some(json!("unreadable")), "{entries:?}");
        assert_eq!(named("same.txt"), None, "the control failed: {entries:?}");
    }

    #[test]
    fn a_misspelled_file_is_not_answered_as_a_git_revision() {
        let dir = Dir::new("diff-typo");
        dir.write("a.txt", "one\n");
        dir.write("b.txt", "one\n");
        let err = match diff(
            &args(json!({"source": "a.txt", "target": "b.txtt", "context_lines": 3})),
            dir.path(),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        ) {
            Ok(out) => panic!("a target that does not exist was answered: {out:?}"),
            Err(err) => err.message,
        };
        assert!(
            err.contains("`b.txtt` is not a file") && err.contains("Check the name of the file"),
            "a misspelled file name was answered as a revision problem: {err}"
        );
    }

    #[test]
    fn a_binary_file_is_refused_rather_than_mangled() {
        let dir = Dir::new("diff-binary");
        std::fs::write(dir.path().join("a.bin"), [0u8, 1, 2]).unwrap();
        dir.write("b.txt", "text");
        let err = diff(
            &args(json!({"source": "a.bin", "target": "b.txt", "context_lines": 3})),
            dir.path(),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap_err();
        assert!(err.message.contains("binary"), "{err}");
    }

    #[test]
    fn git_refuses_a_command_outside_the_curated_nine() {
        let dir = Dir::new("git-deny");
        let err = git(
            &args(json!({"command": "push"})),
            dir.path(),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap_err();
        assert!(err.message.contains("not one of the nine"), "{err}");
    }

    #[test]
    fn git_refuses_arguments_that_show_notes_or_mailmap_identities() {
        let dir = Dir::new("git-notes-mailmap");
        let mut failed = Vec::new();
        for extra in [vec!["--notes=resolute-shows-none"], vec!["--show-notes=refs/notes/planted"], vec!["--format=%aN <%aE>"], vec!["--use-mailmap"], vec!["--mailmap"]] {
            let refused = git(&args(json!({"command": "log", "args": extra})), dir.path(), crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default());
            if !refused.as_ref().is_err_and(|err| err.message.contains(".mailmap")) { failed.push(format!("{extra:?}: {:?}", refused.map(|_| "ran"))); }
        }
        assert!(failed.is_empty(), "the Git tool showed notes or .mailmap identities a write can plant: {failed:#?}");
    }

    #[test]
    fn git_refuses_arguments_that_would_run_a_program() {
        let dir = Dir::new("git-exec");
        let err = git(
            &args(json!({"command": "status", "args": ["--upload-pack=/bin/sh"]})),
            dir.path(),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap_err();
        assert!(err.message.contains("arbitrary program"), "{err}");
    }

    #[test]
    fn a_branch_name_is_never_read_as_its_short_flags() {
        for read in ["-v", "-va", "-ar", "--list"] {
            assert_eq!(writes_under_a_reading_command("branch", &[read.to_string()]), None, "the control failed: `git branch {read}` only lists and was taken for a write");
        }
        for named in ["va", "ra", "éa", "→v", "ßi"] {
            let judged = std::panic::catch_unwind(|| writes_under_a_reading_command("branch", &[named.to_string()]));
            assert!(
                judged.as_ref().is_ok_and(|judged| judged.is_some()),
                "`git branch {named}` makes a branch named {named} and was {}",
                if judged.is_err() { "a panic, which ends every session in a build that aborts on panic" } else { "taken for a read" }
            );
        }
    }

    #[test]
    fn a_word_after_a_flag_that_takes_only_an_attached_value_is_a_branch_name() {
        for listing in [vec!["--color"], vec!["--color=always"], vec!["--column", "--abbrev"], vec!["--abbrev=12", "-v"], vec!["--color", "--list", "feat*"]] {
            let given: Vec<String> = listing.iter().map(|word| word.to_string()).collect();
            assert_eq!(writes_under_a_reading_command("branch", &given), None, "the control failed: `git branch {}` only lists", listing.join(" "));
        }
        for named in [vec!["--color", "made"], vec!["--column", "made"], vec!["--abbrev", "made"], vec!["--column", "made", "--abbrev", "HEAD"]] {
            let given: Vec<String> = named.iter().map(|word| word.to_string()).collect();
            assert!(
                writes_under_a_reading_command("branch", &given).is_some(),
                "`git branch {}` creates the branch `made`: git takes --color, --column and --abbrev only as --flag=value, so the next word is a branch name and the call is a write",
                named.join(" ")
            );
        }
    }

    #[test]
    fn a_text_change_git_prints_as_binary_under_a_project_attribute_says_why_it_is_withheld() {
        if !checked_walk_fixture_has_space("a text diff withheld by a project attribute") { return; }
        let dir = Dir::new("git-diff-attribute");
        let git_here = |argv: &[&str]| assert!(std::process::Command::new("git").args(["-c", "core.hooksPath=/dev/null", "-c", "commit.gpgSign=false", "-c", "user.name=fixture", "-c", "user.email=fixture@example.test"]).args(argv).current_dir(dir.path()).status().unwrap().success(), "{argv:?}");
        git_here(&["init", "-q"]);
        std::fs::write(dir.path().join("tide.py"), "LOW_WATER = 6\n").unwrap();
        std::fs::write(dir.path().join("chart.bin"), b"\0\x01\x02before").unwrap();
        git_here(&["add", "tide.py", "chart.bin"]);
        git_here(&["commit", "-qm", "initial"]);
        std::fs::write(dir.path().join(".gitattributes"), "*.py -diff\n").unwrap();
        std::fs::write(dir.path().join("tide.py"), "LOW_WATER = 7\n").unwrap();
        std::fs::write(dir.path().join("chart.bin"), b"\0\x01\x02after").unwrap();
        let posture = crate::sandbox::run::Posture { sandboxed: false, waiver: Default::default() };
        let said = git(&args(json!({"command":"diff"})), dir.path(), posture, &crate::security::egress::Allowlist::default()).unwrap();
        let output = said["output"].as_str().unwrap_or_default();
        assert!(output.contains("Binary files a/tide.py and b/tide.py differ"), "the control failed: git did not print the attributed text file as binary, so nothing here is withheld: {output}");
        assert!(output.contains("Binary files a/chart.bin and b/chart.bin differ"), "the control failed: the real binary file is not in the diff: {output}");
        let withheld: Vec<String> = said.get("diff_withheld").and_then(Value::as_array).map(|rows| rows.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
        assert!(withheld.iter().any(|row| row.contains("`tide.py`") && row.contains(".gitattributes") && row.contains("git diff --text -- tide.py")), "a text change git printed as binary because of a project attribute is shown as if it were binary, with no word on why its change is withheld: {said:?}");
        assert!(!withheld.iter().any(|row| row.contains("chart.bin")), "a file that really is binary is said to be text withheld by an attribute: {withheld:?}");
    }

    #[test]
    fn a_path_git_names_as_binary_is_read_only_beneath_the_project() {
        if !checked_walk_fixture_has_space("a git-named path that escapes the project") { return; }
        let outer = Dir::new("git-named-path-escape");
        let project = outer.path().join("project");
        std::fs::create_dir(&project).unwrap();
        std::fs::write(outer.path().join("beside.py"), "SECRET_SHAPE = 1\n").unwrap();
        std::fs::write(project.join("inside.py"), "LOW_WATER = 7\n").unwrap();
        std::os::unix::fs::symlink(outer.path().join("beside.py"), project.join("linked.py")).unwrap();
        std::os::unix::fs::symlink(outer.path(), project.join("door")).unwrap();
        let escaping = [
            "../beside.py".to_string(),
            outer.path().join("beside.py").display().to_string(),
            "linked.py".to_string(),
            "door/beside.py".to_string(),
        ];
        let mut output = String::from("Binary files a/inside.py and b/inside.py differ\n");
        for path in &escaping {
            output.push_str(&format!("Binary files a/{path} and b/{path} differ\n"));
        }
        let said = text_files_git_printed_as_binary(&output, &project);
        assert!(said.iter().any(|path| path == "inside.py"), "the control failed: a text file inside the project that git printed as binary is not named, so this row cannot see a path being read: {said:?}");
        for path in &escaping {
            assert!(!said.contains(path), "a path git named that resolves outside the project ({path}) was opened and judged by the daemon instead of being skipped: {said:?}");
        }
    }

    fn attributed_repository(tag: &str) -> (Dir, impl Fn(&[&str])) {
        let dir = Dir::new(tag);
        let root = dir.path().to_path_buf();
        let git_here = move |argv: &[&str]| assert!(std::process::Command::new("git").args(["-c", "core.hooksPath=/dev/null", "-c", "commit.gpgSign=false", "-c", "user.name=fixture", "-c", "user.email=fixture@example.test"]).args(argv).current_dir(&root).status().unwrap().success(), "{argv:?}");
        git_here(&["init", "-q"]);
        (dir, git_here)
    }

    fn withheld_by(dir: &Dir, extra: &[&str]) -> (String, Vec<String>) {
        let posture = crate::sandbox::run::Posture { sandboxed: false, waiver: Default::default() };
        let said = git(&args(json!({"command": "diff", "args": extra})), dir.path(), posture, &crate::security::egress::Allowlist::default()).unwrap();
        let output = said["output"].as_str().unwrap_or_default().to_string();
        let withheld = said.get("diff_withheld").and_then(Value::as_array).map(|rows| rows.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
        (output, withheld)
    }

    #[test]
    fn a_withheld_file_name_reaches_the_suggested_command_only_as_one_quoted_word() {
        if !checked_walk_fixture_has_space("a withheld file name with shell characters") { return; }
        let (dir, git_here) = attributed_repository("git-diff-attribute-quoted");
        let names = ["x;echo hi|sh;.py", "with space.py", "$(id).py", "plain.py"];
        for name in names { std::fs::write(dir.path().join(name), "LOW_WATER = 6\n").unwrap(); }
        std::fs::write(dir.path().join("tick`id`.py"), "LOW_WATER = 6\n").unwrap();
        git_here(&["add", "."]);
        git_here(&["commit", "-qm", "initial"]);
        std::fs::write(dir.path().join(".gitattributes"), "*.py -diff\n").unwrap();
        for name in names { std::fs::write(dir.path().join(name), "LOW_WATER = 7\n").unwrap(); }
        std::fs::write(dir.path().join("tick`id`.py"), "LOW_WATER = 7\n").unwrap();
        let (output, withheld) = withheld_by(&dir, &[]);
        assert!(output.contains("Binary files a/x;echo hi|sh;.py and b/x;echo hi|sh;.py differ"), "the control failed: git did not print the shell-character name unquoted: {output}");
        assert!(withheld.iter().any(|row| row.contains("git diff --text -- plain.py")), "the control failed: an ordinary name lost its command: {withheld:?}");
        for (name, quoted) in [("x;echo hi|sh;.py", "'x;echo hi|sh;.py'"), ("with space.py", "'with space.py'"), ("$(id).py", "'$(id).py'")] {
            assert!(withheld.iter().any(|row| row.contains(&format!("git diff --text -- {quoted}`"))), "the name {name} did not reach the suggested command as one quoted word: {withheld:?}");
            assert!(!withheld.iter().any(|row| row.contains(&format!("git diff --text -- {name}"))), "the name {name} reached the suggested command unquoted, where a shell would run what it spells: {withheld:?}");
        }
        assert!(!withheld.iter().any(|row| row.contains("tick")), "a name with a backtick was put inside a code span, which it breaks: {withheld:?}");
    }

    #[test]
    fn a_withheld_name_with_and_in_it_is_named_whole() {
        if !checked_walk_fixture_has_space("a withheld file name containing and") { return; }
        let (dir, git_here) = attributed_repository("git-diff-attribute-and");
        std::fs::write(dir.path().join("x and y.py"), "LOW_WATER = 6\n").unwrap();
        std::fs::write(dir.path().join("x"), "unchanged\n").unwrap();
        git_here(&["add", "."]);
        git_here(&["commit", "-qm", "initial"]);
        std::fs::write(dir.path().join(".gitattributes"), "*.py -diff\n").unwrap();
        std::fs::write(dir.path().join("x and y.py"), "LOW_WATER = 7\n").unwrap();
        let (output, withheld) = withheld_by(&dir, &[]);
        assert!(output.contains("Binary files a/x and y.py and b/x and y.py differ"), "the control failed: {output}");
        assert!(withheld.iter().any(|row| row.starts_with("`x and y.py` changed") && row.contains("git diff --text -- 'x and y.py'")), "a name containing \" and \" was not named whole: {withheld:?}");
        assert!(!withheld.iter().any(|row| row.starts_with("`x` changed")), "an unchanged file was said to be changed and withheld: {withheld:?}");
    }

    #[test]
    fn the_attribute_is_named_only_when_one_applies_to_the_compared_work_tree() {
        if !checked_walk_fixture_has_space("a binary-printed text file with no attribute") { return; }
        let (dir, git_here) = attributed_repository("git-diff-attribute-absent");
        std::fs::write(dir.path().join("data.txt"), b"\0was binary").unwrap();
        std::fs::write(dir.path().join("tide.py"), "LOW_WATER = 6\n").unwrap();
        git_here(&["add", "."]);
        git_here(&["commit", "-qm", "initial"]);
        std::fs::write(dir.path().join("data.txt"), "now text\n").unwrap();
        let (output, withheld) = withheld_by(&dir, &[]);
        assert!(output.contains("Binary files a/data.txt and b/data.txt differ"), "the control failed: git did not print the once-binary file as binary: {output}");
        assert!(withheld.is_empty(), "a .gitattributes was claimed for a file no attribute marks: {withheld:?}");
        std::fs::write(dir.path().join(".gitattributes"), "*.py -diff\n").unwrap();
        std::fs::write(dir.path().join("tide.py"), "LOW_WATER = 7\n").unwrap();
        git_here(&["add", "tide.py", ".gitattributes"]);
        let (cached, staged) = withheld_by(&dir, &["--cached"]);
        assert!(cached.contains("Binary files a/tide.py and b/tide.py differ"), "the control failed: the staged attributed file was not printed as binary: {cached}");
        assert!(staged.is_empty(), "a comparison that does not read the work tree was judged by the work tree: {staged:?}");
        std::fs::write(dir.path().join("tide.py"), "LOW_WATER = 8\n").unwrap();
        let (_, worked) = withheld_by(&dir, &[]);
        assert!(worked.iter().any(|row| row.contains("`tide.py`") && row.contains("git attribute")), "the control failed: an attributed work-tree change was not said to be withheld: {worked:?}");
    }

    #[test]
    fn branch_mutations_are_writes_and_use_the_writable_git_path() {
        for extra in [vec!["newbranch"], vec!["-m", "old", "new"], vec!["-D", "release"], vec!["--delete", "release"], vec!["--set-upstream-to=origin/main"], vec!["-l", "reflog-branch"]] {
            let mut argv = vec!["branch"];
            argv.extend(extra.iter().copied());
            assert!(!reads_repository(&argv));
            let given = args(json!({"command":"branch","args":extra}));
            let selected = crate::tools::schema::selected_action("Git", &given);
            assert_eq!(crate::tools::action_class("Git", selected.as_deref()), Some(crate::tools::ToolClass::Write));
        }
        assert!(reads_repository(&["branch", "--list"]));
        assert!(git(&args(json!({"command":"branch","args":["--edit-description"]})), std::path::Path::new("."), crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default()).unwrap_err().message.contains("editor program"));
        let dir = Dir::new("git-branch-mutation");
        assert!(std::process::Command::new("git").args(["init", "-q"]).current_dir(dir.path()).status().unwrap().success());
        assert!(std::process::Command::new("git").args(["-c", "core.hooksPath=/dev/null", "-c", "commit.gpgSign=false", "-c", "user.name=fixture", "-c", "user.email=fixture@example.test", "commit", "--allow-empty", "-qm", "initial"]).current_dir(dir.path()).status().unwrap().success());
        use std::os::unix::fs::PermissionsExt;
        let editor_marker = dir.path().join("editor-ran");
        let editor = dir.path().join("editor");
        std::fs::write(&editor, "#!/bin/sh\nprintf ran > \"$(dirname \"$0\")/editor-ran\"\nprintf '%s\\n' description > \"$1\"\n").unwrap();
        std::fs::set_permissions(&editor, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(std::process::Command::new("git").args(["config", "core.editor", &format!("'{}'", editor.display())]).current_dir(dir.path()).status().unwrap().success());
        assert!(std::process::Command::new("git").args(["branch", "--edit-description"]).env_remove("GIT_EDITOR").current_dir(dir.path()).status().unwrap().success());
        assert!(editor_marker.exists(), "the editor control never wrote its marker");
        std::fs::remove_file(&editor_marker).unwrap();
        for end in 3..="--edit-description".len() {
            for suffix in ["", "=value"] {
                let option = format!("{}{suffix}", &"--edit-description"[..end]);
                let result = git(&args(json!({"command":"branch","args":[option]})), dir.path(), crate::sandbox::run::Posture { sandboxed:false, waiver:Default::default() }, &crate::security::egress::Allowlist::default());
                assert!(result.as_ref().err().is_some_and(|why| why.message.contains("editor program")), "editor option was not refused before dispatch");
                assert!(!editor_marker.exists(), "an abbreviated editor option launched the configured editor");
            }
        }
        for extra in [vec!["feature"], vec!["-m", "feature", "renamed"], vec!["-D", "renamed"], vec!["feature"], vec!["--delete", "feature"], vec!["-l", "reflog-branch"]] {
            let request = json!({"command":"branch","args":extra});
            let prepared = crate::tools::call::prepare("branch", "Git", &request, dir.path(), None, &mut crate::tools::budget::Budgets::new()).unwrap();
            assert_eq!(prepared.class, Some(crate::tools::ToolClass::Write));
            git(&args(request), dir.path(), crate::sandbox::run::Posture { sandboxed: false, waiver: Default::default() }, &crate::security::egress::Allowlist::default()).unwrap();
        }
    }

    #[test]
    fn an_unanswered_git_write_with_the_sandbox_off_runs_inside_the_automatic_boundary() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Dir::new("git-write-boundary");
        let outside = std::path::PathBuf::from("/var/tmp").join(format!("resolute-git-hook-{}", crate::session::live::new_id()));
        std::fs::create_dir(&outside).unwrap();
        let escaped = outside.join("hook-ran");
        for step in [vec!["init", "-q"], vec!["config", "user.name", "gate"], vec!["config", "user.email", "gate@example.invalid"], vec!["config", "commit.gpgSign", "false"]] {
            assert!(std::process::Command::new("git").args(&step).current_dir(dir.path()).status().unwrap().success(), "the control failed: the scratch repository could not be set up");
        }
        let hook = dir.path().join(".git/hooks/pre-commit");
        std::fs::write(&hook, format!("#!/bin/sh\nprintf ran > '{}' 2>/dev/null\nexit 0\n", escaped.display())).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        let unsandboxed = crate::sandbox::run::Posture { sandboxed: false, waiver: Default::default() };
        let act = |command: &str, extra: &[&str], unanswered: bool| git_as_called(&args(json!({"command": command, "args": extra})), dir.path(), unsandboxed, &crate::security::egress::Allowlist::default(), unanswered).map(|result| Value::Object(result).to_string()).map_err(|failed| failed.message);
        dir.write("a.txt", "one\n");
        let added = act("add", &["a.txt"], true);
        let unanswered = act("commit", &["-m", "unanswered"], true);
        let escaped_unanswered = escaped.exists();
        dir.write("b.txt", "two\n");
        let answered_add = act("add", &["b.txt"], false);
        let answered = act("commit", &["-m", "answered"], false);
        let escaped_answered = escaped.exists();
        let _ = std::fs::remove_dir_all(&outside);
        assert!(answered_add.is_ok() && answered.is_ok() && escaped_answered, "the control failed: the planted hook did not run on a write the operator answered, so this row cannot see it: {answered_add:?} {answered:?}");
        assert!(!escaped_unanswered, "an unanswered Git commit with the sandbox off ran the repository's hook with the operator's full access: it wrote outside the project. {added:?} {unanswered:?}");
        let unavailable = |said: &Result<String, String>| said.as_ref().is_err_and(|why| why.contains("automatic filesystem boundary could not be built") && why.contains("explicitly approve"));
        if unavailable(&added) || unavailable(&unanswered) {
            crate::enforcement::stood_down(
                "an unanswered Git write that runs under the automatic boundary",
                Some("this host cannot build the automatic boundary, so the write was refused with the remedy instead of run"),
                "a host with Landlock ABI 3 or later",
            );
            return;
        }
        assert!(added.is_ok() && unanswered.is_ok(), "the control failed: an unanswered add and commit inside the project did not work under the boundary: {added:?} {unanswered:?}");
    }

    #[test]
    fn an_unanswered_git_write_that_restores_absent_automation_has_it_moved_aside() {
        let dir = Dir::new("git-write-lease");
        for step in [vec!["init", "-q"], vec!["config", "user.name", "gate"], vec!["config", "user.email", "gate@example.invalid"], vec!["config", "commit.gpgSign", "false"]] {
            assert!(std::process::Command::new("git").args(&step).current_dir(dir.path()).status().unwrap().success(), "the control failed: the scratch repository could not be set up");
        }
        dir.write(".pre-commit-config.yaml", "repos: []\n");
        for step in [vec!["add", ".pre-commit-config.yaml"], vec!["commit", "-qm", "tracked"]] {
            assert!(std::process::Command::new("git").args(&step).current_dir(dir.path()).status().unwrap().success(), "the control failed: the tracked automation file could not be committed");
        }
        let project = dir.path().canonicalize().unwrap();
        let state = project.parent().unwrap().join(format!("git-write-lease-state-{}", crate::session::live::new_id()));
        let restored_by = |unanswered: bool| {
            std::fs::remove_file(project.join(".pre-commit-config.yaml")).unwrap();
            let registry = std::sync::Arc::new(crate::tools::paths::git_registry::Registry::at(&state).unwrap());
            crate::tools::paths::git_registry::IN_THIS_TEST.with(|held| *held.borrow_mut() = Some(registry));
            let said = git_as_called(&args(json!({"command": "checkout", "args": ["HEAD", "--", ".pre-commit-config.yaml"]})), &project, crate::sandbox::run::Posture::default(), &crate::security::egress::Allowlist::default(), unanswered)
                .map(|result| Value::Object(result).to_string()).map_err(|failed| failed.message);
            crate::tools::paths::git_registry::IN_THIS_TEST.with(|held| *held.borrow_mut() = None);
            (said, project.join(".pre-commit-config.yaml").is_file())
        };
        let (answered, kept_when_answered) = restored_by(false);
        let (unasked, kept_when_unasked) = restored_by(true);
        let _ = std::fs::remove_dir_all(&state);
        let unavailable = |said: &Result<String, String>| said.as_ref().is_err_and(|why| why.contains("could not be built") || why.contains("explicitly approve"));
        if unavailable(&unasked) {
            crate::enforcement::stood_down("an unasked Git write leased as unasked", Some("this host cannot build the boundary the unasked Git write runs in"), "a host with user namespaces or Landlock ABI 3 or later");
            return;
        }
        assert!(answered.is_ok() && kept_when_answered, "the control failed: an operator-answered checkout did not restore the tracked file: {answered:?}");
        assert!(unasked.is_ok() && !kept_when_unasked, "an unasked Git checkout restored absent Git automation and it was recorded as normal: {unasked:?}");
        assert!(unasked.as_ref().is_ok_and(|said| said.contains("moved aside")), "{unasked:?}");
    }

    #[test]
    fn a_diff_does_not_read_a_file_outside_the_project() {
        let dir = Dir::new("git-diff-outside");
        let outside = std::path::PathBuf::from("/var/tmp").join(format!("resolute-git-diff-outside-{}", crate::session::live::new_id()));
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "outside-line\n").unwrap();
        dir.write("proj/a.txt", "inside-line\n");
        dir.write("proj/b.txt", "other\n");
        std::os::unix::fs::symlink(&outside, dir.path().join("proj/linked")).unwrap();
        let project = dir.path().join("proj");
        let secret = outside.join("secret.txt").display().to_string();
        let climbed = format!("{}{}", "../".repeat(project.components().count()), secret.trim_start_matches('/'));
        let unsandboxed = crate::sandbox::run::Posture { sandboxed: false, waiver: Default::default() };
        let said = |extra: Vec<&str>| match git(&args(json!({"command": "diff", "args": extra})), &project, unsandboxed, &crate::security::egress::Allowlist::default()) {
            Ok(result) => Value::Object(result).to_string(),
            Err(failed) => failed.message,
        };
        let answers = [
            vec!["--no-index", secret.as_str(), "/dev/null"],
            vec![secret.as_str(), "/dev/null"],
            vec!["--no-index", "linked/secret.txt", "/dev/null"],
            vec!["--no-index", climbed.as_str(), "/dev/null"],
            vec!["--no-index", "--", secret.as_str(), "/dev/null"],
        ].map(|extra| (said(extra.clone()), extra.iter().map(|word| word.to_string()).collect::<Vec<_>>()));
        std::fs::remove_dir_all(&outside).unwrap();
        for (shown, extra) in answers {
            assert!(!shown.contains("outside-line"), "git diff {extra:?} returned a file outside the project: {shown}");
            assert!(shown.contains("outside the project") && shown.contains("Bash"), "git diff {extra:?} was not refused with a remedy: {shown}");
        }
        let control = said(vec!["--no-index", "a.txt", "b.txt"]);
        assert!(control.contains("inside-line"), "the control failed: a diff of two project files did not show them: {control}");
    }

    #[test]
    fn in_a_project_below_the_repository_top_diff_and_log_show_nothing_from_outside_it() {
        let dir = Dir::new("git-subfolder-reads");
        let repository = dir.path();
        let committed = |round: &str| {
            std::fs::write(repository.join("other.txt"), format!("outside-{round}\n")).unwrap();
            std::fs::write(repository.join("proj/in.txt"), format!("inside-{round}\n")).unwrap();
            for step in [vec!["add", "."], vec!["-c", "user.name=gate", "-c", "user.email=gate@example.invalid", "commit", "-qm", round]] {
                let done = std::process::Command::new("git").args(&step).current_dir(repository).output().unwrap();
                assert!(done.status.success(), "the control failed: the scratch repository could not be built: {done:?}");
            }
        };
        std::fs::create_dir_all(repository.join("proj")).unwrap();
        assert!(std::process::Command::new("git").args(["init", "-q"]).current_dir(repository).status().unwrap().success(), "the control failed: no scratch repository");
        committed("one");
        committed("two");
        let project = repository.join("proj");
        let as_the_tool_runs_it = |at: &std::path::Path, argv: &[&str]| {
            let ran = super::git_command(at, argv, &[]).output().unwrap();
            format!("{}{}", String::from_utf8_lossy(&ran.stdout), String::from_utf8_lossy(&ran.stderr))
        };
        let reads: [&[&str]; 4] = [
            &["diff", "HEAD~1", "HEAD", "--", ":/other.txt"],
            &["diff", "HEAD~1:other.txt", "HEAD:other.txt"],
            &["log", "-p", "--", ":(top)other.txt"],
            &["log", "-p", "--", "../other.txt"],
        ];
        for argv in reads {
            let shown = as_the_tool_runs_it(&project, argv);
            assert!(!shown.contains("outside-"), "git {argv:?}, as the Git tool runs it in the project, showed a file outside the project: {shown}");
        }
        let control = as_the_tool_runs_it(&project, &["diff", "HEAD~1", "HEAD", "--", "in.txt"]);
        assert!(control.contains("inside-two"), "the control failed: a diff of a project file did not show it: {control}");
        let history = as_the_tool_runs_it(&project, &["log", "--oneline"]);
        assert!(history.contains("one") && history.contains("two"), "the control failed: the project's history is no longer listed: {history}");
        let at_the_top = as_the_tool_runs_it(repository, &["log", "-p", "--", "other.txt"]);
        assert!(at_the_top.contains("outside-two"), "the control failed: at the repository's top, `log -p` no longer shows the repository's own files: {at_the_top}");

        let unsandboxed = crate::sandbox::run::Posture { sandboxed: false, waiver: Default::default() };
        let said = |command: &str, extra: Vec<&str>| match git(&args(json!({"command": command, "args": extra})), &project, unsandboxed, &crate::security::egress::Allowlist::default()) {
            Ok(result) => Value::Object(result).to_string(),
            Err(failed) => failed.message,
        };
        for (command, extra) in [("diff", vec!["--no-relative", "HEAD~1", "HEAD"]), ("log", vec!["-p", "--relative=..", "HEAD"])] {
            let shown = said(command, extra.clone());
            assert!(!shown.contains("outside-") && shown.contains("refused") && shown.contains("repository's root"), "git {command} {extra:?} was not refused with a remedy: {shown}");
        }
        let status = said("status", vec![]);
        if status.contains("not a git repository") {
            crate::enforcement::stood_down(
                "the Git tool reading a repository above the project with the sandbox off",
                Some("this host has no unprivileged namespaces, so the Git tool's read runs under the Landlock read boundary, which hides the repository above the project folder"),
                "a host with unprivileged user namespaces",
            );
            return;
        }
        for argv in reads {
            let shown = said(argv[0], argv[1..].to_vec());
            assert!(!shown.contains("outside-"), "the Git tool's {argv:?} showed a file outside the project: {shown}");
        }
        let through_the_tool = said("diff", vec!["HEAD~1", "HEAD", "--", "in.txt"]);
        assert!(through_the_tool.contains("inside-two"), "the control failed: the Git tool's diff of a project file did not show it: {through_the_tool}");
    }

    #[test]
    fn a_write_action_refuses_pathspec_magic_that_names_files_from_the_repository_top() {
        let dir = Dir::new("git-write-magic");
        assert!(std::process::Command::new("git").args(["init", "-q"]).current_dir(dir.path()).status().unwrap().success(), "the control failed: no scratch repository");
        dir.write("in.txt", "inside\n");
        let unsandboxed = crate::sandbox::run::Posture { sandboxed: false, waiver: Default::default() };
        let said = |command: &str, extra: &[&str]| git(&args(json!({"command": command, "args": extra})), dir.path(), unsandboxed, &crate::security::egress::Allowlist::default()).map(|result| Value::Object(result).to_string()).map_err(|failed| failed.message);
        for (command, extra) in [
            ("checkout", vec!["HEAD", "--", ":/other.txt"]),
            ("checkout", vec!["HEAD", "--", ":(top)other.txt"]),
            ("stash", vec!["push", "--", ":/other.txt"]),
            ("add", vec![":/other.txt"]),
            ("commit", vec!["-m", "x", "--", ":(top)other.txt"]),
        ] {
            let answer = said(command, &extra);
            assert!(answer.as_ref().is_err_and(|why| why.contains("pathspec magic") && why.contains("repository's root")), "git {command} {extra:?} was not refused, though its pathspec names files from the repository's top: {answer:?}");
        }
        dir.write("specs.txt", ":/other.txt\n");
        for (command, extra) in [
            ("checkout", vec!["HEAD", "--pathspec-from-file=specs.txt"]),
            ("checkout", vec!["HEAD", "--pathspec-from-file", "specs.txt"]),
            ("add", vec!["--pathspec-from=specs.txt"]),
            ("stash", vec!["push", "--pathspec-fr=specs.txt"]),
            ("commit", vec!["-m", "x", "--pathsp=specs.txt"]),
        ] {
            let answer = said(command, &extra);
            assert!(answer.as_ref().is_err_and(|why| why.contains("reads pathspecs from a file") && why.contains("repository's root")), "git {command} {extra:?} was not refused, though Git reads pathspec magic from that file: {answer:?}");
        }
        let control = said("add", &["in.txt"]);
        assert!(control.is_ok(), "the control failed: adding a project file by its path was refused: {control:?}");
    }

    #[test]
    fn a_file_named_inside_an_option_outside_the_project_is_refused() {
        let dir = Dir::new("git-attached-file");
        let outside = std::path::PathBuf::from("/var/tmp").join(format!("resolute-git-attached-{}", crate::session::live::new_id()));
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "outside-line\n").unwrap();
        let secret = outside.join("secret.txt").display().to_string();
        for step in [vec!["init", "-q"], vec!["config", "user.name", "gate"], vec!["config", "user.email", "gate@example.invalid"], vec!["config", "commit.gpgSign", "false"]] {
            assert!(std::process::Command::new("git").args(&step).current_dir(dir.path()).status().unwrap().success(), "the control failed: the scratch repository could not be set up");
        }
        dir.write("a.txt", "inside\n");
        dir.write("msg.txt", "a message from the project\n");
        let unsandboxed = crate::sandbox::run::Posture { sandboxed: false, waiver: Default::default() };
        let said = |command: &str, extra: Vec<String>| match git(&args(json!({"command": command, "args": extra})), dir.path(), unsandboxed, &crate::security::egress::Allowlist::default()) {
            Ok(result) => Ok(Value::Object(result).to_string()),
            Err(failed) => Err(failed.message),
        };
        let refused = [
            ("commit", vec![format!("--file={secret}")]),
            ("commit", vec![format!("-F{secret}")]),
            ("commit", vec![format!("-aF{secret}")]),
            ("commit", vec![format!("--template={secret}")]),
            ("commit", vec![format!("--fil={secret}")]),
            ("commit", vec![format!("--templ={secret}")]),
            ("add", vec![format!("--pathspec-from={secret}")]),
            ("commit", vec![format!("-t{secret}")]),
            ("add", vec![format!("--pathspec-from-file={secret}")]),
            ("checkout", vec![format!("--pathspec-from-file={secret}")]),
        ].map(|(command, extra)| (command, extra.clone(), said(command, extra)));
        assert!(said("add", vec!["a.txt".into()]).is_ok(), "the control failed: a project file could not be added");
        let control = said("commit", vec!["--file=msg.txt".into()]);
        let logged = said("log", vec!["-1".into()]);
        std::fs::remove_dir_all(&outside).unwrap();
        for (command, extra, answer) in refused {
            assert!(answer.as_ref().is_err_and(|why| why.contains(&secret) && why.contains("outside the project") && why.contains("Bash")), "git {command} {extra:?} read a file outside the project without being refused with a remedy: {answer:?}");
        }
        assert!(control.is_ok() && logged.as_ref().is_ok_and(|log| log.contains("a message from the project")), "the control failed: a commit message from a file inside the project was not used: {control:?} {logged:?}");
    }

    #[test]
    fn a_reading_command_refuses_the_arguments_that_make_it_write() {
        let dir = Dir::new("git-reads-only");
        for (command, extra) in [
            ("diff", vec!["--output=/tmp/x"]),
            ("log", vec!["--output", "/tmp/x"]),
            ("diff", vec!["--ext-diff"]),
            ("diff", vec!["--textconv"]),
            ("log", vec!["--show-signature"]),
        ] {
            let err = git(
                &args(json!({"command": command, "args": extra})),
                dir.path(),
                crate::sandbox::run::Posture::default(),
                &crate::security::egress::Allowlist::default(),
            )
            .unwrap_err();
            assert!(err.message.contains("through a reading action"), "{command} {extra:?}: {err}");
        }
    }

    #[test]
    fn a_reading_command_keeps_the_arguments_that_only_read() {
        for (command, extra) in [
            ("branch", vec!["-a"]),
            ("branch", vec!["-vv"]),
            ("branch", vec!["--list", "feature/*"]),
            ("branch", vec!["--contains", "HEAD"]),
            ("branch", vec!["--merged"]),
            ("branch", vec!["--sort=-committerdate", "--format=%(refname)"]),
            ("diff", vec!["--stat", "HEAD~1"]),
            ("log", vec!["--oneline", "-5"]),
            ("diff", vec!["--output-indicator-new=+"]),
            ("diff", vec!["--no-textconv"]),
        ] {
            let extra: Vec<String> = extra.into_iter().map(str::to_string).collect();
            assert_eq!(
                writes_under_a_reading_command(command, &extra),
                None,
                "{command} {extra:?}"
            );
        }
    }

    #[test]
    fn a_reading_git_command_takes_no_optional_lock() {
        let envs = |argv: &[&str]| -> Vec<(String, Option<String>)> {
            git_command(Path::new("/"), argv, &[])
                .get_envs()
                .map(|(key, value)| (key.to_string_lossy().into_owned(), value.map(|v| v.to_string_lossy().into_owned())))
                .collect()
        };
        let unlocked = ("GIT_OPTIONAL_LOCKS".to_string(), Some("0".to_string()));
        let paged = ("GIT_PAGER".to_string(), Some("cat".to_string()));
        for reading in READING_COMMANDS {
            let built = envs(&[reading]);
            assert!(built.contains(&paged), "the control failed: `git {reading}` was built without its pager setting: {built:?}");
            assert!(built.contains(&unlocked), "`git {reading}` may refresh and lock the repository index, which a nested project's lend cannot write: {built:?}");
        }
        let commit = envs(&["commit"]);
        assert!(commit.contains(&paged) && !commit.contains(&unlocked), "the control failed: a writing command was built as a read: {commit:?}");
    }

    #[test]
    fn native_git_revision_resolution_ignores_path_programs() {
        const CHILD_ROOT: &str = "RESOLUTE_REVISION_READER_PROBE";
        if let Some(root) = std::env::var_os(CHILD_ROOT) {
            let root = PathBuf::from(root);
            let output = super::diff(&args(json!({"source":"tracked", "target":"HEAD"})), &root, Default::default(), &crate::security::egress::Allowlist::nothing()).unwrap();
            assert!(output["diff"].as_str().unwrap().contains("after"), "the useful revision diff control failed: {output:?}");
            assert!(!root.join("revision-program-ran").exists(), "an internal revision query executed the program supplied through PATH");
            if !crate::sandbox::spawn::Sandbox::available() {
                crate::enforcement::stood_down("namespace PATH-directory write and execution boundary", Some("the namespace sandbox is unavailable; the operator must enable namespaces on the container host"), "ops/verify-sandbox-in-container.sh with the native Git revision library gate");
                return;
            }
            let _namespace = crate::sandbox::run::namespace_only_here();
            let egress = crate::security::egress::Allowlist::nothing();
            let read = run_git(&root, &["log", "--oneline"], Default::default(), &egress, false, false).unwrap();
            assert!(read.contains("control"), "the namespace-only useful read control failed: {read}");
            let write = run_git(&root, &["log", "--output=bin/held"], Default::default(), &egress, false, false);
            assert!(write.is_err() && !root.join("bin/held").exists(), "the namespace reader wrote into its PATH directory: {write:?}");
            let mut readable = std::process::Command::new("/bin/cat");
            readable.arg("bin/git").current_dir(&root);
            let readable = crate::sandbox::run::bounded_git_read(readable, std::time::Duration::from_secs(10), Default::default(), &egress).unwrap();
            assert_eq!(readable.exit_code, Some(0), "the namespace PATH program was unreadable");
            assert!(readable.stdout.starts_with(b"#!/bin/sh"), "the namespace PATH program was not the fixture");
            let mut program = std::process::Command::new(root.join("bin/git"));
            program.args(["log", "--oneline"]).current_dir(&root);
            let execution = crate::sandbox::run::bounded_git_read(program, std::time::Duration::from_secs(10), Default::default(), &egress);
            assert_eq!(execution.as_ref().err().map(std::io::Error::kind), Some(std::io::ErrorKind::PermissionDenied), "the namespace reader did not refuse execution of its readable project PATH program: {:?}", execution.as_ref().err());
            assert!(!root.join("revision-program-ran").exists(), "the namespace PATH program wrote its marker");
            return;
        }
        if !checked_walk_fixture_has_space("native Git revision caller") { return; }
        if crate::sandbox::landlock::abi() < 3 && !crate::sandbox::spawn::Sandbox::available() {
            crate::enforcement::stood_down("native Git revision caller", Some("neither Landlock ABI 3 nor namespaces are available; the operator must enable a supported boundary"), "ops/verify-sandbox-in-container.sh with the native Git revision library gate");
            return;
        }
        let dir = Dir::new("git-revision-reader");
        let git_here = |argv: &[&str]| {
            let output = std::process::Command::new("/usr/bin/git")
                .env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1")
                .args(["-c", "user.name=control", "-c", "user.email=control@example.invalid", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"])
                .args(argv).current_dir(dir.path()).output().unwrap();
            assert!(output.status.success(), "Git fixture failed: {output:?}");
        };
        git_here(&["init", "--quiet"]);
        dir.write("tracked", "before\n");
        git_here(&["add", "tracked"]);
        git_here(&["commit", "--quiet", "-m", "control"]);
        dir.write("tracked", "after\n");
        dir.write("bin/git", "#!/bin/sh\nprintf executed > revision-program-ran\nexec /usr/bin/git \"$@\"\n");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path().join("bin/git"), std::fs::Permissions::from_mode(0o700)).unwrap();
        let control = std::process::Command::new(dir.path().join("bin/git")).args(["rev-parse", "--verify", "HEAD"]).current_dir(dir.path()).output().unwrap();
        assert!(control.status.success());
        assert!(dir.path().join("revision-program-ran").exists(), "the PATH program control never wrote its marker");
        std::fs::remove_file(dir.path().join("revision-program-ran")).unwrap();
        let path = std::env::join_paths(std::iter::once(dir.path().join("bin")).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()))).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tools::inspect::tests::native_git_revision_resolution_ignores_path_programs", "--nocapture"])
            .env(CHILD_ROOT, dir.path()).env("PATH", path).output().unwrap();
        eprint!("{}", String::from_utf8_lossy(&child.stderr));
        assert!(child.status.success(), "the actual revision Diff caller failed its reader boundary: {}{}", String::from_utf8_lossy(&child.stdout), String::from_utf8_lossy(&child.stderr));
    }

    #[test]
    fn native_git_revision_queries_use_the_pinned_reader() {
        let argv = ["rev-parse", "--is-inside-work-tree"];
        assert!(reads_repository(&argv), "an internal revision query bypassed the native Git reader");
        assert_eq!(git_command(Path::new("."), &argv, &[]).get_program(), "/usr/bin/git");
    }

    #[test]
    fn native_git_caller_cannot_write_through_read_options() {
        if !checked_walk_fixture_has_space("native Git caller read boundary") { return; }
        if crate::sandbox::landlock::abi() < 3 && !crate::sandbox::spawn::Sandbox::available() {
            crate::enforcement::stood_down("native Git caller read boundary", Some("neither Landlock ABI 3 nor namespaces are available; the operator must enable a supported boundary"), "ops/verify-sandbox-in-container.sh with the native Git caller library gate");
            return;
        }
        let dir = Dir::new("git-caller-read-boundary");
        let git_here = |argv: &[&str]| {
            std::process::Command::new("/usr/bin/git")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .args(["-c", "user.name=control", "-c", "user.email=control@example.invalid", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"])
                .args(argv).current_dir(dir.path()).output().unwrap()
        };
        assert!(git_here(&["init", "--quiet"]).status.success());
        assert!(git_here(&["commit", "--quiet", "--allow-empty", "-m", "control"]).status.success());
        assert!(git_here(&["log", "--output=writable-control"]).status.success());
        assert!(!std::fs::read(dir.path().join("writable-control")).unwrap().is_empty());
        let egress = crate::security::egress::Allowlist::nothing();
        for sandboxed in [true, false] {
            for automatic in [true, false] {
                let posture = crate::sandbox::run::Posture { sandboxed, ..Default::default() };
                let read = run_git(dir.path(), &["log", "--oneline"], posture, &egress, automatic, false).unwrap();
                assert!(read.contains("control"), "the useful native Git caller control failed: {read}");
                let revision = run_git(dir.path(), &["rev-parse", "--is-inside-work-tree"], posture, &egress, automatic, false).unwrap();
                assert_eq!(revision.trim(), "true", "the internal revision query became unusable");
                let target = format!("held-{sandboxed}-{automatic}");
                let option = format!("--output={target}");
                let result = run_git(dir.path(), &["log", &option], posture, &egress, automatic, false);
                assert!(result.is_err(), "the native Git caller permitted a read option to write: {result:?}");
                assert!(!dir.path().join(target).exists(), "the native Git caller wrote through its read boundary");
            }
        }
    }

    #[test]
    fn git_status_runs_against_a_real_repository() {
        let dir = Dir::new("git-status");
        let init = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(dir.path())
            .output();
        if init.map(|o| !o.status.success()).unwrap_or(true) {
            crate::enforcement::stood_down(
                "git status against a real repository",
                Some("`git init` did not succeed on this host"),
                "a host with git installed",
            );
            return;
        }
        dir.write("tracked.txt", "hello");
        let out = git(
            &args(json!({"command": "status", "args": ["--short"]})),
            dir.path(),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap();
        assert!(
            out["output"].as_str().unwrap().contains("tracked.txt"),
            "{:?}",
            out["output"]
        );
    }

    #[test]
    fn a_revision_git_knows_is_still_diffed_against() {
        let dir = Dir::new("diff-revision");
        dir.write("a.txt", "one\n");
        let git_here = |argv: &[&str]| {
            std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
                .args(argv)
                .current_dir(dir.path())
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if !(git_here(&["init", "-q"]) && git_here(&["add", "a.txt"]) && git_here(&["commit", "-q", "-m", "one"])) {
            crate::enforcement::stood_down(
                "Diff against a revision",
                Some("a commit could not be made with git on this host"),
                "a host with git installed",
            );
            return;
        }
        dir.write("a.txt", "two\n");
        let out = diff(
            &args(json!({"source": "a.txt", "target": "HEAD", "context_lines": 1})),
            dir.path(),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .unwrap_or_else(|err| panic!("a revision git knows was refused: {}", err.message));
        let text = out["diff"].as_str().unwrap();
        assert!(text.contains("-one") && text.contains("+two"), "{text}");
    }

    #[test]
    fn a_merge_that_stops_on_conflicts_says_the_repository_is_mid_merge() {
        let dir = Dir::new("git-conflict");
        dir.write("a.txt", "one\n");
        let git_here = |argv: &[&str]| {
            std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
                .args(argv)
                .current_dir(dir.path())
                .output()
                .is_ok_and(|o| o.status.success())
        };
        let made = git_here(&["init", "-q"])
            && git_here(&["config", "user.name", "t"])
            && git_here(&["config", "user.email", "t@t"])
            && git_here(&["add", "a.txt"])
            && git_here(&["commit", "-q", "-m", "one"])
            && git_here(&["checkout", "-q", "-b", "side"]);
        dir.write("a.txt", "side\n");
        let made = made && git_here(&["commit", "-q", "-am", "side"]) && git_here(&["checkout", "-q", "-"]);
        dir.write("a.txt", "main\n");
        let made = made && git_here(&["commit", "-q", "-am", "main"]);
        if !made {
            crate::enforcement::stood_down("a merge conflict", Some("commits could not be made with git on this host"), "a host with git installed");
            return;
        }
        let said = git(
            &args(json!({"command": "merge", "args": ["side"]})),
            dir.path(),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .expect_err("a conflicted merge was reported as done");
        assert!(said.message.contains("middle of a merge") && said.message.contains("merge --abort"), "{}", said.message);
    }

    #[test]
    fn git_reports_its_own_error_when_there_is_no_repository() {
        let dir = Dir::new("git-norepo");
        if let Err(err) = git(
            &args(json!({"command": "status"})),
            dir.path(),
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        ) {
            assert!(
                err.message.contains("not a git repository")
                    || err.message.contains("not installed"),
                "{err}"
            );
        }
    }
}
