use serde_json::{Map, Value, json};
use std::path::Path;

use crate::events::log::sha256_hex;
use crate::sandbox::run::Posture;
use crate::tools::Failed;

pub fn run(
    args: &Map<String, Value>,
    cwd: &Path,
    posture: Posture,
    egress: &crate::security::egress::Allowlist,
    automatic: bool,
) -> Result<Map<String, Value>, Failed> {
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or("Notebook: `path` is required.")?;
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or("Notebook: `action` is required.")?;

    let full = if Path::new(path).is_absolute() {
        Path::new(path).to_path_buf()
    } else {
        cwd.join(path)
    };

    match action {
        "read" => read(&full).map_err(Failed::from),
        "edit" => edit(&full, cwd, args).map_err(Failed::from),
        "execute" => execute(&full, args, cwd, posture, egress, automatic),
        other => Err(Failed::from(format!(
            "Notebook: `{other}` is not an action. There are three: read, edit, execute."
        ))),
    }
}

pub fn preflight(args: &Value) -> Result<(), String> {
    let Some(action) = args.get("action").and_then(Value::as_str) else {
        return Err("Notebook: `action` is required".to_string());
    };
    if args
        .get("path")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        return Err("Notebook: `path` is required".to_string());
    }
    let required = super::schema::required_action_args("Notebook", action).unwrap_or(&[]);
    if required.contains(&"cell_index") && args.get("cell_index").and_then(Value::as_i64).is_none() {
        return Err(
            format!("Notebook: action `{action}` requires `cell_index`. Call `read` first to see the cells and their indices."),
        );
    }
    if required.contains(&"content") && args.get("content").and_then(Value::as_str).is_none() {
        return Err("Notebook: action `edit` requires `content`.".to_string());
    }
    Ok(())
}

const MAX_NOTEBOOK_BYTES: u64 = 64 * 1024 * 1024;

fn load(path: &Path) -> Result<Value, String> {
    let text = super::exec::checked_text_within(path, MAX_NOTEBOOK_BYTES)
        .map_err(|e| format!("Notebook: {} is not readable: {} Name a regular notebook file within the size limit.", path.display(), crate::security::outbound::said_whole(&e)))?;
    parsed(path, &text)
}

fn load_executed(path: &Path) -> Result<Value, String> {
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;
    let refused = "Notebook: the executed notebook must be a regular file with no other links. The operator inspects the jupyter install. Do not retry.";
    let file = crate::storage::atomic::open_regular_file(path, true).map_err(|error| match error.raw_os_error() {
        Some(libc::ELOOP) => crate::storage::obstacle::refuse(refused.to_string()),
        _ => format!("Notebook: the executed notebook cannot be read back: {} The operator inspects the jupyter install. Do not retry.", crate::security::outbound::said_whole(&error)),
    })?;
    if file.metadata().map_err(|error| format!("Notebook: cannot inspect the executed notebook: {error}. The operator inspects the jupyter install. Do not retry."))?.nlink() > 1 {
        return Err(crate::storage::obstacle::refuse(refused.to_string()));
    }
    let mut text = String::new();
    file.take(MAX_NOTEBOOK_BYTES + 1).read_to_string(&mut text).map_err(|error| format!("Notebook: the executed notebook is not readable text: {error}. The operator inspects the jupyter install. Do not retry."))?;
    if text.len() as u64 > MAX_NOTEBOOK_BYTES {
        return Err(format!("Notebook: the executed notebook exceeds the byte limit of {MAX_NOTEBOOK_BYTES} bytes. The operator inspects the jupyter install. Do not retry."));
    }
    parsed(path, &text)
}

fn parsed(path: &Path, text: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(text)
        .map_err(|e| format!("Notebook: {} is not valid JSON: {e}", path.display()))?;
    if value.get("cells").and_then(Value::as_array).is_none() {
        return Err(format!(
            "Notebook: {} has no `cells` array, so it is not a Jupyter notebook.",
            path.display()
        ));
    }
    if let Some(index)=value["cells"].as_array().and_then(|cells| cells.iter().position(|cell| !cell.is_object())) {
        return Err(format!("Notebook: cell {index} is not a cell object, so this notebook cannot be used."));
    }
    Ok(value)
}

fn source_text(cell: &Value) -> String {
    match cell.get("source") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(lines)) => lines
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .concat(),
        _ => String::new(),
    }
}

fn outputs_of(cell: &Value) -> Vec<Value> {
    let Some(outputs) = cell.get("outputs").and_then(Value::as_array) else {
        return Vec::new();
    };
    outputs
        .iter()
        .map(|output| {
            let kind = output
                .get("output_type")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let text = match kind {
                "stream" => joined(output.get("text")),
                "error" => {
                    let name = output.get("ename").and_then(Value::as_str).unwrap_or("");
                    let value = output.get("evalue").and_then(Value::as_str).unwrap_or("");
                    let frames = match output.get("traceback") {
                        Some(Value::Array(lines)) => lines
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join("\n"),
                        Some(Value::String(text)) => text.clone(),
                        _ => String::new(),
                    };
                    let frames = crate::cli::ui::palette::strip_ansi(&frames);
                    if frames.trim().is_empty() {
                        format!("{name}: {value}")
                    } else {
                        format!("{name}: {value}\n{frames}")
                    }
                }
                _ => joined(output.get("data").and_then(|d| d.get("text/plain"))),
            };
            json!({"type": kind, "text": text})
        })
        .collect()
}

fn joined(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(lines)) => lines
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .concat(),
        _ => String::new(),
    }
}

fn read(path: &Path) -> Result<Map<String, Value>, String> {
    let notebook = load(path)?;
    let cells: Vec<Value> = notebook["cells"]
        .as_array()
        .expect("checked by load")
        .iter()
        .enumerate()
        .map(|(index, cell)| {
            json!({
                "index": index,
                "type": cell.get("cell_type").and_then(Value::as_str).unwrap_or("code"),
                "source": source_text(cell),
                "outputs": outputs_of(cell),
            })
        })
        .collect();

    let mut out = Map::new();
    out.insert("cells".into(), Value::Array(cells));
    Ok(out)
}

fn edit(path: &Path, cwd: &Path, args: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    let index = args
        .get("cell_index")
        .and_then(Value::as_i64)
        .ok_or("Notebook: `edit` requires `cell_index`.")? as usize;
    let content = args
        .get("content")
        .and_then(Value::as_str)
        .ok_or("Notebook: `edit` requires `content`.")?;

    let before = super::exec::checked_bytes_within(path, MAX_NOTEBOOK_BYTES)
        .map_err(|e| format!("Notebook: {} is not readable: {} Name a regular notebook file within the size limit.", path.display(), crate::security::outbound::said_whole(&e)))?;
    let before_hash = sha256_hex(&before);
    let mut notebook = load(path)?;

    let cells = notebook["cells"].as_array_mut().expect("checked by load");
    let total = cells.len();
    let cell = cells.get_mut(index).ok_or_else(|| {
        format!(
            "Notebook: there is no cell {index}; the notebook has {total}. Indices are 0-based."
        )
    })?;

    cell["source"] = Value::Array(
        content
            .split_inclusive('\n')
            .map(|line| Value::String(line.to_string()))
            .collect(),
    );
    if cell.get("outputs").is_some() {
        cell["outputs"] = Value::Array(Vec::new());
    }
    if cell.get("execution_count").is_some() {
        cell["execution_count"] = Value::Null;
    }

    let rendered = serde_json::to_string_pretty(&notebook).map_err(|e| format!("Notebook: {e}"))?;
    super::beneath::write(cwd, path, rendered.as_bytes())
        .map_err(|e| format!("Notebook: cannot write {}: {e}", path.display()))?;
    let after_hash = sha256_hex(rendered.as_bytes());

    let mut out = Map::new();
    out.insert("cell_index".into(), json!(index));
    out.insert("before_hash".into(), json!(before_hash));
    out.insert("after_hash".into(), json!(after_hash));
    Ok(out)
}

pub const JUPYTER_ABSENT: &str = "Notebook: `execute` needs jupyter, which is not installed. \
     Read and edit work without it. Install it with `install/deps.sh`, or copy the cell source \
     and run it with Bash.";

pub fn nbconvert_argv(kernel: Option<&str>) -> Vec<String> {
    let mut argv: Vec<String> = [
        "nbconvert",
        "--to",
        "notebook",
        "--execute",
        "--inplace",
        "--allow-errors",
    ]
    .iter()
    .map(|a| (*a).to_string())
    .collect();
    if let Some(kernel) = kernel.filter(|k| !k.is_empty()) {
        argv.push(format!("--ExecutePreprocessor.kernel_name={kernel}"));
    }
    argv
}

fn cell_count(notebook: &Value) -> usize {
    notebook["cells"].as_array().expect("checked by load").len()
}

fn write_staged_notebook(root: &std::path::Path, path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    super::beneath::write(root, path, bytes)
}

fn execute(
    path: &Path,
    args: &Map<String, Value>,
    cwd: &Path,
    posture: Posture,
    egress: &crate::security::egress::Allowlist,
    automatic: bool,
) -> Result<Map<String, Value>, Failed> {
    let index = args
        .get("cell_index")
        .and_then(Value::as_i64)
        .ok_or("Notebook: `execute` requires `cell_index`.")? as usize;

    let before = super::exec::checked_bytes_within(path, MAX_NOTEBOOK_BYTES).map_err(|error| Failed::from(format!("Notebook: cannot preserve the notebook: {} Name a regular notebook file within the size limit.", crate::security::outbound::said_whole(&error))))?;
    let mut original = load(path)?;
    let total = cell_count(&original);
    if index >= total {
        return Err(Failed::from(format!(
            "Notebook: there is no cell {index}; the notebook has {total}. Indices are 0-based."
        )));
    }

    if !crate::install::optional::on_path("jupyter") {
        return Err(Failed::from(JUPYTER_ABSENT));
    }
    crate::sandbox::manifest::check_exec("Notebook", "jupyter")?;

    if original["cells"][index]["cell_type"] != "code" {
        return Err(Failed::from("Notebook: only a code cell can execute; select a code cell with read."));
    }
    let staging = super::StagedOutput::prepare_staged_output("notebook", path, cwd)
        .map_err(|error| Failed::from(format!("Notebook: cannot prepare private execution: {error}")))?;
    let staged_path = staging.0.join(path.file_name().unwrap_or_default());
    let mut selected = original.clone();
    for (at, cell) in selected["cells"].as_array_mut().expect("checked by load").iter_mut().enumerate() {
        if at > index {
            *cell = json!({"cell_type":"markdown","metadata":{},"source":[]});
        }
    }
    write_staged_notebook(&staging.0, &staged_path, &serde_json::to_vec(&selected).map_err(|error| Failed::from(error.to_string()))?)
        .map_err(|error| Failed::from(format!("Notebook: cannot stage execution: {error}")))?;
    let mut command = std::process::Command::new("jupyter");
    command
        .args(nbconvert_argv(args.get("kernel").and_then(Value::as_str)))
        .arg(staging.named_path().join(path.file_name().unwrap_or_default()).as_os_str())
        .current_dir(cwd)
        .env(
            "HOME",
            std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()),
        );

    let wall_time = crate::sandbox::kill::tool_timeout_in(cwd, "Notebook", None);
    let git_lease = super::paths::git_registry::lease_for(cwd, false, false).map_err(|why| Failed::from(format!("Notebook: {why}")))?;
    let call = crate::sandbox::kill::one_call_scoped();
    let output = match automatic {
        true => {
            let boundary = crate::sandbox::run::automatic_boundary_of_this_call(cwd)
                .map_err(|e| Failed::from(format!("Notebook: the automatic filesystem boundary could not be built: {e}. Nothing ran. The operator must repair isolation with resolute setup and resolute doctor, or review and explicitly approve a fresh call.")))?;
            crate::sandbox::run::bounded_in_its_own_tree_under_automatic(command, boundary, wall_time, posture, egress)
                .map_err(|e| Failed::from(format!("Notebook: jupyter could not be started under the automatic filesystem boundary: {e}. Nothing ran. The operator must repair isolation with resolute setup and resolute doctor, or review and explicitly approve a fresh call.")))?
        }
        false => crate::sandbox::run::bounded_in_its_own_tree(command, wall_time, posture, egress)
            .map_err(|e| Failed::from(format!("Notebook: jupyter could not be started: {e}")))?,
    };

    let _ = call.stop_what_it_left_running();
    drop(call);
    if let Some(notice) = git_lease.and_then(|lease| lease.finish().notice()) {
        return Err(Failed::from(format!("Notebook: the cell ran in {}, and its result is withheld. {notice}", path.display())));
    }
    if output.timed_out {
        return Err(Failed::from(format!(
            "Notebook: running {} exceeded {} and was killed.",
            path.display(),
            output.what_it_ran_past(wall_time.as_secs())
        )));
    }
    if let Some(note) = output.termination_note("Jupyter") {
        return Err(Failed::stopped(
            format!(
                "Notebook: {}. {note}",
                path.display()
            ),
            &output,
        ));
    }
    if output.exit_code != Some(0) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(Failed::stopped(
            format!(
                "Notebook: jupyter failed running {}: {}",
                path.display(),
                crate::tools::stderr_tail(&stderr)
            ),
            &output,
        ));
    }

    let executed = load_executed(&staged_path)?;
    let text = std::str::from_utf8(&before).map_err(|error| Failed::from(format!("Notebook: invalid source encoding: {error}")))?;
    let fields = notebook_object_spans(text, 0..text.trim_end().len())?;
    let cells = fields.iter().find(|(key, _)| key == "cells").ok_or("Notebook: cells are missing.")?.1.clone();
    let spans = notebook_array_spans(text, cells)?;
    let mut replacements = Vec::new();
    for at in 0..=index {
        if original["cells"][at]["cell_type"] != "code" { continue; }
        let cell = executed["cells"].get(at).ok_or("Notebook: the executor removed a prerequisite cell; the operator inspects the jupyter install. Do not retry.")?;
        if source_text(cell) != source_text(&original["cells"][at]) || cell["cell_type"] != "code" {
            return Err(Failed::from("Notebook: the executor changed source text; the operator inspects the jupyter install. Do not retry."));
        }
        let range = spans.get(at).ok_or("Notebook: a source cell is missing.")?.clone();
        let members = notebook_object_spans(text, range.clone())?;
        let mut additions = Vec::new();
        for key in ["execution_count", "outputs"] {
            let value = cell.get(key).cloned().unwrap_or(Value::Null);
            if let Some((_, span)) = members.iter().find(|(name, _)| name == key) {
                replacements.push((span.clone(), value.to_string()));
            } else {
                additions.push(format!("{}:{}", json!(key), value));
            }
            original["cells"][at][key] = value;
        }
        if !additions.is_empty() {
            replacements.push((range.end - 1..range.end - 1, format!("{}{}", if members.is_empty() { "" } else { "," }, additions.join(","))));
        }
    }
    replacements.sort_by_key(|(range, _)| range.start);
    let mut rendered = text.to_string();
    for (range, value) in replacements.into_iter().rev() { rendered.replace_range(range, &value); }
    let rendered = rendered.into_bytes();
    super::beneath::write(cwd, path, &rendered)
        .map_err(|error| Failed::from(format!("Notebook: cannot record execution: {error}")))?;
    let mut out = what_the_run_did(&original, index)?;
    if let Some(receipt) = output.resource_limit_receipt() {
        out.insert("resource_limit".into(), receipt);
        out.insert("exit_code".into(), json!(output.exit_code));
    }
    out.insert("ran".into(), json!(format!("cells 0 through {index}, in a fresh kernel")));
    out.insert("before_hash".into(), json!(sha256_hex(&before)));
    out.insert("after_hash".into(), json!(sha256_hex(&rendered)));
    Ok(out)
}

fn what_the_run_did(executed: &Value, index: usize) -> Result<Map<String, Value>, Failed> {
    let cells = executed["cells"].as_array().expect("checked by load");
    let cell = cells.get(index).ok_or_else(|| {
        Failed::from(format!(
            "Notebook: cell {index} is gone after execution; the notebook now has {}.",
            cells.len()
        ))
    })?;
    let errors_elsewhere: Vec<Value> = cells
        .iter()
        .enumerate()
        .filter(|(at, _)| *at != index)
        .filter_map(|(at, other)| {
            let raised = other.get("outputs")?.as_array()?.iter().find(|output| {
                output.get("output_type").and_then(Value::as_str) == Some("error")
            })?;
            let name = raised.get("ename").and_then(Value::as_str).unwrap_or("");
            let value = raised.get("evalue").and_then(Value::as_str).unwrap_or("");
            Some(json!({"cell_index": at, "error": format!("{name}: {value}")}))
        })
        .collect();

    let mut out = Map::new();
    out.insert("cell_index".into(), json!(index));
    out.insert(
        "ran".into(),
        json!(format!(
            "all {} cells, top to bottom, with the outputs saved into the notebook; these are \
             cell {index}'s",
            cells.len()
        )),
    );
    out.insert("outputs".into(), Value::Array(outputs_of(cell)));
    out.insert(
        "execution_count".into(),
        cell.get("execution_count").cloned().unwrap_or(Value::Null),
    );
    if !errors_elsewhere.is_empty() {
        out.insert("errors_in_other_cells".into(), Value::Array(errors_elsewhere));
    }
    Ok(out)
}

fn notebook_value_end(text: &str, start: usize) -> Result<usize, Failed> {
    let bytes = text.as_bytes();
    let mut at = start;
    let mut depth = 0usize;
    let mut string = false;
    while at < bytes.len() {
        let byte = bytes[at];
        if string {
            if byte == b'\\' { at += 2; continue; }
            if byte == b'"' { string = false; if depth == 0 { return Ok(at + 1); } }
        } else {
            match byte {
                b'"' => string = true,
                b'{' | b'[' => depth += 1,
                b'}' | b']' if depth > 0 => { depth -= 1; if depth == 0 { return Ok(at + 1); } }
                b',' | b'}' | b']' | b' ' | b'\n' | b'\r' | b'\t' if depth == 0 => return Ok(at),
                _ => {},
            }
        }
        at += 1;
    }
    if !string && depth == 0 { Ok(at) } else { Err("Notebook: source JSON is incomplete; restore the notebook and retry.".into()) }
}

fn notebook_array_spans(text: &str, range: std::ops::Range<usize>) -> Result<Vec<std::ops::Range<usize>>, Failed> {
    let mut at = range.start + 1;
    let mut items = Vec::new();
    while at < range.end - 1 {
        while text.as_bytes()[at].is_ascii_whitespace() || text.as_bytes()[at] == b',' { at += 1; }
        if at >= range.end - 1 { break; }
        let end = notebook_value_end(text, at)?;
        if end <= at { return Err("Notebook: invalid cell boundary; restore the notebook and retry.".into()); }
        items.push(at..end);
        at = end;
    }
    Ok(items)
}

fn notebook_object_spans(text: &str, range: std::ops::Range<usize>) -> Result<Vec<(String, std::ops::Range<usize>)>, Failed> {
    let mut at = range.start;
    while text.as_bytes()[at].is_ascii_whitespace() { at += 1; }
    at += 1;
    let mut fields = Vec::new();
    while at < range.end - 1 {
        while text.as_bytes()[at].is_ascii_whitespace() || text.as_bytes()[at] == b',' { at += 1; }
        if text.as_bytes()[at] == b'}' { break; }
        let key_end = notebook_value_end(text, at)?;
        let key: String = serde_json::from_str(&text[at..key_end]).map_err(|error| Failed::from(error.to_string()))?;
        at = key_end;
        while text.as_bytes()[at].is_ascii_whitespace() { at += 1; }
        at += 1;
        while text.as_bytes()[at].is_ascii_whitespace() { at += 1; }
        let end = notebook_value_end(text, at)?;
        fields.push((key, at..end));
        at = end;
    }
    Ok(fields)
}


#[cfg(test)]
mod tests {
    #[test]
    fn process_limit_reporting_notebook_receipt() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("limit-notebook-{}", crate::session::live::new_id()));
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let program = bin.join("jupyter");
        std::fs::write(&program, "#!/usr/bin/python3\nimport json,sys\npath=sys.argv[-1]\nwith open(path) as stream: notebook=json.load(stream)\nnotebook['cells'][0]['execution_count']=1\nnotebook['cells'][0]['outputs']=[{'output_type':'stream','name':'stdout','text':['executed']}]\nwith open(path,'w') as stream: json.dump(notebook,stream)\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let paths = std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())).collect::<Vec<_>>();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tools::notebook::tests::process_limit_reporting_notebook_worker", "--ignored", "--nocapture"])
            .env("RESOLUTE_LIMIT_FIXTURE", &root).env("PATH", std::env::join_paths(paths).unwrap()).output().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }

    #[test]
    #[ignore = "invoked by its receipt gate with an isolated executable path"]
    fn process_limit_reporting_notebook_worker() {
        let root = std::path::PathBuf::from(std::env::var_os("RESOLUTE_LIMIT_FIXTURE").unwrap());
        let path = root.join("source.ipynb");
        for injected in [false, true] {
            let original = serde_json::json!({"cells":[{"cell_type":"code","source":["print('executed')"],"outputs":[],"execution_count":null,"metadata":{}}],"metadata":{},"nbformat":4,"nbformat_minor":5});
            std::fs::write(&path, original.to_string()).unwrap();
            if injected { crate::sandbox::run::INJECTED_BREACH.with(|held| *held.borrow_mut() = Some(crate::sandbox::cgroup::Breach { limit:crate::sandbox::cgroup::Limit::Pids, limit_value:"16".into(), current_value:"1".into() })); }
            let answer = super::execute(&path, serde_json::json!({"cell_index":0}).as_object().unwrap(), &root, crate::sandbox::run::Posture { waiver:Default::default(), sandboxed:false }, &Default::default(), false);
            crate::sandbox::run::INJECTED_BREACH.with(|held| held.borrow_mut().take());
            let result = answer.unwrap_or_else(|why| panic!("{}", why.message));
            let written:serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(written["cells"][0]["outputs"][0]["text"][0], "executed");
            assert_eq!(result.contains_key("resource_limit"), injected);
            if injected {
                assert_eq!(result["exit_code"], 0);
                assert_eq!(result["resource_limit"]["exit_code"], 0);
                assert_eq!(result["resource_limit"]["action_taken"], "process_creation_refused");
            }
        }
    }


    #[test]
    fn an_unanswered_execute_with_the_sandbox_off_reads_only_inside_the_project() {
        use std::os::unix::fs::PermissionsExt;
        let id = crate::session::live::new_id();
        let root = crate::storage::scratch::root().join(format!("notebook-boundary-{id}"));
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let home = std::path::PathBuf::from(std::env::var_os("HOME").expect("the test account has no HOME, so nothing outside the project is measured"));
        let secret = home.join(format!("notebook-boundary-secret-{id}"));
        std::fs::write(&secret, "outside").unwrap();
        let program = bin.join("jupyter");
        std::fs::write(&program, "#!/usr/bin/python3\nimport json,sys\npath=sys.argv[-1]\nnotebook=json.load(open(path))\ntarget=''.join(notebook['cells'][0]['source'])\ntry:\n said='read:'+open(target).read()\nexcept OSError as error:\n said='refused:'+str(error.errno)\nnotebook['cells'][0]['outputs']=[{'output_type':'stream','name':'stdout','text':[said]}]\njson.dump(notebook,open(path,'w'))\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let paths = std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())).collect::<Vec<_>>();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tools::notebook::tests::an_unanswered_execute_worker", "--ignored", "--nocapture"])
            .env("RESOLUTE_NOTEBOOK_BOUNDARY_FIXTURE", &root).env("RESOLUTE_NOTEBOOK_BOUNDARY_SECRET", &secret).env("PATH", std::env::join_paths(paths).unwrap()).output().unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        std::fs::remove_file(&secret).unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success() && said.contains("1 passed"), "{said}");
        eprintln!("{said}");
    }

    #[test]
    #[ignore = "invoked by its row with an isolated executable path"]
    fn an_unanswered_execute_worker() {
        let root = std::path::PathBuf::from(std::env::var_os("RESOLUTE_NOTEBOOK_BOUNDARY_FIXTURE").unwrap());
        let secret = std::path::PathBuf::from(std::env::var_os("RESOLUTE_NOTEBOOK_BOUNDARY_SECRET").unwrap());
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("inside.txt"), "inside").unwrap();
        let path = project.join("nb.ipynb");
        let posture = crate::sandbox::run::Posture { waiver: Default::default(), sandboxed: false };
        let mut said = Vec::new();
        for (automatic, target) in [(false, secret.clone()), (true, secret.clone()), (true, project.join("inside.txt"))] {
            let notebook = serde_json::json!({"cells":[{"cell_type":"code","source":[target.display().to_string()],"outputs":[],"execution_count":null,"metadata":{}}],"metadata":{},"nbformat":4,"nbformat_minor":5});
            std::fs::write(&path, notebook.to_string()).unwrap();
            match super::execute(&path, serde_json::json!({"cell_index":0}).as_object().unwrap(), &project, posture, &Default::default(), automatic) {
                Ok(_) => {
                    let written: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                    said.push(written["cells"][0]["outputs"][0]["text"][0].as_str().unwrap_or_default().to_string());
                }
                Err(why) if automatic && why.message.contains("automatic filesystem boundary could not be built") => {
                    crate::enforcement::stood_down("an unanswered Notebook execute under the automatic boundary", Some(&why.message), "this row on a kernel with Landlock ABI 3 or later");
                    return;
                }
                Err(why) => said.push(format!("failed: {}", why.message)),
            }
        }
        assert_eq!(said[0], "read:outside", "the control failed: an answered execute with the sandbox off did not reach the file outside, so the boundary row measures nothing: {said:?}");
        assert!(said[1].starts_with("refused:"), "an unanswered execute with the sandbox off read a file outside the project: {said:?}");
        assert_eq!(said[2], "read:inside", "the control failed: the boundary kept an unanswered execute from the project's own file: {said:?}");
    }

    #[test]
    fn notebook_native_output_does_not_follow_a_replaced_staging_directory() {
        let root = crate::storage::scratch::root().join(format!("staged-output-link-{}", crate::session::live::new_id()));
        let project = root.join("project");
        let outside = root.join("outside");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(project.join("source.json"), "{\"answer\":42}").unwrap();
        let staging = crate::tools::StagedOutput::prepare_staged_output("notebook", &project.join("answer"), &project).unwrap();
        let named = staging.named_path().to_path_buf();
        std::fs::rename(&named, project.join("moved")).unwrap();
        std::os::unix::fs::symlink(&outside, &named).unwrap();
        let result = super::write_staged_notebook(&staging.0, &staging.0.join("answer.ipynb"), b"{\"cells\":[]}");
        let escaped = std::fs::read_dir(&outside).unwrap().next().is_some();
        drop(staging);
        std::fs::remove_dir_all(root).unwrap();
        assert!(!escaped, "the native notebook writer followed the replaced staging directory: {result:?}");
        assert!(result.is_ok(), "{result:?}");
    }

    fn read_back_from(name: &str, plant: impl FnOnce(&std::path::Path, &std::path::Path)) -> Result<serde_json::Value, String> {
        let root = crate::storage::scratch::root().join(format!("staged-readback-{name}-{}", crate::session::live::new_id()));
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let outside = root.join("outside.ipynb");
        std::fs::write(&outside, r#"{"cells":[{"cell_type":"code","source":["pass"],"outputs":[{"output_type":"stream","name":"stdout","text":["outside"]}]}]}"#).unwrap();
        let staging = crate::tools::StagedOutput::prepare_staged_output("notebook", &project.join("nb.ipynb"), &project).unwrap();
        let staged = staging.0.join("nb.ipynb");
        plant(&outside, &staged);
        let answer = super::load_executed(&staged);
        drop(staging);
        std::fs::remove_dir_all(root).unwrap();
        answer
    }

    #[test]
    fn the_executed_notebook_is_not_read_through_a_symbolic_link() {
        let answer = read_back_from("symbolic", |outside, staged| std::os::unix::fs::symlink(outside, staged).unwrap());
        assert!(answer.as_ref().is_err_and(|why| why.contains("no other links")), "the executed notebook was read through a symbolic link: {answer:?}");
    }

    #[test]
    fn the_executed_notebook_is_not_read_through_a_hard_link() {
        let answer = read_back_from("hard", |outside, staged| std::fs::hard_link(outside, staged).unwrap());
        assert!(answer.as_ref().is_err_and(|why| why.contains("no other links")), "the executed notebook was read through a hard link: {answer:?}");
    }

    #[test]
    fn a_linked_executed_notebook_reaches_the_operator_as_a_refusal() {
        type Plant = fn(&std::path::Path, &std::path::Path);
        let plants: [(&str, Plant); 2] = [
            ("symbolic-heard", |outside, staged| std::os::unix::fs::symlink(outside, staged).unwrap()),
            ("hard-heard", |outside, staged| std::fs::hard_link(outside, staged).unwrap()),
        ];
        for (name, plant) in plants {
            let marks = crate::storage::obstacle::ToolRefusals::collect();
            let answer = read_back_from(name, plant);
            assert!(answer.is_err() && marks.was_refused(), "a {name} executed notebook was turned away as a plain failure, so the operator is not told a link was refused: {answer:?}");
        }
        let marks = crate::storage::obstacle::ToolRefusals::collect();
        let answer = read_back_from("ordinary-heard", |_, staged| std::fs::write(staged, r#"{"cells":[]}"#).unwrap());
        assert!(answer.is_ok() && !marks.was_refused(), "the control failed: an ordinary executed notebook was marked as a refusal: {answer:?}");
    }

    #[test]
    fn an_executed_notebook_that_is_not_text_names_who_inspects_it() {
        let answer = read_back_from("not-text", |_, staged| std::fs::write(staged, [0xff, 0xfe, 0x00, 0x7b]).unwrap());
        assert!(answer.as_ref().is_err_and(|why| why.contains("not readable text") && why.contains("The operator inspects the jupyter install")), "an executed notebook that is not text was refused without saying who looks into it: {answer:?}");
    }

    #[test]
    fn an_ordinary_executed_notebook_is_read_back() {
        let answer = read_back_from("ordinary", |_, staged| std::fs::write(staged, r#"{"cells":[{"cell_type":"code","source":["pass"],"outputs":[]}]}"#).unwrap());
        assert_eq!(answer.map(|value| value["cells"][0]["source"][0].clone()), Ok(serde_json::json!("pass")));
    }

    #[test]
    fn write_paths_refuse_pipes_at_staged_notebooks() {
        crate::storage::atomic::regular_file_tests::check(b"", |path| super::write_staged_notebook(path.parent().unwrap(), path, b"notebook").map_err(|why| why.to_string()));
    }



    #[test]
    fn a_bad_cell_refusal_fits_every_notebook_action() {
        let dir=crate::storage::scratch::root().join(format!("notebook-action-copy-{}",crate::session::live::new_id()));
        std::fs::create_dir_all(&dir).unwrap();let path=dir.join("sample.ipynb");
        let original=json!({"cells":[1]}).to_string();std::fs::write(&path,&original).unwrap();
        let mut reasons=Vec::new();
        for action in ["read","edit","execute"] {
            let args=json!({"path":"sample.ipynb","action":action,"cell_index":0,"content":"replacement"});
            let error=run(args.as_object().unwrap(),&dir,Posture::default(),&crate::security::egress::Allowlist::default(),false).unwrap_err();
            reasons.push(error.message);
            assert_eq!(std::fs::read_to_string(&path).unwrap(),original);
        }
        std::fs::remove_dir_all(dir).unwrap();
        assert!(reasons.iter().all(|reason| reason.contains("cannot be used")&&!reason.contains("Nothing was written")),"{reasons:?}");
    }

    #[test]
    fn malformed_notebook_cells_are_refused_without_writing() {
        let dir=crate::storage::scratch::root().join(format!("notebook-shape-{}",crate::session::live::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path=dir.join("sample.ipynb");
        for cell in [json!(1),json!(null),json!([]),json!(true)] {
            let original=json!({"cells":[cell]}).to_string();
            std::fs::write(&path,&original).unwrap();
            let args=json!({"path":"sample.ipynb","action":"edit","cell_index":0,"content":"replacement"});
            let error=run(args.as_object().unwrap(),&dir,Posture::default(),&crate::security::egress::Allowlist::default(),false).unwrap_err();
            assert!(error.message.contains("object"),"{}",error.message);
            assert_eq!(std::fs::read_to_string(&path).unwrap(),original);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }


    use super::*;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let d = crate::storage::scratch::root().join(format!(
            "resolute-notebook-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn notebook(dir: &Path) -> std::path::PathBuf {
        let path = dir.join("nb.ipynb");
        std::fs::write(
            &path,
            serde_json::to_string_pretty(&json!({
                "cells": [
                    {
                        "cell_type": "markdown",
                        "source": ["# Title\n", "Some prose.\n"],
                    },
                    {
                        "cell_type": "code",
                        "execution_count": 3,
                        "source": ["x = 1\n", "print(x)\n"],
                        "outputs": [
                            {"output_type": "stream", "name": "stdout", "text": ["1\n"]},
                        ],
                    },
                    {
                        "cell_type": "code",
                        "execution_count": 4,
                        "source": "boom()",
                        "outputs": [
                            {"output_type": "error", "ename": "NameError",
                             "evalue": "name 'boom' is not defined",
                             "traceback": ["Cell In[4], line 1", "----> 1 boom()"]},
                        ],
                    },
                ],
                "metadata": {},
                "nbformat": 4,
                "nbformat_minor": 5,
            }))
            .unwrap(),
        )
        .unwrap();
        path
    }

    fn go(dir: &Path, args: Value) -> Result<Map<String, Value>, String> {
        run(
            args.as_object().unwrap(),
            dir,
            Posture::default(),
            &crate::security::egress::Allowlist::default(),
            false,
        )
        .map_err(|failed| failed.message)
    }

    #[test]
    fn read_returns_every_cell_with_its_index_type_and_source() {
        let d = tmp("read");
        notebook(&d);
        let out = go(&d, json!({"path": "nb.ipynb", "action": "read"})).unwrap();
        let cells = out["cells"].as_array().unwrap();
        assert_eq!(cells.len(), 3);
        assert_eq!(cells[0]["index"], json!(0));
        assert_eq!(cells[0]["type"], json!("markdown"));
        assert_eq!(cells[0]["source"], json!("# Title\nSome prose.\n"));
        assert_eq!(cells[2]["source"], json!("boom()"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn outputs_are_flattened_to_text_but_keep_their_kind() {
        let d = tmp("outputs");
        notebook(&d);
        let out = go(&d, json!({"path": "nb.ipynb", "action": "read"})).unwrap();
        let cells = out["cells"].as_array().unwrap();
        assert_eq!(cells[1]["outputs"][0]["type"], json!("stream"));
        assert_eq!(cells[1]["outputs"][0]["text"], json!("1\n"));
        assert_eq!(cells[2]["outputs"][0]["type"], json!("error"));
        assert!(
            cells[2]["outputs"][0]["text"]
                .as_str()
                .unwrap()
                .contains("----> 1 boom()"),
            "the frames a reader needs to find the line are dropped: {:?}",
            cells[2]["outputs"][0]
        );
        assert!(
            cells[2]["outputs"][0]["text"]
                .as_str()
                .unwrap()
                .contains("NameError"),
            "{:?}",
            cells[2]["outputs"][0]
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn edit_replaces_a_cell_and_reports_both_hashes() {
        let d = tmp("edit");
        let path = notebook(&d);
        let out = go(
            &d,
            json!({"path": "nb.ipynb", "action": "edit", "cell_index": 1,
                   "content": "y = 2\nprint(y)\n"}),
        )
        .unwrap();
        assert_eq!(out["cell_index"], json!(1));
        assert_ne!(out["before_hash"], out["after_hash"]);

        let after: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            after["cells"][1]["source"],
            json!(["y = 2\n", "print(y)\n"]),
            "source was not written as a line list"
        );
        assert_eq!(after["cells"][0]["cell_type"], json!("markdown"));
        assert_eq!(after["cells"].as_array().unwrap().len(), 3);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn editing_a_cell_clears_the_outputs_that_belonged_to_the_old_source() {
        let d = tmp("stale");
        let path = notebook(&d);
        go(
            &d,
            json!({"path": "nb.ipynb", "action": "edit", "cell_index": 1, "content": "z = 9\n"}),
        )
        .unwrap();
        let after: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(after["cells"][1]["outputs"], json!([]));
        assert_eq!(after["cells"][1]["execution_count"], Value::Null);
        assert_eq!(after["cells"][2]["execution_count"], json!(4));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_notebook_stays_valid_json_that_reads_back() {
        let d = tmp("roundtrip");
        notebook(&d);
        go(
            &d,
            json!({"path": "nb.ipynb", "action": "edit", "cell_index": 0, "content": "# New\n"}),
        )
        .unwrap();
        let out = go(&d, json!({"path": "nb.ipynb", "action": "read"})).unwrap();
        assert_eq!(out["cells"][0]["source"], json!("# New\n"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_cell_index_out_of_range_says_how_many_there_are() {
        let d = tmp("range");
        notebook(&d);
        let err = go(
            &d,
            json!({"path": "nb.ipynb", "action": "edit", "cell_index": 9, "content": "x"}),
        )
        .unwrap_err();
        assert!(err.contains("no cell 9"), "{err}");
        assert!(err.contains("has 3"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_that_is_not_a_notebook_is_refused_by_name() {
        let d = tmp("notnb");
        std::fs::write(d.join("nb.ipynb"), r#"{"not": "a notebook"}"#).unwrap();
        let err = go(&d, json!({"path": "nb.ipynb", "action": "read"})).unwrap_err();
        assert!(err.contains("not a Jupyter notebook"), "{err}");

        std::fs::write(d.join("bad.ipynb"), "{{{").unwrap();
        let err = go(&d, json!({"path": "bad.ipynb", "action": "read"})).unwrap_err();
        assert!(err.contains("not valid JSON"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_execution_says_the_whole_notebook_ran_and_names_errors_in_other_cells() {
        let d = tmp("report");
        let executed = load(&notebook(&d)).unwrap();
        let out = what_the_run_did(&executed, 1).unwrap_or_else(|failed| panic!("{}", failed.message));
        assert_eq!(out["outputs"][0]["text"], json!("1\n"), "the control failed: {out:?}");
        assert!(
            out.get("ran").and_then(Value::as_str).is_some_and(|ran| ran.contains("all 3 cells")),
            "the result reads as though only cell 1 ran: {out:?}"
        );
        assert_eq!(
            out.get("errors_in_other_cells"),
            Some(&json!([{"cell_index": 2, "error": "NameError: name 'boom' is not defined"}])),
            "an error raised by another cell in the same run was not reported: {out:?}"
        );
        let clean = what_the_run_did(&executed, 2).unwrap_or_else(|failed| panic!("{}", failed.message));
        assert!(clean.get("errors_in_other_cells").is_none(), "{clean:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn execute_rejects_a_cell_index_out_of_range_before_it_spawns_anything() {
        let d = tmp("execrange");
        notebook(&d);
        let err = go(
            &d,
            json!({"path": "nb.ipynb", "action": "execute", "cell_index": 9}),
        )
        .unwrap_err();
        assert!(err.contains("no cell 9"), "{err}");
        assert!(err.contains("has 3"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_command_line_asks_for_in_place_execution_that_does_not_stop_at_an_error() {
        let argv = nbconvert_argv(None);
        assert_eq!(
            argv,
            vec![
                "nbconvert",
                "--to",
                "notebook",
                "--execute",
                "--inplace",
                "--allow-errors"
            ]
        );
        assert_eq!(
            nbconvert_argv(Some("python3")).last().unwrap(),
            "--ExecutePreprocessor.kernel_name=python3"
        );
        assert_eq!(
            nbconvert_argv(Some("")).len(),
            argv.len(),
            "an empty kernel is no kernel"
        );
    }

    #[test]
    fn the_permission_manifest_is_what_lets_execute_spawn_jupyter() {
        assert_eq!(
            crate::sandbox::manifest::check_exec("Notebook", "jupyter"),
            Ok(())
        );
        assert!(
            crate::sandbox::manifest::check_exec("Notebook", "python3").is_err(),
            "the Notebook manifest admits a binary it does not name"
        );
    }

    #[test]
    fn preflight_catches_a_bad_edit_before_the_permission_prompt() {
        assert!(preflight(&json!({"path": "nb.ipynb", "action": "read"})).is_ok());
        let err = preflight(&json!({"path": "nb.ipynb", "action": "edit"})).unwrap_err();
        assert!(err.contains("cell_index"), "{err}");
        let err =
            preflight(&json!({"path": "nb.ipynb", "action": "edit", "cell_index": 0})).unwrap_err();
        assert!(err.contains("content"), "{err}");

        let err = preflight(&json!({"path": "nb.ipynb", "action": "execute"})).unwrap_err();
        assert!(err.contains("cell_index"), "{err}");
        assert!(
            preflight(&json!({"path": "nb.ipynb", "action": "execute", "cell_index": 1})).is_ok()
        );
    }
}

#[cfg(test)]
mod open_file_road_bounds {
    use super::*;
    #[test]
    fn a_notebook_is_bounded_before_json_loading() {
        use std::io::Write;
        let root = crate::storage::scratch::root().join(format!("resolute-notebook-input-bound-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("peer.ipynb");
        std::fs::write(&path, r#"{"cells":[],"padding":"control"}"#).unwrap();
        assert_eq!(load(&path).unwrap()["padding"], "control");
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(b"{\"cells\":[],\"padding\":\"").unwrap();
        let piece = vec![b'x'; 1024 * 1024];
        for _ in 0..64 {
            file.write_all(&piece).unwrap();
        }
        file.write_all(b"x\"}").unwrap();
        drop(file);
        let answer = load(&path);
        let held = answer.as_ref().ok().and_then(|value| value["padding"].as_str()).map_or(0, str::len);
        let refused = answer.as_ref().err().is_some_and(|why| why.contains("byte limit"));
        drop(answer);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(refused, "Notebook loaded {held} bytes into its JSON value instead of refusing past 64 MiB");
    }
}
