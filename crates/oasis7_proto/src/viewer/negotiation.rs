use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NegotiatedViewerProtocol {
    pub version: u32,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PlayerAuthScheme {
    #[default]
    Ed25519,
}

pub const SIGNED_AUTHORITATIVE_ROLLBACK_CAPABILITY: &str = "signed_authoritative_rollback_v1";
pub const GOVERNED_ROLLBACK_REPLAY_CAPABILITY: &str = "governed_rollback_replay_v2";
pub const PROMPT_CONTROL_RESULT_CAPABILITY: &str = "prompt_control_result_v1";

impl NegotiatedViewerProtocol {
    pub fn unnegotiated() -> Self {
        Self {
            version: 0,
            capabilities: Vec::new(),
        }
    }

    pub fn v2_signed_rollback() -> Self {
        Self {
            version: 2,
            capabilities: vec![GOVERNED_ROLLBACK_REPLAY_CAPABILITY.to_string()],
        }
    }

    pub fn supports_signed_rollback(&self) -> bool {
        self.version >= 2
            && self
                .capabilities
                .iter()
                .any(|value| value == GOVERNED_ROLLBACK_REPLAY_CAPABILITY)
    }

    pub fn supports_prompt_control_result(&self) -> bool {
        self.version >= 2
            && self
                .capabilities
                .iter()
                .any(|value| value == PROMPT_CONTROL_RESULT_CAPABILITY)
    }
}
