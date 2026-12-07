use super::*;
use crate::world_event::WorldEventBody;
use std::panic::{AssertUnwindSafe, catch_unwind};

fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 1 << 24,
        write_bytes_remaining: 1 << 24,
    }
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000,
        bytes_remaining: 1 << 24,
        max_depth: 64,
        max_map_keys: 1024,
        max_key_bytes: 1 << 16,
    }
}
fn source() -> Action {
    Action::QueryObservation {
        agent_id: "funded-source".into(),
    }
}
fn meta() -> TickEventMeta<'static> {
    TickEventMeta {
        id: 7,
        time: 9,
        caused_by: None,
    }
}
fn accepted() -> DomainEventParts<'static> {
    DomainEventParts::ActionAccepted {
        action_id: 3,
        action_kind: "query_observation",
        actor_id: "funded-source",
        eta_ticks: 0,
        notes: TickTextList::Texts(&["accepted_for_gameplay_processing"]),
    }
}

#[test]
fn clone_and_retained_follow_storage_capacity_including_empty_tree_backing() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let mut text = String::with_capacity(1024);
    text.push_str("abc");
    let mut list = Vec::with_capacity(16);
    list.push(text);
    let mut w = Work {
        ctx: &mut ctx,
        fresh_empty_trees: false,
    };
    let cloned = children::<false, _, _>(&list, &mut w, 0).unwrap();
    let retained = children::<true, _, _>(&list, &mut w, 0).unwrap();
    assert_eq!(cloned, size_of::<String>() + 3);
    assert_eq!(
        retained,
        list.capacity() * size_of::<String>() + list[0].capacity()
    );
    let mut tree = BTreeMap::<String, String>::new();
    tree.insert("key".into(), "value".into());
    tree.clear();
    assert_eq!(children::<false, _, _>(&tree, &mut w, 0).unwrap(), 0);
    assert_eq!(
        children::<true, _, _>(&tree, &mut w, 0).unwrap(),
        oasis7_proto::memory_budget::requested_btree_bytes::<String, String>(1).unwrap()
    );
}

#[test]
fn action_clone_zero_n_minus_one_and_exact_n_admission_hold_until_drop() {
    let action = source();
    let n = size_of::<Action>() + "funded-source".len();
    for allowance in [0, n - 1, n] {
        let memory = MemoryBudget::new(1024 + allowance, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let result = ctx.clone_tick_action_graph(&action, n);
        if allowance < n {
            assert!(result.is_err());
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), 1024);
        } else {
            let owned = result.unwrap();
            assert_eq!(owned.value(), &action);
            assert_eq!(memory.used(), 1024 + n);
            drop(owned);
            assert_eq!(memory.used(), 1024);
        }
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn literal_parts_and_optional_override_construct_without_prefabricated_notes() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let baseline = memory.used();
    let event = ctx
        .construct_tick_domain_event(meta(), accepted(), 1 << 19)
        .unwrap();
    let WorldEventBody::Domain(crate::events::DomainEvent::ActionAccepted { notes, .. }) =
        &event.value().body
    else {
        panic!("accepted");
    };
    assert_eq!(notes, &["accepted_for_gameplay_processing"]);
    assert!(memory.used() > baseline);
    drop(event);
    assert_eq!(memory.used(), baseline);
    let action = source();
    let cost = crate::rules::ResourceDelta::default();
    let record = ctx
        .construct_tick_rule_record(
            meta(),
            RuleDecisionRecordParts {
                action_id: 3,
                module_id: "rule",
                stage: &oasis7_wasm_abi::ModuleSubscriptionStage::PreAction,
                verdict: &crate::rules::RuleVerdict::Modify,
                override_action: Some(&action),
                cost: &cost,
                notes: TickTextList::Texts(&["modify"]),
            },
            1 << 19,
        )
        .unwrap();
    let WorldEventBody::RuleDecisionRecorded(value) = &record.value().body else {
        panic!("rule");
    };
    assert_eq!(value.override_action.as_ref(), Some(&action));
    drop(record);
    assert_eq!(memory.used(), baseline);
    let envelope = ctx
        .clone_override_action_envelope(&action, 3, 1 << 19)
        .unwrap();
    assert_eq!(envelope.envelope().id, 3);
    assert_eq!(envelope.envelope().action, action);
    assert!(envelope.envelope().governance_authorization.is_none());
    assert!(envelope.envelope().committed_recipe_origin.is_none());
    drop(envelope);
    assert_eq!(memory.used(), baseline);
}

#[test]
fn event_transfer_rejects_other_pool_and_capacity_without_leaking_reservations() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let other = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let baseline = memory.used();
    let mut rows = Vec::with_capacity(1);
    let mut foreign = other
        .reserve(size_of::<WorldEvent>(), MemoryClass::Ordinary)
        .unwrap();
    let event = ctx
        .construct_tick_domain_event(meta(), accepted(), 1 << 19)
        .unwrap();
    assert!(event.append_into(&mut rows, &mut foreign).is_err());
    assert!(rows.is_empty());
    assert_eq!(memory.used(), baseline);
    let mut aggregate = memory
        .reserve(size_of::<WorldEvent>(), MemoryClass::Ordinary)
        .unwrap();
    let row_fee = memory.used();
    let event = ctx
        .construct_tick_domain_event(meta(), accepted(), 1 << 19)
        .unwrap();
    event.append_into(&mut rows, &mut aggregate).unwrap();
    assert_eq!(rows.len(), 1);
    let charged = memory.used();
    assert!(charged > row_fee);
    let event = ctx
        .construct_tick_domain_event(meta(), accepted(), 1 << 19)
        .unwrap();
    assert!(event.append_into(&mut rows, &mut aggregate).is_err());
    assert_eq!(memory.used(), charged);
    drop(rows);
    drop(aggregate);
    assert_eq!(memory.used(), baseline);
}

#[test]
fn panic_drops_owned_values_before_returning_their_fees() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let baseline = memory.used();
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            let _owned = ctx
                .construct_tick_domain_event(meta(), accepted(), 1 << 19)
                .unwrap();
            let _execution = ctx
                .clone_override_action_envelope(&source(), 3, 1 << 19)
                .unwrap();
            assert!(memory.used() > baseline);
            panic!("unwind funded graphs");
        }))
        .is_err()
    );
    assert_eq!(memory.used(), baseline);
}

#[test]
fn work_and_cancel_reject_before_destination_reservation_and_remain_sticky() {
    for cancelled in [false, true] {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut budget = work();
        if !cancelled {
            budget.visits_remaining = 0;
        }
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, budget, 100_000, move || cancelled).unwrap();
        let baseline = memory.used();
        assert!(ctx.clone_tick_action_graph(&source(), 1 << 19).is_err());
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
        assert!(
            ctx.construct_tick_domain_event(meta(), accepted(), 1 << 19)
                .is_err()
        );
        assert_eq!(memory.used(), baseline);
    }
}

#[test]
fn first_event_parts_require_the_complete_destination_before_construction() {
    let n = size_of::<WorldEvent>()
        + "query_observation".len()
        + "funded-source".len()
        + size_of::<String>()
        + "accepted_for_gameplay_processing".len();
    for allowance in [0, n - 1, n] {
        let memory = MemoryBudget::new(1024 + allowance, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let result = ctx.construct_tick_domain_event(meta(), accepted(), n);
        if allowance < n {
            assert!(result.is_err());
            assert_eq!(memory.used(), 1024);
            assert!(ctx.is_poisoned());
        } else {
            let event = result.unwrap();
            assert_eq!(memory.used(), 1024 + n);
            drop(event);
            assert_eq!(memory.used(), 1024);
        }
    }
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let before = memory.used();
    assert!(
        ctx.construct_tick_domain_event(meta(), accepted(), n - 1)
            .is_err()
    );
    assert_eq!(memory.used(), before);
}

#[test]
fn fresh_rule_empty_trees_have_no_backing_but_vectors_keep_actual_capacity() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let mut decision = crate::rules::RuleDecision {
        action_id: 1,
        verdict: crate::rules::RuleVerdict::Allow,
        override_action: None,
        cost: crate::rules::ResourceDelta::default(),
        notes: Vec::new(),
    };
    assert_eq!(
        ctx.tick_rule_decision_fresh_allocation(&decision, 0)
            .unwrap(),
        size_of::<crate::rules::RuleDecision>()
    );
    assert!(
        ctx.tick_rule_decision_retained_allocation(&decision)
            .unwrap()
            > size_of::<crate::rules::RuleDecision>()
    );
    decision.override_action = Some(Action::WorldServiceIntent {
        request: serde_json::Value::Object(serde_json::Map::new()),
    });
    decision.notes = Vec::with_capacity(13);
    let fresh = ctx
        .tick_rule_decision_fresh_allocation(&decision, 0)
        .unwrap();
    assert_eq!(
        fresh,
        size_of::<crate::rules::RuleDecision>() + decision.notes.capacity() * size_of::<String>()
    );
    assert!(
        ctx.tick_rule_decision_retained_allocation(&decision)
            .unwrap()
            > fresh
    );
    // The public conservative path must retain possible backing after clear.
    decision
        .cost
        .entries
        .insert(oasis7_agent_api::world_action::ResourceKind::Data, 1);
    decision.cost.entries.clear();
    assert!(
        ctx.tick_rule_decision_retained_allocation(&decision)
            .unwrap()
            > fresh
    );
}

#[test]
fn all_seventeen_body_parts_clone_from_paid_originals_and_outlive_the_source_context() {
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut count = 0;
    super::super::action_reader::each_world_event_body_fixture(|body| {
        let expected = WorldEvent {
            id: 77,
            time: 91,
            caused_by: None,
            body,
        };
        let destination = {
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
            let bytes = ctx.canonical_bytes(&expected, 1 << 20).unwrap();
            let source = ctx
                .decode_world_event_original(bytes.as_slice(), 1 << 20)
                .unwrap();
            let value = source.value();
            let destination = ctx
                .construct_tick_event_parts(
                    TickEventMeta {
                        id: value.id,
                        time: value.time,
                        caused_by: value.caused_by.as_ref(),
                    },
                    WorldEventBodyParts::borrow_fields(&value.body),
                    1 << 20,
                )
                .unwrap();
            assert_eq!(destination.value(), &expected);
            drop(source);
            drop(bytes);
            destination
        };
        assert_eq!(destination.value(), &expected);
        assert!(memory.used() >= size_of::<WorldEvent>());
        drop(destination);
        assert_eq!(memory.used(), 0);
        count += 1;
    });
    assert_eq!(count, 17);
}

#[test]
fn module_suffix_literal_parts_match_the_original_fields_and_pre_admit_bytes() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let state = [0, 1, 255];
    let event = ctx
        .construct_tick_event_parts(
            meta(),
            WorldEventBodyParts::ModuleStateUpdated(ModuleStateUpdateParts {
                module_id: "instance",
                trace_id: "trace",
                state: &state,
            }),
            1 << 19,
        )
        .unwrap();
    assert_eq!(
        event.value(),
        &WorldEvent {
            id: 7,
            time: 9,
            caused_by: None,
            body: WorldEventBody::ModuleStateUpdated(oasis7_wasm_abi::ModuleStateUpdate {
                module_id: "instance".into(),
                trace_id: "trace".into(),
                state: vec![0, 1, 255]
            })
        }
    );
    drop(event);
    let source_fee = memory
        .reserve(
            size_of::<serde_json::Value>()
                + oasis7_proto::memory_budget::requested_btree_bytes::<String, serde_json::Value>(
                    1,
                )
                .unwrap()
                + "answer".len(),
            MemoryClass::Ordinary,
        )
        .unwrap();
    let payload = serde_json::json!({"answer":42});
    let source = source_fee.retain(payload);
    let event = ctx
        .construct_tick_event_parts(
            meta(),
            WorldEventBodyParts::ModuleEmitted(ModuleEmitEventParts {
                module_id: "module",
                trace_id: "trace",
                kind: "kind",
                payload: &source,
            }),
            1 << 19,
        )
        .unwrap();
    let WorldEventBody::ModuleEmitted(actual) = &event.value().body else {
        panic!("emit");
    };
    assert_eq!(
        (&*actual.module_id, &*actual.trace_id, &*actual.kind),
        ("module", "trace", "kind")
    );
    assert_eq!(&actual.payload, &*source);
    drop(event);
    drop(source);
    let code = oasis7_wasm_abi::ModuleCallErrorCode::InvalidOutput;
    let event = ctx
        .construct_tick_event_parts(
            meta(),
            WorldEventBodyParts::ModuleCallFailed(ModuleCallFailureParts {
                module_id: "module",
                trace_id: "trace",
                code: &code,
                detail: "bad output",
            }),
            1 << 19,
        )
        .unwrap();
    let WorldEventBody::ModuleCallFailed(actual) = &event.value().body else {
        panic!("failure");
    };
    assert_eq!(actual.code, code);
    assert_eq!(actual.detail, "bad output");
    drop(event);
    let next = Some(123);
    let event = ctx
        .construct_tick_event_parts(
            meta(),
            WorldEventBodyParts::Domain(DomainEventParts::ModuleTickScheduleUpdated {
                instance_id: "instance",
                next_tick: &next,
            }),
            1 << 19,
        )
        .unwrap();
    assert!(
        matches!(&event.value().body,WorldEventBody::Domain(crate::events::DomainEvent::ModuleTickScheduleUpdated{instance_id,next_tick:Some(123)}) if instance_id=="instance")
    );
    drop(event);
    let origin_fee = memory
        .reserve(
            size_of::<crate::effect::EffectOrigin>() + "producer".len(),
            MemoryClass::Ordinary,
        )
        .unwrap();
    let origin = origin_fee.retain(crate::effect::EffectOrigin::Module {
        module_id: "producer".into(),
    });
    let event = ctx
        .construct_tick_event_parts(
            meta(),
            WorldEventBodyParts::EffectQueued(EffectIntentParts {
                birth_era: &None,
                intent_id: "intent",
                kind: "effect",
                params: &serde_json::Value::Null,
                cap_ref: "cap",
                origin: EffectOriginParts::borrow_fields(&origin),
            }),
            1 << 19,
        )
        .unwrap();
    let WorldEventBody::EffectQueued(actual) = &event.value().body else {
        panic!("effect");
    };
    assert_eq!(
        (&*actual.intent_id, &*actual.kind, &*actual.cap_ref),
        ("intent", "effect", "cap")
    );
    assert_eq!(&actual.origin, &*origin);
    assert_eq!(actual.params, serde_json::Value::Null);
    drop(event);
    drop(origin);
    let n = size_of::<WorldEvent>() + "instance".len() + "trace".len() + state.len();
    assert!(
        ctx.construct_tick_event_parts(
            meta(),
            WorldEventBodyParts::ModuleStateUpdated(ModuleStateUpdateParts {
                module_id: "instance",
                trace_id: "trace",
                state: &state
            }),
            n - 1
        )
        .is_err()
    );
}

#[test]
fn pricing_envelope_keeps_metadata_before_final_override_and_admits_before_clone() {
    let source: crate::events::ActionEnvelope = serde_json::from_value(serde_json::json!({
        "id": 73,
        "action": serde_json::to_value(source()).unwrap(),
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
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let pricing = ctx
        .clone_pricing_action_envelope(&source, &action, 1 << 19)
        .unwrap();
    let n = pricing._fee.bytes();
    assert!(n > size_of::<crate::events::ActionEnvelope>());
    assert_eq!(pricing.envelope(), &expected);
    let final_override = ctx
        .clone_override_action_envelope(&action, source.id, 1 << 19)
        .unwrap();
    assert!(final_override.envelope().governance_authorization.is_none());
    assert!(final_override.envelope().committed_recipe_origin.is_none());
    assert_eq!(final_override.envelope().id, source.id);
    drop(final_override);
    drop(pricing);
    drop(ctx);
    assert_eq!(memory.used(), 0);
    for available in [0, n - 1, n] {
        let memory = MemoryBudget::new(1024 + available, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let result = ctx.clone_pricing_action_envelope(&source, &action, 1 << 19);
        if available < n {
            assert!(result.is_err());
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), 1024);
        } else {
            let pricing = result.unwrap();
            drop(ctx);
            assert_eq!(pricing.envelope(), &expected);
            assert_eq!(memory.used(), n);
            drop(pricing);
            assert_eq!(memory.used(), 0);
        }
    }
}

#[test]
fn domain_mailbox_transfer_keeps_graph_and_backing_charges_until_values_drop() {
    use std::collections::VecDeque;
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let source = crate::events::DomainEvent::AgentMoved {
        agent_id: "mailbox-界".into(),
        from: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
        to: oasis7_agent_api::world_action::GeoPos::new(1, 2, 3),
    };
    let owned = ctx.clone_tick_domain_event_graph(&source, 1 << 19).unwrap();
    let graph_bytes = owned.fee.bytes();
    let event_backing = memory
        .reserve(
            size_of::<crate::events::DomainEvent>(),
            MemoryClass::Ordinary,
        )
        .unwrap();
    let ledger_backing = memory
        .reserve(size_of::<MemoryReservation>(), MemoryClass::Ordinary)
        .unwrap();
    let mut events = VecDeque::with_capacity(1);
    let mut fees = Vec::with_capacity(1);
    assert_eq!(events.capacity(), 1);
    assert_eq!(fees.capacity(), 1);
    owned
        .append_into_preallocated(
            &mut events,
            &mut fees,
            &event_backing,
            &ledger_backing,
            &mut ctx,
        )
        .unwrap();
    assert_eq!(events.front(), Some(&source));
    assert_eq!(fees.len(), 1);
    drop(source);
    drop(ctx);
    assert_eq!(
        memory.used(),
        graph_bytes + event_backing.bytes() + ledger_backing.bytes()
    );
    drop(events);
    drop(event_backing);
    assert_eq!(memory.used(), graph_bytes + ledger_backing.bytes());
    drop(fees);
    drop(ledger_backing);
    assert_eq!(memory.used(), 0);
}

#[test]
fn domain_mailbox_transfer_rejects_unfunded_or_aliased_backing_before_mutation() {
    use std::collections::VecDeque;
    for case in 0..7 {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let source = crate::events::DomainEvent::AgentRegistered {
            registration_contract_version: 1,
            agent_id: "mailbox".into(),
            pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
        };
        let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
        let owned = if case == 6 {
            let mut foreign_io = quota();
            let mut foreign_ctx =
                ControlPageContext::new(&foreign, &mut foreign_io, work(), 100_000, || false)
                    .unwrap();
            foreign_ctx
                .clone_tick_domain_event_graph(&source, 1 << 19)
                .unwrap()
        } else {
            ctx.clone_tick_domain_event_graph(&source, 1 << 19).unwrap()
        };
        let graph_bytes = if case == 6 { 0 } else { owned.fee.bytes() };
        let event_size = size_of::<crate::events::DomainEvent>();
        let ledger_size = size_of::<MemoryReservation>();
        let event_backing = (if case == 5 { &foreign } else { &memory })
            .reserve(
                if case == 2 {
                    0
                } else {
                    event_size.max(ledger_size)
                },
                MemoryClass::Ordinary,
            )
            .unwrap();
        let ledger_backing = memory
            .reserve(
                if case == 3 { 0 } else { ledger_size },
                MemoryClass::Ordinary,
            )
            .unwrap();
        let mut events = VecDeque::with_capacity(if case == 0 { 0 } else { 1 });
        let mut fees = Vec::with_capacity(if case == 1 { 0 } else { 1 });
        let before = memory.used();
        let result = owned.append_into_preallocated(
            &mut events,
            &mut fees,
            &event_backing,
            if case == 4 {
                &event_backing
            } else {
                &ledger_backing
            },
            &mut ctx,
        );
        assert!(result.is_err(), "case {case}");
        assert!(ctx.is_poisoned());
        assert!(events.is_empty());
        assert!(fees.is_empty());
        assert_eq!(memory.used(), before - graph_bytes);
        drop(events);
        drop(fees);
        drop(ctx);
        drop(event_backing);
        drop(ledger_backing);
        assert_eq!(memory.used(), 0);
        assert_eq!(foreign.used(), 0);
    }
}
