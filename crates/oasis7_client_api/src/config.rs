use serde::{Deserialize, Serialize};

pub const AGENT_DECISION_SOURCE_PROVIDER_BACKED: &str = "provider_backed";
pub const AGENT_PROVIDER_BACKEND_LOCAL_BRIDGE: &str = "provider_local_bridge";
pub const AGENT_PROVIDER_CONTRACT_WORLDSIM_V1: &str = "worldsim_provider_v1";
pub const AGENT_PROVIDER_TRANSPORT_LOOPBACK_HTTP: &str = "loopback_http";
pub const AGENT_PROVIDER_TRANSPORT_REMOTE_HTTPS: &str = "remote_https";
pub const DEFAULT_AGENT_PROVIDER_URL: &str = "http://127.0.0.1:5841";
pub const DEFAULT_AGENT_PROVIDER_CONNECT_TIMEOUT_MS: &str = "15000";
pub const DEFAULT_AGENT_PROVIDER_PROFILE: &str = "oasis7_p0_low_freq_npc";
pub const AGENT_EXECUTION_LANE_PLAYER_PARITY: &str = "player_parity";
pub const AGENT_EXECUTION_LANE_HEADLESS_AGENT: &str = "headless_agent";

/// Provider settings shared by native and browser clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderConfig {
    #[serde(default = "default_decision_source")]
    pub decision_source: String,
    #[serde(default = "default_provider_backend")]
    pub backend: String,
    #[serde(default = "default_provider_contract")]
    pub contract: String,
    #[serde(default = "default_provider_transport")]
    pub transport: String,
    #[serde(default = "default_provider_url")]
    pub url: String,
    #[serde(default)]
    pub auth_token: String,
    #[serde(default = "default_provider_timeout")]
    pub connect_timeout_ms: String,
    #[serde(default = "default_execution_lane")]
    pub execution_lane: String,
    #[serde(default = "default_provider_profile")]
    pub profile: String,
    #[serde(default = "default_provider_auto_discover")]
    pub auto_discover: bool,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            decision_source: default_decision_source(),
            backend: default_provider_backend(),
            contract: default_provider_contract(),
            transport: default_provider_transport(),
            url: default_provider_url(),
            auth_token: String::new(),
            connect_timeout_ms: default_provider_timeout(),
            execution_lane: default_execution_lane(),
            profile: default_provider_profile(),
            auto_discover: default_provider_auto_discover(),
        }
    }
}

impl ProviderConfig {
    pub fn canonical_decision_source(&self) -> Option<&'static str> {
        canonical_decision_source(self.decision_source.as_str())
    }

    pub fn canonical_backend(&self) -> Option<&'static str> {
        canonical_provider_backend(self.backend.as_str())
    }

    pub fn canonical_contract(&self) -> Option<&'static str> {
        canonical_provider_contract(self.contract.as_str())
    }

    pub fn canonical_transport(&self) -> Option<&'static str> {
        canonical_provider_transport(self.transport.as_str())
    }

    pub fn canonical_execution_lane(&self) -> Option<&'static str> {
        canonical_execution_lane(self.execution_lane.as_str())
    }

    pub fn effective_url(&self) -> Option<&str> {
        let url = self.url.trim();
        if url.is_empty() && self.auto_discover {
            Some(DEFAULT_AGENT_PROVIDER_URL)
        } else if url.is_empty() {
            None
        } else {
            Some(url)
        }
    }

    pub fn connect_timeout_millis(&self) -> Result<u64, String> {
        self.connect_timeout_ms
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|value| *value > 0)
            .ok_or_else(|| "agent provider connect timeout ms must be a positive integer".into())
    }
}

pub fn canonical_decision_source(raw: &str) -> Option<&'static str> {
    match raw.trim() {
        AGENT_DECISION_SOURCE_PROVIDER_BACKED => Some(AGENT_DECISION_SOURCE_PROVIDER_BACKED),
        _ => None,
    }
}

pub fn canonical_provider_backend(raw: &str) -> Option<&'static str> {
    match raw.trim() {
        AGENT_PROVIDER_BACKEND_LOCAL_BRIDGE => Some(AGENT_PROVIDER_BACKEND_LOCAL_BRIDGE),
        _ => None,
    }
}

pub fn canonical_provider_contract(raw: &str) -> Option<&'static str> {
    match raw.trim() {
        AGENT_PROVIDER_CONTRACT_WORLDSIM_V1 => Some(AGENT_PROVIDER_CONTRACT_WORLDSIM_V1),
        _ => None,
    }
}

pub fn canonical_provider_transport(raw: &str) -> Option<&'static str> {
    match raw.trim() {
        AGENT_PROVIDER_TRANSPORT_LOOPBACK_HTTP => Some(AGENT_PROVIDER_TRANSPORT_LOOPBACK_HTTP),
        AGENT_PROVIDER_TRANSPORT_REMOTE_HTTPS => Some(AGENT_PROVIDER_TRANSPORT_REMOTE_HTTPS),
        _ => None,
    }
}

pub fn canonical_execution_lane(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        AGENT_EXECUTION_LANE_PLAYER_PARITY | "player-parity" | "player" => {
            Some(AGENT_EXECUTION_LANE_PLAYER_PARITY)
        }
        AGENT_EXECUTION_LANE_HEADLESS_AGENT | "headless-agent" | "headless" => {
            Some(AGENT_EXECUTION_LANE_HEADLESS_AGENT)
        }
        _ => None,
    }
}

fn default_decision_source() -> String {
    AGENT_DECISION_SOURCE_PROVIDER_BACKED.into()
}
fn default_provider_backend() -> String {
    AGENT_PROVIDER_BACKEND_LOCAL_BRIDGE.into()
}
fn default_provider_contract() -> String {
    AGENT_PROVIDER_CONTRACT_WORLDSIM_V1.into()
}
fn default_provider_transport() -> String {
    AGENT_PROVIDER_TRANSPORT_LOOPBACK_HTTP.into()
}
fn default_provider_url() -> String {
    DEFAULT_AGENT_PROVIDER_URL.into()
}
fn default_provider_timeout() -> String {
    DEFAULT_AGENT_PROVIDER_CONNECT_TIMEOUT_MS.into()
}
fn default_execution_lane() -> String {
    AGENT_EXECUTION_LANE_PLAYER_PARITY.into()
}
fn default_provider_profile() -> String {
    DEFAULT_AGENT_PROVIDER_PROFILE.into()
}
fn default_provider_auto_discover() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_inputs_are_specific_to_each_field() {
        assert_eq!(
            ProviderConfig::default().decision_source,
            AGENT_DECISION_SOURCE_PROVIDER_BACKED
        );
        for retired in [
            "builtin_llm",
            "agent_direct_connect",
            "provider_loopback_http",
        ] {
            assert_eq!(canonical_decision_source(retired), None);
            assert_eq!(canonical_provider_backend(retired), None);
            assert_eq!(canonical_provider_contract(retired), None);
            assert_eq!(canonical_provider_transport(retired), None);
        }
        assert_eq!(
            canonical_decision_source("provider_backed"),
            Some("provider_backed")
        );
        assert_eq!(
            canonical_provider_backend("provider_local_bridge"),
            Some("provider_local_bridge")
        );
        assert_eq!(
            canonical_provider_contract("worldsim_provider_v1"),
            Some("worldsim_provider_v1")
        );
        for transport in ["loopback_http", "remote_https"] {
            assert_eq!(canonical_provider_transport(transport), Some(transport));
        }
    }
}
