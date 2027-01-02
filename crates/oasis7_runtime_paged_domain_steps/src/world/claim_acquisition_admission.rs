//! Native ClaimAgent authority, slot quote and upfront funding selection.
use crate::{
    AgentClaimCostQuote, DomainEvent,
    MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL,
    RestrictedStarterClaimGrantStatus, WorldError, WorldState, agent_claim_cap_for_tier,
    agent_claim_quote, agent_claim_reputation_tier,
    agent_claims::{AgentClaimUpfrontFundingBreakdown, split_agent_claim_upfront_funding},
};
use oasis7_world_state::{
    control_page_cbor::ControlPageError,
    regional_charter_sink::{M4_REGIONAL_CHARTER_SINK_STATE_KEY, RegionalCharterLedgerStateV1},
    world_rules::industrial_claim_read::{
        ClaimAcquisitionMeter, ClaimAcquisitionRead, ClaimAcquisitionStages, ClaimOccupancy,
    },
};

#[inline]
fn into_u128<T: Into<u128>>(v: T) -> u128 {
    v.into()
}

pub const LIVEOPS: &str = MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CanonicalOwnerAccountBuf([u8; 70]);

impl CanonicalOwnerAccountBuf {
    pub fn from_account_id(account_id: &str) -> Result<Self, &'static str> {
        if account_id.len() != 70 || !account_id.starts_with("oc:pk:") {
            return Err("invalid_canonical_owner_account_id");
        }
        if !account_id[6..]
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err("invalid_canonical_owner_account_id");
        }
        let mut buf = [0u8; 70];
        buf.copy_from_slice(account_id.as_bytes());
        Ok(Self(buf))
    }

    pub fn from_public_key(raw_pk: &str) -> Result<Self, &'static str> {
        let trimmed = raw_pk.trim();
        if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid_starter_owner_public_key");
        }
        let mut buf = [0u8; 70];
        buf[..6].copy_from_slice(b"oc:pk:");
        for (dst, src) in buf[6..].iter_mut().zip(trimmed.bytes()) {
            *dst = src.to_ascii_lowercase();
        }
        Ok(Self(buf))
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).expect("ascii canonical oc:pk account_id")
    }
}

pub struct ClaimFunding {
    pub liquid: u128,
    pub restricted: u128,
    pub fee_grant: u128,
    pub liveops: u128,
    pub active_grant: bool,
}

pub trait AcquisitionRead {
    type Error;
    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn reserved_supplier(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn has_claim(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn manufactured(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn bound(&mut self, id: &str) -> Result<bool, Self::Error>;
    fn bound_owner_account(
        &mut self,
        id: &str,
    ) -> Result<Result<Option<CanonicalOwnerAccountBuf>, &'static str>, Self::Error>;
    fn owned(&mut self, id: &str) -> Result<usize, Self::Error>;
    fn occupancy(
        &mut self,
        claimer: &str,
        target: &str,
    ) -> Result<Result<ClaimOccupancy, &'static str>, Self::Error>;
    fn reputation(&mut self, id: &str) -> Result<i64, Self::Error>;
    fn funding(&mut self, id: &str) -> Result<ClaimFunding, Self::Error>;
}

pub enum Denial<'a> {
    MissingAgent(&'a str),
    Fixed(&'static str),
    AlreadyClaimed(&'a str),
    Industrial(&'static str),
    Quote { agent: &'a str, reason: String },
    Funding(String),
}

pub struct ClaimAcquisition<'a> {
    pub claimer: &'a str,
    pub target: &'a str,
    pub owner_account: Option<CanonicalOwnerAccountBuf>,
    pub quote: AgentClaimCostQuote,
    pub funding: AgentClaimUpfrontFundingBreakdown,
    pub auto_restricted: u128,
}

impl ClaimAcquisition<'_> {
    pub fn restricted_source(&self) -> Option<&'static str> {
        (self.auto_restricted > 0 && self.funding.claim_bond.restricted_amount > 0)
            .then_some(LIVEOPS)
    }
}

pub fn decide_acquisition<'a, R: AcquisitionRead>(
    claimer: &'a str,
    target: &'a str,
    explicit_owner_account: Option<CanonicalOwnerAccountBuf>,
    read: &mut R,
) -> Result<Result<ClaimAcquisition<'a>, Denial<'a>>, R::Error> {
    if !read.actor_exists(claimer)? {
        return Ok(Err(Denial::MissingAgent(claimer)));
    }
    if !read.actor_exists(target)? {
        return Ok(Err(Denial::MissingAgent(target)));
    }
    if read.reserved_supplier(target)? {
        return Ok(Err(Denial::Fixed("ordinary_starter_supplier_reserved")));
    }
    if read.has_claim(target)? {
        return Ok(Err(Denial::AlreadyClaimed(target)));
    }
    if read.manufactured(claimer)? {
        return Ok(Err(Denial::Fixed(
            "manufactured_actor_cannot_acquire_agent",
        )));
    }
    let bound = read.bound(claimer)?;
    let owned = if bound { 0 } else { read.owned(claimer)? };
    if (bound || owned > 0) && !read.manufactured(target)? {
        return Ok(Err(Denial::Fixed(
            "additional_agent_requires_industrial_delivery",
        )));
    }
    let quote = if bound {
        let shape = match read.occupancy(claimer, target)? {
            Ok(shape) => shape,
            Err(reason) => return Ok(Err(Denial::Industrial(reason))),
        };
        let reputation = read.reputation(claimer)?;
        let cap = agent_claim_cap_for_tier(agent_claim_reputation_tier(reputation));
        if shape.creates_identity && shape.capacity_count > usize::from(cap) {
            return Ok(Err(Denial::Industrial("manufacturing_acquisition_cap")));
        }
        agent_claim_quote(reputation, shape.quote_count)
    } else {
        agent_claim_quote(read.reputation(claimer)?, owned)
    };
    let quote = match quote {
        Ok(quote) => quote,
        Err(reason) => {
            return Ok(Err(Denial::Quote {
                agent: claimer,
                reason,
            }));
        }
    };
    let bound_owner = match read.bound_owner_account(claimer)? {
        Ok(bound) => bound,
        Err(reason) => return Ok(Err(Denial::Fixed(reason))),
    };
    if let (Some(explicit), Some(bound)) = (explicit_owner_account, bound_owner)
        && explicit != bound
    {
        return Ok(Err(Denial::Fixed("agent_claim_owner_account_mismatch")));
    }
    let owner_account = explicit_owner_account.or(bound_owner);
    let funding_key = owner_account
        .as_ref()
        .map_or(claimer, CanonicalOwnerAccountBuf::as_str);
    let balances = read.funding(funding_key)?;
    let auto_restricted = quote.preview_restricted_starter_grant(
        balances.liquid,
        balances.restricted,
        balances.liveops,
        balances.active_grant,
    );
    let funding = match split_agent_claim_upfront_funding(
        quote.slot_index,
        balances.liquid,
        balances.restricted.saturating_add(auto_restricted),
        into_u128(quote.activation_fee_amount),
        into_u128(quote.claim_bond_amount),
        into_u128(quote.upkeep_per_epoch),
    ) {
        Ok(funding) => funding,
        Err(reason) => return Ok(Err(Denial::Funding(reason))),
    };
    Ok(Ok(ClaimAcquisition {
        claimer,
        target,
        owner_account,
        quote,
        funding,
        auto_restricted,
    }))
}

pub struct HotRead<'a>(pub &'a WorldState);

impl AcquisitionRead for HotRead<'_> {
    type Error = ControlPageError;

    fn actor_exists(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.0.agents.contains_key(id))
    }
    fn reserved_supplier(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.0.is_ordinary_starter_supplier(id))
    }
    fn has_claim(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.0.agent_claims.contains_key(id))
    }
    fn manufactured(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.0.is_manufactured_agent(id))
    }
    fn bound(&mut self, id: &str) -> Result<bool, Self::Error> {
        Ok(self.0.starter_oc_claims.contains_key(id))
    }
    fn bound_owner_account(
        &mut self,
        id: &str,
    ) -> Result<Result<Option<CanonicalOwnerAccountBuf>, &'static str>, Self::Error> {
        let Some(starter) = self.0.starter_oc_claims.get(id) else {
            return Ok(Ok(None));
        };
        let Some(pk) = starter.public_key.as_deref() else {
            return Ok(Ok(None));
        };
        Ok(CanonicalOwnerAccountBuf::from_public_key(pk).map(Some))
    }
    fn owned(&mut self, id: &str) -> Result<usize, Self::Error> {
        ClaimAcquisitionRead::new(self.0, ClaimAcquisitionStages::default()).owned_claim_count(
            id,
            &mut ClaimAcquisitionMeter::new(&mut |_, _| Ok(()), None),
        )
    }
    fn occupancy(
        &mut self,
        claimer: &str,
        target: &str,
    ) -> Result<Result<ClaimOccupancy, &'static str>, Self::Error> {
        ClaimAcquisitionRead::new(self.0, ClaimAcquisitionStages::default()).bound_occupancy(
            claimer,
            target,
            &mut ClaimAcquisitionMeter::new(&mut |_, _| Ok(()), None),
        )
    }
    fn reputation(&mut self, id: &str) -> Result<i64, Self::Error> {
        Ok(resolve_agent_acquisition_reputation(self.0, id))
    }
    fn funding(&mut self, id: &str) -> Result<ClaimFunding, Self::Error> {
        let account = self.0.main_token_balances.get(id);
        let active_grant = self
            .0
            .restricted_starter_claim_grants
            .get(id)
            .is_some_and(|grant| grant.status == RestrictedStarterClaimGrantStatus::Issued);
        Ok(ClaimFunding {
            liquid: account.map_or(0, |account| account.liquid_balance),
            restricted: account.map_or(0, |account| account.restricted_starter_claim_balance),
            fee_grant: account.map_or(0, |account| account.restricted_fee_grant_balance),
            liveops: self
                .0
                .main_token_treasury_balances
                .get(LIVEOPS)
                .copied()
                .unwrap_or_default(),
            active_grant,
        })
    }
}

impl ClaimAcquisition<'_> {
    #[allow(clippy::useless_conversion)]
    pub fn hot_event(&self, epoch: u64, owner_auth_nonce: Option<u64>) -> DomainEvent {
        let quote = &self.quote;
        DomainEvent::new_agent_claimed_with_auth(
            oasis7_world_state::events::AgentClaimedEventInput {
                acquisition_contract_version: 1,
                claimer_agent_id: self.claimer.into(),
                target_agent_id: self.target.into(),
                owner_account_id: self.owner_account.as_ref().map(|a| a.as_str().to_owned()),
                reputation_tier: quote.reputation_tier,
                slot_index: quote.slot_index,
                activation_fee_amount: quote.activation_fee_amount,
                activation_fee_burn_amount: quote.activation_fee_burn_amount,
                activation_fee_treasury_amount: quote.activation_fee_treasury_amount,
                claim_bond_amount: quote.claim_bond_amount,
                upfront_restricted_spent_amount: self
                    .funding
                    .upfront
                    .restricted_amount
                    .try_into()
                    .unwrap_or_default(),
                upfront_liquid_spent_amount: self
                    .funding
                    .upfront
                    .liquid_amount
                    .try_into()
                    .unwrap_or_default(),
                auto_issued_restricted_amount: self.auto_restricted.try_into().unwrap_or_default(),
                auto_issued_restricted_source_treasury_bucket_id: self
                    .restricted_source()
                    .map(str::to_owned),
                claim_bond_locked_restricted_amount: self
                    .funding
                    .claim_bond
                    .restricted_amount
                    .try_into()
                    .unwrap_or_default(),
                claim_bond_locked_liquid_amount: self
                    .funding
                    .claim_bond
                    .liquid_amount
                    .try_into()
                    .unwrap_or_default(),
                upkeep_per_epoch: quote.upkeep_per_epoch,
                claimed_at_epoch: epoch,
                upkeep_paid_through_epoch: epoch,
                release_cooldown_epochs: quote.release_cooldown_epochs,
                grace_epochs: quote.grace_epochs,
                idle_warning_epochs: quote.idle_warning_epochs,
                forced_idle_reclaim_epochs: quote.forced_idle_reclaim_epochs,
                forced_reclaim_penalty_bps: quote.forced_reclaim_penalty_bps,
            },
            owner_auth_nonce,
        )
    }
}

pub fn resource_error(reason: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.into(),
    }
}

/// Prefer verified contextual `agent_acquisition` credit from the regional charter
/// sink ledger when present; otherwise fall back identically to legacy `reputation_scores`.
pub fn resolve_agent_acquisition_reputation(state: &WorldState, agent_id: &str) -> i64 {
    if let Some(bytes) = state.module_states.get(M4_REGIONAL_CHARTER_SINK_STATE_KEY)
        && let Ok(ledger) = serde_json::from_slice::<RegionalCharterLedgerStateV1>(bytes)
        && let Some(credit) = ledger.reputation_credit_by_owner.get(agent_id)
    {
        return i64::try_from(*credit).unwrap_or(i64::MAX);
    }
    state
        .reputation_scores
        .get(agent_id)
        .copied()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contextual_charter_credit_overrides_legacy_and_absent_falls_back() {
        let mut state = WorldState::default();
        state.reputation_scores.insert("agent-a".into(), 12);
        assert_eq!(resolve_agent_acquisition_reputation(&state, "agent-a"), 12);
        assert_eq!(resolve_agent_acquisition_reputation(&state, "agent-b"), 0);

        let mut ledger = RegionalCharterLedgerStateV1::default();
        ledger
            .reputation_credit_by_owner
            .insert("agent-a".into(), 28);
        state.module_states.insert(
            M4_REGIONAL_CHARTER_SINK_STATE_KEY.into(),
            serde_json::to_vec(&ledger).unwrap(),
        );
        assert_eq!(resolve_agent_acquisition_reputation(&state, "agent-a"), 28);
        assert_eq!(resolve_agent_acquisition_reputation(&state, "agent-b"), 0);
    }
}
