use crate::runtime::{FactoryProductionFailureDispositionV1, FactoryState, WorldState};
pub(super) use oasis7_world_state::gameplay_capability::current_repeat_count;
use oasis7_world_state::gameplay_capability::{GameplayCapabilityQuery, GameplaySubject};

pub(super) fn query(
    state: &WorldState,
    owner: Option<&str>,
    personal: bool,
) -> GameplayCapabilityQuery {
    state.gameplay_capability_query(
        GameplaySubject::resolve(owner, personal),
        "current_industrial_capability",
    )
}

pub(super) fn primary_factory<'a>(
    state: &'a WorldState,
    query: &GameplayCapabilityQuery,
) -> Option<&'a FactoryState> {
    match query.subject {
        GameplaySubject::Spectator => {
            super::super::gameplay_snapshot_helpers::primary_factory_for_player_gameplay(state)
        }
        _ => query
            .primary_factory_id
            .as_ref()
            .and_then(|id| state.factories.get(id)),
    }
}

fn is_fresh_factory_production_failure_disposition(
    state: &WorldState,
    factory: &FactoryState,
    disposition: &FactoryProductionFailureDispositionV1,
) -> bool {
    let production = &factory.production;
    // The durable disposition and the factory's current blocker record are
    // the freshness authority. A sibling recipe can complete after this
    // product-validation loss and transition the aggregate status to Idle
    // without clearing the still-current consumed/lost inputs. Do not hide
    // that recovery card merely because the aggregate status changed.
    // `active_jobs` is an aggregate across recipe slots and may include an
    // unrelated sibling that is still running. The failed job's own identity
    // and absence from pending jobs remain the freshness checks below.
    production.current_job_id.is_none()
        && production.current_recipe_id.is_none()
        && production
            .current_blocker_action_id
            .is_none_or(|action_id| action_id == disposition.action_id)
        && production.current_blocker_kind.as_deref() == Some(disposition.blocker_kind.as_str())
        && production.current_blocker_detail.as_deref() == Some(disposition.blocker_detail.as_str())
        && !state
            .pending_recipe_jobs
            .contains_key(&disposition.action_id)
}
pub(super) fn latest_fresh_requester_failure_disposition<'a>(
    state: &'a WorldState,
    requester_agent_id: &str,
) -> Option<&'a FactoryProductionFailureDispositionV1> {
    state
        .factory_production_failure_dispositions
        .iter()
        .rev()
        .find_map(|(_, disposition)| {
            let factory = state.factories.get(disposition.factory_id.as_str())?;
            (disposition.requester_agent_id == requester_agent_id
                && factory.builder_agent_id == requester_agent_id
                && is_fresh_factory_production_failure_disposition(state, factory, disposition))
            .then_some(disposition)
        })
}
