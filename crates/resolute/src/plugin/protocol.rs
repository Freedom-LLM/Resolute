use serde_json::Value;

pub const LOG_SOURCE: &str = "plugin";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub tools: bool,
    pub resources: bool,
    pub prompts: bool,
}

impl Capabilities {
    pub fn declares_nothing(self) -> bool {
        !self.tools && !self.resources && !self.prompts
    }

    pub fn from_result(result: &Value) -> Capabilities {
        let declared = |name: &str| {
            result
                .get("capabilities")
                .and_then(|c| c.get(name))
                .is_some_and(|v| v != &Value::Null && v != &Value::Bool(false))
        };
        Capabilities {
            tools: declared("tools"),
            resources: declared("resources"),
            prompts: declared("prompts"),
        }
    }
}

pub fn declares_a_capability(result: &Value) -> bool {
    if !Capabilities::from_result(result).declares_nothing() {
        return true;
    }
    result
        .get("capabilities")
        .and_then(Value::as_object)
        .is_some_and(|declared| {
            declared
                .keys()
                .any(|key| !matches!(key.as_str(), "tools" | "resources" | "prompts"))
        })
}

pub fn no_capabilities_warning(plugin: &str) -> String {
    format!("Plugin {plugin} declared no capabilities. Unloaded.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_explicit_false_declares_nothing_and_an_unknown_key_declares_something() {
        let explicit_none = serde_json::json!({
            "capabilities": {"tools": false, "resources": false, "prompts": false}
        });
        assert!(
            !declares_a_capability(&explicit_none),
            "an object that says no to all three counted as a declaration"
        );
        assert!(Capabilities::from_result(&explicit_none).declares_nothing());

        assert!(
            declares_a_capability(&serde_json::json!({
                "capabilities": {"completions": {}}
            })),
            "a fourth capability stopped counting"
        );

        assert!(declares_a_capability(&serde_json::json!({
            "capabilities": {"tools": {}}
        })));
        assert!(!declares_a_capability(&serde_json::json!({
            "capabilities": {}
        })));
        assert!(!declares_a_capability(&serde_json::json!({})));
    }

    #[test]
    fn capabilities_are_read_from_the_initialize_result() {
        let result = json!({"capabilities": {"tools": {}, "prompts": {"listChanged": true}}});
        let capabilities = Capabilities::from_result(&result);
        assert!(capabilities.tools);
        assert!(capabilities.prompts);
        assert!(!capabilities.resources);
        assert!(!capabilities.declares_nothing());
    }

    #[test]
    fn a_capability_declared_false_is_not_declared() {
        let result = json!({"capabilities": {"tools": false, "resources": null}});
        let capabilities = Capabilities::from_result(&result);
        assert!(!capabilities.tools);
        assert!(!capabilities.resources);
        assert!(capabilities.declares_nothing());
    }

    #[test]
    fn a_plugin_with_no_capabilities_is_unloaded_and_told_why() {
        assert!(Capabilities::default().declares_nothing());
        assert_eq!(
            no_capabilities_warning("example"),
            "Plugin example declared no capabilities. Unloaded."
        );
    }

    #[test]
    fn an_initialize_result_with_no_capabilities_block_declares_nothing() {
        assert!(Capabilities::from_result(&json!({})).declares_nothing());
        assert!(Capabilities::from_result(&json!({"name": "x"})).declares_nothing());
    }
}
