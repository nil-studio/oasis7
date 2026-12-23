//! Real Runtime proposal publication and retention. Each checkpoint has a
//! separately qualified fixture anchor. The fixtures do not prove ancestry.
use super::*;
use crate::world::formal_parent_test_support::verified_parent_for_governance_snapshot;
use crate::{ProposalDecision, SnapshotMeta, World, WorldEvent};
use oasis7_formal_protocol::controlled_authority::formal::{
    FormalWorldIdentityV1, business_index::BusinessIndexNodeReader,
};
use oasis7_world_state::codec::snapshot_cbor;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct Nodes(Arc<Mutex<BTreeMap<String, Vec<u8>>>>);

impl BusinessIndexNodeReader for Nodes {
    fn read_node(&self, digest: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.0.lock().unwrap().get(digest).cloned())
    }
}

fn scope() -> FormalWorldIdentityV1 {
    FormalWorldIdentityV1 {
        world_id: "manifest.fixture".into(),
        chain_id: "fixture.chain".into(),
        genesis_digest: "a".repeat(64),
    }
}

struct Checkpoint {
    bytes: Vec<u8>,
    snapshot: VerifiedGovernanceHistorySnapshot,
}

fn checkpoint(world: &World, position: u64) -> Checkpoint {
    project(world, position, scope(), Nodes::default())
}

fn project(world: &World, position: u64, scope: FormalWorldIdentityV1, nodes: Nodes) -> Checkpoint {
    let bytes = snapshot_cbor(&world.snapshot()).unwrap();
    let parent = verified_parent_for_governance_snapshot(&bytes, scope, position);
    let snapshot = VerifiedGovernanceHistorySnapshot::from_verified_snapshot_bytes(
        &bytes,
        world.journal.clone(),
        parent,
        Arc::new(nodes),
    )
    .unwrap();
    Checkpoint { bytes, snapshot }
}

const LIMITS: Limits = Limits {
    snapshot_bytes: 1 << 24,
    event_count: 512,
    event_bytes: 1 << 22,
    hash_bytes: 1 << 20,
};

fn read(a: &Checkpoint, b: &Checkpoint) -> Result<Publications, Error> {
    collect(&a.snapshot, &a.bytes, &b.snapshot, &b.bytes, LIMITS, || {
        Ok(())
    })
}

fn world() -> World {
    let mut world = World::new();
    world.initialize_empty_formal_history().unwrap();
    world
}

fn approve(world: &mut World, changes: bool) -> (ProposalId, String) {
    let mut manifest = world.manifest().clone();
    manifest.version += 1;
    if changes {
        manifest.content = serde_json::json!({"setting": 7, "module_changes": {}});
    }
    let id = world.propose_manifest_update(manifest, "operator").unwrap();
    let hash = world.shadow_proposal(id).unwrap();
    world
        .approve_proposal(id, "operator", ProposalDecision::Approve)
        .unwrap();
    (id, hash)
}

#[test]
fn manifest_history_distinguishes_submitted_and_applied_hashes_across_two_publications() {
    let mut world = world();
    let (id, submitted) = approve(&mut world, true);
    let base = world.current_manifest_hash().unwrap();
    let start = world.next_event_id;
    let before = checkpoint(&world, 1);
    let applied = world.apply_proposal(id).unwrap();
    assert_ne!(submitted, applied);
    let (second, second_hash) = approve(&mut world, false);
    let last = world.apply_proposal(second).unwrap();
    assert_eq!(last, second_hash);
    let after = checkpoint(&world, 2);

    let publications = read(&before, &after).unwrap();
    assert_eq!(publications.position, 2);
    assert_eq!(
        publications.from_record,
        parent(&before.snapshot).unwrap().head().unwrap().record_id
    );
    assert_eq!(
        publications.to_record,
        parent(&after.snapshot).unwrap().head().unwrap().record_id
    );
    assert_eq!(publications.changes.len(), 2);
    assert_eq!(
        publications.changes[0],
        Publication {
            proposal_id: id,
            manifest_event: (0, start),
            applied_event: (0, start + 1),
            base_hash: base.clone(),
            proposal_base_hash: base,
            proposal_hash: submitted,
            applied_hash: applied.clone(),
        }
    );
    let later = &publications.changes[1];
    assert_eq!(later.proposal_id, second);
    assert_eq!(later.base_hash, applied);
    assert_eq!(later.applied_hash, last);
    assert_eq!(later.proposal_hash, second_hash);
    assert_eq!(read(&before, &after).unwrap(), publications);
}

#[test]
fn manifest_history_rejects_cross_cut_or_unreported_changes() {
    let mut world = world();
    let before = checkpoint(&world, 1);
    assert!(
        read(&before, &checkpoint(&world, 2))
            .unwrap()
            .changes
            .is_empty()
    );
    assert_manifest_publication_err(
        read(&before, &checkpoint(&world, 3)),
        "read(&before, &checkpoint(&world, 3))",
    );
    let mut foreign = scope();
    foreign.world_id.push('x');
    let wrong = project(&world, 2, foreign, Nodes::default());
    assert_manifest_publication_err(read(&before, &wrong), "read(&before, &wrong)");
    world.manifest.version += 1;
    let after = checkpoint(&world, 2);
    assert_manifest_publication_err(read(&before, &after), "read(&before, &after)");
    assert!(matches!(
        collect(&before.snapshot, &before.bytes, &after.snapshot, &before.bytes, LIMITS, || Ok(())),
        Err(Error::Invalid(message)) if message.contains("snapshot binding")
    ));
}

#[test]
fn manifest_history_rejects_unpaired_or_rebound_events_and_proposals() {
    let mut world = world();
    let (id, _) = approve(&mut world, false);
    let before = checkpoint(&world, 1);
    world.apply_proposal(id).unwrap();
    let len = world.journal.events.len();
    let reject = |invalid: &World| {
        assert!(matches!(
            read(&before, &checkpoint(invalid, 2)),
            Err(Error::Invalid(_))
        ));
    };
    let mut truncated = world.clone();
    truncated.journal.events.pop();
    reject(&truncated);
    let mut orphan = world.clone();
    orphan.journal.events[len - 2].body =
        WorldEventBody::SnapshotCreated(SnapshotMeta { journal_len: len });
    reject(&orphan);

    let mut invalid = world.clone();
    let WorldEventBody::ManifestUpdated(update) = &mut invalid.journal.events[len - 2].body else {
        panic!("missing publication");
    };
    update.manifest.version += 1;
    reject(&invalid);

    let mut invalid = world.clone();
    let WorldEventBody::Governance(GovernanceEvent::Applied { manifest_hash, .. }) =
        &mut invalid.journal.events[len - 1].body
    else {
        panic!("missing application");
    };
    *manifest_hash = None;
    reject(&invalid);

    let mut wrong = world.clone();
    wrong.proposals.get_mut(&id).unwrap().manifest.version += 1;
    reject(&wrong);
    let mut wrong = world.clone();
    wrong.proposals.get_mut(&id).unwrap().base_manifest_hash = "b".repeat(64);
    reject(&wrong);
    let mut wrong = world.clone();
    wrong.proposals.remove(&id);
    reject(&wrong);
    let mut wrong = world.clone();
    wrong.next_proposal_id_era += 1;
    reject(&wrong);
}

#[test]
fn manifest_history_charges_cumulative_limits_and_rejects_final_cancellation() {
    let mut world = world();
    let (id, _) = approve(&mut world, false);
    let before = checkpoint(&world, 1);
    world.apply_proposal(id).unwrap();
    let after = checkpoint(&world, 2);
    for limits in [
        Limits {
            event_count: 1,
            ..LIMITS
        },
        Limits {
            snapshot_bytes: before.bytes.len() - 1,
            ..LIMITS
        },
        Limits {
            event_bytes: 1,
            ..LIMITS
        },
        Limits {
            hash_bytes: 1,
            ..LIMITS
        },
    ] {
        assert!(matches!(
            collect(
                &before.snapshot,
                &before.bytes,
                &after.snapshot,
                &after.bytes,
                limits,
                || Ok(())
            ),
            Err(Error::Capacity(_))
        ));
    }
    let attempt = |stop| {
        let mut checks = 0usize;
        let result = collect(
            &before.snapshot,
            &before.bytes,
            &after.snapshot,
            &after.bytes,
            LIMITS,
            || {
                checks += 1;
                if checks == stop {
                    return Err("cancelled".into());
                }
                Ok(())
            },
        );
        (checks, result)
    };
    let (last, result) = attempt(usize::MAX);
    assert_eq!(result.unwrap().changes.len(), 1);
    for stop in [1, last / 2, last] {
        assert!(matches!(attempt(stop).1, Err(Error::Budget(message)) if message == "cancelled"));
    }
}

#[test]
fn manifest_history_reads_pruned_publications_and_rejects_missing_archive() {
    let mut world = world();
    let before = checkpoint(&world, 1);
    // Retention may refresh only an unqualified successor. Keep the
    // preceding checkpoint attached while publishing in a fresh Tick.
    let nodes = Nodes::default();
    let anchor = parent(&before.snapshot).unwrap().clone();
    let qualified_tick = anchor.logical_tick().unwrap();
    world
        .attach_verified_formal_history(anchor, Arc::new(nodes.clone()))
        .unwrap();
    world.step().unwrap();
    // Include the entire approval publication in this checkpoint interval.
    let (id, _) = approve(&mut world, true);
    let [.., decision, queue] = world.journal.events.as_slice() else {
        panic!("missing approval publication");
    };
    assert!(matches!(decision.body, WorldEventBody::Governance(
        GovernanceEvent::Approved { proposal_id, decision: ProposalDecision::Approve, .. }
    ) if proposal_id == id));
    assert!(matches!(queue.body, WorldEventBody::Governance(
        GovernanceEvent::Queued { proposal_id, .. }
    ) if proposal_id == id));
    let archived = [decision.id, queue.id, world.next_event_id];
    let applied = world.apply_proposal(id).unwrap();
    assert!(
        world
            .latest_tick_consensus_record()
            .unwrap()
            .block
            .header
            .tick
            > qualified_tick
    );
    for _ in 0..256 {
        let event_id = world.next_event_id;
        world.journal.events.push(WorldEvent {
            id: event_id,
            time: world.state.time,
            caused_by: None,
            body: WorldEventBody::SnapshotCreated(SnapshotMeta {
                journal_len: event_id as usize,
            }),
        });
        (world.next_event_id_era, world.next_event_id) =
            advance((world.next_event_id_era, event_id)).unwrap();
    }
    let plan = world.prepare_formal_retention_candidate().unwrap();
    for event_id in archived {
        assert!(plan.journal_events_to_prune.contains(&(0, event_id)));
    }
    for write in &plan.delta.as_ref().unwrap().node_writes {
        nodes
            .0
            .lock()
            .unwrap()
            .insert(write.digest.clone(), write.bytes.clone());
    }
    world.apply_formal_retention_plan(&plan).unwrap();
    assert!(
        world
            .journal
            .events
            .iter()
            .all(|event| !archived.contains(&event.id))
    );
    let after = project(&world, 2, scope(), nodes);
    let changes = read(&before, &after).unwrap().changes;
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].applied_hash, applied);
    assert_eq!(checked(&before, &after).unwrap().changes, changes);
    let missing = checkpoint(&world, 2);
    assert_manifest_publication_err(read(&before, &missing), "read(&before, &missing)");
    assert_manifest_publication_err(checked(&before, &missing), "checked(&before, &missing)");
}

#[test]
fn manifest_history_rejects_unreported_application_even_if_final_digest_matches() {
    let mut world = world();
    let id = world
        .propose_manifest_update(world.manifest().clone(), "operator")
        .unwrap();
    world.shadow_proposal(id).unwrap();
    world
        .approve_proposal(id, "operator", ProposalDecision::Approve)
        .unwrap();
    let before = checkpoint(&world, 1);
    let mut silent = world.clone();
    world.apply_proposal(id).unwrap();
    assert_eq!(
        read(&before, &checkpoint(&world, 2)).unwrap().changes.len(),
        1
    );
    silent.proposals = world.proposals.clone();
    assert!(matches!(
        read(&before, &checkpoint(&silent, 2)),
        Err(Error::Invalid(message)) if message.contains("unreported")
    ));
}

#[test]
fn same_interval_submission_and_reports_must_match_the_original_payload() {
    let mut world = world();
    let before = checkpoint(&world, 1);
    let (id, submitted) = approve(&mut world, true);
    let applied = world.apply_proposal(id).unwrap();
    let facts = read(&before, &checkpoint(&world, 2)).unwrap();
    assert_eq!(facts.changes[0].proposal_hash, submitted);
    assert_ne!(applied, submitted);
    let mut wrong = world.clone();
    wrong
        .proposals
        .get_mut(&id)
        .unwrap()
        .manifest
        .content
        .as_object_mut()
        .unwrap()
        .remove("module_changes");
    assert_manifest_publication_err(
        read(&before, &checkpoint(&wrong, 2)),
        "read(&before, &checkpoint(&wrong, 2))",
    );

    for phase in 0..3 {
        let mut wrong = world.clone();
        let event = wrong
            .journal
            .events
            .iter_mut()
            .find(|event| {
                matches!(
                    (phase, &event.body),
                    (
                        0,
                        WorldEventBody::Governance(GovernanceEvent::Proposed { .. })
                    ) | (
                        1,
                        WorldEventBody::Governance(GovernanceEvent::ShadowReport { .. })
                    ) | (
                        2,
                        WorldEventBody::Governance(GovernanceEvent::Queued { .. })
                    )
                )
            })
            .unwrap();
        match &mut event.body {
            WorldEventBody::Governance(
                GovernanceEvent::ShadowReport { manifest_hash, .. }
                | GovernanceEvent::Queued { manifest_hash, .. },
            ) => *manifest_hash = applied.clone(),
            _ => event.body = WorldEventBody::SnapshotCreated(SnapshotMeta { journal_len: 0 }),
        }
        assert_manifest_publication_err(
            read(&before, &checkpoint(&wrong, 2)),
            "read(&before, &checkpoint(&wrong, 2))",
        );
    }
}

#[test]
fn previously_approved_proposals_share_a_submission_base_but_not_an_application_predecessor() {
    let mut world = world();
    let initial = world.current_manifest_hash().unwrap();
    let (first, _) = approve(&mut world, true);
    let (second, _) = approve(&mut world, false);
    let before = checkpoint(&world, 1);
    let intermediate = world.apply_proposal(first).unwrap();
    let final_hash = world.apply_proposal(second).unwrap();
    let facts = read(&before, &checkpoint(&world, 2)).unwrap();
    assert_eq!(facts.changes[0].proposal_base_hash, initial);
    assert_eq!(facts.changes[1].proposal_base_hash, initial);
    assert_eq!(facts.changes[1].base_hash, intermediate);
    assert_eq!(facts.changes[1].applied_hash, final_hash);
}

fn checked(a: &Checkpoint, b: &Checkpoint) -> Result<Publications, Error> {
    Publications::collect_with_approvals(
        &a.snapshot,
        &a.bytes,
        &b.snapshot,
        &b.bytes,
        LIMITS,
        || Ok(()),
    )
}

#[test]
fn ordinary_approval_history_accepts_each_boundary_and_shared_submission_base() {
    let mut world = world();
    let start = checkpoint(&world, 1);
    let mut manifest = world.manifest().clone();
    manifest.version += 1;
    let id = world.propose_manifest_update(manifest, "author").unwrap();
    let submitted = checkpoint(&world, 2);
    world.shadow_proposal(id).unwrap();
    let shadow = checkpoint(&world, 3);
    world
        .approve_proposal(id, "reviewer", ProposalDecision::Approve)
        .unwrap();
    let (other, _) = approve(&mut world, true);
    let queued = checkpoint(&world, 4);
    for (from, to) in [
        (&start, &submitted),
        (&submitted, &shadow),
        (&shadow, &queued),
    ] {
        assert!(checked(from, to).unwrap().changes.is_empty());
    }
    let first = world.apply_proposal(id).unwrap();
    world.apply_proposal(other).unwrap();
    let after = checkpoint(&world, 5);
    let facts = checked(&queued, &after).unwrap();
    assert_eq!(facts, read(&queued, &after).unwrap());
    assert_eq!(facts.changes.len(), 2);
    assert_eq!(facts.changes[1].base_hash, first);
    assert_ne!(facts.changes[1].proposal_base_hash, first);
    let combined = checked(&start, &checkpoint(&world, 2)).unwrap();
    assert_eq!(combined.changes, facts.changes);
}

#[test]
fn approval_history_checks_unapplied_changes_and_untouched_rows() {
    let mut world = world();
    let (id, _) = approve(&mut world, false);
    let before = checkpoint(&world, 1);
    let (second, _) = approve(&mut world, true);
    assert!(
        checked(&before, &checkpoint(&world, 2))
            .unwrap()
            .changes
            .is_empty()
    );
    for variant in 0..8 {
        let mut changed = world.clone();
        let row = changed.proposals.get_mut(&second).unwrap();
        match variant {
            0 => row.queued_at_tick = None,
            1 => row.activate_epoch = Some(u64::MAX),
            2 => row.not_before_tick = None,
            3 => {
                let ProposalStatus::Approved { approver, .. } = &mut row.status else {
                    panic!()
                };
                approver.push('x');
            }
            4 => changed.proposals.get_mut(&id).unwrap().author.push('x'),
            5 => {
                changed.proposals.remove(&id);
            }
            6 => changed.next_proposal_id += 1,
            _ => changed.proposals.get_mut(&id).unwrap().manifest.version += 1,
        }
        let after = checkpoint(&changed, 2);
        // The old reader reports only applications, preserving its contract.
        assert!(read(&before, &after).unwrap().changes.is_empty());
        assert!(matches!(checked(&before, &after), Err(Error::Invalid(_))));
    }
}

#[test]
fn approval_history_rejects_an_unreported_approval_between_steps() {
    let mut world = world();
    let id = world
        .propose_manifest_update(world.manifest().clone(), "author")
        .unwrap();
    world.shadow_proposal(id).unwrap();
    let before = checkpoint(&world, 1);
    let mut forged = world.clone();
    world
        .approve_proposal(id, "reviewer", ProposalDecision::Approve)
        .unwrap();
    forged.proposals.insert(id, world.proposals[&id].clone());
    let after = checkpoint(&forged, 2);
    assert!(read(&before, &after).unwrap().changes.is_empty());
    assert_manifest_publication_err(checked(&before, &after), "checked(&before, &after)");
    assert!(checked(&before, &checkpoint(&world, 2)).is_ok());
}

#[test]
fn approval_history_rejects_missing_rejected_reordered_and_duplicate_stages() {
    let mut world = world();
    let before = checkpoint(&world, 1);
    let (id, _) = approve(&mut world, true);
    world.apply_proposal(id).unwrap();
    let approved = world
        .journal
        .events
        .iter()
        .position(|event| {
            matches!(
                event.body,
                WorldEventBody::Governance(GovernanceEvent::Approved { .. })
            )
        })
        .unwrap();
    let shadow = approved - 1;
    let queue = approved + 1;
    for variant in 0..7 {
        let mut changed = world.clone();
        let events = &mut changed.journal.events;
        let replace = WorldEventBody::SnapshotCreated(SnapshotMeta { journal_len: 0 });
        match variant {
            0 => events[approved].body = replace,
            1 => events[queue].body = replace,
            2 => events[shadow].body = replace,
            3 => {
                events[approved].body = WorldEventBody::Governance(GovernanceEvent::Approved {
                    proposal_id: id,
                    approver: "operator".into(),
                    decision: ProposalDecision::Reject {
                        reason: "denied".into(),
                    },
                })
            }
            4 => {
                events[approved].body = world.journal.events[queue].body.clone();
                events[queue].body = world.journal.events[approved].body.clone();
            }
            5 => events[approved].body = world.journal.events[shadow].body.clone(),
            _ => events[approved].body = world.journal.events[queue].body.clone(),
        }
        let after = checkpoint(&changed, 2);
        assert_eq!(read(&before, &after).unwrap().changes.len(), 1);
        assert!(matches!(checked(&before, &after), Err(Error::Invalid(_))));
    }
}

#[test]
fn approval_history_accepts_rejection_and_rejects_later_application() {
    let mut world = world();
    let before = checkpoint(&world, 1);
    let (id, _) = approve(&mut world, false);
    let approved = world.clone();
    world
        .approve_proposal(
            id,
            "reviewer",
            ProposalDecision::Reject {
                reason: "withdrawn".into(),
            },
        )
        .unwrap();
    let after = checkpoint(&world, 2);
    assert!(checked(&before, &after).unwrap().changes.is_empty());
    let mut forged = approved;
    forged.apply_proposal(id).unwrap();
    // Preserve the original publication pair and the exact event cursors.
    // The earlier decision now rejects the proposal.
    let rejection = world.journal.events.last().unwrap().body.clone();
    let approval = forged
        .journal
        .events
        .iter()
        .position(|event| {
            matches!(
                event.body,
                WorldEventBody::Governance(GovernanceEvent::Approved { .. })
            )
        })
        .unwrap();
    forged.journal.events[approval].body = rejection;
    forged.journal.events[approval + 1].body =
        WorldEventBody::SnapshotCreated(SnapshotMeta { journal_len: 0 });
    let forged = checkpoint(&forged, 2);
    assert_eq!(read(&before, &forged).unwrap().changes.len(), 1);
    assert_manifest_publication_err(checked(&before, &forged), "checked(&before, &forged)");
}

#[test]
fn approval_history_checks_delay_against_the_application_tick_and_policy() {
    let base_world = world();
    for (timelock, epochs) in [(2, 1), (1, 2)] {
        let mut world = base_world.clone();
        world
            .set_governance_execution_policy(crate::GovernanceExecutionPolicy {
                timelock_ticks: timelock,
                epoch_length_ticks: 1,
                activation_delay_epochs: epochs,
                ..Default::default()
            })
            .unwrap();
        let before = checkpoint(&world, 1);
        let (id, _) = approve(&mut world, false);
        let queued = checkpoint(&world, 2);
        assert!(checked(&before, &queued).unwrap().changes.is_empty());
        let Err(apply_err) = world.apply_proposal(id) else {
            panic!("timelocked proposal must fail early apply");
        };
        assert!(!format!("{apply_err:?}").is_empty());
        let mut wrong = world.clone();
        let WorldEventBody::Governance(GovernanceEvent::Queued {
            timelock_ticks,
            not_before_tick,
            ..
        }) = &mut wrong.journal.events.last_mut().unwrap().body
        else {
            panic!()
        };
        *timelock_ticks = 0;
        *not_before_tick = 0;
        let row = wrong.proposals.get_mut(&id).unwrap();
        row.timelock_ticks = 0;
        row.not_before_tick = Some(0);
        assert_manifest_publication_err(
            checked(&before, &checkpoint(&wrong, 2)),
            "checked(&before, &checkpoint(&wrong, 2))",
        );

        // Advance the fixture clock without inserting intervening journal rows.
        world.state.time = 2;
        world.apply_proposal(id).unwrap();
        let valid = checkpoint(&world, 3);
        assert!(checked(&queued, &valid).is_ok());
        let count = world.journal.events.len();
        for event in &mut world.journal.events[count - 2..] {
            event.time = 1;
        }
        let early = checkpoint(&world, 3);
        assert_eq!(read(&queued, &early).unwrap().changes.len(), 1);
        assert_manifest_publication_err(checked(&queued, &early), "checked(&queued, &early)");
    }
}

#[test]
fn approval_history_preserves_budget_failure_and_cancellation() {
    let mut world = world();
    let before = checkpoint(&world, 1);
    approve(&mut world, false);
    let after = checkpoint(&world, 2);
    let attempt = |limits, stop| {
        let mut checks = 0;
        let result = Publications::collect_with_approvals(
            &before.snapshot,
            &before.bytes,
            &after.snapshot,
            &after.bytes,
            limits,
            || {
                checks += 1;
                if checks == stop {
                    Err("cancelled".into())
                } else {
                    Ok(())
                }
            },
        );
        (checks, result)
    };
    let (count, result) = attempt(LIMITS, usize::MAX);
    assert!(result.unwrap().changes.is_empty());
    for stop in [1, count / 2, count - 1, count] {
        assert!(matches!(attempt(LIMITS, stop).1, Err(Error::Budget(_))));
    }
    for limits in [
        Limits {
            hash_bytes: 1,
            ..LIMITS
        },
        Limits {
            event_bytes: 1,
            ..LIMITS
        },
        Limits {
            event_count: 1,
            ..LIMITS
        },
        Limits {
            snapshot_bytes: 1,
            ..LIMITS
        },
    ] {
        assert!(matches!(
            attempt(limits, usize::MAX).1,
            Err(Error::Capacity(_))
        ));
    }
}

fn assert_manifest_publication_err<T>(result: Result<T, Error>, context: &str) {
    let Err(err) = result else {
        panic!("expected GovernanceHistoryVerificationError ({context}), got Ok");
    };
    match err {
        Error::Invalid(msg) | Error::Capacity(msg) | Error::Budget(msg) => {
            assert!(!msg.is_empty(), "{context}: empty verification error");
        }
    }
}
