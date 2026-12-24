//! Original recorded-event checks and the real cold seven-field root.
use super::*;
use crate::WorldError;
use crate::{CapabilityAuthorizationEvent, WorldEvent, WorldEventBody};

fn captured() -> World {
    crate::tests::capability_command_raw_publication_transaction_regressions::captured_command().0
}
fn original(world: &World, event: CapabilityAuthorizationEvent) -> WorldEvent {
    WorldEvent {
        id: world.next_event_id,
        time: world.state.time,
        caused_by: None,
        body: WorldEventBody::CapabilityAuthorization(event),
    }
}
fn remove_recorded(world: &mut World, event: &CapabilityAuthorizationEvent) {
    match event {
        CapabilityAuthorizationEvent::GrantRegistered { grant } => {
            world.capability_grants_v2.remove(&grant.grant_id);
        }
        CapabilityAuthorizationEvent::BudgetAccountInstalled { key, .. } => {
            world.capability_budget_accounts.remove(key);
        }
        CapabilityAuthorizationEvent::InvocationContextInstalled { key, .. } => {
            world.capability_invocation_contexts.remove(key);
        }
        _ => unreachable!(),
    }
}
fn roundtrip(mut world: World, event: CapabilityAuthorizationEvent) {
    remove_recorded(&mut world, &event);
    world.refresh_capability_authorization_root().unwrap();
    let before_root = world.capability_authorization_root.clone();
    world
        .apply_capability_authorization_event(&event, world.state.time)
        .unwrap();
    let expected_root = world.capability_authorization_root.clone();
    let expected_grants = world.capability_grants_v2.clone();
    let expected_budgets = world.capability_budget_accounts.clone();
    let expected_contexts = world.capability_invocation_contexts.clone();
    // Restore only the oracle's three-field mutation before transferring it
    // into the sole cold owner. No live recovery path rolls a World back.
    remove_recorded(&mut world, &event);
    world.capability_authorization_root = before_root;
    let event = original(&world, event);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut cold = owner(world, &pages);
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
        let state = cold.state_mut();
        state
            .command_allocations
            .apply_recorded_indexed(
                &mut state.world,
                &event,
                &backend,
                &mut state.receipt_allocations,
                PagedCommandLimits {
                    maximum_grant_owned_bytes: 4 << 20,
                    maximum_effect_original_bytes: 4 << 20,
                },
            )
            .unwrap();
        assert!(backend.take_failure().is_none());
        drop(backend);
        assert!(!ctx.is_poisoned());
        drop(ctx);
        // The installed values and root remain paid after the context ends.
        assert_eq!(
            cold.state().world.capability_authorization_root,
            expected_root
        );
        assert_eq!(cold.state().world.capability_grants_v2, expected_grants);
        assert_eq!(
            cold.state().world.capability_budget_accounts,
            expected_budgets
        );
        assert_eq!(
            cold.state().world.capability_invocation_contexts,
            expected_contexts
        );
        let guard = tx.guard();
        let fence = tx.parent_fence();
        tx.seal_with_binding(&guard, &fence, cold.roots().simulation_tick)
            .unwrap();
    }
    drop(cold);
    drop(pages);
    assert_eq!(memory.used(), 0);
}
#[test]
fn recorded_grant_uses_the_original_validator_and_real_cold_root() {
    let (world, event) =
        crate::tests::capability_command_raw_publication_transaction_regressions::captured_command(
        );
    let CapabilityAuthorizationEvent::CommandCommitted { grant, .. } = event else {
        unreachable!()
    };
    roundtrip(
        world,
        CapabilityAuthorizationEvent::GrantRegistered { grant },
    );
}
#[test]
fn recorded_budget_uses_the_original_validator_and_real_cold_root() {
    let world = captured();
    let (key, account) = world.capability_budget_accounts.first_key_value().unwrap();
    let event = CapabilityAuthorizationEvent::BudgetAccountInstalled {
        key: key.clone(),
        account: account.clone(),
    };
    roundtrip(world, event);
}
#[test]
fn recorded_context_uses_the_original_validator_and_real_cold_root() {
    let world = captured();
    let (key, context) = world
        .capability_invocation_contexts
        .first_key_value()
        .unwrap();
    let event = CapabilityAuthorizationEvent::InvocationContextInstalled {
        key: key.clone(),
        context: context.clone(),
    };
    roundtrip(world, event);
}
#[test]
fn recorded_context_invalid_enum_preserves_owned_error_and_poison() {
    let mut world = captured();
    let (key, context) = world
        .capability_invocation_contexts
        .first_key_value()
        .unwrap();
    let key = key.clone();
    let mut context = context.clone();
    context.presenter.presenter_kind = "invalid-enum-".repeat(1024);
    let event = CapabilityAuthorizationEvent::InvocationContextInstalled { key, context };
    let WorldError::CapabilityAuthorizationDenied { reason: expected } = world
        .apply_capability_authorization_event(&event, world.state.time)
        .unwrap_err()
    else {
        unreachable!()
    };
    let event = original(&world, event);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut cold = owner(world, &pages);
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
        let state = cold.state_mut();
        let error = state
            .command_allocations
            .apply_recorded_indexed(
                &mut state.world,
                &event,
                &backend,
                &mut state.receipt_allocations,
                PagedCommandLimits {
                    maximum_grant_owned_bytes: 4 << 20,
                    maximum_effect_original_bytes: 4 << 20,
                },
            )
            .unwrap_err();
        assert_recorded_command_control_err(&backend.finish(1, 0), "backend.finish(1, 0)");
        assert!(ctx.is_poisoned());
        let guard = tx.guard();
        let fence = tx.parent_fence();
        assert_recorded_command_control_err(
            &tx.seal_with_binding(&guard, &fence, cold.roots().simulation_tick),
            "tx.seal_with_binding(&guard, &fence, cold.roots().simulation_tick)",
        );
        drop(ctx);
        assert!(matches!(&error, PagedActionError::Effects(_)));
        let detail = format!("{error:?}");
        assert!(detail.contains("PaidWorld"), "{detail}");
        assert!(detail.contains(&expected), "{detail}");
        let held = memory.used();
        drop(error);
        assert!(held - memory.used() >= expected.len());
    }
    drop(cold);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

fn assert_recorded_command_control_err<T, E: std::fmt::Debug>(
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
