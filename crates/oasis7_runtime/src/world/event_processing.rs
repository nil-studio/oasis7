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

#[allow(unused_imports)]
pub(crate) use oasis7_runtime_paged_domain_steps::domains::institutions::constants::{
    GOVERNANCE_MAX_PASS_THRESHOLD_BPS, GOVERNANCE_MAX_VOTING_WINDOW_TICKS,
    GOVERNANCE_MIN_PASS_THRESHOLD_BPS, GOVERNANCE_MIN_VOTING_WINDOW_TICKS,
    WAR_MAX_ALLIANCE_MEMBERS, WAR_MAX_INTENSITY, WAR_MIN_ALLIANCE_MEMBERS, canonical_alliance_id,
    war_mobilization_costs,
};
pub(crate) const MAIN_TOKEN_POLICY_UPDATE_DELAY_EPOCHS: u64 = 2;

mod action_to_event_core;
pub(in crate::world) use action_to_event_core::evaluate_restricted;
pub(super) use action_to_event_core::{RegistrationPlan, registration_plan};
pub(crate) mod action_to_event_economy;
mod action_to_event_gameplay;
mod action_to_event_gameplay_meta;
mod action_to_event_policy_contract;
#[allow(unused_imports)]
pub(crate) use oasis7_runtime_kernel::world::action_to_event_policy_contract_rejection;
pub(super) mod collect_data_command;
mod core_policy_root;
mod main_token;
pub(crate) use main_token::evaluate_monetary;
pub(crate) use main_token::main_token_endogenous;
#[cfg(all(test, feature = "test_tier_full"))]
pub(crate) use main_token::main_token_endogenous::evaluate_endogenous_fee_settlement;
pub(super) mod prepared_governance_events;
pub(crate) mod publication;

use publication::PreparedEventStateDelta;

#[path = "event_replay.rs"]
mod replay;
pub(super) use replay::{
    CompletionJson, ReplayEventControl, ReplayGrant, capability_context_completion_matches,
};

pub(crate) use oasis7_runtime_paged_domain_steps::economy_emit::RecipeResourceRead;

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
        war_mobilization_costs(intensity)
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
}

mod power_and_event_apply;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "action_preview_tests.rs"]
mod action_preview_tests;
