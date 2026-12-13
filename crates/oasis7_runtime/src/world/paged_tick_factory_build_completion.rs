//! Fund the native FactoryBuilt candidate from the current paid pending row.
use super::{
    super::{agents::PreparedActivityBatch, factories::PreparedFactoryBuiltRows},
    *,
};
use crate::world::{effect_event_stage::StageError, paid_diagnostic};
use oasis7_world_state::{
    control_page_cbor::{DomainEventParts, OwnedTickEvent},
    state::{
        FactoryState,
        industry_transition::factory_build_completion::{
            FactoryBuildCompletion, FactoryBuildCompletionDecision, FactoryBuildCompletionError,
            FactoryBuildCompletionPlan, FactoryBuildCompletionSource,
            decide_factory_build_completion,
        },
    },
};

struct BuildCompletionRead<'a, 'base, 'cx, 'tx, C> {
    pending: &'a PendingBuildRows<'base>,
    factories: &'a FactoryRows<'base>,
    ctx: &'cx mut ControlPageContext<'tx, C>,
}

impl<'a, C: FnMut() -> bool> FactoryBuildCompletionSource<'a>
    for BuildCompletionRead<'a, '_, '_, '_, C>
{
    type Error = PagedActionError;

    fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<()> {
        Ok(self.ctx.charge_work(visits, bytes)?)
    }

    fn settled(&mut self, id: ActionId) -> Result<bool> {
        let settled = &self.pending.base.settled_factory_build_ids;
        pay_job_lookup(settled.len(), self.ctx)?;
        Ok(self.pending.completed(id, self.ctx)? || settled.contains(&id))
    }

    fn pending(&mut self, id: ActionId) -> Result<Option<&'a FactoryBuildJobState>> {
        if self.pending.completed(id, self.ctx)? {
            return Ok(None);
        }
        if let Some(row) = self.pending.get(id, self.ctx)? {
            return Ok(Some(row));
        }
        let retained = &self.pending.base.pending_factory_builds;
        pay_job_lookup(retained.len(), self.ctx)?;
        Ok(retained.get(&id))
    }

    fn retired(&mut self, factory: &str) -> Result<bool> {
        self.factories.service_retired(factory, self.ctx)
    }

    fn active(&mut self, factory: &str) -> Result<Option<&'a FactoryState>> {
        // The current Factory owner filters native Recycle tombstones.
        Ok(self
            .factories
            .read(factory, self.ctx)?
            .map(|view| view.factory()))
    }
}

/// One native completion event after the current selector and funded writes.
pub(in crate::world) struct NativeFactoryBuiltEvent(OwnedTickEvent);

impl NativeFactoryBuiltEvent {
    pub(in crate::world) fn into_owned(self) -> OwnedTickEvent {
        self.0
    }
}

struct FactoryCompletionWrites {
    pending: PreparedBuildSettlement,
    built: PreparedFactoryBuiltRows,
    actor: PreparedActivityBatch,
    progress: Option<(crate::IndustryStage, u64)>,
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Prepare one native ready-row body from the current exact owner.
    pub(in super::super) fn prepare_factory_built(
        &self,
        outer_job_id: ActionId,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        self.with_factory_completion(outer_job_id, maximum, |input, _, ctx| {
            built_event(input, maximum, ctx)
        })
    }

    /// Publish one ready completion into the private Tick journal and owners.
    pub(in super::super) fn contribute_factory_built(
        &mut self,
        outer_job_id: ActionId,
        maximum: usize,
    ) -> Result<Option<u64>> {
        let now = self.clock.time();
        let Some((body, mailbox, writes)) =
            self.with_factory_completion(outer_job_id, maximum, |input, plan, ctx| {
                let body = built_event(input, maximum, ctx)?;
                ctx.charge_work(1, 0)?;
                let recipient = body.value().agent_id().ok_or(PagedActionError::Invalid(
                    "FactoryBuilt native mailbox recipient",
                ))?;
                let mailbox =
                    self.agents
                        .prepare_mailbox_data(recipient, body.value(), maximum, ctx)?;
                let writes = plan
                    .map(|plan| -> Result<_> {
                        Ok(FactoryCompletionWrites {
                            pending: self.pending_builds.prepare_settlement(input.job_id, ctx)?,
                            built: self.factories.built.prepare(&plan, maximum, ctx)?,
                            actor: self.agents.prepare_activity_batch(
                                std::iter::once(input.builder),
                                now,
                                maximum,
                                ctx,
                            )?,
                            progress: self.factories.before_factory_built(
                                now,
                                self.latest_gameplay_policy(ctx)?,
                                ctx,
                            )?,
                        })
                    })
                    .transpose()?;
                Ok((body, mailbox, writes))
            })?
        else {
            return Ok(None);
        };
        self.ensure_tick_journal_stage()?;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("factory completion Tick journal");
        let control = self.control;
        let meta = stage.module_event_metadata();
        let event: OwnedTickEvent = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                Ok::<_, PagedActionError>(ctx.wrap_tick_domain_event(meta, body, maximum)?)
            })
        })?;
        let materials = &mut self.materials;
        let normalization = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| materials.prepare_normalization(maximum, ctx))
        })?;
        let id = stage.append_indexed_factory_built(control, NativeFactoryBuiltEvent(event))?;
        normalization.apply();
        if let Some(mailbox) = mailbox {
            mailbox.apply(&mut self.agents);
        }
        if let Some(writes) = writes {
            writes.pending.apply(&mut self.pending_builds);
            writes.built.apply(&mut self.factories.built);
            writes.actor.apply(&mut self.agents);
            self.factories.apply_industry_stage(writes.progress);
        }
        Ok(Some(id))
    }

    fn with_factory_completion<T>(
        &self,
        outer_job_id: ActionId,
        maximum: usize,
        prepare: impl FnOnce(
            FactoryBuildCompletion<'_>,
            Option<FactoryBuildCompletionPlan<'_>>,
            &mut ControlPageContext<'_, C>,
        ) -> Result<T>,
    ) -> Result<Option<T>> {
        let now = self.clock.time();
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(2, 0)?;
            if !std::ptr::eq(self.pending_builds.base, &self.base.state)
                || !self.factories.projection_base_matches(&self.base.state)
            {
                return Err(PagedActionError::Invalid("tick factory completion source"));
            }
            let mut read = BuildCompletionRead {
                pending: &self.pending_builds,
                factories: &self.factories,
                ctx,
            };
            let Some(job) = read.pending(outer_job_id)? else {
                return Ok(None);
            };
            if job.ready_at > now {
                return Ok(None);
            }
            let input = FactoryBuildCompletion::from_pending(job);
            let plan = match decide_factory_build_completion(input, now, &mut read) {
                Ok(FactoryBuildCompletionDecision::MatchingReplay) => None,
                Ok(FactoryBuildCompletionDecision::Complete(plan)) => Some(plan),
                Err(FactoryBuildCompletionError::Source(error)) => return Err(error),
                Err(FactoryBuildCompletionError::Rejected(reason)) => {
                    let (reason, fee) = paid_diagnostic::prepare(
                        format_args!("{reason}"),
                        size_of::<crate::WorldError>(),
                        maximum,
                        "tick factory completion diagnostic",
                        read.ctx,
                    )?;
                    return Err(StageError::PaidWorld {
                        error: crate::WorldError::ResourceBalanceInvalid { reason },
                        _fee: fee,
                    }
                    .into());
                }
            };
            prepare(input, plan, read.ctx).map(Some)
        })
    }
}

fn built_event<C: FnMut() -> bool>(
    input: FactoryBuildCompletion<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::FactoryBuilt {
            job_id: input.job_id,
            builder_agent_id: input.builder,
            site_id: input.site_id,
            spec: input.spec,
        },
        maximum,
    )?)
}
