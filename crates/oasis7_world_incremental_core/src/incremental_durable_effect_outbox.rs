//! Declarative `SparseTableSchemaV1` ledger binding for post-commit
//! [`DurableEffectOutboxRecordV1`] records (`DES-WR-SC32-V1` §5.4, §6, §7).
//!
//! Uses `FieldOwner::Runtime`, `FieldShape::ByteMap`, and `StateNamespaceV1::Effects`
//! with canonical CBOR record payloads keyed by length-prefixed
//! [`DurableEffectOutboxKeyV1`] (`(world_id, execution_receipt_id, effect_id)`).

use std::collections::BTreeMap;
use std::io::{self, Write};

use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFence, ExecutionWriteV1, PreparedGuard},
    incremental_state::{MerkleNodeReader, StateNamespaceV1},
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_world_state::{
    DurableEffectExternalAckReceiptV1, DurableEffectOutboxError, DurableEffectOutboxKeyV1,
    DurableEffectOutboxRecordV1, DurableEffectReconcileDecisionV1,
    MAX_DURABLE_OUTBOX_PAYLOAD_BYTES, WorldTime,
};

use crate::{
    incremental_field_member::{
        FieldDescriptor, FieldDestination, FieldOwner, FieldShape, MemberPayloadCodecV1,
        MemberPayloadRefV1, MemberReadProfileV1, MemberRecordError, MemberRecordLimitsV1,
        MemberRecordWriteContext, WorldFieldKeyV1, read_member_record_profile_v1,
    },
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_field_read::WorldFieldReadContextV1,
    incremental_sparse_table::{
        SparseKeyV1, SparseOverlayMutationPlanV1, SparseTableGenesisCountersV1,
        SparseTableLabelsV1, SparseTableSchemaV1, emit_genesis_entry_v1, emit_genesis_metadata_v1,
        mutate_overlay_entry_v1, read_authenticated_entry_v1, read_overlay_entry_v1,
    },
};

/// Upper bound on encoded canonical CBOR bytes of a single [`DurableEffectOutboxRecordV1`].
///
/// Standard `serde` sequence encoding for `Vec<u8>` represents each byte `>= 24` (`0x18..=0xff`)
/// as a 2-byte CBOR unsigned integer, so a maximum `64 KiB` payload requires `2 * MAX + 8192`.
pub const MAX_DURABLE_OUTBOX_RECORD_CBOR_BYTES: u64 =
    (MAX_DURABLE_OUTBOX_PAYLOAD_BYTES as u64) * 2 + 8192;

/// Declarative `SparseTableSchemaV1` token for the runtime durable effect outbox ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DurableEffectOutboxTableV1;

impl DurableEffectOutboxTableV1 {
    pub const FIELD_NAME: &'static str = "durable_effect_outbox";

    pub const fn runtime_descriptor() -> FieldDescriptor {
        FieldDescriptor {
            owner: FieldOwner::Runtime,
            name: Self::FIELD_NAME,
            destination: FieldDestination::State(StateNamespaceV1::Effects),
            shape: FieldShape::ByteMap,
        }
    }
}

impl SparseTableSchemaV1 for DurableEffectOutboxTableV1 {
    fn field_name(self) -> &'static str {
        Self::FIELD_NAME
    }

    fn field_owner(self) -> FieldOwner {
        FieldOwner::Runtime
    }

    fn field_shape(self) -> FieldShape {
        FieldShape::ByteMap
    }

    fn namespace(self) -> StateNamespaceV1 {
        StateNamespaceV1::Effects
    }

    fn labels(self) -> SparseTableLabelsV1 {
        SparseTableLabelsV1 {
            registration: "durable effect outbox registration",
            records_limit: "durable effect outbox records",
            count_overflow: "durable effect outbox count",
            missing_metadata: "durable effect outbox missing metadata",
            overlay_pool: "durable effect outbox overlay pool/class",
            writer_key: "durable effect outbox writer key",
        }
    }

    fn descriptor(self) -> Result<FieldDescriptor, ValueTreeError> {
        Ok(Self::runtime_descriptor())
    }
}

fn validate_sparse_key(key: &DurableEffectOutboxKeyV1) -> Result<(), ValueTreeError> {
    key.validate()
        .map_err(|_| ValueTreeError::Invalid("durable effect outbox key"))
}

struct BoundedByteWriter {
    bytes: Vec<u8>,
    max_bytes: usize,
}

impl BoundedByteWriter {
    fn new(max_bytes: usize) -> Self {
        Self {
            bytes: Vec::new(),
            max_bytes,
        }
    }
}

impl Write for BoundedByteWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let next_len = self
            .bytes
            .len()
            .checked_add(buf.len())
            .ok_or_else(|| io::Error::other("durable outbox byte overflow"))?;
        if next_len > self.max_bytes {
            return Err(io::Error::other("durable outbox record bound exceeded"));
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn decode_outbox_record_bytes<R: ValueNodeReader>(
    expected_key: &DurableEffectOutboxKeyV1,
    (root, encoded_key, semantic_bytes): (&[u8; 32], &WorldFieldKeyV1, u64),
    values: &mut ValueReadContext<'_, R>,
    limits: MemberRecordLimitsV1,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<DurableEffectOutboxRecordV1, ValueTreeError> {
    let capped_max = limits
        .payload_bytes
        .min(MAX_DURABLE_OUTBOX_RECORD_CBOR_BYTES);
    let max_usize = usize::try_from(capped_max)
        .map_err(|_| ValueTreeError::Invalid("durable effect outbox payload bound"))?;
    let _charge = values.memory.reserve(max_usize, values.class)?;
    let mut writer = BoundedByteWriter::new(max_usize);
    let info = read_member_record_profile_v1(
        root,
        encoded_key,
        values,
        MemberReadProfileV1 {
            codec: MemberPayloadCodecV1::Bytes,
            semantic_bytes,
            limits: MemberRecordLimitsV1 {
                semantic_bytes: limits.semantic_bytes,
                payload_bytes: capped_max,
                record_bytes: limits.record_bytes,
            },
        },
        &mut io::sink(),
        &mut writer,
        &mut *cancelled,
    )?;
    if cancelled() {
        return Err(ValueTreeError::Cancelled);
    }
    if info.payload_bytes != writer.bytes.len() as u64 {
        return Err(ValueTreeError::Invalid(
            "durable effect outbox payload length",
        ));
    }
    let record = DurableEffectOutboxRecordV1::decode_canonical_cbor(&writer.bytes)
        .map_err(|_| ValueTreeError::Invalid("durable effect outbox canonical CBOR"))?;
    if &record.key() != expected_key {
        return Err(ValueTreeError::Invalid(
            "durable effect outbox record key mismatch",
        ));
    }
    Ok(record)
}

/// Emit the authenticated field metadata and canonical CBOR records for the durable effect
/// outbox ledger during IWS genesis preparation.
pub fn prepare_durable_effect_outbox_genesis_v1<
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    source: &BTreeMap<DurableEffectOutboxKeyV1, DurableEffectOutboxRecordV1>,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    records: &mut u64,
    sink: &mut S,
) -> Result<u64, MemberRecordError> {
    let schema = DurableEffectOutboxTableV1;
    let descriptor = emit_genesis_metadata_v1(schema, context, records, sink)?;
    let mut count = 0u64;
    for (key, record) in source {
        key.validate()
            .map_err(|_| MemberRecordError::Invalid("durable effect outbox genesis key"))?;
        if &record.key() != key {
            return Err(MemberRecordError::Invalid(
                "durable effect outbox genesis key/record mismatch",
            ));
        }
        let cbor = record
            .encode_canonical_cbor()
            .map_err(|_| MemberRecordError::Invalid("durable effect outbox genesis CBOR"))?;
        emit_genesis_entry_v1(
            schema,
            descriptor,
            key,
            MemberPayloadRefV1::Bytes(&cbor),
            context,
            SparseTableGenesisCountersV1 {
                remaining_records: records,
                emitted_entries: &mut count,
            },
            sink,
        )?;
    }
    Ok(count)
}

/// Authenticate and decode a single [`DurableEffectOutboxRecordV1`] from a fixed `Effects` root.
pub fn read_durable_effect_outbox_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    key: &DurableEffectOutboxKeyV1,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    max_record_cbor_bytes: u64,
) -> Result<Option<DurableEffectOutboxRecordV1>, ValueTreeError> {
    read_authenticated_entry_v1(
        DurableEffectOutboxTableV1,
        SparseKeyV1::checked(key, validate_sparse_key(key)),
        context,
        |root, encoded_key, semantic_bytes, context| {
            decode_outbox_record_bytes(
                key,
                (root, encoded_key, semantic_bytes),
                &mut context.values,
                MemberRecordLimitsV1 {
                    semantic_bytes: context.semantic_bytes,
                    payload_bytes: max_record_cbor_bytes,
                    record_bytes: context.record_bytes,
                },
                &mut context.cancelled,
            )
        },
    )
}

/// Authenticate and decode a single [`DurableEffectOutboxRecordV1`] from a transactional overlay.
pub fn read_durable_effect_outbox_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    key: &DurableEffectOutboxKeyV1,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    max_record_cbor_bytes: u64,
) -> Result<Option<DurableEffectOutboxRecordV1>, WorldFieldOverlayErrorV1> {
    read_overlay_entry_v1(
        DurableEffectOutboxTableV1,
        SparseKeyV1::checked(key, validate_sparse_key(key)),
        context,
        |root, encoded_key, semantic_bytes, records| {
            decode_outbox_record_bytes(
                key,
                (root, encoded_key, semantic_bytes),
                records.values,
                MemberRecordLimitsV1 {
                    semantic_bytes: records.semantic_bytes,
                    payload_bytes: max_record_cbor_bytes,
                    record_bytes: records.record_bytes,
                },
                records.cancelled,
            )
        },
    )
}

/// Compare-and-swap operation applied to a single durable outbox overlay key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DurableEffectOutboxOverlayChangeV1 {
    /// Insert a new outbox record, deduplicate if identical, or freeze original with
    /// `effect_id_conflict` if digests/payload diverge.
    UpsertCandidate {
        candidate: Box<DurableEffectOutboxRecordV1>,
        now: WorldTime,
    },
    /// Transition an existing `Queued | Dispatched` record to `Dispatched`.
    MarkDispatched,
    /// Acknowledge an existing record after verifying `(descriptor_hash, intent_hash, payload_hash)`,
    /// or freeze with `effect_id_conflict` on mismatch.
    ApplyExternalAck {
        descriptor_hash: String,
        intent_hash: String,
        payload_hash: String,
        ack: DurableEffectExternalAckReceiptV1,
        now: WorldTime,
    },
}

/// Outcome of [`change_durable_effect_outbox_overlay_v1`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DurableEffectOutboxOverlayOutcomeV1 {
    Inserted(Box<DurableEffectOutboxRecordV1>),
    IdempotentNoOp(Box<DurableEffectOutboxRecordV1>),
    Updated(Box<DurableEffectOutboxRecordV1>),
    ConflictFrozen {
        frozen_record: Box<DurableEffectOutboxRecordV1>,
        error: DurableEffectOutboxError,
    },
}

/// Apply a compare-and-swap durable outbox mutation on a transactional `ExecutionTransaction`
/// overlay via [`SparseTableSchemaV1`].
pub fn change_durable_effect_outbox_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: ValueNodeWriter,
    CW: FnMut() -> bool,
>(
    key: &DurableEffectOutboxKeyV1,
    change: DurableEffectOutboxOverlayChangeV1,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
    max_record_cbor_bytes: u64,
) -> Result<DurableEffectOutboxOverlayOutcomeV1, WorldFieldOverlayErrorV1> {
    let mut cbor_scratch = Vec::new();
    let mut outcome_slot: Option<DurableEffectOutboxOverlayOutcomeV1> = None;

    mutate_overlay_entry_v1(
        DurableEffectOutboxTableV1,
        SparseKeyV1::checked(key, validate_sparse_key(key)),
        context,
        write,
        guard,
        live,
        |existing_root, encoded_key, semantic_bytes, records| {
            let existing = existing_root
                .map(|root| {
                    decode_outbox_record_bytes(
                        key,
                        (&root, encoded_key, semantic_bytes),
                        records.values,
                        MemberRecordLimitsV1 {
                            semantic_bytes: records.semantic_bytes,
                            payload_bytes: max_record_cbor_bytes,
                            record_bytes: records.record_bytes,
                        },
                        records.cancelled,
                    )
                })
                .transpose()?;

            match (existing, change) {
                (None, DurableEffectOutboxOverlayChangeV1::UpsertCandidate { candidate, .. }) => {
                    if &candidate.key() != key {
                        return Err(ValueTreeError::Invalid(
                            "durable effect outbox candidate key mismatch",
                        )
                        .into());
                    }
                    cbor_scratch = candidate.encode_canonical_cbor().map_err(|_| {
                        ValueTreeError::Invalid("durable effect outbox candidate invalid")
                    })?;
                    outcome_slot = Some(DurableEffectOutboxOverlayOutcomeV1::Inserted(candidate));
                    Ok(SparseOverlayMutationPlanV1::Write(Some(
                        MemberPayloadRefV1::Bytes(&cbor_scratch),
                    )))
                }
                (
                    Some(current),
                    DurableEffectOutboxOverlayChangeV1::UpsertCandidate { candidate, now },
                ) => match current
                    .reconcile_same_key_candidate(&candidate, now)
                    .map_err(|_| {
                        ValueTreeError::Invalid("durable effect outbox candidate reconcile")
                    })? {
                    DurableEffectReconcileDecisionV1::IdempotentNoOp => {
                        outcome_slot = Some(DurableEffectOutboxOverlayOutcomeV1::IdempotentNoOp(
                            Box::new(current),
                        ));
                        Ok(SparseOverlayMutationPlanV1::NoOp)
                    }
                    DurableEffectReconcileDecisionV1::ConflictFreeze {
                        frozen_record,
                        error,
                    } => {
                        let already_frozen = current == *frozen_record;
                        if already_frozen {
                            outcome_slot =
                                Some(DurableEffectOutboxOverlayOutcomeV1::ConflictFrozen {
                                    frozen_record,
                                    error,
                                });
                            Ok(SparseOverlayMutationPlanV1::NoOp)
                        } else {
                            cbor_scratch = frozen_record.encode_canonical_cbor().map_err(|_| {
                                ValueTreeError::Invalid("durable effect outbox freeze CBOR")
                            })?;
                            outcome_slot =
                                Some(DurableEffectOutboxOverlayOutcomeV1::ConflictFrozen {
                                    frozen_record,
                                    error,
                                });
                            Ok(SparseOverlayMutationPlanV1::Write(Some(
                                MemberPayloadRefV1::Bytes(&cbor_scratch),
                            )))
                        }
                    }
                },
                (None, DurableEffectOutboxOverlayChangeV1::MarkDispatched)
                | (None, DurableEffectOutboxOverlayChangeV1::ApplyExternalAck { .. }) => {
                    Err(ValueTreeError::Invalid("durable effect outbox missing entry").into())
                }
                (Some(current), DurableEffectOutboxOverlayChangeV1::MarkDispatched) => {
                    let next = current.mark_dispatched().map_err(|_| {
                        ValueTreeError::Invalid("durable effect outbox dispatch transition")
                    })?;
                    if next == current {
                        outcome_slot = Some(DurableEffectOutboxOverlayOutcomeV1::IdempotentNoOp(
                            Box::new(current),
                        ));
                        return Ok(SparseOverlayMutationPlanV1::NoOp);
                    }
                    cbor_scratch = next.encode_canonical_cbor().map_err(|_| {
                        ValueTreeError::Invalid("durable effect outbox dispatch CBOR")
                    })?;
                    outcome_slot =
                        Some(DurableEffectOutboxOverlayOutcomeV1::Updated(Box::new(next)));
                    Ok(SparseOverlayMutationPlanV1::Write(Some(
                        MemberPayloadRefV1::Bytes(&cbor_scratch),
                    )))
                }
                (
                    Some(current),
                    DurableEffectOutboxOverlayChangeV1::ApplyExternalAck {
                        descriptor_hash,
                        intent_hash,
                        payload_hash,
                        ack,
                        now,
                    },
                ) => match current
                    .apply_external_ack(&descriptor_hash, &intent_hash, &payload_hash, ack, now)
                    .map_err(|_| ValueTreeError::Invalid("durable effect outbox ack transition"))?
                {
                    Ok(next) => {
                        if next == current {
                            outcome_slot =
                                Some(DurableEffectOutboxOverlayOutcomeV1::IdempotentNoOp(
                                    Box::new(current),
                                ));
                            return Ok(SparseOverlayMutationPlanV1::NoOp);
                        }
                        cbor_scratch = next.encode_canonical_cbor().map_err(|_| {
                            ValueTreeError::Invalid("durable effect outbox ack CBOR")
                        })?;
                        outcome_slot =
                            Some(DurableEffectOutboxOverlayOutcomeV1::Updated(Box::new(next)));
                        Ok(SparseOverlayMutationPlanV1::Write(Some(
                            MemberPayloadRefV1::Bytes(&cbor_scratch),
                        )))
                    }
                    Err((frozen, error)) => {
                        let already_frozen = current == frozen;
                        let frozen_record = Box::new(frozen);
                        if already_frozen {
                            outcome_slot =
                                Some(DurableEffectOutboxOverlayOutcomeV1::ConflictFrozen {
                                    frozen_record,
                                    error,
                                });
                            Ok(SparseOverlayMutationPlanV1::NoOp)
                        } else {
                            cbor_scratch = frozen_record.encode_canonical_cbor().map_err(|_| {
                                ValueTreeError::Invalid("durable effect outbox ack freeze CBOR")
                            })?;
                            outcome_slot =
                                Some(DurableEffectOutboxOverlayOutcomeV1::ConflictFrozen {
                                    frozen_record,
                                    error,
                                });
                            Ok(SparseOverlayMutationPlanV1::Write(Some(
                                MemberPayloadRefV1::Bytes(&cbor_scratch),
                            )))
                        }
                    }
                },
            }
        },
    )?;

    outcome_slot.ok_or_else(|| {
        ValueTreeError::Invalid("durable effect outbox overlay outcome missing").into()
    })
}
