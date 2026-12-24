//! Committed cognition projection reconciliation, lineage binding, and marker conflict checks.
use super::*;

pub(in super::super) fn reconcile_committed_projection(
    projection: &mut JsonValue,
) -> Result<(Vec<String>, u64), WorldError> {
    let mut parsed: CognitionProjection = serde_json::from_value(projection.clone())
        .map_err(|error| cognition_error("invalid_cognition_projection", error))?;
    let markers: Vec<WorldCommitRecordV1> = parsed
        .commit_records
        .iter()
        .filter(|marker| marker.status == "committed")
        .cloned()
        .collect();
    let mut repaired_ids = Vec::new();
    let mut repairs = 0u64;
    let mut journal_repaired = false;

    for marker in markers {
        let receipt_present = parsed.receipt_registry.iter().any(|receipt| {
            receipt.receipt_id == marker.receipt_id
                && receipt.receipt_digest == marker.receipt_digest
        });
        if !receipt_present {
            parsed.receipt_registry.push(CognitionReceiptViewV1 {
                receipt_id: marker.receipt_id.clone(),
                receipt_digest: marker.receipt_digest.clone(),
            });
            record_repair(&mut repaired_ids, "receipt_registry");
            repairs = repairs.saturating_add(1);
        }

        let idempotency_present = parsed
            .idempotency_index
            .get(&marker.envelope_idempotency_key)
            .is_some_and(|entry| {
                entry.envelope_digest == marker.envelope_digest
                    && entry.disposition == "committed"
                    && entry.receipt_id == marker.receipt_id
            });
        if !idempotency_present {
            parsed.idempotency_index.insert(
                marker.envelope_idempotency_key.clone(),
                IdempotencyProjection {
                    envelope_digest: marker.envelope_digest.clone(),
                    disposition: "committed".to_string(),
                    receipt_id: marker.receipt_id.clone(),
                },
            );
            record_repair(&mut repaired_ids, "idempotency_index");
            repairs = repairs.saturating_add(1);
        }

        let linked_present = parsed.cognition_journal.events.iter().any(|event| {
            event.kind == "WorldReceiptLinked"
                && event.envelope_idempotency_key == marker.envelope_idempotency_key
                && (event.receipt_id.as_deref() == Some(marker.receipt_id.as_str())
                    // Sparse markers are the backwards-compatible projection
                    // shape used by pre-lineage snapshots. Their link event
                    // predates receipt identity being persisted, and the
                    // validator intentionally treats that absent field as
                    // compatible. Do not synthesize a dense event during a
                    // read/repair merely because the legacy event is sparse.
                    || (event.receipt_id.is_none() && marker.agent_id.is_empty()))
        });
        if !linked_present {
            let next_seq = parsed
                .cognition_journal
                .events
                .iter()
                .map(|event| event.journal_seq)
                .max()
                .unwrap_or_default()
                .saturating_add(1);
            parsed.cognition_journal.events.push(CognitionJournalEvent {
                journal_seq: next_seq,
                kind: "WorldReceiptLinked".to_string(),
                envelope_idempotency_key: marker.envelope_idempotency_key.clone(),
                receipt_id: Some(marker.receipt_id.clone()),
                agent_id: (!marker.agent_id.is_empty()).then(|| marker.agent_id.clone()),
                agent_session_id: (!marker.agent_session_id.is_empty())
                    .then(|| marker.agent_session_id.clone()),
                agent_turn_id: (!marker.agent_turn_id.is_empty())
                    .then(|| marker.agent_turn_id.clone()),
                decision_request_id: (!marker.decision_request_id.is_empty())
                    .then(|| marker.decision_request_id.clone()),
                request_digest: (!marker.request_digest.is_empty())
                    .then(|| marker.request_digest.clone()),
                feedback_id: (!marker.feedback_id.is_empty()).then(|| marker.feedback_id.clone()),
                ..CognitionJournalEvent::default()
            });
            parsed.cognition_journal.head_seq = next_seq;
            record_repair(&mut repaired_ids, "world_receipt_link");
            repairs = repairs.saturating_add(1);
            journal_repaired = true;
        }

        let completed_present = parsed.cognition_journal.events.iter().any(|event| {
            event.kind == "CognitionTurnCompleted"
                && event.envelope_idempotency_key == marker.envelope_idempotency_key
                && (event.receipt_id.as_deref() == Some(marker.receipt_id.as_str())
                    || (event.receipt_id.is_none() && marker.agent_id.is_empty()))
                && event.status == "committed"
        });
        if !completed_present {
            let next_seq = parsed
                .cognition_journal
                .events
                .iter()
                .map(|event| event.journal_seq)
                .max()
                .unwrap_or_default()
                .saturating_add(1);
            parsed.cognition_journal.events.push(CognitionJournalEvent {
                journal_seq: next_seq,
                kind: "CognitionTurnCompleted".to_string(),
                envelope_idempotency_key: marker.envelope_idempotency_key.clone(),
                receipt_id: Some(marker.receipt_id.clone()),
                agent_id: (!marker.agent_id.is_empty()).then(|| marker.agent_id.clone()),
                agent_session_id: (!marker.agent_session_id.is_empty())
                    .then(|| marker.agent_session_id.clone()),
                agent_turn_id: (!marker.agent_turn_id.is_empty())
                    .then(|| marker.agent_turn_id.clone()),
                decision_request_id: (!marker.decision_request_id.is_empty())
                    .then(|| marker.decision_request_id.clone()),
                request_digest: (!marker.request_digest.is_empty())
                    .then(|| marker.request_digest.clone()),
                feedback_id: (!marker.feedback_id.is_empty()).then(|| marker.feedback_id.clone()),
                status: "committed".to_string(),
                ..CognitionJournalEvent::default()
            });
            parsed.cognition_journal.head_seq = next_seq;
            record_repair(&mut repaired_ids, "cognition_turn_completed");
            repairs = repairs.saturating_add(1);
            journal_repaired = true;
        }

        if let Some(derived) = RuntimeReceiptLineageV1::from_durable_commit_record(&marker) {
            if let Some(existing) = parsed
                .receipt_lineage_registry
                .iter()
                .find(|lineage| lineage.receipt_id == marker.receipt_id)
            {
                if existing != &derived {
                    return Err(cognition_validation("receipt_lineage_binding_mismatch"));
                }
            } else {
                parsed.receipt_lineage_registry.push(derived);
                record_repair(&mut repaired_ids, "receipt_lineage_registry");
                repairs = repairs.saturating_add(1);
            }
        }
    }

    if repairs > 0 {
        // Registry/idempotency repairs are projection-only recovery. The
        // journal is the durable event source and must remain byte-for-byte
        // stable unless recovery actually appends a missing lifecycle event.
        if journal_repaired {
            refresh_cognition_journal(&mut parsed.cognition_journal);
            *projection = serde_json::to_value(parsed).map_err(WorldError::from)?;
        } else {
            let object = projection
                .as_object_mut()
                .ok_or_else(|| cognition_validation("cognition_projection_not_object"))?;
            object.insert(
                "receipt_registry".to_string(),
                serde_json::to_value(parsed.receipt_registry).map_err(WorldError::from)?,
            );
            object.insert(
                "idempotency_index".to_string(),
                serde_json::to_value(parsed.idempotency_index).map_err(WorldError::from)?,
            );
            object.insert(
                "receipt_lineage_registry".to_string(),
                serde_json::to_value(parsed.receipt_lineage_registry).map_err(WorldError::from)?,
            );
        }
    }
    Ok((repaired_ids, repairs))
}

pub(in super::super) fn stale_base_error() -> WorldError {
    WorldError::DistributedValidationFailed {
        reason: "stale_base".to_string(),
    }
}

fn refresh_cognition_journal(journal: &mut CognitionJournalProjection) {
    let mut previous_event_digest = String::new();
    for event in &mut journal.events {
        if event.schema_version.is_empty() {
            event.schema_version = "cognition-journal-event.v1".to_string();
        }
        if event.event_kind.is_empty() {
            event.event_kind = event.kind.clone();
        }
        if event.kind.is_empty() {
            event.kind = event.event_kind.clone();
        }
        if event.world_id.is_empty() {
            event.world_id = "unbound".to_string();
        }
        if event.branch_id.is_empty() {
            event.branch_id = "main".to_string();
        }
        if event.finality_status.is_empty() {
            event.finality_status = "pending".to_string();
        }
        if event.status.is_empty() {
            event.status = event
                .extra
                .get("status")
                .and_then(JsonValue::as_str)
                .unwrap_or("pending")
                .to_string();
        }
        if event.payload_digest.is_empty() {
            let payload = cognition_event_payload_projection(
                &serde_json::to_value(&*event).unwrap_or(JsonValue::Null),
            );
            event.payload_digest =
                cognition_digest_v1("oasis7.cognition.event-payload.v1", &payload);
        }
        if event.parent_event_digest.is_empty() && event.journal_seq > 1 {
            event.parent_event_digest = previous_event_digest.clone();
        }
        event.event_digest = None;
        let unsigned = serde_json::to_value(&*event).unwrap_or(JsonValue::Null);
        let digest = cognition_digest_v1("oasis7.cognition.event.v1", &unsigned);
        event.event_digest = Some(digest.clone());
        previous_event_digest = digest;
    }
    journal.head_seq = journal.head_seq.max(
        journal
            .events
            .iter()
            .map(|event| event.journal_seq)
            .max()
            .unwrap_or_default(),
    );
    let events = serde_json::to_value(&journal.events).unwrap_or(JsonValue::Array(Vec::new()));
    journal.head_digest = cognition_digest_v1(
        "oasis7.cognition.journal-head.v1",
        &json!({"head_seq": journal.head_seq, "events": events}),
    );
}

pub(in super::super) fn record_repair(repaired_ids: &mut Vec<String>, id: &str) {
    if !repaired_ids.iter().any(|existing| existing == id) {
        repaired_ids.push(id.to_string());
    }
}

pub(in super::super) fn validate_lineage_binding(
    projection: &CognitionProjection,
    marker: &WorldCommitRecordV1,
    lineage: &RuntimeReceiptLineageV1,
) -> Result<(), WorldError> {
    if marker.receipt_digest != lineage.receipt_digest
        || marker.envelope_digest != lineage.envelope_digest
        || marker.action_id != lineage.action_id
        || !projection.receipt_registry.iter().any(|receipt| {
            receipt.receipt_id == marker.receipt_id
                && receipt.receipt_digest == marker.receipt_digest
        })
        || !projection
            .idempotency_index
            .get(&marker.envelope_idempotency_key)
            .is_some_and(|entry| {
                entry.envelope_digest == marker.envelope_digest
                    && entry.disposition == "committed"
                    && entry.receipt_id == marker.receipt_id
            })
        || !projection.cognition_journal.events.iter().any(|event| {
            event.kind == "WorldReceiptLinked"
                && event.envelope_idempotency_key == marker.envelope_idempotency_key
                && event
                    .receipt_id
                    .as_deref()
                    .is_none_or(|receipt_id| receipt_id == marker.receipt_id)
                && event
                    .agent_id
                    .as_deref()
                    .is_none_or(|agent_id| agent_id == lineage.agent_id)
                && event
                    .agent_session_id
                    .as_deref()
                    .is_none_or(|session_id| session_id == lineage.agent_session_id)
                && event
                    .agent_turn_id
                    .as_deref()
                    .is_none_or(|turn_id| turn_id == lineage.agent_turn_id)
                && event
                    .decision_request_id
                    .as_deref()
                    .is_none_or(|request_id| request_id == lineage.decision_request_id)
                && event
                    .request_digest
                    .as_deref()
                    .is_none_or(|request_digest| request_digest == lineage.request_digest)
                && event
                    .feedback_id
                    .as_deref()
                    .is_none_or(|feedback_id| feedback_id == lineage.feedback_id)
        })
    {
        return Err(cognition_validation("receipt_lineage_binding_mismatch"));
    }
    if !marker.agent_id.is_empty()
        && (marker.agent_id != lineage.agent_id
            || marker.agent_session_id != lineage.agent_session_id
            || marker.agent_turn_id != lineage.agent_turn_id
            || marker.decision_request_id != lineage.decision_request_id
            || marker.request_digest != lineage.request_digest
            || marker.feedback_id != lineage.feedback_id)
    {
        return Err(cognition_validation("receipt_lineage_binding_mismatch"));
    }
    if !marker.agent_id.is_empty()
        && !projection.cognition_journal.events.iter().any(|event| {
            event.kind == "WorldReceiptLinked"
                && event.envelope_idempotency_key == marker.envelope_idempotency_key
                && event.receipt_id.as_deref() == Some(marker.receipt_id.as_str())
                && event.agent_id.as_deref() == Some(marker.agent_id.as_str())
                && event.agent_session_id.as_deref() == Some(marker.agent_session_id.as_str())
                && event.agent_turn_id.as_deref() == Some(marker.agent_turn_id.as_str())
                && event.decision_request_id.as_deref() == Some(marker.decision_request_id.as_str())
                && event.request_digest.as_deref() == Some(marker.request_digest.as_str())
                && event.feedback_id.as_deref() == Some(marker.feedback_id.as_str())
        })
    {
        return Err(cognition_validation("receipt_lineage_binding_mismatch"));
    }
    Ok(())
}

pub(in super::super) fn select_commit_record(
    records: &[WorldCommitRecordV1],
) -> Option<&WorldCommitRecordV1> {
    records
        .iter()
        .max_by_key(|record| (record.cognition_journal_seq, record.commit_id.as_str()))
}

#[path = "cognition_commit_marker.rs"]
mod marker;
pub(in super::super) use marker::validate_marker;
#[path = "cognition_committed_receipts.rs"]
#[allow(dead_code)] // dark: #8600, retained wake evidence will consume this source.
mod committed_receipts;

pub(in super::super) fn marker_root_conflict(
    marker: &WorldCommitRecordV1,
    root: &WorldRootViewV1,
) -> bool {
    if root.world_id != marker.world_id || root.branch_id != marker.branch_id {
        return true;
    }
    // A committed marker is historical evidence after a later ordinary World
    // tick. The current root is intentionally different from the marker's
    // staged root in that case; `committed_marker_history_conflict` verifies
    // the durable receipt-link boundary for this historical branch.
    if marker.status == "committed" && root.logical_tick > marker.parent_tick {
        return false;
    }
    let parent = root.state_root == marker.parent_world_hash
        && root.logical_tick == marker.parent_tick
        && root.commit_id.is_none();
    let next = root.state_root == marker.staged_state_root
        && root.logical_tick == marker.parent_tick.saturating_add(1)
        && root.commit_id.as_deref() == Some(marker.commit_id.as_str());
    let stable = marker.status == "committed"
        && root.state_root == marker.staged_state_root
        && root.logical_tick == marker.parent_tick
        && root.commit_id.as_deref() == Some(marker.commit_id.as_str());
    !parent && !next && !stable
}

/// Verify that a committed marker has a durable receipt-link boundary. Once a
/// later ordinary tick advances the World root, the marker remains valid as
/// historical evidence only when this canonical link still proves its parent
/// and committed state roots. Older projections lack the optional boundary
/// fields; their receipt/link identity remains the compatibility proof.
pub(in super::super) fn committed_marker_history_conflict(
    projection: &JsonValue,
    marker: &WorldCommitRecordV1,
    current_tick: u64,
) -> bool {
    if marker.status != "committed" || current_tick <= marker.parent_tick {
        return false;
    }
    let Some(events) = projection
        .get("cognition_journal")
        .and_then(|journal| journal.get("events"))
        .and_then(JsonValue::as_array)
    else {
        return true;
    };
    let Some(link) = events.iter().find(|event| {
        event.get("event_kind").and_then(JsonValue::as_str) == Some("WorldReceiptLinked")
            && event
                .get("envelope_idempotency_key")
                .and_then(JsonValue::as_str)
                == Some(marker.envelope_idempotency_key.as_str())
            && event.get("receipt_id").and_then(JsonValue::as_str)
                == Some(marker.receipt_id.as_str())
    }) else {
        return true;
    };
    let optional_matches =
        |field: &str, expected: &JsonValue| link.get(field).is_none_or(|value| value == expected);
    !optional_matches("commit_id", &json!(marker.commit_id))
        || !optional_matches("parent_tick", &json!(marker.parent_tick))
        || !optional_matches("parent_world_hash", &json!(marker.parent_world_hash))
        || !optional_matches("staged_state_root", &json!(marker.staged_state_root))
}

pub(in super::super) fn visible_root_conflict(
    marker: &WorldCommitRecordV1,
    visible: &WorldRootViewV1,
    trusted_state_root: &str,
    trusted_tick: u64,
) -> bool {
    visible.world_id != marker.world_id
        || visible.branch_id != marker.branch_id
        || visible.state_root != trusted_state_root
        || visible.logical_tick != trusted_tick
        || visible.head_status != "canonical"
        || (marker.status == "committed"
            && visible.commit_id.as_deref() != Some(marker.commit_id.as_str()))
}

pub(in super::super) fn has_receipt_conflict(
    receipts: &[CognitionReceiptViewV1],
    marker: &WorldCommitRecordV1,
) -> bool {
    receipts.iter().any(|receipt| {
        receipt.receipt_id == marker.receipt_id && receipt.receipt_digest != marker.receipt_digest
    })
}

pub(in super::super) fn has_idempotency_conflict(
    index: &BTreeMap<String, IdempotencyProjection>,
    marker: &WorldCommitRecordV1,
) -> bool {
    index
        .get(&marker.envelope_idempotency_key)
        .is_some_and(|entry| {
            entry.envelope_digest != marker.envelope_digest
                || (entry.disposition == "committed" && entry.receipt_id != marker.receipt_id)
        })
}

fn canonical_cognition_digest(value: &str) -> bool {
    let Some(hex) = value.strip_prefix("blake3:") else {
        return false;
    };
    hex.len() == 64
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}
