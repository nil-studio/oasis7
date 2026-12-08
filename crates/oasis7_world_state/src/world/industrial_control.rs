//! Canonical owner resolution for primary and claim-backed industrial subjects.

use crate::WorldState;
use crate::gameplay_state::{AgentClaimState, StarterOcClaimState};
use crate::world_rules::{AgentIndustrialPhaseV1, WorldRulesStateV1};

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

    pub(crate) fn resolved_agent_owner_view_with_rules<'a, E>(
        &'a self,
        rules: Option<&'a WorldRulesStateV1>,
        agent: &str,
        charge: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Option<ResolvedAgentOwnerView<'a>>, E> {
        resolve_agent_owner_view(
            &mut RetainedAgentOwnerRead {
                world: self,
                rules,
                charge,
            },
            agent,
        )
    }
}

pub(crate) trait AgentOwnerRead<'a> {
    type Error;
    fn charge(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error>;
    fn actor_present(&mut self, actor: &str) -> Result<bool, Self::Error>;
    fn manufactured(&mut self, actor: &str, delivered: bool) -> Result<bool, Self::Error>;
    fn claim(&mut self, actor: &str) -> Result<Option<&'a AgentClaimState>, Self::Error>;
    fn acquisition_sequence(&mut self, actor: &str) -> Result<Option<u64>, Self::Error>;
    fn starter(
        &mut self,
        actor: &str,
    ) -> Result<Option<(&'a str, &'a StarterOcClaimState)>, Self::Error>;
}

struct RetainedAgentOwnerRead<'a, 'm, F> {
    world: &'a WorldState,
    rules: Option<&'a WorldRulesStateV1>,
    charge: &'m mut F,
}

impl<'a, E, F: FnMut(u64, u64) -> Result<(), E>> AgentOwnerRead<'a>
    for RetainedAgentOwnerRead<'a, '_, F>
{
    type Error = E;

    fn charge(&mut self, visits: u64, bytes: u64) -> Result<(), E> {
        (self.charge)(visits, bytes)
    }

    fn actor_present(&mut self, actor: &str) -> Result<bool, E> {
        lookup_work(self.charge, self.world.agents.len(), actor)?;
        Ok(self.world.agents.contains_key(actor))
    }

    fn manufactured(&mut self, actor: &str, delivered: bool) -> Result<bool, E> {
        if !delivered {
            return WorldState::is_manufactured_agent_with_rules(self.rules, actor, self.charge);
        }
        let Some(rules) = self.rules else {
            return Ok(false);
        };
        tree_iteration_work(self.charge, rules.agent_orders.len())?;
        for order in rules.agent_orders.values() {
            self.charge(1, work_bytes(&[order.target_agent_id.len(), actor.len()]))?;
            if order.target_agent_id == actor
                && order.delivered_at.is_some()
                && order.phase == AgentIndustrialPhaseV1::Delivered
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn claim(&mut self, actor: &str) -> Result<Option<&'a AgentClaimState>, E> {
        lookup_work(self.charge, self.world.agent_claims.len(), actor)?;
        Ok(self.world.agent_claims.get(actor))
    }

    fn acquisition_sequence(&mut self, actor: &str) -> Result<Option<u64>, E> {
        lookup_work(
            self.charge,
            self.world.agent_claim_acquisition_sequences.len(),
            actor,
        )?;
        Ok(self
            .world
            .agent_claim_acquisition_sequences
            .get(actor)
            .copied())
    }

    fn starter(&mut self, actor: &str) -> Result<Option<(&'a str, &'a StarterOcClaimState)>, E> {
        lookup_work(self.charge, self.world.starter_oc_claims.len(), actor)?;
        Ok(self
            .world
            .starter_oc_claims
            .get_key_value(actor)
            .map(|(key, row)| (key.as_str(), row)))
    }
}

/// The actual authority rules are common to retained and earlier accepted
/// state files. In either source the outer keys are authoritative.
pub(crate) fn resolve_agent_owner_view<'a, R: AgentOwnerRead<'a>>(
    read: &mut R,
    agent: &str,
) -> Result<Option<ResolvedAgentOwnerView<'a>>, R::Error> {
    if !read.actor_present(agent)? {
        return Ok(None);
    }
    if !read.manufactured(agent, false)? {
        let Some((key, root)) = read.starter(agent)? else {
            return Ok(None);
        };
        read.charge(
            2,
            work_bytes(&[
                root.agent_id.len(),
                key.len(),
                agent.len(),
                root.player_id.len(),
            ]),
        )?;
        if root.agent_id != key || root.player_id.is_empty() {
            return Ok(None);
        }
        return Ok(Some(ResolvedAgentOwnerView {
            primary_agent_id: key,
            player_id: &root.player_id,
            public_key: root.public_key.as_deref(),
            source_id: ResolvedAgentOwnerSourceId::Starter {
                agent_id: key,
                claimed_at: root.claimed_at,
            },
            generation: 1,
        }));
    }
    if !read.manufactured(agent, true)? {
        return Ok(None);
    }
    let Some(claim) = read.claim(agent)? else {
        return Ok(None);
    };
    let Some(source) = claim.control_source.as_ref() else {
        return Ok(None);
    };
    read.charge(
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
    read.charge(1, work_bytes(&[source.acquired_event_digest.len()]))?;
    if source.acquired_event_digest.len() != 64 || source.acquisition_sequence == 0 {
        return Ok(None);
    }
    if read.acquisition_sequence(agent)? != Some(source.acquisition_sequence) {
        return Ok(None);
    }
    let Some((_, root)) = read.starter(&source.root_agent_id)? else {
        return Ok(None);
    };
    read.charge(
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
    if !read.actor_present(&source.root_agent_id)? {
        return Ok(None);
    }
    read.charge(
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

#[cfg(test)]
#[path = "industrial_control_tests.rs"]
mod tests;
