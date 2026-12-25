#![cfg(all(unix, not(target_arch = "wasm32")))]
#![allow(dead_code, unused_imports)]
#![allow(clippy::duplicate_mod)]

#[path = "support/incremental_overlay_suite_support.rs"]
pub(crate) mod overlay_suite_support;

#[path = "suites/incremental_durable_effect_outbox.rs"]
mod incremental_durable_effect_outbox;
#[path = "suites/incremental_escrow_holds.rs"]
mod incremental_escrow_holds;
#[path = "suites/incremental_world_balances.rs"]
mod incremental_world_balances;
#[path = "suites/incremental_world_rule_organization_records.rs"]
mod incremental_world_rule_organization_records;
#[path = "suites/incremental_world_rule_supply_roots.rs"]
mod incremental_world_rule_supply_roots;
#[path = "pending_action_reference.rs"]
mod pending_action_reference_suite;

#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_rule_organization_pages.rs"]
mod incremental_world_rule_organization_pages;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_rule_supply_bad_roots.rs"]
mod incremental_world_rule_supply_bad_roots;

#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_authorization_mapsets.rs"]
mod incremental_authorization_mapsets;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_delivery_cursor.rs"]
mod incremental_delivery_cursor;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_field_member.rs"]
mod incremental_field_member;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_field_presence.rs"]
mod incremental_field_presence;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_inventory_genesis.rs"]
mod incremental_inventory_genesis;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_inventory_read.rs"]
mod incremental_inventory_read;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_json_records.rs"]
mod incremental_json_records;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_ledger_value.rs"]
mod incremental_ledger_value;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_id_sets.rs"]
mod incremental_world_id_sets;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_number_maps.rs"]
mod incremental_world_number_maps;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_rule_authorizations.rs"]
mod incremental_world_rule_authorizations;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_rule_batches.rs"]
mod incremental_world_rule_batches;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_rule_effects.rs"]
mod incremental_world_rule_effects;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_rule_lineages.rs"]
mod incremental_world_rule_lineages;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_rule_organization_root_closure.rs"]
mod incremental_world_rule_organization_root_closure;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_rule_shipments.rs"]
mod incremental_world_rule_shipments;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_rule_supply_cold_point.rs"]
mod incremental_world_rule_supply_cold_point;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_rule_supply_creation.rs"]
mod incremental_world_rule_supply_creation;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_rule_supply_failures.rs"]
mod incremental_world_rule_supply_failures;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_rule_supply_genesis.rs"]
mod incremental_world_rule_supply_genesis;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_rule_supply_pages.rs"]
mod incremental_world_rule_supply_pages;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_text_maps.rs"]
mod incremental_world_text_maps;
#[cfg(feature = "test_tier_full")]
#[path = "suites/incremental_world_u64.rs"]
mod incremental_world_u64;
