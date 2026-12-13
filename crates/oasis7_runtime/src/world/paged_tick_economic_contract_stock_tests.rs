//! Native Contract payer custody and activity against the paid command Stage.
use super::*;
use crate::world::paged_actions::tests::Pages;

pub(super) fn install_contract_module_fixture(
    source: &mut World,
) -> (crate::ModuleManifest, oasis7_wasm_abi::ModuleOutput) {
    source
        .state
        .agents
        .get_mut(CREATOR)
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Data, 7)
        .unwrap();
    let manifest = crate::ModuleManifest {
        module_id: "contract-fee-module".into(),
        name: "contract fee fixture".into(),
        version: "1".into(),
        kind: crate::ModuleKind::Reducer,
        role: Default::default(),
        wasm_hash: "contract-fee-artifact".into(),
        interface_version: "wasm-1".into(),
        exports: vec![],
        subscriptions: vec![],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: Default::default(),
    };
    source
        .state
        .module_artifact_owners
        .insert(manifest.wasm_hash.clone(), CREATOR.into());
    let output = oasis7_wasm_abi::ModuleOutput {
        new_state: None,
        effects: vec![],
        emits: vec![],
        tick_lifecycle: None,
        output_bytes: 0,
    };
    (manifest, output)
}

pub(super) fn charge_contract_module<C: FnMut() -> bool>(
    frame: &mut TickFrame<'_, '_, '_, '_, Pages, Pages, C>,
    manifest: &crate::ModuleManifest,
    output: &oasis7_wasm_abi::ModuleOutput,
    treasury: &BTreeMap<ResourceKind, i64>,
    trace: &str,
) {
    use crate::world::capability_authorization_command_stage::module_charge::{
        OrdinaryRuntimeCharge, RuntimeChargeSources,
    };
    let control = frame.control;
    let agents = &frame.agents;
    frame
        .commands
        .stage
        .as_mut()
        .unwrap()
        .try_charge_indexed_ordinary_module(
            control,
            OrdinaryRuntimeCharge {
                module_id: "contract-instance",
                trace_id: trace,
                manifest,
                input_bytes: 1,
                output,
            },
            RuntimeChargeSources {
                modules: frame.modules.view(),
                treasury,
            },
            |id| control.with_io(|tx, _, _, ctx| tx.contribute(|_| agents.resources(id, ctx))),
            MAX,
        )
        .unwrap_or_else(|_| panic!("original paid module charge at {trace}"));
}

#[test]
fn passive_contract_stock_does_not_shadow_a_later_original_actor_touch() {
    use super::super::super::rule_frame::TickRulePrefix;
    use crate::world::capability_authorization_command_stage::RawCommandWorker;
    use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
    use std::{path::Path, sync::atomic::AtomicBool};

    let mut source = world(ResourceKind::Electricity);
    source.chain_resource_manifest.world_id = "contract-world".into();
    source.chain_resource_manifest.chain_id = "contract-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
    accept_in_hot(&mut source, ResourceKind::Electricity, false);
    // A restored retained actor can be ahead of this Tick's clock. Its
    // passive balance change must retain that exact scalar until a true touch.
    let retained_activity = 17;
    source.state.agents.get_mut(PEER).unwrap().last_active = retained_activity;
    let treasury = source.state.resources.clone();
    source.submit_action(settle());
    let destination = GeoPos::new(1, 2, 3);
    source.submit_action(Action::MoveAgent {
        agent_id: PEER.into(),
        to: destination,
    });
    let historic_events = source.journal.events.len();
    let mut hot = source.clone();

    with_frame(
        source,
        || false,
        |frame, _| {
            let now = frame.clock.time();
            assert!(now < retained_activity);
            hot.state.time = now;
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let prefix = || TickRulePrefix {
                treasury: &treasury,
                read_reducer_state: &no_reducer,
            };
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new(
                    "no-contract-activity-module",
                )),
                limits: WorkerLimitsV1 {
                    address_space_bytes: MAX as u64,
                    max_request_bytes: MAX as u64,
                    max_output_bytes: MAX as u64,
                    wall_time_ms: 1000,
                },
                cancelled: &cancelled,
                maximum_owned: MAX,
            };
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let settled = frame
                .run_and_settle_front_rule(&front, prefix(), &mut worker, &[], MAX)
                .unwrap_or_else(|_| panic!("original contract settlement Rule"));
            let body = hot.action_to_event(&front.original).unwrap();
            assert!(matches!(
                &body,
                WorldEventBody::Domain(DomainEvent::EconomicContractSettled { .. })
            ));
            hot.preflight_domain_event(&body).unwrap();
            hot.append_action_accepted_event(&front.original).unwrap();
            hot.append_event(body, Some(CausedBy::Action(front.original.id)))
                .unwrap();
            frame
                .publish_economic_contract(&front, settled, MAX)
                .unwrap()
                .unwrap();
            let stage = frame.commands.stage.as_ref().unwrap();
            let stocks = stage
                .indexed_state_root_fields(frame.control)
                .unwrap()
                .agent_resources;
            assert_eq!(hot.state.agents[PEER].last_active, retained_activity);
            assert_eq!(stocks[PEER].last_active, retained_activity);
            assert_eq!(
                stocks[PEER].resources,
                hot.state.agents[PEER].state.resources
            );
            assert_eq!(
                &*frame.prefix_state_root(8 << 20).unwrap(),
                &hot.current_state_root_hash().unwrap()
            );

            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let settled = frame
                .run_and_settle_front_rule(&front, prefix(), &mut worker, &[], MAX)
                .unwrap_or_else(|_| panic!("original movement Rule"));
            let body = hot.action_to_event(&front.original).unwrap();
            assert!(matches!(
                &body,
                WorldEventBody::Domain(DomainEvent::AgentMoved { .. })
            ));
            hot.preflight_domain_event(&body).unwrap();
            hot.append_action_accepted_event(&front.original).unwrap();
            hot.append_event(body, Some(CausedBy::Action(front.original.id)))
                .unwrap();
            frame
                .dispatch_settled_action(&front, &mut Some(settled), MAX)
                .unwrap()
                .unwrap();
            assert_eq!(hot.state.agents[PEER].last_active, now);
            assert_eq!(hot.state.agents[PEER].state.pos, destination);
            let stage = frame.commands.stage.as_ref().unwrap();
            let stocks = stage
                .indexed_state_root_fields(frame.control)
                .unwrap()
                .agent_resources;
            assert_eq!(stocks[PEER].last_active, retained_activity);
            assert_eq!(
                stocks[PEER].resources,
                hot.state.agents[PEER].state.resources
            );
            assert_eq!(
                stage.indexed_lifecycle_fields_for_test().2,
                &hot.journal.events[historic_events..]
            );
            assert_eq!(
                &*frame.prefix_state_root(8 << 20).unwrap(),
                &hot.current_state_root_hash().unwrap()
            );
        },
    );
}

#[test]
fn indexed_contract_append_refuses_an_intervening_paid_payer_edit() {
    assert_contract_stock_refusal(true);
}

#[test]
fn indexed_contract_append_refuses_settlement_stocks_on_acceptance() {
    assert_contract_stock_refusal(false);
}

fn assert_contract_stock_refusal(intervening_fee: bool) {
    let mut source = world(ResourceKind::Electricity);
    source.chain_resource_manifest.world_id = "contract-world".into();
    source.chain_resource_manifest.chain_id = "contract-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
    accept_in_hot(&mut source, ResourceKind::Electricity, false);
    let (manifest, output) = install_contract_module_fixture(&mut source);
    let treasury = source.state.resources.clone();
    source.submit_action(settle());
    with_frame(
        source,
        || false,
        |frame, _| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            frame.ensure_tick_journal_stage().unwrap();
            charge_contract_module(frame, &manifest, &output, &treasury, "before-planning");
            let stage = frame.commands.stage.as_ref().unwrap();
            let fields = stage.indexed_state_root_fields(frame.control).unwrap();
            let before = fields.agent_resources[CREATOR]
                .resources
                .get(ResourceKind::Data);
            let source = ContractStage {
                stage,
                stock_guard: frame.control.with_io(|tx, _, _, _| tx.guard()),
                action_id: front.original.id,
                treasury: fields.treasury,
                stocks: fields.agent_resources,
            };
            let (body, mut writes) = frame
                .prepare_contract_result(
                    &front.original,
                    ContractOrganizationSource::Detached(&[]),
                    Some(source),
                    MAX,
                    |_, _| Ok(true),
                )
                .unwrap()
                .unwrap();
            assert!(matches!(
                body.value(),
                DomainEvent::EconomicContractSettled { .. }
            ));
            let stocks = writes.as_mut().unwrap().stage_stocks.take().unwrap();

            let (body, expected_error) = if intervening_fee {
                // This touches the same payer through the real module charge
                // while leaving the resource bank's key count and layout intact.
                charge_contract_module(frame, &manifest, &output, &treasury, "after-planning");
                (body, "native Actor stock predecessor changed")
            } else {
                // Reuse the native accepted result from the retained Hot
                // journal as the wrong event family for these settlement stocks.
                let (accepter_agent_id, contract_id) = frame
                    .base
                    .journal
                    .events
                    .iter()
                    .find_map(|event| match &event.body {
                        WorldEventBody::Domain(DomainEvent::EconomicContractAccepted {
                            accepter_agent_id,
                            contract_id,
                        }) => Some((accepter_agent_id, contract_id)),
                        _ => None,
                    })
                    .unwrap();
                let accepted = frame
                    .contribute(|ctx| {
                        Ok(ctx.construct_tick_domain_event_body(
                            DomainEventParts::EconomicContractAccepted {
                                accepter_agent_id,
                                contract_id,
                            },
                            MAX,
                        )?)
                    })
                    .unwrap();
                (accepted, "native Actor stock event source changed")
            };
            assert!(matches!(
                frame.append_contract_result(&front, body, true, Some(stocks), MAX),
                Err(PagedActionError::Invalid(actual)) if actual == expected_error
            ));
            let (latest, _, events) = frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .indexed_lifecycle_fields_for_test();
            let after = latest[CREATOR].resources.get(ResourceKind::Data);
            if intervening_fee {
                assert!(after < before);
            } else {
                assert_eq!(after, before);
            }
            assert!(!events.iter().any(|event| matches!(
                event.body,
                WorldEventBody::Domain(DomainEvent::EconomicContractSettled { .. })
            )));
            assert!(frame.control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        },
    );
}
