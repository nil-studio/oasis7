use super::*;
use crate::capability_authorization::CapabilityEffectReceiptLink;
use crate::control_page_cbor::tests::{Pages, parent};
use oasis7_formal_protocol::incremental_execution::TransactionLimits;
#[test]
fn ack_removes_all_originals_but_only_closure_removes_the_link() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = Pages::new(&memory);
    let original = EffectIntent {
        intent_id: "ack".into(),
        birth_era: Some(7),
        kind: "request".into(),
        params: serde_json::json!({"body":1}),
        cap_ref: "cap".into(),
        origin: crate::effect::EffectOrigin::System,
    };
    let identity = original.identity_key();
    let link = CapabilityEffectReceiptLink {
        authorization_receipt_id: "audit".into(),
    };
    let mut quota = ValueIoBudget {
        nodes_remaining: 10_000_000,
        read_bytes_remaining: 1 << 34,
        write_bytes_remaining: 1 << 34,
    };
    let work = || CanonicalCborWorkV1 {
        visits_remaining: 100_000_000,
        bytes_remaining: 1 << 34,
        max_depth: 64,
        max_map_keys: 64,
        max_key_bytes: 1 << 20,
    };
    let mut ctx =
        ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, || false).unwrap();
    let pending = std::collections::VecDeque::from([original.clone(), original.clone()]);
    let inflight = std::collections::BTreeMap::from([(identity.clone(), original)]);
    let links = std::collections::BTreeMap::from([(identity, link.clone())]);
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
    let roots = bootstrap_indexed_effects(
        &RootSetV1::empty("ack".into(), [7; 32]).unwrap(),
        EffectBootstrapView {
            pending: &pending,
            inflight: &inflight,
            links: &links,
        },
        metadata,
        &pages,
        &mut pages.clone(),
        &mut ctx,
    )
    .unwrap();
    drop(ctx);
    for mode in 0..4 {
        let base = parent((*roots).clone());
        let live = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(
            base,
            [9; 32],
            &pages,
            &memory,
            TransactionLimits {
                max_reads: 4096,
                max_writes: 1024,
                max_facts: 8,
                max_pending_node_bytes: 64 << 20,
            },
        )
        .unwrap();
        let mut quota = ValueIoBudget {
            nodes_remaining: 10_000_000,
            read_bytes_remaining: 1 << 34,
            write_bytes_remaining: 1 << 34,
        };
        let mut allowance = work();
        if mode == 3 {
            allowance.visits_remaining = 0;
        }
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, allowance, 1_000_000, || false).unwrap();
        if mode == 3 {
            assert!(
                remove_indexed_effect_receipt_link(
                    &mut tx,
                    &pages,
                    &mut pages.clone(),
                    &mut ctx,
                    Some(7),
                    "ack",
                    1 << 20
                )
                .is_err()
            );
            assert!(ctx.is_poisoned());
            let guard = tx.guard();
            assert!(tx.seal(&guard, &live, 1).is_err());
            continue;
        }
        if mode == 2 {
            {
                let mut sink = pages.clone();
                let mut tree =
                    OrderIo::new(&mut tx, &pages, &mut sink, &mut ctx, OrderKind::Pending).unwrap();
                assert!(tree.first_eligible().unwrap().is_none());
            }
            remove_indexed_effect_receipt_link(
                &mut tx,
                &pages,
                &mut pages.clone(),
                &mut ctx,
                Some(7),
                "ack",
                1 << 20,
            )
            .unwrap();
            assert!(
                super::super::receipt_data::read_indexed_effect_original(
                    &mut tx,
                    &pages,
                    &mut pages.clone(),
                    &mut ctx,
                    Some(7),
                    "ack",
                    1 << 20
                )
                .unwrap()
                .is_some()
            );
            assert!(
                read_indexed_effect_receipt_link(
                    &mut tx,
                    &pages,
                    &mut pages.clone(),
                    &mut ctx,
                    Some(7),
                    "ack",
                    1 << 20
                )
                .unwrap()
                .is_none()
            );
            {
                let mut sink = pages.clone();
                let mut tree =
                    OrderIo::new(&mut tx, &pages, &mut sink, &mut ctx, OrderKind::Pending).unwrap();
                assert!(tree.first_eligible().unwrap().is_some());
            }
            // The later original ACK is still meaningful after closure.
        }
        if mode == 1 {
            remove_indexed_effect_receipt_state(
                &mut tx,
                &pages,
                &mut pages.clone(),
                &mut ctx,
                Some(7),
                "ack",
                1 << 20,
            )
            .unwrap();
        } else {
            remove_indexed_effect_original(
                &mut tx,
                &pages,
                &mut pages.clone(),
                &mut ctx,
                Some(7),
                "ack",
                1 << 20,
            )
            .unwrap();
        }
        assert!(
            super::super::receipt_data::read_indexed_effect_original(
                &mut tx,
                &pages,
                &mut pages.clone(),
                &mut ctx,
                Some(7),
                "ack",
                1 << 20
            )
            .unwrap()
            .is_none()
        );
        let retained = read_indexed_effect_receipt_link(
            &mut tx,
            &pages,
            &mut pages.clone(),
            &mut ctx,
            Some(7),
            "ack",
            1 << 20,
        )
        .unwrap();
        if mode != 0 {
            assert!(retained.is_none());
        } else {
            assert_eq!(&**retained.as_ref().unwrap(), &link);
        }

        let guard = tx.guard();
        assert!(tx.seal(&guard, &live, 1).is_ok());
    }
}
