//! Real native ClaimAgent event preparation ahead of atomic monetary replay.
use super::{
    FrontData, TickFrame,
    agents::{AgentRows, pay_lookup},
};
use crate::world::{
    claim_acquisition_admission::{
        AcquisitionRead, ClaimAcquisition, ClaimFunding, Denial, LIVEOPS, decide_acquisition,
    },
    paged_actions::PagedActionError,
    paid_diagnostic,
};
use crate::{
    Action, MainTokenAccountBalance, RestrictedStarterClaimGrantState,
    RestrictedStarterClaimGrantStatus, WorldState,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_world_state::{
    control_page_cbor::{
        ControlPageContext, ControlPageError, DomainEventParts, OwnedTickDomainEvent,
        RejectReasonParts, TickTextList,
    },
    world_rules::industrial_claim_read::{
        ClaimAcquisitionMeter, ClaimAcquisitionRead, ClaimAcquisitionStages, ClaimOccupancy,
    },
};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, PagedActionError>;
const CAPACITY: &str = "tick industrial claim capacity or source pool";
type Staged<'a, T> = &'a [(&'a str, Option<&'a T>)];

/// Qualified earlier effect loans, in application order at their outer keys.
#[derive(Clone, Copy, Default)]
pub(super) struct AcquisitionStages<'a> {
    pub(super) claims: ClaimAcquisitionStages<'a>,
    pub(super) reputation: Staged<'a, i64>,
    pub(super) accounts: Staged<'a, MainTokenAccountBalance>,
    pub(super) grants: Staged<'a, RestrictedStarterClaimGrantState>,
    pub(super) liveops_balance: Option<u64>,
}

fn latest<'row, V, C: FnMut() -> bool>(
    base: &'row BTreeMap<String, V>,
    staged: Staged<'row, V>,
    key: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<&'row V>> {
    for &(candidate, row) in staged.iter().rev() {
        ctx.charge_work(1, key.len().saturating_add(candidate.len()) as u64)?;
        if candidate == key {
            return Ok(row);
        }
    }
    pay_lookup(base.len(), key, ctx)?;
    Ok(base.get(key))
}

struct PaidAcquisition<'view, 'rows, 'io, 'ctx, C> {
    actors: &'view AgentRows<'rows>,
    state: &'view WorldState,
    staged: AcquisitionStages<'view>,
    ctx: &'io mut ControlPageContext<'ctx, C>,
}

impl<C: FnMut() -> bool> PaidAcquisition<'_, '_, '_, '_, C> {
    fn read<T>(
        &mut self,
        observe: impl FnOnce(
            ClaimAcquisitionRead<'_>,
            &mut ClaimAcquisitionMeter<'_>,
        ) -> std::result::Result<T, ControlPageError>,
    ) -> Result<T> {
        let memory = self.ctx.memory_budget().clone();
        let mut charge = |visits, bytes| self.ctx.charge_work(visits, bytes);
        Ok(observe(
            ClaimAcquisitionRead::new(self.state, self.staged.claims),
            &mut ClaimAcquisitionMeter::new(&mut charge, Some(&memory)),
        )?)
    }
}

impl<C: FnMut() -> bool> AcquisitionRead for PaidAcquisition<'_, '_, '_, '_, C> {
    type Error = PagedActionError;

    fn actor_exists(&mut self, id: &str) -> Result<bool> {
        self.actors.build_actor_exists(id, self.ctx)
    }
    fn reserved_supplier(&mut self, id: &str) -> Result<bool> {
        self.read(|view, meter| view.reserved_supplier(id, meter))
    }
    fn has_claim(&mut self, id: &str) -> Result<bool> {
        self.read(|view, meter| Ok(view.claim(id, meter)?.is_some()))
    }
    fn manufactured(&mut self, id: &str) -> Result<bool> {
        self.read(|view, meter| view.manufactured(id, meter))
    }
    fn bound(&mut self, id: &str) -> Result<bool> {
        self.read(|view, meter| Ok(view.starter(id, meter)?.is_some()))
    }
    fn owned(&mut self, id: &str) -> Result<usize> {
        self.read(|view, meter| view.owned_claim_count(id, meter))
    }
    fn occupancy(
        &mut self,
        claimer: &str,
        target: &str,
    ) -> Result<std::result::Result<ClaimOccupancy, &'static str>> {
        self.read(|view, meter| view.bound_occupancy(claimer, target, meter))
    }
    fn reputation(&mut self, id: &str) -> Result<i64> {
        Ok(latest(
            &self.state.reputation_scores,
            self.staged.reputation,
            id,
            self.ctx,
        )?
        .copied()
        .unwrap_or_default())
    }
    fn funding(&mut self, id: &str) -> Result<ClaimFunding> {
        let account = latest(
            &self.state.main_token_balances,
            self.staged.accounts,
            id,
            self.ctx,
        )?;
        let grant = latest(
            &self.state.restricted_starter_claim_grants,
            self.staged.grants,
            id,
            self.ctx,
        )?;
        let liveops = if let Some(balance) = self.staged.liveops_balance {
            balance
        } else {
            pay_lookup(
                self.state.main_token_treasury_balances.len(),
                LIVEOPS,
                self.ctx,
            )?;
            self.state
                .main_token_treasury_balances
                .get(LIVEOPS)
                .copied()
                .unwrap_or_default()
        };
        Ok(ClaimFunding {
            liquid: account.map_or(0, |row| row.liquid_balance),
            restricted: account.map_or(0, |row| row.restricted_starter_claim_balance),
            active_grant: grant
                .is_some_and(|row| row.status == RestrictedStarterClaimGrantStatus::Issued),
            liveops,
        })
    }
}

fn rejection<C: FnMut() -> bool>(
    action_id: u64,
    denial: Denial<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let (note, _fee) = match denial {
        Denial::MissingAgent(agent_id) => {
            return Ok(ctx.construct_tick_domain_event_body(
                DomainEventParts::ActionRejected {
                    action_id,
                    reason: RejectReasonParts::AgentNotFound { agent_id },
                },
                maximum,
            )?);
        }
        Denial::Fixed(reason) => {
            paid_diagnostic::prepare(format_args!("{reason}"), 0, maximum, CAPACITY, ctx)?
        }
        Denial::AlreadyClaimed(target) => paid_diagnostic::prepare(
            format_args!("agent already claimed: target_agent_id={target}"),
            0,
            maximum,
            CAPACITY,
            ctx,
        )?,
        Denial::Industrial(reason) => paid_diagnostic::prepare(
            format_args!("ResourceBalanceInvalid {{ reason: {reason:?} }}"),
            0,
            maximum,
            CAPACITY,
            ctx,
        )?,
        Denial::Quote { agent, reason } => {
            let (text, _text_fee) = paid_diagnostic::prepare(
                format_args!("agent claim quote unavailable: claimer={agent} reason={reason}"),
                0,
                maximum,
                CAPACITY,
                ctx,
            )?;
            paid_diagnostic::prepare(
                format_args!("claim agent rejected: ResourceBalanceInvalid {{ reason: {text:?} }}"),
                0,
                maximum,
                CAPACITY,
                ctx,
            )?
        }
        Denial::Funding(reason) => paid_diagnostic::prepare(
            format_args!("claim agent rejected: restricted/liquid funding unavailable: {reason}"),
            0,
            maximum,
            CAPACITY,
            ctx,
        )?,
    };
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::ActionRejected {
            action_id,
            reason: RejectReasonParts::RuleDenied {
                notes: TickTextList::Texts(&[&note]),
            },
        },
        maximum,
    )?)
}

fn acquire_body<C: FnMut() -> bool>(
    decision: &ClaimAcquisition<'_>,
    epoch: u64,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let quote = &decision.quote;
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::AgentClaimed {
            acquisition_contract_version: 1,
            claimer_agent_id: decision.claimer,
            target_agent_id: decision.target,
            reputation_tier: quote.reputation_tier,
            slot_index: quote.slot_index,
            activation_fee_amount: quote.activation_fee_amount,
            activation_fee_burn_amount: quote.activation_fee_burn_amount,
            activation_fee_treasury_amount: quote.activation_fee_treasury_amount,
            claim_bond_amount: quote.claim_bond_amount,
            upfront_restricted_spent_amount: decision.funding.upfront.restricted_amount,
            upfront_liquid_spent_amount: decision.funding.upfront.liquid_amount,
            auto_issued_restricted_amount: decision.auto_restricted,
            auto_issued_restricted_source_treasury_bucket_id: decision.restricted_source(),
            claim_bond_locked_restricted_amount: decision.funding.claim_bond.restricted_amount,
            claim_bond_locked_liquid_amount: decision.funding.claim_bond.liquid_amount,
            upkeep_per_epoch: quote.upkeep_per_epoch,
            claimed_at_epoch: epoch,
            upkeep_paid_through_epoch: epoch,
            release_cooldown_epochs: quote.release_cooldown_epochs,
            grace_epochs: quote.grace_epochs,
            idle_warning_epochs: quote.idle_warning_epochs,
            forced_idle_reclaim_epochs: quote.forced_idle_reclaim_epochs,
            forced_reclaim_penalty_bps: quote.forced_reclaim_penalty_bps,
        },
        maximum,
    )?)
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Prepare the real native event from qualified raw inputs. Monetary
    /// replay and signed owner/sequence writes still precede any acceptance.
    // dark: #8600
    pub(super) fn prepare_claim_acquisition(
        &self,
        front: &FrontData,
        staged: AcquisitionStages<'_>,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid(CAPACITY));
            }
            let Action::ClaimAgent {
                claimer_agent_id,
                target_agent_id,
            } = &front.original.action
            else {
                return Ok(None);
            };
            let world = self.agents.projection_base();
            let mut read = PaidAcquisition {
                actors: &self.agents,
                state: &world.state,
                staged,
                ctx,
            };
            // Quote/funding helpers have diagnostics made of fixed text and
            // bounded integers. Dynamic event wording is metered separately.
            let _diagnostic = read
                .ctx
                .memory_budget()
                .reserve(1024, MemoryClass::Ordinary)?;
            let event = match decide_acquisition(claimer_agent_id, target_agent_id, &mut read)? {
                Ok(decision) => acquire_body(
                    &decision,
                    world.governance_epoch_for_time(self.clock.time()),
                    maximum,
                    read.ctx,
                )?,
                Err(denial) => rejection(front.original.id, denial, maximum, read.ctx)?,
            };
            Ok(Some(event))
        })
    }
}

#[cfg(test)]
#[path = "paged_tick_claim_acquisition_tests.rs"]
mod tests;
