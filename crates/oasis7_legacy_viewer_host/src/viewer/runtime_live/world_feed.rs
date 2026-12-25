use super::*;
use crate::viewer::protocol;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const DEFAULT_LIMIT: usize = 50;
const MAX_LIMIT: usize = 200;
const MODULE_VISUAL_ENTITY_UPSERTED_KIND: &str = "module_visual_entity_upserted";
const MODULE_VISUAL_ENTITY_REMOVED_KIND: &str = "module_visual_entity_removed";

#[derive(Debug)]
struct ModuleVisualEventProjection {
    kind: &'static str,
    entity_id: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Cursor {
    world_id: String,
    reorg_epoch: u64,
    last_event_seq: u64,
}

#[path = "world_feed_source.rs"]
mod source;

pub(super) fn build_world_feed(
    world_id: &str,
    reorg_epoch: u64,
    history: &[crate::runtime::WorldEvent],
    canonical_crises: &BTreeMap<String, crate::runtime::CrisisState>,
    cursor: Option<&str>,
    requested_limit: usize,
    visibility: crate::runtime::MajorWorldEventVisibilityPermission,
) -> protocol::WorldFeedEnvelope {
    if has_conflicting_event_identity(history) {
        return envelope(
            world_id,
            reorg_epoch,
            encode_cursor(world_id, reorg_epoch, latest_seq(history)),
            Vec::new(),
            protocol::WorldFeedStatus::Gap,
            Some(protocol::WorldFeedGapReason::EventIdentityConflict),
            None,
        );
    }

    let decoded = cursor.map(decode_cursor);
    let gap_reason = match decoded.as_ref() {
        Some(Err(())) => Some(protocol::WorldFeedGapReason::CursorInvalid),
        Some(Ok(cursor)) if cursor.world_id != world_id => {
            Some(protocol::WorldFeedGapReason::CursorInvalid)
        }
        Some(Ok(cursor)) if cursor.reorg_epoch != reorg_epoch => {
            Some(protocol::WorldFeedGapReason::ReorgEpochChanged)
        }
        Some(Ok(cursor)) => cursor_gap_reason(history, cursor.last_event_seq),
        None => None,
    };
    if let Some(reason) = gap_reason {
        return envelope(
            world_id,
            reorg_epoch,
            encode_cursor(world_id, reorg_epoch, latest_seq(history)),
            Vec::new(),
            protocol::WorldFeedStatus::Gap,
            Some(reason),
            None,
        );
    }

    let after_seq = decoded
        .as_ref()
        .and_then(|cursor| cursor.as_ref().ok())
        .map_or(0, |cursor| cursor.last_event_seq);
    let limit = if requested_limit == 0 {
        DEFAULT_LIMIT
    } else {
        requested_limit.min(MAX_LIMIT)
    };
    let mut source_events: Vec<_> = history
        .iter()
        .filter(|event| event.id > after_seq)
        .collect();
    source_events.sort_by_key(|event| event.id);
    source_events.dedup_by_key(|event| event.id);
    let major_event_context = if cursor.is_some() {
        crate::runtime::MajorWorldEventProjectionContext::new(
            world_id,
            reorg_epoch,
            crate::runtime::MajorWorldEventFreshness::LastKnown,
            visibility,
            crate::runtime::MajorWorldEventStreamState::Replay,
        )
    } else {
        crate::runtime::MajorWorldEventProjectionContext::new(
            world_id,
            reorg_epoch,
            crate::runtime::MajorWorldEventFreshness::Current,
            visibility,
            crate::runtime::MajorWorldEventStreamState::Current,
        )
    };
    let major_events_by_seq: BTreeMap<_, _> =
        crate::runtime::project_major_world_events_with_canonical_state(
            history,
            canonical_crises,
            &major_event_context,
        )
        .into_iter()
        .map(|projection| {
            let event_seq = projection.identity.event_seq;
            (event_seq, project_major_event(projection))
        })
        .collect();
    let page_events: Vec<_> = source_events.into_iter().take(limit).collect();
    let first_hidden_crisis_seq = page_events.iter().find_map(|event| {
        (is_crisis_event(event) && !major_events_by_seq.contains_key(&event.id)).then_some(event.id)
    });
    // Never advance past a crisis row that cannot be projected authoritatively.
    // In particular, a later permission grant must be able to replay the row.
    let last_seq = first_hidden_crisis_seq.map_or_else(
        || page_events.last().map_or(after_seq, |event| event.id),
        |event_seq| event_seq.saturating_sub(1),
    );
    // Unknown audience authority remains fail-closed, but is not proof of an
    // explicit denial. Keep that distinction in the wire reason so callers
    // can distinguish unavailable source metadata from permission rejection.
    let permission_denied = first_hidden_crisis_seq.is_some_and(|_| {
        matches!(
            visibility,
            crate::runtime::MajorWorldEventVisibilityPermission::Denied
        )
    });
    let authority_unavailable = first_hidden_crisis_seq.is_some() && !permission_denied;
    let unclassified = page_events
        .iter()
        .any(|event| !is_public_event(event, major_events_by_seq.get(&event.id)));
    let events: Vec<_> = page_events
        .into_iter()
        .filter_map(|event| {
            let major_event = major_events_by_seq.get(&event.id);
            // Crisis rows are security-sensitive as a whole.  When their
            // explicit authority projection is unavailable (unknown/denied
            // permission, invalid severity, conflict, or missing history), do
            // not leak the legacy summary/detail representation either.
            if is_crisis_event(event) && major_event.is_none() {
                None
            } else {
                is_public_event(event, major_event).then(|| project_event(event, major_event))
            }
        })
        .collect();
    let status = if permission_denied || authority_unavailable || unclassified {
        protocol::WorldFeedStatus::Unavailable
    } else if events.is_empty() {
        protocol::WorldFeedStatus::Empty
    } else if cursor.is_some() {
        protocol::WorldFeedStatus::Replay
    } else {
        protocol::WorldFeedStatus::Ready
    };
    envelope(
        world_id,
        reorg_epoch,
        encode_cursor(world_id, reorg_epoch, last_seq),
        events,
        status,
        None,
        if permission_denied {
            Some(protocol::WorldFeedUnavailableReason::PermissionDenied)
        } else if authority_unavailable || unclassified {
            Some(protocol::WorldFeedUnavailableReason::SourceUnavailable)
        } else {
            None
        },
    )
}

fn has_conflicting_event_identity(history: &[crate::runtime::WorldEvent]) -> bool {
    let mut events_by_id = BTreeMap::new();
    for event in history {
        if let Some(previous) = events_by_id.insert(event.id, event)
            && previous != event
        {
            return true;
        }
    }
    false
}

fn is_crisis_event(event: &crate::runtime::WorldEvent) -> bool {
    matches!(
        &event.body,
        crate::runtime::WorldEventBody::Domain(
            crate::runtime::DomainEvent::CrisisSpawned { .. }
                | crate::runtime::DomainEvent::CrisisResolved { .. }
                | crate::runtime::DomainEvent::CrisisTimedOut { .. }
        )
    )
}

fn envelope(
    world_id: &str,
    reorg_epoch: u64,
    cursor: String,
    events: Vec<protocol::WorldFeedEvent>,
    status: protocol::WorldFeedStatus,
    gap_reason: Option<protocol::WorldFeedGapReason>,
    unavailable_reason: Option<protocol::WorldFeedUnavailableReason>,
) -> protocol::WorldFeedEnvelope {
    protocol::WorldFeedEnvelope {
        schema_version: protocol::WORLD_FEED_SCHEMA_VERSION.to_string(),
        world_id: world_id.to_string(),
        reorg_epoch,
        cursor,
        events,
        status,
        gap_reason,
        unavailable_reason,
        snapshot_reload_required: status == protocol::WorldFeedStatus::Gap,
    }
}

fn cursor_gap_reason(
    history: &[crate::runtime::WorldEvent],
    last_event_seq: u64,
) -> Option<protocol::WorldFeedGapReason> {
    let mut event_ids: Vec<_> = history.iter().map(|event| event.id).collect();
    event_ids.sort_unstable();
    event_ids.dedup();
    let latest = event_ids.last().copied().unwrap_or(0);
    if last_event_seq > latest {
        return Some(protocol::WorldFeedGapReason::CursorInvalid);
    }

    let mut expected = last_event_seq.saturating_add(1);
    for event_id in event_ids
        .into_iter()
        .filter(|event_id| *event_id > last_event_seq)
    {
        if event_id != expected {
            return Some(protocol::WorldFeedGapReason::CursorGap);
        }
        if event_id == u64::MAX {
            break;
        }
        expected = event_id + 1;
    }
    None
}

fn latest_seq(history: &[crate::runtime::WorldEvent]) -> u64 {
    history.iter().map(|event| event.id).max().unwrap_or(0)
}

fn is_public_event(
    event: &crate::runtime::WorldEvent,
    major: Option<&protocol::WorldFeedMajorEvent>,
) -> bool {
    // Explicit type boundary: adding a new runtime event never publishes its body.
    major.is_some()
        || project_module_visual_event(&event.body).is_some()
        || matches!(
            event.body,
            crate::runtime::WorldEventBody::SnapshotCreated(_)
                | crate::runtime::WorldEventBody::Domain(
                    crate::runtime::DomainEvent::AgentRegistered { .. }
                        | crate::runtime::DomainEvent::AgentMoved { .. }
                )
        )
}

fn project_event(
    event: &crate::runtime::WorldEvent,
    major_event: Option<&protocol::WorldFeedMajorEvent>,
) -> protocol::WorldFeedEvent {
    let body = serde_json::to_value(&event.body).unwrap_or(serde_json::Value::Null);
    let source_kind = body
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("RuntimeEvent");
    let module_visual_projection = project_module_visual_event(&event.body);
    let kind = module_visual_projection.as_ref().map_or_else(
        || snake_case(source_kind),
        |projection| projection.kind.to_string(),
    );
    protocol::WorldFeedEvent {
        event_seq: event.id,
        summary: format!("{} event", kind.replace('_', " ")),
        kind: kind.clone(),
        // Detail is a public DTO too; no source-body fallback is permitted.
        detail: serde_json::json!({"kind":kind,"event_seq":event.id}).to_string(),
        // No durable runtime receipt identity is available yet; never infer one.
        receipt_ref: None,
        module_visual_entity_id: module_visual_projection.map(|projection| projection.entity_id),
        major_event: major_event.cloned(),
    }
}

/// Project the explicit module visual mutation contract carried by a durable
/// `ModuleEmitted` event.  The payload is decoded as typed data; `detail` is
/// deliberately not inspected because it is only a legacy display string.
fn project_module_visual_event(
    body: &crate::runtime::WorldEventBody,
) -> Option<ModuleVisualEventProjection> {
    let crate::runtime::WorldEventBody::ModuleEmitted(module_emit) = body else {
        return None;
    };

    match oasis7_agent_api::module_visual::parse_module_visual_emit(module_emit).ok()?? {
        oasis7_agent_api::module_visual::ModuleVisualMutation::Upsert(entity) => {
            let entity_id = non_empty_identity(&entity.entity_id)?;
            Some(ModuleVisualEventProjection {
                kind: MODULE_VISUAL_ENTITY_UPSERTED_KIND,
                entity_id,
            })
        }
        oasis7_agent_api::module_visual::ModuleVisualMutation::Remove(entity_id) => {
            Some(ModuleVisualEventProjection {
                kind: MODULE_VISUAL_ENTITY_REMOVED_KIND,
                entity_id: non_empty_identity(&entity_id)?,
            })
        }
    }
}

fn non_empty_identity(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn project_major_event(
    projection: crate::runtime::MajorWorldEventProjection,
) -> protocol::WorldFeedMajorEvent {
    protocol::WorldFeedMajorEvent {
        schema_version: projection.schema_version,
        identity: protocol::WorldFeedMajorEventIdentity {
            world_id: projection.identity.world_id,
            reorg_epoch: projection.identity.reorg_epoch.to_string(),
            event_seq: projection.identity.event_seq.to_string(),
        },
        category: "crisis".to_string(),
        subtype: projection.subtype,
        severity: projection.severity,
        lifecycle: match projection.lifecycle {
            crate::runtime::MajorWorldEventLifecycle::Active => "active",
            crate::runtime::MajorWorldEventLifecycle::Resolved => "resolved",
            crate::runtime::MajorWorldEventLifecycle::TimedOut => "timed_out",
        }
        .to_string(),
        source: protocol::WorldFeedMajorEventSource {
            authority: "runtime_journal".to_string(),
            event_kind: projection.source.event_kind,
        },
        freshness: match projection.freshness {
            crate::runtime::MajorWorldEventFreshness::Current => "current",
            // Freshness is event authority, while Replay is the independent
            // feed transport state. Preserve both dimensions on the wire.
            crate::runtime::MajorWorldEventFreshness::LastKnown => "last_known",
            crate::runtime::MajorWorldEventFreshness::Stale => "stale",
            crate::runtime::MajorWorldEventFreshness::Unknown => "unknown",
            crate::runtime::MajorWorldEventFreshness::Conflict => "conflict",
            crate::runtime::MajorWorldEventFreshness::Reconnecting => "reconnecting",
            crate::runtime::MajorWorldEventFreshness::Unavailable => "unavailable",
        }
        .to_string(),
        visibility: match projection.visibility {
            crate::runtime::MajorWorldEventVisibilityPermission::Public => "public",
            crate::runtime::MajorWorldEventVisibilityPermission::Restricted => "restricted",
            crate::runtime::MajorWorldEventVisibilityPermission::Denied => "denied",
            crate::runtime::MajorWorldEventVisibilityPermission::Unknown => "unknown",
        }
        .to_string(),
        logical_time: projection.logical_time,
        causal_reference: projection
            .causal_reference
            .map(|reference| match reference {
                crate::runtime::MajorWorldEventCausalReference::Action(action_id) => {
                    protocol::WorldFeedMajorEventCausalReference::Action(action_id.to_string())
                }
                crate::runtime::MajorWorldEventCausalReference::Effect { intent_id } => {
                    protocol::WorldFeedMajorEventCausalReference::Effect { intent_id }
                }
            }),
        world_anchor: projection
            .world_anchor
            .map(|anchor| protocol::WorldFeedMajorEventAnchor {
                scope: "world".to_string(),
                entity_id: anchor.entity_id,
                position: anchor
                    .position
                    .map(|position| protocol::WorldFeedMajorEventPosition {
                        x_cm: position.x_cm,
                        y_cm: position.y_cm,
                        z_cm: position.z_cm,
                    }),
            }),
    }
}

fn snake_case(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for (index, character) in value.chars().enumerate() {
        if character.is_ascii_uppercase() {
            if index > 0 {
                output.push('_');
            }
            output.push(character.to_ascii_lowercase());
        } else {
            output.push(character);
        }
    }
    output
}

fn encode_cursor(world_id: &str, reorg_epoch: u64, last_event_seq: u64) -> String {
    let cursor = Cursor {
        world_id: world_id.to_string(),
        reorg_epoch,
        last_event_seq,
    };
    let bytes = serde_json::to_vec(&cursor).expect("serialize world feed cursor");
    format!("wf1.{}", hex::encode(bytes))
}

fn decode_cursor(value: &str) -> Result<Cursor, ()> {
    let bytes = hex::decode(value.strip_prefix("wf1.").ok_or(())?).map_err(|_| ())?;
    serde_json::from_slice(&bytes).map_err(|_| ())
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct SectorPulseSummary {
    pub sector_supply_index:
        Vec<oasis7_world_projection::peacetime_sector_pulse::SectorSupplyIndexEntryV1>,
    pub corridor_depot_plaques:
        Vec<oasis7_world_projection::peacetime_sector_pulse::CorridorDepotMilestonePlaqueV1>,
}

#[allow(dead_code)]
pub(super) fn project_peacetime_sector_pulse(
    beacons: &[oasis7_agent_api::spatial_beacon::EscrowBeaconSlot],
    current_tick: u64,
    site_to_region: &BTreeMap<String, String>,
    active_emergency_regions: &std::collections::BTreeSet<String>,
    transit_events: &[oasis7_world_projection::peacetime_sector_pulse::CorridorDepotTransitEventV1],
) -> SectorPulseSummary {
    use oasis7_world_projection::peacetime_sector_pulse::{
        aggregate_sector_supply_index_v1, derive_corridor_depot_milestone_plaques_v1,
    };
    SectorPulseSummary {
        sector_supply_index: aggregate_sector_supply_index_v1(
            beacons,
            current_tick,
            site_to_region,
            active_emergency_regions,
        ),
        corridor_depot_plaques: derive_corridor_depot_milestone_plaques_v1(transit_events),
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "world_feed_tests.rs"]
mod tests;
