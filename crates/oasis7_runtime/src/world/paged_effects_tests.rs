use super::*;
use crate::world::paged_actions::tests::{
    Pages, bootstrap, limits, no_stop, pages, parent, quota, source_page_charge, work,
};
use std::sync::atomic::Ordering;
#[path = "paged_effects_qualification_tests.rs"]
mod qualification;
fn owner(world: World, p: &Pages) -> PagedActionWorld<Pages> {
    let value = bootstrap(world, p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    value
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, e)| e)
        .unwrap()
}
fn apply<'a>(
    owner: &mut PagedActionWorld<Pages>,
    p: &Pages,
    requests: impl IntoIterator<Item = PagedEffectRequest<'a>>,
) -> ReservedValue<Vec<PagedEffectOutcome>> {
    let base = parent(owner.roots().clone());
    let tick = base.roots.simulation_tick;
    let fence = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [8; 32], p, &p.memory, limits()).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    let prepared = owner
        .prepare_effects(&mut tx, &mut p.clone(), &mut ctx, requests, 1 << 20)
        .unwrap();
    let guard = tx.guard();
    let sealed = tx.seal_with_binding(&guard, &fence, tick).unwrap();
    for n in &sealed.transition().new_nodes {
        p.clone()
            .put_node(
                *blake3::hash(&n.bytes).as_bytes(),
                p.memory
                    .reserve(n.bytes.len(), MemoryClass::Ordinary)
                    .unwrap()
                    .retain(n.bytes.clone()),
            )
            .unwrap();
    }
    prepared
        .qualify(
            sealed.binding(),
            &sealed.transition().record.after,
            &mut ctx,
        )
        .unwrap()
        .install()
}
fn world() -> World {
    let mut world = World::new();
    world
        .capabilities
        .insert("cap".into(), crate::CapabilityGrant::allow_all("cap"));
    world.set_policy(crate::PolicySet::allow_all());
    world
}
#[test]
fn actual_single_world_emit_handoff_matches_hot_journal_and_consensus() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut hot = world();
    hot.runtime_memory_limits.max_inflight_effects = 1;
    let mut cold = owner(hot.clone(), &p);
    let address = std::ptr::from_ref(&*cold.state().world);
    let params = serde_json::json!({"float": 1.5, "nested": [1, "original"]});
    let origin = EffectOrigin::Plan {
        name: "actual".into(),
    };
    let id = hot
        .emit_effect("allowed", params.clone(), "cap", origin.clone())
        .unwrap();
    let expected = hot.take_next_effect().unwrap();
    let out = apply(
        &mut cold,
        &p,
        [
            PagedEffectRequest::Emit {
                kind: "allowed",
                params: &params,
                cap_ref: "cap",
                origin: &origin,
            },
            PagedEffectRequest::Handoff,
        ],
    );
    assert!(matches!(&out[0], PagedEffectOutcome::Queued(value) if value == &id));
    let PagedEffectOutcome::Handoff(Some(value)) = &out[1] else {
        panic!("missing actual handoff");
    };
    assert_eq!(&***value, &expected);
    assert_eq!(std::ptr::from_ref(&*cold.state().world), address);
    assert_eq!(cold.state().world.journal, hot.journal);
    assert_eq!(
        cold.state().world.tick_consensus_records,
        hot.tick_consensus_records
    );
    assert_eq!(cold.state().world.next_event_id, hot.next_event_id);
    assert_eq!(cold.state().world.next_intent_id, hot.next_intent_id);
    assert!(hot.take_next_effect().is_none());
    let out = apply(&mut cold, &p, [PagedEffectRequest::Handoff]);
    assert!(matches!(&out[0], PagedEffectOutcome::Handoff(None)));
    assert_eq!(
        cold.state().world.runtime_backpressure_stats,
        hot.runtime_backpressure_stats
    );
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    let snapshot = cold.snapshot(&mut ctx, 8 << 20).unwrap();
    assert_eq!(&*snapshot, &hot.snapshot());
    assert!(snapshot.reserved_control_bytes() > 0);
    let commitment = cold.commitment_envelope_v2(&mut ctx, 8 << 20).unwrap();
    assert_eq!(
        commitment,
        WorldCommitmentEnvelope::v2_from_snapshot(&hot.snapshot()).unwrap()
    );
}
#[test]
fn policy_denial_then_emit_commits_one_continuous_event_allocator_and_exact_original_hash() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut hot = world();
    hot.set_policy(crate::PolicySet {
        rules: vec![
            crate::PolicyRule {
                when: crate::PolicyWhen {
                    effect_kind: Some("deny".into()),
                    origin_kind: None,
                    cap_name: None,
                },
                decision: PolicyDecision::Deny {
                    reason: "business denial".into(),
                },
            },
            crate::PolicyRule {
                when: crate::PolicyWhen {
                    effect_kind: None,
                    origin_kind: None,
                    cap_name: None,
                },
                decision: PolicyDecision::Allow,
            },
        ],
    });
    let mut cold = owner(hot.clone(), &p);
    let start = hot.journal.events.len();
    let value = serde_json::json!({"a": [1,2,3]});
    let origin = EffectOrigin::System;
    assert!(matches!(
        hot.emit_effect("deny", value.clone(), "cap", origin.clone()),
        Err(WorldError::PolicyDenied { .. })
    ));
    let accepted = hot
        .emit_effect("allowed", value.clone(), "cap", origin.clone())
        .unwrap();
    let outcomes = apply(
        &mut cold,
        &p,
        [
            PagedEffectRequest::Emit {
                kind: "deny",
                params: &value,
                cap_ref: "cap",
                origin: &origin,
            },
            PagedEffectRequest::Emit {
                kind: "allowed",
                params: &value,
                cap_ref: "cap",
                origin: &origin,
            },
        ],
    );
    assert!(
        matches!(&outcomes[0], PagedEffectOutcome::PolicyDenied { reason, .. } if reason == "business denial")
    );
    assert!(matches!(&outcomes[1], PagedEffectOutcome::Queued(id) if id == &accepted));
    assert_eq!(cold.state().world.journal, hot.journal);
    assert_eq!(
        cold.state().world.tick_consensus_records,
        hot.tick_consensus_records
    );
    assert_eq!(cold.state().world.next_intent_id, hot.next_intent_id);
    let metadata = cold.state().effects.unwrap();
    let bytes = serde_cbor::to_vec(&&hot.journal.events[start..]).unwrap();
    assert_eq!(metadata.event_batch_count, 3);
    assert_eq!(&metadata.event_batch_hash, blake3::hash(&bytes).as_bytes());
}
#[test]
fn frame_iterator_panic_and_one_byte_admission_poison_without_install_or_new_source_io() {
    struct PanicRequests;
    impl IntoIterator for PanicRequests {
        type Item = PagedEffectRequest<'static>;
        type IntoIter = std::iter::Empty<Self::Item>;
        fn into_iter(self) -> Self::IntoIter {
            panic!("actual request iterator construction");
        }
    }
    let limit = 256 << 20;
    let memory = MemoryBudget::new(limit, 0).unwrap();
    let p = pages(&memory);
    let mut cold = owner(world(), &p);
    let original = cold.state().world.snapshot();
    let roots = Arc::clone(&cold.state().roots);
    let baseline = memory.used() - source_page_charge(&p);
    for scarce in [false, true] {
        let base = parent(cold.roots().clone());
        let fence = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(base, [8; 32], &p, &memory, limits()).unwrap();
        let mut q = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
        let fill = scarce.then(|| {
            memory
                .reserve(limit - memory.used() - 1, MemoryClass::Ordinary)
                .unwrap()
        });
        let reads = p.reads.load(Ordering::SeqCst);
        if scarce {
            assert!(matches!(
                cold.prepare_effects(&mut tx, &mut p.clone(), &mut ctx, [], 1 << 20),
                Err(PagedActionError::Page(
                    ControlPageError::Value(
                        oasis7_formal_protocol::incremental_value::ValueTreeError::Memory(_)
                    ) | ControlPageError::Execution(ExecutionError::Memory(_))
                ) | PagedActionError::Execution(ExecutionError::Memory(_)))
            ));
            assert_eq!(p.reads.load(Ordering::SeqCst), reads);
        } else {
            let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ =
                    cold.prepare_effects(&mut tx, &mut p.clone(), &mut ctx, PanicRequests, 1 << 20);
            }))
            .expect_err("panic request iterator must unwind");
            assert_eq!(
                panic.downcast_ref::<&str>(),
                Some(&"actual request iterator construction")
            );
        }
        assert!(ctx.is_poisoned());
        let guard = tx.guard();
        assert!(matches!(
            tx.seal(&guard, &fence, 1),
            Err(ExecutionError::Aborted)
        ));
        assert_eq!(cold.state().world.snapshot(), original);
        assert!(Arc::ptr_eq(&cold.state().roots, &roots));
        drop(fill);
        drop(ctx);
        drop(guard);

        assert_eq!(memory.used() - source_page_charge(&p), baseline);
    }
}

#[test]
fn receipt_clone_work_is_debited_before_owning_a_large_status() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let mut world = world();
    world.receipt_signer = None;
    let original = world.snapshot();
    let mut q = quota();
    let mut allowance = work();
    allowance.bytes_remaining = 1024;
    let mut ctx = ControlPageContext::new(&memory, &mut q, allowance, 1000, no_stop).unwrap();
    let mut stage = EffectEventStage::new(&world, &mut ctx, 2).unwrap();
    let baseline = memory.used();
    let receipt = crate::EffectReceipt {
        birth_era: None,
        world: None,
        intent_payload_digest: None,
        intent_id: "intent-1".into(),
        status: "x".repeat(16 << 10),
        payload: serde_json::Value::Null,
        cost_cents: None,
        signature: None,
    };
    let error = stage
        .push_receipt(&world, &receipt, &mut ctx)
        .err()
        .unwrap();
    // Holding a later hashing error must not mask a clone which happened
    // before its work admission. This must fail before acquiring its body fee.
    assert_eq!(
        memory.used(),
        baseline,
        "receipt clone admitted before work: {error:?}"
    );
    assert!(ctx.is_poisoned());
    assert_eq!(world.snapshot(), original);
}

#[test]
fn policy_clone_work_is_debited_before_owning_a_large_denial_reason() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let mut world = world();
    world.set_policy(crate::PolicySet {
        rules: vec![crate::PolicyRule {
            when: crate::PolicyWhen {
                effect_kind: None,
                origin_kind: None,
                cap_name: None,
            },
            decision: PolicyDecision::Deny {
                reason: "r".repeat(16 << 10),
            },
        }],
    });
    let intent = crate::EffectIntent {
        birth_era: None,
        intent_id: "intent-1".into(),
        kind: "kind".into(),
        params: serde_json::Value::Null,
        cap_ref: "cap".into(),
        origin: EffectOrigin::System,
    };
    let mut q = quota();
    let mut allowance = work();
    allowance.bytes_remaining = 1024;
    let mut ctx = ControlPageContext::new(&memory, &mut q, allowance, 1000, no_stop).unwrap();
    ctx.qualify_owned_control_allocations().unwrap();
    let baseline = memory.used();
    let result = policy(&world, &intent, &mut ctx);
    assert!(
        matches!(
            result,
            Err(PagedActionError::Page(ControlPageError::Value(
                oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                    "control consumer bytes"
                )
            )))
        ),
        "policy produced an owned record before clone work admission: {result:?}"
    );
    assert!(ctx.is_poisoned());
    assert_eq!(memory.used(), baseline);
}

#[test]
fn an_already_claimed_world_event_counter_rejects_the_entire_effect_frame() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut cold = owner(world(), &p);
    let original = cold.state().world.snapshot();
    let roots = Arc::clone(&cold.state().roots);
    let base = parent(cold.roots().clone());
    let fence = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [8; 32], &p, &memory, limits()).unwrap();
    tx.claim_world_event_counter().unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    let params = serde_json::Value::Null;
    let origin = EffectOrigin::System;
    let result = cold.prepare_effects(
        &mut tx,
        &mut p.clone(),
        &mut ctx,
        [PagedEffectRequest::Emit {
            kind: "allowed",
            params: &params,
            cap_ref: "cap",
            origin: &origin,
        }],
        1 << 20,
    );
    assert!(
        matches!(
            result,
            Err(PagedActionError::Execution(ExecutionError::Invalid(
                "WorldEvent counter already claimed"
            )))
        ),
        "a second producer reused the World event counter"
    );
    drop(result);
    assert!(ctx.is_poisoned());
    let guard = tx.guard();
    assert!(matches!(
        tx.seal(&guard, &fence, 1),
        Err(ExecutionError::Aborted)
    ));
    assert_eq!(cold.state().world.snapshot(), original);
    assert!(Arc::ptr_eq(&cold.state().roots, &roots));
}

#[test]
fn raw_effects_prewrite_is_rejected_but_registered_reads_and_other_data_are_allowed() {
    use oasis7_formal_protocol::incremental_state::StateNamespaceV1 as Ns;
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let base_world = world();
    for raw_owned in [true, false] {
        let p = pages(&memory);
        let mut cold = owner(base_world.clone(), &p);
        let original = cold.state().world.snapshot();
        let roots = Arc::clone(&cold.state().roots);
        let base = parent(cold.roots().clone());
        let fence = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(base, [8; 32], &p, &memory, limits()).unwrap();
        let schema = tx
            .read(Ns::Effects, b"oasis7.effects.owner.v1")
            .unwrap()
            .unwrap();
        // A real admitted ValueRoot is retained; the allocator schema itself is unchanged.
        tx.write(
            if raw_owned {
                Ns::Effects
            } else {
                Ns::Scheduler
            },
            b"foreign-data-contribution",
            Some(schema),
        )
        .unwrap();
        let mut q = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
        let params = serde_json::Value::Null;
        let origin = EffectOrigin::System;
        let result = cold.prepare_effects(
            &mut tx,
            &mut p.clone(),
            &mut ctx,
            [PagedEffectRequest::Emit {
                kind: "allowed",
                params: &params,
                cap_ref: "cap",
                origin: &origin,
            }],
            1 << 20,
        );
        if raw_owned {
            assert!(
                matches!(
                    result,
                    Err(PagedActionError::Invalid("unvalidated owned DATA prefix"))
                ),
                "raw owned DATA was accepted as an owner-validated prefix"
            );
            drop(result);
            assert!(ctx.is_poisoned());
            let guard = tx.guard();
            assert!(matches!(
                tx.seal(&guard, &fence, 1),
                Err(ExecutionError::Aborted)
            ));
        } else {
            let prepared =
                result.expect("unrelated DATA or unchanged registered reads were rejected");
            assert_eq!(prepared.outcomes().len(), 1);
            drop(prepared);
            assert!(!ctx.is_poisoned());
        }
        assert_eq!(cold.state().world.snapshot(), original);
        assert!(Arc::ptr_eq(&cold.state().roots, &roots));
    }
}

#[test]
fn a_large_missing_capability_is_rejected_before_error_clone_and_world_install() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut cold = owner(world(), &p);
    let original = cold.state().world.snapshot();
    let roots = Arc::clone(&cold.state().roots);
    let base = parent(cold.roots().clone());
    let fence = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [8; 32], &p, &memory, limits()).unwrap();
    let mut q = quota();
    let mut allowance = work();
    allowance.bytes_remaining = 100_000;
    let mut ctx = ControlPageContext::new(&memory, &mut q, allowance, 1_000_000, no_stop).unwrap();
    let cap = "missing".repeat(16 << 10);
    let params = serde_json::Value::Null;
    let origin = EffectOrigin::System;
    let result = cold.prepare_effects(
        &mut tx,
        &mut p.clone(),
        &mut ctx,
        [PagedEffectRequest::Emit {
            kind: "allowed",
            params: &params,
            cap_ref: &cap,
            origin: &origin,
        }],
        1 << 20,
    );
    assert!(
        matches!(result, Err(PagedActionError::Page(_))),
        "lookup exceeded work before constructing a capability error"
    );
    drop(result);
    assert!(ctx.is_poisoned());
    let guard = tx.guard();
    assert!(matches!(
        tx.seal(&guard, &fence, 1),
        Err(ExecutionError::Aborted)
    ));
    assert_eq!(cold.state().world.snapshot(), original);
    assert!(Arc::ptr_eq(&cold.state().roots, &roots));
    drop(ctx);
    let mut q = quota();
    let mut allowance = work();
    allowance.bytes_remaining = 0;
    let mut ctx = ControlPageContext::new(&memory, &mut q, allowance, 100, no_stop).unwrap();
    let baseline = memory.used();
    let cloned = std::cell::Cell::new(false);
    let result = paid_world_error(&mut ctx, cap.len(), || {
        cloned.set(true);
        WorldError::CapabilityMissing {
            cap_ref: cap.clone(),
        }
    });
    assert!(matches!(
        result,
        Err(PagedActionError::Page(ControlPageError::Value(
            oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                "control consumer bytes"
            )
        )))
    ));
    assert!(!cloned.get());
    assert!(ctx.is_poisoned());
    assert_eq!(memory.used(), baseline);
}

#[test]
fn actions_reject_owned_prewrite_without_rejecting_unrelated_scheduler_data() {
    use oasis7_formal_protocol::incremental_state::StateNamespaceV1 as Ns;
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let base_world = world();
    for raw_owned in [true, false] {
        let p = pages(&memory);
        let mut cold = bootstrap(base_world.clone(), &p);
        let original = cold.state().world.snapshot();
        let roots = Arc::clone(&cold.state().roots);
        let base = parent(cold.roots().clone());
        let fence = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(base, [8; 32], &p, &memory, limits()).unwrap();
        let schema = tx
            .read(Ns::Scheduler, b"oasis7.actions.owner.v1")
            .unwrap()
            .unwrap();
        tx.write(
            Ns::Scheduler,
            if raw_owned {
                b"oasis7.actions.identity.v1\0unvalidated"
            } else {
                b"other-scheduler-data"
            },
            Some(schema),
        )
        .unwrap();
        let mut q = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
        let result = cold.prepare(
            &mut tx,
            &mut p.clone(),
            &mut ctx,
            [PagedActionRequest::ConsumeFront],
            1 << 20,
        );
        if raw_owned {
            assert!(
                matches!(
                    result,
                    Err(PagedActionError::Invalid("unvalidated owned DATA prefix"))
                ),
                "Actions accepted raw owner index writes"
            );
            drop(result);
            assert!(ctx.is_poisoned());
            let guard = tx.guard();
            assert!(matches!(
                tx.seal(&guard, &fence, 1),
                Err(ExecutionError::Aborted)
            ));
        } else {
            let prepared = result.expect("unrelated Scheduler DATA was rejected");
            drop(prepared);
            assert!(!ctx.is_poisoned());
        }
        assert_eq!(cold.state().world.snapshot(), original);
        assert!(Arc::ptr_eq(&cold.state().roots, &roots));
    }
}

#[test]
fn combined_snapshot_rejects_a_different_root_or_pool_without_leaking_output_fees() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let other_memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let base_world = world();
    for foreign_pool in [false, true] {
        let p = pages(&memory);
        let other = pages(if foreign_pool { &other_memory } else { &memory });
        let seed = base_world.clone();
        let left = owner(seed.clone(), &p);
        let mut different = seed;
        if !foreign_pool {
            different.next_intent_id = 7;
        }
        let right = owner(different, &other);
        let baseline = memory.used();
        let other_baseline = other_memory.used();
        let mut q = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
        let mut right_q = quota();
        let mut right_ctx = ControlPageContext::new(
            if foreign_pool { &other_memory } else { &memory },
            &mut right_q,
            work(),
            1_000_000,
            || false,
        )
        .unwrap();
        let left_root = ctx.root_digest(&left.state().roots).unwrap();
        let right_root = right_ctx.root_digest(&right.state().roots).unwrap();
        assert_eq!(
            left_root == right_root,
            foreign_pool,
            "pool isolation must be tested with identical roots, root isolation in the same pool"
        );
        let snapshot = left.snapshot(&mut ctx, 8 << 20).unwrap();
        let view = SnapshotView::new_bounded(
            Arc::clone(&right.state().roots),
            Arc::clone(&right.state().source),
            &mut right_ctx,
        )
        .unwrap();
        let effects = view
            .indexed_effect_snapshot(&mut right_ctx, 8 << 20)
            .unwrap();
        let expected_reason = if foreign_pool {
            "reservation pools differ"
        } else {
            "mixed snapshot RootSet"
        };
        assert!(matches!(
            snapshot.with_effects(effects),
            Err(ControlPageError::Invalid(reason)) if reason == expected_reason
        ));
        drop(view);
        drop(right_ctx);
        drop(ctx);
        assert_eq!(memory.used(), baseline);
        assert_eq!(other_memory.used(), other_baseline);
    }
}

fn cross_enabled_control_domain_prewrite(effects_entry: bool) {
    use oasis7_formal_protocol::incremental_state::StateNamespaceV1 as Ns;
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let base_world = world();
    for raw_owned in [false, true] {
        let p = pages(&memory);
        let seed = base_world.clone();
        let mut cold = owner(seed.clone(), &p);
        let mut other = seed;
        if effects_entry {
            other.next_action_id = 17;
        } else {
            other.next_intent_id = 23;
        }
        let other = owner(other, &p);
        let (ns, schema): (_, &[u8]) = if effects_entry {
            (Ns::Scheduler, b"oasis7.actions.owner.v1")
        } else {
            (Ns::Effects, b"oasis7.effects.owner.v1")
        };
        let mut other_tx = ExecutionTransaction::begin(
            parent(other.roots().clone()),
            [9; 32],
            &p,
            &memory,
            limits(),
        )
        .unwrap();
        let replacement = other_tx.read(ns, schema).unwrap().unwrap();
        drop(other_tx);
        let original = cold.state().world.snapshot();
        let roots = Arc::clone(&cold.state().roots);
        let base = parent(cold.roots().clone());
        let fence = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(base, [8; 32], &p, &memory, limits()).unwrap();
        tx.read(ns, schema).unwrap(); // Unchanged registered reads remain legal.
        tx.write(
            if raw_owned { ns } else { Ns::Scheduler },
            if raw_owned {
                schema
            } else {
                b"unrelated-data-contribution"
            },
            Some(replacement),
        )
        .unwrap();
        let mut q = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
        let error = if effects_entry {
            cold.prepare_effects(
                &mut tx,
                &mut p.clone(),
                &mut ctx,
                [PagedEffectRequest::Handoff],
                1 << 20,
            )
            .err()
        } else {
            cold.prepare(
                &mut tx,
                &mut p.clone(),
                &mut ctx,
                [PagedActionRequest::ConsumeFront],
                1 << 20,
            )
            .err()
        };
        if raw_owned {
            assert!(
                matches!(
                    error,
                    Some(PagedActionError::Invalid("unvalidated owned DATA prefix"))
                ),
                "effects_entry={effects_entry}: all enabled owner domains must share admission: {error:?}"
            );
            assert!(ctx.is_poisoned());
            let guard = tx.guard();
            assert!(matches!(
                tx.seal(&guard, &fence, 1),
                Err(ExecutionError::Aborted)
            ));
        } else {
            assert!(
                error.is_none(),
                "effects_entry={effects_entry}: unrelated DATA must succeed: {error:?}"
            );
            assert!(!ctx.is_poisoned());
        }
        assert_eq!(cold.state().world.snapshot(), original);
        assert!(Arc::ptr_eq(&cold.state().roots, &roots));
    }
}

#[test]
fn effects_frame_rejects_raw_actions_in_the_same_world() {
    cross_enabled_control_domain_prewrite(true);
}
#[test]
fn actions_frame_rejects_raw_effects_in_the_same_world() {
    cross_enabled_control_domain_prewrite(false);
}
