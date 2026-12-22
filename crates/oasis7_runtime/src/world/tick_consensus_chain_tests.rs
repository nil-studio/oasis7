//! Frozen pre-extraction Hot fold is the independent compatibility oracle.
use super::*;

fn fixture() -> World {
    let mut world = World::new();
    world.add_capability(crate::CapabilityGrant::allow_all("cap"));
    world.set_policy(crate::PolicySet::allow_all());
    for i in 0..2 {
        world
            .emit_effect(
                "http.request",
                serde_json::json!({"sequence":i,"body":"原件".repeat(16_384)}),
                "cap",
                crate::EffectOrigin::System,
            )
            .unwrap();
    }
    assert!(!world.tick_consensus_records.is_empty());
    world
}
fn work() -> oasis7_wasm_abi::CanonicalCborWorkV1 {
    oasis7_wasm_abi::CanonicalCborWorkV1 {
        visits_remaining: 10_000_000,
        bytes_remaining: 1 << 30,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    }
}
fn quota() -> oasis7_formal_protocol::incremental_value::ValueIoBudget {
    oasis7_formal_protocol::incremental_value::ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}
fn retained_without_reader(world: &mut World) {
    use oasis7_formal_protocol::controlled_authority::formal::business_index::BusinessIndexRootV1;
    use oasis7_world_state::formal_retained_history::FormalRetainedHistoryRootV1;
    world.state.retained_history_root = Some(
        FormalRetainedHistoryRootV1::from_index_root(BusinessIndexRootV1::empty().unwrap())
            .unwrap(),
    );
    assert!(world.formal_history_reader.is_none());
}

#[test]
fn paid_tick_chain_matches_frozen_hot_order_and_owned_diagnostics() {
    let base_world = fixture();
    for case in 0..10 {
        let mut world = base_world.clone();
        match case {
            0 => {}
            1 => world.tick_consensus_records[0].certificate.authority_source = String::new(),
            2 => {
                world.tick_consensus_records[0].certificate.authority_source =
                    "untrusted\n".repeat(8192)
            }
            3 => {
                world.tick_consensus_records[0].block.header.parent_hash = "wrong-parent".into();
                world.tick_consensus_records[0].certificate.consensus_height = 99;
            }
            4 => world.tick_consensus_records[0].certificate.consensus_height = 99,
            5 => world.tick_consensus_records[0].certificate.block_hash = "wrong-block-hash".into(),
            6 | 7 => {
                let record = &mut world.tick_consensus_records[0];
                if case == 6 {
                    record.block.header.events_hash = "wrong-events".into();
                } else {
                    record.block.header.state_root = "wrong-state".into();
                }
                record.certificate.block_hash = record.block.block_hash();
            }
            8 | 9 => {
                world.tick_consensus_records[0]
                    .block
                    .ordered_event_ids
                    .push(u64::MAX);
                if case == 9 {
                    retained_without_reader(&mut world);
                }
            }
            _ => unreachable!(),
        }
        let expected = original_hot(&world);
        assert_eq!(
            format!("{:?}", world.first_tick_consensus_drift()),
            format!("{expected:?}")
        );
        if case == 9 {
            assert!(
                expected
                    .as_ref()
                    .unwrap()
                    .reason
                    .contains("verified formal history reader is not attached")
            );
        }
        let before = world.snapshot();
        let memory = oasis7_proto::memory_budget::MemoryBudget::new(8 << 20, 0).unwrap();
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let result = ctx.contribute(|ctx| check_chain(&world, &mut Paid { ctx }));
        match expected {
            None => assert!(result.is_ok(), "case={case} {result:?}"),
            Some(expected) => {
                let error = result.unwrap_err();
                assert!(
                    format!("{error:?}").contains(&format!("{:?}", expected.reason)),
                    "case={case}: {error:?}"
                );
                assert!(ctx.is_poisoned());
                drop(ctx);
                assert!(memory.used() > 0, "owned drift reason outlives its context");
                drop(error);
                assert_eq!(memory.used(), 0);
                assert_eq!(world.snapshot(), before);
                continue;
            }
        }
        assert_eq!(world.snapshot(), before);
        drop(result);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn paid_tick_chain_empty_and_future_retained_error_preserve_original_behavior() {
    for future in [false, true] {
        let mut world = if future { fixture() } else { World::new() };
        if future {
            retained_without_reader(&mut world);
            let record = &mut world.tick_consensus_records[0];
            record.block.header.tick = world.state.time + 1;
            record.certificate.block_hash = record.block.block_hash();
            assert!(
                original_hot(&world)
                    .unwrap()
                    .reason
                    .contains("retained Tick event is in the future")
            );
        }
        let expected = original_hot(&world);
        let memory = oasis7_proto::memory_budget::MemoryBudget::new(8 << 20, 0).unwrap();
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let result = ctx.contribute(|ctx| check_chain(&world, &mut Paid { ctx }));
        if let Some(expected) = expected {
            assert!(
                format!("{:?}", result.as_ref().unwrap_err())
                    .contains(&format!("{:?}", expected.reason))
            );
        } else {
            assert!(result.is_ok());
        }
        drop(result);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn paid_tick_chain_budget_or_cancellation_cannot_become_a_business_drift() {
    let base_world = fixture();
    for limited in [0, 1, 2] {
        let world = base_world.clone();
        let before = world.snapshot();
        let memory = oasis7_proto::memory_budget::MemoryBudget::new(4096, 0).unwrap();
        let stop = std::cell::Cell::new(false);
        let mut q = quota();
        let mut allowance = work();
        if limited == 0 {
            allowance.visits_remaining = 0;
        }
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, allowance, 1_000_000, || stop.get()).unwrap();
        let blocker = if limited == 1 {
            Some(
                memory
                    .reserve(4096 - memory.used() - 1, MemoryClass::Ordinary)
                    .unwrap(),
            )
        } else {
            None
        };
        stop.set(limited == 2);
        let error = ctx
            .contribute(|ctx| check_chain(&world, &mut Paid { ctx }))
            .unwrap_err();
        match limited {
            0 => assert!(matches!(error, PagedActionError::Page(_))),
            1 => assert!(matches!(
                error,
                PagedActionError::Execution(
                    oasis7_formal_protocol::incremental_execution::ExecutionError::Memory(_)
                )
            )),
            2 => assert!(matches!(error, PagedActionError::Page(_))),
            _ => unreachable!(),
        }
        assert!(ctx.is_poisoned());
        assert_eq!(world.snapshot(), before);
        drop(error);
        drop(ctx);
        drop(blocker);
        assert_eq!(memory.used(), 0);
    }
}

fn original_hot(world: &World) -> Option<TickConsensusDriftReport> {
    let boundary = match world.formal_tick_consensus_boundary() {
        Ok(boundary) => boundary,
        Err(err) => {
            return Some(TickConsensusDriftReport {
                tick: world.state.time,
                reason: format!("{err:?}"),
            });
        }
    };
    let mut expected_parent = boundary
        .as_ref()
        .map(|r| r.certificate.block_hash.clone())
        .unwrap_or_else(|| TICK_CONSENSUS_GENESIS_PARENT_HASH.to_string());
    let Some(mut expected_height) = world.formal_archived_tick_consensus_count.checked_add(1)
    else {
        return Some(TickConsensusDriftReport {
            tick: world.state.time,
            reason: "Tick height overflow".into(),
        });
    };
    for record in &world.tick_consensus_records {
        if let Err(err) = world.validate_tick_consensus_record_metadata(record) {
            return Some(TickConsensusDriftReport {
                tick: record.block.header.tick,
                reason: format!("{err:?}"),
            });
        }
        if record.block.header.parent_hash != expected_parent {
            return Some(TickConsensusDriftReport {
                tick: record.block.header.tick,
                reason: format!(
                    "tick consensus parent hash mismatch tick={} expected={} found={}",
                    record.block.header.tick, expected_parent, record.block.header.parent_hash
                ),
            });
        }
        if record.certificate.consensus_height != expected_height {
            return Some(TickConsensusDriftReport {
                tick: record.block.header.tick,
                reason: format!(
                    "tick consensus height mismatch tick={} expected={} found={}",
                    record.block.header.tick, expected_height, record.certificate.consensus_height
                ),
            });
        }
        let block_hash = record.block.block_hash();
        if record.certificate.block_hash != block_hash {
            return Some(TickConsensusDriftReport {
                tick: record.block.header.tick,
                reason: format!(
                    "tick consensus block hash mismatch tick={} expected={} found={}",
                    record.block.header.tick, block_hash, record.certificate.block_hash
                ),
            });
        }
        let events_hash = match world
            .hash_tick_events_from_ids(record.block.header.tick, &record.block.ordered_event_ids)
        {
            Ok(value) => value,
            Err(err) => {
                return Some(TickConsensusDriftReport {
                    tick: record.block.header.tick,
                    reason: format!("{err:?}"),
                });
            }
        };
        if events_hash != record.block.header.events_hash {
            return Some(TickConsensusDriftReport {
                tick: record.block.header.tick,
                reason: format!(
                    "tick events hash mismatch tick={} expected={} found={}",
                    record.block.header.tick, events_hash, record.block.header.events_hash
                ),
            });
        }
        expected_parent = record.certificate.block_hash.clone();
        expected_height = expected_height.saturating_add(1);
    }
    if let Some(record) = world.tick_consensus_records.last() {
        let current_state_root = match world.current_state_root_hash() {
            Ok(value) => value,
            Err(err) => {
                return Some(TickConsensusDriftReport {
                    tick: record.block.header.tick,
                    reason: format!("{err:?}"),
                });
            }
        };
        if record.block.header.state_root != current_state_root {
            return Some(TickConsensusDriftReport {
                tick: record.block.header.tick,
                reason: format!(
                    "latest state root mismatch tick={} expected={} found={}",
                    record.block.header.tick, current_state_root, record.block.header.state_root
                ),
            });
        }
    }
    None
}

#[test]
fn paid_tick_chain_malformed_state_preserves_original_codec_report_and_backing() {
    use oasis7_agent_api::world_action::{
        Action, GovernanceAuthorizationV1, GovernanceAuthorizedActionV1,
    };
    use oasis7_world_state::governance::FinalityKeyRotationRecordV1;
    let mut world = fixture();
    let record = FinalityKeyRotationRecordV1 {
        authorized_action: GovernanceAuthorizedActionV1 {
            action: Box::new(Action::QueryObservation {
                agent_id: "wrong-rotation-kind".into(),
            }),
            authorization: GovernanceAuthorizationV1 {
                schema_version: 1,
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
            },
        },
        applied_at_tick: world.state.time,
    };
    world
        .state
        .governance_finality_key_rotations
        .insert("malformed".into(), record.clone());
    let expected = original_hot(&world).expect("original state serializer rejects wrong action");
    assert!(
        expected
            .reason
            .contains("rotation record does not retain a rotation action")
    );
    assert_eq!(
        world.first_tick_consensus_drift().unwrap().reason,
        expected.reason
    );
    let memory = oasis7_proto::memory_budget::MemoryBudget::new(8 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let error = ctx
        .contribute(|ctx| check_chain(&world, &mut Paid { ctx }))
        .unwrap_err();
    assert!(
        format!("{error:?}").contains(&format!("{:?}", expected.reason)),
        "{error:?}"
    );
    assert!(ctx.is_poisoned());
    assert_eq!(
        world
            .state
            .governance_finality_key_rotations
            .get("malformed"),
        Some(&record)
    );
    drop(ctx);
    assert!(memory.used() >= size_of::<WorldError>() + expected.reason.len());
    drop(error);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_tick_chain_short_json_source_work_preserves_fatal_resource_error() {
    let world = fixture();
    let inputs: Vec<_> = world
        .journal
        .events
        .iter()
        .map(|event| TickEventHashInput {
            id: event.id,
            caused_by: &event.caused_by,
            body: &event.body,
        })
        .collect();
    let memory = oasis7_proto::memory_budget::MemoryBudget::new(8 << 20, 0).unwrap();
    let mut q = quota();
    let mut short = work();
    short.bytes_remaining = 2048;
    let mut ctx = ControlPageContext::new(&memory, &mut q, short, 1_000_000, || false).unwrap();
    let error = ctx
        .contribute(|ctx| Paid { ctx }.json_hash(&inputs, world.state.time))
        .err()
        .expect("short source scan work");
    let detail = format!("{error:?}");
    assert!(
        detail.contains("ResourceLimited") && detail.contains("control consumer bytes"),
        "{detail}"
    );
    assert!(
        !detail.contains("PaidWorld"),
        "work exhaustion is not a business drift: {detail}"
    );
    assert!(ctx.is_poisoned());
    drop(error);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}
