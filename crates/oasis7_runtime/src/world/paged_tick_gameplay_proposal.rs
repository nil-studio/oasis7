//! Prepare the native gameplay proposal result before its separate paid install.
use super::{FrontData, TickFrame, agents::pay_lookup};
use crate::world::gameplay_proposal_admission::{ProposalRequest, prepare_paid};
use crate::world::paged_actions::PagedActionError;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_world_state::control_page_cbor::{OwnedTickDomainEvent, OwnedTickEnvelope};

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600 wires the resulting event into the paid proposal and vote
    // banks before another front is allowed to consume its admitted snapshot.
    pub(super) fn prepare_gameplay_open_proposal(
        &self,
        front: &FrontData,
        selected: Option<&OwnedTickEnvelope>,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>, PagedActionError> {
        self.contribute(|ctx| {
            ctx.charge_work(2, 0)?;
            let action_id = front.original.id;
            if !front.original.uses_budget(ctx.memory_budget())
                || selected.is_some_and(|envelope| {
                    !envelope.uses_budget(ctx.memory_budget())
                        || envelope.envelope().id != action_id
                })
            {
                return Err(PagedActionError::Invalid(
                    "governance proposal selected original",
                ));
            }
            let action = selected.map_or(&front.original.action, |envelope| {
                &envelope.envelope().action
            });
            let Some(input) = ProposalRequest::from_action(action_id, action) else {
                return Ok(None);
            };
            prepare_paid(
                input,
                self.clock.time(),
                maximum,
                |actor, ctx| self.agents.build_actor_exists(actor, ctx),
                |key, ctx| {
                    let proposals = &self.base.state.governance_proposals;
                    pay_lookup(proposals.len(), key, ctx)?;
                    Ok(proposals.contains_key(key))
                },
                ctx,
            )
            .map(Some)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::build_factory::tests::with_frame;
    use crate::{Action, AgentCell, DomainEvent, World, WorldEventBody, agent_state::AgentState};
    use oasis7_agent_api::world_action::GeoPos;

    const MAX: usize = 1 << 20;

    fn request(proposer: &str, title: &str) -> Action {
        Action::OpenGovernanceProposal {
            proposer_agent_id: proposer.into(),
            proposal_key: " governance ".into(),
            title: title.into(),
            description: " details ".into(),
            options: vec![
                " later ".into(),
                "first".into(),
                " ".into(),
                "first ".into(),
            ],
            voting_window_ticks: 20,
            quorum_weight: 5,
            pass_threshold_bps: 9_000,
        }
    }

    #[test]
    fn original_proposal_admission_is_identical_under_the_paid_tick_clock() {
        let mut source = World::new();
        source.state.agents.insert(
            "actor".into(),
            AgentCell::new(AgentState::new("actor", GeoPos::new(0, 0, 0)), 0),
        );
        source.submit_action(request("absent", ""));
        source.submit_action(request("actor", ""));
        source.submit_action(request("actor", " title "));
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                for index in 0..3 {
                    let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                    let event = frame
                        .prepare_gameplay_open_proposal(&front, None, MAX)
                        .unwrap()
                        .unwrap();
                    let expected = hot.action_to_event(&front.original).unwrap();
                    assert_eq!(WorldEventBody::Domain(event.value().clone()), expected);
                    if index == 2 {
                        assert!(matches!(
                            event.value(),
                            DomainEvent::GovernanceProposalOpened { proposal_key, options, closes_at, .. }
                                if proposal_key == "governance" && options == &["first", "later"]
                                    && *closes_at == frame.clock.time() + 20
                        ));
                    }
                }
            },
        );
    }
}
