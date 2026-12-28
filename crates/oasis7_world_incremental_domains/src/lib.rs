//! Bottom-closed incremental world-state domain and world-rule sparse field, record, overlay, and genesis trees.
extern crate self as oasis7_world_incremental;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_agent_body;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_agent_fields;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_agent_genesis;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_agent_mutation;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_cognition_absence;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_cognition_control_overlay;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_cognition_fields;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_cognition_genesis;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_cognition_history_hash_outboard;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_cognition_history_lifecycle;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_cognition_json;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_cognition_json_read;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_cognition_json_receiver;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_cognition_read;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_delivery_cursor;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_durable_effect_outbox;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_effect_intent_cbor;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_escrow_holds;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_event_fields;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_core::incremental_expected_bytes;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_field_member;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_field_overlay;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_field_presence;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_field_read;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_core::incremental_field_write;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_core::incremental_identity_amounts;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_installed_module_targets;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_core::incremental_intent_fields;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_inventory_change;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_inventory_genesis;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_inventory_overlay_change;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_inventory_overlay_read;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_inventory_read;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_inventory_transaction;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_core::incremental_inventory_value_read;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_json_records;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_ledger_value;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_module_fields;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_module_instance_fields;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_module_instance_index;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_module_marketplace;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_pending_action_reference;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_projection;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_core::incremental_qualification_class;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_record_columns_read;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_core::incremental_record_diff;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_core::incremental_record_key_read;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_core::incremental_record_tree;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_core::incremental_record_value_read;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_runtime_module_authorization;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_scheduler_fields;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_semantic_key;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_sparse_table;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_core::incremental_utf8_output;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_value_mutation;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_world_balances;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_world_field_key;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_world_id_sets;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_world_number_maps;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_world_text_maps;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::incremental_world_u64;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_core::{resolve_with_write_cancel, visit_iws_field};
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_runtime::incremental_agent_subtree;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_runtime::incremental_borrowed_records_genesis;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_runtime::incremental_cognition_family;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_runtime::incremental_cognition_groups;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_runtime::incremental_cognition_history;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_runtime::incremental_cognition_history_cbor;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_runtime::incremental_cognition_json_overlay;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_runtime::incremental_cognition_lifecycle_index_v2;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_runtime::incremental_cognition_lifecycle_qualification_v2;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_runtime::incremental_cognition_lifecycle_row_v2;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_runtime::incremental_container_and_closed_scalars;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_runtime::incremental_family_page_tracking;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_runtime::incremental_fixed_column_records_closure;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_runtime::incremental_flat_value_read_overlay;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_runtime::incremental_indexed_collection_schema_closure;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_runtime::incremental_qualified_record_lifecycle;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_runtime::incremental_qualified_transition_receiver;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_runtime::incremental_record_genesis_shared;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_runtime::incremental_record_point_shared;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_runtime::incremental_record_read_and_group_overlay;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_runtime::incremental_relative_cell_key_decoder;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_runtime::incremental_relative_record_read;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_runtime::incremental_runtime_artifact_config;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_runtime::incremental_runtime_artifact_content;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_runtime::incremental_runtime_artifact_resources;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_runtime::incremental_runtime_capability_records;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_runtime::incremental_runtime_controls;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_runtime::incremental_runtime_effect_records;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub use oasis7_world_incremental_runtime::incremental_runtime_scheduler_controls;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_runtime::incremental_value_read_family_qualification;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use oasis7_world_incremental_runtime::incremental_world_field_records_family;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_authenticated_nonces;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_authorization_mapsets;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_diplomacy;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_factory_authority_records;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_factory_records;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_fixed_economy_records;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_governance_records;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_industry_jobs;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_logistics_records;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_main_token_policy_records;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_material_records;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_reward_budget_records;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_world_rule_effects;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_world_rule_lineages;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_world_rule_organization;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_world_rule_parent;
#[cfg(not(target_arch = "wasm32"))]
mod incremental_world_rule_receiver_support;
#[cfg(not(target_arch = "wasm32"))]
mod incremental_world_rule_record;
#[cfg(not(target_arch = "wasm32"))]
mod incremental_world_rule_root_support;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_world_rule_shipments;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_world_rule_supply_root;
