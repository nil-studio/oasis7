//! Shared journal and state checks for every private expiry delivery.
pub(super) fn replay_tail(mut replay: crate::World, published: &crate::World) {
    let start = replay.journal.events.len();
    let suffix = &published.journal.events[start..];
    assert_eq!(suffix.len(), 2);
    replay.journal.events.extend_from_slice(suffix);
    replay.replay_from(start).unwrap();
    assert_eq!(replay.journal.events, published.journal.events);
    assert_eq!(replay.next_event_id, published.next_event_id);
    assert_eq!(replay.next_event_id_era, published.next_event_id_era);
    assert_eq!(
        replay.state.economic_contracts,
        published.state.economic_contracts
    );
    assert_eq!(
        replay.state.reputation_scores,
        published.state.reputation_scores
    );
    assert_eq!(
        replay.current_state_root_hash().unwrap(),
        published.current_state_root_hash().unwrap()
    );
}
