use crate::World;
pub(crate) use oasis7_runtime_paged_domain_steps::domains::institutions::economic_contract_admission::*;
use crate::{Action, ActionId, DomainEvent, RejectReason, WorldEventBody};

impl World {
    pub(crate) fn is_sc32_economic_contract_open_frozen(&self) -> bool {
        self.sc32_pilot_activation().is_some_and(|active| {
            active.pilot_kind == oasis7_world_state::Sc32PilotKindV1::EconomicContract
        })
    }

    pub(crate) fn action_to_event_policy_economic_contract(
        &self,
        action_id: ActionId,
        action: &Action,
    ) -> WorldEventBody {
        let outcome = decide(
            action,
            self.state.time,
            &mut HotContractReadWithSc32::new(
                &self.state,
                self.is_sc32_economic_contract_open_frozen(),
            ),
        )
        .unwrap()
        .expect("economic contract dispatch");
        WorldEventBody::Domain(match outcome {
            Decision::Open(input) => DomainEvent::EconomicContractOpened {
                creator_agent_id: input.creator.into(),
                contract_id: input.id.into(),
                counterparty_agent_id: input.counterparty.into(),
                fulfillment_kind: *input.fulfillment,
                settlement_kind: *input.kind,
                settlement_amount: input.amount,
                reputation_stake: input.stake,
                expires_at: input.expires_at,
                description: input.description.into(),
            },
            Decision::Accept { id, accepter } => DomainEvent::EconomicContractAccepted {
                accepter_agent_id: accepter.into(),
                contract_id: id.into(),
            },
            Decision::Settle(input) => DomainEvent::EconomicContractSettled {
                operator_agent_id: input.operator.into(),
                contract_id: input.id.into(),
                world_binding: self.world_rule_binding(),
                success: true,
                transfer_amount: input.transfer,
                tax_amount: input.tax,
                notes: input.notes.into(),
                creator_reputation_delta: input.reward_creator,
                counterparty_reputation_delta: input.reward_counterparty,
            },
            Decision::Reject(reason) => DomainEvent::ActionRejected {
                action_id,
                reason: match reason {
                    Denial::MissingAgent(id) => RejectReason::AgentNotFound {
                        agent_id: id.into(),
                    },
                    Denial::InvalidAmount(amount) => RejectReason::InvalidAmount { amount },
                    Denial::Insufficient {
                        agent,
                        kind,
                        requested,
                        available,
                    } => RejectReason::InsufficientResource {
                        agent_id: agent.into(),
                        kind,
                        requested,
                        available,
                    },
                    Denial::Rule(note) => RejectReason::RuleDenied {
                        notes: vec![note.to_string()],
                    },
                },
            },
        })
    }
}
