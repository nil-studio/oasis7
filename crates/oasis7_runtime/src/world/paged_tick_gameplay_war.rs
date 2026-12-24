//! Prepare the original due war settlement from bounded ordinary Tick reads.
use super::{
    TickFrame,
    agents::{AgentRows, pay_lookup},
    economic_contracts::ContractRows,
    gameplay_war_publication::WarRows,
    war_declarations::WarDeclarations,
};
use crate::world::{
    paged_actions::PagedActionError,
    paid_diagnostic,
    war_settlement::{self, Summary, WarScores, WarSpoils},
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_world_state::{
    control_page_cbor::{ControlPageContext, DomainEventParts, OwnedTickDomainEvent},
    gameplay_state::{WarParticipantOutcome, WarState},
    state::CommandAgentResourceUpdate,
};
use std::{collections::BTreeMap, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;
const PREPARATION: &str = "paid Tick war settlement capacity";

fn invalid() -> PagedActionError {
    PagedActionError::Invalid(PREPARATION)
}

struct Member<'a> {
    id: &'a str,
    winning: bool,
}

struct Stocks<'a> {
    latest: Option<&'a BTreeMap<String, CommandAgentResourceUpdate>>,
    actors: &'a AgentRows<'a>,
}

impl Stocks<'_> {
    fn available<C: FnMut() -> bool>(
        &self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(i64, i64)> {
        if let Some(stocks) = self.latest {
            pay_lookup(stocks.len(), id, ctx)?;
            if let Some(row) = stocks.get(id) {
                ctx.charge_work(8, (4 * size_of::<(ResourceKind, i64)>()) as u64)?;
                return Ok((
                    row.resources.get(ResourceKind::Electricity),
                    row.resources.get(ResourceKind::Data),
                ));
            }
        }
        Ok((
            self.actors
                .latest_actor_stock(id, ResourceKind::Electricity, ctx)?
                .unwrap_or_default(),
            self.actors
                .latest_actor_stock(id, ResourceKind::Data, ctx)?
                .unwrap_or_default(),
        ))
    }
}

fn next_due<'a, C: FnMut() -> bool>(
    base: &'a crate::WorldState,
    declarations: &'a WarDeclarations,
    settled: &WarRows,
    now: u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<&'a WarState>> {
    let mut first: Option<(&str, &WarState)> = None;
    declarations.visit(base, ctx, |key, war, ctx| {
        ctx.charge_work(2, 0)?;
        if war_settlement::due(war, now) && !settled.is_settled(key, ctx)? {
            if let Some((previous_key, previous)) = first {
                ctx.charge_work(
                    2,
                    (war.war_id.len().min(previous.war_id.len()) as u64)
                        .saturating_add(key.len().min(previous_key.len()) as u64),
                )?;
                if (war.war_id.as_str(), key) >= (previous.war_id.as_str(), previous_key) {
                    return Ok(false);
                }
            }
            first = Some((key, war));
        }
        Ok(false)
    })?;
    Ok(first.map(|(_, war)| war))
}

fn reputation<C: FnMut() -> bool>(
    members: &[String],
    contracts: &ContractRows<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<i64> {
    let mut total = 0;
    for member in members {
        total += contracts.current_reputation(member, ctx)?;
    }
    Ok(total)
}

fn members<'a, C: FnMut() -> bool>(
    teams: [(&'a [String], bool); 2],
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(
    Vec<Member<'a>>,
    oasis7_proto::memory_budget::MemoryReservation,
)> {
    let count = teams[0]
        .0
        .len()
        .checked_add(teams[1].0.len())
        .ok_or_else(invalid)?;
    let mut bytes = count
        .checked_mul(size_of::<Member<'a>>() + size_of::<WarParticipantOutcome>())
        .ok_or_else(invalid)?;
    let mut longest = 0;
    for (members, _) in teams {
        for member in members {
            ctx.charge_work(1, member.len() as u64)?;
            bytes = bytes.checked_add(member.len()).ok_or_else(invalid)?;
            longest = longest.max(member.len());
        }
    }
    if bytes > maximum {
        return Err(invalid());
    }
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let mut roster = Vec::with_capacity(count);
    if roster.capacity() != count {
        return Err(invalid());
    }
    for (members, winning) in teams {
        ctx.charge_work(members.len() as u64, 0)?;
        roster.extend(members.iter().map(|id| Member { id, winning }));
    }
    let levels = usize::BITS - count.max(1).leading_zeros();
    let work = count
        .checked_mul(32 * levels as usize + 128)
        .ok_or_else(invalid)?;
    let sort_bytes = work
        .checked_mul(longest + size_of::<Member<'a>>())
        .ok_or_else(invalid)?;
    ctx.charge_work(work as u64, sort_bytes as u64)?;
    roster.sort_unstable_by(|left, right| {
        left.id.cmp(right.id).then(left.winning.cmp(&right.winning))
    });
    ctx.charge_work(0, 0)?;
    Ok((roster, fee))
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn prepare_due_war(&self, maximum: usize) -> Result<Option<OwnedTickDomainEvent>> {
        let stage = self
            .commands
            .stage
            .as_ref()
            .map(|stage| stage.indexed_state_root_fields(self.control))
            .transpose()?;
        let stocks = Stocks {
            latest: stage.as_ref().map(|fields| fields.agent_resources),
            actors: &self.agents,
        };
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let state = &self.base.state;
            let Some(war) = next_due(
                state,
                &self.war_declarations,
                &self.wars,
                self.clock.time(),
                ctx,
            )?
            else {
                return Ok(None);
            };
            let mut alliance = |id: &str| -> Result<&[String]> {
                Ok(self
                    .alliances
                    .get(id, ctx)?
                    .map_or(&[], |row| row.members.as_slice()))
            };
            let aggressor = alliance(&war.aggressor_alliance_id)?;
            let defender = alliance(&war.defender_alliance_id)?;
            let scores = WarScores::new(
                (
                    aggressor.len(),
                    reputation(aggressor, &self.contracts, ctx)?,
                ),
                (defender.len(), reputation(defender, &self.contracts, ctx)?),
                war.intensity,
            );
            let (winner, loser, winning_id, losing_id) = if scores.aggressor_wins() {
                (
                    aggressor,
                    defender,
                    &war.aggressor_alliance_id,
                    &war.defender_alliance_id,
                )
            } else {
                (
                    defender,
                    aggressor,
                    &war.defender_alliance_id,
                    &war.aggressor_alliance_id,
                )
            };
            let (roster, _fee) = members([(winner, true), (loser, false)], maximum, ctx)?;
            let mut spoils = WarSpoils::new(war.intensity);
            for member in loser {
                let (electricity, data) = stocks.available(member, ctx)?;
                spoils.record_loss(electricity, data);
            }
            spoils.split(winner.len());

            let mut outcomes = Vec::with_capacity(roster.len());
            if outcomes.capacity() != roster.len() {
                return Err(invalid());
            }
            for member in roster {
                ctx.charge_work(1, member.id.len() as u64)?;
                let [electricity_delta, data_delta, reputation_delta] = if member.winning {
                    spoils.next_gain()
                } else {
                    let (electricity, data) = stocks.available(member.id, ctx)?;
                    spoils.loss(electricity, data)
                };
                outcomes.push(WarParticipantOutcome {
                    agent_id: member.id.to_owned(),
                    electricity_delta,
                    data_delta,
                    reputation_delta,
                });
            }
            let (summary, _summary_fee) = paid_diagnostic::prepare(
                format_args!("{}", Summary(&scores, outcomes.len())),
                0,
                maximum,
                PREPARATION,
                ctx,
            )?;
            Ok(Some(ctx.construct_tick_domain_event_body(
                DomainEventParts::WarConcluded {
                    war_id: &war.war_id,
                    winner_alliance_id: winning_id,
                    loser_alliance_id: losing_id,
                    aggressor_score: scores.aggressor,
                    defender_score: scores.defender,
                    summary: &summary,
                    participant_outcomes: &outcomes,
                },
                maximum,
            )?))
        })
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
mod tests {
    use super::super::build_factory::tests::with_frame;
    use super::ResourceKind;
    use crate::{AgentCell, DomainEvent, World, WorldEventBody, agent_state::AgentState};
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_world_state::gameplay_state::AllianceState;

    fn prepared_world() -> World {
        let mut source = World::new();
        for id in ["a", "b", "y", "z"] {
            source.state.agents.insert(
                id.into(),
                AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
            );
        }
        for (id, members) in [("aggressor", ["b", "a"]), ("defender", ["z", "y"])] {
            source.state.alliances.insert(
                id.into(),
                AllianceState {
                    alliance_id: id.into(),
                    members: members.map(str::to_owned).to_vec(),
                    charter: String::new(),
                    formed_by_agent_id: members[0].into(),
                    formed_at: 0,
                },
            );
        }
        source.state.reputation_scores.insert("y".into(), 10);
        source
            .set_agent_resource_balance("y", ResourceKind::Electricity, 1)
            .unwrap();
        source
            .set_agent_resource_balance("z", ResourceKind::Electricity, 6)
            .unwrap();
        source
            .set_agent_resource_balance("y", ResourceKind::Data, 2)
            .unwrap();
        source
            .set_agent_resource_balance("z", ResourceKind::Data, 0)
            .unwrap();
        source
            .state
            .apply_domain_event(
                &DomainEvent::WarDeclared {
                    initiator_agent_id: "a".into(),
                    war_id: "war-b".into(),
                    aggressor_alliance_id: "aggressor".into(),
                    defender_alliance_id: "defender".into(),
                    objective: "native fixture".into(),
                    intensity: 1,
                    mobilization_electricity_cost: 0,
                    mobilization_data_cost: 0,
                },
                0,
            )
            .unwrap();
        source.state.time = 7;
        source
    }

    #[test]
    fn due_war_uses_native_embedded_order_and_latest_paid_stocks() {
        const MAXIMUM: usize = 1 << 20;
        let mut source = prepared_world();
        let later = source.state.wars.remove("war-b").unwrap();
        let mut first = later.clone();
        first.war_id = "war-a".into();
        source.state.wars.insert("a-outer".into(), later);
        source.state.wars.insert("z-outer".into(), first);
        source.state.time = 7;
        // The last member joins earlier in the same Tick, after the retained snapshot.
        source.state.alliances.get_mut("defender").unwrap().members = vec!["y".into()];
        let join = DomainEvent::AllianceJoined {
            alliance_id: "defender".into(),
            operator_agent_id: "y".into(),
            member_agent_id: "z".into(),
        };
        let mut hot = source.clone();
        hot.state.apply_domain_event(&join, 8).unwrap();
        with_frame(
            source.clone(),
            || false,
            |frame, memory| {
                let before = memory.used();
                assert!(frame.prepare_due_war(1).is_err());
                assert_eq!(memory.used(), before);
            },
        );

        with_frame(
            source,
            || false,
            |frame, _| {
                frame
                    .control
                    .with_io(|tx, _, _, ctx| {
                        tx.contribute(|_| {
                            frame
                                .alliances
                                .prepare_membership(&join, MAXIMUM, ctx)?
                                .apply();
                            Ok::<_, super::PagedActionError>(())
                        })
                    })
                    .unwrap();
                let earlier = frame
                    .contribute(|ctx| {
                        frame.agents.prepare_actor_stock(
                            "z",
                            Some((ResourceKind::Electricity, 4)),
                            None,
                            ctx,
                        )
                    })
                    .unwrap();
                earlier.apply(&mut frame.agents);
                hot.set_agent_resource_balance("z", ResourceKind::Electricity, 4)
                    .unwrap();
                let expected = hot.prepared_next_due_war_event_for_test(8).unwrap();
                let paid = frame.prepare_due_war(MAXIMUM).unwrap().unwrap();
                assert_eq!(paid.value(), &expected);
                let DomainEvent::WarConcluded {
                    war_id,
                    winner_alliance_id,
                    aggressor_score,
                    defender_score,
                    participant_outcomes,
                    ..
                } = paid.value()
                else {
                    panic!("expected the native war conclusion");
                };
                assert_eq!(war_id, "war-a");
                assert_eq!(winner_alliance_id, "aggressor");
                assert_eq!((aggressor_score, defender_score), (&21, &21));
                assert_eq!(
                    participant_outcomes
                        .iter()
                        .map(|row| (row.agent_id.as_str(), row.electricity_delta, row.data_delta))
                        .collect::<Vec<_>>(),
                    [("a", 3, 1), ("b", 2, 1), ("y", -1, -2), ("z", -4, 0)],
                );
            },
        );
    }

    #[test]
    fn settlement_only_releases_the_actual_map_entry() {
        const MAXIMUM: usize = 8 << 20;
        for alias in [false, true] {
            let mut source = prepared_world();
            if alias {
                let mut other = source.state.wars["war-b"].clone();
                other.declared_at = source.state.time;
                other.max_duration_ticks = 100;
                source.state.wars.insert("legacy".into(), other);
            }
            let mut hot = source.clone();
            with_frame(
                source,
                || false,
                |frame, _| {
                    hot.state.time = frame.clock.time();
                    let original = hot
                        .prepared_next_due_war_event_for_test(hot.state.time)
                        .unwrap();
                    hot.append_event(WorldEventBody::Domain(original), None)
                        .unwrap();
                    frame.publish_due_wars(MAXIMUM).unwrap();
                    let envelope = crate::ActionEnvelope {
                        id: 7,
                        action: crate::Action::DissolveAlliance {
                            operator_agent_id: "a".into(),
                            alliance_id: "aggressor".into(),
                            reason: "done".into(),
                        },
                        governance_authorization: None,
                        committed_recipe_origin: None,
                    };
                    let paid = frame
                        .prepare_alliance_membership(&envelope, MAXIMUM)
                        .unwrap()
                        .unwrap();
                    assert_eq!(hot.alliance_has_active_war("aggressor"), alias);
                    assert_eq!(
                        WorldEventBody::Domain(paid.value().clone()),
                        hot.action_to_event(&envelope).unwrap()
                    );
                    assert_eq!(
                        &*frame.prefix_state_root(MAXIMUM).unwrap(),
                        &hot.current_state_root_hash().unwrap()
                    );
                },
            );
        }
    }

    #[test]
    fn due_war_publication_matches_hot_originals_stocks_reputation_and_prefix() {
        const MAXIMUM: usize = 8 << 20;
        let mut source = prepared_world();
        let mut earlier = source.state.wars["war-b"].clone();
        earlier.war_id = "war-a".into();
        source.state.wars.insert(earlier.war_id.clone(), earlier);
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                while let Some(event) = hot.prepared_next_due_war_event_for_test(hot.state.time) {
                    hot.append_event(WorldEventBody::Domain(event), None)
                        .unwrap();
                }
                frame.publish_due_wars(MAXIMUM).unwrap();
                frame.publish_due_wars(MAXIMUM).unwrap();
                let stage = frame.commands.stage.as_ref().unwrap();
                assert_eq!(
                    stage.indexed_lifecycle_fields_for_test().2,
                    hot.journal.events.as_slice()
                );
                assert_eq!(
                    &*frame.prefix_state_root(MAXIMUM).unwrap(),
                    &hot.current_state_root_hash().unwrap(),
                );
                assert_eq!(hot.journal.events.len(), 2);
                assert!(
                    hot.journal
                        .events
                        .iter()
                        .all(|event| event.caused_by.is_none())
                );
                assert_eq!(hot.state.reputation_scores.get("y"), Some(&4));
                assert_eq!(
                    hot.state.agents["z"]
                        .state
                        .resources
                        .get(ResourceKind::Electricity),
                    0,
                );
            },
        );
    }
}
