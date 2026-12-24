//! Actual queue original -> ordinary governance gate; no formal-success claim.
use super::*;
use crate::world::World;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, owner_world, pages, parent, quota, work},
};
use crate::{Action, ActionEnvelope, WorldError};
use oasis7_agent_api::world_action::{
    GeoPos, GovernanceAuthorizationV1, governance_validator_admission_auth_required,
};
use oasis7_formal_protocol::incremental_execution::{ExecutionError, ExecutionTransaction};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_world_state::control_page_cbor::{ControlPageContext, indexed_action_count};
use std::collections::BTreeMap;

pub(in super::super) fn proof() -> GovernanceAuthorizationV1 {
    // Intentionally structurally invalid. Ordinary qualification must reject
    // before touching signing bytes or changing that original error priority.
    GovernanceAuthorizationV1 {
        schema_version: 0,
        world_id: String::new(),
        chain_id: String::new(),
        genesis_digest: String::new(),
        parent_position: 0,
        parent_record_id: String::new(),
        parent_state_root: String::new(),
        policy_digest: String::new(),
        controller_account_id: String::new(),
        nonce: 0,
        valid_from_position: 0,
        valid_through_position: 0,
        signatures: BTreeMap::new(),
    }
}
fn owner(world: World, p: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, p);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut io, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}
pub(in super::super) fn required_actions() -> Vec<Action> {
    // The legacy corpus covers 90 variants; the two rotation actions have a
    // separate independent ABI oracle. Feed both through the original classifier.
    let mut actions:Vec<Action>=serde_json::from_str(include_str!(
        "../../../oasis7_agent_api/src/world_action/test_data/action_serde_legacy_v1/action-all-variants-v1.json"
    )).unwrap();
    let rotations: serde_json::Value = serde_json::from_str(include_str!(
        "../../../oasis7_agent_api/src/world_action/test_data/action_serde_v2_rotation.json"
    ))
    .unwrap();
    for sample in rotations["samples"].as_array().unwrap() {
        actions.push(serde_json::from_str(sample["wire_json"].as_str().unwrap()).unwrap());
    }
    let required: Vec<_> = actions
        .into_iter()
        .filter(governance_validator_admission_auth_required)
        .collect();
    assert_eq!(required.len(), 6);
    required
}
fn original_error(world: &World, envelope: &ActionEnvelope) -> Option<String> {
    world
        .validate_governance_action_authorization(envelope)
        .err()
        .map(|error| format!("{error:?}"))
}

#[test]
fn actual_front_ordinary_governance_matches_hot_for_all_required_actions_and_metadata_priority() {
    let register = || Action::RegisterAgent {
        agent_id: "ordinary".into(),
        pos: GeoPos::new(0, 0, 0),
    };
    let mut inputs = vec![(register(), false), (register(), true)];
    for action in required_actions() {
        inputs.push((action.clone(), false));
        inputs.push((action, true));
    }
    let mut base_world = World::new();
    // A nonzero latest nonce is retained as ordinary DATA, never cloned or
    // advanced by this front check. No formal parent is fabricated.
    base_world
        .state
        .governance_authorization_nonces
        .insert("controller".into(), 73);
    for (action, has_proof) in inputs {
        let envelope = ActionEnvelope {
            id: 7,
            action,
            governance_authorization: has_proof.then(proof),
            committed_recipe_origin: None,
        };
        let mut world = base_world.clone();
        let expected = original_error(&world, &envelope);
        world.pending_actions.push_back(envelope.clone());
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let owner = owner(world, &p);
        let metadata = owner.metadata();
        let mut io = quota();
        let cancel: Box<dyn FnMut() -> bool> = Box::new(|| false);
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, cancel).unwrap();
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
        let frame =
            TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin ordinary frame"));
        let front = frame.next_front(8 << 20).unwrap().unwrap();
        assert_eq!(&*front.original, &envelope);
        assert_eq!(
            control
                .with_control(|tx, source, _, ctx| indexed_action_count(tx, source, ctx))
                .unwrap(),
            0
        );
        let result = frame.validate_front_governance(&front, 8 << 20);
        match (expected, result) {
            (None, Ok(())) => assert!(!control.with_io(|_, _, _, ctx| ctx.is_poisoned())),
            (Some(expected), Err(PagedActionError::Effects(failure))) => {
                assert_eq!(format!("{:?}", failure.world_error().unwrap()), expected);
                assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
            }
            _ => panic!("ordinary paid gate differs from original Hot priority"),
        }
        assert_eq!(
            owner.metadata(),
            metadata,
            "candidate front was installed before Ready"
        );
        assert_eq!(
            owner
                .state()
                .world
                .state
                .governance_authorization_nonces
                .get("controller"),
            Some(&73)
        );
        drop(front);
        drop(frame);
        drop(control);
        drop(ctx);
        drop(tx);
        drop(owner);
        drop(sink);
        drop(p);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn governance_error_graph_is_prepaid_at_zero_n_minus_one_n_and_outlives_actual_context() {
    let envelope = ActionEnvelope {
        id: 7,
        action: Action::ApproveGovernanceValidatorAdmission {
            controller_account_id: "controller".into(),
            candidate_id: "candidate".into(),
        },
        governance_authorization: None,
        committed_recipe_origin: None,
    };
    let WorldError::GovernancePolicyInvalid { reason } = World::new()
        .validate_governance_action_authorization(&envelope)
        .unwrap_err()
    else {
        panic!("Hot missing-proof classification");
    };
    let n = size_of::<WorldError>() + reason.len();
    let mut base_world = World::new();
    base_world.pending_actions.push_back(envelope);
    for available in [0, n - 1, n] {
        const LIMIT: usize = 256 << 20;
        let memory = MemoryBudget::new(LIMIT, 0).unwrap();
        let p = pages(&memory);
        let world = base_world.clone();
        let owner = owner(world, &p);
        let mut io = quota();
        let cancel: Box<dyn FnMut() -> bool> = Box::new(|| false);
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, cancel).unwrap();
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
        let frame =
            TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin ordinary frame"));
        let front = frame.next_front(8 << 20).unwrap().unwrap();
        let filler = memory
            .reserve(LIMIT - memory.used() - available, MemoryClass::Ordinary)
            .unwrap();
        let before = memory.used();
        let result = frame.validate_front_governance(&front, 8 << 20);
        assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        let retained = if available < n {
            assert!(matches!(
                result,
                Err(PagedActionError::Execution(ExecutionError::Memory(_)))
            ));
            assert_eq!(memory.used(), before);
            None
        } else {
            let failure = match result {
                Err(PagedActionError::Effects(failure)) => failure,
                _ => panic!("missing paid original error"),
            };
            assert_eq!(memory.used(), before + n);
            Some(failure)
        };
        drop(filler);
        drop(front);
        drop(frame);
        drop(control);
        drop(ctx);
        drop(tx);
        drop(owner);
        drop(sink);
        drop(p);
        if let Some(failure) = retained {
            assert!(
                matches!(failure.world_error(),Some(WorldError::GovernancePolicyInvalid{reason:r}) if r==&reason)
            );
            assert_eq!(memory.used(), n);
            drop(failure);
        }
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn foreign_actual_queue_original_cannot_enter_another_frames_governance_gate() {
    let foreign_memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let foreign_front = {
        let p = pages(&foreign_memory);
        let mut world = World::new();
        world.submit_action(Action::RegisterAgent {
            agent_id: "foreign".into(),
            pos: GeoPos::new(0, 0, 0),
        });
        let owner = owner(world, &p);
        let mut io = quota();
        let cancel: Box<dyn FnMut() -> bool> = Box::new(|| false);
        let mut ctx =
            ControlPageContext::new(&foreign_memory, &mut io, work(), 1_000_000, cancel).unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [8; 32],
            &p,
            &foreign_memory,
            limits(),
        )
        .unwrap();
        let mut sink = p.clone();
        let control =
            IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
        let frame =
            TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("foreign ordinary frame"));
        frame.next_front(8 << 20).unwrap().unwrap()
    };
    assert!(foreign_memory.used() > 0);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let owner = owner(World::new(), &p);
    let mut io = quota();
    let cancel: Box<dyn FnMut() -> bool> = Box::new(|| false);
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, cancel).unwrap();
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
    let frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("ordinary frame"));
    let before = memory.used();
    assert!(matches!(
        frame.validate_front_governance(&foreign_front, 8 << 20),
        Err(PagedActionError::Invalid("tick governance front pool"))
    ));
    assert_eq!(memory.used(), before);
    assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    drop(frame);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(p);
    assert_eq!(memory.used(), 0);
    drop(foreign_front);
    assert_eq!(foreign_memory.used(), 0);
}

#[test]
fn gated_fifo_uses_original_then_frame_proposal_reads_latest_candidate() {
    use crate::{GovernanceEvent, ProposalStatus};
    use oasis7_world_state::manifest::Manifest;

    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut world = World::new();
    let original = ActionEnvelope {
        id: 1,
        action: Action::RegisterAgent {
            agent_id: "original".into(),
            pos: GeoPos::new(0, 0, 0),
        },
        governance_authorization: None,
        committed_recipe_origin: None,
    };
    world.pending_actions.push_back(original.clone());
    world.pending_actions.push_back(ActionEnvelope {
        id: 2,
        governance_authorization: Some(proof()),
        ..original.clone()
    });
    let owner = owner(world, &p);
    let metadata = owner.metadata();
    let mut io = quota();
    let cancel: Box<dyn FnMut() -> bool> = Box::new(|| false);
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, cancel).unwrap();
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
    let mut frame = TickFrame::begin(&owner, &control).unwrap();
    let front = frame.next_governance_front(8 << 20, 8192).unwrap().unwrap();
    assert_eq!(*front.original, original);
    let events = [
        GovernanceEvent::Proposed {
            proposal_id: 11,
            author: "proposal-author".into(),
            base_manifest_hash: "base".into(),
            manifest: Manifest {
                version: 2,
                content: serde_json::json!({"enabled": true}),
            },
            patch: None,
        },
        GovernanceEvent::ShadowReport {
            proposal_id: 11,
            manifest_hash: "shadow".into(),
        },
    ];
    frame.ensure_tick_journal_stage().unwrap();
    let missing = GovernanceEvent::ShadowReport {
        proposal_id: 9,
        manifest_hash: "missing".into(),
    };
    assert!(matches!(
        frame.prepare_governed_proposal(&missing, 1 << 20).unwrap(),
        Err(
            crate::world::governance_proposal_transition::ProposalTransitionFailure::NotFound {
                proposal_id: 9,
            }
        )
    ));
    assert!(!control.with_io(|_, _, _, ctx| ctx.is_poisoned()));

    let mut hot = owner_world(&owner).clone();
    hot.state.time = frame.clock.time();
    for event in &events {
        let expected = hot
            .append_event(crate::WorldEventBody::Governance(event.clone()), None)
            .unwrap();
        let prepared = frame
            .prepare_governed_proposal(event, 1 << 20)
            .unwrap()
            .unwrap();
        assert_eq!(frame.publish_governed_proposal(prepared).unwrap(), expected);
    }
    let stage = frame.commands.stage.as_ref().unwrap();
    assert_eq!(
        stage.indexed_lifecycle_fields_for_test().2,
        hot.journal.events.as_slice()
    );
    frame
        .contribute(|ctx| {
            assert_eq!(
                frame.governance.proposal_allocator(ctx)?,
                (hot.next_proposal_id, hot.next_proposal_id_era)
            );
            assert_eq!(
                frame.governance.proposal(11, ctx)?,
                hot.proposals().get(&11)
            );
            Ok(())
        })
        .unwrap();
    frame.contribute(|ctx| {
        let latest = frame.governance.proposal(11, ctx)?.unwrap();
        assert_eq!(latest.author, "proposal-author");
        assert!(matches!(&latest.status, ProposalStatus::Shadowed { manifest_hash } if manifest_hash == "shadow"));
        Ok(())
    }).unwrap();

    assert!(matches!(
        frame.next_governance_front(8 << 20, 1),
        Err(PagedActionError::Invalid("tick governance maximum bytes"))
    ));
    assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    assert_eq!(owner.metadata(), metadata);
    assert!(owner.state().world.proposals().is_empty());
}

#[test]
fn governed_proposal_with_stale_event_metadata_keeps_journal_prefix_private() {
    use crate::GovernanceEvent;
    use oasis7_world_state::manifest::Manifest;

    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let owner = owner(World::new(), &p);
    let mut quota = quota();
    let cancel: Box<dyn FnMut() -> bool> = Box::new(|| false);
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, cancel).unwrap();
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
    let mut frame = TickFrame::begin(&owner, &control).unwrap();
    frame.ensure_tick_journal_stage().unwrap();
    let proposal = |id| GovernanceEvent::Proposed {
        proposal_id: id,
        author: "operator".into(),
        base_manifest_hash: "base".into(),
        manifest: Manifest {
            version: 2,
            content: serde_json::json!({"proposal": id}),
        },
        patch: None,
    };
    let first = frame
        .prepare_governed_proposal(&proposal(1), 1 << 20)
        .unwrap()
        .unwrap();
    let stale = frame
        .prepare_governed_proposal(&proposal(2), 1 << 20)
        .unwrap()
        .unwrap();
    let id = frame.publish_governed_proposal(first).unwrap();
    assert_paged_tick_governance_err(
        &frame.publish_governed_proposal(stale),
        "frame.publish_governed_proposal(stale)",
    );
    let stage = frame.commands.stage.as_ref().unwrap();
    let journal = stage.indexed_lifecycle_fields_for_test().2;
    assert_eq!(journal.len(), 1);
    assert_eq!(journal[0].id, id);
    assert_eq!(
        journal[0].body,
        crate::WorldEventBody::Governance(proposal(1))
    );
    assert!(owner_world(&owner).proposals().is_empty());
    control.with_io(|tx, _, _, ctx| {
        assert!(ctx.is_poisoned());
        assert_paged_tick_governance_err(
            &tx.contribute(|_| Ok::<_, PagedActionError>(())),
            "tx.contribute(|_| Ok::<_, PagedActionError>(()))",
        );
    });
    drop(frame);
    drop(control);
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(sink);
    drop(p);
    assert_eq!(memory.used(), 0);
}

fn assert_paged_tick_governance_err<T, E: std::fmt::Debug>(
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
