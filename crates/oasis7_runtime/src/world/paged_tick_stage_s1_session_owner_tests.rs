use super::*;
use crate::world::paged_actions::commands::authorization::tick::build_factory::tests::{
    with_frame_owner, with_live_owner_frame,
};
use crate::world::paged_actions::tests::{quota, work};
use oasis7_proto::memory_budget::MemoryBudget;

#[test]
fn paid_tick_registry_install_retires_replaced_runtime_allocation() {
    let world = base();
    let initial = certificate(&world, 72, 0);
    let initial_bytes = initial.encode();
    let initial_revocation = revoke(&initial);
    let first = certificate(&world, 72, 1);
    let second = certificate(&world, 72, 2);
    let first_bytes = first.encode();
    let second_bytes = second.encode();
    let mut native = world
        .capability_revocation_state
        .session_delegations
        .clone();
    native
        .register(initial.world_id, &initial_bytes, COMMIT)
        .unwrap();
    native
        .revoke(initial.world_id, &initial_revocation)
        .unwrap();
    native
        .register(first.world_id, &first_bytes, COMMIT)
        .unwrap();
    let (mut owner, prepared) = with_frame_owner(
        world,
        || false,
        |frame, _| {
            frame
                .contribute_stage_s1_authority_prefix(
                    COMMIT,
                    &[
                        SessionAuthorityOriginal::Register(&initial_bytes),
                        SessionAuthorityOriginal::Revoke(&initial_revocation),
                        SessionAuthorityOriginal::Register(&first_bytes),
                    ],
                    LIMIT,
                )
                .unwrap();
            frame
                .prepare_stage_s1_session_write(COMMIT, LIMIT)
                .unwrap()
                .unwrap()
        },
    );
    let memory = owner.state().memory.clone();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let journal_head = owner.state().world.journal.events.last().unwrap().id;
    owner
        .bind_stage_s1_session_write(prepared, &mut ctx)
        .unwrap()
        .install();
    assert_eq!(
        owner
            .state()
            .world
            .capability_revocation_state
            .session_delegations,
        native
    );
    let retained_proof = owner
        .state()
        .world
        .capability_revocation_state
        .session_delegations
        .row(first.actor_id)
        .unwrap()
        .revocation_history[&1]
        .original_bytes
        .as_ptr();
    let after_first = memory.used();

    native
        .register(second.world_id, &second_bytes, COMMIT + 1)
        .unwrap();
    let (mut owner, next) = with_live_owner_frame(
        owner,
        || false,
        |frame, _| {
            frame
                .contribute_stage_s1_authority_prefix(
                    COMMIT + 1,
                    &[SessionAuthorityOriginal::Register(&second_bytes)],
                    LIMIT,
                )
                .unwrap();
            frame
                .prepare_stage_s1_session_write(COMMIT + 1, LIMIT)
                .unwrap()
                .unwrap()
        },
    );
    owner
        .bind_stage_s1_session_write(next, &mut ctx)
        .unwrap()
        .install();
    assert_eq!(
        owner
            .state()
            .world
            .capability_revocation_state
            .session_delegations,
        native
    );
    assert_eq!(
        owner
            .state()
            .world
            .capability_revocation_state
            .session_delegations
            .row(first.actor_id)
            .unwrap()
            .revocation_history[&1]
            .original_bytes
            .as_ptr(),
        retained_proof
    );
    assert_eq!(memory.used(), after_first);
    // Journal/root installation belongs to the integrated durable owner.
    assert_eq!(
        owner.state().world.journal.events.last().unwrap().id,
        journal_head
    );
}

#[test]
fn paid_tick_registry_loan_drops_cleanly_when_the_integrated_owner_does_not_install() {
    let world = base();
    let cert = certificate(&world, 72, 0).encode();
    let (mut owner, prepared) = with_frame_owner(
        world,
        || false,
        |frame, _| {
            assert!(
                frame
                    .prepare_stage_s1_session_write(COMMIT, LIMIT)
                    .unwrap()
                    .is_none()
            );
            frame
                .contribute_stage_s1_authority_prefix(
                    COMMIT,
                    &[SessionAuthorityOriginal::Register(&cert)],
                    LIMIT,
                )
                .unwrap();
            frame
                .prepare_stage_s1_session_write(COMMIT, LIMIT)
                .unwrap()
                .unwrap()
        },
    );
    let memory = owner.state().memory.clone();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let first = memory.used();
    drop(
        owner
            .bind_stage_s1_session_write(prepared, &mut ctx)
            .unwrap(),
    );
    assert!(
        owner
            .state()
            .world
            .capability_revocation_state
            .session_delegations
            .is_empty()
    );
    assert!(memory.used() < first);
    let (mut owner, second) = with_live_owner_frame(
        owner,
        || false,
        |frame, _| {
            frame
                .contribute_stage_s1_authority_prefix(
                    COMMIT,
                    &[SessionAuthorityOriginal::Register(&cert)],
                    LIMIT,
                )
                .unwrap();
            frame
                .prepare_stage_s1_session_write(COMMIT, LIMIT)
                .unwrap()
                .unwrap()
        },
    );
    let foreign = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut io = quota();
    let mut foreign_ctx =
        ControlPageContext::new(&foreign, &mut io, work(), 1_000_000, || false).unwrap();
    assert!(matches!(
        owner.bind_stage_s1_session_write(second, &mut foreign_ctx),
        Err(PagedActionError::Invalid(
            "Stage S1 session allocation owner"
        ))
    ));
    assert!(
        owner
            .state()
            .world
            .capability_revocation_state
            .session_delegations
            .is_empty()
    );
}

#[test]
fn paid_tick_registry_owner_rejects_stale_slots_rebound_roots_and_cancellation() {
    #[derive(Clone, Copy)]
    enum Rejection {
        StaleSlots,
        ReplacedRoot,
        Cancelled,
    }
    for rejection in [
        Rejection::StaleSlots,
        Rejection::ReplacedRoot,
        Rejection::Cancelled,
    ] {
        let world = base();
        let cert = certificate(&world, 72, 0).encode();
        let (mut owner, (first, stale)) = with_frame_owner(
            world,
            || false,
            |frame, _| {
                frame
                    .contribute_stage_s1_authority_prefix(
                        COMMIT,
                        &[SessionAuthorityOriginal::Register(&cert)],
                        LIMIT,
                    )
                    .unwrap();
                let prepare = || {
                    frame
                        .prepare_stage_s1_session_write(COMMIT, LIMIT)
                        .unwrap()
                        .unwrap()
                };
                (prepare(), prepare())
            },
        );
        let memory = owner.state().memory.clone();
        let mut io = quota();
        let cancel = Cell::new(false);
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || cancel.get()).unwrap();
        match rejection {
            Rejection::StaleSlots => owner
                .bind_stage_s1_session_write(first, &mut ctx)
                .unwrap()
                .install(),
            Rejection::ReplacedRoot => {
                drop(first);
                let roots = owner.roots().clone();
                let fee = memory
                    .reserve(8192 + roots.world_id.len(), MemoryClass::Ordinary)
                    .unwrap();
                owner.state_mut().roots = std::sync::Arc::new(fee.retain(roots));
            }
            Rejection::Cancelled => {
                drop(first);
                cancel.set(true);
            }
        }
        let result = owner
            .bind_stage_s1_session_write(stale, &mut ctx)
            .map(|_| ());
        if matches!(rejection, Rejection::Cancelled) {
            assert!(result.is_err());
        } else {
            assert!(matches!(
                result,
                Err(PagedActionError::Invalid(
                    "Stage S1 session allocation owner"
                ))
            ));
        }
        assert_eq!(
            owner
                .state()
                .world
                .capability_revocation_state
                .session_delegations
                .is_empty(),
            !matches!(rejection, Rejection::StaleSlots)
        );
    }
}
