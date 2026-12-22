use super::*;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_action::{
    EmergencyEvidenceV1 as Evidence, EmergencyServiceRegistrationV1 as Service,
    EmergencySupplyCommandV1 as C,
};

#[path = "supply_policy_types.rs"]
mod types;
use types::require_text;
pub use types::*;
#[path = "supply_policy_settlement.rs"]
mod settlement;

impl PreparedWorldRule {
    pub fn emergency_supply(
        &mut self,
        state: &WorldState,
        actor: &str,
        key: &str,
        command: &C,
        now: u64,
    ) -> Result<String, WorldError> {
        if let Some(proposal) = command.governance_proposal() {
            require_governance(
                state,
                actor,
                proposal,
                &WorldRuleCommandV1::EmergencySupply {
                    command: command.clone(),
                },
            )?;
        }
        self.apply_emergency_supply(
            &mut SupplyFacts {
                prior: &[],
                state,
                electricity: None,
                owner: &mut |agent, player, id, operator| {
                    state.resolved_agent_owner(agent).is_some_and(|owner| {
                        owner.player_id == player
                            && owner.source_id == id
                            && operator.is_none_or(|op| owner.primary_agent_id == op)
                    })
                },
            },
            actor,
            key,
            command,
            now,
        )
    }
    pub(in crate::world_rules) fn apply_emergency_supply(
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
            C::Observe { region_id } => self.observe_supply(state, region_id, now),
            C::RegisterService { registration, .. } => {
                let source = self
                    .rules
                    .emergency_supply
                    .minimum_services
                    .get(&registration.obligation_id)
                    .ok_or_else(|| invalid("need_source_unverifiable"))?;
                if registration != &source.registration
                    || source
                        .registered_at
                        .checked_add(600)
                        .is_none_or(|time| time > now)
                    || (actor != source.operator_agent_id && actor != registration.beneficiary_id)
                {
                    return Err(invalid("need_source_unverifiable"));
                }
                if !facts.current(source)
                    || !super::observation::validate_location_with(
                        state,
                        &registration.beneficiary_id,
                        &registration.location_id,
                        now,
                        latest_location(state, prior, &registration.beneficiary_id),
                    )
                {
                    return Err(invalid("need_source_unverifiable"));
                }
                self.rules
                    .emergency_supply
                    .services
                    .insert(registration.obligation_id.clone(), registration.clone());
                Ok(registration.obligation_id.clone())
            }
            C::PublishEvidence { evidence, .. } => {
                if self
                    .rules
                    .emergency_supply
                    .region_lineages
                    .get(&evidence.region_id)
                    != Some(&evidence.region_budget_lineage)
                    || evidence.source_ref
                        != format!(
                            "observations:{}",
                            crate::util::hash_json(&evidence.observations)?
                        )
                {
                    return Err(invalid("invalid_evidence"));
                }
                self.rules
                    .emergency_supply
                    .validate_observations(evidence, now, false)?;
                for observation in &evidence.observations {
                    let key = super::observation::snapshot_key(
                        &evidence.region_id,
                        observation.window_start,
                    );
                    if self.rules.emergency_supply.observations.get(&key) != Some(observation) {
                        return Err(invalid("invalid_evidence"));
                    }
                }
                self.rules
                    .emergency_supply
                    .evidence
                    .insert(key.into(), evidence.clone());
                Ok(key.into())
            }
            C::Authorize {
                evidence_id,
                reviewer_id,
                starts_at,
                expires_at,
                quantity,
                ..
            } => {
                let e = self
                    .rules
                    .emergency_supply
                    .evidence
                    .get(evidence_id)
                    .ok_or_else(|| invalid("invalid_evidence"))?
                    .clone();
                self.rules.emergency_supply.validate_evidence(&e, now)?;
                self.rules.emergency_supply.validate_current_sources_with(
                    state,
                    prior,
                    &mut |source| facts.current(source),
                    &e,
                    now,
                )?;
                if self
                    .rules
                    .emergency_supply
                    .evidence
                    .values()
                    .filter(|candidate| {
                        candidate.region_id == e.region_id
                            && candidate.region_budget_lineage == e.region_budget_lineage
                            && evidence_end(candidate) >= evidence_end(&e)
                    })
                    .any(|candidate| {
                        self.rules
                            .emergency_supply
                            .validate_observations(candidate, now, false)
                            == Ok(true)
                    })
                {
                    return Err(invalid("authorization_inactive"));
                }

                if *starts_at < now
                    || starts_at % 60 != 0
                    || *expires_at
                        <= starts_at
                            .checked_add(60)
                            .ok_or_else(|| invalid("numeric_overflow"))?
                    || *expires_at
                        > starts_at
                            .checked_add(600)
                            .ok_or_else(|| invalid("numeric_overflow"))?
                    || *quantity <= 0
                {
                    return Err(invalid("window_closed"));
                }
                if self
                    .rules
                    .emergency_supply
                    .authorizations
                    .values()
                    .any(|a| a.active && a.expires_at > now && a.region_id == e.region_id)
                {
                    return Err(invalid("region_slot_conflict"));
                }
                let provider = self
                    .rules
                    .emergency_supply
                    .services
                    .values()
                    .find(|s| {
                        s.beneficiary_id == actor
                            && s.region_id == e.region_id
                            && s.registered_at
                                .checked_add(600)
                                .is_some_and(|t| t <= e.observations[0].window_start)
                    })
                    .ok_or_else(|| invalid("need_source_unverifiable"))?
                    .clone();
                let reviewer = self
                    .rules
                    .emergency_supply
                    .services
                    .values()
                    .find(|s| {
                        s.beneficiary_id == *reviewer_id
                            && s.registered_at
                                .checked_add(600)
                                .is_some_and(|at| at <= e.observations[0].window_start)
                    })
                    .ok_or_else(|| invalid("missing_authority"))?;
                if reviewer.controller_id == provider.controller_id {
                    return Err(invalid("missing_authority"));
                }
                let reviewer_controller_id = reviewer.controller_id.clone();
                let reviewer_owner_source_id = reviewer.source_ref.clone();
                if let Some(balance) = facts.electricity.as_deref_mut() {
                    *balance = oasis7_agent_api::world_resource::checked_resource_remove_v1(
                        ResourceKind::Electricity,
                        *balance,
                        *quantity,
                    )
                    .map_err(|_| invalid("resource_blocked"))?;
                } else {
                    let agent = self
                        .agents
                        .entry(actor.into())
                        .or_insert_with(|| state.agents[actor].clone());
                    agent
                        .state
                        .resources
                        .remove(ResourceKind::Electricity, *quantity)
                        .map_err(|_| invalid("resource_blocked"))?;
                }
                self.rules.emergency_supply.authorizations.insert(
                    key.into(),
                    EmergencyAuthorizationV1 {
                        id: key.into(),
                        evidence_id: evidence_id.clone(),
                        provider_id: actor.into(),
                        reviewer_id: reviewer_id.clone(),
                        reviewer_controller_id,
                        reviewer_owner_source_id,
                        provider_controller_id: provider.controller_id,
                        region_id: e.region_id,
                        starts_at: *starts_at,
                        expires_at: *expires_at,
                        remaining: *quantity,
                        active: true,
                        requested: BTreeSet::new(),
                    },
                );
                Ok(key.into())
            }
            C::RefreshEvidence {
                authorization_id,
                evidence_id,
            } => {
                let a = self
                    .rules
                    .emergency_supply
                    .authorizations
                    .get(authorization_id)
                    .ok_or_else(|| invalid("authorization_inactive"))?
                    .clone();
                if actor != a.provider_id || !a.active || now >= a.expires_at {
                    return Err(invalid("missing_authority"));
                }
                let e = self
                    .rules
                    .emergency_supply
                    .evidence
                    .get(evidence_id)
                    .ok_or_else(|| invalid("invalid_evidence"))?;
                self.rules
                    .emergency_supply
                    .validate_observations(e, now, false)?;
                let old = &self.rules.emergency_supply.evidence[&a.evidence_id];
                if e.region_id != a.region_id
                    || e.region_budget_lineage != old.region_budget_lineage
                    || evidence_end(e) <= evidence_end(old)
                {
                    return Err(invalid("scope_mismatch"));
                }
                self.rules
                    .emergency_supply
                    .authorizations
                    .get_mut(authorization_id)
                    .unwrap()
                    .evidence_id = evidence_id.clone();
                Ok(authorization_id.clone())
            }
            C::Request {
                authorization_id,
                needs,
            } => {
                let a = self
                    .rules
                    .emergency_supply
                    .authorizations
                    .get(authorization_id)
                    .ok_or_else(|| invalid("authorization_inactive"))?
                    .clone();
                let e = self.emergency_active(facts, &a, now)?;
                if now < a.starts_at || now >= a.starts_at + 60 || needs.is_empty() {
                    return Err(invalid("window_closed"));
                }
                let latest = e.observations.last().unwrap();
                let observation_key =
                    super::observation::snapshot_key(&e.region_id, latest.window_start);
                let normal = self
                    .rules
                    .emergency_supply
                    .observation_interval_coverage
                    .get(&observation_key)
                    .ok_or_else(|| invalid("need_source_unverifiable"))?
                    .clone();
                for n in needs {
                    let service = self
                        .rules
                        .emergency_supply
                        .services
                        .get(&n.obligation_id)
                        .ok_or_else(|| invalid("need_source_unverifiable"))?
                        .clone();
                    if service.beneficiary_id != actor
                        || service.region_id != a.region_id
                        || service.controller_id == a.provider_controller_id
                        || service.controller_id == a.reviewer_controller_id
                        || !normal.contains_key(&need_key(&n.obligation_id, n.interval_start))
                        || n.interval_start % 60 != 0
                        || n.interval_start < a.starts_at + 60
                        || n.interval_start
                            .checked_add(60)
                            .is_none_or(|end| end > a.expires_at)
                    {
                        return Err(invalid("scope_mismatch"));
                    }
                }
                let mut requested = a.requested.clone();
                for n in needs {
                    requested.insert(need_key(&n.obligation_id, n.interval_start));
                }
                let obligations: BTreeSet<_> = a
                    .requested
                    .iter()
                    .filter_map(|id| {
                        self.rules
                            .emergency_supply
                            .needs
                            .get(id)
                            .map(|n| n.obligation_id.as_str())
                    })
                    .chain(needs.iter().map(|n| n.obligation_id.as_str()))
                    .collect();
                let controllers: BTreeSet<_> = obligations
                    .iter()
                    .filter_map(|id| {
                        self.rules
                            .emergency_supply
                            .services
                            .get(*id)
                            .map(|s| s.controller_id.as_str())
                    })
                    .collect();
                let locations: BTreeSet<_> = obligations
                    .iter()
                    .filter_map(|id| {
                        self.rules
                            .emergency_supply
                            .services
                            .get(*id)
                            .map(|s| s.location_id.as_str())
                    })
                    .collect();
                if requested.len() > 4096 || controllers.len() > 1024 || locations.len() > 64 {
                    self.rules
                        .emergency_supply
                        .overflowed_windows
                        .insert((a.region_id.clone(), a.starts_at));
                    return Ok(format!("overflowed:{}", authorization_id));
                }
                for n in needs {
                    let service = self
                        .rules
                        .emergency_supply
                        .services
                        .get(&n.obligation_id)
                        .ok_or_else(|| invalid("need_source_unverifiable"))?
                        .clone();
                    if service.beneficiary_id != actor
                        || service.region_id != a.region_id
                        || service.controller_id == a.provider_controller_id
                        || service.controller_id == a.reviewer_controller_id
                        || !normal.contains_key(&need_key(&n.obligation_id, n.interval_start))
                        || n.interval_start % 60 != 0
                        || n.interval_start < a.starts_at + 60
                        || n.interval_start
                            .checked_add(60)
                            .is_none_or(|end| end > a.expires_at)
                    {
                        return Err(invalid("scope_mismatch"));
                    }
                    let id = need_key(&n.obligation_id, n.interval_start);
                    if let Some(existing) = self.rules.emergency_supply.needs.get_mut(&id) {
                        if existing.minimum != service.electricity_per_interval {
                            return Err(invalid("snapshot_conflict"));
                        }
                        existing.normal_coverage =
                            normal[&need_key(&n.obligation_id, n.interval_start)];
                    } else {
                        self.rules.emergency_supply.needs.insert(
                            id.clone(),
                            EmergencyNeedLedgerV1 {
                                obligation_id: service.obligation_id,
                                controller_id: service.controller_id,
                                location_id: service.location_id,
                                beneficiary_id: service.beneficiary_id,
                                interval_start: n.interval_start,
                                minimum: service.electricity_per_interval,
                                normal_coverage: normal
                                    [&need_key(&n.obligation_id, n.interval_start)],
                                fulfilled: 0,
                                reserved: 0,
                                public_critical: service.public_critical,
                            },
                        );
                    }
                    self.rules
                        .emergency_supply
                        .authorizations
                        .get_mut(authorization_id)
                        .unwrap()
                        .requested
                        .insert(id);
                }
                Ok(authorization_id.clone())
            }
            C::Freeze { .. }
            | C::Allocate { .. }
            | C::Deliver { .. }
            | C::OpenReview { .. }
            | C::DecideReview { .. }
            | C::Close { .. } => {
                self.apply_emergency_supply_settlement(facts, actor, key, command, now)
            }
        }
    }
    pub(super) fn emergency_active(
        &self,
        facts: &mut SupplyFacts<'_>,
        a: &EmergencyAuthorizationV1,
        now: u64,
    ) -> Result<Evidence, WorldError> {
        let state = facts.state;
        let prior = facts.prior;
        let e = self
            .rules
            .emergency_supply
            .evidence
            .get(&a.evidence_id)
            .ok_or_else(|| invalid("invalid_evidence"))?;
        if self
            .rules
            .emergency_supply
            .overflowed_windows
            .contains(&(a.region_id.clone(), a.starts_at))
        {
            return Err(invalid("batch_overflow"));
        }
        if !a.active || now < a.starts_at || now >= a.expires_at {
            return Err(invalid("authorization_inactive"));
        }
        if self
            .rules
            .emergency_supply
            .evidence
            .values()
            .filter(|candidate| {
                candidate.region_id == e.region_id
                    && candidate.region_budget_lineage == e.region_budget_lineage
                    && evidence_end(candidate) >= evidence_end(e)
            })
            .any(|candidate| {
                self.rules
                    .emergency_supply
                    .validate_observations(candidate, now, false)
                    == Ok(true)
            })
        {
            return Err(invalid("authorization_inactive"));
        }
        self.rules.emergency_supply.validate_current_sources_with(
            state,
            prior,
            &mut |source| facts.current(source),
            e,
            now,
        )?;
        if !fresh(e, now) {
            return Err(invalid("evidence_stale"));
        }
        Ok(e.clone())
    }
}
