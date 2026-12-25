pub(in crate::world) const SERVICE_ADMISSION_REQUIRED: &str =
    "world-service intent requires canonical driver admission";

pub(in crate::world) fn industrial_registration_rejection(
    action: &crate::Action,
) -> Option<&'static str> {
    match action {
        crate::Action::RegisterAgent { agent_id, .. } if agent_id.starts_with("industrial:") => {
            Some("industrial_identity_requires_delivery")
        }
        _ => None,
    }
}

use super::super::capability_authorization::CapabilityInvocationContext;
use super::super::{
    Action, ActionEnvelope, ActionId, CausedBy, DomainEvent, EpochSettlementReport,
    GovernanceEvent, GovernanceIdentityPenaltyRecord, GovernanceIdentityProfileState,
    MainTokenConfig, MainTokenFeeKind, MainTokenGenesisAllocationBucketState,
    MainTokenGenesisAllocationPlan, MainTokenNodePointsBridgeDistribution, MaterialLedgerId,
    MaterialStack, NodeRewardMintRecord, NodeSettlement, ProposalId, ProposalStatus, RejectReason,
    TickConsensusRecord, WorldError, WorldEvent, WorldEventBody, WorldEventId, WorldTime,
    main_token_bucket_unlocked_amount, parse_main_token_treasury_recipient, util::hash_json,
};
use super::World;
use super::body::{
    PreparedBodyAttributesUpdate, evaluate_expand_body_interface, validate_body_kernel_view,
};
use super::logistics::{MATERIAL_TRANSFER_MAX_DISTANCE_KM, material_transit_loss_bps_for_kind};
use crate::main_token::{
    MAIN_TOKEN_BPS_DENOMINATOR, MAIN_TOKEN_TREASURY_BUCKET_NODE_SERVICE_REWARD,
    main_token_account_id_from_node_public_key, validate_main_token_config_bounds,
};
pub(in crate::world) use action_to_event_economy::product_validation_result::{
    ProductReject, ProductResult,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_geometry::space_distance_cm;
use std::collections::BTreeSet;

pub(crate) const GOVERNANCE_MIN_VOTING_WINDOW_TICKS: u64 = 1;
pub(crate) const GOVERNANCE_MAX_VOTING_WINDOW_TICKS: u64 = 1_440;
pub(crate) const GOVERNANCE_MIN_PASS_THRESHOLD_BPS: u16 = 5_000;
pub(crate) const GOVERNANCE_MAX_PASS_THRESHOLD_BPS: u16 = 10_000;
pub(crate) const WAR_MAX_INTENSITY: u32 = 10;
pub(crate) const WAR_MIN_ALLIANCE_MEMBERS: usize = 2;
pub(crate) const WAR_MAX_ALLIANCE_MEMBERS: usize = 16;
const WAR_DECLARE_BASE_ELECTRICITY_COST: i64 = 12;
const WAR_DECLARE_ELECTRICITY_COST_PER_INTENSITY: i64 = 4;
const WAR_DECLARE_BASE_DATA_COST: i64 = 8;
const WAR_DECLARE_DATA_COST_PER_INTENSITY: i64 = 3;

const MAIN_TOKEN_POLICY_UPDATE_DELAY_EPOCHS: u64 = 2;

pub(crate) fn canonical_alliance_id(id: &str) -> &str {
    id.trim()
}

#[cfg(test)]
#[test]
fn canonical_alliance_id_preserves_key_and_empty_semantics() {
    assert_eq!(
        canonical_alliance_id("  sample-alliance  "),
        "sample-alliance"
    );
    assert_eq!(canonical_alliance_id("sample-alliance"), "sample-alliance");
    assert_eq!(canonical_alliance_id(" "), "");
}

mod action_to_event_core;
pub(in crate::world) use action_to_event_core::evaluate_restricted;
pub(super) use action_to_event_core::{RegistrationPlan, registration_plan};
pub(crate) mod action_to_event_economy;
mod action_to_event_gameplay;
mod action_to_event_gameplay_meta;
mod action_to_event_policy_contract;
pub(crate) use oasis7_runtime_kernel::world::action_to_event_policy_contract_rejection;
pub(super) mod collect_data_command;
mod core_policy_root;
mod main_token;
pub(in crate::world) use main_token::evaluate_monetary;
pub(super) mod prepared_governance_events;
pub(crate) mod publication;

use publication::PreparedEventStateDelta;

#[path = "event_replay.rs"]
mod replay;
pub(super) use replay::{
    CompletionJson, ReplayEventControl, ReplayGrant, capability_context_completion_matches,
};

/// A preview changes only the named agent's resource reads, never the World.
#[derive(Clone, Copy)]
pub(crate) struct RecipeResourceRead<'a> {
    pub(crate) agent_id: &'a str,
    pub(crate) resources: &'a oasis7_domain_types::world_resource::ResourceStock,
}

impl World {
    // ---------------------------------------------------------------------
    // Internal helpers
    // ---------------------------------------------------------------------

    pub(crate) fn agent_alliance_id(&self, agent_id: &str) -> Option<&str> {
        self.state
            .alliances
            .iter()
            .find(|(_, alliance)| alliance.members.iter().any(|member| member == agent_id))
            .map(|(alliance_id, _)| alliance_id.as_str())
    }

    pub(crate) fn alliance_has_active_war(&self, alliance_id: &str) -> bool {
        self.state.wars.values().any(|war| {
            war.active
                && (war.aggressor_alliance_id == alliance_id
                    || war.defender_alliance_id == alliance_id)
        })
    }

    pub(crate) fn war_mobilization_costs(intensity: u32) -> (i64, i64) {
        let intensity = i64::from(intensity.max(1));
        let electricity = WAR_DECLARE_BASE_ELECTRICITY_COST
            .saturating_add(intensity.saturating_mul(WAR_DECLARE_ELECTRICITY_COST_PER_INTENSITY));
        let data = WAR_DECLARE_BASE_DATA_COST
            .saturating_add(intensity.saturating_mul(WAR_DECLARE_DATA_COST_PER_INTENSITY));
        (electricity, data)
    }

    /// A context remains pending until its nonce and accepted receipt form a
    /// complete durable lifecycle record.  Contexts are intentionally kept in
    /// the snapshot after completion for audit/replay binding, so their mere
    /// presence cannot be used as evidence of an interrupted command.
    fn capability_context_has_durable_completion(
        &self,
        context: &CapabilityInvocationContext,
    ) -> bool {
        let Some(encoded_grant) = self.capability_grants_v2.get(&context.grant_id) else {
            return false;
        };
        let Ok(grant) =
            serde_json::from_value::<oasis7_wasm_abi::CapabilityGrantV2>(encoded_grant.clone())
        else {
            return false;
        };
        let Ok(nonce_key) = super::capability_authorization_events::authorization_nonce_key(
            &grant,
            context.response_nonce.as_str(),
        ) else {
            return false;
        };
        let Some(nonce_record) = self.capability_nonce_records.get(&nonce_key) else {
            return false;
        };
        if nonce_record.state != "committed" {
            return false;
        }
        let Some(receipt_id) = nonce_record.committed_receipt_id.as_deref() else {
            return false;
        };
        let Some(receipt) = self.capability_authorization_receipts.get(receipt_id) else {
            return false;
        };
        let Ok(subject) = serde_json::to_value(&context.subject) else {
            return false;
        };
        let Ok(presenter) = serde_json::to_value(&context.presenter) else {
            return false;
        };
        let Ok(audience) = serde_json::to_value(&context.audience) else {
            return false;
        };
        capability_context_completion_matches(
            context,
            nonce_record,
            receipt,
            &nonce_key,
            CompletionJson {
                subject: &subject,
                presenter: &presenter,
                audience: &audience,
            },
        )
    }

    pub(crate) fn action_to_event(
        &self,
        envelope: &ActionEnvelope,
    ) -> Result<WorldEventBody, WorldError> {
        self.action_to_event_with_recipe_resources(envelope, None, false)
    }

    pub(super) fn action_to_event_with_module_provenance(
        &self,
        envelope: &ActionEnvelope,
        from_module_resolution: bool,
    ) -> Result<WorldEventBody, WorldError> {
        self.action_to_event_with_recipe_resources(envelope, None, from_module_resolution)
    }

    fn action_to_event_with_recipe_resources(
        &self,
        envelope: &ActionEnvelope,
        recipe_resources: Option<RecipeResourceRead<'_>>,
        from_module_resolution: bool,
    ) -> Result<WorldEventBody, WorldError> {
        self.validate_governance_action_authorization(envelope)?;
        // Recheck even for originals queued before a handover.
        let admission = crate::service_admission::participant_write::check_unversioned_action(
            self,
            &envelope.action,
        );
        self.evaluate_admitted_action(
            envelope,
            recipe_resources,
            from_module_resolution,
            admission,
        )
    }

    /// Read only. The caller must independently authorize disclosure and
    /// present the proposed terms before asking for a separate confirmation.
    pub fn quote_participant_production(
        &self,
        proof: &oasis7_world_state::service_admission::participant_control::proof::ProductionProofV1,
    ) -> Result<(WorldEventBody, [u8; 32]), String> {
        self.verify_capability_authorization_root()
            .map_err(|e| format!("{e:?}"))?;
        crate::service_admission::participant_handover::production::quote(self, proof)
    }

    /// Private preview only, never a standalone recipe submission or quota debit.
    pub fn preview_participant_production(
        &self,
        proof: &oasis7_world_state::service_admission::participant_control::proof::ProductionProofV1,
    ) -> Result<crate::service_admission::participant_handover::production::ProductionPreview, String>
    {
        self.verify_capability_authorization_root()
            .map_err(|e| format!("{e:?}"))?;
        crate::service_admission::participant_handover::production::preview(self, proof)
    }

    /// An opaque permit carries both the immutable parent and its one
    /// authorized manual recipe. It cannot accompany a caller-supplied action.
    pub(crate) fn preview_verified_recipe(
        permit: crate::service_admission::participant_handover::production::VerifiedRecipe<'_>,
    ) -> Result<WorldEventBody, WorldError> {
        let (world, action) = permit.into_parts();
        let mut next_id = world.next_action_id;
        let mut era = world.next_action_id_era;
        let envelope = ActionEnvelope {
            id: Self::allocate_rolling_sequence_id(&mut next_id, &mut era),
            action,
            governance_authorization: None,
            committed_recipe_origin: None,
        };
        world.validate_governance_action_authorization(&envelope)?;
        world.evaluate_admitted_action(&envelope, None, false, Ok(()))
    }

    fn evaluate_admitted_action(
        &self,
        envelope: &ActionEnvelope,
        recipe_resources: Option<RecipeResourceRead<'_>>,
        from_module_resolution: bool,
        admission: Result<(), &'static str>,
    ) -> Result<WorldEventBody, WorldError> {
        let action_id = envelope.id;
        let admission = admission
            .map_err(str::to_owned)
            .and_then(|()| self.safe_alternative_action_guard(envelope));
        if let Err(reason) = admission {
            return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![reason],
                },
            }));
        }
        if let Err(error) = self.delegation_action_admission(&envelope.action) {
            return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("{error:?}")],
                },
            }));
        }
        if let Action::DeclareWar {
            aggressor_alliance_id,
            defender_alliance_id,
            ..
        } = &envelope.action
            && (self
                .state
                .organization_risk_frozen(canonical_alliance_id(aggressor_alliance_id))
                || self
                    .state
                    .organization_risk_frozen(canonical_alliance_id(defender_alliance_id)))
        {
            return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["organization_dissolution_risk_frozen".into()],
                },
            }));
        }
        let organization = match &envelope.action {
            Action::DissolveAlliance { alliance_id, .. }
            | Action::JoinAlliance { alliance_id, .. }
            | Action::LeaveAlliance { alliance_id, .. } => Some(canonical_alliance_id(alliance_id)),
            _ => None,
        };
        if organization.is_some_and(|id| {
            self.state.organization_alliance_action_protected(
                id,
                matches!(&envelope.action, Action::DissolveAlliance { .. }),
            )
        }) {
            return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["organization_estate_requires_case_disposition".into()],
                },
            }));
        }
        let reserved_factory = match &envelope.action {
            Action::ScheduleRecipe { factory_id, .. }
            | Action::ScheduleRecipeWithModule { factory_id, .. }
            | Action::RecycleFactory { factory_id, .. } => Some(factory_id),
            _ => None,
        };
        if reserved_factory.is_some_and(|id| {
            let reserved =
                crate::world_rules::manufacturing_reserved_slots(&self.state, id) as usize;
            let jobs = self
                .state
                .pending_recipe_jobs
                .values()
                .filter(|j| &j.factory_id == id)
                .count();
            reserved > 0
                && (matches!(&envelope.action, Action::RecycleFactory { .. })
                    || self.state.factories.get(id).is_none_or(|f| {
                        jobs + reserved
                            >= self.state.effective_factory_concurrent_job_slots_for_base(
                                id,
                                f.spec.recipe_slots,
                            ) as usize
                    }))
        }) {
            return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["factory_capacity_reserved_by_agent_order".into()],
                },
            }));
        }
        if let Some(reason) = industrial_registration_rejection(&envelope.action) {
            return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![reason.into()],
                },
            }));
        }
        if let Action::ScheduleEssentialRecipe {
            requester_agent_id,
            factory_id,
            recipe_id,
            batches,
            obligation_id,
        } = &envelope.action
        {
            let prepare = || -> Result<WorldEventBody, WorldError> {
                let plan = crate::builtin_or_progression_recipe_plan(recipe_id, *batches)
                    .ok_or_else(|| crate::world_rules::invalid("unsupported_essential_recipe"))?;
                let rules = self
                    .state
                    .world_rules
                    .as_ref()
                    .ok_or_else(|| crate::world_rules::invalid("resource_blocked"))?;
                if self.world_rule_binding().is_none()
                    || self.world_rule_binding() != rules.emergency_supply.world_id
                {
                    return Err(crate::world_rules::invalid(
                        "emergency_supply_world_binding_mismatch",
                    ));
                }
                rules.emergency_supply.prepare_consumption_for_world(
                    &self.state,
                    requester_agent_id,
                    obligation_id,
                    recipe_id,
                    self.state.time,
                    plan.power_required,
                )?;
                let agent = self
                    .state
                    .agents
                    .get(requester_agent_id)
                    .ok_or_else(|| crate::world_rules::invalid("actor_not_found"))?;
                let mut resources = agent.state.resources.clone();
                let available =
                    resources.get(oasis7_agent_api::world_action::ResourceKind::Electricity);
                resources
                    .set(
                        oasis7_agent_api::world_action::ResourceKind::Electricity,
                        available.max(plan.power_required),
                    )
                    .map_err(|_| crate::world_rules::invalid("power_preview_invalid"))?;
                let mut body = self.action_to_event_with_recipe_resources(
                    &ActionEnvelope {
                        id: action_id,
                        action: Action::ScheduleRecipe {
                            requester_agent_id: requester_agent_id.clone(),
                            factory_id: factory_id.clone(),
                            recipe_id: recipe_id.clone(),
                            plan,
                            logistics_route_ids: vec![],
                            logistics_path_ids: vec![],
                        },
                        governance_authorization: None,
                        committed_recipe_origin: envelope.committed_recipe_origin.clone(),
                    },
                    Some(RecipeResourceRead {
                        agent_id: requester_agent_id,
                        resources: &resources,
                    }),
                    false,
                )?;
                if let WorldEventBody::Domain(DomainEvent::RecipeStarted {
                    emergency_power_obligation,
                    ..
                }) = &mut body
                {
                    *emergency_power_obligation = Some(obligation_id.clone());
                }
                Ok(body)
            };
            return Ok(match prepare() {
                Ok(body) => body,
                Err(error) => WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!("{error:?}")],
                    },
                }),
            });
        }
        match &envelope.action {
            Action::ScheduleEssentialRecipe { .. } => {
                unreachable!("essential scheduling handled above")
            }
            Action::WorldRule {
                actor_id,
                request_id,
                command,
            } => {
                let event = DomainEvent::WorldRuleCommitted {
                    action_id,
                    actor_id: actor_id.clone(),
                    request_id: request_id.clone(),
                    command: command.clone(),
                    governance_epoch: self.current_governance_epoch(),
                    world_binding: self.world_rule_binding(),
                };
                match self
                    .prepare_world_rule_event(&event, self.state.time)
                    .and_then(|prepared| {
                        self.validate_world_rule_current_actor(&event)?;
                        self.validate_manufactured_identity_acquisition(&event)?;
                        Ok(prepared)
                    }) {
                    Ok(_) => Ok(WorldEventBody::Domain(event)),
                    Err(error) => Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!("{error:?}")],
                        },
                    })),
                }
            }
            Action::WorldServiceIntent { .. } => Err(WorldError::DistributedValidationFailed {
                reason: SERVICE_ADMISSION_REQUIRED.into(),
            }),
            Action::RegisterAgent { .. }
            | Action::MoveAgent { .. }
            | Action::QueryObservation { .. }
            | Action::EmitObservation { .. }
            | Action::BodyAction { .. }
            | Action::EmitBodyAttributes { .. }
            | Action::ExpandBodyInterface { .. }
            | Action::DeployModuleArtifact { .. }
            | Action::CompileModuleArtifactFromSource { .. }
            | Action::InstallModuleFromArtifact { .. }
            | Action::InstallModuleFromArtifactWithFinality { .. }
            | Action::InstallModuleToTargetFromArtifact { .. }
            | Action::InstallModuleToTargetFromArtifactWithFinality { .. }
            | Action::UpgradeModuleFromArtifact { .. }
            | Action::UpgradeModuleFromArtifactWithFinality { .. }
            | Action::RollbackModuleInstance { .. }
            | Action::RollbackModuleInstanceWithFinality { .. }
            | Action::ModuleReleaseSubmit { .. }
            | Action::ModuleReleaseShadow { .. }
            | Action::ModuleReleaseApproveRole { .. }
            | Action::ModuleReleaseBindRoles { .. }
            | Action::ModuleReleaseSubmitAttestation { .. }
            | Action::ModuleReleaseReject { .. }
            | Action::ModuleReleaseApply { .. }
            | Action::ModuleReleaseApplyWithFinality { .. }
            | Action::ListModuleArtifactForSale { .. }
            | Action::BuyModuleArtifact { .. }
            | Action::DelistModuleArtifact { .. }
            | Action::DestroyModuleArtifact { .. }
            | Action::PlaceModuleArtifactBid { .. }
            | Action::CancelModuleArtifactBid { .. }
            | Action::TransferResource { .. }
            | Action::RedeemPower { .. }
            | Action::RedeemPowerSigned { .. }
            | Action::ApplyNodePointsSettlementSigned { .. }
            | Action::InitializeMainTokenGenesis { .. }
            | Action::ClaimMainTokenVesting { .. }
            | Action::TransferMainToken { .. }
            | Action::FundMainTokenTreasury { .. }
            | Action::ApplyMainTokenEpochIssuance { .. }
            | Action::SettleMainTokenFee { .. }
            | Action::UpdateMainTokenPolicy { .. }
            | Action::DistributeMainTokenTreasury { .. }
            | Action::TopUpRestrictedStarterClaimLiveopsPool { .. }
            | Action::IssueRestrictedStarterClaimGrant { .. }
            | Action::RevokeRestrictedStarterClaimGrant { .. }
            | Action::RegisterLogisticsRoute { .. }
            | Action::SetLogisticsRouteAvailability { .. }
            | Action::TransferMaterial { .. } => {
                self.action_to_event_core(action_id, &envelope.action)
            }
            Action::FormAlliance { .. }
            | Action::JoinAlliance { .. }
            | Action::LeaveAlliance { .. }
            | Action::DissolveAlliance { .. }
            | Action::DeclareWar { .. }
            | Action::OpenGovernanceProposal { .. }
            | Action::CastGovernanceVote { .. }
            | Action::ResolveCrisis { .. }
            | Action::GrantMetaProgress { .. } => {
                self.action_to_event_gameplay(action_id, &envelope.action)
            }
            Action::ClaimAgent { .. } => {
                let body = self.action_to_event_gameplay(action_id, &envelope.action)?;
                if let WorldEventBody::Domain(event) = &body
                    && let Err(error) = self.validate_manufactured_identity_acquisition(event)
                {
                    return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied {
                            notes: vec![format!("{error:?}")],
                        },
                    }));
                }
                Ok(body)
            }
            Action::ClaimStarterOc { .. } | Action::ReleaseAgentClaim { .. } => {
                self.action_to_event_gameplay(action_id, &envelope.action)
            }
            Action::UpdateGameplayPolicy { .. }
            | Action::UpdateRestrictedStarterClaimAdminRegistry { .. }
            | Action::SubmitGovernanceValidatorAdmission { .. }
            | Action::ApproveGovernanceValidatorAdmission { .. }
            | Action::ActivateGovernanceValidatorAdmission { .. }
            | Action::RevokeGovernanceValidatorAdmission { .. }
            | Action::RotateGovernanceValidatorFinalityKeyV1 { .. }
            | Action::RotateGovernanceBootstrapFinalityKeyV1 { .. }
            | Action::OpenEconomicContract { .. }
            | Action::AcceptEconomicContract { .. }
            | Action::SettleEconomicContract { .. } => self.action_to_event_policy_contract(
                action_id,
                &envelope.action,
                envelope.governance_authorization.as_ref(),
            ),
            Action::EmitResourceTransfer { .. }
            | Action::CollectData { .. }
            | Action::CollectDataAuthenticated { .. }
            | Action::GrantDataAccess { .. }
            | Action::RevokeDataAccess { .. }
            | Action::BuildFactory { .. }
            | Action::BuildFactoryWithModule { .. }
            | Action::MaintainFactory { .. }
            | Action::RecycleFactory { .. }
            | Action::ScheduleRecipe { .. }
            | Action::PauseFactoryProduction { .. }
            | Action::ScheduleRecipeWithModule { .. }
            | Action::ValidateProduct { .. }
            | Action::ValidateProductWithModule { .. }
            | Action::GovernMaterialProfile { .. }
            | Action::GovernProductProfile { .. }
            | Action::GovernRecipeProfile { .. }
            | Action::GovernFactoryProfile { .. } => {
                let mut body = self.action_to_event_economy_with_origin(
                    action_id,
                    &envelope.action,
                    recipe_resources,
                    from_module_resolution,
                )?;
                if let WorldEventBody::Domain(DomainEvent::RecipeStarted {
                    committed_recipe_origin,
                    ..
                }) = &mut body
                {
                    *committed_recipe_origin = envelope.committed_recipe_origin.clone();
                }
                Ok(body)
            }
        }
    }

    fn evaluate_redeem_power_action(
        &self,
        node_id: &str,
        target_agent_id: &str,
        redeem_credits: u64,
        nonce: u64,
        signed: Option<(&str, &str)>,
    ) -> DomainEvent {
        let read = oasis7_world_state::world::power_redemption_publication::PowerRead {
            state: &self.state,
            balance: self.state.node_asset_balances.get(node_id),
            reserve: &self.state.protocol_power_reserve,
            last_nonce: self.state.node_redeem_nonces.get(node_id),
            electricity: self
                .state
                .agents
                .get(target_agent_id)
                .map(|a| a.state.resources.get(ResourceKind::Electricity)),
        };
        self.decide_power(
            &read,
            node_id,
            target_agent_id,
            redeem_credits,
            nonce,
            signed,
        )
    }
    pub(in crate::world) fn decide_power(
        &self,
        read: &oasis7_world_state::world::power_redemption_publication::PowerRead<'_>,
        node_id: &str,
        target_agent_id: &str,
        redeem_credits: u64,
        nonce: u64,
        signed: Option<(&str, &str)>,
    ) -> DomainEvent {
        if self
            .state
            .reward_signature_governance_policy
            .require_redeem_signature
            && signed.is_none()
        {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                "redeem signature is required by governance policy".to_string(),
            );
        }
        if let Some((signer_node_id, signature)) = signed {
            if signer_node_id.trim().is_empty() {
                return self.power_redeem_rejected(
                    node_id,
                    target_agent_id,
                    redeem_credits,
                    nonce,
                    "signer_node_id cannot be empty".to_string(),
                );
            }
            if signature.trim().is_empty() {
                return self.power_redeem_rejected(
                    node_id,
                    target_agent_id,
                    redeem_credits,
                    nonce,
                    "redeem signature cannot be empty".to_string(),
                );
            }
            if self
                .state
                .reward_signature_governance_policy
                .require_redeem_signer_match_node_id
                && signer_node_id != node_id
            {
                return self.power_redeem_rejected(
                    node_id,
                    target_agent_id,
                    redeem_credits,
                    nonce,
                    format!(
                        "redeem signer_node_id must match node_id by governance policy: signer={} node={}",
                        signer_node_id, node_id
                    ),
                );
            }
            if let Err(reason) = self.verify_redeem_power_signature(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                signer_node_id,
                signature,
            ) {
                return self.power_redeem_rejected(
                    node_id,
                    target_agent_id,
                    redeem_credits,
                    nonce,
                    format!("redeem signature verification failed: {reason}"),
                );
            }
        }

        if node_id.trim().is_empty() {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                "node_id cannot be empty".to_string(),
            );
        }
        if !self.state.node_identity_bindings.contains_key(node_id) {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                format!("node identity not bound: {node_id}"),
            );
        }
        if read.electricity.is_none() {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                format!("target agent not found: {target_agent_id}"),
            );
        }
        if redeem_credits == 0 {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                "redeem_credits must be > 0".to_string(),
            );
        }
        if nonce == 0 {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                "nonce must be > 0".to_string(),
            );
        }
        if let Some(last_nonce) = read.last_nonce
            && nonce <= *last_nonce
        {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                format!(
                    "nonce replay detected: nonce={} last_nonce={}",
                    nonce, last_nonce
                ),
            );
        }
        let credits_per_power_unit = self.state.reward_asset_config.credits_per_power_unit;
        if credits_per_power_unit == 0 {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                "credits_per_power_unit must be positive".to_string(),
            );
        }
        let granted_power_units_u64 = redeem_credits / credits_per_power_unit;
        if granted_power_units_u64 == 0 {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                format!(
                    "redeem credits below minimum conversion: credits={} per_unit={}",
                    redeem_credits, credits_per_power_unit
                ),
            );
        }
        if granted_power_units_u64 > i64::MAX as u64 {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                "granted power units overflow".to_string(),
            );
        }
        let granted_power_units = granted_power_units_u64 as i64;
        let min_redeem_power_unit = self.state.reward_asset_config.min_redeem_power_unit;
        if min_redeem_power_unit <= 0 {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                "min_redeem_power_unit must be positive".to_string(),
            );
        }
        if granted_power_units < min_redeem_power_unit {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                format!(
                    "granted power below minimum unit: granted={} min={}",
                    granted_power_units, min_redeem_power_unit
                ),
            );
        }
        let max_redeem_power_per_epoch = self.state.reward_asset_config.max_redeem_power_per_epoch;
        if max_redeem_power_per_epoch <= 0 {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                "max_redeem_power_per_epoch must be positive".to_string(),
            );
        }
        let next_redeemed = match read
            .reserve
            .redeemed_power_units
            .checked_add(granted_power_units)
        {
            Some(value) => value,
            None => {
                return self.power_redeem_rejected(
                    node_id,
                    target_agent_id,
                    redeem_credits,
                    nonce,
                    "redeemed_power_units overflow".to_string(),
                );
            }
        };
        if next_redeemed > max_redeem_power_per_epoch {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                format!(
                    "epoch redeem cap exceeded: next={} cap={}",
                    next_redeemed, max_redeem_power_per_epoch
                ),
            );
        }
        let available_credits = read.balance.map_or(0, |row| row.power_credit_balance);
        if available_credits < redeem_credits {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                format!(
                    "insufficient power credits: balance={} requested={}",
                    available_credits, redeem_credits
                ),
            );
        }
        if read.reserve.available_power_units < granted_power_units {
            return self.power_redeem_rejected(
                node_id,
                target_agent_id,
                redeem_credits,
                nonce,
                format!(
                    "insufficient protocol power reserve: available={} requested={}",
                    read.reserve.available_power_units, granted_power_units
                ),
            );
        }

        DomainEvent::PowerRedeemed {
            node_id: node_id.to_string(),
            target_agent_id: target_agent_id.to_string(),
            burned_credits: redeem_credits,
            granted_power_units,
            reserve_remaining: read.reserve.available_power_units - granted_power_units,
            nonce,
        }
    }

    fn power_redeem_rejected(
        &self,
        node_id: &str,
        target_agent_id: &str,
        redeem_credits: u64,
        nonce: u64,
        reason: String,
    ) -> DomainEvent {
        DomainEvent::PowerRedeemRejected {
            node_id: node_id.to_string(),
            target_agent_id: target_agent_id.to_string(),
            redeem_credits,
            nonce,
            reason,
        }
    }

    pub(super) fn apply_event_body_at(
        &mut self,
        body: &WorldEventBody,
        time: WorldTime,
        envelope_event_seq: Option<WorldEventId>,
    ) -> Result<(), WorldError> {
        self.apply_event_body_at_with_prepared_body(body, time, envelope_event_seq, None)
    }

    fn apply_event_body_at_with_prepared_body(
        &mut self,
        body: &WorldEventBody,
        time: WorldTime,
        envelope_event_seq: Option<WorldEventId>,
        prepared_body: Option<&PreparedBodyAttributesUpdate>,
    ) -> Result<(), WorldError> {
        match body {
            WorldEventBody::Domain(event) => {
                let committed_receipt_event_id =
                    self.validate_agent_intent_receipt_reference(event, envelope_event_seq)?;
                if let DomainEvent::ModuleTickScheduleUpdated {
                    instance_id,
                    next_tick,
                } = event
                {
                    self.apply_module_tick_schedule_update(instance_id, *next_tick);
                    self.state.time = time;
                    return Ok(());
                }
                if matches!(
                    event,
                    DomainEvent::ModuleInstalled { .. }
                        | DomainEvent::ModuleUpgraded { .. }
                        | DomainEvent::ModuleRollbackApplied { .. }
                ) {
                    let prepared = self.state.prepare_module_instance_event_with_registry(
                        event,
                        time,
                        Some(&self.module_registry),
                    )?;
                    let schedule = self.prepare_module_instance_schedule(event, time)?;
                    prepared.install_infallible(&mut self.state);
                    self.install_prepared_module_instance_schedule(schedule);
                    self.state.route_domain_event(event);
                    self.state.time = time;
                    return Ok(());
                }
                if let Some(prepared) = prepared_body {
                    if !prepared.matches_event(event) {
                        return Err(WorldError::ResourceBalanceInvalid {
                            reason: "prepared body delta does not match body event".to_string(),
                        });
                    }
                    prepared.clone().install(self)?;
                } else if matches!(event, DomainEvent::WorldRuleCommitted { .. }) {
                    self.prepare_world_rule_event(event, time)?
                        .install(&mut self.state);
                } else {
                    self.state.apply_domain_event_at(
                        event,
                        time,
                        envelope_event_seq,
                        committed_receipt_event_id,
                    )?;
                }
                self.state.route_domain_event(event);
            }
            WorldEventBody::EffectQueued(intent) => {
                self.push_pending_effect_bounded(intent.clone())?;
            }
            WorldEventBody::ReceiptAppended(receipt) => {
                let identity_key = self.effect_receipt_key(receipt)?;
                if !self.remove_control_effect_hot(&identity_key) {
                    return Err(WorldError::ReceiptUnknownIntent {
                        intent_id: receipt.intent_id.clone(),
                    });
                }
            }
            WorldEventBody::CapabilityAuthorization(event) => {
                self.apply_capability_authorization_event(event, time)?;
            }
            WorldEventBody::PolicyDecisionRecorded(_) => {}
            WorldEventBody::RuleDecisionRecorded(_) => {}
            WorldEventBody::ActionOverridden(_) => {}
            WorldEventBody::Governance(event) => {
                self.apply_governance_event(event)?;
            }
            WorldEventBody::ModuleEvent(event) => {
                self.apply_module_event(event, time)?;
            }
            WorldEventBody::ModuleCallFailed(_) => {}
            WorldEventBody::ModuleEmitted(event) => {
                self.state.apply_module_visual_event_at(event, time)?;
            }
            WorldEventBody::ModuleStateUpdated(update) => {
                self.state
                    .module_states
                    .insert(update.module_id.clone(), update.state.clone());
            }
            WorldEventBody::ModuleRuntimeCharged(charge) => {
                self.apply_module_runtime_charge_event(charge, time)?;
            }
            WorldEventBody::SnapshotCreated(_) => {}
            WorldEventBody::ManifestUpdated(update) => {
                self.manifest = update.manifest.clone();
                self.active_rule_binding = None;
            }
            WorldEventBody::RollbackApplied(_) => {}
            WorldEventBody::ProductValidationDeliveryCursorUpdated(cursor) => {
                self.state
                    .product_validation_delivery_cursor
                    .advance_to(cursor.event_id_era, cursor.routed_through_event_id);
            }
        }
        self.state.time = time;
        Ok(())
    }

    pub(crate) fn validate_agent_intent_receipt_reference(
        &self,
        event: &DomainEvent,
        envelope_event_seq: Option<WorldEventId>,
    ) -> Result<Option<WorldEventId>, WorldError> {
        let DomainEvent::AgentIntentTransitioned { intent } = event else {
            return Ok(None);
        };
        if intent.status != "completed" {
            return Ok(None);
        }
        let receipt_event_id = intent
            .receipt_ref
            .as_deref()
            .and_then(|value| value.strip_prefix("world-event:"))
            .and_then(|value| value.parse::<WorldEventId>().ok())
            .filter(|event_id| *event_id > 0)
            .ok_or_else(|| WorldError::ResourceBalanceInvalid {
                reason: "completed AgentIntentV2 requires a world-event receipt reference"
                    .to_string(),
            })?;
        if intent
            .world_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .is_none()
            || intent.reorg_epoch.is_none()
        {
            return Err(WorldError::ResourceBalanceInvalid {
                reason:
                    "completed AgentIntentV2 requires world_id and reorg_epoch authority context"
                        .to_string(),
            });
        }
        let Some(envelope_event_seq) = envelope_event_seq else {
            // The state reducer will fail closed without the witness. Keep
            // this validator side-effect free for any non-journal caller.
            return Ok(None);
        };
        if receipt_event_id >= envelope_event_seq {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "completed AgentIntentV2 receipt {} must precede transition event {}",
                    receipt_event_id, envelope_event_seq
                ),
            });
        }
        let expected_effect_intent_id = intent.effect_intent_id.as_deref().ok_or_else(|| {
            WorldError::ResourceBalanceInvalid {
                reason: "completed AgentIntentV2 requires a bound effect_intent_id".to_string(),
            }
        })?;
        let committed = self.journal.events.iter().find(|event| {
            event.id == receipt_event_id
                && matches!(
                    &event.body,
                    WorldEventBody::ReceiptAppended(receipt)
                        if receipt.identity_key() == expected_effect_intent_id
                            && !receipt.status.trim().is_empty()
                )
        });
        let Some(committed) = committed else {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "completed AgentIntentV2 receipt {} is not committed for effect intent {}",
                    receipt_event_id, expected_effect_intent_id
                ),
            });
        };
        if committed.time < intent.logical_time {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "completed AgentIntentV2 receipt {} precedes intent logical time {}",
                    receipt_event_id, intent.logical_time
                ),
            });
        }
        Ok(Some(receipt_event_id))
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "action_preview_tests.rs"]
mod action_preview_tests;
