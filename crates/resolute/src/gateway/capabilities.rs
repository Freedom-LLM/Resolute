use super::AdapterId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdapterCapabilities {
    pub streaming: bool,
    pub tool_calls: bool,
    pub vision: bool,
    pub usage_reporting: bool,
    pub model_listing: bool,
}

pub const NO_USAGE_AVAILABLE: &str = "Usage data not available from this backend";

impl AdapterCapabilities {
    pub fn for_adapter(id: AdapterId) -> AdapterCapabilities {
        match id {
            AdapterId::OpenAiCompat => AdapterCapabilities {
                streaming: true,
                tool_calls: true,
                vision: true,
                usage_reporting: true,
                model_listing: true,
            },
            AdapterId::AnthropicNative => AdapterCapabilities {
                streaming: true,
                tool_calls: true,
                vision: true,
                usage_reporting: true,
                model_listing: true,
            },
            AdapterId::GoogleGemini => AdapterCapabilities {
                streaming: true,
                tool_calls: true,
                vision: true,
                usage_reporting: true,
                model_listing: false,
            },
            AdapterId::LlamaCpp => AdapterCapabilities {
                streaming: false,
                tool_calls: true,
                vision: false,
                usage_reporting: false,
                model_listing: false,
            },
        }
    }

    pub fn with_server_mode(mut self) -> AdapterCapabilities {
        self.streaming = true;
        self
    }

    pub fn usage_notice(&self) -> Option<&'static str> {
        (!self.usage_reporting).then_some(NO_USAGE_AVAILABLE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::ALL_ADAPTERS;

    #[test]
    fn every_launch_adapter_supports_tool_calls() {
        for id in ALL_ADAPTERS {
            assert!(AdapterCapabilities::for_adapter(id).tool_calls, "{id:?}");
        }
    }

    #[test]
    fn the_three_api_adapters_stream_and_llama_cpp_does_not() {
        for id in [
            AdapterId::OpenAiCompat,
            AdapterId::AnthropicNative,
            AdapterId::GoogleGemini,
        ] {
            assert!(AdapterCapabilities::for_adapter(id).streaming, "{id:?}");
        }
        assert!(!AdapterCapabilities::for_adapter(AdapterId::LlamaCpp).streaming);
    }

    #[test]
    fn llama_cpp_streams_in_server_mode() {
        let caps = AdapterCapabilities::for_adapter(AdapterId::LlamaCpp).with_server_mode();
        assert!(caps.streaming);
        assert!(!caps.usage_reporting);
    }

    #[test]
    fn a_backend_without_usage_reporting_gets_a_sentence_not_a_zero() {
        let local = AdapterCapabilities::for_adapter(AdapterId::LlamaCpp);
        assert_eq!(local.usage_notice(), Some(NO_USAGE_AVAILABLE));

        let api = AdapterCapabilities::for_adapter(AdapterId::OpenAiCompat);
        assert_eq!(api.usage_notice(), None);
    }

    #[test]
    fn model_listing_is_claimed_only_where_it_is_declared() {
        assert!(AdapterCapabilities::for_adapter(AdapterId::OpenAiCompat).model_listing);
        assert!(AdapterCapabilities::for_adapter(AdapterId::AnthropicNative).model_listing);
        assert!(!AdapterCapabilities::for_adapter(AdapterId::GoogleGemini).model_listing);
        assert!(!AdapterCapabilities::for_adapter(AdapterId::LlamaCpp).model_listing);
    }

    #[test]
    fn vision_follows_the_declared_table() {
        for id in [
            AdapterId::OpenAiCompat,
            AdapterId::AnthropicNative,
            AdapterId::GoogleGemini,
        ] {
            assert!(AdapterCapabilities::for_adapter(id).vision, "{id:?}");
        }
        assert!(!AdapterCapabilities::for_adapter(AdapterId::LlamaCpp).vision);
    }
}
