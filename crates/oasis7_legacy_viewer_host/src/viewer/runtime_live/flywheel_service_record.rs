//! Host projection helper for fact-derived agent service record badges and
//! `(agent_id, owner_generation)` `owner_private` custom callsign isolation.

use oasis7_runtime::DomainEvent;
use oasis7_world_state::WorldState;
use oasis7_world_state::agent_service_record::{
    ServiceBadgeReplayContextV1, derive_service_badges_from_domain_events,
};

/// Build a read-only `AgentServiceRecordViewV1` JSON payload for the target agent.
///
/// Enforces strict `owner_private` callsign isolation: `visible_custom_callsign`
/// is emitted only when `own == true` and the caller matches the live
/// `(owner_id, owner_generation)` record in `WorldState`.
pub(super) fn build_agent_service_record_view(
    runtime_state: &WorldState,
    agent_id: Option<&str>,
    player_id: Option<&str>,
    own: bool,
    retained_domain_events: &[(u64, DomainEvent)],
) -> Option<serde_json::Value> {
    let aid = agent_id?.trim();
    if aid.is_empty() {
        return None;
    }
    let canonical_label = format!("Agent {aid}");
    let mut view = runtime_state.project_agent_service_record_for_audience(
        aid,
        &canonical_label,
        player_id,
        own,
    );
    if !own {
        view.visible_custom_callsign = None;
    }
    if view.badge_state.is_empty() && !retained_domain_events.is_empty() {
        let paired: Vec<(DomainEvent, ServiceBadgeReplayContextV1)> = retained_domain_events
            .iter()
            .map(|(seq, ev)| {
                (
                    ev.clone(),
                    ServiceBadgeReplayContextV1 {
                        tick: *seq,
                        ..ServiceBadgeReplayContextV1::default()
                    },
                )
            })
            .collect();
        let derived = derive_service_badges_from_domain_events(aid, &paired);
        if !derived.is_empty() {
            view.badges = derived.to_badges();
            view.badge_state = derived;
        }
    }
    serde_json::to_value(view).ok()
}
