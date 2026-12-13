use super::{FieldSchema, PayloadTy, TypeSchema};

pub const EVENT_TYPE_COUNT: usize = 74;

pub static EVENT_TYPES: &[TypeSchema] = &[
    TypeSchema {
        name: "model_request",
        category: "Model",
        fields: &[
            FieldSchema { name: "request_id", ty: PayloadTy::Str, required: true },
            FieldSchema { name: "model", ty: PayloadTy::Str, required: true },
            FieldSchema { name: "provider", ty: PayloadTy::Str, required: true },
            FieldSchema { name: "attempt", ty: PayloadTy::Int, required: true },
            FieldSchema { name: "fallback", ty: PayloadTy::Int, required: true },
            FieldSchema { name: "parameters", ty: PayloadTy::Object, required: true },
            FieldSchema { name: "message_count", ty: PayloadTy::Int, required: true },
            FieldSchema { name: "input_tokens_estimate", ty: PayloadTy::Int, required: true },
            FieldSchema { name: "tools_offered", ty: PayloadTy::Array, required: true },
            FieldSchema { name: "snapshot", ty: PayloadTy::Object, required: true },
            FieldSchema { name: "endpoint", ty: PayloadTy::Str, required: false },
        ],
    },
    TypeSchema {
        name: "auxiliary_spend",
        category: "Cost",
        fields: &[
            FieldSchema { name: "source", ty: PayloadTy::Str, required: true },
            FieldSchema { name: "provider", ty: PayloadTy::Str, required: true },
            FieldSchema { name: "model_id", ty: PayloadTy::Str, required: true },
            FieldSchema { name: "usage", ty: PayloadTy::Free, required: true },
            FieldSchema { name: "result_count", ty: PayloadTy::Int, required: true },
            FieldSchema { name: "requested_results", ty: PayloadTy::Int, required: true },
            FieldSchema { name: "cost", ty: PayloadTy::Float, required: false },
            FieldSchema { name: "unpriced", ty: PayloadTy::Bool, required: false },
            FieldSchema { name: "exa_cost_estimate_usd", ty: PayloadTy::Float, required: false },
            FieldSchema { name: "price_status", ty: PayloadTy::Str, required: false },
            FieldSchema { name: "tokens_in", ty: PayloadTy::Int, required: false },
            FieldSchema { name: "tokens_out", ty: PayloadTy::Int, required: false },
            FieldSchema { name: "total_tokens", ty: PayloadTy::Int, required: false },
        ],
    },
    TypeSchema {
        name: "file_offer",
        category: "Tool",
        fields: &[
            FieldSchema { name: "offer_id", ty: PayloadTy::Str, required: true },
            FieldSchema { name: "name", ty: PayloadTy::Str, required: true },
            FieldSchema { name: "media_type", ty: PayloadTy::Str, required: true },
            FieldSchema { name: "bytes", ty: PayloadTy::Int, required: true },
            FieldSchema { name: "caption", ty: PayloadTy::Str, required: false },
            FieldSchema { name: "path", ty: PayloadTy::Str, required: true },
            FieldSchema { name: "source_identity", ty: PayloadTy::Str, required: false },
        ],
    },
    TypeSchema {
        name: "platform_file_kept",
        category: "User Interaction",
        fields: &[
            FieldSchema { name: "path", ty: PayloadTy::Str, required: true },
        ],
    },
    TypeSchema {
        name: "call_notice",
        category: "Session Lifecycle",
        fields: &[
            FieldSchema { name: "kind", ty: PayloadTy::Str, required: true },
            FieldSchema { name: "after_secs", ty: PayloadTy::Int, required: true },
            FieldSchema { name: "call_id", ty: PayloadTy::Str, required: true },
            FieldSchema { name: "message", ty: PayloadTy::Str, required: true },
        ],
    },
    TypeSchema {
        name: "session_start",
        category: "Session Lifecycle",
        fields: &[
            FieldSchema { name: "originated_from_hardware_wake", ty: PayloadTy::Bool, required: false },
            FieldSchema { name: "safety_roots", ty: PayloadTy::Array, required: false },
            FieldSchema { name: "hardware_sources", ty: PayloadTy::Array, required: false },
            FieldSchema { name: "safety_unknown_sources", ty: PayloadTy::Object, required: false },
            FieldSchema {
                name: "project_path",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "model_id",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "mode",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "parent_session",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "agent",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "wake_reason",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "config_snapshot",
                ty: PayloadTy::Object,
                required: true,
            },
            FieldSchema {
                name: "pid",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "chained",
                ty: PayloadTy::Bool,
                required: false,
            },
            FieldSchema {
                name: "project_folder",
                ty: PayloadTy::Object,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "project_folder_accepted",
        category: "Session Lifecycle",
        fields: &[
            FieldSchema { name: "project_folder", ty: PayloadTy::Object, required: true },
            FieldSchema { name: "accepted_by", ty: PayloadTy::Str, required: true },
        ],
    },
    TypeSchema {
        name: "session_state_change",
        category: "Session Lifecycle",
        fields: &[
            FieldSchema {
                name: "turn_in_progress",
                ty: PayloadTy::Bool,
                required: false,
            },
            FieldSchema {
                name: "from_state",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "to_state",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "reason",
                ty: PayloadTy::Str,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "resource_limit_hit",
        category: "Session Lifecycle",
        fields: &[
            FieldSchema {
                name: "limit_type",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "limit_value",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "current_value",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "action_taken",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "call_id",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "session_end",
        category: "Session Lifecycle",
        fields: &[
            FieldSchema {
                name: "final_state",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "total_turns",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "total_tool_calls",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "total_events",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "duration_sec",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "error",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "reason_given",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "error",
        category: "Session Lifecycle",
        fields: &[
            FieldSchema {
                name: "source",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "message",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "recoverable",
                ty: PayloadTy::Bool,
                required: true,
            },
            FieldSchema {
                name: "tool_seq",
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: "context",
                ty: PayloadTy::Object,
                required: false,
            },
            FieldSchema {
                name: "request_id",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "user_msg",
        category: "User Interaction",
        fields: &[
            FieldSchema {
                name: "not_stored",
                ty: PayloadTy::Bool,
                required: false,
            },
            FieldSchema {
                name: "content",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "displayed",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "from",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "chat_ticket",
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: "via",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "turn_start",
                ty: PayloadTy::Bool,
                required: false,
            },
            FieldSchema {
                name: "storage",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "blob_hash",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "stubbed_at_ingestion",
                ty: PayloadTy::Bool,
                required: false,
            },
            FieldSchema {
                name: "ingestion_threshold_bytes",
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: "ingestion_threshold_tokens",
                ty: PayloadTy::Int,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "plan_toggle",
        category: "User Interaction",
        fields: &[FieldSchema {
            name: "enabled",
            ty: PayloadTy::Bool,
            required: true,
        }],
    },
    TypeSchema {
        name: "context_toggle",
        category: "User Interaction",
        fields: &[FieldSchema {
            name: "enabled",
            ty: PayloadTy::Bool,
            required: true,
        }],
    },
    TypeSchema {
        name: "model_turn",
        category: "Model",
        fields: &[
            FieldSchema { name: "provider_content_blob_hash", ty: PayloadTy::Str, required: false },
            FieldSchema { name: "unpriced", ty: PayloadTy::Bool, required: false },
            FieldSchema { name: "request_id", ty: PayloadTy::Str, required: false },
            FieldSchema { name: "ttft_ms", ty: PayloadTy::Int, required: false },
            FieldSchema {
                name: "not_stored",
                ty: PayloadTy::Bool,
                required: false,
            },
            FieldSchema { name: "provider_content", ty: PayloadTy::Object, required: false },
            FieldSchema { name: "signed_anthropic_replay", ty: PayloadTy::Object, required: false },
            FieldSchema {
                name: "turn",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "content",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "tool_calls",
                ty: PayloadTy::Array,
                required: false,
            },
            FieldSchema {
                name: "finish_reason",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "tokens_in",
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: "tokens_in_scope",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "tokens_out",
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: crate::gateway::usage::CACHED_TOKENS,
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: crate::gateway::usage::CACHE_WRITE_TOKENS,
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: crate::gateway::usage::REASONING_TOKENS,
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: "latency_ms",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "cost",
                ty: PayloadTy::Float,
                required: false,
            },
            FieldSchema {
                name: "total_tokens",
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: "usage",
                ty: PayloadTy::Object,
                required: false,
            },
            FieldSchema {
                name: "usage_not_asked",
                ty: PayloadTy::Bool,
                required: false,
            },
            FieldSchema {
                name: "storage",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "blob_hash",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "model_change",
        category: "Model",
        fields: &[
            FieldSchema {
                name: "from_model",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "to_model",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "from_license_class",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "to_license_class",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "operator_initiated",
                ty: PayloadTy::Bool,
                required: true,
            },
            FieldSchema {
                name: "operator",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "model_fallback",
        category: "Model",
        fields: &[
            FieldSchema { name: "request_id", ty: PayloadTy::Str, required: false },
            FieldSchema {
                name: "from_model",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "to_model",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "reason",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "http_status",
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: "retry_attempt",
                ty: PayloadTy::Int,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "model_chain_exhausted",
        category: "Model",
        fields: &[
            FieldSchema {
                name: "primary_model",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "attempted",
                ty: PayloadTy::Array,
                required: true,
            },
            FieldSchema {
                name: "last_error",
                ty: PayloadTy::Str,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "tool_call",
        category: "Tool",
        fields: &[
            FieldSchema { name: "args_blob_hash", ty: PayloadTy::Str, required: false },
            FieldSchema {
                name: "tool",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "call_id",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "args",
                ty: PayloadTy::Object,
                required: true,
            },
            FieldSchema {
                name: "budget_remaining",
                ty: PayloadTy::Object,
                required: true,
            },
            FieldSchema {
                name: "idempotent",
                ty: PayloadTy::Bool,
                required: false,
            },
            FieldSchema {
                name: "requested_by",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "tool_result",
        category: "Tool",
        fields: &[
            FieldSchema {
                name: "not_stored",
                ty: PayloadTy::Bool,
                required: false,
            },
            FieldSchema { name: "refused", ty: PayloadTy::Bool, required: false },
            FieldSchema { name: "tool_was_not_run", ty: PayloadTy::Bool, required: false },
            FieldSchema { name: "sampling_session_used", ty: PayloadTy::Int, required: false },
            FieldSchema {
                name: "call_id",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "tool",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "success",
                ty: PayloadTy::NullableBool,
                required: true,
            },
            FieldSchema {
                name: "result",
                ty: PayloadTy::Object,
                required: true,
            },
            FieldSchema {
                name: "work_succeeded",
                ty: PayloadTy::Bool,
                required: false,
            },
            FieldSchema {
                name: "a_folder_read_held_a_lost_download",
                ty: PayloadTy::Bool,
                required: false,
            },
            FieldSchema {
                name: "a_read_reached_files_sent_on_a_platform",
                ty: PayloadTy::Bool,
                required: false,
            },
            FieldSchema {
                name: "the_tools_followed_cdpath",
                ty: PayloadTy::Bool,
                required: false,
            },
            FieldSchema {
                name: "error",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "duration_ms",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "storage",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "blob_hash",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "stubbed_at_ingestion",
                ty: PayloadTy::Bool,
                required: false,
            },
            FieldSchema {
                name: "ingestion_threshold_bytes",
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: "ingestion_threshold_tokens",
                ty: PayloadTy::Int,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "tool_budget_exceeded",
        category: "Tool",
        fields: &[
            FieldSchema {
                name: "tool",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "limit_type",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "limit_value",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "current_count",
                ty: PayloadTy::Int,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "perm_request",
        category: "Permission",
        fields: &[
            FieldSchema {
                name: "tool",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "call_id",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "action_class",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "classifier_layer",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "args_summary",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "sandbox",
                ty: PayloadTy::Object,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "perm_grant",
        category: "Permission",
        fields: &[
            FieldSchema {
                name: "call_id",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "decision",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "operator",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "tool",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema { name: "rebel_profile", ty: PayloadTy::Bool, required: false },
            FieldSchema {
                name: "scope",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "reason",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "private_network_approval",
        category: "Permission",
        fields: &[
            FieldSchema { name: "call_id", ty: PayloadTy::Str, required: true },
            FieldSchema { name: "source", ty: PayloadTy::Str, required: true },
            FieldSchema { name: "scope", ty: PayloadTy::Str, required: true },
            FieldSchema { name: "host", ty: PayloadTy::Str, required: true },
            FieldSchema { name: "peer", ty: PayloadTy::Str, required: true },
            FieldSchema { name: "transport", ty: PayloadTy::Str, required: true },
        ],
    },
    TypeSchema {
        name: "grant_revoked",
        category: "Permission",
        fields: &[
            FieldSchema {
                name: "grant_id",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "tool",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "operator",
                ty: PayloadTy::Str,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "mode_change",
        category: "Mode and Gate",
        fields: &[
            FieldSchema {
                name: "operator",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "action",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "mode",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "render_profile",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "stack",
                ty: PayloadTy::Array,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "gate_change",
        category: "Mode and Gate",
        fields: &[
            FieldSchema {
                name: "operator",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "from_gate",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "to_gate",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "mode",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "trigger",
                ty: PayloadTy::Str,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "lock_engaged",
        category: "Mode and Gate",
        fields: &[
            FieldSchema {
                name: "gate",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "reason",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "held_by",
                ty: PayloadTy::Str,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "recovery_unlocked",
        category: "Mode and Gate",
        fields: &[
            FieldSchema {
                name: "path",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "evidence_tool",
                ty: PayloadTy::Str,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "retry_exhausted",
        category: "Mode and Gate",
        fields: &[FieldSchema {
            name: "path",
            ty: PayloadTy::Str,
            required: true,
        }],
    },
    TypeSchema {
        name: "fragment_fired",
        category: "Mode and Gate",
        fields: &[
            FieldSchema {
                name: "trigger",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "mode",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "text",
                ty: PayloadTy::Str,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "lock_released",
        category: "Mode and Gate",
        fields: &[
            FieldSchema {
                name: "gate",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "reason",
                ty: PayloadTy::Str,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "unlock_override",
        category: "Mode and Gate",
        fields: &[
            FieldSchema {
                name: "gate",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "operator",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "reason",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "warning_acknowledged",
                ty: PayloadTy::Bool,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "mode_conflict_prompt",
        category: "Mode and Gate",
        fields: &[
            FieldSchema {
                name: "target_mode",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "conflicting_mode",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "overlapping_fields",
                ty: PayloadTy::Array,
                required: true,
            },
            FieldSchema {
                name: "refusal_reason",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "mode_resolution",
        category: "Mode and Gate",
        fields: &[
            FieldSchema {
                name: "field",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "chosen_mode",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "target_value",
                ty: PayloadTy::Free,
                required: true,
            },
            FieldSchema {
                name: "active_value",
                ty: PayloadTy::Free,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "plan_review_requested",
        category: "Mode and Gate",
        fields: &[FieldSchema {
            name: "plan_done_seq",
            ty: PayloadTy::Int,
            required: true,
        }],
    },
    TypeSchema {
        name: "plan_approved",
        category: "Mode and Gate",
        fields: &[
            FieldSchema {
                name: "reviewed_seq",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "approver",
                ty: PayloadTy::Str,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "plan_rejected",
        category: "Mode and Gate",
        fields: &[
            FieldSchema {
                name: "reviewed_seq",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "approver",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "reason",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "memory_loaded",
        category: "Memory",
        fields: &[
            FieldSchema {
                name: "index_file",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "topic_count",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "tokens_estimate",
                ty: PayloadTy::Int,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "memory_accessed",
        category: "Memory",
        fields: &[
            FieldSchema { name: "picker_finish", ty: PayloadTy::Str, required: false },
            FieldSchema {
                name: "action",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "query",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "topic",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "description",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "results",
                ty: PayloadTy::Array,
                required: false,
            },
            FieldSchema {
                name: "result_count",
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: "picked_by",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "model",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "usage",
                ty: PayloadTy::Object,
                required: false,
            },
            FieldSchema {
                name: "cost",
                ty: PayloadTy::Float,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "context_pruned",
        category: "Context Management",
        fields: &[
            FieldSchema {
                name: "pruned_spans",
                ty: PayloadTy::Array,
                required: true,
            },
            FieldSchema {
                name: "tokens_freed",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "forced",
                ty: PayloadTy::Bool,
                required: false,
            },
            FieldSchema {
                name: "released",
                ty: PayloadTy::Bool,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "stub_retrieved",
        category: "Context Management",
        fields: &[
            FieldSchema {
                name: "not_stored",
                ty: PayloadTy::Bool,
                required: false,
            },
            FieldSchema { name: "retrieval", ty: PayloadTy::Object, required: false },
            FieldSchema { name: "retrieved_bytes", ty: PayloadTy::Int, required: false },
            FieldSchema { name: "queued", ty: PayloadTy::Bool, required: false },
            FieldSchema {
                name: "retrieved_seq",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "verdict",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "superseding_write_seq",
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: "rerun_seq",
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: "content",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "storage",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "blob_hash",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "pin",
        category: "Context Management",
        fields: &[
            FieldSchema {
                name: "pinned_seq",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "pinned_by",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "reason",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "unpin",
        category: "Context Management",
        fields: &[
            FieldSchema {
                name: "unpinned_seq",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "unpinned_by",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "reason",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "context_compacted",
        category: "Context Management",
        fields: &[
            FieldSchema {
                name: "from_seq",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "to_seq",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "tokens_before",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "tokens_after",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "summary_model",
                ty: PayloadTy::Str,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "skill_invoked",
        category: "Skill",
        fields: &[
            FieldSchema {
                name: "skill",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "invocation",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "context_mode",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "args",
                ty: PayloadTy::Object,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "skill_auto_loaded",
        category: "Skill",
        fields: &[
            FieldSchema {
                name: "skill",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "trigger_path",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "trigger_event_seq",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "trigger_glob",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "slot_tokens",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "notice",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "also_matched",
                ty: PayloadTy::Array,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "skill_spawn",
        category: "Skill",
        fields: &[
            FieldSchema {
                name: "skill",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "child_session",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "goal",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "max_turns",
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: "timeout_sec",
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: "arguments",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "skill_loaded",
        category: "Skill",
        fields: &[
            FieldSchema {
                name: "skill",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "load_trigger",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "hook_commands",
                ty: PayloadTy::Array,
                required: false,
            },
            FieldSchema {
                name: "hook_results",
                ty: PayloadTy::Array,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "hook_fired",
        category: "Plugin and Hook",
        fields: &[
            FieldSchema {
                name: "hook",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "event",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "response",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "reason",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "stopped",
                ty: PayloadTy::Bool,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "subagent_spawn",
        category: "Sub-Agent and Agent Team",
        fields: &[
            FieldSchema {
                name: "child_session",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "parent_session",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "goal",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "context",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "inherited_mode",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "inherited_permissions",
                ty: PayloadTy::Array,
                required: false,
            },
            FieldSchema {
                name: "max_turns",
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: "timeout_sec",
                ty: PayloadTy::Int,
                required: false,
            },
            FieldSchema {
                name: "spawn_source",
                ty: PayloadTy::Str,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "agent_message",
        category: "Sub-Agent and Agent Team",
        fields: &[
            FieldSchema { name: "approval", ty: PayloadTy::Object, required: false },
            FieldSchema { name: "originated_from_hardware_wake", ty: PayloadTy::Bool, required: false },
            FieldSchema { name: "safety_roots", ty: PayloadTy::Array, required: false },
            FieldSchema { name: "hardware_sources", ty: PayloadTy::Array, required: false },
            FieldSchema { name: "safety_unknown_sources", ty: PayloadTy::Object, required: false },
            FieldSchema { name: "sent_from_session", ty: PayloadTy::Str, required: false },
            FieldSchema { name: "call_id", ty: PayloadTy::Str, required: false },
            FieldSchema {
                name: "sender",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "recipient",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "message_type",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "content",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "priority",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "delivery",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "delivered_ts",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "model_retry",
        category: "Model",
        fields: &[
            FieldSchema { name: "request_id", ty: PayloadTy::Str, required: false },
            FieldSchema {
                name: "model_id",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "attempt",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "waited_ms",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "why",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "http_status",
                ty: PayloadTy::Int,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "agent_message_not_delivered",
        category: "Sub-Agent and Agent Team",
        fields: &[
            FieldSchema {
                name: "sender",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "recipient",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "message_type",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "reason",
                ty: PayloadTy::Str,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "task_assigned",
        category: "Sub-Agent and Agent Team",
        fields: &[
            FieldSchema {
                name: "task_id",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "assigner",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "assignee",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "description",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "priority",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "deadline",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "team",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "task_completed",
        category: "Sub-Agent and Agent Team",
        fields: &[
            FieldSchema {
                name: "task_id",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "assignee",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "assigner",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "result",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "success",
                ty: PayloadTy::Bool,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "canary_report",
        category: "Canary",
        fields: &[
            FieldSchema { name: "canary_event_id", ty: PayloadTy::Str, required: false },
            FieldSchema {
                name: "canary_id",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "canary_name",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "metrics",
                ty: PayloadTy::Object,
                required: true,
            },
            FieldSchema {
                name: "interval_sec",
                ty: PayloadTy::Int,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "canary_alert",
        category: "Canary",
        fields: &[
            FieldSchema { name: "canary_event_id", ty: PayloadTy::Str, required: false },
            FieldSchema { name: "control_action", ty: PayloadTy::Str, required: false },
            FieldSchema {
                name: "canary_id",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "canary_name",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "alert",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "alert_value",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema { name: "fired_at", ty: PayloadTy::Str, required: false },
            FieldSchema { name: "runtime_sec", ty: PayloadTy::Int, required: false },
            FieldSchema { name: "action_note", ty: PayloadTy::Str, required: false },
            FieldSchema {
                name: "threshold",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "canary_complete",
        category: "Canary",
        fields: &[
            FieldSchema { name: "canary_event_id", ty: PayloadTy::Str, required: false },
            FieldSchema {
                name: "canary_id",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "canary_name",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "criteria",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "final_metrics",
                ty: PayloadTy::Object,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "canary_killed",
        category: "Canary",
        fields: &[
            FieldSchema { name: "canary_event_id", ty: PayloadTy::Str, required: false },
            FieldSchema {
                name: "canary_id",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "canary_name",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "killed_by",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "reason",
                ty: PayloadTy::Str,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "file_restored",
        category: "File History",
        fields: &[
            FieldSchema {
                name: "path",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "restored_from_seq",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "before_hash",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "after_hash",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "cascade",
                ty: PayloadTy::Bool,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "mcp_tool_added",
        category: "MCP",
        fields: &[
            FieldSchema {
                name: "server",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "tool_name",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "tool_prefix",
                ty: PayloadTy::Str,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "mcp_resource_updated",
        category: "MCP",
        fields: &[
            FieldSchema {
                name: "server",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "resource_uri",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "change_type",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "mcp_relay",
        category: "MCP",
        fields: &[
            FieldSchema {
                name: "source_server",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "target_server",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "tool",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "result_size",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "duration_ms",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "depth",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "sampling_usage",
                ty: PayloadTy::Object,
                required: false,
            },
            FieldSchema {
                name: "error",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "arguments",
                ty: PayloadTy::Object,
                required: false,
            },
            FieldSchema {
                name: "result",
                ty: PayloadTy::Free,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "mcp_relay_depth_exceeded",
        category: "MCP",
        fields: &[
            FieldSchema {
                name: "source_server",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "target_server",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "tool",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "depth",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "max_depth",
                ty: PayloadTy::Int,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "mcp_relay_sampling",
        category: "MCP",
        fields: &[
            FieldSchema { name: "sampling_session_used", ty: PayloadTy::Int, required: false },
            FieldSchema {
                name: "source_server",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "target_server",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "usage",
                ty: PayloadTy::Object,
                required: true,
            },
            FieldSchema {
                name: "duration_ms",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "withheld",
                ty: PayloadTy::Bool,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "mcp_relay_canceled",
        category: "MCP",
        fields: &[
            FieldSchema {
                name: "source_server",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "target_server",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "tool",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "reason",
                ty: PayloadTy::Str,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "mcp_sampling_served",
        category: "MCP",
        fields: &[
            FieldSchema { name: "sampling_session_used", ty: PayloadTy::Int, required: false },
            FieldSchema {
                name: "server",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "model_id",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "usage",
                ty: PayloadTy::Object,
                required: true,
            },
            FieldSchema {
                name: "duration_ms",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "cost",
                ty: PayloadTy::Float,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "mcp_elicitation",
        category: "MCP",
        fields: &[
            FieldSchema {
                name: "direction",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "peer",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "message",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "outcome",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "duration_ms",
                ty: PayloadTy::Int,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "mcp_progress",
        category: "MCP",
        fields: &[
            FieldSchema {
                name: "server",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "token",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "progress",
                ty: PayloadTy::Float,
                required: true,
            },
            FieldSchema {
                name: "total",
                ty: PayloadTy::Float,
                required: false,
            },
            FieldSchema {
                name: "message",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "mcp_log",
        category: "MCP",
        fields: &[
            FieldSchema {
                name: "server",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "level",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "logger",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "message",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "truncated",
                ty: PayloadTy::Bool,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "catastrophic_override",
        category: "Security",
        fields: &[
            FieldSchema {
                name: "command",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "pattern_matched",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "route",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "operator_response",
                ty: PayloadTy::Str,
                required: false,
            },
        ],
    },
    TypeSchema {
        name: "record_exported",
        category: "Security",
        fields: &[
            FieldSchema {
                name: "path",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "bytes",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "events",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "payloads",
                ty: PayloadTy::Int,
                required: true,
            },
            FieldSchema {
                name: "truncated",
                ty: PayloadTy::Bool,
                required: true,
            },
            FieldSchema {
                name: "chain_state",
                ty: PayloadTy::Str,
                required: true,
            },
        ],
    },
    TypeSchema {
        name: "metric_reported",
        category: "Project Management",
        fields: &[
            FieldSchema {
                name: "metric",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "value",
                ty: PayloadTy::Free,
                required: true,
            },
            FieldSchema {
                name: "reporter",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "project",
                ty: PayloadTy::Str,
                required: true,
            },
            FieldSchema {
                name: "task_id",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "reported_ts",
                ty: PayloadTy::Str,
                required: false,
            },
            FieldSchema {
                name: "reported_seq",
                ty: PayloadTy::Int,
                required: false,
            },
        ],
    },
];
