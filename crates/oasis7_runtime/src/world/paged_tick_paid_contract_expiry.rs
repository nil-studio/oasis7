//! Closed post-FIFO delivery for an independently admitted release. No
//! caller-supplied clock, session, decisions or transferable selection.
use super::super::super::rule_plan::{clone_raw_worker, copy_cbor_work};
use super::*;
use crate::domains::institutions::economic_contract_expiry::Candidate;
use crate::world::capability_authorization_command_stage::RawCommandWorker;
use crate::world::paid_rule_budget_scope::PaidRuleBudgetScope;
use crate::world::paid_rule_budget_scope::decision_batch::history::{CommitControl, Evidence};
use crate::world::paid_rule_budget_scope::decision_batch::{Batch, Failure};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_wasm_abi::ModuleCallRequest;
use oasis7_wasm_executor::bounded_worker::WorkerExecutableV1;
use oasis7_wasm_orchestrator::{LogicalBudgetArithmetic, LogicalUsage};
use oasis7_world_state::control_page_cbor::ControlPageError;
use std::sync::atomic::AtomicBool;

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
    Preparation(PagedActionError),
}

pub(super) struct Staged {
    pub(super) ledger: ReservedValue<LogicalBudgetArithmetic>,
    floor: CommitControl,
    start: usize,
    end: usize,
}

/// Borrow the exact originals from this frame. Neither the state root nor
/// the logical ledger alone grants authority to install or replay a batch.
#[must_use]
pub(in super::super::super) struct Prepared<'frame> {
    originals: &'frame [crate::WorldEvent],
    root: ReservedValue<String>,
    ledger: ReservedValue<LogicalBudgetArithmetic>,
}

impl Prepared<'_> {
    pub(in super::super::super) fn originals(&self) -> &[crate::WorldEvent] {
        self.originals
    }

    pub(in super::super::super) fn root(&self) -> &str {
        &self.root
    }

    pub(in super::super::super) fn ledger(&self) -> &ReservedValue<LogicalBudgetArithmetic> {
        &self.ledger
    }
}

// One original event per frozen expiry. Only the delta appended to the
// same private stage can settle this reservation. The earlier obligations
// (including commit preparation) must survive intact.
struct ExpiryEvents {
    ledger: LogicalBudgetArithmetic,
    prior: LogicalUsage,
    upper: LogicalUsage,
    start: usize,
    _fee: MemoryReservation,
}

impl ExpiryEvents {
    fn reserve(
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
        stop: &AtomicBool,
        ledger: LogicalBudgetArithmetic,
        start: usize,
        count: usize,
    ) -> std::result::Result<Self, Failure> {
        let upper = LogicalUsage {
            original_events: u64::try_from(count).map_err(|_| Failure::Invalid)?,
            ..Default::default()
        };
        let mut scope = PaidRuleBudgetScope::new_with_ledger(ctx, ledger)?;
        if !scope.try_reserve_parallel_logical(stop, upper, false)? {
            return Err(Failure::Invalid);
        }
        let fee = scope.reserve_host_ordinary(stop, size_of::<Self>())?;
        Ok(Self {
            ledger: scope.into_ledger(),
            prior: ledger.outstanding(),
            upper,
            start,
            _fee: fee,
        })
    }

    fn settle(
        self,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
        stop: &AtomicBool,
        end: usize,
    ) -> std::result::Result<LogicalBudgetArithmetic, Failure> {
        let count = end.checked_sub(self.start).ok_or(Failure::Invalid)?;
        let actual = LogicalUsage {
            original_events: u64::try_from(count).map_err(|_| Failure::Invalid)?,
            ..Default::default()
        };
        if actual != self.upper {
            return Err(Failure::Invalid);
        }
        let mut scope = PaidRuleBudgetScope::new_with_ledger(ctx, self.ledger)?;
        scope.settle_parallel_logical(stop, self.upper, actual)?;
        let next = scope.into_ledger();
        if next.outstanding() != self.prior {
            return Err(Failure::Invalid);
        }
        Ok(next)
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Project the configured root while the original commit reservation
    /// is still held. Use the same indexed control and check its remaining
    /// allowance after both the projection and the paid original read.
    pub(in super::super::super) fn prepare_paid_expiries(
        &mut self,
        maximum: usize,
        ledger: LogicalBudgetArithmetic,
        delivery: Delivery<'_>,
        #[cfg(test)] probe: &mut super::tests::PaidProbe<'_>,
    ) -> std::result::Result<Prepared<'_>, Error> {
        let stop = delivery.worker.cancelled;
        let staged = self.stage_paid_expiries(
            maximum,
            ledger,
            delivery,
            #[cfg(test)]
            probe,
        )?;
        let control = self.control;
        let abort = |error| {
            control.with_io(|tx, _, _, ctx| {
                let err = || ControlPageError::Invalid("private expiry preparation failed");
                let _ = tx.contribute::<(), _>(|_| Err(err()));
                let _ = ctx.contribute::<(), _>(|_| Err(err()));
            });
            error
        };
        let root = self
            .prefix_state_root(maximum)
            .map_err(|err| abort(Error::Preparation(err)))?;
        #[cfg(test)]
        if probe.cancel_after_projection {
            stop.store(true, std::sync::atomic::Ordering::Release);
        }
        let stage = self
            .commands
            .stage
            .as_ref()
            .ok_or_else(|| abort(Error::Preparation(invalid())))?;
        let events = stage
            .private_batch_events(control)
            .map_err(|err| abort(Error::Preparation(err)))?;
        let originals = events
            .get(staged.start..)
            .filter(|_| events.len() == staged.end)
            .ok_or_else(|| abort(Error::Preparation(invalid())))?;
        control
            .with_io(|_, _, _, ctx| staged.floor.verify(ctx, stop))
            .map_err(|err| abort(Error::AfterPublication(err)))?;
        Ok(Prepared {
            originals,
            root,
            ledger: staged.ledger,
        })
    }

    /// A publication failure can follow earlier private writes. Discard the
    /// whole candidate on error. No native fallback and no public install.
    /// Keep the returned ledger and same-pool commit reserve together until
    /// the private owner discards the candidate. No commit is installed.
    pub(super) fn stage_paid_expiries(
        &mut self,
        maximum: usize,
        ledger: LogicalBudgetArithmetic,
        delivery: Delivery<'_>,
        #[cfg(test)] probe: &mut super::tests::PaidProbe<'_>,
    ) -> std::result::Result<Staged, Error> {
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
        // Refuse any future commit allowance that also reserves events.
        // Its attribution must be resolved before this separate debit.
        let earlier = ledger.outstanding().original_events;
        if protected.ledger.outstanding().original_events != earlier {
            return Err(Error::Decision(Failure::Invalid));
        }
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
        let control = self.control;
        let count = |frame: &Self| {
            frame
                .commands
                .stage
                .as_ref()
                .map_or(0, |stage| stage.private_event_count())
        };
        let start = count(self);
        let rows = due.len();
        let pending = control
            .with_io(|_, _, _, ctx| {
                let events = if rows == 0 {
                    None
                } else {
                    let stop = worker.cancelled;
                    Some(ExpiryEvents::reserve(ctx, stop, settled, start, rows)?)
                };
                floor.verify(ctx, worker.cancelled)?;
                Ok::<_, Failure>(events)
            })
            .map_err(Error::Decision)?;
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
        let end = count(self);
        let result = control.with_io(|_, _, _, ctx| {
            let next = match pending {
                Some(events) => events.settle(ctx, worker.cancelled, end)?,
                None if end == start => settled,
                None => return Err(Failure::Invalid),
            };
            floor.verify(ctx, worker.cancelled)?;
            Ok::<_, Failure>(next)
        });
        match result {
            Ok(next) => Ok(Staged {
                ledger: protected.commit_memory.retain(next),
                floor,
                start,
                end,
            }),
            Err(error) => {
                // A mismatch or stop after private writes invalidates both owners.
                abort();
                Err(Error::AfterPublication(error))
            }
        }
    }
}

#[cfg(test)]
mod event_tests {
    use super::*;
    use crate::world::paged_actions::tests::{quota, work};
    use crate::world::paid_rule_budget_scope::PaidRuleBudgetError;
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_orchestrator::PortError;

    fn events(original_events: u64) -> LogicalUsage {
        LogicalUsage {
            original_events,
            ..Default::default()
        }
    }

    fn run(limit: u64, end: usize) -> std::result::Result<LogicalBudgetArithmetic, Failure> {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let stop = AtomicBool::new(false);
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1024, || false).unwrap();
        let baseline = memory.used();
        let mut ledger = LogicalBudgetArithmetic::new(events(limit));
        ledger.reserve(events(7)).unwrap();
        ledger.settle(events(7), events(7)).unwrap();
        ledger.reserve(events(1)).unwrap();
        let pending = ExpiryEvents::reserve(&mut ctx, &stop, ledger, 7, 2);
        let result = pending.and_then(|debit| debit.settle(&mut ctx, &stop, end));
        assert_eq!(memory.used(), baseline);
        assert_eq!(ledger.used(), events(7));
        assert_eq!(ledger.outstanding(), events(1));
        result
    }

    #[test]
    fn only_new_expiries_consume_capacity_and_earlier_reservations_survive() {
        let settled = run(10, 9).unwrap();
        assert_eq!(settled.used(), events(9));
        assert_eq!(settled.outstanding(), events(1));
        assert!(matches!(
            run(9, 9),
            Err(Failure::Budget(PaidRuleBudgetError::Logical(
                PortError::Limit
            )))
        ));
    }

    #[test]
    fn a_shrinking_prefix_or_wrong_append_count_cannot_settle() {
        for end in [6, 7, 8, 10] {
            assert!(matches!(run(11, end), Err(Failure::Invalid)));
        }
    }
}
