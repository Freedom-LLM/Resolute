use super::{CompletionRequest, Message, Role};

use serde_json::{Map, Value, json};

pub fn anthropic(request: &CompletionRequest, stream: bool) -> Value {
    let mut map = Map::new();
    map.insert("model".into(), json!(request.model));
    map.insert("stream".into(), json!(stream));

    let system: Vec<&str> = request
        .messages
        .iter()
        .filter(|m| m.role == Role::System)
        .map(|m| m.content.as_str())
        .collect();
    if !system.is_empty() {
        map.insert("system".into(), json!(system.join("\n\n")));
    }

    let latest_user = request.messages.iter().rposition(|message| message.role == Role::User);
    map.insert(
        "messages".into(),
        Value::Array(
            request
                .messages
                .iter()
                .enumerate()
                .filter(|(_, m)| m.role != Role::System)
                .filter_map(|(index, message)| { let message = anthropic_message(message, latest_user.is_none_or(|latest| index > latest)); (!message["content"].as_array().is_some_and(Vec::is_empty)).then_some(message) })
                .collect(),
        ),
    );

    let thinking_budget = request.extra.get("thinking").and_then(|thinking| thinking.get("budget_tokens")).and_then(Value::as_u64);
    let ceiling = request.max_tokens.map(u64::from).unwrap_or_else(|| thinking_budget.map_or(u64::from(DEFAULT_MAX_TOKENS), |budget| if budget < u64::from(DEFAULT_MAX_TOKENS) { u64::from(DEFAULT_MAX_TOKENS) } else { budget.saturating_add(u64::from(DEFAULT_MAX_TOKENS)).min(u64::from(LOWEST_THINKING_OUTPUT_LIMIT)) }));
    map.insert("max_tokens".into(), json!(ceiling));

    if let Some(t) = request.temperature {
        map.insert("temperature".into(), json!(t));
    }
    if let Some(p) = request.top_p {
        map.insert("top_p".into(), json!(p));
    }
    if !request.stop.is_empty() {
        map.insert("stop_sequences".into(), json!(request.stop));
    }
    if !request.tools.is_empty() {
        map.insert(
            "tools".into(),
            Value::Array(request.tools.iter().map(anthropic_tool).collect()),
        );
    }
    for (k, v) in &request.extra {
        map.entry(k.clone()).or_insert_with(|| v.clone());
    }
    if let Some(budget) = thinking_budget
        && let Some(thinking) = map.get_mut("thinking").and_then(Value::as_object_mut)
    {
        let thinking_cap = ceiling.saturating_sub(u64::from(DEFAULT_MAX_TOKENS)).max(LOWEST_THINKING_BUDGET);
        thinking.insert("budget_tokens".into(), json!(budget.min(thinking_cap).min(ceiling.saturating_sub(1))));
    }
    Value::Object(map)
}

const DEFAULT_MAX_TOKENS: u32 = 8192;

const LOWEST_THINKING_OUTPUT_LIMIT: u32 = 32_000;

const LOWEST_THINKING_BUDGET: u64 = 1024;

fn anthropic_message(message: &Message, keep_thinking: bool) -> Value {
    if message.role == Role::Tool {
        let content = match message.images.is_empty() {
            true => json!(message.content),
            false => {
                let mut blocks = vec![json!({"type": "text", "text": message.content})];
                blocks.extend(message.images.iter().map(|image| {
                    json!({
                        "type": "image",
                        "source": {"type": "base64", "media_type": image.media_type, "data": image.data},
                    })
                }));
                Value::Array(blocks)
            }
        };
        return json!({
            "role": "user",
            "content": [{
                "type": "tool_result",
                "tool_use_id": message.call_id.clone().unwrap_or_default(),
                "content": content,
            }],
        });
    }

    let role = match message.role {
        Role::Assistant => "assistant",
        _ => "user",
    };

    if message.role == Role::Assistant
        && let Some(super::ProviderContent::Anthropic(blocks)) = &message.provider_content
    {
        let kept: Vec<&Value> = blocks.iter().filter(|block| keep_thinking || !matches!(block.get("type").and_then(Value::as_str), Some("thinking" | "redacted_thinking"))).collect();
        return json!({"role": role, "content": kept});
    }

    if message.role == Role::Assistant && !message.tool_calls.is_empty() {
        let mut blocks: Vec<Value> = Vec::new();
        if !message.content.is_empty() {
            blocks.push(json!({"type": "text", "text": message.content}));
        }
        for call in &message.tool_calls {
            blocks.push(json!({
                "type": "tool_use",
                "id": call.call_id,
                "name": call.tool,
                "input": Value::Object(call.args.clone()),
            }));
        }
        return json!({"role": role, "content": blocks});
    }

    json!({"role": role, "content": message.content})
}

fn anthropic_tool(tool: &Value) -> Value {
    let function = tool.get("function").unwrap_or(tool);
    json!({
        "name": function.get("name").cloned().unwrap_or(Value::Null),
        "description": function.get("description").cloned().unwrap_or(json!("")),
        "input_schema": function
            .get("parameters")
            .cloned()
            .unwrap_or(json!({"type": "object", "properties": {}})),
    })
}

pub fn gemini(request: &CompletionRequest) -> Value {
    let mut map = Map::new();

    let system: Vec<&str> = request
        .messages
        .iter()
        .filter(|m| m.role == Role::System)
        .map(|m| m.content.as_str())
        .collect();
    if !system.is_empty() {
        map.insert(
            "systemInstruction".into(),
            json!({"parts": [{"text": system.join("\n\n")}]}),
        );
    }

    map.insert(
        "contents".into(),
        Value::Array(
            request
                .messages
                .iter()
                .enumerate()
                .filter(|(_, message)| message.role != Role::System)
                .map(|(index, message)| {
                    let mut content = gemini_content(message);
                    if message.role == Role::Tool
                        && let Some(native_id) = request.messages[..index].iter().rev().find_map(|previous| {
                            let call_index = previous.tool_calls.iter().position(|call| Some(call.call_id.as_str()) == message.call_id.as_deref())?;
                            let Some(super::ProviderContent::Gemini(parts)) = &previous.provider_content else { return None; };
                            parts.iter().filter(|part| part.get("thought").and_then(Value::as_bool) != Some(true)).filter_map(|part| part.get("functionCall")).nth(call_index)?.get("id").cloned()
                        })
                    {
                        content["parts"][0]["functionResponse"]["id"] = native_id;
                    }
                    content
                })
                .collect(),
        ),
    );

    let mut generation = Map::new();
    if let Some(t) = request.temperature {
        generation.insert("temperature".into(), json!(t));
    }
    if let Some(t) = request.max_tokens {
        generation.insert("maxOutputTokens".into(), json!(t));
    }
    if let Some(p) = request.top_p {
        generation.insert("topP".into(), json!(p));
    }
    if !request.stop.is_empty() {
        generation.insert("stopSequences".into(), json!(request.stop));
    }
    if !generation.is_empty() {
        map.insert("generationConfig".into(), Value::Object(generation));
    }

    if !request.tools.is_empty() {
        map.insert(
            "tools".into(),
            json!([{
                "functionDeclarations": request
                    .tools
                    .iter()
                    .map(gemini_tool)
                    .collect::<Vec<_>>()
            }]),
        );
    }
    for (k, v) in &request.extra {
        map.entry(k.clone()).or_insert_with(|| v.clone());
    }
    Value::Object(map)
}

fn gemini_content(message: &Message) -> Value {
    if message.role == Role::Tool {
        let mut parts = vec![json!({
            "functionResponse": {
                "name": super::gemini::name_of_call(message.call_id.as_deref().unwrap_or_default()),
                "response": {"result": message.content},
            }
        })];
        parts.extend(message.images.iter().map(|image| {
            json!({"inlineData": {"mimeType": image.media_type, "data": image.data}})
        }));
        return json!({"role": "user", "parts": parts});
    }

    let role = match message.role {
        Role::Assistant => "model",
        _ => "user",
    };

    if message.role == Role::Assistant
        && let Some(super::ProviderContent::Gemini(parts)) = &message.provider_content
    {
        return json!({"role": role, "parts": parts});
    }

    if message.role == Role::Assistant && !message.tool_calls.is_empty() {
        let mut parts: Vec<Value> = Vec::new();
        if !message.content.is_empty() {
            parts.push(json!({"text": message.content}));
        }
        for call in &message.tool_calls {
            parts.push(json!({
                "functionCall": {
                    "name": call.tool,
                    "args": Value::Object(call.args.clone()),
                }
            }));
        }
        return json!({"role": role, "parts": parts});
    }

    json!({"role": role, "parts": [{"text": message.content}]})
}

fn gemini_tool(tool: &Value) -> Value {
    let function = tool.get("function").unwrap_or(tool);
    json!({
        "name": function.get("name").cloned().unwrap_or(Value::Null),
        "description": function.get("description").cloned().unwrap_or(json!("")),
        "parameters": function
            .get("parameters")
            .cloned()
            .unwrap_or(json!({"type": "object", "properties": {}})),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::ToolCall;

    fn a_tool_answer_with_a_picture() -> CompletionRequest {
        let mut answered = Message::tool_result("call_1", "[image: a chart]");
        answered.images.push(crate::gateway::ImagePart {
            media_type: "image/png".into(),
            data: "AAAA".into(),
        });
        let mut request = request();
        request.messages.push(answered);
        request
    }

    #[test]
    fn an_image_a_tool_returned_rides_in_the_anthropic_tool_result() {
        let body = anthropic(&a_tool_answer_with_a_picture(), false);
        let content = &body["messages"][1]["content"][0]["content"];
        assert_eq!(content[0]["text"], "[image: a chart]");
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["source"]["media_type"], "image/png");
        assert_eq!(content[1]["source"]["data"], "AAAA");
    }

    #[test]
    fn an_image_a_tool_returned_rides_beside_the_gemini_function_response() {
        let body = gemini(&a_tool_answer_with_a_picture());
        let parts = &body["contents"][1]["parts"];
        assert!(parts[0].get("functionResponse").is_some(), "{body}");
        assert_eq!(parts[1]["inlineData"]["mimeType"], "image/png");
        assert_eq!(parts[1]["inlineData"]["data"], "AAAA");
    }

    fn request() -> CompletionRequest {
        CompletionRequest {
            is_retry: false,
            model: "test/model".into(),
            messages: vec![
                Message {
                    provider_content: None,
                    role: Role::System,
                    content: "You are Resolute.".into(),
                    call_id: None,
                    tool_calls: Vec::new(),
                    images: Vec::new(),
                    said_by: None,
                },
                Message {
                    provider_content: None,
                    role: Role::User,
                    content: "list the files".into(),
                    call_id: None,
                    tool_calls: Vec::new(),
                    images: Vec::new(),
                    said_by: None,
                },
            ],
            tools: vec![json!({
                "type": "function",
                "function": {
                    "name": "Glob",
                    "description": "Finds files.",
                    "parameters": {"type": "object", "properties": {"pattern": {"type": "string"}}},
                }
            })],
            temperature: Some(0.2),
            max_tokens: None,
            stream: false,
            top_p: None,
            stop: Vec::new(),
            extra: Default::default(),
        }
    }

    #[test]
    fn anthropic_lifts_the_system_prompt_out_of_the_messages() {
        let body = anthropic(&request(), false);
        assert_eq!(body["system"], "You are Resolute.");
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(
            messages.len(),
            1,
            "the system message must not remain: {messages:?}"
        );
        assert_eq!(messages[0]["role"], "user");
    }

    #[test]
    fn anthropic_always_sends_max_tokens_because_the_api_requires_it() {
        let body = anthropic(&request(), false);
        assert_eq!(body["max_tokens"], 8192);
        let mut with = request();
        with.max_tokens = Some(1000);
        assert_eq!(anthropic(&with, false)["max_tokens"], 1000);
    }

    #[test]
    fn anthropic_joins_every_system_slot_rather_than_taking_the_first() {
        let mut r = request();
        r.messages.insert(
            1,
            Message {
                provider_content: None,
                role: Role::System,
                content: "Mode: Deep Reasoning".into(),
                call_id: None,
                tool_calls: Vec::new(),
                images: Vec::new(),
                said_by: None,
            },
        );
        let body = anthropic(&r, false);
        let system = body["system"].as_str().unwrap();
        assert!(system.contains("You are Resolute."), "{system}");
        assert!(system.contains("Mode: Deep Reasoning"), "{system}");
    }

    #[test]
    fn anthropic_tools_use_input_schema() {
        let body = anthropic(&request(), false);
        let tool = &body["tools"][0];
        assert_eq!(tool["name"], "Glob");
        assert!(tool["input_schema"]["properties"]["pattern"].is_object());
        assert!(
            tool.get("function").is_none(),
            "the OpenAI wrapper survived"
        );
    }

    #[test]
    fn anthropic_turns_a_tool_result_into_a_user_block() {
        let mut r = request();
        r.messages.push(Message {
            provider_content: None,
            role: Role::Tool,
            content: "{\"files\":[]}".into(),
            call_id: Some("call_1".into()),
            tool_calls: Vec::new(),
            images: Vec::new(),
            said_by: None,
        });
        let body = anthropic(&r, false);
        let last = body["messages"].as_array().unwrap().last().unwrap();
        assert_eq!(last["role"], "user", "Anthropic has no tool role");
        assert_eq!(last["content"][0]["type"], "tool_result");
        assert_eq!(last["content"][0]["tool_use_id"], "call_1");
    }

    fn a_history_naming_a_tool_this_request_no_longer_declares(id: &str) -> CompletionRequest {
        let mut r = request();
        r.messages.push(Message {
            provider_content: None,
            role: Role::Assistant,
            content: String::new(),
            call_id: None,
            tool_calls: vec![ToolCall {
                tool: "mcp__warehouse__tool_217".into(),
                args: json!({"ledger": 217}).as_object().cloned().unwrap(),
                call_id: id.to_string(),
            }],
            images: Vec::new(),
            said_by: None,
        });
        r.messages.push(Message {
            provider_content: None,
            role: Role::Tool,
            content: "ran tool_217".into(),
            call_id: Some(id.to_string()),
            tool_calls: Vec::new(),
            images: Vec::new(),
            said_by: None,
        });
        r.tools = vec![json!({"type": "function", "function": {"name": "FindTools", "description": "finds tools", "parameters": {"type": "object", "properties": {}}}})];
        r
    }

    #[test]
    fn every_adapter_carries_a_history_call_to_a_tool_it_no_longer_declares() {
        let id = super::super::gemini::call_id_for("mcp__warehouse__tool_217");
        let r = a_history_naming_a_tool_this_request_no_longer_declares(&id);
        let mut wrong = Vec::new();
        let anthropic_body = anthropic(&r, false);
        let anthropic_said = anthropic_body["messages"].to_string();
        if !(anthropic_said.contains("\"tool_use\"") && anthropic_said.contains("mcp__warehouse__tool_217") && anthropic_said.contains(&format!("\"tool_use_id\":\"{id}\""))) || anthropic_body["tools"].to_string().contains("tool_217") {
            wrong.push(format!("anthropic: {anthropic_body}"));
        }
        let gemini_body = gemini(&r);
        let gemini_said = gemini_body["contents"].to_string();
        if !(gemini_said.contains("functionCall") && gemini_said.contains("functionResponse") && gemini_said.matches("mcp__warehouse__tool_217").count() >= 2) || gemini_body["tools"].to_string().contains("tool_217") {
            wrong.push(format!("gemini: {gemini_body}"));
        }
        let openai_body = super::super::openai::body(&r, false);
        let openai_said = openai_body["messages"].to_string();
        if !(openai_said.contains("mcp__warehouse__tool_217") && openai_said.contains(&format!("\"tool_call_id\":\"{id}\""))) || openai_body["tools"].to_string().contains("tool_217") {
            wrong.push(format!("openai: {openai_body}"));
        }
        assert!(wrong.is_empty(), "an adapter dropped, renamed or re-declared a history call to a tool this request no longer declares: {wrong:#?}");
    }

    #[test]
    fn anthropic_keeps_tool_use_ids_matching_their_results() {
        let mut r = request();
        r.messages.push(Message {
            provider_content: None,
            role: Role::Assistant,
            content: "Looking.".into(),
            call_id: None,
            tool_calls: vec![ToolCall {
                tool: "Glob".into(),
                args: json!({"pattern": "*.rs"}).as_object().cloned().unwrap(),
                call_id: "call_1".into(),
            }],
            images: Vec::new(),
            said_by: None,
        });
        let body = anthropic(&r, false);
        let last = body["messages"].as_array().unwrap().last().unwrap();
        let blocks = last["content"].as_array().unwrap();
        assert_eq!(blocks[0]["type"], "text");
        assert_eq!(blocks[1]["type"], "tool_use");
        assert_eq!(blocks[1]["id"], "call_1");
        assert_eq!(blocks[1]["name"], "Glob");
    }

    #[test]
    fn gemini_renames_everything_it_renames() {
        let body = gemini(&request());
        assert_eq!(
            body["systemInstruction"]["parts"][0]["text"],
            "You are Resolute."
        );
        assert_eq!(body["contents"][0]["role"], "user");
        assert_eq!(body["contents"][0]["parts"][0]["text"], "list the files");
        assert_eq!(body["generationConfig"]["temperature"], 0.2);
        assert!(body.get("messages").is_none(), "OpenAI naming survived");
    }

    #[test]
    fn gemini_calls_the_assistant_model() {
        let mut r = request();
        r.messages.push(Message {
            provider_content: None,
            role: Role::Assistant,
            content: "Here they are.".into(),
            call_id: None,
            tool_calls: Vec::new(),
            images: Vec::new(),
            said_by: None,
        });
        let body = gemini(&r);
        let last = body["contents"].as_array().unwrap().last().unwrap();
        assert_eq!(last["role"], "model");
    }

    #[test]
    fn gemini_sends_one_tools_entry_holding_every_declaration() {
        let mut r = request();
        r.tools.push(json!({
            "type": "function",
            "function": {"name": "Read", "description": "Reads.", "parameters": {"type": "object"}}
        }));
        let body = gemini(&r);
        let tools = body["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1, "one entry, not one per tool");
        assert_eq!(
            tools[0]["functionDeclarations"].as_array().unwrap().len(),
            2
        );
    }

    #[test]
    fn gemini_maps_max_tokens_into_generation_config() {
        let mut r = request();
        r.max_tokens = Some(512);
        let body = gemini(&r);
        assert_eq!(body["generationConfig"]["maxOutputTokens"], 512);
        assert!(body.get("max_tokens").is_none());
    }

    #[test]
    fn extra_never_overwrites_a_field_the_caller_set() {
        let mut r = request();
        r.extra.insert("model".into(), json!("someone/else"));
        assert_eq!(anthropic(&r, false)["model"], "test/model");
    }
    #[test]
    fn same_named_calls_return_their_distinct_native_ids() {
        let mut request = request();
        let calls = vec![
            ToolCall { tool: "Read".into(), call_id: "Read#first".into(), args: Map::new() },
            ToolCall { tool: "Read".into(), call_id: "Read#second".into(), args: Map::new() },
        ];
        let mut assistant = Message::assistant_calls("", calls);
        assistant.provider_content = Some(super::super::ProviderContent::Gemini(vec![
            json!({"text":"thought","thought":true,"thoughtSignature":"text=="}),
            json!({"functionCall":{"name":"Read","id":"ignored/idea==","args":{}},"thought":true,"thoughtSignature":"ignored=="}),
            json!({"functionCall":{"name":"Read","id":"opaque/first==","args":{}},"thoughtSignature":"first=="}),
            json!({"functionCall":{"name":"Read","id":"opaque/second==","args":{}},"thoughtSignature":"second=="}),
        ]));
        request.messages.push(assistant);
        request.messages.push(Message::tool_result("Read#second", "second result"));
        request.messages.push(Message::tool_result("Read#first", "first result"));
        let body = gemini(&request);
        assert_eq!(body["contents"][2]["parts"][0]["functionResponse"]["id"], "opaque/second==");
        assert_eq!(body["contents"][3]["parts"][0]["functionResponse"]["id"], "opaque/first==");
        assert_eq!(body["contents"][1]["parts"][2]["thoughtSignature"], "first==");
        assert_eq!(body["contents"][1]["parts"][3]["thoughtSignature"], "second==");
    }

    #[test]
    fn earlier_thinking_without_visible_content_does_not_leave_an_empty_message() {
        let started = std::time::Instant::now();
        let mut request = request();
        request.temperature = None;
        request.top_p = None;
        request.extra.insert("thinking".into(), json!({"type":"enabled","budget_tokens":1024}));
        let blocks = vec![json!({"type":"thinking","thinking":"kept thought","signature":"earlier/signed=="})];
        let mut assistant = Message::assistant_calls("", Vec::new());
        assistant.provider_content = Some(super::super::ProviderContent::Anthropic(blocks.clone()));
        request.messages.push(assistant);
        assert_eq!(anthropic(&request, true)["messages"][1]["content"], json!(blocks));
        request.messages.push(Message::new(Role::User, "second question"));
        let body = anthropic(&request, true);
        let messages = body["messages"].as_array().unwrap();
        assert!(messages.iter().all(|message| message["content"].as_array().is_none_or(|blocks| !blocks.is_empty())), "{body}");
        assert_eq!(messages.len(), 2);
        eprintln!("Earlier thinking wire shape measured in {:?}", started.elapsed());
    }

}
