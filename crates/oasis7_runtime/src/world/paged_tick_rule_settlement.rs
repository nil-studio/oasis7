//! Original Rule result and fee order at the private ordinary Tick FIFO.
use super::{
    FrontData, PublishedActionResult, TickFrame, action_outcome::PreparedActionOutcome,
    actor_dispatch::PreparedActorBody, rule_frame::TickRulePrefix,
};
use crate::world::capability_authorization_command_stage::rule_phase::{
    PaidRuleOutcome, RulePhaseFailure,
};
use crate::world::{
    capability_authorization_command_stage::{RawCommandWorker, event_route::EventRouteFailure},
    paged_actions::PagedActionError,
};
use crate::{Action, ActionEnvelope, RuleVerdict};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_formal_protocol::{
    incremental_execution::PreparedGuard,
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::{ControlPageError, OwnedTickEnvelope};
use std::collections::BTreeMap;

pub(super) struct SettledRuleAction<'front> {
    front: &'front FrontData,
    guard: PreparedGuard,
    final_action: Option<OwnedTickEnvelope>,
    from_module_resolution: bool,
    movement: Option<PreparedActorBody<'front>>,
    rejection: Option<PublishedActionResult>,
}

pub(super) struct RuleActionOrigin<'front> {
    front: &'front FrontData,
    guard: PreparedGuard,
    replacement: Option<OwnedTickEnvelope>,
}

enum SettledEventRoutes {
    // Hot handles module operations internally. PostAction receives no result.
    Handled,
    None,
    Original,
    Material(Option<usize>),
    Complete,
}

pub(super) struct PublishedSettledAction<'front> {
    origin: RuleActionOrigin<'front>,
    result: PublishedActionResult,
    routes: SettledEventRoutes,
    production: Option<(u16, crate::FactoryProductionStatus)>,
}

impl PublishedSettledAction<'_> {
    pub(super) fn result(&self) -> &PublishedActionResult {
        &self.result
    }

    pub(super) fn route_before_post_action(&self) -> bool {
        matches!(
            self.routes,
            SettledEventRoutes::Original | SettledEventRoutes::Material(_)
        )
    }

    #[cfg(test)]
    pub(super) fn has_replacement(&self) -> bool {
        self.origin.replacement.is_some()
    }
}

impl<'front> SettledRuleAction<'front> {
    pub(super) fn is_from_module_resolution(&self) -> bool {
        self.from_module_resolution
    }

    pub(super) fn into_origin(self) -> RuleActionOrigin<'front> {
        RuleActionOrigin {
            front: self.front,
            guard: self.guard,
            replacement: self.final_action,
        }
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn admitted_rule_action<'action>(
        &self,
        front: &'action FrontData,
        settled: &'action SettledRuleAction<'_>,
    ) -> Result<&'action ActionEnvelope, PagedActionError> {
        self.qualify_settled_action(front, settled, false)
    }

    fn qualify_settled_action<'action>(
        &self,
        front: &'action FrontData,
        settled: &'action SettledRuleAction<'_>,
        include_rejected: bool,
    ) -> Result<&'action ActionEnvelope, PagedActionError> {
        self.qualify_rule_origin(
            front,
            settled.front,
            &settled.guard,
            settled.final_action.as_ref(),
            !include_rejected && settled.rejection.is_some(),
        )
    }

    fn qualify_rule_origin<'action>(
        &self,
        front: &'action FrontData,
        original: &FrontData,
        guard: &PreparedGuard,
        replacement: Option<&'action OwnedTickEnvelope>,
        rejected: bool,
    ) -> Result<&'action ActionEnvelope, PagedActionError> {
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(2, 0)?;
                    tx.validate_exact_transaction_identity(guard)?;
                    if !std::ptr::eq(original, front)
                        || rejected
                        || !front.original.uses_budget(ctx.memory_budget())
                        || replacement.is_some_and(|selected| {
                            !selected.uses_budget(ctx.memory_budget())
                                || selected.envelope().id != front.original.id
                        })
                    {
                        return Err(PagedActionError::Invalid("settled Rule action source"));
                    }
                    Ok(replacement.map_or(&*front.original, OwnedTickEnvelope::envelope))
                })
            })
        })
    }

    /// Publish the selected native result in this frame. Another producer
    /// receives the still-unspent Rule selection.
    // dark: #8600
    pub(super) fn dispatch_settled_action<'front>(
        &mut self,
        front: &'front FrontData,
        pending: &mut Option<SettledRuleAction<'front>>,
        maximum: usize,
    ) -> Result<Option<PublishedSettledAction<'front>>, PagedActionError> {
        let Some(mut settled) = pending.take() else {
            return self.contribute(|_| Err(PagedActionError::Invalid("spent Rule selection")));
        };
        if let Some(result) = settled.rejection.take() {
            self.qualify_settled_action(front, &settled, true)?;
            return Ok(Some(PublishedSettledAction {
                result,
                origin: settled.into_origin(),
                routes: SettledEventRoutes::None,
                production: None,
            }));
        }
        let selected = self.admitted_rule_action(front, &settled)?;
        let mut production = self.production_context(front)?;
        let mut routes = SettledEventRoutes::Original;
        let published = match &selected.action {
            // Rule overrides are applied after the module prologue. Match
            // action_to_event_economy without executing another guest.
            Action::BuildFactoryWithModule { .. }
            | Action::ScheduleRecipeWithModule { .. }
            | Action::ValidateProductWithModule { .. }
                if settled.final_action.is_some() =>
            {
                let note = match &selected.action {
                    Action::BuildFactoryWithModule { .. } => {
                        "build_factory_with_module requires module runtime"
                    }
                    Action::ScheduleRecipeWithModule { .. } => {
                        "schedule_recipe_with_module requires module runtime"
                    }
                    _ => "validate_product_with_module requires module runtime",
                };
                let event = self.contribute(|ctx| {
                    super::resource_transfer::denied(front.original.id, note, maximum, ctx)
                })?;
                let result = self.publish_industry_denial(front, event, maximum)?;
                Some((result, settled.into_origin()))
            }
            Action::MoveAgent { .. } => {
                let Some(prepared) = settled.movement.take() else {
                    return self.contribute(|_| {
                        Err(PagedActionError::Invalid("priced movement body missing"))
                    });
                };
                let result = self.publish_actor_action(front, prepared, maximum)?;
                Some((result, settled.into_origin()))
            }
            Action::BodyAction { kind, .. }
                if kind
                    == oasis7_agent_api::spatial_beacon::BODY_ACTION_KIND_SITE_ESCROW_BEACON_V1 =>
            {
                routes = SettledEventRoutes::None;
                self.publish_site_beacon_action(front, settled, maximum)?
            }
            Action::RegisterAgent { .. }
            | Action::QueryObservation { .. }
            | Action::EmitObservation { .. }
            | Action::BodyAction { .. }
            | Action::EmitBodyAttributes { .. }
            | Action::ExpandBodyInterface { .. } => {
                let Some(prepared) =
                    self.prepare_actor(front, settled.final_action.as_ref(), &[], maximum)?
                else {
                    return self.contribute(|_| {
                        Err(PagedActionError::Invalid("selected Actor body missing"))
                    });
                };
                let result = self.publish_actor_action(front, prepared, maximum)?;
                Some((result, settled.into_origin()))
            }
            // This terminal error belongs after Rule and its fees. Only the
            // canonical replicated driver may execute a service intent.
            Action::WorldServiceIntent { .. } => {
                return self.contribute(|ctx| {
                    super::governance::reject_ordinary(
                        crate::world::governance_authorization::GovernanceGateFailure::Ordinary(
                            crate::world::event_processing::SERVICE_ADMISSION_REQUIRED,
                        ),
                        maximum,
                        ctx,
                    )
                });
            }
            Action::WorldRule { command, .. }
                if super::organization_deposit_action::supported(command) =>
            {
                if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
                    self.publish_action_outcome(front, accepted, maximum)?;
                }
                self.ensure_tick_journal_stage()?;
                let body = self
                    .contribute_direct_estate_deposit(
                        front,
                        settled.final_action.as_ref(),
                        &[],
                        maximum,
                        |_, _| Ok(true),
                    )?
                    .ok_or(PagedActionError::Invalid("missing estate deposit body"))?;
                let stage = self.commands.stage.as_mut().expect("estate deposit stage");
                let index = stage.private_event_count();
                let cause = crate::CausedBy::Action(front.original.id);
                let meta = oasis7_world_state::control_page_cbor::TickEventMeta {
                    caused_by: Some(&cause),
                    ..stage.module_event_metadata()
                };
                let event = self.control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.wrap_tick_domain_event(meta, body, maximum)
                            .map_err(PagedActionError::from)
                    })
                })?;
                let id =
                    stage.append_indexed_rule_result(self.control, front.original.id, event)?;
                Some((PublishedActionResult { id, index }, settled.into_origin()))
            }
            Action::MaintainFactory { .. }
            | Action::RecycleFactory { .. }
            | Action::PauseFactoryProduction { .. } => self
                .publish_factory_service(front, settled, maximum)?
                .map(|published| published.into_parts()),
            Action::BuildFactory { .. } => self.publish_factory_build(front, settled, maximum)?,
            Action::ScheduleRecipe { .. } | Action::ScheduleEssentialRecipe { .. } => {
                self.publish_recipe_start(front, settled, maximum)?
            }
            Action::ValidateProduct { .. } => {
                self.publish_product_validation(front, settled, maximum)?
            }
            Action::CollectData { .. } | Action::CollectDataAuthenticated { .. } => {
                self.publish_collect_data(front, settled, maximum)?
            }
            Action::ClaimAgent { .. } => self.publish_claim_acquisition(front, settled, maximum)?,
            Action::ReleaseAgentClaim { .. } => {
                self.publish_claim_release(front, settled, maximum)?
            }
            Action::ClaimStarterOc { .. } => self.publish_starter_claim(front, settled, maximum)?,
            Action::GrantMetaProgress { .. } => {
                self.publish_meta_progress(front, settled, maximum)?
            }
            Action::DeclareWar { .. } => self.publish_war_declaration(front, settled, maximum)?,
            Action::JoinAlliance { .. }
            | Action::LeaveAlliance { .. }
            | Action::DissolveAlliance { .. }
            | Action::FormAlliance { .. } => {
                self.publish_alliance_action(front, settled, maximum)?
            }
            Action::GrantDataAccess { .. } | Action::RevokeDataAccess { .. } => {
                self.publish_data_permission(front, settled, maximum)?
            }
            Action::DeployModuleArtifact { .. }
            | Action::CompileModuleArtifactFromSource { .. } => {
                routes = SettledEventRoutes::Handled;
                self.publish_artifact(front, settled, maximum)?
            }
            Action::ModuleReleaseApply { .. }
            | Action::ModuleReleaseApplyWithFinality { .. }
            | Action::InstallModuleFromArtifact { .. }
            | Action::InstallModuleFromArtifactWithFinality { .. }
            | Action::InstallModuleToTargetFromArtifact { .. }
            | Action::InstallModuleToTargetFromArtifactWithFinality { .. }
            | Action::UpgradeModuleFromArtifact { .. }
            | Action::UpgradeModuleFromArtifactWithFinality { .. }
            | Action::RollbackModuleInstance { .. }
            | Action::RollbackModuleInstanceWithFinality { .. } => {
                routes = SettledEventRoutes::Handled;
                self.publish_lifecycle(front, settled, maximum)?
            }
            Action::ModuleReleaseSubmit { .. }
            | Action::ModuleReleaseSubmitAttestation { .. }
            | Action::ModuleReleaseApproveRole { .. }
            | Action::ModuleReleaseBindRoles { .. }
            | Action::ModuleReleaseShadow { .. }
            | Action::ModuleReleaseReject { .. } => {
                routes = SettledEventRoutes::Handled;
                self.publish_review(front, settled, maximum)?
            }
            Action::ListModuleArtifactForSale { .. }
            | Action::BuyModuleArtifact { .. }
            | Action::DelistModuleArtifact { .. }
            | Action::DestroyModuleArtifact { .. }
            | Action::PlaceModuleArtifactBid { .. }
            | Action::CancelModuleArtifactBid { .. } => {
                routes = SettledEventRoutes::Handled;
                self.publish_market(front, settled, maximum)?
            }
            Action::RedeemPower { .. }
            | Action::RedeemPowerSigned { .. }
            | Action::ApplyNodePointsSettlementSigned { .. } => {
                self.publish_reward(front, settled, maximum)?
            }
            Action::TopUpRestrictedStarterClaimLiveopsPool { .. }
            | Action::IssueRestrictedStarterClaimGrant { .. }
            | Action::RevokeRestrictedStarterClaimGrant { .. }
            | Action::UpdateRestrictedStarterClaimAdminRegistry { .. } => {
                self.publish_restricted(front, settled, maximum)?
            }
            Action::UpdateMainTokenPolicy { .. }
            | Action::DistributeMainTokenTreasury { .. }
            | Action::InitializeMainTokenGenesis { .. }
            | Action::ClaimMainTokenVesting { .. }
            | Action::TransferMainToken { .. }
            | Action::FundMainTokenTreasury { .. }
            | Action::ApplyMainTokenEpochIssuance { .. }
            | Action::SettleMainTokenFee { .. } => {
                self.publish_monetary(front, settled, maximum)?
            }
            Action::RegisterLogisticsRoute { .. }
            | Action::GovernMaterialProfile { .. }
            | Action::GovernProductProfile { .. }
            | Action::GovernRecipeProfile { .. }
            | Action::GovernFactoryProfile { .. } => {
                self.publish_industry_governance(front, settled, maximum)?
            }
            Action::SetLogisticsRouteAvailability { .. } => {
                self.publish_logistics_route_availability(front, settled, maximum)?
            }
            Action::TransferResource { .. } | Action::EmitResourceTransfer { .. } => {
                self.publish_resource_transfer(front, settled, maximum)?
            }
            Action::UpdateGameplayPolicy { .. }
            | Action::ResolveCrisis { .. }
            | Action::OpenGovernanceProposal { .. }
            | Action::CastGovernanceVote { .. } => {
                self.publish_gameplay_governance_action(front, settled, maximum)?
            }
            Action::TransferMaterial { .. } => self
                .publish_material_transfer(front, settled, maximum)?
                .map(|published| {
                    routes =
                        SettledEventRoutes::Material(published.reroute.map(|event| event.index));
                    (published.result, published.origin)
                }),
            Action::OpenEconomicContract { .. }
            | Action::AcceptEconomicContract { .. }
            | Action::SettleEconomicContract { .. } => {
                self.publish_economic_contract(front, settled, maximum)?
            }
            _ => {
                *pending = Some(settled);
                return Ok(None);
            }
        };
        let Some((result, origin)) = published else {
            return self.contribute(|_| {
                Err(PagedActionError::Invalid(
                    "selected native action result missing",
                ))
            });
        };
        if matches!(
            routes,
            SettledEventRoutes::Handled | SettledEventRoutes::None
        ) {
            production = None;
        }
        Ok(Some(PublishedSettledAction {
            origin,
            result,
            routes,
            production,
        }))
    }

    /// Route the original private events in Hot order before PostAction.
    // dark: #8600
    pub(super) fn run_settled_pre_post_events(
        &mut self,
        front: &FrontData,
        published: &mut PublishedSettledAction<'_>,
        prefix: TickRulePrefix<'_, C>,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<usize, EventRouteFailure> {
        let origin = &published.origin;
        self.qualify_rule_origin(
            front,
            origin.front,
            &origin.guard,
            origin.replacement.as_ref(),
            false,
        )?;
        if let SettledEventRoutes::Material(reroute) = &published.routes {
            let expected = reroute.unwrap_or(published.result.index);
            if self.qualified_journal_tail()? != expected {
                return self
                    .contribute(|_| {
                        Err(PagedActionError::Invalid(
                            "material event route prefix advanced",
                        ))
                    })
                    .map_err(Into::into);
            }
        }
        let followup = if let Some(before) = published.production.take() {
            if matches!(published.routes, SettledEventRoutes::Original)
                && self.qualified_journal_tail()? != published.result.index
            {
                return self
                    .contribute(|_| {
                        Err(PagedActionError::Invalid(
                            "production event prefix advanced",
                        ))
                    })
                    .map_err(Into::into);
            }
            self.production_for_result(front, &published.result, before, maximum)?
        } else {
            None
        };
        let route = std::mem::replace(&mut published.routes, SettledEventRoutes::Complete);
        let (tail, earlier_calls) = match route {
            SettledEventRoutes::None | SettledEventRoutes::Handled => return Ok(0),
            SettledEventRoutes::Complete => {
                return self
                    .contribute(|_| {
                        Err(PagedActionError::Invalid(
                            "settled event routes already run",
                        ))
                    })
                    .map_err(Into::into);
            }
            SettledEventRoutes::Original | SettledEventRoutes::Material(None) => {
                (published.result.index, 0)
            }
            SettledEventRoutes::Material(Some(index)) => {
                let prefix = TickRulePrefix {
                    treasury: prefix.treasury,
                    read_reducer_state: prefix.read_reducer_state,
                };
                let earlier_calls =
                    self.run_private_post_event(index, None, prefix, worker, maximum)?;
                // The first reroute can itself publish events. Hot routes the
                // resulting journal tail, even when it is still the reroute.
                let tail = self.qualified_journal_tail()?;
                (tail, earlier_calls)
            }
        };
        let tail_prefix = TickRulePrefix {
            treasury: prefix.treasury,
            read_reducer_state: prefix.read_reducer_state,
        };
        let tail_calls = self.run_private_post_event(tail, None, tail_prefix, worker, maximum)?;
        let followup_calls = if let Some(event) = followup {
            let index = self.publish_production_event(front, event, maximum)?;
            self.run_private_post_event(index, None, prefix, worker, maximum)?
        } else {
            0
        };
        self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            earlier_calls
                .checked_add(tail_calls)
                .and_then(|calls| calls.checked_add(followup_calls))
                .ok_or(PagedActionError::Invalid("settled event route count"))
        })
        .map_err(Into::into)
    }

    pub(super) fn qualified_journal_tail(&self) -> Result<usize, PagedActionError> {
        self.contribute(|ctx| {
            ctx.charge_work(2, 0)?;
            self.commands
                .stage
                .as_ref()
                .and_then(|stage| stage.private_event_count().checked_sub(1))
                .ok_or(PagedActionError::Invalid("settled material journal tail"))
        })
    }

    /// Invoke PostAction only from the original published result in this frame.
    pub(super) fn run_settled_post_action(
        &mut self,
        front: &FrontData,
        published: PublishedSettledAction<'_>,
        prefix: TickRulePrefix<'_, C>,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<usize, RulePhaseFailure> {
        if published.production.is_some()
            || matches!(published.routes, SettledEventRoutes::Material(_))
        {
            return self
                .contribute(|_| {
                    Err(PagedActionError::Invalid(
                        "settled event routes still pending",
                    ))
                })
                .map_err(Into::into);
        }
        let origin = &published.origin;
        self.qualify_rule_origin(
            front,
            origin.front,
            &origin.guard,
            origin.replacement.as_ref(),
            false,
        )?;
        self.run_front_post_action(
            front,
            origin.replacement.as_ref(),
            (!matches!(published.routes, SettledEventRoutes::Handled))
                .then_some(published.result.index),
            prefix,
            worker,
            maximum,
        )
    }

    #[cfg(test)]
    pub(super) fn run_and_settle_front_rule<'front>(
        &mut self,
        front: &'front FrontData,
        prefix: TickRulePrefix<'_, C>,
        worker: &mut RawCommandWorker<'_>,
        forbidden_locations: &[String],
        maximum: usize,
    ) -> Result<SettledRuleAction<'front>, RulePhaseFailure> {
        self.settle_resolved_front(front, None, prefix, worker, forbidden_locations, maximum)
    }

    /// Original identity is used for the override audit even after resolution.
    pub(super) fn settle_resolved_front<'front>(
        &mut self,
        front: &'front FrontData,
        economy: Option<OwnedTickEnvelope>,
        prefix: TickRulePrefix<'_, C>,
        worker: &mut RawCommandWorker<'_>,
        forbidden_locations: &[String],
        maximum: usize,
    ) -> Result<SettledRuleAction<'front>, RulePhaseFailure> {
        let treasury = prefix.treasury;
        let settled = self
            .run_front_rule_phases(front, economy.as_ref(), prefix, worker, maximum)
            .and_then(|outcome| {
                self.settle_front_rule(
                    front,
                    &outcome,
                    treasury,
                    forbidden_locations,
                    maximum,
                    economy,
                )
                .map_err(RulePhaseFailure::from)
            });
        if settled.is_err() {
            // Rule phases can preserve a paid business diagnostic as a successful
            // inner contribution. Abort both owners at their enclosing FIFO gate.
            let failed = || ControlPageError::Invalid("ordinary FIFO Rule failed");
            self.control.with_io(|tx, _, _, ctx| {
                let _ = tx.contribute::<(), ControlPageError>(|_| Err(failed()));
                let _ = ctx.contribute::<(), ControlPageError>(|_| Err(failed()));
            });
        }
        settled
    }

    pub(super) fn publish_rule_rejection<'front>(
        &mut self,
        front: &'front FrontData,
        build: impl FnOnce(&mut Self) -> Result<PreparedActionOutcome<'front>, PagedActionError>,
        maximum: usize,
    ) -> Result<PublishedActionResult, PagedActionError> {
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        let event = build(self)?;
        let index = self
            .commands
            .stage
            .as_ref()
            .expect("paid Rule rejection Stage")
            .private_event_count();
        let id = self.publish_action_outcome(front, event, maximum)?;
        Ok(PublishedActionResult { id, index })
    }

    fn settle_front_rule<'front>(
        &mut self,
        front: &'front FrontData,
        outcome: &PaidRuleOutcome,
        treasury: &BTreeMap<ResourceKind, i64>,
        forbidden_locations: &[String],
        maximum: usize,
        economy: Option<OwnedTickEnvelope>,
    ) -> Result<SettledRuleAction<'front>, PagedActionError> {
        let rule_override = self.prepare_final_rule_action(front, outcome, maximum)?;
        let from_module_resolution = rule_override.is_none() && economy.is_some();
        let final_action = rule_override.or(economy);
        let guard = self.control.with_io(|tx, _, _, _| tx.guard());
        if outcome.decision().verdict == RuleVerdict::Deny {
            let rejection = self.publish_rule_rejection(
                front,
                |frame| frame.prepare_rule_denied(front, outcome, maximum),
                maximum,
            )?;
            return Ok(SettledRuleAction {
                front,
                guard,
                final_action,
                from_module_resolution,
                movement: None,
                rejection: Some(rejection),
            });
        }

        let selected = final_action
            .as_ref()
            .map_or(&*front.original, OwnedTickEnvelope::envelope);
        let movement = if matches!(selected.action, Action::MoveAgent { .. }) {
            let prepared =
                self.prepare_actor(front, final_action.as_ref(), forbidden_locations, maximum)?;
            match prepared {
                Some(body) => Some(body),
                None => {
                    return self.contribute(|_| {
                        Err(PagedActionError::Invalid("selected MoveAgent body missing"))
                    });
                }
            }
        } else {
            None
        };
        let fee_rejection = self.apply_final_rule_fee(
            front,
            final_action.as_ref(),
            outcome,
            movement
                .as_ref()
                .map(|body| (front.original.id, body.event())),
            treasury,
        )?;
        if let Some(failure) = fee_rejection {
            let rejection = self.publish_rule_rejection(
                front,
                |frame| frame.prepare_fee_rejected(front, &failure, maximum),
                maximum,
            )?;
            return Ok(SettledRuleAction {
                front,
                guard,
                final_action,
                from_module_resolution,
                movement: None,
                rejection: Some(rejection),
            });
        }
        Ok(SettledRuleAction {
            front,
            guard,
            final_action,
            from_module_resolution,
            movement,
            rejection: None,
        })
    }

    #[cfg(test)]
    pub(super) fn settle_rule_override_for_test<'front>(
        &mut self,
        front: &'front FrontData,
        selected: Action,
        treasury: &BTreeMap<ResourceKind, i64>,
        maximum: usize,
    ) -> Result<SettledRuleAction<'front>, PagedActionError> {
        let decision = crate::RuleDecision {
            action_id: front.original.id,
            verdict: RuleVerdict::Modify,
            override_action: Some(selected),
            cost: crate::ResourceDelta::default(),
            notes: Vec::new(),
        };
        let outcome = self.control.with_io(|_, _, _, ctx| {
            PaidRuleOutcome::from_decision_for_test(&decision, maximum, ctx)
        })?;
        self.settle_front_rule(front, &outcome, treasury, &[], maximum, None)
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_rule_settlement_tests.rs"]
mod tests;
