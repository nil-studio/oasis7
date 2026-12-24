//! Fund the native war declaration from current alliance and Actor rows.
use super::{
    FrontData, PublishedActionResult, TickFrame,
    agents::{AgentRows, pay_lookup},
    alliance_rows::AllianceRows,
    gameplay_war_publication::{WarRows, WarStock, prepare_stock},
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
    war_declarations::WarDeclarations,
};
use crate::{
    CausedBy, DomainEvent, RejectReason, WorldState,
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
        ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts,
        TickEventMeta, TickTextList,
    },
    state::CommandAgentResourceUpdate,
    world::alliance_war_publication::WarDeclarationFields,
};
use std::{collections::BTreeMap, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;

pub(super) struct WarDeclarationRejection<'a> {
    front: &'a FrontData,
    reason: &'a RejectReason,
}

impl WarDeclarationRejection<'_> {
    pub(super) fn reason_for(&self, front: &FrontData) -> Option<&RejectReason> {
        std::ptr::eq(self.front, front).then_some(self.reason)
    }
}

struct Paid<'a, 'loan, 'ctx, C> {
    actors: &'a AgentRows<'a>,
    alliances: &'a AllianceRows<'a>,
    settled: &'a WarRows,
    declarations: &'a WarDeclarations,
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
        Ok(self.declarations.get(self.state, id, self.ctx)?.is_some())
    }

    fn members(&mut self, id: &str) -> Result<Option<&'a [String]>> {
        Ok(self
            .alliances
            .get(id, self.ctx)?
            .map(|row| row.members.as_slice()))
    }

    fn conflict(&mut self, aggressor: &str, defender: &str) -> Result<bool> {
        self.declarations.active_conflict(
            self.state,
            self.settled,
            &[aggressor, defender],
            self.ctx,
        )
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
    pub(super) fn prepare_war_declaration(
        &self,
        front: &FrontData,
        selected: &crate::ActionEnvelope,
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
            if selected.id != action_id {
                return Err(PagedActionError::Invalid("war declaration action identity"));
            }
            let action = &selected.action;
            let Some(request) = Request::from_action(action) else {
                return Ok(None);
            };
            ctx.charge_work(
                2,
                request
                    .aggressor
                    .len()
                    .saturating_add(request.defender.len()) as u64,
            )?;
            if self.organization.war_risk_frozen(
                [request.aggressor.trim(), request.defender.trim()],
                maximum,
                ctx,
            )? {
                return reject(
                    action_id,
                    request.initiator,
                    Denial::Reason("organization_dissolution_risk_frozen"),
                    maximum,
                    ctx,
                )
                .map(Some);
            }
            let mut read = Paid {
                actors: &self.agents,
                alliances: &self.alliances,
                settled: &self.wars,
                declarations: &self.war_declarations,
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

    pub(super) fn publish_war_declaration<'front>(
        &mut self,
        front: &FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        let Some(original) = self.prepare_war_declaration(front, selected, maximum)? else {
            return Ok(None);
        };
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        let index = self
            .commands
            .stage
            .as_ref()
            .expect("admitted declaration")
            .private_event_count();
        let Some(declaration) = WarDeclarationFields::from_event(original.value()) else {
            let DomainEvent::ActionRejected { action_id, reason } = original.value() else {
                return self.contribute(|_| Err(PagedActionError::Invalid("war declaration body")));
            };
            if *action_id != front.original.id {
                return self
                    .contribute(|_| Err(PagedActionError::Invalid("war declaration original ID")));
            }
            let refusal = WarDeclarationRejection { front, reason };
            let outcome = self.prepare_war_declaration_rejected(front, &refusal, maximum)?;
            drop(original);
            let id = self.publish_action_outcome(front, outcome, maximum)?;
            return Ok(Some((
                PublishedActionResult { id, index },
                settled.into_origin(),
            )));
        };

        let now = self.clock.time();
        let prepared = self.contribute(|ctx| {
            self.war_declarations
                .prepare(&self.base.state, &declaration, now, maximum, ctx)
        })?;

        let stage = self
            .commands
            .stage
            .as_ref()
            .expect("admitted war declaration Stage");
        let stock = prepare_stock(
            stage,
            self.control,
            &self.agents,
            WarStock::Mobilization(&declaration),
            maximum,
        )?;
        let cause = CausedBy::Action(front.original.id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let event =
            self.contribute(|ctx| Ok(ctx.wrap_tick_domain_event(meta, original, maximum)?))?;
        let control = self.control;
        let materials = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| self.materials.prepare_normalization(maximum, ctx))
        })?;
        let actors = &mut self.agents;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("admitted war declaration Stage");
        let id = stage.append_indexed_war_declaration_using(
            control,
            front.original.id,
            event,
            stock,
            |body| {
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|ctx| actors.route_mailbox_data(body, maximum, ctx))
                    })
                })
            },
        )?;

        materials.apply();
        prepared.apply(&mut self.war_declarations);
        Ok(Some((
            PublishedActionResult { id, index },
            settled.into_origin(),
        )))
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

#[cfg(all(test, feature = "test_tier_full"))]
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
                        .prepare_war_declaration(&front, &front.original, MAXIMUM)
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

    #[test]
    fn declaration_publication_debits_once_and_blocks_a_later_native_conflict() {
        declaration_fifo(false);
    }
    #[test]
    fn frozen_defender_rejects_before_mobilization() {
        declaration_fifo(true);
    }
    fn declaration_fifo(frozen: bool) {
        use oasis7_world_state::{
            gameplay_state::AllianceState,
            world_rules::{
                OrganizationCaseV1, OrganizationDispositionPhaseV1, OrganizationProtectionPhaseV1,
            },
        };

        const MAXIMUM: usize = 8 << 20;
        let mut source = World::new();
        for id in ["a", "b", "c", "d"] {
            source.state.agents.insert(
                id.into(),
                AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
            );
        }
        for (id, members) in [("attackers", ["a", "b"]), ("defenders", ["c", "d"])] {
            source.state.alliances.insert(
                id.into(),
                AllianceState {
                    alliance_id: id.into(),
                    members: members.into_iter().map(str::to_owned).collect(),
                    charter: "native".into(),
                    formed_by_agent_id: members[0].into(),
                    formed_at: 0,
                },
            );
        }
        for resource in [ResourceKind::Electricity, ResourceKind::Data] {
            source
                .set_agent_resource_balance("a", resource, 100)
                .unwrap();
        }
        if frozen {
            let case = OrganizationCaseV1 {
                id: "case".into(),
                organization_id: "defenders".into(),
                founder_id: "c".into(),
                members: source.state.alliances["defenders"]
                    .members
                    .iter()
                    .cloned()
                    .collect(),
                policy_version: 1,
                revision: 2,
                phase: OrganizationProtectionPhaseV1::Protected,
                disposition: OrganizationDispositionPhaseV1::None,
                notified_at: Some(0),
                protected_at: Some(0),
                grants: Default::default(),
                requests: Default::default(),
                stage_receipts: vec![],
            };
            source
                .state
                .world_rules
                .get_or_insert_with(Default::default)
                .organization_cases
                .insert(case.id.clone(), case);
        }
        for id in ["first-war", "next-war"] {
            source.submit_action(Action::DeclareWar {
                initiator_agent_id: "a".into(),
                war_id: id.into(),
                aggressor_alliance_id: "attackers".into(),
                defender_alliance_id: "defenders".into(),
                objective: "native".into(),
                intensity: 1,
            });
        }
        if !frozen {
            source.submit_action(Action::DissolveAlliance {
                operator_agent_id: "a".into(),
                alliance_id: "attackers".into(),
                reason: "end".into(),
            });
        }
        let treasury = source.state.resources.clone();
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                for index in 0..if frozen { 2 } else { 3 } {
                    let front = frame
                        .next_governance_front(MAXIMUM, MAXIMUM)
                        .unwrap()
                        .unwrap();
                    let event = hot.action_to_event(&front.original).unwrap();
                    if index == 2 {
                        assert!(
                            matches!(&event,WorldEventBody::Domain(DomainEvent::ActionRejected{reason:RejectReason::RuleDenied{notes},..}) if notes.iter().map(String::as_str).eq(["alliance attackers has active war and cannot dissolve"]))
                        );
                    }
                    if frozen {
                        assert!(
                            matches!(&event,WorldEventBody::Domain(DomainEvent::ActionRejected{reason:RejectReason::RuleDenied{notes},..}) if notes==&["organization_dissolution_risk_frozen"])
                        );
                    }
                    hot.preflight_domain_event(&event).unwrap();
                    hot.append_action_accepted_event(&front.original).unwrap();
                    let id = hot
                        .append_event(event, Some(crate::CausedBy::Action(front.original.id)))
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
                    let published = frame
                        .dispatch_settled_action(&front, &mut pending, MAXIMUM)
                        .unwrap()
                        .unwrap();
                    assert_eq!(published.result().id, id);
                    let stage = frame.commands.stage.as_ref().unwrap();
                    assert_eq!(
                        stage.indexed_lifecycle_fields_for_test().2,
                        hot.journal.events.as_slice()
                    );
                    assert_eq!(
                        &*frame.prefix_state_root(MAXIMUM).unwrap(),
                        &hot.current_state_root_hash().unwrap(),
                    );
                }
                assert_eq!(
                    hot.state
                        .wars
                        .get("first-war")
                        .is_some_and(|row| row.active),
                    !frozen
                );
                assert!(!hot.state.wars.contains_key("next-war"));
                let balance = &hot.state.agents["a"].state.resources;
                assert_eq!(
                    (
                        balance.get(ResourceKind::Electricity),
                        balance.get(ResourceKind::Data)
                    ),
                    if frozen { (100, 100) } else { (84, 89) }
                );
            },
        );
    }
}
