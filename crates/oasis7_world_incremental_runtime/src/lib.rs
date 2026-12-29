//! Bottom-closed incremental world-state runtime artifact, scheduler/capability/effect control, agent subtree, cognition lifecycle/history, and record page-tracking foundations.
extern crate self as oasis7_world_incremental;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_agent_body;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_agent_fields;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_agent_genesis;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_agent_mutation;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_cognition_absence;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_cognition_fields;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_cognition_genesis;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_cognition_history_hash_outboard;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_cognition_history_lifecycle;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_cognition_json;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_cognition_json_read;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_cognition_read;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_event_fields;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub use oasis7_world_incremental_core::incremental_expected_bytes;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_field_member;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub use oasis7_world_incremental_core::incremental_field_overlay;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_field_presence;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub use oasis7_world_incremental_core::incremental_field_read;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub use oasis7_world_incremental_core::incremental_field_write;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub use oasis7_world_incremental_core::incremental_inventory_value_read;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_json_records;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_ledger_value;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_projection;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub use oasis7_world_incremental_core::incremental_record_diff;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub use oasis7_world_incremental_core::incremental_record_key_read;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub use oasis7_world_incremental_core::incremental_record_tree;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub use oasis7_world_incremental_core::incremental_record_value_read;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_semantic_key;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_sparse_table;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub use oasis7_world_incremental_core::incremental_utf8_output;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use oasis7_world_incremental_core::incremental_value_mutation;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub use oasis7_world_incremental_core::incremental_world_field_key;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_agent_subtree;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_borrowed_records_genesis;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_family;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_groups;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_history;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_history_cbor;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_json_overlay;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_lifecycle_index_v2;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_lifecycle_qualification_v2;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_lifecycle_row_v2;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_container_and_closed_scalars;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_family_page_tracking;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_fixed_column_records_closure;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_flat_value_read_overlay;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_indexed_collection_schema_closure;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_qualified_record_lifecycle;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_qualified_transition_receiver;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_record_genesis_shared;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_record_point_shared;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_record_read_and_group_overlay;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_relative_cell_key_decoder;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_relative_record_read;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_runtime_artifact_config;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_runtime_artifact_content;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_runtime_artifact_resources;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_runtime_capability_records;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_runtime_controls;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_runtime_effect_records;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_runtime_scheduler_controls;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_value_read_family_qualification;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_world_field_records_family;

#[cfg(not(target_arch = "wasm32"))]
macro_rules! inventory_reader {
    ($ctx:ident, $cancelled:expr) => {
        $crate::incremental_inventory_value_read::InventoryValueReader {
            values: &mut $ctx.values,
            key_work: &mut *$ctx.key_work,
            semantic_bytes: $ctx.semantic_bytes,
            record_bytes: $ctx.record_bytes,
            cancelled: $cancelled,
        }
    };
    ($ctx:ident) => {
        $crate::inventory_reader!($ctx, &mut $ctx.cancelled)
    };
}
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use inventory_reader;

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod test_context_support;
