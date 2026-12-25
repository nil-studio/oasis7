//! Module event domain classification, causal origin validation, and body acceptance predicates.
use super::*;

#[derive(Clone, Copy)]
pub enum Domain {
    Ordinary,
    Charge,
    ModuleInstance(u64),
    Rule(u64),
    ActionOverride(u64),
    OrganizationActivityClose,
    AllianceAction(u64),
    WarDeclaration(u64),
    StageS1Authority(u64),
    SafeTerminal,
    GovernedRegistry,
    GovernedProposal,
    MetaProgress(u64),
    WarConclusion,
    GameplayGovernanceAction(u64),
    GameplayFinalization,
    CrisisTail,
    GovernedManifest,
    ProductValidation(u64),
    ActionOutcome(u64),
    ActorAction(u64),
    CollectData(u64),
    FactoryService(u64),
    FactoryBuild(u64),
    RecipeValidation,
    TransitCompletion,
    EpochTail,
    RecipeTail,
    ContractTail,
    RuleTail,
    FactoryBuilt,
    FactoryDepreciation,
    EconomicContract(u64),
    ResourceTransfer(u64),
    DataPermission(u64),
    MaterialTransferResult(u64),
    MaterialTransferReroute(u64),
    RouteAvailability(u64),
    RouteRegistration(u64),
    ProfileGovernance(u64),
    Review(u64),
    Market(u64),
    WorldRuleResult(u64),
    RecipeStart(u64),
    Production(u64),
    ClaimAcquisition(u64),
    ClaimRelease(u64),
    StarterClaim(u64),
    Monetary(u64),
    Reward(u64),
    Restricted(u64),
    SpatialBeacon(Option<u64>),
}

impl Domain {
    pub fn has_cause(self, event: &WorldEvent) -> bool {
        match self {
            Self::MetaProgress(action_id) => event.caused_by == Some(CausedBy::Action(action_id)),
            Self::ProductValidation(action_id) => {
                event.caused_by == Some(CausedBy::Action(action_id))
            }
            Self::ModuleInstance(action_id)
            | Self::Rule(action_id)
            | Self::ActionOverride(action_id)
            | Self::GameplayGovernanceAction(action_id)
            | Self::ActionOutcome(action_id)
            | Self::ActorAction(action_id)
            | Self::CollectData(action_id)
            | Self::FactoryService(action_id)
            | Self::EconomicContract(action_id)
            | Self::ResourceTransfer(action_id)
            | Self::DataPermission(action_id)
            | Self::MaterialTransferResult(action_id)
            | Self::RouteAvailability(action_id)
            | Self::RouteRegistration(action_id)
            | Self::Review(action_id)
            | Self::Market(action_id)
            | Self::ProfileGovernance(action_id)
            | Self::MaterialTransferReroute(action_id)
            | Self::FactoryBuild(action_id)
            | Self::WorldRuleResult(action_id)
            | Self::Production(action_id)
            | Self::RecipeStart(action_id)
            | Self::Restricted(action_id)
            | Self::Reward(action_id)
            | Self::Monetary(action_id)
            | Self::StarterClaim(action_id)
            | Self::ClaimAcquisition(action_id)
            | Self::ClaimRelease(action_id) => event.caused_by == Some(CausedBy::Action(action_id)),
            Self::Ordinary
            | Self::Charge
            | Self::OrganizationActivityClose
            | Self::RecipeValidation
            | Self::EpochTail
            | Self::TransitCompletion
            | Self::RecipeTail
            | Self::ContractTail
            | Self::RuleTail
            | Self::FactoryBuilt
            | Self::FactoryDepreciation
            | Self::SafeTerminal
            | Self::StageS1Authority(_)
            | Self::GovernedRegistry
            | Self::GovernedProposal
            | Self::WarConclusion
            | Self::GameplayFinalization
            | Self::CrisisTail
            | Self::GovernedManifest => event.caused_by.is_none(),
            Self::SpatialBeacon(cause) => event.caused_by == cause.map(CausedBy::Action),
            Self::AllianceAction(action_id) | Self::WarDeclaration(action_id) => {
                event.caused_by == Some(CausedBy::Action(action_id))
            }
        }
    }

    pub fn accepts(self, body: &WorldEventBody) -> bool {
        match self {
            Self::Ordinary => matches!(
                body,
                WorldEventBody::PolicyDecisionRecorded(_)
                    | WorldEventBody::ModuleStateUpdated(_)
                    | WorldEventBody::ModuleEmitted(_)
                    | WorldEventBody::EffectQueued(_)
                    | WorldEventBody::ModuleCallFailed(_)
            ),
            Self::WarDeclaration(_) => matches!(
                body,
                WorldEventBody::Domain(crate::DomainEvent::WarDeclared { .. })
            ),
            Self::AllianceAction(_) => matches!(
                body,
                WorldEventBody::Domain(
                    crate::DomainEvent::AllianceFormed { .. }
                        | crate::DomainEvent::AllianceJoined { .. }
                        | crate::DomainEvent::AllianceLeft { .. }
                        | crate::DomainEvent::AllianceDissolved { .. }
                )
            ),
            Self::Charge => matches!(body, WorldEventBody::ModuleRuntimeCharged(_)),
            Self::OrganizationActivityClose => organization_close_predecessor(body).is_some(),
            Self::GovernedRegistry => matches!(body, WorldEventBody::ModuleEvent(_)),
            Self::WarConclusion => matches!(
                body,
                WorldEventBody::Domain(crate::DomainEvent::WarConcluded { .. })
            ),
            Self::SpatialBeacon(cause) => match body {
                WorldEventBody::ModuleStateUpdated(_)
                | WorldEventBody::Domain(
                    crate::DomainEvent::MaterialTransferred { .. }
                    | crate::DomainEvent::ResourceTransferred { .. }
                    | crate::DomainEvent::MainTokenTransferred { .. }
                    | crate::DomainEvent::AgentRegistered { .. },
                ) => true,
                WorldEventBody::Domain(crate::DomainEvent::ActionRejected {
                    action_id, ..
                }) => Some(*action_id) == cause,
                _ => false,
            },
            Self::CrisisTail => matches!(
                body,
                WorldEventBody::Domain(
                    crate::DomainEvent::CrisisSpawned { .. }
                        | crate::DomainEvent::CrisisTimedOut { .. }
                )
            ),
            Self::GovernedManifest => matches!(body, WorldEventBody::ManifestUpdated(_)),
            Self::ActorAction(_) => matches!(
                body,
                WorldEventBody::Domain(
                    crate::DomainEvent::AgentRegistered { .. }
                        | crate::DomainEvent::AgentMoved { .. }
                        | crate::DomainEvent::Observation { .. }
                        | crate::DomainEvent::BodyAttributesUpdated { .. }
                        | crate::DomainEvent::BodyAttributesRejected { .. }
                        | crate::DomainEvent::BodyInterfaceExpanded { .. }
                        | crate::DomainEvent::BodyInterfaceExpandRejected { .. }
                )
            ),
            Self::FactoryService(_) => matches!(
                body,
                WorldEventBody::Domain(
                    crate::DomainEvent::FactoryMaintained { .. }
                        | crate::DomainEvent::FactoryRecycled { .. }
                        | crate::DomainEvent::FactoryProductionPaused { .. }
                )
            ),
            Self::FactoryBuild(id) => matches!(
                body,
                WorldEventBody::Domain(crate::DomainEvent::FactoryBuildStarted { job_id, .. })
                    if *job_id == id
            ),
            Self::RecipeValidation => matches!(
                body,
                WorldEventBody::ProductValidationDeliveryCursorUpdated(_)
                    | WorldEventBody::Domain(
                        crate::DomainEvent::ProductValidationAttemptStarted { .. }
                            | crate::DomainEvent::ProductValidationRecorded { .. }
                            | crate::DomainEvent::ProductValidated { .. }
                            | crate::DomainEvent::ActionRejected { .. }
                    )
            ),
            Self::RecipeTail => matches!(
                body,
                WorldEventBody::Domain(
                    crate::DomainEvent::FactoryProductionBlocked { .. }
                        | crate::DomainEvent::RecipeCompleted { .. }
                )
            ),
            Self::ContractTail => matches!(
                body,
                WorldEventBody::Domain(crate::DomainEvent::EconomicContractExpired { .. })
            ),
            Self::RuleTail => matches!(
                body,
                WorldEventBody::Domain(crate::DomainEvent::WorldRuleCommitted { action_id: 0, .. })
            ),
            Self::EpochTail => matches!(
                body,
                WorldEventBody::Domain(
                    crate::DomainEvent::RestrictedStarterClaimGrantExpired { .. }
                        | crate::DomainEvent::AgentClaimUpkeepSettled { .. }
                        | crate::DomainEvent::AgentClaimEnteredGrace { .. }
                        | crate::DomainEvent::AgentClaimIdleWarning { .. }
                        | crate::DomainEvent::AgentClaimReleased { .. }
                        | crate::DomainEvent::AgentClaimReclaimed { .. }
                )
            ),
            Self::TransitCompletion => matches!(
                body,
                WorldEventBody::Domain(crate::DomainEvent::MaterialTransitCompleted { .. })
            ),
            Self::FactoryBuilt => matches!(
                body,
                WorldEventBody::Domain(crate::DomainEvent::FactoryBuilt { .. })
            ),
            Self::FactoryDepreciation => matches!(
                body,
                WorldEventBody::Domain(crate::DomainEvent::FactoryDurabilityChanged { .. })
            ),
            Self::CollectData(id) => match body {
                WorldEventBody::Domain(
                    crate::DomainEvent::DataCollected { .. }
                    | crate::DomainEvent::DataCollectedAuthenticated { .. },
                ) => true,
                WorldEventBody::Domain(crate::DomainEvent::ActionRejected {
                    action_id, ..
                }) => *action_id == id,
                _ => false,
            },
            Self::Production(id) => matches!(
                body,
                WorldEventBody::Domain(
                    crate::DomainEvent::FactoryProductionBlocked { action_id, .. }
                    | crate::DomainEvent::FactoryProductionResumed { job_id: action_id, .. }
                ) if *action_id == id
            ),
            Self::WorldRuleResult(id) => {
                matches!(body,WorldEventBody::Domain(crate::DomainEvent::WorldRuleCommitted{action_id,..}|crate::DomainEvent::ActionRejected{action_id,..}) if *action_id==id)
            }
            Self::RecipeStart(id) => matches!(
                body,
                WorldEventBody::Domain(crate::DomainEvent::RecipeStarted { job_id, .. })
                    if *job_id == id
            ),
            Self::DataPermission(original) => match body {
                WorldEventBody::Domain(
                    crate::DomainEvent::DataAccessGranted { .. }
                    | crate::DomainEvent::DataAccessRevoked { .. },
                ) => true,
                WorldEventBody::Domain(crate::DomainEvent::ActionRejected {
                    action_id, ..
                }) => *action_id == original,
                _ => false,
            },
            Self::ResourceTransfer(original) => match body {
                WorldEventBody::Domain(crate::DomainEvent::ResourceTransferred { .. }) => true,
                WorldEventBody::Domain(crate::DomainEvent::ActionRejected {
                    action_id, ..
                }) => *action_id == original,
                _ => false,
            },
            Self::EconomicContract(_) => matches!(
                body,
                WorldEventBody::Domain(
                    crate::DomainEvent::EconomicContractOpened { .. }
                        | crate::DomainEvent::EconomicContractAccepted { .. }
                        | crate::DomainEvent::EconomicContractSettled { .. }
                )
            ),
            Self::ClaimAcquisition(_) => matches!(
                body,
                WorldEventBody::Domain(crate::DomainEvent::AgentClaimed { .. })
            ),
            Self::ClaimRelease(_) => matches!(
                body,
                WorldEventBody::Domain(crate::DomainEvent::AgentClaimReleaseRequested { .. })
            ),
            Self::Restricted(_) => matches!(
                body,
                WorldEventBody::Domain(
                    crate::DomainEvent::RestrictedStarterClaimLiveopsPoolToppedUp { .. }
                        | crate::DomainEvent::RestrictedStarterClaimGrantIssued { .. }
                        | crate::DomainEvent::RestrictedStarterClaimGrantRevoked { .. }
                ) | WorldEventBody::Governance(
                    GovernanceEvent::RestrictedStarterClaimAdminRegistryUpdated { .. }
                )
            ),
            Self::Reward(_) => matches!(
                body,
                WorldEventBody::Domain(
                    crate::DomainEvent::PowerRedeemed { .. }
                        | crate::DomainEvent::PowerRedeemRejected { .. }
                        | crate::DomainEvent::NodePointsSettlementApplied { .. }
                )
            ),
            Self::Monetary(_) => matches!(
                body,
                WorldEventBody::Domain(
                    crate::DomainEvent::MainTokenGenesisInitialized { .. }
                        | crate::DomainEvent::MainTokenVestingClaimed { .. }
                        | crate::DomainEvent::MainTokenTransferred { .. }
                        | crate::DomainEvent::MainTokenEpochIssued { .. }
                        | crate::DomainEvent::MainTokenFeeSettled { .. }
                        | crate::DomainEvent::MainTokenPolicyUpdateScheduled { .. }
                        | crate::DomainEvent::MainTokenTreasuryDistributed { .. }
                        | crate::DomainEvent::MainTokenTreasuryFunded { .. }
                )
            ),
            Self::StarterClaim(_) => matches!(
                body,
                WorldEventBody::Domain(crate::DomainEvent::StarterOcClaimed { .. })
            ),
            Self::MaterialTransferResult(id) => match body {
                WorldEventBody::Domain(crate::DomainEvent::MaterialTransferred {
                    transfer_id: Some(transfer_id),
                    ..
                }) => *transfer_id == id,
                WorldEventBody::Domain(crate::DomainEvent::MaterialTransitStarted {
                    job_id,
                    ..
                }) => *job_id == id,
                _ => false,
            },
            Self::RouteRegistration(_) => matches!(
                body,
                WorldEventBody::Domain(crate::DomainEvent::LogisticsRouteRegistered {
                    route_id: Some(_),
                    ..
                })
            ),
            Self::Review(_) => matches!(
                body,
                WorldEventBody::Domain(
                    crate::DomainEvent::ModuleReleaseRequested { .. }
                        | crate::DomainEvent::ModuleReleaseRolesBound { .. }
                        | crate::DomainEvent::ModuleReleaseAttested { .. }
                        | crate::DomainEvent::ModuleReleaseRoleApproved { .. }
                        | crate::DomainEvent::ModuleReleaseApplied { .. }
                        | crate::DomainEvent::ModuleReleaseShadowed { .. }
                        | crate::DomainEvent::ModuleReleaseRejected { .. }
                )
            ),
            Self::Market(_) => matches!(
                body,
                WorldEventBody::Domain(
                    crate::DomainEvent::ModuleArtifactDeployed { .. }
                        | crate::DomainEvent::ModuleArtifactListed { .. }
                        | crate::DomainEvent::ModuleArtifactBidPlaced { .. }
                        | crate::DomainEvent::ModuleArtifactDelisted { .. }
                        | crate::DomainEvent::ModuleArtifactDestroyed { .. }
                        | crate::DomainEvent::ModuleArtifactSaleCompleted { .. }
                        | crate::DomainEvent::ModuleArtifactBidCancelled { .. }
                )
            ),
            Self::ProfileGovernance(_) => matches!(
                body,
                WorldEventBody::Domain(
                    crate::DomainEvent::MaterialProfileGoverned { .. }
                        | crate::DomainEvent::ProductProfileGoverned { .. }
                        | crate::DomainEvent::RecipeProfileGoverned { .. }
                        | crate::DomainEvent::FactoryProfileGoverned { .. }
                )
            ),
            Self::RouteAvailability(_) => matches!(
                body,
                WorldEventBody::Domain(
                    crate::DomainEvent::LogisticsRouteAvailabilityChanged { .. }
                )
            ),
            Self::MaterialTransferReroute(id) => matches!(
                body,
                WorldEventBody::Domain(crate::DomainEvent::LogisticsPathRerouted {
                    job_id, reroute_count, ..
                }) if *job_id == id && *reroute_count != 0
            ),
            Self::ActionOutcome(id) => matches!(
                body,
                WorldEventBody::Domain(
                    crate::DomainEvent::ActionAccepted { action_id, .. }
                        | crate::DomainEvent::ActionRejected { action_id, .. }
                ) if *action_id == id
            ),
            Self::GovernedProposal => matches!(
                body,
                WorldEventBody::Governance(
                    GovernanceEvent::Proposed { .. }
                        | GovernanceEvent::ShadowReport { .. }
                        | GovernanceEvent::Approved { .. }
                        | GovernanceEvent::Queued { .. }
                        | GovernanceEvent::Applied { .. }
                )
            ),
            Self::GameplayFinalization => matches!(
                body,
                WorldEventBody::Domain(crate::DomainEvent::GovernanceProposalFinalized { .. })
            ),
            Self::GameplayGovernanceAction(original) => match body {
                WorldEventBody::Domain(
                    crate::DomainEvent::GovernanceProposalOpened { .. }
                    | crate::DomainEvent::GovernanceVoteCast { .. }
                    | crate::DomainEvent::CrisisResolved { .. }
                    | crate::DomainEvent::GameplayPolicyUpdated { .. },
                ) => true,
                WorldEventBody::Domain(crate::DomainEvent::ActionRejected {
                    action_id, ..
                }) => *action_id == original,
                _ => false,
            },
            Self::MetaProgress(_) => matches!(
                body,
                WorldEventBody::Domain(crate::DomainEvent::MetaProgressGranted { .. })
            ),
            Self::SafeTerminal => matches!(
                body,
                WorldEventBody::CapabilityAuthorization(
                    crate::CapabilityAuthorizationEvent::SafeAlternativeOutcomeRecorded { .. }
                )
            ),
            Self::StageS1Authority(commit_tick) => matches!(
                body,
                WorldEventBody::CapabilityAuthorization(
                    crate::CapabilityAuthorizationEvent::SessionDelegationRegistered { host_tick, .. }
                    | crate::CapabilityAuthorizationEvent::SessionDelegationRevoked { host_tick, .. }
                ) if *host_tick == commit_tick && commit_tick != 0
            ),
            Self::ModuleInstance(_) => matches!(
                body,
                WorldEventBody::Domain(
                    crate::DomainEvent::ModuleInstalled { .. }
                        | crate::DomainEvent::ModuleUpgraded { .. }
                        | crate::DomainEvent::ModuleRollbackApplied { .. }
                )
            ),
            Self::ProductValidation(_) => matches!(
                body,
                WorldEventBody::Domain(crate::DomainEvent::ProductValidated { .. })
            ),
            Self::Rule(action_id) => matches!(
                body,
                WorldEventBody::RuleDecisionRecorded(record) if record.action_id == action_id
            ),
            Self::ActionOverride(action_id) => matches!(
                body,
                WorldEventBody::ActionOverridden(record) if record.action_id == action_id
            ),
        }
    }
}

pub fn organization_close_predecessor(body: &WorldEventBody) -> Option<u64> {
    use oasis7_agent_api::world_action::{OrganizationContinuityCommandV1, WorldRuleCommandV1};
    let WorldEventBody::Domain(crate::DomainEvent::WorldRuleCommitted {
        action_id: 0,
        governance_epoch: 0,
        command:
            WorldRuleCommandV1::OrganizationContinuity {
                command:
                    OrganizationContinuityCommandV1::CloseActivityTick {
                        through_event_id, ..
                    },
            },
        ..
    }) = body
    else {
        return None;
    };
    Some(*through_event_id)
}
