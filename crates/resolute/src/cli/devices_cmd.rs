use serde_json::Value;

fn when(epoch: i64) -> String {
    match epoch {
        0 => "never".to_string(),
        at => crate::events::clock::iso8601(at),
    }
}

pub fn render_devices(held: &Value) -> String {
    let rows = |field: &str| held.get(field).and_then(Value::as_array).cloned().unwrap_or_default();
    let text = |row: &Value, field: &str| row.get(field).and_then(Value::as_str).unwrap_or_default().to_string();
    let number = |row: &Value, field: &str| row.get(field).and_then(Value::as_i64).unwrap_or(0);
    let mut out = String::new();
    if held.get("locked_down") == Some(&Value::Bool(true)) {
        out.push_str("Status: locked down; devices away from home are suspended. Lift: resolute devices lift\n");
    }
    let paired = rows("paired");
    if paired.is_empty() {
        out.push_str("No device is paired.\n");
    } else {
        out.push_str("PAIRED DEVICES\n");
        for row in &paired {
            out.push_str(&format!(
                "  {}  {}  paired {}  last sign-in {}\n",
                text(row, "id"),
                text(row, "label"),
                when(number(row, "paired_at")),
                when(number(row, "last_seen")),
            ));
            if let Some(notice) = row["migration_notice"].as_str() { out.push_str(&format!("    {notice}\n")); }
            if row.get("signs_in_by_key") == Some(&Value::Bool(false)) {
                out.push_str("    old secret (own key at next sign-in)\n");
            }
            if held.get("home_device").and_then(Value::as_str) == Some(text(row, "id").as_str()) {
                out.push_str("    home device (gets questions from unattended sessions)\n");
            }
            if let Some(done) = row.get("last_action").filter(|done| done.is_object()) {
                let (action, at, from) = (text(done, "action"), text(done, "at"), text(done, "from"));
                out.push_str(&match text(done, "outcome").as_str() {
                    "refused" => format!("    tried {action} at {at} from {from}: was refused\n"),
                    _ => format!("    last did {action} at {at} from {from}\n"),
                });
            }
        }
    }
    let waiting = rows("waiting");
    if !waiting.is_empty() {
        out.push_str("WAITING TO PAIR\n  Approve: resolute devices approve <code>\n");
        for row in &waiting {
            out.push_str(&format!(
                "  {} at {}, {}s left\n",
                text(row, "label"),
                text(row, "from"),
                number(row, "expires_in"),
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_list_names_every_paired_device_and_never_a_code() {
        let held = serde_json::json!({
            "paired": [{"id": "a1b2c3d4e5f6", "label": "Tablet", "paired_at": 1, "last_seen": 0}],
            "waiting": [{"label": "Phone", "from": "100.64.0.8", "expires_in": 300}],
        });
        let said = super::render_devices(&held);
        assert!(said.contains("a1b2c3d4e5f6") && said.contains("Tablet") && said.contains("never"), "{said}");
        assert!(said.contains("Phone") && said.contains("100.64.0.8"), "{said}");
        assert_eq!(super::render_devices(&serde_json::json!({})), "No device is paired.\n");
    }

    #[test]
    fn the_list_says_a_lockdown_holds() {
        let held = serde_json::json!({"paired": [{"id": "a1", "label": "Tablet", "paired_at": 1, "last_seen": 0}], "locked_down": true});
        let said = super::render_devices(&held);
        assert!(said.contains("locked down"), "{said}");
        let open = super::render_devices(&serde_json::json!({"paired": [], "locked_down": false}));
        assert!(!open.contains("locked down"), "{open}");
    }

    #[test]
    fn a_refused_last_action_is_listed_as_refused() {
        let row = |outcome: &str| serde_json::json!({"paired": [{"id": "a1", "label": "Tablet", "paired_at": 1, "last_seen": 0,
            "last_action": {"action": "setting.set", "at": "2026-01-01T00:00:00Z", "from": "away", "outcome": outcome}}]});
        let refused = super::render_devices(&row("refused"));
        assert!(refused.contains("was refused") && !refused.contains("last did"), "{refused}");
        let done = super::render_devices(&row("done"));
        assert!(done.contains("last did setting.set") && !done.contains("refused"), "{done}");
    }
}
