use super::*;
use crate::runtime::{
    Journal, MajorWorldEventVisibilityPermission, SnapshotMeta, WorldEvent, WorldEventBody,
};

#[test]
fn unclassified_module_payload_is_never_public_for_any_audience() {
    for _audience in ["anonymous", "other-owner"] {
        let private = module_emit_event(
            1,
            "private_fixture",
            serde_json::json!({"canary":"synthetic-private-canary"}),
        );
        let feed = build_world_feed(
            "w",
            0,
            &[private],
            &BTreeMap::new(),
            None,
            50,
            MajorWorldEventVisibilityPermission::Public,
        );
        assert!(feed.events.is_empty());
        assert_eq!(feed.status, protocol::WorldFeedStatus::Unavailable);
    }
}

fn module_emit_event(id: u64, kind: &str, payload: serde_json::Value) -> WorldEvent {
    WorldEvent {
        id,
        time: id,
        caused_by: None,
        body: WorldEventBody::ModuleEmitted(oasis7_wasm_abi::ModuleEmitEvent {
            module_id: "fixture.visual-module".to_string(),
            trace_id: format!("trace-{id}"),
            kind: kind.to_string(),
            payload,
        }),
    }
}

fn event(id: u64) -> WorldEvent {
    WorldEvent {
        id,
        time: id,
        caused_by: None,
        body: WorldEventBody::SnapshotCreated(SnapshotMeta {
            journal_len: id as usize,
        }),
    }
}

fn crisis_event(id: u64, body: crate::runtime::DomainEvent) -> WorldEvent {
    WorldEvent {
        id,
        time: id,
        caused_by: None,
        body: WorldEventBody::Domain(body),
    }
}

#[test]
fn projection_is_ascending_deduplicated_and_receipt_free() {
    let journal = Journal {
        events: vec![event(3), event(1), event(3), event(2)],
    };
    let feed = build_world_feed(
        "world-a",
        4,
        &journal.events,
        &BTreeMap::new(),
        None,
        50,
        MajorWorldEventVisibilityPermission::Public,
    );
    assert_eq!(feed.status, protocol::WorldFeedStatus::Ready);
    assert_eq!(
        feed.events
            .iter()
            .map(|event| event.event_seq)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert!(feed.events.iter().all(|event| event.receipt_ref.is_none()));
    assert!(!feed.snapshot_reload_required);
}

#[test]
fn module_visual_emit_events_project_authoritative_ids_for_upsert_and_remove() {
    let entity = oasis7_agent_api::world_entity::ModuleVisualEntity {
        entity_id: "module-relay".to_string(),
        module_id: "fixture.visual-module".to_string(),
        kind: "relay".to_string(),
        label: Some("Relay".to_string()),
        anchor: oasis7_agent_api::world_entity::ModuleVisualAnchor::Absolute {
            pos: crate::geometry::GeoPos::new(100, 200, 0),
        },
    };
    let upsert_payload = serde_json::json!({
        "entity": serde_json::to_value(entity).expect("encode visual entity")
    });
    let journal = Journal {
        events: vec![
            module_emit_event(1, "ModuleVisualEntityUpserted", upsert_payload),
            module_emit_event(
                2,
                "ModuleVisualEntityRemoved",
                serde_json::json!({ "entity_id": "module-relay" }),
            ),
            event(3),
        ],
    };
    let replayed_journal = Journal::from_json(&journal.to_json().expect("encode runtime journal"))
        .expect("decode runtime journal");

    let feed = build_world_feed(
        "world-a",
        4,
        &replayed_journal.events,
        &BTreeMap::new(),
        None,
        50,
        MajorWorldEventVisibilityPermission::Public,
    );

    assert_eq!(feed.status, protocol::WorldFeedStatus::Ready);
    assert_eq!(feed.events[0].kind, "module_visual_entity_upserted");
    assert_eq!(
        feed.events[0].module_visual_entity_id.as_deref(),
        Some("module-relay")
    );
    assert_eq!(feed.events[1].kind, "module_visual_entity_removed");
    assert_eq!(
        feed.events[1].module_visual_entity_id.as_deref(),
        Some("module-relay")
    );
    assert_eq!(feed.events[2].kind, "snapshot_created");
    assert_eq!(feed.events[2].module_visual_entity_id, None);
}

#[test]
fn module_visual_events_do_not_require_major_event_visibility_authority() {
    let entity = oasis7_agent_api::world_entity::ModuleVisualEntity {
        entity_id: "runtime-entity".to_string(),
        module_id: "fixture.visual-module".to_string(),
        kind: "runtime_driver".to_string(),
        label: None,
        anchor: oasis7_agent_api::world_entity::ModuleVisualAnchor::Absolute {
            pos: crate::geometry::GeoPos::new(1, 2, 3),
        },
    };
    let feed = build_world_feed(
        "world-a",
        4,
        &[module_emit_event(
            1,
            MODULE_VISUAL_ENTITY_UPSERTED_KIND,
            serde_json::json!({
                "entity": serde_json::to_value(entity).expect("encode visual entity")
            }),
        )],
        &BTreeMap::new(),
        None,
        50,
        MajorWorldEventVisibilityPermission::Unknown,
    );

    assert_eq!(feed.status, protocol::WorldFeedStatus::Ready);
    assert_eq!(feed.unavailable_reason, None);
    assert_eq!(feed.events.len(), 1);
    assert_eq!(
        feed.events[0].module_visual_entity_id.as_deref(),
        Some("runtime-entity")
    );
}

#[test]
fn unrelated_or_malformed_module_emits_do_not_infer_visual_entity_identity() {
    for emit_kind in ["telemetry", "ModuleVisualEntityUpserted"] {
        let journal = Journal {
            events: vec![module_emit_event(
                1,
                emit_kind,
                serde_json::json!({ "entity_id": "module-relay" }),
            )],
        };
        let feed = build_world_feed(
            "world-a",
            4,
            &journal.events,
            &BTreeMap::new(),
            None,
            50,
            MajorWorldEventVisibilityPermission::Public,
        );

        assert!(
            feed.events.is_empty(),
            "unexpected feed event for {emit_kind}"
        );
        assert_eq!(feed.status, protocol::WorldFeedStatus::Unavailable);
    }
}

#[test]
fn malformed_visual_emit_missing_module_or_anchor_stays_generic() {
    for field in ["module_id", "anchor"] {
        let mut entity = serde_json::json!({
            "entity_id": "module-relay",
            "module_id": "fixture.visual-module",
            "kind": "relay",
            "anchor": {
                "type": "absolute",
                "data": { "pos": { "x_cm": 1, "y_cm": 2, "z_cm": 0 } }
            }
        });
        entity.as_object_mut().unwrap().remove(field);
        let feed = build_world_feed(
            "world-a",
            4,
            &[module_emit_event(
                1,
                "ModuleVisualEntityUpserted",
                serde_json::json!({ "entity": entity }),
            )],
            &BTreeMap::new(),
            None,
            50,
            MajorWorldEventVisibilityPermission::Public,
        );

        assert!(feed.events.is_empty());
        assert_eq!(feed.status, protocol::WorldFeedStatus::Unavailable);
    }
}

#[test]
fn conflicting_duplicate_event_identity_requires_snapshot_reload() {
    let mut conflicting = event(2);
    conflicting.time = 99;
    let journals = [
        Journal {
            events: vec![event(1), event(2), conflicting, event(3)],
        },
        Journal {
            events: vec![
                crisis_event(
                    1,
                    crate::runtime::DomainEvent::CrisisSpawned {
                        crisis_id: "conflict-a".to_string(),
                        kind: "power_shortage".to_string(),
                        severity: 2,
                        expires_at: 10,
                    },
                ),
                crisis_event(
                    1,
                    crate::runtime::DomainEvent::CrisisSpawned {
                        crisis_id: "conflict-b".to_string(),
                        kind: "power_shortage".to_string(),
                        severity: 3,
                        expires_at: 10,
                    },
                ),
                event(2),
            ],
        },
    ];

    for journal in journals {
        let feed = build_world_feed(
            "world-a",
            4,
            &journal.events,
            &BTreeMap::new(),
            None,
            50,
            MajorWorldEventVisibilityPermission::Public,
        );

        assert_eq!(feed.status, protocol::WorldFeedStatus::Gap);
        assert_eq!(
            feed.gap_reason,
            Some(protocol::WorldFeedGapReason::EventIdentityConflict)
        );
        assert!(feed.events.is_empty());
        assert!(feed.snapshot_reload_required);
    }
}

#[test]
fn cursor_replays_only_newer_events() {
    let journal = Journal {
        events: vec![event(1), event(2), event(3)],
    };
    let first = build_world_feed(
        "world-a",
        4,
        &journal.events,
        &BTreeMap::new(),
        None,
        2,
        MajorWorldEventVisibilityPermission::Public,
    );
    let replay = build_world_feed(
        "world-a",
        4,
        &journal.events,
        &BTreeMap::new(),
        Some(&first.cursor),
        50,
        MajorWorldEventVisibilityPermission::Public,
    );
    assert_eq!(replay.status, protocol::WorldFeedStatus::Replay);
    assert_eq!(
        replay
            .events
            .iter()
            .map(|event| event.event_seq)
            .collect::<Vec<_>>(),
        vec![3]
    );
}

#[test]
fn reorg_and_retention_gap_require_snapshot_reload() {
    let journal = Journal {
        events: vec![event(5), event(6)],
    };
    let stale = encode_cursor("world-a", 3, 4);
    let reorg = build_world_feed(
        "world-a",
        4,
        &journal.events,
        &BTreeMap::new(),
        Some(&stale),
        50,
        MajorWorldEventVisibilityPermission::Public,
    );
    assert_eq!(
        reorg.gap_reason,
        Some(protocol::WorldFeedGapReason::ReorgEpochChanged)
    );
    assert!(reorg.snapshot_reload_required);

    let evicted = encode_cursor("world-a", 4, 2);
    let gap = build_world_feed(
        "world-a",
        4,
        &journal.events,
        &BTreeMap::new(),
        Some(&evicted),
        50,
        MajorWorldEventVisibilityPermission::Public,
    );
    assert_eq!(
        gap.gap_reason,
        Some(protocol::WorldFeedGapReason::CursorGap)
    );
    assert!(gap.snapshot_reload_required);
}

#[test]
fn invalid_cursor_fails_closed_as_gap() {
    let feed = build_world_feed(
        "world-a",
        4,
        &[],
        &BTreeMap::new(),
        Some("invalid"),
        50,
        MajorWorldEventVisibilityPermission::Public,
    );
    assert_eq!(feed.status, protocol::WorldFeedStatus::Gap);
    assert_eq!(
        feed.gap_reason,
        Some(protocol::WorldFeedGapReason::CursorInvalid)
    );
    assert!(feed.snapshot_reload_required);
}

#[test]
fn crisis_events_carry_additive_authority_and_replay_freshness() {
    let journal = Journal {
        events: vec![
            crisis_event(
                1,
                crate::runtime::DomainEvent::CrisisSpawned {
                    crisis_id: "crisis-1".to_string(),
                    kind: "power_shortage".to_string(),
                    severity: 4,
                    expires_at: 10,
                },
            ),
            event(2),
        ],
    };
    let canonical_crises = BTreeMap::from([(
        "crisis-1".to_string(),
        crate::runtime::CrisisState {
            crisis_id: "crisis-1".to_string(),
            kind: "power_shortage".to_string(),
            severity: 4,
            status: crate::runtime::CrisisStatus::Active,
            opened_at: 1,
            expires_at: 10,
            resolver_agent_id: None,
            strategy: None,
            success: None,
            impact: 0,
            resolved_at: None,
        },
    )]);
    let unknown_permission = build_world_feed(
        "world-a",
        4,
        &journal.events,
        &canonical_crises,
        None,
        50,
        MajorWorldEventVisibilityPermission::Unknown,
    );
    assert_eq!(
        unknown_permission.status,
        protocol::WorldFeedStatus::Unavailable
    );
    assert_eq!(
        unknown_permission.unavailable_reason,
        Some(protocol::WorldFeedUnavailableReason::SourceUnavailable)
    );
    assert!(!unknown_permission.snapshot_reload_required);
    assert_eq!(unknown_permission.cursor, encode_cursor("world-a", 4, 0));
    assert_eq!(unknown_permission.events.len(), 1);
    assert_eq!(unknown_permission.events[0].event_seq, 2);
    assert!(unknown_permission.events[0].major_event.is_none());
    assert!(
        unknown_permission
            .events
            .iter()
            .all(|event| !event.detail.contains("Crisis"))
    );
    let replay_after_permission = build_world_feed(
        "world-a",
        4,
        &journal.events,
        &canonical_crises,
        Some(&unknown_permission.cursor),
        50,
        MajorWorldEventVisibilityPermission::Public,
    );
    assert_eq!(
        replay_after_permission.status,
        protocol::WorldFeedStatus::Replay
    );
    assert_eq!(replay_after_permission.events[0].event_seq, 1);
    assert!(replay_after_permission.events[0].major_event.is_some());

    let denied_cursor = encode_cursor("world-a", 4, 0);
    let denied_permission = build_world_feed(
        "world-a",
        4,
        &journal.events,
        &canonical_crises,
        Some(&denied_cursor),
        50,
        MajorWorldEventVisibilityPermission::Denied,
    );
    assert_eq!(
        denied_permission.status,
        protocol::WorldFeedStatus::Unavailable
    );
    assert_eq!(
        denied_permission.unavailable_reason,
        Some(protocol::WorldFeedUnavailableReason::PermissionDenied)
    );
    assert_eq!(denied_permission.cursor, denied_cursor);
    assert_eq!(denied_permission.events.len(), 1);
    assert_eq!(denied_permission.events[0].event_seq, 2);

    let current = build_world_feed(
        "world-a",
        4,
        &journal.events,
        &canonical_crises,
        None,
        50,
        MajorWorldEventVisibilityPermission::Public,
    );
    let current_major = current.events[0]
        .major_event
        .as_ref()
        .expect("current crisis authority");
    assert_eq!(current_major.category, "crisis");
    assert_eq!(current_major.subtype, "power_shortage");
    assert_eq!(current_major.severity, 4);
    assert_eq!(current_major.lifecycle, "active");
    assert_eq!(current_major.freshness, "current");
    assert_eq!(current_major.visibility, "public");
    assert_eq!(current_major.identity.reorg_epoch, "4");
    assert_eq!(current_major.identity.event_seq, "1");
    assert!(
        current
            .events
            .iter()
            .all(|event| event.receipt_ref.is_none())
    );

    let replay_cursor = encode_cursor("world-a", 4, 0);
    let replay = build_world_feed(
        "world-a",
        4,
        &journal.events,
        &canonical_crises,
        Some(&replay_cursor),
        50,
        MajorWorldEventVisibilityPermission::Public,
    );
    assert_eq!(replay.status, protocol::WorldFeedStatus::Replay);
    assert_eq!(
        replay.events[0].major_event.as_ref().unwrap().freshness,
        "last_known"
    );

    let gap = build_world_feed(
        "world-a",
        5,
        &journal.events,
        &canonical_crises,
        Some(&encode_cursor("world-a", 4, 0)),
        50,
        MajorWorldEventVisibilityPermission::Public,
    );
    assert_eq!(gap.status, protocol::WorldFeedStatus::Gap);
    assert!(gap.events.is_empty());
}

#[test]
fn internal_cursor_hole_requires_snapshot_reload() {
    let journal = Journal {
        events: vec![event(1), event(3), event(4)],
    };
    let cursor = encode_cursor("world-a", 4, 1);
    let feed = build_world_feed(
        "world-a",
        4,
        &journal.events,
        &BTreeMap::new(),
        Some(&cursor),
        50,
        MajorWorldEventVisibilityPermission::Public,
    );
    assert_eq!(feed.status, protocol::WorldFeedStatus::Gap);
    assert_eq!(
        feed.gap_reason,
        Some(protocol::WorldFeedGapReason::CursorGap)
    );
    assert!(feed.events.is_empty());
    assert!(feed.snapshot_reload_required);
}

#[test]
fn public_crisis_without_canonical_authority_is_explicitly_unavailable() {
    let cases = [
        Journal {
            events: vec![
                crisis_event(
                    1,
                    crate::runtime::DomainEvent::CrisisSpawned {
                        crisis_id: "invalid".to_string(),
                        kind: "power_shortage".to_string(),
                        severity: 0,
                        expires_at: 10,
                    },
                ),
                event(2),
            ],
        },
        Journal {
            events: vec![
                crisis_event(
                    1,
                    crate::runtime::DomainEvent::CrisisResolved {
                        crisis_id: "missing".to_string(),
                        resolver_agent_id: "agent-1".to_string(),
                        strategy: "repair".to_string(),
                        success: true,
                        impact: 1,
                    },
                ),
                event(2),
            ],
        },
    ];

    for journal in cases {
        let feed = build_world_feed(
            "world-a",
            4,
            &journal.events,
            &BTreeMap::new(),
            None,
            50,
            MajorWorldEventVisibilityPermission::Public,
        );
        assert_eq!(feed.status, protocol::WorldFeedStatus::Unavailable);
        assert_eq!(
            feed.unavailable_reason,
            Some(protocol::WorldFeedUnavailableReason::SourceUnavailable)
        );
        assert_eq!(feed.cursor, encode_cursor("world-a", 4, 0));
        assert_eq!(
            feed.events.len(),
            1,
            "ordinary ambient rows remain compatible"
        );
        assert_eq!(feed.events[0].event_seq, 2);
        assert!(feed.events[0].major_event.is_none());
        assert!(!feed.snapshot_reload_required);
    }

    let restricted = build_world_feed(
        "world-a",
        4,
        &[crisis_event(
            1,
            crate::runtime::DomainEvent::CrisisSpawned {
                crisis_id: "restricted-invalid".to_string(),
                kind: "power_shortage".to_string(),
                severity: 0,
                expires_at: 10,
            },
        )],
        &BTreeMap::new(),
        None,
        50,
        MajorWorldEventVisibilityPermission::Restricted,
    );
    assert_eq!(restricted.status, protocol::WorldFeedStatus::Unavailable);
    assert_eq!(
        restricted.unavailable_reason,
        Some(protocol::WorldFeedUnavailableReason::SourceUnavailable)
    );
    assert_eq!(restricted.cursor, encode_cursor("world-a", 4, 0));
}
