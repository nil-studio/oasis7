//! Retain the exact decoded signed reply while this provider lease owns it.
use super::*;
use oasis7_formal_protocol::controlled_authority::formal::{
    FormalError,
    bounded_cbor_data::{BoundedCborDataErrorV1, probe_cbor_data_prefix_v1},
    bounded_context::WorkIdentityV1,
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};

#[derive(Debug)]
pub(super) struct Decoded {
    pub(super) signed: SignedMonotonicOracleReplyV1,
    ownership: Option<(MemoryReservation, WorkIdentityV1)>,
}
pub(super) enum State {
    Legacy(MonotonicOracleReplyBodyV1),
    Paid(ReservedValue<SignedMonotonicOracleReplyV1>, WorkIdentityV1),
}
impl std::ops::Deref for State {
    type Target = MonotonicOracleReplyBodyV1;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Legacy(body) => body,
            Self::Paid(reply, _) => &reply.body,
        }
    }
}
impl State {
    pub(super) fn check_origin(
        &self,
        budget: &mut Option<&mut dyn ProtectedOracleReplyBudgetV1>,
    ) -> Result<(), FencingError> {
        if let Self::Paid(reply, core) = self
            && let Some(budget) = budget.as_deref_mut()
            && let Some(mut work) = budget.request_work()
        {
            let ctx = work.context();
            if let Err(cause) = ctx.consume_steps(1) {
                return Err(budget.reject_request(cause));
            }
            if !reply.uses_budget(ctx.memory()) || *core != ctx.work().identity() {
                return Err(budget.reject_request(FormalError::Invalid(
                    "protected Oracle previous reply owner".into(),
                )));
            }
        }
        Ok(())
    }
    pub(super) fn authenticated(decoded: Decoded) -> Self {
        match decoded.ownership {
            Some((fee, core)) => Self::Paid(fee.retain(decoded.signed), core),
            None => Self::Legacy(decoded.signed.body),
        }
    }
}

// Closed SignedReply diagnostic type/field/variant and serde template inventory.
const DIAGNOSTIC_LABELS: &str = concat!(
    "SignedMonotonicOracleReplyV1 MonotonicOracleReplyBodyV1 EndpointCheckpointBindingV1 HeadAnchor ",
    "FormalHeadRefV1 record_id CheckpointIntentV1 EpochSealBodyV1 EndpointInstanceBindingV1 ",
    "SealedTailV1 LocalRequestIdentity MonotonicProviderEvidenceV1 MonotonicProviderStatementV1 ",
    "DurableSetProviderStateV1 DurableSetInstallReceiptV1 DurableSetInstallBodyV1 ",
    "ProtectedEndpointSignatureV1 ProtectedEndpointSignatureBodyV1 schema_version body signature ",
    "capability resource_binding request_digest challenge lease checkpoint pending seal evidence ",
    "native_checkpoint_bytes protected_custody durable_set protected_signature revision commitment ",
    "head position decision_hash qualified previous next checkpoint_bytes instance recovery_operation ",
    "highest_complete checkpoint_before tail next_epoch_floor world_id chain_id genesis_digest ",
    "authority_epoch endpoint_role endpoint_id endpoint_public_key instance_id storage_id ",
    "storage_fingerprint kind request frozen_input_digest frozen_certificate_digest proposal_digest ",
    "replica_prepare_digest primary_receipt_digest replica_receipt_digest verified_subject ",
    "operation_domain nonce_scope request_id statement instance_digest epoch_floor seal_digest transition_digest ",
    "successor_authority_id install_receipt activation_digest boundary independent_closure_root ",
    "independent_inventory_digest endpoint_signature_hex provider_signature_hex provider_evidence ",
    "custody endpoint_signature provider_signature ProviderCapabilityV1 EndpointRole SealedTailKindV1 ",
    "ProtectedSignerCustodyV1 ControlledLocalTest MonotonicExclusiveSignerStorageV1 Primary Replica ",
    "Empty Frozen Prepared Decision NonexportableLeaseBoundV1 option a string a sequence u8 u32 u64 ",
    "a boolean field identifier variant identifier invalid type: , expected  ",
    "invalid value: , expected  invalid length , expected  unknown field ``, expected  ",
    "unknown variant ``, expected  missing field `` duplicate field ``  at offset  one of   or  ",
    "struct  ",
);

fn layout(n: usize, sequence_hints: u64) -> usize {
    // The 1 MiB framing check precedes this function. This closed DTO has two
    // Vec<u8> and 95 String headers already included in the inline root. For
    // either Vec, serde's initial capacity is bounded by BOTH cautious(1 MiB)
    // and the total of the sequence hints observed even in a malformed prefix.
    let cautious = sequence_hints.min(1 << 20) as usize;
    // The two vectors can grow by 2n; string storage by 2n, indefinite input
    // scratch by 2n + 16 KiB. An escaped parse diagnostic adds 12n + 2K.
    let k = DIAGNOSTIC_LABELS.len() + 6 * 20 + 32 + 4 * 26;
    let parse = 2 * cautious + 18 * n + (16 << 10) + 2 * k;
    // After serde drops its partial graph the original and copied diagnostic
    // can coexist, including type names and decimal indices/offsets.
    let bridge = 24 * n + 4 * k + 64;
    let headers = size_of::<State>()
        + size_of::<serde_cbor::Deserializer<serde_cbor::de::SliceRead<'static>>>()
        + size_of::<serde_cbor::Error>()
        + size_of::<FencingError>()
        + size_of::<String>();
    parse.max(bridge) + headers
}

fn admit(
    raw: &[u8],
    work: &mut ProtectedOracleRequestWorkV1<'_>,
) -> Result<MemoryReservation, FormalError> {
    let (seq, values) = match probe_cbor_data_prefix_v1(raw, 128, work.context()) {
        Ok((shape, true)) => (shape.sequences, shape.values),
        Err(BoundedCborDataErrorV1::Common(cause)) => return Err(cause),
        // serde can visit children of an incomplete outer container that the
        // probe did not traverse. Cover both full cautious Vec hints, then
        // let the original codec determine the actual syntax/semantic error.
        Ok((_, false)) | Err(_) => (u64::MAX, raw.len() as u64),
    };
    work.context()
        .charge(values.saturating_add(1), raw.len() as u64)?;
    let ctx = work.context();
    ctx.consume_steps(1)?;
    ctx.memory()
        .reserve(layout(raw.len(), seq), MemoryClass::Ordinary)
        .map_err(|_| FormalError::Invalid("protected Oracle decoded reply admission".into()))
}

pub(super) fn decode(
    raw: &[u8],
    budget: &mut Option<&mut dyn ProtectedOracleReplyBudgetV1>,
) -> Result<Decoded, FencingError> {
    let mut work = budget.as_deref_mut().and_then(|b| b.request_work());
    let fee = work
        .as_mut()
        .map(|work| {
            let fee = admit(raw, work)?;
            Ok((fee, work.context().work().identity()))
        })
        .transpose();
    let fee = match fee {
        Ok(fee) => fee,
        Err(cause) => {
            return Err(budget
                .as_deref_mut()
                .map_or(FencingError::FencingUnproven, |b| b.reject_request(cause)));
        }
    };
    // A serde error already occurred before the next cancellation poll.
    // The old returned error string has its original ownership contract.
    let signed = serde_cbor::from_slice(raw).map_err(|error| invalid(error.to_string()))?;
    if fee.is_some()
        && let Some(b) = budget.as_deref_mut()
    {
        b.charge_io(0)?;
    }
    Ok(Decoded {
        signed,
        ownership: fee,
    })
}
