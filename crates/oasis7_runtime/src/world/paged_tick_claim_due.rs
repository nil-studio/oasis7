//! Paid native upkeep, warnings and terminal settlement for one due claim slot.

use super::{
    TickFrame,
    agents::AgentRows,
    claims::{ClaimRows, PaidClaimRow, PreparedClaim, reserve_claim_row},
    materials::{MaterialRows, PreparedBuildMaterials},
    starter_claims::{ClaimTokenWrite, PreparedTokens, StarterRows},
};
use crate::world::{
    claim_due_decision::{
        ClaimDue, ClaimDueError, ClaimDueRead, ClaimTerminalDue, decide_due_claim,
        decide_release_or_idle,
    },
    effect_event_stage::StageError,
    paged_actions::PagedActionError,
    paid_diagnostic,
};
use crate::{
    AgentClaimState, DomainEvent, MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL as ECOSYSTEM,
    MaterialLedgerId, RestrictedStarterClaimGrantState, WorldError,
    agent_claims::{AgentClaimFundingSplit, split_agent_claim_spend},
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_world_state::{
    control_page_cbor::{ControlPageContext, DomainEventParts, OwnedTickDomainEvent},
    world::agent_claim_nonterminal_replay::{
        ClaimUpkeepRead, ClaimUpkeepReplayError, prepare_claim_grace_or_warning,
        prepare_claim_upkeep_replay,
    },
};
use std::{fmt::Display, mem::size_of};

#[path = "paged_tick_claim_due_terminal.rs"]
mod terminal;
use terminal::{PreparedTerminalEffects, TerminalPrelude, is_terminal};

type Result<T> = std::result::Result<T, PagedActionError>;
const CAPACITY: &str = "tick due claim capacity or source pool";

pub(super) struct PaidClaimDueEvents {
    pub(super) first: OwnedTickDomainEvent,
    pub(super) followup: Option<OwnedTickDomainEvent>,
}

type DueOutcome = std::result::Result<Option<PaidClaimDueEvents>, ClaimTerminalDue>;
type PreparedOutcome = std::result::Result<Option<PreparedDue>, ClaimTerminalDue>;

/// Earlier accepted restricted grants at their exact outer keys, in order.
/// The most recent explicit removal shadows the committed grant.
pub(super) type ClaimGrantStages<'a> =
    &'a [(&'a str, Option<&'a RestrictedStarterClaimGrantState>)];

struct PreparedDue {
    events: PaidClaimDueEvents,
    claim: Option<PreparedClaim>,
    tokens: Option<PreparedTokens>,
    terminal: Option<PreparedTerminalEffects>,
    materials: PreparedBuildMaterials,
}

struct PaidDue<'view, 'rows, 'io, 'ctx, C> {
    actors: &'view AgentRows<'rows>,
    claims: &'view ClaimRows<'rows>,
    tokens: &'view StarterRows<'rows>,
    mats: &'view MaterialRows<'rows>,
    terminal_grants: Option<ClaimGrantStages<'view>>,
    now: u64,
    epoch: u64,
    maximum: usize,
    ctx: &'io mut ControlPageContext<'ctx, C>,
}

impl<C: FnMut() -> bool> ClaimDueRead for PaidDue<'_, '_, '_, '_, C> {
    type Error = PagedActionError;

    fn funding(
        &mut self,
        claim: &AgentClaimState,
        amount: u128,
    ) -> Result<Option<AgentClaimFundingSplit>> {
        let funding_key = claim
            .owner_account_id
            .as_deref()
            .unwrap_or(claim.claim_owner_id.as_str());
        let account = self.tokens.account(funding_key, self.ctx)?;
        // Quote failures format only fixed text and bounded integer fields.
        let _diagnostic = self
            .ctx
            .memory_budget()
            .reserve(1024, MemoryClass::Ordinary)?;
        Ok(split_agent_claim_spend(
            claim.slot_index,
            account.map_or(0, |row| row.liquid_balance),
            account.map_or(0, |row| row.restricted_starter_claim_balance),
            amount,
        )
        .ok())
    }

    fn last_control_epoch(&mut self, target: &str) -> Result<u64> {
        let active = self
            .actors
            .read(target, self.ctx)?
            .map(|actor| actor.last_active());
        Ok(active.map_or(self.epoch, |tick| {
            self.actors
                .projection_base()
                .governance_epoch_for_time(tick)
        }))
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Use the paid clock to select an epoch once for the enclosing roster.
    /// A kept Upkeep slot may advance the marker without ending that roster.
    // dark: #8600
    pub(super) fn claim_due_epoch(&self) -> u64 {
        self.agents
            .projection_base()
            .governance_epoch_for_time(self.clock.time())
    }

    /// Publish one nonterminal native slot. `scheduled_target` is the frozen
    /// raw row's embedded ID, which the original due loop re-reads. A terminal
    /// decision returns before the gate, including a possible earlier Upkeep.
    // dark: #8600
    pub(super) fn contribute_nonterminal_claim_due(
        &mut self,
        scheduled_target: &str,
        maximum: usize,
        admit: impl FnOnce(&PaidClaimDueEvents, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<DueOutcome> {
        self.contribute_claim_due_slot(scheduled_target, None, maximum, admit)
    }

    /// Publish one complete native due slot from the latest paid claim, Actor,
    /// account and restricted grant. The surrounding roster checks the epoch
    /// once, and retains its original sorted embedded IDs across slot writes.
    // dark: #8600
    pub(super) fn contribute_claim_due(
        &mut self,
        scheduled_target: &str,
        grants: ClaimGrantStages<'_>,
        maximum: usize,
        admit: impl FnOnce(&PaidClaimDueEvents, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<PaidClaimDueEvents>> {
        match self.contribute_claim_due_slot(scheduled_target, Some(grants), maximum, admit)? {
            Ok(events) => Ok(events),
            Err(_) => unreachable!("all terminal events have a paid consumer"),
        }
    }

    fn contribute_claim_due_slot(
        &mut self,
        scheduled_target: &str,
        terminal_grants: Option<ClaimGrantStages<'_>>,
        maximum: usize,
        admit: impl FnOnce(&PaidClaimDueEvents, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<DueOutcome> {
        let epoch = self.claim_due_epoch();
        let prepared = self.contribute(|ctx| {
            let mut paid = PaidDue {
                actors: &self.agents,
                claims: &self.claims,
                tokens: &self.starter_claims,
                mats: &self.materials,
                terminal_grants,
                now: self.clock.time(),
                epoch,
                maximum,
                ctx,
            };
            match paid.prepare(scheduled_target)? {
                Ok(Some(prepared)) => {
                    Ok(Ok(admit(&prepared.events, paid.ctx)?.then_some(prepared)))
                }
                other => Ok(other),
            }
        })?;
        let prepared = match prepared {
            Ok(Some(prepared)) => prepared,
            Ok(None) => return Ok(Ok(None)),
            Err(terminal) => return Ok(Err(terminal)),
        };
        if let Some(claim) = prepared.claim {
            claim.apply(&mut self.claims);
        }
        if let Some(tokens) = prepared.tokens {
            tokens.apply(&mut self.starter_claims);
        }
        if let Some(terminal) = prepared.terminal {
            terminal.apply(&mut self.claims, &mut self.starter_claims, &mut self.agents);
        }
        prepared.materials.apply(&mut self.materials);
        Ok(Ok(Some(prepared.events)))
    }
}

impl<'view, 'rows, C: FnMut() -> bool> PaidDue<'view, 'rows, '_, '_, C> {
    fn prepare(&mut self, scheduled_target: &str) -> Result<PreparedOutcome> {
        self.ctx.qualify_owned_control_allocations()?;
        self.ctx.charge_work(1, 0)?;
        let Some(source) = self.raw(scheduled_target)? else {
            return Ok(Ok(None));
        };
        let decision = match decide_due_claim(self.epoch, source, self) {
            Ok(decision) => decision,
            Err(ClaimDueError::Amount(reason)) => return Err(self.replay_error(reason)?),
            Err(ClaimDueError::Read(error)) => return Err(error),
        };
        let Some(decision) = decision else {
            return Ok(Ok(None));
        };
        if let ClaimDue::Terminal(terminal) = decision {
            if self.terminal_grants.is_none() {
                return Ok(Err(terminal));
            }
            let event = self.terminal_event(source, terminal)?;
            return self
                .prepare_terminal(event, None)
                .map(|prepared| Ok(Some(prepared)));
        }
        let first = self.event(source, decision)?;
        let (actor, target) = claim_event_keys(first.value());
        self.require_actor(actor)?;
        let raw = self.raw(target)?;
        self.fund_owner_comparison(actor, raw)?;
        if matches!(first.value(), DomainEvent::AgentClaimUpkeepSettled { .. }) {
            return self.prepare_upkeep(scheduled_target, first, raw);
        }
        let row = self.warning_row(first.value(), raw)?;
        self.finish(
            row,
            None,
            None,
            PaidClaimDueEvents {
                first,
                followup: None,
            },
        )
        .map(|prepared| Ok(Some(prepared)))
    }

    fn prepare_upkeep(
        &mut self,
        scheduled_target: &str,
        first: OwnedTickDomainEvent,
        raw: Option<&'view AgentClaimState>,
    ) -> Result<PreparedOutcome> {
        let (actor, _) = claim_event_keys(first.value());
        let funding_key = raw
            .and_then(|c| c.owner_account_id.as_deref())
            .unwrap_or(actor);
        let tokens = self.tokens;
        let account = tokens.account(funding_key, self.ctx)?;
        let supply = tokens.supply(self.ctx)?;
        let plan = match prepare_claim_upkeep_replay(
            first.value(),
            ClaimUpkeepRead {
                claim: raw,
                account,
                supply,
            },
            || tokens.treasury(ECOSYSTEM, self.ctx),
        ) {
            Ok(plan) => plan,
            Err(ClaimUpkeepReplayError::Rule(reason)) => return Err(self.replay_error(reason)?),
            Err(ClaimUpkeepReplayError::Source(error)) => return Err(error),
        };
        let mut row =
            reserve_claim_row(raw.expect("upkeep validated claim"), self.maximum, self.ctx)?;
        plan.apply_claim(&mut row.value);
        let followup = match self.followup(scheduled_target, &mut row)? {
            Ok(followup) => followup,
            Err(terminal) => return Ok(Err(terminal)),
        };
        let token_write = tokens.prepare_token_write(
            ClaimTokenWrite {
                key: funding_key,
                account_id: plan.account_id,
                liquid: plan.liquid,
                vested: plan.vested,
                restricted: plan.restricted,
                fee_grant: plan.fee_grant,
                supply: plan.supply,
                ecosystem: Some(plan.ecosystem),
                liveops: None,
            },
            self.maximum,
            self.ctx,
        )?;
        match followup {
            Some(event) if is_terminal(event.value()) => self
                .prepare_terminal(
                    event,
                    Some(TerminalPrelude {
                        first,
                        row,
                        tokens: token_write,
                    }),
                )
                .map(|prepared| Ok(Some(prepared))),
            followup => self
                .finish(
                    row,
                    Some(plan.settled_at_epoch),
                    Some(token_write),
                    PaidClaimDueEvents { first, followup },
                )
                .map(|prepared| Ok(Some(prepared))),
        }
    }

    fn followup(
        &mut self,
        scheduled_target: &str,
        row: &mut PaidClaimRow<'view>,
    ) -> Result<std::result::Result<Option<OwnedTickDomainEvent>, ClaimTerminalDue>> {
        self.ctx.charge_work(
            1,
            scheduled_target
                .len()
                .saturating_add(row.value.target_agent_id.len()) as u64,
        )?;
        let refreshed = if row.value.target_agent_id == scheduled_target {
            Some(&row.value)
        } else {
            self.raw(scheduled_target)?
        };
        let Some(refreshed) = refreshed else {
            return Ok(Ok(None));
        };
        let Some(decision) = decide_release_or_idle(self.epoch, refreshed, self)? else {
            return Ok(Ok(None));
        };
        if let ClaimDue::Terminal(terminal) = decision {
            return if self.terminal_grants.is_some() {
                Ok(Ok(Some(self.terminal_event(refreshed, terminal)?)))
            } else {
                Ok(Err(terminal))
            };
        }
        let event = self.event(refreshed, decision)?;
        let (actor, target) = claim_event_keys(event.value());
        self.require_actor(actor)?;
        self.ctx.charge_work(
            1,
            target.len().saturating_add(row.value.target_agent_id.len()) as u64,
        )?;
        if row.value.target_agent_id == target {
            self.fund_owner_comparison(actor, Some(&row.value))?;
            let patch = match prepare_claim_grace_or_warning(event.value(), &row.value) {
                Ok(patch) => patch,
                Err(reason) => return Err(self.replay_error(reason)?),
            };
            patch.apply(&mut row.value);
        } else {
            let raw = self.raw(target)?;
            self.fund_owner_comparison(actor, raw)?;
            // Historical aliases can re-read the unchanged raw event key in
            // the followup. Its embedded key still selects the same write.
            *row = self.warning_row(event.value(), raw)?;
        }
        Ok(Ok(Some(event)))
    }

    fn raw(&mut self, target: &str) -> Result<Option<&'view AgentClaimState>> {
        self.claims.latest(target, self.ctx)
    }

    fn warning_row(
        &mut self,
        event: &DomainEvent,
        raw: Option<&'view AgentClaimState>,
    ) -> Result<PaidClaimRow<'view>> {
        let raw = match raw {
            Some(raw) => raw,
            None => {
                let (_, target) = claim_event_keys(event);
                return Err(
                    self.replay_error(format_args!("agent claim not found: target={target}"))?
                );
            }
        };
        let warning = match prepare_claim_grace_or_warning(event, raw) {
            Ok(warning) => warning,
            Err(reason) => return Err(self.replay_error(reason)?),
        };
        let mut row = reserve_claim_row(raw, self.maximum, self.ctx)?;
        warning.apply(&mut row.value);
        Ok(row)
    }

    fn require_actor(&mut self, actor: &str) -> Result<()> {
        if self.actors.build_actor_exists(actor, self.ctx)? {
            return Ok(());
        }
        let (id, fee) = paid_diagnostic::prepare(
            format_args!("{actor}"),
            size_of::<WorldError>(),
            self.maximum,
            CAPACITY,
            self.ctx,
        )?;
        Err(StageError::PaidWorld {
            error: WorldError::AgentNotFound { agent_id: id },
            _fee: fee,
        }
        .into())
    }

    fn fund_owner_comparison(&mut self, actor: &str, raw: Option<&AgentClaimState>) -> Result<()> {
        if let Some(raw) = raw {
            self.ctx.charge_work(
                1,
                actor.len().saturating_add(raw.claim_owner_id.len()) as u64,
            )?;
        }
        Ok(())
    }

    fn replay_error(&mut self, reason: impl Display) -> Result<PagedActionError> {
        let (reason, fee) = paid_diagnostic::prepare(
            format_args!("{reason}"),
            size_of::<WorldError>(),
            self.maximum,
            CAPACITY,
            self.ctx,
        )?;
        Ok(StageError::PaidWorld {
            error: WorldError::ResourceBalanceInvalid { reason },
            _fee: fee,
        }
        .into())
    }

    fn finish(
        &mut self,
        row: PaidClaimRow<'view>,
        epoch: Option<u64>,
        tokens: Option<PreparedTokens>,
        events: PaidClaimDueEvents,
    ) -> Result<PreparedDue> {
        let claim = self.claims.prepare_due_row(row, epoch, self.ctx)?;
        let materials = self.mats.prepare_ledger_writes(
            &MaterialLedgerId::World,
            std::iter::empty,
            false,
            self.maximum,
            self.ctx,
        )?;
        Ok(PreparedDue {
            events,
            claim: Some(claim),
            tokens,
            terminal: None,
            materials,
        })
    }

    fn event(
        &mut self,
        source: &AgentClaimState,
        decision: ClaimDue,
    ) -> Result<OwnedTickDomainEvent> {
        let actor = source.claim_owner_id.as_str();
        let target = source.target_agent_id.as_str();
        let body = match decision {
            ClaimDue::Upkeep {
                charged_epochs,
                amount,
                funding,
            } => DomainEventParts::AgentClaimUpkeepSettled {
                activity_contract_version: 1,
                claimer_agent_id: actor,
                target_agent_id: target,
                settled_at_epoch: self.epoch,
                charged_epochs,
                amount,
                restricted_spent_amount: funding.restricted_amount,
                liquid_spent_amount: funding.liquid_amount,
                upkeep_paid_through_epoch: self.epoch,
            },
            ClaimDue::Grace {
                delinquent,
                deadline,
                arrears,
            } => DomainEventParts::AgentClaimEnteredGrace {
                claimer_agent_id: actor,
                target_agent_id: target,
                delinquent_since_epoch: delinquent,
                grace_deadline_epoch: deadline,
                upkeep_arrears_amount: arrears,
            },
            ClaimDue::IdleWarning { forced } => DomainEventParts::AgentClaimIdleWarning {
                claimer_agent_id: actor,
                target_agent_id: target,
                warning_emitted_at_epoch: self.epoch,
                forced_reclaim_at_epoch: forced,
            },
            ClaimDue::Terminal(_) => {
                unreachable!("terminal required before nonterminal construction")
            }
        };
        Ok(self
            .ctx
            .construct_tick_domain_event_body(body, self.maximum)?)
    }
}

fn claim_event_keys(event: &DomainEvent) -> (&str, &str) {
    match event {
        DomainEvent::AgentClaimUpkeepSettled {
            claimer_agent_id,
            target_agent_id,
            ..
        }
        | DomainEvent::AgentClaimEnteredGrace {
            claimer_agent_id,
            target_agent_id,
            ..
        }
        | DomainEvent::AgentClaimIdleWarning {
            claimer_agent_id,
            target_agent_id,
            ..
        } => (claimer_agent_id, target_agent_id),
        _ => unreachable!("nonterminal claim event keys"),
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_claim_due_tests.rs"]
mod tests;
