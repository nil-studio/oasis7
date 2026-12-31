//! Paged-tick ClaimAgent quote admission and inline owner-signature verification.
use super::{
    Action, CAPACITY, CanonicalOwnerAccountBuf, ControlPageContext, DomainEventParts, MemoryClass,
    OwnedTickDomainEvent, PagedActionError, PaidAcquisition, RejectReasonParts, Result,
    TickTextList, paid_diagnostic,
};
use crate::world::claim_acquisition_admission::{
    ClaimAcquisition, Denial, decide_acquisition, verify_inline_claim_or_release_auth,
};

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
    owner_auth_nonce: Option<u64>,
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
            owner_account_id: decision
                .owner_account
                .as_ref()
                .map(CanonicalOwnerAccountBuf::as_str),
            owner_auth_nonce: &owner_auth_nonce,
        },
        maximum,
    )?)
}

fn auth_rejection<C: FnMut() -> bool>(
    action_id: u64,
    reason: &str,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let (note, _fee) = paid_diagnostic::prepare(
        format_args!("claim agent auth rejected: {reason}"),
        0,
        maximum,
        CAPACITY,
        ctx,
    )?;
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

pub(super) fn prepare_quote<C: FnMut() -> bool>(
    selected: &crate::ActionEnvelope,
    expected_chain_id: Option<&str>,
    require_auth: bool,
    epoch: u64,
    maximum: usize,
    read: &mut PaidAcquisition<'_, '_, '_, '_, C>,
) -> Result<Option<OwnedTickDomainEvent>> {
    read.ctx.qualify_owned_control_allocations()?;
    let Action::ClaimAgent {
        claimer_agent_id,
        target_agent_id,
        max_fee,
        ..
    } = &selected.action
    else {
        return Ok(None);
    };
    // Quote/funding helpers have diagnostics made of fixed text and bounded
    // integers. Dynamic event wording is metered separately.
    let _diagnostic = read
        .ctx
        .memory_budget()
        .reserve(1024, MemoryClass::Ordinary)?;
    let mut nonce_error: Option<PagedActionError> = None;
    let verified_auth = match verify_inline_claim_or_release_auth(
        &selected.action,
        expected_chain_id,
        require_auth,
        |nonce_key| match read.tokens.transfer_nonce(nonce_key, read.ctx) {
            Ok(last) => Ok(last),
            Err(err) => {
                nonce_error = Some(err);
                Err("paged_nonce_read_failed".into())
            }
        },
    ) {
        Ok(auth) => auth,
        Err(reason) => {
            if let Some(err) = nonce_error {
                return Err(err);
            }
            return Ok(Some(auth_rejection(
                selected.id,
                &reason,
                maximum,
                read.ctx,
            )?));
        }
    };
    let explicit_owner = verified_auth.as_ref().map(|a| a.owner_account);
    let auth_nonce = verified_auth.as_ref().map(|a| a.nonce);
    let event = match decide_acquisition(claimer_agent_id, target_agent_id, explicit_owner, read)? {
        Ok(decision) => {
            if let Some(limit) = *max_fee
                && (limit == 0 || limit < decision.quote.activation_fee_amount)
            {
                let (note, _fee) = paid_diagnostic::prepare(
                    format_args!(
                        "claim agent rejected: max_fee below activation_fee_amount: max_fee={limit} activation_fee_amount={}",
                        decision.quote.activation_fee_amount
                    ),
                    0,
                    maximum,
                    CAPACITY,
                    read.ctx,
                )?;
                read.ctx.construct_tick_domain_event_body(
                    DomainEventParts::ActionRejected {
                        action_id: selected.id,
                        reason: RejectReasonParts::RuleDenied {
                            notes: TickTextList::Texts(&[&note]),
                        },
                    },
                    maximum,
                )?
            } else {
                acquire_body(&decision, auth_nonce, epoch, maximum, read.ctx)?
            }
        }
        Err(denial) => rejection(selected.id, denial, maximum, read.ctx)?,
    };
    Ok(Some(event))
}
