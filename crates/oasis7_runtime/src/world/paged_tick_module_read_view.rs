//! The closed borrowed module source of one ordinary Frame.
//! This is DATA, not invocation, lifecycle, or registration authority.
use super::super::read_view::{LatestMapFee, latest};
use super::super::{Admitted, Update};
use crate::world::{World, paged_actions::PagedActionError};
use oasis7_agent_api::world_action::ModuleInstallTarget;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_wasm_abi::ModuleRecord;
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, OwnedTickModuleAdmissionFreeze, OwnedTickModuleInstallTarget,
    OwnedTickModuleInstance, OwnedTickModuleRecord,
};
use oasis7_world_state::state::{ModuleAdmissionFreeze, ModuleInstanceState};
use std::{collections::BTreeMap, sync::Arc};

pub(in crate::world) fn paid_module_record_key<C: FnMut() -> bool>(
    module_id: &str,
    version: &str,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<String>, PagedActionError> {
    let length = module_id
        .len()
        .checked_add(1)
        .and_then(|n| n.checked_add(version.len()))
        .ok_or(PagedActionError::Invalid("module record key size"))?;
    let bytes = std::mem::size_of::<String>()
        .checked_add(length)
        .ok_or(PagedActionError::Invalid("module record key size"))?;
    if bytes > maximum {
        return Err(PagedActionError::Invalid("module record key maximum"));
    }
    ctx.charge_work(3, length as u64)?;
    let fee = ctx
        .memory_budget()
        .reserve(bytes, oasis7_proto::memory_budget::MemoryClass::Ordinary)?;
    let mut key = String::with_capacity(length);
    key.push_str(module_id);
    key.push('@');
    key.push_str(version);
    if key.capacity() != length {
        return Err(PagedActionError::Invalid("module record key capacity"));
    }
    Ok(fee.retain(key))
}
#[path = "paged_tick_module_read_map.rs"]
mod map;
#[path = "paged_tick_module_projection.rs"]
mod projection;
pub(in crate::world) use map::ReadBudget;
use map::{ModuleReadDelta, ModuleReadIter, ModuleReadMap, lookup, nodes, row_fees};

type Records = BTreeMap<String, Update<Option<OwnedTickModuleRecord>>>;
type Instances = BTreeMap<String, Update<Option<OwnedTickModuleInstance>>>;
type Targets = BTreeMap<String, Update<Option<OwnedTickModuleInstallTarget>>>;
type Text = BTreeMap<String, Update<Option<String>>>;
type Blobs = BTreeMap<String, Update<Option<Vec<u8>>>>;
type Freezes = BTreeMap<String, Update<Option<OwnedTickModuleAdmissionFreeze>>>;
type Members = BTreeMap<String, Update<Option<()>>>;

pub(super) struct ModuleRows<'a> {
    base: &'a World,
    records: Records,
    active: Text,
    instances: Instances,
    targets: Targets,
    artifacts: Blobs,
    owners: Text,
    freezes: Freezes,
    module_artifacts: Members,
    pub(super) review: oasis7_world_state::state::module_release_transition::TickReview,
    pub(super) review_request_bytes: BTreeMap<u64, usize>,
    pub(super) review_binding_bytes: BTreeMap<String, usize>,
    pub(super) review_fee: Option<oasis7_proto::memory_budget::MemoryReservation>,
    pub(super) market: oasis7_world_state::state::TickMarket,
    pub(super) book_nodes: Option<oasis7_proto::memory_budget::MemoryReservation>,
    cache_invalidations: Members,
    next_instance_id: u64,
    // Actual maps and their values die before node funding.
    structures: [LatestMapFee; 9],
    memory: MemoryBudget,
}
/// Borrow the actual storage carrier; a shared base Arc can be reused without
/// copying, while pending bytes require a separately admitted Arc constructor.
#[derive(Clone, Copy)]
pub(in crate::world) enum ModuleArtifactSource<'a> {
    Shared(&'a Arc<[u8]>),
    Pending(&'a [u8]),
}
impl ModuleArtifactSource<'_> {
    pub(in crate::world) fn len(self) -> usize {
        match self {
            Self::Shared(bytes) => bytes.len(),
            Self::Pending(bytes) => bytes.len(),
        }
    }
}
#[derive(Clone, Copy)]
pub(in crate::world) struct ModuleReadView<'a> {
    origin: Origin<'a>,
}
#[derive(Clone, Copy)]
enum Origin<'a> {
    Base(&'a World),
    Latest(&'a ModuleRows<'a>),
}
fn identity<T>(value: &T) -> &T {
    value
}
fn arc_bytes(value: &Arc<[u8]>) -> &[u8] {
    value
}
fn check_pool<Q: ReadBudget>(valid: bool, budget: &mut Q) -> Result<(), Q::Error> {
    if valid {
        Ok(())
    } else {
        Err(budget.invalid("module source owner pool"))
    }
}
fn record_pool<Q: ReadBudget>(
    value: &OwnedTickModuleRecord,
    budget: &mut Q,
) -> Result<(), Q::Error> {
    budget.work(1, 0)?;
    let valid = budget
        .memory_budget()
        .is_some_and(|memory| value.uses_budget(memory));
    check_pool(valid, budget)
}
fn instance_pool<Q: ReadBudget>(
    value: &OwnedTickModuleInstance,
    budget: &mut Q,
) -> Result<(), Q::Error> {
    budget.work(1, 0)?;
    let valid = budget
        .memory_budget()
        .is_some_and(|memory| value.uses_budget(memory));
    check_pool(valid, budget)
}
fn freeze_pool<Q: ReadBudget>(
    value: &OwnedTickModuleAdmissionFreeze,
    budget: &mut Q,
) -> Result<(), Q::Error> {
    budget.work(1, 0)?;
    let valid = budget
        .memory_budget()
        .is_some_and(|memory| value.uses_budget(memory));
    check_pool(valid, budget)
}
fn target_pool<Q: ReadBudget>(
    value: &OwnedTickModuleInstallTarget,
    budget: &mut Q,
) -> Result<(), Q::Error> {
    budget.work(1, 0)?;
    let valid = budget
        .memory_budget()
        .is_some_and(|memory| value.uses_budget(memory));
    check_pool(valid, budget)
}
fn no_extra_fee<T, Q: ReadBudget>(_: &T, _: &mut Q) -> Result<(), Q::Error> {
    Ok(())
}

impl<'a> ModuleReadView<'a> {
    pub(in crate::world) fn base(world: &'a World) -> Self {
        Self {
            origin: Origin::Base(world),
        }
    }
    pub(super) fn latest(rows: &'a ModuleRows<'a>) -> Self {
        Self {
            origin: Origin::Latest(rows),
        }
    }
    pub(in crate::world) fn has_overlay(self) -> bool {
        self.rows().is_some()
    }
    pub(in crate::world) fn has_base(self, world: &World) -> bool {
        std::ptr::eq(self.world(), world)
    }
    fn world(self) -> &'a World {
        match self.origin {
            Origin::Base(world) => world,
            Origin::Latest(rows) => rows.base,
        }
    }
    fn rows(self) -> Option<&'a ModuleRows<'a>> {
        match self.origin {
            Origin::Base(_) => None,
            Origin::Latest(rows) => Some(rows),
        }
    }
    fn check<Q: ReadBudget>(self, budget: &mut Q) -> Result<(), Q::Error> {
        budget.work(1, 0)?;
        if let Some(rows) = self.rows() {
            let valid = budget
                .memory_budget()
                .is_some_and(|memory| rows.memory.same_pool(memory));
            check_pool(valid, budget)?;
        }
        Ok(())
    }
    fn records(self) -> ModuleReadMap<'a, ModuleRecord, OwnedTickModuleRecord, ModuleRecord> {
        ModuleReadMap::new(
            &self.world().module_registry.records,
            self.rows().map(|r| ModuleReadDelta {
                map: &r.records,
                nodes: &r.structures[0],
            }),
            identity,
            OwnedTickModuleRecord::value,
        )
    }
    fn active(self) -> ModuleReadMap<'a, String, String, str> {
        ModuleReadMap::new(
            &self.world().module_registry.active,
            self.rows().map(|r| ModuleReadDelta {
                map: &r.active,
                nodes: &r.structures[1],
            }),
            String::as_str,
            String::as_str,
        )
    }
    fn instances(
        self,
    ) -> ModuleReadMap<'a, ModuleInstanceState, OwnedTickModuleInstance, ModuleInstanceState> {
        ModuleReadMap::new(
            &self.world().state.module_instances,
            self.rows().map(|r| ModuleReadDelta {
                map: &r.instances,
                nodes: &r.structures[2],
            }),
            identity,
            OwnedTickModuleInstance::value,
        )
    }
    fn targets(
        self,
    ) -> ModuleReadMap<'a, ModuleInstallTarget, OwnedTickModuleInstallTarget, ModuleInstallTarget>
    {
        ModuleReadMap::new(
            &self.world().state.installed_module_targets,
            self.rows().map(|r| ModuleReadDelta {
                map: &r.targets,
                nodes: &r.structures[3],
            }),
            identity,
            OwnedTickModuleInstallTarget::value,
        )
    }
    fn owners(self) -> ModuleReadMap<'a, String, String, str> {
        ModuleReadMap::new(
            &self.world().state.module_artifact_owners,
            self.rows().map(|r| ModuleReadDelta {
                map: &r.owners,
                nodes: &r.structures[5],
            }),
            String::as_str,
            String::as_str,
        )
    }
    fn freezes(
        self,
    ) -> ModuleReadMap<
        'a,
        ModuleAdmissionFreeze,
        OwnedTickModuleAdmissionFreeze,
        ModuleAdmissionFreeze,
    > {
        ModuleReadMap::new(
            &self.world().state.module_admission_freezes,
            self.rows().map(|r| ModuleReadDelta {
                map: &r.freezes,
                nodes: &r.structures[6],
            }),
            identity,
            OwnedTickModuleAdmissionFreeze::value,
        )
    }
    pub(in crate::world) fn record<Q: ReadBudget>(
        self,
        key: &str,
        budget: &mut Q,
    ) -> Result<Option<&'a ModuleRecord>, Q::Error> {
        self.check(budget)?;
        self.records().get(key, budget, record_pool)
    }
    pub(in crate::world) fn active_version<Q: ReadBudget>(
        self,
        key: &str,
        budget: &mut Q,
    ) -> Result<Option<&'a str>, Q::Error> {
        self.check(budget)?;
        self.active().get(key, budget, no_extra_fee)
    }
    pub(in crate::world) fn instance<Q: ReadBudget>(
        self,
        key: &str,
        budget: &mut Q,
    ) -> Result<Option<&'a ModuleInstanceState>, Q::Error> {
        self.check(budget)?;
        self.instances().get(key, budget, instance_pool)
    }
    pub(in crate::world) fn target<Q: ReadBudget>(
        self,
        key: &str,
        budget: &mut Q,
    ) -> Result<Option<&'a ModuleInstallTarget>, Q::Error> {
        self.check(budget)?;
        self.targets().get(key, budget, target_pool)
    }
    pub(in crate::world) fn artifact<Q: ReadBudget>(
        self,
        key: &str,
        budget: &mut Q,
    ) -> Result<Option<&'a [u8]>, Q::Error> {
        self.check(budget)?;
        ModuleReadMap::new(
            &self.world().module_artifact_bytes,
            self.rows().map(|r| ModuleReadDelta {
                map: &r.artifacts,
                nodes: &r.structures[4],
            }),
            arc_bytes,
            Vec::as_slice,
        )
        .get(key, budget, no_extra_fee)
    }
    pub(in crate::world) fn artifact_source<Q: ReadBudget>(
        self,
        key: &str,
        budget: &mut Q,
    ) -> Result<Option<ModuleArtifactSource<'a>>, Q::Error> {
        self.check(budget)?;
        ModuleReadMap::new(
            &self.world().module_artifact_bytes,
            self.rows().map(|r| ModuleReadDelta {
                map: &r.artifacts,
                nodes: &r.structures[4],
            }),
            arc_bytes,
            Vec::as_slice,
        )
        .get_projected(
            key,
            budget,
            no_extra_fee,
            ModuleArtifactSource::Shared,
            |bytes| ModuleArtifactSource::Pending(bytes.as_slice()),
        )
    }
    pub(in crate::world) fn artifact_owner<Q: ReadBudget>(
        self,
        key: &str,
        budget: &mut Q,
    ) -> Result<Option<&'a str>, Q::Error> {
        self.check(budget)?;
        self.owners().get(key, budget, no_extra_fee)
    }

    /// Membership in the runtime's module artifact hash set. The byte cache
    /// remains a separate source and is intentionally not used as fallback.
    pub(in crate::world) fn has_module_artifact<Q: ReadBudget>(
        self,
        hash: &str,
        budget: &mut Q,
    ) -> Result<bool, Q::Error> {
        self.check(budget)?;
        if let Some(rows) = self.rows() {
            nodes(&rows.structures[7], budget)?;
            lookup(rows.module_artifacts.len(), hash, budget)?;
            if let Some(row) = rows.module_artifacts.get(hash) {
                row_fees(row, budget)?;
                return Ok(row.value.is_some());
            }
        }
        lookup(self.world().module_artifacts.len(), hash, budget)?;
        Ok(self.world().module_artifacts.contains(hash))
    }
    pub(in crate::world) fn admission_freeze<Q: ReadBudget>(
        self,
        key: &str,
        budget: &mut Q,
    ) -> Result<Option<&'a ModuleAdmissionFreeze>, Q::Error> {
        self.check(budget)?;
        self.freezes().get(key, budget, freeze_pool)
    }

    pub(in crate::world) fn next_instance_id<Q: ReadBudget>(
        self,
        budget: &mut Q,
    ) -> Result<u64, Q::Error> {
        self.check(budget)?;
        budget.work(1, std::mem::size_of::<u64>() as u64)?;
        Ok(match self.origin {
            Origin::Base(world) => world.state.next_module_instance_id,
            Origin::Latest(rows) => rows.next_instance_id,
        })
    }
    pub(in crate::world) fn iter_instances<Q: ReadBudget>(
        self,
        budget: &mut Q,
    ) -> Result<ModuleInstanceIter<'a>, Q::Error> {
        self.check(budget)?;
        Ok(ModuleInstanceIter(self.instances().iter(budget)?))
    }
    pub(in crate::world) fn iter_active<Q: ReadBudget>(
        self,
        budget: &mut Q,
    ) -> Result<ActiveModuleIter<'a>, Q::Error> {
        self.check(budget)?;
        Ok(ActiveModuleIter(self.active().iter(budget)?))
    }
    pub(in crate::world) fn iter_targets<Q: ReadBudget>(
        self,
        budget: &mut Q,
    ) -> Result<ModuleTargetIter<'a>, Q::Error> {
        self.check(budget)?;
        Ok(ModuleTargetIter(self.targets().iter(budget)?))
    }

    pub(in crate::world) fn iter_artifact_owners<Q: ReadBudget>(
        self,
        budget: &mut Q,
    ) -> Result<ModuleOwnerIter<'a>, Q::Error> {
        self.check(budget)?;
        Ok(ModuleOwnerIter(self.owners().iter(budget)?))
    }

    pub(in crate::world) fn iter_admission_freezes<Q: ReadBudget>(
        self,
        budget: &mut Q,
    ) -> Result<ModuleFreezeIter<'a>, Q::Error> {
        self.check(budget)?;
        Ok(ModuleFreezeIter(self.freezes().iter(budget)?))
    }
}
pub(in crate::world) struct ModuleInstanceIter<'a>(
    ModuleReadIter<'a, ModuleInstanceState, OwnedTickModuleInstance, ModuleInstanceState>,
);
impl<'a> ModuleInstanceIter<'a> {
    pub(in crate::world) fn next<Q: ReadBudget>(
        &mut self,
        budget: &mut Q,
    ) -> Result<Option<(&'a str, &'a ModuleInstanceState)>, Q::Error> {
        self.0.next(budget, instance_pool)
    }
}
pub(in crate::world) struct ActiveModuleIter<'a>(ModuleReadIter<'a, String, String, str>);
impl<'a> ActiveModuleIter<'a> {
    pub(in crate::world) fn next<Q: ReadBudget>(
        &mut self,
        budget: &mut Q,
    ) -> Result<Option<(&'a str, &'a str)>, Q::Error> {
        self.0.next(budget, no_extra_fee)
    }
}

pub(in crate::world) struct ModuleTargetIter<'a>(
    ModuleReadIter<'a, ModuleInstallTarget, OwnedTickModuleInstallTarget, ModuleInstallTarget>,
);
impl<'a> ModuleTargetIter<'a> {
    pub(in crate::world) fn next<Q: ReadBudget>(
        &mut self,
        budget: &mut Q,
    ) -> Result<Option<(&'a str, &'a ModuleInstallTarget)>, Q::Error> {
        self.0.next(budget, target_pool)
    }
}

pub(in crate::world) struct ModuleOwnerIter<'a>(ModuleReadIter<'a, String, String, str>);
impl<'a> ModuleOwnerIter<'a> {
    pub(in crate::world) fn next<Q: ReadBudget>(
        &mut self,
        budget: &mut Q,
    ) -> Result<Option<(&'a str, &'a str)>, Q::Error> {
        self.0.next(budget, no_extra_fee)
    }
}

pub(in crate::world) struct ModuleFreezeIter<'a>(
    ModuleReadIter<
        'a,
        ModuleAdmissionFreeze,
        OwnedTickModuleAdmissionFreeze,
        ModuleAdmissionFreeze,
    >,
);
impl<'a> ModuleFreezeIter<'a> {
    pub(in crate::world) fn next<Q: ReadBudget>(
        &mut self,
        budget: &mut Q,
    ) -> Result<Option<(&'a str, &'a ModuleAdmissionFreeze)>, Q::Error> {
        self.0.next(budget, freeze_pool)
    }
}

impl<'a> ModuleRows<'a> {
    pub(super) fn new<C: FnMut() -> bool>(
        base: &'a World,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            // Nine empty maps and nine funding slots are constructed here;
            // the original counter, base reference and pool handle are copied.
            ctx.charge_work(1 + 9 * 7, std::mem::size_of::<Self>() as u64)?;
            Ok(Self {
                base,
                records: BTreeMap::new(),
                active: BTreeMap::new(),
                instances: BTreeMap::new(),
                targets: BTreeMap::new(),
                artifacts: BTreeMap::new(),
                owners: BTreeMap::new(),
                freezes: BTreeMap::new(),
                module_artifacts: BTreeMap::new(),
                review: Default::default(),
                review_fee: None,
                review_request_bytes: Default::default(),
                review_binding_bytes: Default::default(),
                market: Default::default(),
                book_nodes: None,
                cache_invalidations: BTreeMap::new(),
                next_instance_id: base.state.next_module_instance_id,
                structures: std::array::from_fn(|_| LatestMapFee::default()),
                memory: ctx.memory_budget().clone(),
            })
        })
    }
    pub(super) fn projection_base_matches(&self, world: &World) -> bool {
        std::ptr::eq(self.base, world)
    }
    pub(super) fn projection<C: FnMut() -> bool>(
        &self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<projection::ModuleProjection<'_>, PagedActionError> {
        projection::ModuleProjection::prepare(self.view(), maximum, ctx)
    }
    #[cfg(test)]
    #[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
    pub(super) fn cache_invalidated_for_test(&self, key: &str) -> bool {
        self.cache_invalidations
            .get(key)
            .is_some_and(|row| row.value.is_some())
    }

    pub(super) fn view(&self) -> ModuleReadView<'_> {
        ModuleReadView::latest(self)
    }
    fn check<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        if !self.memory.same_pool(ctx.memory_budget()) {
            return Err(PagedActionError::Invalid("module rows pool"));
        }
        Ok(())
    }
}
impl ModuleRows<'_> {
    pub(super) fn contribute_record<C: FnMut() -> bool>(
        &mut self,
        key: &str,
        value: Option<OwnedTickModuleRecord>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            self.check(ctx)?;
            ctx.charge_work(1, 0)?;
            if let Some(value) = &value
                && !value.uses_budget(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid("module contribution value pool"));
            }
            super::agents::pay_lookup(self.records.len(), key, ctx)?;
            if let Some((physical, old)) = self.records.get_key_value(key) {
                check_replaced_keys(physical, old, ctx)?;
                if let Some(old) = &old.value {
                    ctx.charge_work(1, 0)?;
                    if !old.uses_budget(ctx.memory_budget()) {
                        return Err(PagedActionError::Invalid("module replaced value pool"));
                    }
                    ctx.visit_tick_module_record_drop_source(old.value(), 0)?;
                }
            }
            let marker = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
            let update = Update::new(key, Admitted::new(value, marker), ctx)?;
            latest(&mut self.records, &mut self.structures[0], update, ctx)
        })
    }
    pub(super) fn contribute_instance<C: FnMut() -> bool>(
        &mut self,
        key: &str,
        value: Option<OwnedTickModuleInstance>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            self.check(ctx)?;
            ctx.charge_work(1, 0)?;
            if let Some(value) = &value
                && !value.uses_budget(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid("module contribution value pool"));
            }
            super::agents::pay_lookup(self.instances.len(), key, ctx)?;
            if let Some((physical, old)) = self.instances.get_key_value(key) {
                check_replaced_keys(physical, old, ctx)?;
                if let Some(old) = &old.value {
                    ctx.charge_work(1, 0)?;
                    if !old.uses_budget(ctx.memory_budget()) {
                        return Err(PagedActionError::Invalid("module replaced value pool"));
                    }
                    ctx.visit_tick_module_instance_drop_source(old.value(), 0)?;
                }
            }
            let marker = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
            let update = Update::new(key, Admitted::new(value, marker), ctx)?;
            latest(&mut self.instances, &mut self.structures[2], update, ctx)
        })
    }
    pub(super) fn contribute_target<C: FnMut() -> bool>(
        &mut self,
        key: &str,
        value: Option<OwnedTickModuleInstallTarget>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            self.check(ctx)?;
            ctx.charge_work(1, 0)?;
            if let Some(value) = &value
                && !value.uses_budget(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid("module contribution value pool"));
            }
            super::agents::pay_lookup(self.targets.len(), key, ctx)?;
            if let Some((physical, old)) = self.targets.get_key_value(key) {
                check_replaced_keys(physical, old, ctx)?;
                if let Some(old) = &old.value {
                    ctx.charge_work(1, 0)?;
                    if !old.uses_budget(ctx.memory_budget()) {
                        return Err(PagedActionError::Invalid("module replaced value pool"));
                    }
                    ctx.visit_tick_module_install_target_drop_source(old.value(), 0)?;
                }
            }
            let marker = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
            let update = Update::new(key, Admitted::new(value, marker), ctx)?;
            latest(&mut self.targets, &mut self.structures[3], update, ctx)
        })
    }
}
impl ModuleRows<'_> {
    /// Preserve the original rollback entry.or_insert rule: the first marker
    /// for an outer key survives repeated rollbacks in this same Frame.
    pub(super) fn contribute_first_freeze<C: FnMut() -> bool>(
        &mut self,
        key: &str,
        value: OwnedTickModuleAdmissionFreeze,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool, PagedActionError> {
        ctx.contribute(|ctx| {
            self.check(ctx)?;
            ctx.charge_work(1, 0)?;
            if !value.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("module freeze value pool"));
            }
            if self.view().admission_freeze(key, ctx)?.is_some() {
                ctx.visit_tick_module_admission_freeze_drop_source(value.value(), 0)?;
                return Ok(false);
            }
            let marker = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
            let update = Update::new(key, Admitted::new(Some(value), marker), ctx)?;
            latest(&mut self.freezes, &mut self.structures[6], update, ctx)?;
            Ok(true)
        })
    }

    pub(super) fn contribute_next_instance_id<C: FnMut() -> bool>(
        &mut self,
        value: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            self.check(ctx)?;
            ctx.charge_work(1, std::mem::size_of::<u64>() as u64)?;
            self.next_instance_id = value;
            Ok(())
        })
    }
    pub(super) fn contribute_active<C: FnMut() -> bool>(
        &mut self,
        key: &str,
        value: Option<&str>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            self.check(ctx)?;
            contribute_text(
                &mut self.active,
                &mut self.structures[1],
                key,
                value,
                maximum,
                ctx,
            )
        })
    }
    pub(super) fn retire_hash<C: FnMut() -> bool>(
        &mut self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        self.check(ctx)?;
        super::agents::pay_lookup(self.module_artifacts.len(), key, ctx)?;
        if let Some((physical, old)) = self.module_artifacts.get_key_value(key) {
            check_replaced_keys(physical, old, ctx)?;
        }
        let marker = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
        let update = Update::new(key, Admitted::new(None, marker), ctx)?;
        latest(
            &mut self.module_artifacts,
            &mut self.structures[7],
            update,
            ctx,
        )
    }
    pub(super) fn contribute_artifact_owner<C: FnMut() -> bool>(
        &mut self,
        key: &str,
        value: Option<&str>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            self.check(ctx)?;
            contribute_text(
                &mut self.owners,
                &mut self.structures[5],
                key,
                value,
                maximum,
                ctx,
            )
        })
    }
    pub(super) fn contribute_artifact<C: FnMut() -> bool>(
        &mut self,
        key: &str,
        value: Option<&[u8]>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            self.check(ctx)?;
            let length = value.map_or(0, <[u8]>::len);
            let bytes = std::mem::size_of::<Option<Vec<u8>>>()
                .checked_add(length)
                .ok_or(PagedActionError::Invalid("module blob size"))?;
            if bytes > maximum {
                return Err(PagedActionError::Invalid("module blob maximum"));
            }
            ctx.charge_work(2, bytes as u64)?;
            let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            let value = value.map(|source| source.to_vec());
            if value.as_ref().is_some_and(|v| v.capacity() != length) {
                return Err(PagedActionError::Invalid("module blob capacity"));
            }
            let incoming = Admitted::new(value, fee);
            super::agents::pay_lookup(self.artifacts.len(), key, ctx)?;
            if let Some((physical, old)) = self.artifacts.get_key_value(key) {
                check_replaced_keys(physical, old, ctx)?;
                ctx.charge_work(1, old.value.as_ref().map_or(0, Vec::capacity) as u64)?;
            }
            let update = Update::new(key, incoming, ctx)?;
            latest(&mut self.artifacts, &mut self.structures[4], update, ctx)
        })
    }

    /// Add one original ModuleEvent artifact hash to the sparse membership
    /// overlay. Register/Upgrade never remove membership from this set.
    pub(super) fn contribute_module_artifact_hash<C: FnMut() -> bool>(
        &mut self,
        hash: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            self.check(ctx)?;
            if self.view().has_module_artifact(hash, ctx)? {
                return Ok(());
            }
            contribute_member(
                &mut self.module_artifacts,
                &mut self.structures[7],
                hash,
                ctx,
            )
        })
    }

    /// Retain the exact prepared-subscription cache invalidation keys emitted
    /// by Register/Upgrade. The final carrier applies these after the full
    /// candidate is ready; it never touches the wasm module byte cache.
    pub(super) fn contribute_cache_invalidation<C: FnMut() -> bool>(
        &mut self,
        record_key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            self.check(ctx)?;
            contribute_member(
                &mut self.cache_invalidations,
                &mut self.structures[8],
                record_key,
                ctx,
            )
        })
    }
}

fn contribute_member<C: FnMut() -> bool>(
    map: &mut Members,
    nodes: &mut LatestMapFee,
    key: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    super::agents::pay_lookup(map.len(), key, ctx)?;
    if let Some((physical, old)) = map.get_key_value(key) {
        check_replaced_keys(physical, old, ctx)?;
        if old.value.is_some() {
            ctx.charge_work(1, std::mem::size_of::<()>() as u64)?;
        }
    }
    let marker = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
    let update = Update::new(key, Admitted::new(Some(()), marker), ctx)?;
    latest(map, nodes, update, ctx)
}
fn check_replaced_keys<V, C: FnMut() -> bool>(
    physical: &String,
    old: &Update<V>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    ctx.charge_work(2, (std::mem::size_of::<String>() * 2) as u64)?;
    let bytes = physical
        .capacity()
        .checked_add(old.key.capacity())
        .ok_or(PagedActionError::Invalid("module replaced keys size"))?;
    ctx.charge_work(2, bytes as u64)?;
    if !old.fee.uses_budget(ctx.memory_budget()) || !old._key_fee.uses_budget(ctx.memory_budget()) {
        return Err(PagedActionError::Invalid("module replaced row pool"));
    }
    Ok(())
}
fn contribute_text<C: FnMut() -> bool>(
    map: &mut Text,
    nodes: &mut LatestMapFee,
    key: &str,
    value: Option<&str>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    let length = value.map_or(0, str::len);
    let bytes = std::mem::size_of::<Option<String>>()
        .checked_add(length)
        .ok_or(PagedActionError::Invalid("module text size"))?;
    if bytes > maximum {
        return Err(PagedActionError::Invalid("module text maximum"));
    }
    ctx.charge_work(2, bytes as u64)?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let value = value.map(str::to_owned);
    if value.as_ref().is_some_and(|v| v.capacity() != length) {
        return Err(PagedActionError::Invalid("module text capacity"));
    }
    let incoming = Admitted::new(value, fee);
    super::agents::pay_lookup(map.len(), key, ctx)?;
    if let Some((physical, old)) = map.get_key_value(key) {
        check_replaced_keys(physical, old, ctx)?;
        ctx.charge_work(1, old.value.as_ref().map_or(0, String::capacity) as u64)?;
    }
    let update = Update::new(key, incoming, ctx)?;
    latest(map, nodes, update, ctx)
}

// Read errors are returned through the caller's actual ctx/transaction
// contribution boundary; a failed latest lookup never retries the base.
impl<C: FnMut() -> bool> ReadBudget for ControlPageContext<'_, C> {
    type Error = PagedActionError;
    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error> {
        self.charge_work(visits, bytes)
            .map_err(PagedActionError::from)
    }
    fn invalid(&mut self, reason: &'static str) -> Self::Error {
        PagedActionError::Invalid(reason)
    }
    fn check_fee(
        &mut self,
        fee: &oasis7_proto::memory_budget::MemoryReservation,
    ) -> Result<(), Self::Error> {
        self.charge_work(1, 0)?;
        if fee.uses_budget(ControlPageContext::memory_budget(self)) {
            Ok(())
        } else {
            Err(PagedActionError::Invalid("module read row pool"))
        }
    }
    fn memory_budget(&self) -> Option<&MemoryBudget> {
        Some(ControlPageContext::memory_budget(self))
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_module_read_view_tests.rs"]
mod tests;
