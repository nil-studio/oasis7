//! Constant-workspace qualification of the two closed fixed-column record trees.
use crate::incremental_fixed_column_records_closure::define_fixed_column_records_closure_v1;

define_fixed_column_records_closure_v1! {
    family: (MaterialRecordQualificationV1, MaterialRecordKindV1, MaterialCellV1, qualify_material_body_v1, 17, 8192, false),
    labels: ("material record closure", "material closure cells", "material closure scan"),
    |cell, kind| cell.accepts(kind),
    allow_missing: |cell| cell == MaterialCellV1::RouteId,
    post_lookup: |kind, keys, roots, ctx| {
        if kind == MaterialRecordKindV1::Transfer {
            let slot = |c| MaterialCellV1::ALL.iter().position(|v| *v == c).expect("closed material cell");
            let idx = slot(MaterialCellV1::RoutePresent);
            let read::MaterialValueV1::Bool(present) = read::value(
                MaterialCellV1::RoutePresent, &roots[idx].ok_or_else(invalid)?, keys[idx].as_ref().unwrap(),
                &mut ctx.records(), 1, &mut std::io::sink(),
            )? else {
                return Err(invalid());
            };
            if present != roots[slot(MaterialCellV1::RouteId)].is_some() {
                return Err(invalid());
            }
        }
    },
}
