use super::*;
use crate::control_page_cbor::tests::{Pages, parent};
use oasis7_formal_protocol::incremental_execution::TransactionLimits;
use std::collections::BTreeMap;
fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 10_000_000,
        read_bytes_remaining: 64 << 30,
        write_bytes_remaining: 64 << 30,
    }
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 1_000_000_000,
        bytes_remaining: 64 << 30,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 64 << 10,
    }
}
fn seed(p: &Pages) -> RootSetV1 {
    let mut intents = crate::control_page_cbor::tests::effects(4, 32);
    intents[0].intent_id = "ordinary".into();
    intents[0].birth_era = None;
    intents[1].intent_id = "effect:v2:7:raw-legacy".into();
    intents[1].birth_era = None;
    intents[2].intent_id = "same".into();
    intents[2].birth_era = Some(7);
    intents[3].intent_id = "same".into();
    intents[3].birth_era = Some(8);
    let mut inflight = BTreeMap::new();
    let mut scoped = intents[2].clone();
    scoped.intent_id = "flight".into();
    scoped.birth_era = Some(9);
    inflight.insert(scoped.identity_key(), scoped);
    let metadata = EffectOwnerMetadata {
        next_id: 10,
        era: 0,
        pending_evicted: 0,
        inflight_evicted: 0,
        dispatch_blocked: 0,
        next_event_id: 1,
        next_event_era: 0,
        event_batch_count: 0,
        event_batch_hash: [0; 32],
    };
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 100_000, || false).unwrap();
    (*bootstrap_indexed_effects(
        &RootSetV1::empty("command-reference".into(), [7; 32]).unwrap(),
        EffectBootstrapView {
            pending: &intents,
            inflight: &inflight,
            links: &BTreeMap::new(),
        },
        metadata,
        p,
        &mut p.clone(),
        &mut ctx,
    )
    .unwrap())
    .clone()
}
fn limits() -> TransactionLimits {
    TransactionLimits {
        max_reads: 4096,
        max_writes: 1024,
        max_facts: 8,
        max_pending_node_bytes: 16 << 20,
    }
}
#[test]
fn command_reference_queries_actual_pending_inflight_scoped_and_current_prefix() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = Pages::new(&memory);
    let roots = seed(&p);
    let mut tx =
        ExecutionTransaction::begin(parent(roots), [9; 32], &p, &memory, limits()).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 100_000, || false).unwrap();
    for (query, expected) in [
        ("ordinary", true),
        ("missing", false),
        ("effect:v2:7:raw-legacy", true),
        ("effect:v2:7:same", true),
        ("effect:v2:8:same", true),
        ("effect:v2:9:same", false),
        ("effect:v2:9:flight", true),
        ("effect:v2:8:flight", false),
        ("effect:v2:07:same", false),
    ] {
        assert_eq!(
            contains_indexed_effect_reference(
                &mut tx,
                &p,
                &mut p.clone(),
                &mut ctx,
                query,
                1 << 20
            )
            .unwrap(),
            expected,
            "{query}"
        );
    }
    let mut next = crate::control_page_cbor::tests::effects(1, 8)
        .pop_front()
        .unwrap();
    next.intent_id = "appended-now".into();
    next.birth_era = None;
    assert!(matches!(
        append_indexed_effect(&mut tx, &p, &mut p.clone(), &mut ctx, &next, 8192, 1 << 20).unwrap(),
        EffectAppendResult::Appended { evicted: 0 }
    ));
    assert!(
        contains_indexed_effect_reference(
            &mut tx,
            &p,
            &mut p.clone(),
            &mut ctx,
            "appended-now",
            1 << 20
        )
        .unwrap()
    );
    assert!(!ctx.is_poisoned());
}
#[test]
fn command_reference_rejects_a_real_bad_locator_and_poison_prevents_seal() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = Pages::new(&memory);
    let base = parent(seed(&p));
    let fence = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [9; 32], &p, &memory, limits()).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 100_000, || false).unwrap();
    assert!(
        contains_indexed_effect_reference(
            &mut tx,
            &p,
            &mut p.clone(),
            &mut ctx,
            "ordinary",
            1 << 20
        )
        .unwrap()
    );
    let digest = identity::identity_parts(None, "ordinary", &mut ctx).unwrap();
    let key = identity::key(&digest, Some(0));
    let id = writer::state_read(&mut tx, StateNamespaceV1::Effects, &key, &mut ctx)
        .unwrap()
        .unwrap();
    let mut bucket: identity::Bucket = identity::decode(&p, &id, &mut ctx).unwrap();
    bucket.rows[0].as_mut().unwrap().hash = [99; 32];
    let value = writer::small(&bucket, &mut p.clone(), &mut ctx).unwrap();
    tx.write(StateNamespaceV1::Effects, &key, Some(value))
        .unwrap();
    assert!(matches!(
        contains_indexed_effect_reference(
            &mut tx,
            &p,
            &mut p.clone(),
            &mut ctx,
            "ordinary",
            1 << 20
        ),
        Err(ControlPageError::Invalid("action original locator"))
    ));
    assert!(ctx.is_poisoned());
    let guard = tx.guard();
    assert!(tx.seal(&guard, &fence, 1).is_err());
}
