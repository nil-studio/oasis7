//! Owner-neutral, bounded decoding of the closed field-member value profiles.
//! Callers choose an exact typed codec; no schema, qualification or authority is inferred here.
use crate::{
    incremental_field_member::*,
    incremental_inventory_value_read::InventoryValueReader,
    incremental_ledger_value::{LEDGER_VALUE_HEADER_BYTES, LedgerValueInfoV1, header_v1},
    incremental_utf8_output::Utf8Output,
    incremental_world_field_key::WorldFieldKeyV1,
};
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueTreeError};
use std::io::{self, Write};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordReadLabelsV1 {
    pub utf8: &'static str,
    pub ledger_utf8: &'static str,
    pub ledger_frame: &'static str,
    pub boolean: &'static str,
    pub fixed: &'static str,
    pub profile: &'static str,
    pub integer: &'static str,
}

impl RecordReadLabelsV1 {
    pub const fn new(
        utf8: &'static str,
        ledger_utf8: &'static str,
        ledger_frame: &'static str,
        boolean: &'static str,
        fixed: &'static str,
        profile: &'static str,
        integer: &'static str,
    ) -> Self {
        Self {
            utf8,
            ledger_utf8,
            ledger_frame,
            boolean,
            fixed,
            profile,
            integer,
        }
    }
}

#[macro_export]
macro_rules! record_read_labels_v1 {
    ($domain:literal) => {
        $crate::incremental_record_value_read::RecordReadLabelsV1::new(
            concat!($domain, " text UTF-8"),
            concat!($domain, " ledger UTF-8"),
            concat!($domain, " ledger frame"),
            concat!($domain, " bool"),
            concat!($domain, " fixed codec"),
            concat!($domain, " expected profile"),
            concat!($domain, " integer range"),
        )
    };
    (
        $domain:literal,
        utf8: $utf8:literal,
        ledger_utf8: $ledger_utf8:literal,
        ledger_frame: $ledger_frame:literal,
        boolean: $boolean:literal,
        fixed: $fixed:literal,
        profile: $profile:literal,
        integer: $integer:literal $(,)?
    ) => {
        $crate::incremental_record_value_read::RecordReadLabelsV1::new(
            concat!($domain, " ", $utf8),
            concat!($domain, " ", $ledger_utf8),
            concat!($domain, " ", $ledger_frame),
            concat!($domain, " ", $boolean),
            concat!($domain, " ", $fixed),
            concat!($domain, " ", $profile),
            concat!($domain, " ", $integer),
        )
    };
}
#[derive(Clone, Copy)]
pub struct RecordReadProfileV1 {
    pub codec: MemberPayloadCodecV1,
    pub nullable: bool,
    pub integer_max: u64,
    pub labels: RecordReadLabelsV1,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordValueV1 {
    Unit,
    Unsigned(u64),
    Unsigned128(u128),
    Signed(i64),
    Bool(bool),
    Text { utf8_bytes: u64 },
    Ledger(LedgerValueInfoV1),
}
struct LedgerOutput<'a, W> {
    header: [u8; LEDGER_VALUE_HEADER_BYTES],
    used: usize,
    text: Utf8Output<'a, W>,
}
impl<W: Write> Write for LedgerOutput<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let take = bytes.len().min(self.header.len() - self.used);
        self.header[self.used..self.used + take].copy_from_slice(&bytes[..take]);
        self.used += take;
        // Report consumed header bytes before delegating to a fallible sink.
        // Interrupted then retries only the ID slice, never an eaten header.
        if take != 0 {
            return Ok(take);
        }
        self.text.write(&bytes[take..]).map(|n| n + take)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.text.flush()
    }
}
pub fn read_record_value_v1<R: ValueNodeReader, C: FnMut() -> bool>(
    root: &[u8; 32],
    key: &(WorldFieldKeyV1, u64),
    records: &mut InventoryValueReader<'_, '_, R, C>,
    max_payload_bytes: u64,
    output: &mut impl Write,
    profile: RecordReadProfileV1,
) -> Result<RecordValueV1, ValueTreeError> {
    let (codec, nullable) = (profile.codec, profile.nullable);
    let limits = MemberRecordLimitsV1 {
        semantic_bytes: records.semantic_bytes,
        payload_bytes: max_payload_bytes,
        record_bytes: records.record_bytes,
    };
    let mut fixed = [0u8; 16];
    let (info, decoded) = match codec {
        MemberPayloadCodecV1::Text => {
            let mut checked = Utf8Output::new(output, profile.labels.utf8);
            let result = read_member_record_v1(
                root,
                &key.0,
                records.values,
                limits,
                &mut io::sink(),
                &mut checked,
                &mut *records.cancelled,
            );
            if checked.is_invalid() {
                return Err(ValueTreeError::Invalid(profile.labels.utf8));
            }
            let info = result?;
            if !checked.is_complete() {
                return Err(ValueTreeError::Invalid(profile.labels.utf8));
            }
            (
                info,
                RecordValueV1::Text {
                    utf8_bytes: info.payload_bytes,
                },
            )
        }
        MemberPayloadCodecV1::Ledger => {
            let mut checked = LedgerOutput {
                header: [0; LEDGER_VALUE_HEADER_BYTES],
                used: 0,
                text: Utf8Output::new(output, profile.labels.ledger_utf8),
            };
            let result = read_member_record_v1(
                root,
                &key.0,
                records.values,
                limits,
                &mut io::sink(),
                &mut checked,
                &mut *records.cancelled,
            );
            if checked.text.is_invalid() {
                return Err(ValueTreeError::Invalid(profile.labels.ledger_utf8));
            }
            let info = result?;
            let decoded = if info.codec == MemberPayloadCodecV1::Unit {
                RecordValueV1::Unit
            } else {
                if !checked.text.is_complete() || checked.used != LEDGER_VALUE_HEADER_BYTES {
                    return Err(ValueTreeError::Invalid(profile.labels.ledger_frame));
                }
                RecordValueV1::Ledger(
                    header_v1(&checked.header, info.payload_bytes)
                        .map_err(ValueTreeError::Invalid)?,
                )
            };
            (info, decoded)
        }
        _ => {
            let mut cursor = io::Cursor::new(fixed.as_mut_slice());
            let info = read_member_record_v1(
                root,
                &key.0,
                records.values,
                MemberRecordLimitsV1 {
                    payload_bytes: max_payload_bytes.min(16),
                    ..limits
                },
                &mut io::sink(),
                &mut cursor,
                &mut *records.cancelled,
            )?;
            let decoded = match info.codec {
                MemberPayloadCodecV1::Unit => RecordValueV1::Unit,
                MemberPayloadCodecV1::U64 => {
                    RecordValueV1::Unsigned(u64::from_be_bytes(fixed[..8].try_into().unwrap()))
                }
                MemberPayloadCodecV1::U128 => {
                    RecordValueV1::Unsigned128(u128::from_be_bytes(fixed))
                }
                MemberPayloadCodecV1::I64 => {
                    RecordValueV1::Signed(i64::from_be_bytes(fixed[..8].try_into().unwrap()))
                }
                MemberPayloadCodecV1::Bool => match fixed[0] {
                    0 => RecordValueV1::Bool(false),
                    1 => RecordValueV1::Bool(true),
                    _ => return Err(ValueTreeError::Invalid(profile.labels.boolean)),
                },
                _ => return Err(ValueTreeError::Invalid(profile.labels.fixed)),
            };
            (info, decoded)
        }
    };
    if info.semantic_bytes != key.1
        || !(info.codec == codec || nullable && info.codec == MemberPayloadCodecV1::Unit)
    {
        return Err(ValueTreeError::Invalid(profile.labels.profile));
    }
    if (records.cancelled)() {
        return Err(ValueTreeError::Cancelled);
    }
    if info.codec == MemberPayloadCodecV1::Unit {
        return Ok(RecordValueV1::Unit);
    }
    if matches!(decoded, RecordValueV1::Unsigned(v) if v > profile.integer_max) {
        return Err(ValueTreeError::Invalid(profile.labels.integer));
    }
    Ok(decoded)
}

pub struct RecordRootEdgeSpecV1 {
    pub descriptor: FieldDescriptor,
    pub namespace: oasis7_formal_protocol::incremental_state::StateNamespaceV1,
    pub schema: [u8; 32],
    pub key_kind: Option<crate::incremental_record_key_read::OriginalKeyKind>,
    pub global_key_error: &'static str,
    pub framing_error: &'static str,
    pub outer_key_error: &'static str,
    pub binding_error: &'static str,
}

impl RecordRootEdgeSpecV1 {
    #[expect(
        clippy::too_many_arguments,
        reason = "Const edge specification binds all four distinct validation error labels explicitly."
    )]
    pub const fn new(
        descriptor: FieldDescriptor,
        namespace: oasis7_formal_protocol::incremental_state::StateNamespaceV1,
        schema: [u8; 32],
        key_kind: Option<crate::incremental_record_key_read::OriginalKeyKind>,
        global_key_error: &'static str,
        framing_error: &'static str,
        outer_key_error: &'static str,
        binding_error: &'static str,
    ) -> Self {
        Self {
            descriptor,
            namespace,
            schema,
            key_kind,
            global_key_error,
            framing_error,
            outer_key_error,
            binding_error,
        }
    }
}

pub struct RecordRootInspectLabelsV1 {
    pub outer_namespace: &'static str,
    pub metadata_missing: &'static str,
    pub format_missing: &'static str,
    pub format_key: &'static str,
    pub read: RecordReadLabelsV1,
}

pub fn read_record_root_edge_v1<R: ValueNodeReader, C: FnMut() -> bool>(
    spec: &RecordRootEdgeSpecV1,
    key: &(WorldFieldKeyV1, u64),
    root: &[u8; 32],
    records: &mut InventoryValueReader<'_, '_, R, C>,
) -> Result<oasis7_formal_protocol::incremental_state::StateRootV1, ValueTreeError> {
    use crate::incremental_record_key_read::OriginalSemanticKeyProbe;
    use oasis7_formal_protocol::incremental_record_root::{RECORD_ROOT_BYTES, RecordRootRefV1};

    let _scratch = records.values.memory.reserve(8192, records.values.class)?;
    let mut bytes = [0; RECORD_ROOT_BYTES];
    let mut sink = io::sink();
    let profile = MemberReadProfileV1 {
        codec: MemberPayloadCodecV1::RecordRoot,
        semantic_bytes: key.1,
        limits: MemberRecordLimitsV1 {
            semantic_bytes: records.semantic_bytes,
            payload_bytes: RECORD_ROOT_BYTES as u64,
            record_bytes: records.record_bytes,
        },
    };
    if let Some(key_kind) = spec.key_kind {
        let mut probe = OriginalSemanticKeyProbe::new(key_kind, &mut sink);
        let result = read_member_record_profile_v1(
            root,
            &key.0,
            records.values,
            profile,
            &mut probe,
            &mut io::Cursor::new(bytes.as_mut_slice()),
            &mut *records.cancelled,
        );
        if let Some(reason) = probe.error() {
            return Err(ValueTreeError::Invalid(reason));
        }
        result?;
        probe.finish()?;
    } else {
        let expected = records.key(spec.descriptor, WorldFieldRecordKindV1::Entry, &())?;
        if key != &expected {
            return Err(ValueTreeError::Invalid(spec.global_key_error));
        }
        read_member_record_profile_v1(
            root,
            &key.0,
            records.values,
            profile,
            &mut sink,
            &mut io::Cursor::new(bytes.as_mut_slice()),
            &mut *records.cancelled,
        )?;
    }
    if (records.cancelled)() {
        return Err(ValueTreeError::Cancelled);
    }
    let reference = RecordRootRefV1::from_canonical_bytes(&bytes)
        .map_err(|_| ValueTreeError::Invalid(spec.framing_error))?;
    let binding = WorldFieldKeyV1::from_bytes(key.0.as_bytes()).map_err(ValueTreeError::Invalid)?;
    Ok(reference
        .validate_binding(
            &spec.schema,
            &binding
                .semantic_key
                .ok_or(ValueTreeError::Invalid(spec.outer_key_error))?,
            spec.namespace,
        )
        .map_err(|_| ValueTreeError::Invalid(spec.binding_error))?
        .clone())
}

pub fn inspect_record_root_v1<
    'v,
    M: oasis7_formal_protocol::incremental_state::MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    F: for<'a> FnOnce(
        &mut InventoryValueReader<'a, 'v, R, C>,
    ) -> Result<(WorldFieldKeyV1, u64), ValueTreeError>,
>(
    edge: &RecordRootEdgeSpecV1,
    labels: &RecordRootInspectLabelsV1,
    ctx: &mut crate::incremental_field_read::WorldFieldReadContextV1<'v, M, R, E, C>,
    resolve_outer_key: F,
) -> Result<
    Option<
        oasis7_proto::memory_budget::ReservedValue<
            oasis7_formal_protocol::incremental_state::StateRootV1,
        >,
    >,
    ValueTreeError,
> {
    ctx.check()?;
    if ctx.root.namespace != edge.namespace {
        return Err(ValueTreeError::Invalid(labels.outer_namespace));
    }
    let retained = ctx.values.memory.reserve(512, ctx.values.class)?;
    let _workspace = ctx.values.memory.reserve(8192, ctx.values.class)?;
    let meta = (
        WorldFieldKeyV1::new(edge.descriptor, WorldFieldRecordKindV1::Metadata, None)
            .map_err(ValueTreeError::Invalid)?,
        0,
    );
    let (marker, outer_key) = {
        let mut records = InventoryValueReader {
            values: &mut ctx.values,
            key_work: ctx.key_work,
            semantic_bytes: ctx.semantic_bytes,
            record_bytes: ctx.record_bytes,
            cancelled: &mut ctx.cancelled,
        };
        (
            records.key(
                edge.descriptor,
                WorldFieldRecordKindV1::Entry,
                &(labels.format_key, ()),
            )?,
            resolve_outer_key(&mut records)?,
        )
    };
    let meta_root = ctx
        .lookup(&meta.0)?
        .ok_or(ValueTreeError::Invalid(labels.metadata_missing))?;
    let marker_root = ctx
        .lookup(&marker.0)?
        .ok_or(ValueTreeError::Invalid(labels.format_missing))?;
    let root = ctx.lookup(&outer_key.0)?;
    let mut records = InventoryValueReader {
        values: &mut ctx.values,
        key_work: ctx.key_work,
        semantic_bytes: ctx.semantic_bytes,
        record_bytes: ctx.record_bytes,
        cancelled: &mut ctx.cancelled,
    };
    records.presence(&meta_root, &meta.0, 0)?;
    read_record_value_v1(
        &marker_root,
        &marker,
        &mut records,
        0,
        &mut io::sink(),
        RecordReadProfileV1 {
            codec: MemberPayloadCodecV1::Unit,
            nullable: false,
            integer_max: 0,
            labels: labels.read,
        },
    )?;
    let child = root
        .map(|r| read_record_root_edge_v1(edge, &outer_key, &r, &mut records))
        .transpose()?;
    ctx.check()?;
    Ok(child.map(|root| retained.retain(root)))
}

pub fn qualified_owner_digest_v1(
    outer_key: &(WorldFieldKeyV1, u64),
    owner_error: &'static str,
) -> Result<[u8; 32], ValueTreeError> {
    WorldFieldKeyV1::from_bytes(outer_key.0.as_bytes())
        .map_err(ValueTreeError::Invalid)?
        .semantic_key
        .ok_or(ValueTreeError::Invalid(owner_error))
}
