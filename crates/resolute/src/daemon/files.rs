fn download_media_type(path: &Path) -> &'static str {
    match crate::tools::offer::media_type(path) {
        mime @ ("image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/avif" | "audio/mpeg" | "audio/wav" | "audio/flac" | "audio/mp4" | "audio/ogg" | "video/mp4" | "video/webm" | "video/ogg") => mime,
        _ => "application/octet-stream",
    }
}

use std::path::Path;
use serde_json::Value;

pub const MOST_UPLOAD_BYTES: usize = 256 * 1024 * 1024;

pub fn upload_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.contains(['/', '\\', '\0', '\r', '\n']) || name.contains("..") {
        return Err("Name the file without a path separator or `..`.".into());
    }
    Ok(())
}

pub fn offers_in(home: &Path, session: &str) -> Vec<(String, Option<String>)> {
    let layout = crate::storage::Layout::at(home);
    let Ok(reading) = crate::session::reading::of_session(&layout, session) else { return Vec::new() };
    reading
        .events
        .iter()
        .filter(|event| event.session == session && event.event_type == "file_offer")
        .filter_map(|event| {
            let offer = event.payload.get("offer_id").and_then(Value::as_str)?;
            Some((offer.to_string(), event.payload.get("caption").and_then(Value::as_str).map(str::to_string)))
        })
        .collect()
}

pub fn offered_file(home: &Path, session: &str, offer: &str) -> Result<(std::fs::File, String, String, u64), String> {
    let (mut file, name, media_type) = offered_unread(home, session, offer)?;
    let length = file.metadata().map_err(|why| why.to_string())?.len();
    let checked = refuse_a_held_key(&mut file)?;
    Ok((file, name, media_type, checked.map_or(length, |read| read.min(length))))
}

pub fn refuse_a_held_key(file: &mut std::fs::File) -> Result<Option<u64>, String> {
    match crate::sandbox::redaction::a_held_key_is_in(file).map_err(|why| format!("The offered file cannot be read: {why}"))? {
        crate::sandbox::redaction::HeldKeyScan::Absent { read } => Ok(read),
        crate::sandbox::redaction::HeldKeyScan::Held => Err("The offered file holds a private key of this installation's person key, so it is not sent. Nothing was sent. The operator removes the key from the file; the agent can then offer it again.".into()),
        crate::sandbox::redaction::HeldKeyScan::Unread { length } => Err(format!(
            "The offered file is {length} bytes, more than the {} MiB Resolute reads for this installation's private key before a file \
             leaves it, so it was not read and not sent. Nothing was sent. The operator takes the file from its folder directly, \
             or the agent offers a smaller one.",
            crate::sandbox::redaction::MOST_HELD_KEY_SCAN_BYTES / (1024 * 1024)
        )),
    }
}

pub fn offered_unread(home: &Path, session: &str, offer: &str) -> Result<(std::fs::File, String, String), String> {
    let layout = crate::storage::Layout::at(home);
    let reading = crate::session::reading::of_session(&layout, session).map_err(|why| why.to_string())?;
    if !reading.is_whole() { return Err("The session log is incomplete; its file offers cannot be trusted.".into()); }
    let held = reading.events.iter().find(|event| event.session == session && event.event_type == "file_offer" && event.payload.get("offer_id").and_then(Value::as_str) == Some(offer)).ok_or("This session has no such file offer.")?;
    let field = |key| held.payload.get(key).and_then(Value::as_str).ok_or("The file offer is incomplete.");
    let path = Path::new(field("path")?);
    let file = crate::tools::exec::open_checked_file(path).map_err(|why| format!("The offered file cannot be read: {why}"))?;
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata().map_err(|why| why.to_string())?;
    let identity = crate::tools::offer::identity(&file, &metadata);
    if metadata.nlink() > 1 && held.payload.get("source_identity").and_then(Value::as_str) != Some(identity.as_str()) {
        return Err("The offered path now links to a different file. Ask the agent to offer its current destination again.".into());
    }
    let name = field("name")?;
    if name.contains(['\r', '\n', '\0']) { return Err("The offered file has an unreadable name.".into()); }
    Ok((file, name.to_string(), download_media_type(path).to_string()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_preview_media_keeps_its_type() {
        for name in ["page.html", "page.xhtml", "vector.svg", "data.xml", "code.js", "code.mjs", "readme.txt", "doc.pdf"] {
            assert_eq!(super::download_media_type(std::path::Path::new(name)), "application/octet-stream", "{name}");
        }
        for (name, mime) in [("photo.PNG", "image/png"), ("song.mp3", "audio/mpeg"), ("clip.webm", "video/webm")] {
            assert_eq!(super::download_media_type(std::path::Path::new(name)), mime);
        }
    }
}
