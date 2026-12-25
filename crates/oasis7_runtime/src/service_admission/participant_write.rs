//! Admission of existing clients after an authenticated device handover.
//!
//! Owner generation, task revision, session epoch and delegation generation
//! have different meanings. No legacy signature binds a control generation.
//! Consequently those signatures can only originate fresh work before the
//! first handover. A later revocation must never restore generation zero.
//! Ownership queries, original receipts and control revocation stay separate.
use crate::capability_authorization::CapabilityRevocationState;
use crate::{Action, World};

pub const STALE_CONTROL: &str = "participant control generation required";

/// This is an additional restriction, never a source of authority. Callers
/// still validate signatures, current ownership, task scope and resources.
pub fn check_unversioned_agent(world: &World, agent: &str) -> Result<(), &'static str> {
    check_in_state(world.capability_revocation_state(), agent)
}

pub(crate) fn check_in_state(
    state: &CapabilityRevocationState,
    agent: &str,
) -> Result<(), &'static str> {
    let allowed = unversioned_with_work(state, agent, |_, _| Ok::<_, std::convert::Infallible>(()))
        .unwrap_or_else(|never| match never {});
    if allowed { Ok(()) } else { Err(STALE_CONTROL) }
}

pub fn check_unversioned_action(world: &World, action: &Action) -> Result<(), &'static str> {
    if !world
        .capability_revocation_state()
        .participant_controls
        .is_empty()
        && let Some(agent) = action_agent(action)
    {
        check_unversioned_agent(world, agent)?;
    }
    Ok(())
}

/// Do not treat identifiers in the Node, token or administrator namespaces
/// as Agent names just because their text happens to coincide.
pub(crate) fn action_agent(action: &Action) -> Option<&str> {
    match action {
        Action::RedeemPower { .. }
        | Action::RedeemPowerSigned { .. }
        | Action::ApplyNodePointsSettlementSigned { .. }
        | Action::ClaimMainTokenVesting { .. }
        | Action::TransferMainToken { .. }
        | Action::FundMainTokenTreasury { .. }
        | Action::TopUpRestrictedStarterClaimLiveopsPool { .. }
        | Action::IssueRestrictedStarterClaimGrant { .. }
        | Action::RevokeRestrictedStarterClaimGrant { .. }
        | Action::UpdateRestrictedStarterClaimAdminRegistry { .. }
        | Action::SubmitGovernanceValidatorAdmission { .. }
        | Action::ApproveGovernanceValidatorAdmission { .. }
        | Action::ActivateGovernanceValidatorAdmission { .. }
        | Action::RevokeGovernanceValidatorAdmission { .. }
        | Action::RotateGovernanceBootstrapFinalityKeyV1 { .. }
        | Action::RotateGovernanceValidatorFinalityKeyV1 { .. } => None,
        _ => action.actor_id(),
    }
}

/// Compare the actual Agent, including imported IDs. A key can own other
/// Agents, so neither a public key nor an inferred account name is sufficient.
/// Pay for one walk over control records plus indexed lookups, not a full
/// registration scan per controller. No new memory or persisted index.
pub(crate) fn unversioned_with_work<E>(
    state: &CapabilityRevocationState,
    agent: &str,
    mut charge: impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<bool, E> {
    let controls = &state.participant_controls;
    if controls.is_empty() {
        return Ok(true);
    }
    let bindings = &state.participants.bindings;
    let height = usize::BITS - bindings.len().max(1).leading_zeros();
    let visits = 12 * u64::from(height);
    charge(
        (controls.len() as u64).saturating_mul(2).saturating_add(1),
        0,
    )?;
    for (account, row) in controls {
        charge(visits, visits.saturating_mul(account.len() as u64))?;
        let Some(receipt) = bindings.get(account) else {
            return Ok(false);
        };
        charge(1, receipt.agent_id.len().saturating_add(agent.len()) as u64)?;
        if receipt.agent_id == agent && row.generation() != 0 {
            return Ok(false);
        }
    }
    Ok(true)
}
