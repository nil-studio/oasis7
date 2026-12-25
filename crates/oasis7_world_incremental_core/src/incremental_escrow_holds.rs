//! Declarative `SparseTableSchemaV1` ledger binding for Tier-2 institution
//! [`EscrowSlotRecordV1`] records (`DES-WR-SC32-V1` §4.2, §6, §7.1).
//!
//! Uses `FieldOwner::Runtime`, `FieldShape::ByteMap`, and `StateNamespaceV1::Business`
//! with canonical CBOR record payloads keyed by composite [`EscrowHoldKeyV1`]
//! (`(instance_id, escrow_slot_id)`).

use std::collections::BTreeMap;
use std::io::{self, Write};

use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFence, ExecutionWriteV1, PreparedGuard},
    incremental_state::{MerkleNodeReader, StateNamespaceV1},
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueReadContext, ValueTreeError},
};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_world_state::{EscrowHoldKeyV1, EscrowSlotRecordV1};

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

/// Upper bound on encoded canonical CBOR bytes of a single [`EscrowSlotRecordV1`].
pub const MAX_ESCROW_SLOT_RECORD_CBOR_BYTES: u64 = 16_384;

/// Declarative `SparseTableSchemaV1` token for the runtime `escrow_holds` ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EscrowHoldsTableV1;

impl EscrowHoldsTableV1 {
    pub const FIELD_NAME: &'static str = "escrow_holds";

    pub const fn runtime_descriptor() -> FieldDescriptor {
        FieldDescriptor {
            owner: FieldOwner::Runtime,
            name: Self::FIELD_NAME,
            destination: FieldDestination::State(StateNamespaceV1::Business),
            shape: FieldShape::ByteMap,
        }
    }
}

impl SparseTableSchemaV1 for EscrowHoldsTableV1 {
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
        StateNamespaceV1::Business
    }

    fn labels(self) -> SparseTableLabelsV1 {
        SparseTableLabelsV1 {
            registration: "escrow holds registration",
            records_limit: "escrow holds records",
            count_overflow: "escrow holds count",
            missing_metadata: "escrow holds missing metadata",
            overlay_pool: "escrow holds overlay pool/class",
            writer_key: "escrow holds writer key",
        }
    }

    fn descriptor(self) -> Result<FieldDescriptor, ValueTreeError> {
        Ok(Self::runtime_descriptor())
    }
}

fn validate_sparse_key(key: &EscrowHoldKeyV1) -> Result<(), ValueTreeError> {
    key.validate()
        .map_err(|_| ValueTreeError::Invalid("escrow holds key"))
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
            .ok_or_else(|| io::Error::other("escrow holds byte overflow"))?;
        if next_len > self.max_bytes {
            return Err(io::Error::other("escrow holds record bound exceeded"));
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn decode_escrow_slot_bytes<R: ValueNodeReader>(
    expected_key: &EscrowHoldKeyV1,
    (root, encoded_key, semantic_bytes): (&[u8; 32], &WorldFieldKeyV1, u64),
    values: &mut ValueReadContext<'_, R>,
    limits: MemberRecordLimitsV1,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<EscrowSlotRecordV1, ValueTreeError> {
    let capped_max = limits.payload_bytes.min(MAX_ESCROW_SLOT_RECORD_CBOR_BYTES);
    let max_usize = usize::try_from(capped_max)
        .map_err(|_| ValueTreeError::Invalid("escrow holds payload bound"))?;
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
        return Err(ValueTreeError::Invalid("escrow holds payload length"));
    }
    let record = EscrowSlotRecordV1::decode_canonical_cbor(&writer.bytes)
        .map_err(|_| ValueTreeError::Invalid("escrow holds canonical CBOR"))?;
    if &record.key() != expected_key {
        return Err(ValueTreeError::Invalid("escrow holds record key mismatch"));
    }
    Ok(record)
}

/// Emit authenticated field metadata and canonical CBOR records for `escrow_holds` during IWS
/// genesis preparation.
pub fn prepare_escrow_holds_genesis_v1<
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    source: &BTreeMap<EscrowHoldKeyV1, EscrowSlotRecordV1>,
    context: &mut MemberRecordWriteContext<'_, W, C>,
    records: &mut u64,
    sink: &mut S,
) -> Result<u64, MemberRecordError> {
    let schema = EscrowHoldsTableV1;
    let descriptor = emit_genesis_metadata_v1(schema, context, records, sink)?;
    let mut count = 0u64;
    for (key, record) in source {
        key.validate()
            .map_err(|_| MemberRecordError::Invalid("escrow holds genesis key"))?;
        if &record.key() != key {
            return Err(MemberRecordError::Invalid(
                "escrow holds genesis key/record mismatch",
            ));
        }
        let cbor = record
            .encode_canonical_cbor()
            .map_err(|_| MemberRecordError::Invalid("escrow holds genesis CBOR"))?;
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

/// Authenticate and decode a single [`EscrowSlotRecordV1`] from a fixed `Business` root.
pub fn read_escrow_hold_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    key: &EscrowHoldKeyV1,
    context: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    max_record_cbor_bytes: u64,
) -> Result<Option<EscrowSlotRecordV1>, ValueTreeError> {
    read_authenticated_entry_v1(
        EscrowHoldsTableV1,
        SparseKeyV1::checked(key, validate_sparse_key(key)),
        context,
        |root, encoded_key, semantic_bytes, context| {
            decode_escrow_slot_bytes(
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

/// Authenticate and decode a single [`EscrowSlotRecordV1`] from a transactional overlay.
pub fn read_escrow_hold_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    key: &EscrowHoldKeyV1,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    max_record_cbor_bytes: u64,
) -> Result<Option<EscrowSlotRecordV1>, WorldFieldOverlayErrorV1> {
    read_overlay_entry_v1(
        EscrowHoldsTableV1,
        SparseKeyV1::checked(key, validate_sparse_key(key)),
        context,
        |root, encoded_key, semantic_bytes, records| {
            decode_escrow_slot_bytes(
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

/// Outcome of [`upsert_escrow_hold_overlay_v1`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EscrowHoldOverlayOutcomeV1 {
    Inserted(Box<EscrowSlotRecordV1>),
    IdempotentNoOp(Box<EscrowSlotRecordV1>),
    Updated(Box<EscrowSlotRecordV1>),
}

/// Upsert an [`EscrowSlotRecordV1`] on a transactional `ExecutionTransaction` overlay via
/// [`SparseTableSchemaV1`].
pub fn upsert_escrow_hold_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: ValueNodeWriter,
    CW: FnMut() -> bool,
>(
    key: &EscrowHoldKeyV1,
    candidate: Box<EscrowSlotRecordV1>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
    max_record_cbor_bytes: u64,
) -> Result<EscrowHoldOverlayOutcomeV1, WorldFieldOverlayErrorV1> {
    let mut cbor_scratch = Vec::new();
    let mut outcome_slot: Option<EscrowHoldOverlayOutcomeV1> = None;

    mutate_overlay_entry_v1(
        EscrowHoldsTableV1,
        SparseKeyV1::checked(key, validate_sparse_key(key)),
        context,
        write,
        guard,
        live,
        |existing_root, encoded_key, semantic_bytes, records| {
            if &candidate.key() != key {
                return Err(ValueTreeError::Invalid("escrow holds candidate key mismatch").into());
            }
            let existing = existing_root
                .map(|root| {
                    decode_escrow_slot_bytes(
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
            match existing {
                None => {
                    cbor_scratch = candidate
                        .encode_canonical_cbor()
                        .map_err(|_| ValueTreeError::Invalid("escrow holds candidate invalid"))?;
                    outcome_slot = Some(EscrowHoldOverlayOutcomeV1::Inserted(candidate));
                    Ok(SparseOverlayMutationPlanV1::Write(Some(
                        MemberPayloadRefV1::Bytes(&cbor_scratch),
                    )))
                }
                Some(current) if current == *candidate => {
                    outcome_slot = Some(EscrowHoldOverlayOutcomeV1::IdempotentNoOp(Box::new(
                        current,
                    )));
                    Ok(SparseOverlayMutationPlanV1::NoOp)
                }
                Some(_) => {
                    cbor_scratch = candidate
                        .encode_canonical_cbor()
                        .map_err(|_| ValueTreeError::Invalid("escrow holds update invalid"))?;
                    outcome_slot = Some(EscrowHoldOverlayOutcomeV1::Updated(candidate));
                    Ok(SparseOverlayMutationPlanV1::Write(Some(
                        MemberPayloadRefV1::Bytes(&cbor_scratch),
                    )))
                }
            }
        },
    )?;

    outcome_slot
        .ok_or_else(|| ValueTreeError::Invalid("escrow holds overlay outcome missing").into())
}
