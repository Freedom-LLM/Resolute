use crate::gateway::{CompletionRequest, Message, Role};

pub const UNKNOWN_WINDOW: u32 = 32768;
pub const MARGIN_PERCENT: u64 = 15;
pub const OUTPUT_RESERVE: u32 = 4096;
pub const IMAGE_TOKENS: u64 = 1600;
pub const BYTES_PER_TOKEN_TYPICAL: u64 = 4;
pub const BYTES_PER_TOKEN_DENSEST: u128 = 2;
pub const MANUAL_SECTION: &str = "\"When a request does not fit the model's window\"";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomStep {
    OldResults,
    Pins,
    OlderTurns,
}

impl RoomStep {
    pub const IN_ORDER: [RoomStep; 3] = [RoomStep::OldResults, RoomStep::Pins, RoomStep::OlderTurns];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Fits,
    Over { needed: u64, window: u32 },
    ProtectedOver { needed: u64, window: u32, mostly_mcp_tools: Option<ToolDeclarations> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolDeclarations {
    pub count: usize,
    pub from_mcp: usize,
    pub bytes: u64,
    pub tokens: u64,
}

fn message_bytes(message: &Message) -> (u64, u64) {
    let mut bytes = message.content.len() as u64;
    for call in &message.tool_calls {
        bytes += call.to_json().to_string().len() as u64;
    }
    if let Some(content) = &message.provider_content {
        bytes += content.encode_provider_content().to_string().len() as u64;
    }
    (bytes, message.images.len() as u64)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Measured {
    pub bytes: u64,
    pub tokens: u64,
}

fn tools_bytes(request: &CompletionRequest) -> u64 {
    request.tools.iter().map(|tool| tool.to_string().len() as u64).sum()
}

fn output_reserve(request: &CompletionRequest, window: u32) -> u64 {
    u64::from(request.max_tokens.unwrap_or(OUTPUT_RESERVE.min(window / 8)))
}

fn sized<'a>(request: &CompletionRequest, messages: impl Iterator<Item = &'a Message>) -> (u64, u64) {
    messages
        .map(message_bytes)
        .fold((tools_bytes(request), 0), |(b, i), (mb, mi)| (b + mb, i + mi))
}

pub fn request_bytes(request: &CompletionRequest) -> u64 {
    sized(request, request.messages.iter()).0
}

pub(crate) fn estimated_tokens(bytes: u64, images: u64, measured: Option<Measured>) -> u64 {
    let typical = u128::from(bytes).div_ceil(u128::from(BYTES_PER_TOKEN_TYPICAL)) * u128::from(100 + MARGIN_PERCENT) / 100;
    let calibrated = measured
        .filter(|m| m.bytes > 0 && m.tokens > 0)
        .map_or(0, |m| {
            let tokens = u128::from(m.tokens).min(u128::from(m.bytes) / BYTES_PER_TOKEN_DENSEST);
            (u128::from(bytes) * tokens / u128::from(m.bytes)) * 105 / 100
        });
    (typical.max(calibrated) + u128::from(images) * u128::from(IMAGE_TOKENS)).min(u128::from(u64::MAX)) as u64
}

pub fn judge(request: &CompletionRequest, window: u32, measured: Option<Measured>) -> Fit {
    let window = match window {
        0 => UNKNOWN_WINDOW,
        known => known,
    };
    let room = u64::from(window);
    let reserved = output_reserve(request, window);
    let system = request.messages.iter().filter(|m| m.role == Role::System);
    let latest = request.messages.iter().rev().find(|m| m.role == Role::User);
    let (bytes, images) = sized(request, system.chain(latest));
    let protected = estimated_tokens(bytes, images, measured) + reserved;
    if protected > room {
        let from_mcp: Vec<&serde_json::Value> = request.tools.iter().filter(|tool| crate::mcp::stdio::offered_by_an_mcp_server(tool)).collect();
        let mcp_bytes: u64 = from_mcp.iter().map(|tool| tool.to_string().len() as u64).sum();
        let tools = tools_bytes(request);
        let mostly_mcp_tools = (estimated_tokens(mcp_bytes, 0, measured).saturating_mul(2) >= estimated_tokens(bytes, images, measured)).then(|| ToolDeclarations {
            count: request.tools.len(),
            from_mcp: from_mcp.len(),
            bytes: tools,
            tokens: estimated_tokens(tools, 0, measured),
        });
        return Fit::ProtectedOver { needed: protected, window, mostly_mcp_tools };
    }
    let (bytes, images) = sized(request, request.messages.iter());
    let needed = estimated_tokens(bytes, images, measured) + reserved;
    match needed > room {
        true => Fit::Over { needed, window },
        false => Fit::Fits,
    }
}

pub fn does_not_fit(model: &str, fit: Fit, tried: bool) -> String {
    format!("This turn was not sent to `{model}`. {}", why_it_does_not_fit(model, fit, tried))
}

pub fn why_it_does_not_fit(model: &str, fit: Fit, tried: bool) -> String {
    let (needed, window, protected, mostly_mcp_tools) = match fit {
        Fit::Fits => return String::new(),
        Fit::Over { needed, window } => (needed, window, false, None),
        Fit::ProtectedOver { needed, window, mostly_mcp_tools } => (needed, window, true, mostly_mcp_tools),
    };
    if let Some(ToolDeclarations { count, from_mcp, bytes, tokens }) = mostly_mcp_tools {
        return format!(
            "It needs about {needed} tokens and the model's window is {window}. The {count} tool declarations offered to the model, \
             {from_mcp} of them from connected MCP servers, take {bytes} bytes, about {tokens} tokens, and the MCP ones alone are at least half of what is never cut. \
             A request that does not fit is never sent, because a server may cut its start without saying so. \
             To get past it: remove an MCP server this session does not need and start a new session; \
             or use a model with a larger window, or raise a window Resolute records too low \
             (`resolute models edit {model} --window <tokens>`, or `[model] context_length` for the configured model), \
             or shorten the message. The manual explains each step under {MANUAL_SECTION}."
        );
    }
    let what = match (protected, tried) {
        (true, _) => "The session's instructions, its safety rules and your latest message alone do not fit, and none of them is ever cut",
        (false, true) => "Resolute set old results aside, released pinned results and summarized older turns, and it still does not fit",
        (false, false) => "There was nothing left to set aside, release or summarize",
    };
    format!(
        "It needs about {needed} tokens and the model's window is {window}. {what}. \
         A request that does not fit is never sent, because a server may cut its start without saying so. \
         To get past it: use a model with a larger window, or raise a window Resolute records too low \
         (`resolute models edit {model} --window <tokens>`, or `[model] context_length` for the configured model), \
         or start a new session, or shorten the message. The manual explains each step under {MANUAL_SECTION}."
    )
}

pub fn the_window_is_unknown(model: &str) -> String {
    format!(
        "Resolute does not know the context window of `{model}`, so it holds every request to {UNKNOWN_WINDOW} tokens. \
         Set `[model] context_length` to the model's real window to use all of it; the manual explains how to find it under \
         {MANUAL_SECTION}."
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_request_that_does_not_fit_names_the_setting_that_raises_an_installed_models_window() {
        for fit in [super::Fit::Over { needed: 12_000, window: 8_000 }, super::Fit::ProtectedOver { needed: 12_000, window: 8_000, mostly_mcp_tools: None }] {
            let said = super::does_not_fit("vendor/added", fit, true);
            assert!(
                said.contains("resolute models edit vendor/added --window <tokens>"),
                "the refusal does not say how to raise the window of the model it names, which `[model] context_length` cannot do for an installed model: {said}"
            );
            assert!(said.contains("[model] context_length"), "the configured model's setting is no longer named: {said}");
        }
    }

    use super::*;

    fn request(system: usize, history: usize, latest: usize) -> CompletionRequest {
        let mut messages = vec![Message::new(Role::System, "s".repeat(system))];
        if history > 0 {
            messages.push(Message::new(Role::User, "h".repeat(history)));
            messages.push(Message::new(Role::Assistant, "ok"));
        }
        messages.push(Message::new(Role::User, "u".repeat(latest)));
        CompletionRequest::new("m", messages)
    }

    #[test]
    fn a_request_inside_the_window_fits() {
        assert_eq!(judge(&request(4_000, 4_000, 400), 32_768, None), Fit::Fits);
    }

    #[test]
    fn history_past_the_window_is_over_and_the_protected_part_alone_is_not() {
        let fit = judge(&request(4_000, 200_000, 400), 32_768, None);
        assert!(matches!(fit, Fit::Over { .. }), "history past the window was not over: {fit:?}");
    }

    #[test]
    fn instructions_and_the_latest_message_past_the_window_are_protected_over() {
        let system = judge(&request(200_000, 0, 400), 32_768, None);
        assert!(matches!(system, Fit::ProtectedOver { .. }), "instructions past the window: {system:?}");
        let latest = judge(&request(4_000, 0, 200_000), 32_768, None);
        assert!(matches!(latest, Fit::ProtectedOver { .. }), "a latest message past the window: {latest:?}");
    }

    #[test]
    fn an_unknown_window_is_held_to_the_conservative_one() {
        let fit = judge(&request(4_000, 200_000, 400), 0, None);
        assert_eq!(
            fit,
            Fit::Over { needed: match judge(&request(4_000, 200_000, 400), UNKNOWN_WINDOW, None) { Fit::Over { needed, .. } => needed, other => panic!("{other:?}") }, window: UNKNOWN_WINDOW },
            "a window of 0 was not held to {UNKNOWN_WINDOW}"
        );
    }

    #[test]
    fn a_measured_ratio_denser_than_four_bytes_a_token_raises_the_estimate() {
        let dense = Measured { bytes: 30_000, tokens: 15_000 };
        assert_eq!(judge(&request(4_000, 60_000, 400), 32_768, None), Fit::Fits);
        assert!(
            matches!(judge(&request(4_000, 60_000, 400), 32_768, Some(dense)), Fit::Over { .. }),
            "a server that counts two bytes a token did not raise the estimate"
        );
    }

    #[test]
    fn a_measured_ratio_is_never_taken_as_denser_than_two_bytes_a_token() {
        let impossible = Measured { bytes: 40_000, tokens: 40_000 };
        assert_eq!(
            judge(&request(4_000, 30_000, 400), 32_768, Some(impossible)),
            Fit::Fits,
            "a server that claimed a token a byte made an ordinary request look too large"
        );
    }

    #[test]
    fn a_refusal_driven_by_tool_declarations_names_them_and_how_to_offer_fewer() {
        let declared = |tools: usize, from_mcp: usize| -> Vec<serde_json::Value> {
            (0..tools)
                .map(|n| {
                    let name = if n < tools - from_mcp { format!("native_{n}") } else { format!("mcp__big__tool_{n}") };
                    serde_json::json!({"type": "function", "function": {"name": name, "description": "d".repeat(600)}})
                })
                .collect()
        };
        let mut heavy = request(2_000, 0, 200);
        heavy.tools = declared(300, 270);
        let fit = judge(&heavy, 32_768, None);
        assert!(matches!(fit, Fit::ProtectedOver { .. }), "the control failed: 300 large tool declarations fit a 32768-token window: {fit:?}");
        let said = does_not_fit("vendor/model", fit, false);
        let bytes = tools_bytes(&heavy);
        for named in ["300 tool declarations".to_string(), "270 of them from connected MCP servers".to_string(), "shorten the message".to_string(), format!("{bytes} bytes"), format!("about {} tokens", estimated_tokens(bytes, 0, None)), "remove an MCP server".to_string(), "and start a new session".to_string()] {
            assert!(said.contains(&named), "a refusal driven by tool declarations does not say {named:?}: {said}");
        }
        for retired in ["tools_per_server", "Tools per server", "Settings -> MCP", "lower"] {
            assert!(!said.contains(retired), "a refusal driven by tool declarations still points at the retired tool limit ({retired:?}): {said}");
        }
        let mut pictured = request(2_000, 0, 200);
        pictured.tools = declared(300, 270);
        if let Some(latest) = pictured.messages.last_mut() {
            latest.images = (0..40).map(|_| crate::gateway::ImagePart { media_type: "image/png".into(), data: "AAAA".into() }).collect();
        }
        let fit = judge(&pictured, 32_768, None);
        assert!(matches!(fit, Fit::ProtectedOver { .. }), "the control failed: {fit:?}");
        let said = does_not_fit("vendor/model", fit, false);
        assert!(!said.contains("remove an MCP server"), "a refusal driven by 40 images in the latest message blames the MCP tools: {said}");
        let mut native = request(2_000, 0, 200);
        native.tools = declared(300, 0);
        let fit = judge(&native, 32_768, None);
        assert!(matches!(fit, Fit::ProtectedOver { .. }), "the control failed: 300 large native declarations fit: {fit:?}");
        let said = does_not_fit("vendor/model", fit, false);
        assert!(!said.contains("remove an MCP server") && !said.contains("MCP server"), "a refusal driven by tools that are not from MCP servers points at MCP: {said}");
        let mut instructions = request(200_000, 0, 400);
        instructions.tools = declared(3, 2);
        let fit = judge(&instructions, 32_768, None);
        assert!(matches!(fit, Fit::ProtectedOver { .. }), "the control failed: {fit:?}");
        let said = does_not_fit("vendor/model", fit, false);
        assert!(!said.contains("remove an MCP server") && !said.contains("tool declarations"), "a refusal driven by long instructions blames the tools: {said}");
    }

    #[test]
    fn tool_schemas_and_reserved_output_are_counted() {
        let mut with_tools = request(1_000, 0, 100);
        with_tools.tools = vec![serde_json::json!({"description": "d".repeat(150_000)})];
        assert!(matches!(judge(&with_tools, 32_768, None), Fit::ProtectedOver { .. }), "tool schemas were not counted");
        let mut reserving = request(1_000, 0, 100);
        reserving.max_tokens = Some(40_000);
        assert!(matches!(judge(&reserving, 32_768, None), Fit::ProtectedOver { .. }), "the reserved output was not counted");
    }
}
