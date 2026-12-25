//! Native ordinary originals after the real paid prologue.
use super::super::{agents::pay_lookup, rule_frame::TickRulePrefix};
use super::{TickBeforeFifo, TickFrame};
use crate::Action;
use crate::world::capability_authorization_command_stage::{
    RawCommandWorker, event_route::EventRouteFailure, rule_phase::RulePhaseFailure,
};
use crate::world::paged_actions::PagedActionError;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::ControlPageError;

pub(in super::super) enum NativeBuildFifoFailure {
    Control(PagedActionError),
    Rule(RulePhaseFailure),
    Event(EventRouteFailure),
}

impl From<PagedActionError> for NativeBuildFifoFailure {
    fn from(error: PagedActionError) -> Self {
        Self::Control(error)
    }
}

/// Empty indexed queue for this profile only. Ordinary tails and sealing
/// still own the transition to Ready.
pub(in super::super) struct NativeFifoDrained<'frame, 'io, 'parent, 'ctx, R: MerkleNodeReader, W, C>
{
    pub(in super::super) frame: TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>,
}

type FifoResult<T> = Result<T, NativeBuildFifoFailure>;

impl<'frame, 'io, 'parent, 'ctx, R, W, C> TickBeforeFifo<'frame, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600
    pub(in super::super) fn drain_native_fifo(
        self,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> FifoResult<NativeFifoDrained<'frame, 'io, 'parent, 'ctx, R, W, C>> {
        let control = self.frame.control;
        let result = self.publish_native_fifo(worker, maximum, |_, _, _| Ok(()));
        if result.is_err() {
            // The actual paid error still escapes, never a partially consumed phase.
            let failed = || ControlPageError::Invalid("ordinary native actor/factory FIFO aborted");
            control.with_io(|tx, _, _, ctx| {
                let _ = tx.contribute::<(), _>(|_| Err(failed()));
                let _ = ctx.contribute::<(), _>(|_| Err(failed()));
            });
        }
        result
    }

    fn publish_native_fifo(
        self,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
        mut after: impl FnMut(
            &mut TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>,
            u64,
            &super::super::PublishedActionResult,
        ) -> Result<(), PagedActionError>,
    ) -> FifoResult<NativeFifoDrained<'frame, 'io, 'parent, 'ctx, R, W, C>> {
        let TickBeforeFifo {
            mut frame,
            with_modules,
            guard,
        } = self;
        let base = frame.base;
        let unsupported = PagedActionError::Unsupported;
        let invalid = PagedActionError::Invalid;
        frame.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(12, 0)?;
                    // Actual indexed reads may advance the read revision; a
                    // different write or branch must not reuse this prologue.
                    tx.validate_read_source_guard(&guard, &tx.parent_fence())?;
                    if !with_modules {
                        return Err(unsupported("native actor/factory module/rule profile"));
                    }
                    Ok::<(), PagedActionError>(())
                })
            })
        })?;
        // Every front reads the candidate produced by the preceding one.
        // An unsupported later original aborts the entire private transaction.
        while let Some(front) = frame.next_governance_front(maximum, maximum)? {
            if let Some(reason) = frame.prepare_retained_safe_guard(
                &front,
                &base.state.gameplay_policy.forbidden_location_ids,
                maximum,
            )? {
                let result = frame.publish_safe_refusal(&front, &reason, maximum)?;
                frame.publish_safe_terminal(&front, &result, maximum)?;
                after(&mut frame, front.original.id, &result)?;
                continue;
            }
            frame.contribute(|ctx| {
                ctx.charge_work(2, 0)?;
                if let Action::WorldRule { command, .. } = &front.original.action
                    && !super::super::organization_deposit_action::supported(command)
                {
                    return Err(unsupported("native actor/factory FIFO front"));
                }
                if let Action::BodyAction { kind, .. } = &front.original.action
                    && kind
                        == oasis7_agent_api::world_action::BODY_ACTION_KIND_CAPABILITY_BACKPRESSURE_V1
                {
                    return Err(unsupported("capability backpressure body action requires hot reducer"));
                }
                if base.state.has_any_held_factory_outputs()
                    && matches!(
                        &front.original.action,
                        Action::TransferMaterial { .. }
                            | Action::ScheduleRecipe { .. }
                            | Action::MaintainFactory { .. }
                            | Action::BuildFactory { .. }
                    )
                {
                    return Err(unsupported(
                        "held factory output buffer drain requires hot reducer",
                    ));
                }
                // Keep this exhaustive: the ordinary governance gate above must
                // terminate its six controlled originals before reducer lookup.
                match &front.original.action {
                    Action::BuildFactoryWithModule { .. }
                    | Action::ValidateProductWithModule { .. }
                    | Action::ScheduleRecipeWithModule { .. }
                    | Action::BuildFactory { .. }
                    | Action::ScheduleRecipe { .. }
                    | Action::WorldServiceIntent { .. }
                    | Action::ScheduleEssentialRecipe { .. }
                    | Action::WorldRule { .. }
                    | Action::MaintainFactory { .. }
                    | Action::PauseFactoryProduction { .. }
                    | Action::RecycleFactory { .. }
                    | Action::FormAlliance { .. }
                    | Action::JoinAlliance { .. }
                    | Action::LeaveAlliance { .. }
                    | Action::DissolveAlliance { .. }
                    | Action::DeclareWar { .. }
                    | Action::GrantMetaProgress { .. }
                    | Action::RegisterAgent { .. }
                    | Action::CollectData { .. }
                    | Action::CollectDataAuthenticated { .. }
                    | Action::UpdateGameplayPolicy { .. }
                    | Action::ResolveCrisis { .. }
                    | Action::OpenGovernanceProposal { .. }
                    | Action::CastGovernanceVote { .. }
                    | Action::ValidateProduct { .. }
                    | Action::DeployModuleArtifact { .. }
                    | Action::CompileModuleArtifactFromSource { .. }
                    | Action::ModuleReleaseApply { .. }
                    | Action::ModuleReleaseApplyWithFinality { .. }
                    | Action::InstallModuleFromArtifact { .. }
                    | Action::InstallModuleFromArtifactWithFinality { .. }
                    | Action::InstallModuleToTargetFromArtifact { .. }
                    | Action::InstallModuleToTargetFromArtifactWithFinality { .. }
                    | Action::UpgradeModuleFromArtifact { .. }
                    | Action::UpgradeModuleFromArtifactWithFinality { .. }
                    | Action::RollbackModuleInstance { .. }
                    | Action::RollbackModuleInstanceWithFinality { .. }
                    | Action::ModuleReleaseSubmit { .. }
                    | Action::ModuleReleaseSubmitAttestation { .. }
                    | Action::ModuleReleaseApproveRole { .. }
                    | Action::ModuleReleaseBindRoles { .. }
                    | Action::ModuleReleaseShadow { .. }
                    | Action::ModuleReleaseReject { .. }
                    | Action::ListModuleArtifactForSale { .. }
                    | Action::RedeemPower { .. }
                    | Action::RedeemPowerSigned { .. }
                    | Action::ApplyNodePointsSettlementSigned { .. }
                    | Action::TopUpRestrictedStarterClaimLiveopsPool { .. }
                    | Action::IssueRestrictedStarterClaimGrant { .. }
                    | Action::RevokeRestrictedStarterClaimGrant { .. }
                    | Action::UpdateRestrictedStarterClaimAdminRegistry { .. }
                    | Action::UpdateMainTokenPolicy { .. }
                    | Action::DistributeMainTokenTreasury { .. }
                    | Action::InitializeMainTokenGenesis { .. }
                    | Action::ClaimMainTokenVesting { .. }
                    | Action::TransferMainToken { .. }
                    | Action::FundMainTokenTreasury { .. }
                    | Action::ApplyMainTokenEpochIssuance { .. }
                    | Action::SettleMainTokenFee { .. }
                    | Action::BuyModuleArtifact { .. }
                    | Action::DelistModuleArtifact { .. }
                    | Action::DestroyModuleArtifact { .. }
                    | Action::PlaceModuleArtifactBid { .. }
                    | Action::CancelModuleArtifactBid { .. }
                    | Action::RegisterLogisticsRoute { .. }
                    | Action::GovernMaterialProfile { .. }
                    | Action::GovernProductProfile { .. }
                    | Action::GovernRecipeProfile { .. }
                    | Action::GovernFactoryProfile { .. }
                    | Action::SetLogisticsRouteAvailability { .. }
                    | Action::TransferMaterial { .. }
                    | Action::TransferResource { .. }
                    | Action::EmitResourceTransfer { .. }
                    | Action::GrantDataAccess { .. }
                    | Action::RevokeDataAccess { .. }
                    | Action::OpenEconomicContract { .. }
                    | Action::AcceptEconomicContract { .. }
                    | Action::SettleEconomicContract { .. }
                    | Action::MoveAgent { .. }
                    | Action::QueryObservation { .. }
                    | Action::EmitObservation { .. }
                    | Action::BodyAction { .. }
                    | Action::EmitBodyAttributes { .. }
                    | Action::ExpandBodyInterface { .. }
                    | Action::ClaimStarterOc { .. }
                    | Action::ClaimAgent { .. }
                    | Action::ReleaseAgentClaim { .. } => Ok(()),
                    Action::SubmitGovernanceValidatorAdmission { .. }
                    | Action::ApproveGovernanceValidatorAdmission { .. }
                    | Action::ActivateGovernanceValidatorAdmission { .. }
                    | Action::RevokeGovernanceValidatorAdmission { .. }
                    | Action::RotateGovernanceValidatorFinalityKeyV1 { .. }
                    | Action::RotateGovernanceBootstrapFinalityKeyV1 { .. } => {
                        Err(invalid("governance original bypassed ordinary gate"))
                    }
                }
            })?;
            // Depreciation has already routed its event prefix through
            // this Stage. Resolve active targets at each actual phase
            // so preceding reducer changes and rule rewrites are visible.
            let state = &base.state.module_states;
            let read_reducer = |key: &str, ctx: &mut super::ControlPageContext<'_, C>| {
                pay_lookup(state.len(), key, ctx)?;
                Ok(state.get(key).map(Vec::as_slice))
            };
            let prefix = || TickRulePrefix {
                treasury: &base.state.resources,
                read_reducer_state: &read_reducer,
            };
            use crate::world::capability_authorization_command_stage::economy_call::Resolution;
            let resolved = match frame
                .resolve_industry_module(&front, prefix(), worker, maximum)
                .map_err(NativeBuildFifoFailure::Rule)?
            {
                None => None,
                Some(Resolution::Resolved(action)) => Some(action),
                Some(Resolution::Denied(event)) => {
                    // Hot routes a failed prologue in the reverse order from
                    // normal settlement. PostAction may append a new tail.
                    let production = frame.production_context(&front)?;
                    let result = frame.publish_industry_denial(&front, event, maximum)?;
                    frame
                        .run_front_post_action(
                            &front,
                            None,
                            Some(result.index),
                            prefix(),
                            worker,
                            maximum,
                        )
                        .map_err(NativeBuildFifoFailure::Rule)?;
                    let latest = frame.qualified_journal_tail()?;
                    frame
                        .run_private_post_event(latest, None, prefix(), worker, maximum)
                        .map_err(NativeBuildFifoFailure::Event)?;
                    if let Some(before) = production
                        && let Some(followup) =
                            frame.production_for_result(&front, &result, before, maximum)?
                    {
                        let index = frame.publish_production_event(&front, followup, maximum)?;
                        frame
                            .run_private_post_event(index, None, prefix(), worker, maximum)
                            .map_err(NativeBuildFifoFailure::Event)?;
                    }
                    after(&mut frame, front.original.id, &result)?;
                    frame.contribute(|ctx| Ok(ctx.charge_work(1, 0)?))?;
                    continue;
                }
            };
            let settled = frame
                .settle_resolved_front(
                    &front,
                    resolved,
                    prefix(),
                    worker,
                    &base.state.gameplay_policy.forbidden_location_ids,
                    maximum,
                )
                .map_err(NativeBuildFifoFailure::Rule)?;
            let mut published = frame
                .dispatch_settled_action(&front, &mut Some(settled), maximum)?
                .ok_or(invalid("native actor/factory result not published"))?;
            if published.route_before_post_action() {
                frame
                    .run_settled_pre_post_events(&front, &mut published, prefix(), worker, maximum)
                    .map_err(NativeBuildFifoFailure::Event)?;
            }
            frame.publish_safe_terminal(&front, published.result(), maximum)?;
            let result = super::super::PublishedActionResult {
                id: published.result().id,
                index: published.result().index,
            };
            frame
                .run_settled_post_action(&front, published, prefix(), worker, maximum)
                .map_err(NativeBuildFifoFailure::Rule)?;
            // PostAction can append events. Route the latest journal event once,
            // including subscriptions activated by this front.
            let tail = frame.qualified_journal_tail()?;
            frame
                .run_private_post_event(tail, None, prefix(), worker, maximum)
                .map_err(NativeBuildFifoFailure::Event)?;
            after(&mut frame, front.original.id, &result)?;
            frame.contribute(|ctx| Ok(ctx.charge_work(1, 0)?))?;
        }
        Ok(NativeFifoDrained { frame })
    }
}

/// Economy and transit PostEvent handlers have finished. World-rule and
/// social lifecycle handlers must run before this private Tick can be sealed.
pub(in super::super) struct NativeEconomyDrained<
    'frame,
    'io,
    'parent,
    'ctx,
    R: MerkleNodeReader,
    W,
    C,
> {
    frame: TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>,
    economy: usize,
    transits: usize,
}

impl<'frame, 'io, 'parent, 'ctx, R, W, C> NativeFifoDrained<'frame, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600
    pub(in super::super) fn settle_economy(
        mut self,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
        checkpoint: impl FnMut(
            &TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>,
        ) -> Result<(), PagedActionError>,
    ) -> FifoResult<NativeEconomyDrained<'frame, 'io, 'parent, 'ctx, R, W, C>> {
        let control = self.frame.control;
        let result = self
            .frame
            .run_due_economy(worker, maximum, checkpoint)
            .and_then(|economy| {
                self.frame
                    .run_due_material_transits(worker, maximum)
                    .map(|transits| (economy, transits))
            });
        match result {
            Ok((economy, transits)) => Ok(NativeEconomyDrained {
                frame: self.frame,
                economy,
                transits,
            }),
            Err(error) => {
                let failed = || ControlPageError::Invalid("native economy tail aborted");
                control.with_io(|tx, _, _, ctx| {
                    let _ = tx.contribute::<(), _>(|_| Err(failed()));
                    let _ = ctx.contribute::<(), _>(|_| Err(failed()));
                });
                Err(NativeBuildFifoFailure::Event(error))
            }
        }
    }
}

pub(in super::super) struct NativeRulesDrained<
    'frame,
    'io,
    'parent,
    'ctx,
    R: MerkleNodeReader,
    W,
    C,
> {
    frame: TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>,
    emitted: usize,
}
impl<'frame, 'io, 'parent, 'ctx, R, W, C> NativeEconomyDrained<'frame, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600
    pub(in super::super) fn settle_world_rules(
        mut self,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> FifoResult<NativeRulesDrained<'frame, 'io, 'parent, 'ctx, R, W, C>> {
        match self.frame.run_world_rule_lifecycle(worker, maximum) {
            Ok(emitted) => Ok(NativeRulesDrained {
                frame: self.frame,
                emitted,
            }),
            Err(error) => {
                self.frame.control.with_io(|tx, _, _, ctx| {
                    let failed = || ControlPageError::Invalid("system WorldRule lifecycle aborted");
                    let _ = tx.contribute::<(), _>(|_| Err(failed()));
                    let _ = ctx.contribute::<(), _>(|_| Err(failed()));
                });
                Err(NativeBuildFifoFailure::Event(error))
            }
        }
    }
}

pub(in super::super) struct NativeGameplayDrained<
    'frame,
    'io,
    'parent,
    'ctx,
    R: MerkleNodeReader,
    W,
    C,
> {
    frame: TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>,
    emitted: usize,
}
impl<'frame, 'io, 'parent, 'ctx, R, W, C> NativeRulesDrained<'frame, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600
    pub(in super::super) fn settle_builtin_gameplay(
        mut self,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> FifoResult<NativeGameplayDrained<'frame, 'io, 'parent, 'ctx, R, W, C>> {
        match self.frame.run_builtin_gameplay(worker, maximum) {
            Ok(emitted) => Ok(NativeGameplayDrained {
                frame: self.frame,
                emitted,
            }),
            Err(error) => {
                self.frame.control.with_io(|tx, _, _, ctx| {
                    let failed = || ControlPageError::Invalid("builtin gameplay aborted");
                    let _ = tx.contribute::<(), _>(|_| Err(failed()));
                    let _ = ctx.contribute::<(), _>(|_| Err(failed()));
                });
                Err(NativeBuildFifoFailure::Event(error))
            }
        }
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn run_builtin_gameplay(
        &mut self,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<usize, EventRouteFailure> {
        use super::super::module_selection::{
            ModuleSelectionSources, collect_paid_module_invocations,
        };
        use oasis7_wasm_abi::ModuleSubscriptionStage;
        self.ensure_tick_journal_stage()?;
        let start = self.contribute(|ctx| {
            self.commands
                .stage
                .as_ref()
                .expect("admitted journal")
                .ensure_no_due_ticks(self.clock.time(), ctx)?;
            let selected = collect_paid_module_invocations(
                ModuleSelectionSources {
                    modules: self.modules.view(),
                },
                maximum,
                ctx,
            )
            .map_err(|_| PagedActionError::Invalid("gameplay module inventory"))?;
            for row in selected.invocations() {
                ctx.charge_work(1, 0)?;
                if row.manifest.role != crate::ModuleRole::Gameplay {
                    continue;
                }
                for sub in &row.manifest.subscriptions {
                    ctx.charge_work(1, 0)?;
                    if sub.resolved_stage() == ModuleSubscriptionStage::Tick {
                        return Err(PagedActionError::Invalid(
                            "gameplay requires Tick module routing",
                        ));
                    }
                }
            }
            Ok(self
                .commands
                .stage
                .as_ref()
                .expect("admitted journal")
                .private_event_count())
        })?;
        self.publish_expiries(maximum)?;
        self.publish_gameplay_finalizations(maximum)?;
        self.publish_crisis_tail(maximum)?;
        self.publish_spatial_beacon_tail(maximum)?;
        self.publish_due_wars(maximum)?;
        self.route_system_tail(start, worker, maximum)
    }
    pub(in super::super) fn route_system_tail(
        &mut self,
        start: usize,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<usize, EventRouteFailure> {
        let end = self
            .commands
            .stage
            .as_ref()
            .expect("admitted journal")
            .private_event_count();
        self.route_system_events(start..end, worker, maximum)?;
        Ok(end - start)
    }
    pub(in super::super) fn route_system_events(
        &mut self,
        indices: impl Iterator<Item = usize>,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<(), EventRouteFailure> {
        let base = self.base;
        let state = &base.state.module_states;
        use oasis7_world_state::control_page_cbor::ControlPageContext;
        let read = |key: &str, ctx: &mut ControlPageContext<'_, C>| {
            pay_lookup(state.len(), key, ctx)?;
            Ok(state.get(key).map(Vec::as_slice))
        };
        for index in indices {
            self.run_private_post_event(
                index,
                None,
                TickRulePrefix {
                    treasury: &base.state.resources,
                    read_reducer_state: &read,
                },
                worker,
                maximum,
            )?;
        }
        Ok(())
    }
}

#[path = "paged_tick_native_epochs.rs"]
mod epochs;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_native_build_fifo_tests.rs"]
mod tests;

#[path = "paged_tick_stage_s1_queue.rs"]
pub(in super::super) mod queue;
