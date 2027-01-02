//! Reuse the emergency kernel with a paid snapshot of only the supply tables.
use super::*;
use crate::world_rules::{PreparedWorldRule, SupplyFacts};
use oasis7_agent_api::world_action::{
    EmergencyObservationV1 as Observation, EmergencySupplyCommandV1 as Operation,
};

pub(super) struct Transition<'a> {
    pub read: OrganizationAvailabilityRead<'a>,
    pub latest: SupplyInputs<'a>,
    pub event: &'a DomainEvent,
    pub input: RuleCommitInput<'a>,
    pub operation: &'a Operation,
    pub command: usize,
}

pub(super) fn product(x: usize, y: usize) -> std::result::Result<usize, ControlPageError> {
    x.checked_mul(y).ok_or_else(allocation_limit)
}
pub(super) fn table<K, V>(rows: &BTreeMap<K, V>) -> std::result::Result<usize, ControlPageError> {
    tree::<K, V>(rows.len())
}
fn observation(row: &Observation) -> std::result::Result<usize, ControlPageError> {
    checked_sum(&[
        tree::<String, ()>(row.obligation_ids.len())?,
        table(&row.normal_coverage)?,
    ])
}
fn footprint(s: &Emergency, meter: &mut Meter<'_>) -> Result<usize> {
    let encoded = crate::util::measure_json_with_work_v1(s, meter.work)?;
    meter.charge(encoded, encoded)?;
    let mut total = checked_sum(&[
        size_of::<Emergency>(),
        encoded,
        table(&s.minimum_services)?,
        table(&s.region_lineages)?,
        table(&s.observations)?,
        table(&s.observation_interval_coverage)?,
        tree::<(String, u64), ()>(s.overflowed_windows.len())?,
        table(&s.services)?,
        table(&s.evidence)?,
        table(&s.authorizations)?,
        table(&s.batches)?,
        table(&s.needs)?,
        table(&s.reviews)?,
        table(&s.restricted_power)?,
    ])?;
    for row in s.minimum_services.values() {
        total = checked_sum(&[total, table(&row.certificate.signatures)?])?;
    }
    for service in s
        .services
        .values()
        .chain(s.minimum_services.values().map(|v| &v.registration))
    {
        total = checked_sum(&[total, tree::<String, ()>(service.recipe_ids.len())?])?;
    }
    for row in s.observations.values() {
        total = checked_sum(&[total, observation(row)?])?;
    }
    for row in s.observation_interval_coverage.values() {
        total = checked_sum(&[total, table(row)?])?;
    }
    for row in s.evidence.values() {
        total = checked_sum(&[
            total,
            product(size_of::<Observation>(), row.observations.len())?,
        ])?;
        for point in &row.observations {
            total = checked_sum(&[total, observation(point)?])?;
        }
    }
    for row in s.authorizations.values() {
        total = checked_sum(&[total, tree::<String, ()>(row.requested.len())?])?;
    }
    for row in s.batches.values() {
        total = checked_sum(&[
            total,
            table(&row.demands)?,
            table(&row.frozen_ledger)?,
            table(&row.allocation)?,
        ])?;
    }
    Ok(total)
}
impl Transition<'_> {
    pub(super) fn apply(
        self,
        change: &mut SupplyRecovery,
        meter: &mut Meter<'_>,
        fund: &mut Funding,
    ) -> Result<()> {
        let read = self.read;
        let prior = self.latest.prior;
        meter.scan(prior.len())?;
        let base = prior
            .iter()
            .rev()
            .find_map(|row| row.emergency.as_deref())
            .or_else(|| read.rules.map(|r| &r.emergency_supply));
        let mismatch = || invalid("emergency_supply_world_binding_mismatch");
        let binding = self.input.world_binding.ok_or_else(mismatch)?;
        let minimum = || prior.iter().filter_map(|row| row.minimum.as_ref());
        meter.scan(prior.len())?;
        meter.charge(1, binding.len())?;
        if minimum()
            .next_back()
            .map(|m| m.world.as_str())
            .or_else(|| base.and_then(|s| s.world_id.as_deref()))
            != Some(binding)
        {
            return Err(mismatch().into());
        }
        let actor = self.input.actor;
        let proposal = self.operation.governance_proposal();
        if let Some(id) = proposal {
            registration::check_approval(read, actor, self.input.command, id, meter)?;
        }
        let mut bytes = checked_sum(&[
            self.command,
            change.receipt.0.len(),
            actor.len(),
            self.input.request_id.len(),
            binding.len(),
            size_of::<PreparedWorldRule>(),
            base.map(|s| footprint(s, meter)).transpose()?.unwrap_or(0),
        ])?;
        meter.scan(prior.len())?;
        for m in minimum() {
            bytes = checked_sum(&[
                bytes,
                crate::util::measure_json_with_work_v1(&m.contract, meter.work)?,
                tree::<String, Contract>(1)?,
                table(&m.contract.certificate.signatures)?,
                tree::<String, String>(1)?,
                tree::<String, ()>(m.contract.registration.recipe_ids.len())?,
                m.region.len(),
                m.lineage.len(),
                m.id.len(),
            ])?;
        }
        let state = super::world(read);
        let visits = checked_sum(&[
            base.map_or(0, |s| s.evidence.len()),
            match self.operation {
                Operation::Request { needs, .. } => needs.len(),
                _ => 0,
            },
            8,
        ])?;
        // Evidence freshness can revalidate every retained snapshot. Each need
        // may also copy a service and look up its location and controller.
        // A snapshot builds ten per-service interval keys plus the totals,
        // balances and the evidence assembled from the latest observations.
        let observation = if matches!(self.operation, Operation::Observe { .. }) {
            let n = checked_sum(&[base.map_or(0, |s| s.minimum_services.len()), prior.len()])?;
            checked_sum(&[tree::<String, i64>(product(n, 12)?)?, product(bytes, 16)?])?
        } else {
            0
        };
        let work = checked_sum(&[product(bytes, visits)?, observation])?;
        meter.charge(work, work)?;
        let _scratch = meter.reserve(checked_sum(&[
            product(bytes, 8)?,
            product(visits, 4096)?,
            observation,
        ])?)?;
        let mut supply = base.cloned().unwrap_or_default();
        supply.world_id = Some(binding.into());
        for m in minimum() {
            supply
                .minimum_services
                .insert(m.id.clone(), m.contract.clone());
            supply
                .region_lineages
                .insert(m.region.clone(), m.lineage.clone());
        }
        for (id, value) in self.latest.restricted {
            meter.lookup(supply.restricted_power.len(), id.len())?;
            supply
                .restricted_power
                .get_mut(id)
                .ok_or(ControlPageError::Invalid("missing restricted power"))?
                .remaining = *value;
        }
        pay_source_checks(
            state,
            prior.len(),
            read.blocked.len(),
            actor,
            self.operation,
            &supply,
            meter,
        )?;
        let mut next = draft(
            self.event,
            WorldRulesStateV1 {
                emergency_supply: supply,
                ..Default::default()
            },
        );
        let mut electricity = if matches!(
            self.operation,
            Operation::Authorize { .. } | Operation::Close { .. }
        ) {
            Some(
                self.latest
                    .electricity
                    .ok_or(ControlPageError::Invalid("missing supply provider"))?,
            )
        } else {
            None
        };
        let mut failure = None;
        let mut owner = |agent: &str, player: &str, id: &str, operator: Option<&str>| {
            let mut check = || -> std::result::Result<bool, ControlPageError> {
                Ok(read.owner(read.rules, agent, meter)?.is_some_and(|o| {
                    o.player_id == player
                        && o.source_id_matches(id)
                        && operator.is_none_or(|op| o.primary_agent_id == op)
                }))
            };
            match check() {
                Ok(v) => v,
                Err(e) => {
                    failure = Some(e);
                    false
                }
            }
        };
        let mut facts = SupplyFacts {
            prior,
            state,
            electricity: electricity.as_mut(),
            owner: &mut owner,
        };
        let now = change.receipt.1.committed_at;
        let result = if let Operation::Observe { region_id } = self.operation {
            next.observe_supply_with(
                state,
                region_id,
                now,
                prior,
                read.blocked,
                |s| facts.current(s),
                self.latest.observation,
                || {
                    if let Some(root) = self.latest.state_digest {
                        return Ok(root.into());
                    }
                    self.latest.request_digest.set(true);
                    Err(invalid("need_source_unverifiable"))
                },
            )
        } else {
            next.apply_emergency_supply(&mut facts, actor, &change.receipt.0, self.operation, now)
        };
        if let Some(error) = failure {
            return Err(error.into());
        }
        let result = result?;
        let supply = next.rules.emergency_supply;
        let retained = checked_sum(&[
            footprint(&supply, meter)?,
            result.capacity(),
            proposal.map_or(0, str::len),
            result.len(),
        ])?;
        fund.add(meter, retained)?;
        change.emergency = Some(Box::new(supply));
        change.governance_effect = proposal.map(|key| (key.to_owned(), result.clone()));
        change.receipt.1.result_id = result;
        change.electricity = electricity;
        Ok(())
    }
}

// Current-source validation is called at most once and the latest evidence
// stores a set of distinct service IDs. Charge the full service upper bound.
fn pay_source_checks(
    state: &WorldState,
    prior: usize,
    blocked: usize,
    actor: &str,
    op: &Operation,
    supply: &Emergency,
    meter: &mut Meter<'_>,
) -> Result<()> {
    let location = |agent: &str, site: &str, meter: &mut Meter<'_>| -> Result<()> {
        meter.charge(prior, product(prior, agent.len())?)?;
        meter.lookup(state.agent_location_authorities.len(), agent.len())?;
        meter.lookup(state.location_anchors.len(), site.len())?;
        meter.charge(3, checked_sum(&[agent.len(), site.len(), site.len()])?)?;
        Ok(())
    };
    match op {
        Operation::Observe { .. } => {
            let n = supply.minimum_services.len();
            meter.scan(n)?;
            for service in supply.minimum_services.values() {
                let r = &service.registration;
                location(&r.beneficiary_id, &r.location_id, meter)?;
                meter.charge(blocked, product(blocked, r.beneficiary_id.len())?)?;
                meter.lookup(n, r.obligation_id.len())?;
                meter.lookup(n, r.beneficiary_id.len())?;
            }
        }
        Operation::RegisterService {
            registration: r, ..
        } => location(&r.beneficiary_id, &r.location_id, meter)?,
        Operation::Authorize { .. }
        | Operation::Request { .. }
        | Operation::Freeze { .. }
        | Operation::Allocate { .. }
        | Operation::Deliver { .. } => {
            let count = blocked.max(state.gameplay_policy.blocked_agents.len());
            meter.scan(supply.services.len())?;
            for r in supply.services.values() {
                location(&r.beneficiary_id, &r.location_id, meter)?;
                meter.charge(count, product(count, r.beneficiary_id.len())?)?;
            }
            if let Operation::Deliver { need_id, .. } = op {
                meter.lookup(supply.needs.len(), need_id.len())?;
                if let Some(n) = supply.needs.get(need_id) {
                    location(actor, &n.location_id, meter)?;
                    location(&n.beneficiary_id, &n.location_id, meter)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}
