//! The same guarded current-view read feeds getters and exact point edits.
use super::*;
use crate::incremental_qualified_record_lifecycle::define_nullable_cell_overlay_read_v1;

define_nullable_cell_overlay_read_v1! {
    request_ty: MaterialCellRequestV1,
    cell_ty: MaterialCellV1,
    value_ty: MaterialValueV1,
    nullable_cell: MaterialCellV1::RouteId,
    present_cell: MaterialCellV1::RoutePresent,
    read_fn: read_qualified_material_cell_overlay_v1,
    invalid_msg: "material overlay cell/Option",
}
