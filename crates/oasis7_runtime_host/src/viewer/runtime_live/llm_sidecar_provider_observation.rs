//! Stable provider-facing observation normalization and bounded Runtime event summaries.
use super::*;

pub(super) use crate::hosted_service_cognition_primitives::runtime_live_provider_observation_from_observation as provider_observation_from_runtime_observation;

pub(super) fn recent_runtime_event_summaries(world: &RuntimeWorld) -> Vec<String> {
    let mut recent = world
        .journal()
        .events
        .iter()
        .rev()
        .take(8)
        .collect::<Vec<_>>();
    recent.reverse();
    recent
        .into_iter()
        .map(|event| {
            let body = serde_json::to_string(&event.body)
                .unwrap_or_else(|_| "<runtime event body unavailable>".to_string());
            format!(
                "runtime_event_id={} time={} body={body}",
                event.id, event.time
            )
        })
        .collect()
}
