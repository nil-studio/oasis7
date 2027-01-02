use oasis7_agent_api::spatial_beacon::FragmentMaterialKind;
use oasis7_agent_api::world_action::{
    CapabilityHostTarget, CapabilityItemKind, GeoPos, OutputContainerSpec,
};
use oasis7_agent_api::{FactoryModuleSpec, MaterialStack};
use std::collections::BTreeMap;

use crate::agent_cell::AgentCell;
use crate::agent_state::AgentState;
use crate::state::{
    AgentLocationAuthorityV1, FactoryProductionState, FactorySiteAuthorityV1, FactoryState,
    LocationAnchorV1, WorldState,
};
use crate::types::MaterialLedgerId;
use oasis7_world_state::subsurface_discovery::*;

const OWNER: &str = "agent-owner";
const SITE_A: &str = "site-alpha";
const SITE_B: &str = "site-beta";
const MINER_A: &str = "factory.miner.alpha";
const MINER_B: &str = "factory.miner.beta";
const LOC_ID: &str = "loc-belt-1";

fn sample_miner_spec(factory_id: &str) -> FactoryModuleSpec {
    FactoryModuleSpec {
        factory_id: factory_id.into(),
        display_name: factory_id.into(),
        tier: 1,
        tags: vec!["miner".into()],
        build_cost: vec![MaterialStack::new("structural_frame", 2)],
        build_time_ticks: 1,
        base_power_draw: 5,
        recipe_slots: 1,
        throughput_bps: 10_000,
        maintenance_per_tick: 1,
    }
}

fn fixture_world_state() -> WorldState {
    let mut state = WorldState {
        time: 40,
        ..WorldState::default()
    };
    let agent_state = AgentState::new(OWNER, GeoPos::new(0, 0, 0));
    state
        .agents
        .insert(OWNER.into(), AgentCell::new(agent_state, 1));
    state.location_anchors.insert(
        LOC_ID.into(),
        LocationAnchorV1 {
            location_id: LOC_ID.into(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        },
    );
    state.agent_location_authorities.insert(
        OWNER.into(),
        AgentLocationAuthorityV1 {
            agent_id: OWNER.into(),
            location_id: LOC_ID.into(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        },
    );
    for (site_id, factory_id) in [(SITE_A, MINER_A), (SITE_B, MINER_B)] {
        state.factory_site_authorities.insert(
            site_id.into(),
            FactorySiteAuthorityV1 {
                site_id: site_id.into(),
                location_id: LOC_ID.into(),
                owner_agent_id: OWNER.into(),
                authorized_agent_ids: vec![OWNER.into()],
                chunk_ready: true,
                active: true,
                authority_revision: 1,
                registered_at: 0,
            },
        );
        state.factories.insert(
            factory_id.into(),
            FactoryState {
                factory_id: factory_id.into(),
                site_id: site_id.into(),
                builder_agent_id: OWNER.into(),
                spec: sample_miner_spec(factory_id),
                input_ledger: MaterialLedgerId::site(site_id),
                output_ledger: MaterialLedgerId::site(site_id),
                durability_ppm: 1_000_000,
                production: FactoryProductionState::default(),
                site_authority_revision: Some(1),
                site_location_id: Some(LOC_ID.into()),
                location_anchor_revision: Some(1),
                construction_power_profile_key: None,
                construction_power_profile_revision: None,
                built_at: 1,
            },
        );
    }
    state
}

#[test]
fn anti_oracle_unrevealed_masks_are_byte_identical_across_reward_tiers() {
    let mut state = fixture_world_state();
    let mut registry = SubsurfaceDiscoveryRegistryV1 {
        rule_version: SubsurfaceDiscoveryRuleVersionV1::DeterministicSubsurfaceV1 {
            rule_manifest_version: 1,
        },
        ..Default::default()
    };
    registry.slots.insert(
        SITE_A.into(),
        SubsurfaceDiscoverySlotV1 {
            site_id: SITE_A.into(),
            rule_manifest_version: 1,
            reward_tier: SubsurfaceRewardTierV1::DecoyEmpty,
            bonus_stacks: Vec::new(),
            reveal_mining_cycles_threshold: 2,
            settled_mining_cycles: 0,
            revealed: false,
            revealed_at_tick: None,
            revealed_trigger: None,
        },
    );
    registry.slots.insert(
        SITE_B.into(),
        SubsurfaceDiscoverySlotV1 {
            site_id: SITE_B.into(),
            rule_manifest_version: 1,
            reward_tier: SubsurfaceRewardTierV1::AncientSalvageCache,
            bonus_stacks: vec![MaterialStack::new("hardware_part", 7)],
            reveal_mining_cycles_threshold: 9,
            settled_mining_cycles: 0,
            revealed: false,
            revealed_at_tick: None,
            revealed_trigger: None,
        },
    );
    state.store_subsurface_discovery_registry(&registry);

    let mask_a = serde_json::to_vec(&state.project_subsurface_public_mask(SITE_A)).unwrap();
    let mask_b = serde_json::to_vec(&state.project_subsurface_public_mask(SITE_B)).unwrap();
    assert_eq!(mask_a, mask_b);
    let mask_text = String::from_utf8(mask_a).unwrap();
    assert!(mask_text.contains("\"unrevealed_subsurface_layer\":true"));
    for hidden_key in SUBSURFACE_HIDDEN_ORACLE_FIELDS {
        assert!(
            !mask_text.contains(hidden_key),
            "hidden oracle key `{hidden_key}` leaked in mask: {mask_text}"
        );
    }
}

#[test]
fn legacy_disabled_produces_zero_serialization_drift() {
    let mut state = fixture_world_state();
    let before = serde_json::to_vec(&state).unwrap();
    let seeded = state
        .seed_subsurface_discovery_slot(
            42,
            SITE_A,
            FragmentMaterialKind::Metal,
            SubsurfaceDiscoveryRuleVersionV1::LegacyDisabled,
        )
        .unwrap();
    assert!(seeded.is_none());
    let after = serde_json::to_vec(&state).unwrap();
    assert_eq!(before, after);
    assert!(
        !state
            .module_states
            .contains_key(M4_SUBSURFACE_DISCOVERY_STATE_KEY)
    );
    let mask = state.project_subsurface_public_mask(SITE_A);
    assert_eq!(mask, SubsurfacePublicMaskV1::legacy_none());
}

#[test]
fn one_shot_cas_reveal_mining_threshold_is_strictly_idempotent() {
    let mut state = fixture_world_state();
    let mut registry = SubsurfaceDiscoveryRegistryV1 {
        rule_version: SubsurfaceDiscoveryRuleVersionV1::DeterministicSubsurfaceV1 {
            rule_manifest_version: 2,
        },
        ..Default::default()
    };
    registry.slots.insert(
        SITE_A.into(),
        SubsurfaceDiscoverySlotV1 {
            site_id: SITE_A.into(),
            rule_manifest_version: 2,
            reward_tier: SubsurfaceRewardTierV1::RichOrePocket,
            bonus_stacks: vec![MaterialStack::new("iron_ore", 6)],
            reveal_mining_cycles_threshold: 3,
            settled_mining_cycles: 0,
            revealed: false,
            revealed_at_tick: None,
            revealed_trigger: None,
        },
    );
    state.store_subsurface_discovery_registry(&registry);

    state.record_subsurface_mining_cycle(SITE_A, 2).unwrap();
    assert_eq!(
        state
            .try_reveal_subsurface_pocket(
                SITE_A,
                MINER_A,
                OWNER,
                SubsurfaceDiscoveryTriggerKindV1::CumulativeMiningThreshold,
            )
            .unwrap(),
        SubsurfaceDiscoveryOutcomeV1::ThresholdNotMet {
            site_id: SITE_A.into(),
            settled_mining_cycles: 2,
            reveal_mining_cycles_threshold: 3,
        }
    );

    state.record_subsurface_mining_cycle(SITE_A, 1).unwrap();
    let first = state
        .try_reveal_subsurface_pocket(
            SITE_A,
            MINER_A,
            OWNER,
            SubsurfaceDiscoveryTriggerKindV1::CumulativeMiningThreshold,
        )
        .unwrap();
    match first {
        SubsurfaceDiscoveryOutcomeV1::Revealed(receipt) => {
            assert_eq!(
                receipt.delivered_to_container,
                vec![MaterialStack::new("iron_ore", 6)]
            );
            assert!(receipt.held_in_output_buffer.is_empty());
        }
        other => panic!("expected Revealed, got {other:?}"),
    }

    // Replaying or re-triggering must be a strict no-op.
    let second = state
        .try_reveal_subsurface_pocket(
            SITE_A,
            MINER_A,
            OWNER,
            SubsurfaceDiscoveryTriggerKindV1::CumulativeMiningThreshold,
        )
        .unwrap();
    assert!(matches!(
        second,
        SubsurfaceDiscoveryOutcomeV1::AlreadyRevealed { .. }
    ));
    let bal = state
        .material_ledgers
        .get(&MaterialLedgerId::site(SITE_A))
        .and_then(|m| m.get("iron_ore"))
        .copied()
        .unwrap_or(0);
    assert_eq!(bal, 6);
}

#[test]
fn sensor_pack_survey_requires_active_mounted_sensor_pack() {
    let mut state = fixture_world_state();
    let mut registry = SubsurfaceDiscoveryRegistryV1 {
        rule_version: SubsurfaceDiscoveryRuleVersionV1::DeterministicSubsurfaceV1 {
            rule_manifest_version: 3,
        },
        ..Default::default()
    };
    registry.slots.insert(
        SITE_A.into(),
        SubsurfaceDiscoverySlotV1 {
            site_id: SITE_A.into(),
            rule_manifest_version: 3,
            reward_tier: SubsurfaceRewardTierV1::AncientSalvageCache,
            bonus_stacks: vec![MaterialStack::new("hardware_part", 2)],
            reveal_mining_cycles_threshold: 10,
            settled_mining_cycles: 0,
            revealed: false,
            revealed_at_tick: None,
            revealed_trigger: None,
        },
    );
    state.store_subsurface_discovery_registry(&registry);

    // Fails without mounted SensorPack.
    assert!(
        state
            .try_reveal_subsurface_pocket(
                SITE_A,
                MINER_A,
                OWNER,
                SubsurfaceDiscoveryTriggerKindV1::SensorPackSurvey,
            )
            .is_err()
    );

    // Provide one sensor_pack and mount it on OWNER.
    state
        .material_ledgers
        .entry(MaterialLedgerId::site(SITE_A))
        .or_default()
        .insert("sensor_pack".into(), 1);
    state
        .execute_commission_capability(
            101,
            "req-sensor-1",
            OWNER,
            &MaterialLedgerId::site(SITE_A),
            &CapabilityHostTarget::Site {
                site_id: SITE_A.into(),
            },
            CapabilityItemKind::SensorPack,
            None,
            10,
        )
        .unwrap();

    let outcome = state
        .try_reveal_subsurface_pocket(
            SITE_A,
            MINER_A,
            OWNER,
            SubsurfaceDiscoveryTriggerKindV1::SensorPackSurvey,
        )
        .unwrap();
    assert!(matches!(outcome, SubsurfaceDiscoveryOutcomeV1::Revealed(_)));
    let mask = state.project_subsurface_public_mask(SITE_A);
    assert!(!mask.unrevealed_subsurface_layer);
    assert!(mask.revealed_discovery.is_some());
}

#[test]
fn full_or_partial_container_routes_overflow_to_output_buffer_held() {
    let mut state = fixture_world_state();
    // Existing 3 iron_ore in a container capped at 5 iron_ore -> only 2 fit, 4 overflow.
    state
        .material_ledgers
        .entry(MaterialLedgerId::site(SITE_A))
        .or_default()
        .insert("iron_ore".into(), 3);
    state
        .set_factory_output_container_spec(
            MINER_A,
            OutputContainerSpec {
                max_distinct_slots: 2,
                per_kind_capacity: [("iron_ore".into(), 5u64)].into_iter().collect(),
            },
        )
        .unwrap();

    let mut registry = SubsurfaceDiscoveryRegistryV1 {
        rule_version: SubsurfaceDiscoveryRuleVersionV1::DeterministicSubsurfaceV1 {
            rule_manifest_version: 4,
        },
        ..Default::default()
    };
    registry.slots.insert(
        SITE_A.into(),
        SubsurfaceDiscoverySlotV1 {
            site_id: SITE_A.into(),
            rule_manifest_version: 4,
            reward_tier: SubsurfaceRewardTierV1::RichOrePocket,
            bonus_stacks: vec![MaterialStack::new("iron_ore", 6)],
            reveal_mining_cycles_threshold: 1,
            settled_mining_cycles: 1,
            revealed: false,
            revealed_at_tick: None,
            revealed_trigger: None,
        },
    );
    state.store_subsurface_discovery_registry(&registry);

    let outcome = state
        .try_reveal_subsurface_pocket(
            SITE_A,
            MINER_A,
            OWNER,
            SubsurfaceDiscoveryTriggerKindV1::CumulativeMiningThreshold,
        )
        .unwrap();
    let SubsurfaceDiscoveryOutcomeV1::Revealed(receipt) = outcome else {
        panic!("expected Revealed outcome");
    };
    assert_eq!(
        receipt.delivered_to_container,
        vec![MaterialStack::new("iron_ore", 2)]
    );
    assert_eq!(
        receipt.held_in_output_buffer,
        vec![MaterialStack::new("iron_ore", 4)]
    );
    let job_id = receipt
        .buffer_job_id
        .expect("buffer job id must be recorded");
    let cap_reg = state.capability_backpressure_registry().unwrap();
    let held = cap_reg
        .buffer_held_outputs
        .get(&job_id)
        .expect("overflow must be buffered");
    assert_eq!(held.held_stacks, vec![MaterialStack::new("iron_ore", 4)]);

    let settled = state
        .material_ledgers
        .get(&MaterialLedgerId::site(SITE_A))
        .and_then(|m| m.get("iron_ore"))
        .copied()
        .unwrap_or(0);
    assert_eq!(settled, 5);
}

#[test]
fn sanitize_json_strips_hidden_oracle_fields_when_unrevealed() {
    let mut payload = serde_json::json!({
        "unrevealed_subsurface_layer": true,
        "reward_tier": "ancient_salvage_cache",
        "bonus_stacks": [{"kind": "hardware_part", "amount": 5}],
        "reveal_mining_cycles_threshold": 4,
        "surface_yield": 2
    });
    sanitize_json_for_unrevealed_subsurface(&mut payload);
    assert_eq!(payload["unrevealed_subsurface_layer"], true);
    assert_eq!(payload["surface_yield"], 2);
    for key in SUBSURFACE_HIDDEN_ORACLE_FIELDS {
        assert!(payload.get(*key).is_none(), "expected `{key}` stripped");
    }
}

#[test]
fn cross_site_factory_rejection_leaves_site_unrevealed() {
    let mut state = fixture_world_state();
    let mut registry = SubsurfaceDiscoveryRegistryV1 {
        rule_version: SubsurfaceDiscoveryRuleVersionV1::DeterministicSubsurfaceV1 {
            rule_manifest_version: 5,
        },
        ..Default::default()
    };
    registry.slots.insert(
        SITE_A.into(),
        SubsurfaceDiscoverySlotV1 {
            site_id: SITE_A.into(),
            rule_manifest_version: 5,
            reward_tier: SubsurfaceRewardTierV1::RichOrePocket,
            bonus_stacks: vec![MaterialStack::new("iron_ore", 6)],
            reveal_mining_cycles_threshold: 1,
            settled_mining_cycles: 1,
            revealed: false,
            revealed_at_tick: None,
            revealed_trigger: None,
        },
    );
    state.store_subsurface_discovery_registry(&registry);

    let err = state
        .try_reveal_subsurface_pocket(
            SITE_A,
            MINER_B,
            OWNER,
            SubsurfaceDiscoveryTriggerKindV1::CumulativeMiningThreshold,
        )
        .expect_err("cross-site target_factory_id must be rejected");
    assert!(
        format!("{err:?}").contains(SITE_B),
        "error should mention target factory site `{SITE_B}`: {err:?}"
    );

    let reg_after = state.subsurface_discovery_registry().unwrap();
    let slot_after = reg_after.slots.get(SITE_A).unwrap();
    assert!(!slot_after.revealed);
    assert!(reg_after.reveal_receipts.is_empty());

    let site_b_ore = state
        .material_ledgers
        .get(&MaterialLedgerId::site(SITE_B))
        .and_then(|m| m.get("iron_ore"))
        .copied()
        .unwrap_or(0);
    assert_eq!(site_b_ore, 0);
}

#[test]
fn uncapped_settled_miner_output_counts_toward_max_distinct_slots() {
    let mut state = fixture_world_state();
    // Miner already holds uncapped `iron_ore` inside a 1-slot container.
    state
        .material_ledgers
        .entry(MaterialLedgerId::site(SITE_A))
        .or_default()
        .insert("iron_ore".into(), 4);
    state
        .set_factory_output_container_spec(
            MINER_A,
            OutputContainerSpec {
                max_distinct_slots: 1,
                per_kind_capacity: BTreeMap::new(),
            },
        )
        .unwrap();

    let mut registry = SubsurfaceDiscoveryRegistryV1 {
        rule_version: SubsurfaceDiscoveryRuleVersionV1::DeterministicSubsurfaceV1 {
            rule_manifest_version: 6,
        },
        ..Default::default()
    };
    registry.slots.insert(
        SITE_A.into(),
        SubsurfaceDiscoverySlotV1 {
            site_id: SITE_A.into(),
            rule_manifest_version: 6,
            reward_tier: SubsurfaceRewardTierV1::AncientSalvageCache,
            bonus_stacks: vec![MaterialStack::new("hardware_part", 2)],
            reveal_mining_cycles_threshold: 1,
            settled_mining_cycles: 1,
            revealed: false,
            revealed_at_tick: None,
            revealed_trigger: None,
        },
    );
    state.store_subsurface_discovery_registry(&registry);

    let outcome = state
        .try_reveal_subsurface_pocket(
            SITE_A,
            MINER_A,
            OWNER,
            SubsurfaceDiscoveryTriggerKindV1::CumulativeMiningThreshold,
        )
        .unwrap();
    let SubsurfaceDiscoveryOutcomeV1::Revealed(receipt) = outcome else {
        panic!("expected Revealed outcome");
    };
    assert!(receipt.delivered_to_container.is_empty());
    assert_eq!(
        receipt.held_in_output_buffer,
        vec![MaterialStack::new("hardware_part", 2)]
    );
    let job_id = receipt
        .buffer_job_id
        .expect("buffer job id must be recorded for slot overflow");
    let cap_reg = state.capability_backpressure_registry().unwrap();
    let held = cap_reg
        .buffer_held_outputs
        .get(&job_id)
        .expect("hardware_part overflow must be buffered");
    assert_eq!(
        held.held_stacks,
        vec![MaterialStack::new("hardware_part", 2)]
    );
    let delivered_parts = state
        .material_ledgers
        .get(&MaterialLedgerId::site(SITE_A))
        .and_then(|m| m.get("hardware_part"))
        .copied()
        .unwrap_or(0);
    assert_eq!(delivered_parts, 0);
}
