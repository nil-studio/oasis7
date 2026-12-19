//! Differential fixtures for the two cognition projection reads, not admission.
use super::*;
use serde_json::{Value, json};

#[path = "cognition_read_legacy.rs"]
mod legacy;

fn continuation(id: &str, agent: &str, status: &str) -> Value {
    json!({"schema_version":"agent-continuation.v1", "continuation_id":id,
        "wake_id":"wake", "world_id":"read-world", "branch_id":"main",
        "finality_epoch":0, "finality_status":"pending", "reorg_epoch":0,
        "runtime_manifest_hash":"manifest", "agent_id":agent, "agent_session_id":"session",
        "agent_turn_id":"turn", "decision_request_id":"request", "origin_turn_id":"origin",
        "origin_request_digest":"origin-digest", "continuation_proposal_id":"proposal",
        "proposal_digest":"proposal-digest", "wake_conditions":[],
        "remaining_budget":{"unit":"steps","value":1}, "precondition_digest":"precondition",
        "wake_seq":0, "status":status, "unknown_legacy_field":"ignored"})
}

fn context() -> Value {
    json!({"baseline_observation_digest":"baseline", "goal_digest":"goal",
        "policy_digest":"policy", "policy_revision":7,
        "precondition_summary":"summary", "precondition_digest":"precondition",
        "unknown_future_field":{"ignored":true}})
}

fn world_with(update: impl FnOnce(&mut Value)) -> World {
    let world = super::read_contract_tests::populated_world_with_binding("read-world");
    with_cognition(world, update)
}

fn with_cognition(world: World, update: impl FnOnce(&mut Value)) -> World {
    let mut value = serde_json::to_value(world).unwrap();
    update(&mut value["cognition"]);
    serde_json::from_value(value).unwrap()
}

pub(super) fn with_populated_cognition(world: World) -> World {
    with_cognition(world, |cognition| {
        cognition["continuations"] = json!([
            continuation("z-terminal", "7", "completed"),
            continuation("other", "other-agent", "scheduled"),
            continuation("a-active", "7", "scheduled"),
            continuation("z-terminal", "7", "completed")
        ]);
        cognition["continuation_contexts"] = json!({
            "z-terminal":context(), "a-active":context(), "other":null, "orphan":null});
    })
}

fn compare_once(
    world: &World,
    agent: Option<&str>,
    reader: &str,
) -> Result<WorldServiceProjection, String> {
    let before = serde_json::to_value(world).unwrap();
    let old = legacy::from_committed_world(world, agent, reader);
    let new = super::from_committed_world(world, agent, reader);
    match (&old, &new) {
        (Ok(old), Ok(new)) => {
            assert_eq!(
                serde_json::to_vec(old).unwrap(),
                serde_json::to_vec(new).unwrap()
            );
            assert_eq!(
                serde_cbor::to_vec(old).unwrap(),
                serde_cbor::to_vec(new).unwrap()
            );
            assert_eq!(
                crate::authority::signing_bytes("view", old).unwrap(),
                crate::authority::signing_bytes("view", new).unwrap()
            );
            let audience = match agent {
                None => crate::formal_projection::ProjectionAudienceV1::public(),
                Some(id) => {
                    crate::formal_projection::ProjectionAudienceV1::agent(id, reader.to_owned())
                        .unwrap()
                }
            };
            assert_eq!(
                crate::formal_projection::projection_leaf(&audience, old).unwrap(),
                crate::formal_projection::projection_leaf(&audience, new).unwrap()
            );
        }
        (Err(old), Err(new)) => assert_eq!(old, new),
        _ => panic!("cognition read changed success/error disposition"),
    }
    assert_eq!(
        before,
        serde_json::to_value(world).unwrap(),
        "read must not hydrate/write"
    );
    new
}

// The default persistence snapshot binds the fallback World. Restoring a
// read fixture must keep the manifest and cognition on the same World.
fn read_checkpoint(world: &World) -> oasis7_runtime::Snapshot {
    world.snapshot_with_chain_resource_context(
        oasis7_runtime::ChainResourceDerivationContext {
            world_id: "read-world",
            chain_id: "read-chain",
            genesis_ref: None,
            created_at_height: 0,
            manifest_height: 0,
            commit_block_hash: None,
            tick: world.state().time,
        },
        "config",
        "generation",
    )
}

fn restore(world: &World) -> World {
    let snapshot = read_checkpoint(world);
    let snapshot_json = oasis7_world_state::codec::snapshot_json(&snapshot).unwrap();
    let snapshot = oasis7_world_state::codec::snapshot_from_json(&snapshot_json).unwrap();
    let journal_json = oasis7_world_state::codec::journal_json(world.journal()).unwrap();
    let journal = oasis7_world_state::codec::journal_from_json(&journal_json).unwrap();
    World::from_snapshot(snapshot, journal).unwrap()
}

fn compare(
    world: &World,
    agent: Option<&str>,
    reader: &str,
) -> Result<WorldServiceProjection, String> {
    let online = compare_once(world, agent, reader);
    let restored = compare_once(&restore(world), agent, reader);
    assert_eq!(
        online.as_ref().map(|p| serde_json::to_value(p).unwrap()),
        restored.as_ref().map(|p| serde_json::to_value(p).unwrap())
    );
    online
}

fn owner() -> String {
    use ed25519_dalek::SigningKey;
    hex::encode(SigningKey::from_bytes(&[7; 32]).verifying_key().to_bytes())
}

#[test]
fn cognition_populated_reads_preserve_terminal_sparse_order_duplicates_and_restore() {
    let world = with_populated_cognition(super::read_contract_tests::populated_world_with_binding(
        "read-world",
    ));
    let restored = restore(&world);
    for world in [&world, &restored] {
        let projection = compare(world, Some("7"), &owner()).unwrap();
        assert_eq!(
            projection
                .continuations
                .iter()
                .map(|c| c.continuation_id.as_str())
                .collect::<Vec<_>>(),
            ["z-terminal", "a-active", "z-terminal"]
        );
        assert_eq!(projection.continuation_contexts.len(), 2);
        assert!(
            projection
                .continuations
                .iter()
                .all(|c| c.continuation_status_digest.is_none())
        );
        assert_eq!(projection.continuations[0].logical_tick, 0);
        assert_eq!(
            projection.continuation_contexts["a-active"].policy_revision,
            7
        );
        assert_eq!(
            projection.continuation_contexts["a-active"].goal_digest,
            "goal"
        );
        assert!(compare(world, None, "").unwrap().continuations.is_empty());
    }
}

#[test]
fn cognition_continuation_shapes_preserve_missing_empty_and_full_decode_failure() {
    for value in [
        None,
        Some(json!([])),
        Some(Value::Null),
        Some(json!({})),
        Some(json!("invalid")),
        Some(json!([continuation("own", "7", "scheduled"),
            {"agent_id":"other-agent"}])),
    ] {
        let world = world_with(|cognition| {
            cognition.as_object_mut().unwrap().remove("continuations");
            if let Some(value) = value.clone() {
                cognition["continuations"] = value;
            }
        });
        let result = compare(&world, Some("7"), &owner());
        assert_eq!(result.is_ok(), value.is_none() || value == Some(json!([])));
        assert!(compare(&world, None, "").unwrap().continuations.is_empty());
    }
}

#[test]
fn cognition_context_registry_get_semantics_and_referenced_value_errors_are_unchanged() {
    let mut missing_field = context();
    missing_field
        .as_object_mut()
        .unwrap()
        .remove("policy_revision");
    let mut wrong_type = context();
    wrong_type["policy_revision"] = json!("seven");
    let registries = [
        None,
        Some(Value::Null),
        Some(json!([])),
        Some(json!(17)),
        Some(json!("invalid")),
        Some(json!({"orphan":null})),
        Some(json!({"own":null})),
        Some(json!({"own":7})),
        Some(json!({"own":missing_field})),
        Some(json!({"own":wrong_type})),
        Some(json!({"own":context(),"other":null,"orphan":null})),
    ];
    for (index, registry) in registries.into_iter().enumerate() {
        let world = world_with(|cognition| {
            cognition["continuations"] = json!([
                continuation("own", "7", "scheduled"),
                continuation("other", "other-agent", "completed")
            ]);
            cognition
                .as_object_mut()
                .unwrap()
                .remove("continuation_contexts");
            if let Some(value) = registry {
                cognition["continuation_contexts"] = value;
            }
        });
        let result = compare(&world, Some("7"), &owner());
        assert_eq!(result.is_ok(), !(6..10).contains(&index));
        if index < 6 {
            assert!(result.unwrap().continuation_contexts.is_empty());
        }
    }
}

#[test]
fn cognition_read_errors_keep_continuation_before_context_and_context_iteration_order() {
    let world = world_with(|cognition| {
        cognition["continuations"] = json!([{"agent_id":"other-agent"}]);
        cognition["continuation_contexts"] = json!({"own":null});
    });
    assert!(
        compare(&world, Some("7"), &owner())
            .unwrap_err()
            .contains("schema_version")
    );
    let world = world_with(|cognition| {
        cognition["continuations"] = json!([
            continuation("z-first", "7", "scheduled"),
            continuation("a-next", "7", "scheduled")
        ]);
        cognition["continuation_contexts"] = json!({"z-first":null,"a-next":{}});
    });
    assert!(
        compare(&world, Some("7"), &owner())
            .unwrap_err()
            .contains("null")
    );
}

#[test]
fn cognition_each_context_field_keeps_its_required_type_and_error_message() {
    for field in [
        "baseline_observation_digest",
        "goal_digest",
        "policy_digest",
        "policy_revision",
        "precondition_summary",
        "precondition_digest",
    ] {
        for missing in [true, false] {
            let mut raw = context();
            if missing {
                raw.as_object_mut().unwrap().remove(field);
            } else {
                raw[field] = if field == "policy_revision" {
                    json!(-1)
                } else {
                    json!(7)
                };
            }
            let world = world_with(|cognition| {
                cognition["continuations"] = json!([continuation("own", "7", "pending")]);
                cognition["continuation_contexts"] = json!({"own":raw});
            });
            let error = compare(&world, Some("7"), &owner()).unwrap_err();
            assert!(error.contains(if missing { "missing field" } else { "invalid" }));
        }
    }
}

#[test]
fn retained_events_preserve_signed_scopes_and_formal_projection_leaves() {
    use crate::formal_projection::{ProjectionAudienceV1, projection_leaf};
    use oasis7_client_api::world_service::FormalProjectionCommitHeaderV1;
    use oasis7_runtime::{DomainEvent, WorldEvent, WorldEventBody};

    // Identity publication seals the tick's event IDs. Restore each retained
    // prefix first, then install the owner through the real publication path.
    let seed = super::read_contract_tests::bound_world_before_identity("read-world");
    assert!(seed.tick_consensus_records().is_empty());
    let owner = owner();
    for (ids, high, floor, start) in [
        (vec![], 0, 1, 0),
        (vec![], 72, 73, 0),
        (vec![71, 72], 72, 71, 0),
        (vec![u64::MAX - 1], u64::MAX - 1, u64::MAX - 1, 0),
        (vec![u64::MAX], u64::MAX, u64::MAX, 0),
        (vec![u64::MAX, 1, 2], 2, 1, 1),
    ] {
        let mut journal = seed.journal().clone();
        journal.events = ids
            .into_iter()
            .map(|id| WorldEvent {
                id,
                time: 0,
                caused_by: None,
                body: WorldEventBody::Domain(DomainEvent::AgentRegistered {
                    registration_contract_version: 0,
                    agent_id: if id == 1 { "other" } else { "7" }.into(),
                    pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
                }),
            })
            .collect();
        let mut checkpoint = read_checkpoint(&seed);
        checkpoint.journal_len = journal.len();
        checkpoint.journal_commitment = journal.commitment().unwrap();
        checkpoint.event_id_era = 7;
        checkpoint.last_event_id = high;
        let mut world = World::from_snapshot(checkpoint, journal).unwrap();
        let binding = world.current_cognition_runtime_binding().unwrap();
        assert_eq!(binding.world_id, "read-world");
        assert_eq!(world.snapshot().last_event_id, high);
        for (agent, reader, audience) in [
            (None, "", ProjectionAudienceV1::public()),
            (
                Some("7"),
                owner.as_str(),
                ProjectionAudienceV1::agent("7", owner.clone()).unwrap(),
            ),
        ] {
            let (start, floor) = if agent.is_some() {
                world
                    .install_capability_agent_identity("7", "owner", 1)
                    .unwrap();
                world.verify_tick_consensus_chain().unwrap();
                // Installing the identity appends one non-domain event. Only
                // the MAX checkpoint starts a new era at this publication.
                if high == u64::MAX {
                    (1, 1)
                } else {
                    (start, floor)
                }
            } else {
                (start, floor)
            };
            let snapshot = world.snapshot();
            assert_eq!(world.event_id_allocator_era(), snapshot.event_id_era);
            let revocations = world.capability_revocation_state();
            let header = FormalProjectionCommitHeaderV1 {
                authority_generation: revocations
                    .authority_records
                    .values()
                    .map(|record| record.governance_epoch)
                    .max()
                    .unwrap_or(0),
                permission_generation: revocations.epoch,
                event_id_era: snapshot
                    .event_id_era
                    .saturating_sub(u64::from(snapshot.last_event_id == u64::MAX)),
                journal_retention_floor: floor,
                journal_high_watermark: snapshot.last_event_id,
                governance_membership: Some(world.governance_membership_projection().unwrap()),
            };
            // The frozen formatter checks ordinary signatures over all visible
            // retained events. Only the latest era belongs in the formal leaf.
            let mut expected = compare_once(&world, agent, reader).unwrap();
            expected.events = world.journal().events[start..]
                .iter()
                .filter(|event| agent.is_some() && matches!(
                    &event.body,
                    WorldEventBody::Domain(DomainEvent::AgentRegistered { agent_id, .. }) if agent_id == "7"
                ))
                .cloned()
                .collect();
            expected.formal_commit_header = Some(header);
            let actual = super::from_formal_committed_world(&world, agent, reader).unwrap();
            assert_eq!(
                projection_leaf(&audience, &actual).unwrap(),
                projection_leaf(&audience, &expected).unwrap(),
            );
        }
    }
}
