//! Reader-scoped projections and emergency supply source/consumption validators.

use super::*;

pub fn supply_snapshot_key(region: &str, window: u64) -> String {
    format!(
        "observation:{}",
        blake3::hash(format!("{}:{region}:{window}", region.len()).as_bytes()).to_hex()
    )
}

#[doc(hidden)]
pub fn validate_location_in_view(
    view: OrganizationWorldView<'_>,
    agent: &str,
    location: &str,
    now: u64,
    authority: Option<&AgentLocationAuthorityV1>,
) -> bool {
    authority.is_some_and(|a| {
        a.active && a.agent_id == agent && a.location_id == location && a.effective_at <= now
    }) && view
        .location_anchors
        .get(location)
        .is_some_and(|a| a.active && a.location_id == location && a.effective_at <= now)
}

pub fn source_owner_is_current_in_view(
    view: OrganizationWorldView<'_>,
    source: &MinimumServiceContractV1,
) -> bool {
    view.resolved_agent_owner(&source.registration.beneficiary_id)
        .is_some_and(|owner| {
            owner.player_id == source.registration.controller_id
                && owner.source_id == source.owner_source_id
                && owner.source_id == source.registration.source_ref
                && owner.primary_agent_id == source.operator_agent_id
        })
}

impl WorldRulesStateV1 {
    pub fn has_exact_request(
        &self,
        actor: &str,
        request: &str,
        command: &WorldRuleCommandV1,
    ) -> bool {
        self.requests
            .get(&request_key(actor, request))
            .is_some_and(|receipt| {
                receipt.actor_id == actor
                    && receipt.request_id == request
                    && receipt.command == *command
            })
    }

    /// Public outcomes retain identity and phase; private demand/request bodies
    /// require the participating actor or the resource provider.
    pub fn for_reader(&self, reader: Option<&str>) -> Self {
        let mut value = self.clone();
        value
            .agent_orders
            .retain(|_, o| reader == Some(o.owner_id.as_str()));
        value.requests.retain(|_, r| {
            Some(r.actor_id.as_str()) == reader
                && !matches!(
                    r.command,
                    WorldRuleCommandV1::IndustrialWork { .. }
                        | WorldRuleCommandV1::RecipeSubstitution { .. }
                        | WorldRuleCommandV1::OrdinaryStarter { .. }
                )
        });
        value.industrial_work = IndustrialWorkStateV1::default();
        value.substitution = SubstitutionStateV1::default();
        value.ordinary_starter.claims.clear();
        value.emergency_supply = self.emergency_supply.for_reader(reader);
        value.organization_continuity = self.organization_continuity.for_reader(reader);
        let mut visible_lineages = BTreeSet::new();
        for auth in self.supply_authorizations.values() {
            for beneficiary in &auth.beneficiaries {
                if reader == Some(auth.provider_id.as_str()) || reader == Some(beneficiary.as_str())
                {
                    visible_lineages.insert(lineage(auth, beneficiary));
                }
            }
        }
        for auth in value.supply_authorizations.values_mut() {
            let provider = reader == Some(auth.provider_id.as_str());
            auth.requests
                .retain(|id, _| provider || reader == Some(id.as_str()));
        }
        for batch in value.supply_batches.values_mut() {
            let provider = self
                .supply_authorizations
                .get(&batch.authorization_id)
                .is_some_and(|auth| reader == Some(auth.provider_id.as_str()));
            batch
                .demands
                .retain(|id, _| provider || reader == Some(id.as_str()));
            batch
                .allocation
                .retain(|id, _| provider || reader == Some(id.as_str()));
            batch
                .frozen_lineages
                .retain(|id, _| visible_lineages.contains(id));
        }
        value
            .supply_lineages
            .retain(|id, _| visible_lineages.contains(id));
        value.supply_shipments.retain(|_, s| {
            reader == Some(s.beneficiary_id.as_str())
                || self
                    .supply_authorizations
                    .get(&s.authorization_id)
                    .is_some_and(|auth| reader == Some(auth.provider_id.as_str()))
        });
        for case in value.organization_cases.values_mut() {
            let custodian = reader == Some(case.founder_id.as_str())
                || case
                    .grants
                    .values()
                    .any(|g| reader == Some(g.delegate_id.as_str()));
            case.requests
                .retain(|_, r| custodian || reader == Some(r.requester_id.as_str()));
        }
        value
    }

    /// Reacquiring an Agent identity does not grant access to its former owner's records.
    pub fn for_current_reader<'a>(
        &self,
        state: impl Into<OrganizationWorldView<'a>>,
        reader: Option<&str>,
    ) -> Self {
        let state = state.into();
        let mut view = self.for_reader(reader);
        let Some((actor, binding)) = reader.and_then(|actor| {
            owner_binding_digest_from_owner(state.resolved_agent_owner(actor))
                .ok()
                .map(|binding| (actor, binding))
        }) else {
            view.requests.retain(|_, r| {
                !matches!(
                    r.command,
                    WorldRuleCommandV1::IndustrialWork { .. }
                        | WorldRuleCommandV1::RecipeSubstitution { .. }
                )
            });
            return view;
        };
        let mut work = industrial_work::for_reader(&self.industrial_work, actor);
        work.roots.retain(|_, r| r.owner_binding_digest == binding);
        work.lots.retain(|id, _| {
            work.imported_lot_authorities
                .get(id)
                .is_some_and(|a| a.owner_binding_digest == binding)
        });
        work.imported_lot_authorities
            .retain(|id, _| work.lots.contains_key(id));
        work.receipts.retain(|_, receipt| {
            work.roots
                .get(&receipt.root_ref.id)
                .is_some_and(|root| root.root_ref == receipt.root_ref)
        });
        work.bindings.retain(|plan| {
            work.roots
                .get(&plan.root_ref.id)
                .is_some_and(|root| root.root_ref == plan.root_ref)
        });
        work.dispositions
            .retain(|id, _| work.roots.contains_key(id));
        let mut substitutions = substitution_state_for_reader(&self.substitution, actor);
        substitutions.authorities.retain(|_, a| {
            a.owner_binding_digest == binding
                && work
                    .roots
                    .get(&a.root_ref.id)
                    .is_some_and(|r| r.root_ref == a.root_ref)
        });
        substitutions.decisions.retain(|_, d| {
            d.candidate.authority.owner_binding_digest == binding
                && work
                    .roots
                    .get(&d.intent.preview.request.root_ref.id)
                    .is_some_and(|r| r.root_ref == d.intent.preview.request.root_ref)
        });
        substitutions
            .settlements
            .retain(|id, _| substitutions.decisions.contains_key(id));
        substitutions.conversion_domains.retain(|key| {
            substitutions.decisions.values().any(|d| {
                d.candidate
                    .plan
                    .as_ref()
                    .is_some_and(|plan| plan.domain_key == *key)
            })
        });
        substitutions
            .terminal_used
            .retain(|id, _| substitutions.authorities.contains_key(id));
        substitutions.retained_residuals.retain(|_, residual| {
            substitutions
                .settlements
                .values()
                .any(|settlement| settlement.receipt_ref == residual.settlement_ref)
        });
        view.requests = self
            .requests
            .iter()
            .filter(|(_, receipt)| receipt.actor_id == actor)
            .map(|(id, receipt)| (id.clone(), receipt.clone()))
            .collect();
        view.requests.retain(|_, receipt| match &receipt.command {
            WorldRuleCommandV1::OrdinaryStarter { .. } => false,
            WorldRuleCommandV1::IndustrialWork { command } => match command.as_ref() {
                IndustrialWorkCommandV1::ImportQualifiedLot { facts, .. } => {
                    facts.owner_binding_digest == binding
                }
                IndustrialWorkCommandV1::AcceptRoot { authority, .. } => {
                    authority.owner_binding_digest == binding
                }
                IndustrialWorkCommandV1::ReleaseLot { lot_ref } => work
                    .lots
                    .get(&lot_ref.id)
                    .is_some_and(|l| l.lot_ref == *lot_ref),
                IndustrialWorkCommandV1::StartRoot { root_ref, .. }
                | IndustrialWorkCommandV1::TerminateRoot { root_ref, .. } => work
                    .roots
                    .get(&root_ref.id)
                    .is_some_and(|r| r.root_ref == *root_ref),
            },
            WorldRuleCommandV1::RecipeSubstitution { command } => match command.as_ref() {
                RecipeSubstitutionCommandV1::PublishAuthority { authority, .. } => {
                    authority.owner_binding_digest == binding
                }
                RecipeSubstitutionCommandV1::Confirm { confirmation } => work
                    .roots
                    .get(&confirmation.preview.request.root_ref.id)
                    .is_some_and(|r| r.root_ref == confirmation.preview.request.root_ref),
                RecipeSubstitutionCommandV1::Convert { decision_ref }
                | RecipeSubstitutionCommandV1::ApplyBinding { decision_ref }
                | RecipeSubstitutionCommandV1::Cutover { decision_ref, .. } => substitutions
                    .decisions
                    .get(&decision_ref.id)
                    .is_some_and(|d| d.decision_ref == *decision_ref),
            },
            _ => true,
        });
        view.industrial_work = work;
        view.substitution = substitutions;
        view
    }
}

impl EmergencySupplyStateV1 {
    pub fn due_observation_regions(&self, now: u64) -> Vec<String> {
        let Some(window) = now.checked_sub(60) else {
            return Vec::new();
        };
        if !now.is_multiple_of(60) {
            return Vec::new();
        }
        self.minimum_services
            .values()
            .filter(|source| {
                source
                    .registered_at
                    .checked_add(600)
                    .is_some_and(|time| time <= window)
            })
            .map(|source| source.registration.region_id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter(|region| {
                !self
                    .observations
                    .contains_key(&supply_snapshot_key(region, window))
            })
            .collect()
    }

    pub fn validate_current_sources<'a>(
        &self,
        state: impl Into<OrganizationWorldView<'a>>,
        e: &EmergencyEvidenceV1,
        now: u64,
    ) -> Result<(), WorldError> {
        let view = state.into();
        let empty: [&DummyStagedRecovery; 0] = [];
        self.validate_current_sources_with(
            view,
            &empty,
            &mut |source| source_owner_is_current_in_view(view, source),
            e,
            now,
        )
    }

    #[doc(hidden)]
    pub fn validate_current_sources_with<'a, R: StagedStarterRecoveryItem + 'a>(
        &self,
        state: impl Into<OrganizationWorldView<'a>>,
        prior: &'a [&'a R],
        current: &mut impl FnMut(&MinimumServiceContractV1) -> bool,
        e: &EmergencyEvidenceV1,
        now: u64,
    ) -> Result<(), WorldError> {
        let view = state.into();
        self.validate_sources_at(
            view,
            prior,
            &view.gameplay_policy.blocked_agents,
            current,
            e,
            now,
        )
    }

    pub fn validate_sources_at<'a, R: StagedStarterRecoveryItem + 'a>(
        &self,
        state: impl Into<OrganizationWorldView<'a>>,
        prior: &'a [&'a R],
        blocked: &[String],
        current: &mut impl FnMut(&MinimumServiceContractV1) -> bool,
        e: &EmergencyEvidenceV1,
        now: u64,
    ) -> Result<(), WorldError> {
        let view = state.into();
        for id in &e
            .observations
            .last()
            .ok_or_else(|| invalid("invalid_evidence"))?
            .obligation_ids
        {
            let service = self
                .services
                .get(id)
                .ok_or_else(|| invalid("need_source_unverifiable"))?;
            let latest = prior
                .iter()
                .rev()
                .find_map(|item| item.staged_agent_location(&service.beneficiary_id))
                .or_else(|| view.agent_location_authorities.get(&service.beneficiary_id));
            if !self.minimum_services.contains_key(id)
                || self
                    .minimum_services
                    .get(id)
                    .is_none_or(|source| !current(source))
                || !validate_location_in_view(
                    view,
                    &service.beneficiary_id,
                    &service.location_id,
                    now,
                    latest,
                )
                || blocked.contains(&service.beneficiary_id)
            {
                return Err(invalid("need_source_unverifiable"));
            }
        }
        Ok(())
    }

    pub fn prepare_consumption_for_world<'a>(
        &self,
        state: impl Into<OrganizationWorldView<'a>>,
        actor: &str,
        obligation: &str,
        recipe: &str,
        now: u64,
        quantity: i64,
    ) -> Result<Self, WorldError> {
        let view = state.into();
        let owner =
            view.resolved_agent_owner_view_with(actor, &mut |_, _| {
                Ok::<_, std::convert::Infallible>(())
            })
            .expect("infallible hot owner");
        self.check_consumption_source(view, actor, obligation, now, owner)?;
        self.prepare_consumption(actor, obligation, recipe, now, quantity)
    }

    pub fn check_consumption_source<'a>(
        &self,
        state: impl Into<OrganizationWorldView<'a>>,
        actor: &str,
        obligation: &str,
        now: u64,
        owner: Option<ResolvedAgentOwnerView<'_>>,
    ) -> Result<(), WorldError> {
        let view = state.into();
        self.check_consumption_at(
            view,
            actor,
            obligation,
            now,
            owner,
            view.agent_location_authorities.get(actor),
        )
    }

    pub fn check_consumption_at<'a>(
        &self,
        state: impl Into<OrganizationWorldView<'a>>,
        actor: &str,
        obligation: &str,
        now: u64,
        owner: Option<ResolvedAgentOwnerView<'_>>,
        location: Option<&AgentLocationAuthorityV1>,
    ) -> Result<(), WorldError> {
        let view = state.into();
        let source = self
            .minimum_services
            .get(obligation)
            .ok_or_else(|| invalid("need_source_unverifiable"))?;
        let service = self
            .services
            .get(obligation)
            .ok_or_else(|| invalid("need_source_unverifiable"))?;
        if service != &source.registration
            || service.beneficiary_id != actor
            || source
                .registered_at
                .checked_add(600)
                .is_none_or(|at| at > now)
            || owner.is_none_or(|owner| {
                owner.player_id != source.registration.controller_id
                    || !owner.source_id_matches(&source.owner_source_id)
                    || source.owner_source_id != source.registration.source_ref
                    || owner.primary_agent_id != source.operator_agent_id
            })
            || view
                .gameplay_policy
                .blocked_agents
                .contains(&actor.to_string())
        {
            return Err(invalid("need_source_unverifiable"));
        }
        if !validate_location_in_view(view, actor, &service.location_id, now, location) {
            return Err(invalid("unsupported_resource_path"));
        }
        Ok(())
    }
}

struct DummyStagedRecovery;
impl StagedStarterRecoveryItem for DummyStagedRecovery {
    fn staged_starter_grant(&self) -> Option<(&str, &OrdinaryStarterClaimV1)> {
        None
    }
    fn staged_agent_location(&self, _agent: &str) -> Option<&AgentLocationAuthorityV1> {
        None
    }
}
