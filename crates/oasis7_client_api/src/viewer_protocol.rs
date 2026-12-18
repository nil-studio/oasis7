//! Viewer wire contracts and capability negotiation, independent of a host world.
use oasis7_agent_api::world_geometry::ChunkCoord;
use oasis7_proto::viewer as proto;
pub use proto::RollbackApprovalSignature;
pub use proto::{
    AdjudicateSocialFactQuotePreflight, AdjudicateSocialFactQuoteRequest, AgentChatError,
    AgentChatRequest, AuthoritativeBatchFinality, AuthoritativeChallengeAck,
    AuthoritativeChallengeCommand, AuthoritativeChallengeError,
    AuthoritativeChallengeResolveRequest, AuthoritativeChallengeStatus,
    AuthoritativeChallengeSubmitRequest, AuthoritativeFinalityState,
    AuthoritativeReconnectSyncRequest, AuthoritativeRecoveryAck, AuthoritativeRecoveryCommand,
    AuthoritativeRecoveryError, AuthoritativeRecoveryStatus, AuthoritativeRollbackReceipt,
    AuthoritativeRollbackRequest, AuthoritativeRollbackV2Request,
    AuthoritativeSessionRegisterRequest, AuthoritativeSessionRevokeRequest,
    AuthoritativeSessionRotateRequest, CollectDataCommand, CollectDataPreflight,
    CollectDataRequest, ControlCompletionStatus, DIRECTOR_CAPABILITY_ACTION,
    DIRECTOR_CAPABILITY_AUDIENCE, DIRECTOR_CAPABILITY_DOMAIN, DIRECTOR_CAPABILITY_GRANT_VERSION,
    DIRECTOR_CAPABILITY_MAX_TTL_MS, DIRECTOR_CAPABILITY_SCOPE,
    DIRECTOR_CAPABILITY_SIGNATURE_V1_PREFIX, DeclareSocialEdgeQuotePreflight,
    DeclareSocialEdgeQuoteRequest, DirectorCapabilityGrant, FirstContactClass,
    FragmentRefillElementRemaining, FragmentRefillPreviewChunk,
    FragmentRefillPreviewProtocolRequest, FragmentRefillPreviewResponse,
    GOVERNED_ROLLBACK_REPLAY_CAPABILITY, GameplayActionError, GameplayActionRequest,
    GovernanceVoteQuotePreflight, GovernanceVoteQuoteRequest, HostedSessionReleaseRequest,
    HostedStrongAuthGrant, LIVE_CONTROL_STATE_CAPABILITY, LIVE_CONTROL_STATE_MAX_REVISION,
    LIVE_CONTROL_STATE_SCOPE, LiveControl, LiveControlState, MarketQuoteDecisionPreflight,
    MarketQuoteDecisionRequest, MarketQuoteMaterialContribution, MarketQuoteMaterialRequest,
    NegotiatedViewerProtocol, PROMPT_CONTROL_RESULT_CAPABILITY, PlaybackControl,
    PlayerActionDisposition, PlayerAuthProof, PlayerAuthScheme, PlayerCompensationState,
    PlayerCompensationStatus, PlayerRollbackDisposition, PowerSaleQuotePreflight,
    PowerSaleQuoteRequest, PowerSurvivalQuotePreflight, PowerSurvivalQuoteRequest,
    PowerSurvivalRecoveryAction, ProductValidationQuotePreflight, ProductValidationQuoteRequest,
    PromptControlApplicationScope, PromptControlApplyRequest, PromptControlCommand,
    PromptControlError, PromptControlOperation, PromptControlResultStatus,
    PromptControlRollbackRequest, PromptControlValueVisibility, PublishSocialFactQuotePreflight,
    PublishSocialFactQuoteRequest, PublishSocialFactQuoteStake,
    REVOKE_SOCIAL_FACT_QUOTE_CAPABILITY, RefineQuotePreflight, RefineQuoteRequest,
    RevokeSocialFactQuotePreflight, RevokeSocialFactQuoteRequest, RollbackAttributionResolution,
    RollbackAttributionResolutionRequest, RollbackAuthorityRole, RollbackAuthorizationEnvelope,
    RollbackCheckpointRef, RollbackCompensationTransitionRequest, RollbackIntent,
    RollbackOperatorAuthorization, RollbackReceiptAccessRequest, RollbackReplayTarget,
    RollbackSourceEventRef, RollbackStrictAuditEvidence, ScheduleRecipeQuotePreflight,
    ScheduleRecipeQuoteRequest, SocialAdjudicationDecision, SocialContactQuotePreflight,
    SocialContactQuoteRequest, TransferMaterialPriority, TransferMaterialQuotePreflight,
    TransferMaterialQuoteRequest, VIEWER_PROTOCOL_VERSION, ViewerControl, ViewerControlProfile,
    ViewerEventKind, ViewerRequest, ViewerStream, WORLD_FEED_SCHEMA_VERSION,
    WarDeclarationQuotePreflight, WarDeclarationQuoteRequest, WorldFeedEnvelope, WorldFeedEvent,
    WorldFeedGapReason, WorldFeedMajorEvent, WorldFeedMajorEventAnchor,
    WorldFeedMajorEventCausalReference, WorldFeedMajorEventIdentity, WorldFeedMajorEventPosition,
    WorldFeedMajorEventSource, WorldFeedStatus, WorldFeedUnavailableReason,
};

/// Whether a negotiated Viewer session may issue the social-fact revocation quote.
///
/// The capability is intentionally checked independently of authentication: this
/// only protects mixed-version protocol readers from an unsupported request; the
/// quote handler still validates the signed request itself.
pub fn viewer_protocol_supports_revoke_social_fact_quote(
    protocol: &NegotiatedViewerProtocol,
) -> bool {
    protocol.version >= 2
        && protocol
            .capabilities
            .iter()
            .any(|value| value == REVOKE_SOCIAL_FACT_QUOTE_CAPABILITY)
}

pub fn viewer_protocol_supports_prompt_control_result(protocol: &NegotiatedViewerProtocol) -> bool {
    protocol.version >= VIEWER_PROTOCOL_VERSION
        && protocol
            .capabilities
            .iter()
            .any(|value| value == PROMPT_CONTROL_RESULT_CAPABILITY)
}

/// A signed, read-only request for the current chunk's fragment-replenishment forecast.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FragmentRefillPreviewRequest {
    pub chunk: ChunkCoord,
    pub player_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<PlayerAuthProof>,
}

/// Visibility input for major-world-event projection; this value grants no read authority.
/// Runtime's current projection context supplies `Unknown` and cannot emit a projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MajorWorldEventVisibilityPermission {
    Public,
    Restricted,
    Denied,
    Unknown,
}

impl MajorWorldEventVisibilityPermission {
    pub fn parse_cli_flag(raw: &str) -> Result<Self, String> {
        match raw.trim() {
            "unknown" => Ok(Self::Unknown),
            "public" => Ok(Self::Public),
            "restricted" => Ok(Self::Restricted),
            "denied" => Ok(Self::Denied),
            value => Err(format!(
                "--major-world-event-visibility must be one of unknown|public|restricted|denied, got `{value}`"
            )),
        }
    }
}

/// A client wire reader may retain rich host payloads as JSON without linking a world.
pub type ViewerResponse = proto::ViewerResponse<
    serde_json::Value,
    serde_json::Value,
    serde_json::Value,
    serde_json::Value,
    u64,
>;

const RUNTIME_AGENT_CHAT_ECHO_ENV: &str = "OASIS7_RUNTIME_AGENT_CHAT_ECHO";
pub fn runtime_agent_chat_echo_enabled_from_env() -> bool {
    std::env::var(RUNTIME_AGENT_CHAT_ECHO_ENV)
        .ok()
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::MajorWorldEventVisibilityPermission;

    #[test]
    fn major_world_event_visibility_keeps_existing_json_and_cbor_encoding() {
        for (value, label) in [
            (MajorWorldEventVisibilityPermission::Public, "public"),
            (
                MajorWorldEventVisibilityPermission::Restricted,
                "restricted",
            ),
            (MajorWorldEventVisibilityPermission::Denied, "denied"),
            (MajorWorldEventVisibilityPermission::Unknown, "unknown"),
        ] {
            let json = format!("\"{label}\"");
            assert_eq!(serde_json::to_string(&value).unwrap(), json);
            assert_eq!(
                serde_json::from_str::<MajorWorldEventVisibilityPermission>(&json).unwrap(),
                value
            );
            let cbor = serde_cbor::to_vec(&label).unwrap();
            assert_eq!(serde_cbor::to_vec(&value).unwrap(), cbor);
            assert_eq!(
                serde_cbor::from_slice::<MajorWorldEventVisibilityPermission>(&cbor).unwrap(),
                value
            );
        }
        for invalid in ["\"all\"", "\"PUBLIC\"", "null"] {
            assert!(serde_json::from_str::<MajorWorldEventVisibilityPermission>(invalid).is_err());
        }
    }

    #[test]
    fn major_world_event_visibility_parses_cli_flag_and_preserves_error_contract() {
        for (raw, expected) in [
            (" unknown ", MajorWorldEventVisibilityPermission::Unknown),
            ("public", MajorWorldEventVisibilityPermission::Public),
            (
                "\trestricted\n",
                MajorWorldEventVisibilityPermission::Restricted,
            ),
            ("denied", MajorWorldEventVisibilityPermission::Denied),
        ] {
            assert_eq!(
                MajorWorldEventVisibilityPermission::parse_cli_flag(raw).unwrap(),
                expected
            );
        }
        assert_eq!(
            MajorWorldEventVisibilityPermission::parse_cli_flag(" authenticated ").unwrap_err(),
            "--major-world-event-visibility must be one of unknown|public|restricted|denied, got `authenticated`"
        );
    }
}
