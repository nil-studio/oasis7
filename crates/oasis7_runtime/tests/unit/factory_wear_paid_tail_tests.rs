//! Exercise real workers under the same memory and time limits. Each event
//! shortfall reaches the terminal after two calls. Run the two paths as
//! separate tests and compare both against their exact pre-tail ledger.
use super::*;

#[derive(Clone, Copy)]
enum Tail {
    Exact,
    ShortCall,
    ShortEventDirect,
    ShortEventResumed,
}

#[test]
fn private_paid_tail_inherits_stage_remainder_across_pause() {
    check_private_paid_tail("private_paid_tail", Tail::Exact);
}

#[test]
fn private_paid_tail_rejects_one_missing_call_after_pause() {
    check_private_paid_tail("private_paid_tail_short_calls", Tail::ShortCall);
}

#[test]
fn private_paid_tail_rejects_one_missing_original_event_after_pause() {
    check_private_paid_tail("private_paid_tail_short_events", Tail::ShortEventResumed);
}

#[test]
fn private_paid_tail_rejects_one_missing_original_event_without_pause() {
    check_private_paid_tail(
        "private_paid_tail_direct_short_events",
        Tail::ShortEventDirect,
    );
}

fn check_private_paid_tail(fixture: &str, tail: Tail) {
    let (remaining, events_left) = match tail {
        Tail::Exact => (2, 3),
        Tail::ShortCall => (1, 3),
        Tail::ShortEventDirect | Tail::ShortEventResumed => (2, 2),
    };
    use crate::world::{
        GovernedRuleCut, GovernedRuleScope,
        paid_rule_budget_scope::PaidRuleBudgetError,
        rule_plan_stage_dispatch::resume::{PausedStageBudget, StageCandidate},
        rules::transit_loss_rule_adapter::tests::paid_worker,
    };
    use oasis7_wasm_orchestrator::{LogicalBudgetPort, LogicalUsage, PortError};
    use sha2::{Digest, Sha256};

    with_installed_worker(|memory, file| {
        let dir = temp_distfs_dir(fixture);
        hydrate_rule_factory_wear_v0_1_0_to_distfs(&dir).unwrap();
        let mut base = build_cutover_base_world();
        base.state.time = 10;
        let fx = GovernedFactoryWearFixture::build_from_distfs(&base, &dir, 16, 4, 1);
        let ActiveRuleBinding::GovernedPlan(plan) = fx.mint_binding_at(memory, 2, 2) else {
            panic!("expected governed activation");
        };
        let prepared = PreparedRuleStagePlan::new(&plan).unwrap();
        let world = fx.world_at(2);
        let height = world.journal.events.len();
        // Synthetic input identity for the in-process handoff only.
        let candidate = StageCandidate {
            parent: GovernedRuleCut {
                scope: GovernedRuleScope {
                    world_id: "world",
                    branch_id: "canonical",
                    profile_id: "profile-9175-factory-wear-shadow",
                },
                height: 2,
                block_hash: [0xa2; 32],
            },
            input_digest: [0x31; 32],
        };

        let stop = AtomicBool::new(false);
        let mut worker = raw_worker(file, &stop);
        worker.limits.max_output_bytes = 65_536;
        {
            let shortfall = match tail {
                Tail::Exact => None,
                Tail::ShortCall => Some(paid_worker::FailurePoint::Dispatch),
                Tail::ShortEventDirect | Tail::ShortEventResumed => {
                    Some(paid_worker::FailurePoint::Events)
                }
            };
            let mut sandbox = CountingSandbox::new();
            let mut prefix = |ledger: &mut StageLogicalLedger| -> Result<_, WorldError> {
                let (_, adapter) = execute_ordinary_rule_plan_group(
                    world,
                    &prepared,
                    OrdinaryRuleGroupTarget {
                        stage: RuleStageId::PreFifo,
                        group_index: 0,
                        read_point_cardinality: world.state.factories.len() as u64,
                    },
                    || FactoryWearDomainAdapter::new(world, world.state.time),
                    ledger,
                    &mut sandbox,
                    |a| Ok(a.staged_event_bodies().len() as u64),
                )?;

                let mut private = Box::new(world.clone());
                adapter
                    .into_staged()
                    .unwrap()
                    .apply_to_world_candidate(&mut private, None)?;
                assert_eq!(private.journal.events.len(), height + 2);
                let paid = ledger.accounting().used();
                assert_eq!((paid.calls, paid.original_events), (3, 2));
                // Model intervening consumption without dispatching the FIFO.
                let debit = LogicalUsage {
                    calls: plan.host_usage().calls - paid.calls - remaining,
                    original_events: plan.host_usage().original_events
                        - paid.original_events
                        - events_left,
                    ..Default::default()
                };
                let ticket = ledger.reserve(debit).unwrap();
                ledger.settle(ticket, debit).unwrap();
                // Only this private generation has due rows. Re-reading the parent
                // in the tail would silently skip the second batch.
                paid_worker::install_due_jobs(&mut private);
                let staged = (
                    &private.journal.events[height..],
                    &private.state.pending_material_transits,
                );
                let record: [u8; 32] = Sha256::digest(serde_json::to_vec(&staged).unwrap()).into();
                Ok((private, record))
            };
            let mut direct = StageLogicalLedger::new(plan.host_usage());
            let (first, record) = prefix(&mut direct).unwrap();
            let (second, paused) =
                PausedStageBudget::run_prefix(&prepared, candidate, prefix).unwrap();
            let resumed =
                PausedStageBudget::resume_after_fifo(Some(paused), &prepared, candidate, record)
                    .unwrap();
            assert_eq!(direct, resumed);
            let before = direct.accounting();
            let actual = match tail {
                Tail::ShortEventDirect => {
                    paid_worker::run_tail(&first, &worker, memory, direct, shortfall)
                }
                Tail::ShortEventResumed => {
                    paid_worker::run_tail(&second, &worker, memory, resumed, shortfall)
                }
                Tail::Exact | Tail::ShortCall => {
                    let expected =
                        paid_worker::run_tail(&first, &worker, memory, direct, shortfall);
                    let actual =
                        paid_worker::run_tail(&second, &worker, memory, resumed, shortfall);
                    assert_eq!(expected, actual);
                    actual
                }
            };
            assert_eq!(sandbox.rule_plan_calls, 6);
            if shortfall.is_some() {
                assert_eq!(actual, before);
            } else {
                assert_eq!(actual.used().calls, plan.host_usage().calls);
                assert_eq!(
                    actual.used().original_events,
                    plan.host_usage().original_events
                );
                assert_eq!(actual.reserved_live_peak(), before.reserved_live_peak());
            }
            assert_eq!(world.journal.events.len(), height);
            assert!(world.state.pending_material_transits.is_empty());
        }

        let mut io = quota();
        let mut ctx = ControlPageContext::new(memory, &mut io, work(), 2_000_000, no_stop).unwrap();
        let mut unfinished = StageLogicalLedger::new(plan.host_usage());
        let _held = unfinished
            .reserve(LogicalUsage {
                calls: 1,
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(
            unfinished.into_paid_scope(&mut ctx),
            Err(PaidRuleBudgetError::Logical(PortError::Refused))
        ));
    });
}
