//! Scope-bound admission, worker polling, and deterministic topological settlement
//! lifecycle methods for [`PaidParallelRuleRunner`] (#9174).

use super::{
    Admission, AtomicBool, BatchRange, BoundedWorkerSandboxV1, CancellationPort,
    CapturedFailureAudit, DecodeCheck, DeferredPreparedCall, FrozenRows, InFlightEntry,
    InFlightKind, InFlightWorkerState, LogicalUsage, MemoryReservation, MeteredWorkerOutcomeV1,
    ModuleCallErrorCode, Ordering, PaidControlBacking, PaidParallelRuleRunner, PaidRuleBudgetError,
    PaidRuleBudgetScope, PaidRuleFailureKind, ParallelAdmit, ParallelCompletionPayload,
    ParallelRuleCompletion, ParallelRuleTicket, PolledSlot, PortError, RecordedRuleCallReceipt,
    RefCell, ReservedValue, RetainedRuleRows, SerialCallSite, Sink, SpawnedMeteredWorkerStartV1,
    VerifiedUsageFrameV1, WorkerCallSlot, WorkerExecutionErrorV1, prepare_paid_rule_call,
    reserve_vec_push, size_of, try_alloc_string, upper_for_owned,
};

impl PaidParallelRuleRunner<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn admit_on_scope<B: PaidControlBacking>(
        &mut self,
        scope: &mut PaidRuleBudgetScope<'_, B>,
        stop: &AtomicBool,
        node_index: usize,
        site: &SerialCallSite<'_>,
        batch: BatchRange,
        inputs: &[&[u64]],
        has_unsettled_earlier: bool,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<ParallelAdmit<ParallelRuleTicket>, PaidRuleBudgetError> {
        if self.poisoned {
            return Err(PortError::Refused.into());
        }
        if self.is_cancelled(stop) {
            return Err(PortError::Cancelled.into());
        }

        let (call, upper, retained_call_fee) = match self.deferred_prepared.take() {
            Some(d) if d.node_index == node_index && d.batch == batch => {
                (d.call, d.upper, d.retained_call_fee)
            }
            Some(_) => return Err(PortError::InvalidData.into()),
            None => {
                if has_unsettled_earlier && let Some(cap) = self.max_concurrent_host_bytes {
                    let conservative = usize::try_from(
                        site.module_limits
                            .max_mem_bytes
                            .saturating_add(site.effective.request_bytes)
                            .saturating_add(site.effective.output_bytes),
                    )
                    .unwrap_or(usize::MAX);
                    if self
                        .in_flight_host_bytes
                        .checked_add(conservative)
                        .is_none_or(|t| t > cap)
                    {
                        self.wait_for_earlier_count = self.wait_for_earlier_count.saturating_add(1);
                        return Ok(ParallelAdmit::WaitForEarlier);
                    }
                }

                scope.charge_replay_work(
                    stop,
                    (self.instance_rates.len() as u64).saturating_add(1),
                    site.node.instance_id.len() as u64,
                )?;
                if !self.instance_rate_has_room(
                    &site.node.instance_id,
                    site.module_limits.max_call_rate,
                ) {
                    return if has_unsettled_earlier {
                        self.enqueue_deferred_admit_error(
                            scope,
                            stop,
                            node_index,
                            PaidRuleFailureKind::CallRateExceeded,
                            PortError::Limit,
                        )
                    } else {
                        Err(self.record_rate_exceeded())
                    };
                }
                let (prepared, fee) = match prepare_paid_rule_call(
                    self.worker,
                    &self.cbor_work,
                    scope,
                    stop,
                    site,
                    batch,
                    inputs,
                    cancellation,
                ) {
                    Ok(pair) => pair,
                    Err(PaidRuleBudgetError::Logical(port))
                        if has_unsettled_earlier && port != PortError::Cancelled =>
                    {
                        return self.enqueue_deferred_admit_error(
                            scope,
                            stop,
                            node_index,
                            PaidRuleFailureKind::Logical(port),
                            port,
                        );
                    }
                    Err(err) => return Err(err),
                };
                let owned = prepared.into_owned();
                let bound = upper_for_owned(&owned);
                (owned, bound, fee)
            }
        };
        if !self.instance_rate_has_room(&site.node.instance_id, site.module_limits.max_call_rate) {
            drop((call, retained_call_fee));
            return if has_unsettled_earlier {
                self.enqueue_deferred_admit_error(
                    scope,
                    stop,
                    node_index,
                    PaidRuleFailureKind::CallRateExceeded,
                    PortError::Limit,
                )
            } else {
                Err(self.record_rate_exceeded())
            };
        }
        let host_bytes = usize::try_from(
            call.request()
                .limits
                .max_mem_bytes
                .saturating_add(call.request_bytes())
                .saturating_add(call.request().limits.max_output_bytes),
        )
        .map_err(|_| PortError::Limit)?;
        let host_saturated = self.max_concurrent_host_bytes.is_some_and(|cap| {
            self.in_flight_host_bytes
                .checked_add(host_bytes)
                .is_none_or(|t| t > cap)
        });
        if host_saturated && !has_unsettled_earlier {
            return Err(PortError::Limit.into());
        }
        if host_saturated
            || !scope.try_reserve_parallel_logical(stop, upper, has_unsettled_earlier)?
        {
            self.wait_for_earlier_count = self.wait_for_earlier_count.saturating_add(1);
            self.deferred_prepared = Some(DeferredPreparedCall {
                node_index,
                batch,
                call,
                upper,
                retained_call_fee,
            });
            return Ok(ParallelAdmit::WaitForEarlier);
        }

        // `upper` is now reserved on `scope.ledger`: release on any pre-push failure.
        let dispatch_res = (|| -> Result<ParallelRuleTicket, PaidRuleBudgetError> {
            self.commit_instance_rate(
                scope,
                stop,
                &site.node.instance_id,
                site.module_limits.max_call_rate,
            )?;
            let failure_fee = scope.reserve_host_ordinary(stop, 4096 + 512)?;
            self.reserve_in_flight_slot(scope, stop)?;

            let executable = self.executable_copy().inspect_err(|_| {
                self.record_first_audit(CapturedFailureAudit {
                    kind: PaidRuleFailureKind::SandboxUnavailable,
                    delivery_audit: None,
                    failure_audit: None,
                });
            })?;
            let limits = self.worker_limits_copy();
            let worker_stop = self.worker.cancelled;

            let state = {
                let admission = Admission {
                    ctx: RefCell::new(scope.backing_mut()),
                    first: RefCell::new(None),
                };
                let mut sandbox = BoundedWorkerSandboxV1 {
                    executable,
                    limits,
                    allocator: &admission,
                    cancelled: worker_stop,
                };
                let mut cancelled = || stop.load(Ordering::Acquire) || !admission.work(0, 0);
                let mut work = |v, b| admission.work(v, b);
                let start =
                    sandbox.spawn_audited_usage_v1(call.request(), &mut cancelled, &mut work);
                let ctrl_err = admission.first.borrow_mut().take();
                match start {
                    SpawnedMeteredWorkerStartV1::Spawned(mut child) => {
                        #[cfg(test)]
                        self.spawned_trace.record(&child);
                        if let Some(err) = ctrl_err {
                            child.abort_v1();
                            self.record_first_audit(CapturedFailureAudit {
                                kind: PaidRuleFailureKind::Control,
                                delivery_audit: None,
                                failure_audit: None,
                            });
                            return Err(err.into());
                        }
                        InFlightWorkerState::Running(child)
                    }
                    SpawnedMeteredWorkerStartV1::Failed(failure) => {
                        if let Some(err) = ctrl_err {
                            self.record_first_audit(CapturedFailureAudit {
                                kind: PaidRuleFailureKind::Control,
                                delivery_audit: None,
                                failure_audit: Some(failure_fee.retain(failure)),
                            });
                            return Err(err.into());
                        }
                        InFlightWorkerState::ImmediateFailure(failure)
                    }
                }
            };

            let ticket_id = self.next_ticket_id;
            self.next_ticket_id = self.next_ticket_id.saturating_add(1);
            self.in_flight.push(InFlightEntry {
                ticket_id,
                node_index,
                kind: InFlightKind::Worker {
                    slot: WorkerCallSlot {
                        batch,
                        call,
                        upper,
                        failure_fee,
                        retained_call_fee,
                    },
                    host_bytes,
                    state,
                },
            });
            self.in_flight_host_bytes = self.in_flight_host_bytes.saturating_add(host_bytes);
            let live_workers = self
                .in_flight
                .iter()
                .filter(|e| matches!(e.kind, InFlightKind::Worker { .. }))
                .count();
            self.peak_in_flight = self.peak_in_flight.max(live_workers);
            Ok(ParallelRuleTicket {
                ticket_id,
                node_index,
            })
        })();

        if dispatch_res.is_err() {
            scope.release_parallel_logical(upper);
            self.poison_preserve_inflight();
        }
        dispatch_res.map(ParallelAdmit::Dispatched)
    }

    pub(super) fn poll_one_on_scope<B: PaidControlBacking>(
        &mut self,
        scope: &mut PaidRuleBudgetScope<'_, B>,
        stop: &AtomicBool,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<Option<(usize, ParallelRuleCompletion)>, PaidRuleBudgetError> {
        if self.poisoned || self.in_flight.is_empty() {
            return Err(PortError::Refused.into());
        }
        if self.is_cancelled(stop) {
            return Err(PortError::Cancelled.into());
        }
        cancellation.check()?;
        scope.charge_replay_work(stop, 1, 0)?;

        let max_decode_owned = self.worker.maximum_owned;
        let worker_stop = self.worker.cancelled;
        let mut ready: Option<PolledSlot> = None;
        let mut poll_ctrl_err = None;

        for (pos, entry) in self.in_flight.iter_mut().enumerate() {
            match &mut entry.kind {
                InFlightKind::DeferredAdmitError { .. }
                | InFlightKind::Worker {
                    state: InFlightWorkerState::ImmediateFailure(_),
                    ..
                } => {
                    ready = Some((pos, None, None));
                    break;
                }
                InFlightKind::Worker {
                    state: InFlightWorkerState::Running(child),
                    ..
                } => {
                    let admission = Admission {
                        ctx: RefCell::new(scope.backing_mut()),
                        first: RefCell::new(None),
                    };
                    let mut sink = Sink {
                        admission: &admission,
                        maximum: max_decode_owned,
                        raw: None,
                    };
                    let mut cancelled = || stop.load(Ordering::Acquire) || !admission.work(0, 0);
                    let mut work = |v, b| admission.work(v, b);
                    if let Some(outcome) =
                        child.try_poll_v1(worker_stop, &mut sink, &mut cancelled, &mut work)
                    {
                        poll_ctrl_err = admission.first.borrow_mut().take();
                        ready = Some((pos, Some(outcome), sink.raw));
                        break;
                    }
                    if let Some(ctrl_err) = admission.first.borrow_mut().take() {
                        self.record_first_audit(CapturedFailureAudit {
                            kind: PaidRuleFailureKind::Control,
                            delivery_audit: None,
                            failure_audit: None,
                        });
                        self.poison_preserve_inflight();
                        return Err(ctrl_err.into());
                    }
                }
            }
        }

        let Some((pos, polled_outcome, raw)) = ready else {
            return Ok(None);
        };

        let entry = self.in_flight.remove(pos);
        self.in_flight_host_bytes = self.in_flight_host_bytes.saturating_sub(entry.host_bytes());
        let node_index = entry.node_index;

        if let Some(ctrl_err) = poll_ctrl_err {
            if let InFlightKind::Worker { slot, .. } = entry.kind {
                let (delivery_audit, failure_audit) = match polled_outcome {
                    Some(MeteredWorkerOutcomeV1::Delivered(f)) => (Some(f), None),
                    Some(MeteredWorkerOutcomeV1::Failed(f)) => {
                        (None, Some(slot.failure_fee.retain(f)))
                    }
                    None => (None, None),
                };
                self.record_first_audit(CapturedFailureAudit {
                    kind: PaidRuleFailureKind::Control,
                    delivery_audit,
                    failure_audit,
                });
                scope.release_parallel_logical(slot.upper);
            }
            drop(raw);
            self.poison_preserve_inflight();
            return Err(ctrl_err.into());
        }

        let payload = match entry.kind {
            InFlightKind::DeferredAdmitError { kind, port, .. } => {
                ParallelCompletionPayload::DeferredAdmitError { kind, port }
            }
            InFlightKind::Worker { slot, state, .. } => {
                let outcome = match state {
                    InFlightWorkerState::ImmediateFailure(failure) => {
                        MeteredWorkerOutcomeV1::Failed(failure)
                    }
                    InFlightWorkerState::Running(_) => polled_outcome.ok_or(PortError::Refused)?,
                };
                ParallelCompletionPayload::Worker { slot, outcome, raw }
            }
        };

        Ok(Some((
            node_index,
            ParallelRuleCompletion {
                node_index,
                payload,
            },
        )))
    }

    fn fail_delivered_settlement<B: PaidControlBacking>(
        &mut self,
        scope: &mut PaidRuleBudgetScope<'_, B>,
        upper: LogicalUsage,
        frame: VerifiedUsageFrameV1,
        err: PaidRuleBudgetError,
    ) -> PaidRuleBudgetError {
        let kind = match &err {
            PaidRuleBudgetError::Control(_) => PaidRuleFailureKind::Control,
            PaidRuleBudgetError::Logical(p) => PaidRuleFailureKind::Logical(*p),
        };
        self.record_first_audit(CapturedFailureAudit {
            kind,
            delivery_audit: Some(frame),
            failure_audit: None,
        });
        scope.release_parallel_logical(upper);
        self.poison_preserve_inflight();
        err
    }

    pub(super) fn settle_on_scope<B: PaidControlBacking>(
        &mut self,
        scope: &mut PaidRuleBudgetScope<'_, B>,
        stop: &AtomicBool,
        node_index: usize,
        site: &SerialCallSite<'_>,
        completion: ParallelRuleCompletion,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<RetainedRuleRows, PaidRuleBudgetError> {
        if self.poisoned || completion.node_index != node_index {
            let upper = completion.upper();
            drop(completion);
            if upper != LogicalUsage::default() {
                scope.release_parallel_logical(upper);
            }
            self.poison_preserve_inflight();
            return Err(PortError::Refused.into());
        }

        let (slot, outcome, raw) = match completion.payload {
            ParallelCompletionPayload::DeferredAdmitError { kind, port } => {
                self.record_first_audit(CapturedFailureAudit {
                    kind,
                    delivery_audit: None,
                    failure_audit: None,
                });
                self.poison_preserve_inflight();
                return Err(port.into());
            }
            ParallelCompletionPayload::Worker { slot, outcome, raw } => (slot, outcome, raw),
        };
        let WorkerCallSlot {
            batch,
            call,
            upper,
            failure_fee,
            retained_call_fee,
        } = slot;

        // 1. Inspect worker failure BEFORE post-delivery cancellation so a
        //    concurrent stop flag cannot mask a deterministic VM trap.
        let frame = match outcome {
            MeteredWorkerOutcomeV1::Failed(failure) => {
                let (kind, port) = match &failure.cause {
                    WorkerExecutionErrorV1::Host(host)
                        if host.legacy_failure().code == ModuleCallErrorCode::Interrupted
                            && self.is_cancelled(stop) =>
                    {
                        (
                            PaidRuleFailureKind::Logical(PortError::Cancelled),
                            PortError::Cancelled,
                        )
                    }
                    WorkerExecutionErrorV1::Host(host)
                        if host.legacy_failure().code == ModuleCallErrorCode::Timeout =>
                    {
                        (
                            PaidRuleFailureKind::SandboxUnavailable,
                            PortError::Unavailable,
                        )
                    }
                    _ => (
                        PaidRuleFailureKind::Logical(PortError::Refused),
                        PortError::Refused,
                    ),
                };
                self.record_first_audit(CapturedFailureAudit {
                    kind,
                    delivery_audit: None,
                    failure_audit: Some(failure_fee.retain(failure)),
                });
                scope.release_parallel_logical(upper);
                self.poison_preserve_inflight();
                return Err(port.into());
            }
            MeteredWorkerOutcomeV1::Delivered(frame) => frame,
        };

        // 3. Post-delivery cancellation, usage-frame verification, and strict
        //    CBOR result decoding before settling logical counters.
        let pre_settle = (|| -> Result<
            (
                FrozenRows,
                MemoryReservation,
                LogicalUsage,
                MemoryReservation,
                RecordedRuleCallReceipt,
            ),
            PaidRuleBudgetError,
        > {
            if self.is_cancelled(stop) {
                return Err(PortError::Cancelled.into());
            }
            cancellation.check()?;
            let raw_buf = raw.ok_or(PortError::InvalidData)?;
            let usage = frame.usage;
            if usage.fuel_limit != upper.fuel
                || usage.fuel_used >= usage.fuel_limit
                || usage.output_bytes != raw_buf.bytes.len() as u64
            {
                return Err(PortError::InvalidData.into());
            }

            let columns = {
                let admission = Admission {
                    ctx: RefCell::new(scope.backing_mut()),
                    first: RefCell::new(None),
                };
                let mut check = DecodeCheck {
                    admission: &admission,
                    stop,
                    worker_stop: self.worker.cancelled,
                    inner: cancellation,
                };
                let decoded = call.into_columns(site, &raw_buf.bytes, &mut check);
                if let Some(first) = admission.first.borrow_mut().take() {
                    return Err(first.into());
                }
                decoded?
            };
            drop((raw_buf.bytes, retained_call_fee));

            let receipt_bytes = size_of::<ReservedValue<RecordedRuleCallReceipt>>()
                .checked_add(site.group_id.len())
                .and_then(|n| n.checked_add(site.node.node_id.len()))
                .and_then(|n| n.checked_add(site.node.instance_id.len()))
                .ok_or(PortError::Limit)?;
            let receipt_fee = reserve_vec_push(&mut self.receipts, scope, stop, receipt_bytes)?;

            let actual = LogicalUsage {
                fuel: usage.fuel_used,
                output_bytes: usage.output_bytes,
                ..upper
            };
            let receipt = RecordedRuleCallReceipt {
                group_id: try_alloc_string(site.group_id)?,
                node_id: try_alloc_string(&site.node.node_id)?,
                instance_id: try_alloc_string(&site.node.instance_id)?,
                batch,
                delivery: frame,
                logical: actual,
            };
            Ok((columns, raw_buf.fee, actual, receipt_fee, receipt))
        })();

        let (columns, decode_fee, actual, receipt_fee, receipt) =
            pre_settle.map_err(|err| self.fail_delivered_settlement(scope, upper, frame, err))?;

        scope
            .settle_parallel_logical(stop, upper, actual)
            .map_err(|err| self.fail_delivered_settlement(scope, upper, frame, err))?;

        self.receipts.push(receipt_fee.retain(receipt));
        Ok(RetainedRuleRows::new(decode_fee.retain(columns)))
    }
}
