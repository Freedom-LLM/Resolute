use super::manifest::Sampling;

pub const REASONING_EFFORT: &str = "reasoning_effort";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Resolved {
    pub temperature: Option<f64>,
    pub max_tokens: Option<u32>,
    pub top_p: Option<f64>,
    pub reasoning_effort: Option<&'static str>,
}

impl Resolved {
    pub fn apply(&self, request: &mut super::CompletionRequest) {
        if let Some(t) = self.temperature {
            request.temperature = Some(t);
        }
        if let Some(m) = self.max_tokens {
            request.max_tokens = Some(m);
        }
        if let Some(p) = self.top_p {
            request.top_p = Some(p);
        }
    }
}

const NOTHING: Sampling = Sampling {
    temperature: None,
    max_tokens: None,
    top_p: None,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeOrigin {
    Chosen,
    Default,
}

pub fn resolve(
    mode: &crate::modes::package::Sampling,
    origin: ModeOrigin,
    from_config: &Sampling,
    config_effort: Option<&'static str>,
    manifest: Option<&Sampling>,
) -> Resolved {
    let manifest_sampling = manifest.cloned().unwrap_or(NOTHING);
    let (temperature, reasoning_effort) = match origin {
        ModeOrigin::Chosen => (
            mode.temperature
                .or(from_config.temperature)
                .or(manifest_sampling.temperature),
            mode.reasoning_effort.or(config_effort),
        ),
        ModeOrigin::Default => (
            from_config
                .temperature
                .or(mode.temperature)
                .or(manifest_sampling.temperature),
            config_effort.or(mode.reasoning_effort),
        ),
    };
    Resolved {
        temperature,
        max_tokens: from_config.max_tokens.or(manifest_sampling.max_tokens),
        top_p: from_config.top_p.or(manifest_sampling.top_p),
        reasoning_effort,
    }
}

pub fn from_config(cfg: Option<&crate::config::Config>) -> (Sampling, Option<&'static str>) {
    let Some(cfg) = cfg else {
        return (NOTHING, None);
    };
    let float = |key: &str| cfg.get(key).and_then(|e| e.node.as_float());
    let int = |key: &str| cfg.get(key).and_then(|e| e.node.as_integer());
    let effort = cfg
        .get("model.reasoning_effort")
        .and_then(|e| e.node.as_str().map(str::to_string))
        .and_then(|raw| {
            crate::modes::package::REASONING_EFFORTS
                .iter()
                .find(|known| **known == raw)
                .copied()
        });
    (
        Sampling {
            temperature: float("model.temperature"),
            max_tokens: int("model.max_tokens").and_then(|v| u32::try_from(v).ok()),
            top_p: float("model.top_p"),
        },
        effort,
    )
}

pub fn effort_for(
    adapter: crate::gateway::AdapterId,
    effort: &str,
) -> Option<(String, serde_json::Value)> {
    use crate::gateway::AdapterId;
    match adapter {
        AdapterId::OpenAiCompat => Some((
            REASONING_EFFORT.to_string(),
            serde_json::Value::from(effort),
        )),
        AdapterId::AnthropicNative => {
            let budget = match effort {
                "low" => 1_024,
                "medium" => 4_096,
                "high" => 16_384,
                _ => 32_768,
            };
            Some((
                "thinking".to_string(),
                serde_json::json!({ "type": "enabled", "budget_tokens": budget }),
            ))
        }
        AdapterId::GoogleGemini => {
            let budget = match effort {
                "low" => 1_024,
                "medium" => 8_192,
                "high" => 16_384,
                _ => 24_576,
            };
            Some((
                "thinkingConfig".to_string(),
                serde_json::json!({ "thinkingBudget": budget }),
            ))
        }
        AdapterId::LlamaCpp => None,
    }
}

pub fn unsupported_effort(adapter: crate::gateway::AdapterId, effort: &str) -> String {
    format!(
        "The active mode asks for `reasoning_effort = \"{effort}\"` and the `{}` adapter \
         has no equivalent, so the request is sent without it. Nothing else about the mode \
         is affected.",
        adapter.as_str()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modes::package::Sampling as ModeSampling;

    fn manifest_with(temperature: Option<f64>) -> Sampling {
        Sampling {
            temperature,
            max_tokens: Some(4096),
            top_p: None,
        }
    }

    #[test]
    fn the_mode_wins_over_config_which_wins_over_the_manifest() {
        let mode = ModeSampling {
            temperature: Some(0.2),
            reasoning_effort: None,
        };
        let config = Sampling {
            temperature: Some(0.7),
            max_tokens: None,
            top_p: None,
        };
        let manifest = manifest_with(Some(1.0));
        let resolved = resolve(&mode, ModeOrigin::Chosen, &config, None, Some(&manifest));
        assert_eq!(resolved.temperature, Some(0.2));

        let resolved = resolve(
            &ModeSampling::default(),
            ModeOrigin::Chosen,
            &config,
            None,
            Some(&manifest),
        );
        assert_eq!(resolved.temperature, Some(0.7));
        let resolved = resolve(
            &ModeSampling::default(),
            ModeOrigin::Chosen,
            &NOTHING,
            None,
            Some(&manifest),
        );
        assert_eq!(resolved.temperature, Some(1.0));
    }

    #[test]
    fn a_default_mode_drops_below_config_and_stays_above_the_manifest() {
        let mode = ModeSampling {
            temperature: Some(0.2),
            reasoning_effort: Some("high"),
        };
        let config = Sampling {
            temperature: Some(0.7),
            max_tokens: None,
            top_p: None,
        };
        let manifest = manifest_with(Some(1.0));

        let chosen = resolve(&mode, ModeOrigin::Chosen, &config, None, Some(&manifest));
        assert_eq!(chosen.temperature, Some(0.2));
        let by_default = resolve(&mode, ModeOrigin::Default, &config, None, Some(&manifest));
        assert_eq!(by_default.temperature, Some(0.7), "a default beat config");

        let no_config = resolve(&mode, ModeOrigin::Default, &NOTHING, None, Some(&manifest));
        assert_eq!(no_config.temperature, Some(0.2));

        assert_eq!(chosen.reasoning_effort, Some("high"));
        let effort = resolve(&mode, ModeOrigin::Default, &NOTHING, Some("low"), None);
        assert_eq!(
            effort.reasoning_effort,
            Some("low"),
            "a default beat config"
        );
    }

    #[test]
    fn a_value_nobody_declares_stays_absent() {
        let resolved = resolve(
            &ModeSampling::default(),
            ModeOrigin::Chosen,
            &NOTHING,
            None,
            None,
        );
        assert_eq!(resolved.temperature, None);
        assert_eq!(resolved.top_p, None);

        let mut request = super::super::CompletionRequest::new(
            "m",
            vec![super::super::Message::new(super::super::Role::User, "hi")],
        );
        resolved.apply(&mut request);
        assert_eq!(request.temperature, None);
    }

    #[test]
    fn the_mode_carries_max_tokens_from_the_manifest_because_it_declares_none() {
        let mode = ModeSampling {
            temperature: Some(0.2),
            reasoning_effort: None,
        };
        let resolved = resolve(
            &mode,
            ModeOrigin::Chosen,
            &NOTHING,
            None,
            Some(&manifest_with(Some(1.0))),
        );
        assert_eq!(resolved.max_tokens, Some(4096));
    }

    #[test]
    fn reasoning_effort_is_mapped_per_adapter_and_never_passed_through_blind() {
        use crate::gateway::AdapterId;
        let (key, value) = effort_for(AdapterId::OpenAiCompat, "high").expect("openai-compatible");
        assert_eq!(key, "reasoning_effort");
        assert_eq!(value, serde_json::Value::from("high"));

        let (key, value) = effort_for(AdapterId::AnthropicNative, "high").expect("anthropic");
        assert_eq!(key, "thinking");
        assert_eq!(value["type"], "enabled");
        assert!(value["budget_tokens"].as_u64().unwrap() > 0);

        let (key, value) = effort_for(AdapterId::GoogleGemini, "low").expect("gemini maps it");
        assert_eq!(key, "thinkingConfig");
        assert!(value["thinkingBudget"].as_u64().unwrap() > 0);

        assert_eq!(effort_for(AdapterId::LlamaCpp, "high"), None);
        let said = unsupported_effort(AdapterId::LlamaCpp, "high");
        assert!(said.contains("llama_cpp") && said.contains("high"));
    }

    #[test]
    fn the_effort_budget_rises_with_the_rung() {
        use crate::gateway::AdapterId;
        for adapter in [AdapterId::AnthropicNative, AdapterId::GoogleGemini] {
            let budget = |effort: &str| {
                let (_, value) = effort_for(adapter, effort).expect("mapped");
                value["budget_tokens"]
                    .as_u64()
                    .or_else(|| value["thinkingBudget"].as_u64())
                    .expect("a budget")
            };
            assert!(budget("low") < budget("medium"), "{adapter:?}");
            assert!(budget("medium") < budget("high"), "{adapter:?}");
            assert!(budget("high") < budget("max"), "{adapter:?}");
        }
    }
}
