use super::*;
use crate::control_page_cbor::tests::{Pages, parent};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, RootSetV1, TransactionLimits},
    incremental_value::ValueTreeError,
};
use std::collections::{BTreeMap, VecDeque};
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000_000,
        bytes_remaining: 1 << 34,
        max_depth: 64,
        max_map_keys: 64,
        max_key_bytes: 1 << 20,
    }
}
fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 10_000_000,
        read_bytes_remaining: 1 << 34,
        write_bytes_remaining: 1 << 34,
    }
}
fn limits() -> TransactionLimits {
    TransactionLimits {
        max_reads: 4096,
        max_writes: 1024,
        max_facts: 8,
        max_pending_node_bytes: 64 << 20,
    }
}
fn intent(id: &str, birth: Option<u64>, body: u64) -> EffectIntent {
    EffectIntent {
        intent_id: id.into(),
        birth_era: birth,
        kind: "request".into(),
        params: serde_json::json!({"body":body}),
        cap_ref: "cap".into(),
        origin: crate::effect::EffectOrigin::System,
    }
}
fn roots(
    p: &Pages,
    pending: &VecDeque<EffectIntent>,
    inflight: &BTreeMap<String, EffectIntent>,
) -> RootSetV1 {
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut io, work(), 1_000_000, || false).unwrap();
    let metadata = EffectOwnerMetadata {
        next_id: 4,
        era: 0,
        pending_evicted: 0,
        inflight_evicted: 0,
        dispatch_blocked: 0,
        next_event_id: 4,
        next_event_era: 0,
        event_batch_count: 0,
        event_batch_hash: [0; 32],
    };
    (*bootstrap_indexed_effects(
        &RootSetV1::empty("receipt-bindings".into(), [7; 32]).unwrap(),
        EffectBootstrapView {
            pending,
            inflight,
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
fn wrong_binding(wrong_era: bool, pending_exists: bool) {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = Pages::new(&memory);
    let query = intent("query", Some(7), 1);
    let wrong = if wrong_era {
        intent("query", Some(8), 1)
    } else {
        intent("different", Some(7), 1)
    };
    let pending = if pending_exists {
        VecDeque::from([query.clone()])
    } else {
        VecDeque::new()
    };
    let roots = roots(
        &p,
        &pending,
        &BTreeMap::from([(query.identity_key(), wrong.clone())]),
    );
    let before = roots.clone();
    let base = parent(roots);
    let live = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [9; 32], &p, &memory, limits()).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    {
        let mut sink = p.clone();
        let mut tree = OrderIo::new(&mut tx, &p, &mut sink, &mut ctx, OrderKind::Inflight).unwrap();
        let row = tree.find(query.identity_key().as_bytes()).unwrap().unwrap();
        let decoded =
            reader::read_effect_value_owned(tree.source, &row.payload, tree.ctx, 1 << 20).unwrap();
        assert_eq!(
            decoded.value(),
            &wrong,
            "the original payload DAG is valid, only its index binding is wrong"
        );
    }
    let result = read_indexed_effect_original(
        &mut tx,
        &p,
        &mut p.clone(),
        &mut ctx,
        Some(7),
        "query",
        1 << 20,
    );
    assert!(
        matches!(
            &result,
            Err(ControlPageError::Invalid(
                "Effects inflight original binding"
            ))
        ),
        "wrong_era={wrong_era} pending={pending_exists}: {result:?}"
    );
    assert!(ctx.is_poisoned());
    assert_eq!(tx.parent_fence().parent_roots, before.digest().unwrap());
    let guard = tx.guard();
    assert!(matches!(
        tx.seal(&guard, &live, 1),
        Err(ExecutionError::Aborted)
    ));
}
#[test]
fn wrong_inflight_id_without_pending_is_structural() {
    wrong_binding(false, false);
}
#[test]
fn wrong_inflight_id_cannot_fallback_to_matching_pending() {
    wrong_binding(false, true);
}
#[test]
fn wrong_inflight_era_without_pending_is_structural() {
    wrong_binding(true, false);
}
#[test]
fn wrong_inflight_era_cannot_fallback_to_matching_pending() {
    wrong_binding(true, true);
}
#[test]
fn identity_string_equality_requires_work_before_comparing_long_inputs() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut allowance = work();
    allowance.bytes_remaining = 0;
    let mut ctx = ControlPageContext::new(&memory, &mut io, allowance, 1000, || false).unwrap();
    let id = "long-common-prefix".repeat(4096);
    let original = intent(&id, Some(7), 1);
    let result = matches_identity(&original, Some(7), &id, &mut ctx);
    assert!(
        matches!(
            result,
            Err(ControlPageError::Value(ValueTreeError::ResourceLimited(
                "control consumer bytes"
            )))
        ),
        "equal long IDs must not compare for free: {result:?}"
    );
    assert!(ctx.is_poisoned());
}

#[test]
fn all_matching_pending_and_inflight_originals_are_checked() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = Pages::new(&memory);
    let query = intent("query", Some(7), 1);
    for mode in 0..3 {
        let pending = if mode == 1 {
            VecDeque::new()
        } else {
            VecDeque::from([query.clone(), intent("neighbor", Some(7), 2), query.clone()])
        };
        let inflight = if mode == 0 {
            BTreeMap::new()
        } else {
            BTreeMap::from([(query.identity_key(), query.clone())])
        };
        let base_roots = roots(&p, &pending, &inflight);
        let base = parent(base_roots.clone());
        let live = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(base, [9; 32], &p, &memory, limits()).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let original = read_indexed_effect_original(
            &mut tx,
            &p,
            &mut p.clone(),
            &mut ctx,
            Some(7),
            "query",
            1 << 20,
        )
        .unwrap()
        .unwrap();
        assert_eq!(&*original, &query);
        assert!(!ctx.is_poisoned());
        let guard = tx.guard();
        let sealed = tx.seal(&guard, &live, 1).unwrap();
        assert!(sealed.record.writes.is_empty());
        assert_eq!(sealed.record.after.state, base_roots.state);
        assert_eq!(sealed.record.after.simulation_tick, 1);
    }
}
#[test]
fn differing_bodies_with_one_identity_fail_for_pending_and_inflight() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = Pages::new(&memory);
    let query = intent("query", Some(7), 1);
    for with_inflight in [false, true] {
        let pending = VecDeque::from([
            query.clone(),
            intent("neighbor", Some(7), 2),
            intent("query", Some(7), 3),
        ]);
        let inflight = if with_inflight {
            BTreeMap::from([(query.identity_key(), query.clone())])
        } else {
            BTreeMap::new()
        };
        let base = parent(roots(&p, &pending, &inflight));
        let live = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(base, [9; 32], &p, &memory, limits()).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let result = read_indexed_effect_original(
            &mut tx,
            &p,
            &mut p.clone(),
            &mut ctx,
            Some(7),
            "query",
            1 << 20,
        );
        assert!(matches!(
            result,
            Err(ControlPageError::Invalid(
                "ambiguous original effect identity"
            ))
        ));
        assert!(ctx.is_poisoned());
        let guard = tx.guard();
        assert!(matches!(
            tx.seal(&guard, &live, 1),
            Err(ExecutionError::Aborted)
        ));
    }
}
