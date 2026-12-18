//! Borrowed two-family genesis with typed per-record StateRoot edges.
use crate::incremental_borrowed_records_genesis::define_borrowed_records_genesis_v1;

define_borrowed_records_genesis_v1! {
    family: ("material", MaterialWorkBudgetV1, MaterialRecordKindV1, MaterialRecordKeyV1<'_>, MaterialRecordRefV1<'_>, visit_material_record_v1, prepare_material_records_genesis_v1),
    |key| key.kind(),
    |key, desc, schema, child, ctx, msg| with_material_outer_key!(key, encoded => write_record_root(desc, schema, encoded, child, ctx, msg)),
    |source, emit| {
        for (id, v) in &source.material_profiles {
            emit(MaterialRecordKeyV1::Profile(id), MaterialRecordRefV1::Profile(v))?;
        }
        for (&id, v) in &source.direct_material_transfer_receipts {
            emit(MaterialRecordKeyV1::Transfer(id), MaterialRecordRefV1::Transfer(v))?;
        }
    },
}
