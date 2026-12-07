use super::*;
use crate::world::World;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, pages, parent, quota, work},
};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::{ControlPageContext, DomainEventParts};
pub(super) fn owner(p: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(World::new(), p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, e)| e)
        .unwrap()
}
#[test]
fn core_contract_preflight_preserves_hot_errors_and_funds_escaping_error() {
    for (version, id) in [
        (2, "actor"),
        (1, "industrial:actor"),
        (0, "industrial:actor"),
        (1, "actor"),
    ] {
        let source = DomainEvent::AgentRegistered {
            registration_contract_version: version,
            agent_id: id.into(),
            pos: GeoPos::new(1, 2, 3),
        };
        let expected =
            World::new().preflight_domain_event(&crate::WorldEventBody::Domain(source.clone()));
        let reason = registration_contract_rejection(version, id);
        let n = reason.map_or(0, |s| size_of::<WorldError>() + s.len());
        for available in if n == 0 { vec![0] } else { vec![0, n - 1, n] } {
            const LIMIT: usize = 128 << 20;
            let memory = MemoryBudget::new(LIMIT, 0).unwrap();
            let p = pages(&memory);
            let owner = owner(&p);
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
            let mut tx = ExecutionTransaction::begin(
                parent(owner.roots().clone()),
                [8; 32],
                &p,
                &memory,
                limits(),
            )
            .unwrap();
            let mut sink = p.clone();
            let control =
                IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20)
                    .unwrap();
            let frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin"));
            let pos = GeoPos::new(1, 2, 3);
            let value = control
                .with_io(|_, _, _, ctx| {
                    ctx.construct_tick_domain_event_body(
                        DomainEventParts::AgentRegistered {
                            registration_contract_version: version,
                            agent_id: id,
                            pos: &pos,
                        },
                        8 << 20,
                    )
                })
                .unwrap();
            let body = OwnedCoreActorBody::from_paid_domain_for_test(value);
            let blocker = memory
                .reserve(LIMIT - memory.used() - available, MemoryClass::Ordinary)
                .unwrap();
            let result = frame.preflight_core_actor_body(&body, 8 << 20);
            if n == 0 {
                assert!(expected.is_ok());
                assert!(result.is_ok());
            } else if available < n {
                assert!(result.is_err());
                assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
            } else {
                let error = result.unwrap_err();
                let actual = match &error {
                    PagedActionError::Effects(error) => {
                        error.world_error().expect("paid world cause")
                    }
                    _ => panic!("expected funded error: {error:?}"),
                };
                assert_eq!(
                    format!("{actual:?}"),
                    format!("{:?}", expected.as_ref().unwrap_err())
                );
                drop(body);
                drop(frame);
                drop(control);
                drop(ctx);
                let retained = memory.used();
                assert!(retained >= n);
                drop(error);
                assert_eq!(memory.used(), retained - n);
                drop(blocker);
                drop(tx);
                continue;
            }
            drop(body);
            drop(frame);
            drop(control);
            drop(ctx);
            drop(blocker);
            drop(tx);
        }
    }
}

#[test]
fn prepared_core_event_uses_actual_stage_metadata_without_publishing_and_keeps_its_fee() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = pages(&memory);
    let owner = owner(&p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = p.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin"));
    let action = crate::ActionEnvelope {
        id: 17,
        action: crate::Action::RegisterAgent {
            agent_id: "new-界".into(),
            pos: GeoPos::new(2, 3, 4),
        },
        governance_authorization: None,
        committed_recipe_origin: None,
    };
    let body = frame
        .prepare_core_actor_body(&action, &[], 8 << 20)
        .unwrap()
        .unwrap();
    let cause = crate::CausedBy::Action(17);
    let stage = frame.commands.stage.as_ref().unwrap();
    let meta = stage.current_event_metadata(Some(&cause));
    let expected = (meta.id, meta.time);
    let event = frame.prepare_core_actor_event(body, 17, 8 << 20).unwrap();
    assert_eq!((event.value().id, event.value().time), expected);
    assert_eq!(event.value().caused_by, Some(cause));
    let stage = frame.commands.stage.as_ref().unwrap();
    let after = stage.current_event_metadata(None);
    assert_eq!((after.id, after.time), expected);
    let stage = frame.commands.stage.take().unwrap();
    let parts = stage.into_indexed_parts().unwrap();
    assert!(parts.events.is_empty());
    drop(parts);
    drop(action);
    drop(frame);
    drop(control);
    drop(ctx);
    let before = memory.used();
    drop(event);
    assert_eq!(
        before - memory.used(),
        size_of::<crate::WorldEvent>() + "new-界".len()
    );
}

#[test]
fn core_preflight_missing_stage_poison_uses_the_real_control() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = pages(&memory);
    let owner = owner(&p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = p.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin"));

    let pos = GeoPos::new(1, 2, 3);
    let value = control
        .with_io(|_, _, _, ctx| {
            ctx.construct_tick_domain_event_body(
                DomainEventParts::AgentMoved {
                    agent_id: "actor",
                    from: &pos,
                    to: &pos,
                },
                8 << 20,
            )
        })
        .unwrap();
    let body = OwnedCoreActorBody::from_paid_domain_for_test(value);
    drop(frame.commands.stage.take());
    let error = frame
        .prepare_core_actor_event(body, 7, 8 << 20)
        .err()
        .expect("missing Stage must fail");
    assert!(matches!(
        error,
        PagedActionError::Invalid("core actor Stage missing")
    ));
    assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    assert!(frame.commands.stage.is_none());
}
