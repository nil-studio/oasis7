//! Bottom-closed foundational incremental world-state sparse trees, field overlays, record codecs, and cognition primitives.
extern crate self as oasis7_world_incremental;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_agent_body;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_agent_fields;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_agent_genesis;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_agent_mutation;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_absence;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_control_overlay;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_fields;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_genesis;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_history_hash_outboard;
pub mod incremental_cognition_history_lifecycle;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_json;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_json_read;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_json_receiver;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_cognition_read;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_delivery_cursor;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_durable_effect_outbox;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_effect_intent_cbor;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_escrow_holds;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_event_fields;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_expected_bytes;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_field_member;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_field_overlay;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_field_presence;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_field_read;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_field_write;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_identity_amounts;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_installed_module_targets;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_intent_fields;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_inventory_change;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_inventory_genesis;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_inventory_overlay_change;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_inventory_overlay_read;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_inventory_read;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_inventory_transaction;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_inventory_value_read;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_json_records;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_key_output;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_ledger_value;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_module_fields;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_module_instance_fields;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_module_instance_index;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_module_marketplace;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_pending_action_reference;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_projection;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_qualification_class;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_record_columns_read;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_record_diff;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_record_key_read;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_record_tree;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_record_value_read;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_runtime_module_authorization;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_scheduler_fields;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_semantic_key;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_sparse_table;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod incremental_test_pages;
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub mod incremental_utf8_output;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_value_mutation;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_world_balances;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_world_field_key;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_world_id_sets;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_world_number_maps;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_world_text_maps;
#[cfg(not(target_arch = "wasm32"))]
pub mod incremental_world_u64;
