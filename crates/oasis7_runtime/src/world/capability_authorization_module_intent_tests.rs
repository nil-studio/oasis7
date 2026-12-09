use super::*;
use crate::world::capability_authorization_command_stage::ModuleBusinessFailureView;
use crate::world::paged_actions::tests::{
    Pages, bootstrap, limits, owner_world, pages, parent, quota, work,
};
use crate::{PolicyDecisionRecord, PolicyRule, PolicyWhen, World, WorldEventBody};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::ControlPageContext;
use serde_json::json;
use std::collections::BTreeMap;

fn never_cancel() -> bool {
    false
}

fn owner(world: World, pages: &Pages) -> crate::world::paged_actions::PagedActionWorld<Pages> {
    let owner = bootstrap(world, pages);
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut io, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}

#[test]
fn paid_builder_uses_explicit_latest_capability_and_policy_views() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    // The Stage base has no grant and default-denies. The supplied latest
    // capability and policy views must be the only authorization sources.
    let owner = owner(World::new(), &pages);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let backend =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &backend).unwrap();
    let capabilities = BTreeMap::from([(
        "cap.latest".to_string(),
        CapabilityGrant::allow_all("cap.latest"),
    )]);
    let policies = PolicySet::allow_all();
    let params = json!({"payload": [1, 2, 3]});

    let intent = stage
        .build_paid_module_effect_intent(
            &backend,
            &capabilities,
            &policies,
            "module.latest",
            "effect.latest",
            &params,
            "cap.latest",
            1 << 20,
            1 << 20,
        )
        .unwrap_or_else(|_| panic!("construct paid intent"));

    assert_eq!(intent.intent().intent_id, "intent-1");
    assert_eq!(intent.intent().kind, "effect.latest");
    assert_eq!(intent.intent().cap_ref, "cap.latest");
    assert_eq!(
        intent.intent().origin,
        crate::EffectOrigin::Module {
            module_id: "module.latest".into(),
        }
    );
    assert_eq!(stage.effect_allocator().0, 2);
    assert_eq!(stage.events.len(), 1);
    match &stage.events[0].body {
        WorldEventBody::PolicyDecisionRecorded(record) => {
            assert_eq!(record.intent_id, "intent-1");
            assert_eq!(record.effect_kind, "effect.latest");
            assert_eq!(record.cap_ref, "cap.latest");
            assert!(matches!(&record.decision, crate::PolicyDecision::Allow));
        }
        other => panic!("expected policy audit event, got {other:?}"),
    }
    assert!(
        !stage
            .events
            .iter()
            .any(|event| matches!(&event.body, WorldEventBody::EffectQueued(_)))
    );
    assert!(!backend.has_failure());
    backend.with_io(|tx, _, _, ctx| {
        assert!(!ctx.is_poisoned());
        let guard = tx.guard();
        tx.validate_transaction_identity(&guard).unwrap();
    });

    drop(intent);
    drop(stage);
    drop(backend);
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_policy_deny_appends_audit_and_returns_business_without_queue() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut world = World::new();
    world.set_policy(PolicySet::allow_all());
    let owner = owner(world, &pages);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let backend =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &backend).unwrap();
    let capabilities = BTreeMap::from([(
        "cap.latest".to_string(),
        CapabilityGrant::allow_all("cap.latest"),
    )]);
    let policies = PolicySet {
        rules: vec![PolicyRule {
            when: PolicyWhen {
                effect_kind: Some("effect.denied".into()),
                origin_kind: None,
                cap_name: None,
            },
            decision: crate::PolicyDecision::Deny {
                reason: "business policy denial".into(),
            },
        }],
    };

    let result = stage.build_paid_module_effect_intent(
        &backend,
        &capabilities,
        &policies,
        "module",
        "effect.denied",
        &json!({"data": [4, 5]}),
        "cap.latest",
        1 << 20,
        1 << 20,
    );
    let error = match result {
        Err(ModulePreparationFailure::Business(error)) => error,
        Err(ModulePreparationFailure::Fatal(_)) => {
            panic!("policy denial must be business DATA")
        }
        Ok(intent) => {
            drop(intent);
            panic!("policy denial unexpectedly returned an intent")
        }
    };
    assert!(matches!(
        error.world_error(),
        crate::WorldError::PolicyDenied { intent_id, reason }
            if intent_id == "intent-1" && reason == "business policy denial"
    ));
    assert_eq!(stage.effect_allocator().0, 2);
    assert_eq!(stage.events.len(), 1);
    match &stage.events[0].body {
        WorldEventBody::PolicyDecisionRecorded(PolicyDecisionRecord {
            intent_id,
            decision: crate::PolicyDecision::Deny { reason },
            effect_kind,
            cap_ref,
            ..
        }) => {
            assert_eq!(intent_id, "intent-1");
            assert_eq!(reason, "business policy denial");
            assert_eq!(effect_kind, "effect.denied");
            assert_eq!(cap_ref, "cap.latest");
        }
        other => panic!("expected policy deny audit event, got {other:?}"),
    }
    assert!(
        !stage
            .events
            .iter()
            .any(|event| matches!(&event.body, WorldEventBody::EffectQueued(_)))
    );
    assert!(!backend.has_failure());
    backend.with_io(|tx, _, _, ctx| {
        assert!(!ctx.is_poisoned());
        let guard = tx.guard();
        tx.validate_transaction_identity(&guard).unwrap();
    });

    drop(error);
    drop(stage);
    drop(backend);
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
}
