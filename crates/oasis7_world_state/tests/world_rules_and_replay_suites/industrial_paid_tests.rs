use oasis7_agent_api::world_action::MaterialLedgerId;
use oasis7_agent_api::{FactoryModuleSpec, MaterialStack};
use oasis7_world_state::world_rules::industrial::*;
use std::collections::BTreeMap;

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
    for kind in ["factory.assembler.mk1", "factory.smelter.mk1"] {
        let profile = builtin_factory_spec_allocation_profile(kind, factory_id).unwrap();
        let actual = crate::builtin_factory_spec(kind, factory_id).unwrap();
        assert_eq!(actual.factory_id, factory_id);
        // The literal ID and its dynamic replacement coexist at assignment.
        let expected_peak = std::mem::size_of::<FactoryModuleSpec>()
            + kind.len()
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
        assert_eq!(profile.peak_bytes, expected_peak, "{kind}");
        let source_text_bytes = kind.len()
            + actual.display_name.len()
            + actual.tags.iter().map(String::len).sum::<usize>()
            + actual
                .build_cost
                .iter()
                .map(|stack| stack.kind.len())
                .sum::<usize>();
        assert_eq!(profile.work_visits, 18, "{kind}");
        assert_eq!(
            profile.work_bytes,
            (source_text_bytes + 2 * factory_id.len()) as u64,
            "{kind}"
        );
    }
    assert!(builtin_factory_spec_allocation_profile("factory.unknown.mk1", factory_id).is_none());
}

#[test]
fn paid_smelter_catalog_build_holds_exact_peak_and_refuses_before_constructor() {
    use crate::control_page_cbor::{ControlPageContext, ControlPageError};
    use oasis7_formal_protocol::incremental_value::{ValueIoBudget, ValueTreeError};
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
    use oasis7_wasm_abi::CanonicalCborWorkV1;
    use std::cell::Cell;

    const LIMIT: usize = 1 << 16;
    const KIND: &str = "factory.smelter.mk1";
    const ID: &str = "real-smelter-with-a-different-id";
    let profile = builtin_factory_spec_allocation_profile(KIND, ID).unwrap();
    let last_preparation_poll = Cell::new(0);
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Case {
        Exact,
        ByteShort,
        VisitShort,
        WorkByteShort,
        Cancel,
    }
    for case in [
        Case::Exact,
        Case::ByteShort,
        Case::VisitShort,
        Case::WorkByteShort,
        Case::Cancel,
    ] {
        let memory = MemoryBudget::new(LIMIT, 0).unwrap();
        let mut io = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let work = CanonicalCborWorkV1 {
            visits_remaining: profile.work_visits - u64::from(case == Case::VisitShort),
            bytes_remaining: profile.work_bytes - u64::from(case == Case::WorkByteShort),
            max_depth: 32,
            max_map_keys: 16,
            max_key_bytes: 128,
        };
        let polls = Cell::new(0);
        let mut ctx = ControlPageContext::new(&memory, &mut io, work, 1_000, || {
            polls.set(polls.get() + 1);
            let stop = case == Case::Cancel && polls.get() == last_preparation_poll.get();
            if stop {
                assert_eq!(memory.used(), LIMIT, "cancel after reserving the full peak");
            }
            stop
        })
        .unwrap();
        let pressure = memory
            .reserve(
                LIMIT - memory.used() - profile.peak_bytes + usize::from(case == Case::ByteShort),
                MemoryClass::Ordinary,
            )
            .unwrap();
        let baseline = memory.used();
        let mut constructed = false;
        let result = ctx.contribute(|ctx| -> Result<_, ControlPageError> {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(profile.work_visits, profile.work_bytes)?;
            let fee = ctx
                .memory_budget()
                .reserve(profile.peak_bytes, MemoryClass::Ordinary)?;
            // Observe the final paid poll before the real constructor.
            ctx.charge_work(0, 0)?;
            last_preparation_poll.set(polls.get());
            assert_eq!(memory.used(), baseline + profile.peak_bytes);
            constructed = true;
            let value = crate::builtin_factory_spec(KIND, ID).unwrap();
            Ok(fee.retain(value))
        });
        match case {
            Case::Exact => {
                let value = result.unwrap();
                assert!(constructed);
                assert_eq!(value.factory_id, ID);
                assert_eq!(value.reserved_bytes(), profile.peak_bytes);
                assert_eq!(memory.used(), LIMIT);
                drop(value);
            }
            Case::ByteShort => assert!(matches!(
                result,
                Err(ControlPageError::Value(ValueTreeError::Memory(error)))
                    if error.requested == profile.peak_bytes && error.used + error.requested == LIMIT + 1
            )),
            Case::VisitShort | Case::WorkByteShort => {
                let expected = if case == Case::VisitShort {
                    "control consumer visits"
                } else {
                    "control consumer bytes"
                };
                assert!(matches!(result,
                    Err(ControlPageError::Value(ValueTreeError::ResourceLimited(reason)))
                        if reason == expected));
            }
            Case::Cancel => {
                assert!(matches!(
                    result,
                    Err(ControlPageError::Value(ValueTreeError::Cancelled))
                ));
                assert_eq!(polls.get(), last_preparation_poll.get());
            }
        }
        assert_eq!(constructed, case == Case::Exact, "{case:?}");
        assert_eq!(ctx.is_poisoned(), case != Case::Exact, "{case:?}");
        assert_eq!(memory.used(), baseline, "{case:?}");
        drop(pressure);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
