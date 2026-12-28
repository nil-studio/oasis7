//! Paid FormAlliance admission using the original canonical founding decision.
use super::{
    FrontData, PublishedActionResult, TickFrame,
    agents::AgentRows,
    alliance_rows::AllianceRows,
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
};
use crate::world::{
    gameplay_alliance_admission::{Denial, FormRequest, Read, evaluate},
    paged_actions::PagedActionError,
    paid_diagnostic,
};
use crate::{ActionEnvelope, CausedBy, DomainEvent, RejectReason};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts, TickEventMeta,
    TickTextList,
};

type Result<T> = std::result::Result<T, PagedActionError>;

#[path = "paged_tick_alliance_history.rs"]
mod history;
pub(super) use history::MembershipHistory;

pub(in crate::world) struct AlliancePublication(
    u64,
    oasis7_world_state::control_page_cbor::OwnedTickEvent,
);

impl AlliancePublication {
    pub(in crate::world) fn into_stage_input(
        self,
    ) -> (u64, oasis7_world_state::control_page_cbor::OwnedTickEvent) {
        (self.0, self.1)
    }
}

pub(super) struct AllianceActionRejection<'a> {
    front: &'a FrontData,
    reason: &'a RejectReason,
}

impl AllianceActionRejection<'_> {
    pub(super) fn reason_for(&self, front: &FrontData) -> Option<&RejectReason> {
        std::ptr::eq(self.front, front).then_some(self.reason)
    }
}

struct Paid<'a, 'loan, 'ctx, C> {
    sc32_new_form_frozen: bool,
    actors: &'a AgentRows<'a>,
    alliances: &'a AllianceRows<'a>,
    settled: &'a super::gameplay_war_publication::WarRows,
    state: &'a crate::WorldState,
    declarations: &'a super::war_declarations::WarDeclarations,
    ctx: &'loan mut ControlPageContext<'ctx, C>,
}

impl<'a, C: FnMut() -> bool> Read<'a> for Paid<'a, '_, '_, C> {
    type Error = PagedActionError;

    fn sc32_new_form_frozen(&self) -> bool {
        self.sc32_new_form_frozen
    }

    fn work(&mut self, visits: u64, bytes: u64) -> Result<()> {
        Ok(self.ctx.charge_work(visits, bytes)?)
    }

    fn actor_exists(&mut self, actor: &str) -> Result<bool> {
        self.actors.build_actor_exists(actor, self.ctx)
    }

    fn alliance_exists(&mut self, id: &str) -> Result<bool> {
        Ok(self.alliances.get(id, self.ctx)?.is_some())
    }

    fn current_alliance(&mut self, actor: &str) -> Result<Option<&'a str>> {
        self.alliances.current_alliance(actor, self.ctx)
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn prepare_form_alliance(
        &self,
        envelope: &ActionEnvelope,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(2, 0)?;
            let Some(request) = FormRequest::from_action(&envelope.action) else {
                return Ok(None);
            };
            match evaluate(
                &request,
                &mut Paid {
                    sc32_new_form_frozen: self.base.is_sc32_alliance_form_frozen(),
                    actors: &self.agents,
                    alliances: &self.alliances,
                    state: &self.base.state,
                    declarations: &self.war_declarations,
                    settled: &self.wars,
                    ctx,
                },
            )? {
                Ok(founding) => Ok(Some(ctx.construct_tick_domain_event_body(
                    DomainEventParts::AllianceFormed {
                        proposer_agent_id: request.proposer,
                        alliance_id: founding.key,
                        charter: founding.charter,
                        members: TickTextList::Texts(founding.members.as_slice()),
                    },
                    maximum,
                )?)),
                Err(denial) => reject(envelope.id, denial, maximum, ctx).map(Some),
            }
        })
    }

    // dark: #8600
    pub(super) fn publish_alliance_action<'front>(
        &mut self,
        front: &FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        let (original, writes) =
            if let Some(event) = self.prepare_form_alliance(selected, maximum)? {
                let writes = if let DomainEvent::AllianceFormed {
                    alliance_id,
                    proposer_agent_id,
                    members,
                    charter,
                } = event.value()
                {
                    let now = self.clock.time();
                    Some(self.contribute(|ctx| {
                        let alliance = self.alliances.prepare_founding(
                            (alliance_id, proposer_agent_id, members, charter),
                            now,
                            maximum,
                            ctx,
                        )?;
                        let participants = std::iter::once(proposer_agent_id.as_str())
                            .chain(members.iter().map(String::as_str));
                        let activity =
                            self.agents
                                .prepare_activity_batch(participants, now, maximum, ctx)?;
                        Ok((alliance, activity, None))
                    })?)
                } else {
                    None
                };
                (event, writes)
            } else {
                let Some(prepared) = self.prepare_membership(selected, maximum)? else {
                    return Ok(None);
                };
                prepared
            };
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        let stage = self
            .commands
            .stage
            .as_ref()
            .expect("admitted alliance Stage");
        let index = stage.private_event_count();
        let Some((alliance, activity, history)) = writes else {
            let DomainEvent::ActionRejected { action_id, reason } = original.value() else {
                return self.contribute(|_| Err(PagedActionError::Invalid("alliance action body")));
            };
            if *action_id != front.original.id {
                return self
                    .contribute(|_| Err(PagedActionError::Invalid("alliance action original ID")));
            }
            let refusal = AllianceActionRejection { front, reason };
            let outcome = self.prepare_alliance_action_rejected(front, &refusal, maximum)?;
            drop(original);
            let id = self.publish_action_outcome(front, outcome, maximum)?;
            return Ok(Some((
                PublishedActionResult { id, index },
                settled.into_origin(),
            )));
        };
        let cause = CausedBy::Action(front.original.id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let event =
            self.contribute(|ctx| Ok(ctx.wrap_tick_domain_event(meta, original, maximum)?))?;
        let control = self.control;
        let material_rows = &mut self.materials;
        let materials = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| material_rows.prepare_normalization(maximum, ctx))
            })
        })?;
        let agents = &mut self.agents;
        let id = self
            .commands
            .stage
            .as_mut()
            .expect("admitted alliance Stage")
            .append_indexed_alliance_using(
                control,
                AlliancePublication(front.original.id, event),
                |body| {
                    control.with_io(|tx, _, _, ctx| {
                        tx.contribute(|_| {
                            ctx.contribute(|ctx| agents.route_mailbox_data(body, maximum, ctx))
                        })
                    })
                },
            )?;
        materials.apply();
        activity.apply(agents);
        alliance.apply(&mut self.alliances);
        if let Some(history) = history {
            history.apply(&mut self.alliance_history);
        }
        Ok(Some((
            PublishedActionResult { id, index },
            settled.into_origin(),
        )))
    }
}

fn reject<C: FnMut() -> bool>(
    action_id: u64,
    denial: Denial<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    if let Denial::MissingActor(agent_id) = denial {
        return Ok(ctx.construct_tick_domain_event_body(
            DomainEventParts::ActionRejected {
                action_id,
                reason: RejectReasonParts::AgentNotFound { agent_id },
            },
            maximum,
        )?);
    }
    let (reason, _fee) = paid_diagnostic::prepare(
        format_args!("{denial}"),
        std::mem::size_of::<String>(),
        maximum,
        "ordinary alliance rejection",
        ctx,
    )?;
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::ActionRejected {
            action_id,
            reason: RejectReasonParts::RuleDenied {
                notes: TickTextList::Texts(&[&reason]),
            },
        },
        maximum,
    )?)
}

#[cfg(all(test, feature = "test_tier_full"))]
mod tests {
    use super::super::build_factory::tests::with_frame;
    use super::super::rule_frame::TickRulePrefix;
    use super::*;
    use crate::world::capability_authorization_command_stage::RawCommandWorker;
    use crate::{Action, AgentCell, World, WorldEventBody, agent_state::AgentState};
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
    use oasis7_world_state::gameplay_state::AllianceState;
    use std::{path::Path, sync::atomic::AtomicBool};

    #[test]
    fn paid_alliance_rows_replay_native_fifo_and_reopen_same_key() {
        use crate::world::alliance_war_publication::PreparedAllianceWarEvent;
        use oasis7_world_state::state::WorldStateProjection;

        const MAXIMUM: usize = 1 << 20;
        let mut source = World::new();
        for id in ["a", "b", "c", "d", "e", "f"] {
            source.state.agents.insert(
                id.into(),
                AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
            );
        }
        for (key, members) in [("red", ["b", "a"]), ("other", ["e", "f"])] {
            source.state.alliances.insert(
                key.into(),
                AllianceState {
                    alliance_id: format!("retained-{key}"),
                    formed_by_agent_id: members[1].into(),
                    members: members.into_iter().map(str::to_owned).collect(),
                    charter: "previous".into(),
                    formed_at: 0,
                },
            );
        }
        let reopen = Action::FormAlliance {
            proposer_agent_id: "a".into(),
            alliance_id: "red".into(),
            members: vec!["d".into()],
            charter: "reopened".into(),
        };
        let mut hot = source.clone();
        for action in [
            Action::JoinAlliance {
                operator_agent_id: "a".into(),
                alliance_id: " red ".into(),
                member_agent_id: "c".into(),
            },
            Action::LeaveAlliance {
                operator_agent_id: "a".into(),
                alliance_id: "red".into(),
                member_agent_id: "b".into(),
            },
            Action::DissolveAlliance {
                operator_agent_id: "c".into(),
                alliance_id: "red".into(),
                reason: "done".into(),
            },
            reopen.clone(),
        ] {
            hot.submit_action(action);
        }
        hot.step().unwrap();
        let originals: Vec<_> = hot
            .journal
            .events
            .iter()
            .filter_map(|entry| match &entry.body {
                WorldEventBody::Domain(
                    event @ (DomainEvent::AllianceJoined { .. }
                    | DomainEvent::AllianceLeft { .. }
                    | DomainEvent::AllianceDissolved { .. }
                    | DomainEvent::AllianceFormed { .. }),
                ) => Some(event),
                _ => None,
            })
            .collect();
        assert_eq!(originals.len(), 4);
        assert!(
            matches!(originals[0], DomainEvent::AllianceJoined { alliance_id, .. } if alliance_id == "red")
        );
        assert!(matches!(originals[1], DomainEvent::AllianceLeft { .. }));
        assert!(
            matches!(originals[2], DomainEvent::AllianceDissolved { former_members, .. } if former_members == &["a", "c"])
        );
        assert!(
            matches!(originals[3], DomainEvent::AllianceFormed { members, charter, .. } if members == &["a", "d"] && charter == "reopened")
        );

        let treasury = source.state.resources.clone();
        source.submit_action(reopen);
        with_frame(
            source,
            || false,
            |frame, memory| {
                let base = &frame.base.state;
                let mut replay = base.clone();
                for (index, event) in originals.iter().copied().enumerate() {
                    let delta =
                        PreparedAllianceWarEvent::prepare(&replay, event, frame.clock.time())
                            .unwrap();
                    delta.install_infallible(&mut replay);
                    if index == 3 {
                        // Consume the edited view with the real private Form path.
                        let front = frame
                            .next_governance_front(MAXIMUM, MAXIMUM)
                            .unwrap()
                            .unwrap();
                        let paid = frame
                            .prepare_form_alliance(&front.original, MAXIMUM)
                            .unwrap()
                            .unwrap();
                        assert_eq!(paid.value(), event);
                        drop(paid);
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
                            .unwrap_or_else(|_| panic!("same-key Form Rule admission"));
                        let mut pending = Some(settled);
                        assert!(
                            frame
                                .dispatch_settled_action(&front, &mut pending, MAXIMUM)
                                .unwrap()
                                .is_some()
                        );
                        assert!(pending.is_none());
                    } else {
                        let rows = &mut frame.alliances;
                        let prepared = frame
                            .control
                            .with_io(|tx, _, _, ctx| {
                                tx.contribute(|_| {
                                    ctx.contribute(|ctx| {
                                        rows.prepare_membership(event, MAXIMUM, ctx)
                                    })
                                })
                            })
                            .unwrap();
                        prepared.apply();
                    }

                    let mut expected = base.clone();
                    expected.alliances = replay.alliances.clone();
                    frame
                        .contribute(|ctx| {
                            for key in ["red", "other"] {
                                assert_eq!(
                                    frame.alliances.get(key, ctx)?,
                                    expected.alliances.get(key)
                                );
                            }
                            for actor in ["a", "b", "c", "d", "e", "f"] {
                                let membership =
                                    expected.alliances.iter().find_map(|(key, row)| {
                                        row.members
                                            .iter()
                                            .any(|member| member == actor)
                                            .then_some(key.as_str())
                                    });
                                assert_eq!(
                                    frame.alliances.current_alliance(actor, ctx)?,
                                    membership
                                );
                            }
                            let rows = frame.alliances.project(base, MAXIMUM, ctx)?.unwrap();
                            let projected = WorldStateProjection::borrowed(base)
                                .with_tick_alliances(rows.fields());
                            assert_eq!(
                                serde_cbor::to_vec(&projected).unwrap(),
                                serde_cbor::to_vec(&expected).unwrap()
                            );
                            Ok(())
                        })
                        .unwrap();
                    if index == 2 {
                        assert!(!replay.alliances.contains_key("red"));
                    }
                }
                assert_eq!(replay.alliances, hot.state.alliances);
                // Zero allowance must not allocate or replace the last accepted row.
                let before = memory.used();
                assert!(
                    frame
                        .control
                        .with_io(|tx, _, _, ctx| {
                            tx.contribute(|_| {
                                ctx.contribute(|ctx| {
                                    frame.alliances.prepare_membership(originals[0], 0, ctx)
                                })
                            })
                        })
                        .is_err()
                );
                assert_eq!(memory.used(), before);
                // Inspect the private row without reusing the poisoned execution context.
                use crate::world::paged_actions::tests::{quota, work};
                let mut io = quota();
                let mut inspection =
                    ControlPageContext::new(memory, &mut io, work(), 1_000_000, || false).unwrap();
                assert_eq!(
                    frame.alliances.get("red", &mut inspection).unwrap(),
                    replay.alliances.get("red")
                );
                assert_eq!(base.alliances["red"].members, ["b", "a"]);
            },
        );
    }

    #[test]
    fn founding_uses_sorted_original_members_and_native_first_refusal() {
        const MAXIMUM: usize = 1 << 20;
        let mut source = World::new();
        for id in ["a", "b", "c"] {
            source.state.agents.insert(
                id.into(),
                AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
            );
        }
        source.state.alliances.insert(
            "prior".into(),
            AllianceState {
                alliance_id: "embedded-prior".into(),
                members: vec!["c".into()],
                charter: "previous".into(),
                formed_by_agent_id: "c".into(),
                formed_at: 0,
            },
        );
        let action =
            |actor: &str, key: &str, charter: &str, members: Vec<String>| Action::FormAlliance {
                proposer_agent_id: actor.to_owned(),
                alliance_id: key.to_owned(),
                charter: charter.to_owned(),
                members,
            };
        for pending in [
            action("missing", " ", "", vec![]),
            action(
                "a",
                "  new  ",
                "  native  ",
                vec![" b ".into(), " a".into(), "b".into()],
            ),
            action("a", " prior ", " ", vec![]),
            action("a", "new", "native", vec!["c".into()]),
            action(
                "a",
                "new",
                "native",
                (0..16).map(|index| format!("missing-{index}")).collect(),
            ),
            action("a", "new", "native", vec![" a ".into()]),
        ] {
            source.submit_action(pending);
        }
        let treasury = source.state.resources.clone();
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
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
                for index in 0..6 {
                    let front = frame
                        .next_governance_front(MAXIMUM, MAXIMUM)
                        .unwrap()
                        .unwrap();
                    let paid = frame
                        .prepare_form_alliance(&front.original, MAXIMUM)
                        .unwrap()
                        .unwrap();
                    let expected = hot.action_to_event(&front.original).unwrap();
                    assert_eq!(WorldEventBody::Domain(paid.value().clone()), expected);
                    if index == 1 {
                        assert!(matches!(
                            paid.value(),
                            DomainEvent::AllianceFormed { alliance_id, members, charter, .. }
                                if alliance_id == "new" && members.iter().map(String::as_str).eq(["a", "b"]) && charter == "native"
                        ));
                    }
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
                        .unwrap_or_else(|_| panic!("native alliance Rule admission"));
                    hot.preflight_domain_event(&expected).unwrap();
                    hot.append_action_accepted_event(&front.original).unwrap();
                    let id = hot
                        .append_event(expected, Some(CausedBy::Action(front.original.id)))
                        .unwrap();
                    let mut pending = Some(settled);
                    let published = frame
                        .dispatch_settled_action(&front, &mut pending, MAXIMUM)
                        .unwrap()
                        .unwrap();
                    assert!(pending.is_none());
                    let published = published.result();
                    let events = frame
                        .commands
                        .stage
                        .as_ref()
                        .unwrap()
                        .indexed_lifecycle_fields_for_test()
                        .2;
                    assert_eq!(published.id, id);
                    assert_eq!(events[published.index].id, id);
                    assert_eq!(events, hot.journal.events.as_slice());
                    assert_eq!(
                        &*frame.prefix_state_root(8 << 20).unwrap(),
                        &hot.current_state_root_hash().unwrap()
                    );
                }
            },
        );
    }
}

#[path = "paged_tick_alliance_membership.rs"]
mod membership;

#[cfg(test)]
#[path = "paged_tick_alliance_cutover_tests.rs"]
mod sc32_alliance_cutover_tests;
