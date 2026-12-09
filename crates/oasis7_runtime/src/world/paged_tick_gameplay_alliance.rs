//! Paid FormAlliance admission using the original canonical founding decision.
use super::{
    FrontData, TickFrame,
    agents::{AgentRows, pay_lookup},
};
use crate::WorldState;
use crate::world::{
    gameplay_alliance_admission::{Denial, FormRequest, Read, evaluate},
    paged_actions::PagedActionError,
    paid_diagnostic,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, DomainEventParts, OwnedTickDomainEvent, OwnedTickEnvelope,
    RejectReasonParts, TickTextList,
};

type Result<T> = std::result::Result<T, PagedActionError>;

struct Paid<'a, 'loan, 'ctx, C> {
    actors: &'a AgentRows<'a>,
    state: &'a WorldState,
    ctx: &'loan mut ControlPageContext<'ctx, C>,
}

impl<'a, C: FnMut() -> bool> Read<'a> for Paid<'a, '_, '_, C> {
    type Error = PagedActionError;

    fn work(&mut self, visits: u64, bytes: u64) -> Result<()> {
        Ok(self.ctx.charge_work(visits, bytes)?)
    }

    fn actor_exists(&mut self, actor: &str) -> Result<bool> {
        self.actors.build_actor_exists(actor, self.ctx)
    }

    fn alliance_exists(&mut self, id: &str) -> Result<bool> {
        pay_lookup(self.state.alliances.len(), id, self.ctx)?;
        Ok(self.state.alliances.contains_key(id))
    }

    fn current_alliance(&mut self, actor: &str) -> Result<Option<&'a str>> {
        for (key, row) in &self.state.alliances {
            self.ctx.charge_work(1, 0)?;
            for member in &row.members {
                self.ctx
                    .charge_work(1, member.len().min(actor.len()) as u64)?;
                if actor == member {
                    return Ok(Some(key.as_str()));
                }
            }
        }
        Ok(None)
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600 installs the resulting original through the paid alliance reducer.
    pub(super) fn prepare_form_alliance(
        &self,
        front: &FrontData,
        selected: Option<&OwnedTickEnvelope>,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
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
                    "ordinary alliance selected original",
                ));
            }
            let action = selected.map_or(&front.original.action, |selected| {
                &selected.envelope().action
            });
            let Some(request) = FormRequest::from_action(action) else {
                return Ok(None);
            };
            match evaluate(
                &request,
                &mut Paid {
                    actors: &self.agents,
                    state: &self.base.state,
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
                Err(denial) => reject(action_id, denial, maximum, ctx).map(Some),
            }
        })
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

#[cfg(test)]
mod tests {
    use super::super::build_factory::tests::with_frame;
    use crate::{Action, AgentCell, DomainEvent, World, WorldEventBody, agent_state::AgentState};
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_world_state::gameplay_state::AllianceState;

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
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                for index in 0..6 {
                    let front = frame
                        .next_governance_front(MAXIMUM, MAXIMUM)
                        .unwrap()
                        .unwrap();
                    let paid = frame
                        .prepare_form_alliance(&front, None, MAXIMUM)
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
                }
            },
        );
    }
}
