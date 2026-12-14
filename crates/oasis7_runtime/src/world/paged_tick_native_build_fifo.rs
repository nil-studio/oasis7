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
                if (base.state.world_rules.is_some() || frame.organization.input_position() != 0)
                    && !matches!(
                        &front.original.action,
                        Action::ScheduleEssentialRecipe { .. }
                            | Action::WorldRule { .. }
                            | Action::TransferResource { .. }
                    )
                {
                    return Err(unsupported("native actor/factory module/rule profile"));
                }
                if !matches!(
                    &front.original.action,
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
                        | Action::ReleaseAgentClaim { .. }
                ) {
                    return Err(unsupported("native actor/factory FIFO front"));
                }
                Ok(())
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

#[cfg(test)]
#[path = "paged_tick_native_build_fifo_tests.rs"]
mod tests;

#[path = "paged_tick_stage_s1_queue.rs"]
pub(in super::super) mod queue;
