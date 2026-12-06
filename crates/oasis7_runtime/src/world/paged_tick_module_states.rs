//! Sparse ordinary-tick module-state candidates over the canonical World map.
//! Factory calls use an isolated single-output branch until business acceptance.
use super::super::read_view::{LatestMapFee, latest};
use super::super::{
    Admitted, ControlPageContext, MapAllocations, PagedActionError, PreparedMap, Update, Updates,
};
use crate::world::World;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use std::{collections::BTreeMap, mem::size_of};

/// Borrowed canonical state plus only the latest updates contributed by this
/// ordinary tick. Unchanged values remain in the one canonical World.
pub(super) struct ModuleStateRows<'a> {
    base: &'a World,
    latest: BTreeMap<String, Update<Vec<u8>>>,
    // The real map nodes die before this retained structural reservation.
    structure: LatestMapFee,
}

/// One isolated Factory call result. It cannot mutate parent Rows until the
/// caller explicitly accepts the completed business result.
pub(super) struct FactoryStateBranch<'a, 'world> {
    parent: &'a ModuleStateRows<'world>,
    update: Option<Update<Vec<u8>>>,
}

/// The completed main-state output of one Factory call. No World or parent
/// map is owned here, and dropping this value has no effect on the parent.
pub(super) struct FactoryStateCandidate {
    update: Option<Update<Vec<u8>>>,
}

/// Allocation ledger paired with the canonical `WorldState.module_states` map.
/// The Paged owner must drop its World before this ledger.
#[derive(Default)]
pub(in crate::world) struct ModuleStateAllocations {
    map: MapAllocations,
}

/// Complete private module-state work product for one future Ready install.
/// The prepared key skeleton stays unreadable until `install` moves real values.
pub(in crate::world) struct PreparedModuleStateRows {
    map: Option<PreparedMap<Vec<u8>>>,
    _holder: MemoryReservation,
}

fn as_work(value: usize) -> Result<u64, PagedActionError> {
    u64::try_from(value).map_err(|_| PagedActionError::Invalid("tick module-state work"))
}

fn pay_lookup<C: FnMut() -> bool>(
    count: usize,
    key: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), PagedActionError> {
    let depth = (usize::BITS - count.max(1).leading_zeros()) as usize;
    let comparisons = depth
        .checked_mul(12)
        .ok_or(PagedActionError::Invalid("tick module-state lookup work"))?;
    let bytes = comparisons
        .checked_mul(key.len())
        .and_then(|n| n.checked_mul(2))
        .ok_or(PagedActionError::Invalid("tick module-state lookup bytes"))?;
    ctx.charge_work(as_work(comparisons)?, as_work(bytes)?)?;
    Ok(())
}

/// Admit the borrowed output's actual Vec backing before constructing it, then
/// let Update admit its physical key and `latest` admit the destination nodes.
fn paid_state_update<C: FnMut() -> bool>(
    key: &str,
    new_state: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Update<Vec<u8>>, PagedActionError> {
    ctx.qualify_owned_control_allocations()?;
    ctx.charge_work(1, as_work(new_state.len())?)?;
    let fee = ctx
        .memory_budget()
        .reserve(new_state.len(), MemoryClass::Ordinary)?;
    let mut value = Vec::with_capacity(new_state.len());
    if value.capacity() != new_state.len() {
        return Err(PagedActionError::Invalid("tick module-state Vec capacity"));
    }
    value.extend_from_slice(new_state);
    Update::new(key, Admitted::new(value, fee), ctx)
}

impl<'a> ModuleStateRows<'a> {
    pub(super) fn new(base: &'a World) -> Self {
        Self {
            base,
            latest: BTreeMap::new(),
            structure: LatestMapFee::default(),
        }
    }

    /// Read this tick's latest value, falling through to the canonical base.
    /// No module-state Vec or World map is cloned.
    pub(super) fn read<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&[u8]>, PagedActionError> {
        pay_lookup(self.latest.len(), key, ctx)?;
        if let Some(update) = self.latest.get(key) {
            return Ok(Some(update.value.as_slice()));
        }
        pay_lookup(self.base.state.module_states.len(), key, ctx)?;
        Ok(self.base.state.module_states.get(key).map(Vec::as_slice))
    }

    /// Contribute a result already produced by the original ordinary Runtime
    /// path. This method does not invoke a module or select a Factory action.
    pub(super) fn contribute_state<C: FnMut() -> bool>(
        &mut self,
        key: &str,
        new_state: &[u8],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            let update = paid_state_update(key, new_state, ctx)?;
            latest(&mut self.latest, &mut self.structure, update, ctx)
        })
    }

    /// Begin an isolated Factory call-local view. Dropping the branch discards
    /// its candidate and leaves these parent Rows unchanged.
    pub(super) fn factory_branch(&self) -> FactoryStateBranch<'_, 'a> {
        FactoryStateBranch {
            parent: self,
            update: None,
        }
    }

    /// Accept one completed Factory main-state result into the parent latest
    /// overlay. Resource failure poisons the enclosing Tick context; callers
    /// discard that whole tick candidate rather than publishing partial state.
    pub(super) fn accept_factory<C: FnMut() -> bool>(
        &mut self,
        candidate: FactoryStateCandidate,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| match candidate.update {
            Some(update) => latest(&mut self.latest, &mut self.structure, update, ctx),
            None => Ok(()),
        })
    }
}

impl FactoryStateBranch<'_, '_> {
    /// Read the call-local candidate first, then the parent's latest/base view.
    pub(super) fn read<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&[u8]>, PagedActionError> {
        pay_lookup(usize::from(self.update.is_some()), key, ctx)?;
        if let Some(update) = &self.update {
            if update.key == key {
                return Ok(Some(update.value.as_slice()));
            }
        }
        self.parent.read(key, ctx)
    }

    /// Add the Factory call's one actual main-state output. Consuming `self`
    /// makes a failed preparation discard the complete branch and its fee.
    pub(super) fn contribute_state<C: FnMut() -> bool>(
        mut self,
        key: &str,
        new_state: &[u8],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        ctx.contribute(|ctx| {
            if self.update.is_some() {
                return Err(PagedActionError::Invalid(
                    "Factory main module-state output count",
                ));
            }
            self.update = Some(paid_state_update(key, new_state, ctx)?);
            Ok(())
        })?;
        Ok(self)
    }

    pub(super) fn finish(self) -> FactoryStateCandidate {
        FactoryStateCandidate {
            update: self.update,
        }
    }
}

impl PreparedModuleStateRows {
    /// Consume the sparse rows into a private prepared map before the final P.
    /// A nonempty overlay pays the O(N) canonical key-skeleton pass here; no
    /// update means no whole-map reconstruction.
    pub(in crate::world) fn prepare<C: FnMut() -> bool>(
        rows: ModuleStateRows<'_>,
        previous: &ModuleStateAllocations,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        ctx.contribute(|ctx| Self::prepare_inner(rows, previous, ctx))
    }

    fn prepare_inner<C: FnMut() -> bool>(
        mut rows: ModuleStateRows<'_>,
        previous: &ModuleStateAllocations,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        let holder = ctx
            .memory_budget()
            .reserve(size_of::<Self>(), MemoryClass::Ordinary)?;
        let map = if rows.latest.is_empty() {
            None
        } else {
            let count = rows.latest.len();
            let mut updates = Updates::<Vec<u8>>::new(count, ctx)?;
            for (key, mut update) in std::mem::take(&mut rows.latest) {
                ctx.charge_work(1, as_work(key.len())?)?;
                if !update.key.is_empty() {
                    return Err(PagedActionError::Invalid(
                        "tick module-state latest key carrier",
                    ));
                }
                update.key = key;
                updates.push(update)?;
            }
            // Every source node and value has been consumed before returning
            // its structural reservation.
            drop(std::mem::take(&mut rows.structure));
            Some(PreparedMap::prepare_many(
                &rows.base.state.module_states,
                updates,
                Vec::new,
                &previous.map,
                ctx,
            )?)
        };
        Ok(Self {
            map,
            _holder: holder,
        })
    }

    /// Install only by moving the prebuilt skeleton and values into the one
    /// canonical World. This path performs no new allocation or fallible merge.
    pub(in crate::world) fn install(
        self,
        world: &mut World,
        previous: &mut ModuleStateAllocations,
    ) {
        let Self { map, _holder } = self;
        if let Some(map) = map {
            map.install(&mut world.state.module_states, &mut previous.map);
        }
        drop(_holder);
    }
}

#[cfg(test)]
#[path = "paged_tick_module_states_tests.rs"]
mod tests;
