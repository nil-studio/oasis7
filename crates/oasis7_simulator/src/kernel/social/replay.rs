use crate::social::{
    SocialAdjudicationDecision, SocialChallengeState, SocialEdgeLifecycleState, SocialEdgeState,
    SocialFactLifecycleState, SocialFactState, SocialStake,
};

use super::super::super::types::{ResourceOwner, WorldEventId, WorldTime};
use super::super::WorldKernel;
use super::super::types::RejectReason;
use super::social_adjudicator_is_authorized;

impl WorldKernel {
    pub(in crate::kernel) fn replay_social_fact_published(
        &mut self,
        fact: &SocialFactState,
    ) -> Result<(), String> {
        if self.model.social_facts.contains_key(&fact.fact_id) {
            return Err(format!("social fact already exists: {}", fact.fact_id));
        }
        self.ensure_owner_exists(&fact.actor)
            .map_err(|reason| format!("social fact actor invalid: {reason:?}"))?;
        self.ensure_owner_exists(&fact.subject)
            .map_err(|reason| format!("social fact subject invalid: {reason:?}"))?;
        if let Some(owner) = &fact.object {
            self.ensure_owner_exists(owner)
                .map_err(|reason| format!("social fact object invalid: {reason:?}"))?;
        }
        if let Some(stake) = fact.stake.as_ref() {
            self.lock_social_stake(&fact.actor, stake)
                .map_err(|reason| format!("social fact stake lock failed: {reason:?}"))?;
        }

        self.model.social_facts.insert(fact.fact_id, fact.clone());
        self.model.next_social_fact_id = self
            .model
            .next_social_fact_id
            .max(fact.fact_id.saturating_add(1));
        Ok(())
    }

    pub(in crate::kernel) fn replay_social_fact_challenged(
        &mut self,
        fact_id: u64,
        challenger: &ResourceOwner,
        reason: &str,
        challenged_at_tick: WorldTime,
        stake: Option<SocialStake>,
    ) -> Result<(), String> {
        self.ensure_owner_exists(challenger)
            .map_err(|reason| format!("social challenger invalid: {reason:?}"))?;
        if let Some(stake_value) = stake.as_ref() {
            self.lock_social_stake(challenger, stake_value)
                .map_err(|reason| format!("social challenge stake lock failed: {reason:?}"))?;
        }

        let Some(fact) = self.model.social_facts.get_mut(&fact_id) else {
            return Err(format!("social fact not found: {fact_id}"));
        };
        if fact.challenge.is_some() {
            return Err(format!("social fact already challenged: {fact_id}"));
        }
        fact.lifecycle = SocialFactLifecycleState::Challenged;
        fact.challenge = Some(SocialChallengeState {
            challenger: challenger.clone(),
            reason: reason.to_string(),
            stake,
            challenged_at_tick,
        });
        fact.updated_at_tick = challenged_at_tick;
        Ok(())
    }

    pub(in crate::kernel) fn replay_social_fact_adjudicated(
        &mut self,
        fact_id: u64,
        adjudicator: &ResourceOwner,
        decision: SocialAdjudicationDecision,
        adjudicated_at_tick: WorldTime,
    ) -> Result<(), String> {
        let Some(mut fact) = self.model.social_facts.remove(&fact_id) else {
            return Err(format!("social fact not found: {fact_id}"));
        };
        if fact.challenge.is_none() {
            self.model.social_facts.insert(fact_id, fact);
            return Err(format!(
                "social fact {fact_id} cannot be adjudicated without challenge"
            ));
        }
        if !social_adjudicator_is_authorized(&fact, adjudicator) {
            self.model.social_facts.insert(fact_id, fact);
            return Err(format!(
                "social adjudicator is not the fact publisher: {fact_id}"
            ));
        }
        self.apply_social_fact_adjudication_settlement(&mut fact, decision)
            .map_err(|reason| format!("social adjudication settlement failed: {reason:?}"))?;
        fact.updated_at_tick = adjudicated_at_tick;
        self.model.social_facts.insert(fact_id, fact);
        Ok(())
    }

    pub(in crate::kernel) fn replay_social_fact_revoked(
        &mut self,
        fact_id: u64,
        actor: &ResourceOwner,
        revoked_at_tick: WorldTime,
    ) -> Result<(), String> {
        let Some(mut fact) = self.model.social_facts.remove(&fact_id) else {
            return Err(format!("social fact not found: {fact_id}"));
        };
        if &fact.actor != actor {
            self.model.social_facts.insert(fact_id, fact);
            return Err(format!("social fact revoke actor mismatch: {fact_id}"));
        }
        self.release_social_fact_stakes(&mut fact)
            .map_err(|reason| format!("social revoke release stake failed: {reason:?}"))?;
        fact.lifecycle = SocialFactLifecycleState::Revoked;
        fact.updated_at_tick = revoked_at_tick;
        self.model.social_facts.insert(fact_id, fact);
        Ok(())
    }

    pub(in crate::kernel) fn replay_social_fact_expired(
        &mut self,
        fact_id: u64,
        expired_at_tick: WorldTime,
    ) -> Result<(), String> {
        self.expire_social_fact_by_id(fact_id, expired_at_tick)
    }

    pub(in crate::kernel) fn replay_social_edge_declared(
        &mut self,
        edge: &SocialEdgeState,
    ) -> Result<(), String> {
        if self.model.social_edges.contains_key(&edge.edge_id) {
            return Err(format!("social edge already exists: {}", edge.edge_id));
        }
        self.ensure_owner_exists(&edge.declarer)
            .map_err(|reason| format!("social edge declarer invalid: {reason:?}"))?;
        self.ensure_owner_exists(&edge.from)
            .map_err(|reason| format!("social edge from invalid: {reason:?}"))?;
        self.ensure_owner_exists(&edge.to)
            .map_err(|reason| format!("social edge to invalid: {reason:?}"))?;
        for fact_id in &edge.backing_fact_ids {
            if !self.model.social_facts.contains_key(fact_id) {
                return Err(format!("social edge backing fact missing: {fact_id}"));
            }
        }

        self.model.social_edges.insert(edge.edge_id, edge.clone());
        self.model.next_social_edge_id = self
            .model
            .next_social_edge_id
            .max(edge.edge_id.saturating_add(1));
        Ok(())
    }

    pub(in crate::kernel) fn replay_social_edge_expired(
        &mut self,
        edge_id: u64,
        expired_at_tick: WorldTime,
    ) -> Result<(), String> {
        self.expire_social_edge_by_id(edge_id, expired_at_tick)
    }

    pub(super) fn social_fact_supports_backing(&self, fact_id: u64) -> bool {
        self.model
            .social_facts
            .get(&fact_id)
            .is_some_and(SocialFactState::supports_backing)
    }

    pub(super) fn has_journal_event(&self, event_id: WorldEventId) -> bool {
        // Event ids are assigned from next_event_id and replay enforces a gapless sequence.
        event_id < self.next_event_id
    }

    pub(super) fn lock_social_stake(
        &mut self,
        owner: &ResourceOwner,
        stake: &SocialStake,
    ) -> Result<(), RejectReason> {
        self.remove_from_owner(owner, stake.kind, stake.amount)
    }

    fn release_social_stake(
        &mut self,
        owner: &ResourceOwner,
        stake: SocialStake,
    ) -> Result<(), RejectReason> {
        self.add_to_owner(owner, stake.kind, stake.amount)
    }

    fn slash_social_stake_to_pool(&mut self, stake: SocialStake) -> Result<(), RejectReason> {
        self.model
            .social_stake_pool
            .add(stake.kind, stake.amount)
            .map_err(|err| match err {
                crate::types::StockError::NegativeAmount { amount } => {
                    RejectReason::InvalidAmount { amount }
                }
                crate::types::StockError::Insufficient { requested, .. } => {
                    RejectReason::InvalidAmount { amount: requested }
                }
                crate::types::StockError::Overflow { delta, .. } => {
                    RejectReason::InvalidAmount { amount: delta }
                }
            })
    }

    pub(super) fn release_social_fact_stakes(
        &mut self,
        fact: &mut SocialFactState,
    ) -> Result<(), RejectReason> {
        if let Some(stake) = fact.stake.take() {
            self.release_social_stake(&fact.actor, stake)?;
        }
        if let Some(challenge) = fact.challenge.as_mut()
            && let Some(stake) = challenge.stake.take()
        {
            self.release_social_stake(&challenge.challenger, stake)?;
        }
        Ok(())
    }

    pub(super) fn apply_social_fact_adjudication_settlement(
        &mut self,
        fact: &mut SocialFactState,
        decision: SocialAdjudicationDecision,
    ) -> Result<(), RejectReason> {
        let actor_stake = fact.stake.take();
        let challenger_stake = fact
            .challenge
            .as_mut()
            .and_then(|challenge| challenge.stake.take());

        match decision {
            SocialAdjudicationDecision::Confirm => {
                if let Some(stake) = challenger_stake {
                    self.slash_social_stake_to_pool(stake)?;
                }
                if let Some(stake) = actor_stake {
                    self.release_social_stake(&fact.actor, stake)?;
                }
                fact.lifecycle = SocialFactLifecycleState::Confirmed;
            }
            SocialAdjudicationDecision::Retract => {
                if let Some(stake) = actor_stake {
                    self.slash_social_stake_to_pool(stake)?;
                }
                if let Some(challenge) = fact.challenge.as_ref()
                    && let Some(stake) = challenger_stake
                {
                    self.release_social_stake(&challenge.challenger, stake)?;
                }
                fact.lifecycle = SocialFactLifecycleState::Retracted;
            }
        }
        Ok(())
    }

    pub(super) fn expire_social_fact_by_id(
        &mut self,
        fact_id: u64,
        at_tick: WorldTime,
    ) -> Result<(), String> {
        let Some(mut fact) = self.model.social_facts.remove(&fact_id) else {
            return Err(format!("social fact not found: {fact_id}"));
        };
        if matches!(
            fact.lifecycle,
            SocialFactLifecycleState::Retracted
                | SocialFactLifecycleState::Revoked
                | SocialFactLifecycleState::Expired
        ) {
            self.model.social_facts.insert(fact_id, fact);
            return Err(format!("social fact {fact_id} already terminal"));
        }

        self.release_social_fact_stakes(&mut fact)
            .map_err(|reason| format!("social fact expire release stake failed: {reason:?}"))?;
        fact.lifecycle = SocialFactLifecycleState::Expired;
        fact.updated_at_tick = at_tick;
        self.model.social_facts.insert(fact_id, fact);
        Ok(())
    }

    pub(super) fn expire_social_edge_by_id(
        &mut self,
        edge_id: u64,
        at_tick: WorldTime,
    ) -> Result<(), String> {
        let Some(edge) = self.model.social_edges.get_mut(&edge_id) else {
            return Err(format!("social edge not found: {edge_id}"));
        };
        if !edge.is_active() {
            return Err(format!("social edge already terminal: {edge_id}"));
        }
        edge.lifecycle = SocialEdgeLifecycleState::Expired;
        edge.updated_at_tick = at_tick;
        Ok(())
    }
}
