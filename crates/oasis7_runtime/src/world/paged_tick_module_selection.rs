//! Shared original invocation inventory selection. Borrowed rows are DATA,
//! not subscription matches or actor/Rule/execution authority.
use super::module_read_view::{ModuleReadView, ReadBudget};
use crate::world::paged_actions::PagedActionError;
use crate::world::{module_runtime::ActiveModuleInvocation, paid_diagnostic};
use crate::{ModuleManifest, ModuleRegistry, WorldError};
use oasis7_agent_api::world_action::ModuleInstallTarget;
use oasis7_proto::memory_budget::{
    MemoryBudget, MemoryClass, MemoryReservation, requested_btree_bytes,
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::{collections::BTreeSet, mem::size_of};

#[derive(Debug)]
pub(in crate::world) enum ModulePreparationFailure<B, F> {
    Business(B),
    Fatal(F),
}

#[derive(Debug)]
pub(in crate::world) struct PaidModuleBusinessError {
    error: WorldError,
    _fee: MemoryReservation,
}

impl PaidModuleBusinessError {
    pub(in crate::world) fn world_error(&self) -> &WorldError {
        &self.error
    }
}

#[derive(Clone, Copy)]
pub(in crate::world) struct ModuleSelectionSources<'a> {
    pub(in crate::world) modules: ModuleReadView<'a>,
}
#[derive(Clone, Copy, Debug)]
pub(in crate::world) struct BorrowedModuleInvocation<'a> {
    pub(in crate::world) instance_id: &'a str,
    pub(in crate::world) module_id: &'a str,
    pub(in crate::world) install_target: &'a ModuleInstallTarget,
    pub(in crate::world) manifest: &'a ModuleManifest,
}
#[derive(Clone, Copy)]
struct Ranked<'a> {
    ordinal: usize,
    row: BorrowedModuleInvocation<'a>,
}
struct Rows<'a, F> {
    values: Vec<Ranked<'a>>,
    _fee: F,
}
pub(in crate::world) struct OwnedModuleInvocations<'a> {
    rows: Rows<'a, MemoryReservation>,
}
impl<'a> OwnedModuleInvocations<'a> {
    pub(in crate::world) fn invocations(
        &self,
    ) -> impl ExactSizeIterator<Item = BorrowedModuleInvocation<'a>> + '_ {
        self.rows.values.iter().map(|entry| entry.row)
    }
}
static DEFAULT_TARGET: ModuleInstallTarget = ModuleInstallTarget::SelfAgent;
trait Budget {
    type Fee;
    type Fatal;
    type Business;
    fn work(&mut self, visits: usize, bytes: usize) -> Result<(), Self::Fatal>;
    fn reserve(&mut self, bytes: usize) -> Result<Self::Fee, Self::Fatal>;
    fn extend(&mut self, fee: &mut Self::Fee, bytes: usize) -> Result<(), Self::Fatal>;
    fn invalid(&self, reason: &'static str) -> Self::Fatal;
    fn limited(&self, reason: &'static str) -> Self::Fatal;
    fn memory_budget(&self) -> Option<&MemoryBudget>;
    fn missing(&mut self, prefix: &'static str, value: &str)
    -> Result<Self::Business, Self::Fatal>;
}
type Fault<B> = ModulePreparationFailure<<B as Budget>::Business, <B as Budget>::Fatal>;
fn add<B: Budget>(a: usize, b: usize, budget: &B) -> Result<usize, Fault<B>> {
    a.checked_add(b)
        .ok_or_else(|| ModulePreparationFailure::Fatal(budget.invalid("module selection size")))
}
fn mul<B: Budget>(a: usize, b: usize, budget: &B) -> Result<usize, Fault<B>> {
    a.checked_mul(b)
        .ok_or_else(|| ModulePreparationFailure::Fatal(budget.invalid("module selection size")))
}
fn lookup<B: Budget>(count: usize, key: &str, b: &mut B) -> Result<(), Fault<B>> {
    let h = (usize::BITS - count.max(1).leading_zeros()) as usize;
    let visits = mul(add(h, 2, b)?, 12, b)?;
    let bytes = mul(mul(visits, key.len(), b)?, 2, b)?;
    b.work(visits, bytes)
        .map_err(ModulePreparationFailure::Fatal)
}
fn set_bytes<B: Budget>(n: usize, b: &B) -> Result<usize, Fault<B>> {
    requested_btree_bytes::<&str, ()>(n)
        .ok_or_else(|| ModulePreparationFailure::Fatal(b.invalid("module selection set")))
}
// Pinned String::format starts at capacity zero for this leading-placeholder
// template. Model every actual RawVec u8 growth (minimum eight), retaining
// old+new capacities during reallocation, before calling the original helper.
struct KeyPhase {
    allocation: usize,
    visits: usize,
    bytes: usize,
}
fn key_phase<B: Budget>(module: &str, version: &str, b: &B) -> Result<KeyPhase, Fault<B>> {
    let (mut length, mut capacity, mut peak, mut copied, mut grows) = (0, 0, 0, 0, 0);
    for part in [module.len(), 1, version.len()] {
        length = add(length, part, b)?;
        if length > capacity {
            let next = length.max(mul(capacity, 2, b)?).max(8);
            peak = peak.max(add(capacity, next, b)?);
            // realloc may copy the old allocation, not merely the initialized
            // prefix. Charge this upper bound before the format call begins.
            copied = add(copied, capacity, b)?;
            grows = add(grows, 1, b)?;
            capacity = next;
        }
    }
    Ok(KeyPhase {
        allocation: add(size_of::<String>(), peak, b)?,
        visits: add(3, grows, b)?,
        bytes: add(length, copied, b)?,
    })
}
fn record<'a, B: Budget>(
    sources: &ModuleSelectionSources<'a>,
    module: &str,
    version: &str,
    b: &mut B,
) -> Result<&'a ModuleManifest, Fault<B>> {
    let phase = key_phase(module, version, b)?;
    let _fee = b
        .reserve(phase.allocation)
        .map_err(ModulePreparationFailure::Fatal)?;
    b.work(phase.visits, phase.bytes)
        .map_err(ModulePreparationFailure::Fatal)?;
    let key = ModuleRegistry::record_key(module, version);
    if key.capacity() > phase.allocation - size_of::<String>() {
        return Err(ModulePreparationFailure::Fatal(
            b.invalid("module selection key capacity"),
        ));
    }
    match sources
        .modules
        .record(&key, &mut Read { budget: b })
        .map_err(ModulePreparationFailure::Fatal)?
    {
        Some(record) => Ok(&record.manifest),
        None => Err(ModulePreparationFailure::Business(
            b.missing("module record missing ", &key)
                .map_err(ModulePreparationFailure::Fatal)?,
        )),
    }
}
fn collect<'a, B: Budget>(
    sources: ModuleSelectionSources<'a>,
    maximum: usize,
    b: &mut B,
) -> Result<Rows<'a, B::Fee>, Fault<B>> {
    let mut set_fee = b
        .reserve(size_of::<BTreeSet<&str>>())
        .map_err(ModulePreparationFailure::Fatal)?;
    let mut with_instances = BTreeSet::new();
    let mut active = 0usize;
    let mut instances = sources
        .modules
        .iter_instances(&mut Read { budget: b })
        .map_err(ModulePreparationFailure::Fatal)?;
    while let Some((_, instance)) = instances
        .next(&mut Read { budget: b })
        .map_err(ModulePreparationFailure::Fatal)?
    {
        lookup(with_instances.len(), &instance.module_id, b)?;
        if !with_instances.contains(instance.module_id.as_str()) {
            let extra = set_bytes(add(with_instances.len(), 1, b)?, b)?
                .checked_sub(set_bytes(with_instances.len(), b)?)
                .ok_or_else(|| {
                    ModulePreparationFailure::Fatal(b.invalid("module selection set growth"))
                })?;
            b.extend(&mut set_fee, extra)
                .map_err(ModulePreparationFailure::Fatal)?;
            lookup(with_instances.len(), &instance.module_id, b)?;
            with_instances.insert(instance.module_id.as_str());
        }
        if instance.active {
            active = add(active, 1, b)?;
        }
    }
    let mut count = active;
    let mut active_modules = sources
        .modules
        .iter_active(&mut Read { budget: b })
        .map_err(ModulePreparationFailure::Fatal)?;
    while let Some((module, _)) = active_modules
        .next(&mut Read { budget: b })
        .map_err(ModulePreparationFailure::Fatal)?
    {
        lookup(with_instances.len(), module, b)?;
        if !with_instances.contains(module) {
            count = add(count, 1, b)?;
        }
    }
    let bytes = add(
        size_of::<Vec<Ranked<'a>>>(),
        mul(count, size_of::<Ranked<'a>>(), b)?,
        b,
    )?;
    if bytes > maximum {
        return Err(ModulePreparationFailure::Fatal(
            b.limited("module selection output bound"),
        ));
    }
    let fee = b.reserve(bytes).map_err(ModulePreparationFailure::Fatal)?;
    let mut values = Vec::with_capacity(count);
    if values.capacity() != count {
        return Err(ModulePreparationFailure::Fatal(
            b.invalid("module selection output capacity"),
        ));
    }
    // BTree's outer-key order is the same order as the original cloned-key
    // lists followed by sort(). Keep record errors in this order, before the
    // final ordering by the independently stored instance_id field.
    let mut instances = sources
        .modules
        .iter_instances(&mut Read { budget: b })
        .map_err(ModulePreparationFailure::Fatal)?;
    while let Some((_, instance)) = instances
        .next(&mut Read { budget: b })
        .map_err(ModulePreparationFailure::Fatal)?
    {
        if !instance.active {
            continue;
        }
        let manifest = record(&sources, &instance.module_id, &instance.module_version, b)?;
        b.work(1, size_of::<Ranked<'a>>())
            .map_err(ModulePreparationFailure::Fatal)?;
        values.push(Ranked {
            ordinal: values.len(),
            row: BorrowedModuleInvocation {
                instance_id: &instance.instance_id,
                module_id: &instance.module_id,
                install_target: &instance.install_target,
                manifest,
            },
        });
    }
    let mut active_modules = sources
        .modules
        .iter_active(&mut Read { budget: b })
        .map_err(ModulePreparationFailure::Fatal)?;
    while let Some((module, _)) = active_modules
        .next(&mut Read { budget: b })
        .map_err(ModulePreparationFailure::Fatal)?
    {
        lookup(with_instances.len(), module, b)?;
        if with_instances.contains(module) {
            continue;
        }
        let version = match sources
            .modules
            .active_version(module, &mut Read { budget: b })
            .map_err(ModulePreparationFailure::Fatal)?
        {
            Some(version) => version,
            None => {
                return Err(ModulePreparationFailure::Business(
                    b.missing("module not active ", module)
                        .map_err(ModulePreparationFailure::Fatal)?,
                ));
            }
        };
        let manifest = record(&sources, module, version, b)?;
        let target = sources
            .modules
            .target(module, &mut Read { budget: b })
            .map_err(ModulePreparationFailure::Fatal)?
            .unwrap_or(&DEFAULT_TARGET);
        b.work(1, size_of::<Ranked<'a>>())
            .map_err(ModulePreparationFailure::Fatal)?;
        values.push(Ranked {
            ordinal: values.len(),
            row: BorrowedModuleInvocation {
                instance_id: module,
                module_id: module,
                install_target: target,
                manifest,
            },
        });
    }
    // Rust 1.96 ipnsort: run <=n; <=2*L partition levels at <=4n
    // comparisons/level (pivot <=n, ancestor <=n, partition <=2n);
    // heap fallback <=3*n*L; disjoint <=32-element small sorts <=32*n.
    // Pointer moves are separately bounded by 16*n*L+64*n. Unstable sort
    // allocates no heap. Explicit ordinal makes ties match the old stable sort.
    let l = (usize::BITS - count.max(1).leading_zeros()) as usize;
    let comparisons = mul(count, add(mul(11, l, b)?, 33, b)?, b)?;
    let moves = mul(count, add(mul(16, l, b)?, 64, b)?, b)?;
    b.work(add(count, 1, b)?, 0)
        .map_err(ModulePreparationFailure::Fatal)?;
    let max_key = values
        .iter()
        .map(|entry| entry.row.instance_id.len())
        .max()
        .unwrap_or(0);
    b.work(
        add(mul(comparisons, 2, b)?, moves, b)?,
        add(
            mul(comparisons, mul(max_key, 2, b)?, b)?,
            mul(moves, size_of::<Ranked<'a>>(), b)?,
            b,
        )?,
    )
    .map_err(ModulePreparationFailure::Fatal)?;
    values.sort_unstable_by(|a, b| {
        a.row
            .instance_id
            .cmp(b.row.instance_id)
            .then(a.ordinal.cmp(&b.ordinal))
    });
    b.work(0, 0).map_err(ModulePreparationFailure::Fatal)?;
    Ok(Rows { values, _fee: fee })
}
// The map kernel sees the same real consumer budget, not a second context.
struct Read<'b, B> {
    budget: &'b mut B,
}
impl<B: Budget> ReadBudget for Read<'_, B> {
    type Error = B::Fatal;
    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error> {
        let visits =
            usize::try_from(visits).map_err(|_| self.budget.invalid("module read visits"))?;
        let bytes = usize::try_from(bytes).map_err(|_| self.budget.invalid("module read bytes"))?;
        self.budget.work(visits, bytes)
    }
    fn invalid(&mut self, reason: &'static str) -> Self::Error {
        self.budget.invalid(reason)
    }
    fn memory_budget(&self) -> Option<&MemoryBudget> {
        self.budget.memory_budget()
    }
    fn check_fee(&mut self, fee: &MemoryReservation) -> Result<(), Self::Error> {
        if self
            .budget
            .memory_budget()
            .is_some_and(|memory| fee.uses_budget(memory))
        {
            Ok(())
        } else {
            Err(self.budget.invalid("module selection source fee pool"))
        }
    }
}
struct Hot;
impl Budget for Hot {
    type Fee = ();
    type Fatal = WorldError;
    type Business = WorldError;
    fn work(&mut self, _: usize, _: usize) -> Result<(), WorldError> {
        Ok(())
    }
    fn memory_budget(&self) -> Option<&MemoryBudget> {
        None
    }
    fn reserve(&mut self, _: usize) -> Result<(), WorldError> {
        Ok(())
    }
    fn extend(&mut self, _: &mut (), _: usize) -> Result<(), WorldError> {
        Ok(())
    }
    fn invalid(&self, _: &'static str) -> WorldError {
        WorldError::JournalMismatch
    }
    fn limited(&self, _: &'static str) -> WorldError {
        WorldError::JournalMismatch
    }
    fn missing(&mut self, prefix: &'static str, value: &str) -> Result<WorldError, WorldError> {
        Ok(WorldError::ModuleChangeInvalid {
            reason: format!("{prefix}{value}"),
        })
    }
}
pub(in crate::world) fn collect_hot_module_invocations(
    sources: ModuleSelectionSources<'_>,
) -> Result<Vec<ActiveModuleInvocation>, WorldError> {
    let rows = match collect(sources, usize::MAX, &mut Hot) {
        Ok(rows) => rows,
        Err(ModulePreparationFailure::Business(error) | ModulePreparationFailure::Fatal(error)) => {
            return Err(error);
        }
    };
    Ok(rows
        .values
        .into_iter()
        .map(|entry| {
            let row = entry.row;
            ActiveModuleInvocation {
                instance_id: row.instance_id.to_owned(),
                module_id: row.module_id.to_owned(),
                install_target: row.install_target.clone(),
                manifest: row.manifest.clone(),
            }
        })
        .collect())
}
struct Paid<'a, 'io, C> {
    ctx: &'a mut ControlPageContext<'io, C>,
    maximum: usize,
}
impl<C: FnMut() -> bool> Budget for Paid<'_, '_, C> {
    type Fee = MemoryReservation;
    type Fatal = PagedActionError;
    type Business = PaidModuleBusinessError;
    fn work(&mut self, visits: usize, bytes: usize) -> Result<(), PagedActionError> {
        self.ctx
            .charge_work(visits as u64, bytes as u64)
            .map_err(Into::into)
    }
    fn memory_budget(&self) -> Option<&MemoryBudget> {
        Some(self.ctx.memory_budget())
    }
    fn reserve(&mut self, bytes: usize) -> Result<MemoryReservation, PagedActionError> {
        self.ctx
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(Into::into)
    }
    fn extend(
        &mut self,
        fee: &mut MemoryReservation,
        bytes: usize,
    ) -> Result<(), PagedActionError> {
        let mut extra = self.reserve(bytes)?;
        fee.merge(&mut extra).map_err(PagedActionError::Invalid)
    }
    fn invalid(&self, reason: &'static str) -> PagedActionError {
        ControlPageError::Invalid(reason).into()
    }
    fn limited(&self, reason: &'static str) -> PagedActionError {
        ControlPageError::Value(
            oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(reason),
        )
        .into()
    }
    fn missing(
        &mut self,
        prefix: &'static str,
        value: &str,
    ) -> Result<PaidModuleBusinessError, PagedActionError> {
        let (reason, fee) = paid_diagnostic::prepare(
            format_args!("{prefix}{value}"),
            size_of::<WorldError>(),
            self.maximum,
            "module inventory diagnostic",
            self.ctx,
        )?;
        Ok(PaidModuleBusinessError {
            error: WorldError::ModuleChangeInvalid { reason },
            _fee: fee,
        })
    }
}
pub(in crate::world) fn collect_paid_module_invocations<'a, C: FnMut() -> bool>(
    sources: ModuleSelectionSources<'a>,
    maximum_owned_bytes: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<
    OwnedModuleInvocations<'a>,
    ModulePreparationFailure<PaidModuleBusinessError, PagedActionError>,
> {
    let outcome = ctx.contribute(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        let mut paid = Paid {
            ctx,
            maximum: maximum_owned_bytes,
        };
        match collect(sources, maximum_owned_bytes, &mut paid) {
            Ok(rows) => Ok(Ok(OwnedModuleInvocations { rows })),
            Err(ModulePreparationFailure::Business(error)) => Ok(Err(error)),
            Err(ModulePreparationFailure::Fatal(error)) => Err(error),
        }
    });
    match outcome {
        Ok(Ok(rows)) => Ok(rows),
        Ok(Err(error)) => Err(ModulePreparationFailure::Business(error)),
        Err(error) => Err(ModulePreparationFailure::Fatal(error)),
    }
}
#[cfg(test)]
#[path = "paged_tick_module_selection_tests.rs"]
mod tests;
