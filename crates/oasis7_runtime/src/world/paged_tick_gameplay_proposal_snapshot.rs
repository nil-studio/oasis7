//! Fund the original gameplay electorate at the current Tick clock.
use super::{TickFrame, agents::pay_lookup, build_factory::MapGrowth};
use crate::{WorldState, world::paged_actions::PagedActionError};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{
    MemoryClass, MemoryReservation, ReservedValue, requested_btree_bytes,
};
use oasis7_world_state::{
    control_page_cbor::ControlPageContext, gameplay_state::GovernanceVoteWeightSnapshotState,
};
use std::{collections::BTreeMap, mem::size_of};

type Electorate = BTreeMap<String, GovernanceVoteWeightSnapshotState>;

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600 supplies the detached electorate to the native proposal bank.
    pub(super) fn prepare_gameplay_electorate(
        &self,
        maximum: usize,
    ) -> Result<ReservedValue<Electorate>, PagedActionError> {
        self.prepare_gameplay_electorate_using(maximum, |electorate, fee, _| {
            Ok(fee.retain(electorate))
        })
    }

    pub(super) fn prepare_gameplay_electorate_using<T>(
        &self,
        maximum: usize,
        finish: impl FnOnce(
            Electorate,
            MemoryReservation,
            &mut ControlPageContext<'_, C>,
        ) -> Result<T, PagedActionError>,
    ) -> Result<T, PagedActionError> {
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            if maximum < size_of::<Electorate>() {
                return Err(invalid());
            }
            let base = &self.base.state;
            let mut electorate = BTreeMap::new();
            let mut strings = ctx
                .memory_budget()
                .reserve(size_of::<Electorate>(), MemoryClass::Ordinary)?;
            let mut nodes = None;
            let mut include = |id: &str, ctx: &mut ControlPageContext<'_, C>| {
                pay_lookup(electorate.len(), id, ctx)?;
                if electorate.contains_key(id) {
                    return Ok(());
                }
                pay_lookup(base.governance_identity_profiles.len(), id, ctx)?;
                let profile = base.governance_identity_profiles.get(id);
                // A configured profile may take the full integer square-root path.
                ctx.charge_work(if profile.is_some() { 40 } else { 1 }, id.len() as u64)?;
                let reputation = self.contracts.current_reputation(id, ctx)?;
                let count = electorate.len().checked_add(1).ok_or_else(invalid)?;
                let bytes =
                    requested_btree_bytes::<String, GovernanceVoteWeightSnapshotState>(count)
                        .ok_or_else(invalid)?;
                let id_bytes = id.len().checked_mul(2).ok_or_else(invalid)?;
                let total = strings
                    .bytes()
                    .checked_add(id_bytes)
                    .and_then(|value| value.checked_add(bytes))
                    .ok_or_else(invalid)?;
                if total > maximum {
                    return Err(invalid());
                }
                let growth = MapGrowth::prepare::<String, GovernanceVoteWeightSnapshotState, _>(
                    count,
                    nodes.as_ref(),
                    ctx,
                )?;
                let mut keys = ctx
                    .memory_budget()
                    .reserve(id_bytes, MemoryClass::Ordinary)?;
                strings.merge(&mut keys).map_err(|_| invalid())?;
                growth.apply(&mut nodes);
                pay_lookup(electorate.len(), id, ctx)?;
                let weight = WorldState::governance_identity_snapshot(
                    id,
                    reputation,
                    profile,
                    self.clock.time(),
                );
                electorate.insert(id.to_owned(), weight);
                Ok(())
            };
            for id in base.agents.keys() {
                include(id, ctx)?;
            }
            self.agents
                .visit_registered_actors(ctx, |id, _, ctx| include(id, ctx))?;
            if let Some(mut nodes) = nodes {
                strings.merge(&mut nodes).map_err(|_| invalid())?;
            }
            finish(electorate, strings, ctx)
        })
    }
}

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("tick Gameplay electorate capacity")
}

#[cfg(test)]
mod tests {
    use super::super::build_factory::tests::with_frame;
    use crate::{Action, AgentCell, CausedBy, World, WorldEventBody, agent_state::AgentState};
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_world_state::gameplay_state::{
        GovernanceIdentityProfileState, GovernanceIdentityStatus,
    };

    #[test]
    fn paid_electorate_matches_hot_weights_and_prior_actor_registration() {
        const MAX: usize = 8 << 20;
        let mut source = World::new();
        let pos = GeoPos::new(1, 2, 3);
        for (id, stake_locked, warmup_until_tick, status) in [
            ("ready", u64::MAX, 1, GovernanceIdentityStatus::Active),
            ("warming", 49, 2, GovernanceIdentityStatus::Active),
            ("frozen", 49, 0, GovernanceIdentityStatus::Frozen),
        ] {
            source
                .state
                .agents
                .insert(id.into(), AgentCell::new(AgentState::new(id, pos), 0));
            source.state.reputation_scores.insert(id.into(), 22);
            source.state.governance_identity_profiles.insert(
                id.into(),
                GovernanceIdentityProfileState {
                    agent_id: id.into(),
                    stake_locked,
                    warmup_until_tick,
                    status,
                    ..Default::default()
                },
            );
        }
        source.submit_action(Action::RegisterAgent {
            agent_id: "new".into(),
            pos,
        });
        let mut hot = source.clone();

        with_frame(
            source,
            || false,
            |frame, memory| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                hot.state.time = frame.clock.time();
                let event = hot.action_to_event(&front.original).unwrap();
                hot.preflight_domain_event(&event).unwrap();
                let registration = frame
                    .prepare_actor(&front, None, &[], MAX)
                    .unwrap()
                    .unwrap();
                let body = frame.contribute_actor_fields(registration, MAX).unwrap();
                assert_eq!(event, WorldEventBody::Domain(body.value().clone()));
                hot.append_event(event, Some(CausedBy::Action(front.original.id)))
                    .unwrap();
                let expected = hot
                    .state
                    .agents
                    .keys()
                    .map(|id| {
                        (
                            id.clone(),
                            hot.state
                                .governance_identity_snapshot_for_agent(id, hot.state.time),
                        )
                    })
                    .collect();
                let actual = frame.prepare_gameplay_electorate(MAX).unwrap();
                assert!(actual.uses_budget(memory));
                assert_eq!(&*actual, &expected);
                assert_eq!(actual["ready"].vote_weight_cap, 100);
                assert_eq!(actual["warming"].vote_weight_cap, 0);
                assert_eq!(actual["frozen"].vote_weight_cap, 0);
                assert_eq!(actual["new"].vote_weight_cap, 100);
                assert!(frame.prepare_gameplay_electorate(1).is_err());
            },
        );
    }
}
