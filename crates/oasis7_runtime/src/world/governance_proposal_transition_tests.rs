use super::*;
use oasis7_world_state::manifest::Manifest;
use std::convert::Infallible;

fn proposal(status: ProposalStatus) -> Proposal {
    Proposal {
        id: 17,
        author: "alice".to_owned(),
        base_manifest_hash: "base-hash".to_owned(),
        manifest: Manifest::default(),
        patch: None,
        queued_at_tick: Some(11),
        not_before_tick: Some(15),
        activate_epoch: Some(3),
        timelock_ticks: 4,
        status,
    }
}

fn plan<'a>(
    input: ProposalTransitionInput<'a>,
    previous: Option<&'a Proposal>,
    next_proposal_id: ProposalId,
    next_proposal_id_era: u64,
) -> Result<ProposalTransitionPlan<'a>, ProposalTransitionFailure<'a>> {
    match plan_proposal_transition(
        input,
        previous,
        next_proposal_id,
        next_proposal_id_era,
        |_| Ok::<(), Infallible>(()),
    ) {
        Ok(result) => result,
        Err(never) => match never {},
    }
}

#[test]
fn proposed_plan_preserves_preview_allocator_and_embedded_event_id_rules() {
    let manifest = Manifest::default();
    let allocated = plan(
        ProposalTransitionInput::Proposed {
            proposal_id: 7,
            author: "alice",
            base_manifest_hash: "base",
            manifest: &manifest,
            patch: &None,
        },
        None,
        7,
        3,
    )
    .expect("proposal plan");
    assert_eq!(allocated.fields.id, 7);
    assert!(matches!(
        allocated.fields.status,
        ProposalStatusView::Proposed
    ));
    assert!(matches!(
        allocated.allocator_update(),
        Some(ProposalAllocatorUpdate {
            next_proposal_id: 8,
            next_proposal_id_era: 3,
        })
    ));

    let externally_numbered = plan(
        ProposalTransitionInput::Proposed {
            proposal_id: 12,
            author: "bob",
            base_manifest_hash: "base",
            manifest: &manifest,
            patch: &None,
        },
        None,
        7,
        3,
    )
    .expect("proposal plan with supplied id");
    assert!(matches!(
        externally_numbered.allocator_update(),
        Some(ProposalAllocatorUpdate {
            next_proposal_id: 13,
            next_proposal_id_era: 3,
        })
    ));

    let rollover = plan(
        ProposalTransitionInput::Proposed {
            proposal_id: u64::MAX,
            author: "carol",
            base_manifest_hash: "base",
            manifest: &manifest,
            patch: &None,
        },
        None,
        u64::MAX,
        9,
    )
    .expect("proposal allocator rollover");
    assert!(matches!(
        rollover.allocator_update(),
        Some(ProposalAllocatorUpdate {
            next_proposal_id: 1,
            next_proposal_id_era: 10,
        })
    ));
}

#[test]
fn shadow_approval_and_queue_share_one_borrowed_status_transition() {
    let original = proposal(ProposalStatus::Proposed);
    let shadowed = plan(
        ProposalTransitionInput::ShadowReport {
            proposal_id: 17,
            manifest_hash: "shadow-hash",
        },
        Some(&original),
        1,
        0,
    )
    .expect("shadow transition");
    assert!(matches!(
        shadowed.fields.status,
        ProposalStatusView::Shadowed {
            manifest_hash: "shadow-hash"
        }
    ));
    assert_eq!(shadowed.fields.queued_at_tick, Some(11));
    assert_eq!(shadowed.allocator_update(), None);

    let shadowed_proposal = shadowed.fields.into_hot_proposal();
    let decision = ProposalDecision::Approve;
    let approved = plan(
        ProposalTransitionInput::Approved {
            proposal_id: 17,
            approver: "board",
            decision: &decision,
        },
        Some(&shadowed_proposal),
        1,
        0,
    )
    .expect("approval transition");
    assert!(matches!(
        approved.fields.status,
        ProposalStatusView::Approved {
            manifest_hash: "shadow-hash",
            approver: "board"
        }
    ));
    assert_eq!(approved.fields.queued_at_tick, Some(11));

    let approved_proposal = approved.fields.into_hot_proposal();
    let queued = plan(
        ProposalTransitionInput::Queued {
            proposal_id: 17,
            manifest_hash: "shadow-hash",
            queued_at_tick: 12,
            not_before_tick: 15,
            activate_epoch: 4,
            timelock_ticks: 3,
        },
        Some(&approved_proposal),
        1,
        0,
    )
    .expect("queue transition");
    assert_eq!(queued.fields.queued_at_tick, Some(12));
    assert_eq!(queued.fields.not_before_tick, Some(15));
    assert_eq!(queued.fields.activate_epoch, Some(4));
    assert_eq!(queued.fields.timelock_ticks, 3);
    assert!(matches!(
        queued.fields.status,
        ProposalStatusView::Approved { .. }
    ));
}

#[test]
fn queue_rejection_order_is_status_then_hash_then_timeline() {
    let proposed = proposal(ProposalStatus::Proposed);
    assert!(matches!(
        plan(
            ProposalTransitionInput::Queued {
                proposal_id: 17,
                manifest_hash: "wrong",
                queued_at_tick: 20,
                not_before_tick: 10,
                activate_epoch: 4,
                timelock_ticks: 3,
            },
            Some(&proposed),
            1,
            0,
        ),
        Err(ProposalTransitionFailure::InvalidState {
            expected: "approved",
            found: ProposalStatusKind::Proposed,
            ..
        })
    ));

    let approved = proposal(ProposalStatus::Approved {
        manifest_hash: "approved-hash".to_owned(),
        approver: "board".to_owned(),
    });
    assert!(matches!(
        plan(
            ProposalTransitionInput::Queued {
                proposal_id: 17,
                manifest_hash: "wrong-hash",
                queued_at_tick: 20,
                not_before_tick: 10,
                activate_epoch: 4,
                timelock_ticks: 3,
            },
            Some(&approved),
            1,
            0,
        ),
        Err(ProposalTransitionFailure::QueuedHashDrift {
            approved_hash: "approved-hash",
            queued_hash: "wrong-hash",
            ..
        })
    ));
    assert!(matches!(
        plan(
            ProposalTransitionInput::Queued {
                proposal_id: 17,
                manifest_hash: "approved-hash",
                queued_at_tick: 20,
                not_before_tick: 10,
                activate_epoch: 4,
                timelock_ticks: 3,
            },
            Some(&approved),
            1,
            0,
        ),
        Err(ProposalTransitionFailure::InvalidTimeline {
            queued_at_tick: 20,
            not_before_tick: 10,
            ..
        })
    ));
}

#[test]
fn rejection_clears_all_queue_fields_and_applied_uses_approved_hash_fallback() {
    let proposed = proposal(ProposalStatus::Shadowed {
        manifest_hash: "shadow-hash".to_owned(),
    });
    let decision = ProposalDecision::Reject {
        reason: "declined".to_owned(),
    };
    let rejected = plan(
        ProposalTransitionInput::Approved {
            proposal_id: 17,
            approver: "board",
            decision: &decision,
        },
        Some(&proposed),
        1,
        0,
    )
    .expect("reject transition");
    assert_eq!(rejected.fields.queued_at_tick, None);
    assert_eq!(rejected.fields.not_before_tick, None);
    assert_eq!(rejected.fields.activate_epoch, None);
    assert_eq!(rejected.fields.timelock_ticks, 0);
    assert!(matches!(
        rejected.fields.status,
        ProposalStatusView::Rejected { reason: "declined" }
    ));

    let approved = proposal(ProposalStatus::Approved {
        manifest_hash: "approved-hash".to_owned(),
        approver: "board".to_owned(),
    });
    let applied = plan(
        ProposalTransitionInput::Applied {
            proposal_id: 17,
            manifest_hash: None,
        },
        Some(&approved),
        1,
        0,
    )
    .expect("applied transition");
    assert!(matches!(
        applied.fields.status,
        ProposalStatusView::Applied {
            manifest_hash: "approved-hash"
        }
    ));
}

#[test]
fn absence_and_hot_errors_keep_the_original_variants_and_messages() {
    assert!(matches!(
        plan(
            ProposalTransitionInput::ShadowReport {
                proposal_id: 17,
                manifest_hash: "shadow",
            },
            None,
            1,
            0,
        ),
        Err(ProposalTransitionFailure::NotFound { proposal_id: 17 })
    ));

    let proposed = proposal(ProposalStatus::Proposed);
    let decision = ProposalDecision::Approve;
    let invalid = plan(
        ProposalTransitionInput::Approved {
            proposal_id: 17,
            approver: "board",
            decision: &decision,
        },
        Some(&proposed),
        1,
        0,
    )
    .expect_err("non-shadowed proposal must reject approval");
    assert!(matches!(
        invalid,
        ProposalTransitionFailure::InvalidState {
            expected: "shadowed",
            found: ProposalStatusKind::Proposed,
            ..
        }
    ));
    assert!(matches!(
        invalid.into_hot_world_error(),
        WorldError::ProposalInvalidState {
            expected,
            found,
            ..
        } if expected == "shadowed" && found == "proposed"
    ));

    let approved = proposal(ProposalStatus::Approved {
        manifest_hash: "h1".to_owned(),
        approver: "board".to_owned(),
    });
    let drift = plan(
        ProposalTransitionInput::Queued {
            proposal_id: 17,
            manifest_hash: "h2",
            queued_at_tick: 6,
            not_before_tick: 7,
            activate_epoch: 1,
            timelock_ticks: 1,
        },
        Some(&approved),
        1,
        0,
    )
    .expect_err("hash drift must reject queue");
    assert!(matches!(
        drift.into_hot_world_error(),
        WorldError::GovernancePolicyInvalid { reason }
            if reason == "queued manifest hash drift: proposal_id=17 approved=h1 queued=h2"
    ));
}

#[test]
fn work_callback_failure_stays_outside_business_failure() {
    let previous = proposal(ProposalStatus::Approved {
        manifest_hash: "hash".to_owned(),
        approver: "board".to_owned(),
    });
    let result = plan_proposal_transition(
        ProposalTransitionInput::Queued {
            proposal_id: 17,
            manifest_hash: "hash",
            queued_at_tick: 4,
            not_before_tick: 3,
            activate_epoch: 1,
            timelock_ticks: 1,
        },
        Some(&previous),
        1,
        0,
        |_| Err("budget-exhausted"),
    );
    assert!(matches!(result, Err("budget-exhausted")));
}
