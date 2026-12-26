use super::super::agent_claims::split_agent_claim_spend;
use super::super::{AgentClaimState, DomainEvent, WorldError, WorldEvent, WorldEventBody};
use super::World;
use super::claim_due_decision::{
    ClaimDue, ClaimDueError, ClaimDueRead, ClaimTerminalDue, decide_due_claim,
    decide_release_or_idle,
};
use crate::agent_claims::AgentClaimFundingSplit;
use std::convert::Infallible;

struct HotClaimDueRead<'a>(&'a World);

impl ClaimDueRead for HotClaimDueRead<'_> {
    type Error = Infallible;

    fn funding(
        &mut self,
        claim: &AgentClaimState,
        amount: u128,
    ) -> Result<Option<AgentClaimFundingSplit>, Self::Error> {
        Ok(split_agent_claim_spend(
            claim.slot_index,
            self.0.main_token_liquid_balance(&claim.claim_owner_id),
            self.0
                .main_token_restricted_starter_claim_balance(&claim.claim_owner_id),
            amount,
        )
        .ok())
    }

    fn last_control_epoch(&mut self, target: &str) -> Result<u64, Self::Error> {
        Ok(self.0.agent_last_control_epoch(target))
    }
}

impl World {
    pub fn agent_claim(&self, target_agent_id: &str) -> Option<&AgentClaimState> {
        self.state.agent_claims.get(target_agent_id)
    }

    pub fn claimed_agent_count(&self, claimer_agent_id: &str) -> usize {
        self.state
            .agent_claims
            .values()
            .filter(|claim| claim.claim_owner_id == claimer_agent_id)
            .count()
    }

    pub(super) fn process_agent_claim_epochs(&mut self) -> Result<Vec<WorldEvent>, WorldError> {
        let current_epoch = self.current_agent_claim_epoch();
        if current_epoch <= self.state.agent_claim_last_processed_epoch {
            return Ok(Vec::new());
        }

        let mut emitted = Vec::new();
        let claims = self
            .state
            .agent_claims
            .values()
            .cloned()
            .collect::<Vec<_>>();

        for claim in claims {
            self.process_agent_claim_epoch(current_epoch, &claim, &mut emitted)?;
        }

        self.state.agent_claim_last_processed_epoch = current_epoch;
        Ok(emitted)
    }

    fn process_agent_claim_epoch(
        &mut self,
        current_epoch: u64,
        claim: &AgentClaimState,
        emitted: &mut Vec<WorldEvent>,
    ) -> Result<(), WorldError> {
        let Some(event) = self.prepare_agent_claim_epoch_event(current_epoch, claim)? else {
            return Ok(());
        };
        let target_agent_id = claim.target_agent_id.clone();
        let upkeep_settled = matches!(event, DomainEvent::AgentClaimUpkeepSettled { .. });
        self.append_agent_claim_event(event, emitted)?;

        if upkeep_settled {
            let Some(refreshed_claim) = self.state.agent_claims.get(&target_agent_id) else {
                return Ok(());
            };
            if let Some(followup) =
                self.prepare_agent_claim_release_or_idle_event(current_epoch, refreshed_claim)?
            {
                self.append_agent_claim_event(followup, emitted)?;
            }
        }
        Ok(())
    }

    fn prepare_agent_claim_epoch_event(
        &self,
        current_epoch: u64,
        claim: &AgentClaimState,
    ) -> Result<Option<DomainEvent>, WorldError> {
        let Some(latest) = self.state.agent_claims.get(&claim.target_agent_id) else {
            return Ok(None);
        };
        let choice = decide_due_claim(current_epoch, latest, &mut HotClaimDueRead(self)).map_err(
            |error| match error {
                ClaimDueError::Amount(reason) => WorldError::ResourceBalanceInvalid {
                    reason: reason.to_string(),
                },
                ClaimDueError::Read(never) => match never {},
            },
        )?;
        choice
            .map(|choice| self.claim_due_event(current_epoch, latest, choice))
            .transpose()
    }

    fn prepare_agent_claim_release_or_idle_event(
        &self,
        current_epoch: u64,
        claim: &AgentClaimState,
    ) -> Result<Option<DomainEvent>, WorldError> {
        let choice = decide_release_or_idle(current_epoch, claim, &mut HotClaimDueRead(self))
            .unwrap_or_else(|never| match never {});
        choice
            .map(|choice| self.claim_due_event(current_epoch, claim, choice))
            .transpose()
    }

    #[allow(clippy::useless_conversion)]
    fn claim_due_event(
        &self,
        epoch: u64,
        claim: &AgentClaimState,
        choice: ClaimDue,
    ) -> Result<DomainEvent, WorldError> {
        Ok(match choice {
            ClaimDue::Upkeep {
                charged_epochs,
                amount,
                funding,
            } => DomainEvent::AgentClaimUpkeepSettled {
                activity_contract_version: 1,
                claimer_agent_id: claim.claim_owner_id.clone(),
                target_agent_id: claim.target_agent_id.clone(),
                settled_at_epoch: epoch,
                charged_epochs,
                amount: amount.try_into().unwrap_or_default(),
                restricted_spent_amount: funding.restricted_amount.try_into().unwrap_or_default(),
                liquid_spent_amount: funding.liquid_amount.try_into().unwrap_or_default(),
                upkeep_paid_through_epoch: epoch,
            },
            ClaimDue::Grace {
                delinquent,
                deadline,
                arrears,
            } => DomainEvent::AgentClaimEnteredGrace {
                claimer_agent_id: claim.claim_owner_id.clone(),
                target_agent_id: claim.target_agent_id.clone(),
                delinquent_since_epoch: delinquent,
                grace_deadline_epoch: deadline,
                upkeep_arrears_amount: arrears.try_into().unwrap_or_default(),
            },
            ClaimDue::IdleWarning { forced } => DomainEvent::AgentClaimIdleWarning {
                claimer_agent_id: claim.claim_owner_id.clone(),
                target_agent_id: claim.target_agent_id.clone(),
                warning_emitted_at_epoch: epoch,
                forced_reclaim_at_epoch: forced,
            },
            ClaimDue::Terminal(terminal) => {
                let refund_sink = self.restricted_starter_claim_refund_sink_for_claim(claim);
                let amounts = terminal
                    .amounts(claim)
                    .map_err(|reason| WorldError::ResourceBalanceInvalid { reason })?;
                match terminal {
                    ClaimTerminalDue::Release => DomainEvent::AgentClaimReleased {
                        claimer_agent_id: claim.claim_owner_id.clone(),
                        target_agent_id: claim.target_agent_id.clone(),
                        released_at_epoch: epoch,
                        refunded_bond_amount: amounts.refunded.try_into().unwrap_or_default(),
                        refunded_bond_restricted_amount: amounts
                            .split
                            .restricted_amount
                            .try_into()
                            .unwrap_or_default(),
                        refunded_bond_liquid_amount: amounts
                            .split
                            .liquid_amount
                            .try_into()
                            .unwrap_or_default(),
                        refunded_bond_restricted_sink: refund_sink.sink,
                        refunded_bond_restricted_sink_bucket_id: refund_sink
                            .treasury_bucket_id
                            .unwrap_or_default(),
                    },
                    ClaimTerminalDue::Reclaim { reason, arrears } => {
                        DomainEvent::AgentClaimReclaimed {
                            claimer_agent_id: claim.claim_owner_id.clone(),
                            target_agent_id: claim.target_agent_id.clone(),
                            reclaimed_at_epoch: epoch,
                            reason: reason.into(),
                            upkeep_arrears_amount: arrears.try_into().unwrap_or_default(),
                            collected_upkeep_amount: amounts
                                .collected
                                .try_into()
                                .unwrap_or_default(),
                            penalty_amount: amounts.penalty.try_into().unwrap_or_default(),
                            refunded_bond_amount: amounts.refunded.try_into().unwrap_or_default(),
                            refunded_bond_restricted_amount: amounts
                                .split
                                .restricted_amount
                                .try_into()
                                .unwrap_or_default(),
                            refunded_bond_liquid_amount: amounts
                                .split
                                .liquid_amount
                                .try_into()
                                .unwrap_or_default(),
                            refunded_bond_restricted_sink: refund_sink.sink,
                            refunded_bond_restricted_sink_bucket_id: refund_sink
                                .treasury_bucket_id
                                .unwrap_or_default(),
                        }
                    }
                }
            }
        })
    }

    #[cfg(test)]
    pub(crate) fn prepared_next_agent_claim_event_for_test(
        &self,
        target_agent_id: &str,
        at_tick: u64,
    ) -> Result<Option<DomainEvent>, WorldError> {
        let Some(claim) = self.state.agent_claims.get(target_agent_id) else {
            return Ok(None);
        };
        self.prepare_agent_claim_epoch_event(self.agent_claim_epoch_for_tick(at_tick), claim)
    }

    fn current_agent_claim_epoch(&self) -> u64 {
        self.agent_claim_epoch_for_tick(self.state.time)
    }

    fn agent_last_control_epoch(&self, target_agent_id: &str) -> u64 {
        self.state
            .agents
            .get(target_agent_id)
            .map(|cell| self.agent_claim_epoch_for_tick(cell.last_active))
            .unwrap_or_else(|| self.current_agent_claim_epoch())
    }

    fn agent_claim_epoch_for_tick(&self, tick: u64) -> u64 {
        let epoch_length = self.governance_execution_policy().epoch_length_ticks.max(1);
        tick / epoch_length
    }

    fn append_agent_claim_event(
        &mut self,
        event: DomainEvent,
        emitted: &mut Vec<WorldEvent>,
    ) -> Result<(), WorldError> {
        self.append_event(WorldEventBody::Domain(event), None)?;
        if let Some(event) = self.journal.events.last() {
            emitted.push(event.clone());
        }
        Ok(())
    }
}

// Historical v0 acquisition fixture: upkeep/replay regressions must continue
// covering worlds with pre-industrial claims, without reopening the v1 action.
#[cfg(test)]
impl World {
    pub(crate) fn append_legacy_claim_fixture(&mut self, owner: &str, target: &str) {
        let q = crate::agent_claim_quote(
            self.state
                .reputation_scores
                .get(owner)
                .copied()
                .unwrap_or(0),
            self.claimed_agent_count(owner),
        )
        .unwrap();
        let mut data = serde_json::to_value(&q)
            .unwrap()
            .as_object()
            .unwrap()
            .clone();
        data.remove("claim_cap");
        data.extend(serde_json::json!({
            "claimer_agent_id":owner,"target_agent_id":target,
            "upfront_restricted_spent_amount":0,
            "upfront_liquid_spent_amount":q.activation_fee_amount+q.claim_bond_amount+q.upkeep_per_epoch,
            "auto_issued_restricted_amount":0,
            "auto_issued_restricted_source_treasury_bucket_id":null,
            "claim_bond_locked_restricted_amount":0,
            "claim_bond_locked_liquid_amount":q.claim_bond_amount,
            "claimed_at_epoch":self.current_governance_epoch(),
            "upkeep_paid_through_epoch":self.current_governance_epoch()
        }).as_object().unwrap().clone());
        let event: DomainEvent =
            serde_json::from_value(serde_json::json!({"type":"AgentClaimed","data":data})).unwrap();
        self.append_event(WorldEventBody::Domain(event), None)
            .unwrap();
    }
}
