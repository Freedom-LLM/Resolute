pub mod report;
pub mod install;
pub mod lock;
pub mod manifest;
pub mod protocol;
pub mod source;
pub mod supervisor;
pub mod toolcache;

pub const RESPONSE_TIMEOUT_SECS: u64 = 30;

pub const MAX_UNPACKED_BYTES: u64 = 256 * 1024 * 1024;

pub const ERROR_SOURCE: &str = protocol::LOG_SOURCE;

pub const PLUGIN_FAULT_RECOVERABLE: bool = true;

pub const PLUGIN_CRASHED: &str = "plugin_crashed";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_response_timeout_is_the_declared_default() {
        assert_eq!(RESPONSE_TIMEOUT_SECS, 30);
    }

    #[test]
    fn a_crash_mid_call_is_named_for_the_agent() {
        assert_eq!(PLUGIN_CRASHED, "plugin_crashed");
    }
}
