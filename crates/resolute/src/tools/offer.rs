use std::path::Path;

pub fn media_type(path: &Path) -> &'static str {
    match path.extension().and_then(|part| part.to_str()).unwrap_or_default().to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "avif" => "image/avif",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "ogg" | "oga" => "audio/ogg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "ogv" => "video/ogg",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "txt" | "rs" => "text/plain",
        "md" => "text/markdown",
        "py" => "text/x-python",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

pub(crate) fn identity(file: &std::fs::File, metadata: &std::fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    match crate::storage::birth::of_file(file) {
        Some(born) => format!("{}:{}:{}.{:09}", metadata.dev(), metadata.ino(), born.as_secs(), born.subsec_nanos()),
        None => format!("{}:{}", metadata.dev(), metadata.ino()),
    }
}
