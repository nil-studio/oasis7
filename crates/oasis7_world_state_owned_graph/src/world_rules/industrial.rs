//! Industrial order/quote records, ordered validation meters, and generated quote hash profile.

use crate::{
    AgentClaimCostQuote,
    error::WorldError,
    modules::FactoryModuleSpec,
    types::{MaterialLedgerId, WorldTime},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[path = "industrial_profile_generated.rs"]
mod industrial_profile_generated;
pub use industrial_profile_generated::{
    AgentManufacturingQuoteDigestView, BuiltinFactorySpecAllocationProfile,
    builtin_factory_spec_allocation_profile, factory_module_spec_matches_with_work,
};

pub const AGENT_MANUFACTURING_WORK_TICKS: u32 = 12;
pub const AGENT_MANUFACTURING_POWER: i64 = 48;

fn invalid(reason: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.into(),
    }
}

pub fn meter_tree_iteration<M: IndustrialOrderMeter + ?Sized>(
    meter: &mut M,
    entries: usize,
) -> Result<(), M::Error> {
    let height = (usize::BITS - entries.max(1).leading_zeros()) as u64;
    let visits = (entries as u64)
        .saturating_mul(2)
        .saturating_add(height.saturating_mul(2))
        .saturating_add(1);
    meter.work(visits, 0)
}

/// Callbacks for the ordered part of industrial order validation. The Hot
/// implementation preserves the original API; paid callers meter comparisons
/// and hashes while this module retains the original business-check order.
pub trait IndustrialOrderMeter {
    type Error;

    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error>;

    fn text_eq(&mut self, left: &str, right: &str) -> Result<bool, Self::Error> {
        self.work(
            1,
            left.len()
                .saturating_add(right.len())
                .min(u64::MAX as usize) as u64,
        )?;
        Ok(left == right)
    }

    fn string_map_eq(
        &mut self,
        left: &BTreeMap<String, i64>,
        right: &BTreeMap<String, i64>,
    ) -> Result<bool, Self::Error> {
        self.work(1, 0)?;
        if left.len() != right.len() {
            return Ok(false);
        }
        meter_tree_iteration(self, left.len())?;
        meter_tree_iteration(self, right.len())?;
        let mut max_key = 0usize;
        for key in left.keys().chain(right.keys()) {
            self.work(1, key.len().min(u64::MAX as usize) as u64)?;
            max_key = max_key.max(key.len());
        }
        let count = left.len();
        let height = (usize::BITS - count.max(1).leading_zeros()) as u64;
        let visits = (count as u64)
            .saturating_mul(height.saturating_mul(4).saturating_add(2))
            .saturating_add(1);
        let bytes = (count as u64)
            .saturating_mul(height.saturating_mul(4).saturating_add(2))
            .saturating_mul((max_key as u64).saturating_mul(2));
        self.work(visits, bytes)?;
        Ok(left == right)
    }

    fn quote_digest_matches(
        &mut self,
        quote: &AgentManufacturingQuoteV1,
        expected: &str,
    ) -> Result<bool, Self::Error>;

    fn order_id_matches(
        &mut self,
        order_id: &str,
        target_agent_id: &str,
    ) -> Result<bool, Self::Error>;
}

/// Meter hooks for the shared production eligibility sequence. Paid callers
/// supply latest durability and the source-closed catalog constructor.
pub trait IndustrialEligibilityMeter: IndustrialOrderMeter {
    fn factory_builder_and_spec_match(
        &mut self,
        factory_id: &str,
        builder_agent_id: &str,
        owner: &str,
        actual: &FactoryModuleSpec,
    ) -> Result<bool, Self::Error>;

    fn factory_durability_is_positive(
        &mut self,
        factory_id: &str,
        base_durability_ppm: i64,
    ) -> Result<bool, Self::Error>;
}

pub struct HotIndustrialOrderMeter;

impl IndustrialOrderMeter for HotIndustrialOrderMeter {
    type Error = WorldError;

    fn work(&mut self, _visits: u64, _bytes: u64) -> Result<(), Self::Error> {
        Ok(())
    }

    fn quote_digest_matches(
        &mut self,
        quote: &AgentManufacturingQuoteV1,
        expected: &str,
    ) -> Result<bool, Self::Error> {
        let digest = crate::util::hash_json(&AgentManufacturingQuoteDigestView::new(quote))?;
        Ok(digest == quote.quote_digest && digest == expected)
    }

    fn order_id_matches(
        &mut self,
        order_id: &str,
        target_agent_id: &str,
    ) -> Result<bool, Self::Error> {
        Ok(target_agent_id == format!("industrial:{}", crate::util::hash_json(&order_id)?))
    }
}

pub trait AgentIndustrialOrderBlockerContext {
    fn industrial_refund_source_is_current(&self, order: &AgentIndustrialOrderV1) -> bool;
    fn industrial_order_production_eligibility(
        &self,
        order: &AgentIndustrialOrderV1,
    ) -> Result<(), WorldError>;
    fn industrial_manufacturing_capacity_guard(
        &self,
        owner: &str,
        target_agent_id: Option<&str>,
        count_reserved: bool,
    ) -> Result<(), WorldError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentIndustrialPhaseV1 {
    Reserved,
    Producing,
    ProductionBlocked,
    AwaitingDelivery,
    Delivered,
    Cancelled,
    Disposed,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentManufacturingQuoteV1 {
    pub policy_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world_binding: Option<String>,
    pub recipe_id: String,
    pub owner_id: String,
    pub owner_player_id: String,
    pub owner_source_id: String,
    pub factory_id: String,
    pub quoted_at: WorldTime,
    pub expires_at: WorldTime,
    pub quote_digest: String,
    pub dependency_digest: String,
    pub delivery_location_id: String,
    pub inputs: BTreeMap<String, i64>,
    pub input_ledger: MaterialLedgerId,
    pub electricity: i64,
    pub claim_cost: AgentClaimCostQuote,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub upfront_liquid: u128,
    #[serde(with = "oasis7_agent_api::decimal_u128_wire")]
    pub liquid_after_reservation: u128,
    pub electricity_after_reservation: i64,
    pub maintenance_per_tick: i64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentIndustrialOrderV1 {
    pub order_id: String,
    pub owner_id: String,
    pub factory_id: String,
    pub target_agent_id: String,
    pub policy_version: u32,
    pub inputs: BTreeMap<String, i64>,
    pub confirmed_at: WorldTime,
    pub ready_at: WorldTime,
    pub delivered_at: Option<WorldTime>,
    pub phase: AgentIndustrialPhaseV1,
    pub quote: AgentManufacturingQuoteV1,
    pub started_at: Option<WorldTime>,
    pub produced_at: Option<WorldTime>,
    pub blocked_at: Option<WorldTime>,
    pub completed_work_ticks: u32,
    pub last_progress_tick: Option<WorldTime>,
    pub terminal_reason: Option<String>,
    /// A terminal order may still own frozen refunds. These assets are never
    /// spendable by a replacement root principal and no longer occupy capacity.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refund_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refunded_at: Option<WorldTime>,
}
impl AgentIndustrialOrderV1 {
    pub fn validate(&self) -> Result<(), WorldError> {
        let mut meter = HotIndustrialOrderMeter;
        match self.validate_with_meter(&mut meter) {
            Err(error) => Err(error),
            Ok(Err(reason)) => Err(invalid(reason)),
            Ok(Ok(())) => Ok(()),
        }
    }

    /// Shared ordered validation used by Hot callers and the paid tick
    /// workload. The meter owns only admission callbacks; this function owns
    /// the original business-check ordering and static invalid categories.
    pub fn validate_with_meter<M: IndustrialOrderMeter>(
        &self,
        meter: &mut M,
    ) -> Result<Result<(), &'static str>, M::Error> {
        use AgentIndustrialPhaseV1 as P;
        meter.work(1, 0)?;
        if self.policy_version != 1 {
            return Ok(Err("manufacturing_recovery_incomplete"));
        }
        meter.work(1, 0)?;
        if self.quote.policy_version != 1 {
            return Ok(Err("manufacturing_recovery_incomplete"));
        }
        if !meter.text_eq(&self.owner_id, &self.quote.owner_id)? {
            return Ok(Err("manufacturing_recovery_incomplete"));
        }
        if !meter.text_eq(&self.factory_id, &self.quote.factory_id)? {
            return Ok(Err("manufacturing_recovery_incomplete"));
        }
        if !meter.string_map_eq(&self.inputs, &self.quote.inputs)? {
            return Ok(Err("manufacturing_recovery_incomplete"));
        }
        meter.work(1, 0)?;
        if self.quote.electricity != AGENT_MANUFACTURING_POWER {
            return Ok(Err("manufacturing_recovery_incomplete"));
        }
        meter.work(1, 0)?;
        if self.quote.claim_cost.slot_index < 2 {
            return Ok(Err("manufacturing_recovery_incomplete"));
        }
        if !meter.text_eq(&self.quote.recipe_id, "recipe.assembler.agent_mk1")? {
            return Ok(Err("manufacturing_recovery_incomplete"));
        }
        if !meter.quote_digest_matches(&self.quote, &self.quote.quote_digest)? {
            return Ok(Err("manufacturing_recovery_incomplete"));
        }
        if !meter.order_id_matches(&self.order_id, &self.target_agent_id)? {
            return Ok(Err("manufacturing_recovery_incomplete"));
        }
        let phase_valid = match self.phase {
            P::Reserved => {
                self.started_at.is_none()
                    && self.completed_work_ticks == 0
                    && self.produced_at.is_none()
                    && self.delivered_at.is_none()
            }
            P::Producing | P::ProductionBlocked => {
                self.started_at.is_some()
                    && self.completed_work_ticks < 12
                    && self.produced_at.is_none()
                    && self.delivered_at.is_none()
            }
            P::AwaitingDelivery => {
                self.started_at.is_some()
                    && self.completed_work_ticks == 12
                    && self.produced_at.is_some()
                    && self.delivered_at.is_none()
            }
            P::Delivered => {
                self.started_at.is_some()
                    && self.completed_work_ticks == 12
                    && self.produced_at.is_some()
                    && self.delivered_at.is_some()
            }
            P::Cancelled => self.started_at.is_none() && self.completed_work_ticks == 0,
            P::Disposed => self.started_at.is_some(),
        };
        let refundable_terminal = matches!(self.phase, P::Cancelled | P::Disposed);
        if self.refund_pending && (!refundable_terminal || self.refunded_at.is_some())
            || self
                .refunded_at
                .is_some_and(|at| !refundable_terminal || at < self.confirmed_at)
        {
            return Ok(Err("manufacturing_refund_recovery_incomplete"));
        }
        if !phase_valid {
            return Ok(Err("manufacturing_recovery_incomplete"));
        }
        Ok(Ok(()))
    }
    pub fn is_terminal(&self) -> bool {
        matches!(
            self.phase,
            AgentIndustrialPhaseV1::Delivered
                | AgentIndustrialPhaseV1::Cancelled
                | AgentIndustrialPhaseV1::Disposed
        )
    }
    pub fn production_deadline(&self) -> Option<WorldTime> {
        self.started_at.map(|at| {
            at.saturating_add(36)
                .min(self.blocked_at.map_or(u64::MAX, |b| b.saturating_add(24)))
        })
    }
    pub fn blocker<S: AgentIndustrialOrderBlockerContext>(
        &self,
        state: &S,
        now: WorldTime,
    ) -> Option<String> {
        if let Err(error) = self.validate() {
            return Some(format!("{error:?}"));
        }
        if self.refund_pending {
            return Some(
                if state.industrial_refund_source_is_current(self) {
                    "refund_pending_authoritative_release"
                } else {
                    "restore_original_owner_source_for_frozen_refund"
                }
                .into(),
            );
        }
        if self.is_terminal() {
            return Some(format!("order_terminal:{:?}", self.phase));
        }
        if self.phase != AgentIndustrialPhaseV1::AwaitingDelivery {
            return Some(format!("production_phase:{:?}", self.phase));
        }
        let Some(produced_at) = self.produced_at else {
            return Some("manufacturing_state_inconsistent".into());
        };
        if self.completed_work_ticks != AGENT_MANUFACTURING_WORK_TICKS || self.started_at.is_none()
        {
            return Some("manufacturing_state_inconsistent".into());
        }
        if now >= produced_at.saturating_add(24) {
            return Some("delivery_expired".into());
        }
        if let Err(error) = state.industrial_order_production_eligibility(self) {
            return Some(format!("restore_production_authority:{error:?}"));
        }
        if let Err(error) = state.industrial_manufacturing_capacity_guard(
            &self.owner_id,
            Some(&self.target_agent_id),
            false,
        ) {
            return Some(format!("restore_acquisition_capacity:{error:?}"));
        }
        None
    }
}
