//! Shared native Event wire fixture for signed Journal and lifecycle tests.
pub(super) fn event(
    kind: &str,
    seq: u64,
    attempt: u64,
    parent: &str,
    keys: [&str; 5],
) -> serde_json::Value {
    let mut value = serde_json::json!({"schema_version":"cognition-journal-event.v1","journal_seq":seq,"parent_event_digest":parent,"event_kind":kind,"kind":kind,"world_id":"world","branch_id":"branch","finality_epoch":0,"finality_block_hash":null,"finality_status":"pending","reorg_epoch":0,"logical_tick":seq,"retry_seq":0,"transport_attempt":attempt,"status":"done","response_digest":null,"envelope_digest":null,"causal_refs":[]});
    for (name,value_key) in oasis7_world_incremental::incremental_cognition_history_lifecycle::COGNITION_LIFECYCLE_KEY_FIELDS_V1.into_iter().zip(keys){value[name]=value_key.into();}
    let mut payload = value.clone();
    for name in [
        "journal_seq",
        "parent_event_digest",
        "payload_digest",
        "event_digest",
    ] {
        payload.as_object_mut().unwrap().remove(name);
    }
    value["payload_digest"] = oasis7_world_state::cognition_recovery::cognition_digest_v1(
        "oasis7.cognition.event-payload.v1",
        &payload,
    )
    .into();
    value["event_digest"] = oasis7_world_state::cognition_recovery::cognition_digest_v1(
        "oasis7.cognition.event.v1",
        &value,
    )
    .into();
    value
}
