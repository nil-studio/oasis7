use super::*;
use oasis7_world_state::MaterialStack;
use oasis7_world_state::subsurface_discovery::{
    M4_SUBSURFACE_DISCOVERY_STATE_KEY, SUBSURFACE_HIDDEN_ORACLE_FIELDS,
    SubsurfaceDiscoveryRegistryV1, SubsurfaceDiscoveryRuleVersionV1, SubsurfaceDiscoverySlotV1,
    SubsurfaceDiscoveryTriggerKindV1, SubsurfaceRewardTierV1,
};

fn project_with_registry(registry: SubsurfaceDiscoveryRegistryV1) -> String {
    let mut agent: Value =
        serde_json::from_str(include_str!("../tests/fixtures/game_read_agent.json")).unwrap();
    let state = json!({
        "module_states": {
            M4_SUBSURFACE_DISCOVERY_STATE_KEY: registry.encode_bytes()
        }
    });
    sanitize_observation_subsurface(&mut agent, Some(&state));
    serde_json::to_string(&decimal_integers(agent)).unwrap()
}

fn registry_with_slot(slot: SubsurfaceDiscoverySlotV1) -> SubsurfaceDiscoveryRegistryV1 {
    let mut reg = SubsurfaceDiscoveryRegistryV1 {
        rule_version: SubsurfaceDiscoveryRuleVersionV1::DeterministicSubsurfaceV1 {
            rule_manifest_version: 1,
        },
        ..Default::default()
    };
    reg.slots.insert(slot.site_id.clone(), slot);
    reg
}

#[test]
fn unrevealed_subsurface_observations_are_byte_identical_and_reveal_exposes_summary() {
    let slot_a = SubsurfaceDiscoverySlotV1 {
        site_id: "site.alpha".into(),
        rule_manifest_version: 1,
        reward_tier: SubsurfaceRewardTierV1::DecoyEmpty,
        bonus_stacks: vec![],
        reveal_mining_cycles_threshold: 2,
        settled_mining_cycles: 0,
        revealed: false,
        revealed_at_tick: None,
        revealed_trigger: None,
    };
    let slot_b = SubsurfaceDiscoverySlotV1 {
        site_id: "site.alpha".into(),
        rule_manifest_version: 1,
        reward_tier: SubsurfaceRewardTierV1::AncientSalvageCache,
        bonus_stacks: vec![MaterialStack::new("hardware_part", 3)],
        reveal_mining_cycles_threshold: 6,
        settled_mining_cycles: 0,
        revealed: false,
        revealed_at_tick: None,
        revealed_trigger: None,
    };
    let body_a = project_with_registry(registry_with_slot(slot_a));
    let body_b = project_with_registry(registry_with_slot(slot_b));
    assert_eq!(
        body_a, body_b,
        "unrevealed observation must be byte-identical"
    );
    for secret in SUBSURFACE_HIDDEN_ORACLE_FIELDS {
        assert!(!body_a.contains(secret), "leaked hidden field `{secret}`");
    }
    let parsed_unrevealed: Value = serde_json::from_str(&body_a).unwrap();
    assert_eq!(
        parsed_unrevealed["subsurface_site_masks"]["site.alpha"]["unrevealed_subsurface_layer"],
        true
    );

    let revealed_slot = SubsurfaceDiscoverySlotV1 {
        site_id: "site.alpha".into(),
        rule_manifest_version: 1,
        reward_tier: SubsurfaceRewardTierV1::RichOrePocket,
        bonus_stacks: vec![MaterialStack::new("iron_ore", 8)],
        reveal_mining_cycles_threshold: 2,
        settled_mining_cycles: 2,
        revealed: true,
        revealed_at_tick: Some(5),
        revealed_trigger: Some(SubsurfaceDiscoveryTriggerKindV1::CumulativeMiningThreshold),
    };
    let parsed_revealed: Value =
        serde_json::from_str(&project_with_registry(registry_with_slot(revealed_slot))).unwrap();
    assert_eq!(
        parsed_revealed["subsurface_site_masks"]["site.alpha"]["unrevealed_subsurface_layer"],
        false
    );
    assert_eq!(
        parsed_revealed["subsurface_site_masks"]["site.alpha"]["revealed_discovery"]["reward_tier"],
        "rich_ore_pocket"
    );
}
