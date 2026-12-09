//! Advance the accepted original Journal hash state using real appended facts.
use super::store_error;
use oasis7_distfs::incremental_page_store::objects::{IncrementalObjectStore, ObjectIo};
use oasis7_formal_protocol::{
    incremental_execution::{
        ExecutionError, ExecutionFactKindV1, ExecutionFactRefV1, ExecutionFence,
        ExecutionTransaction, PreparedGuard,
    },
    incremental_state::MerkleNodeReader,
    incremental_value::ValueTreeError,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_world_incremental::{
    incremental_cognition_history::{
        CognitionHistoryFieldV1, CognitionHistoryHeadV1, CognitionHistoryIndexRowV1,
        CognitionJournalAppendV1, CognitionOriginalIdentityStatusV1,
    },
    incremental_cognition_history_cbor::{
        CognitionHistoryCborWorkV1, CognitionHistoryRecordSchemaV1, CognitionOriginalCborRequestV1,
        verify_cognition_history_original_record_schema_v1,
    },
    incremental_cognition_history_hash_outboard::{
        CognitionHeadHashBuilderV1, CognitionHeadHashStateV1, CognitionHeadHashV1,
        CognitionHeadHashWorkV1,
    },
    incremental_cognition_history_lifecycle::is_cognition_lifecycle_kind_v1,
    incremental_cognition_lifecycle_qualification_v2::{
        CognitionJournalAppendParentV2, CognitionLifecycleQualificationV2,
    },
    incremental_field_overlay::WorldFieldOverlayErrorV1,
};
use std::{
    cell::RefCell,
    io::{self, Read},
    mem::size_of,
};

#[path = "incremental_cognition_journal_accepted_probes.rs"]
mod accepted_probes;
pub use accepted_probes::{
    CognitionAcceptedJournalProbeErrorV2, CognitionAcceptedJournalProbeLookupV2,
    CognitionAcceptedJournalProbeRequestV2, CognitionAcceptedJournalProbeWorkV2,
    PreparedCognitionAcceptedJournalProbesV2, prepare_cognition_accepted_journal_probes_v2,
};
#[path = "incremental_cognition_journal_retained_index.rs"]
mod retained_index;
pub use retained_index::*;
#[path = "incremental_cognition_journal_suffix_probes.rs"]
mod suffix_probes;
use suffix_probes::ProbeRows;
pub use suffix_probes::{
    PreparedCognitionJournalSuffixProbesV2, prepare_cognition_journal_suffix_probes_v2,
};

pub struct CognitionJournalFrontierRequestV2<'a> {
    pub parent: &'a ReservedValue<CognitionJournalAppendParentV2<'a>>,
    pub append: &'a ReservedValue<CognitionJournalAppendV1>,
    pub guard: &'a PreparedGuard,
    pub live: &'a ExecutionFence,
}

pub struct CognitionJournalFrontierReadV2<'a, 'store, 'io> {
    pub objects: &'a IncrementalObjectStore<'store>,
    pub io: &'a mut ObjectIo<'io>,
    pub memory: &'a MemoryBudget,
}

pub struct CognitionJournalFrontierWorkV2 {
    pub cbor: CognitionHistoryCborWorkV1,
    pub head: CognitionHeadHashWorkV1,
}

/// Provisional original hash after the authenticated Event suffix. The caller
/// still owns the surrounding state and independently signed publication.
pub struct PreparedCognitionJournalFrontierV2 {
    state: ReservedValue<CognitionHeadHashStateV1>,
    previous_head: CognitionHistoryHeadV1,
    records: u64,
    sequence: u64,
    digest: [u8; 32],
    tail: [u8; 32],
    operation: PreparedGuard,
}

impl PreparedCognitionJournalFrontierV2 {
    pub fn state(&self) -> &ReservedValue<CognitionHeadHashStateV1> {
        &self.state
    }

    pub(super) fn previous_head(&self) -> &CognitionHistoryHeadV1 {
        &self.previous_head
    }

    pub fn records(&self) -> u64 {
        self.records
    }

    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub fn last_event_digest(&self) -> [u8; 32] {
        self.tail
    }

    pub fn validate_transaction<K: MerkleNodeReader>(
        &self,
        transaction: &ExecutionTransaction<'_, K>,
    ) -> Result<(), ExecutionError> {
        transaction.validate_exact_transaction_identity(&self.operation)
    }
}

pub fn prepare_cognition_journal_frontier_v2<K: MerkleNodeReader, C: FnMut() -> bool>(
    request: CognitionJournalFrontierRequestV2<'_>,
    transaction: &mut ExecutionTransaction<'_, K>,
    source: &mut CognitionJournalFrontierReadV2<'_, '_, '_>,
    work: &mut CognitionJournalFrontierWorkV2,
    cancelled: C,
) -> Result<ReservedValue<PreparedCognitionJournalFrontierV2>, WorldFieldOverlayErrorV1> {
    prepare_journal_frontier(request, transaction, source, work, cancelled, false, None)
}

/// Physical exact expiry suffix proof paired with its already qualified
/// inherited lifecycle. This only proves lifecycle inheritance for this suffix.
pub struct PreparedCognitionExpiryJournalFrontierV2<'a> {
    frontier: ReservedValue<PreparedCognitionJournalFrontierV2>,
    lifecycle: &'a ReservedValue<CognitionLifecycleQualificationV2>,
    append: &'a ReservedValue<CognitionJournalAppendV1>,
}

impl PreparedCognitionExpiryJournalFrontierV2<'_> {
    pub fn frontier(&self) -> &ReservedValue<PreparedCognitionJournalFrontierV2> {
        &self.frontier
    }

    pub(super) fn append(&self) -> &ReservedValue<CognitionJournalAppendV1> {
        self.append
    }

    pub fn unchanged_lifecycle<K: MerkleNodeReader>(
        &self,
        transaction: &ExecutionTransaction<'_, K>,
    ) -> Result<&ReservedValue<CognitionLifecycleQualificationV2>, ExecutionError> {
        self.frontier.validate_transaction(transaction)?;
        Ok(self.lifecycle)
    }
}

// dark: #8600
pub fn prepare_cognition_expiry_journal_frontier_v2<'a, K: MerkleNodeReader, C: FnMut() -> bool>(
    request: CognitionJournalFrontierRequestV2<'a>,
    transaction: &mut ExecutionTransaction<'_, K>,
    source: &mut CognitionJournalFrontierReadV2<'_, '_, '_>,
    work: &mut CognitionJournalFrontierWorkV2,
    cancelled: C,
) -> Result<PreparedCognitionExpiryJournalFrontierV2<'a>, WorldFieldOverlayErrorV1> {
    let lifecycle = request.parent.lifecycle();
    let append = request.append;
    let frontier =
        prepare_journal_frontier(request, transaction, source, work, cancelled, true, None)?;
    Ok(PreparedCognitionExpiryJournalFrontierV2 {
        frontier,
        lifecycle,
        append,
    })
}

fn prepare_journal_frontier<K: MerkleNodeReader, C: FnMut() -> bool>(
    request: CognitionJournalFrontierRequestV2<'_>,
    transaction: &mut ExecutionTransaction<'_, K>,
    source: &mut CognitionJournalFrontierReadV2<'_, '_, '_>,
    work: &mut CognitionJournalFrontierWorkV2,
    cancelled: C,
    expiry_only: bool,
    mut probes: Option<&mut ProbeRows<'_>>,
) -> Result<ReservedValue<PreparedCognitionJournalFrontierV2>, WorldFieldOverlayErrorV1> {
    let cancelled = RefCell::new(cancelled);
    transaction.contribute(|tx| {
        tx.validate_guard(request.guard, request.live)?;
        if (cancelled.borrow_mut())() {
            return Err(ValueTreeError::Cancelled.into());
        }
        let memory = source.memory;
        let fence = tx.parent_fence();
        let parent = request.parent;
        let append = request.append;
        if !tx.uses_budget(memory)
            || !parent.uses_budget(memory)
            || parent.reserved_bytes() < size_of::<CognitionJournalAppendParentV2<'_>>()
            || !append.uses_budget(memory)
            || !append.index().uses_budget(memory)
            || !source.objects.uses_budget(memory)
            || source.io.class != MemoryClass::Ordinary
            || parent.roots_id() != fence.parent_roots
            || parent.head_body_id() != fence.parent_commit
        {
            return Err(ValueTreeError::Invalid("Cognition Journal frontier source").into());
        }
        append.validate_frontier_source(parent.head_record_id(), tx)?;
        let rows = append.rows();
        let count = u64::try_from(rows.len())
            .map_err(|_| ValueTreeError::Invalid("Cognition Journal frontier count"))?;
        let records = parent
            .records()
            .checked_add(count)
            .ok_or(ValueTreeError::Invalid("Cognition Journal frontier count"))?;
        if count == 0 || records != append.index().record_count() {
            return Err(ValueTreeError::Invalid("Cognition Journal frontier count").into());
        }
        let fee = memory
            .reserve(
                size_of::<PreparedCognitionJournalFrontierV2>(),
                MemoryClass::Ordinary,
            )
            .map_err(ValueTreeError::Memory)?;
        let mut builder = CognitionHeadHashBuilderV1::append_to(
            parent.frontier(),
            memory,
            MemoryClass::Ordinary,
            || (cancelled.borrow_mut())(),
        )?;
        let mut previous = parent.last_event_digest();
        let mut sequence = parent.sequence();
        for row in rows {
            if (cancelled.borrow_mut())() {
                return Err(ValueTreeError::Cancelled.into());
            }
            if row.encoded_bytes > work.cbor.bytes_remaining {
                return Err(ValueTreeError::ResourceLimited("Cognition CBOR admission").into());
            }
            if row.encoded_bytes > work.head.input_bytes_remaining {
                return Err(ValueTreeError::ResourceLimited("cognition head hash input").into());
            }
            let position = usize::try_from(row.location.ordinal)
                .map_err(|_| ValueTreeError::Invalid("Cognition Journal frontier fact ordinal"))?;
            let expected = ExecutionFactRefV1 {
                kind: ExecutionFactKindV1::Event,
                id: row.location.original,
            };
            if tx.ordered_fact(position) != Some(&expected) {
                return Err(
                    ValueTreeError::Invalid("Cognition Journal frontier fact identity").into(),
                );
            }
            let schema = verify_journal_original(*row, source, &mut builder, work, &cancelled)?;
            if expiry_only {
                const EXPIRY: &str = "ContinuationExpired";
                // The checked kind holds at most 256 bytes. Cover its second
                // UTF-8 access, fixed-name comparison and native classifier.
                work.cbor.key_bytes_remaining = work
                    .cbor
                    .key_bytes_remaining
                    .checked_sub(256 + 16 * EXPIRY.len() as u64)
                    .ok_or(ValueTreeError::ResourceLimited(
                        "Cognition Journal expiry kind work",
                    ))?;
                if schema.event_kind() != Some(EXPIRY) || is_cognition_lifecycle_kind_v1(EXPIRY) {
                    return Err(
                        ValueTreeError::Invalid("Cognition Journal expiry suffix kind").into(),
                    );
                }
            }
            let semantic = schema.semantic();
            sequence = sequence.saturating_add(1);
            if semantic.sequence() != Some(sequence) || semantic.parent() != Some(previous) {
                return Err(ValueTreeError::Invalid(
                    "Cognition Journal frontier sequence or parent",
                )
                .into());
            }
            let CognitionOriginalIdentityStatusV1::DigestMatched(digest) =
                semantic.identity_status()
            else {
                return Err(ValueTreeError::Invalid(
                    "Cognition Journal frontier original identity",
                )
                .into());
            };
            if let Some(probes) = &mut probes {
                probes.observe(digest, &mut work.cbor)?;
            }
            previous = Some(digest);
        }
        let state = builder.finish(|| (cancelled.borrow_mut())())?;
        let digest = state.digest(
            CognitionHeadHashV1::Journal,
            records,
            sequence,
            &mut work.head,
            || (cancelled.borrow_mut())(),
        )?;
        let tail = previous.ok_or(ValueTreeError::Invalid("Cognition Journal frontier tail"))?;
        Ok(fee.retain(PreparedCognitionJournalFrontierV2 {
            state,
            previous_head: CognitionHistoryHeadV1 {
                sequence: parent.sequence(),
                digest: parent.head_digest(),
            },
            records,
            sequence,
            digest,
            tail,
            operation: tx.guard(),
        }))
    })
}

fn verify_journal_original<C: FnMut() -> bool>(
    row: CognitionHistoryIndexRowV1,
    source: &mut CognitionJournalFrontierReadV2<'_, '_, '_>,
    builder: &mut CognitionHeadHashBuilderV1,
    work: &mut CognitionJournalFrontierWorkV2,
    cancelled: &RefCell<C>,
) -> Result<ReservedValue<CognitionHistoryRecordSchemaV1>, WorldFieldOverlayErrorV1> {
    let mut cursor = source
        .objects
        .verified_original_cursor(&row.location.original, row.encoded_bytes, source.io)
        .map_err(store_error)?;
    if cursor.length() != row.encoded_bytes {
        return Err(ValueTreeError::Invalid("Cognition Journal frontier original length").into());
    }
    let (schema, append_error) = {
        let mut reader = AppendRead {
            input: &mut cursor,
            builder,
            work: &mut work.head,
            cancelled,
            error: None,
        };
        let result = verify_cognition_history_original_record_schema_v1(
            CognitionOriginalCborRequestV1 {
                field: CognitionHistoryFieldV1::JournalEvents,
                id: row.location.original,
                bytes: row.encoded_bytes,
            },
            &mut reader,
            source.memory,
            MemoryClass::Ordinary,
            &mut work.cbor,
            || (cancelled.borrow_mut())(),
        );
        (result, reader.error.take())
    };
    if let Some(error) = append_error {
        return Err(error.into());
    }
    if let Some(error) = cursor.take_error() {
        return Err(store_error(error).into());
    }
    let schema = schema?;
    cursor.finish().map_err(store_error)?;
    Ok(schema)
}

struct AppendRead<'a, R, C> {
    input: &'a mut R,
    builder: &'a mut CognitionHeadHashBuilderV1,
    work: &'a mut CognitionHeadHashWorkV1,
    cancelled: &'a RefCell<C>,
    error: Option<ValueTreeError>,
}

impl<R: Read, C: FnMut() -> bool> Read for AppendRead<'_, R, C> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.error.is_some() {
            return Err(io::Error::other("Cognition Journal frontier refused"));
        }
        let count = self.input.read(buffer)?;
        if count != 0
            && let Err(error) = self.builder.append(&buffer[..count], self.work, || {
                (self.cancelled.borrow_mut())()
            })
        {
            self.error = Some(error);
            return Err(io::Error::other("Cognition Journal frontier refused"));
        }
        Ok(count)
    }
}
