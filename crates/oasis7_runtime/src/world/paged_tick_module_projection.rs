//! Complete borrowed module-map projection of the actual private latest view.
//! DATA only. The caller retains Rows owners throughout hashing/serialization.
use super::{ModuleReadView, PagedActionError};
use oasis7_agent_api::world_action::ModuleInstallTarget;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::{
    control_page_cbor::ControlPageContext,
    state::{ModuleAdmissionFreeze, ModuleInstanceState, TickModuleStateFields},
};
use std::mem::size_of;
type Result<T> = std::result::Result<T, PagedActionError>;
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b)
        .ok_or(PagedActionError::Invalid("module projection arithmetic"))
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b)
        .ok_or(PagedActionError::Invalid("module projection arithmetic"))
}
fn amount(n: usize) -> Result<u64> {
    u64::try_from(n).map_err(|_| PagedActionError::Invalid("module projection work"))
}

pub(in crate::world) struct ModuleProjection<'a> {
    review: Option<&'a oasis7_world_state::state::module_release_transition::TickReview>,
    market: Option<&'a oasis7_world_state::state::TickMarket>,
    instances: Vec<(&'a str, &'a ModuleInstanceState)>,
    targets: Vec<(&'a str, &'a ModuleInstallTarget)>,
    owners: Vec<(&'a str, &'a str)>,
    freezes: Vec<(&'a str, &'a ModuleAdmissionFreeze)>,
    next_instance_id: u64,
    _fee: MemoryReservation,
}
fn count<T, C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    mut next: impl FnMut(&mut ControlPageContext<'_, C>) -> Result<Option<T>>,
) -> Result<usize> {
    let mut n = 0;
    while next(ctx)?.is_some() {
        ctx.charge_work(1, size_of::<usize>() as u64)?;
        n = add(n, 1)?;
    }
    Ok(n)
}
fn fill<'a, V: ?Sized, C: FnMut() -> bool>(
    n: usize,
    ctx: &mut ControlPageContext<'_, C>,
    mut next: impl FnMut(&mut ControlPageContext<'_, C>) -> Result<Option<(&'a str, &'a V)>>,
) -> Result<(Vec<(&'a str, &'a V)>, usize)> {
    let mut rows = Vec::with_capacity(n);
    if rows.capacity() != n {
        return Err(PagedActionError::Invalid("module projection capacity"));
    }
    let mut comparisons = 0;
    let mut previous: Option<&str> = None;
    while let Some(row) = next(ctx)? {
        ctx.charge_work(1, size_of::<usize>() as u64)?;
        if rows.len() == n {
            return Err(PagedActionError::Invalid("module projection count changed"));
        }
        ctx.charge_work(2, (size_of::<(&str, &V)>() + 2 * size_of::<usize>()) as u64)?;
        if let Some(old) = previous {
            comparisons = add(comparisons, add(old.len(), row.0.len())?)?;
        }
        previous = Some(row.0);
        rows.push(row);
    }
    ctx.charge_work(1, size_of::<usize>() as u64)?;
    if rows.len() != n {
        return Err(PagedActionError::Invalid("module projection count changed"));
    }
    Ok((rows, comparisons))
}
impl<'a> ModuleProjection<'a> {
    pub(super) fn prepare<C: FnMut() -> bool>(
        view: ModuleReadView<'a>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let mut cursor = view.iter_instances(ctx)?;
            let ni = count(ctx, |ctx| cursor.next(ctx))?;
            let mut cursor = view.iter_targets(ctx)?;
            let nt = count(ctx, |ctx| cursor.next(ctx))?;
            let mut cursor = view.iter_artifact_owners(ctx)?;
            let no = count(ctx, |ctx| cursor.next(ctx))?;
            let mut cursor = view.iter_admission_freezes(ctx)?;
            let nf = count(ctx, |ctx| cursor.next(ctx))?;
            let tuples = add(
                add(
                    mul(ni, size_of::<(&str, &ModuleInstanceState)>())?,
                    mul(nt, size_of::<(&str, &ModuleInstallTarget)>())?,
                )?,
                add(
                    mul(no, size_of::<(&str, &str)>())?,
                    mul(nf, size_of::<(&str, &ModuleAdmissionFreeze)>())?,
                )?,
            )?;
            let bytes = add(size_of::<Self>(), tuples)?;
            if bytes > maximum {
                return Err(PagedActionError::Invalid("module projection maximum"));
            }
            ctx.charge_work(4, amount(bytes)?)?;
            let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            let mut cursor = view.iter_instances(ctx)?;
            let (instances, ci) = fill(ni, ctx, |ctx| cursor.next(ctx))?;
            let mut cursor = view.iter_targets(ctx)?;
            let (targets, ct) = fill(nt, ctx, |ctx| cursor.next(ctx))?;
            let mut cursor = view.iter_artifact_owners(ctx)?;
            let (owners, co) = fill(no, ctx, |ctx| cursor.next(ctx))?;
            let mut cursor = view.iter_admission_freezes(ctx)?;
            let (freezes, cf) = fill(nf, ctx, |ctx| cursor.next(ctx))?;
            let total = add(add(ni, nt)?, add(no, nf)?)?;
            let visits = mul(2, add(32, mul(4, total)?)?)?;
            let hidden = mul(
                2,
                add(
                    add(size_of::<TickModuleStateFields<'_>>(), tuples)?,
                    add(add(ci, ct)?, add(co, cf)?)?,
                )?,
            )?;
            // Two original serialization passes' validation/tuple/iterator work,
            // separate from both source cursor walks and JSON/value/hash work.
            ctx.charge_work(amount(visits)?, amount(hidden)?)?;
            let next_instance_id = view.next_instance_id(ctx)?;
            Ok(Self {
                review: view
                    .rows()
                    .filter(|rows| rows.review_fee.is_some())
                    .map(|rows| &rows.review),
                market: view
                    .rows()
                    .map(|rows| &rows.market)
                    .filter(|m| !m.books.is_empty()),
                instances,
                targets,
                owners,
                freezes,
                next_instance_id,
                _fee: fee,
            })
        })
    }
    pub(in crate::world) fn fields(&self) -> TickModuleStateFields<'_> {
        TickModuleStateFields {
            review: self.review,
            market: self.market,
            instances: &self.instances,
            targets: &self.targets,
            artifact_owners: &self.owners,
            admission_freezes: &self.freezes,
            next_instance_id: self.next_instance_id,
        }
    }
}
