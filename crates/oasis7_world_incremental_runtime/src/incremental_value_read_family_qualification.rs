//! Shared ValueRead complete-family bootstrap qualification and RecordRoot decoder.
use crate::{
    incremental_field_member::MemberRecordInfoV1,
    incremental_record_key_read::{OriginalKeyKind, OriginalSemanticKeyProbe},
    incremental_world_field_key::WorldFieldKeyV1,
};
pub use crate::{
    incremental_field_member::{MemberPayloadCodecV1, MemberRecordLimitsV1, read_member_record_v1},
    incremental_inventory_value_read::InventoryValueReader,
};
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueTreeError};
pub use oasis7_formal_protocol::{
    incremental_record_root::{RECORD_ROOT_BYTES, RecordRootRefV1},
    incremental_state::{StateScanContext, StateScanError},
};
pub use oasis7_proto::memory_budget::MemoryClass;
pub use std::{cell::RefCell, io};

pub fn decode_original_key_member<R: ValueNodeReader, C: FnMut() -> bool>(
    kind: OriginalKeyKind,
    val: &[u8; 32],
    key: &WorldFieldKeyV1,
    r: &mut InventoryValueReader<'_, '_, R, C>,
    out: &mut [u8; RECORD_ROOT_BYTES],
) -> Result<MemberRecordInfoV1, ValueTreeError> {
    let mut sink = io::sink();
    let mut dec = OriginalSemanticKeyProbe::new(kind, &mut sink);
    let (sb, pb, rb) = (r.semantic_bytes, RECORD_ROOT_BYTES as u64, r.record_bytes);
    let lim = MemberRecordLimitsV1 {
        semantic_bytes: sb,
        payload_bytes: pb,
        record_bytes: rb,
    };
    let res = read_member_record_v1(
        val,
        key,
        r.values,
        lim,
        &mut dec,
        &mut &mut out[..],
        &mut *r.cancelled,
    );
    if let Some(reason) = dec.error() {
        return Err(ValueTreeError::Invalid(reason));
    }
    let info = res?;
    dec.finish()?;
    Ok(info)
}

#[doc(hidden)]
#[macro_export]
macro_rules! define_value_read_family_ops_v1 {
    (
        family: ($N:literal, $QualTy:ident, $CtxTy:ident, $WorkTy:ty, $KindTy:ty, $qualify_fn:ident),
        labels: ($invalid_msg:literal, $format_cell:expr, $pool_msg:literal, $scan_msg:literal),
        |$fname:ident| $classify_expr:expr,
        |$dk:ident, $val:ident, $key:ident, $rec:ident, $scratch:ident| $decode_expr:expr
        $(, $unused:tt)? $(,)?
    ) => {
        pub fn $qualify_fn<M: MerkleNodeReader, R: ValueNodeReader, E: FnMut() -> Option<ValueTreeError>, C: FnMut() -> bool>(
            roots: &RootSetV1, ctx: &mut $CtxTy<'_, M, R, E, C>, work: &mut $WorkTy,
        ) -> Result<ReservedValue<$QualTy>, ValueTreeError> {
            use $crate::incremental_value_read_family_qualification::{InventoryValueReader, MemoryClass, RefCell, StateScanContext, StateScanError, io};
            if (ctx.cancelled)() { return Err(ValueTreeError::Cancelled); }
            let (memory, class) = (ctx.values.memory, ctx.values.class);
            let _ws = memory.reserve(24 << 10, class)?;
            roots.validate().map_err(|_| invalid())?;
            if ctx.state.allocation_class() != Some(class) || ctx.state.allocation_budget().is_none_or(|p| !p.same_pool(memory)) {
                return Err(ValueTreeError::Invalid($pool_msg));
            }
            let (mut metadata, mut format, mut counts, cancelled) = ([false; $N], [false; $N], [0u64; $N], RefCell::new(&mut ctx.cancelled));
            for root in &roots.state {
                let res = StateScanContext { source: ctx.state, memory, class, io: &mut *ctx.outer_scan }.visit_entries(root, |entry| {
                    if !entry.key.starts_with(b"oasis7.iws.world-field-key.v1\0") { return Ok(()); }
                    let b = WorldFieldKeyV1::from_bytes(&entry.key).map_err(ValueTreeError::Invalid)?;
                    let Some((kind, idx)) = ({ let $fname = b.name; $classify_expr }) else { return Ok(()) };
                    work.cell()?;
                    let field = kind.descriptor()?;
                    let key = WorldFieldKeyV1::new(field, b.kind, b.semantic_key).map_err(ValueTreeError::Invalid)?;
                    if root.namespace != kind.namespace() || entry.namespace != kind.namespace() || key.as_bytes() != entry.key { return Err(invalid()); }
                    let mut c = cancelled.borrow_mut();
                    let mut r = InventoryValueReader {
                        values: &mut ctx.values, key_work: &mut *ctx.key_work,
                        semantic_bytes: ctx.semantic_bytes, record_bytes: ctx.record_bytes, cancelled: &mut **c,
                    };
                    r.values.verify_closure(&entry.value, r.record_bytes, &mut *r.cancelled)?;
                    if b.kind == WorldFieldRecordKindV1::Metadata {
                        if metadata[idx] { return Err(invalid()); }
                        r.presence(&entry.value, &key, 0)?;
                        metadata[idx] = true;
                        return Ok(());
                    }
                    if b.kind != WorldFieldRecordKindV1::Entry { return Err(invalid()); }
                    let fk = r.key(field, WorldFieldRecordKindV1::Entry, &(RECORD_FORMAT_KEY, ()))?;
                    if key == fk.0 {
                        if format[idx] { return Err(invalid()); }
                        read::value($format_cell, &entry.value, &fk, &mut r, 0, &mut io::sink())?;
                        format[idx] = true;
                        return Ok(());
                    }
                    let child = reference(kind, &key, &entry.value, &mut r)?;
                    closure::verify_child(kind, &child, &mut r, ctx.max_payload_bytes, work)?;
                    counts[idx] = counts[idx].checked_add(1).ok_or(invalid())?;
                    Ok(())
                }, || (cancelled.borrow_mut())());
                if let Some(err) = (ctx.take_state_error)() { return Err(err); }
                match res {
                    Ok(_) => {}
                    Err(StateScanError::Memory(e)) => return Err(ValueTreeError::Memory(e)),
                    Err(StateScanError::ResourceLimited) => return Err(ValueTreeError::ResourceLimited($scan_msg)),
                    Err(StateScanError::Cancelled) => return Err(ValueTreeError::Cancelled),
                    Err(StateScanError::Visitor(e)) => return Err(e),
                    Err(StateScanError::Invalid(_) | StateScanError::Tree(_)) => return Err(invalid()),
                }
            }
            if metadata != [true; $N] || format != [true; $N] { return Err(invalid()); }
            let (digest, charge) = (roots.digest().map_err(|_| invalid())?, memory.reserve(std::mem::size_of::<$QualTy>(), MemoryClass::Ordinary)?);
            $($unused;)?
            if (cancelled.borrow_mut())() { return Err(ValueTreeError::Cancelled); }
            Ok(charge.retain($QualTy { roots: digest, records: counts }))
        }
        pub(super) fn reference<R: ValueNodeReader, C: FnMut() -> bool>(
            $dk: $KindTy, $key: &WorldFieldKeyV1, $val: &[u8; 32], $rec: &mut InventoryValueReader<'_, '_, R, C>,
        ) -> Result<StateRootV1, ValueTreeError> {
            use $crate::incremental_value_read_family_qualification::{MemberPayloadCodecV1, RECORD_ROOT_BYTES, RecordRootRefV1};
            let _s = $rec.values.memory.reserve(8192, $rec.values.class)?;
            $rec.values.verify_closure($val, $rec.record_bytes, &mut *$rec.cancelled)?;
            let mut $scratch = [0u8; RECORD_ROOT_BYTES];
            let info = { $decode_expr }?;
            if info.codec != MemberPayloadCodecV1::RecordRoot || info.payload_bytes != RECORD_ROOT_BYTES as u64 { return Err(invalid()); }
            let r = RecordRootRefV1::from_canonical_bytes(&$scratch).map_err(|_| invalid())?;
            let sem = WorldFieldKeyV1::from_bytes($key.as_bytes()).map_err(ValueTreeError::Invalid)?.semantic_key.ok_or_else(invalid)?;
            Ok(r.validate_binding(&$dk.schema(), &sem, $dk.namespace()).map_err(|_| invalid())?.clone())
        }
    };
}
#[doc(hidden)]
pub use crate::define_value_read_family_ops_v1;

#[doc(hidden)]
#[macro_export]
macro_rules! decode_with_outer_key_decoder_v1 {
    ($DecoderTy:ty: $kind:expr, $val:expr, $key:expr, $rec:expr, $scratch:expr $(, $u:tt)?) => {{
        use $crate::incremental_value_read_family_qualification::{MemberRecordLimitsV1, RECORD_ROOT_BYTES, io, read_member_record_v1};
        let mut sink = io::sink();
        let mut dec = <$DecoderTy>::new($kind, &mut sink);
        let lim = MemberRecordLimitsV1 { semantic_bytes: $rec.semantic_bytes, payload_bytes: RECORD_ROOT_BYTES as u64, record_bytes: $rec.record_bytes };
        let res = read_member_record_v1($val, $key, $rec.values, lim, &mut dec, &mut &mut $scratch[..], &mut *$rec.cancelled);
        $($u;)?
        if let Some(reason) = dec.bad { Err(ValueTreeError::Invalid(reason)) } else { let info = res?; dec.finish()?; Ok(info) }
    }};
}
#[doc(hidden)]
pub use crate::decode_with_outer_key_decoder_v1;
