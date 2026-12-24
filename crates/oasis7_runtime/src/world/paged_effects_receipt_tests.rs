use super::*;
use crate::world::paged_actions::tests::{Pages, bootstrap, limits, pages, parent, quota, work};
use serde_json::json;

fn fixture(linked: bool, second_audit: bool) -> (World, Vec<crate::EffectReceipt>) {
    let mut world = World::new();
    world
        .capabilities
        .insert("cap".into(), crate::CapabilityGrant::allow_all("cap"));
    world.set_policy(crate::PolicySet::allow_all());
    world.set_receipt_signer(crate::ReceiptSigner::hmac_sha256(b"cold-receipt-prefix"));
    let mut receipts = Vec::new();
    for i in 0..3 {
        let id = world
            .emit_effect(
                "test",
                json!({"nested":[i,{"value":"x".repeat(512)}]}),
                "cap",
                crate::EffectOrigin::System,
            )
            .unwrap();
        receipts.push(crate::EffectReceipt {
            birth_era: None,
            world: None,
            intent_payload_digest: None,
            intent_id: id,
            status: "ok".into(),
            payload: json!({"done":i}),
            cost_cents: Some(1),
            signature: None,
        });
    }
    if linked {
        for (i, receipt) in receipts.iter().take(2).enumerate() {
            let audit_id = if second_audit && i == 1 {
                "other"
            } else {
                "audit"
            };
            world.capability_authorization_receipts.entry(audit_id.into()).or_insert_with(|| serde_json::from_value(json!({
                "receipt_id":audit_id,"subject":{"owned":["body"]},"audience":{},"scope_hash":"scope","decision":"accepted",
                "world_head_before":1,"branch_id":"main","finality_epoch":0,"finality_status":"final","state_hash_before":"state",
                "canonical_request_hash":"request","canonical_result_hash":"result"
            })).unwrap());
            world.capability_effect_receipt_links.insert(
                receipt.intent_id.clone(),
                crate::CapabilityEffectReceiptLink {
                    authorization_receipt_id: audit_id.into(),
                },
            );
        }
        world.refresh_capability_authorization_root().unwrap();
    }
    (world, receipts)
}
fn owner(world: World, p: &Pages) -> PagedActionWorld<Pages> {
    let value = bootstrap(world, p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, || false).unwrap();
    value
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, e)| e)
        .unwrap()
}
fn apply(
    owner: &mut PagedActionWorld<Pages>,
    p: &Pages,
    receipts: &[crate::EffectReceipt],
) -> ReservedValue<Vec<PagedEffectOutcome>> {
    let base = parent(owner.roots().clone());
    let tick = base.roots.simulation_tick;
    let fence = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [8; 32], p, &p.memory, limits()).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, || false).unwrap();
    let prepared = owner
        .prepare_effects(
            &mut tx,
            &mut p.clone(),
            &mut ctx,
            receipts.iter().map(PagedEffectRequest::Receipt),
            1 << 20,
        )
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
#[test]
fn paid_receipt_batch_matches_hot_signed_closure_prefix_and_multiple_audits() {
    for (linked, second, alias) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        let (mut hot, mut receipts) = fixture(linked, second);
        if linked && !second && !alias {
            let audit = hot
                .capability_authorization_receipts
                .get_mut("audit")
                .unwrap();
            audit.committed_effect_receipt_id = Some("historical-first-".repeat(1024));
            audit.committed_effect_receipt_ids = (0..128)
                .map(|i| format!("{}-{i:04}", "shared-prefix-".repeat(64)))
                .collect();
            hot.refresh_capability_authorization_root().unwrap();
        }
        if alias {
            hot.capability_authorization_receipts
                .get_mut("audit")
                .unwrap()
                .receipt_id = "renamed".into();
            hot.refresh_capability_authorization_root().unwrap();
            hot = World::from_snapshot(hot.snapshot(), hot.journal.clone()).unwrap();
            hot.set_receipt_signer(crate::ReceiptSigner::hmac_sha256(b"cold-receipt-prefix"));
        }
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let mut cold = owner(hot.clone(), &p);
        let address = std::ptr::from_ref(&*cold.state().world);
        let expected_ids: Vec<_> = receipts
            .iter_mut()
            .map(|receipt| {
                let id = hot.ingest_receipt(receipt.clone()).unwrap();
                let crate::WorldEventBody::ReceiptAppended(signed) =
                    &hot.journal.events.last().unwrap().body
                else {
                    panic!("receipt tail")
                };
                *receipt = signed.clone();
                id
            })
            .collect();
        let outcomes = apply(&mut cold, &p, &receipts);
        assert_eq!(outcomes.len(), expected_ids.len());
        for (outcome, id) in outcomes.iter().zip(expected_ids) {
            assert!(matches!(outcome,PagedEffectOutcome::Receipt(actual) if *actual==id));
        }
        assert_eq!(address, std::ptr::from_ref(&*cold.state().world));
        assert_eq!(cold.state().world.journal, hot.journal);
        assert_eq!(
            cold.state().world.tick_consensus_records,
            hot.tick_consensus_records
        );
        assert_eq!(cold.state().world.next_event_id, hot.next_event_id);
        assert_eq!(
            cold.state().world.capability_authorization_receipts,
            hot.capability_authorization_receipts
        );
        assert_eq!(
            cold.state().world.capability_authorization_root,
            hot.capability_authorization_root
        );
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, || false).unwrap();
        let view = SnapshotView::new_bounded(
            cold.state().roots.clone(),
            cold.state().source.clone(),
            &mut ctx,
        )
        .unwrap();
        let dto = view.indexed_effect_snapshot(&mut ctx, 1 << 20).unwrap();
        assert!(dto.pending().is_empty());
        assert!(dto.inflight().is_empty());
        assert!(dto.links().is_empty());
        drop((dto, view));
        drop(ctx);
        drop((outcomes, cold, p));
        assert_eq!(memory.used(), 0);
    }
}
#[test]
fn receipt_rejections_leave_world_and_ledger_uninstalled() {
    let (base_hot, base_receipts) = fixture(true, false);
    for mode in 0..5 {
        let (hot, mut receipts) = (base_hot.clone(), base_receipts.clone());
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let mut cold = owner(hot, &p);
        match mode {
            0 => receipts[0].intent_id = "missing".into(),
            1 => {
                cold.state_mut()
                    .world
                    .capability_authorization_receipts
                    .clear();
            }
            2 => receipts[0].intent_payload_digest = Some("unexpected".into()),
            3 => {
                receipts[0].signature = Some(crate::ReceiptSignature {
                    algorithm: crate::SignatureAlgorithm::HmacSha256,
                    signature_hex: "00".repeat(32),
                    signer_node_id: None,
                    threshold: None,
                    participants: Vec::new(),
                    consensus_height: None,
                    receipts_root: None,
                    participant_signatures: Vec::new(),
                });
            }
            _ => cold.state_mut().world.tick_consensus_authority_source = String::new(),
        }
        let before = cold.state().world.snapshot();
        let roots = cold.state().roots.clone();
        let base = parent(cold.roots().clone());
        let tick = base.roots.simulation_tick;
        let fence = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(base, [9; 32], &p, &p.memory, limits()).unwrap();
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, || false).unwrap();
        let result = cold.prepare_effects(
            &mut tx,
            &mut p.clone(),
            &mut ctx,
            [PagedEffectRequest::Receipt(&receipts[0])],
            1 << 20,
        );
        if mode == 4 {
            let prepared = result.unwrap();
            let guard = tx.guard();
            let sealed = tx.seal_with_binding(&guard, &fence, tick).unwrap();
            assert_paged_effects_receipt_err(
                &prepared.qualify(
                    sealed.binding(),
                    &sealed.transition().record.after,
                    &mut ctx,
                ),
                "prepared .qualify( sealed.binding(), &sealed.transition().record.afte...",
            );
        } else {
            assert_paged_effects_receipt_err(&result, "result");
        }
        assert_eq!(cold.state().world.snapshot(), before);
        assert_eq!(&**cold.state().roots, &**roots);
        assert!(cold.state().receipt_allocations.slots.is_empty());
    }
}

#[test]
fn hot_restored_matching_root_accepts_audit_key_distinct_from_record_id() {
    let (mut world, receipts) = fixture(true, false);
    world
        .capability_authorization_receipts
        .get_mut("audit")
        .unwrap()
        .receipt_id = "renamed".into();
    world.refresh_capability_authorization_root().unwrap();
    let snapshot = world.snapshot();
    let original = snapshot.capability_authorization_receipts["audit"].clone();
    let mut restored = World::from_snapshot(snapshot, world.journal.clone()).unwrap();
    restored.ingest_receipt(receipts[0].clone()).unwrap();
    let inserted = &restored.capability_authorization_receipts["audit"];
    assert_eq!(inserted.receipt_id, original.receipt_id);
    assert!(
        !restored
            .capability_authorization_receipts
            .contains_key("renamed")
    );
    assert_eq!(
        inserted.committed_effect_receipt_id.as_deref(),
        Some(receipts[0].intent_id.as_str())
    );
    assert!(
        inserted
            .committed_effect_receipt_ids
            .contains(&receipts[0].intent_id)
    );
    assert_eq!(restored.capability_authorization_receipts.len(), 1);
}

#[test]
fn restored_audit_alias_direct_ingest_and_actual_journal_replay_agree() {
    let (mut world, receipts) = fixture(true, false);
    world
        .capability_authorization_receipts
        .get_mut("audit")
        .unwrap()
        .receipt_id = "renamed".into();
    world.refresh_capability_authorization_root().unwrap();
    let checkpoint = world.snapshot();
    world.ingest_receipt(receipts[0].clone()).unwrap();
    let replay = World::from_snapshot(checkpoint, world.journal.clone())
        .expect("actual receipt tail replay");
    assert_eq!(
        replay.capability_authorization_receipts,
        world.capability_authorization_receipts
    );
    assert_eq!(
        replay.capability_authorization_root,
        world.capability_authorization_root
    );
}

#[test]
fn partial_receipt_batch_resource_and_unknown_durability_never_install() {
    let (base_hot, base_receipts) = fixture(true, false);
    for mode in 0..3 {
        let (hot, mut receipts) = (base_hot.clone(), base_receipts.clone());
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let mut cold = owner(hot, &p);
        let before = cold.state().world.snapshot();
        let roots = cold.state().roots.clone();
        let base = parent(cold.roots().clone());
        let tick = base.roots.simulation_tick;
        let fence = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(base, [11; 32], &p, &p.memory, limits()).unwrap();
        let mut q = quota();
        let mut w = work();
        if mode == 0 {
            w.visits_remaining = 0;
        }
        let mut ctx = ControlPageContext::new(&p.memory, &mut q, w, 1_000_000, || false).unwrap();
        if mode == 1 {
            receipts[1].intent_id = "second-original-missing".into();
        }
        let prepared = cold.prepare_effects(
            &mut tx,
            &mut p.clone(),
            &mut ctx,
            receipts.iter().take(2).map(PagedEffectRequest::Receipt),
            1 << 20,
        );
        if mode < 2 {
            assert_paged_effects_receipt_err(&prepared, "prepared");
            drop(prepared);
            assert!(ctx.is_poisoned());
            drop(tx);
        } else {
            let prepared = prepared.unwrap();
            let guard = tx.guard();
            let sealed = tx.seal_with_binding(&guard, &fence, tick).unwrap();
            let ready = prepared
                .qualify(
                    sealed.binding(),
                    &sealed.transition().record.after,
                    &mut ctx,
                )
                .unwrap();
            // The durable caller has no confirmed commit: discard Ready, never
            // invoke install. Ready is not a WAL/ACK qualification by itself.
            drop(ready);
        }
        assert_eq!(cold.state().world.snapshot(), before);
        assert_eq!(&**cold.state().roots, &**roots);
        assert!(cold.state().receipt_allocations.slots.is_empty());
        drop(ctx);
        drop((roots, cold, p));
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn ordinary_profile_some_birth_without_qualified_world_stays_rejected() {
    let (mut hot, mut receipts) = fixture(false, false);
    hot.pending_effects.front_mut().unwrap().birth_era = Some(7);
    receipts[0].birth_era = Some(7);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut cold = owner(hot, &p);
    let before = cold.state().world.snapshot();
    let base = parent(cold.roots().clone());
    let mut tx = ExecutionTransaction::begin(base, [12; 32], &p, &p.memory, limits()).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, || false).unwrap();
    let error = match cold.prepare_effects(
        &mut tx,
        &mut p.clone(),
        &mut ctx,
        [PagedEffectRequest::Receipt(&receipts[0])],
        1 << 20,
    ) {
        Ok(_) => panic!("ordinary profile must not fabricate formal scope"),
        Err(error) => error,
    };
    assert!(matches!(
        error,
        PagedActionError::Effects(PagedEffectFailure(StageError::PaidWorld {
            error: WorldError::ResourceBalanceInvalid { .. },
            ..
        }))
    ));
    assert_eq!(cold.state().world.snapshot(), before);
}

fn assert_paged_effects_receipt_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
