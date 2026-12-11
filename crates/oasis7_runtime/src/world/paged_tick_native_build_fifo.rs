//! One original native BuildFactory front after the real paid prologue.
use super::super::{PublishedActionResult, agents::pay_lookup, rule_frame::TickRulePrefix};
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
use oasis7_world_state::control_page_cbor::{ControlPageError, read_indexed_action_front};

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

/// The same private Frame after one correlated native result. This is not a
/// whole FIFO, Ready state, signed receipt, or authorization to install.
pub(in super::super) struct NativeBuildPrefix<'frame, 'io, 'parent, 'ctx, R: MerkleNodeReader, W, C>
{
    frame: TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>,
    action_id: u64,
    result: PublishedActionResult,
}

type FifoResult<T> = Result<T, NativeBuildFifoFailure>;

impl<'frame, 'io, 'parent, 'ctx, R, W, C> TickBeforeFifo<'frame, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600
    pub(in super::super) fn advance_native_build(
        self,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> FifoResult<NativeBuildPrefix<'frame, 'io, 'parent, 'ctx, R, W, C>> {
        let control = self.frame.control;
        let result = self.publish_native_build(worker, maximum);
        if result.is_err() {
            // The actual paid error still escapes, never a partially consumed phase.
            let failed = || ControlPageError::Invalid("ordinary native BuildFactory FIFO aborted");
            control.with_io(|tx, _, _, ctx| {
                let _ = tx.contribute::<(), _>(|_| Err(failed()));
                let _ = ctx.contribute::<(), _>(|_| Err(failed()));
            });
        }
        result
    }

    fn publish_native_build(
        self,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> FifoResult<NativeBuildPrefix<'frame, 'io, 'parent, 'ctx, R, W, C>> {
        let TickBeforeFifo {
            mut frame,
            with_modules,
            guard,
        } = self;
        let base = frame.base;
        let unsupported = PagedActionError::Unsupported;
        let invalid = PagedActionError::Invalid;
        let safe_alt = &base.capability_revocation_state.safe_alternatives;
        let action_id = frame.control.with_io(|tx, source, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(12, 0)?;
                    // Actual indexed reads may advance the read revision; a
                    // different write or branch must not reuse this prologue.
                    tx.validate_read_source_guard(&guard, &tx.parent_fence())?;
                    if !with_modules
                        || !base.module_registry.active.is_empty()
                        || !base.module_registry.records.is_empty()
                        || !base.state.module_instances.is_empty()
                        || !base.state.installed_module_targets.is_empty()
                        || !base.state.module_states.is_empty()
                        || base.state.world_rules.is_some()
                    {
                        return Err(unsupported("native BuildFactory module/rule profile"));
                    }
                    // SafeAlternative binds an actual action ID independently of
                    // its family. Do not authorize any row until the paid guard
                    // and terminal checks are wired; no caller-supplied flag.
                    if !safe_alt.is_empty() {
                        return Err(unsupported("native BuildFactory SafeAlternative"));
                    }
                    let original = read_indexed_action_front(tx, source, ctx, maximum)?
                        .ok_or(unsupported("native BuildFactory empty FIFO"))?;
                    if !matches!(&original.action, Action::BuildFactory { .. }) {
                        return Err(unsupported("native BuildFactory FIFO front"));
                    }
                    Ok(original.id)
                })
            })
        })?;
        // The same transaction has done only reads since the prologue. Use
        // the genuine indexed consume and governance check, not the preview.
        let front = frame
            .next_governance_front(maximum, maximum)?
            .ok_or(invalid("native BuildFactory front disappeared"))?;
        frame.contribute(|ctx| {
            ctx.charge_work(2, 0)?;
            if front.original.id != action_id
                || !matches!(&front.original.action, Action::BuildFactory { .. })
            {
                return Err(invalid("native BuildFactory front changed"));
            }
            Ok(())
        })?;

        let state = &base.state.module_states;
        let read_reducer = |key: &str, ctx: &mut super::ControlPageContext<'_, C>| {
            pay_lookup(state.len(), key, ctx)?;
            Ok(state.get(key).map(Vec::as_slice))
        };
        let prefix = || TickRulePrefix {
            treasury: &base.state.resources,
            read_reducer_state: &read_reducer,
        };
        let settled = frame
            .run_and_settle_front_rule(&front, prefix(), worker, &[], maximum)
            .map_err(NativeBuildFifoFailure::Rule)?;
        let mut published = frame
            .dispatch_settled_action(&front, &mut Some(settled), maximum)?
            .ok_or(invalid("native BuildFactory result not published"))?;
        let result = PublishedActionResult {
            id: published.result().id,
            index: published.result().index,
        };
        if published.route_before_post_action() {
            frame
                .run_settled_pre_post_events(&front, &mut published, prefix(), worker, maximum)
                .map_err(NativeBuildFifoFailure::Event)?;
        }
        frame
            .run_settled_post_action(&front, published, prefix(), worker, maximum)
            .map_err(NativeBuildFifoFailure::Rule)?;
        frame.contribute(|ctx| Ok(ctx.charge_work(1, 0)?))?;
        Ok(NativeBuildPrefix {
            frame,
            action_id,
            result,
        })
    }
}

#[cfg(test)]
#[path = "paged_tick_native_build_fifo_tests.rs"]
mod tests;
