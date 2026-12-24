//! Shared outer-record container operations and closed-scalar streaming comparison/replacement.
use crate::{
    incremental_expected_bytes::Compare,
    incremental_field_member::{
        MemberPayloadCodecV1, MemberPayloadRefV1, MemberReadProfileV1, MemberRecordLimitsV1,
        read_member_record_profile_v1,
    },
    incremental_inventory_value_read::InventoryValueReader,
    incremental_world_field_key::WorldFieldKeyV1,
};
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueTreeError};

#[doc(hidden)]
#[macro_export]
macro_rules! define_record_container_ops_v1 {
    ($domain:literal, |$KeyTy:ty| $record_cell:expr) => {
        pub(super) struct Outer {
            pub key: WorldFieldKeyV1,
            pub value_root: Option<[u8; 32]>,
            pub child: Option<oasis7_formal_protocol::incremental_state::StateRootV1>,
        }
        pub(super) fn overlay<
            M: oasis7_formal_protocol::incremental_state::MerkleNodeReader,
            R: oasis7_formal_protocol::incremental_value::ValueNodeReader,
            E: FnMut() -> Option<ValueTreeError>,
            C: FnMut() -> bool,
        >(
            key: $KeyTy,
            transaction: &mut oasis7_formal_protocol::incremental_execution::ExecutionTransaction<
                '_,
                M,
            >,
            records: &mut $crate::incremental_inventory_value_read::InventoryValueReader<
                '_,
                '_,
                R,
                C,
            >,
            error: &mut E,
        ) -> Result<Outer, $crate::incremental_field_overlay::WorldFieldOverlayErrorV1> {
            use $crate::incremental_field_overlay::lookup;
            let field = key.descriptor()?;
            let metadata = (
                WorldFieldKeyV1::new(field, WorldFieldRecordKindV1::Metadata, None)
                    .map_err(ValueTreeError::Invalid)?,
                0,
            );
            let marker = records.key(
                field,
                WorldFieldRecordKindV1::Entry,
                &(RECORD_FORMAT_KEY, ()),
            )?;
            let outer = records.key(field, WorldFieldRecordKindV1::Entry, &key.id)?;
            let meta = lookup(transaction, &metadata.0, records, error)?.ok_or(
                ValueTreeError::Invalid(concat!($domain, " missing metadata")),
            )?;
            let format = lookup(transaction, &marker.0, records, error)?
                .ok_or(ValueTreeError::Invalid(concat!($domain, " missing format")))?;
            let value_root = lookup(transaction, &outer.0, records, error)?;
            records.presence(&meta, &metadata.0, 0)?;
            read::value(
                $record_cell,
                &format,
                &marker,
                records,
                0,
                &mut std::io::sink(),
            )?;
            let child = value_root
                .map(|root| read::outer(key, &outer, &root, records))
                .transpose()?;
            if (records.cancelled)() {
                return Err(ValueTreeError::Cancelled.into());
            }
            Ok(Outer {
                key: outer.0,
                value_root,
                child,
            })
        }
        pub(super) fn write<
            W: oasis7_formal_protocol::incremental_value::ValueNodeWriter,
            C: FnMut() -> bool,
        >(
            key: $KeyTy,
            child: oasis7_formal_protocol::incremental_state::StateRootV1,
            context: &mut MemberRecordWriteContext<'_, W, C>,
        ) -> Result<MemberRecordV1, MemberRecordError> {
            genesis::write_root(key, child, context)
        }
    };
}
#[doc(hidden)]
pub use crate::define_record_container_ops_v1;

pub fn closed_scalar_equal_v1(
    a: Option<MemberPayloadRefV1<'_>>,
    b: Option<MemberPayloadRefV1<'_>>,
) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(MemberPayloadRefV1::Unit), Some(MemberPayloadRefV1::Unit)) => true,
        (Some(MemberPayloadRefV1::Text(a)), Some(MemberPayloadRefV1::Text(b))) => a == b,
        (Some(MemberPayloadRefV1::U64(a)), Some(MemberPayloadRefV1::U64(b))) => a == b,
        (Some(MemberPayloadRefV1::I64(a)), Some(MemberPayloadRefV1::I64(b))) => a == b,
        (Some(MemberPayloadRefV1::Bool(a)), Some(MemberPayloadRefV1::Bool(b))) => a == b,
        _ => false,
    }
}

pub fn verify_expected_closed_scalar_v1<R: ValueNodeReader, C: FnMut() -> bool>(
    payload: MemberPayloadRefV1<'_>,
    value: &[u8; 32],
    key: &(WorldFieldKeyV1, u64),
    records: &mut InventoryValueReader<'_, '_, R, C>,
    max: u64,
    invalid_msg: &'static str,
    utf8_msg: &'static str,
) -> Result<(), ValueTreeError> {
    let mut bytes = [0u8; 8];
    let (codec, data) = match payload {
        MemberPayloadRefV1::Unit => (MemberPayloadCodecV1::Unit, &bytes[..0]),
        MemberPayloadRefV1::U64(v) => {
            bytes = v.to_be_bytes();
            (MemberPayloadCodecV1::U64, &bytes[..])
        }
        MemberPayloadRefV1::I64(v) => {
            bytes = v.to_be_bytes();
            (MemberPayloadCodecV1::I64, &bytes[..])
        }
        MemberPayloadRefV1::Bool(v) => {
            bytes[0] = u8::from(v);
            (MemberPayloadCodecV1::Bool, &bytes[..1])
        }
        MemberPayloadRefV1::Text(v) => (MemberPayloadCodecV1::Text, v.as_bytes()),
        _ => return Err(ValueTreeError::Invalid(invalid_msg)),
    };
    let mut comparison = Compare::new(data);
    let payload_bytes = if codec == MemberPayloadCodecV1::Text {
        max
    } else {
        data.len() as u64
    };
    let profile = MemberReadProfileV1 {
        codec,
        semantic_bytes: key.1,
        limits: MemberRecordLimitsV1 {
            semantic_bytes: key.1,
            payload_bytes,
            record_bytes: records.record_bytes,
        },
    };
    if codec == MemberPayloadCodecV1::Text {
        crate::incremental_utf8_output::read_text_value(
            value,
            &key.0,
            records.values,
            profile,
            &mut comparison,
            utf8_msg,
            &mut *records.cancelled,
        )?;
    } else {
        read_member_record_profile_v1(
            value,
            &key.0,
            records.values,
            profile,
            &mut std::io::sink(),
            &mut comparison,
            &mut *records.cancelled,
        )?;
    }
    if (records.cancelled)() {
        return Err(ValueTreeError::Cancelled);
    }
    if !comparison.is_equal() {
        return Err(ValueTreeError::Invalid(invalid_msg));
    }
    Ok(())
}

#[doc(hidden)]
#[macro_export]
macro_rules! define_closed_scalars_change_fn_v1 {
    (
        $(#[$meta:meta])*
        fn $fn_name:ident(
            $change:ident: $ChangeTy:ident,
            qual: $QualTy:ty,
            slots: $SLOTS:literal,
            namespace: $namespace:expr,
            invalid_msg: $invalid_msg:literal,
            utf8_msg: $utf8_msg:literal,
        ) {
            owner: $owner:ident = |$c_init:pat_param| $owner_expr:expr,
            valid_owner: |$c_valid:pat_param| $valid_expr:expr,
            slot_count: $slot_count_expr:expr,
            slot_active: |$idx_act:pat_param| $active_expr:expr,
            current: |$tx_cur:pat_param, $rec_cur:pat_param, $err_cur:pat_param| $current_expr:expr,
            overlay_key: |$idx_key:pat_param, $rec_key:pat_param| $overlay_key_expr:expr,
            write_slot: |$idx_wr:pat_param, $payload_wr:pat_param, $wr_ctx:pat_param| $write_slot_expr:expr,
            publish: |$outer_pub:pat_param, $delta_pub:pat_param, $wr_pub:pat_param| $publish_expr:expr,
            mint: |$digest_mint:pat_param, $after_mint:pat_param, $mem_mint:pat_param| $mint_expr:expr $(,)?
        }
    ) => {
        $(#[$meta])*
        pub fn $fn_name<
            M: MerkleNodeReader,
            R: ValueNodeReader,
            E: FnMut() -> Option<ValueTreeError>,
            C: FnMut() -> bool,
            W: oasis7_formal_protocol::incremental_state::StatePageWriter,
            CW: FnMut() -> bool,
        >(
            $change: $ChangeTy<'_>,
            context: &mut $crate::incremental_field_overlay::WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
            write: &mut MemberRecordWriteContext<'_, W, CW>,
            guard: &oasis7_formal_protocol::incremental_execution::PreparedGuard,
            live: &oasis7_formal_protocol::incremental_execution::ExecutionFence,
        ) -> Result<Option<ReservedValue<$QualTy>>, $crate::incremental_field_overlay::WorldFieldOverlayErrorV1> {
            use $crate::incremental_inventory_value_read::InventoryValueReader;
            use oasis7_formal_protocol::incremental_state::StateWriteV1;
            let $owner = { let $c_init = &$change; $owner_expr };
            let cancel = &mut context.cancelled;
            let error = &mut context.take_state_error;
            context.transaction.contribute(|tx| {
                tx.validate_guard(guard, live)?;
                if !({ let $c_valid = &$change; $valid_expr }) || !tx.uses_budget(write.memory) {
                    return Err(ValueTreeError::Invalid($invalid_msg).into());
                }
                let _operation = write.memory.reserve(32 << 10, MemoryClass::Ordinary).map_err(ValueTreeError::Memory)?;
                let (old, new, slot_count) = (profile::fixed($change.expected), profile::fixed($change.after), $slot_count_expr);
                let mut keys: [Option<($crate::incremental_world_field_key::WorldFieldKeyV1, u64)>; $SLOTS] = std::array::from_fn(|_| None);
                let mut roots = [None; $SLOTS];
                let (outer, child) = {
                    let mut combined = || cancel() || (write.cancelled)();
                    let mut records = InventoryValueReader {
                        values: &mut context.values, key_work: context.key_work,
                        semantic_bytes: context.semantic_bytes, record_bytes: context.record_bytes, cancelled: &mut combined,
                    };
                    let (outer, child) = { let ($tx_cur, $rec_cur, $err_cur) = (&mut *tx, &mut records, &mut *error); $current_expr }?;
                    for i in 0..slot_count {
                        if !({ let $idx_act = i; $active_expr }) { continue; }
                        let key = { let ($idx_key, $rec_key) = (i, &mut records); $overlay_key_expr }?;
                        let root = inner_tree::lookup(child, &key.0, &mut records)?;
                        match (old[i], root) {
                            (Some(payload), Some(value)) => $crate::incremental_container_and_closed_scalars::verify_expected_closed_scalar_v1(
                                payload, &value, &key, &mut records, $change.max_current_payload_bytes, $invalid_msg, $utf8_msg,
                            )?,
                            (None, None) => {}
                            _ => return Err(ValueTreeError::Invalid($invalid_msg).into()),
                        }
                        keys[i] = Some(key);
                        roots[i] = root;
                    }
                    (outer, child)
                };
                let mut mutations = Vec::with_capacity(slot_count);
                for i in 0..slot_count {
                    if !({ let $idx_act = i; $active_expr }) { continue; }
                    let unchanged = $crate::incremental_container_and_closed_scalars::closed_scalar_equal_v1(old[i], new[i]);
                    if cancel() || (write.cancelled)() { return Err(ValueTreeError::Cancelled.into()); }
                    if unchanged { continue; }
                    let key = keys[i].as_ref().unwrap();
                    let after = if let Some(payload) = new[i] {
                        let mut combined = MemberRecordWriteContext {
                            sink: &mut *write.sink, memory: write.memory, io: &mut *write.io,
                            key_work: &mut *write.key_work, limits: write.limits, cancelled: || cancel() || (write.cancelled)(),
                        };
                        let row = { let ($idx_wr, $payload_wr, $wr_ctx) = (i, payload, &mut combined); $write_slot_expr }?;
                        if row.field_key != key.0 { return Err(ValueTreeError::Invalid($invalid_msg).into()); }
                        Some(row.value_root)
                    } else {
                        None
                    };
                    if cancel() || (write.cancelled)() { return Err(ValueTreeError::Cancelled.into()); }
                    mutations.push(StateWriteV1 { key: key.0.as_bytes().to_vec(), before: roots[i], after });
                }
                if cancel() || (write.cancelled)() { return Err(ValueTreeError::Cancelled.into()); }
                if mutations.is_empty() { return Ok(None); }
                mutations.sort_by(|a, b| a.key.cmp(&b.key));
                let delta = {
                    let mut combined = || cancel() || (write.cancelled)();
                    let mut records = InventoryValueReader {
                        values: &mut context.values, key_work: context.key_work,
                        semantic_bytes: context.semantic_bytes, record_bytes: context.record_bytes, cancelled: &mut combined,
                    };
                    inner_tree::build(child, mutations, &mut records, $change.max_pending_node_bytes)?
                };
                let row = {
                    let mut combined = MemberRecordWriteContext {
                        sink: &mut *write.sink, memory: write.memory, io: &mut *write.io,
                        key_work: &mut *write.key_work, limits: write.limits, cancelled: || cancel() || (write.cancelled)(),
                    };
                    let ($outer_pub, $delta_pub, $wr_pub) = (&outer, &delta, &mut combined);
                    $publish_expr?
                };
                if cancel() || (write.cancelled)() { return Err(ValueTreeError::Cancelled.into()); }
                tx.write($namespace, outer.as_bytes(), Some(row.value_root))?;
                let digest = $crate::incremental_world_field_key::WorldFieldKeyV1::from_bytes(outer.as_bytes())
                    .map_err(ValueTreeError::Invalid)?
                    .semantic_key
                    .ok_or(ValueTreeError::Invalid($invalid_msg))?;
                let proof = { let ($digest_mint, $after_mint, $mem_mint) = (digest, &delta.after, write.memory); $mint_expr }?;
                if cancel() || (write.cancelled)() { return Err(ValueTreeError::Cancelled.into()); }
                Ok(Some(proof))
            })
        }
    };
}
#[doc(hidden)]
pub use crate::define_closed_scalars_change_fn_v1;
