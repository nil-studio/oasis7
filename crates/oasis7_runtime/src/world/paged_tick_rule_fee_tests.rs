//! Frame fee component tests; no public tick Ready is produced here.
use super::super::TickFrame;
use super::*;
use crate::domains::monetary::StagedRuleFeeSettlement;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, pages, parent, quota, work},
};
use crate::{
    Action, ActionEnvelope, DomainEvent, RejectReason, ResourceDelta, RuleDecision, RuleVerdict,
    World,
};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_domain_types::rule_settlement::RuleActionDisposition;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::ControlPageContext;

fn owner(world: World, p: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, e)| e)
        .unwrap()
}
fn envelope(movement: bool) -> ActionEnvelope {
    ActionEnvelope {
        id: 42,
        governance_authorization: None,
        committed_recipe_origin: None,
        action: if movement {
            Action::MoveAgent {
                agent_id: "actor".into(),
                to: GeoPos::new(1, 2, 3),
            }
        } else {
            Action::WorldServiceIntent {
                request: serde_json::json!({}),
            }
        },
    }
}
fn decision(verdict: RuleVerdict, cost: i64) -> RuleDecision {
    RuleDecision {
        action_id: 42,
        verdict,
        override_action: None,
        cost: ResourceDelta {
            entries: [(ResourceKind::Data, cost)].into_iter().collect(),
        },
        notes: vec![],
    }
}
macro_rules! fixture {
    ($action:expr; $memory:ident,$p:ident,$owner:ident,$ctx:ident,$tx:ident,$sink:ident,$control:ident,$frame:ident,$front:ident) => {
        let mut world = World::new();
        world.state.resources.insert(ResourceKind::Data, 10);
        world.pending_actions.push_back($action);
        let $memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let $p = pages(&$memory);
        let $owner = owner(world, &$p);
        let mut q = quota();
        let mut $ctx =
            ControlPageContext::new(&$memory, &mut q, work(), 1_000_000, || false).unwrap();
        let mut $tx = ExecutionTransaction::begin(
            parent($owner.roots().clone()),
            [8; 32],
            &$p,
            &$memory,
            limits(),
        )
        .unwrap();
        let mut $sink = $p.clone();
        let $control =
            IndexedCommandControl::new(&mut $tx, &$p, &mut $sink, &mut $ctx, 8192, 8 << 20)
                .unwrap();
        let mut $frame = TickFrame::begin(&$owner, &$control).unwrap_or_else(|_| panic!("begin"));
        let $front = $frame.next_front(8 << 20).unwrap().unwrap();
    };
}
macro_rules! finish {
    ($memory:ident,$p:ident,$owner:ident,$ctx:ident,$tx:ident,$sink:ident,$control:ident,$frame:ident,$front:ident) => {
        drop($front);
        drop($frame);
        drop($control);
        drop($tx);
        drop($ctx);
        drop($owner);
        drop($sink);
        drop($p);
        assert_eq!($memory.used(), 0);
    };
}
#[test]
fn frame_fee_selection_matches_hot_settlement_and_reads_previous_install() {
    for mode in 0..4 {
        let movement = mode != 0;
        let action = envelope(movement);
        fixture!(action.clone(); memory,p,owner,ctx,tx,sink,control,frame,front);
        let final_decision = decision(RuleVerdict::Allow, -4);
        let general_decision = decision(RuleVerdict::Allow, -1);
        let merged = control
            .with_io(|_, _, _, ctx| merge(42, std::iter::once(&final_decision), 8 << 20, ctx))
            .unwrap();
        let general = if mode == 2 {
            Some(
                control
                    .with_io(|_, _, _, ctx| {
                        merge(42, std::iter::once(&general_decision), 8 << 20, ctx)
                    })
                    .unwrap(),
            )
        } else {
            None
        };
        let outcome = PaidRuleOutcome { merged, general };
        let body = if mode == 1 {
            Some(DomainEvent::AgentMoved {
                agent_id: "actor".into(),
                from: GeoPos::new(0, 0, 0),
                to: GeoPos::new(1, 2, 3),
            })
        } else if movement {
            Some(DomainEvent::ActionRejected {
                action_id: 42,
                reason: RejectReason::AgentNotFound {
                    agent_id: "actor".into(),
                },
            })
        } else {
            None
        };
        let mut hot = World::new();
        hot.state.resources.insert(ResourceKind::Data, 10);
        for _ in 0..2 {
            // Independent original World install, not the new Stage planner.
            let rejected = mode == 2;
            let settlement = StagedRuleFeeSettlement {
                general: if rejected {
                    &general_decision.cost
                } else {
                    &final_decision.cost
                },
                with_distance: &final_decision.cost,
                disposition: if rejected {
                    RuleActionDisposition::RejectedMovement
                } else {
                    RuleActionDisposition::Accepted
                },
            };
            hot.apply_rule_fee_settlement(&settlement).unwrap();
            assert!(
                frame
                    .apply_final_rule_fee(&front.original, &outcome, body.as_ref())
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                frame
                    .commands
                    .stage
                    .as_ref()
                    .unwrap()
                    .indexed_state_root_fields(&control)
                    .unwrap()
                    .treasury
                    .get(&ResourceKind::Data),
                hot.state.resources.get(&ResourceKind::Data)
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
        }
        assert!(!control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        drop(outcome);
        finish!(memory, p, owner, ctx, tx, sink, control, frame, front);
    }
}
#[test]
fn frame_rule_deny_or_missing_move_result_is_fatal_without_debit() {
    for deny in [false, true] {
        fixture!(envelope(true); memory,p,owner,ctx,tx,sink,control,frame,front);
        let source = decision(
            if deny {
                RuleVerdict::Deny
            } else {
                RuleVerdict::Allow
            },
            -4,
        );
        let merged = control
            .with_io(|_, _, _, ctx| merge(42, std::iter::once(&source), 8 << 20, ctx))
            .unwrap();
        let outcome = PaidRuleOutcome {
            merged,
            general: None,
        };
        let result = frame.apply_final_rule_fee(&front.original, &outcome, None);
        assert!(
            matches!(result, Err(crate::world::paged_actions::PagedActionError::Invalid(message)) if message == if deny { "Rule fee source/phase" } else { "Rule fee movement outcome missing" })
        );
        let stage = frame.commands.stage.as_ref().unwrap();
        assert!(stage.indexed_resource_updates_for_test().is_empty());
        assert!(stage.indexed_events_for_test().is_empty());
        assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        assert!(
            control
                .with_io(|tx, _, _, _| tx
                    .contribute(|_| Ok::<(), crate::world::paged_actions::PagedActionError>(())))
                .is_err()
        );
        drop(outcome);
        finish!(memory, p, owner, ctx, tx, sink, control, frame, front);
    }
}
