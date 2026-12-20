use super::super::{
    Action, DomainEvent, ModuleKind, ModuleRole, ModuleSubscriptionStage, WorldEventBody,
};

#[allow(dead_code)] // dark: #8338
#[path = "generated_action_kind_labels.rs"]
mod generated_action_kind_labels;

pub(super) fn event_kind_label(body: &WorldEventBody) -> &'static str {
    match body {
        WorldEventBody::Domain(event) => match event {
            DomainEvent::WorldRuleCommitted { .. } => "world_rule.committed",
            DomainEvent::AgentRegistered { .. } => "domain.agent_registered",
            DomainEvent::AgentMoved { .. } => "domain.agent_moved",
            DomainEvent::AgentLocationAuthorityUpdated { .. } => {
                "domain.agent_location_authority_updated"
            }
            DomainEvent::LocationAnchorUpdated { .. } => "domain.location_anchor_updated",
            DomainEvent::FactorySiteAuthorityUpdated { .. } => {
                "domain.economy.factory_site_authority_updated"
            }
            DomainEvent::FactoryConstructionPowerProfileUpdated { .. } => {
                "domain.economy.factory_construction_power_profile_updated"
            }
            DomainEvent::ActionAccepted { .. } => "domain.action_accepted",
            DomainEvent::ActionRejected { .. } => "domain.action_rejected",
            DomainEvent::AgentIntentProposed { .. } => "domain.agent_intent_proposed",
            DomainEvent::AgentIntentSubmitted { .. } => "domain.agent_intent_submitted",
            DomainEvent::AgentIntentAccepted { .. } => "domain.agent_intent_accepted",
            DomainEvent::AgentIntentReplaced { .. } => "domain.agent_intent_replaced",
            DomainEvent::AgentIntentTransitioned { .. } => "domain.agent_intent_transitioned",
            DomainEvent::Observation { .. } => "domain.observation",
            DomainEvent::BodyAttributesUpdated { .. } => "domain.body_attributes_updated",
            DomainEvent::BodyAttributesRejected { .. } => "domain.body_attributes_rejected",
            DomainEvent::BodyInterfaceExpanded { .. } => "domain.body_interface_expanded",
            DomainEvent::BodyInterfaceExpandRejected { .. } => {
                "domain.body_interface_expand_rejected"
            }
            DomainEvent::ModuleArtifactDeployed { .. } => "domain.module_artifact_deployed",
            DomainEvent::ModuleInstalled { .. } => "domain.module_installed",
            DomainEvent::ModuleUpgraded { .. } => "domain.module_upgraded",
            DomainEvent::ModuleReleaseRequested { .. } => "domain.module_release.requested",
            DomainEvent::ModuleReleaseShadowed { .. } => "domain.module_release.shadowed",
            DomainEvent::ModuleReleaseRoleApproved { .. } => "domain.module_release.role_approved",
            DomainEvent::ModuleReleaseRolesBound { .. } => "domain.module_release.roles_bound",
            DomainEvent::ModuleReleaseAttested { .. } => "domain.module_release.attested",
            DomainEvent::ModuleReleaseRejected { .. } => "domain.module_release.rejected",
            DomainEvent::ModuleReleaseApplied { .. } => "domain.module_release.applied",
            DomainEvent::ModuleRollbackApplied { .. } => "domain.module.rollback_applied",
            DomainEvent::ModuleArtifactListed { .. } => "domain.module_artifact_listed",
            DomainEvent::ModuleArtifactDelisted { .. } => "domain.module_artifact_delisted",
            DomainEvent::ModuleArtifactDestroyed { .. } => "domain.module_artifact_destroyed",
            DomainEvent::ModuleArtifactBidPlaced { .. } => "domain.module_artifact_bid_placed",
            DomainEvent::ModuleArtifactBidCancelled { .. } => {
                "domain.module_artifact_bid_cancelled"
            }
            DomainEvent::ModuleArtifactSaleCompleted { .. } => "domain.module_artifact_sold",
            DomainEvent::ResourceTransferred { .. } => "domain.resource_transferred",
            DomainEvent::DataCollected { .. } => "domain.data_collected",
            DomainEvent::DataCollectedAuthenticated { .. } => "domain.data_collected_authenticated",
            DomainEvent::DataAccessGranted { .. } => "domain.data_access_granted",
            DomainEvent::DataAccessRevoked { .. } => "domain.data_access_revoked",
            DomainEvent::PowerRedeemed { .. } => "domain.power_redeemed",
            DomainEvent::PowerRedeemRejected { .. } => "domain.power_redeem_rejected",
            DomainEvent::NodePointsSettlementApplied { .. } => {
                "domain.reward.node_points_settlement_applied"
            }
            DomainEvent::MainTokenGenesisInitialized { .. } => {
                "domain.main_token.genesis_initialized"
            }
            DomainEvent::MainTokenVestingClaimed { .. } => "domain.main_token.vesting_claimed",
            DomainEvent::MainTokenTransferred { .. } => "domain.main_token.transferred",
            DomainEvent::MainTokenEpochIssued { .. } => "domain.main_token.epoch_issued",
            DomainEvent::MainTokenFeeSettled { .. } => "domain.main_token.fee_settled",
            DomainEvent::MainTokenPolicyUpdateScheduled { .. } => {
                "domain.main_token.policy_update_scheduled"
            }
            DomainEvent::MainTokenTreasuryDistributed { .. } => {
                "domain.main_token.treasury_distributed"
            }
            DomainEvent::RestrictedStarterClaimLiveopsPoolToppedUp { .. } => {
                "domain.main_token.restricted_claim_liveops_pool_topped_up"
            }
            DomainEvent::RestrictedStarterClaimGrantIssued { .. } => {
                "domain.main_token.restricted_claim_grant_issued"
            }
            DomainEvent::RestrictedStarterClaimGrantExpired { .. } => {
                "domain.main_token.restricted_claim_grant_expired"
            }
            DomainEvent::RestrictedStarterClaimGrantRevoked { .. } => {
                "domain.main_token.restricted_claim_grant_revoked"
            }
            DomainEvent::StarterOcClaimed { .. } => "domain.gameplay.starter_oc_claimed",
            DomainEvent::AgentClaimed { .. } => "domain.gameplay.agent_claimed",
            DomainEvent::AgentClaimReleaseRequested { .. } => {
                "domain.gameplay.agent_claim_release_requested"
            }
            DomainEvent::AgentClaimUpkeepSettled { .. } => {
                "domain.gameplay.agent_claim_upkeep_settled"
            }
            DomainEvent::AgentClaimEnteredGrace { .. } => {
                "domain.gameplay.agent_claim_entered_grace"
            }
            DomainEvent::AgentClaimIdleWarning { .. } => "domain.gameplay.agent_claim_idle_warning",
            DomainEvent::AgentClaimReleased { .. } => "domain.gameplay.agent_claim_released",
            DomainEvent::AgentClaimReclaimed { .. } => "domain.gameplay.agent_claim_reclaimed",
            DomainEvent::MaterialTransferred { .. } => "domain.material_transferred",
            DomainEvent::LogisticsRouteRegistered { .. } => "domain.logistics_route_registered",
            DomainEvent::LogisticsRouteAvailabilityChanged { .. } => {
                "domain.logistics_route_availability_changed"
            }
            DomainEvent::LogisticsPathRerouted { .. } => "domain.logistics_path_rerouted",
            DomainEvent::MaterialTransitStarted { .. } => "domain.material_transit_started",
            DomainEvent::MaterialTransitCompleted { .. } => "domain.material_transit_completed",
            DomainEvent::FactoryBuildStarted { .. } => "domain.economy.factory_build_started",
            DomainEvent::FactoryBuilt { .. } => "domain.economy.factory_built",
            DomainEvent::FactoryDurabilityChanged { .. } => {
                "domain.economy.factory_durability_changed"
            }
            DomainEvent::FactoryMaintained { .. } => "domain.economy.factory_maintained",
            DomainEvent::FactoryRecycled { .. } => "domain.economy.factory_recycled",
            DomainEvent::RecipeStarted { .. } => "domain.economy.recipe_started",
            DomainEvent::RecipeCompleted { .. } => "domain.economy.recipe_completed",
            DomainEvent::FactoryProductionBlocked { .. } => {
                "domain.economy.factory_production_blocked"
            }
            DomainEvent::FactoryProductionResumed { .. } => {
                "domain.economy.factory_production_resumed"
            }
            DomainEvent::FactoryProductionPaused { .. } => {
                "domain.economy.factory_production_paused"
            }
            DomainEvent::GameplayPolicyUpdated { .. } => "domain.gameplay.policy_updated",
            DomainEvent::EconomicContractOpened { .. } => {
                "domain.gameplay.economic_contract_opened"
            }
            DomainEvent::EconomicContractAccepted { .. } => {
                "domain.gameplay.economic_contract_accepted"
            }
            DomainEvent::EconomicContractSettled { .. } => {
                "domain.gameplay.economic_contract_settled"
            }
            DomainEvent::EconomicContractExpired { .. } => {
                "domain.gameplay.economic_contract_expired"
            }
            DomainEvent::AllianceFormed { .. } => "domain.gameplay.alliance_formed",
            DomainEvent::AllianceJoined { .. } => "domain.gameplay.alliance_joined",
            DomainEvent::AllianceLeft { .. } => "domain.gameplay.alliance_left",
            DomainEvent::AllianceDissolved { .. } => "domain.gameplay.alliance_dissolved",
            DomainEvent::WarDeclared { .. } => "domain.gameplay.war_declared",
            DomainEvent::WarConcluded { .. } => "domain.gameplay.war_concluded",
            DomainEvent::GovernanceProposalOpened { .. } => {
                "domain.gameplay.governance_proposal_opened"
            }
            DomainEvent::GovernanceVoteCast { .. } => "domain.gameplay.governance_vote_cast",
            DomainEvent::GovernanceProposalFinalized { .. } => {
                "domain.gameplay.governance_proposal_finalized"
            }
            DomainEvent::CrisisSpawned { .. } => "domain.gameplay.crisis_spawned",
            DomainEvent::CrisisResolved { .. } => "domain.gameplay.crisis_resolved",
            DomainEvent::CrisisTimedOut { .. } => "domain.gameplay.crisis_timed_out",
            DomainEvent::MetaProgressGranted { .. } => "domain.gameplay.meta_progress_granted",
            DomainEvent::ProductValidated { .. } => "domain.economy.product_validated",
            DomainEvent::ProductValidationRecorded { .. } => {
                "domain.economy.product_validation_recorded"
            }
            DomainEvent::ProductValidationAttemptStarted { .. } => {
                "domain.economy.product_validation_attempt_started"
            }
            DomainEvent::MaterialProfileGoverned { .. } => {
                "domain.economy.material_profile_governed"
            }
            DomainEvent::ProductProfileGoverned { .. } => "domain.economy.product_profile_governed",
            DomainEvent::RecipeProfileGoverned { .. } => "domain.economy.recipe_profile_governed",
            DomainEvent::FactoryProfileGoverned { .. } => "domain.economy.factory_profile_governed",
            DomainEvent::ModuleTickScheduleUpdated { .. } => "domain.module.tick_schedule_updated",
        },
        WorldEventBody::EffectQueued(_) => "effect.queued",
        WorldEventBody::ReceiptAppended(_) => "effect.receipt_appended",
        WorldEventBody::CapabilityAuthorization(_) => "capability.authorization",
        WorldEventBody::PolicyDecisionRecorded(_) => "policy.decision_recorded",
        WorldEventBody::RuleDecisionRecorded(_) => "rule.decision_recorded",
        WorldEventBody::ActionOverridden(_) => "rule.action_overridden",
        WorldEventBody::Governance(_) => "governance",
        WorldEventBody::ModuleEvent(_) => "module.event",
        WorldEventBody::ModuleCallFailed(_) => "module.call_failed",
        WorldEventBody::ModuleEmitted(_) => "module.emitted",
        WorldEventBody::ModuleStateUpdated(_) => "module.state_updated",
        WorldEventBody::ModuleRuntimeCharged(_) => "module.runtime_charged",
        WorldEventBody::ProductValidationDeliveryCursorUpdated(_) => {
            "runtime.product_validation_delivery_cursor_updated"
        }
        WorldEventBody::SnapshotCreated(_) => "snapshot.created",
        WorldEventBody::ManifestUpdated(_) => "manifest.updated",
        WorldEventBody::RollbackApplied(_) => "rollback.applied",
    }
}

pub(super) fn action_kind_label(action: &Action) -> &'static str {
    match action {
        Action::ScheduleEssentialRecipe { .. } => "action.economy.schedule_essential_recipe",
        Action::WorldRule { .. } => "action.world_rule",
        Action::WorldServiceIntent { .. } => "action.world_service.intent",
        Action::RegisterAgent { .. } => "action.register_agent",
        Action::MoveAgent { .. } => "action.move_agent",
        Action::QueryObservation { .. } => "action.query_observation",
        Action::EmitObservation { .. } => "action.emit_observation",
        Action::BodyAction { .. } => "action.body_action",
        Action::EmitBodyAttributes { .. } => "action.emit_body_attributes",
        Action::ExpandBodyInterface { .. } => "action.expand_body_interface",
        Action::DeployModuleArtifact { .. } => "action.module.deploy_artifact",
        Action::CompileModuleArtifactFromSource { .. } => {
            "action.module.compile_artifact_from_source"
        }
        Action::InstallModuleFromArtifact { .. } => "action.module.install_from_artifact",
        Action::InstallModuleFromArtifactWithFinality { .. } => {
            "action.module.install_from_artifact_with_finality"
        }
        Action::InstallModuleToTargetFromArtifact { .. } => {
            "action.module.install_to_target_from_artifact"
        }
        Action::InstallModuleToTargetFromArtifactWithFinality { .. } => {
            "action.module.install_to_target_from_artifact_with_finality"
        }
        Action::UpgradeModuleFromArtifact { .. } => "action.module.upgrade_from_artifact",
        Action::UpgradeModuleFromArtifactWithFinality { .. } => {
            "action.module.upgrade_from_artifact_with_finality"
        }
        Action::RollbackModuleInstance { .. } => "action.module.rollback_instance",
        Action::RollbackModuleInstanceWithFinality { .. } => {
            "action.module.rollback_instance_with_finality"
        }
        Action::ModuleReleaseSubmit { .. } => "action.module_release.submit",
        Action::ModuleReleaseShadow { .. } => "action.module_release.shadow",
        Action::ModuleReleaseApproveRole { .. } => "action.module_release.approve_role",
        Action::ModuleReleaseBindRoles { .. } => "action.module_release.bind_roles",
        Action::ModuleReleaseSubmitAttestation { .. } => "action.module_release.submit_attestation",
        Action::ModuleReleaseReject { .. } => "action.module_release.reject",
        Action::ModuleReleaseApply { .. } => "action.module_release.apply",
        Action::ModuleReleaseApplyWithFinality { .. } => {
            "action.module_release.apply_with_finality"
        }
        Action::ListModuleArtifactForSale { .. } => "action.module.list_artifact_for_sale",
        Action::BuyModuleArtifact { .. } => "action.module.buy_artifact",
        Action::DelistModuleArtifact { .. } => "action.module.delist_artifact",
        Action::DestroyModuleArtifact { .. } => "action.module.destroy_artifact",
        Action::PlaceModuleArtifactBid { .. } => "action.module.place_artifact_bid",
        Action::CancelModuleArtifactBid { .. } => "action.module.cancel_artifact_bid",
        Action::TransferResource { .. } => "action.transfer_resource",
        Action::CollectData { .. } => "action.economy.collect_data",
        Action::CollectDataAuthenticated { .. } => "action.economy.collect_data_authenticated",
        Action::GrantDataAccess { .. } => "action.economy.grant_data_access",
        Action::RevokeDataAccess { .. } => "action.economy.revoke_data_access",
        Action::RedeemPower { .. } => "action.redeem_power",
        Action::RedeemPowerSigned { .. } => "action.redeem_power_signed",
        Action::ApplyNodePointsSettlementSigned { .. } => {
            "action.reward.apply_node_points_settlement_signed"
        }
        Action::InitializeMainTokenGenesis { .. } => "action.main_token.initialize_genesis",
        Action::ClaimMainTokenVesting { .. } => "action.main_token.claim_vesting",
        Action::TransferMainToken { .. } => "action.main_token.transfer",
        Action::ApplyMainTokenEpochIssuance { .. } => "action.main_token.apply_epoch_issuance",
        Action::SettleMainTokenFee { .. } => "action.main_token.settle_fee",
        Action::UpdateMainTokenPolicy { .. } => "action.main_token.update_policy",
        Action::DistributeMainTokenTreasury { .. } => "action.main_token.distribute_treasury",
        Action::TopUpRestrictedStarterClaimLiveopsPool { .. } => {
            "action.main_token.top_up_restricted_claim_liveops_pool"
        }
        Action::IssueRestrictedStarterClaimGrant { .. } => {
            "action.main_token.issue_restricted_claim_grant"
        }
        Action::RevokeRestrictedStarterClaimGrant { .. } => {
            "action.main_token.revoke_restricted_claim_grant"
        }
        Action::ClaimAgent { .. } => "action.gameplay.claim_agent",
        Action::ClaimStarterOc { .. } => "action.gameplay.claim_starter_oc",
        Action::ReleaseAgentClaim { .. } => "action.gameplay.release_agent_claim",
        Action::TransferMaterial { .. } => "action.transfer_material",
        Action::RegisterLogisticsRoute { .. } => "action.register_logistics_route",
        Action::SetLogisticsRouteAvailability { .. } => "action.set_logistics_route_availability",
        Action::FormAlliance { .. } => "action.gameplay.form_alliance",
        Action::JoinAlliance { .. } => "action.gameplay.join_alliance",
        Action::LeaveAlliance { .. } => "action.gameplay.leave_alliance",
        Action::DissolveAlliance { .. } => "action.gameplay.dissolve_alliance",
        Action::DeclareWar { .. } => "action.gameplay.declare_war",
        Action::OpenGovernanceProposal { .. } => "action.gameplay.open_governance_proposal",
        Action::CastGovernanceVote { .. } => "action.gameplay.cast_governance_vote",
        Action::ResolveCrisis { .. } => "action.gameplay.resolve_crisis",
        Action::GrantMetaProgress { .. } => "action.gameplay.grant_meta_progress",
        Action::UpdateGameplayPolicy { .. } => "action.gameplay.update_policy",
        Action::UpdateRestrictedStarterClaimAdminRegistry { .. } => {
            "action.governance.update_restricted_claim_admin_registry"
        }
        Action::SubmitGovernanceValidatorAdmission { .. } => {
            "action.governance.submit_validator_admission"
        }
        Action::ApproveGovernanceValidatorAdmission { .. } => {
            "action.governance.approve_validator_admission"
        }
        Action::ActivateGovernanceValidatorAdmission { .. } => {
            "action.governance.activate_validator_admission"
        }
        Action::RotateGovernanceBootstrapFinalityKeyV1 { .. } => {
            "action.governance.rotate_bootstrap_finality_key_v1"
        }
        Action::RotateGovernanceValidatorFinalityKeyV1 { .. } => {
            "action.governance.rotate_validator_finality_key_v1"
        }
        Action::RevokeGovernanceValidatorAdmission { .. } => {
            "action.governance.revoke_validator_admission"
        }
        Action::OpenEconomicContract { .. } => "action.gameplay.open_economic_contract",
        Action::AcceptEconomicContract { .. } => "action.gameplay.accept_economic_contract",
        Action::SettleEconomicContract { .. } => "action.gameplay.settle_economic_contract",
        Action::EmitResourceTransfer { .. } => "action.emit_resource_transfer",
        Action::BuildFactory { .. } => "action.economy.build_factory",
        Action::BuildFactoryWithModule { .. } => "action.economy.build_factory_with_module",
        Action::MaintainFactory { .. } => "action.economy.maintain_factory",
        Action::RecycleFactory { .. } => "action.economy.recycle_factory",
        Action::ScheduleRecipe { .. } => "action.economy.schedule_recipe",
        Action::PauseFactoryProduction { .. } => "action.economy.pause_factory_production",
        Action::ScheduleRecipeWithModule { .. } => "action.economy.schedule_recipe_with_module",
        Action::ValidateProduct { .. } => "action.economy.validate_product",
        Action::ValidateProductWithModule { .. } => "action.economy.validate_product_with_module",
        Action::GovernMaterialProfile { .. } => "action.economy.govern_material_profile",
        Action::GovernProductProfile { .. } => "action.economy.govern_product_profile",
        Action::GovernRecipeProfile { .. } => "action.economy.govern_recipe_profile",
        Action::GovernFactoryProfile { .. } => "action.economy.govern_factory_profile",
    }
}

pub(super) fn subscription_stage_label(stage: ModuleSubscriptionStage) -> &'static str {
    match stage {
        ModuleSubscriptionStage::PreAction => "pre_action",
        ModuleSubscriptionStage::PostAction => "post_action",
        ModuleSubscriptionStage::PostEvent => "post_event",
        ModuleSubscriptionStage::Tick => "tick",
    }
}

pub(super) fn module_kind_label(kind: &ModuleKind) -> &'static str {
    match kind {
        ModuleKind::Reducer => "reducer",
        ModuleKind::Pure => "pure",
    }
}

pub(super) fn module_role_label(role: &ModuleRole) -> &'static str {
    match role {
        ModuleRole::Rule => "rule",
        ModuleRole::Domain => "domain",
        ModuleRole::Gameplay => "gameplay",
        ModuleRole::Body => "body",
        ModuleRole::AgentInternal => "agent_internal",
    }
}

// Historical Runtime label table frozen from main
// 974bbeb8d578c2b4b0398c5d20083e8c1c5b462c, blob 0996de96579db4d95b15a7302b03e34c2f18c1cd.
// Test-only ABI oracle; never derive the expected label from candidate code.
#[cfg(test)]
mod legacy_action_abi_tests {
    use super::action_kind_label;
    use crate::{Action, ActionEnvelope, ModuleSubscription, ModuleSubscriptionStage};
    use oasis7_wasm_router::{
        module_subscribes_to_action, prepare_subscriptions, prepared_module_subscribes_to_action,
    };
    use serde_json::{Value, json};
    use std::collections::{BTreeMap, BTreeSet};

    const LABELS: [(&str, &str); 92] = [
        ("AcceptEconomicContract", "action.gameplay.accept_economic_contract"),
        ("ActivateGovernanceValidatorAdmission", "action.governance.activate_validator_admission"),
        ("ApplyMainTokenEpochIssuance", "action.main_token.apply_epoch_issuance"),
        ("ApplyNodePointsSettlementSigned", "action.reward.apply_node_points_settlement_signed"),
        ("ApproveGovernanceValidatorAdmission", "action.governance.approve_validator_admission"),
        ("BodyAction", "action.body_action"),
        ("BuildFactory", "action.economy.build_factory"),
        ("BuildFactoryWithModule", "action.economy.build_factory_with_module"),
        ("BuyModuleArtifact", "action.module.buy_artifact"),
        ("CancelModuleArtifactBid", "action.module.cancel_artifact_bid"),
        ("CastGovernanceVote", "action.gameplay.cast_governance_vote"),
        ("ClaimAgent", "action.gameplay.claim_agent"),
        ("ClaimMainTokenVesting", "action.main_token.claim_vesting"),
        ("ClaimStarterOc", "action.gameplay.claim_starter_oc"),
        ("CollectData", "action.economy.collect_data"),
        ("CollectDataAuthenticated", "action.economy.collect_data_authenticated"),
        ("CompileModuleArtifactFromSource", "action.module.compile_artifact_from_source"),
        ("DeclareWar", "action.gameplay.declare_war"),
        ("DelistModuleArtifact", "action.module.delist_artifact"),
        ("DeployModuleArtifact", "action.module.deploy_artifact"),
        ("DestroyModuleArtifact", "action.module.destroy_artifact"),
        ("DissolveAlliance", "action.gameplay.dissolve_alliance"),
        ("DistributeMainTokenTreasury", "action.main_token.distribute_treasury"),
        ("EmitBodyAttributes", "action.emit_body_attributes"),
        ("EmitObservation", "action.emit_observation"),
        ("EmitResourceTransfer", "action.emit_resource_transfer"),
        ("ExpandBodyInterface", "action.expand_body_interface"),
        ("FormAlliance", "action.gameplay.form_alliance"),
        ("GovernFactoryProfile", "action.economy.govern_factory_profile"),
        ("GovernMaterialProfile", "action.economy.govern_material_profile"),
        ("GovernProductProfile", "action.economy.govern_product_profile"),
        ("GovernRecipeProfile", "action.economy.govern_recipe_profile"),
        ("GrantDataAccess", "action.economy.grant_data_access"),
        ("GrantMetaProgress", "action.gameplay.grant_meta_progress"),
        ("InitializeMainTokenGenesis", "action.main_token.initialize_genesis"),
        ("InstallModuleFromArtifact", "action.module.install_from_artifact"),
        (
            "InstallModuleFromArtifactWithFinality",
            "action.module.install_from_artifact_with_finality",
        ),
        ("InstallModuleToTargetFromArtifact", "action.module.install_to_target_from_artifact"),
        (
            "InstallModuleToTargetFromArtifactWithFinality",
            "action.module.install_to_target_from_artifact_with_finality",
        ),
        ("IssueRestrictedStarterClaimGrant", "action.main_token.issue_restricted_claim_grant"),
        ("JoinAlliance", "action.gameplay.join_alliance"),
        ("LeaveAlliance", "action.gameplay.leave_alliance"),
        ("ListModuleArtifactForSale", "action.module.list_artifact_for_sale"),
        ("MaintainFactory", "action.economy.maintain_factory"),
        ("ModuleReleaseApply", "action.module_release.apply"),
        ("ModuleReleaseApplyWithFinality", "action.module_release.apply_with_finality"),
        ("ModuleReleaseApproveRole", "action.module_release.approve_role"),
        ("ModuleReleaseBindRoles", "action.module_release.bind_roles"),
        ("ModuleReleaseReject", "action.module_release.reject"),
        ("ModuleReleaseShadow", "action.module_release.shadow"),
        ("ModuleReleaseSubmit", "action.module_release.submit"),
        ("ModuleReleaseSubmitAttestation", "action.module_release.submit_attestation"),
        ("MoveAgent", "action.move_agent"),
        ("OpenEconomicContract", "action.gameplay.open_economic_contract"),
        ("OpenGovernanceProposal", "action.gameplay.open_governance_proposal"),
        ("PauseFactoryProduction", "action.economy.pause_factory_production"),
        ("PlaceModuleArtifactBid", "action.module.place_artifact_bid"),
        ("QueryObservation", "action.query_observation"),
        ("RecycleFactory", "action.economy.recycle_factory"),
        ("RedeemPower", "action.redeem_power"),
        ("RedeemPowerSigned", "action.redeem_power_signed"),
        ("RegisterAgent", "action.register_agent"),
        ("RegisterLogisticsRoute", "action.register_logistics_route"),
        ("ReleaseAgentClaim", "action.gameplay.release_agent_claim"),
        ("ResolveCrisis", "action.gameplay.resolve_crisis"),
        ("RevokeDataAccess", "action.economy.revoke_data_access"),
        ("RevokeGovernanceValidatorAdmission", "action.governance.revoke_validator_admission"),
        ("RevokeRestrictedStarterClaimGrant", "action.main_token.revoke_restricted_claim_grant"),
        ("RollbackModuleInstance", "action.module.rollback_instance"),
        ("RollbackModuleInstanceWithFinality", "action.module.rollback_instance_with_finality"),
        (
            "RotateGovernanceBootstrapFinalityKeyV1",
            "action.governance.rotate_bootstrap_finality_key_v1",
        ),
        (
            "RotateGovernanceValidatorFinalityKeyV1",
            "action.governance.rotate_validator_finality_key_v1",
        ),
        ("ScheduleEssentialRecipe", "action.economy.schedule_essential_recipe"),
        ("ScheduleRecipe", "action.economy.schedule_recipe"),
        ("ScheduleRecipeWithModule", "action.economy.schedule_recipe_with_module"),
        ("SetLogisticsRouteAvailability", "action.set_logistics_route_availability"),
        ("SettleEconomicContract", "action.gameplay.settle_economic_contract"),
        ("SettleMainTokenFee", "action.main_token.settle_fee"),
        ("SubmitGovernanceValidatorAdmission", "action.governance.submit_validator_admission"),
        (
            "TopUpRestrictedStarterClaimLiveopsPool",
            "action.main_token.top_up_restricted_claim_liveops_pool",
        ),
        ("TransferMainToken", "action.main_token.transfer"),
        ("TransferMaterial", "action.transfer_material"),
        ("TransferResource", "action.transfer_resource"),
        ("UpdateGameplayPolicy", "action.gameplay.update_policy"),
        ("UpdateMainTokenPolicy", "action.main_token.update_policy"),
        (
            "UpdateRestrictedStarterClaimAdminRegistry",
            "action.governance.update_restricted_claim_admin_registry",
        ),
        ("UpgradeModuleFromArtifact", "action.module.upgrade_from_artifact"),
        (
            "UpgradeModuleFromArtifactWithFinality",
            "action.module.upgrade_from_artifact_with_finality",
        ),
        ("ValidateProduct", "action.economy.validate_product"),
        ("ValidateProductWithModule", "action.economy.validate_product_with_module"),
        ("WorldRule", "action.world_rule"),
        ("WorldServiceIntent", "action.world_service.intent"),
    ];

    #[test]
    fn historical_action_labels_and_public_envelope_route_all_variants() {
        let mut samples: Vec<Value> = serde_json::from_str(include_str!(
            "../../../oasis7_agent_api/src/world_action/test_data/action_serde_legacy_v1/action-all-variants-v1.json"
        ))
        .unwrap();
        let rotations: Value = serde_json::from_str(include_str!(
            "../../../oasis7_agent_api/src/world_action/test_data/action_serde_v2_rotation.json"
        ))
        .unwrap();
        for sample in rotations["samples"].as_array().unwrap() {
            samples.push(serde_json::from_str(sample["wire_json"].as_str().unwrap()).unwrap());
        }

        let expected = BTreeMap::from(LABELS);
        let mut observed = BTreeSet::new();
        assert_eq!(samples.len(), expected.len());
        for (index, sample) in samples.into_iter().enumerate() {
            let kind = sample["type"].as_str().unwrap().to_owned();
            assert!(observed.insert(kind.clone()), "duplicate Action {kind}");
            let label = expected[kind.as_str()];
            let action: Action = serde_json::from_value(sample.clone()).unwrap();
            assert_eq!(action_kind_label(&action), label, "{kind}");
            let envelope = ActionEnvelope {
                governance_authorization: None,
                committed_recipe_origin: None,
                id: index as u64 + 1,
                action,
            };
            let actual = serde_json::to_value(&envelope).unwrap();
            assert_eq!(
                actual,
                json!({"id": index as u64 + 1, "action": sample})
            );

            let subscriptions = [ModuleSubscription {
                event_kinds: Vec::new(),
                action_kinds: vec![label.to_owned()],
                stage: Some(ModuleSubscriptionStage::PreAction),
                filters: Some(json!({"action": [{"path": "/action/type", "eq": kind}]})),
            }];
            let prepared = prepare_subscriptions(&subscriptions, "legacy-abi-oracle").unwrap();
            for (stage, candidate, payload, wanted) in [
                (ModuleSubscriptionStage::PreAction, label, &actual, true),
                (ModuleSubscriptionStage::PostAction, label, &actual, false),
                (ModuleSubscriptionStage::PreAction, "action.unknown", &actual, false),
            ] {
                assert_eq!(
                    module_subscribes_to_action(&subscriptions, stage, candidate, payload),
                    wanted,
                    "{kind}"
                );
                assert_eq!(
                    prepared_module_subscribes_to_action(&prepared, stage, candidate, payload),
                    wanted,
                    "{kind}"
                );
            }
            let mut wrong = actual;
            wrong["action"]["type"] = json!("UnknownAction");
            assert!(!prepared_module_subscribes_to_action(
                &prepared,
                ModuleSubscriptionStage::PreAction,
                label,
                &wrong,
            ));
        }
        assert_eq!(observed.len(), 92);
    }

    #[test]
    fn historical_guest_envelope_canonical_bytes_and_optional_origin() {
        // Literal independent CBOR oracle: definite maps, encoded-key length
        // then lexical order, minimal integers. Not produced by the Host codec.
        let cases = [
            (
                r#"{"id":1,"action":{"type":"MoveAgent","data":{"agent_id":"a","to":{"x_cm":1,"y_cm":-2,"z_cm":3}}}}"#,
                concat!(
                    "a26269640166616374696f6ea26464617461a262746fa364785f636d0164795f636d21647a5f",
                    "636d03686167656e745f696461616474797065694d6f76654167656e74",
                ),
            ),
            (
                r#"{"id":7,"action":{"type":"ScheduleRecipeWithModule","data":{"requester_agent_id":"agent","factory_id":"factory","recipe_id":"recipe","module_id":"m.recipe","desired_batches":1,"deterministic_seed":7}},"committed_recipe_origin":{"submission":{"verified_player_id":"player","public_key":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","auth_nonce":1,"hosted_registration_nonce":"hosted","requester_agent_id":"agent","factory_id":"factory","recipe_id":"recipe"},"consensus_action_id":7,"consensus_submitter_player_id":"player","action_payload_hash":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","committed_height":3,"action_root":"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"}}"#,
                concat!(
                    "a36269640766616374696f6ea26464617461a6696d6f64756c655f6964686d2e726563697065",
                    "697265636970655f6964667265636970656a666163746f72795f696467666163746f72796f64",
                    "6573697265645f62617463686573017264657465726d696e69737469635f7365656407727265",
                    "717565737465725f6167656e745f6964656167656e74647479706578185363686564756c6552",
                    "6563697065576974684d6f64756c6577636f6d6d69747465645f7265636970655f6f72696769",
                    "6ea66a7375626d697373696f6ea7697265636970655f6964667265636970656a617574685f6e",
                    "6f6e6365016a666163746f72795f696467666163746f72796a7075626c69635f6b6579784061",
                    "6161616161616161616161616161616161616161616161616161616161616161616161616161",
                    "61616161616161616161616161616161616161616161616161727265717565737465725f6167",
                    "656e745f6964656167656e747276657269666965645f706c617965725f696466706c61796572",
                    "7819686f737465645f726567697374726174696f6e5f6e6f6e636566686f737465646b616374",
                    "696f6e5f726f6f74784063636363636363636363636363636363636363636363636363636363",
                    "6363636363636363636363636363636363636363636363636363636363636363636363637063",
                    "6f6d6d69747465645f6865696768740373616374696f6e5f7061796c6f61645f686173687840",
                    "6262626262626262626262626262626262626262626262626262626262626262626262626262",
                    "626262626262626262626262626262626262626262626262626273636f6e73656e7375735f61",
                    "6374696f6e5f696407781d636f6e73656e7375735f7375626d69747465725f706c617965725f",
                    "696466706c61796572",
                ),
            ),
        ];
        for (json, expected_hex) in cases {
            let expected: Value = serde_json::from_str(json).unwrap();
            let envelope: ActionEnvelope = serde_json::from_str(json).unwrap();
            let bytes = hex::decode(expected_hex).unwrap();
            assert_eq!(serde_json::to_value(&envelope).unwrap(), expected);
            assert_eq!(
                oasis7_wasm_abi::encode_canonical_cbor(&envelope).unwrap(),
                bytes
            );
            let roundtrip: ActionEnvelope = serde_cbor::from_slice(&bytes).unwrap();
            assert_eq!(roundtrip, envelope);
            if let Some(origin) = envelope.committed_recipe_origin.as_ref() {
                assert!(origin.matches_recipe("agent", "factory", "recipe"));
                assert!(!origin.matches_recipe("other", "factory", "recipe"));
                // Correlation and valid hash shape are not execution authority.
                assert!(envelope.governance_authorization.is_none());
            }
        }

        let mut explicit_null: Value = serde_json::from_str(cases[0].0).unwrap();
        explicit_null["governance_authorization"] = Value::Null;
        explicit_null["committed_recipe_origin"] = Value::Null;
        let normalized: ActionEnvelope = serde_json::from_value(explicit_null).unwrap();
        assert_eq!(
            serde_json::to_value(normalized).unwrap(),
            serde_json::from_str::<Value>(cases[0].0).unwrap()
        );
    }

    #[test]
    fn generated_action_kind_labels_match_all_92_variants() {
        const ALL_VARIANTS_JSON: &[u8] = include_bytes!(
            "../../../oasis7_agent_api/src/world_action/test_data/action_serde_legacy_v1/action-all-variants-v1.json"
        );
        const ROTATION_ORACLE_V2: &[u8] = include_bytes!(
            "../../../oasis7_agent_api/src/world_action/test_data/action_serde_v2_rotation.json"
        );

        let mut actions: Vec<Action> = serde_json::from_slice(ALL_VARIANTS_JSON).unwrap();
        let rotation: Value = serde_json::from_slice(ROTATION_ORACLE_V2).unwrap();
        for sample in rotation["samples"].as_array().unwrap() {
            let wire = sample["wire_json"].as_str().unwrap();
            actions.push(serde_json::from_str(wire).unwrap());
        }
        assert_eq!(actions.len(), 92);
        assert_eq!(
            super::generated_action_kind_labels::ACTION_KIND_LABELS.len(),
            92
        );

        let mut seen = std::collections::BTreeSet::new();
        for action in &actions {
            let expected = super::action_kind_label(action);
            let generated =
                super::generated_action_kind_labels::action_kind_label_generated(action);
            assert_eq!(generated, expected);
            assert!(seen.insert(generated), "duplicate action label: {generated}");
        }
        assert_eq!(seen.len(), 92);
    }
}
