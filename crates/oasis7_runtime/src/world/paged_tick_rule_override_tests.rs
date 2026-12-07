//! Private final-Rule DATA/audit component, not a complete tick Ready.
use super::super::TickFrame;
use super::*;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, pages, parent, quota, work},
};
use crate::{
    Action, ActionEnvelope, ActionOverrideRecord, CausedBy, CommittedRecipeOrigin,
    GameplaySubmissionOrigin, World, WorldEvent,
};
use oasis7_agent_api::world_action::{GeoPos, GovernanceAuthorizationV1};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use std::{collections::BTreeMap, mem::size_of};
fn envelope() -> ActionEnvelope {
    ActionEnvelope {
        governance_authorization: Some(GovernanceAuthorizationV1 {
            schema_version: 1,
            world_id: "world-原始".into(),
            chain_id: "chain-原始".into(),
            genesis_digest: "genesis".into(),
            parent_position: 9,
            parent_record_id: "record".into(),
            parent_state_root: "state-root".into(),
            policy_digest: "policy".into(),
            controller_account_id: "controller".into(),
            nonce: 3,
            valid_from_position: 8,
            valid_through_position: 10,
            signatures: BTreeMap::from([("signer-原始".into(), "signature-原始".into())]),
        }),
        committed_recipe_origin: Some(CommittedRecipeOrigin {
            submission: GameplaySubmissionOrigin {
                verified_player_id: "player-原始".into(),
                public_key: "a".repeat(64),
                auth_nonce: 11,
                hosted_registration_nonce: Some("registration-原始".into()),
                requester_agent_id: "agent-原始".into(),
                factory_id: "factory-原始".into(),
                recipe_id: "recipe-原始".into(),
            },
            consensus_action_id: 12,
            consensus_submitter_player_id: "submitter-原始".into(),
            action_payload_hash: "b".repeat(64),
            committed_height: 13,
            action_root: "c".repeat(64),
        }),
        id: 42,
        action: Action::MoveAgent {
            agent_id: "builder-原始".into(),
            to: GeoPos::new(20, -3, 7),
        },
    }
}

fn owner(world: World, p: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, e)| e)
        .unwrap()
}
#[test]
fn final_rule_override_matches_hot_audit_and_clears_only_final_metadata() {
    for mode in 0..6 {
        let original = envelope();
        let mut world = World::new();
        world.pending_actions.push_back(original.clone());
        const LIMIT: usize = 256 << 20;
        let memory = MemoryBudget::new(LIMIT, 0).unwrap();
        let p = pages(&memory);
        let owner = owner(world, &p);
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
            IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
        let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin"));
        let front = frame.next_front(8 << 20).unwrap().unwrap();
        assert_eq!(&*front.original, &original);
        let replacement = match mode {
            0 => Action::RegisterAgent {
                agent_id: "new".into(),
                pos: GeoPos::new(1, 2, 3),
            },
            1 => Action::WorldServiceIntent {
                request: serde_json::json!({"nested":["paid",1]}),
            },
            _ => Action::BodyAction {
                agent_id: "actor".into(),
                kind: "k".into(),
                payload: serde_json::json!({}),
            },
        };
        let decision = RuleDecision {
            action_id: original.id,
            verdict: match mode {
                3 => RuleVerdict::Allow,
                4 => RuleVerdict::Deny,
                _ => RuleVerdict::Modify,
            },
            override_action: if mode >= 3 {
                None
            } else {
                Some(replacement.clone())
            },
            cost: ResourceDelta::default(),
            notes: vec![],
        };
        let merged = control
            .with_io(|_, _, _, ctx| merge(original.id, std::iter::once(&decision), 8 << 20, ctx))
            .unwrap();
        let outcome = PaidRuleOutcome {
            merged,
            general: None,
        };
        let before = memory.used();
        let result = frame
            .prepare_final_rule_action(&front, &outcome, 8 << 20)
            .unwrap();
        if mode >= 3 {
            assert!(result.is_none());
            assert_eq!(memory.used(), before);
        } else {
            let result = result.unwrap();
            let expected = ActionEnvelope {
                id: original.id,
                action: replacement.clone(),
                governance_authorization: None,
                committed_recipe_origin: None,
            };
            assert_eq!(result.envelope(), &expected);
            let mut hot = World::new();
            hot.state.time = frame.clock.time();
            hot.record_action_override(
                ActionOverrideRecord {
                    action_id: original.id,
                    original_action: original.action.clone(),
                    override_action: replacement,
                },
                Some(CausedBy::Action(original.id)),
            )
            .unwrap();
            assert_eq!(
                frame
                    .commands
                    .stage
                    .as_ref()
                    .unwrap()
                    .indexed_events_for_test(),
                hot.journal.events.as_slice()
            );
            drop(result);
        }
        assert_eq!(&*front.original, &original);
        assert!(owner.state().world.journal.events.is_empty());
        if mode >= 3 {
            assert!(
                frame
                    .commands
                    .stage
                    .as_ref()
                    .unwrap()
                    .indexed_events_for_test()
                    .is_empty()
            );
        }
    }
}
#[test]
fn final_override_rejects_foreign_outcome_and_wrong_action_id_before_audit() {
    for mode in 0..2 {
        let original = envelope();
        let mut world = World::new();
        world.pending_actions.push_back(original.clone());
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let owner = owner(world, &p);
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
            IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
        let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin"));
        let front = frame.next_front(8 << 20).unwrap().unwrap();
        let decision = RuleDecision {
            action_id: original.id,
            verdict: RuleVerdict::Modify,
            override_action: Some(Action::QueryObservation {
                agent_id: "actor".into(),
            }),
            cost: ResourceDelta::default(),
            notes: vec![],
        };
        let foreign = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut fq = quota();
        let mut fc =
            ControlPageContext::new(&foreign, &mut fq, work(), 1_000_000, || false).unwrap();
        let merged = if mode == 0 {
            merge(original.id, std::iter::once(&decision), 8 << 20, &mut fc).unwrap()
        } else {
            control
                .with_io(|_, _, _, ctx| {
                    merge(original.id + 1, std::iter::once(&decision), 8 << 20, ctx)
                })
                .unwrap()
        };
        let outcome = PaidRuleOutcome {
            merged,
            general: None,
        };
        let result = frame.prepare_final_rule_action(&front, &outcome, 8 << 20);
        assert!(matches!(
            result,
            Err(PagedActionError::Invalid("Rule override source/pool"))
        ));
        assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        assert!(
            control
                .with_io(|tx, _, _, _| tx.contribute(|_| Ok::<(), PagedActionError>(())))
                .is_err()
        );
        assert!(
            frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .indexed_events_for_test()
                .is_empty()
        );
        assert!(owner.state().world.journal.events.is_empty());
    }
}
#[test]
fn final_envelope_memory_failure_after_audit_aborts_the_real_private_frame() {
    const LIMIT: usize = 256 << 20;
    let original = envelope();
    let mut world = World::new();
    world.pending_actions.push_back(original.clone());
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let p = pages(&memory);
    let owner = owner(world, &p);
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
    let front = frame.next_front(8 << 20).unwrap().unwrap();
    let replacement = Action::QueryObservation {
        agent_id: "a".into(),
    };
    let decision = RuleDecision {
        action_id: original.id,
        verdict: RuleVerdict::Modify,
        override_action: Some(replacement),
        cost: ResourceDelta::default(),
        notes: vec![],
    };
    let merged = control
        .with_io(|_, _, _, ctx| merge(original.id, std::iter::once(&decision), 8 << 20, ctx))
        .unwrap();
    let outcome = PaidRuleOutcome {
        merged,
        general: None,
    };
    frame
        .commands
        .stage
        .as_mut()
        .unwrap()
        .reserve_indexed_output_events_for_test(&oasis7_wasm_abi::ModuleOutput {
            new_state: None,
            effects: vec![],
            emits: vec![],
            tick_lifecycle: None,
            output_bytes: 0,
        })
        .unwrap();
    let audit_bytes = size_of::<WorldEvent>() + "builder-原始".len() + 1;
    let filler = memory
        .reserve(LIMIT - memory.used() - audit_bytes, MemoryClass::Ordinary)
        .unwrap();
    assert!(matches!(
        frame.prepare_final_rule_action(&front, &outcome, 8 << 20),
        Err(PagedActionError::Page(
            oasis7_world_state::control_page_cbor::ControlPageError::Value(
                oasis7_formal_protocol::incremental_value::ValueTreeError::Memory(_)
            )
        ))
    ));
    assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    assert!(
        control
            .with_io(|tx, _, _, _| tx.contribute(|_| Ok::<(), PagedActionError>(())))
            .is_err()
    );
    assert_eq!(
        frame
            .commands
            .stage
            .as_ref()
            .unwrap()
            .indexed_events_for_test()
            .len(),
        1,
        "failure must occur after audit append"
    );
    assert!(owner.state().world.journal.events.is_empty());
    drop(filler);
}
