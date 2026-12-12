//! Paid admission on the selected alliance action before event preflight.
use super::super::{agents::PreparedActivityBatch, alliance_rows::PreparedAlliance};
use super::*;
use crate::world::{effect_event_stage::StageError, event_processing::WAR_MIN_ALLIANCE_MEMBERS};
use oasis7_proto::memory_budget::MemoryClass;
type MembershipWrites = (
    PreparedAlliance,
    PreparedActivityBatch,
    Option<history::MembershipAppend>,
);

use crate::{Action, WorldError};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_world_state::world_rules::{
    OrganizationAvailabilityError, OwnedOrganizationMembershipDelta,
};

pub(in super::super) struct CheckedMembership {
    pub(in super::super) original: OwnedTickDomainEvent,
    pub(in super::super) organization: Option<OwnedOrganizationMembershipDelta>,
}

type CheckedResult = std::result::Result<CheckedMembership, ReservedValue<WorldError>>;
use crate::world::{
    event_processing::canonical_alliance_id,
    gameplay_alliance_admission::{
        MembershipChange as Change, MembershipDenial, MembershipRead, evaluate_membership,
    },
};

impl<'a, C: FnMut() -> bool> MembershipRead<'a> for Paid<'a, '_, '_, C> {
    fn members(&mut self, key: &str) -> Result<Option<&'a [String]>> {
        Ok(self
            .alliances
            .get(key, self.ctx)?
            .map(|row| row.members.as_slice()))
    }

    fn active_war(&mut self, key: &str) -> Result<bool> {
        for (outer, war) in self.wars {
            self.ctx.charge_work(1, 0)?;
            if war.active && !self.settled.is_settled(outer, self.ctx)? {
                for side in [&war.aggressor_alliance_id, &war.defender_alliance_id] {
                    self.ctx
                        .charge_work(1, (side.len().min(key.len()) as u64).saturating_mul(2))?;
                    if side == key {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn prepare_membership(
        &self,
        envelope: &ActionEnvelope,
        maximum: usize,
    ) -> Result<Option<(OwnedTickDomainEvent, Option<MembershipWrites>)>> {
        let prior =
            self.contribute(|ctx| self.alliance_history.prior(&self.base.state, maximum, ctx))?;
        let Some(checked) =
            self.prepare_checked_alliance_membership(envelope, &prior.rows, maximum)?
        else {
            return Ok(None);
        };
        drop(prior);
        self.contribute(|ctx| {
            ctx.charge_work(4, 0)?;
            let checked = match checked {
                Ok(checked) => checked,
                Err(error) => {
                    let WorldError::ResourceBalanceInvalid { reason } = &*error else {
                        return Err(PagedActionError::Invalid("alliance membership error type"));
                    };
                    let (reason, fee) = paid_diagnostic::prepare(
                        format_args!("{reason}"),
                        size_of::<WorldError>(),
                        maximum,
                        "alliance membership diagnostic",
                        ctx,
                    )?;
                    return Err(StageError::PaidWorld {
                        error: WorldError::ResourceBalanceInvalid { reason },
                        _fee: fee,
                    }
                    .into());
                }
            };
            let original = checked.original;
            let (actor, member, former) = match original.value() {
                DomainEvent::ActionRejected { .. } => return Ok(Some((original, None))),
                DomainEvent::AllianceJoined {
                    operator_agent_id,
                    member_agent_id,
                    ..
                } => (operator_agent_id, Some(member_agent_id.as_str()), &[][..]),
                DomainEvent::AllianceLeft {
                    operator_agent_id,
                    alliance_id,
                    member_agent_id,
                } => {
                    let current = self
                        .alliances
                        .get(alliance_id, ctx)?
                        .ok_or(PagedActionError::Invalid("alliance leave lost row"))?;
                    check_remaining_members(
                        alliance_id,
                        &current.members,
                        member_agent_id,
                        maximum,
                        ctx,
                    )?;
                    (operator_agent_id, Some(member_agent_id.as_str()), &[][..])
                }
                DomainEvent::AllianceDissolved {
                    operator_agent_id,
                    former_members,
                    ..
                } => (operator_agent_id, None, former_members.as_slice()),
                _ => return Err(PagedActionError::Invalid("alliance membership body")),
            };
            let alliance =
                self.alliances
                    .prepare_membership_edit(original.value(), maximum, ctx)?;
            let participants = std::iter::once(actor.as_str())
                .chain(member)
                .chain(former.iter().map(String::as_str));
            let activity = self.agents.prepare_activity_batch(
                participants,
                self.clock.time(),
                maximum,
                ctx,
            )?;
            let history = if let Some(delta) = checked.organization {
                // The checked owner was built above on this context. Retain a pool witness alongside it.
                let row = ctx
                    .memory_budget()
                    .reserve(0, MemoryClass::Ordinary)?
                    .retain(delta);
                Some(self.alliance_history.prepare_append(row, maximum, ctx)?)
            } else {
                None
            };
            Ok(Some((original, Some((alliance, activity, history)))))
        })
    }

    // dark: #8600 preflight after the original business decision and before journal append.
    pub(in super::super) fn prepare_checked_alliance_membership(
        &self,
        envelope: &ActionEnvelope,
        prior: &[&OwnedOrganizationMembershipDelta],
        maximum: usize,
    ) -> Result<Option<CheckedResult>> {
        let Some(original) = self.prepare_alliance_membership(envelope, maximum)? else {
            return Ok(None);
        };
        self.contribute(|ctx| {
            ctx.charge_work(2, 0)?;
            if matches!(original.value(), DomainEvent::ActionRejected { .. }) {
                return Ok(Some(Ok(CheckedMembership {
                    original,
                    organization: None,
                })));
            }
            self.contracts.with_alliance_read(
                &self.organization,
                &self.agents,
                maximum,
                ctx,
                |read, ctx| {
                    if ctx.paid_alliance_membership_protected(read, original.value())? {
                        let (reason, fee) = paid_diagnostic::prepare(
                            format_args!("organization_case_required"),
                            size_of::<WorldError>(),
                            maximum,
                            "ordinary alliance organization protection",
                            ctx,
                        )?;
                        return Ok(Some(Err(
                            fee.retain(WorldError::ResourceBalanceInvalid { reason })
                        )));
                    }
                    match ctx.prepare_organization_membership(
                        read,
                        prior,
                        original.value(),
                        self.clock.time(),
                        maximum,
                    ) {
                        Ok(organization) => Ok(Some(Ok(CheckedMembership {
                            original,
                            organization,
                        }))),
                        Err(OrganizationAvailabilityError::Rejected(error)) => Ok(Some(Err(error))),
                        Err(OrganizationAvailabilityError::Control(error)) => Err(error.into()),
                    }
                },
            )
        })
    }

    // dark: #8600 the ordinary publisher supplies its selected envelope.
    pub(in super::super) fn prepare_alliance_membership(
        &self,
        envelope: &ActionEnvelope,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(3, size_of::<ActionEnvelope>() as u64)?;
            let (operator, key, change) = match &envelope.action {
                Action::JoinAlliance {
                    operator_agent_id,
                    alliance_id,
                    member_agent_id,
                } => (
                    operator_agent_id,
                    alliance_id,
                    Change::Join(member_agent_id),
                ),
                Action::LeaveAlliance {
                    operator_agent_id,
                    alliance_id,
                    member_agent_id,
                } => (
                    operator_agent_id,
                    alliance_id,
                    Change::Leave(member_agent_id),
                ),
                Action::DissolveAlliance {
                    operator_agent_id,
                    alliance_id,
                    reason,
                } => (operator_agent_id, alliance_id, Change::Dissolve(reason)),
                _ => return Ok(None),
            };
            ctx.charge_work(1, key.len() as u64)?;
            let action_id = envelope.id;
            if self.contracts.with_alliance_read(
                &self.organization,
                &self.agents,
                maximum,
                ctx,
                |read, ctx| {
                    Ok(ctx.paid_alliance_action_protected(
                        read,
                        canonical_alliance_id(key),
                        matches!(change, Change::Dissolve(_)),
                    )?)
                },
            )? {
                return Ok(Some(ctx.construct_tick_domain_event_body(
                    DomainEventParts::ActionRejected {
                        action_id,
                        reason: RejectReasonParts::RuleDenied {
                            notes: TickTextList::Texts(&[
                                "organization_estate_requires_case_disposition",
                            ]),
                        },
                    },
                    maximum,
                )?));
            }
            let mut read = Paid {
                actors: &self.agents,
                alliances: &self.alliances,
                wars: &self.base.state.wars,
                settled: &self.wars,
                ctx,
            };
            let approved = match evaluate_membership(operator, key, change, &mut read)? {
                Ok(result) => result,
                Err(MembershipDenial::MissingActor(agent_id)) => {
                    return Ok(Some(ctx.construct_tick_domain_event_body(
                        DomainEventParts::ActionRejected {
                            action_id,
                            reason: RejectReasonParts::AgentNotFound { agent_id },
                        },
                        maximum,
                    )?));
                }
                Err(denial) => {
                    let (note, _fee) = paid_diagnostic::prepare(
                        format_args!("{denial}"),
                        size_of::<String>(),
                        maximum,
                        "ordinary alliance membership rejection",
                        ctx,
                    )?;
                    return Ok(Some(ctx.construct_tick_domain_event_body(
                        DomainEventParts::ActionRejected {
                            action_id,
                            reason: RejectReasonParts::RuleDenied {
                                notes: TickTextList::Texts(&[&note]),
                            },
                        },
                        maximum,
                    )?));
                }
            };
            let parts = match approved.change {
                Change::Join(member) => DomainEventParts::AllianceJoined {
                    operator_agent_id: operator,
                    alliance_id: approved.key,
                    member_agent_id: member,
                },
                Change::Leave(member) => DomainEventParts::AllianceLeft {
                    operator_agent_id: operator,
                    alliance_id: approved.key,
                    member_agent_id: member,
                },
                Change::Dissolve(reason) => DomainEventParts::AllianceDissolved {
                    operator_agent_id: operator,
                    alliance_id: approved.key,
                    reason,
                    former_members: TickTextList::Strings(approved.members),
                },
            };
            Ok(Some(ctx.construct_tick_domain_event_body(parts, maximum)?))
        })
    }
}

fn check_remaining_members<C: FnMut() -> bool>(
    key: &str,
    members: &[String],
    leaving: &str,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let mut remaining = 0;
    for member in members {
        ctx.charge_work(1, leaving.len().min(member.len()) as u64)?;
        if member != leaving {
            remaining += 1;
        }
    }
    if remaining >= WAR_MIN_ALLIANCE_MEMBERS {
        return Ok(());
    }
    let (reason, fee) = paid_diagnostic::prepare(
        format_args!("alliance {key} member count below minimum {WAR_MIN_ALLIANCE_MEMBERS}"),
        size_of::<WorldError>(),
        maximum,
        "ordinary alliance membership preflight",
        ctx,
    )?;
    Err(StageError::PaidWorld {
        error: WorldError::ResourceBalanceInvalid { reason },
        _fee: fee,
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::super::super::build_factory::tests::with_frame;
    use super::*;
    use crate::{AgentCell, World, WorldEventBody, agent_state::AgentState};
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_world_state::gameplay_state::AllianceState;
    use oasis7_world_state::world_rules::{
        OrganizationCaseV1, OrganizationDispositionPhaseV1, OrganizationProtectionPhaseV1,
        WorldRulesStateV1,
    };

    const MAX: usize = 1 << 20;

    fn source(members: &[&str]) -> World {
        let mut source = World::new();
        for id in ["a", "b", "c", "d"] {
            source.state.agents.insert(
                id.into(),
                AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
            );
        }
        source.state.alliances.insert(
            "prior".into(),
            AllianceState {
                alliance_id: "embedded-prior".into(),
                members: members.iter().map(|id| (*id).into()).collect(),
                charter: "old charter".into(),
                formed_by_agent_id: "a".into(),
                formed_at: 0,
            },
        );
        source
    }

    #[test]
    fn paid_dissolution_observes_the_original_active_war_before_reason_validation() {
        let mut source = source(&["a", "b"]);
        source.state.wars.insert(
            "retained-war".into(),
            serde_json::from_value(serde_json::json!({
                "war_id": "embedded-war-id",
                "initiator_agent_id": "a",
                "aggressor_alliance_id": "other",
                "defender_alliance_id": "prior",
                "objective": "retained wartime state",
                "intensity": 1,
                "active": true,
                "declared_at": 0
            }))
            .unwrap(),
        );
        source.submit_action(Action::DissolveAlliance {
            operator_agent_id: "a".into(),
            alliance_id: "prior".into(),
            reason: "  ".into(),
        });
        let hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                assert!(
                    matches!(&expected, WorldEventBody::Domain(DomainEvent::ActionRejected {
                reason: crate::RejectReason::RuleDenied { notes }, ..
            }) if notes.iter().map(String::as_str).eq(["alliance prior has active war and cannot dissolve"]))
                );
                let paid = frame
                    .prepare_alliance_membership(&front.original, MAX)
                    .unwrap()
                    .unwrap();
                assert_eq!(WorldEventBody::Domain(paid.value().clone()), expected);
            },
        );
    }

    #[test]
    fn current_membership_decisions_match_hot_after_join_leave_and_dissolution() {
        let mut source = source(&["b", "a"]);
        let join = |member: &str| Action::JoinAlliance {
            operator_agent_id: "a".into(),
            alliance_id: " prior ".into(),
            member_agent_id: member.into(),
        };
        for action in [
            join("missing"),
            join("c"),
            join("c"),
            Action::LeaveAlliance {
                operator_agent_id: "c".into(),
                alliance_id: "prior".into(),
                member_agent_id: "b".into(),
            },
            Action::DissolveAlliance {
                operator_agent_id: "c".into(),
                alliance_id: "prior".into(),
                reason: " done ".into(),
            },
            join("d"),
        ] {
            source.submit_action(action);
        }
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                for index in 0..6 {
                    let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                    let expected = hot.action_to_event(&front.original).unwrap();
                    let actual = frame
                        .prepare_alliance_membership(&front.original, MAX)
                        .unwrap()
                        .unwrap();
                    assert_eq!(WorldEventBody::Domain(actual.value().clone()), expected);
                    let denied = matches!(actual.value(), DomainEvent::ActionRejected { .. });
                    assert_eq!(denied, matches!(index, 0 | 2 | 5));
                    if !denied {
                        hot.state
                            .apply_domain_event(actual.value(), hot.state.time)
                            .unwrap();
                        let rows = &mut frame.alliances;
                        frame
                            .control
                            .with_io(|tx, _, _, ctx| {
                                tx.contribute(|_| {
                                    ctx.contribute(|ctx| {
                                        rows.prepare_membership(actual.value(), MAX, ctx)
                                    })
                                })
                            })
                            .unwrap()
                            .apply();
                    }
                    frame
                        .contribute(|ctx| {
                            assert_eq!(
                                frame.alliances.get("prior", ctx)?,
                                hot.state.alliances.get("prior")
                            );
                            Ok(())
                        })
                        .unwrap();
                }
            },
        );
    }

    #[test]
    fn paid_early_organization_guard_precedes_actor_and_reason_validation() {
        let mut source = source(&["a", "b"]);
        let mut rules = WorldRulesStateV1::default();
        let case = OrganizationCaseV1 {
            id: "protection".into(),
            organization_id: "prior".into(),
            founder_id: "a".into(),
            members: source.state.alliances["prior"]
                .members
                .iter()
                .cloned()
                .collect(),
            policy_version: 1,
            revision: 1,
            phase: OrganizationProtectionPhaseV1::Active,
            disposition: OrganizationDispositionPhaseV1::None,
            notified_at: None,
            protected_at: None,
            grants: Default::default(),
            requests: Default::default(),
            stage_receipts: Vec::new(),
        };
        rules.organization_cases.insert(case.id.clone(), case);
        source.state.world_rules = Some(rules);
        source.submit_action(Action::DissolveAlliance {
            operator_agent_id: "absent".into(),
            alliance_id: " prior ".into(),
            reason: " ".into(),
        });
        let hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, memory| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                assert!(
                    matches!(&expected, WorldEventBody::Domain(DomainEvent::ActionRejected{
                reason:RejectReason::RuleDenied {notes},..
            }) if notes==&["organization_estate_requires_case_disposition"])
                );
                let before = memory.used();
                let paid = frame
                    .prepare_alliance_membership(&front.original, MAX)
                    .unwrap()
                    .unwrap();
                assert_eq!(WorldEventBody::Domain(paid.value().clone()), expected);
                drop(paid);
                assert_eq!(memory.used(), before);
                assert!(
                    frame
                        .prepare_alliance_membership(&front.original, 0)
                        .is_err()
                );
                assert_eq!(memory.used(), before);
            },
        );
    }
    use super::super::super::rule_frame::TickRulePrefix;
    use crate::world::capability_authorization_command_stage::RawCommandWorker;
    use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
    use std::{path::Path, sync::atomic::AtomicBool};
    fn worker(cancelled: &AtomicBool) -> RawCommandWorker<'_> {
        RawCommandWorker {
            executable: WorkerExecutableV1::FixturePath(Path::new("no-alliance-rule-module")),
            limits: WorkerLimitsV1 {
                address_space_bytes: MAX as u64,
                max_request_bytes: MAX as u64,
                max_output_bytes: MAX as u64,
                wall_time_ms: 1000,
            },
            cancelled,
            maximum_owned: MAX,
        }
    }

    #[test]
    fn paid_leave_preserves_the_hot_preflight_failure_for_duplicate_legacy_members() {
        let mut source = source(&["a", "b", "b"]);
        source.submit_action(Action::LeaveAlliance {
            operator_agent_id: "a".into(),
            alliance_id: "prior".into(),
            member_agent_id: "b".into(),
        });
        let hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let event = hot.action_to_event(&front.original).unwrap();
                assert!(matches!(
                    event,
                    WorldEventBody::Domain(DomainEvent::AllianceLeft { .. })
                ));
                let Err(WorldError::ResourceBalanceInvalid { reason: expected }) =
                    hot.preflight_domain_event(&event)
                else {
                    panic!("original preflight rejects all duplicate member removals");
                };
                assert!(matches!(
                    frame.prepare_membership(&front.original, MAX),
                Err(PagedActionError::Effects(failure))
                    if matches!(failure.world_error(), Some(WorldError::ResourceBalanceInvalid { reason })
                        if reason == &expected)
                ));
                assert!(frame.commands.stage.is_none());
            },
        );
    }

    #[test]
    fn paid_alliance_membership_and_same_key_refounding_follow_hot_fifo() {
        let mut source = source(&["b", "a", "c"]);
        source.chain_resource_manifest.world_id = "alliance-world".into();
        source.chain_resource_manifest.chain_id = "alliance-chain".into();
        source.chain_resource_manifest.genesis_ref = Some("d".repeat(64));
        for action in [
            Action::JoinAlliance {
                operator_agent_id: "a".into(),
                alliance_id: " prior ".into(),
                member_agent_id: "d".into(),
            },
            Action::LeaveAlliance {
                operator_agent_id: "d".into(),
                alliance_id: "prior".into(),
                member_agent_id: "c".into(),
            },
            Action::DissolveAlliance {
                operator_agent_id: "b".into(),
                alliance_id: " prior ".into(),
                reason: "  voted  ".into(),
            },
            Action::JoinAlliance {
                operator_agent_id: "a".into(),
                alliance_id: "prior".into(),
                member_agent_id: "c".into(),
            },
            Action::FormAlliance {
                proposer_agent_id: "c".into(),
                alliance_id: "prior".into(),
                members: vec![" d ".into()],
                charter: "  new charter  ".into(),
            },
        ] {
            source.submit_action(action);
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
                let mut worker = worker(&cancelled);
                for ordinal in 0..5 {
                    let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                    let expected = hot.action_to_event(&front.original).unwrap();
                    if ordinal == 2 {
                        assert!(
                            matches!(&expected, WorldEventBody::Domain(DomainEvent::AllianceDissolved {
                        former_members, reason, ..
                    }) if former_members.iter().map(String::as_str).eq(["a", "b", "d"]) && reason == "voted")
                        );
                    }
                    hot.preflight_domain_event(&expected).unwrap();
                    hot.append_action_accepted_event(&front.original).unwrap();
                    let id = hot
                        .append_event(expected, Some(CausedBy::Action(front.original.id)))
                        .unwrap();
                    let settled = frame
                        .run_and_settle_front_rule(
                            &front,
                            TickRulePrefix {
                                treasury: &treasury,
                                read_reducer_state: &no_reducer,
                            },
                            &mut worker,
                            &[],
                            MAX,
                        )
                        .unwrap_or_else(|_| panic!("membership Rule admission"));
                    let published = frame
                        .dispatch_settled_action(&front, &mut Some(settled), MAX)
                        .unwrap()
                        .unwrap();
                    let result = published.result();
                    let stage = frame.commands.stage.as_ref().unwrap();
                    assert_eq!(result.id, id);
                    assert_eq!(hot.journal.events[result.index].id, id);
                    assert_eq!(stage.private_event_count(), hot.journal.events.len());
                    for (index, expected) in hot.journal.events.iter().enumerate() {
                        assert_eq!(
                            stage
                                .clone_private_tick_event(frame.control, index, MAX)
                                .unwrap()
                                .value(),
                            expected
                        );
                    }
                    assert_eq!(
                        &*frame.prefix_state_root(8 << 20).unwrap(),
                        &hot.current_state_root_hash().unwrap()
                    );
                    frame
                        .contribute(|ctx| {
                            for (actor, cell) in &hot.state.agents {
                                let actual = frame.agents.read(actor, ctx)?.unwrap();
                                assert_eq!(actual.mailbox().len(ctx)?, cell.mailbox.len());
                                for (index, event) in cell.mailbox.iter().enumerate() {
                                    assert_eq!(actual.mailbox().get(index, ctx)?, Some(event));
                                }
                            }
                            Ok(())
                        })
                        .unwrap();
                }
            },
        );
    }
}
