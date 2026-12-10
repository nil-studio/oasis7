//! Fund the native FactoryBuilt candidate from the current paid pending row.
use super::*;
use crate::world::{effect_event_stage::StageError, paid_diagnostic};
use oasis7_world_state::{
    control_page_cbor::DomainEventParts,
    state::{
        FactoryState,
        industry_transition::factory_build_completion::{
            FactoryBuildCompletion, FactoryBuildCompletionDecision, FactoryBuildCompletionError,
            FactoryBuildCompletionSource, decide_factory_build_completion,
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
        Ok(settled.contains(&id))
    }

    fn pending(&mut self, id: ActionId) -> Result<Option<&'a FactoryBuildJobState>> {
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

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Prepare one native ready-row body. The caller still owns the ordered
    /// census, detached completion effects, and atomic event admission.
    pub(in super::super) fn prepare_factory_built(
        &self,
        outer_job_id: ActionId,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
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
            let disposition = decide_factory_build_completion(input, now, &mut read);
            match disposition {
                Ok(
                    FactoryBuildCompletionDecision::MatchingReplay
                    | FactoryBuildCompletionDecision::Complete(_),
                ) => {}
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
            }
            Ok(Some(read.ctx.construct_tick_domain_event_body(
                DomainEventParts::FactoryBuilt {
                    job_id: input.job_id,
                    builder_agent_id: input.builder,
                    site_id: input.site_id,
                    spec: input.spec,
                },
                maximum,
            )?))
        })
    }
}
