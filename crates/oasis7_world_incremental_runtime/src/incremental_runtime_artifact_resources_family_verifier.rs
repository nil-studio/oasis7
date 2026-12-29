use super::*;
use crate::{
    incremental_field_member::{
        MemberPayloadCodecV1, MemberRecordLimitsV1, read_member_record_key_v1,
        read_member_record_v1,
    },
    incremental_field_presence::{PresenceRecordLimitsV1, read_field_presence_v1},
    incremental_inventory_value_read::InventoryValueReader,
    incremental_record_value_read::{RecordReadProfileV1, RecordValueV1, read_record_value_v1},
};
use oasis7_formal_protocol::incremental_record_root::{RECORD_ROOT_BYTES, RecordRootRefV1};
use std::{io, io::Write};

pub(super) struct FamilyVerifier<'s, 'v, 'a, M, R, E, C> {
    pub(super) state: &'s M,
    pub(super) values: &'v mut ValueReadContext<'a, R>,
    pub(super) key_work: &'v mut SemanticKeyBudget,
    pub(super) semantic_bytes: u64,
    pub(super) record_bytes: u64,
    pub(super) max_payload_bytes: u64,
    pub(super) take_state_error: &'v mut E,
    pub(super) cancelled: &'v RefCell<C>,
    pub(super) work: &'v mut super::super::genesis::RuntimeArtifactResourcesWorkV1,
}

impl<M, R, E, C> FamilyVerifier<'_, '_, '_, M, R, E, C>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
{
    pub(super) fn cancelled(&self) -> bool {
        (self.cancelled.borrow_mut())()
    }

    pub(super) fn spend_cell(&mut self) -> Result<(), ValueTreeError> {
        let cancel = self.cancelled;
        self.work.spend(&mut || (cancel.borrow_mut())())
    }

    pub(super) fn key<K: crate::incremental_semantic_key::SemanticKeyV1 + ?Sized>(
        &mut self,
        field: crate::incremental_projection::FieldDescriptor,
        kind: WorldFieldRecordKindV1,
        semantic_key: &K,
    ) -> Result<(WorldFieldKeyV1, u64), ValueTreeError> {
        let cancel = self.cancelled;
        let mut cancelled = || (cancel.borrow_mut())();
        let mut reader = InventoryValueReader {
            values: self.values,
            key_work: self.key_work,
            semantic_bytes: self.semantic_bytes,
            record_bytes: self.record_bytes,
            cancelled: &mut cancelled,
        };
        reader.key(field, kind, semantic_key)
    }

    pub(super) fn read_presence(
        &mut self,
        value: &[u8; 32],
        key: &WorldFieldKeyV1,
        semantic_bytes: u64,
    ) -> Result<(), ValueTreeError> {
        let cancel = self.cancelled;
        let mut cancelled = || (cancel.borrow_mut())();
        let mut reader = InventoryValueReader {
            values: self.values,
            key_work: self.key_work,
            semantic_bytes: self.semantic_bytes,
            record_bytes: self.record_bytes,
            cancelled: &mut cancelled,
        };
        reader.presence(value, key, semantic_bytes)
    }

    pub(super) fn read_outer_root(
        &mut self,
        field: Field,
        value_root: &[u8; 32],
        key: &WorldFieldKeyV1,
    ) -> Result<Option<StateRootV1>, ValueTreeError> {
        let mut payload = PayloadCapture::default();
        let mut decoder = key::KeyDecoder::new();
        let cancel = self.cancelled;
        let mut cancelled = || (cancel.borrow_mut())();
        let info = read_member_record_v1(
            value_root,
            key,
            self.values,
            MemberRecordLimitsV1 {
                semantic_bytes: self.semantic_bytes,
                payload_bytes: self.max_payload_bytes,
                record_bytes: self.record_bytes,
            },
            &mut decoder,
            &mut payload,
            &mut cancelled,
        )?;
        let parsed = decoder.finish().map_err(ValueTreeError::Invalid)?;
        if parsed.value != key::KeyValue::Unit {
            return Err(invalid());
        }
        let semantic = WorldFieldKeyV1::from_bytes(key.as_bytes())
            .map_err(ValueTreeError::Invalid)?
            .semantic_key
            .ok_or_else(invalid)?;
        let expected = self.key(field.descriptor(), WorldFieldRecordKindV1::Entry, &())?;
        if expected.0 != *key || expected.1 != info.semantic_bytes {
            return Err(invalid());
        }
        if field == Field::LatestChainResourceDelta && info.codec == MemberPayloadCodecV1::Unit {
            if info.payload_bytes != 0 || payload.len != 0 {
                return Err(invalid());
            }
            if self.cancelled() {
                return Err(ValueTreeError::Cancelled);
            }
            return Ok(None);
        }
        if info.codec != MemberPayloadCodecV1::RecordRoot
            || info.payload_bytes != RECORD_ROOT_BYTES as u64
            || payload.len != RECORD_ROOT_BYTES
            || payload.overflow
        {
            return Err(invalid());
        }
        let reference =
            RecordRootRefV1::from_canonical_bytes(&payload.bytes).map_err(|_| invalid())?;
        let child = reference
            .validate_binding(&field.schema(), &semantic, StateNamespaceV1::Artifacts)
            .map_err(|_| invalid())?
            .clone();
        Ok(Some(child))
    }

    pub(super) fn verify_record(
        &mut self,
        record: Record,
        root: &StateRootV1,
        scans: &mut [StateScanBudget],
    ) -> Result<(), ValueTreeError> {
        if root.namespace != StateNamespaceV1::Artifacts || scans.is_empty() {
            return Err(invalid());
        }
        let (scan, child_scans) = scans.split_first_mut().ok_or_else(invalid)?;
        let source = self.state;
        let memory = self.values.memory;
        let class = self.values.class;
        let cancel_ref = self.cancelled;
        let mut progress = RecordProgress::new();
        let result = StateScanContext {
            source,
            memory,
            class,
            io: scan,
        }
        .visit_entries(
            root,
            |entry| {
                self.spend_cell()?;
                let binding = WorldFieldKeyV1::from_bytes(&entry.key).map_err(|_| invalid())?;
                if binding.owner != FieldOwner::Runtime
                    || binding.namespace != StateNamespaceV1::Artifacts
                    || binding.shape != FieldShape::NestedMap
                    || binding.name != record.name()
                    || entry.namespace != StateNamespaceV1::Artifacts
                {
                    return Err(invalid());
                }
                let field_key =
                    WorldFieldKeyV1::new(record.descriptor(), binding.kind, binding.semantic_key)
                        .map_err(ValueTreeError::Invalid)?;
                if field_key.as_bytes() != entry.key {
                    return Err(invalid());
                }
                match binding.kind {
                    WorldFieldRecordKindV1::Metadata => {
                        if progress.metadata {
                            return Err(invalid());
                        }
                        self.read_presence(&entry.value, &field_key, 0)?;
                        progress.metadata = true;
                    }
                    WorldFieldRecordKindV1::Group => {
                        if binding.semantic_key.is_none() {
                            return Err(invalid());
                        }
                        let mut decoder = key::KeyDecoder::new();
                        let cancel = self.cancelled;
                        let mut cancelled = || (cancel.borrow_mut())();
                        read_field_presence_v1(
                            &entry.value,
                            &field_key,
                            self.values,
                            PresenceRecordLimitsV1 {
                                semantic_bytes: self.semantic_bytes,
                                record_bytes: self.record_bytes,
                            },
                            &mut decoder,
                            &mut cancelled,
                        )?;
                        let parsed = decoder.finish().map_err(ValueTreeError::Invalid)?;
                        let Some(schema::Cell::Group(id)) =
                            schema::classify(record, WorldFieldRecordKindV1::Group as u8, parsed)
                        else {
                            return Err(invalid());
                        };
                        progress.group(id)?;
                    }
                    WorldFieldRecordKindV1::Entry => {
                        let (cell, parsed, decoded, child) = self.read_cell(
                            record,
                            &entry.value,
                            &field_key,
                            binding.semantic_key.ok_or_else(invalid)?,
                        )?;
                        match cell {
                            schema::Cell::Fixed {
                                slot,
                                count_group,
                                option,
                                ..
                            } => {
                                progress.fixed(slot, decoded, count_group, option)?;
                            }
                            schema::Cell::Dynamic { group, ordinal, .. } => {
                                let index = if ordinal {
                                    let key::KeyValue::Unsigned(value) = parsed.value else {
                                        return Err(invalid());
                                    };
                                    Some(value)
                                } else {
                                    None
                                };
                                progress.dynamic(group, index)?;
                            }
                            schema::Cell::Group(_) => return Err(invalid()),
                        }
                        if let Some((child_kind, child_root)) = child {
                            self.verify_record(child_kind, &child_root, child_scans)?;
                        }
                    }
                    _ => return Err(invalid()),
                }
                Ok(())
            },
            || (cancel_ref.borrow_mut())(),
        );
        let state_error = (self.take_state_error)();
        if let Some(error) = state_error {
            return Err(error);
        }
        map_scan_result(result)?;
        progress.finish(record)
    }

    fn read_cell(
        &mut self,
        record: Record,
        value_root: &[u8; 32],
        field_key: &WorldFieldKeyV1,
        owner_key: [u8; 32],
    ) -> Result<ReadCellResult, ValueTreeError> {
        let mut decoder = key::KeyDecoder::new();
        let cancel = self.cancelled;
        let mut cancelled = || (cancel.borrow_mut())();
        let info = read_member_record_key_v1(
            value_root,
            field_key,
            self.values,
            MemberRecordLimitsV1 {
                semantic_bytes: self.semantic_bytes,
                payload_bytes: self.max_payload_bytes,
                record_bytes: self.record_bytes,
            },
            &mut decoder,
            &mut cancelled,
        )?;
        let parsed = decoder.finish().map_err(ValueTreeError::Invalid)?;
        let cell = schema::classify(record, WorldFieldRecordKindV1::Entry as u8, parsed)
            .ok_or_else(invalid)?;
        let payload = match cell {
            schema::Cell::Fixed { payload, .. } | schema::Cell::Dynamic { payload, .. } => payload,
            schema::Cell::Group(_) => return Err(invalid()),
        };
        match payload {
            schema::Payload::Root(child) => {
                let mut capture = PayloadCapture::default();
                let cancel = self.cancelled;
                let mut cancelled = || (cancel.borrow_mut())();
                let payload_info = read_member_record_v1(
                    value_root,
                    field_key,
                    self.values,
                    MemberRecordLimitsV1 {
                        semantic_bytes: self.semantic_bytes,
                        payload_bytes: self.max_payload_bytes,
                        record_bytes: self.record_bytes,
                    },
                    &mut io::sink(),
                    &mut capture,
                    &mut cancelled,
                )?;
                if payload_info != info {
                    return Err(invalid());
                }
                if info.codec != MemberPayloadCodecV1::RecordRoot
                    || info.payload_bytes != RECORD_ROOT_BYTES as u64
                    || capture.len != RECORD_ROOT_BYTES
                    || capture.overflow
                {
                    return Err(invalid());
                }
                let child_record = match child {
                    schema::Child::Exact(child) => child,
                    schema::Child::DeltaEntry => {
                        let records = [
                            Record::DeltaRuntimeResource,
                            Record::DeltaMaterialLedger,
                            Record::DeltaChunkResource,
                        ];
                        let reference = RecordRootRefV1::from_canonical_bytes(&capture.bytes)
                            .map_err(|_| invalid())?;
                        records
                            .into_iter()
                            .find(|candidate| reference.schema == candidate.schema())
                            .ok_or_else(invalid)?
                    }
                };
                let reference =
                    RecordRootRefV1::from_canonical_bytes(&capture.bytes).map_err(|_| invalid())?;
                let child_root = reference
                    .validate_binding(
                        &child_record.schema(),
                        &owner_key,
                        StateNamespaceV1::Artifacts,
                    )
                    .map_err(|_| invalid())?
                    .clone();
                Ok((
                    cell,
                    parsed,
                    Decoded::Other,
                    Some((child_record, child_root)),
                ))
            }
            scalar => {
                let codec = scalar.codec().ok_or_else(invalid)?;
                if info.codec != codec {
                    return Err(invalid());
                }
                let (integer_max, labels) = match scalar {
                    schema::Payload::U64 { maximum } => (maximum.unwrap_or(u64::MAX), None),
                    schema::Payload::Text { labels } => (u64::MAX, labels),
                    _ => (u64::MAX, None),
                };
                let mut small_text = SmallText::default();
                if labels.is_some() && info.payload_bytes > small_text.bytes.len() as u64 {
                    return Err(invalid());
                }
                let cancel = self.cancelled;
                let mut cancelled = || (cancel.borrow_mut())();
                let mut reader = InventoryValueReader {
                    values: self.values,
                    key_work: self.key_work,
                    semantic_bytes: self.semantic_bytes,
                    record_bytes: self.record_bytes,
                    cancelled: &mut cancelled,
                };
                let mut output = ProfileOutput {
                    small: labels.map(|_| &mut small_text),
                };
                let decoded = read_record_value_v1(
                    value_root,
                    &(field_key.clone(), info.semantic_bytes),
                    &mut reader,
                    self.max_payload_bytes,
                    &mut output,
                    RecordReadProfileV1 {
                        codec,
                        nullable: false,
                        integer_max,
                        labels: RECORD_LABELS,
                    },
                )?;
                if let Some(allowed) = labels {
                    let text = std::str::from_utf8(&small_text.bytes[..small_text.len])
                        .map_err(|_| invalid())?;
                    if small_text.overflow || !allowed.contains(&text) {
                        return Err(invalid());
                    }
                }
                Ok((cell, parsed, decoded_value(decoded)?, None))
            }
        }
    }
}

struct PayloadCapture {
    bytes: [u8; RECORD_ROOT_BYTES],
    len: usize,
    overflow: bool,
}
impl Default for PayloadCapture {
    fn default() -> Self {
        Self {
            bytes: [0; RECORD_ROOT_BYTES],
            len: 0,
            overflow: false,
        }
    }
}
impl Write for PayloadCapture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let remaining = self.bytes.len().saturating_sub(self.len);
        let take = remaining.min(bytes.len());
        self.bytes[self.len..self.len + take].copy_from_slice(&bytes[..take]);
        self.len += take;
        self.overflow |= take != bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Default)]
struct SmallText {
    bytes: [u8; 32],
    len: usize,
    overflow: bool,
}
impl Write for SmallText {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let take = self.bytes.len().saturating_sub(self.len).min(bytes.len());
        self.bytes[self.len..self.len + take].copy_from_slice(&bytes[..take]);
        self.len += take;
        self.overflow |= take != bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct ProfileOutput<'a> {
    small: Option<&'a mut SmallText>,
}
impl Write for ProfileOutput<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Some(small) = self.small.as_deref_mut() {
            small.write(bytes)
        } else {
            Ok(bytes.len())
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        if let Some(small) = self.small.as_deref_mut() {
            small.flush()
        } else {
            Ok(())
        }
    }
}

fn decoded_value(value: RecordValueV1) -> Result<Decoded, ValueTreeError> {
    Ok(match value {
        RecordValueV1::Unsigned(value) => Decoded::Unsigned(value),
        RecordValueV1::Bool(value) => Decoded::Bool(value),
        RecordValueV1::Unit
        | RecordValueV1::Unsigned128(_)
        | RecordValueV1::Signed(_)
        | RecordValueV1::Text { .. }
        | RecordValueV1::Ledger(_) => Decoded::Other,
    })
}
