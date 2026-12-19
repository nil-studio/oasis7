use super::*;
use oasis7_runtime::{WorldEvent, WorldEventBody};

/// Bind logical World capability counters inside the formal audience leaf.
pub fn from_formal_committed_world(
    world: &World,
    agent: Option<&str>,
    reader: &str,
) -> Result<WorldServiceProjection, String> {
    let mut projection = committed_fields(world, agent, reader)?;
    let (header, start) = super::super::formal_projection_header::committed_header(world)?;
    projection.events = visible_events_from(world, start, agent);
    projection.formal_commit_header = Some(header);
    Ok(projection)
}

/// Pure formatting after audience authorization. Shared by response reads
/// and formal commit commitments so they cannot drift to different views.
pub fn from_committed_world(
    world: &World,
    agent: Option<&str>,
    reader: &str,
) -> Result<WorldServiceProjection, String> {
    let mut projection = committed_fields(world, agent, reader)?;
    projection.events = visible_events_from(world, 0, agent);
    Ok(projection)
}

// Defer event collection until the stream's retained window is known.
fn committed_fields(
    world: &World,
    agent: Option<&str>,
    reader: &str,
) -> Result<WorldServiceProjection, String> {
    let mut projection = from_authenticated_world(world, agent, reader)?;
    if let Some(agent) = agent {
        projection.agent_context =
            oasis7_runtime::World::optional_canonical_agent_service_context(world, agent)?;
        projection.cognition_leases = world
            .cognition_economy()
            .map_err(|e| format!("{e:?}"))?
            .leases
            .into_values()
            .filter(|lease| lease.agent_id == agent)
            .collect();
        projection.continuations = oasis7_world_projection::codec::decode_cognition_continuations(
            world.cognition_continuations(),
        )
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|continuation| continuation.agent_id == agent)
        .collect();
        projection.scheduler_wakes = world
            .cognition_in_flight_wakes()
            .map_err(|e| format!("{e:?}"))?
            .into_iter()
            .filter(|wake| wake.agent_id == agent)
            .collect();
        // Borrow the shared DATA directly so continuation and context fields
        // remain disjoint; DerefMut on the adapter would borrow the whole wrapper.
        let projection_data = projection.data_mut();
        for continuation in &projection_data.continuations {
            if let Some(context) = world.service_continuation_context(&continuation.continuation_id)
            {
                projection_data.continuation_contexts.insert(
                    continuation.continuation_id.clone(),
                    oasis7_world_projection::codec::decode_continuation_context(context)
                        .map_err(|e| e.to_string())?,
                );
            }
        }
    }
    Ok(projection)
}

fn visible_events_from(world: &World, start: usize, agent: Option<&str>) -> Vec<WorldEvent> {
    world
        .journal()
        .events
        .iter()
        .skip(start)
        .filter(|event| match &event.body {
            WorldEventBody::Domain(domain) => {
                agent.is_some_and(|agent| domain.agent_id() == Some(agent))
            }
            _ => false,
        })
        .cloned()
        .collect()
}
