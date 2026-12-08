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
    assert!(prepared.contribute(&mut rows, &mut cancelled_ctx).is_err());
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

    assert!(proposal_prepare::prepare(&rows, &event, 1, &mut ctx).is_err());
    assert_eq!(memory.used(), before);
    assert!(ctx.is_poisoned());

    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}
