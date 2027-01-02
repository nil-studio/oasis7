//! Pure on-chain Ed25519 anti-sybil attestation wire envelope and `ClaimStarterOc` constructors.

use serde::{Deserialize, Serialize};

/// Pure on-chain Ed25519 anti-sybil attestation bound to `(chain_id, owner_account_id, scope, expiry_epoch)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StarterSybilAttestationV1 {
    pub chain_id: String,
    pub owner_account_id: String,
    pub scope: String,
    pub expiry_epoch: u64,
    pub attester_public_key: String,
    pub signature: String,
}

impl super::Action {
    pub fn claim_starter_oc(
        agent_id: impl Into<String>,
        player_id: impl Into<String>,
        public_key: Option<String>,
    ) -> Self {
        Self::ClaimStarterOc {
            agent_id: agent_id.into(),
            player_id: player_id.into(),
            public_key,
        }
    }

    pub fn claim_starter_oc_with_attestation(
        agent_id: impl Into<String>,
        player_id: impl Into<String>,
        public_key: Option<String>,
        _sybil_attestation: Option<StarterSybilAttestationV1>,
    ) -> Self {
        Self::ClaimStarterOc {
            agent_id: agent_id.into(),
            player_id: player_id.into(),
            public_key,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::StarterSybilAttestationV1;
    use crate::world_action::Action;

    #[test]
    fn starter_sybil_attestation_wire_roundtrips_json() {
        let attestation = StarterSybilAttestationV1 {
            chain_id: "oasis7-mainnet-1".to_string(),
            owner_account_id: format!("oc:pk:{}", "11".repeat(32)),
            scope: "starter_oc_claim".to_string(),
            expiry_epoch: 42,
            attester_public_key: "22".repeat(32),
            signature: format!("ocsybilattest:v1:{}", "33".repeat(64)),
        };
        let encoded = serde_json::to_string(&attestation).expect("serialize attestation");
        let decoded: StarterSybilAttestationV1 =
            serde_json::from_str(&encoded).expect("deserialize attestation");
        assert_eq!(decoded, attestation);

        let action = Action::claim_starter_oc("agent-1", "player-1", Some("11".repeat(32)));
        assert_eq!(
            action,
            Action::claim_starter_oc_with_attestation(
                "agent-1",
                "player-1",
                Some("11".repeat(32)),
                Some(attestation),
            )
        );
    }
}
