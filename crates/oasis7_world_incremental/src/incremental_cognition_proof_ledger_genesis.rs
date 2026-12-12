//! Provisional GEN roots for the actual independent Cognition ProofLedger.
use crate::{
    incremental_cognition_fields::CognitionEnvelopeRefV1,
    incremental_field_member::{MemberRecordError, MemberRecordWriteContext},
    incremental_json_records::{JsonRecordProfileV1, JsonWriteWorkV1, prepare_json_subtree_v1},
    incremental_projection::{FieldDescriptor, FieldDestination, FieldOwner, FieldShape},
};
use oasis7_formal_protocol::{
    incremental_state::{StateNamespaceV1, StatePageWriter},
    incremental_value::{ValueNodeReader, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use serde_json::Value;

#[path = "incremental_cognition_proof_ledger_manifest.rs"]
mod manifest;
pub use manifest::*;

pub(crate) fn profile(field: CognitionProofLedgerFieldV1) -> JsonRecordProfileV1 {
    use CognitionProofLedgerFieldV1::*;
    let (name, shape) = match field {
        CommitRecords => ("proof_ledger.commit_records.json.v1", FieldShape::Map),
        ReceiptRegistry => ("proof_ledger.receipt_registry.json.v1", FieldShape::Map),
        ReceiptLineageRegistry => (
            "proof_ledger.receipt_lineage_registry.json.v1",
            FieldShape::Map,
        ),
        Recovery => ("proof_ledger.recovery.json.v1", FieldShape::Map),
        RuntimeBinding => ("proof_ledger.runtime_binding.json.v1", FieldShape::Map),
        DelegationReceipts => ("proof_ledger.delegation.receipts.json.v2", FieldShape::Map),
        ServiceCausalProposals => (
            "proof_ledger.service_causal_proposals.json.v3",
            FieldShape::Value,
        ),
        ActionDigests => ("proof_ledger.action_digests.json.v3", FieldShape::Value),
    };
    JsonRecordProfileV1 {
        field: FieldDescriptor {
            owner: FieldOwner::Cognition,
            name,
            destination: FieldDestination::State(StateNamespaceV1::Artifacts),
            shape,
        },
        schema: [0xa1 + field as u8; 32],
    }
}

/// Borrow the original envelope. The detached roots and manifest are
/// provisional until the actual candidate's Result is verified and accepted.
pub fn prepare_cognition_proof_ledger_genesis_v1<W, C>(
    source: &Value,
    roots: [u8; 32],
    write: &mut MemberRecordWriteContext<'_, W, C>,
    work: &mut JsonWriteWorkV1,
) -> Result<ReservedValue<CognitionProofLedgerManifestV1>, MemberRecordError>
where
    W: StatePageWriter + ValueNodeReader,
    C: FnMut() -> bool,
{
    if (write.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    let source =
        CognitionEnvelopeRefV1::for_proof_ledger(source).map_err(MemberRecordError::Invalid)?;
    let fee = write
        .memory
        .reserve(
            std::mem::size_of::<CognitionProofLedgerManifestV1>() + 8 * 512,
            MemoryClass::Ordinary,
        )
        .map_err(ValueTreeError::Memory)?;
    let mut fields = std::array::from_fn(|_| None);
    for field in CognitionProofLedgerFieldV1::ALL {
        let value = match field {
            CognitionProofLedgerFieldV1::DelegationReceipts => source
                .field("agent_delegation")
                .and_then(|value| value.get("receipts")),
            _ => source.field(field.name()),
        };
        if let Some(value) = value {
            fields[field.index()] =
                Some(prepare_json_subtree_v1(profile(field), value, write, work)?);
        }
    }
    if (write.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    let manifest = CognitionProofLedgerManifestV1 {
        wire_version: CognitionProofLedgerWireVersionV1::V3,
        roots,
        previous_record: None,
        fields,
    };
    manifest.validate()?;
    Ok(fee.retain(manifest))
}

#[cfg(all(test, unix))]
#[path = "incremental_cognition_proof_ledger_genesis_tests.rs"]
pub(crate) mod tests;
