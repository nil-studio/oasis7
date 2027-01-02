//! State records, interval evidence validation, and Hamilton proportional allocation for emergency supply.

use super::*;
use oasis7_agent_api::world_action::{
    EmergencyEvidenceV1 as Evidence, EmergencyServiceRegistrationV1 as Service,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct EmergencySupplyStateV1 {
    pub world_id: Option<String>,
    pub minimum_services: BTreeMap<String, MinimumServiceContractV1>,
    pub region_lineages: BTreeMap<String, String>,
    pub observations: BTreeMap<String, oasis7_agent_api::world_action::EmergencyObservationV1>,
    pub observation_interval_coverage: BTreeMap<String, BTreeMap<String, i64>>,
    pub overflowed_windows: BTreeSet<(String, u64)>,
    pub services: BTreeMap<String, Service>,
    pub evidence: BTreeMap<String, Evidence>,
    pub authorizations: BTreeMap<String, EmergencyAuthorizationV1>,
    pub batches: BTreeMap<String, EmergencyBatchV1>,
    pub needs: BTreeMap<String, EmergencyNeedLedgerV1>,
    pub reviews: BTreeMap<String, EmergencyReviewV1>,
    pub restricted_power: BTreeMap<String, EmergencyRestrictedPowerV1>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmergencyAuthorizationV1 {
    pub id: String,
    pub evidence_id: String,
    pub provider_id: String,
    pub reviewer_id: String,
    pub reviewer_controller_id: String,
    pub reviewer_owner_source_id: String,
    pub provider_controller_id: String,
    pub region_id: String,
    pub starts_at: u64,
    pub expires_at: u64,
    pub remaining: i64,
    pub active: bool,
    pub requested: BTreeSet<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmergencyBatchV1 {
    pub authorization_id: String,
    pub frozen_at: u64,
    pub frozen_pool: i64,
    pub evidence_id: String,
    pub demands: BTreeMap<String, i64>,
    pub frozen_ledger: BTreeMap<String, EmergencyNeedLedgerV1>,
    pub allocation: BTreeMap<String, i64>,
    pub allocated: bool,
    pub committed_at: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmergencyNeedLedgerV1 {
    pub obligation_id: String,
    pub controller_id: String,
    pub location_id: String,
    pub beneficiary_id: String,
    pub interval_start: u64,
    pub minimum: i64,
    pub normal_coverage: i64,
    pub fulfilled: i64,
    pub reserved: i64,
    pub public_critical: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmergencyRestrictedPowerV1 {
    pub beneficiary_id: String,
    pub obligation_id: String,
    pub interval_start: u64,
    pub remaining: i64,
    pub delivered: i64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmergencyReviewV1 {
    pub batch_id: String,
    pub need_id: String,
    pub requester_id: String,
    pub reason_ref: String,
    pub opened_at: u64,
    pub deadline: u64,
    pub decision: Option<bool>,
}
pub fn need_key(obligation: &str, start: u64) -> String {
    format!(
        "need:{}",
        blake3::hash(format!("{}:{obligation}:{start}", obligation.len()).as_bytes()).to_hex()
    )
}
#[doc(hidden)]
pub fn require_text(s: &str) -> Result<(), WorldError> {
    if s.is_empty() || s.len() > 128 {
        Err(invalid("invalid_evidence"))
    } else {
        Ok(())
    }
}
pub fn evidence_end(e: &Evidence) -> Option<u64> {
    e.observations.last()?.window_start.checked_add(60)
}
pub fn fresh(e: &Evidence, now: u64) -> bool {
    evidence_end(e).is_some_and(|end| end <= now && now - end <= 60)
}
impl EmergencySupplyStateV1 {
    pub fn validate_evidence(&self, e: &Evidence, now: u64) -> Result<(), WorldError> {
        self.validate_observations(e, now, true).map(|_| ())
    }
    pub fn validate_observations(
        &self,
        e: &Evidence,
        now: u64,
        require_shortage: bool,
    ) -> Result<bool, WorldError> {
        require_text(&e.region_id)?;
        require_text(&e.region_budget_lineage)?;
        require_text(&e.source_ref)?;
        if e.observations.len() != 3 || !fresh(e, now) {
            return Err(invalid("evidence_stale"));
        }
        let first = e.observations[0].window_start;
        let eligible: BTreeSet<_> = self
            .services
            .values()
            .filter(|s| {
                s.region_id == e.region_id
                    && s.registered_at.checked_add(600).is_some_and(|t| t <= first)
            })
            .map(|s| s.obligation_id.clone())
            .collect();
        if eligible.is_empty() || eligible.len() > 4096 {
            return Err(invalid("invalid_evidence"));
        }
        let mut recovered = true;
        for (i, w) in e.observations.iter().enumerate() {
            if w.window_start % 60 != 0
                || w.window_start
                    != first
                        .checked_add(i as u64 * 60)
                        .ok_or_else(|| invalid("numeric_overflow"))?
                || w.obligation_ids != eligible
                || w.normal_coverage.keys().cloned().collect::<BTreeSet<_>>() != eligible
            {
                return Err(invalid("invalid_evidence"));
            }
            require_text(&w.world_root)?;
            let mut total = 0i128;
            let mut missing = 0i128;
            let mut all = BTreeSet::new();
            let mut affected = BTreeSet::new();
            let mut places = BTreeSet::new();
            for id in &eligible {
                let s = &self.services[id];
                let normal = w.normal_coverage[id];
                if normal < 0
                    || normal
                        > s.electricity_per_interval
                            .checked_mul(10)
                            .ok_or_else(|| invalid("numeric_overflow"))?
                {
                    return Err(invalid("invalid_evidence"));
                }
                total += i128::from(s.electricity_per_interval) * 10;
                missing += i128::from(s.electricity_per_interval) * 10 - i128::from(normal);
                all.insert(&s.controller_id);
                if i128::from(normal) < i128::from(s.electricity_per_interval) * 10 {
                    affected.insert(&s.controller_id);
                    places.insert(&s.location_id);
                }
            }
            recovered &= total > 0 && missing * 100 < total * 10;
            if total == 0
                || require_shortage
                    && (missing * 100 < total * 30
                        || affected.len() < 3
                        || places.len() < 2
                        || affected.len() * 100 < all.len() * 30)
            {
                return Err(invalid("invalid_evidence"));
            }
        }
        Ok(recovered)
    }
    /// A schedule may consume only registered recipes in this exact interval. This
    /// returns a prepared successor; callers install it with the recipe transition.
    pub fn prepare_consumption(
        &self,
        actor: &str,
        obligation: &str,
        recipe: &str,
        now: u64,
        quantity: i64,
    ) -> Result<Self, WorldError> {
        let (key, remaining) =
            self.consumption_balance(actor, obligation, recipe, now, quantity, None)?;
        let mut next = self.clone();
        next.restricted_power
            .get_mut(&key)
            .expect("validated restricted power")
            .remaining = remaining;
        Ok(next)
    }
    /// Sparse successor of the same ledger cell used by Hot. The Tick writer
    /// supplies only a prior debit of this exact obligation and window.
    pub fn consumption_balance(
        &self,
        actor: &str,
        obligation: &str,
        recipe: &str,
        now: u64,
        quantity: i64,
        latest: Option<i64>,
    ) -> Result<(String, i64), WorldError> {
        let service = self
            .services
            .get(obligation)
            .ok_or_else(|| invalid("need_source_unverifiable"))?;
        if service.beneficiary_id != actor || !service.recipe_ids.contains(recipe) || quantity <= 0
        {
            return Err(invalid("scope_mismatch"));
        }
        let key = need_key(obligation, now / 60 * 60);
        let power = self
            .restricted_power
            .get(&key)
            .ok_or_else(|| invalid("resource_blocked"))?;
        let remaining = latest.unwrap_or(power.remaining);
        if power.beneficiary_id != actor || remaining > power.remaining || remaining < quantity {
            return Err(invalid("resource_blocked"));
        }
        Ok((key, remaining - quantity))
    }
}
/// Hamilton allocation: exact integer floors followed by descending fractional
/// remainders, then canonical controller identity. No request-order dependence.
pub fn emergency_proportional_allocation(
    demands: &BTreeMap<String, i64>,
    available: i64,
) -> Result<BTreeMap<String, i64>, WorldError> {
    if available < 0 || demands.values().any(|n| *n < 0) {
        return Err(invalid("numeric_overflow"));
    }
    let total = demands
        .values()
        .try_fold(0i128, |sum, n| sum.checked_add(i128::from(*n)))
        .ok_or_else(|| invalid("numeric_overflow"))?;
    if total == 0 {
        return Ok(demands.keys().map(|id| (id.clone(), 0)).collect());
    }
    let budget = i128::from(available).min(total);
    let mut result = BTreeMap::new();
    let mut fractions = Vec::new();
    let mut used = 0i128;
    for (id, n) in demands {
        let product = i128::from(*n)
            .checked_mul(budget)
            .ok_or_else(|| invalid("numeric_overflow"))?;
        let floor = product / total;
        result.insert(
            id.clone(),
            i64::try_from(floor).map_err(|_| invalid("numeric_overflow"))?,
        );
        used += floor;
        fractions.push((product % total, id));
    }
    fractions.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    for (_, id) in fractions
        .into_iter()
        .take(usize::try_from(budget - used).map_err(|_| invalid("numeric_overflow"))?)
    {
        *result.get_mut(id).unwrap() += 1;
    }
    Ok(result)
}
