//! Deterministic execution evidence and non-reentrant control-floor backing
//! for governed `RulePlan` tick prologues (#9173).

use super::{PaidControlBacking, runtime_adapter::RecordedRuleCallReceipt};
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
#[cfg(any(test, feature = "test-support"))]
use crate::world::paged_actions::commands::authorization::tick::rule_plan_bench::host;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryReservation, OrdinaryReservation, ReservedValue};
use oasis7_wasm_abi::{CanonicalCborWorkV1, rule_plan::RuleHashV1};
use oasis7_wasm_orchestrator::LogicalUsage;
use oasis7_world_state::control_page_cbor::{ControlBudgetFloor, ControlPageError};
use sha2::{Digest, Sha256};

const EXECUTION_ID_DOMAIN: &[u8] = b"oasis7.runtime.rule_plan.execution_id.v1";
const EVIDENCE_DIGEST_DOMAIN: &[u8] = b"oasis7.runtime.rule_plan.evidence.v1";

/// Ordered per-group execution evidence recorded in canonical group order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::world) struct VerifiedGroupExecutionEvidence {
    pub group_id: String,
    pub candidate_read_point: RuleHashV1,
    pub frozen_rows: usize,
    pub original_events_start: usize,
    pub original_events_end: usize,
    pub post_event_routes: usize,
    pub post_group_private_events: usize,
}

/// Ordered execution commitment for a governed `RulePlan` prologue, consuming
/// zero business event IDs in `WorldJournal`.
#[derive(Debug)]
pub(in crate::world) struct VerifiedRulePlanExecutionEvidence {
    pub execution_version: &'static str,
    pub activation_id: RuleHashV1,
    pub governing_manifest_hash: RuleHashV1,
    pub metering_schedule_hash: RuleHashV1,
    pub plan_hash: RuleHashV1,
    pub execution_id: RuleHashV1,
    pub time: u64,
    pub initial_journal_height: u64,
    pub groups: Vec<VerifiedGroupExecutionEvidence>,
    pub call_receipts: Vec<ReservedValue<RecordedRuleCallReceipt>>,
    pub used: LogicalUsage,
    pub reserved_live_peak: u64,
    pub(super) _evidence_fee: MemoryReservation,
}

impl VerifiedRulePlanExecutionEvidence {
    /// Deterministic domain-separated SHA-256 commitment over the plan binding,
    /// per-group read points/row counts/event ranges, ordered call receipts
    /// (including verified worker usage-frame digests and actual fuel/bytes),
    /// and settled logical usage counters.
    pub(in crate::world) fn evidence_digest(&self) -> RuleHashV1 {
        let mut h = Sha256::new();
        let put_str = |h: &mut Sha256, s: &str| {
            h.update((s.len() as u64).to_be_bytes());
            h.update(s.as_bytes());
        };
        let put_usage = |h: &mut Sha256, u: &LogicalUsage| {
            h.update(u.calls.to_be_bytes());
            h.update(u.fuel.to_be_bytes());
            h.update(u.work.to_be_bytes());
            h.update(u.input_bytes.to_be_bytes());
            h.update(u.request_bytes.to_be_bytes());
            h.update(u.output_bytes.to_be_bytes());
            h.update(u.live_bytes.to_be_bytes());
            h.update(u.original_events.to_be_bytes());
        };

        h.update(EVIDENCE_DIGEST_DOMAIN);
        put_str(&mut h, self.execution_version);
        h.update(self.activation_id);
        h.update(self.governing_manifest_hash);
        h.update(self.metering_schedule_hash);
        h.update(self.plan_hash);
        h.update(self.execution_id);
        h.update(self.time.to_be_bytes());
        h.update(self.initial_journal_height.to_be_bytes());

        h.update((self.groups.len() as u64).to_be_bytes());
        for g in &self.groups {
            put_str(&mut h, &g.group_id);
            h.update(g.candidate_read_point);
            h.update((g.frozen_rows as u64).to_be_bytes());
            h.update((g.original_events_start as u64).to_be_bytes());
            h.update((g.original_events_end as u64).to_be_bytes());
            h.update((g.post_event_routes as u64).to_be_bytes());
            h.update((g.post_group_private_events as u64).to_be_bytes());
        }

        h.update((self.call_receipts.len() as u64).to_be_bytes());
        for entry in &self.call_receipts {
            let r: &RecordedRuleCallReceipt = entry;
            put_str(&mut h, &r.group_id);
            put_str(&mut h, &r.node_id);
            put_str(&mut h, &r.instance_id);
            h.update(r.batch.first.to_be_bytes());
            h.update(r.batch.rows.to_be_bytes());
            h.update(r.delivery.request_sha256);
            h.update(r.delivery.output_sha256);
            h.update(r.delivery.usage.fuel_limit.to_be_bytes());
            h.update(r.delivery.usage.fuel_used.to_be_bytes());
            h.update(r.delivery.usage.output_bytes.to_be_bytes());
            put_usage(&mut h, &r.logical);
        }

        put_usage(&mut h, &self.used);
        h.update(self.reserved_live_peak.to_be_bytes());
        h.finalize().into()
    }
}

pub(in crate::world) fn compute_rule_execution_id(
    world_id: &str,
    activation_id: RuleHashV1,
    plan_hash: RuleHashV1,
    time: u64,
    initial_journal_height: u64,
    parent_roots_digest: &[u8],
) -> RuleHashV1 {
    let mut h = Sha256::new();
    h.update(EXECUTION_ID_DOMAIN);
    h.update((world_id.len() as u64).to_be_bytes());
    h.update(world_id.as_bytes());
    h.update(activation_id);
    h.update(plan_hash);
    h.update(time.to_be_bytes());
    h.update(initial_journal_height.to_be_bytes());
    h.update((parent_roots_digest.len() as u64).to_be_bytes());
    h.update(parent_roots_digest);
    h.finalize().into()
}

/// Non-reentrant [`PaidControlBacking`] over [`IndexedCommandControl`].
///
/// Holds `floor.ordinary_bytes` in a separate [`OrdinaryReservation`] acquired up
/// front so `IndexedCommandControl`'s `RefCell` is never held across callbacks
/// (`SinkPort::stage` or `TickFrame::run_private_post_event`), while every debit
/// checks `(visits, work_bytes, nodes, read_bytes, write_bytes, operations)`
/// against `floor`.
pub(in crate::world) struct IndexedControlFloorBacking<'a, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader,
{
    control: &'a IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
    visits: u64,
    work_bytes: u64,
    ordinary_bytes: usize,
    nodes: u64,
    read_bytes: u64,
    write_bytes: u64,
    operations: u64,
    poisoned: bool,
    #[cfg(any(test, feature = "test-support"))]
    direct_charge: bool,
    #[cfg(any(test, feature = "test-support"))]
    paired_reserve: Option<bool>,
    #[cfg(any(test, feature = "test-support"))]
    fixed_run: bool,
}

impl<'a, 'io, 'parent, 'ctx, R, W, C> IndexedControlFloorBacking<'a, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(in crate::world) fn new(
        control: &'a IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
        floor: &ControlBudgetFloor,
    ) -> Self {
        Self {
            control,
            visits: floor.visits,
            work_bytes: floor.work_bytes,
            ordinary_bytes: floor.ordinary_bytes,
            nodes: floor.nodes,
            read_bytes: floor.read_bytes,
            write_bytes: floor.write_bytes,
            operations: floor.operations,
            poisoned: false,
            #[cfg(any(test, feature = "test-support"))]
            direct_charge: host::direct_charge(),
            #[cfg(any(test, feature = "test-support"))]
            paired_reserve: host::reserve_arm(),
            #[cfg(any(test, feature = "test-support"))]
            fixed_run: host::fixed_run(),
        }
    }

    fn full_floor(&self) -> ControlBudgetFloor {
        ControlBudgetFloor {
            visits: self.visits,
            work_bytes: self.work_bytes,
            ordinary_bytes: self.ordinary_bytes,
            nodes: self.nodes,
            read_bytes: self.read_bytes,
            write_bytes: self.write_bytes,
            operations: self.operations,
        }
    }

    fn work_floor(&self) -> ControlBudgetFloor {
        ControlBudgetFloor {
            ordinary_bytes: 0,
            ..self.full_floor()
        }
    }

    fn ensure_healthy(&self) -> Result<(), ControlPageError> {
        if self.poisoned {
            return Err(ControlPageError::Poisoned);
        }
        Ok(())
    }

    fn charge_view_work(&mut self, visits: u64, bytes: u64) -> Result<(), ControlPageError> {
        self.ensure_healthy()?;
        let floor = self.work_floor();
        self.control
            .with_io(|_, _, _, ctx| {
                ctx.with_protected_work(floor, |r| r.charge_work(visits, bytes))
            })
            .inspect_err(|_| self.poisoned = true)
    }

    pub(in crate::world) fn lock_ordinary_floor(
        &mut self,
    ) -> Result<OrdinaryReservation, ControlPageError> {
        self.ensure_healthy()?;
        let floor = self.full_floor();
        self.control
            .with_io(|_, _, _, ctx| ctx.with_protected_budget(floor, |_| Ok(())))
            .map(|((), held)| held)
            .inspect_err(|_| {
                self.poisoned = true;
            })
    }

    pub(in crate::world) fn verify_floor_intact(&mut self) -> Result<(), ControlPageError> {
        self.ensure_healthy()?;
        let floor = self.work_floor();
        self.control
            .with_io(|_, _, _, ctx| ctx.with_protected_budget(floor, |r| r.check()))
            .map(|((), _)| ())
            .inspect_err(|_| {
                self.poisoned = true;
            })
    }

    fn poison_underlying(&mut self) {
        self.poisoned = true;
        self.control.with_io(|tx, _, _, ctx| {
            let err = || ControlPageError::Invalid("governed rule-plan execution poisoned");
            let _ = tx.contribute::<(), _>(|_| Err(err()));
            let _ = ctx.contribute::<(), _>(|_| Err(err()));
        });
    }
}

impl<R, W, C> PaidControlBacking for IndexedControlFloorBacking<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<(), ControlPageError> {
        #[cfg(any(test, feature = "test-support"))]
        if self.direct_charge {
            return self.charge_preparation_work(visits, bytes);
        }
        self.charge_view_work(visits, bytes)
    }

    // Both benchmark arms use this debit. Only the specialized preparation
    // adapter calls it directly. Keep the IO borrow inside a single debit.
    #[cfg(any(test, feature = "test-support"))]
    #[inline(always)]
    fn charge_preparation_work(&mut self, visits: u64, bytes: u64) -> Result<(), ControlPageError> {
        if !self.direct_charge {
            return self.charge_view_work(visits, bytes);
        }
        self.ensure_healthy()?;
        let floor = self.work_floor();
        self.control
            .with_io(|_, _, _, ctx| ctx.charge_protected_work(&floor, visits, bytes))
            .inspect_err(|_| self.poisoned = true)
    }

    #[cfg(any(test, feature = "test-support"))]
    fn with_preparation_artifact<T: super::PreparationArtifact>(
        &mut self,
        task: T,
    ) -> Result<T::Output, T> {
        if !self.direct_charge || self.paired_reserve != Some(true) {
            return Err(task);
        }
        let floor = self.work_floor();
        Ok(self
            .control
            .with_io(|_, _, _, page| task.replay(page, floor, &mut self.poisoned)))
    }

    #[cfg(any(test, feature = "test-support"))]
    #[inline]
    fn with_preparation_debits<T: super::PreparationDebitRun>(&mut self, run: T) -> T::Output {
        if !self.direct_charge {
            return run.replay(|v, b| self.charge_view_work(v, b));
        }
        let count = run.debit_count();
        // Request sampling pins grouped floor reuse without pool hints.
        let capture = run.request_sampling();
        // Keep the optional pool hint and dispatch machinery out of the
        // concrete replay. The control page still owns every cancellation
        // poll, floor check, debit, admission and guard release.
        if self.fixed_run {
            let traced = capture.expect("fixed run requires request sampling");
            let floor = self.work_floor();
            return self.control.with_io(|_, _, _, ctx| {
                let mut charge = ctx.protected_work_run(floor);
                host::record_fixed_run(traced, count);
                run.replay(
                    #[inline(always)]
                    |v, b| {
                        self.ensure_healthy()?;
                        charge(v, b).inspect_err(|_| self.poisoned = true)
                    },
                )
            });
        }
        let reuse = capture.is_some() || host::reuse_debit_floor(count);
        // The codec cancellation predicate only reads stop flags. The page
        // still polls its own callback inside each guarded debit as before.
        let floor = self.work_floor();
        self.control.with_io(|_, _, _, ctx| {
            if reuse {
                let mut hint = (capture.is_none() && host::pool_hint())
                    .then(oasis7_proto::memory_budget::OrdinaryZeroHint::default);
                let mut charge = ctx.protected_work_run_with_hint(floor, hint.as_mut());
                if capture != Some(false) {
                    host::record_grouped_run(count, true);
                }
                let result = run.replay(
                    #[inline(always)]
                    |v, b| {
                        self.ensure_healthy()?;
                        charge(v, b).inspect_err(|_| self.poisoned = true)
                    },
                );
                drop(charge);
                if let Some(changes) = hint.and_then(|h| h.observed_changes()) {
                    host::record_pool_hint(changes);
                }
                return result;
            }
            host::record_grouped_run(count, false);
            run.replay(|v, b| {
                self.ensure_healthy()?;
                ctx.charge_protected_work(&floor, v, b)
                    .inspect_err(|_| self.poisoned = true)
            })
        })
    }

    fn charge_work_at_depth(
        &mut self,
        visits: u64,
        bytes: u64,
        depth: usize,
    ) -> Result<(), ControlPageError> {
        self.ensure_healthy()?;
        let floor = self.work_floor();
        self.control
            .with_io(|_, _, _, ctx| {
                ctx.with_protected_work(floor, |r| r.charge_work_at_depth(visits, bytes, depth))
            })
            .inspect_err(|_| {
                self.poisoned = true;
            })
    }

    #[cfg(any(test, feature = "test-support"))]
    fn charge_and_reserve(&mut self, bytes: usize) -> Result<MemoryReservation, ControlPageError> {
        if let Some(paired) = self.paired_reserve {
            host::record_reserve_arm(paired);
            if paired {
                self.ensure_healthy()?;
                let floor = self.work_floor();
                return self
                    .control
                    .with_io(|_, _, _, ctx| {
                        ctx.charge_and_reserve_protected_ordinary(&floor, bytes)
                    })
                    .map(OrdinaryReservation::downgrade)
                    .inspect_err(|_| self.poisoned = true);
            }
        }
        self.charge_work(1, bytes as u64)?;
        self.reserve_ordinary(bytes)
    }

    fn reserve_ordinary(&mut self, bytes: usize) -> Result<MemoryReservation, ControlPageError> {
        self.ensure_healthy()?;
        let floor = self.work_floor();
        self.control
            .with_io(|_, _, _, ctx| ctx.with_protected_work(floor, |r| r.reserve_ordinary(bytes)))
            .map(OrdinaryReservation::downgrade)
            .inspect_err(|_| {
                self.poisoned = true;
            })
    }

    fn restrict_cbor_structure(
        &mut self,
        local: CanonicalCborWorkV1,
    ) -> Result<CanonicalCborWorkV1, ControlPageError> {
        self.ensure_healthy()?;
        let floor = self.work_floor();
        self.control
            .with_io(|_, _, _, ctx| {
                ctx.with_protected_budget(floor, |r| r.restrict_cbor_structure(local))
            })
            .map(|(restricted, _)| restricted)
            .inspect_err(|_| {
                self.poisoned = true;
            })
    }

    fn contribute<T, E: From<ControlPageError>>(
        &mut self,
        op: impl FnOnce(&mut Self) -> Result<T, E>,
    ) -> Result<T, E> {
        struct PoisonGuard<'b, 'a, 'io, 'parent, 'ctx, R, W, C>
        where
            R: MerkleNodeReader + ValueNodeReader,
            W: ValueNodeWriter,
            C: FnMut() -> bool,
        {
            backing: &'b mut IndexedControlFloorBacking<'a, 'io, 'parent, 'ctx, R, W, C>,
            armed: bool,
        }
        impl<R, W, C> Drop for PoisonGuard<'_, '_, '_, '_, '_, R, W, C>
        where
            R: MerkleNodeReader + ValueNodeReader,
            W: ValueNodeWriter,
            C: FnMut() -> bool,
        {
            fn drop(&mut self) {
                if self.armed {
                    self.backing.poison_underlying();
                }
            }
        }

        self.verify_floor_intact()?;
        let mut guard = PoisonGuard {
            backing: self,
            armed: true,
        };
        let value = op(guard.backing)?;
        guard.backing.verify_floor_intact()?;
        guard.armed = false;
        Ok(value)
    }
}
