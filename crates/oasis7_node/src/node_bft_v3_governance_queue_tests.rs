//! Exercises the exact live V3 queue selection seam. World authority and actual
//! quorum completion remain covered by chain_runtime's four-Node integration.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
fn context() -> crate::NodeBftExecutionContextV3 {
    crate::NodeBftExecutionContextV3 {
        scope: oasis7_bft_protocol::v2::BftScopeV2 {
            world_id: "world".into(),
            chain_id: "chain".into(),
            genesis_hash: "a".repeat(64),
        },
        activation_digest: "b".repeat(64),
        height: 44,
        parent_commit_ref: "c".repeat(64),
        authority_epoch: 1,
        parent_state_root: "d".repeat(64),
        parent_tick: 43,
        active_validator_set_hash: "e".repeat(64),
        schedule_policy_hash: "f".repeat(64),
        manifest_hash: "0".repeat(64),
    }
}
fn governance(id: u64, nonce: u64, parent: u64) -> NodeConsensusAction {
    NodeConsensusAction::from_payload(id,"queued-node",serde_cbor::to_vec(&serde_json::json!({
        "version":1,"auth":{"type":"governance_action","data":{
            "schema_version":1,"world_id":"world","chain_id":"chain","genesis_digest":"a".repeat(64),
            "parent_position":parent,"parent_record_id":"c".repeat(64),"parent_state_root":"d".repeat(64),
            "policy_digest":"e".repeat(64),"controller_account_id":"controller","nonce":nonce,
            "valid_from_position":parent+1,"valid_through_position":parent+1,"signatures":{"1".repeat(64):"2".repeat(128)}
        }},"body":{"type":"runtime_action","data":{"action":{"type":"SubmitGovernanceValidatorAdmission","data":{"controller_account_id":"controller","original":"unchanged typed request"}}}}
    })).unwrap()).unwrap()
}
fn ordinary(id: u64) -> NodeConsensusAction {
    NodeConsensusAction::from_payload(id,"queued-node",serde_cbor::to_vec(&serde_json::json!({"type":"RegisterAgent","data":{"agent_id":"legal-followup","pos":{"x":0,"y":0,"z":0}}})).unwrap()).unwrap()
}
#[test]
fn v3_queued_stale_duplicate_and_descending_governance_do_not_block_followup() {
    let current = governance(2, 7, 43);
    let next = ordinary(5);
    let mut pending = vec![
        next.clone(),
        governance(4, 6, 43),
        governance(1, 1, 41),
        governance(3, 7, 43),
        current.clone(),
    ];
    let bytes = AtomicUsize::new(pending.iter().map(|a| a.payload_cbor.len()).sum());
    let selected = select_current(&mut pending, &bytes, &context(), 1024).unwrap();
    assert_eq!(selected, vec![current.clone(), next.clone()]);
    assert_eq!(pending, selected);
    assert_eq!(
        bytes.load(Ordering::Acquire),
        current.payload_cbor.len() + next.payload_cbor.len()
    );
    // The original request bytes, auth, parent and signatures are forwarded
    // exactly. Filtering creates no completion/receipt for discarded commands.
    assert_eq!(selected[0].payload_cbor, current.payload_cbor);
    let forwarded_ids = selected.iter().map(|a| a.action_id).collect::<Vec<_>>();
    assert_eq!(forwarded_ids, [2, 5]);
    let mut advanced = context();
    advanced.height = 45;
    advanced.parent_tick = 44;
    advanced.parent_commit_ref = "9".repeat(64);
    let selected = select_current(&mut pending, &bytes, &advanced, 1024).unwrap();
    assert_eq!(selected, vec![next.clone()]);
    assert_eq!(bytes.load(Ordering::Acquire), next.payload_cbor.len());
    let fresh = governance(6, 8, 43);
    pending.push(fresh); // stale at the advanced parent, cannot be refreshed in place
    bytes.store(
        pending.iter().map(|a| a.payload_cbor.len()).sum(),
        Ordering::Release,
    );
    assert_eq!(
        select_current(&mut pending, &bytes, &advanced, 1024).unwrap(),
        vec![next]
    );
}

#[test]
fn v3_queue_checks_every_frozen_parent_field_and_preserves_other_reservations() {
    let original = governance(1, 1, 43);
    for (field, value) in [
        ("world_id", serde_json::json!("other")),
        ("chain_id", serde_json::json!("other")),
        ("genesis_digest", serde_json::json!("9".repeat(64))),
        ("parent_position", serde_json::json!(42)),
        ("parent_record_id", serde_json::json!("9".repeat(64))),
        ("parent_state_root", serde_json::json!("9".repeat(64))),
        ("valid_from_position", serde_json::json!(45)),
        ("valid_through_position", serde_json::json!(43)),
    ] {
        let mut value_wire: serde_json::Value =
            serde_cbor::from_slice(&original.payload_cbor).unwrap();
        value_wire["auth"]["data"][field] = value;
        let bad = NodeConsensusAction::from_payload(
            1,
            "queued-node",
            serde_cbor::to_vec(&value_wire).unwrap(),
        )
        .unwrap();
        let good = ordinary(2);
        let mut queue = vec![bad, good.clone()];
        let held_reservation = 117;
        let bytes = AtomicUsize::new(
            queue.iter().map(|a| a.payload_cbor.len()).sum::<usize>() + held_reservation,
        );
        let selected = select_current(&mut queue, &bytes, &context(), 1024).unwrap();
        assert_eq!(
            selected.iter().map(|a| a.action_id).collect::<Vec<_>>(),
            [2],
            "{field}"
        );
        assert_eq!(
            bytes.load(Ordering::Acquire),
            good.payload_cbor.len() + held_reservation,
            "{field}"
        );
    }
    // A current request still reaches the original World batch validator. The
    // queue must not interpret an unavailable hook or storage as stale input.
    let mut queue = vec![original.clone()];
    let bytes = AtomicUsize::new(original.payload_cbor.len());
    assert_eq!(
        select_current(&mut queue, &bytes, &context(), 1024).unwrap(),
        vec![original]
    );
}

#[test]
fn v3_prefix_retains_queue_originals_outside_the_selected_batch() {
    let mut pending = vec![ordinary(3), ordinary(1), ordinary(2)];
    let original_ptrs = [
        pending[1].payload_cbor.as_ptr(),
        pending[2].payload_cbor.as_ptr(),
        pending[0].payload_cbor.as_ptr(),
    ];
    let total = pending.iter().map(|a| a.payload_cbor.len()).sum();
    let bytes = AtomicUsize::new(total);
    let selected = select_current(&mut pending, &bytes, &context(), 1).unwrap();
    assert_eq!(selected.as_slice(), &pending[..1]);
    assert_eq!(pending.len(), 3);
    assert_eq!(bytes.load(Ordering::Acquire), total);
    for (action, ptr) in pending.iter().zip(original_ptrs) {
        assert_eq!(action.payload_cbor.as_ptr(), ptr);
    }
    assert_ne!(selected[0].payload_cbor.as_ptr(), original_ptrs[0]);
}

#[test]
fn v3_malformed_governance_does_not_consume_the_next_valid_nonce() {
    let good = governance(2, 7, 43);
    for (field, value) in [
        ("controller_account_id", serde_json::json!("")),
        ("nonce", serde_json::json!(0)),
        ("signatures", serde_json::json!({})),
        ("policy_digest", serde_json::json!("invalid")),
    ] {
        let mut wire: serde_json::Value = serde_cbor::from_slice(&good.payload_cbor).unwrap();
        wire["auth"]["data"][field] = value;
        let bad =
            NodeConsensusAction::from_payload(1, "queued-node", serde_cbor::to_vec(&wire).unwrap())
                .unwrap();
        let mut pending = vec![bad, good.clone()];
        let bytes = AtomicUsize::new(pending.iter().map(|a| a.payload_cbor.len()).sum());
        assert_eq!(
            select_current(&mut pending, &bytes, &context(), 1024).unwrap(),
            vec![good.clone()],
            "{field}"
        );
        assert_eq!(bytes.load(Ordering::Acquire), good.payload_cbor.len());
    }
}

#[test]
fn v3_ordering_workspace_refusal_is_atomic_and_equal_ids_stay_stable() {
    let mut pending = vec![ordinary(3), ordinary(1), ordinary(2), ordinary(1)];
    let original = pending.clone();
    let pointers: Vec<_> = pending.iter().map(|a| a.payload_cbor.as_ptr()).collect();
    let total = pending.iter().map(|a| a.payload_cbor.len()).sum();
    let bytes = AtomicUsize::new(total);
    let required = pending.len() * std::mem::size_of::<usize>();
    let memory = MemoryBudget::new(required, 0).unwrap();
    let occupied = memory.reserve(1, MemoryClass::Ordinary).unwrap();

    assert!(
        select_current_paid(&mut pending, &bytes, &context(), 0, &memory)
            .unwrap()
            .is_none()
    );
    assert_eq!(pending, original);
    assert_eq!(bytes.load(Ordering::Acquire), total);
    assert_eq!(memory.used(), 1);
    for (action, pointer) in pending.iter().zip(&pointers) {
        assert_eq!(action.payload_cbor.as_ptr(), *pointer);
    }

    drop(occupied);
    let paid = select_current_paid(&mut pending, &bytes, &context(), 0, &memory)
        .unwrap()
        .unwrap();
    assert!(paid.actions.is_empty());
    assert_eq!(bytes.load(Ordering::Acquire), total);
    for (action, index) in pending.iter().zip([1, 3, 2, 0]) {
        assert_eq!(action, &original[index]);
        assert_eq!(action.payload_cbor.as_ptr(), pointers[index]);
    }
    drop(paid);
    assert_eq!(memory.used(), 0);
}

#[test]
fn v3_copy_pressure_after_pruning_preserves_queue_and_concurrent_reservation() {
    let current = governance(2, 7, 43);
    let tail = ordinary(3);
    let stale = governance(1, 1, 41);
    let concurrent = 37;
    let retained = concurrent + current.payload_cbor.len() + tail.payload_cbor.len();
    let bytes = AtomicUsize::new(retained + stale.payload_cbor.len());
    let required = clone_layout(std::iter::once(&current)).unwrap();
    let memory = MemoryBudget::new(required, 0).unwrap();
    let blocker = memory.reserve(1, MemoryClass::Ordinary).unwrap();
    let pointers = [current.payload_cbor.as_ptr(), tail.payload_cbor.as_ptr()];
    let mut pending = vec![tail, stale, current];

    // Ordering fits, but the selected prefix is one byte short of admission.
    for _ in 0..2 {
        assert!(
            select_current_paid(&mut pending, &bytes, &context(), 1, &memory)
                .unwrap()
                .is_none()
        );
        assert_eq!(memory.used(), 1);
        assert_eq!(bytes.load(Ordering::Acquire), retained);
        assert_eq!(pending.len(), 2);
        for (action, pointer) in pending.iter().zip(pointers) {
            assert_eq!(action.payload_cbor.as_ptr(), pointer);
        }
    }

    drop(blocker);
    let paid = select_current_paid(&mut pending, &bytes, &context(), 1, &memory)
        .unwrap()
        .unwrap();
    assert_eq!(memory.used(), required);
    assert_eq!(paid.actions.as_slice(), &pending[..1]);
    assert_ne!(paid.actions[0].payload_cbor.as_ptr(), pointers[0]);
    drop(paid);
    assert_eq!(memory.used(), 0);
    assert_eq!(bytes.load(Ordering::Acquire), retained);
    assert_eq!(pending, vec![governance(2, 7, 43), ordinary(3)]);
}
