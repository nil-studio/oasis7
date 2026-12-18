//! Replay integrity plus changed-path closure inherited from a qualified parent.
use super::*;
use crate::incremental_qualified_transition_receiver::define_world_field_transition_receiver_v1;

define_world_field_transition_receiver_v1! {
    family: (accept_material_transition_v1, MaterialFamilyQualificationV1, MaterialRecordKindV1, MaterialCellV1, qualify_material_body_v1),
    labels: ("material changed closure", "material outer changed cells", "material diff", "material changed paths", "material diff stack"),
    |name| MaterialRecordKindV1::ALL.into_iter().find(|k| k.field_name() == name),
    |cell, kind| cell.accepts(kind),
    |kind| match kind {
        MaterialRecordKindV1::Profile => 0,
        MaterialRecordKindV1::Transfer => 1,
    },
    allow_missing: |cell| cell == Some(MaterialCellV1::RouteId),
    post_diff: |kind, after, records| {
        if kind == MaterialRecordKindV1::Transfer {
            let flag = read::cell_key(kind, MaterialCellV1::RoutePresent, records)?;
            let flag_root = crate::incremental_record_tree::lookup(after, &flag.0, records, genesis::LABELS)?.ok_or_else(invalid)?;
            let value = read::value(MaterialCellV1::RoutePresent, &flag_root, &flag, records, 1, &mut std::io::sink())?;
            let route = read::cell_key(kind, MaterialCellV1::RouteId, records)?;
            let present = crate::incremental_record_tree::lookup(after, &route.0, records, genesis::LABELS)?.is_some();
            if value != MaterialValueV1::Bool(present) {
                return Err(invalid());
            }
        }
    },
}
