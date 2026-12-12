//! Fund the native war declaration from current alliance and Actor rows.
use super::{
    FrontData, TickFrame,
    agents::{AgentRows, pay_lookup},
    alliance_rows::AllianceRows,
    gameplay_war_publication::WarRows,
};
use crate::{
    WorldState,
    world::{
        paged_actions::PagedActionError,
        paid_diagnostic,
        war_declaration_admission::{Denial, DenialNote, Read, Request, evaluate},
    },
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::{
    control_page_cbor::{
        ControlPageContext, DomainEventParts, OwnedTickDomainEvent, OwnedTickEnvelope,
        RejectReasonParts, TickTextList,
    },
    state::CommandAgentResourceUpdate,
};
use std::{collections::BTreeMap, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;

struct Paid<'a, 'loan, 'ctx, C> {
    actors: &'a AgentRows<'a>,
    alliances: &'a AllianceRows<'a>,
    wars: &'a WarRows,
    state: &'a WorldState,
    latest: Option<&'a BTreeMap<String, CommandAgentResourceUpdate>>,
    ctx: &'loan mut ControlPageContext<'ctx, C>,
}

impl<'a, C: FnMut() -> bool> Read<'a> for Paid<'a, '_, '_, C> {
    type Error = PagedActionError;

    fn work(&mut self, visits: u64, bytes: u64) -> Result<()> {
        Ok(self.ctx.charge_work(visits, bytes)?)
    }

    fn actor_exists(&mut self, id: &str) -> Result<bool> {
        self.actors.build_actor_exists(id, self.ctx)
    }

    fn war_exists(&mut self, id: &str) -> Result<bool> {
        pay_lookup(self.state.wars.len(), id, self.ctx)?;
        Ok(self.state.wars.contains_key(id))
    }

    fn members(&mut self, id: &str) -> Result<Option<&'a [String]>> {
        Ok(self
            .alliances
            .get(id, self.ctx)?
            .map(|row| row.members.as_slice()))
    }

    fn conflict(&mut self, aggressor: &str, defender: &str) -> Result<bool> {
        for (key, war) in &self.state.wars {
            self.ctx.charge_work(1, 0)?;
            if !war.active || self.wars.is_settled(key, self.ctx)? {
                continue;
            }
            for side in [&war.aggressor_alliance_id, &war.defender_alliance_id] {
                for candidate in [aggressor, defender] {
                    self.ctx
                        .charge_work(1, side.len().min(candidate.len()) as u64)?;
                    if side == candidate {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    fn stock(&mut self, actor: &str, kind: ResourceKind) -> Result<i64> {
        if let Some(latest) = self.latest {
            pay_lookup(latest.len(), actor, self.ctx)?;
            if let Some(row) = latest.get(actor) {
                self.ctx
                    .charge_work(4, (2 * size_of::<(ResourceKind, i64)>()) as u64)?;
                return Ok(row.resources.get(kind));
            }
        }
        Ok(self
            .actors
            .latest_actor_stock(actor, kind, self.ctx)?
            .unwrap_or_default())
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600 publishes the original after the ordinary action fee gate.
    pub(super) fn prepare_war_declaration(
        &self,
        front: &FrontData,
        selected: Option<&OwnedTickEnvelope>,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        let stage = self
            .commands
            .stage
            .as_ref()
            .map(|stage| stage.indexed_state_root_fields(self.control))
            .transpose()?;
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(2, 0)?;
            let action_id = front.original.id;
            if !front.original.uses_budget(ctx.memory_budget())
                || selected.is_some_and(|selected| {
                    !selected.uses_budget(ctx.memory_budget())
                        || selected.envelope().id != action_id
                })
            {
                return Err(PagedActionError::Invalid(
                    "ordinary war declaration selected original",
                ));
            }
            let action = selected.map_or(&front.original.action, |selected| {
                &selected.envelope().action
            });
            let Some(request) = Request::from_action(action) else {
                return Ok(None);
            };
            let mut read = Paid {
                actors: &self.agents,
                alliances: &self.alliances,
                wars: &self.wars,
                state: &self.base.state,
                latest: stage.as_ref().map(|fields| fields.agent_resources),
                ctx,
            };
            match evaluate(&request, &mut read)? {
                Ok(outcome) => Ok(Some(ctx.construct_tick_domain_event_body(
                    DomainEventParts::WarDeclared {
                        initiator_agent_id: request.initiator,
                        war_id: outcome.id,
                        aggressor_alliance_id: outcome.aggressor,
                        defender_alliance_id: outcome.defender,
                        objective: outcome.objective,
                        intensity: outcome.intensity,
                        mobilization_electricity_cost: outcome.electricity,
                        mobilization_data_cost: outcome.data,
                    },
                    maximum,
                )?)),
                Err(reason) => reject(action_id, request.initiator, reason, maximum, ctx).map(Some),
            }
        })
    }
}

fn reject<C: FnMut() -> bool>(
    action_id: u64,
    actor: &str,
    reason: Denial<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let reason = match &reason {
        Denial::MissingActor => RejectReasonParts::AgentNotFound { agent_id: actor },
        Denial::Insufficient {
            kind,
            required,
            available,
        } => RejectReasonParts::InsufficientResource {
            agent_id: actor,
            kind,
            requested: *required,
            available: *available,
        },
        reason => {
            let (note, _fee) = paid_diagnostic::prepare(
                format_args!("{}", DenialNote(reason, actor)),
                size_of::<String>(),
                maximum,
                "ordinary war declaration refusal",
                ctx,
            )?;
            return Ok(ctx.construct_tick_domain_event_body(
                DomainEventParts::ActionRejected {
                    action_id,
                    reason: RejectReasonParts::RuleDenied {
                        notes: TickTextList::Texts(&[&note]),
                    },
                },
                maximum,
            )?);
        }
    };
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::ActionRejected { action_id, reason },
        maximum,
    )?)
}

#[cfg(test)]
mod tests {
    use super::super::build_factory::tests::with_frame;
    use super::super::rule_frame::TickRulePrefix;
    use super::{ControlPageContext, ResourceKind};
    use crate::world::capability_authorization_command_stage::RawCommandWorker;
    use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
    use std::{path::Path, sync::atomic::AtomicBool};

    use crate::{
        Action, AgentCell, DomainEvent, RejectReason, World, WorldEventBody,
        agent_state::AgentState,
    };
    use oasis7_agent_api::world_action::GeoPos;

    #[test]
    fn declaration_reads_new_alliances_and_preserves_native_mobilization_order() {
        const MAXIMUM: usize = 8 << 20;
        let mut source = World::new();
        for id in ["a", "b", "c", "d"] {
            source.state.agents.insert(
                id.into(),
                AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
            );
        }
        source
            .set_agent_resource_balance("a", ResourceKind::Electricity, 100)
            .unwrap();
        source
            .set_agent_resource_balance("a", ResourceKind::Data, 100)
            .unwrap();
        for (key, proposer, member) in [("attackers", "a", "b"), ("defenders", "c", "d")] {
            source.submit_action(Action::FormAlliance {
                proposer_agent_id: proposer.into(),
                alliance_id: key.into(),
                members: vec![member.into()],
                charter: "native".into(),
            });
        }
        for (id, aggressor) in [
            ("missing", "absent"),
            ("one", " attackers "),
            ("two", "attackers"),
        ] {
            source.submit_action(Action::DeclareWar {
                initiator_agent_id: "a".into(),
                war_id: id.into(),
                aggressor_alliance_id: aggressor.into(),
                defender_alliance_id: "defenders".into(),
                objective: " original ".into(),
                intensity: 1,
            });
        }
        let treasury = source.state.resources.clone();
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                for _ in 0..2 {
                    let front = frame
                        .next_governance_front(MAXIMUM, MAXIMUM)
                        .unwrap()
                        .unwrap();
                    hot.append_action_accepted_event(&front.original).unwrap();
                    let event = hot.action_to_event(&front.original).unwrap();
                    hot.append_event(event, Some(crate::CausedBy::Action(front.original.id)))
                        .unwrap();
                    let cancelled = AtomicBool::new(false);
                    let mut worker = RawCommandWorker {
                        executable: WorkerExecutableV1::FixturePath(Path::new(
                            "no-alliance-rule-module",
                        )),
                        limits: WorkerLimitsV1 {
                            address_space_bytes: MAXIMUM as u64,
                            max_request_bytes: MAXIMUM as u64,
                            max_output_bytes: MAXIMUM as u64,
                            wall_time_ms: 1000,
                        },
                        cancelled: &cancelled,
                        maximum_owned: MAXIMUM,
                    };
                    let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
                    let settled = frame
                        .run_and_settle_front_rule(
                            &front,
                            TickRulePrefix {
                                treasury: &treasury,
                                read_reducer_state: &no_reducer,
                            },
                            &mut worker,
                            &[],
                            MAXIMUM,
                        )
                        .unwrap_or_else(|_| panic!("FormAlliance Rule admission"));
                    let mut pending = Some(settled);
                    assert!(
                        frame
                            .dispatch_settled_action(&front, &mut pending, MAXIMUM)
                            .unwrap()
                            .is_some()
                    );
                    assert!(pending.is_none());
                }
                for index in 0..3 {
                    if index == 2 {
                        hot.set_agent_resource_balance("a", ResourceKind::Data, 2)
                            .unwrap();
                        let changes = frame
                            .contribute(|ctx| {
                                frame.agents.prepare_actor_stock(
                                    "a",
                                    Some((ResourceKind::Data, 2)),
                                    None,
                                    ctx,
                                )
                            })
                            .unwrap();
                        changes.apply(&mut frame.agents);
                    }
                    let front = frame
                        .next_governance_front(MAXIMUM, MAXIMUM)
                        .unwrap()
                        .unwrap();
                    let paid = frame
                        .prepare_war_declaration(&front, None, MAXIMUM)
                        .unwrap()
                        .unwrap();
                    assert_eq!(
                        WorldEventBody::Domain(paid.value().clone()),
                        hot.action_to_event(&front.original).unwrap(),
                    );
                    if index == 1 {
                        assert!(matches!(
                            paid.value(),
                            DomainEvent::WarDeclared { objective, mobilization_electricity_cost: 16, mobilization_data_cost: 11, .. }
                                if objective == "original"
                        ));
                    }
                    if index == 2 {
                        assert!(matches!(
                            paid.value(),
                            DomainEvent::ActionRejected {
                                reason: RejectReason::InsufficientResource {
                                    kind: ResourceKind::Data,
                                    requested: 11,
                                    available: 2,
                                    ..
                                },
                                ..
                            }
                        ));
                    }
                }
            },
        );
    }
}
