use serde_json::{Value, json};

use super::install::{Confinement, Discovered};
use crate::storage::Layout;

pub fn installed_or_refused(
    layout: &Layout,
    config: Option<&crate::config::Config>,
    daemon_version: &str,
) -> Result<Value, String> {
    super::install::discover_or_refuse(layout, config, daemon_version)
        .map(|found| json!(found.iter().map(row).collect::<Vec<_>>()))
}

pub fn row(plugin: &Discovered) -> Value {
    let confined = plugin.confinement == Confinement::Confined;
    match &plugin.outcome {
        Ok(manifest) => json!({
            "name": plugin.name(),
            "version": manifest.version,
            "description": manifest.description,
            "enabled": plugin.enabled,
            "loaded": true,
            "why_not": Value::Null,
            "confinement": plugin.confinement.as_str(),
            "permissions": super::install::permissions_line(
                &manifest.permissions,
                crate::sandbox::spawn::FsEnforcement::predicted(
                    confined,
                    manifest.permissions.filesystem,
                    super::install::confinement_available(),
                ),
            ),
            "tools": manifest
                .tools
                .iter()
                .map(|tool| json!({
                    "name": tool.name,
                    "action_class": manifest.action_class(&tool.name).as_str(),
                }))
                .collect::<Vec<_>>(),
        }),
        Err(why) => json!({
            "name": plugin.name(),
            "version": Value::Null,
            "description": Value::Null,
            "enabled": plugin.enabled,
            "loaded": false,
            "why_not": why,
            "confinement": plugin.confinement.as_str(),
            "permissions": Value::Null,
            "tools": Vec::<Value>::new(),
        }),
    }
}
