pub mod bridge;
pub mod connect_adapter;
pub mod disclosure;
pub mod door_server;
pub mod egress;
pub mod injection;
pub mod local;
pub mod outbound;
pub mod secrets;
pub mod signing;
pub mod host_key_trust;
pub mod threat;
pub mod trust_log;

pub use crate::sandbox::catastrophic;

pub static REQUIREMENTS: &[(&str, &str, &str)] = &[
    (
        "sandbox-escape-prevention",
        "Sandbox Escape Prevention",
        "security::threat",
    ),
    ("release-signing", "Release Signing", "security::signing"),
    (
        "network-egress-control",
        "Network Egress Control",
        "security::egress",
    ),
    ("secret-handling", "Secret Handling", "security::secrets"),
    (
        "vulnerability-disclosure",
        "Vulnerability Disclosure",
        "security::disclosure",
    ),
    (
        "catastrophic-command-detection",
        "Catastrophic Command Detection",
        "sandbox::catastrophic",
    ),
    (
        "catastrophic-command-detection-implementation",
        "Catastrophic Command Detection Implementation",
        "sandbox::catastrophic",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_seven_requirements_are_accounted_for() {
        assert_eq!(REQUIREMENTS.len(), 7);
        for (key, title, module) in REQUIREMENTS {
            assert!(!key.is_empty());
            assert!(!title.is_empty());
            assert!(!module.is_empty());
        }
    }

    #[test]
    fn no_two_requirements_share_a_key() {
        let mut keys: Vec<&str> = REQUIREMENTS.iter().map(|(key, _, _)| *key).collect();
        keys.sort_unstable();
        let total = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), total, "two requirements share a key");
    }

    #[test]
    fn the_catastrophic_requirements_point_at_the_sandbox_module() {
        let catastrophic: Vec<&str> = REQUIREMENTS
            .iter()
            .filter(|(key, _, _)| key.starts_with("catastrophic-command-detection"))
            .map(|(_, _, module)| *module)
            .collect();
        assert_eq!(
            catastrophic,
            vec!["sandbox::catastrophic", "sandbox::catastrophic"],
            "the catastrophic requirements moved or lost their module"
        );
    }
}

pub mod ssh_frames;
pub mod ssh_shim;

pub mod host_key_offer;
pub mod restricted_agent;
pub mod ssh_known_hosts;

pub mod private_egress;
mod private_ssh_config;

pub mod ssh_transport;

pub mod tcp_shim;
