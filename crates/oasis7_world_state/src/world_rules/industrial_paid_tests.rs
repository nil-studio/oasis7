use super::*;
use oasis7_agent_api::world_action::MaterialLedgerId;
use oasis7_wasm_abi::{FactoryModuleSpec, MaterialStack};

fn quote(world_binding: Option<&str>) -> AgentManufacturingQuoteV1 {
    AgentManufacturingQuoteV1 {
        policy_version: 1,
        world_binding: world_binding.map(str::to_owned),
        recipe_id: "recipe.assembler.agent_mk1".into(),
        owner_id: "owner".into(),
        owner_player_id: "player".into(),
        owner_source_id: "starter_claim:owner:0".into(),
        factory_id: "factory.assembler.mk1".into(),
        quoted_at: 7,
        expires_at: 12,
        quote_digest: "digest-is-omitted-from-its-own-preimage".into(),
        dependency_digest: "dependency".into(),
        delivery_location_id: "site-a".into(),
        inputs: BTreeMap::from([("iron_ingot".into(), 8)]),
        input_ledger: MaterialLedgerId::agent("owner"),
        electricity: 48,
        claim_cost: crate::AgentClaimCostQuote {
            reputation_tier: 1,
            claim_cap: 2,
            slot_index: 2,
            activation_fee_amount: 150,
            activation_fee_burn_amount: 75,
            activation_fee_treasury_amount: 75,
            claim_bond_amount: 300,
            upkeep_per_epoch: 38,
            release_cooldown_epochs: 3,
            grace_epochs: 2,
            idle_warning_epochs: 7,
            forced_idle_reclaim_epochs: 10,
            forced_reclaim_penalty_bps: 2_000,
        },
        upfront_liquid: 488,
        liquid_after_reservation: 0,
        electricity_after_reservation: 0,
        maintenance_per_tick: 1,
    }
}

#[test]
fn borrowed_quote_digest_view_matches_independent_original_clone_preimage() {
    for binding in [None, Some("world-rule-binding")] {
        let source = quote(binding);
        let mut original = source.clone();
        original.quote_digest.clear();
        let expected = serde_json::to_vec(&original).expect("original quote preimage");
        let actual = serde_json::to_vec(&AgentManufacturingQuoteDigestView::new(&source))
            .expect("borrowed quote preimage");
        assert_eq!(actual, expected);
    }
}

#[test]
fn factory_constructor_profile_covers_the_real_catalog_temporary_peak() {
    let factory_id = "factory-id-with-a-dynamic-suffix";
    let profile = builtin_factory_spec_allocation_profile("factory.assembler.mk1", factory_id)
        .expect("assembler catalog profile");
    let actual = crate::builtin_factory_spec("factory.assembler.mk1", factory_id)
        .expect("canonical assembler");
    // The original constructor first owns its literal ID and later creates a
    // replacement before assigning it. Include both at the assignment peak.
    let expected_peak = std::mem::size_of::<FactoryModuleSpec>()
        + "factory.assembler.mk1".len()
        + actual.factory_id.capacity()
        + actual.display_name.capacity()
        + actual.tags.capacity() * std::mem::size_of::<String>()
        + actual.tags.iter().map(String::capacity).sum::<usize>()
        + actual.build_cost.capacity() * std::mem::size_of::<MaterialStack>()
        + actual
            .build_cost
            .iter()
            .map(|stack| stack.kind.capacity())
            .sum::<usize>();
    assert_eq!(profile.peak_bytes, expected_peak);
    assert!(profile.work_visits > 0);
    assert!(profile.work_bytes >= u64::try_from(factory_id.len() * 2).unwrap());
    assert!(builtin_factory_spec_allocation_profile("factory.smelter.mk1", factory_id).is_none());
}
