//! Shared consensus action wire only. Generic side payloads preserve the exact
//! legacy application contracts without a Runtime -> upper-server dependency.
use crate::MainTokenActionAuthProof;
use oasis7_agent_api::world_action::{Action, GovernanceAuthorizationV1};
use oasis7_proto::gameplay_submission_origin::GameplaySubmissionOrigin;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConsensusActionPayloadEnvelope<B> {
    pub version: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gameplay_submission_origin: Option<GameplaySubmissionOrigin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<ConsensusActionAuthEnvelope>,
    pub body: B,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum ConsensusActionAuthEnvelope {
    MainTokenAction(MainTokenActionAuthProof),
    GovernanceAction(GovernanceAuthorizationV1),
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum ConsensusActionPayloadBody<S, U: Default, C, W> {
    WorldCleanupV2 {
        request: C,
    },
    WorldServiceIntent {
        request: W,
    },
    RuntimeAction {
        action: Action,
    },
    SimulatorAction {
        action: S,
        #[serde(default)]
        submitter: U,
    },
}
impl<S, U: Default, C, W> ConsensusActionPayloadEnvelope<ConsensusActionPayloadBody<S, U, C, W>> {
    pub fn from_runtime_action(action: Action) -> Self {
        Self {
            version: 1,
            gameplay_submission_origin: None,
            auth: None,
            body: ConsensusActionPayloadBody::RuntimeAction { action },
        }
    }
    pub fn from_recipe_submission(action: Action, origin: GameplaySubmissionOrigin) -> Self {
        Self {
            version: 2,
            gameplay_submission_origin: Some(origin),
            auth: None,
            body: ConsensusActionPayloadBody::RuntimeAction { action },
        }
    }
    pub fn from_runtime_action_with_auth(
        action: Action,
        auth: ConsensusActionAuthEnvelope,
    ) -> Self {
        Self {
            version: 1,
            gameplay_submission_origin: None,
            auth: Some(auth),
            body: ConsensusActionPayloadBody::RuntimeAction { action },
        }
    }
    pub fn from_simulator_action(action: S, submitter: U) -> Self {
        Self {
            version: 1,
            gameplay_submission_origin: None,
            auth: None,
            body: ConsensusActionPayloadBody::SimulatorAction { action, submitter },
        }
    }
}

/// Resource-admitted projections may skip an unrelated side payload. They
/// must still send that original packet to its complete typed consumer; this
/// marker never accepts or applies Simulator, Service or Cleanup data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct IgnoredSidePayloadV1;
impl<'de> Deserialize<'de> for IgnoredSidePayloadV1 {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        serde::de::IgnoredAny::deserialize(deserializer).map(|_| Self)
    }
}
pub type RuntimePayloadProjectionV1 = ConsensusActionPayloadEnvelope<
    ConsensusActionPayloadBody<
        IgnoredSidePayloadV1,
        IgnoredSidePayloadV1,
        IgnoredSidePayloadV1,
        IgnoredSidePayloadV1,
    >,
>;

/// Pure views of the one generic wire declaration. A view grants no authority.
pub trait ConsensusPayloadBodyViewV1 {
    fn runtime_action(&self) -> Option<&Action>;
    fn is_cleanup_v2(&self) -> bool;
}
impl<S, U: Default, C, W> ConsensusPayloadBodyViewV1 for ConsensusActionPayloadBody<S, U, C, W> {
    fn runtime_action(&self) -> Option<&Action> {
        match self {
            Self::RuntimeAction { action } => Some(action),
            _ => None,
        }
    }
    fn is_cleanup_v2(&self) -> bool {
        matches!(self, Self::WorldCleanupV2 { .. })
    }
}
#[path = "consensus_action_wire_decode.rs"]
mod decode;
pub use decode::{
    ConsensusPayloadDecodeOpsV1, DecodedConsensusPayloadV1,
    decode_consensus_action_payload_envelope_with,
};

/// Original committed metadata predicates. Codec resource admission belongs
/// to the caller; business signature authority is still evaluated by World.
pub fn validate_committed_payload_metadata_v1<B: ConsensusPayloadBodyViewV1>(
    envelope: &ConsensusActionPayloadEnvelope<B>,
) -> Result<(), String> {
    let governance = match &envelope.auth {
        Some(ConsensusActionAuthEnvelope::GovernanceAction(proof)) => Some(proof),
        _ => None,
    };
    let admission = matches!(
        envelope.body.runtime_action(),
        Some(
            Action::SubmitGovernanceValidatorAdmission { .. }
                | Action::ApproveGovernanceValidatorAdmission { .. }
                | Action::ActivateGovernanceValidatorAdmission { .. }
                | Action::RevokeGovernanceValidatorAdmission { .. }
                | Action::RotateGovernanceValidatorFinalityKeyV1 { .. }
                | Action::RotateGovernanceBootstrapFinalityKeyV1 { .. }
                | Action::UpdateMainTokenPolicy { .. }
        )
    );
    if admission != governance.is_some() {
        return Err("committed validator admission governance authorization mismatch".into());
    }
    if let Some(proof) = governance {
        proof.validate()?;
        if proof.signatures.is_empty() || envelope.gameplay_submission_origin.is_some() {
            return Err("invalid committed governance authorization metadata".into());
        }
    }
    Ok(())
}

// Dark #8337: native strict candidate; wire into the complete owner or retire.
#[cfg(not(target_arch = "wasm32"))]
#[path = "consensus_action_wire_strict.rs"]
mod runtime_envelope_strict_impl_v1;
#[cfg(not(target_arch = "wasm32"))]
pub use runtime_envelope_strict_impl_v1::decode_strict_runtime_envelope_v1;
// Dark #8337: repository-restricted construction glue, not a consumer API.
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod trusted_runtime_envelope_seed_v1 {
    pub use super::runtime_envelope_strict_impl_v1::read_runtime_envelope_in_frame_v1;
}

// Dark #8337: full Cleanup V2 paid root; wire into actual catalog or retire.
#[cfg(not(target_arch = "wasm32"))]
#[path = "consensus_action_wire_cleanup.rs"]
mod cleanup;
#[cfg(not(target_arch = "wasm32"))]
pub use cleanup::{
    CleanupPayloadEnvelopeV1, NativeCatalogEnvelopeV1, decode_paid_cleanup_consensus_payload_v1,
    decode_paid_native_catalog_v1,
};

#[cfg(test)]
mod policy_governance_wire_tests {
    use super::*;
    use oasis7_agent_api::world_action::{MainTokenConfig, MainTokenFeeKind};
    use std::collections::BTreeMap;

    fn sample_proof() -> GovernanceAuthorizationV1 {
        GovernanceAuthorizationV1 {
            schema_version: 1,
            world_id: "world-1".into(),
            chain_id: "chain-1".into(),
            genesis_digest: "ab".repeat(32),
            parent_position: 10,
            parent_record_id: "bc".repeat(32),
            parent_state_root: "cd".repeat(32),
            policy_digest: "de".repeat(32),
            controller_account_id: "msig.genesis.v1".into(),
            nonce: 1,
            valid_from_position: 11,
            valid_through_position: 11,
            signatures: BTreeMap::from([("12".repeat(32), "34".repeat(64))]),
        }
    }

    #[test]
    fn committed_payload_metadata_accepts_governance_proof_for_policy_update_only() {
        let policy = Action::UpdateMainTokenPolicy {
            proposal_id: 7,
            next: MainTokenConfig::default(),
        };
        let env: RuntimePayloadProjectionV1 =
            ConsensusActionPayloadEnvelope::from_runtime_action_with_auth(
                policy,
                ConsensusActionAuthEnvelope::GovernanceAction(sample_proof()),
            );
        assert!(validate_committed_payload_metadata_v1(&env).is_ok());
        let unsigned: RuntimePayloadProjectionV1 =
            ConsensusActionPayloadEnvelope::from_runtime_action(Action::UpdateMainTokenPolicy {
                proposal_id: 7,
                next: MainTokenConfig::default(),
            });
        assert!(validate_committed_payload_metadata_v1(&unsigned).is_err());

        let mut empty_sigs = env.clone();
        if let Some(ConsensusActionAuthEnvelope::GovernanceAction(p)) = &mut empty_sigs.auth {
            p.signatures.clear();
        }
        assert!(validate_committed_payload_metadata_v1(&empty_sigs).is_err());

        let unsupported: RuntimePayloadProjectionV1 =
            ConsensusActionPayloadEnvelope::from_runtime_action_with_auth(
                Action::SettleMainTokenFee {
                    fee_kind: MainTokenFeeKind::GasBaseFee,
                    amount: 10,
                },
                ConsensusActionAuthEnvelope::GovernanceAction(sample_proof()),
            );
        assert!(validate_committed_payload_metadata_v1(&unsupported).is_err());
    }
}
