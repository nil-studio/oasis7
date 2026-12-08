//! Canonical owner resolution for primary and claim-backed industrial subjects.

use crate::WorldState;

fn work_bytes(lengths: &[usize]) -> u64 {
    let total = lengths.iter().copied().fold(0usize, usize::saturating_add);
    u64::try_from(total).unwrap_or(u64::MAX)
}

fn lookup_work<E>(
    charge: &mut impl FnMut(u64, u64) -> Result<(), E>,
    entries: usize,
    key: &str,
) -> Result<(), E> {
    let height = (usize::BITS - entries.max(1).leading_zeros()) as u64;
    let visits = height.saturating_mul(12);
    charge(
        visits,
        visits.saturating_mul(key.len().min(u64::MAX as usize) as u64),
    )
}

fn tree_iteration_work<E>(
    charge: &mut impl FnMut(u64, u64) -> Result<(), E>,
    entries: usize,
) -> Result<(), E> {
    let height = (usize::BITS - entries.max(1).leading_zeros()) as u64;
    let visits = (entries as u64)
        .saturating_mul(2)
        .saturating_add(height.saturating_mul(2))
        .saturating_add(1);
    charge(visits, 0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAgentOwnerV1 {
    pub primary_agent_id: String,
    pub player_id: String,
    pub public_key: Option<String>,
    pub source_id: String,
    pub generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedAgentOwnerSourceId<'a> {
    Starter { agent_id: &'a str, claimed_at: u64 },
    Manufactured { acquired_event_digest: &'a str },
}

impl ResolvedAgentOwnerSourceId<'_> {
    /// Match the exact historical formatted identity without allocating a
    /// temporary String or accepting alternate decimal spellings.
    pub fn matches(self, value: &str) -> bool {
        match self {
            Self::Manufactured {
                acquired_event_digest,
            } => value
                .strip_prefix("manufactured_claim:")
                .is_some_and(|suffix| suffix == acquired_event_digest),
            Self::Starter {
                agent_id,
                claimed_at,
            } => {
                let Some(suffix) = value.strip_prefix("starter_claim:") else {
                    return false;
                };
                let Some(suffix) = suffix.strip_prefix(agent_id) else {
                    return false;
                };
                let Some(suffix) = suffix.strip_prefix(':') else {
                    return false;
                };
                let mut digits = [0u8; 20];
                let mut cursor = digits.len();
                let mut remaining = claimed_at;
                loop {
                    cursor -= 1;
                    digits[cursor] = b'0' + (remaining % 10) as u8;
                    remaining /= 10;
                    if remaining == 0 {
                        break;
                    }
                }
                std::str::from_utf8(&digits[cursor..]).ok() == Some(suffix)
            }
        }
    }

    pub fn formatted_len(self) -> Option<usize> {
        match self {
            Self::Manufactured {
                acquired_event_digest,
            } => "manufactured_claim:"
                .len()
                .checked_add(acquired_event_digest.len()),
            Self::Starter {
                agent_id,
                claimed_at,
            } => {
                let mut remaining = claimed_at;
                let mut digits = 1usize;
                while remaining >= 10 {
                    remaining /= 10;
                    digits += 1;
                }
                "starter_claim:"
                    .len()
                    .checked_add(agent_id.len())?
                    .checked_add(1)?
                    .checked_add(digits)
            }
        }
    }
}

/// Borrowed canonical owner data. The owned API below materializes this same
/// authority result; paid readers can compare its source identity without
/// cloning the owner strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedAgentOwnerView<'a> {
    pub primary_agent_id: &'a str,
    pub player_id: &'a str,
    pub public_key: Option<&'a str>,
    pub source_id: ResolvedAgentOwnerSourceId<'a>,
    pub generation: u64,
}

impl ResolvedAgentOwnerView<'_> {
    pub fn source_id_matches(self, expected: &str) -> bool {
        self.source_id.matches(expected)
    }

    pub fn materialize(self) -> ResolvedAgentOwnerV1 {
        let source_id = match self.source_id {
            ResolvedAgentOwnerSourceId::Starter {
                agent_id,
                claimed_at,
            } => format!("starter_claim:{agent_id}:{claimed_at}"),
            ResolvedAgentOwnerSourceId::Manufactured {
                acquired_event_digest,
            } => format!("manufactured_claim:{acquired_event_digest}"),
        };
        ResolvedAgentOwnerV1 {
            primary_agent_id: self.primary_agent_id.to_owned(),
            player_id: self.player_id.to_owned(),
            public_key: self.public_key.map(str::to_owned),
            source_id,
            generation: self.generation,
        }
    }
}

impl WorldState {
    pub fn is_manufactured_agent(&self, agent: &str) -> bool {
        self.is_manufactured_agent_with(agent, &mut |_, _| Ok::<_, std::convert::Infallible>(()))
            .unwrap_or(false)
    }

    pub fn is_manufactured_agent_with<E>(
        &self,
        agent: &str,
        charge: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<bool, E> {
        Self::is_manufactured_agent_with_rules(self.world_rules.as_ref(), agent, charge)
    }

    fn is_manufactured_agent_with_rules<E>(
        rules: Option<&crate::world_rules::WorldRulesStateV1>,
        agent: &str,
        charge: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<bool, E> {
        let Some(rules) = rules else {
            return Ok(false);
        };
        tree_iteration_work(charge, rules.agent_orders.len())?;
        for order in rules.agent_orders.values() {
            charge(1, work_bytes(&[order.target_agent_id.len(), agent.len()]))?;
            if order.target_agent_id == agent {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn resolved_agent_owner(&self, agent: &str) -> Option<ResolvedAgentOwnerV1> {
        self.resolved_agent_owner_view_with(
            agent,
            &mut |_, _| Ok::<_, std::convert::Infallible>(()),
        )
        .ok()?
        .map(ResolvedAgentOwnerView::materialize)
    }

    /// Resolve an owner without cloning dynamic data. The callback runs
    /// before each lookup, scan step, or string comparison so paid consumers
    /// can charge the actual source path before doing that work.
    pub fn resolved_agent_owner_view_with<E>(
        &self,
        agent: &str,
        charge: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Option<ResolvedAgentOwnerView<'_>>, E> {
        self.resolved_agent_owner_view_with_rules(self.world_rules.as_ref(), agent, charge)
    }

    pub(crate) fn resolved_agent_owner_view_with_rules<E>(
        &self,
        rules: Option<&crate::world_rules::WorldRulesStateV1>,
        agent: &str,
        charge: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Option<ResolvedAgentOwnerView<'_>>, E> {
        lookup_work(charge, self.agents.len(), agent)?;
        if !self.agents.contains_key(agent) {
            return Ok(None);
        }
        if !Self::is_manufactured_agent_with_rules(rules, agent, charge)? {
            return self.primary_owner_view(agent, charge);
        }

        let Some(rules) = rules else {
            return Ok(None);
        };
        tree_iteration_work(charge, rules.agent_orders.len())?;
        let mut delivered = false;
        for order in rules.agent_orders.values() {
            charge(1, work_bytes(&[order.target_agent_id.len(), agent.len()]))?;
            if order.target_agent_id == agent
                && order.delivered_at.is_some()
                && order.phase == crate::world_rules::AgentIndustrialPhaseV1::Delivered
            {
                delivered = true;
                break;
            }
        }
        if !delivered {
            return Ok(None);
        }

        lookup_work(charge, self.agent_claims.len(), agent)?;
        let Some(claim) = self.agent_claims.get(agent) else {
            return Ok(None);
        };
        let Some(source) = claim.control_source.as_ref() else {
            return Ok(None);
        };
        charge(
            2,
            work_bytes(&[
                claim.target_agent_id.len(),
                agent.len(),
                claim.claim_owner_id.len(),
                source.root_agent_id.len(),
            ]),
        )?;
        if claim.target_agent_id != agent || claim.claim_owner_id != source.root_agent_id {
            return Ok(None);
        }
        charge(1, work_bytes(&[source.acquired_event_digest.len()]))?;
        if source.acquired_event_digest.len() != 64 || source.acquisition_sequence == 0 {
            return Ok(None);
        }
        lookup_work(charge, self.agent_claim_acquisition_sequences.len(), agent)?;
        if self.agent_claim_acquisition_sequences.get(agent) != Some(&source.acquisition_sequence) {
            return Ok(None);
        }
        lookup_work(charge, self.starter_oc_claims.len(), &source.root_agent_id)?;
        let Some(root) = self.starter_oc_claims.get(&source.root_agent_id) else {
            return Ok(None);
        };
        charge(
            5,
            work_bytes(&[
                root.agent_id.len(),
                source.root_agent_id.len(),
                root.player_id.len(),
                source.player_id.len(),
            ]),
        )?;
        if root.agent_id != source.root_agent_id
            || root.player_id != source.player_id
            || root.claimed_at != source.root_claimed_at
            || root.player_id.is_empty()
        {
            return Ok(None);
        }
        lookup_work(charge, self.agents.len(), &source.root_agent_id)?;
        if !self.agents.contains_key(&source.root_agent_id) {
            return Ok(None);
        }
        charge(
            1,
            work_bytes(&[root.public_key.as_ref().map_or(0, String::len)]),
        )?;
        let Some(public_key) = root.public_key.as_deref().filter(|key| !key.is_empty()) else {
            return Ok(None);
        };
        Ok(Some(ResolvedAgentOwnerView {
            primary_agent_id: &source.root_agent_id,
            player_id: &source.player_id,
            public_key: Some(public_key),
            source_id: ResolvedAgentOwnerSourceId::Manufactured {
                acquired_event_digest: &source.acquired_event_digest,
            },
            generation: source.acquisition_sequence,
        }))
    }

    fn primary_owner_view<E>(
        &self,
        agent: &str,
        charge: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Option<ResolvedAgentOwnerView<'_>>, E> {
        lookup_work(charge, self.starter_oc_claims.len(), agent)?;
        let Some((agent_key, root)) = self.starter_oc_claims.get_key_value(agent) else {
            return Ok(None);
        };
        charge(
            2,
            work_bytes(&[
                root.agent_id.len(),
                agent_key.len(),
                agent.len(),
                root.player_id.len(),
            ]),
        )?;
        if root.agent_id != agent_key.as_str() || root.player_id.is_empty() {
            return Ok(None);
        }
        Ok(Some(ResolvedAgentOwnerView {
            primary_agent_id: agent_key,
            player_id: &root.player_id,
            public_key: root.public_key.as_deref(),
            source_id: ResolvedAgentOwnerSourceId::Starter {
                agent_id: agent_key,
                claimed_at: root.claimed_at,
            },
            generation: 1,
        }))
    }
}

#[cfg(test)]
#[path = "industrial_control_tests.rs"]
mod tests;
