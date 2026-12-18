//! The same guarded current-view read feeds getters and exact point edits.
use super::*;
use crate::incremental_qualified_record_lifecycle::define_nullable_cell_overlay_read_v1;

define_nullable_cell_overlay_read_v1! {
    request_ty: FactoryAuthorityCellRequestV1,
    cell_ty: FactoryAuthorityCellV1,
    value_ty: FactoryAuthorityValueV1,
    nullable_cell: FactoryAuthorityCellV1::SourceModuleId,
    present_cell: FactoryAuthorityCellV1::SourceModulePresent,
    read_fn: read_qualified_factory_authority_cell_overlay_v1,
    invalid_msg: "factory_authority overlay cell/Option",
}
