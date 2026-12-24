//! Independent original-command validation against the real captured cold queue.
use super::*;

#[test]
fn captured_raw_command_uses_the_real_cold_effect_queue_and_paid_original_grant() {
    let (hot, event) =
        crate::tests::capability_command_raw_publication_transaction_regressions::captured_command(
        );
    let time = hot.state.time;
    assert!(hot.prepare_raw_command_commit(&event, time).is_ok());
    let crate::CapabilityAuthorizationEvent::CommandCommitted {
        grant,
        effect_receipt_links,
        ..
    } = &event
    else {
        unreachable!()
    };
    assert!(!effect_receipt_links.is_empty());
    let wanted = serde_json::to_value(grant).unwrap();
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let cold = owner(hot, &pages);
    assert!(cold.state().world.pending_effects.is_empty());
    assert!(cold.state().world.inflight_effects.is_empty());
    let original = cold.state().world.snapshot();
    let address = std::ptr::from_ref(&*cold.state().world);
    let baseline = memory.used() - source_page_charge(&pages);
    {
        let mut tx = ExecutionTransaction::begin(
            parent(cold.roots().clone()),
            [8; 32],
            &pages,
            &memory,
            limits(),
        )
        .unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut sink = pages.clone();
        let backend =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 4 << 20)
                .unwrap();
        for key in effect_receipt_links.keys() {
            assert!(
                backend.contains_identity(key).unwrap(),
                "actual cold durable queue member"
            );
        }
        let paid = cold
            .state()
            .world
            .validate_indexed_raw_command(&event, time, &backend, 4 << 20)
            .unwrap();
        assert_eq!(paid.value(), &wanted);
        assert!(backend.take_failure().is_none());
        drop(backend);
        drop(ctx);
        // The proposed graph remains owned after its context disappears.
        assert_eq!(paid.value(), &wanted);
        drop(paid);
        assert_eq!(cold.state().world.snapshot(), original);
        assert_eq!(std::ptr::from_ref(&*cold.state().world), address);
    }
    assert_eq!(memory.used() - source_page_charge(&pages), baseline);
    drop(cold);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

#[test]
fn captured_raw_command_missing_link_keeps_the_original_rejection_and_poisons_the_frame() {
    let (hot, mut event) =
        crate::tests::capability_command_raw_publication_transaction_regressions::captured_command(
        );
    let time = hot.state.time;
    let crate::CapabilityAuthorizationEvent::CommandCommitted {
        effect_receipt_links,
        ..
    } = &mut event
    else {
        unreachable!()
    };
    let (_, link) = effect_receipt_links.pop_first().unwrap();
    effect_receipt_links.insert("missing-original-queue-identity".into(), link);
    let expected = "capability authorization-linked effect is missing from durable queues";
    let error = hot
        .prepare_raw_command_commit(&event, time)
        .err()
        .expect("original Hot must reject");
    assert!(
        matches!(&error, crate::WorldError::CapabilityAuthorizationDenied { reason } if reason == expected),
        "{error:?}"
    );
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let cold = owner(hot, &pages);
    assert!(cold.state().world.pending_effects.is_empty());
    assert!(cold.state().world.inflight_effects.is_empty());
    let original = cold.state().world.snapshot();
    let baseline = memory.used() - source_page_charge(&pages);
    {
        let base = parent(cold.roots().clone());
        let fence = base.fence().unwrap();
        let tick = base.roots.simulation_tick;
        let mut tx = ExecutionTransaction::begin(base, [8; 32], &pages, &memory, limits()).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut sink = pages.clone();
        let backend =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 4 << 20)
                .unwrap();
        let error = cold
            .state()
            .world
            .validate_indexed_raw_command(&event, time, &backend, 4 << 20)
            .err()
            .expect("Cold must reject the same missing member");
        assert!(matches!(&error, PagedActionError::Effects(_)));
        let detail = format!("{error:?}");
        assert!(detail.contains("PaidWorld"), "{detail}");
        assert!(detail.contains(expected), "{detail}");
        drop(error);
        // The caller may drop the original owned error, but the actual
        // context/transaction latches still forbid finishing or sealing.
        assert_captured_command_control_err(&backend.finish(1, 0), "backend.finish(1, 0)");
        assert!(ctx.is_poisoned());
        let guard = tx.guard();
        assert_captured_command_control_err(
            &tx.seal_with_binding(&guard, &fence, tick),
            "tx.seal_with_binding(&guard, &fence, tick)",
        );
        assert_eq!(cold.state().world.snapshot(), original);
    }
    assert_eq!(memory.used() - source_page_charge(&pages), baseline);
    drop(cold);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

fn assert_captured_command_control_err<T, E: std::fmt::Debug>(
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
