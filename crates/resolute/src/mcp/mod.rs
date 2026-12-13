pub mod admission;
pub mod broker;
pub mod client;
pub mod elicitation;
pub mod limits;
pub mod listen;
pub mod net;
pub(crate) mod network;
pub mod oauth;
pub mod provider;
pub mod remote;
pub mod roots;
pub mod rpc;
pub mod sampling;
pub mod server;
pub mod shapes;
pub mod sse;
pub mod stdio;
pub mod streaming;
pub mod tokens;
pub(crate) mod wire;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalCall {
    pub call_id: String,
    pub client: String,
    pub client_name: String,
    pub tool: String,
    pub args: serde_json::Map<String, serde_json::Value>,
}

pub const RECONNECT_CONTROL: &str = "mcp.reconnect";

pub const RESOURCE_RELAY_CONTROL: &str = "mcp.resource_read";

pub const RESOURCE_RELAY_TOOL: &str = "resources/read";

pub const PROMPT_LIBRARY_TOOL: &str = "resolute/prompts";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Stdio,
    UnixSocket,
    SseHttp,
    WebSocket,
}

impl Transport {
    pub fn as_str(self) -> &'static str {
        match self {
            Transport::Stdio => "stdio",
            Transport::UnixSocket => "unix",
            Transport::SseHttp => "sse",
            Transport::WebSocket => "websocket",
        }
    }

    pub fn parse(raw: &str) -> Option<Transport> {
        Some(match raw {
            "stdio" => Transport::Stdio,
            "unix" => Transport::UnixSocket,
            "sse" | "http" => Transport::SseHttp,
            "websocket" | "ws" => Transport::WebSocket,
            _ => return None,
        })
    }

    pub fn requires_auth(self) -> bool {
        self != Transport::Stdio
    }
}

pub static TRANSPORTS: &[Transport] = &[
    Transport::Stdio,
    Transport::UnixSocket,
    Transport::SseHttp,
    Transport::WebSocket,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_four_transports_round_trip() {
        assert_eq!(TRANSPORTS.len(), 4);
        for transport in TRANSPORTS {
            assert_eq!(Transport::parse(transport.as_str()), Some(*transport));
        }
        assert_eq!(Transport::parse("carrier-pigeon"), None);
    }

    #[test]
    fn everything_but_stdio_authenticates() {
        assert!(!Transport::Stdio.requires_auth());
        for transport in [
            Transport::UnixSocket,
            Transport::SseHttp,
            Transport::WebSocket,
        ] {
            assert!(transport.requires_auth(), "{transport:?}");
        }
    }
}
