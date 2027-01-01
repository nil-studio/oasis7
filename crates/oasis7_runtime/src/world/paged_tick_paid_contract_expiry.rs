//! Closed post-FIFO delivery for an independently admitted release. No
//! caller-supplied clock, session, decisions or transferable selection.
use super::super::super::rule_plan::{clone_raw_worker, copy_cbor_work};
use super::*;
use crate::domains::institutions::economic_contract_expiry::Candidate;
use crate::world::capability_authorization_command_stage::RawCommandWorker;
use crate::world::paid_rule_budget_scope::decision_batch::{Batch, Failure, history::Evidence};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_wasm_abi::ModuleCallRequest;
use oasis7_wasm_executor::bounded_worker::WorkerExecutableV1;
use oasis7_wasm_orchestrator::LogicalBudgetArithmetic;
use oasis7_world_state::control_page_cbor::ControlPageError;

pub(in super::super::super) struct Delivery<'a> {
    pub evidence: Evidence<'a>,
    pub request: &'a ModuleCallRequest,
    pub worker: RawCommandWorker<'a>,
}

#[derive(Debug)]
pub(in super::super::super) enum Error {
    Decision(Failure),
    Scan(PagedActionError),
    Publication(PagedActionError),
    AfterPublication(Failure),
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// A publication failure can follow earlier private writes. Discard the
    /// whole candidate on error. No native fallback and no public install.
    /// Keep the returned ledger and same-pool commit reserve together until
    /// the private owner discards the candidate. No commit is installed.
    pub(in super::super::super) fn stage_paid_expiries(
        &mut self,
        maximum: usize,
        ledger: LogicalBudgetArithmetic,
        delivery: Delivery<'_>,
        #[cfg(test)] probe: &mut super::tests::PaidProbe<'_>,
    ) -> std::result::Result<ReservedValue<LogicalBudgetArithmetic>, Error> {
        let Delivery {
            evidence,
            request,
            worker,
        } = delivery;
        if !matches!(&worker.executable, WorkerExecutableV1::SealedFd(_)) {
            return Err(Error::Decision(Failure::Invalid));
        }
        let protected = self
            .control
            .with_io(|_, _, _, ctx| {
                evidence.protect::<Candidate<'_>>(ctx, worker.cancelled, self.base, ledger)
            })
            .map_err(Error::Decision)?;
        let now = self.clock.time();
        let mut batch = Batch::new::<Candidate<'_>>(
            self.decision_source(),
            worker.cancelled,
            protected.ledger,
            protected.admission,
            protected.release,
            request,
        )
        .map_err(Error::Decision)?;

        // Keep a typed failure (including paid VM evidence) across the
        // selector's PagedActionError boundary. Every error aborts the scan.
        let mut failure = None;
        let mut reader = &*self;
        let scan = self.contracts.select_due(maximum, &mut reader, |row, _| {
            let candidate = Candidate::new(row, now);
            #[cfg(not(test))]
            let fuel = request.limits.max_gas;
            #[cfg(test)]
            let fuel = probe.before(request, now, &candidate);
            let call = batch.call(
                fuel,
                candidate,
                clone_raw_worker(&worker),
                copy_cbor_work(&protected.work),
            );
            match call {
                Ok((decision, _usage)) => {
                    #[cfg(test)]
                    probe.delivered(_usage, decision.is_some());
                    Ok(decision)
                }
                Err(error) => {
                    failure = Some(error);
                    Err(invalid())
                }
            }
        });
        if let Some(error) = failure {
            #[cfg(test)]
            assert!(batch.finish().is_err());
            return Err(Error::Decision(error));
        }
        let due = scan.map_err(Error::Scan)?;
        #[cfg(test)]
        if probe.cancel_before_finish {
            worker
                .cancelled
                .store(true, std::sync::atomic::Ordering::Release);
        }
        let settled = batch.finish().map_err(Error::Decision)?;
        let floor = protected.commit_control;
        self.control
            .with_io(|_, _, _, ctx| floor.verify(ctx, worker.cancelled))
            .map_err(Error::Decision)?;
        let control = self.control;
        let abort = || {
            control.with_io(|tx, _, _, ctx| {
                let err = || ControlPageError::Invalid("private expiry publication failed");
                let _ = tx.contribute::<(), _>(|_| Err(err()));
                let _ = ctx.contribute::<(), _>(|_| Err(err()));
            });
        };
        if let Err(error) = self.publish_selected_expiries(now, maximum, due) {
            abort();
            return Err(Error::Publication(error));
        }
        #[cfg(test)]
        if probe.cancel_after_publication {
            worker
                .cancelled
                .store(true, std::sync::atomic::Ordering::Release);
        }
        let result = control.with_io(|_, _, _, ctx| floor.verify(ctx, worker.cancelled));
        if let Err(error) = result {
            // Even a worker-side cancellation outside the control callback
            // must make the partially or fully written frame unusable.
            abort();
            return Err(Error::AfterPublication(error));
        }
        Ok(protected.commit_memory.retain(settled))
    }
}
