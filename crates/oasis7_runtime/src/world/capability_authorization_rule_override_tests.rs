use super::*;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, owner_world, pages, parent, quota, work},
};
use crate::{
    Action, ActionOverrideRecord, CommittedRecipeOrigin, GameplaySubmissionOrigin, ResourceDelta,
    RuleDecision, World,
};
use oasis7_agent_api::world_action::{GeoPos, GovernanceAuthorizationV1};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_world_state::control_page_cbor::{ControlPageContext, consume_indexed_action_front};
use std::collections::BTreeMap;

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

type Backend<'a, 'tx, 'ctx> = IndexedCommandControl<'a, 'tx, 'ctx, Pages, Pages, fn() -> bool>;
const LIMIT: usize = 128 << 20;

fn with_front(
    check: impl FnOnce(
        &mut TrustedCommandStage<'_>,
        &Backend<'_, '_, '_>,
        &ReservedValue<ActionEnvelope>,
        &MemoryBudget,
    ),
) {
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let pages = pages(&memory);
    let original = envelope();
    let mut world = World::new();
    world.pending_actions.push_back(original.clone());
    let owner = owner(world, &pages);
    let base = owner_world(&owner);
    let mut quota = quota();
    let cancel: fn() -> bool = || false;
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, cancel).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let backend =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed_at(base, 1, &backend).unwrap();
    let front = backend
        .with_control(|tx, source, sink, ctx| {
            consume_indexed_action_front(tx, source, sink, ctx, 8 << 20)
        })
        .unwrap()
        .unwrap();
    assert_eq!(*front, original);
    check(&mut stage, &backend, &front, &memory);
    assert_eq!(*front, original);
    assert!(base.journal.events.is_empty());
}

fn replacement(action_id: u64, action: Action) -> RuleDecision {
    RuleDecision {
        action_id,
        verdict: RuleVerdict::Modify,
        override_action: Some(action),
        cost: ResourceDelta::default(),
        notes: vec![],
    }
}

#[test]
fn paid_cross_family_override_preserves_original_and_matches_hot_audit() {
    with_front(|stage, backend, front, _| {
        let replace = Action::RegisterAgent {
            agent_id: "new".into(),
            pos: GeoPos::new(1, 2, 3),
        };
        let decision = replacement(front.id, replace.clone());
        let outcome = backend
            .with_io(|_, _, _, ctx| {
                PaidRuleOutcome::from_decision_for_test(&decision, 8 << 20, ctx)
            })
            .unwrap();
        let rewritten = stage
            .prepare_final_rule_action(backend, front, &outcome, 8 << 20)
            .unwrap()
            .unwrap();
        assert_eq!(
            *rewritten.envelope(),
            ActionEnvelope {
                id: front.id,
                action: replace.clone(),
                governance_authorization: None,
                committed_recipe_origin: None,
            }
        );
        let mut hot = World::new();
        hot.state.time = 1;
        hot.record_action_override(
            ActionOverrideRecord {
                action_id: front.id,
                original_action: front.action.clone(),
                override_action: replace,
            },
            Some(CausedBy::Action(front.id)),
        )
        .unwrap();
        assert_eq!(stage.events, hot.journal.events);
    });
}

#[test]
fn rule_override_rejects_foreign_pool_and_wrong_action_before_audit() {
    for foreign_pool in [false, true] {
        with_front(|stage, backend, front, _| {
            let replace = Action::QueryObservation {
                agent_id: "actor".into(),
            };
            let decision = replacement(front.id + u64::from(!foreign_pool), replace);
            let foreign = MemoryBudget::new(8 << 20, 0).unwrap();
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(&foreign, &mut q, work(), 1_000_000, || false).unwrap();
            let outcome = if foreign_pool {
                PaidRuleOutcome::from_decision_for_test(&decision, 8 << 20, &mut ctx).unwrap()
            } else {
                backend
                    .with_io(|_, _, _, ctx| {
                        PaidRuleOutcome::from_decision_for_test(&decision, 8 << 20, ctx)
                    })
                    .unwrap()
            };
            assert!(matches!(
                stage.prepare_final_rule_action(backend, front, &outcome, 8 << 20),
                Err(PagedActionError::Invalid("Rule override source/pool"))
            ));
            assert!(stage.events.is_empty());
            assert!(backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        });
    }
}

#[test]
fn late_replacement_admission_failure_retains_only_the_private_audit() {
    with_front(|stage, backend, front, memory| {
        let replace = Action::QueryObservation {
            agent_id: "a".into(),
        };
        let decision = replacement(front.id, replace.clone());
        let outcome = backend
            .with_io(|_, _, _, ctx| {
                PaidRuleOutcome::from_decision_for_test(&decision, 8 << 20, ctx)
            })
            .unwrap();
        stage.ensure_indexed_event_capacity(1).unwrap();
        let baseline = memory.used();
        let cause = CausedBy::Action(front.id);
        let audit = backend
            .with_control(|_, _, _, ctx| {
                ctx.construct_tick_action_override(
                    TickEventMeta {
                        caused_by: Some(&cause),
                        ..stage.module_event_metadata()
                    },
                    ActionOverrideRecordParts {
                        action_id: front.id,
                        original_action: &front.action,
                        override_action: &replace,
                    },
                    8 << 20,
                )
            })
            .unwrap();
        let audit_bytes = memory.used() - baseline;
        drop(audit);
        assert_eq!(memory.used(), baseline);
        let filler = memory
            .reserve(LIMIT - baseline - audit_bytes, MemoryClass::Ordinary)
            .unwrap();
        assert!(
            stage
                .prepare_final_rule_action(backend, front, &outcome, 8 << 20)
                .is_err()
        );
        assert_eq!(stage.events.len(), 1);
        assert!(backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        drop(filler);
    });
}
