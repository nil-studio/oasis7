//! Native Rule phases and event routes over one private ordinary Tick prefix.
use super::{FrontData, TickFrame};
use crate::world::capability_authorization_command_stage::{
    RawCommandWorker, TrustedCommandStage,
    event_route::{EventRouteFailure, EventRouteRequest, run_event_route},
    module_target::PaidModuleSources,
    rule_fee::PaidRuleFeeRejection,
    rule_phase::{
        PaidRuleOutcome, PostActionRouteRequest, ReadReducerState, RulePhaseFailure,
        RulePhaseSources, run_post_action_subscription_pass, run_rule_phases,
    },
};
use crate::world::paged_actions::PagedActionError;
use crate::{ActionEnvelope, CausedBy, DomainEvent, RejectReason};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::{
    control_page_cbor::{ManifestUpdateParts, OwnedTickEnvelope, WorldEventBodyParts},
    manifest::ManifestUpdate,
};
use std::collections::BTreeMap;

/// Inputs from the enclosing Tick before this module route. The command
/// Stage shadows them with its own newly appended effects.
pub(super) struct TickRulePrefix<'a, C> {
    pub(super) treasury: &'a BTreeMap<ResourceKind, i64>,
    pub(super) read_reducer_state: &'a ReadReducerState<'a, C>,
}

/// A native fee refusal for this actual selected front, with immutable DATA.
pub(super) struct FrontRuleFeeRejection<'a> {
    front: &'a FrontData,
    rejection: PaidRuleFeeRejection,
}

impl FrontRuleFeeRejection<'_> {
    pub(super) fn matches(&self, front: &FrontData, memory: &MemoryBudget) -> bool {
        std::ptr::eq(self.front, front) && self.rejection._fee.uses_budget(memory)
    }

    pub(super) fn reason(&self) -> &RejectReason {
        &self.rejection.reason
    }
}

impl<'frame, R, W, C> TickFrame<'frame, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn publish_governed_manifest(
        &mut self,
        update: &ManifestUpdate,
        maximum: usize,
    ) -> Result<u64, PagedActionError> {
        self.ensure_tick_journal_stage()?;
        let control = self.control;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("admitted manifest Stage");
        let event = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.construct_tick_event_parts(
                    stage.module_event_metadata(),
                    WorldEventBodyParts::ManifestUpdated(ManifestUpdateParts::borrow_fields(
                        update,
                    )),
                    maximum,
                )
                .map_err(PagedActionError::from)
            })
        })?;
        let governance = &mut self.governance;
        stage.append_indexed_governed_manifest_using(control, event, |manifest| {
            control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    let manifest = ctx.clone_tick_world_manifest_graph(manifest, maximum)?;
                    governance.contribute_manifest(manifest, ctx)
                })
            })
        })
    }

    fn checked_rule_action<'data>(
        &self,
        front: &'data FrontData,
        rewritten: Option<&'data OwnedTickEnvelope>,
    ) -> Result<&'data ActionEnvelope, PagedActionError> {
        self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            if !front.original.uses_budget(ctx.memory_budget())
                || rewritten.is_some_and(|value| {
                    !value.uses_budget(ctx.memory_budget())
                        || value.envelope().id != front.original.id
                })
            {
                return Err(PagedActionError::Invalid(
                    "private Rule front identity/pool",
                ));
            }
            Ok(rewritten.map_or(&*front.original, OwnedTickEnvelope::envelope))
        })
    }

    pub(super) fn with_ordinary_module_stage<T, E>(
        &mut self,
        prefix: TickRulePrefix<'_, C>,
        route: impl FnOnce(
            &mut TrustedCommandStage<'frame>,
            RulePhaseSources<'_, '_, C>,
        ) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<PagedActionError>,
    {
        self.ensure_tick_journal_stage()?;
        let control = self.control;
        let manifest =
            control.with_io(|tx, _, _, ctx| tx.contribute(|_| self.governance.manifest(ctx)))?;
        let agents = &self.agents;
        let read_stock = |id: &str| {
            control.with_io(|tx, _, _, ctx| tx.contribute(|_| agents.resources(id, ctx)))
        };
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("admitted ordinary command stage");
        let journal_limit = self.base.runtime_memory_limits.max_journal_events.max(1);
        let journal_height = self
            .base
            .journal
            .events
            .len()
            .saturating_add(stage.private_event_count())
            .min(journal_limit) as u64;
        route(
            stage,
            RulePhaseSources {
                modules: PaidModuleSources {
                    modules: self.modules.view(),
                    world_manifest: manifest,
                    capabilities: self.base.capabilities(),
                    policies: self.base.policies(),
                    treasury: prefix.treasury,
                    journal_height,
                    read_stock: &read_stock,
                },
                journal_limit: journal_limit as u64,
                read_reducer_state: prefix.read_reducer_state,
            },
        )
    }

    pub(super) fn run_front_rule_phases(
        &mut self,
        front: &FrontData,
        economy_resolution: Option<&OwnedTickEnvelope>,
        prefix: TickRulePrefix<'_, C>,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<PaidRuleOutcome, RulePhaseFailure> {
        let envelope = self.checked_rule_action(front, economy_resolution)?;
        let control = self.control;
        self.with_ordinary_module_stage(prefix, |stage, sources| {
            run_rule_phases(stage, control, &sources, envelope, worker, maximum)
        })
    }

    pub(super) fn prepare_final_rule_action(
        &mut self,
        front: &FrontData,
        outcome: &PaidRuleOutcome,
        maximum: usize,
    ) -> Result<Option<OwnedTickEnvelope>, PagedActionError> {
        self.ensure_tick_journal_stage()?;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("admitted ordinary command stage");
        stage.prepare_final_rule_action(self.control, &front.original, outcome, maximum)
    }

    pub(super) fn apply_final_rule_fee<'front>(
        &mut self,
        front: &'front FrontData,
        final_action: Option<&OwnedTickEnvelope>,
        outcome: &PaidRuleOutcome,
        movement: Option<(u64, &DomainEvent)>,
        treasury: &BTreeMap<ResourceKind, i64>,
    ) -> Result<Option<FrontRuleFeeRejection<'front>>, PagedActionError> {
        let envelope = self.checked_rule_action(front, final_action)?;
        self.ensure_tick_journal_stage()?;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("admitted ordinary command stage");
        Ok(stage
            .apply_final_rule_fee(self.control, envelope, outcome, movement, treasury)?
            .map(|rejection| FrontRuleFeeRejection { front, rejection }))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_front_post_action(
        &mut self,
        front: &FrontData,
        final_action: Option<&OwnedTickEnvelope>,
        result_index: Option<usize>,
        prefix: TickRulePrefix<'_, C>,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<usize, RulePhaseFailure> {
        let envelope = self.checked_rule_action(front, final_action)?;
        let control = self.control;
        self.with_ordinary_module_stage(prefix, |stage, sources| {
            let result = result_index
                .map(|index| stage.clone_private_tick_event(control, index, maximum))
                .transpose()?;
            control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|ctx| {
                        ctx.charge_work(1, 0)?;
                        if result.as_ref().is_some_and(|value| {
                            value.value().caused_by != Some(CausedBy::Action(front.original.id))
                        }) {
                            return Err(PagedActionError::Invalid(
                                "private PostAction result identity",
                            ));
                        }
                        Ok::<_, PagedActionError>(())
                    })
                })
            })?;
            run_post_action_subscription_pass(
                stage,
                control,
                &sources,
                PostActionRouteRequest {
                    envelope,
                    result_event: result.as_ref().map(|value| value.value()),
                    maximum,
                },
                worker,
            )
        })
    }

    pub(super) fn run_private_post_event(
        &mut self,
        index: usize,
        product_validation_event_id_era: Option<u64>,
        prefix: TickRulePrefix<'_, C>,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<usize, EventRouteFailure> {
        let control = self.control;
        self.with_ordinary_module_stage(prefix, |stage, sources| {
            let source = stage.clone_private_tick_event(control, index, maximum)?;
            run_event_route(
                stage,
                control,
                &sources,
                EventRouteRequest {
                    source,
                    product_validation_event_id_era,
                    maximum,
                },
                worker,
            )
        })
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_rule_frame_tests.rs"]
mod tests;
