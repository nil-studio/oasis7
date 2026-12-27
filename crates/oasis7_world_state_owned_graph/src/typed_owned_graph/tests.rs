use super::*;
use oasis7_formal_protocol::incremental_value::{ValueIoBudget, ValueTreeError};
use oasis7_proto::memory_budget::{MemoryBudget, requested_btree_bytes};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use serde_json::Value;
use std::cell::Cell;

fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}

fn work(visits: u64, bytes: u64, depth: usize) -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: visits,
        bytes_remaining: bytes,
        max_depth: depth,
        max_map_keys: 0,
        max_key_bytes: 0,
    }
}

#[test]
fn action_reader_body_fixtures_rebuild_as_paid_event_parts() {
    use crate::world_event::WorldEvent;

    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut count = 0;
    let fixtures = [
        crate::world_event::WorldEventBody::Domain(crate::events::DomainEvent::AgentMoved {
            agent_id: "fixture".into(),
            from: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
            to: oasis7_agent_api::world_action::GeoPos::new(1, 0, 0),
        }),
        crate::world_event::WorldEventBody::EffectQueued(crate::effect::EffectIntent {
            birth_era: None,
            intent_id: "fixture".into(),
            kind: "fixture".into(),
            params: Value::Null,
            cap_ref: "fixture".into(),
            origin: crate::effect::EffectOrigin::System,
        }),
        crate::world_event::WorldEventBody::ReceiptAppended(
            oasis7_world_state_records::effect::EffectReceipt {
                birth_era: None,
                world: None,
                intent_payload_digest: None,
                intent_id: "fixture".into(),
                status: "fixture".into(),
                payload: Value::Null,
                cost_cents: None,
                signature: None,
            },
        ),
        crate::world_event::WorldEventBody::CapabilityAuthorization(
            crate::world_event::CapabilityAuthorizationEvent::SystemIdentityInstalled {
                system_id: "fixture".into(),
                epoch: 1,
            },
        ),
        crate::world_event::WorldEventBody::PolicyDecisionRecorded(
            crate::policy::PolicyDecisionRecord {
                intent_id: "fixture".into(),
                decision: crate::policy::PolicyDecision::Allow,
                effect_kind: "fixture".into(),
                cap_ref: "fixture".into(),
                origin_kind: crate::effect::OriginKind::System,
            },
        ),
        crate::world_event::WorldEventBody::RuleDecisionRecorded(
            crate::rules::RuleDecisionRecord {
                action_id: 1,
                module_id: "fixture".into(),
                stage: crate::modules::ModuleSubscriptionStage::PreAction,
                verdict: crate::rules::RuleVerdict::Allow,
                override_action: None,
                cost: crate::rules::ResourceDelta::default(),
                notes: Vec::new(),
            },
        ),
        crate::world_event::WorldEventBody::ActionOverridden(crate::rules::ActionOverrideRecord {
            action_id: 1,
            original_action: crate::events::Action::MoveAgent {
                agent_id: "fixture".into(),
                to: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
            },
            override_action: crate::events::Action::MoveAgent {
                agent_id: "fixture".into(),
                to: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
            },
        }),
        crate::world_event::WorldEventBody::Governance(
            crate::governance::GovernanceEvent::FinalityEpochSnapshotRemoved {
                epoch_id: 1,
                snapshot: crate::governance::GovernanceFinalityEpochSnapshot {
                    epoch_id: 1,
                    threshold_bps: 1,
                    min_unique_signers: 1,
                    validator_set_hash: "fixture".into(),
                    stake_root: "fixture".into(),
                    threshold: 1,
                    signer_node_ids: Vec::new(),
                    validator_stakes: std::collections::BTreeMap::new(),
                },
            },
        ),
        crate::world_event::WorldEventBody::ModuleEvent(oasis7_wasm_abi::ModuleEvent {
            proposal_id: 1,
            kind: oasis7_wasm_abi::ModuleEventKind::ActivateModule {
                module_id: "fixture".into(),
                version: "fixture".into(),
                activated_by: "fixture".into(),
            },
        }),
        crate::world_event::WorldEventBody::ModuleCallFailed(oasis7_wasm_abi::ModuleCallFailure {
            module_id: "fixture".into(),
            trace_id: "fixture".into(),
            code: oasis7_wasm_abi::ModuleCallErrorCode::Trap,
            detail: "fixture".into(),
        }),
        crate::world_event::WorldEventBody::ModuleEmitted(oasis7_wasm_abi::ModuleEmitEvent {
            module_id: "fixture".into(),
            trace_id: "fixture".into(),
            kind: "fixture".into(),
            payload: Value::Null,
        }),
        crate::world_event::WorldEventBody::ModuleStateUpdated(
            oasis7_wasm_abi::ModuleStateUpdate {
                module_id: "fixture".into(),
                trace_id: "fixture".into(),
                state: Vec::new(),
            },
        ),
        crate::world_event::WorldEventBody::ModuleRuntimeCharged(
            crate::world_event::ModuleRuntimeChargeEvent {
                module_id: "fixture".into(),
                trace_id: "fixture".into(),
                payer_agent_id: "fixture".into(),
                compute_fee_kind: oasis7_agent_api::world_action::ResourceKind::Electricity,
                compute_fee_amount: 1,
                electricity_fee_kind: oasis7_agent_api::world_action::ResourceKind::Electricity,
                electricity_fee_amount: 1,
                input_bytes: 1,
                output_bytes: 1,
                effect_count: 1,
                emit_count: 1,
            },
        ),
        crate::world_event::WorldEventBody::ProductValidationDeliveryCursorUpdated(
            crate::state::ProductValidationDeliveryCursor {
                routed_through_event_id: 1,
                event_id_era: 1,
            },
        ),
        crate::world_event::WorldEventBody::SnapshotCreated(crate::snapshot::SnapshotMeta {
            journal_len: 1,
        }),
        crate::world_event::WorldEventBody::ManifestUpdated(crate::manifest::ManifestUpdate {
            manifest: crate::manifest::Manifest {
                version: 1,
                content: Value::Null,
            },
            manifest_hash: "fixture".into(),
        }),
        crate::world_event::WorldEventBody::RollbackApplied(crate::snapshot::RollbackEvent {
            snapshot_hash: "fixture".into(),
            snapshot_journal_len: 1,
            prior_journal_len: 1,
            reason: "fixture".into(),
            rollback_ticket: "fixture".into(),
            on_call_approver: "fixture".into(),
            governance_approver: "fixture".into(),
            on_call_authority_id: "fixture".into(),
            governance_authority_id: "fixture".into(),
            authorization_nonce: "fixture".into(),
        }),
    ];
    fixtures.into_iter().for_each(|body| {
        let expected = WorldEvent {
            id: 77,
            time: 91,
            caused_by: None,
            body,
        };
        let destination = {
            let mut io = quota();
            let rules = CanonicalCborWorkV1 {
                max_map_keys: 1024,
                max_key_bytes: 1 << 16,
                ..work(100_000, 1 << 20, 64)
            };
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, rules, 100_000, || false).unwrap();
            let bytes = ctx.canonical_bytes(&expected, 1 << 20).unwrap();
            let original = ctx
                .decode_world_event_original(bytes.as_slice(), 1 << 20)
                .unwrap();
            let value = original.value();
            ctx.construct_tick_event_parts(
                TickEventMeta {
                    id: value.id,
                    time: value.time,
                    caused_by: value.caused_by.as_ref(),
                },
                WorldEventBodyParts::borrow_fields(&value.body),
                1 << 20,
            )
            .unwrap()
        };
        assert_eq!(destination.value(), &expected);
        assert!(destination.uses_budget(&memory));
        assert!(memory.used() >= size_of::<WorldEvent>());
        drop(destination);
        assert_eq!(memory.used(), 0);
        count += 1;
    });
    assert_eq!(count, 17);
}

#[test]
fn json_clone_measures_destination_lengths_without_reserving_memory() {
    let memory = MemoryBudget::new(1024, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(64, 64, 8), 0, || false).unwrap();
    let mut item = String::with_capacity(256);
    item.push_str("你好");
    let mut values = Vec::with_capacity(16);
    values.push(Value::String(item));
    let mut object = serde_json::Map::new();
    object.insert("v".into(), Value::Array(values));
    let before = memory.used();
    assert_eq!(
        ctx.tick_json_clone_allocation(&Value::Object(object), 0)
            .unwrap(),
        requested_btree_bytes::<String, Value>(1).unwrap() + 1 + size_of::<Value>() + "你好".len()
    );
    assert_eq!(memory.used(), before);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn clone_and_retained_account_for_different_container_backing() {
    let memory = MemoryBudget::new(2048, 0).unwrap();
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, work(100, 100, 8), 0, || false).unwrap();
    let mut source = Vec::with_capacity(5);
    source.push(String::with_capacity(20));
    let mut measure = Work {
        ctx: &mut ctx,
        fresh_empty_trees: false,
    };
    assert_eq!(
        children::<false, _, _>(&source, &mut measure, 0).unwrap(),
        size_of::<String>()
    );
    assert_eq!(
        children::<true, _, _>(&source, &mut measure, 0).unwrap(),
        source.capacity() * size_of::<String>() + source[0].capacity()
    );
    let tree = BTreeMap::<u32, u64>::new();
    assert_eq!(children::<false, _, _>(&tree, &mut measure, 0).unwrap(), 0);
    assert_eq!(
        children::<true, _, _>(&tree, &mut measure, 0).unwrap(),
        requested_btree_bytes::<u32, u64>(1).unwrap()
    );
    measure.fresh_empty_trees = true;
    assert_eq!(children::<true, _, _>(&tree, &mut measure, 0).unwrap(), 0);
}

#[test]
fn json_clone_exact_work_limit_succeeds_and_each_shortfall_latches() {
    let source = Value::Array(vec![Value::String("abc".into())]);
    let memory = MemoryBudget::new(1024, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(5, 3, 3), 0, || false).unwrap();
    assert_eq!(
        ctx.tick_json_clone_allocation(&source, 0).unwrap(),
        size_of::<Value>() + 3
    );
    drop(ctx);

    for (limit, expected) in [
        (work(4, 3, 3), "control consumer visits"),
        (work(5, 2, 3), "control consumer bytes"),
        (work(5, 3, 2), "control consumer depth"),
    ] {
        let mut ctx = ControlPageContext::new(&memory, &mut io, limit, 0, || false).unwrap();
        let before = memory.used();
        assert!(matches!(
            ctx.tick_json_clone_allocation(&source, 0),
            Err(ControlPageError::Value(ValueTreeError::ResourceLimited(reason))) if reason == expected
        ));
        assert!(matches!(
            ctx.tick_json_clone_allocation(&Value::Null, 0),
            Err(ControlPageError::Poisoned)
        ));
        assert_eq!(memory.used(), before);
    }
}

#[test]
fn json_clone_cancellation_during_nested_measurement_latches() {
    let memory = MemoryBudget::new(2048, 0).unwrap();
    let mut io = quota();
    let checks = Cell::new(0);
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(100, 100, 8), 0, || {
        checks.set(checks.get() + 1);
        checks.get() >= 8
    })
    .unwrap();
    let before = memory.used();
    assert!(matches!(
        ctx.tick_json_clone_allocation(&Value::Array(vec![Value::String("abc".into())]), 0),
        Err(ControlPageError::Value(ValueTreeError::Cancelled))
    ));
    assert_eq!(checks.get(), 8);
    assert!(ctx.is_poisoned());
    assert_eq!(memory.used(), before);
}

#[test]
fn nested_json_at_integer_maximum_depth_fails_without_panicking() {
    let memory = MemoryBudget::new(1024, 0).unwrap();
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, work(100, 100, usize::MAX), 0, || false).unwrap();
    assert!(matches!(
        ctx.tick_json_clone_allocation(&Value::Array(vec![Value::Null]), usize::MAX),
        Err(ControlPageError::Invalid("typed owned graph size"))
    ));
    assert!(ctx.is_poisoned());
}

#[test]
fn generated_action_funds_the_exact_copy_and_retains_it_after_context_drop() {
    use crate::events::Action;

    let mut id = String::with_capacity(128);
    id.push_str("funded-界");
    let bytes = size_of::<Action>() + id.len();
    let action = Action::QueryObservation { agent_id: id };
    for allowance in [0, bytes - 1, bytes] {
        let memory = MemoryBudget::new(1024 + allowance, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(2, 10, 1), 0, || false).unwrap();
        let result = ctx.clone_tick_action_graph(&action, bytes);
        if allowance < bytes {
            assert!(matches!(
                result,
                Err(ControlPageError::Value(ValueTreeError::Memory(_)))
            ));
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), 1024);
            continue;
        }
        let owned = result.unwrap();
        drop(ctx);
        assert_eq!(owned.value(), &action);
        assert_eq!(memory.used(), bytes);
        drop(owned);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn generated_action_short_work_and_clone_ceiling_fail_before_payment() {
    use crate::events::Action;

    let action = Action::QueryObservation {
        agent_id: "abcd".into(),
    };
    let bytes = size_of::<Action>() + 4;
    let memory = MemoryBudget::new(2048, 0).unwrap();
    let mut io = quota();

    for (limit, maximum, expected) in [
        (work(1, 4, 1), bytes, "control consumer visits"),
        (work(2, 3, 1), bytes, "control consumer bytes"),
        (work(2, 4, 1), bytes - 1, "typed owned graph allocation"),
    ] {
        let mut ctx = ControlPageContext::new(&memory, &mut io, limit, 0, || false).unwrap();
        assert!(matches!(
            ctx.clone_action_graph(&action, maximum),
            Err(ControlPageError::Value(ValueTreeError::ResourceLimited(reason))) if reason == expected
        ));
        assert!(matches!(
            ctx.clone_action_graph(&action, bytes),
            Err(ControlPageError::Poisoned)
        ));
        assert_eq!(memory.used(), 1024);
    }
}

#[test]
fn pricing_preserves_envelope_provenance_and_override_clears_it() {
    use crate::events::{Action, ActionEnvelope};

    let source: ActionEnvelope = serde_json::from_value(serde_json::json!({
        "id": 73,
        "action": Action::QueryObservation { agent_id: "original".into() },
        "governance_authorization": {
            "schema_version": 1, "world_id": "world-β", "chain_id": "chain",
            "genesis_digest": "a".repeat(64), "parent_position": 19,
            "parent_record_id": "parent", "parent_state_root": "b".repeat(64),
            "policy_digest": "c".repeat(64), "controller_account_id": "controller",
            "nonce": 23, "valid_from_position": 17, "valid_through_position": 29,
            "signatures": {"signer": "signed-界"}
        },
        "committed_recipe_origin": {
            "submission": {
                "verified_player_id": "player", "public_key": "d".repeat(64),
                "auth_nonce": 31, "hosted_registration_nonce": "registration",
                "requester_agent_id": "agent", "factory_id": "factory", "recipe_id": "recipe"
            },
            "consensus_action_id": 37, "consensus_submitter_player_id": "player",
            "action_payload_hash": "e".repeat(64), "committed_height": 41,
            "action_root": "f".repeat(64)
        }
    }))
    .unwrap();
    let action = Action::QueryObservation {
        agent_id: "pricing-界".into(),
    };
    let mut expected = source.clone();
    expected.action = action.clone();
    let memory = MemoryBudget::new(16 << 10, 0).unwrap();
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, work(500, 4096, 16), 0, || false).unwrap();
    let pricing = ctx
        .clone_pricing_action_envelope(&source, &action, usize::MAX)
        .unwrap();
    let override_clone = ctx
        .clone_override_action_envelope(&action, 91, usize::MAX)
        .unwrap();
    assert!(pricing.uses_budget(&memory));
    assert!(override_clone.uses_budget(&memory));
    drop(ctx);
    assert_eq!(pricing.envelope(), &expected);
    assert_eq!(
        override_clone.envelope(),
        &ActionEnvelope {
            id: 91,
            action,
            governance_authorization: None,
            committed_recipe_origin: None,
        }
    );
    assert!(memory.used() > 2 * size_of::<ActionEnvelope>());
    drop((pricing, override_clone));
    assert_eq!(memory.used(), 0);
}

#[test]
fn generated_domain_event_clone_keeps_nested_mailbox_notes_funded() {
    use crate::events::DomainEvent;

    let source = DomainEvent::ActionAccepted {
        action_id: 3,
        action_kind: "query".into(),
        actor_id: "agent".into(),
        eta_ticks: 0,
        notes: vec!["one".into(), "二".into()],
    };
    let bytes = size_of::<DomainEvent>() + 2 * size_of::<String>() + 10 + 3 + "二".len();
    let memory = MemoryBudget::new(1024 + bytes, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(50, 50, 8), 0, || false).unwrap();
    let owned = ctx.clone_tick_domain_event_graph(&source, bytes).unwrap();
    drop(ctx);
    assert_eq!(
        serde_json::to_value(owned.value()).unwrap(),
        serde_json::to_value(&source).unwrap()
    );
    assert_eq!(memory.used(), bytes);
    drop(owned);
    assert_eq!(memory.used(), 0);
}

#[test]
fn event_parts_pay_for_cause_and_notes_before_construction() {
    use crate::events::CausedBy;
    use crate::world_event::{WorldEvent, WorldEventBody};

    let cause = CausedBy::Effect {
        intent_id: "cause".into(),
    };
    let notes = ["one", "二"];
    let bytes = size_of::<WorldEvent>() + 2 * size_of::<String>() + 5 + 10 + 3 + "二".len();
    for allowance in [bytes - 1, bytes] {
        let memory = MemoryBudget::new(1024 + allowance, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(80, 80, 8), 0, || false).unwrap();
        let result = ctx.construct_tick_domain_event(
            TickEventMeta {
                id: 7,
                time: 9,
                caused_by: Some(&cause),
            },
            DomainEventParts::ActionAccepted {
                action_id: 3,
                action_kind: "query",
                actor_id: "agent",
                eta_ticks: 0,
                notes: TickTextList::Texts(&notes),
            },
            bytes,
        );
        if allowance < bytes {
            assert!(result.is_err());
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), 1024);
            continue;
        }
        let event = result.unwrap();
        drop(ctx);
        assert_eq!(memory.used(), bytes);
        assert_eq!(event.value().id, 7);
        assert_eq!(event.value().time, 9);
        assert_eq!(event.value().caused_by.as_ref(), Some(&cause));
        let WorldEventBody::Domain(crate::events::DomainEvent::ActionAccepted {
            notes: actual,
            ..
        }) = &event.value().body
        else {
            panic!("expected a domain event");
        };
        assert_eq!(actual, &notes);
        drop(event);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn event_transfer_preserves_funding_and_rejects_foreign_sources() {
    use crate::world_event::{WorldEvent, WorldEventBody};
    use oasis7_proto::memory_budget::MemoryClass;

    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(80, 80, 8), 0, || false).unwrap();
    let source = WorldEvent {
        id: 7,
        time: 9,
        caused_by: None,
        body: WorldEventBody::ModuleStateUpdated(oasis7_wasm_abi::ModuleStateUpdate {
            module_id: "module".into(),
            trace_id: "trace".into(),
            state: vec![0, 1, 255],
        }),
    };
    let maximum = ctx.tick_event_retained_allocation(&source).unwrap();
    let backing = memory
        .reserve(size_of::<WorldEvent>(), MemoryClass::Ordinary)
        .unwrap();
    let baseline = memory.used();
    let mut rows = Vec::with_capacity(1);
    let mut aggregate = foreign.reserve(0, MemoryClass::Ordinary).unwrap();
    let wrong_budget = ctx.clone_tick_event_graph(&source, maximum).unwrap();
    assert!(wrong_budget.append_into(&mut rows, &mut aggregate).is_err());
    assert!(rows.is_empty());
    assert_eq!(memory.used(), baseline);

    let event = ctx.clone_tick_event_graph(&source, maximum).unwrap();
    assert!(event.uses_budget(&memory));
    let mut aggregate = backing;
    event.append_into(&mut rows, &mut aggregate).unwrap();
    assert_eq!(rows.as_slice(), &[source]);
    drop(ctx);
    assert_eq!(memory.used(), aggregate.bytes());
    drop(rows);
    drop(aggregate);
    assert_eq!(memory.used(), 0);
}

#[test]
fn checked_work_shortfall_cannot_build_effect_intent() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(80, 2, 8), 0, || false).unwrap();
    let params = Value::String("nested JSON".into());
    let parts = EffectIntentParts {
        birth_era: &Some(7),
        intent_id: "i",
        kind: "k",
        params: &params,
        cap_ref: "c",
        origin: EffectOriginParts::Module {
            module_id: "module",
        },
    };
    let baseline = memory.used();
    assert!(ctx.construct_tick_effect_intent(parts, usize::MAX).is_err());
    assert!(ctx.is_poisoned());
    assert_eq!(memory.used(), baseline);
}

#[test]
fn effect_intent_parts_pay_for_all_origin_shapes() {
    let origins = [
        (EffectOriginParts::Reducer { name: "reducer" }, 7),
        (EffectOriginParts::Plan { name: "plan" }, 4),
        (
            EffectOriginParts::Module {
                module_id: "module",
            },
            6,
        ),
        (EffectOriginParts::System, 0),
    ];
    let params = Value::String("payload".into());
    for (origin, origin_bytes) in origins {
        let bytes = size_of::<crate::effect::EffectIntent>() + 3 + 7 + origin_bytes;
        let memory = MemoryBudget::new(1024 + bytes, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(80, 80, 8), 0, || false).unwrap();
        let owned = ctx
            .construct_tick_effect_intent(
                EffectIntentParts {
                    birth_era: &Some(7),
                    intent_id: "i",
                    kind: "k",
                    params: &params,
                    cap_ref: "c",
                    origin,
                },
                bytes,
            )
            .unwrap();
        drop(ctx);
        assert_eq!(owned.intent().params, params);
        assert_eq!(owned.intent().birth_era, Some(7));
        assert_eq!(memory.used(), bytes);
        drop(owned);
        assert_eq!(memory.used(), 0);
    }
}
