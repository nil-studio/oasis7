//! Fund the exact UpdateGameplayPolicy outcome from current Actor and governance rows.
use super::{FrontData, TickFrame, agents::pay_lookup, build_factory::MapGrowth};
use crate::world::{
    gameplay_policy_admission::{PolicyDenial, PolicyRequest, authorizes, initial_checks},
    paged_actions::PagedActionError,
    paid_diagnostic,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, OwnedTickEnvelope,
    RejectReasonParts, TickTextList,
};
use std::{collections::BTreeSet, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;

struct Names<'a> {
    ordered: BTreeSet<&'a str>,
    nodes: Option<MemoryReservation>,
}

fn normalize<'a, C: FnMut() -> bool>(
    values: &'a [String],
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
    mut validate: impl FnMut(&str, &mut ControlPageContext<'_, C>) -> Result<bool>,
) -> Result<std::result::Result<Names<'a>, PolicyDenial<'a>>> {
    let mut ordered = BTreeSet::new();
    let mut nodes = None;
    for text in values {
        ctx.charge_work(1, text.len() as u64)?;
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        if !validate(text, ctx)? {
            return Ok(Err(PolicyDenial::MissingAgent(text)));
        }
        pay_lookup(ordered.len(), text, ctx)?;
        if ordered.contains(text) {
            continue;
        }
        let count = ordered.len().checked_add(1).ok_or_else(invalid)?;
        let bytes = requested_btree_bytes::<&str, ()>(count).ok_or_else(invalid)?;
        if bytes > maximum {
            return Err(invalid());
        }
        pay_lookup(count, text, ctx)?;
        MapGrowth::prepare::<&str, (), _>(count, nodes.as_ref(), ctx)?.apply(&mut nodes);
        ordered.insert(text);
    }
    Ok(Ok(Names { ordered, nodes }))
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600 hands the original result to the funded policy reducer.
    pub(super) fn prepare_gameplay_policy(
        &self,
        front: &FrontData,
        selected: Option<&OwnedTickEnvelope>,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(2, size_of::<crate::ActionEnvelope>() as u64)?;
            if !front.original.uses_budget(ctx.memory_budget())
                || selected.is_some_and(|value| {
                    value.envelope().id != front.original.id
                        || !value.uses_budget(ctx.memory_budget())
                })
            {
                return Err(invalid());
            }
            let action_id = front.original.id;
            let action = selected.map_or(&front.original.action, |value| &value.envelope().action);
            let Some(request) = PolicyRequest::from_action(action) else {
                return Ok(None);
            };
            if let Err(denial) = initial_checks(
                request,
                ctx,
                |id, ctx| self.agents.build_actor_exists(id, ctx),
                |operator, ctx| {
                    // Only the later gameplay tail can finalize a newly opened proposal.
                    for row in self.base.state.governance_proposals.values() {
                        ctx.charge_work(2, row.proposer_agent_id.len().min(operator.len()) as u64)?;
                        if authorizes(row, operator) {
                            return Ok(true);
                        }
                    }
                    Ok(false)
                },
            )? {
                return reject(action_id, denial, maximum, ctx).map(Some);
            }
            let blocked = match normalize(request.blocked, maximum, ctx, |id, ctx| {
                self.agents.build_actor_exists(id, ctx)
            })? {
                Ok(blocked) => blocked,
                Err(denial) => return reject(action_id, denial, maximum, ctx).map(Some),
            };
            let forbidden = match normalize(request.forbidden, maximum, ctx, |_, _| Ok(true))? {
                Ok(forbidden) => forbidden,
                Err(denial) => return reject(action_id, denial, maximum, ctx).map(Some),
            };
            let count = blocked
                .ordered
                .len()
                .checked_add(forbidden.ordered.len())
                .ok_or_else(invalid)?;
            let bytes = count.checked_mul(size_of::<&str>()).ok_or_else(invalid)?;
            let total = [blocked.nodes.as_ref(), forbidden.nodes.as_ref()]
                .into_iter()
                .flatten()
                .try_fold(bytes, |sum, fee| {
                    sum.checked_add(fee.bytes()).ok_or_else(invalid)
                })?;
            if total > maximum {
                return Err(invalid());
            }
            ctx.charge_work(count as u64, bytes as u64)?;
            let _view = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            let blocked_agents: Vec<_> = blocked.ordered.iter().copied().collect();
            let forbidden_location_ids: Vec<_> = forbidden.ordered.iter().copied().collect();
            if blocked_agents.capacity() != blocked.ordered.len()
                || forbidden_location_ids.capacity() != forbidden.ordered.len()
            {
                return Err(invalid());
            }
            Ok(Some(ctx.construct_tick_domain_event_body(
                DomainEventParts::GameplayPolicyUpdated {
                    operator_agent_id: request.operator,
                    electricity_tax_bps: request.electricity_tax,
                    data_tax_bps: request.data_tax,
                    power_trade_fee_bps: request.power_fee,
                    max_open_contracts_per_agent: request.contract_quota,
                    blocked_agents: TickTextList::Texts(&blocked_agents),
                    forbidden_location_ids: TickTextList::Texts(&forbidden_location_ids),
                },
                maximum,
            )?))
        })
    }
}

fn reject<C: FnMut() -> bool>(
    action_id: u64,
    denial: PolicyDenial<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let (note, _fee);
    let notes;
    let reason = match denial {
        PolicyDenial::MissingAgent(agent_id) => RejectReasonParts::AgentNotFound { agent_id },
        denial => {
            (note, _fee) = paid_diagnostic::prepare(
                format_args!("{denial}"),
                size_of::<String>(),
                maximum,
                "gameplay policy diagnostic extent",
                ctx,
            )?;
            notes = [&*note];
            RejectReasonParts::RuleDenied {
                notes: TickTextList::Texts(&notes),
            }
        }
    };
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::ActionRejected { action_id, reason },
        maximum,
    )?)
}

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("tick gameplay policy capacity or source pool")
}

#[cfg(test)]
mod tests {
    use super::super::build_factory::tests::with_frame;
    use crate::{Action, AgentCell, DomainEvent, World, WorldEventBody, agent_state::AgentState};
    use oasis7_agent_api::world_action::GeoPos;

    fn action(operator: &str, tax: u16, quota: u16, blocked: &[&str]) -> Action {
        Action::UpdateGameplayPolicy {
            operator_agent_id: operator.into(),
            electricity_tax_bps: tax,
            data_tax_bps: 300,
            power_trade_fee_bps: 200,
            max_open_contracts_per_agent: quota,
            blocked_agents: blocked.iter().map(|text| (*text).into()).collect(),
            forbidden_location_ids: vec![" z ".into(), "a".into(), " ".into(), "a ".into()],
        }
    }

    #[test]
    fn ordinary_policy_admission_matches_hot_first_denials_and_canonical_names() {
        const MAX: usize = 8 << 20;
        let mut source = World::new();
        for actor in ["operator", "other"] {
            source.state.agents.insert(
                actor.into(),
                AgentCell::new(AgentState::new(actor, GeoPos::new(1, 0, 0)), 0),
            );
        }
        for event in [
            DomainEvent::GovernanceProposalOpened {
                proposer_agent_id: "operator".into(),
                proposal_key: "policy".into(),
                title: "policy".into(),
                description: String::new(),
                options: vec!["pass".into(), "reject".into()],
                voting_window_ticks: 1,
                closes_at: 1,
                quorum_weight: 1,
                pass_threshold_bps: 1,
            },
            DomainEvent::GovernanceProposalFinalized {
                proposal_key: "policy".into(),
                winning_option: Some("pass".into()),
                winning_weight: 3,
                total_weight: 3,
                passed: true,
            },
        ] {
            source.state.apply_domain_event(&event, 0).unwrap();
        }
        for proposed in [
            action("absent", 10_001, 0, &["missing"]),
            action("other", 10_001, 0, &["missing"]),
            action("operator", 10_001, 0, &["missing"]),
            action("operator", 10_000, 0, &["missing"]),
            action("operator", 10_000, 64, &["missing"]),
            action(
                "operator",
                10_000,
                64,
                &[" other ", "operator", " ", "other"],
            ),
        ] {
            source.submit_action(proposed);
        }
        let hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                for index in 0..6 {
                    let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                    let event = frame
                        .prepare_gameplay_policy(&front, None, MAX)
                        .unwrap()
                        .unwrap();
                    let expected = hot.action_to_event(&front.original).unwrap();
                    assert_eq!(WorldEventBody::Domain(event.value().clone()), expected);
                    if index == 5 {
                        assert!(matches!(
                            event.value(),
                            DomainEvent::GameplayPolicyUpdated { blocked_agents, forbidden_location_ids, .. }
                            if blocked_agents == &["operator", "other"] && forbidden_location_ids == &["a", "z"]
                        ));
                    }
                }
            },
        );
    }
}
