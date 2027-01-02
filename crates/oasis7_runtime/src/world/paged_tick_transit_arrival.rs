//! Preserve the native ordering of the group guard, per-job probes and
//! close. The test sink borrows this same frame from freeze through routing.
use super::*;
use crate::domains::industrial::phase4_wave2_adapter as corridor;
use crate::domains::peacetime_coordination_adapter as peacetime;

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn begin_arrivals(&mut self) -> Result<()> {
        self.ensure_tick_journal_stage()?;
        self.contribute(|ctx| {
            let _m = ctx.memory_budget().reserve(256, MemoryClass::Ordinary)?;
            let work = |v, b| ctx.charge_work(v, b);
            if corridor::is_phase4_wave2_corridor_mode_active_metered(&self.base.state, work)? {
                return Err(PagedActionError::Unsupported(
                    "phase4 wave2 corridor logistics evidence requires hot settlement",
                ));
            }
            Ok(())
        })
    }

    pub(super) fn check_arrival(&self, job: &MaterialTransitJobState) -> Result<()> {
        if job.distance_km > 0
            && self.base.state.count_active_mounted_drones_for_routes(
                &job.requester_agent_id,
                &job.from_ledger,
                job.route_id.as_deref(),
                &job.route_ids,
            ) > 0
        {
            self.contribute(|_| {
                Err(PagedActionError::Unsupported(
                    "mounted logistics drone wear requires hot settlement",
                ))
            })?;
        }
        self.contribute(|ctx| {
            let _m = ctx.memory_budget().reserve(256, MemoryClass::Ordinary)?;
            let work = |v, b| ctx.charge_work(v, b);
            if peacetime::is_phase4_wave3_peacetime_mode_active_metered(&self.base.state, work)? {
                return Err(PagedActionError::Unsupported(
                    "phase4 wave3 peacetime transit evidence requires hot settlement",
                ));
            }
            Ok(())
        })
    }

    pub(super) fn close_arrivals(&mut self) -> Result<()> {
        self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            Ok(())
        })?;
        self.transit.completion.closed = true;
        Ok(())
    }
}

#[cfg(all(
    test,
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
mod paid {
    use super::super::super::super::rule_plan::{
        RuntimeRuleDomainPort, transit_loss_port::MultiStagePagedRulePort,
    };
    use super::*;
    use crate::world::rules::transit_loss_rule_adapter::transit_loss_source_descriptor_v1;
    use oasis7_wasm_abi::rule_plan::RuleDescriptorRefV1;
    use oasis7_wasm_orchestrator::{ExecutionBinding, FrozenRows, PortError, SinkPort};

    type Outcome<T> = std::result::Result<T, PortError>;

    struct Terminal<F>(F);

    impl<F> SinkPort for Terminal<F>
    where
        F: FnMut(&ExecutionBinding, &RuleDescriptorRefV1, &FrozenRows) -> Outcome<()>,
    {
        fn stage(
            &mut self,
            binding: &ExecutionBinding,
            sink: &RuleDescriptorRefV1,
            rows: &FrozenRows,
        ) -> Outcome<()> {
            (self.0)(binding, sink, rows)
        }
    }

    fn failure(error: PagedActionError) -> PortError {
        match error {
            PagedActionError::Page(_) => PortError::Limit,
            _ => PortError::Refused,
        }
    }

    impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
    where
        R: MerkleNodeReader + ValueNodeReader + Send + Sync,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        // For the nonempty sealed-worker fixture only. The returned sink
        // holds exclusive borrows of the frame and port across all batches.
        // Freeze changes the port digest, so derive the point exactly once.
        pub(in super::super::super::super) fn freeze_paid_arrivals(
            &mut self,
            port: &mut MultiStagePagedRulePort<'_>,
            mut binding: ExecutionBinding,
            worker: &mut RawCommandWorker<'_>,
            maximum: usize,
            max_rows: usize,
        ) -> Outcome<(ExecutionBinding, FrozenRows, impl SinkPort)> {
            binding.candidate_read_point = self
                .compute_rule_candidate_read_point(port, maximum)
                .map_err(failure)?;
            let source = transit_loss_source_descriptor_v1();
            let frozen = port.freeze_group(self, &binding, &source, max_rows, 3)?;
            if frozen.row_count() == 0 {
                return Err(PortError::Refused);
            }
            let terminal = Terminal(
                move |b: &ExecutionBinding, d: &RuleDescriptorRefV1, r: &FrozenRows| {
                    let adapter = port.take_transit_adapter()?;
                    let (jobs, losses) = adapter.into_paid_terminal(b, d, r)?;
                    self.begin_arrivals().map_err(failure)?;
                    let start = self.arrival_count()?;
                    for (job, &loss) in jobs.iter().zip(losses) {
                        self.check_arrival(job).map_err(failure)?;
                        let loss = i64::try_from(loss).map_err(|_| PortError::InvalidData)?;
                        self.complete_transit(job, maximum, || loss)
                            .map_err(failure)?;
                    }
                    self.close_arrivals().map_err(failure)?;
                    // paid_batches has charged one original per row. Compare
                    // the real append delta before routing, never charge twice.
                    if self.arrival_count()?.checked_sub(start) != Some(jobs.len()) {
                        return Err(PortError::InvalidData);
                    }
                    self.route_system_tail(start, worker, maximum)
                        .map_err(|_| PortError::Refused)?;
                    Ok(())
                },
            );
            Ok((binding, frozen, terminal))
        }

        fn arrival_count(&self) -> Outcome<usize> {
            self.contribute(|ctx| {
                ctx.charge_work(1, 0)?;
                let stage = self.commands.stage.as_ref().ok_or_else(invalid)?;
                Ok(stage.private_event_count())
            })
            .map_err(failure)
        }

        pub(in super::super::super::super) fn arrival_sla(&self) -> Option<&LogisticsSlaMetrics> {
            self.transit.completion.metrics.as_ref()
        }
    }
}
