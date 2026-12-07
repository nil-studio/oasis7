use super::*;
use crate::world::capability_authorization_command_stage::ModuleBusinessFailureView;
use crate::world::paged_actions::tests::{
    Pages, bootstrap, limits, owner_world, pages, parent, quota, work,
};
use crate::{PolicyDecisionRecord, PolicyRule, PolicyWhen, World, WorldEventBody};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ControlPageError, EffectIntentParts, EffectOriginParts,
};
use serde_json::json;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    mem::size_of,
    rc::Rc,
};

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
fn paid_builder_rejects_hot_stage_before_allocating_and_poisons_control() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(World::new(), &pages);
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, work(), 1_000_000, never_cancel).unwrap();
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
    let mut stage = TrustedCommandStage::new(owner_world(&owner)).unwrap();
    let before = stage.effect_allocator();

    let result = stage.build_paid_module_effect_intent(
        &backend,
        &BTreeMap::new(),
        &PolicySet::allow_all(),
        "module",
        "effect",
        &json!({}),
        "cap.missing",
        1 << 20,
        1 << 20,
    );
    assert!(matches!(
        result,
        Err(ModulePreparationFailure::Fatal(PagedActionError::Page(
            ControlPageError::Invalid("ordinary module intent Stage is not indexed")
        )))
    ));
    assert_eq!(stage.effect_allocator(), before);
    assert!(stage.events.is_empty());
    backend.with_io(|tx, _, _, ctx| {
        assert!(ctx.is_poisoned());
        assert!(tx.validate_exact_transaction_identity(&tx.guard()).is_err());
    });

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
fn paid_builder_rejects_foreign_same_pool_control_before_allocating() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(World::new(), &pages);
    let cancelled: fn() -> bool = never_cancel;
    let mut io_a = quota();
    let mut ctx_a =
        ControlPageContext::new(&memory, &mut io_a, work(), 1_000_000, cancelled).unwrap();
    let mut io_b = quota();
    let mut ctx_b =
        ControlPageContext::new(&memory, &mut io_b, work(), 1_000_000, cancelled).unwrap();
    let mut tx_a = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut tx_b = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [9; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink_a = pages.clone();
    let mut sink_b = pages.clone();
    let backend_a =
        IndexedCommandControl::new(&mut tx_a, &pages, &mut sink_a, &mut ctx_a, 8192, 1 << 20)
            .unwrap();
    let backend_b =
        IndexedCommandControl::new(&mut tx_b, &pages, &mut sink_b, &mut ctx_b, 8192, 1 << 20)
            .unwrap();
    let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &backend_a).unwrap();
    let before = stage.effect_allocator();

    let result = stage.build_paid_module_effect_intent(
        &backend_b,
        &BTreeMap::new(),
        &PolicySet::allow_all(),
        "module",
        "effect",
        &json!({}),
        "cap.missing",
        1 << 20,
        1 << 20,
    );
    assert!(matches!(
        result,
        Err(ModulePreparationFailure::Fatal(PagedActionError::Page(
            ControlPageError::Invalid("ordinary module intent Stage control mismatch")
        )))
    ));
    assert_eq!(stage.effect_allocator(), before);
    assert!(stage.events.is_empty());
    backend_a.with_io(|tx, _, _, ctx| {
        assert!(!ctx.is_poisoned());
        assert!(tx.validate_exact_transaction_identity(&tx.guard()).is_ok());
    });
    backend_b.with_io(|tx, _, _, ctx| {
        assert!(ctx.is_poisoned());
        assert!(tx.validate_exact_transaction_identity(&tx.guard()).is_err());
    });

    drop(stage);
    drop(backend_b);
    drop(backend_a);
    drop(tx_b);
    drop(tx_a);
    drop(ctx_b);
    drop(ctx_a);
    drop(owner);
    drop(sink_b);
    drop(sink_a);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_business_error_memory_failure_keeps_the_original_budget_cause() {
    let admission_limit = 128 << 20;
    let memory = MemoryBudget::new(admission_limit, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(World::new(), &pages);
    let cap_ref = "cap.missing";
    // Measure the generated owner's exact retained reservation separately.
    // This distinguishes `baseline + intent` from the earlier
    // `baseline + temporary ID + intent` peak during the target call.
    let probe_memory = MemoryBudget::new(admission_limit, 0).unwrap();
    let mut probe_io = quota();
    let mut probe_ctx = ControlPageContext::new(
        &probe_memory,
        &mut probe_io,
        work(),
        1_000_000,
        never_cancel,
    )
    .unwrap();
    let probe_baseline = probe_memory.used();
    let probe_params = json!({});
    let probe_era = None;
    let probe_intent = probe_ctx
        .construct_tick_effect_intent(
            EffectIntentParts {
                birth_era: &probe_era,
                intent_id: "intent-1",
                kind: "effect",
                params: &probe_params,
                cap_ref,
                origin: EffectOriginParts::Module {
                    module_id: "module",
                },
            },
            1 << 20,
        )
        .unwrap();
    let intent_fee_bytes = probe_memory.used() - probe_baseline;
    drop(probe_intent);
    drop(probe_ctx);
    assert_eq!(probe_memory.used(), 0);

    let trigger_at = Rc::new(Cell::new(usize::MAX));
    let blocker = Rc::new(RefCell::new(None::<MemoryReservation>));
    let memory_for_cancel = memory.clone();
    let trigger_for_cancel = trigger_at.clone();
    let blocker_for_cancel = blocker.clone();
    let requested = size_of::<crate::WorldError>() + cap_ref.len();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, move || {
        let used = memory_for_cancel.used();
        let should_reserve =
            used == trigger_for_cancel.get() && blocker_for_cancel.borrow().is_none();
        if should_reserve {
            let remaining = admission_limit - used;
            let reserve = remaining - (requested - 1);
            let fee = memory_for_cancel
                .reserve(reserve, MemoryClass::Ordinary)
                .unwrap();
            blocker_for_cancel.borrow_mut().replace(fee);
        }
        false
    })
    .unwrap();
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
    // Equality waits until the temporary intent-ID reservation has dropped.
    // At this point only the complete intent owner is retained above the Stage
    // baseline.
    trigger_at.set(
        memory
            .used()
            .checked_add(intent_fee_bytes)
            .expect("intent fee threshold"),
    );

    let result = stage.build_paid_module_effect_intent(
        &backend,
        &BTreeMap::new(),
        &PolicySet::allow_all(),
        "module",
        "effect",
        &json!({}),
        cap_ref,
        1 << 20,
        1 << 20,
    );
    let error = match result {
        Err(ModulePreparationFailure::Fatal(error)) => error,
        Err(ModulePreparationFailure::Business(_)) => {
            panic!("error owner unexpectedly fit in the remaining budget")
        }
        Ok(intent) => {
            drop(intent);
            panic!("missing capability unexpectedly produced an intent")
        }
    };
    assert!(blocker.borrow().is_some());
    match error {
        PagedActionError::Execution(
            oasis7_formal_protocol::incremental_execution::ExecutionError::Memory(error),
        ) => {
            assert_eq!(error.requested, requested);
            assert_eq!(error.admission_limit, admission_limit);
            assert_eq!(error.used, admission_limit - requested + 1);
        }
        other => panic!("expected original memory admission cause, got {other:?}"),
    }
    assert!(!backend.has_failure());
    backend.with_io(|tx, _, _, ctx| {
        assert!(ctx.is_poisoned());
        assert!(tx.validate_exact_transaction_identity(&tx.guard()).is_err());
    });

    drop(stage);
    drop(backend);
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(sink);
    drop(pages);
    drop(blocker.borrow_mut().take());
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_builder_allocates_before_capability_business_rejections_without_poison() {
    #[derive(Clone, Copy, Debug)]
    enum Case {
        Missing,
        Expired,
        NotAllowed,
    }

    for case in [Case::Missing, Case::Expired, Case::NotAllowed] {
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let pages = pages(&memory);
        let mut world = World::new();
        world.state.time = 1;
        world.add_capability(CapabilityGrant::allow_all("cap.latest"));
        world.set_policy(PolicySet::allow_all());
        let owner = owner(world, &pages);
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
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
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20)
                .unwrap();
        let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &backend).unwrap();
        let capabilities = match case {
            Case::Missing => BTreeMap::new(),
            Case::Expired => BTreeMap::from([(
                "cap.latest".to_string(),
                CapabilityGrant {
                    name: "cap.latest".into(),
                    effect_kinds: vec!["*".into()],
                    expiry: Some(0),
                },
            )]),
            Case::NotAllowed => BTreeMap::from([(
                "cap.latest".to_string(),
                CapabilityGrant::new("cap.latest", vec!["other.effect".into()]),
            )]),
        };
        let policies = PolicySet::allow_all();
        let result = stage.build_paid_module_effect_intent(
            &backend,
            &capabilities,
            &policies,
            "module",
            "effect.requested",
            &json!({}),
            "cap.latest",
            1 << 20,
            1 << 20,
        );
        let error = match result {
            Err(ModulePreparationFailure::Business(error)) => error,
            Err(ModulePreparationFailure::Fatal(_)) => {
                panic!("capability rejection must be business DATA")
            }
            Ok(intent) => {
                drop(intent);
                panic!("capability rejection unexpectedly returned an intent")
            }
        };
        match (case, error.world_error()) {
            (Case::Missing, crate::WorldError::CapabilityMissing { cap_ref }) => {
                assert_eq!(cap_ref, "cap.latest");
            }
            (Case::Expired, crate::WorldError::CapabilityExpired { cap_ref }) => {
                assert_eq!(cap_ref, "cap.latest");
            }
            (Case::NotAllowed, crate::WorldError::CapabilityNotAllowed { cap_ref, kind }) => {
                assert_eq!(cap_ref, "cap.latest");
                assert_eq!(kind, "effect.requested");
            }
            (case, error) => panic!("unexpected result for {case:?}: {error:?}"),
        }
        assert_eq!(stage.effect_allocator().0, 2);
        assert!(stage.events.is_empty());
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
