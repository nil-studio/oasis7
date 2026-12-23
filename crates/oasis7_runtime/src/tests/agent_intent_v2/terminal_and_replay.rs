use super::*;

#[test]
fn live_completion_api_requires_matching_committed_receipt_and_replays() {
    let authority = AgentIntentAuthorityContext {
        intent_tick: Some(7),
        world_id: Some("runtime-world".to_string()),
        reorg_epoch: Some(2),
        authority_scope: Some("player_agent_chat".to_string()),
        replaces_intent_id: None,
    };
    let mut state = WorldState::default();
    state
        .agents
        .insert(AGENT_ID.to_string(), legacy_agent_cell());
    let mut world = World::new_with_state(state);
    let snapshot = world.snapshot();
    world
        .record_agent_chat_intent_with_authority(
            "player-complete",
            AGENT_ID,
            1,
            "Complete this instruction",
            authority,
        )
        .expect("persist accepted intent");
    let mut journal = world.journal().clone();
    let mut accepted_found = false;
    for event in &mut journal.events {
        match &mut event.body {
            WorldEventBody::Domain(DomainEvent::AgentIntentProposed { intent })
            | WorldEventBody::Domain(DomainEvent::AgentIntentSubmitted { intent })
            | WorldEventBody::Domain(DomainEvent::AgentIntentAccepted { intent }) => {
                intent.effect_intent_id = Some("effect-live-complete".to_string());
                accepted_found |= intent.status == "accepted";
            }
            _ => {}
        }
    }
    assert!(accepted_found, "find accepted lifecycle event");
    journal.events.push(WorldEvent {
        id: 4,
        time: 7,
        caused_by: None,
        body: WorldEventBody::EffectQueued(EffectIntent {
            birth_era: None,
            intent_id: "effect-live-complete".to_string(),
            kind: "test_effect".to_string(),
            params: serde_json::json!({}),
            cap_ref: "test".to_string(),
            origin: EffectOrigin::System,
        }),
    });
    journal.events.push(WorldEvent {
        id: 5,
        time: 7,
        caused_by: Some(CausedBy::Effect {
            intent_id: "effect-live-complete".to_string(),
        }),
        body: WorldEventBody::ReceiptAppended(EffectReceipt {
            birth_era: None,
            world: None,
            intent_payload_digest: None,
            intent_id: "effect-live-complete".to_string(),
            status: "ok".to_string(),
            payload: serde_json::json!({"ok": true}),
            cost_cents: None,
            signature: None,
        }),
    });
    let mut restored = World::from_snapshot(snapshot, journal).expect("replay live receipt");
    let accepted = restored.state().agents[AGENT_ID]
        .intent
        .as_ref()
        .expect("accepted intent after replay")
        .clone();
    let completed = restored
        .complete_agent_intent_with_receipt_exact(
            AGENT_ID,
            accepted.intent_id.as_str(),
            accepted.request_digest.as_str(),
            5,
        )
        .expect("persist receipt-bound completion");
    assert_eq!(completed.status, "completed");
    assert_eq!(completed.receipt_ref.as_deref(), Some("world-event:5"));
    assert_eq!(
        restored.state().agents[AGENT_ID]
            .intent
            .as_ref()
            .unwrap()
            .summary,
        lifecycle_summary("completed")
    );
    let replay = restored
        .complete_agent_intent_with_receipt_exact(
            AGENT_ID,
            accepted.intent_id.as_str(),
            accepted.request_digest.as_str(),
            5,
        )
        .expect("repeated completion is idempotent");
    assert_eq!(replay.event_seq, completed.event_seq);
}

#[test]
fn terminal_intent_is_immutable_and_transition_replay_is_idempotent() {
    let accepted = canonical_intent("intent-terminal-1", "accepted", "Start recipe", None);
    let mut rejected = accepted.clone();
    rejected["status"] = serde_json::json!("rejected");
    rejected["summary"] = serde_json::json!(lifecycle_summary("rejected"));
    rejected["reason_code"] = serde_json::json!("policy_denied");
    rejected["reason_summary"] = serde_json::json!("This instruction is not permitted");
    rejected["event_seq"] = serde_json::json!(12);
    rejected["updated_at"] = serde_json::json!(8);
    let mut cancelled = rejected.clone();
    cancelled["status"] = serde_json::json!("cancelled");
    cancelled["summary"] = serde_json::json!(lifecycle_summary("cancelled"));
    cancelled["event_seq"] = serde_json::json!(13);

    let mut state = WorldState::default();
    state
        .agents
        .insert(AGENT_ID.to_string(), legacy_agent_cell());
    apply_accepted_lifecycle(&mut state, accepted);
    let event = intent_event("AgentIntentTransitioned", rejected);
    state.apply_domain_event(&event, 8).unwrap();
    let terminal = serde_json::to_vec(&state).unwrap();
    state.apply_domain_event(&event, 9).unwrap();
    assert_eq!(serde_json::to_vec(&state).unwrap(), terminal);
    assert_terminal_replay_err(
        &state.apply_domain_event(&intent_event("AgentIntentTransitioned", cancelled), 10),
        "state .apply_domain_event(&intent_event(\"AgentIntentTransitioned\", ...",
    );
    assert_eq!(serde_json::to_vec(&state).unwrap(), terminal);
}

#[test]
fn transition_rejects_mutating_immutable_payload_or_rewinding_event_sequence() {
    let accepted = canonical_intent("intent-immutable-1", "accepted", "Start recipe", None);
    let mut mutated = accepted.clone();
    mutated["status"] = serde_json::json!("blocked");
    mutated["summary"] = serde_json::json!("Rewrite the original instruction");
    mutated["reason_code"] = serde_json::json!("insufficient_power");
    mutated["event_seq"] = serde_json::json!(10);

    let mut state = WorldState::default();
    state
        .agents
        .insert(AGENT_ID.to_string(), legacy_agent_cell());
    apply_accepted_lifecycle(&mut state, accepted);
    let before = serde_json::to_vec(&state).unwrap();

    assert_terminal_replay_err(
        &state.apply_domain_event(&intent_event("AgentIntentTransitioned", mutated), 8),
        "state .apply_domain_event(&intent_event(\"AgentIntentTransitioned\", ...",
    );
    assert_eq!(serde_json::to_vec(&state).unwrap(), before);
}

#[test]
fn historical_duplicate_after_terminal_replacement_is_an_idempotent_noop() {
    let old = canonical_intent("intent-history-old", "accepted", "Start recipe", None);
    let mut superseded = old.clone();
    superseded["status"] = serde_json::json!("superseded");
    superseded["summary"] = serde_json::json!(lifecycle_summary("superseded"));
    superseded["replaced_by"] = serde_json::json!("intent-history-new");
    superseded["event_seq"] = serde_json::json!(12);
    superseded["updated_at"] = serde_json::json!(8);
    let mut new = canonical_intent("intent-history-new", "accepted", "Stop recipe", None);
    new["logical_time"] = serde_json::json!(9);
    new["updated_at"] = serde_json::json!(9);
    let mut terminal = new.clone();
    terminal["status"] = serde_json::json!("rejected");
    terminal["summary"] = serde_json::json!(lifecycle_summary("rejected"));
    terminal["reason_code"] = serde_json::json!("policy_denied");
    terminal["reason_summary"] = serde_json::json!("This instruction is not permitted");
    terminal["event_seq"] = serde_json::json!(13);
    terminal["updated_at"] = serde_json::json!(10);

    let mut state = WorldState::default();
    state
        .agents
        .insert(AGENT_ID.to_string(), legacy_agent_cell());
    apply_accepted_lifecycle(&mut state, old.clone());
    state
        .apply_domain_event(&intent_event("AgentIntentReplaced", superseded), 8)
        .unwrap();
    apply_accepted_lifecycle(&mut state, new);
    state
        .apply_domain_event(&intent_event("AgentIntentTransitioned", terminal), 10)
        .unwrap();

    let before_retry = serde_json::to_vec(&state).unwrap();
    state
        .apply_domain_event(&intent_event("AgentIntentAccepted", old), 11)
        .unwrap();
    assert_eq!(serde_json::to_vec(&state).unwrap(), before_retry);
}

#[test]
fn completion_requires_a_nonzero_committed_world_event_reference() {
    let mut accepted = canonical_intent("intent-receipt-1", "accepted", "Start recipe", None);
    accepted["effect_intent_id"] = serde_json::json!("effect-intent-receipt-1");
    let mut completed = accepted.clone();
    completed["status"] = serde_json::json!("completed");
    completed["summary"] = serde_json::json!(lifecycle_summary("completed"));
    completed["event_seq"] = serde_json::json!(12);
    completed["receipt_ref"] = serde_json::json!("world-event:0");

    let mut state = WorldState::default();
    state
        .agents
        .insert(AGENT_ID.to_string(), legacy_agent_cell());
    apply_accepted_lifecycle(&mut state, accepted);
    assert_terminal_replay_err(
        &state.apply_domain_event(&intent_event("AgentIntentTransitioned", completed), 8),
        "state .apply_domain_event(&intent_event(\"AgentIntentTransitioned\", ...",
    );
}

#[test]
fn accepted_intent_rejects_oversized_or_noncanonical_player_visible_summary() {
    let oversized = canonical_intent(
        "intent-summary-bound-1",
        "accepted",
        &"x".repeat(1024),
        None,
    );
    let mut noncanonical = canonical_intent(
        "intent-summary-canonical-1",
        "accepted",
        "Start recipe",
        None,
    );
    noncanonical["summary"] = serde_json::json!("raw prompt or provider rationale");

    let mut base_state = WorldState::default();
    base_state
        .agents
        .insert(AGENT_ID.to_string(), legacy_agent_cell());
    for accepted in [oversized, noncanonical] {
        let mut state = base_state.clone();
        assert_terminal_replay_err(
            &state.apply_domain_event(&intent_event("AgentIntentAccepted", accepted), 7),
            "state .apply_domain_event(&intent_event(\"AgentIntentAccepted\", acce...",
        );
    }
}

#[test]
fn replay_rejects_an_intent_payload_that_does_not_match_its_world_event_envelope() {
    let mut state = WorldState::default();
    state
        .agents
        .insert(AGENT_ID.to_string(), legacy_agent_cell());
    let mut world = World::new_with_state(state);
    let snapshot = world.snapshot();
    let event_id = world
        .record_agent_chat_intent("player-envelope", AGENT_ID, 1, "Start recipe")
        .expect("record canonical intent");
    let mut tampered_journal = world.journal().clone();
    let accepted_event = tampered_journal
        .events
        .iter_mut()
        .find(|event| {
            matches!(
                &event.body,
                WorldEventBody::Domain(DomainEvent::AgentIntentAccepted { .. })
            )
        })
        .expect("find accepted intent event");
    let WorldEventBody::Domain(DomainEvent::AgentIntentAccepted { intent }) =
        &mut accepted_event.body
    else {
        panic!("expected canonical intent event");
    };
    intent.event_seq = event_id.saturating_add(1);

    let result = World::from_snapshot(snapshot, tampered_journal);
    assert_terminal_replay_err(&result, "tampered payload must fail replay");
}

#[test]
fn world_api_exact_historical_retry_returns_latest_terminal_without_reactivating_it() {
    let mut state = WorldState::default();
    state
        .agents
        .insert(AGENT_ID.to_string(), legacy_agent_cell());
    let mut world = World::new_with_state(state);
    let original = world
        .record_agent_chat_intent("player-history", AGENT_ID, 1, "Start recipe")
        .unwrap();
    let replaces_intent_id = world.state().agents[AGENT_ID]
        .intent
        .as_ref()
        .map(|intent| intent.intent_id.clone());
    world
        .record_agent_chat_intent_with_authority(
            "player-history",
            AGENT_ID,
            2,
            "Stop recipe",
            AgentIntentAuthorityContext {
                replaces_intent_id,
                ..AgentIntentAuthorityContext::default()
            },
        )
        .unwrap();
    let before_retry = world.state().agents[AGENT_ID].intent.clone().unwrap();

    let replay = world
        .record_agent_chat_intent("player-history", AGENT_ID, 1, "Start recipe")
        .unwrap();

    let latest_terminal = world
        .state()
        .agent_intent_ledger
        .values()
        .find(|intent| {
            intent.actor_id == "player-history" && intent.intent_id != before_retry.intent_id
        })
        .expect("superseded intent disposition");
    assert_eq!(latest_terminal.status, "superseded");
    assert!(latest_terminal.event_seq > original);
    assert_eq!(replay, latest_terminal.event_seq);
    assert_eq!(
        world.state().agents[AGENT_ID].intent.as_ref(),
        Some(&before_retry)
    );
}

#[test]
fn canonical_identity_and_request_digest_do_not_collide_on_embedded_nul() {
    let mut first_state = WorldState::default();
    first_state.agents.insert(
        "c".to_string(),
        AgentCell::new(AgentState::new("c", pos(0, 0)), 7),
    );
    let mut first = World::new_with_state(first_state);
    first
        .record_agent_chat_intent("a\0agent=b", "c", 1, "hello")
        .expect("record first NUL-shaped identity");
    let first_intent = first.state().agents["c"]
        .intent
        .as_ref()
        .expect("first accepted intent");

    let mut second_state = WorldState::default();
    second_state.agents.insert(
        "b\0agent=c".to_string(),
        AgentCell::new(AgentState::new("b\0agent=c", pos(0, 0)), 7),
    );
    let mut second = World::new_with_state(second_state);
    second
        .record_agent_chat_intent("a", "b\0agent=c", 1, "hello")
        .expect("record second NUL-shaped identity");
    let second_intent = second.state().agents["b\0agent=c"]
        .intent
        .as_ref()
        .expect("second accepted intent");

    assert_ne!(first_intent.intent_id, second_intent.intent_id);
    assert_ne!(first_intent.request_digest, second_intent.request_digest);
}

#[test]
fn authority_context_rejects_partial_world_reorg_scope_tuple() {
    let partial_contexts = [
        AgentIntentAuthorityContext {
            intent_tick: Some(7),
            world_id: Some("runtime-world".to_string()),
            reorg_epoch: None,
            authority_scope: Some("player_agent_chat".to_string()),
            replaces_intent_id: None,
        },
        AgentIntentAuthorityContext {
            intent_tick: Some(7),
            world_id: Some("runtime-world".to_string()),
            reorg_epoch: Some(2),
            authority_scope: None,
            replaces_intent_id: None,
        },
        AgentIntentAuthorityContext {
            intent_tick: Some(7),
            world_id: None,
            reorg_epoch: Some(2),
            authority_scope: Some("player_agent_chat".to_string()),
            replaces_intent_id: None,
        },
        AgentIntentAuthorityContext {
            intent_tick: Some(7),
            world_id: Some(" ".to_string()),
            reorg_epoch: Some(2),
            authority_scope: Some("player_agent_chat".to_string()),
            replaces_intent_id: None,
        },
    ];

    let mut base_state = WorldState::default();
    base_state
        .agents
        .insert(AGENT_ID.to_string(), legacy_agent_cell());
    let base_world = World::new_with_state(base_state);
    for authority in partial_contexts {
        let mut world = base_world.clone();
        assert_terminal_replay_err(
            &world.record_agent_chat_intent_with_authority(
                "player-partial-authority",
                AGENT_ID,
                1,
                "Start recipe",
                authority,
            ),
            "partial authority tuple must be rejected",
        );
        assert!(world.journal().events.is_empty());
    }
}

#[test]
fn proposed_or_submitted_intent_cannot_be_superseded() {
    let base_state = WorldState::default();
    for status in ["proposed", "submitted"] {
        let mut state = base_state.clone();
        state.agents.insert(
            AGENT_ID.to_string(),
            cell_with_intent(canonical_intent(
                "pending-intent",
                status,
                "Start recipe",
                None,
            )),
        );
        let mut world = World::new_with_state(state);
        let result = world.record_agent_chat_intent_with_authority(
            "player-replacement",
            AGENT_ID,
            2,
            "Stop recipe",
            AgentIntentAuthorityContext {
                replaces_intent_id: Some("pending-intent".to_string()),
                ..AgentIntentAuthorityContext::default()
            },
        );

        assert!(
            format!(
                "{:?}",
                result.expect_err("pre-acceptance replacement must be rejected")
            )
            .contains("cannot be superseded before acceptance")
        );
        assert!(world.journal().events.is_empty());
        assert_eq!(
            world.state().agents[AGENT_ID]
                .intent
                .as_ref()
                .unwrap()
                .status,
            status
        );
    }
}

#[test]
fn canonical_world_replay_accepts_completion_only_after_matching_receipt_commit() {
    let mut state = WorldState::default();
    state
        .agents
        .insert(AGENT_ID.to_string(), legacy_agent_cell());
    let world = World::new_with_state(state);
    let snapshot = world.snapshot();
    let mut accepted =
        canonical_intent("intent-receipt-committed", "accepted", "Start recipe", None);
    accepted["effect_intent_id"] = serde_json::json!("effect-receipt-committed");
    accepted["world_id"] = serde_json::json!("runtime-world");
    accepted["reorg_epoch"] = serde_json::json!(2);
    accepted["authority_scope"] = serde_json::json!("player_agent_chat");
    accepted["event_seq"] = serde_json::json!(3);
    let mut proposed = accepted.clone();
    proposed["status"] = serde_json::json!("proposed");
    proposed["summary"] = serde_json::json!(lifecycle_summary("proposed"));
    proposed["event_seq"] = serde_json::json!(1);
    let mut submitted = accepted.clone();
    submitted["status"] = serde_json::json!("submitted");
    submitted["summary"] = serde_json::json!(lifecycle_summary("submitted"));
    submitted["event_seq"] = serde_json::json!(2);
    let mut completed = accepted.clone();
    completed["status"] = serde_json::json!("completed");
    completed["summary"] = serde_json::json!(lifecycle_summary("completed"));
    completed["event_seq"] = serde_json::json!(6);
    completed["updated_at"] = serde_json::json!(8);
    completed["receipt_ref"] = serde_json::json!("world-event:5");
    let journal = Journal {
        events: vec![
            WorldEvent {
                id: 1,
                time: 7,
                caused_by: None,
                body: WorldEventBody::Domain(DomainEvent::AgentIntentProposed {
                    intent: serde_json::from_value(proposed).expect("proposed intent"),
                }),
            },
            WorldEvent {
                id: 2,
                time: 7,
                caused_by: None,
                body: WorldEventBody::Domain(DomainEvent::AgentIntentSubmitted {
                    intent: serde_json::from_value(submitted).expect("submitted intent"),
                }),
            },
            WorldEvent {
                id: 3,
                time: 7,
                caused_by: None,
                body: WorldEventBody::Domain(DomainEvent::AgentIntentAccepted {
                    intent: serde_json::from_value(accepted).expect("accepted intent"),
                }),
            },
            WorldEvent {
                id: 4,
                time: 7,
                caused_by: None,
                body: WorldEventBody::EffectQueued(EffectIntent {
                    birth_era: None,
                    intent_id: "effect-receipt-committed".to_string(),
                    kind: "test_effect".to_string(),
                    params: serde_json::json!({}),
                    cap_ref: "test".to_string(),
                    origin: EffectOrigin::System,
                }),
            },
            WorldEvent {
                id: 5,
                time: 7,
                caused_by: None,
                body: WorldEventBody::ReceiptAppended(EffectReceipt {
                    birth_era: None,
                    world: None,
                    intent_payload_digest: None,
                    intent_id: "effect-receipt-committed".to_string(),
                    status: "ok".to_string(),
                    payload: serde_json::json!({}),
                    cost_cents: None,
                    signature: None,
                }),
            },
            WorldEvent {
                id: 6,
                time: 8,
                caused_by: None,
                body: WorldEventBody::Domain(DomainEvent::AgentIntentTransitioned {
                    intent: serde_json::from_value(completed).expect("completed intent"),
                }),
            },
        ],
    };

    let restored = World::from_snapshot(snapshot, journal).expect("committed receipt replay");
    assert_eq!(
        restored.state().agents[AGENT_ID]
            .intent
            .as_ref()
            .expect("completed intent")
            .status,
        "completed"
    );
}

fn assert_terminal_replay_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
