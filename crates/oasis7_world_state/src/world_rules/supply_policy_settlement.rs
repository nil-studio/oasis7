//! Batch freeze, proportional allocation, delivery, review arbitration, and close settlement for emergency supply.

use super::*;

impl PreparedWorldRule {
    pub(super) fn apply_emergency_supply_settlement(
        &mut self,
        facts: &mut SupplyFacts<'_>,
        actor: &str,
        key: &str,
        command: &C,
        now: u64,
    ) -> Result<String, WorldError> {
        let state = facts.state;
        let prior = facts.prior;
        match command {
            C::Freeze { authorization_id } => {
                let a = self
                    .rules
                    .emergency_supply
                    .authorizations
                    .get(authorization_id)
                    .ok_or_else(|| invalid("authorization_inactive"))?
                    .clone();
                let evidence = self.emergency_active(facts, &a, now)?;
                if self.rules.emergency_supply.evidence.values().any(|newer| {
                    newer.region_id == evidence.region_id
                        && newer.region_budget_lineage == evidence.region_budget_lineage
                        && evidence_end(newer) > evidence_end(&evidence)
                }) {
                    return Err(invalid("snapshot_conflict"));
                }
                let last = evidence
                    .observations
                    .last()
                    .ok_or_else(|| invalid("invalid_evidence"))?;
                let coverage = self
                    .rules
                    .emergency_supply
                    .observation_interval_coverage
                    .get(&super::super::observation::snapshot_key(
                        &evidence.region_id,
                        last.window_start,
                    ))
                    .ok_or_else(|| invalid("need_source_unverifiable"))?;

                if actor != a.provider_id
                    || now < a.starts_at + 60
                    || self
                        .rules
                        .emergency_supply
                        .batches
                        .values()
                        .any(|b| b.authorization_id == *authorization_id)
                {
                    return Err(invalid("window_closed"));
                }
                let provider = self
                    .rules
                    .emergency_supply
                    .services
                    .values()
                    .find(|s| s.beneficiary_id == actor && s.region_id == a.region_id)
                    .ok_or_else(|| invalid("need_source_unverifiable"))?;
                let mut demands = BTreeMap::new();
                let mut frozen = BTreeMap::new();
                for id in &a.requested {
                    let n = &self.rules.emergency_supply.needs[id];
                    if n.interval_start < now {
                        continue;
                    }
                    if coverage.get(id) != Some(&n.normal_coverage) {
                        return Err(invalid("snapshot_conflict"));
                    }
                    let remaining = n
                        .minimum
                        .checked_sub(n.normal_coverage)
                        .and_then(|v| v.checked_sub(n.fulfilled))
                        .and_then(|v| v.checked_sub(n.reserved))
                        .map(|v| v.max(0))
                        .ok_or_else(|| invalid("numeric_overflow"))?;
                    if remaining > 0 && n.location_id != provider.location_id {
                        return Err(invalid("unsupported_resource_path"));
                    }
                    demands.insert(id.clone(), remaining);
                    frozen.insert(id.clone(), n.clone());
                }
                self.rules.emergency_supply.batches.insert(
                    key.into(),
                    EmergencyBatchV1 {
                        authorization_id: authorization_id.clone(),
                        frozen_at: now,
                        frozen_pool: a.remaining,
                        evidence_id: a.evidence_id,
                        demands,
                        frozen_ledger: frozen,
                        allocation: BTreeMap::new(),
                        allocated: false,
                        committed_at: None,
                    },
                );
                Ok(key.into())
            }
            C::Allocate { batch_id } => {
                let b = self
                    .rules
                    .emergency_supply
                    .batches
                    .get(batch_id)
                    .ok_or_else(|| invalid("window_closed"))?
                    .clone();
                let a = self.rules.emergency_supply.authorizations[&b.authorization_id].clone();
                self.emergency_active(facts, &a, now)?;
                if actor != a.provider_id
                    || b.frozen_pool != a.remaining
                    || b.evidence_id != a.evidence_id
                    || b.allocated
                    || b.frozen_ledger
                        .iter()
                        .any(|(id, n)| self.rules.emergency_supply.needs.get(id) != Some(n))
                {
                    return Err(invalid("snapshot_conflict"));
                }
                let mut remaining = a.remaining;
                let mut vector = BTreeMap::new();
                // Current interval precedes all later intervals; P0 precedes P1 only
                // inside one interval. Controller aggregation precedes obligation splitting.
                let mut groups: BTreeMap<(u64, bool), Vec<String>> = BTreeMap::new();
                for id in b.demands.keys() {
                    let n = &b.frozen_ledger[id];
                    groups
                        .entry((n.interval_start, !n.public_critical))
                        .or_default()
                        .push(id.clone());
                }
                for (_, ids) in groups {
                    let mut controllers: BTreeMap<String, i64> = BTreeMap::new();
                    for id in &ids {
                        let n = &b.frozen_ledger[id];
                        let value = controllers.entry(n.controller_id.clone()).or_default();
                        *value = value
                            .checked_add(b.demands[id])
                            .ok_or_else(|| invalid("numeric_overflow"))?;
                    }
                    let apportioned = emergency_proportional_allocation(&controllers, remaining)?;
                    for (controller, mut available) in apportioned {
                        remaining -= available;
                        let mut sorted: Vec<_> = ids
                            .iter()
                            .filter(|id| b.frozen_ledger[*id].controller_id == controller)
                            .collect();
                        sorted.sort_by(|a, bid| {
                            b.frozen_ledger[*a]
                                .obligation_id
                                .cmp(&b.frozen_ledger[*bid].obligation_id)
                        });
                        for id in sorted {
                            let amount = b.demands[id].min(available);
                            available -= amount;
                            vector.insert(id.clone(), amount);
                        }
                    }
                }
                for (id, q) in &vector {
                    let n = self.rules.emergency_supply.needs.get_mut(id).unwrap();
                    n.reserved = n
                        .reserved
                        .checked_add(*q)
                        .ok_or_else(|| invalid("numeric_overflow"))?;
                }
                let target = self
                    .rules
                    .emergency_supply
                    .batches
                    .get_mut(batch_id)
                    .unwrap();
                target.allocation = vector;
                target.allocated = true;
                target.committed_at = Some(now);
                Ok(batch_id.clone())
            }
            C::Deliver {
                batch_id,
                need_id,
                quantity,
            } => {
                let b = self
                    .rules
                    .emergency_supply
                    .batches
                    .get(batch_id)
                    .ok_or_else(|| invalid("window_closed"))?
                    .clone();
                let a = self.rules.emergency_supply.authorizations[&b.authorization_id].clone();
                self.emergency_active(facts, &a, now)?;
                let n = self
                    .rules
                    .emergency_supply
                    .needs
                    .get(need_id)
                    .ok_or_else(|| invalid("need_source_unverifiable"))?
                    .clone();
                if actor != a.provider_id
                    || !b.allocated
                    || *quantity <= 0
                    || *quantity > b.allocation.get(need_id).copied().unwrap_or(0)
                    || *quantity > a.remaining
                    || now > n.interval_start
                {
                    return Err(invalid("resource_blocked"));
                }
                let source = self
                    .rules
                    .emergency_supply
                    .minimum_services
                    .get(&n.obligation_id)
                    .ok_or_else(|| invalid("need_source_unverifiable"))?;
                if source.registration.beneficiary_id != n.beneficiary_id
                    || source.registration.location_id != n.location_id
                    || !super::super::observation::validate_location_with(
                        state,
                        actor,
                        &n.location_id,
                        now,
                        latest_location(state, prior, actor),
                    )
                    || !super::super::observation::validate_location_with(
                        state,
                        &n.beneficiary_id,
                        &n.location_id,
                        now,
                        latest_location(state, prior, &n.beneficiary_id),
                    )
                {
                    return Err(invalid("unsupported_resource_path"));
                }
                if self.rules.emergency_supply.reviews.values().any(|r| {
                    r.batch_id == *batch_id
                        && r.need_id == *need_id
                        && r.decision.is_none()
                        && now >= r.deadline
                }) {
                    return Err(invalid("review_blocked"));
                }
                let power = self
                    .rules
                    .emergency_supply
                    .restricted_power
                    .entry(need_id.clone())
                    .or_insert(EmergencyRestrictedPowerV1 {
                        beneficiary_id: n.beneficiary_id,
                        obligation_id: n.obligation_id,
                        interval_start: n.interval_start,
                        remaining: 0,
                        delivered: 0,
                    });
                power.remaining = power
                    .remaining
                    .checked_add(*quantity)
                    .ok_or_else(|| invalid("numeric_overflow"))?;
                power.delivered = power
                    .delivered
                    .checked_add(*quantity)
                    .ok_or_else(|| invalid("numeric_overflow"))?;
                let n = self.rules.emergency_supply.needs.get_mut(need_id).unwrap();
                n.reserved = n
                    .reserved
                    .checked_sub(*quantity)
                    .filter(|v| *v >= 0)
                    .ok_or_else(|| invalid("numeric_overflow"))?;
                n.fulfilled = n
                    .fulfilled
                    .checked_add(*quantity)
                    .ok_or_else(|| invalid("numeric_overflow"))?;
                self.rules
                    .emergency_supply
                    .authorizations
                    .get_mut(&a.id)
                    .unwrap()
                    .remaining -= quantity;
                *self
                    .rules
                    .emergency_supply
                    .batches
                    .get_mut(batch_id)
                    .unwrap()
                    .allocation
                    .get_mut(need_id)
                    .unwrap() -= quantity;
                Ok(need_id.clone())
            }
            C::OpenReview {
                batch_id,
                need_id,
                reason_ref,
            } => {
                require_text(reason_ref)?;
                let b = self
                    .rules
                    .emergency_supply
                    .batches
                    .get(batch_id)
                    .ok_or_else(|| invalid("window_closed"))?;
                let a = &self.rules.emergency_supply.authorizations[&b.authorization_id];
                let n = self
                    .rules
                    .emergency_supply
                    .needs
                    .get(need_id)
                    .ok_or_else(|| invalid("need_source_unverifiable"))?;
                if !b.allocated
                    || !b.demands.contains_key(need_id)
                    || (actor != n.beneficiary_id && actor != a.provider_id)
                    || now
                        > b.committed_at
                            .ok_or_else(|| invalid("review_blocked"))?
                            .checked_add(120)
                            .ok_or_else(|| invalid("numeric_overflow"))?
                    || self.rules.emergency_supply.reviews.values().any(|r| {
                        r.batch_id == *batch_id && r.need_id == *need_id && r.decision.is_none()
                    })
                {
                    return Err(invalid("window_closed"));
                }
                self.rules.emergency_supply.reviews.insert(
                    key.into(),
                    EmergencyReviewV1 {
                        batch_id: batch_id.clone(),
                        need_id: need_id.clone(),
                        requester_id: actor.into(),
                        reason_ref: reason_ref.clone(),
                        opened_at: now,
                        deadline: now
                            .checked_add(120)
                            .ok_or_else(|| invalid("numeric_overflow"))?,
                        decision: None,
                    },
                );
                Ok(key.into())
            }
            C::DecideReview {
                review_id,
                cancel_unsettled,
                ..
            } => {
                let review = self
                    .rules
                    .emergency_supply
                    .reviews
                    .get(review_id)
                    .ok_or_else(|| invalid("review_blocked"))?
                    .clone();
                let b = &self.rules.emergency_supply.batches[&review.batch_id];
                let a = &self.rules.emergency_supply.authorizations[&b.authorization_id];
                let n = &self.rules.emergency_supply.needs[&review.need_id];
                if review.decision.is_some()
                    || actor != a.reviewer_id
                    || a.reviewer_controller_id == a.provider_controller_id
                    || a.reviewer_controller_id == n.controller_id
                    || !(facts.owner)(
                        actor,
                        &a.reviewer_controller_id,
                        &a.reviewer_owner_source_id,
                        None,
                    )
                {
                    return Err(invalid("missing_authority"));
                }
                if *cancel_unsettled {
                    let b = self
                        .rules
                        .emergency_supply
                        .batches
                        .get_mut(&review.batch_id)
                        .unwrap();
                    let amount = b
                        .allocation
                        .get_mut(&review.need_id)
                        .ok_or_else(|| invalid("review_blocked"))?;
                    let need = self
                        .rules
                        .emergency_supply
                        .needs
                        .get_mut(&review.need_id)
                        .unwrap();
                    need.reserved = need
                        .reserved
                        .checked_sub(*amount)
                        .filter(|v| *v >= 0)
                        .ok_or_else(|| invalid("numeric_overflow"))?;
                    *amount = 0;
                }
                self.rules
                    .emergency_supply
                    .reviews
                    .get_mut(review_id)
                    .unwrap()
                    .decision = Some(*cancel_unsettled);
                Ok(review_id.clone())
            }
            C::Close { authorization_id } => {
                let a = self
                    .rules
                    .emergency_supply
                    .authorizations
                    .get(authorization_id)
                    .ok_or_else(|| invalid("authorization_inactive"))?
                    .clone();
                if !a.active
                    || (actor != a.provider_id && self.emergency_active(facts, &a, now).is_ok())
                {
                    return Err(invalid("missing_authority"));
                }
                for b in self
                    .rules
                    .emergency_supply
                    .batches
                    .values_mut()
                    .filter(|b| b.authorization_id == *authorization_id)
                {
                    for (id, q) in &mut b.allocation {
                        self.rules
                            .emergency_supply
                            .needs
                            .get_mut(id)
                            .unwrap()
                            .reserved -= *q;
                        *q = 0;
                    }
                }
                self.refund_supply(facts, &a.provider_id, a.remaining)?;
                let a = self
                    .rules
                    .emergency_supply
                    .authorizations
                    .get_mut(authorization_id)
                    .unwrap();
                a.active = false;
                a.remaining = 0;
                Ok(authorization_id.clone())
            }
            _ => unreachable!("non-settlement emergency supply command"),
        }
    }
}
