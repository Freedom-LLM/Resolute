use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Converter {
    Builtin,
    Pandoc,
    Ffmpeg,
    ImageMagick,
    LibreOffice,
}

impl Converter {
    fn binaries(self) -> &'static [&'static str] {
        match self {
            Converter::Builtin => &[],
            Converter::Pandoc => &["pandoc"],
            Converter::Ffmpeg => &["ffmpeg"],
            Converter::ImageMagick => &["magick", "convert"],
            Converter::LibreOffice => &["libreoffice", "soffice"],
        }
    }

    fn label(self) -> &'static str {
        match self {
            Converter::Builtin => "the daemon",
            Converter::Pandoc => "pandoc",
            Converter::Ffmpeg => "ffmpeg",
            Converter::ImageMagick => "ImageMagick",
            Converter::LibreOffice => "LibreOffice",
        }
    }

    fn install_hint(self) -> &'static str {
        match self {
            Converter::Builtin => "",
            Converter::Pandoc => "install pandoc from your package manager",
            Converter::Ffmpeg => "install ffmpeg from your package manager",
            Converter::ImageMagick => "install ImageMagick from your package manager",
            Converter::LibreOffice => "install LibreOffice from your package manager",
        }
    }
}

struct Family {
    converter: Converter,
    formats: &'static [&'static str],
}

static ROUTES: &[Family] = &[
    Family {
        converter: Converter::Pandoc,
        formats: &[
            "md", "markdown", "html", "htm", "rst", "org", "tex", "latex", "docx", "odt", "epub",
            "txt", "textile", "adoc", "asciidoc", "man", "rtf", "ipynb",
        ],
    },
    Family {
        converter: Converter::Builtin,
        formats: &["csv", "tsv", "json", "toml", "yaml", "yml"],
    },
    Family {
        converter: Converter::ImageMagick,
        formats: &[
            "png", "jpg", "jpeg", "gif", "webp", "tiff", "tif", "bmp", "ico", "avif",
        ],
    },
    Family {
        converter: Converter::Ffmpeg,
        formats: &[
            "mp3", "wav", "flac", "ogg", "opus", "m4a", "aac", "mp4", "mkv", "webm", "mov", "avi",
        ],
    },
];

const PANDOC_WRITES_BUT_DOES_NOT_READ: &[&str] = &["adoc", "asciidoc"];

static CROSSINGS: &[(&str, &str, Converter)] = &[
    ("pdf", "txt", Converter::LibreOffice),
    ("pdf", "html", Converter::LibreOffice),
    ("pdf", "docx", Converter::LibreOffice),
    ("pdf", "png", Converter::ImageMagick),
    ("pdf", "jpg", Converter::ImageMagick),
    ("docx", "pdf", Converter::LibreOffice),
    ("odt", "pdf", Converter::LibreOffice),
    ("md", "pdf", Converter::Pandoc),
    ("markdown", "pdf", Converter::Pandoc),
    ("html", "pdf", Converter::LibreOffice),
    ("txt", "pdf", Converter::LibreOffice),
    ("xlsx", "csv", Converter::LibreOffice),
    ("csv", "xlsx", Converter::LibreOffice),
];

fn route(source_format: &str, target_format: &str) -> Option<Converter> {
    if let Some((_, _, converter)) = CROSSINGS
        .iter()
        .find(|(from, to, _)| *from == source_format && *to == target_format)
    {
        return Some(*converter);
    }
    ROUTES
        .iter()
        .find(|family| {
            family.formats.contains(&source_format) && family.formats.contains(&target_format)
        })
        .map(|family| family.converter)
}

fn its_output_could_not_be_examined(converter: &str, target: &Path, err: &std::io::Error) -> String {
    format!("Convert: {converter} reported success, and its output {} could not be examined: {err}. The operator inspects the converter's output and chooses a converter that creates its own output file.", target.display())
}

pub fn target_format_of(raw: &str) -> String {
    raw.trim().trim_start_matches('.').to_ascii_lowercase()
}

pub fn target_left_to_the_source(source: &str, target_format: &str) -> String {
    Path::new(source).with_extension(target_format).display().to_string()
}

pub fn run(
    args: &Map<String, Value>,
    cwd: &Path,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
) -> Result<Map<String, Value>, super::Failed> {
    let source = args
        .get("source")
        .and_then(Value::as_str)
        .ok_or("Convert: `source` is required.")?;
    let target_format = target_format_of(
        args.get("target_format")
            .and_then(Value::as_str)
            .ok_or("Convert: `target_format` is required.")?,
    );

    let source_path = resolve(cwd, source);
    match std::fs::metadata(&source_path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Err(format!("Convert: {} is not a file.", source_path.display()).into()),
        Err(err) => {
            return Err(format!("Convert: {} could not be examined: {err}.", source_path.display()).into());
        }
    }
    let source_format = source_path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .ok_or_else(|| {
            format!(
                "Convert: {} has no extension, so its format cannot be determined. \
                 Rename it or copy it to a name that carries one.",
                source_path.display()
            )
        })?;

    if source_format == target_format {
        return Err(
            format!("Convert: {source_format} to {target_format} is not a conversion.").into(),
        );
    }

    let target_path = match args.get("target_path").and_then(Value::as_str) {
        Some(path) if !path.is_empty() => resolve(cwd, path),
        _ => resolve(cwd, &target_left_to_the_source(source, &target_format)),
    };

    let converter = route(&source_format, &target_format).ok_or_else(|| {
        format!(
            "Convert: no converter maps {source_format} to {target_format}. \
             Convert routes document formats through pandoc, images through ImageMagick, \
             audio and video through ffmpeg, office and PDF through LibreOffice, and \
             csv/tsv/json/toml/yaml itself."
        )
    })?;

    if converter == Converter::Pandoc && PANDOC_WRITES_BUT_DOES_NOT_READ.contains(&source_format.as_str()) {
        return Err(format!(
            "Convert: pandoc writes {source_format} but does not read it, so a {source_format} \
             source cannot be converted here. Convert it with asciidoctor first, or start from \
             another format."
        )
        .into());
    }

    super::beneath::make_parents(cwd, &target_path).map_err(|e| {
        format!(
            "Convert: cannot make a place for {}: {e}",
            display_path(cwd, &target_path)
        )
    })?;

    let before_hash = conversion_file_digest(&target_path)
        .map_err(|error| format!("Convert: cannot preserve the original output: {error}"))?;
    let staging = super::StagedOutput::prepare_staged_output("conversion", &target_path, cwd)
        .map_err(|error| format!("Convert: cannot prepare private output: {error}"))?;
    let staged_path = staging.0.join(format!("output.{target_format}"));
    let details = match converter {
        Converter::Builtin => convert_into_staging(&source_path, &source_format, &target_format, &staging)?,
        other => spawn(
            other,
            Job {
                source: &source_path,
                source_format: &source_format,
                target: &staged_path,
                visible_target: &staging.named_path().join(format!("output.{target_format}")),
                target_format: &target_format,
            },
            args,
            cwd,
            posture,
            egress,
        )?,
    };

    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let staged_file = std::fs::OpenOptions::new().read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&staged_path)
        .map_err(|err| {
            if err.raw_os_error() == Some(libc::ELOOP) { crate::storage::obstacle::refuse(()); }
            match err.kind() {
                std::io::ErrorKind::NotFound => format!(
                    "Convert: {} reported success but wrote no output to {}.",
                    converter.label(),
                    target_path.display()
                ),
                _ => its_output_could_not_be_examined(converter.label(), &target_path, &err),
            }
        })?;

    let metadata = staged_file.metadata().map_err(|error| format!("Convert: cannot inspect fresh output: {error}"))?;
    if !metadata.is_file() || metadata.nlink() > 1 {
        return Err(crate::storage::obstacle::refuse("Convert: output must be a regular file with no other links. The operator must inspect the converter and choose one that creates its own output file.").into());
    }
    let bytes = metadata.len();
    if let Ok(metadata) = std::fs::metadata(&target_path) {
        staged_file.set_permissions(metadata.permissions()).map_err(|error| format!("Convert: cannot retain output permissions: {error}"))?;
    }
    let after_hash = Some(conversion_opened_digest(staged_file)
        .map_err(|error| format!("Convert: cannot hash fresh output: {error}"))?);
    staging.publish(staged_path.file_name().unwrap(), cwd, &target_path)
        .map_err(|error| format!("Convert: cannot replace the output: {error}"))?;
    let mut out = Map::new();
    out.insert(crate::session::history::FILES_WRITTEN.into(), json!([{
        "path":target_path.display().to_string(), "before_hash":before_hash, "after_hash":after_hash
    }]));
    out.insert("output_path".into(), json!(display_path(cwd, &target_path)));
    out.insert("bytes_converted".into(), json!(bytes));
    out.insert("format_details".into(), json!(details));
    let quality_asked = args
        .get("quality")
        .and_then(Value::as_str)
        .is_some_and(|quality| !quality.trim().is_empty());
    if quality_asked && !matches!(converter, Converter::ImageMagick | Converter::Ffmpeg) {
        out.insert("quality_not_used".into(), json!(true));
    }
    Ok(out)
}

struct Job<'a> {
    source: &'a Path,
    source_format: &'a str,
    target: &'a Path,
    visible_target: &'a Path,
    target_format: &'a str,
}

fn spawn(
    converter: Converter,
    job: Job<'_>,
    args: &Map<String, Value>,
    cwd: &Path,
    posture: crate::sandbox::run::Posture,
    egress: &crate::security::egress::Allowlist,
) -> Result<String, super::Failed> {
    let Job {
        source,
        source_format,
        target,
        visible_target,
        target_format,
    } = job;
    let quality = args.get("quality").and_then(Value::as_str).unwrap_or("");
    let binary = converter
        .binaries()
        .iter()
        .find(|b| which(b).is_some())
        .ok_or_else(|| {
            format!(
                "{} {source_format} to {target_format} is unavailable - {}. \
                 (A converter is an optional dependency.)",
                crate::install::optional::missing_program_message("Convert", converter.label()),
                converter.install_hint()
            )
        })?;

    let source_arg = source.display().to_string();
    let target_arg = visible_target.display().to_string();
    let mut argv: Vec<String> = match converter {
        Converter::Pandoc => {
            let mut argv = vec![
                source_arg.clone(),
                "-o".to_string(),
                target_arg.clone(),
                format!("--from={}", pandoc_reads(source_format)),
                format!("--to={}", pandoc_name(target_format)),
            ];
            if target_format == "html" || target_format == "htm" {
                argv.push("--standalone".to_string());
            }
            argv
        }
        Converter::ImageMagick => {
            let mut argv = vec![source_arg.clone()];
            if !quality.is_empty() {
                argv.push("-quality".to_string());
                argv.push(quality_number(quality));
            }
            argv.push(target_arg.clone());
            argv
        }
        Converter::Ffmpeg => {
            let mut argv = vec!["-y".to_string(), "-i".to_string(), source_arg.clone()];
            if !quality.is_empty() {
                argv.push("-q:a".to_string());
                argv.push(quality_number(quality));
            }
            argv.push(target_arg.clone());
            argv
        }
        Converter::LibreOffice => vec![
            "--headless".to_string(),
            "--convert-to".to_string(),
            target_format.to_string(),
            "--outdir".to_string(),
            visible_target.parent().unwrap_or(cwd).display().to_string(),
            source_arg.clone(),
        ],
        Converter::Builtin => Vec::new(),
    };
    argv.retain(|a| !a.is_empty());

    crate::sandbox::manifest::check_exec("Convert", binary)?;

    let mut command = std::process::Command::new(binary);
    command.args(&argv).current_dir(cwd).env(
        "HOME",
        std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()),
    );
    let output = crate::sandbox::run::bounded_in_its_own_tree(
        command,
        crate::sandbox::kill::tool_timeout_in(cwd, "Convert", None),
        posture,
        egress,
    )
    .map_err(|e| format!("Convert: `{binary}` could not be started: {e}"))?;

    if output.timed_out {
        return Err(format!(
            "Convert: {} exceeded {} converting {source_format} to \
             {target_format} and was killed.",
            converter.label(),
            output.what_it_ran_past(crate::sandbox::kill::tool_timeout_in(cwd, "Convert", None).as_secs())
        )
        .into());
    }
    if let Some(note) = output.termination_note(converter.label()) {
        return Err(super::Failed::stopped(
            format!(
                "Convert: {} converting {source_format} to \
                 {target_format}. {note}",
                converter.label()
            ),
            &output,
        ));
    }

    if output.exit_code != Some(0) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "Convert: {} failed converting {source_format} to {target_format}: {}{}",
            converter.label(),
            crate::tools::stderr_tail(&stderr),
            output.limit_note().map(|note| format!("\n{note}")).unwrap_or_default()
        )
        .into());
    }

    if converter == Converter::LibreOffice && !target.exists() {
        let produced = target
            .parent()
            .unwrap_or(cwd)
            .join(source.file_stem().unwrap_or_default())
            .with_extension(target_format);
        if produced.exists() {
            super::beneath::rename_into(target.parent().unwrap_or(cwd), &produced, target).map_err(|e| {
                format!("Convert: cannot move the converted file into place: {e}")
            })?;
        }
    }

    Ok(format!(
        "{source_format} -> {target_format} via {}{}",
        converter.label(),
        output.limit_note().map(|note| format!("\n{note}")).unwrap_or_default()
    ))
}

fn pandoc_reads(format: &str) -> &str {
    match format {
        "txt" => "markdown",
        other => pandoc_name(other),
    }
}

fn pandoc_name(format: &str) -> &str {
    match format {
        "md" => "markdown",
        "htm" => "html",
        "tex" => "latex",
        "txt" => "plain",
        "adoc" => "asciidoc",
        other => other,
    }
}

fn quality_number(quality: &str) -> String {
    match quality.trim().to_ascii_lowercase().as_str() {
        "high" | "best" | "max" => "95".to_string(),
        "medium" | "default" => "75".to_string(),
        "low" | "small" => "45".to_string(),
        other => other.to_string(),
    }
}

fn which(binary: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(binary))
        .find(|candidate| candidate.is_file())
}

fn resolve(cwd: &Path, raw: &str) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

fn display_path(cwd: &Path, path: &Path) -> String {
    path.strip_prefix(cwd).unwrap_or(path).display().to_string()
}

pub(crate) const MAX_YAML_ALIAS_NODES: u64 = 1_000_000;
pub(crate) const MAX_YAML_DEPTH: usize = 64;

pub(crate) enum YamlRead {
    Invalid(String),
    Refused(String),
}

fn nested_past_the_limit() -> YamlRead {
    YamlRead::Refused(format!(
        "the YAML nests deeper than {MAX_YAML_DEPTH} levels, so it was refused before \
         it was built. Read it as text with Read, or flatten the nesting and try again."
    ))
}

pub(crate) fn load_yaml(text: &str) -> Result<Vec<yaml_rust2::Yaml>, YamlRead> {
    use yaml_rust2::parser::Parser;
    use yaml_rust2::Event;

    let mut parser = Parser::new_from_str(text);
    let mut anchored: std::collections::HashMap<usize, (u64, usize)> = std::collections::HashMap::new();
    let mut open: Vec<(usize, u64, usize)> = Vec::new();
    let mut nodes: u64 = 0;
    let mut through_aliases: u64 = 0;
    let levels_allowed = MAX_YAML_DEPTH + 1;
    loop {
        if crate::sandbox::kill::this_thread_is_told_to_stop() {
            return Err(YamlRead::Refused("the call was stopped while the YAML was being read, so it was not expanded.".into()));
        }
        if crate::sandbox::kill::this_turn_has_run_out() {
            return Err(YamlRead::Refused(
                "the turn's time ran out while the YAML was being read, so it was not expanded.".into(),
            ));
        }
        let (event, _) = parser.next_token().map_err(|e| YamlRead::Invalid(e.to_string()))?;
        match event {
            Event::StreamEnd => break,
            Event::Scalar(_, _, anchor, _) => {
                nodes += 1;
                if anchor > 0 {
                    anchored.insert(anchor, (1, 0));
                }
            }
            Event::SequenceStart(anchor, _) | Event::MappingStart(anchor, _) => {
                if open.len() + 1 > levels_allowed {
                    return Err(nested_past_the_limit());
                }
                open.push((anchor, nodes, 0));
                nodes += 1;
            }
            Event::SequenceEnd | Event::MappingEnd => {
                if let Some((anchor, from, deepest_below)) = open.pop() {
                    let levels = deepest_below + 1;
                    if anchor > 0 {
                        anchored.insert(anchor, (nodes - from, levels));
                    }
                    if let Some(parent) = open.last_mut() {
                        parent.2 = parent.2.max(levels);
                    }
                }
            }
            Event::Alias(anchor) => {
                let (size, levels) = anchored.get(&anchor).copied().unwrap_or((1, 0));
                if open.len() + levels > levels_allowed {
                    return Err(nested_past_the_limit());
                }
                if let Some(parent) = open.last_mut() {
                    parent.2 = parent.2.max(levels);
                }
                nodes = nodes.saturating_add(size);
                through_aliases = through_aliases.saturating_add(size);
                if through_aliases > MAX_YAML_ALIAS_NODES {
                    return Err(YamlRead::Refused(format!(
                        "the YAML's aliases expand to more than {MAX_YAML_ALIAS_NODES} nodes, so it \
                         was refused without being expanded. The manual explains this under \
                         \"When an input or reply fails validation\"."
                    )));
                }
            }
            _ => {}
        }
    }
    yaml_rust2::YamlLoader::load_from_str(text).map_err(|e| YamlRead::Invalid(e.to_string()))
}

mod data {
    use super::*;

    pub fn convert(
        source: &Path,
        source_format: &str,
        target_format: &str,
        target: &Path,
        root: &Path,
    ) -> Result<String, String> {
        use std::io::Read;
        let file = crate::tools::exec::open_checked_file_refusing(source)
            .map_err(|e| format!("Convert: {} is not readable text: {e}", source.display()))?;
        let mut bytes = Vec::new();
        file.take(MAX_INPUT_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_INPUT_BYTES { return Err("Convert: the source exceeds the 8 MiB in-process limit. Convert it in pieces. The manual explains this under \"When an input or reply fails validation\".".into()); }
        let text = String::from_utf8(bytes).map_err(|e| format!("Convert: {} is not readable text: {e}", source.display()))?;
        if text.len() > MAX_INPUT_BYTES {
            return Err(format!(
                "Convert: {} is {} and the in-process limit is {}. Convert it in pieces, or \
                 use a dedicated tool for a file this size.",
                source.display(),
                human_bytes(text.len()),
                human_bytes(MAX_INPUT_BYTES)
            ));
        }

        let value = match source_format {
            "csv" => rows_to_json(&text, ',')?,
            "tsv" => rows_to_json(&text, '\t')?,
            "json" => serde_json::from_str::<Value>(&text)
                .map_err(|e| format!("Convert: {} is not valid JSON: {e}", source.display()))?,
            "toml" => toml_to_json(&text)?,
            "yaml" | "yml" => yaml_to_json(&text)?,
            other => return Err(format!("Convert: `{other}` is not a data format.")),
        };

        let written = match target_format {
            "json" => serde_json::to_string_pretty(&value).map_err(|e| format!("Convert: {e}"))?,
            "csv" => json_to_rows(&value, ',')?,
            "tsv" => json_to_rows(&value, '\t')?,
            "toml" => json_to_toml(&value)?,
            "yaml" | "yml" => json_to_yaml(&value, 0),
            other => return Err(format!("Convert: `{other}` is not a data format.")),
        };
        if written.len() > MAX_OUTPUT_BYTES {
            return Err(too_large(written.len()));
        }

        crate::tools::beneath::write(root, target, written.as_bytes())
            .map_err(|e| format!("Convert: cannot write {}: {e}", target.display()))?;
        Ok(format!(
            "{source_format} -> {target_format} in-process (no external converter)"
        ))
    }

    fn rows_to_json(text: &str, delimiter: char) -> Result<Value, String> {
        let rows = parse_delimited(text, delimiter)?;
        let mut rows = rows.into_iter();
        let Some(header) = rows.next() else {
            return Ok(json!([]));
        };
        let rows: Vec<Vec<String>> = rows.collect();
        let per_record = header
            .iter()
            .map(|key| key.len() + PRETTY_CELL_BYTES)
            .fold(PRETTY_RECORD_BYTES, usize::saturating_add);
        let estimate = rows
            .iter()
            .flatten()
            .map(String::len)
            .fold(rows.len().saturating_mul(per_record), usize::saturating_add);
        if estimate > MAX_OUTPUT_BYTES {
            return Err(too_large(estimate));
        }
        let mut records = Vec::with_capacity(rows.len());
        for row in rows {
            still_in_time()?;
            let mut record = Map::new();
            for (index, key) in header.iter().enumerate() {
                record.insert(
                    key.clone(),
                    json!(row.get(index).cloned().unwrap_or_default()),
                );
            }
            records.push(Value::Object(record));
        }
        Ok(Value::Array(records))
    }

    fn parse_delimited(text: &str, delimiter: char) -> Result<Vec<Vec<String>>, String> {
        let mut rows = Vec::new();
        let mut row = Vec::new();
        let mut field = String::new();
        let mut quoted = false;
        let mut field_was_quoted = false;
        let mut chars = text.chars().peekable();

        while let Some(ch) = chars.next() {
            match ch {
                '"' if quoted => {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        field.push('"');
                    } else {
                        quoted = false;
                    }
                }
                '"' if field.is_empty() => {
                    quoted = true;
                    field_was_quoted = true;
                }
                c if c == delimiter && !quoted => {
                    row.push(std::mem::take(&mut field));
                    field_was_quoted = false;
                }
                '\r' if !quoted => {}
                '\n' if !quoted => {
                    still_in_time()?;
                    if !(row.is_empty() && field.is_empty() && !field_was_quoted) {
                        row.push(std::mem::take(&mut field));
                        rows.push(std::mem::take(&mut row));
                    }
                    field_was_quoted = false;
                }
                c => field.push(c),
            }
        }
        if !field.is_empty() || !row.is_empty() || field_was_quoted {
            row.push(field);
            rows.push(row);
        }
        Ok(rows)
    }

    fn json_to_rows(value: &Value, delimiter: char) -> Result<String, String> {
        let records = value.as_array().ok_or(
            "Convert: only a JSON array of objects can become csv/tsv. \
             Wrap a single object in an array.",
        )?;
        let mut header: Vec<String> = Vec::new();
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        for record in records {
            still_in_time()?;
            let object = record
                .as_object()
                .ok_or("Convert: every entry in the array must be an object for csv/tsv output.")?;
            for key in object.keys() {
                if seen.insert(key) {
                    header.push(key.clone());
                }
            }
        }
        let estimate = header
            .iter()
            .map(String::len)
            .fold(records.len().saturating_add(1).saturating_mul(header.len()), usize::saturating_add);
        if estimate > MAX_OUTPUT_BYTES {
            return Err(too_large(estimate));
        }

        let mut out = String::new();
        let quote = |cell: &str| -> String {
            if cell.contains([delimiter, '"', '\n', '\r']) {
                format!("\"{}\"", cell.replace('"', "\"\""))
            } else {
                cell.to_string()
            }
        };
        out.push_str(
            &header
                .iter()
                .map(|h| quote(h))
                .collect::<Vec<_>>()
                .join(&delimiter.to_string()),
        );
        out.push('\n');
        for record in records {
            still_in_time()?;
            let object = record.as_object().unwrap();
            let cells: Vec<String> = header
                .iter()
                .map(|key| match object.get(key) {
                    Some(Value::String(text)) => quote(text),
                    Some(Value::Null) | None => String::new(),
                    Some(other) => quote(&other.to_string()),
                })
                .collect();
            out.push_str(&cells.join(&delimiter.to_string()));
            out.push('\n');
            if out.len() > MAX_OUTPUT_BYTES {
                return Err(too_large(out.len()));
            }
        }
        Ok(out)
    }

    const MAX_INPUT_BYTES: usize = 8 * 1024 * 1024;
    const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;
    const PRETTY_CELL_BYTES: usize = 12;
    const PRETTY_RECORD_BYTES: usize = 10;
    const MAX_DEPTH: usize = super::MAX_YAML_DEPTH;

    fn too_large(bytes: usize) -> String {
        format!(
            "Convert: the output would be at least {bytes} bytes and the in-process limit is \
             {MAX_OUTPUT_BYTES} bytes, so nothing was written. Convert fewer rows or columns at \
             a time. The manual explains this under \"When an input or reply fails validation\"."
        )
    }

    fn still_in_time() -> Result<(), String> {
        if crate::sandbox::kill::this_thread_is_told_to_stop() {
            return Err("Convert was stopped before the conversion finished, so nothing was written.".into());
        }
        if crate::sandbox::kill::this_turn_has_run_out() {
            return Err("Convert: the turn's time ran out before the conversion finished, so \
                        nothing was written. Convert a smaller file, or convert it in pieces."
                .into());
        }
        Ok(())
    }

    fn human_bytes(bytes: usize) -> String {
        if bytes >= 1024 * 1024 {
            format!("{:.1}MB", bytes as f64 / 1024.0 / 1024.0)
        } else {
            format!("{:.1}KB", bytes as f64 / 1024.0)
        }
    }

    fn yaml_to_json(text: &str) -> Result<Value, String> {
        let documents = super::load_yaml(text).map_err(|read| match read {
            super::YamlRead::Invalid(e) => format!("Convert: the source is not valid YAML: {e}"),
            super::YamlRead::Refused(why) => format!("Convert: {why}"),
        })?;
        let value = match documents.len() {
            0 => Value::Null,
            1 => yaml_value(&documents[0], 0)?,
            _ => Value::Array(
                documents
                    .iter()
                    .map(|d| yaml_value(d, 0))
                    .collect::<Result<Vec<_>, _>>()?,
            ),
        };
        Ok(value)
    }

    fn yaml_value(node: &yaml_rust2::Yaml, depth: usize) -> Result<Value, String> {
        use yaml_rust2::Yaml;

        if depth > MAX_DEPTH {
            return Err(format!(
                "Convert: the source nests deeper than {MAX_DEPTH} levels. That is either a \
                 mistake or an expansion attack; either way this tool will not walk it."
            ));
        }
        Ok(match node {
            Yaml::Real(text) => text
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .unwrap_or_else(|| Value::String(text.clone())),
            Yaml::Integer(n) => Value::from(*n),
            Yaml::String(text) => Value::String(text.clone()),
            Yaml::Boolean(b) => Value::Bool(*b),
            Yaml::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|i| yaml_value(i, depth + 1))
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            Yaml::Hash(map) => {
                let mut out = Map::new();
                for (key, value) in map {
                    let key = match key {
                        Yaml::String(text) => text.clone(),
                        Yaml::Integer(n) => n.to_string(),
                        Yaml::Boolean(b) => b.to_string(),
                        Yaml::Real(text) => text.clone(),
                        other => format!("{other:?}"),
                    };
                    out.insert(key, yaml_value(value, depth + 1)?);
                }
                Value::Object(out)
            }
            Yaml::Alias(_) | Yaml::BadValue => Value::Null,
            Yaml::Null => Value::Null,
        })
    }

    fn json_to_yaml(value: &Value, indent: usize) -> String {
        let pad = "  ".repeat(indent);
        match value {
            Value::Null => "null".to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => n.to_string(),
            Value::String(text) => yaml_scalar(text),
            Value::Array(items) if items.is_empty() => "[]".to_string(),
            Value::Array(items) => {
                let mut out = String::new();
                for item in items {
                    let rendered = json_to_yaml(item, indent + 1);
                    if matches!(item, Value::Object(o) if !o.is_empty())
                        || matches!(item, Value::Array(a) if !a.is_empty())
                    {
                        out.push_str(&format!("{pad}-\n{rendered}"));
                    } else {
                        out.push_str(&format!("{pad}- {rendered}\n"));
                    }
                }
                out
            }
            Value::Object(map) if map.is_empty() => "{}".to_string(),
            Value::Object(map) => {
                let mut out = String::new();
                for (key, item) in map {
                    let rendered = json_to_yaml(item, indent + 1);
                    if matches!(item, Value::Object(o) if !o.is_empty())
                        || matches!(item, Value::Array(a) if !a.is_empty())
                    {
                        out.push_str(&format!("{pad}{}:\n{rendered}", yaml_scalar(key)));
                    } else {
                        out.push_str(&format!("{pad}{}: {rendered}\n", yaml_scalar(key)));
                    }
                }
                out
            }
        }
    }

    fn yaml_scalar(text: &str) -> String {
        let needs_quotes = text.is_empty()
            || text.trim() != text
            || text.contains([
                ':', '#', '\n', '"', '\'', '{', '}', '[', ']', ',', '&', '*', '!', '|', '>', '%',
                '@', '`',
            ])
            || matches!(
                text.to_ascii_lowercase().as_str(),
                "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "~"
            )
            || text.chars().any(char::is_control)
            || text.parse::<f64>().is_ok();
        if !needs_quotes {
            return text.to_string();
        }
        let mut quoted = String::with_capacity(text.len() + 2);
        quoted.push('"');
        for ch in text.chars() {
            match ch {
                '\\' => quoted.push_str("\\\\"),
                '"' => quoted.push_str("\\\""),
                '\n' => quoted.push_str("\\n"),
                '\r' => quoted.push_str("\\r"),
                '\t' => quoted.push_str("\\t"),
                c if c.is_control() => quoted.push_str(&format!("\\u{:04X}", u32::from(c))),
                c => quoted.push(c),
            }
        }
        quoted.push('"');
        quoted
    }

    fn toml_to_json(text: &str) -> Result<Value, String> {
        let document = text
            .parse::<toml_edit::DocumentMut>()
            .map_err(|e| format!("Convert: the source is not valid TOML: {e}"))?;
        Ok(item_to_json(document.as_item()))
    }

    fn item_to_json(item: &toml_edit::Item) -> Value {
        match item {
            toml_edit::Item::Value(value) => value_to_json(value),
            toml_edit::Item::Table(table) => {
                let mut out = Map::new();
                for (key, item) in table.iter() {
                    out.insert(key.to_string(), item_to_json(item));
                }
                Value::Object(out)
            }
            toml_edit::Item::ArrayOfTables(tables) => Value::Array(
                tables
                    .iter()
                    .map(|table| {
                        let mut out = Map::new();
                        for (key, item) in table.iter() {
                            out.insert(key.to_string(), item_to_json(item));
                        }
                        Value::Object(out)
                    })
                    .collect(),
            ),
            toml_edit::Item::None => Value::Null,
        }
    }

    fn value_to_json(value: &toml_edit::Value) -> Value {
        match value {
            toml_edit::Value::String(s) => json!(s.value()),
            toml_edit::Value::Integer(i) => json!(i.value()),
            toml_edit::Value::Float(f) => json!(f.value()),
            toml_edit::Value::Boolean(b) => json!(b.value()),
            toml_edit::Value::Datetime(d) => json!(d.value().to_string()),
            toml_edit::Value::Array(array) => {
                Value::Array(array.iter().map(value_to_json).collect())
            }
            toml_edit::Value::InlineTable(table) => {
                let mut out = Map::new();
                for (key, value) in table.iter() {
                    out.insert(key.to_string(), value_to_json(value));
                }
                Value::Object(out)
            }
        }
    }

    fn json_to_toml(value: &Value) -> Result<String, String> {
        let object = value.as_object().ok_or(
            "Convert: TOML output needs a JSON object at the top level - TOML has no way \
             to express a bare array or scalar as a document.",
        )?;
        let mut document = toml_edit::DocumentMut::new();
        for (key, value) in object {
            document[key.as_str()] = json_to_item(value)?;
        }
        Ok(document.to_string())
    }

    fn json_to_item(value: &Value) -> Result<toml_edit::Item, String> {
        Ok(match value {
            Value::Object(object) => {
                let mut table = toml_edit::Table::new();
                for (key, value) in object {
                    table[key.as_str()] = json_to_item(value)?;
                }
                toml_edit::Item::Table(table)
            }
            Value::Array(items) if items.iter().all(Value::is_object) && !items.is_empty() => {
                let mut tables = toml_edit::ArrayOfTables::new();
                for item in items {
                    let mut table = toml_edit::Table::new();
                    for (key, value) in item.as_object().unwrap() {
                        table[key.as_str()] = json_to_item(value)?;
                    }
                    tables.push(table);
                }
                toml_edit::Item::ArrayOfTables(tables)
            }
            other => toml_edit::Item::Value(json_to_value(other)?),
        })
    }

    fn json_to_value(value: &Value) -> Result<toml_edit::Value, String> {
        Ok(match value {
            Value::String(text) => toml_edit::Value::from(text.as_str()),
            Value::Bool(b) => toml_edit::Value::from(*b),
            Value::Number(number) => {
                if let Some(i) = number.as_i64() {
                    toml_edit::Value::from(i)
                } else if let Some(f) = number.as_f64() {
                    toml_edit::Value::from(f)
                } else {
                    return Err(
                        "Convert: a number in the source is not representable in TOML.".to_string(),
                    );
                }
            }
            Value::Array(items) => {
                let mut array = toml_edit::Array::new();
                for item in items {
                    array.push(json_to_value(item)?);
                }
                toml_edit::Value::Array(array)
            }
            Value::Object(object) => {
                let mut table = toml_edit::InlineTable::new();
                for (key, value) in object {
                    table.insert(key, json_to_value(value)?);
                }
                toml_edit::Value::InlineTable(table)
            }
            Value::Null => {
                return Err(
                    "Convert: the source contains `null`, which TOML cannot represent. \
                     Remove the key or give it a value."
                        .to_string(),
                );
            }
        })
    }
}


fn conversion_file_digest(path: &std::path::Path) -> std::io::Result<Option<String>> {
    let file = match crate::tools::exec::open_checked_file_refusing(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    conversion_opened_digest(file).map(Some)
}

fn conversion_opened_digest(file: std::fs::File) -> std::io::Result<String> {
    let mut hashing = crate::events::log::Sha256Reader::hashing(file);
    std::io::copy(&mut hashing, &mut std::io::sink())?;
    Ok(hashing.sha256_hex_so_far())
}


fn convert_into_staging(source: &Path, source_format: &str, target_format: &str, staging: &super::StagedOutput) -> Result<String, String> {
    data::convert(source, source_format, target_format, &staging.0.join(format!("output.{target_format}")), &staging.0)
        .map_err(|why| why.replace(&staging.0.display().to_string(), &staging.named_path().display().to_string()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn process_limit_reporting_convert_receipt() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("limit-convert-{}", crate::session::live::new_id()));
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let program = bin.join("pandoc");
        std::fs::write(&program, "#!/bin/sh\nprintf '<p>converted</p>' > \"$3\"\nprintf 'native diagnostic' >&2\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let paths = std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())).collect::<Vec<_>>();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tools::convert::tests::process_limit_reporting_convert_worker", "--ignored", "--nocapture"])
            .env("RESOLUTE_LIMIT_FIXTURE", &root).env("PATH", std::env::join_paths(paths).unwrap()).output().unwrap();
        std::fs::remove_dir_all(root).unwrap();
        assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }

    #[test]
    #[ignore = "invoked by its receipt gate with an isolated executable path"]
    fn process_limit_reporting_convert_worker() {
        let root = std::path::PathBuf::from(std::env::var_os("RESOLUTE_LIMIT_FIXTURE").unwrap());
        let source = root.join("source.md");
        std::fs::write(&source, "source").unwrap();
        for injected in [false, true] {
            let target = root.join(if injected { "limited.html" } else { "ordinary.html" });
            if injected { crate::sandbox::run::INJECTED_BREACH.with(|held| *held.borrow_mut() = Some(crate::sandbox::cgroup::Breach { limit:crate::sandbox::cgroup::Limit::Pids, limit_value:"16".into(), current_value:"1".into() })); }
            let answer = super::run(serde_json::json!({"source":source,"target_format":"html","target_path":target}).as_object().unwrap(), &root, crate::sandbox::run::Posture { waiver:Default::default(), sandboxed:false }, &Default::default());
            crate::sandbox::run::INJECTED_BREACH.with(|held| held.borrow_mut().take());
            let result = answer.unwrap_or_else(|why| panic!("{}", why.message));
            let details = result["format_details"].as_str().unwrap();
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "<p>converted</p>");
            assert_eq!(details.contains("Observed command exit code: 0; signal: none"), injected, "{details}");
            if injected { assert!(details.contains("kernel refused") && !details.contains("was killed"), "{details}"); }
        }
    }


    #[test]
    fn a_native_conversion_that_cannot_write_names_the_folder_in_the_project() {
        use std::os::unix::fs::PermissionsExt;
        let root = crate::storage::scratch::root().join(format!("staged-output-unwritable-{}", crate::session::live::new_id()));
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("source.json"), "{\"answer\":42}").unwrap();
        let staging = crate::tools::StagedOutput::prepare_staged_output("conversion", &project.join("answer"), &project).unwrap();
        let named = staging.named_path().to_path_buf();
        std::fs::set_permissions(&named, std::fs::Permissions::from_mode(0o500)).unwrap();
        let result = super::convert_into_staging(&project.join("source.json"), "json", "toml", &staging);
        std::fs::set_permissions(&named, std::fs::Permissions::from_mode(0o700)).unwrap();
        drop(staging);
        std::fs::remove_dir_all(root).unwrap();
        let why = result.expect_err("the control failed: a folder that refuses new files took the output");
        assert!(why.contains(&named.display().to_string()) && !why.contains("/proc/"), "a conversion that could not write names a descriptor path the operator cannot open: {why}");
    }

    #[test]
    fn an_output_that_cannot_be_examined_says_who_looks_into_it_and_how() {
        let said = super::its_output_could_not_be_examined("pandoc", Path::new("/project/out.html"), &std::io::Error::from_raw_os_error(libc::EACCES));
        assert!(said.contains("could not be examined") && said.contains("/project/out.html"), "the control failed: {said}");
        assert!(said.contains("The operator inspects the converter's output and chooses a converter that creates its own output file."), "an output that could not be examined does not say who looks into it or how: {said}");
    }

    #[test]
    fn conversion_native_output_does_not_follow_a_replaced_staging_directory() {
        let root = crate::storage::scratch::root().join(format!("staged-output-link-{}", crate::session::live::new_id()));
        let project = root.join("project");
        let outside = root.join("outside");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(project.join("source.json"), "{\"answer\":42}").unwrap();
        let staging = crate::tools::StagedOutput::prepare_staged_output("conversion", &project.join("answer"), &project).unwrap();
        let named = staging.named_path().to_path_buf();
        std::fs::rename(&named, project.join("moved")).unwrap();
        std::os::unix::fs::symlink(&outside, &named).unwrap();
        let result = super::data::convert(&project.join("source.json"), "json", "toml", &staging.0.join("answer.toml"), &staging.0);
        let escaped = std::fs::read_dir(&outside).unwrap().next().is_some();
        drop(staging);
        std::fs::remove_dir_all(root).unwrap();
        assert!(!escaped, "the native conversion writer followed the replaced staging directory: {result:?}");
        assert!(result.is_ok(), "{result:?}");
    }

    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = crate::storage::scratch::root().join(format!(
            "resolute-convert-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn go(dir: &Path, args: Value) -> Result<Map<String, Value>, String> {
        run(
            args.as_object().unwrap(),
            dir,
            crate::sandbox::run::Posture::default(),
            &crate::security::egress::Allowlist::default(),
        )
        .map_err(|f| f.message)
    }

    #[test]
    fn every_format_pandoc_is_told_to_read_is_one_it_reads() {
        let Some(pandoc) = which("pandoc") else {
            crate::enforcement::may_stand_down(
                crate::enforcement::REQUIRE_PACKAGES,
                "every format Convert tells pandoc to read",
                "pandoc is not on PATH, so what it reads cannot be asked",
                "a host with pandoc installed (the packaging image)",
            );
            return;
        };
        let listed = std::process::Command::new(pandoc)
            .arg("--list-input-formats")
            .output()
            .expect("pandoc lists what it reads");
        let reads: Vec<String> = String::from_utf8_lossy(&listed.stdout)
            .lines()
            .map(str::to_string)
            .collect();
        assert!(reads.iter().any(|f| f == "markdown"), "the control: pandoc's list was read: {reads:?}");
        let family = ROUTES
            .iter()
            .find(|family| family.converter == Converter::Pandoc)
            .map(|family| family.formats)
            .unwrap_or_default();
        assert!(family.contains(&"txt"), "the control: the formats routed to pandoc were read: {family:?}");
        for format in family {
            let named = pandoc_reads(format);
            let read = reads.iter().any(|f| f == named);
            match PANDOC_WRITES_BUT_DOES_NOT_READ.contains(format) {
                false => assert!(
                    read,
                    "a `{format}` source is handed to pandoc as `{named}`, which pandoc does not read"
                ),
                true => assert!(
                    !read,
                    "pandoc now reads `{named}`, and a `{format}` source is still refused as one it cannot"
                ),
            }
        }
        let dir = tmp("adoc-source");
        std::fs::write(dir.join("a.adoc"), "= Title\n").unwrap();
        let refused = go(&dir, serde_json::json!({"source": "a.adoc", "target_format": "md"}));
        assert!(
            refused.as_ref().is_err_and(|why| why.contains("does not read it")),
            "an AsciiDoc source reached pandoc instead of being refused up front: {refused:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
        let dir = tmp("txt-to-md");
        std::fs::write(dir.join("a.txt"), "hello\n").unwrap();
        let converted = go(&dir, serde_json::json!({"source": "a.txt", "target_format": "md"}));
        assert!(converted.is_ok(), "a text file does not convert to markdown: {converted:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_binary_this_tool_can_reach_for_is_one_its_manifest_allows() {
        for converter in [
            Converter::Builtin,
            Converter::Pandoc,
            Converter::Ffmpeg,
            Converter::ImageMagick,
            Converter::LibreOffice,
        ] {
            for binary in converter.binaries() {
                assert!(
                    crate::sandbox::manifest::check_exec("Convert", binary).is_ok(),
                    "Convert reaches for `{binary}` and its manifest does not allow it"
                );
            }
        }
    }

    #[test]
    fn a_binary_no_converter_names_is_still_refused() {
        let refusal = crate::sandbox::manifest::check_exec("Convert", "sh")
            .expect_err("Convert must not be able to run an arbitrary binary");
        assert!(refusal.contains("permission manifest"), "{refusal}");
    }

    #[test]
    fn csv_becomes_an_array_of_objects() {
        let d = tmp("csv");
        std::fs::write(d.join("in.csv"), "name,age\nrow,36\nentry,45\n").unwrap();
        let out = go(&d, json!({"source": "in.csv", "target_format": "json"})).unwrap();
        assert_eq!(out["output_path"], json!("in.json"));
        assert!(out["bytes_converted"].as_u64().unwrap() > 0);
        let value: Value =
            serde_json::from_str(&std::fs::read_to_string(d.join("in.json")).unwrap()).unwrap();
        assert_eq!(value[0]["name"], json!("row"));
        assert_eq!(value[1]["age"], json!("45"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn csv_quoting_survives_the_round_trip() {
        let d = tmp("quoting");
        std::fs::write(
            d.join("in.csv"),
            "name,note\n\"Row, category\",\"said \"\"hello\"\"\"\n",
        )
        .unwrap();
        go(&d, json!({"source": "in.csv", "target_format": "json"})).unwrap();
        let value: Value =
            serde_json::from_str(&std::fs::read_to_string(d.join("in.json")).unwrap()).unwrap();
        assert_eq!(value[0]["name"], json!("Row, category"));
        assert_eq!(value[0]["note"], json!("said \"hello\""));

        go(
            &d,
            json!({"source": "in.json", "target_format": "csv", "target_path": "back.csv"}),
        )
        .unwrap();
        let back = std::fs::read_to_string(d.join("back.csv")).unwrap();
        assert!(back.contains("\"Row, category\""), "{back}");
        assert!(back.contains("\"said \"\"hello\"\"\""), "{back}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_record_missing_a_field_gets_an_empty_cell_not_a_shifted_row() {
        let d = tmp("ragged");
        std::fs::write(
            d.join("in.json"),
            r#"[{"a":"1","b":"2"},{"a":"3"},{"c":"4"}]"#,
        )
        .unwrap();
        go(&d, json!({"source": "in.json", "target_format": "csv"})).unwrap();
        let csv = std::fs::read_to_string(d.join("in.csv")).unwrap();
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines[0], "a,b,c");
        assert_eq!(lines[2], "3,,");
        assert_eq!(lines[3], ",,4");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn toml_and_json_round_trip_through_the_daemon() {
        let d = tmp("toml");
        std::fs::write(
            d.join("in.toml"),
            "title = \"x\"\ncount = 3\n\n[server]\nhost = \"localhost\"\nports = [1, 2]\n",
        )
        .unwrap();
        go(&d, json!({"source": "in.toml", "target_format": "json"})).unwrap();
        let value: Value =
            serde_json::from_str(&std::fs::read_to_string(d.join("in.json")).unwrap()).unwrap();
        assert_eq!(value["count"], json!(3));
        assert_eq!(value["server"]["host"], json!("localhost"));
        assert_eq!(value["server"]["ports"][1], json!(2));

        go(
            &d,
            json!({"source": "in.json", "target_format": "toml", "target_path": "back.toml"}),
        )
        .unwrap();
        let back = std::fs::read_to_string(d.join("back.toml")).unwrap();
        assert!(back.contains("count = 3"), "{back}");
        assert!(back.contains("[server]"), "{back}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_json_null_is_refused_rather_than_silently_dropped() {
        let d = tmp("null");
        std::fs::write(d.join("in.json"), r#"{"a": null}"#).unwrap();
        let err = go(&d, json!({"source": "in.json", "target_format": "toml"})).unwrap_err();
        assert!(err.contains("null"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_unroutable_pair_names_what_the_tool_can_do() {
        let d = tmp("unroutable");
        std::fs::write(d.join("in.csv"), "a\n1\n").unwrap();
        let err = go(&d, json!({"source": "in.csv", "target_format": "mp3"})).unwrap_err();
        assert!(err.contains("no converter maps csv to mp3"), "{err}");
        assert!(err.contains("pandoc"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_missing_external_converter_reports_unavailable_and_how_to_install_it() {
        let d = tmp("missing");
        std::fs::write(d.join("in.md"), "# hello\n").unwrap();
        let result = go(&d, json!({"source": "in.md", "target_format": "docx"}));
        if let Err(err) = result {
            assert!(err.contains("pandoc"), "{err}");
            assert!(
                err.contains("unavailable") || err.contains("failed"),
                "{err}"
            );
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_target_path_defaults_to_the_source_with_the_new_extension() {
        let d = tmp("default");
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("sub/data.csv"), "a\n1\n").unwrap();
        let out = go(
            &d,
            json!({"source": "sub/data.csv", "target_format": "json"}),
        )
        .unwrap();
        assert_eq!(out["output_path"], json!("sub/data.json"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn converting_a_file_to_its_own_format_is_refused() {
        let d = tmp("same");
        std::fs::write(d.join("in.json"), "[]").unwrap();
        let err = go(&d, json!({"source": "in.json", "target_format": "json"})).unwrap_err();
        assert!(err.contains("not a conversion"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_source_with_no_extension_says_why_it_cannot_be_read() {
        let d = tmp("noext");
        std::fs::write(d.join("data"), "x").unwrap();
        let err = go(&d, json!({"source": "data", "target_format": "json"})).unwrap_err();
        assert!(err.contains("no extension"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn yaml_and_json_round_trip_in_process() {
        let d = tmp("yaml");
        std::fs::write(
            d.join("in.yaml"),
            "title: a config\ncount: 3\nnested:\n  host: localhost\n  ports:\n    - 1\n    - 2\nflag: true\n",
        )
        .unwrap();
        go(&d, json!({"source": "in.yaml", "target_format": "json"})).unwrap();
        let value: Value =
            serde_json::from_str(&std::fs::read_to_string(d.join("in.json")).unwrap()).unwrap();
        assert_eq!(value["title"], json!("a config"));
        assert_eq!(value["count"], json!(3));
        assert_eq!(value["flag"], json!(true));
        assert_eq!(value["nested"]["host"], json!("localhost"));
        assert_eq!(value["nested"]["ports"][1], json!(2));

        go(
            &d,
            json!({"source": "in.json", "target_format": "yaml", "target_path": "back.yaml"}),
        )
        .unwrap();
        let back = std::fs::read_to_string(d.join("back.yaml")).unwrap();
        assert!(back.contains("count: 3"), "{back}");
        assert!(back.contains("host: localhost"), "{back}");

        go(
            &d,
            json!({"source": "back.yaml", "target_format": "json", "target_path": "again.json"}),
        )
        .unwrap();
        let again: Value =
            serde_json::from_str(&std::fs::read_to_string(d.join("again.json")).unwrap()).unwrap();
        assert_eq!(again, value, "the round trip did not preserve the document");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_yaml_string_that_looks_like_something_else_is_quoted() {
        let d = tmp("yamlquote");
        std::fs::write(
            d.join("in.json"),
            r#"{"version":"1.0","answer":"yes","empty":"","colon":"a: b"}"#,
        )
        .unwrap();
        go(&d, json!({"source": "in.json", "target_format": "yaml"})).unwrap();
        go(
            &d,
            json!({"source": "in.yaml", "target_format": "json", "target_path": "rt.json"}),
        )
        .unwrap();
        let back: Value =
            serde_json::from_str(&std::fs::read_to_string(d.join("rt.json")).unwrap()).unwrap();
        assert_eq!(
            back["version"],
            json!("1.0"),
            "a version string became a number"
        );
        assert_eq!(
            back["answer"],
            json!("yes"),
            "a yes string became a boolean"
        );
        assert_eq!(back["colon"], json!("a: b"));
        assert_eq!(back["empty"], json!(""));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_multi_document_yaml_becomes_an_array() {
        let d = tmp("yamlmulti");
        std::fs::write(d.join("in.yaml"), "a: 1\n---\na: 2\n").unwrap();
        go(&d, json!({"source": "in.yaml", "target_format": "json"})).unwrap();
        let value: Value =
            serde_json::from_str(&std::fs::read_to_string(d.join("in.json")).unwrap()).unwrap();
        assert_eq!(value[0]["a"], json!(1));
        assert_eq!(value[1]["a"], json!(2));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_oversized_input_is_refused_before_it_is_parsed() {
        let d = tmp("yamlbig");
        std::fs::write(
            d.join("in.yaml"),
            format!("a: \"{}\"\n", "x".repeat(9 * 1024 * 1024)),
        )
        .unwrap();
        let err = go(&d, json!({"source": "in.yaml", "target_format": "json"})).unwrap_err();
        assert!(err.contains("in-process limit"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn deeply_nested_input_is_refused_rather_than_walked() {
        let d = tmp("yamldeep");
        let mut deep = String::new();
        for n in 0..200 {
            deep.push_str(&format!("{}k{n}:\n", "  ".repeat(n)));
        }
        deep.push_str(&format!("{}leaf: 1\n", "  ".repeat(200)));
        std::fs::write(d.join("in.yaml"), deep).unwrap();
        let err = go(&d, json!({"source": "in.yaml", "target_format": "json"})).unwrap_err();
        assert!(err.contains("nests deeper"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn invalid_yaml_says_so_rather_than_producing_nonsense() {
        let d = tmp("yamlbad");
        std::fs::write(d.join("in.yaml"), "a: [1, 2\n  b: {{{\n").unwrap();
        let err = go(&d, json!({"source": "in.yaml", "target_format": "json"})).unwrap_err();
        assert!(err.contains("not valid YAML"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_format_pair_picks_the_converter() {
        assert_eq!(route("md", "html"), Some(Converter::Pandoc));
        assert_eq!(route("csv", "json"), Some(Converter::Builtin));
        assert_eq!(route("yaml", "json"), Some(Converter::Builtin));
        assert_eq!(route("yml", "toml"), Some(Converter::Builtin));
        assert_eq!(route("png", "webp"), Some(Converter::ImageMagick));
        assert_eq!(route("wav", "mp3"), Some(Converter::Ffmpeg));
        assert_eq!(route("docx", "pdf"), Some(Converter::LibreOffice));
        assert_eq!(route("pdf", "txt"), Some(Converter::LibreOffice));
        assert_eq!(route("mp3", "json"), None);
    }

    #[test]
    fn quality_words_become_numbers_and_numbers_pass_through() {
        assert_eq!(quality_number("high"), "95");
        assert_eq!(quality_number("LOW"), "45");
        assert_eq!(quality_number("82"), "82");
    }
}

#[cfg(test)]
mod peer_input_bounds {
    #[test]
    fn a_peer_conversion_input_is_bounded_before_text_decoding() {
        use std::io::Write;
        let dir = crate::storage::scratch::root().join(format!("resolute-peer-convert-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = dir.join("large.json");
        let mut file = std::fs::File::create(&at).unwrap();
        file.write_all(&vec![b' '; 16 * 1024 * 1024]).unwrap();
        file.write_all(&[255]).unwrap();
        drop(file);
        let answer = super::data::convert(&at, "json", "yaml", &dir.join("out.yaml"), &dir);
        std::fs::remove_dir_all(&dir).unwrap();
        eprintln!("peer conversion: {answer:?}");
        assert!(answer.unwrap_err().contains("in-process limit"), "bytes beyond the bound reached text decoding");
    }
}

#[cfg(test)]
mod expansion_bounds {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    fn workspace(label: &str) -> PathBuf {
        let dir = crate::storage::scratch::root().join(format!("resolute-convert-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn alias_chain(levels: usize) -> String {
        let mut doc = String::from("l0: &l0 [x, x, x, x, x, x, x, x, x]\n");
        for level in 1..=levels {
            let below = format!("*l{}", level - 1);
            doc.push_str(&format!("l{level}: &l{level} [{}]\n", vec![below; 9].join(", ")));
        }
        doc
    }

    fn converted_within(dir: &Path, source: &str, from: &'static str, to: &'static str, limit: Duration) -> (Result<String, String>, u64) {
        let (answer, written, _) = converted_within_measured(dir, source, from, to, limit);
        (answer, written)
    }

    fn converted_within_measured(dir: &Path, source: &str, from: &'static str, to: &'static str, limit: Duration) -> (Result<String, String>, u64, Duration) {
        let source = dir.join(source);
        let target = source.with_extension(to);
        let (root, out) = (dir.to_path_buf(), target.clone());
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let started = crate::enforcement::processor_time();
            let converted = super::data::convert(&source, from, to, &out, &root);
            let _ = sender.send((converted, crate::enforcement::processor_time().saturating_sub(started)));
        });
        let (answer, took) = receiver.recv_timeout(limit * 6).unwrap_or_else(|_| panic!("the conversion was still running after {:?}", limit * 6));
        let written = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
        (answer, written, took)
    }

    #[test]
    fn an_alias_chain_is_refused_before_it_is_expanded() {
        let dir = workspace("alias");
        let doc = alias_chain(6);
        assert!(doc.len() < 400, "the alias file is {} bytes", doc.len());
        std::fs::write(dir.join("chain.yaml"), &doc).unwrap();
        let (answer, written, took) = converted_within_measured(&dir, "chain.yaml", "yaml", "json", Duration::from_secs(20));
        std::fs::remove_dir_all(&dir).unwrap();
        eprintln!("alias chain of {} bytes: {answer:?} in {took:?}, {written} bytes written", doc.len());
        let why = answer.expect_err("a 9^7-node alias chain was converted");
        assert!(why.contains("aliases") && why.contains("When an input or reply fails validation"), "{why}");
        assert_eq!(written, 0);
        assert!(took < Duration::from_secs(2), "refusing took {took:?} of processor time");
    }

    #[test]
    fn a_yaml_source_nested_past_the_limit_is_refused_before_it_is_built() {
        let dir = workspace("nested");
        let deep = format!("{}x\n", "- ".repeat(1_000_000));
        std::fs::write(dir.join("deep.yaml"), &deep).unwrap();
        std::fs::write(dir.join("kept.yaml"), format!("{}x\n", "- ".repeat(super::MAX_YAML_DEPTH))).unwrap();
        let (answer, written, took) = converted_within_measured(&dir, "deep.yaml", "yaml", "json", Duration::from_secs(20));
        let (kept, kept_written) = converted_within(&dir, "kept.yaml", "yaml", "json", Duration::from_secs(20));
        std::fs::remove_dir_all(&dir).unwrap();
        eprintln!("yaml nested 1000000 deep in {} bytes: {answer:?} in {took:?}, {written} bytes written", deep.len());
        kept.unwrap_or_else(|why| panic!("the control failed: a source nested {} deep did not convert: {why}", super::MAX_YAML_DEPTH));
        assert!(kept_written > 0, "the control failed: the source at the limit wrote nothing");
        let why = answer.expect_err("a source nested a million deep was converted");
        assert!(why.contains(&format!("nests deeper than {} levels", super::MAX_YAML_DEPTH)) && why.contains("Read"), "{why}");
        assert_eq!(written, 0);
        assert!(took < Duration::from_secs(2), "refusing took {took:?} of processor time");
    }

    #[test]
    fn aliases_that_rebuild_nesting_past_the_limit_are_refused_before_it_is_built() {
        let dir = workspace("alias-depth");
        let level = |inner: String| format!("{}{inner}{}", "[".repeat(60), "]".repeat(60));
        let mut chain = format!("a0: &a0 {}\n", level("x".into()));
        for at in 1..150 {
            chain.push_str(&format!("a{at}: &a{at} {}\n", level(format!("*a{}", at - 1))));
        }
        let mut wide = String::from("shallow: &s [x, [y]]\nmany:\n");
        for _ in 0..1000 {
            wide.push_str("  - *s\n");
        }
        std::fs::write(dir.join("chain.yaml"), &chain).unwrap();
        std::fs::write(dir.join("wide.yaml"), &wide).unwrap();
        std::fs::write(dir.join("chain.yml"), format!("- 1\n- {}", chain.replace('\n', "\n  "))).unwrap();
        let (answer, written, took) = converted_within_measured(&dir, "chain.yaml", "yaml", "json", Duration::from_secs(20));
        let (kept, kept_written) = converted_within(&dir, "wide.yaml", "yaml", "json", Duration::from_secs(20));
        let (sender, receiver) = std::sync::mpsc::channel();
        let root = dir.clone();
        std::thread::spawn(move || {
            let _ = sender.send(crate::tools::patch::run(serde_json::json!({"path": "chain.yml", "patch": "@@ -1,1 +1,1 @@\n-- 1\n+- 2\n"}).as_object().unwrap(), &root).map(|done| serde_json::Value::Object(done).to_string()));
        });
        let patched = receiver.recv_timeout(Duration::from_secs(20)).expect("patching the alias chain was still running after 20s");
        std::fs::remove_dir_all(&dir).unwrap();
        eprintln!("an alias chain of 150 anchors 60 deep each in {} bytes: {answer:?} in {took:?}, {written} bytes written; patched: {patched:?}", chain.len());
        kept.unwrap_or_else(|why| panic!("the control failed: one shallow anchor aliased 1000 times did not convert: {why}"));
        assert!(kept_written > 0, "the control failed: the shallow aliases wrote nothing");
        let why = answer.expect_err("an alias chain that rebuilds 9000 levels was converted");
        assert!(why.contains(&format!("nests deeper than {} levels", super::MAX_YAML_DEPTH)) && why.contains("before it was built"), "{why}");
        assert_eq!(written, 0);
        assert!(took < Duration::from_secs(1), "refusing took {took:?} of processor time");
        let patched = patched.expect("the patch itself was refused");
        assert!(patched.contains("not checked") && patched.contains("nests deeper than"), "{patched}");
    }

    #[test]
    fn a_short_alias_chain_still_converts() {
        let dir = workspace("alias-short");
        std::fs::write(dir.join("chain.yaml"), alias_chain(2)).unwrap();
        let (answer, written) = converted_within(&dir, "chain.yaml", "yaml", "json", Duration::from_secs(20));
        let json: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("chain.json")).unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        answer.unwrap();
        assert!(written > 0);
        assert_eq!(json["l2"].as_array().unwrap().len(), 9);
        assert_eq!(json["l2"][8][8].as_array().unwrap().len(), 9);
    }

    #[test]
    fn a_wide_header_over_short_rows_is_refused_with_the_size() {
        let dir = workspace("wide");
        let columns = 3000;
        let mut csv = (0..columns).map(|c| format!("k{c}")).collect::<Vec<_>>().join(",");
        csv.push('\n');
        csv.push_str(&"x\n".repeat(columns));
        std::fs::write(dir.join("wide.csv"), &csv).unwrap();
        let (answer, written, took) = converted_within_measured(&dir, "wide.csv", "csv", "json", Duration::from_secs(30));
        std::fs::remove_dir_all(&dir).unwrap();
        eprintln!("{} byte csv: {answer:?} in {took:?}, {written} bytes written", csv.len());
        let why = answer.expect_err("a header of 3000 columns over 3000 rows was padded out");
        assert!(why.contains("bytes") && why.contains("When an input or reply fails validation"), "{why}");
        assert_eq!(written, 0);
        assert!(took < Duration::from_secs(2), "refusing took {took:?} of processor time");
    }

    #[test]
    fn objects_with_keys_of_their_own_are_refused_with_the_size() {
        let dir = workspace("keys");
        let records = (0..10_000).map(|k| format!("{{\"k{k}\":1}}")).collect::<Vec<_>>().join(",");
        let json = format!("[{records}]");
        std::fs::write(dir.join("keys.json"), &json).unwrap();
        let (answer, written, took) = converted_within_measured(&dir, "keys.json", "json", "csv", Duration::from_secs(30));
        std::fs::remove_dir_all(&dir).unwrap();
        eprintln!("{} byte json: {answer:?} in {took:?}, {written} bytes written", json.len());
        let why = answer.expect_err("10000 objects of one distinct key each were padded out");
        assert!(why.contains("bytes") && why.contains("When an input or reply fails validation"), "{why}");
        assert_eq!(written, 0);
        assert!(took < Duration::from_secs(2), "refusing took {took:?} of processor time");
    }

    #[test]
    fn a_conversion_stops_when_the_turn_has_run_out() {
        let dir = workspace("deadline");
        let mut csv = String::from("a,b,c\n");
        csv.push_str(&"1,2,3\n".repeat(500));
        std::fs::write(dir.join("rows.csv"), &csv).unwrap();
        let answer = {
            let _held = crate::sandbox::kill::hold_to_the_turn_scoped(Some(Instant::now()));
            super::data::convert(&dir.join("rows.csv"), "csv", "json", &dir.join("rows.json"), &dir)
        };
        let written = dir.join("rows.json").exists();
        std::fs::remove_dir_all(&dir).unwrap();
        let why = answer.expect_err("a conversion ran on past the turn's deadline");
        assert!(why.contains("time"), "{why}");
        assert!(!written);
    }

    #[test]
    fn a_conversion_stops_when_its_call_is_stopped() {
        let dir = workspace("stopped");
        let mut csv = String::from("a,b,c\n");
        csv.push_str(&"1,2,3\n".repeat(500));
        std::fs::write(dir.join("rows.csv"), &csv).unwrap();
        let answer = {
            let _stop = crate::sandbox::kill::stop_also_with_scoped(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
            super::data::convert(&dir.join("rows.csv"), "csv", "json", &dir.join("rows.json"), &dir)
        };
        let written = dir.join("rows.json").exists();
        std::fs::remove_dir_all(&dir).unwrap();
        let why = answer.expect_err("a stopped conversion ran on to the end");
        assert!(why.contains("stopped"), "{why}");
        assert!(!written);
    }

    #[test]
    fn the_yaml_reader_stops_when_its_call_is_stopped() {
        let read = {
            let _stop = crate::sandbox::kill::stop_also_with_scoped(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
            super::load_yaml("a: 1\nb: [1, 2]\n")
        };
        match read {
            Err(super::YamlRead::Refused(why)) => assert!(why.contains("stopped"), "{why}"),
            Err(super::YamlRead::Invalid(why)) => panic!("a valid document was called invalid: {why}"),
            Ok(_) => panic!("the YAML reader read on after its call was stopped"),
        }
    }
}

#[cfg(test)]
mod cell_fidelity {
    use serde_json::{json, Value};
    use std::path::PathBuf;

    fn workspace(label: &str) -> PathBuf {
        let dir = crate::storage::scratch::root().join(format!("resolute-convert-cells-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn converted(dir: &std::path::Path, name: &str, content: &str, from: &str, to: &str) -> String {
        std::fs::write(dir.join(name), content).unwrap();
        let target = dir.join(format!("{name}.{to}"));
        super::data::convert(&dir.join(name), from, to, &target, dir).unwrap();
        std::fs::read_to_string(target).unwrap()
    }

    #[test]
    fn a_quoted_empty_cell_is_a_record_and_a_blank_line_is_not() {
        let dir = workspace("empty");
        let out = converted(&dir, "names.csv", "name\nRow\n\"\"\n\nEntry\n", "csv", "json");
        let last = converted(&dir, "tail.csv", "name\nRow\n\"\"", "csv", "json");
        std::fs::remove_dir_all(&dir).unwrap();
        let got: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(got, json!([{"name": "Row"}, {"name": ""}, {"name": "Entry"}]));
        let got: Value = serde_json::from_str(&last).unwrap();
        assert_eq!(got, json!([{"name": "Row"}, {"name": ""}]));
    }

    #[test]
    fn a_carriage_return_in_a_cell_is_quoted_and_survives_the_round_trip() {
        let dir = workspace("return");
        let source = r#"[{"note":"first\rsecond","n":"1"}]"#;
        for (format, delimiter) in [("csv", ','), ("tsv", '\t')] {
            let rows = converted(&dir, &format!("note-{format}.json"), source, "json", format);
            assert_eq!(rows, format!("n{delimiter}note\n1{delimiter}\"first\rsecond\"\n"), "{format}");
            let back = converted(&dir, &format!("back.{format}"), &rows, format, "json");
            let got: Value = serde_json::from_str(&back).unwrap();
            assert_eq!(got, json!([{"n": "1", "note": "first\rsecond"}]), "{format}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_multiline_string_is_written_as_yaml_that_reads_back() {
        let dir = workspace("multiline");
        let source = json!({"note": "first line\nsecond line", "tabbed": "a\tb", "bell": "x\u{7}y", "slash": "c:\\d \"q\""});
        let yaml = converted(&dir, "note.json", &source.to_string(), "json", "yaml");
        let back = converted(&dir, "note.yaml", &yaml, "yaml", "json");
        std::fs::remove_dir_all(&dir).unwrap();
        let got: Value = serde_json::from_str(&back).unwrap_or_else(|e| panic!("{e}: {back}"));
        assert_eq!(got, source, "{yaml}");
    }
}
