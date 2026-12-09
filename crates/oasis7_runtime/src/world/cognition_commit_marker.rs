//! The original commit marker checks, shared by native and funded readback.
use super::{WORLD_COMMIT_SCHEMA, canonical_cognition_digest};
use crate::{
    cognition::{finality_binding_digest_input_v1, finality_binding_is_legal},
    cognition_recovery::{
        RuntimeCognitionResponseArtifactV1, WorldCommitRecordV1, cognition_digest_v1,
    },
    error::WorldError,
};
use serde::Serialize;
use std::{convert::Infallible, ops::Deref};

type Verdict = Result<(), &'static str>;

pub(in crate::world) fn validate_marker(marker: &WorldCommitRecordV1) -> Result<(), WorldError> {
    validate(marker, &mut LegacyDigest)
        .expect("legacy canonical digest cannot fail")
        .map_err(|reason| WorldError::DistributedValidationFailed {
            reason: reason.to_owned(),
        })
}

trait MarkerDigest {
    type Text: Deref<Target = str>;
    type Error;

    fn digest<T: Serialize>(
        &mut self,
        domain: &str,
        payload: &T,
    ) -> Result<Self::Text, Self::Error>;
}

struct LegacyDigest;
impl MarkerDigest for LegacyDigest {
    type Text = String;
    type Error = Infallible;

    fn digest<T: Serialize>(&mut self, domain: &str, payload: &T) -> Result<String, Infallible> {
        Ok(cognition_digest_v1(domain, payload))
    }
}

fn required_fields(marker: &WorldCommitRecordV1) -> [&str; 14] {
    [
        &marker.commit_id,
        &marker.envelope_idempotency_key,
        &marker.envelope_digest,
        &marker.world_id,
        &marker.branch_id,
        &marker.finality_status,
        &marker.finality_binding_digest,
        &marker.runtime_manifest_hash,
        &marker.action_id,
        &marker.parent_world_hash,
        &marker.staged_event_root,
        &marker.staged_state_root,
        &marker.receipt_id,
        &marker.receipt_digest,
    ]
}

fn dense_fields(marker: &WorldCommitRecordV1) -> [&str; 6] {
    [
        &marker.agent_id,
        &marker.agent_session_id,
        &marker.agent_turn_id,
        &marker.decision_request_id,
        &marker.request_digest,
        &marker.feedback_id,
    ]
}

fn validate<D: MarkerDigest>(
    marker: &WorldCommitRecordV1,
    digest: &mut D,
) -> Result<Verdict, D::Error> {
    let abort_shape_valid = match marker.status.as_str() {
        "aborted" => matches!(
            marker.abort_reason.as_deref(),
            Some(
                "stale_base"
                    | "cancelled"
                    | "late_response_after_cancel"
                    | "recovery_operator_abort"
                    | "reorg_invalidated"
            )
        ),
        "prepared" | "committed" => marker.abort_reason.is_none(),
        _ => false,
    };
    if marker.schema_version != WORLD_COMMIT_SCHEMA
        || required_fields(marker)
            .iter()
            .any(|value| value.trim().is_empty())
        || marker
            .finality_block_hash
            .as_deref()
            .is_some_and(|hash| hash.trim().is_empty())
        || !abort_shape_valid
    {
        return Ok(Err("invalid_commit_record"));
    }
    if !finality_binding_is_legal(
        &marker.finality_status,
        marker.finality_block_hash.as_deref(),
    ) {
        return Ok(Err("invalid_commit_record_finality"));
    }
    let dense = dense_fields(marker);
    if marker.agent_id.is_empty() != dense.iter().all(|value| value.is_empty())
        || (!marker.agent_id.is_empty() && dense.iter().any(|value| value.trim().is_empty()))
    {
        return Ok(Err("invalid_commit_record_identity"));
    }
    if marker.agent_id.is_empty() {
        return Ok(Ok(()));
    }
    if !validate_digests(marker, digest)? {
        return Ok(Err("invalid_commit_record_digest"));
    }
    if !marker.response_artifact_digest.is_empty()
        && (!canonical_cognition_digest(&marker.response_artifact_digest)
            || marker.response_context_discriminator
                != RuntimeCognitionResponseArtifactV1::CONTEXT_DISCRIMINATOR
            || marker.response_context_version
                != RuntimeCognitionResponseArtifactV1::CONTEXT_VERSION
            || marker.response_retry_seq == 0
            || marker.transport_attempt == 0)
    {
        return Ok(Err("invalid_response_artifact_binding"));
    }
    Ok(Ok(()))
}

#[derive(Serialize)]
struct CommitId<'a> {
    envelope_digest: &'a str,
    envelope_idempotency_key: &'a str,
}

#[derive(Serialize)]
struct ReceiptId<'a> {
    commit_id: &'a str,
}

#[derive(Serialize)]
struct Receipt<'a> {
    receipt_id: &'a str,
    envelope_digest: &'a str,
    action_id: &'a str,
    world_root: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_artifact_digest: Option<&'a str>,
}

#[derive(Serialize)]
struct StagedEvent<'a> {
    world_root: &'a str,
    envelope_digest: &'a str,
}

fn validate_digests<D: MarkerDigest>(
    marker: &WorldCommitRecordV1,
    digest: &mut D,
) -> Result<bool, D::Error> {
    let commit_id = digest.digest(
        "oasis7.cognition.commit-id.v1",
        &CommitId {
            envelope_digest: &marker.envelope_digest,
            envelope_idempotency_key: &marker.envelope_idempotency_key,
        },
    )?;
    let receipt_id = digest.digest(
        "oasis7.cognition.receipt-id.v1",
        &ReceiptId {
            commit_id: &commit_id,
        },
    )?;
    let receipt = digest.digest(
        "oasis7.cognition.receipt.v1",
        &Receipt {
            receipt_id: &receipt_id,
            envelope_digest: &marker.envelope_digest,
            action_id: &marker.action_id,
            world_root: &marker.parent_world_hash,
            response_artifact_digest: (!marker.response_artifact_digest.is_empty())
                .then_some(marker.response_artifact_digest.as_str()),
        },
    )?;
    let staged_event = digest.digest(
        "oasis7.cognition.staged-event-root.v1",
        &StagedEvent {
            world_root: &marker.parent_world_hash,
            envelope_digest: &marker.envelope_digest,
        },
    )?;
    let (domain, finality_binding) = finality_binding_digest_input_v1(
        &marker.branch_id,
        marker.finality_epoch,
        marker.finality_block_hash.as_deref(),
        &marker.finality_status,
        marker.reorg_epoch,
    );
    let finality_binding = digest.digest(domain, &finality_binding)?;
    let feedback = digest.digest("oasis7.cognition.feedback-id.v1", &marker.envelope_digest)?;
    Ok(marker.commit_id.as_str() == &*commit_id
        && marker.receipt_id.as_str() == &*receipt_id
        && marker.receipt_digest.as_str() == &*receipt
        && marker.staged_event_root.as_str() == &*staged_event
        && marker.finality_binding_digest.as_str() == &*finality_binding
        && marker.feedback_id.as_str() == &*feedback)
}

#[allow(dead_code)] // dark: #8600, consumed by the scoped retained receipt reader.
pub(super) mod paid {
    use super::*;
    use oasis7_proto::memory_budget::ReservedValue;
    use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};

    #[derive(Debug)]
    pub(in crate::world) enum Failure {
        Native(&'static str),
        Control(ControlPageError),
    }

    impl From<ControlPageError> for Failure {
        fn from(error: ControlPageError) -> Self {
            Self::Control(error)
        }
    }

    struct PaidText(ReservedValue<String>);
    impl Deref for PaidText {
        type Target = str;

        fn deref(&self) -> &str {
            self.0.as_str()
        }
    }

    struct ControlDigest<'a, 'pool, C>(&'a mut ControlPageContext<'pool, C>);
    impl<C: FnMut() -> bool> MarkerDigest for ControlDigest<'_, '_, C> {
        type Text = PaidText;
        type Error = ControlPageError;

        fn digest<T: Serialize>(
            &mut self,
            domain: &str,
            payload: &T,
        ) -> Result<PaidText, ControlPageError> {
            self.0
                .canonical_blake3(&(domain, payload), None)
                .map(PaidText)
        }
    }

    pub(in crate::world) fn validate_paid_marker<C: FnMut() -> bool>(
        marker: &WorldCommitRecordV1,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), Failure> {
        ctx.contribute(|ctx| {
            // Pay identifier trim, native shape, label comparisons and the
            // expected fixed-width digest comparisons before inspecting DATA.
            for text in required_fields(marker)
                .into_iter()
                .chain(dense_fields(marker))
                .chain([
                    marker.schema_version.as_str(),
                    marker.status.as_str(),
                    marker.finality_block_hash.as_deref().unwrap_or_default(),
                    marker.abort_reason.as_deref().unwrap_or_default(),
                    marker.response_artifact_digest.as_str(),
                    marker.response_context_discriminator.as_str(),
                ])
            {
                ctx.charge_work(1, 0)?;
                for chunk in text.as_bytes().chunks(8192) {
                    ctx.charge_work(1, chunk.len() as u64)?;
                }
            }
            ctx.charge_work(24, 6 * 71)?;
            validate(marker, &mut ControlDigest(ctx))?.map_err(Failure::Native)
        })
    }
}

#[cfg(test)]
impl crate::world::World {
    pub(crate) fn check_native_commit_marker_for_test(
        marker: &WorldCommitRecordV1,
    ) -> Result<(), WorldError> {
        validate_marker(marker)
    }

    pub(crate) fn check_paid_commit_marker_for_test<C: FnMut() -> bool>(
        marker: &WorldCommitRecordV1,
        ctx: &mut oasis7_world_state::control_page_cbor::ControlPageContext<'_, C>,
    ) -> Result<Verdict, oasis7_world_state::control_page_cbor::ControlPageError> {
        match paid::validate_paid_marker(marker, ctx) {
            Ok(()) => Ok(Ok(())),
            Err(paid::Failure::Native(reason)) => Ok(Err(reason)),
            Err(paid::Failure::Control(error)) => Err(error),
        }
    }
}
