use super::events::DomainEvent;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentClaimedEventInput {
    pub acquisition_contract_version: u8,
    pub claimer_agent_id: String,
    pub target_agent_id: String,
    pub owner_account_id: Option<String>,
    pub reputation_tier: u8,
    pub slot_index: u8,
    pub activation_fee_amount: u128,
    pub activation_fee_burn_amount: u128,
    pub activation_fee_treasury_amount: u128,
    pub claim_bond_amount: u128,
    pub upfront_restricted_spent_amount: u128,
    pub upfront_liquid_spent_amount: u128,
    pub auto_issued_restricted_amount: u128,
    pub auto_issued_restricted_source_treasury_bucket_id: Option<String>,
    pub claim_bond_locked_restricted_amount: u128,
    pub claim_bond_locked_liquid_amount: u128,
    pub upkeep_per_epoch: u128,
    pub claimed_at_epoch: u64,
    pub upkeep_paid_through_epoch: u64,
    pub release_cooldown_epochs: u64,
    pub grace_epochs: u64,
    pub idle_warning_epochs: u64,
    pub forced_idle_reclaim_epochs: u64,
    pub forced_reclaim_penalty_bps: u16,
}

impl DomainEvent {
    pub fn new_agent_claimed(input: AgentClaimedEventInput) -> Self {
        Self::new_agent_claimed_with_auth(input, None)
    }

    pub fn new_agent_claimed_with_auth(
        input: AgentClaimedEventInput,
        owner_auth_nonce: Option<u64>,
    ) -> Self {
        Self::AgentClaimed {
            acquisition_contract_version: input.acquisition_contract_version,
            claimer_agent_id: input.claimer_agent_id,
            target_agent_id: input.target_agent_id,
            reputation_tier: input.reputation_tier,
            slot_index: input.slot_index,
            activation_fee_amount: input.activation_fee_amount,
            activation_fee_burn_amount: input.activation_fee_burn_amount,
            activation_fee_treasury_amount: input.activation_fee_treasury_amount,
            claim_bond_amount: input.claim_bond_amount,
            upfront_restricted_spent_amount: input.upfront_restricted_spent_amount,
            upfront_liquid_spent_amount: input.upfront_liquid_spent_amount,
            auto_issued_restricted_amount: input.auto_issued_restricted_amount,
            auto_issued_restricted_source_treasury_bucket_id: input
                .auto_issued_restricted_source_treasury_bucket_id,
            claim_bond_locked_restricted_amount: input.claim_bond_locked_restricted_amount,
            claim_bond_locked_liquid_amount: input.claim_bond_locked_liquid_amount,
            upkeep_per_epoch: input.upkeep_per_epoch,
            claimed_at_epoch: input.claimed_at_epoch,
            upkeep_paid_through_epoch: input.upkeep_paid_through_epoch,
            release_cooldown_epochs: input.release_cooldown_epochs,
            grace_epochs: input.grace_epochs,
            idle_warning_epochs: input.idle_warning_epochs,
            forced_idle_reclaim_epochs: input.forced_idle_reclaim_epochs,
            forced_reclaim_penalty_bps: input.forced_reclaim_penalty_bps,
            owner_account_id: input.owner_account_id,
            owner_auth_nonce,
        }
    }
}
