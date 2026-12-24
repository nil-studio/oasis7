use super::World;

/// Meter used by the shared Runtime identity resolver. The Hot implementation
/// is infallible; paged consumers pay each map lookup/comparison and may fund
/// the exact world-binding hash before the same ordered checks.
pub(crate) trait IndustrialIdentityWorkMeter {
    type Error;

    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error>;

    fn lookup(&mut self, entries: usize, key: &str) -> Result<(), Self::Error> {
        let height = (usize::BITS - entries.max(1).leading_zeros()) as u64;
        let visits = height.saturating_mul(12);
        self.work(visits, visits.saturating_mul(key.len() as u64))
    }

    fn text_eq(&mut self, left: &str, right: &str) -> Result<bool, Self::Error> {
        self.work(1, left.len().saturating_add(right.len()) as u64)?;
        Ok(left == right)
    }
}

pub(crate) trait IndustrialIdentityMeter: IndustrialIdentityWorkMeter {
    /// This preserves the original `Option<String> == Option<String>` check.
    /// In particular, a Hot hash codec error remains `None`; a paid Work error
    /// must propagate and may never be converted into that business result.
    fn world_binding_matches(&mut self, expected: Option<&str>) -> Result<bool, Self::Error>;
}

struct HotIndustrialIdentityMeter<'a> {
    world: &'a World,
}

impl IndustrialIdentityMeter for HotIndustrialIdentityMeter<'_> {
    fn world_binding_matches(&mut self, expected: Option<&str>) -> Result<bool, Self::Error> {
        Ok(expected == self.world.world_rule_binding().as_deref())
    }
}

impl IndustrialIdentityWorkMeter for HotIndustrialIdentityMeter<'_> {
    type Error = std::convert::Infallible;

    fn work(&mut self, _visits: u64, _bytes: u64) -> Result<(), Self::Error> {
        Ok(())
    }
}

use crate::CapabilityAgentIdentity;
pub use oasis7_world_state::world::industrial_control::*;
impl World {
    pub(crate) fn world_rule_binding(&self) -> Option<String> {
        crate::util::hash_json(&self.world_rule_binding_preimage()?).ok()
    }

    pub(crate) fn world_rule_binding_preimage(&self) -> Option<(&str, &str, &str, &str)> {
        let manifest = self.chain_resource_manifest();
        let genesis = manifest
            .genesis_ref
            .as_deref()
            .filter(|text| !text.is_empty())?;
        if manifest.world_id.is_empty() || manifest.chain_id.is_empty() {
            return None;
        }
        Some((
            "oasis7-world-rule-world-v1",
            &manifest.world_id,
            &manifest.chain_id,
            genesis,
        ))
    }
    /// Native grants bind the current credential generation as well as the
    /// immutable economic claim source. Reauthentication cannot revive a grant.
    pub fn current_agent_owner(&self, agent: &str) -> Option<ResolvedAgentOwnerV1> {
        self.current_agent_owner_with_revocation_state(&self.capability_revocation_state, agent)
    }
    pub(crate) fn current_agent_owner_with_revocation_state(
        &self,
        rev: &crate::capability_authorization::CapabilityRevocationState,
        agent: &str,
    ) -> Option<ResolvedAgentOwnerV1> {
        let participant = rev
            .participants
            .bindings
            .values()
            .find(|receipt| receipt.agent_id == agent);
        if let Some(receipt) = participant {
            return self.current_participant_owner(rev, receipt);
        }
        let mut owner = self.state.resolved_agent_owner(agent)?;
        if !self.state.is_manufactured_agent(agent) {
            return Some(owner);
        }
        let identity = self.current_agent_identity_with_revocation_state(rev, agent)?;
        if owner.player_id != identity.owner_binding {
            return None;
        }
        if self.state.is_manufactured_agent(agent) {
            owner.source_id = format!("{}:identity:{}", owner.source_id, identity.generation);
            owner.generation = identity.generation;
        }
        Some(owner)
    }
    /// Resolve a participant from the validated registry of this World.
    /// Never accept an external receipt, infer an Agent from the account key
    /// (imported Agents have arbitrary IDs), or fall back to a general claim.
    /// This read does not authenticate a caller or authorize control.
    pub fn current_registered_participant_owner(
        &self,
        account_key: &str,
    ) -> Option<ResolvedAgentOwnerV1> {
        let rev = &self.capability_revocation_state;
        let receipt = rev.participants.bindings.get(account_key)?;
        self.current_participant_owner(rev, receipt)
    }

    /// The caller has already selected this receipt from the same registry.
    /// Reuse the ordinary owner checks without a second linear search by Agent.
    pub(crate) fn current_participant_owner(
        &self,
        rev: &crate::capability_authorization::CapabilityRevocationState,
        receipt: &oasis7_agent_api::game::GameParticipantReceiptV1,
    ) -> Option<ResolvedAgentOwnerV1> {
        let agent = receipt.agent_id.as_str();
        let policy = rev.participants.policy.as_ref()?;
        let identity = self.current_agent_identity_with_revocation_state(rev, agent)?;
        let manifest = self.chain_resource_manifest();
        if !self.state.agents.contains_key(agent)
            || self.state.is_manufactured_agent(agent)
            || receipt.world_id != manifest.world_id
            || manifest.genesis_ref.as_ref() != Some(&receipt.genesis_digest)
            || !receipt
                .identity_namespace
                .same_authority(&policy.identity_namespace)
            || !crate::service_admission::participant::namespace_was_authorized_in_state(
                rev,
                &receipt.identity_namespace,
            )
            || identity.owner_binding != receipt.owner_binding
            || identity.generation != receipt.owner_generation.0
            || self.state.agent_claims.get(agent).is_some_and(|claim| {
                claim.claim_owner_id != agent || claim.control_source.is_some()
            })
        {
            return None;
        }
        if let Some(starter) = self.state.starter_oc_claims.get(agent)
            && (starter.agent_id != agent
                || starter.player_id != receipt.owner_binding
                || starter.public_key.as_ref() != Some(&receipt.owner_public_key))
        {
            return None;
        }
        Some(ResolvedAgentOwnerV1 {
            primary_agent_id: agent.into(),
            player_id: receipt.owner_binding.clone(),
            public_key: Some(receipt.owner_public_key.clone()),
            source_id: format!("participant:{}", receipt.business_digest),
            generation: identity.generation,
        })
    }
    pub fn current_agent_identity(&self, agent: &str) -> Option<CapabilityAgentIdentity> {
        self.current_agent_identity_with_revocation_state(&self.capability_revocation_state, agent)
    }
    pub(crate) fn current_agent_identity_with_revocation_state(
        &self,
        rev: &crate::capability_authorization::CapabilityRevocationState,
        agent: &str,
    ) -> Option<CapabilityAgentIdentity> {
        let mut meter = HotIndustrialIdentityMeter { world: self };
        self.current_agent_identity_view_with_meter(rev, agent, &mut meter)
            .ok()?
            .map(|(owner_binding, generation)| CapabilityAgentIdentity {
                owner_binding: owner_binding.to_owned(),
                generation,
            })
    }

    /// Borrow the exact identity used by the existing Hot path. This is the
    /// one shared source for Hot materialization and paid conflict checks.
    pub(crate) fn current_agent_identity_view_with_meter<'a, M>(
        &'a self,
        rev: &'a crate::capability_authorization::CapabilityRevocationState,
        agent: &str,
        meter: &mut M,
    ) -> Result<Option<(&'a str, u64)>, M::Error>
    where
        M: IndustrialIdentityMeter,
    {
        let manufactured = self
            .state
            .is_manufactured_agent_with(agent, &mut |visits, bytes| meter.work(visits, bytes))?;
        if !manufactured {
            meter.lookup(rev.agent_identities.len(), agent)?;
            return Ok(rev
                .agent_identities
                .get(agent)
                .map(|identity| (identity.owner_binding.as_str(), identity.generation)));
        }

        let Some(rules) = &self.state.world_rules else {
            return Ok(None);
        };
        let order_count = rules.agent_orders.len();
        let order_height = (usize::BITS - order_count.max(1).leading_zeros()) as u64;
        let order_walk = (order_count as u64)
            .saturating_mul(2)
            .saturating_add(order_height.saturating_mul(2))
            .saturating_add(1);
        meter.work(order_walk, 0)?;
        let mut candidate_order = None;
        for candidate in rules.agent_orders.values() {
            meter.work(
                1,
                candidate.target_agent_id.len().saturating_add(agent.len()) as u64,
            )?;
            if candidate.target_agent_id == agent && candidate.delivered_at.is_some() {
                candidate_order = Some(candidate);
                break;
            }
        }
        let Some(order) = candidate_order else {
            return Ok(None);
        };
        if !meter.world_binding_matches(order.quote.world_binding.as_deref())? {
            return Ok(None);
        }
        let owner = self
            .state
            .resolved_agent_owner_view_with(agent, &mut |visits, bytes| {
                meter.work(visits, bytes)
            })?;
        let Some(owner) = owner else {
            return Ok(None);
        };
        manufactured_identity_from_owner(rev, agent, owner, meter)
    }

    /// Preserve the existing `is_some_and` behavior while allowing a paid
    /// caller to meter identity lookup/comparison before the Hot check.
    pub(crate) fn industrial_owner_identity_conflicts_with_meter<M>(
        &self,
        owner: &str,
        player: &str,
        meter: &mut M,
    ) -> Result<bool, M::Error>
    where
        M: IndustrialIdentityMeter,
    {
        let Some((identity, _)) = self.current_agent_identity_view_with_meter(
            &self.capability_revocation_state,
            owner,
            meter,
        )?
        else {
            return Ok(false);
        };
        Ok(!meter.text_eq(identity, player)?)
    }
}

/// A checkpoint advances on root credential changes; acquisitions advance the
/// persistent per-target sequence without requiring another identity event.
pub(crate) fn manufactured_identity_generation(
    revocation: &crate::capability_authorization::CapabilityRevocationState,
    target: &str,
    acquisition_sequence: u64,
) -> Option<u64> {
    let mut meter = HotIndustrialIdentityWorkMeter;
    manufactured_identity_generation_with_meter(
        revocation,
        target,
        acquisition_sequence,
        &mut meter,
    )
    .ok()?
}

struct HotIndustrialIdentityWorkMeter;

impl IndustrialIdentityWorkMeter for HotIndustrialIdentityWorkMeter {
    type Error = std::convert::Infallible;

    fn work(&mut self, _visits: u64, _bytes: u64) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// Complete the original Runtime identity check once the source has resolved
/// the economic owner and validated the applicable delivery world binding.
pub(crate) fn manufactured_identity_from_owner<'a, M: IndustrialIdentityWorkMeter>(
    rev: &'a crate::capability_authorization::CapabilityRevocationState,
    agent: &str,
    owner: ResolvedAgentOwnerView<'_>,
    meter: &mut M,
) -> Result<Option<(&'a str, u64)>, M::Error> {
    meter.lookup(rev.agent_identities.len(), owner.primary_agent_id)?;
    let Some(root) = rev.agent_identities.get(owner.primary_agent_id) else {
        return Ok(None);
    };
    if !meter.text_eq(&root.owner_binding, owner.player_id)? {
        return Ok(None);
    }
    let Some(generation) =
        manufactured_identity_generation_with_meter(rev, agent, owner.generation, meter)?
    else {
        return Ok(None);
    };
    Ok(Some((root.owner_binding.as_str(), generation)))
}

fn manufactured_identity_generation_with_meter<M: IndustrialIdentityWorkMeter>(
    revocation: &crate::capability_authorization::CapabilityRevocationState,
    target: &str,
    acquisition_sequence: u64,
    meter: &mut M,
) -> Result<Option<u64>, M::Error> {
    if acquisition_sequence == 0 {
        return Ok(None);
    }
    meter.lookup(
        revocation.manufactured_identity_acquisition_sequences.len(),
        target,
    )?;
    let Some(checkpoint_sequence) = revocation
        .manufactured_identity_acquisition_sequences
        .get(target)
    else {
        return Ok(Some(acquisition_sequence));
    };
    meter.lookup(revocation.agent_identities.len(), target)?;
    let Some(checkpoint) = revocation.agent_identities.get(target) else {
        return Ok(None);
    };
    let Some(delta) = acquisition_sequence.checked_sub(*checkpoint_sequence) else {
        return Ok(None);
    };
    let Some(generation) = checkpoint.generation.checked_add(delta) else {
        return Ok(None);
    };
    Ok((generation > 0).then_some(generation))
}

impl World {
    pub(crate) fn validate_manufactured_identity_acquisition(
        &self,
        event: &crate::DomainEvent,
    ) -> Result<(), crate::WorldError> {
        let target = match event {
            crate::DomainEvent::AgentClaimed {
                acquisition_contract_version: 1,
                target_agent_id,
                ..
            } if self.state.is_manufactured_agent(target_agent_id) => {
                Some(target_agent_id.as_str())
            }
            crate::DomainEvent::WorldRuleCommitted {
                command:
                    oasis7_agent_api::world_action::WorldRuleCommandV1::DeliverAgentOrder { order_id },
                ..
            } => self
                .state
                .world_rules
                .as_ref()
                .and_then(|r| r.agent_orders.get(order_id))
                .filter(|o| o.delivered_at.is_none())
                .map(|o| o.target_agent_id.as_str()),
            _ => None,
        };
        if let Some(target) = target {
            let sequence = self
                .state
                .agent_claim_acquisition_sequences
                .get(target)
                .copied()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or_else(|| {
                    crate::world_rules::invalid("manufactured_identity_generation_overflow")
                })?;
            manufactured_identity_generation(&self.capability_revocation_state, target, sequence)
                .ok_or_else(|| {
                crate::world_rules::invalid("manufactured_identity_generation_overflow")
            })?;
        }
        Ok(())
    }
}
