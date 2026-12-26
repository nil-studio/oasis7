//! Atomic same-slot composition of terminal claims and any funded upkeep.

use super::super::{
    agents::{PreparedBuildActor, pay_lookup},
    claims::PreparedClaimDeletion,
    starter_claims::PreparedTerminalTokens,
};
use super::{
    AgentClaimState, AgentRows, ClaimRows, ClaimTerminalDue, DomainEvent, DomainEventParts,
    ECOSYSTEM, MaterialLedgerId, MemoryClass, OwnedTickDomainEvent, PaidClaimDueEvents,
    PaidClaimRow, PaidDue, PreparedDue, PreparedTokens, RestrictedStarterClaimGrantState, Result,
    StarterRows, claim_event_keys,
};
use oasis7_world_state::world::agent_claim_terminal_replay::{
    AgentClaimTerminalEvent, AgentClaimTerminalReplayError, ClaimTerminalRead,
    claim_terminal_refund_source,
};

pub(super) struct TerminalPrelude<'a> {
    pub(super) first: OwnedTickDomainEvent,
    pub(super) row: PaidClaimRow<'a>,
    pub(super) tokens: PreparedTokens,
}

pub(super) struct PreparedTerminalEffects {
    deletion: PreparedClaimDeletion,
    tokens: PreparedTerminalTokens,
    actor: PreparedBuildActor,
}

impl PreparedTerminalEffects {
    pub(super) fn apply(
        self,
        claims: &mut ClaimRows<'_>,
        tokens: &mut StarterRows<'_>,
        actors: &mut AgentRows<'_>,
    ) {
        self.deletion.apply(claims);
        self.tokens.apply(tokens);
        self.actor.apply(actors);
    }
}

pub(super) fn is_terminal(event: &DomainEvent) -> bool {
    matches!(
        event,
        DomainEvent::AgentClaimReleased { .. } | DomainEvent::AgentClaimReclaimed { .. }
    )
}

impl<'view, C: FnMut() -> bool> PaidDue<'view, '_, '_, '_, C> {
    fn grant(
        &mut self,
        claim: &AgentClaimState,
    ) -> Result<Option<&'view RestrictedStarterClaimGrantState>> {
        if claim
            .claim_bond_restricted_source_treasury_bucket_id
            .is_some()
        {
            return Ok(None);
        }
        let owner = claim.claim_owner_id.as_str();
        if let Some(grant) = self.tokens.accepted_grant(owner, self.ctx)? {
            return Ok(Some(grant));
        }
        let grants = self.terminal_grants.expect("terminal producer is enabled");
        for &(key, grant) in grants.iter().rev() {
            self.ctx
                .charge_work(1, key.len().saturating_add(owner.len()) as u64)?;
            if key == owner {
                return Ok(grant);
            }
        }
        let base = &self
            .actors
            .projection_base()
            .state
            .restricted_starter_claim_grants;
        pay_lookup(base.len(), owner, self.ctx)?;
        Ok(base.get(owner))
    }

    #[allow(clippy::useless_conversion)]
    pub(super) fn terminal_event(
        &mut self,
        source: &AgentClaimState,
        choice: ClaimTerminalDue,
    ) -> Result<OwnedTickDomainEvent> {
        let grant = self.grant(source)?;
        let (sink, bucket) = claim_terminal_refund_source(source, grant);
        // A bad retained bond formats only static text and integer values.
        let _diagnostic = self
            .ctx
            .memory_budget()
            .reserve(512, MemoryClass::Ordinary)?;
        let amounts = match choice.amounts(source) {
            Ok(amounts) => amounts,
            Err(reason) => return Err(self.replay_error(reason)?),
        };
        let actor = source.claim_owner_id.as_str();
        let target = source.target_agent_id.as_str();
        let bucket = bucket.unwrap_or_default();
        let parts = match choice {
            ClaimTerminalDue::Release => DomainEventParts::AgentClaimReleased {
                claimer_agent_id: actor,
                target_agent_id: target,
                released_at_epoch: self.epoch,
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
                refunded_bond_restricted_sink: &sink,
                refunded_bond_restricted_sink_bucket_id: bucket,
            },
            ClaimTerminalDue::Reclaim { reason, arrears } => {
                DomainEventParts::AgentClaimReclaimed {
                    claimer_agent_id: actor,
                    target_agent_id: target,
                    reclaimed_at_epoch: self.epoch,
                    reason,
                    upkeep_arrears_amount: arrears.try_into().unwrap_or_default(),
                    collected_upkeep_amount: amounts.collected.try_into().unwrap_or_default(),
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
                    refunded_bond_restricted_sink: &sink,
                    refunded_bond_restricted_sink_bucket_id: bucket,
                }
            }
        };
        Ok(self
            .ctx
            .construct_tick_domain_event_body(parts, self.maximum)?)
    }

    pub(super) fn prepare_terminal(
        &mut self,
        event: OwnedTickDomainEvent,
        prelude: Option<TerminalPrelude<'view>>,
    ) -> Result<PreparedDue> {
        let terminal = match AgentClaimTerminalEvent::from_domain_event(event.value()) {
            Ok(terminal) => terminal,
            Err(reason) => return Err(self.replay_error(reason)?),
        };
        let (actor, target, epoch) = terminal.publication();
        self.require_actor(actor)?;
        let raw = match &prelude {
            Some(before) => {
                let alias = &before.row.value.target_agent_id;
                self.ctx
                    .charge_work(1, alias.len().saturating_add(target.len()) as u64)?;
                if alias == target {
                    Some(&before.row.value)
                } else {
                    self.raw(target)?
                }
            }
            None => self.raw(target)?,
        };
        self.fund_owner_comparison(actor, raw)?;
        let grant = match raw {
            Some(row) if row.claim_owner_id == actor => self.grant(row)?,
            _ => None,
        };
        if let Some(row) = raw {
            let expected = claim_terminal_refund_source(row, grant)
                .1
                .unwrap_or_default();
            self.ctx.charge_work(
                1,
                expected
                    .len()
                    .saturating_add(terminal_bucket(event.value()).len()) as u64,
            )?;
        }
        let (account, supply, staged_ecosystem) = if let Some(before) = &prelude {
            let (previous_owner, _) = claim_event_keys(before.first.value());
            self.ctx
                .charge_work(1, previous_owner.len().saturating_add(actor.len()) as u64)?;
            if previous_owner != actor {
                return Err(self.replay_error("claim terminal followup owner changed")?);
            }
            let (account, supply, ecosystem) = before.tokens.projected();
            (Some(account), supply, ecosystem)
        } else {
            (
                self.tokens.account(actor, self.ctx)?,
                self.tokens.supply(self.ctx)?,
                None,
            )
        };
        let plan = match terminal.prepare(
            ClaimTerminalRead {
                claim: raw,
                account,
                supply,
                grant,
            },
            |bucket| {
                if bucket == ECOSYSTEM
                    && let Some(value) = staged_ecosystem
                {
                    self.ctx.charge_work(1, bucket.len() as u64)?;
                    return Ok(value);
                }
                self.tokens.treasury(bucket, self.ctx)
            },
        ) {
            Ok(plan) => plan,
            Err(AgentClaimTerminalReplayError::Rule(reason)) => {
                return Err(self.replay_error(reason)?);
            }
            Err(AgentClaimTerminalReplayError::Source(error)) => return Err(error),
        };
        let tokens = self.tokens.prepare_terminal_token_write(
            actor,
            plan,
            staged_ecosystem,
            self.maximum,
            self.ctx,
        )?;
        let deletion =
            self.claims
                .prepare_terminal_delete(target, epoch, self.maximum, self.ctx)?;
        let activity = self
            .actors
            .prepare_build_actor(actor, None, self.now, self.ctx)?;
        let materials = self.mats.prepare_ledger_writes(
            &MaterialLedgerId::World,
            std::iter::empty,
            false,
            self.maximum,
            self.ctx,
        )?;
        let (claim, events) = match prelude {
            Some(before) => {
                let alias = &before.row.value.target_agent_id;
                self.ctx
                    .charge_work(1, alias.len().saturating_add(target.len()) as u64)?;
                let claim = if alias == target {
                    None
                } else {
                    Some(
                        self.claims
                            .prepare_due_row(before.row, Some(self.epoch), self.ctx)?,
                    )
                };
                (
                    claim,
                    PaidClaimDueEvents {
                        first: before.first,
                        followup: Some(event),
                    },
                )
            }
            None => (
                None,
                PaidClaimDueEvents {
                    first: event,
                    followup: None,
                },
            ),
        };
        Ok(PreparedDue {
            events,
            claim,
            tokens: None,
            terminal: Some(PreparedTerminalEffects {
                deletion,
                tokens,
                actor: activity,
            }),
            materials,
        })
    }
}

fn terminal_bucket(event: &DomainEvent) -> &str {
    match event {
        DomainEvent::AgentClaimReleased {
            refunded_bond_restricted_sink_bucket_id,
            ..
        }
        | DomainEvent::AgentClaimReclaimed {
            refunded_bond_restricted_sink_bucket_id,
            ..
        } => refunded_bond_restricted_sink_bucket_id,
        _ => unreachable!("native terminal refund bucket"),
    }
}
