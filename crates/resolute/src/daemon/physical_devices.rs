use std::io::Read;
use std::path::Path;

pub struct Security {
    pub high: bool,
    pub name: String,
}

pub fn for_call(home: &Path, configured_name: Option<&str>) -> Result<Security, String> {
    let repair = |why: String| format!("The smart-home device security record could not be read: {why}. The operator must repair smart_devices.json or remove the damaged file and add the devices again in Settings > Devices. No physical action ran.");
    let unknown = || Security {
        high: true,
        name: format!("{} (not bound to a configured device; the operator must select its named record in the MCP mapping and Settings > Devices)", configured_name.unwrap_or("Unconfigured device")),
    };
    let file = match crate::storage::atomic::open_regular_file(&home.join("smart_devices.json"), true) {
        Ok(file) => file,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => return Ok(unknown()),
        Err(why) => return Err(repair(why.to_string())),
    };
    let mut bytes = Vec::new();
    file.take(1_048_577).read_to_end(&mut bytes).map_err(|why| repair(why.to_string()))?;
    if bytes.len() > 1_048_576 { return Err(repair("the record exceeds 1 MiB".into())); }
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|why| repair(why.to_string()))?;
    let rows = value.get("devices").and_then(serde_json::Value::as_array).ok_or_else(|| repair("devices must be an array".into()))?;
    let mut found = None;
    for row in rows {
        let name = row.get("name").and_then(serde_json::Value::as_str).filter(|name| !name.trim().is_empty()).ok_or_else(|| repair("a device has no name".into()))?;
        let high = match row.get("security").and_then(serde_json::Value::as_str) {
            Some("low") => false,
            Some("high") => true,
            _ => return Err(repair(format!("{name} has no valid low/high security level"))),
        };
        if configured_name.is_some_and(|wanted| wanted.eq_ignore_ascii_case(name)) {
            if found.is_some() { return Err(repair(format!("more than one device is named {name}"))); }
            found = Some(Security { high, name: name.to_string() });
        }
    }
    Ok(found.unwrap_or_else(unknown))
}
