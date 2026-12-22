//! Private signed evidence for #10349, never a receipt or a capability.
//! Persist only new transitions. A retry cannot extend the ordered history.
//! The V1 CBOR encoding and field order of both the payload and persisted
//! history are frozen below. Future changes require a distinct version.
use super::{ControlOutcomeV1, Fingerprint, ParticipantControlV1, proof::ControlProofV1};
use serde::de::{Error, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

pub const MAX_OPERATIONS: usize = 16;
pub const MAX_TRANSACTION_BYTES: usize = 64 * 1024;
const MAX_PROOF_BYTES: usize = 4096;

#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlTransitionV1 {
    pub proof: ControlProofV1,
    pub outcome: ControlOutcomeV1,
}

/// A single participant at a single host tick. Each signed intent pins the
/// participant, policy, branch and epoch. The two history commitments include
/// *all* ordered outcomes, even for grants that do not advance generation.
#[derive(PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlTransactionV1 {
    pub api_rev: u16,
    pub host_tick: u64,
    pub previous_history: Fingerprint,
    pub next_history: Fingerprint,
    #[serde(deserialize_with = "bounded_transitions")]
    pub transitions: Vec<ControlTransitionV1>,
}

// Ignore untrusted CBOR sequence size hints and cap indefinite arrays too.
fn bounded_transitions<'de, D>(decoder: D) -> Result<Vec<ControlTransitionV1>, D::Error>
where
    D: Deserializer<'de>,
{
    struct Transitions;

    impl<'de> Visitor<'de> for Transitions {
        type Value = Vec<ControlTransitionV1>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "1..={MAX_OPERATIONS} participant control transitions")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut entries = Vec::new();
            while let Some(entry) = seq.next_element()? {
                if entries.len() == MAX_OPERATIONS {
                    return Err(A::Error::invalid_length(entries.len() + 1, &self));
                }
                entries.push(entry);
            }
            if entries.is_empty() {
                return Err(A::Error::invalid_length(0, &self));
            }
            Ok(entries)
        }
    }
    decoder.deserialize_seq(Transitions)
}

/// Bound every typed input before cloning it or building signing bytes.
/// The wire decoder must separately check the total byte length before decode.
pub fn check_proof_size(proof: &ControlProofV1) -> Result<(), String> {
    let mut scratch = [0; MAX_PROOF_BYTES];
    serde_cbor::to_writer(&mut scratch[..], proof)
        .map_err(|_| "participant control proof exceeds encoding budget".into())
}

/// Stream the authoritative row, excluding its derived indexes. Called at
/// batch boundaries only, never per transition or on a retry-only request.
pub fn history_digest(row: Option<&ParticipantControlV1>) -> Result<Fingerprint, String> {
    let mut state = blake3::Hasher::new_derive_key("oasis7.participant.control.history.v1");
    serde_cbor::to_writer(&mut state, &row).map_err(|e| e.to_string())?;
    Ok(*state.finalize().as_bytes())
}

/// This digest identifies exact bytes. It is not evidence of publication.
pub fn transaction_digest(bytes: &[u8]) -> Fingerprint {
    blake3::derive_key("oasis7.participant.control.transaction.v1", bytes)
}

/// These are serialization fixtures, not authenticated signatures. Pin the
/// exact encoded bytes through their domain-separated digests so a reader and
/// writer drifting together cannot silently invalidate the journal.
#[test]
fn participant_control_v1_preserves_transaction_and_history_encoding() {
    use super::{
        ApprovalV1, ControlChangeV1, ControlRequestV1, History, ProductionGrantV1, Record,
        proof::ControlIntentV1,
    };
    use crate::service_admission::SignedReadRequest;

    let intent = ControlIntentV1 {
        account_key: "account".into(),
        binding_digest: "binding".into(),
        policy_digest: "policy".into(),
        branch_id: "main".into(),
        reorg_epoch: 2,
        operation_id: "allow".into(),
        expected_generation: 0,
        valid_from_tick: 1,
        valid_until_tick: 5,
        change: ControlChangeV1::Grant(ProductionGrantV1 {
            approval: ApprovalV1::AuthenticatedDevice,
            task_id: "smelt".into(),
            max_batches: 3,
            valid_from: 2,
            valid_until: 8,
        }),
    };
    let outcome = ControlOutcomeV1 {
        committed_tick: 2,
        generation: 0,
        cumulative_batches: 0,
    };
    let row = ParticipantControlV1::try_from(History {
        binding_digest: intent.binding_digest.clone(),
        policy_digest: intent.policy_digest.clone(),
        records: vec![Record {
            request: ControlRequestV1 {
                operation_id: intent.operation_id.clone(),
                expected_generation: 0,
                evidence_digest: [3; 32],
                change: intent.change.clone(),
            },
            outcome,
        }],
    })
    .unwrap();
    let previous_history = history_digest(None).unwrap();
    let next_history = history_digest(Some(&row)).unwrap();
    let payload = ControlTransactionV1 {
        api_rev: 1,
        host_tick: 2,
        previous_history,
        next_history,
        transitions: vec![ControlTransitionV1 {
            proof: ControlProofV1 {
                signer: SignedReadRequest {
                    request: intent,
                    subject_public_key: "12".repeat(32),
                    signature_hex: "34".repeat(64),
                },
                fresh_issuer_signature: None,
            },
            outcome,
        }],
    };
    let bytes = serde_cbor::to_vec(&payload).unwrap();
    assert!(serde_cbor::from_slice::<ControlTransactionV1>(&bytes).unwrap() == payload);
    let hex = |digest| blake3::Hash::from_bytes(digest).to_hex().to_string();
    assert_eq!(
        [
            hex(previous_history),
            hex(next_history),
            hex(transaction_digest(&bytes))
        ],
        [
            "b02d80ad18db9b0b6d2cf622ee0a089ddcf785edfc803afee52d9d0a236b42cc",
            "0fa82d558e3a6c5b622f809098587b56b905a856ac7bf60285eab2a345e6eae6",
            "358601eca8affa32a29bbd5f43adc1efdf10bad9c52d3a59914f4dfb1cd9ca6f"
        ]
    );
}
