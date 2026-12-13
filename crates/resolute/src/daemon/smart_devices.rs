use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

pub const STORE: &str = "home_devices";

pub const FILE: &str = "smart_devices.json";

pub const TYPES: &[&str] = &["light", "tv", "thermostat", "voice assistant", "lock", "alarm"];

pub const SECURITY: &[&str] = &["low", "high"];

pub fn record(home: &Path) -> PathBuf {
    home.join(FILE)
}

fn held(text: &str) -> Result<Vec<Value>, String> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let parsed: Value = serde_json::from_str(text).map_err(|why| {
        format!("The smart home device list ({FILE} in Resolute's home folder) cannot be read: {why}. Move it aside and add the devices again.")
    })?;
    Ok(parsed.get("devices").and_then(Value::as_array).cloned().unwrap_or_default())
}

fn text(args: &Map<String, Value>, key: &str) -> String {
    args.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_string()
}

fn listed(devices: &[Value]) -> Value {
    let rows = devices
        .iter()
        .map(|device| {
            let mut row = device.clone();
            row["connected"] = json!(false);
            row
        })
        .collect::<Vec<_>>();
    json!({ "devices": rows, "types": TYPES, "security": SECURITY })
}

fn same_name(device: &Value, name: &str) -> bool {
    device["name"].as_str().is_some_and(|held| held.eq_ignore_ascii_case(name))
}

fn added(mut devices: Vec<Value>, args: &Map<String, Value>, now: i64) -> Result<Vec<Value>, String> {
    let name = text(args, "name");
    let kind = text(args, "type");
    let security = text(args, "security");
    if name.is_empty() {
        return Err("Name the device first.".to_string());
    }
    if !TYPES.contains(&kind.as_str()) {
        return Err(format!("Choose the device type: {}.", TYPES.join(", ")));
    }
    if !SECURITY.contains(&security.as_str()) {
        return Err("Choose the security level: low (does not ask) or high (asks permission).".to_string());
    }
    if devices.iter().any(|device| same_name(device, &name)) {
        return Err(format!("A device is already named {name}. Choose another name, or remove that one first."));
    }
    devices.push(json!({ "name": name, "type": kind, "security": security, "configured_unix": now }));
    Ok(devices)
}

fn removed(devices: Vec<Value>, args: &Map<String, Value>) -> Result<Vec<Value>, String> {
    let name = text(args, "name");
    if !devices.iter().any(|device| same_name(device, &name)) {
        return Err(format!("No device is named {name}; the list may have changed. Reopen Settings, Devices."));
    }
    Ok(devices.into_iter().filter(|device| !same_name(device, &name)).collect())
}

pub fn dispatch(home: &Path, policy: crate::storage::perms::Policy, action: &str, args: &Map<String, Value>) -> Result<Value, String> {
    let path = record(home);
    if action == "list" {
        return match crate::storage::atomic::read_regular_text(&path) {
            Ok(text) => held(&text).map(|devices| listed(&devices)),
            Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(listed(&[])),
            Err(why) => Err(format!("The smart home device list cannot be read: {why}.")),
        };
    }
    if action != "add" && action != "remove" {
        return Err(format!("`{action}` is not something done to smart home devices. Ask to list, add or remove."));
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|since| since.as_secs() as i64).unwrap_or_default();
    let refused = std::cell::RefCell::new(None);
    let kept = crate::storage::atomic::update(&path, policy, crate::storage::perms::Class::Data, |text| {
        let next = held(text).and_then(|devices| if action == "add" { added(devices, args, now) } else { removed(devices, args) });
        match next {
            Ok(devices) => Ok((json!({ "devices": devices }).to_string(), listed(&devices))),
            Err(why) => {
                *refused.borrow_mut() = Some(why.clone());
                Err(std::io::Error::other(why))
            }
        }
    });
    match (kept, refused.into_inner()) {
        (Ok(answer), _) => Ok(answer),
        (Err(_), Some(why)) => Err(why),
        (Err(why), None) => Err(format!("The smart home device list could not be saved: {why}.")),
    }
}

pub fn the_type_of_record(home: &Path, name: &str) -> Option<String> {
    let listed = dispatch(home, crate::storage::perms::Policy::default(), "list", &Map::new()).ok()?;
    listed["devices"].as_array()?.iter().find(|device| same_name(device, name)).and_then(|device| device["type"].as_str()).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = crate::storage::scratch::root().join(format!("smart-devices-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn call(home: &Path, action: &str, value: Value) -> Result<Value, String> {
        dispatch(home, crate::storage::perms::Policy::default(), action, &args(value))
    }

    #[test]
    fn a_smart_home_device_is_named_typed_and_given_a_security_level_and_listed_as_not_connected() {
        let home = scratch("listed");
        let home = home.as_path();
        let empty = call(home, "list", json!({})).unwrap();
        assert_eq!(empty["devices"], json!([]), "a fresh install lists devices nobody added");
        assert_eq!(empty["types"], json!(["light", "tv", "thermostat", "voice assistant", "lock", "alarm"]));
        let added = call(home, "add", json!({"name": "Porch light", "type": "light", "security": "low"})).unwrap();
        let row = &added["devices"][0];
        assert_eq!((row["name"].as_str(), row["type"].as_str(), row["security"].as_str()), (Some("Porch light"), Some("light"), Some("low")));
        assert!(row["configured_unix"].as_i64().unwrap() > 1_700_000_000, "the date configured was not kept: {row}");
        assert_eq!(row["connected"], json!(false), "a device with no device server is listed as connected");
        call(home, "add", json!({"name": "Front door", "type": "lock", "security": "high"})).unwrap();
        let listed = call(home, "list", json!({})).unwrap();
        assert_eq!(listed["devices"].as_array().unwrap().len(), 2, "a second device was not kept beside the first: {listed}");
        let left = call(home, "remove", json!({"name": "porch light"})).unwrap();
        assert_eq!(left["devices"].as_array().unwrap().iter().map(|row| row["name"].as_str().unwrap()).collect::<Vec<_>>(), vec!["Front door"]);
    }

    #[test]
    fn a_device_missing_its_name_type_or_level_or_named_twice_is_refused_and_nothing_is_written() {
        let home = scratch("refused");
        let home = home.as_path();
        for (asked, says) in [
            (json!({"name": "", "type": "light", "security": "low"}), "Name the device"),
            (json!({"name": "Lamp", "type": "toaster", "security": "low"}), "voice assistant"),
            (json!({"name": "Lamp", "type": "light", "security": "medium"}), "low (does not ask) or high (asks permission)"),
        ] {
            let refused = call(home, "add", asked.clone()).unwrap_err();
            assert!(refused.contains(says), "{asked} was refused as `{refused}`");
            assert!(!record(home).exists(), "a refused add wrote the list");
        }
        call(home, "add", json!({"name": "Lamp", "type": "light", "security": "low"})).unwrap();
        let twice = call(home, "add", json!({"name": "LAMP", "type": "tv", "security": "high"})).unwrap_err();
        assert!(twice.contains("already named"), "a second device with the same name was taken: {twice}");
        let gone = call(home, "remove", json!({"name": "Heater"})).unwrap_err();
        assert!(gone.contains("No device is named Heater"), "{gone}");
        assert_eq!(call(home, "list", json!({})).unwrap()["devices"].as_array().unwrap().len(), 1);
    }
}
