//! Private comparison only. No production issuer, execution registration or
//! fallback. A future issuer must supply the canonical cut and approved route
//! independently of the historical selection and of the request being run.
use super::release::Release;
use super::*;
use crate::world::{
    governed_rule_plan_binding::GovernedRuleCut,
    paged_actions::commands::authorization::tick::manifest_hash::ManifestHashSource,
    rule_plan_activation_history::{Cut, History, HistoryError, Scope},
    rule_plan_candidate::matches_manifest,
};
use oasis7_wasm_abi::{
    ModuleLimits,
    rule_plan::{EXECUTION_VERSION_RULE_PLAN_V2, resolve_execution_version_spec_v1},
};

const VISITS: u64 = 64;
const WIDTH: u64 = 256;
const FIXED: usize = size_of::<Evidence<'static>>() + size_of::<ModuleLimits>();
const BYTES: u64 = 2 * FIXED as u64 + 96 * WIDTH;

// Minimum remaining capacity on the continuing page. This check cannot
// transfer IO rights or refund work. The memory is already held separately.
// A failed final check invalidates the entire private candidate.
#[derive(Clone, Copy, Default, PartialEq)]
pub(in crate::world) struct CommitControl {
    visits: u64,
    work_bytes: u64,
    nodes: u64,
    read_bytes: u64,
    write_bytes: u64,
    operations: u64,
}

impl CommitControl {
    pub(in crate::world) fn verify(
        self,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
        stop: &AtomicBool,
    ) -> Result<(), Failure> {
        check(stop)?;
        let floor = ControlBudgetFloor {
            visits: self.visits,
            work_bytes: self.work_bytes,
            ordinary_bytes: 0,
            nodes: self.nodes,
            read_bytes: self.read_bytes,
            write_bytes: self.write_bytes,
            operations: self.operations,
        };
        ctx.with_protected_work(floor, |view| view.check())?;
        check(stop)
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Meter<'a> {
    version: u32,
    digest: [u8; 32],
    limits: &'a ModuleLimits,
    max_bytes: usize,
    visits: u64,
    bytes: u64,
    depth: usize,
    keys: usize,
    key_bytes: usize,
    commit: LogicalUsage,
    commit_memory: usize,
    commit_control: CommitControl,
}

#[derive(Clone, Copy, PartialEq)]
struct Selection<'a> {
    cut: GovernedRuleCut<'a>,
    chain: &'a str,
    genesis: &'a str,
    activation: [u8; 32],
    effective: u64,
    rolled_back: bool,
    execution: [u8; 32],
    post_fifo: bool,
    stage: &'a str,
    module: &'static str,
    version: &'static str,
    origin: &'static str,
    instance: &'a str,
    manifest: [u8; 32],
    artifact: [u8; 32],
    meter: Meter<'a>,
}

fn bounded(value: &str) -> bool {
    (1..=WIDTH as usize).contains(&value.len()) && !value.trim().is_empty()
}

impl Selection<'_> {
    fn bounded(&self) -> bool {
        let scope = self.cut.scope;
        [
            scope.world_id,
            scope.branch_id,
            scope.profile_id,
            self.chain,
            self.genesis,
            self.stage,
            self.module,
            self.version,
            self.origin,
            self.instance,
        ]
        .into_iter()
        .all(bounded)
    }
}

// The bounded projection is a cross-check only. It does not authenticate
// block inclusion, range completeness or the activation core. In particular,
// the private execution digest is not a version ID and the World commitment
// is not the module manifest checked later by Release.
struct Projection<'a> {
    history: History<'a>,
    max_records: usize,
    selected_index: usize,
    approved_world: [u8; 32],
}

impl Projection<'_> {
    fn verify(
        &self,
        route: &Selection<'_>,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
        stop: &AtomicBool,
        base: &crate::World,
    ) -> Result<(), Failure> {
        check(stop)?;
        let scope = route.cut.scope;
        let target = Cut {
            scope: Scope {
                world: scope.world_id,
                branch: scope.branch_id,
                profile: scope.profile_id,
            },
            height: route.cut.height,
            block: route.cut.block_hash,
        };
        let picked = self
            .history
            .select_paid(target, self.max_records, ctx)
            .map_err(|error| match error {
                HistoryError::Invalid => Failure::Invalid,
                HistoryError::Control(error) => Failure::from(error),
            })?;
        check(stop)?;
        ctx.charge_work(16, 4096)?;
        // Require an explicit effective step, not the anchor or a pending
        // announcement. The selector already checked uniqueness and ordering.
        let step = self
            .history
            .transitions
            .get(self.selected_index)
            .ok_or(Failure::Invalid)?;
        if step.next != picked
            || step.effective != route.effective
            || picked.activation != route.activation
            || picked.manifest != self.approved_world
            || picked.metering != route.meter.digest
            || picked.version != EXECUTION_VERSION_RULE_PLAN_V2
            || resolve_execution_version_spec_v1(picked.version).is_some()
        {
            return Err(Failure::Invalid);
        }
        verify_world(base, &picked.manifest, ctx)?;
        check(stop)
    }
}

// Use the typed read error while it is still available. Memory pressure
// between releasing the index and reserving the hash output is a budget
// failure, not an invalid historical commitment.
fn verify_world(
    base: &crate::World,
    expected: &[u8; 32],
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<(), Failure> {
    let source = ManifestHashSource::World(&base.manifest);
    let matched = ctx
        .contribute(|ctx| matches_manifest(source, expected, ctx))
        .map_err(super::release::failure)?;
    matched.then_some(()).ok_or(Failure::Invalid)
}

// Keep the approved signed identity separate. Release::verify compares it to
// the actual manifest and signer on this frame after the selection matches.
pub(in crate::world) struct Evidence<'a> {
    projection: Projection<'a>,
    approved: Selection<'a>,
    selected: Selection<'a>,
    release: Release<'a>,
}

pub(in crate::world) struct Protected<'a> {
    pub admission: Admission<'a>,
    pub release: Release<'a>,
    pub work: CanonicalCborWorkV1,
    pub ledger: LogicalBudgetArithmetic,
    pub commit_memory: MemoryReservation,
    pub commit_control: CommitControl,
}

impl<'a> Evidence<'a> {
    /// Reserve an additional logical allowance for commit preparation.
    /// Independently hold the approved ordinary bytes in the same pool.
    /// This is capacity only, without IO rights or verified actuals.
    /// Earlier obligations stay outstanding. Only the owner may later settle
    /// this bound against independently verified commit preparation usage.
    pub(in crate::world) fn protect<D: SystemDecision>(
        self,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
        stop: &AtomicBool,
        base: &crate::World,
        ledger: LogicalBudgetArithmetic,
    ) -> Result<Protected<'a>, Failure> {
        self.projection.verify(&self.approved, ctx, stop, base)?;
        let meter = self.approved.meter;
        let (admission, release, work) = self.resolve::<D>(ctx, stop, base)?;
        let mut scope = PaidRuleBudgetScope::new_with_ledger(ctx, ledger)?;
        if !scope.try_reserve_parallel_logical(stop, meter.commit, false)? {
            return Err(Failure::Budget(PortError::Limit.into()));
        }
        let ledger = scope.into_ledger();
        check(stop)?;
        let commit_memory = ctx.contribute(|ctx| {
            ctx.charge_work(1, meter.commit_memory as u64)?;
            PaidControlBacking::reserve_ordinary(ctx, meter.commit_memory)
        })?;
        meter.commit_control.verify(ctx, stop)?;
        Ok(Protected {
            admission,
            release,
            work,
            ledger,
            commit_memory,
            commit_control: meter.commit_control,
        })
    }

    fn resolve<D: SystemDecision>(
        self,
        ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
        stop: &AtomicBool,
        base: &crate::World,
    ) -> Result<(Admission<'a>, Release<'a>, CanonicalCborWorkV1), Failure> {
        check(stop)?;
        // Prepay both sets of bounded text scans and comparisons, including
        // the additional fixed frame, route and release checks below.
        ctx.charge_work(VISITS, BYTES)?;
        let route = self.approved;
        let current = &base.chain_resource_manifest;
        if !route.bounded()
            || !self.selected.bounded()
            || self.selected != route
            || route.cut.scope.world_id != current.world_id
            || route.chain != current.chain_id
            || Some(route.genesis) != current.genesis_ref.as_deref()
            || route.effective > route.cut.height
            || route.rolled_back
            || route.meter.commit == LogicalUsage::default()
            || route.meter.commit_memory == 0
            || route.meter.commit_control == CommitControl::default()
            || !route.post_fifo
            || route.stage != "decision_v1"
            || route.module != D::MODULE
            || route.version != D::VERSION
            || route.origin != D::ORIGIN
            || route.instance != self.release.instance
            || route.manifest != *self.release.manifest_hash
        {
            return Err(Failure::Invalid);
        }
        check(stop)?;
        let meter = route.meter;
        let admission = Admission {
            module: route.module,
            version: route.version,
            origin: route.origin,
            digest: route.artifact,
            max_bytes: meter.max_bytes,
            limits: meter.limits,
        };
        let work = CanonicalCborWorkV1 {
            visits_remaining: meter.visits,
            bytes_remaining: meter.bytes,
            max_depth: meter.depth,
            max_map_keys: meter.keys,
            max_key_bytes: meter.key_bytes,
        };
        Ok((admission, self.release, work))
    }
}

#[cfg(test)]
#[path = "../../tests/unit/paid_decision_history_tests.rs"]
pub(in crate::world) mod tests;
