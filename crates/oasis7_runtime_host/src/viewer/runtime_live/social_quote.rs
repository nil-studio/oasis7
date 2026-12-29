use super::control_plane::{
    ensure_agent_player_access_runtime, map_auth_verify_error_code, normalize_optional_public_key,
};
use super::session_policy::map_session_policy_error_code;
use super::support::send_response;
use super::*;
use crate::viewer::auth::{
    verify_adjudicate_social_fact_quote_auth_proof, verify_declare_social_edge_quote_auth_proof,
    verify_publish_social_fact_quote_auth_proof, verify_revoke_social_fact_quote_auth_proof,
    verify_social_contact_quote_auth_proof,
};
use crate::viewer::protocol::{
    AdjudicateSocialFactQuotePreflight, AdjudicateSocialFactQuoteRequest,
    DeclareSocialEdgeQuotePreflight, DeclareSocialEdgeQuoteRequest, FirstContactClass,
    GameplayActionError, PublishSocialFactQuotePreflight, PublishSocialFactQuoteRequest,
    RevokeSocialFactQuotePreflight, RevokeSocialFactQuoteRequest, SocialAdjudicationDecision,
    SocialContactQuotePreflight, SocialContactQuoteRequest,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_simulator::{
    ResourceOwner, ResourceStock, SocialFactImpactQuote, SocialQuoteView, SocialStake,
};
use std::borrow::Cow;
use std::collections::HashMap;

// Runtime IDs may be sparse or reused. Only the latest occurrence in the
// current journal can satisfy a reference. Never cache visibility across views.
fn publish_evidence_lookup(
    requested: &[u64],
    events: &[crate::runtime::WorldEvent],
) -> impl Fn(u64) -> bool {
    let mut visible: HashMap<_, _> = requested.iter().map(|&id| (id, None)).collect();
    let mut remaining = visible.len();
    for event in events.iter().rev() {
        if remaining == 0 {
            break;
        }
        if let Some(slot @ None) = visible.get_mut(&event.id) {
            *slot = Some(super::mapping::can_publish_runtime_event_payload(event));
            remaining -= 1;
        }
    }
    move |id| visible.get(&id) == Some(&Some(true))
}

const PUBLISH_ACTION_ID: &str = "quote_publish_social_fact";

fn runtime_publish_quote(
    state: &crate::runtime::WorldState,
    events: &[crate::runtime::WorldEvent],
    publisher_agent_id: &str,
    request: PublishSocialFactQuoteRequest,
) -> Result<SocialFactImpactQuote, GameplayActionError> {
    let reject = |reason: String| GameplayActionError {
        code: "publish_social_fact_quote_rejected".to_string(),
        message: format!("{PUBLISH_ACTION_ID} rejected: {reason}"),
        action_id: Some(PUBLISH_ACTION_ID.to_string()),
        target_agent_id: Some(publisher_agent_id.to_string()),
    };
    let stake = request
        .stake
        .map(|stake| {
            let kind = match stake.kind.trim().to_ascii_lowercase().as_str() {
                "electricity" => ResourceKind::Electricity,
                "data" => ResourceKind::Data,
                _ => return Err(reject("invalid stake kind".to_string())),
            };
            Ok(SocialStake {
                kind,
                amount: stake.amount,
            })
        })
        .transpose()?;
    let object = request
        .object_agent_id
        .map(|agent_id| ResourceOwner::Agent { agent_id });
    let has_event = publish_evidence_lookup(&request.evidence_event_ids, events);
    // Runtime rejects the first missing reference before simulator rules.
    // Use the same error for hidden evidence to avoid disclosing its presence.
    for &id in &request.evidence_event_ids {
        if !has_event(id) {
            return Err(reject(format!("social evidence event missing: {id}")));
        }
    }
    // This request names only Agents. The viewer projection rebuilds its
    // entire agent map from these cells and copies their stocks verbatim.
    SocialFactImpactQuote::publish(
        &ResourceOwner::Agent {
            agent_id: publisher_agent_id.to_string(),
        },
        request.schema_id.as_str(),
        &ResourceOwner::Agent {
            agent_id: request.subject_agent_id,
        },
        object.as_ref(),
        request.claim.as_str(),
        request.confidence_ppm,
        &request.evidence_event_ids,
        request.ttl_ticks,
        stake.as_ref(),
        |owner| match owner {
            ResourceOwner::Agent { agent_id } => {
                state.agents.get(agent_id).map(|cell| &cell.state.resources)
            }
            ResourceOwner::Location { .. } => None,
        },
        has_event,
    )
    .map_err(|reason| reject(format!("{reason:?}")))
}

fn runtime_social_quotes<'a>(
    state: &'a crate::runtime::WorldState,
    sidecar: &'a RuntimeLlmSidecar,
    seed: Option<&'a WorldModel>,
) -> SocialQuoteView<'a, impl Fn(&ResourceOwner) -> Option<Cow<'a, ResourceStock>>> {
    SocialQuoteView::new(seed, move |owner| match owner {
        ResourceOwner::Agent { agent_id } => state
            .agents
            .get(agent_id)
            .map(|cell| Cow::Borrowed(&cell.state.resources)),
        ResourceOwner::Location { location_id } => {
            super::mapping::runtime_location_stock(state, sidecar, seed, location_id)
        }
    })
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "social_view_tests.rs"]
mod view_tests;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "social_publish_tests.rs"]
mod publish_tests;

impl ViewerRuntimeLiveServer {
    pub(in crate::viewer::runtime_live) fn handle_social_quote_request(
        &mut self,
        request: ViewerRequest,
        writer: &mut dyn Write,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        match request {
            ViewerRequest::QuoteDeclareSocialEdge { request } => {
                self.quote_declare_social_edge(request, writer)
            }
            ViewerRequest::QuotePublishSocialFact { request } => {
                self.quote_publish_social_fact(request, writer)
            }
            ViewerRequest::QuoteAdjudicateSocialFact { request } => {
                self.quote_adjudicate_social_fact(request, writer)
            }
            ViewerRequest::QuoteRevokeSocialFact { request } => {
                self.quote_revoke_social_fact(request, writer)
            }
            ViewerRequest::QuoteSocialContact { request } => {
                self.quote_social_contact(request, writer)
            }
            ViewerRequest::QuoteGovernanceVote { request } => {
                self.quote_governance_vote(request, writer)
            }
            ViewerRequest::QuoteDeclareWar { request } => self.quote_declare_war(request, writer),
            _ => unreachable!("non-social quote routed to social quote helper"),
        }
    }

    /// Computes an authenticated, non-mutating social-fact settlement preflight from runtime state.
    pub(in crate::viewer::runtime_live) fn handle_adjudicate_social_fact_quote(
        &mut self,
        request: AdjudicateSocialFactQuoteRequest,
    ) -> Result<AdjudicateSocialFactQuotePreflight, GameplayActionError> {
        const ACTION_ID: &str = "quote_adjudicate_social_fact";
        let auth = request.auth.as_ref().ok_or_else(|| GameplayActionError {
            code: "auth_proof_required".to_string(),
            message: format!("{ACTION_ID} requires auth proof"),
            action_id: Some(ACTION_ID.to_string()),
            target_agent_id: None,
        })?;
        let verified =
            verify_adjudicate_social_fact_quote_auth_proof(&request, auth).map_err(|message| {
                GameplayActionError {
                    code: map_auth_verify_error_code(message.as_str()).to_string(),
                    message,
                    action_id: Some(ACTION_ID.to_string()),
                    target_agent_id: None,
                }
            })?;
        self.session_policy
            .validate_known_session_key(verified.player_id.as_str(), verified.public_key.as_str())
            .map_err(|message| GameplayActionError {
                code: map_session_policy_error_code(message.as_str()).to_string(),
                message,
                action_id: Some(ACTION_ID.to_string()),
                target_agent_id: None,
            })?;
        let adjudicator_agent_id = self
            .llm_sidecar
            .bound_agent_for_player(verified.player_id.as_str())
            .ok_or_else(|| GameplayActionError {
                code: "player_agent_binding_required".to_string(),
                message: format!("{ACTION_ID} requires a bound player Agent session"),
                action_id: Some(ACTION_ID.to_string()),
                target_agent_id: None,
            })?;
        let public_key = normalize_optional_public_key(request.public_key.as_deref());
        ensure_agent_player_access_runtime(
            self.world.read_world(),
            &self.llm_sidecar,
            adjudicator_agent_id,
            verified.player_id.as_str(),
            public_key.as_deref(),
        )
        .map_err(|err| GameplayActionError {
            code: err.code,
            message: err.message,
            action_id: Some(ACTION_ID.to_string()),
            target_agent_id: err.agent_id,
        })?;

        let decision = match request.decision {
            SocialAdjudicationDecision::Confirm => {
                oasis7_simulator::SocialAdjudicationDecision::Confirm
            }
            SocialAdjudicationDecision::Retract => {
                oasis7_simulator::SocialAdjudicationDecision::Retract
            }
        };
        let social = runtime_social_quotes(
            self.world.state(),
            &self.llm_sidecar,
            self.seed_model.as_deref(),
        );
        let quote = social
            .quote_adjudicate_social_fact(
                &ResourceOwner::Agent {
                    agent_id: adjudicator_agent_id.to_string(),
                },
                request.fact_id,
                decision,
                request.notes.as_str(),
            )
            .map_err(|reason| GameplayActionError {
                code: "adjudicate_social_fact_quote_rejected".to_string(),
                message: format!("{ACTION_ID} rejected: {reason:?}"),
                action_id: Some(ACTION_ID.to_string()),
                target_agent_id: Some(adjudicator_agent_id.to_string()),
            })?;
        Ok(AdjudicateSocialFactQuotePreflight {
            actor_id: quote.actor_id,
            action_kind: quote.action_kind,
            schema_id: quote.schema_id,
            subject_id: quote.subject_id,
            object_id: quote.object_id,
            claim_summary: quote.claim_summary,
            confidence_ppm: quote.confidence_ppm,
            stake_at_risk: quote.stake_at_risk,
            ttl_ticks: quote.ttl_ticks,
            affected_relationships: quote.affected_relationships,
            affected_social_surfaces: quote.affected_social_surfaces,
            cooperation_opportunity_delta: quote.cooperation_opportunity_delta,
            blacklist_or_dispute_risk: quote.blacklist_or_dispute_risk,
            governance_or_claim_relevance: quote.governance_or_claim_relevance,
            recommended_social_action: quote.recommended_social_action,
            why_this_action_matters: quote.why_this_action_matters,
        })
    }

    /// Computes an authenticated, non-mutating first-contact preview from runtime session state.
    pub(in crate::viewer::runtime_live) fn handle_social_contact_quote(
        &mut self,
        request: SocialContactQuoteRequest,
    ) -> Result<SocialContactQuotePreflight, GameplayActionError> {
        const ACTION_ID: &str = "quote_social_contact";
        let auth = request.auth.as_ref().ok_or_else(|| GameplayActionError {
            code: "auth_proof_required".to_string(),
            message: format!("{ACTION_ID} requires auth proof"),
            action_id: Some(ACTION_ID.to_string()),
            target_agent_id: None,
        })?;
        let verified =
            verify_social_contact_quote_auth_proof(&request, auth).map_err(|message| {
                GameplayActionError {
                    code: map_auth_verify_error_code(message.as_str()).to_string(),
                    message,
                    action_id: Some(ACTION_ID.to_string()),
                    target_agent_id: None,
                }
            })?;
        self.session_policy
            .validate_known_session_key(verified.player_id.as_str(), verified.public_key.as_str())
            .map_err(|message| GameplayActionError {
                code: map_session_policy_error_code(message.as_str()).to_string(),
                message,
                action_id: Some(ACTION_ID.to_string()),
                target_agent_id: None,
            })?;
        let agent_id = self
            .llm_sidecar
            .bound_agent_for_player(verified.player_id.as_str())
            .ok_or_else(|| GameplayActionError {
                code: "player_agent_binding_required".to_string(),
                message: format!("{ACTION_ID} requires a bound player Agent session"),
                action_id: Some(ACTION_ID.to_string()),
                target_agent_id: None,
            })?;
        let public_key = normalize_optional_public_key(request.public_key.as_deref());
        ensure_agent_player_access_runtime(
            self.world.read_world(),
            &self.llm_sidecar,
            agent_id,
            verified.player_id.as_str(),
            public_key.as_deref(),
        )
        .map_err(|err| GameplayActionError {
            code: err.code,
            message: err.message,
            action_id: Some(ACTION_ID.to_string()),
            target_agent_id: err.agent_id,
        })?;

        let candidate_agent_id = request.candidate_agent_id.trim();
        let candidate_is_known = self.world.state().agents.contains_key(candidate_agent_id);
        let defer_reason = if candidate_agent_id.is_empty() {
            "A candidate Agent is required before contact can be evaluated.".to_string()
        } else if candidate_agent_id == agent_id {
            "Self-contact does not establish a reciprocal opportunity; continue independent local work."
                .to_string()
        } else if !candidate_is_known {
            "The requested candidate Agent is not present in the current runtime state.".to_string()
        } else {
            "The candidate is known, but the runtime has no authoritative reciprocal offer, capacity, or consent evidence."
                .to_string()
        };
        Ok(SocialContactQuotePreflight {
            first_contact_class: FirstContactClass::DeferContact,
            contact_purpose: request.contact_purpose.trim().to_string(),
            expected_mutual_value:
                "No reciprocal value is asserted without authoritative runtime evidence."
                    .to_string(),
            risk_or_commitment: "No resources, time, reputation, or membership are exposed."
                .to_string(),
            solo_lane_preserved: true,
            recommended_contact_action: "Continue independent local work".to_string(),
            defer_reason,
        })
    }

    /// Computes an authenticated, non-mutating social-edge impact preflight from runtime state.
    pub(in crate::viewer::runtime_live) fn handle_declare_social_edge_quote(
        &mut self,
        request: DeclareSocialEdgeQuoteRequest,
    ) -> Result<DeclareSocialEdgeQuotePreflight, GameplayActionError> {
        let auth = request.auth.as_ref().ok_or_else(|| GameplayActionError {
            code: "auth_proof_required".to_string(),
            message: "quote_declare_social_edge requires auth proof".to_string(),
            action_id: Some("quote_declare_social_edge".to_string()),
            target_agent_id: None,
        })?;
        let verified =
            verify_declare_social_edge_quote_auth_proof(&request, auth).map_err(|message| {
                GameplayActionError {
                    code: map_auth_verify_error_code(message.as_str()).to_string(),
                    message,
                    action_id: Some("quote_declare_social_edge".to_string()),
                    target_agent_id: None,
                }
            })?;
        self.session_policy
            .validate_known_session_key(verified.player_id.as_str(), verified.public_key.as_str())
            .map_err(|message| GameplayActionError {
                code: map_session_policy_error_code(message.as_str()).to_string(),
                message,
                action_id: Some("quote_declare_social_edge".to_string()),
                target_agent_id: None,
            })?;
        let declarer_agent_id = self
            .llm_sidecar
            .bound_agent_for_player(verified.player_id.as_str())
            .ok_or_else(|| GameplayActionError {
                code: "player_agent_binding_required".to_string(),
                message: "quote_declare_social_edge requires a bound player Agent session"
                    .to_string(),
                action_id: Some("quote_declare_social_edge".to_string()),
                target_agent_id: None,
            })?;
        let public_key = normalize_optional_public_key(request.public_key.as_deref());
        ensure_agent_player_access_runtime(
            self.world.read_world(),
            &self.llm_sidecar,
            declarer_agent_id,
            verified.player_id.as_str(),
            public_key.as_deref(),
        )
        .map_err(|err| GameplayActionError {
            code: err.code,
            message: err.message,
            action_id: Some("quote_declare_social_edge".to_string()),
            target_agent_id: err.agent_id,
        })?;
        let social = runtime_social_quotes(
            self.world.state(),
            &self.llm_sidecar,
            self.seed_model.as_deref(),
        );
        let quote = social
            .quote_declare_social_edge(
                &ResourceOwner::Agent {
                    agent_id: declarer_agent_id.to_string(),
                },
                request.schema_id.as_str(),
                request.relation_kind.as_str(),
                &ResourceOwner::Agent {
                    agent_id: request.from_agent_id,
                },
                &ResourceOwner::Agent {
                    agent_id: request.to_agent_id,
                },
                request.weight_bps,
                request.backing_fact_ids.as_slice(),
                request.ttl_ticks,
            )
            .map_err(|reason| GameplayActionError {
                code: "declare_social_edge_quote_rejected".to_string(),
                message: format!("quote_declare_social_edge rejected: {reason:?}"),
                action_id: Some("quote_declare_social_edge".to_string()),
                target_agent_id: Some(declarer_agent_id.to_string()),
            })?;
        Ok(DeclareSocialEdgeQuotePreflight {
            actor_id: quote.actor_id,
            action_kind: quote.action_kind,
            schema_id: quote.schema_id,
            subject_id: quote.subject_id,
            object_id: quote.object_id,
            claim_summary: quote.claim_summary,
            confidence_ppm: quote.confidence_ppm,
            stake_at_risk: quote.stake_at_risk,
            ttl_ticks: quote.ttl_ticks,
            affected_relationships: quote.affected_relationships,
            affected_social_surfaces: quote.affected_social_surfaces,
            cooperation_opportunity_delta: quote.cooperation_opportunity_delta,
            blacklist_or_dispute_risk: quote.blacklist_or_dispute_risk,
            governance_or_claim_relevance: quote.governance_or_claim_relevance,
            recommended_social_action: quote.recommended_social_action,
            why_this_action_matters: quote.why_this_action_matters,
        })
    }

    /// Computes an authenticated, non-mutating social-fact impact preflight from runtime state.
    pub(in crate::viewer::runtime_live) fn handle_publish_social_fact_quote(
        &mut self,
        request: PublishSocialFactQuoteRequest,
    ) -> Result<PublishSocialFactQuotePreflight, GameplayActionError> {
        const ACTION_ID: &str = PUBLISH_ACTION_ID;
        let auth = request.auth.as_ref().ok_or_else(|| GameplayActionError {
            code: "auth_proof_required".to_string(),
            message: format!("{ACTION_ID} requires auth proof"),
            action_id: Some(ACTION_ID.to_string()),
            target_agent_id: None,
        })?;
        let verified =
            verify_publish_social_fact_quote_auth_proof(&request, auth).map_err(|message| {
                GameplayActionError {
                    code: map_auth_verify_error_code(message.as_str()).to_string(),
                    message,
                    action_id: Some(ACTION_ID.to_string()),
                    target_agent_id: None,
                }
            })?;
        self.session_policy
            .validate_known_session_key(verified.player_id.as_str(), verified.public_key.as_str())
            .map_err(|message| GameplayActionError {
                code: map_session_policy_error_code(message.as_str()).to_string(),
                message,
                action_id: Some(ACTION_ID.to_string()),
                target_agent_id: None,
            })?;
        let quote = self.quote_for_authenticated_publisher(
            &verified.player_id,
            &verified.public_key,
            request,
        )?;
        Ok(PublishSocialFactQuotePreflight {
            actor_id: quote.actor_id,
            action_kind: "publish_fact".to_string(),
            schema_id: quote.schema_id,
            subject_id: quote.subject_id,
            object_id: quote.object_id,
            claim_summary: quote.claim_summary,
            confidence_ppm: quote.confidence_ppm,
            stake_at_risk: quote.stake_at_risk,
            ttl_ticks: quote.ttl_ticks,
            affected_relationships: quote.affected_relationships,
            affected_social_surfaces: quote.affected_social_surfaces,
            cooperation_opportunity_delta: quote.cooperation_opportunity_delta,
            blacklist_or_dispute_risk: quote.blacklist_or_dispute_risk,
            governance_or_claim_relevance: quote.governance_or_claim_relevance,
            recommended_social_action: quote.recommended_social_action,
            why_this_action_matters: quote.why_this_action_matters,
        })
    }

    fn quote_for_authenticated_publisher(
        &self,
        player: &str,
        key: &str,
        request: PublishSocialFactQuoteRequest,
    ) -> Result<SocialFactImpactQuote, GameplayActionError> {
        const ACTION_ID: &str = PUBLISH_ACTION_ID;
        if self.config.uses_world_service() {
            // Service sessions bind to the published owner, not the offline sidecar.
            // Evidence and stocks must come from that same authorized publication.
            let unavailable = || GameplayActionError {
                code: "player_agent_binding_required".into(),
                message: format!("{ACTION_ID} requires a current authorized Agent view"),
                action_id: Some(ACTION_ID.into()),
                target_agent_id: None,
            };
            let view = self
                .published_verified_service_view()
                .ok_or_else(unavailable)?;
            let publisher = self
                .published_canonical_session_agent(player, key)
                .ok_or_else(unavailable)?;
            let scope = view.version().visibility_scope.as_str();
            let projection = view.projection();
            if (scope != "public" && scope.strip_prefix("agent:") != Some(publisher.as_str()))
                || projection.state.time != view.logical_tick()
                || self.world.state().time != view.logical_tick()
            {
                return Err(unavailable());
            }
            return runtime_publish_quote(
                &projection.state,
                &projection.events,
                &publisher,
                request,
            );
        }

        let publisher_agent_id =
            self.llm_sidecar
                .bound_agent_for_player(player)
                .ok_or_else(|| GameplayActionError {
                    code: "player_agent_binding_required".to_string(),
                    message: format!("{ACTION_ID} requires a bound player Agent session"),
                    action_id: Some(ACTION_ID.to_string()),
                    target_agent_id: None,
                })?;
        let public_key = normalize_optional_public_key(request.public_key.as_deref());
        ensure_agent_player_access_runtime(
            self.world.read_world(),
            &self.llm_sidecar,
            publisher_agent_id,
            player,
            public_key.as_deref(),
        )
        .map_err(|err| GameplayActionError {
            code: err.code,
            message: err.message,
            action_id: Some(ACTION_ID.to_string()),
            target_agent_id: err.agent_id,
        })?;
        runtime_publish_quote(
            self.world.state(),
            self.world
                .local_world()
                .map(|w| w.journal().events.as_slice())
                .unwrap_or(&[]),
            publisher_agent_id,
            request,
        )
    }

    /// Computes an authenticated, non-mutating social-fact revocation preflight from runtime state.
    pub(in crate::viewer::runtime_live) fn handle_revoke_social_fact_quote(
        &mut self,
        request: RevokeSocialFactQuoteRequest,
    ) -> Result<RevokeSocialFactQuotePreflight, GameplayActionError> {
        const ACTION_ID: &str = "quote_revoke_social_fact";
        let auth = request.auth.as_ref().ok_or_else(|| GameplayActionError {
            code: "auth_proof_required".to_string(),
            message: format!("{ACTION_ID} requires auth proof"),
            action_id: Some(ACTION_ID.to_string()),
            target_agent_id: None,
        })?;
        let verified =
            verify_revoke_social_fact_quote_auth_proof(&request, auth).map_err(|message| {
                GameplayActionError {
                    code: map_auth_verify_error_code(message.as_str()).to_string(),
                    message,
                    action_id: Some(ACTION_ID.to_string()),
                    target_agent_id: None,
                }
            })?;
        self.session_policy
            .validate_known_session_key(verified.player_id.as_str(), verified.public_key.as_str())
            .map_err(|message| GameplayActionError {
                code: map_session_policy_error_code(message.as_str()).to_string(),
                message,
                action_id: Some(ACTION_ID.to_string()),
                target_agent_id: None,
            })?;
        let publisher_agent_id = self
            .llm_sidecar
            .bound_agent_for_player(verified.player_id.as_str())
            .ok_or_else(|| GameplayActionError {
                code: "player_agent_binding_required".to_string(),
                message: format!("{ACTION_ID} requires a bound player Agent session"),
                action_id: Some(ACTION_ID.to_string()),
                target_agent_id: None,
            })?;
        let public_key = normalize_optional_public_key(request.public_key.as_deref());
        ensure_agent_player_access_runtime(
            self.world.read_world(),
            &self.llm_sidecar,
            publisher_agent_id,
            verified.player_id.as_str(),
            public_key.as_deref(),
        )
        .map_err(|err| GameplayActionError {
            code: err.code,
            message: err.message,
            action_id: Some(ACTION_ID.to_string()),
            target_agent_id: err.agent_id,
        })?;

        let social = runtime_social_quotes(
            self.world.state(),
            &self.llm_sidecar,
            self.seed_model.as_deref(),
        );
        let quote = social
            .quote_revoke_social_fact(
                &ResourceOwner::Agent {
                    agent_id: publisher_agent_id.to_string(),
                },
                request.fact_id,
                request.reason.trim(),
            )
            .map_err(|reason| GameplayActionError {
                code: "revoke_social_fact_quote_rejected".to_string(),
                message: format!("{ACTION_ID} rejected: {reason:?}"),
                action_id: Some(ACTION_ID.to_string()),
                target_agent_id: Some(publisher_agent_id.to_string()),
            })?;
        Ok(RevokeSocialFactQuotePreflight {
            actor_id: quote.actor_id,
            action_kind: quote.action_kind,
            schema_id: quote.schema_id,
            subject_id: quote.subject_id,
            object_id: quote.object_id,
            claim_summary: quote.claim_summary,
            confidence_ppm: quote.confidence_ppm,
            stake_at_risk: quote.stake_at_risk,
            ttl_ticks: quote.ttl_ticks,
            affected_relationships: quote.affected_relationships,
            affected_social_surfaces: quote.affected_social_surfaces,
            cooperation_opportunity_delta: quote.cooperation_opportunity_delta,
            blacklist_or_dispute_risk: quote.blacklist_or_dispute_risk,
            governance_or_claim_relevance: quote.governance_or_claim_relevance,
            recommended_social_action: quote.recommended_social_action,
            why_this_action_matters: quote.why_this_action_matters,
        })
    }

    pub(in crate::viewer::runtime_live) fn quote_declare_social_edge(
        &mut self,
        request: DeclareSocialEdgeQuoteRequest,
        writer: &mut dyn Write,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        send_response(
            writer,
            &self
                .handle_declare_social_edge_quote(request)
                .map(|quote| ViewerResponse::DeclareSocialEdgeQuotePreflight { quote })
                .unwrap_or_else(|error| ViewerResponse::GameplayActionError { error }),
        )
    }

    pub(in crate::viewer::runtime_live) fn quote_publish_social_fact(
        &mut self,
        request: PublishSocialFactQuoteRequest,
        writer: &mut dyn Write,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        send_response(
            writer,
            &self
                .handle_publish_social_fact_quote(request)
                .map(|quote| ViewerResponse::PublishSocialFactQuotePreflight { quote })
                .unwrap_or_else(|error| ViewerResponse::GameplayActionError { error }),
        )
    }

    pub(in crate::viewer::runtime_live) fn quote_adjudicate_social_fact(
        &mut self,
        request: AdjudicateSocialFactQuoteRequest,
        writer: &mut dyn Write,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        send_response(
            writer,
            &self
                .handle_adjudicate_social_fact_quote(request)
                .map(|quote| ViewerResponse::AdjudicateSocialFactQuotePreflight { quote })
                .unwrap_or_else(|error| ViewerResponse::GameplayActionError { error }),
        )
    }

    pub(in crate::viewer::runtime_live) fn quote_revoke_social_fact(
        &mut self,
        request: RevokeSocialFactQuoteRequest,
        writer: &mut dyn Write,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        send_response(
            writer,
            &self
                .handle_revoke_social_fact_quote(request)
                .map(|quote| ViewerResponse::RevokeSocialFactQuotePreflight { quote })
                .unwrap_or_else(|error| ViewerResponse::GameplayActionError { error }),
        )
    }

    pub(in crate::viewer::runtime_live) fn quote_social_contact(
        &mut self,
        request: SocialContactQuoteRequest,
        writer: &mut dyn Write,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        send_response(
            writer,
            &self
                .handle_social_contact_quote(request)
                .map(|quote| ViewerResponse::SocialContactQuotePreflight { quote })
                .unwrap_or_else(|error| ViewerResponse::GameplayActionError { error }),
        )
    }
}
