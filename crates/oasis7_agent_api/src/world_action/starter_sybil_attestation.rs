//! Pure on-chain Ed25519 anti-sybil attestation wire envelope and `ClaimStarterOc` builders.

use serde::{Deserialize, Serialize};

use super::Action;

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

pub fn claim_starter_oc_action(
    agent_id: String,
    player_id: String,
    public_key: Option<String>,
) -> Action {
    Action::ClaimStarterOc {
        agent_id,
        player_id,
        public_key,
        sybil_attestation: None,
    }
}

pub fn claim_starter_oc_action_with_attestation(
    agent_id: String,
    player_id: String,
    public_key: Option<String>,
    sybil_attestation: Option<StarterSybilAttestationV1>,
) -> Action {
    Action::ClaimStarterOc {
        agent_id,
        player_id,
        public_key,
        sybil_attestation,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        StarterSybilAttestationV1, claim_starter_oc_action,
        claim_starter_oc_action_with_attestation,
    };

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

        let plain = claim_starter_oc_action(
            "agent-1".to_string(),
            "player-1".to_string(),
            Some("11".repeat(32)),
        );
        assert_eq!(
            plain,
            claim_starter_oc_action_with_attestation(
                "agent-1".to_string(),
                "player-1".to_string(),
                Some("11".repeat(32)),
                None,
            )
        );
        let attested = claim_starter_oc_action_with_attestation(
            "agent-1".to_string(),
            "player-1".to_string(),
            Some("11".repeat(32)),
            Some(attestation),
        );
        assert_ne!(plain, attested);
    }
}
