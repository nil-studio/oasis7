use super::super::{governance_rows::GovernanceRows, proposal_prepare};
use crate::governance::{GovernanceEvent, ProposalDecision, ProposalStatus};
use crate::world::{
    World,
    paged_actions::tests::{quota, work},
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::{
    control_page_cbor::ControlPageContext,
    manifest::{Manifest, ManifestPatch},
};

fn context<'a>(
    memory: &'a MemoryBudget,
    io: &'a mut oasis7_formal_protocol::incremental_value::ValueIoBudget,
) -> ControlPageContext<'a, impl FnMut() -> bool> {
    ControlPageContext::new(memory, io, work(), 1_000_000, || false).unwrap()
}

fn proposed(id: u64) -> GovernanceEvent {
    GovernanceEvent::Proposed {
        proposal_id: id,
        author: "operator".into(),
        base_manifest_hash: "base-hash".into(),
        manifest: Manifest {
            version: 12,
            content: serde_json::json!({"settings": {"label": "proposal", "enabled": true}}),
        },
        patch: Some(ManifestPatch {
            base_manifest_hash: "base-hash".into(),
            ops: Vec::new(),
            new_version: Some(12),
        }),
    }
}

#[test]
fn proposed_builds_the_complete_hot_proposal_and_advances_allocator() {
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = context(&memory, &mut io);
    let base = World::new();
    let mut rows = GovernanceRows::new(&base, &mut ctx).unwrap();
    let mut hot = base.clone();
    let event = proposed(17);

    hot.apply_governance_event(&event).unwrap();
    let prepared = proposal_prepare::prepare(&rows, &event, 1 << 20, &mut ctx)
        .unwrap()
        .unwrap();
    prepared.contribute(&mut rows, &mut ctx).unwrap();

    assert_eq!(
        rows.proposal(17, &mut ctx).unwrap(),
        hot.proposals().get(&17)
    );
    assert_eq!(
        rows.proposal_allocator(&mut ctx).unwrap(),
        (hot.next_proposal_id, hot.next_proposal_id_era)
    );
    assert!(!base.proposals().contains_key(&17));

    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn status_events_read_latest_overlay_and_preserve_hot_outer_key_semantics() {
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = context(&memory, &mut io);
    let mut base = World::new();
    let initial = proposed(17);
    base.apply_governance_event(&initial).unwrap();
    // The original reducer keys by the event's map key and preserves this
    // embedded DATA field; the paid overlay must do the same.
    let proposal = base.proposals.get_mut(&17).unwrap();
    proposal.id = 99;
    proposal.queued_at_tick = Some(3);
    proposal.not_before_tick = Some(5);
    proposal.activate_epoch = Some(2);
    proposal.timelock_ticks = 7;

    let mut hot = base.clone();
    let mut rows = GovernanceRows::new(&base, &mut ctx).unwrap();
    let events = [
        GovernanceEvent::ShadowReport {
            proposal_id: 17,
            manifest_hash: "shadow-hash".into(),
        },
        GovernanceEvent::Approved {
            proposal_id: 17,
            approver: "council".into(),
            decision: ProposalDecision::Approve,
        },
        GovernanceEvent::Queued {
            proposal_id: 17,
            manifest_hash: "shadow-hash".into(),
            queued_at_tick: 10,
            not_before_tick: 15,
            activate_epoch: 4,
            timelock_ticks: 5,
        },
        GovernanceEvent::Approved {
            proposal_id: 17,
            approver: "council".into(),
            decision: ProposalDecision::Reject {
                reason: "withdrawn".into(),
            },
        },
    ];

    for event in &events {
        hot.apply_governance_event(event).unwrap();
        let prepared = proposal_prepare::prepare(&rows, event, 1 << 20, &mut ctx)
            .unwrap()
            .unwrap();
        prepared.contribute(&mut rows, &mut ctx).unwrap();
        assert_eq!(
            rows.proposal(17, &mut ctx).unwrap(),
            hot.proposals().get(&17)
        );
        assert_eq!(
            rows.proposal_allocator(&mut ctx).unwrap(),
            (hot.next_proposal_id, hot.next_proposal_id_era)
        );
    }

    let rejected = rows.proposal(17, &mut ctx).unwrap().unwrap();
    assert_eq!(rejected.id, 99);
    assert_eq!(rejected.queued_at_tick, None);
    assert_eq!(rejected.not_before_tick, None);
    assert_eq!(rejected.activate_epoch, None);
    assert_eq!(rejected.timelock_ticks, 0);
    assert!(matches!(rejected.status, ProposalStatus::Rejected { .. }));

    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn business_rejection_keeps_rows_and_allocator_unchanged_without_poison() {
    let memory = MemoryBudget::new(2 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = context(&memory, &mut io);
    let base = World::new();
    let rows = GovernanceRows::new(&base, &mut ctx).unwrap();
    let event = GovernanceEvent::ShadowReport {
        proposal_id: 404,
        manifest_hash: "missing".into(),
    };
    let before = memory.used();
    let mut hot = base.clone();
    assert!(matches!(
        hot.apply_governance_event(&event),
        Err(crate::WorldError::ProposalNotFound { proposal_id: 404 })
    ));

    let Err(failure) = proposal_prepare::prepare(&rows, &event, 1 << 20, &mut ctx).unwrap() else {
        panic!("missing proposal is a business rejection");
    };
    assert!(matches!(
        failure,
        crate::world::governance_proposal_transition::ProposalTransitionFailure::NotFound {
            proposal_id: 404
        }
    ));
    assert!(!ctx.is_poisoned());
    assert_eq!(memory.used(), before);
    assert!(rows.proposal(404, &mut ctx).unwrap().is_none());
    assert_eq!(
        rows.proposal_allocator(&mut ctx).unwrap(),
        (base.next_proposal_id, base.next_proposal_id_era)
    );

    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn cancelled_contribution_drops_prepared_owner_without_installing_or_leaking() {
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let base = World::new();
    let mut setup_io = quota();
    let mut setup_ctx = context(&memory, &mut setup_io);
    let mut rows = GovernanceRows::new(&base, &mut setup_ctx).unwrap();
    let event = proposed(29);
    let before_prepare = memory.used();
    let prepared = proposal_prepare::prepare(&rows, &event, 1 << 20, &mut setup_ctx)
        .unwrap()
        .unwrap();
    let after_prepare = memory.used();
    let owner_fee = after_prepare - before_prepare;
    assert!(owner_fee > 0);

    let mut cancelled_io = quota();
    let mut cancelled_ctx =
        ControlPageContext::new(&memory, &mut cancelled_io, work(), 1_000_000, || true).unwrap();
    let before_failed_contribution = memory.used();
    assert_proposal_prepare_err(
        &prepared.contribute(&mut rows, &mut cancelled_ctx),
        "prepared.contribute(&mut rows, &mut cancelled_ctx)",
    );
    assert_eq!(memory.used(), before_failed_contribution - owner_fee);
    assert!(cancelled_ctx.is_poisoned());
    assert!(rows.proposal(29, &mut setup_ctx).unwrap().is_none());
    assert_eq!(
        rows.proposal_allocator(&mut setup_ctx).unwrap(),
        (base.next_proposal_id, base.next_proposal_id_era)
    );

    drop(cancelled_ctx);
    drop(rows);
    drop(setup_ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn constructor_budget_failure_does_not_install_partial_proposal_or_keep_fee() {
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = context(&memory, &mut io);
    let base = World::new();
    let rows = GovernanceRows::new(&base, &mut ctx).unwrap();
    let event = proposed(37);
    let before = memory.used();

    assert_proposal_prepare_err(
        &proposal_prepare::prepare(&rows, &event, 1, &mut ctx),
        "proposal_prepare::prepare(&rows, &event, 1, &mut ctx)",
    );
    assert_eq!(memory.used(), before);
    assert!(ctx.is_poisoned());

    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn ordered_numeric_insert_requires_exact_node_budget_before_allocator_update() {
    use oasis7_proto::memory_budget::{MemoryClass, requested_btree_bytes};
    use oasis7_world_state::control_page_cbor::OwnedTickProposal;

    const LIMIT: usize = 8 << 20;
    let node_bytes = requested_btree_bytes::<u64, OwnedTickProposal>(1).unwrap();
    for available in [node_bytes - 1, node_bytes] {
        let memory = MemoryBudget::new(LIMIT, 0).unwrap();
        let mut io = quota();
        let mut ctx = context(&memory, &mut io);
        let mut inspect_io = quota();
        let mut inspect = context(&memory, &mut inspect_io);
        let base = World::new();
        let mut rows = GovernanceRows::new(&base, &mut ctx).unwrap();
        let fixture_bytes = memory.used();
        let event = proposed(30);
        let prepared = proposal_prepare::prepare(&rows, &event, 1 << 20, &mut ctx)
            .unwrap()
            .unwrap();
        let filler = memory
            .reserve(LIMIT - memory.used() - available, MemoryClass::Ordinary)
            .unwrap();
        let result = prepared.contribute(&mut rows, &mut ctx);
        if available < node_bytes {
            assert_proposal_prepare_err(&result, "result");
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), fixture_bytes + filler.bytes());
            assert!(rows.proposal(30, &mut inspect).unwrap().is_none());
            assert_eq!(
                rows.proposal_allocator(&mut inspect).unwrap(),
                (base.next_proposal_id, base.next_proposal_id_era)
            );
        } else {
            result.unwrap();
            assert_eq!(memory.used(), LIMIT);
            assert_eq!(rows.proposal(30, &mut inspect).unwrap().unwrap().id, 30);
            assert_eq!(rows.proposal_allocator(&mut inspect).unwrap().0, 31);
        }
        drop(filler);
        drop(rows);
        assert_eq!(memory.used(), fixture_bytes);
    }
}

#[test]
fn latest_proposal_and_incoming_owner_reject_foreign_pools() {
    use crate::world::paged_actions::PagedActionError;

    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let foreign_memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let base = World::new();
    let mut io = quota();
    let mut ctx = context(&memory, &mut io);
    let mut foreign_io = quota();
    let mut foreign_ctx = context(&foreign_memory, &mut foreign_io);
    let mut rows = GovernanceRows::new(&base, &mut ctx).unwrap();
    let foreign_rows = GovernanceRows::new(&base, &mut foreign_ctx).unwrap();
    let foreign_fixture_bytes = foreign_memory.used();
    let event = proposed(6);
    let prepared = proposal_prepare::prepare(&foreign_rows, &event, 1 << 20, &mut foreign_ctx)
        .unwrap()
        .unwrap();
    assert!(foreign_memory.used() > foreign_fixture_bytes);
    assert!(matches!(
        prepared.contribute(&mut rows, &mut ctx),
        Err(PagedActionError::Invalid("tick proposal incoming pool"))
    ));
    assert_eq!(foreign_memory.used(), foreign_fixture_bytes);
    assert!(matches!(
        rows.proposal(6, &mut foreign_ctx),
        Err(PagedActionError::Invalid("tick proposal source pool"))
    ));
    let mut local_io = quota();
    let mut local = context(&memory, &mut local_io);
    let local_fixture_bytes = memory.used();
    assert!(rows.proposal(6, &mut local).unwrap().is_none());
    assert_eq!(
        rows.proposal_allocator(&mut local).unwrap(),
        (base.next_proposal_id, base.next_proposal_id_era)
    );
    assert_eq!(memory.used(), local_fixture_bytes);
}

#[test]
fn cancellation_at_last_poll_refunds_graph_and_nodes_before_mutation() {
    use std::cell::Cell;

    let insert = |cancel_at: Option<usize>| {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let base = World::new();
        let mut setup_io = quota();
        let mut setup = context(&memory, &mut setup_io);
        let mut rows = GovernanceRows::new(&base, &mut setup).unwrap();
        let polls = Cell::new(0);
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || {
            polls.set(polls.get() + 1);
            cancel_at == Some(polls.get())
        })
        .unwrap();
        let fixture_bytes = memory.used();
        let event = proposed(31);
        let prepared = proposal_prepare::prepare(&rows, &event, 1 << 20, &mut setup)
            .unwrap()
            .unwrap();
        let result = prepared.contribute(&mut rows, &mut ctx);
        if cancel_at.is_some() {
            assert_proposal_prepare_err(&result, "result");
            assert!(ctx.is_poisoned());
            assert!(rows.proposal(31, &mut setup).unwrap().is_none());
            assert_eq!(
                rows.proposal_allocator(&mut setup).unwrap(),
                (base.next_proposal_id, base.next_proposal_id_era)
            );
            assert_eq!(memory.used(), fixture_bytes);
        } else {
            result.unwrap();
            assert!(rows.proposal(31, &mut setup).unwrap().is_some());
            assert_eq!(rows.proposal_allocator(&mut setup).unwrap().0, 32);
        }
        drop(rows);
        assert_eq!(memory.used(), fixture_bytes);
        polls.get()
    };
    let final_poll = insert(None);
    assert!(final_poll > 1);
    assert_eq!(insert(Some(final_poll)), final_poll);
}

fn assert_proposal_prepare_err<T, E: std::fmt::Debug>(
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
