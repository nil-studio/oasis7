//! Dark-wired paged `TickFrame` domain ports for `transit_loss_v1` and combined
//! multi-stage (`PreFifo` factory-wear + `PostFifoTransit` transit-loss) `RulePlan`
//! execution (`#10362`, `Active-Path-Impact: None`).
//!
//! Default production tick execution remains untouched. This module:
//! 1. Bridges [`TransitLossDomainAdapter`] onto [`RuntimeRuleDomainPort`] via
//!    [`PagedTransitLossRulePort`], charging paid [`ControlPageContext`] work and
//!    memory qualification while staging exact `MaterialTransitCompleted` bodies
//!    and `LogisticsSlaMetrics` privately inside the port.
//! 2. Composes [`PagedFactoryWearRulePort`] and [`PagedTransitLossRulePort`]
//!    under [`MultiStagePagedRulePort`], routing strictly by canonical
//!    source/sink descriptor identity and failing closed on unknown descriptors.

use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_wasm_abi::rule_plan::{RuleDescriptorRefV1, RuleHashV1};
use oasis7_wasm_orchestrator::{ExecutionBinding, FrozenRows, PortError, SinkPort, SourcePort};
use oasis7_world_state::control_page_cbor::{ControlPageContext, DomainEventParts};
use sha2::{Digest, Sha256};

use super::{RuntimeRuleDomainPort, factory_wear_shadow::PagedFactoryWearRulePort};
use crate::{
    DomainEvent, World, WorldEventBody,
    world::{
        paged_actions::{PagedActionError, commands::authorization::tick::TickFrame},
        rule_plan_stage_dispatch::{
            transit_loss_sink_descriptor_v1, transit_loss_source_descriptor_v1,
        },
        rules::{
            factory_wear_rule_adapter::{
                factory_wear_sink_descriptor_v1, factory_wear_source_descriptor_v1,
            },
            transit_loss_rule_adapter::{StagedTransitLossPostFifo, TransitLossDomainAdapter},
        },
    },
};

const TRANSIT_OVERLAY_DOMAIN: &[u8] = b"oasis7.runtime.transit_loss.overlay.v1";
const MULTI_STAGE_OVERLAY_DOMAIN: &[u8] = b"oasis7.runtime.multi_stage.overlay.v1";

/// `RuntimeRuleDomainPort` bridge wrapping [`TransitLossDomainAdapter`] over a
/// private [`TickFrame`].
pub(in crate::world) struct PagedTransitLossRulePort<'a> {
    world: &'a World,
    adapter: Option<TransitLossDomainAdapter<'a>>,
    staged_result: Option<StagedTransitLossPostFifo>,
    pub(in crate::world) freeze_calls: usize,
    pub(in crate::world) stage_calls: usize,
    pub(in crate::world) staged_original_events: usize,
    pub(in crate::world) seen_read_points: Vec<RuleHashV1>,
}

impl<'a> PagedTransitLossRulePort<'a> {
    pub(in crate::world) fn new(world: &'a World) -> Self {
        Self {
            world,
            adapter: None,
            staged_result: None,
            freeze_calls: 0,
            stage_calls: 0,
            staged_original_events: 0,
            seen_read_points: Vec::new(),
        }
    }

    /// Consume the port and return the privately staged post-FIFO transit result
    /// (supporting both staged non-empty batches and valid empty due sets).
    pub(in crate::world) fn into_staged(self) -> Result<StagedTransitLossPostFifo, PortError> {
        if let Some(staged) = self.staged_result {
            return Ok(staged);
        }
        if let Some(adapter) = self.adapter {
            return adapter.into_staged();
        }
        Err(PortError::Refused)
    }
}

impl<R, W, C> RuntimeRuleDomainPort<R, W, C> for PagedTransitLossRulePort<'_>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn candidate_overlay_digest(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<RuleHashV1, PagedActionError> {
        ctx.charge_work(2, 32)?;
        let mut h = Sha256::new();
        h.update(TRANSIT_OVERLAY_DOMAIN);
        h.update((self.freeze_calls as u64).to_be_bytes());
        h.update((self.stage_calls as u64).to_be_bytes());
        h.update((self.staged_original_events as u64).to_be_bytes());
        Ok(h.finalize().into())
    }

    fn freeze_group(
        &mut self,
        frame: &TickFrame<'_, '_, '_, '_, R, W, C>,
        binding: &ExecutionBinding,
        source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        if self.adapter.is_some()
            || self.staged_result.is_some()
            || !std::ptr::eq(self.world, frame.agents.projection_base())
        {
            return Err(PortError::Refused);
        }
        let world = self.world;
        let tick_time = frame.clock.time();
        let pending_count = world.state.pending_material_transits.len();
        frame
            .contribute(|ctx| {
                ctx.qualify_owned_control_allocations()?;
                ctx.charge_work(
                    (pending_count.saturating_add(2)) as u64,
                    (pending_count.saturating_mul(64)) as u64,
                )?;
                Ok(())
            })
            .map_err(|err| match err {
                PagedActionError::Page(_) => PortError::Limit,
                _ => PortError::Refused,
            })?;

        let mut adapter = TransitLossDomainAdapter::new(world, tick_time);
        let frozen = adapter.freeze(binding, source, max_rows, max_columns)?;
        self.freeze_calls = self.freeze_calls.saturating_add(1);
        self.seen_read_points.push(binding.candidate_read_point);
        self.adapter = Some(adapter);
        Ok(frozen)
    }

    fn stage_terminal(
        &mut self,
        frame: &mut TickFrame<'_, '_, '_, '_, R, W, C>,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
        maximum: usize,
    ) -> Result<(), PortError> {
        let Some(mut adapter) = self.adapter.take() else {
            return Err(PortError::Refused);
        };
        adapter.stage(binding, sink, rows)?;
        let staged = adapter.into_staged()?;
        for body in staged.staged_event_bodies() {
            let WorldEventBody::Domain(domain_event @ DomainEvent::MaterialTransitCompleted { .. }) =
                body
            else {
                return Err(PortError::InvalidData);
            };
            frame
                .contribute(|ctx| {
                    ctx.charge_work(2, 128)?;
                    let _ = ctx.construct_tick_domain_event_body(
                        DomainEventParts::borrow_fields(domain_event),
                        maximum,
                    )?;
                    Ok(())
                })
                .map_err(|err| match err {
                    PagedActionError::Page(_) => PortError::Limit,
                    _ => PortError::Refused,
                })?;
        }
        self.stage_calls = self.stage_calls.saturating_add(1);
        self.staged_original_events = self
            .staged_original_events
            .saturating_add(staged.staged_event_bodies().len());
        self.staged_result = Some(staged);
        Ok(())
    }
}

/// Composite `RuntimeRuleDomainPort` dispatching `factory_wear_v1` and
/// `transit_loss_v1` groups strictly by canonical descriptor identity.
pub(in crate::world) struct MultiStagePagedRulePort<'a> {
    pub(in crate::world) factory_wear: PagedFactoryWearRulePort<'a>,
    pub(in crate::world) transit_loss: PagedTransitLossRulePort<'a>,
}

impl<'a> MultiStagePagedRulePort<'a> {
    pub(in crate::world) fn new(world: &'a World, maximum_spatial_bytes: usize) -> Self {
        Self {
            factory_wear: PagedFactoryWearRulePort::with_maximum(world, maximum_spatial_bytes),
            transit_loss: PagedTransitLossRulePort::new(world),
        }
    }
}

impl<R, W, C> RuntimeRuleDomainPort<R, W, C> for MultiStagePagedRulePort<'_>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn candidate_overlay_digest(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<RuleHashV1, PagedActionError> {
        let fw =
            RuntimeRuleDomainPort::<R, W, C>::candidate_overlay_digest(&self.factory_wear, ctx)?;
        let tl =
            RuntimeRuleDomainPort::<R, W, C>::candidate_overlay_digest(&self.transit_loss, ctx)?;
        ctx.charge_work(2, 64)?;
        let mut h = Sha256::new();
        h.update(MULTI_STAGE_OVERLAY_DOMAIN);
        h.update(fw);
        h.update(tl);
        Ok(h.finalize().into())
    }

    fn freeze_group(
        &mut self,
        frame: &TickFrame<'_, '_, '_, '_, R, W, C>,
        binding: &ExecutionBinding,
        source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        if *source == factory_wear_source_descriptor_v1() {
            self.factory_wear
                .freeze_group(frame, binding, source, max_rows, max_columns)
        } else if *source == transit_loss_source_descriptor_v1() {
            self.transit_loss
                .freeze_group(frame, binding, source, max_rows, max_columns)
        } else {
            Err(PortError::Refused)
        }
    }

    fn stage_terminal(
        &mut self,
        frame: &mut TickFrame<'_, '_, '_, '_, R, W, C>,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
        maximum: usize,
    ) -> Result<(), PortError> {
        if *sink == factory_wear_sink_descriptor_v1() {
            self.factory_wear
                .stage_terminal(frame, binding, sink, rows, maximum)
        } else if *sink == transit_loss_sink_descriptor_v1() {
            self.transit_loss
                .stage_terminal(frame, binding, sink, rows, maximum)
        } else {
            Err(PortError::Refused)
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/paged_tick_transit_loss_port_tests.rs"]
mod tests;
