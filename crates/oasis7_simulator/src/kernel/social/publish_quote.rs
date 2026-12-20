use super::{
    PPM_BASE, RejectReason, ResourceOwner, ResourceStock, SocialFactImpactQuote, SocialStake,
    WorldEventId, ensure_social_stake_available, social_affected_relationships,
    social_affected_surfaces, social_owner_quote_id, social_rule_denied, summarize_social_text,
};

impl SocialFactImpactQuote {
    /// Read-only publish preflight. The caller supplies stock and evidence
    /// visibility from one world view. A quote grants no execution authority.
    #[expect(clippy::too_many_arguments, reason = "stable social seam")]
    pub fn publish<'a>(
        actor: &ResourceOwner,
        schema_id: &str,
        subject: &ResourceOwner,
        object: Option<&ResourceOwner>,
        claim: &str,
        confidence_ppm: i64,
        evidence_event_ids: &[WorldEventId],
        ttl_ticks: Option<u64>,
        stake: Option<&SocialStake>,
        owner_stock: impl Fn(&ResourceOwner) -> Option<&'a ResourceStock>,
        has_event: impl Fn(WorldEventId) -> bool,
    ) -> Result<SocialFactImpactQuote, RejectReason> {
        let require_owner = |owner: &ResourceOwner| {
            owner_stock(owner).ok_or_else(|| match owner {
                ResourceOwner::Agent { agent_id } => RejectReason::AgentNotFound {
                    agent_id: agent_id.clone(),
                },
                ResourceOwner::Location { location_id } => RejectReason::LocationNotFound {
                    location_id: location_id.clone(),
                },
            })
        };
        let stock = require_owner(actor)?;
        require_owner(subject)?;
        if let Some(owner) = object {
            require_owner(owner)?;
        }

        let schema_id = schema_id.trim();
        if schema_id.is_empty() {
            return social_rule_denied("social schema_id cannot be empty");
        }
        let claim = claim.trim();
        if claim.is_empty() {
            return social_rule_denied("social claim cannot be empty");
        }
        if !(1..=PPM_BASE).contains(&confidence_ppm) {
            return Err(RejectReason::InvalidAmount {
                amount: confidence_ppm,
            });
        }
        if evidence_event_ids.is_empty() {
            return social_rule_denied("social evidence_event_ids cannot be empty");
        }
        for event_id in evidence_event_ids {
            if !has_event(*event_id) {
                return social_rule_denied(format!("social evidence event missing: {event_id}"));
            }
        }
        if ttl_ticks.is_some_and(|ticks| ticks == 0) {
            return Err(RejectReason::InvalidAmount { amount: 0 });
        }
        ensure_social_stake_available(actor, stake, Some(stock))?;

        Ok(SocialFactImpactQuote {
            actor_id: social_owner_quote_id(actor),
            action_kind: "publish_social_fact".to_string(),
            schema_id: schema_id.to_string(),
            subject_id: Some(social_owner_quote_id(subject)),
            object_id: object.map(social_owner_quote_id),
            claim_summary: summarize_social_text(claim),
            confidence_ppm: Some(confidence_ppm),
            stake_at_risk: stake.map(|stake| stake.amount).unwrap_or(0),
            ttl_ticks,
            affected_relationships: social_affected_relationships(schema_id, subject, object),
            affected_social_surfaces: social_affected_surfaces(schema_id),
            cooperation_opportunity_delta: "positive".to_string(),
            blacklist_or_dispute_risk: if stake.is_some() {
                "stake_at_risk"
            } else {
                "challengeable_claim"
            }
            .to_string(),
            governance_or_claim_relevance: "evidence_backed_claim".to_string(),
            recommended_social_action: "publish_fact".to_string(),
            why_this_action_matters: format!(
                "Publishing this claim makes {} visible for cooperation, dispute, and governance decisions.",
                social_owner_quote_id(subject)
            ),
        })
    }
}
