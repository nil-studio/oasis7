//! #11604: use the same signed factory-wear plan on either side of the
//! version registry. A readable plan and an approved manifest alone cannot
//! authorize execution. Neither path can fall back to native FIFO handling.
use super::*;
use crate::world::GovernedRuleBindingError;
use oasis7_wasm_abi::rule_plan::{RULE_PLAN_V1_EXECUTION_SPEC, RULE_PLAN_V2_EXECUTION_SPEC};

#[test]
fn signed_v2_carrier_fails_at_registry_for_history_and_checkpoint() {
    let dir = temp_distfs_dir("v2_signed_resolution");
    hydrate_rule_factory_wear_v0_1_0_to_distfs(&dir).unwrap();
    let base = World::new();
    let v1 = GovernedFactoryWearFixture::build_from_distfs(&base, &dir, 8, 4, 1);
    let v2 = GovernedFactoryWearFixture::build_for_execution_spec(
        &base,
        &dir,
        8,
        4,
        1,
        &RULE_PLAN_V2_EXECUTION_SPEC,
    );
    let reference = |fx: &GovernedFactoryWearFixture, field: &str| {
        fx.world_at(1)
            .manifest()
            .content
            .get(field)
            .expect("applied plan reference")
            .clone()
    };
    assert_eq!(
        reference(&v1, RULE_PLAN_V1_EXECUTION_SPEC.manifest_field),
        reference(&v2, RULE_PLAN_V2_EXECUTION_SPEC.manifest_field),
    );
    assert_ne!(v1.h1.activation_id, v2.h1.activation_id);
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    for checkpoint in [false, true] {
        let binding = v1.resolve_binding_at(&memory, 1, 1, checkpoint).unwrap();
        let ActiveRuleBinding::GovernedPlan(plan) = binding else {
            panic!("V1 must mint a verified token");
        };
        assert_eq!(plan.spec(), &RULE_PLAN_V1_EXECUTION_SPEC);
        assert_eq!(plan.activation_id(), v1.h1.activation_id);
        assert_eq!(memory.used(), plan.reserved_bytes());
        drop(plan);
        assert_eq!(memory.used(), 0);

        // Use the real registry even for the compacted anchor. A different
        // rejection (or success) means the integration boundary has moved.
        assert!(matches!(
            v2.resolve_binding_at(&memory, 1, 1, checkpoint),
            Err(GovernedRuleBindingError::ActivationEvidence(
                "unsupported plan reader"
            ))
        ));
        assert!(v2.world_at(1).active_rule_binding().is_none());
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn signed_v2_carrier_rejects_v1_token_without_consuming_fifo() {
    with_installed_worker(|memory, worker_file| {
        let dir = temp_distfs_dir("v2_nonempty_fifo");
        hydrate_rule_factory_wear_v0_1_0_to_distfs(&dir).unwrap();
        let base = build_cutover_base_world();
        let v1 = GovernedFactoryWearFixture::build_from_distfs(&base, &dir, 8, 4, 1);
        let v2 = GovernedFactoryWearFixture::build_for_execution_spec(
            &base,
            &dir,
            8,
            4,
            1,
            &RULE_PLAN_V2_EXECUTION_SPEC,
        );
        let mut hot = v2.world_at(1).clone();
        assert!(!hot.pending_actions.is_empty());
        let before = hot.snapshot();
        let journal = hot.journal().clone();
        assert!(matches!(
            hot.set_active_rule_binding(v1.mint_binding_at(memory, 1, 1)),
            Err(WorldError::GovernancePolicyInvalid { .. })
        ));
        assert!(hot.active_rule_binding().is_none());
        let mut sandbox = CountingSandbox::new();
        assert!(matches!(
            hot.step_with_modules(&mut sandbox),
            Err(WorldError::GovernancePolicyInvalid { .. })
        ));
        assert_eq!(sandbox.rule_plan_calls, 0);
        assert_eq!(hot.snapshot(), before);
        assert_eq!(hot.pending_actions, v2.world_at(1).pending_actions);
        assert_eq!(hot.journal(), &journal);

        let mut paged = v2.world_at(1).clone();
        paged.journal.events.clear();
        paged.next_event_id = 41;
        let (mut owner, pages) = bootstrap_paged_owner(paged, memory);
        let stale = v1.mint_binding_at(owner.memory_budget(), 1, 1);
        assert!(matches!(
            owner.set_active_rule_binding(stale),
            Err(crate::PagedActionError::Invalid(
                "ActiveRuleBinding manifest validation failed"
            ))
        ));
        assert!(owner.active_rule_binding().is_none());
        assert_missing_before_fifo(&owner, &pages, worker_file);
    });
}
