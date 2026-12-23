use super::*;

#[test]
fn data_settlement_uses_the_grant_or_revocation_published_at_the_previous_front() {
    use super::super::super::rule_frame::TickRulePrefix;
    use crate::world::capability_authorization_command_stage::RawCommandWorker;
    use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
    use std::{path::Path, sync::atomic::AtomicBool};

    for grant in [false, true] {
        let mut source = world(ResourceKind::Data);
        source.chain_resource_manifest.world_id = "economic-world".into();
        source.chain_resource_manifest.chain_id = "economic-chain".into();
        source.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
        accept_in_hot(&mut source, ResourceKind::Data, false);
        if grant {
            source.submit_action(Action::GrantDataAccess {
                owner_agent_id: CREATOR.into(),
                grantee_agent_id: PEER.into(),
            });
        } else {
            source
                .state
                .data_access_permissions
                .insert(CREATOR.into(), BTreeSet::from([PEER.into()]));
            source.submit_action(Action::RevokeDataAccess {
                owner_agent_id: CREATOR.into(),
                grantee_agent_id: PEER.into(),
            });
        }
        source.submit_action(settle());
        let treasury = source.state.resources.clone();
        let historic_events = source.journal.events.len();
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                let cancelled = AtomicBool::new(false);
                let mut worker = RawCommandWorker {
                    executable: WorkerExecutableV1::FixturePath(Path::new(
                        "no-contract-permission-rule",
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
                let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
                for index in 0..2 {
                    let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                    let settled = frame
                        .run_and_settle_front_rule(
                            &front,
                            TickRulePrefix {
                                treasury: &treasury,
                                read_reducer_state: &no_reducer,
                            },
                            &mut worker,
                            &[],
                            MAX,
                        )
                        .unwrap_or_else(|_| panic!("native contract permission Rule"));
                    let body = hot.action_to_event(&front.original).unwrap();
                    assert!(matches!(
                        (index, grant, &body),
                        (
                            0,
                            true,
                            WorldEventBody::Domain(DomainEvent::DataAccessGranted { .. })
                        ) | (
                            0,
                            false,
                            WorldEventBody::Domain(DomainEvent::DataAccessRevoked { .. })
                        ) | (
                            1,
                            true,
                            WorldEventBody::Domain(DomainEvent::EconomicContractSettled { .. })
                        ) | (
                            1,
                            false,
                            WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                        )
                    ));
                    hot.append_action_accepted_event(&front.original).unwrap();
                    let id = hot
                        .append_event(body, Some(CausedBy::Action(front.original.id)))
                        .unwrap();
                    let published = frame
                        .dispatch_settled_action(&front, &mut Some(settled), MAX)
                        .unwrap()
                        .unwrap();
                    assert_eq!(published.result().id, id);
                    assert_eq!(
                        frame
                            .commands
                            .stage
                            .as_ref()
                            .unwrap()
                            .indexed_lifecycle_fields_for_test()
                            .2,
                        &hot.journal.events[historic_events..]
                    );
                    assert_eq!(
                        &*frame.prefix_state_root(8 << 20).unwrap(),
                        &hot.current_state_root_hash().unwrap()
                    );
                }
            },
        );
    }
}
