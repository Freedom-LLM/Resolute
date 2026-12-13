pub const TOKEN_BYTES: usize = 32;

pub const DEFAULT_RING_BUFFER: usize = 1000;

pub const DEFAULT_RATE_LIMIT_PER_CLIENT: u32 = 10;
pub const DEFAULT_RATE_LIMIT_GLOBAL: u32 = 50;

pub const HTTP_TOO_MANY_REQUESTS: u16 = 429;
pub const RPC_RATE_LIMITED: i64 = super::rpc::code::RATE_LIMITED;

pub const PROMPT_WRITE_DENIED: &str = "[prompt write denied: this client has no operator-level authentication. Use the CLI or \
     authenticate this connection as an operator client.]";

pub static CLI_COMMANDS: &[&str] = &[
    "resolute mcp server start",
    "resolute mcp server stop",
    "resolute mcp server status",
    "resolute mcp server token generate",
    "resolute mcp server token rotate",
    "resolute mcp server token revoke",
    "resolute mcp server token list",
    "resolute mcp server clients",
];

#[cfg(test)]
#[path = "../../tests/common/processes.rs"]
mod gate_processes;

#[cfg(test)]
mod tests {
    use super::super::server::ClientTrust;
    use super::*;

    fn token_path(tag: &str) -> std::path::PathBuf {
        super::gate_processes::scratch_until_thread_exit(crate::storage::scratch::root().join(format!(
            "streaming-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()
        ))).join("tokens.json")
    }

    #[test]
    fn a_token_is_stored_as_an_irreversible_hash() {
        let mut store = super::super::tokens::Store::load(
            token_path("tokens"),
        );
        let (token, plaintext) = store
            .generate(ClientTrust::Operator, Vec::new(), Vec::new(), Default::default())
            .expect("a token is generated");
        assert_ne!(token.hash, plaintext);
        assert_eq!(token.hash.len(), 64, "sha256 hex");
        assert_eq!(plaintext.len(), TOKEN_BYTES * 2, "256 bits as hex");
        assert!(store.verify(&plaintext).is_some());
        assert!(store.verify("not-the-token").is_none());
    }

    #[test]
    fn listing_tokens_never_shows_a_token() {
        let mut store = super::super::tokens::Store::load(
            token_path("listing"),
        );
        let (token, plaintext) = store
            .generate(ClientTrust::Operator, Vec::new(), Vec::new(), Default::default())
            .expect("a token is generated");
        let listing = super::super::tokens::render_list(&store);
        assert!(listing.contains(&token.id), "the id is the public handle");
        assert!(
            !listing.contains(&plaintext),
            "the token itself was printed"
        );
        assert!(!listing.contains(&token.hash), "not even the hash");
    }

    #[test]
    fn the_token_size_is_two_hundred_and_fifty_six_bits() {
        assert_eq!(TOKEN_BYTES, 32);
    }

    #[test]
    fn the_rate_limit_codes_are_the_declared_values() {
        assert_eq!(HTTP_TOO_MANY_REQUESTS, 429);
        assert_eq!(RPC_RATE_LIMITED, -32001);
    }

    #[test]
    fn the_rate_limits_are_the_declared_numbers() {
        assert_eq!(DEFAULT_RATE_LIMIT_PER_CLIENT, 10);
        assert_eq!(DEFAULT_RATE_LIMIT_GLOBAL, 50);
        let (per_client, global) = (DEFAULT_RATE_LIMIT_PER_CLIENT, DEFAULT_RATE_LIMIT_GLOBAL);
        assert!(global > per_client, "{global} vs {per_client}");
    }

    #[test]
    fn a_prompt_write_is_refused_to_a_client_that_is_not_an_operator() {
        use super::super::server::{is_prompt_write, may_call};
        for method in ["prompt.create", "prompt.update", "prompt.delete"] {
            assert!(is_prompt_write(method), "{method}");
            assert!(
                !may_call(ClientTrust::Monitor, method),
                "{method} is a write and a monitor must not reach it"
            );
            assert!(
                may_call(ClientTrust::Operator, method),
                "{method} must be available to an operator"
            );
        }
        assert!(!is_prompt_write("prompt.list"));
        assert!(!may_call(ClientTrust::Monitor, "prompt.list"));
    }

    #[test]
    fn the_denial_tells_the_operator_how_to_proceed() {
        assert!(PROMPT_WRITE_DENIED.contains("Use the CLI"));
        assert!(PROMPT_WRITE_DENIED.contains("operator client"));
    }

    #[test]
    fn the_cli_surface_is_the_declared_list() {
        assert_eq!(CLI_COMMANDS.len(), 8);
        for command in CLI_COMMANDS {
            assert!(command.starts_with("resolute mcp server"), "{command}");
        }
    }
}
