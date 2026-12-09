//! Stage the two Current Journal controls from the real provisional frontier.
use super::PreparedCognitionJournalFrontierV2;
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, ExecutionFence, ExecutionTransaction, PreparedGuard},
    incremental_state::{MerkleNodeReader, StatePageWriter},
    incremental_value::{ValueNodeReader, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_world_incremental::{
    incremental_cognition_control_overlay::{CognitionControlValueV1, change_cognition_control_v1},
    incremental_cognition_fields::CognitionControlFieldV1,
    incremental_cognition_history::CognitionHistoryHeadV1,
    incremental_field_member::MemberRecordWriteContext,
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
};

/// Provisional Current head after both actual overlay changes succeeded.
pub struct PreparedCognitionJournalCurrentHeadV2 {
    head: CognitionHistoryHeadV1,
    operation: PreparedGuard,
}

impl PreparedCognitionJournalCurrentHeadV2 {
    pub fn head(&self) -> &CognitionHistoryHeadV1 {
        &self.head
    }

    pub(super) fn validate_current_source<M: MerkleNodeReader>(
        &self,
        transaction: &ExecutionTransaction<'_, M>,
        live: &ExecutionFence,
    ) -> Result<(), ExecutionError> {
        transaction.validate_read_source_guard(&self.operation, live)
    }

    pub fn validate_transaction<M: MerkleNodeReader>(
        &self,
        transaction: &ExecutionTransaction<'_, M>,
    ) -> Result<(), ExecutionError> {
        transaction.validate_exact_transaction_identity(&self.operation)
    }
}

/// Both controls contribute to one operation, using the predecessor and
/// successor authenticated by its frontier. Failure poisons that operation.
pub fn contribute_cognition_journal_current_head_v2<M, R, E, C, W, D>(
    frontier: &ReservedValue<PreparedCognitionJournalFrontierV2>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, D>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<ReservedValue<PreparedCognitionJournalCurrentHeadV2>, WorldFieldOverlayErrorV1>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter,
    D: FnMut() -> bool,
{
    let WorldFieldOverlayContextV1 {
        transaction,
        values,
        key_work,
        semantic_bytes,
        record_bytes,
        take_state_error,
        cancelled,
    } = context;
    transaction.contribute(|tx| {
        tx.validate_guard(guard, live)?;
        frontier.validate_transaction(tx)?;
        if !frontier.uses_budget(values.memory) || !frontier.state().uses_budget(values.memory) {
            return Err(ValueTreeError::Invalid("Cognition Journal Current frontier pool").into());
        }
        let fee = values
            .memory
            .reserve(
                std::mem::size_of::<PreparedCognitionJournalCurrentHeadV2>(),
                MemoryClass::Ordinary,
            )
            .map_err(ValueTreeError::Memory)?;
        let previous = frontier.previous_head();
        let before = previous.digest.map(digest_text);
        let after = digest_text(frontier.digest());
        let mut current = WorldFieldOverlayContextV1 {
            transaction: tx,
            values: ValueReadContext {
                source: values.source,
                memory: values.memory,
                class: values.class,
                io: &mut *values.io,
            },
            key_work,
            semantic_bytes: *semantic_bytes,
            record_bytes: *record_bytes,
            take_state_error,
            cancelled,
        };
        for (field, change) in [
            (
                CognitionControlFieldV1::JournalHeadSeq,
                (
                    CognitionControlValueV1::Unsigned(previous.sequence),
                    CognitionControlValueV1::Unsigned(frontier.sequence()),
                ),
            ),
            (
                CognitionControlFieldV1::JournalHeadDigest,
                (
                    CognitionControlValueV1::Text(before.as_ref().map_or("", text)),
                    CognitionControlValueV1::Text(text(&after)),
                ),
            ),
        ] {
            let guard = current.transaction.guard();
            change_cognition_control_v1(field, change, &mut current, write, &guard, live)?;
        }
        Ok(fee.retain(PreparedCognitionJournalCurrentHeadV2 {
            head: CognitionHistoryHeadV1 {
                sequence: frontier.sequence(),
                digest: Some(frontier.digest()),
            },
            operation: current.transaction.guard(),
        }))
    })
}

const PREFIX: &[u8; 7] = b"blake3:";
const DIGEST_TEXT_BYTES: usize = PREFIX.len() + 64;

fn digest_text(digest: [u8; 32]) -> [u8; DIGEST_TEXT_BYTES] {
    let mut text = [0; DIGEST_TEXT_BYTES];
    text[..PREFIX.len()].copy_from_slice(PREFIX);
    text[PREFIX.len()..].copy_from_slice(blake3::Hash::from(digest).to_hex().as_bytes());
    text
}

fn text(bytes: &[u8; DIGEST_TEXT_BYTES]) -> &str {
    std::str::from_utf8(bytes).expect("BLAKE3 digest text is ASCII")
}
