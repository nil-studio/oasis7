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

#[test]
fn guarded_authority_original_reconstructs_the_same_paid_session_registry() {
    use crate::world::paged_actions::tests::{bootstrap_with_roots, pages};
    use crate::world::step_staged_clock::TickClockDelta;
    use oasis7_formal_protocol::incremental_execution::RootSetV1;
    use oasis7_proto::orthogonal_intent::BlobRefList;
    use oasis7_world_state::control_page_cbor::{
        StageS1OriginalExpectation, StageS1OriginalKind, StageS1OriginalLimits,
        StageS1OriginalOperation, StageS1OriginalReceipt, StageS1OriginalWrite,
    };

    for wrong_event_time in [false, true] {
        let world = base();
        let cert = certificate(&world, 72, 0);
        let register = cert.encode();
        let revoke = revoke(&cert);
        let start = world.journal.events.len();
        let mut hot = world.clone();
        hot.state.time = TickClockDelta::ordinary_after(world.state.time).time();
        hot.append_capability_authorization_event_batch(vec![
            CapabilityAuthorizationEvent::SessionDelegationRegistered {
                certificate_bytes: register.clone(),
                host_tick: COMMIT,
            },
            CapabilityAuthorizationEvent::SessionDelegationRevoked {
                revocation_bytes: revoke.clone(),
                host_tick: COMMIT,
            },
        ])
        .unwrap();
        let mut events = hot.journal.events[start..].to_vec();
        if wrong_event_time {
            events[1].time += 1;
        }
        let mut source_roots =
            RootSetV1::empty(world.chain_resource_manifest.world_id.clone(), [9; 32]).unwrap();
        source_roots.simulation_tick = world.state.time;
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let mut owner = bootstrap_with_roots(world, &pages(&memory), &source_roots);
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let operations = [&register, &revoke]
            .into_iter()
            .enumerate()
            .map(|(index, bytes)| {
                let canonical = ctx.canonical_sha256(&events[index]).unwrap();
                let mut receipt_hash = [0; 32];
                hex::decode_to_slice(canonical.as_bytes(), &mut receipt_hash).unwrap();
                let receipt = AuthorityOperation {
                    actor_pubkey: cert.actor_id,
                    session_epoch: index as u32,
                    commit_tick: COMMIT.into(),
                    receipt_hash,
                    repeated: false,
                };
                StageS1OriginalOperation {
                    kind: if index == 0 {
                        StageS1OriginalKind::Register
                    } else {
                        StageS1OriginalKind::Revoke
                    },
                    original: bytes.clone(),
                    actor: cert.actor_id,
                    epoch: 0,
                    sequence: index as u64,
                    digest: *blake3::hash(bytes).as_bytes(),
                    ordinal: index as u32,
                    event_start: index,
                    event_end: index + 1,
                    spend: 0,
                    receipt: if index == 0 {
                        StageS1OriginalReceipt::Register(receipt)
                    } else {
                        StageS1OriginalReceipt::Revoke(receipt)
                    },
                }
            })
            .collect::<Vec<_>>();
        let roots = owner.roots().canonical_bytes().unwrap();
        let identity = StageS1OriginalExpectation {
            tick: COMMIT,
            leader_epoch: 1,
            parent_ledger: [5; 32],
        };
        let limits = StageS1OriginalLimits {
            payload_bytes: LIMIT,
            metadata_bytes: LIMIT,
            event_bytes: LIMIT,
        };
        let image = ctx
            .encode_stage_s1_original_record(
                &StageS1OriginalWrite {
                    identity,
                    deterministic_time_ms: 42,
                    parent_roots: &roots,
                    next_roots: &roots,
                    state_root: "state",
                    authorization_root: "authorization",
                    receipts_root: "receipt",
                    operations: &operations,
                    events: &events,
                    tail: events.len()..events.len(),
                    consumed: &BlobRefList::default(),
                },
                limits,
            )
            .unwrap();
        let original = ctx
            .decode_stage_s1_original_record(image.payload(), identity, limits)
            .unwrap();
        let prepared = owner.prepare_recovered_stage_s1_authority(&original, LIMIT, &mut ctx);
        assert!(
            owner
                .state()
                .world
                .capability_revocation_state
                .session_delegations
                .row(cert.actor_id)
                .is_none()
        );
        if wrong_event_time {
            assert!(matches!(
                prepared,
                Err(PagedActionError::Invalid(
                    "Stage S1 replayed authority original"
                ))
            ));
            assert!(ctx.is_poisoned());
            continue;
        }
        owner
            .bind_stage_s1_session_write(prepared.unwrap(), &mut ctx)
            .unwrap()
            .install();
        assert_eq!(
            owner
                .state()
                .world
                .capability_revocation_state
                .session_delegations,
            hot.capability_revocation_state.session_delegations
        );
    }
}
