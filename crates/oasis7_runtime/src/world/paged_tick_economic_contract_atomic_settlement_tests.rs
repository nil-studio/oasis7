use super::*;

#[test]
fn funded_atomic_settlement_publishes_the_real_bound_receipt_or_integrity_pause() {
    for invalid_terms in [false, true] {
        let source = bound_source(invalid_terms);
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                let now = frame.clock.time();
                hot.state.time = now;
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                let event = frame
                    .contribute_contract_settlement(&front, &[], MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert_eq!(expected, WorldEventBody::Domain(event.value().clone()));
                hot.state.apply_domain_event(event.value(), now).unwrap();
                frame
                    .contribute(|ctx| {
                        let stages = frame.contracts.settled_stages(ID, ctx)?.collect::<Vec<_>>();
                        let [
                            OrganizationActivityStage::EconomicContract { row, .. },
                            OrganizationActivityStage::Settlement {
                                organization_id,
                                receipt,
                                paused_reason,
                            },
                        ] = stages.as_slice()
                        else {
                            panic!("missing atomic settlement stages");
                        };
                        assert_eq!(*row, &hot.state.economic_contracts[ID]);
                        assert_eq!(*organization_id, ORG);
                        let continuity = &hot
                            .state
                            .world_rules
                            .as_ref()
                            .unwrap()
                            .organization_continuity;
                        assert_eq!(
                            *paused_reason,
                            continuity.registrations[ORG]
                                .activity_evidence_paused_reason
                                .as_deref()
                        );
                        if invalid_terms {
                            assert_eq!(*paused_reason, Some("activity_source_integrity_failed"));
                            assert!(receipt.is_none());
                        } else {
                            let (key, receipt) = receipt.unwrap();
                            assert_eq!(receipt, &continuity.activity_receipts[ORG][key]);
                            assert_eq!(receipt.world_tick, now);
                        }
                        let (compatibility, world) = frame
                            .materials
                            .projection(ctx)?
                            .expect("normalized accepted World");
                        assert_eq!(compatibility, &hot.state.materials);
                        assert_eq!(
                            Some(world),
                            hot.state.material_ledgers.get(&MaterialLedgerId::World)
                        );
                        assert_eq!(
                            frame.materials.raw_balance(
                                &MaterialLedgerId::World,
                                "legacy-copper",
                                ctx
                            )?,
                            4
                        );
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(
                    &*frame.prefix_state_root(8 << 20).unwrap(),
                    &hot.current_state_root_hash().unwrap(),
                    "canonical contract settlement includes its organization receipt or integrity pause"
                );
            },
        );
    }
}

#[test]
fn a_late_atomic_settlement_refusal_or_cancellation_drops_all_owned_writes() {
    for cancel in [false, true] {
        let source = bound_source(false);
        let cancelled = Cell::new(false);
        with_frame(
            source,
            || cancelled.get(),
            |frame, memory| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let before = memory.used();
                let outcome = frame.contribute_contract_settlement(&front, &[], MAX, |event, _| {
                    assert!(matches!(
                        event.value(),
                        DomainEvent::EconomicContractSettled { .. }
                    ));
                    cancelled.set(cancel);
                    Ok(cancel)
                });
                if cancel {
                    assert!(outcome.is_err());
                } else {
                    assert!(outcome.unwrap().is_none());
                }
                assert_eq!(memory.used(), before);
                assert!(frame.contracts.patches.is_empty());
                assert!(
                    frame
                        .contracts
                        .economy
                        .treasury(ResourceKind::Electricity)
                        .is_none()
                );
                if !cancel {
                    frame
                        .contribute(|ctx| {
                            assert_eq!(
                                frame.contracts.current(ID, ctx)?.unwrap().status,
                                EconomicContractStatus::Accepted
                            );
                            assert_eq!(
                                frame.agents.latest_actor_stock(
                                    CREATOR,
                                    ResourceKind::Electricity,
                                    ctx
                                )?,
                                Some(100)
                            );
                            assert!(frame.contracts.settled_stages(ID, ctx)?.next().is_none());
                            Ok(())
                        })
                        .unwrap();
                }
            },
        );
    }
}

#[test]
fn one_short_of_the_funded_acceptance_never_crosses_the_settlement_gate() {
    let exercise = |available: Option<usize>| {
        with_frame(
            bound_source(false),
            || false,
            |frame, memory| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let _filler = available.map(|available| {
                    memory
                        .reserve(POOL_SIZE - memory.used() - available, MemoryClass::Ordinary)
                        .unwrap()
                });
                let before = memory.used();
                let mut at_gate = 0;
                let outcome = frame.contribute_contract_settlement(&front, &[], MAX, |_, ctx| {
                    at_gate = ctx.memory_budget().used() - before;
                    Ok(false)
                });
                assert_eq!(memory.used(), before);
                assert!(frame.contracts.patches.is_empty());
                assert!(
                    frame
                        .contracts
                        .economy
                        .treasury(ResourceKind::Electricity)
                        .is_none()
                );
                (outcome.is_ok(), at_gate)
            },
        )
    };
    let (ok, funded) = exercise(None::<usize>);
    assert!(ok && funded > 0);
    assert_eq!(exercise(Some(funded - 1)), (false, 0));
}

#[test]
fn paid_selected_contract_result_and_treasury_follow_the_native_fifo() {
    use crate::domains::monetary::StagedRuleFeeSettlement;
    use crate::world::capability_authorization_command_stage::{
        RawCommandWorker, rule_fee::RuleFeeSettlementOutcome,
    };
    use oasis7_domain_types::rule_settlement::RuleActionDisposition;
    use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
    use std::{path::Path, sync::atomic::AtomicBool};

    let mut source = world(ResourceKind::Electricity);
    source.chain_resource_manifest.world_id = "contract-world".into();
    source.chain_resource_manifest.chain_id = "contract-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
    source.state.resources.insert(ResourceKind::Electricity, 11);
    let (manifest, output) = install_contract_module_fixture(&mut source);
    let treasury = source.state.resources.clone();
    let chosen_open = open(ResourceKind::Electricity);
    let original = Action::ClaimAgent {
        claimer_agent_id: CREATOR.into(),
        target_agent_id: CREATOR.into(),
    };
    for action in [original, accept(), settle(), settle()] {
        source.submit_action(action);
    }
    let mut hot = source.clone();
    let cancelled = AtomicBool::new(false);
    let mut worker = RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(Path::new("no-contract-rule-module")),
        limits: WorkerLimitsV1 {
            address_space_bytes: MAX as u64,
            max_request_bytes: MAX as u64,
            max_output_bytes: MAX as u64,
            wall_time_ms: 1000,
        },
        cancelled: &cancelled,
        maximum_owned: MAX,
    };
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            for index in 0..4 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let cause = Some(CausedBy::Action(front.original.id));
                let settled = if index == 0 {
                    hot.record_action_override(
                        crate::ActionOverrideRecord {
                            action_id: front.original.id,
                            original_action: front.original.action.clone(),
                            override_action: chosen_open.clone(),
                        },
                        cause.clone(),
                    )
                    .unwrap();
                    frame
                        .settle_rule_override_for_test(&front, chosen_open.clone(), &treasury, MAX)
                        .unwrap()
                } else {
                    frame
                        .run_and_settle_front_rule(
                            &front,
                            super::super::super::rule_frame::TickRulePrefix {
                                treasury: &treasury,
                                read_reducer_state: &no_reducer,
                            },
                            &mut worker,
                            &[],
                            MAX,
                        )
                        .unwrap_or_else(|_| panic!("native contract Rule admission"))
                };
                if index >= 2 {
                    let trace = if index == 2 {
                        "before-settlement"
                    } else {
                        "after-settlement"
                    };
                    hot.try_charge_module_runtime(
                        "contract-instance",
                        trace,
                        &manifest,
                        1,
                        &output,
                    )
                    .unwrap();
                    charge_contract_module(frame, &manifest, &output, &treasury, trace);
                    let control = frame.control;
                    let resources = frame
                        .commands
                        .stage
                        .as_ref()
                        .unwrap()
                        .indexed_state_root_fields(control)
                        .unwrap()
                        .agent_resources;
                    assert_eq!(
                        resources[CREATOR].resources,
                        hot.state.agents[CREATOR].state.resources
                    );
                    assert!(matches!(
                        hot.journal.events.last().unwrap().body,
                        WorldEventBody::ModuleRuntimeCharged(_)
                    ));
                    assert_eq!(
                        &*frame.prefix_state_root(8 << 20).unwrap(),
                        &hot.current_state_root_hash().unwrap()
                    );
                }
                if index == 2 {
                    let cost = crate::ResourceDelta {
                        entries: BTreeMap::from([(ResourceKind::Electricity, -10)]),
                    };
                    let fee = StagedRuleFeeSettlement {
                        general: &cost,
                        with_distance: &cost,
                        disposition: RuleActionDisposition::Accepted,
                    };
                    hot.apply_rule_fee_settlement(&fee).unwrap();
                    let RuleFeeSettlementOutcome::Ready(paid) = frame
                        .commands
                        .stage
                        .as_mut()
                        .unwrap()
                        .prepare_indexed_rule_fee(frame.control, &fee, &treasury)
                        .unwrap()
                    else {
                        panic!("paid Rule fee from retained treasury");
                    };
                    paid.install();
                }
                let envelope = frame.admitted_rule_action(&front, &settled).unwrap();
                let body = hot.action_to_event(envelope).unwrap();
                if index == 3 {
                    assert!(matches!(
                        &body,
                        WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                    ));
                }
                hot.preflight_domain_event(&body).unwrap();
                hot.append_action_accepted_event(&front.original).unwrap();
                let expected_index = hot.journal.events.len();
                let expected_id = hot.append_event(body, cause).unwrap();
                let mut pending = Some(settled);
                let mut actual = frame
                    .dispatch_settled_action(&front, &mut pending, MAX)
                    .unwrap()
                    .unwrap();
                assert!(pending.is_none());
                assert_eq!(actual.has_replacement(), index == 0);
                assert_eq!(actual.result().index, expected_index);
                assert_eq!(actual.result().id, expected_id);
                assert_eq!(
                    frame
                        .commands
                        .stage
                        .as_ref()
                        .unwrap()
                        .indexed_lifecycle_fields_for_test()
                        .2,
                    hot.journal.events.as_slice()
                );
                let prefix = || super::super::super::rule_frame::TickRulePrefix {
                    treasury: &treasury,
                    read_reducer_state: &no_reducer,
                };
                assert_eq!(
                    frame
                        .run_settled_pre_post_events(
                            &front,
                            &mut actual,
                            prefix(),
                            &mut worker,
                            MAX
                        )
                        .unwrap_or_else(|_| panic!("native Contract PostEvent")),
                    0
                );
                assert_eq!(
                    frame
                        .run_settled_post_action(&front, actual, prefix(), &mut worker, MAX)
                        .unwrap_or_else(|_| panic!("native Contract PostAction")),
                    0
                );
            }
            let balance = hot.state.resources[&ResourceKind::Electricity];
            assert!(balance > 1);
            let cost = crate::ResourceDelta {
                entries: BTreeMap::from([(ResourceKind::Electricity, -balance)]),
            };
            let fee = StagedRuleFeeSettlement {
                general: &cost,
                with_distance: &cost,
                disposition: RuleActionDisposition::Accepted,
            };
            hot.apply_rule_fee_settlement(&fee).unwrap();
            let RuleFeeSettlementOutcome::Ready(paid) = frame
                .commands
                .stage
                .as_mut()
                .unwrap()
                .prepare_indexed_rule_fee(frame.control, &fee, &treasury)
                .unwrap()
            else {
                panic!("subsequent fee requires the paid contract credit");
            };
            paid.install();
            assert_eq!(hot.state.resources[&ResourceKind::Electricity], 0);
            let fields = frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .indexed_state_root_fields(frame.control)
                .unwrap();
            assert_eq!(fields.treasury.get(&ResourceKind::Electricity), Some(&0));
            assert_eq!(
                fields.agent_resources[CREATOR].resources,
                hot.state.agents[CREATOR].state.resources
            );
            assert!(
                fields.agent_resources[CREATOR]
                    .resources
                    .get(ResourceKind::Data)
                    < 7
            );
            assert_eq!(
                hot.state.economic_contracts[ID].status,
                EconomicContractStatus::Settled
            );
            assert_eq!(
                &*frame.prefix_state_root(8 << 20).unwrap(),
                &hot.current_state_root_hash().unwrap()
            );
        },
    );
}
