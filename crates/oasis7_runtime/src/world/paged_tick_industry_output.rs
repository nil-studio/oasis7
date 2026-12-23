//! Prepared construction and ledger maps. A paid skeleton owns only the
//! destination keys and edited values. Unchanged graphs stay on the parent
//! until the integrated publisher can move them without allocating.
use super::{PagedActionError, TickFrame};
use crate::{ActionId, WorldState};
use oasis7_agent_api::FactoryModuleSpec;
use oasis7_agent_api::world_action::MaterialLedgerId;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{
    MemoryClass, MemoryReservation, ReservedValue, requested_btree_bytes,
};
use oasis7_world_state::{
    control_page_cbor::ControlPageContext,
    state::{FactoryBuildJobState, TickMaterialCellEdit},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    mem::size_of,
};

#[path = "paged_tick_factory_output.rs"]
mod factories;
type Result<T> = std::result::Result<T, PagedActionError>;
type Amounts = BTreeMap<String, i64>;
type Edits = BTreeMap<String, TickMaterialCellEdit>;
type Held = Option<MemoryReservation>;
fn invalid() -> PagedActionError {
    PagedActionError::Invalid("Tick industrial output ownership")
}
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(invalid)
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or_else(invalid)
}
fn tree<K, V>(count: usize) -> Result<usize> {
    requested_btree_bytes::<K, V>(count).ok_or_else(invalid)
}
fn pay<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    count: usize,
    key: usize,
) -> Result<()> {
    let levels = (usize::BITS - count.max(1).leading_zeros()) as usize;
    // Includes lookups and moves in the eventual allocation-free transfer.
    let probes = mul(mul(add(count, 1)?, levels)?, 12 * 16)?;
    ctx.charge_work(probes as u64, mul(probes, mul(2, key)?)? as u64)?;
    Ok(())
}

struct Limit {
    left: usize,
}
impl Limit {
    fn reserve<C: FnMut() -> bool>(
        &mut self,
        ctx: &mut ControlPageContext<'_, C>,
        n: usize,
    ) -> Result<MemoryReservation> {
        self.left = self.left.checked_sub(n).ok_or_else(invalid)?;
        ctx.charge_work(1, n as u64)?;
        Ok(ctx.memory_budget().reserve(n, MemoryClass::Ordinary)?)
    }
}
struct Bank<K> {
    // None denotes a value inherited from the Hot owner. Every replacement,
    // even an empty balance, has a distinct allocation entry.
    values: BTreeMap<K, Held>,
    structure: Held,
}
impl<K> Default for Bank<K> {
    fn default() -> Self {
        Self {
            values: BTreeMap::new(),
            structure: None,
        }
    }
}
struct Rows<K, V> {
    map: BTreeMap<K, V>,
    bank: Bank<K>,
}
impl<K: Ord + Clone, V> Rows<K, V> {
    fn prepare<'a, C: FnMut() -> bool>(
        base: &'a BTreeMap<K, V>,
        previous: &Bank<K>,
        additional: impl Iterator<Item = usize>,
        key_bytes: fn(&K) -> usize,
        limit: &mut Limit,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self>
    where
        K: 'a,
    {
        let mut keys = 0;
        let mut longest = size_of::<K>();
        let mut count = 0;
        for bytes in base.keys().map(key_bytes).chain(additional) {
            ctx.charge_work(1, bytes as u64)?;
            count = add(count, 1)?;
            keys = add(keys, bytes)?;
            longest = longest.max(bytes);
        }
        pay(ctx, count, longest)?;
        if let Some(structure) = &previous.structure {
            if !structure.uses_budget(ctx.memory_budget()) || previous.values.len() != base.len() {
                return Err(invalid());
            }
            for ((key, fee), expected) in previous.values.iter().zip(base.keys()) {
                ctx.charge_work(1, key_bytes(key) as u64)?;
                if key != expected
                    || fee
                        .as_ref()
                        .is_some_and(|v| !v.uses_budget(ctx.memory_budget()))
                {
                    return Err(invalid());
                }
            }
        } else if !previous.values.is_empty() {
            return Err(invalid());
        }
        let bytes = add(
            add(tree::<K, V>(count)?, tree::<K, Held>(count)?)?,
            mul(keys, 2)?,
        )?;
        let structure = limit.reserve(ctx, bytes)?;
        Ok(Self {
            map: BTreeMap::new(),
            bank: Bank {
                values: BTreeMap::new(),
                structure: Some(structure),
            },
        })
    }
    fn slot(&mut self, key: &K, value: V, fee: Held) -> Result<()> {
        if self.map.insert(key.clone(), value).is_some() {
            return Err(invalid());
        }
        self.bank.values.insert(key.clone(), fee);
        Ok(())
    }
    fn install(mut self, base: &mut BTreeMap<K, V>, previous: &mut Bank<K>) {
        for (key, value) in std::mem::take(base) {
            if let Some(slot) = self.bank.values.get_mut(&key)
                && slot.is_none()
            {
                *self.map.get_mut(&key).expect("funded retained slot") = value;
                *slot = previous.values.get_mut(&key).and_then(Option::take);
            }
        }
        *base = self.map;
        *previous = self.bank;
    }
}

#[derive(Default)]
pub(in crate::world::paged_actions) struct IndustryBank {
    factories: factories::FactoryBank,
    builds: Bank<ActionId>,
    settled: Held,
    ledgers: Bank<MaterialLedgerId>,
    compatibility: Held,
}
pub(super) struct IndustryOutput {
    factories: factories::Output,
    builds: Option<Rows<ActionId, FactoryBuildJobState>>,
    settled: Option<(BTreeSet<ActionId>, MemoryReservation)>,
    ledgers: Option<Rows<MaterialLedgerId, Amounts>>,
    compatibility: Option<(Amounts, MemoryReservation)>,
}

fn empty_job() -> FactoryBuildJobState {
    FactoryBuildJobState {
        job_id: 0,
        builder_agent_id: String::new(),
        site_id: String::new(),
        spec: FactoryModuleSpec {
            factory_id: String::new(),
            display_name: String::new(),
            tier: 0,
            tags: vec![],
            build_cost: vec![],
            build_time_ticks: 0,
            base_power_draw: 0,
            recipe_slots: 0,
            throughput_bps: 0,
            maintenance_per_tick: 0,
        },
        consume_ledger: MaterialLedgerId::World,
        ready_at: 0,
        contract_version: 0,
        site_authority_revision: None,
        site_location_id: None,
        location_anchor_revision: None,
        construction_power_obligation: None,
    }
}
fn clone_start<C: FnMut() -> bool>(
    job: &ReservedValue<FactoryBuildJobState>,
    limit: &mut Limit,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(FactoryBuildJobState, MemoryReservation)> {
    // The only source is construct_tick_factory_build_job's closed graph.
    // All variable-sized elements are strings or non-ZST vector elements.
    if !job.uses_budget(ctx.memory_budget()) {
        return Err(invalid());
    }
    let n = job.reserved_bytes();
    ctx.charge_work(n as u64, mul(n, 2)? as u64)?;
    let fee = limit.reserve(ctx, n)?;
    Ok(((**job).clone(), fee))
}

fn ledger_key(key: &MaterialLedgerId) -> usize {
    match key {
        MaterialLedgerId::World => 0,
        MaterialLedgerId::Agent(k) | MaterialLedgerId::Site(k) | MaterialLedgerId::Factory(k) => {
            k.len()
        }
    }
}
fn balances<C: FnMut() -> bool>(
    base: &Amounts,
    edits: &Edits,
    limit: &mut Limit,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(Amounts, MemoryReservation)> {
    let count = add(base.len(), edits.len())?;
    let mut keys = 0;
    let mut longest = 0;
    for key in base.keys().chain(edits.keys()) {
        ctx.charge_work(1, key.len() as u64)?;
        keys = add(keys, key.len())?;
        longest = longest.max(key.len());
    }
    pay(ctx, count, longest)?;
    let fee = limit.reserve(ctx, add(tree::<String, i64>(count)?, keys)?)?;
    let mut map = Amounts::new();
    for (k, &value) in base {
        if !edits.contains_key(k) {
            map.insert(k.clone(), value);
        }
    }
    for (k, v) in edits {
        if let Some(value) = v.value() {
            map.insert(k.clone(), value);
        }
    }
    Ok((map, fee))
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn prepare_industry_output(&self, maximum: usize) -> Result<IndustryOutput> {
        self.contribute(|ctx| {
            let state = &self.base.state;
            let previous = self.industry_bank;
            let mut limit = Limit { left: maximum };
            let builds = self.pending_builds.project(state, ctx)?;
            let base = &state.pending_factory_builds;
            let mut output = IndustryOutput {
                factories: factories::Output::prepare(
                    &self.factories,
                    &previous.factories,
                    &mut limit,
                    ctx,
                )?,
                builds: None,
                settled: None,
                ledgers: None,
                compatibility: None,
            };
            if !builds.started.is_empty() || !builds.settled.is_empty() {
                let mut next = Rows::prepare(
                    base,
                    &previous.builds,
                    builds.started.keys().map(|_| 0),
                    |_| 0,
                    &mut limit,
                    ctx,
                )?;
                for (key, job) in base {
                    if builds.settled.contains(key) {
                        // Also meter destruction of a pre-existing job with a deep spec.
                        ctx.canonical_sha256(job)?;
                    } else {
                        next.slot(key, empty_job(), None)?;
                    }
                }
                for (key, job) in builds.started {
                    if !builds.settled.contains(key) {
                        let (value, fee) = clone_start(job, &mut limit, ctx)?;
                        next.slot(key, value, Some(fee))?;
                    }
                }
                output.builds = Some(next);
            }
            if !builds.settled.is_empty() {
                if previous
                    .settled
                    .as_ref()
                    .is_some_and(|f| !f.uses_budget(ctx.memory_budget()))
                {
                    return Err(invalid());
                }
                let ids = &state.settled_factory_build_ids;
                let count = add(ids.len(), builds.settled.len())?;
                pay(ctx, count, size_of::<ActionId>())?;
                let fee = limit.reserve(ctx, tree::<ActionId, ()>(count)?)?;
                let mut next = BTreeSet::new();
                for id in ids.iter().chain(builds.settled) {
                    if !next.insert(*id) {
                        return Err(invalid());
                    }
                }
                output.settled = Some((next, fee));
            }
            if !self.materials.projection_base_matches(state) {
                return Err(invalid());
            }
            let (world, patch) = self.materials.transit_projection(ctx)?;
            if world.is_none() && patch.is_empty() {
                return Ok(output);
            }
            let ledgers = &state.material_ledgers;
            let world_key = MaterialLedgerId::World;
            let additional = patch.keys().chain(world.map(|_| &world_key));
            let mut rows = Rows::prepare(
                ledgers,
                &previous.ledgers,
                additional.map(ledger_key),
                ledger_key,
                &mut limit,
                ctx,
            )?;
            for (id, old) in ledgers {
                if patch.contains_key(id) || (world.is_some() && *id == world_key) {
                    ctx.charge_work(
                        old.len() as u64,
                        tree::<String, i64>(old.len().max(1))? as u64,
                    )?;
                } else {
                    rows.slot(id, Amounts::new(), None)?;
                }
            }
            let empty = Amounts::new();
            for (id, changes) in patch {
                if world.is_some() && *id == world_key {
                    continue;
                }
                let (value, fee) =
                    balances(ledgers.get(id).unwrap_or(&empty), changes, &mut limit, ctx)?;
                rows.slot(id, value, Some(fee))?;
            }
            if let Some(normalized) = world {
                if previous
                    .compatibility
                    .as_ref()
                    .is_some_and(|f| !f.uses_budget(ctx.memory_budget()))
                {
                    return Err(invalid());
                }
                ctx.charge_work(
                    state.materials.len() as u64,
                    tree::<String, i64>(state.materials.len().max(1))? as u64,
                )?;
                let empty = Edits::new();
                let changes = patch.get(&world_key).unwrap_or(&empty);
                let (value, fee) = balances(normalized, changes, &mut limit, ctx)?;
                rows.slot(&world_key, value, Some(fee))?;
                output.compatibility = Some(balances(normalized, changes, &mut limit, ctx)?);
            }
            output.ledgers = Some(rows);
            Ok(output)
        })
    }
}

impl IndustryOutput {
    // For the integrated parent-checked publisher only. No construction,
    // insertion, key clone, reservation or validation after durability.
    // dark: #8600
    pub(super) fn install(self, state: &mut WorldState, bank: &mut IndustryBank) {
        self.factories.install(state, &mut bank.factories);
        if let Some(rows) = self.builds {
            rows.install(&mut state.pending_factory_builds, &mut bank.builds)
        }
        if let Some((ids, fee)) = self.settled {
            state.settled_factory_build_ids = ids;
            bank.settled = Some(fee);
        }
        if let Some(rows) = self.ledgers {
            rows.install(&mut state.material_ledgers, &mut bank.ledgers)
        }
        if let Some((balances, fee)) = self.compatibility {
            state.materials = balances;
            bank.compatibility = Some(fee);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::build_factory::tests::{with_frame_owner, with_live_owner_frame};
    use super::*;
    use crate::world::paged_actions::tests::no_stop;
    const MAX: usize = 8 << 20;
    #[test]
    fn move_retained_ledger_and_replace_only_owned_cells() {
        let mut world = crate::World::new();
        let actor = MaterialLedgerId::agent("actor");
        let other = MaterialLedgerId::agent("other");
        let paid = MaterialLedgerId::agent("paid");
        world.state.material_ledgers.clear();
        world.state.materials = Amounts::from([("stale".into(), 11)]);
        world
            .state
            .material_ledgers
            .insert(other.clone(), Amounts::from([("existing-key".into(), 8)]));
        let (mut owner, plan) = with_frame_owner(world, no_stop, |frame, _| {
            let writes = frame
                .contribute(|ctx| {
                    frame
                        .materials
                        .prepare_raw_agent_material_write(&actor, "ore", 0, MAX, ctx)
                })
                .unwrap();
            writes.apply(&mut frame.materials);
            let writes = frame
                .contribute(|ctx| {
                    frame
                        .materials
                        .prepare_raw_agent_material_write(&paid, "copper", 7, MAX, ctx)
                })
                .unwrap();
            writes.apply(&mut frame.materials);
            frame.prepare_industry_output(MAX).unwrap()
        });
        let state = owner.state_mut();
        let kept = state.world.state.material_ledgers[&other]
            .keys()
            .next()
            .unwrap()
            .as_ptr();
        plan.install(&mut state.world.state, &mut state.industry_bank);
        assert_eq!(
            state.world.state.material_ledgers[&other]
                .keys()
                .next()
                .unwrap()
                .as_ptr(),
            kept
        );
        assert_eq!(state.world.state.material_ledgers[&actor]["ore"], 0);
        assert!(
            !state
                .world
                .state
                .material_ledgers
                .contains_key(&MaterialLedgerId::World)
        );
        assert_eq!(state.world.state.materials["stale"], 11);
        let prior_fee = state.industry_bank.ledgers.values[&paid]
            .as_ref()
            .unwrap()
            .bytes();
        let paid_key = state.world.state.material_ledgers[&paid]
            .keys()
            .next()
            .unwrap()
            .as_ptr();
        let (mut owner, plan) = with_live_owner_frame(owner, no_stop, |frame, _| {
            let writes = frame
                .contribute(|ctx| {
                    frame.materials.prepare_transit_materials(
                        [
                            Some((&actor, "ore", 0)),
                            Some((&MaterialLedgerId::World, "stale", 4)),
                        ],
                        ctx,
                    )
                })
                .unwrap();
            writes.apply(&mut frame.materials);
            frame.prepare_industry_output(MAX).unwrap()
        });
        let state = owner.state_mut();
        plan.install(&mut state.world.state, &mut state.industry_bank);
        assert_eq!(
            state.industry_bank.ledgers.values[&paid]
                .as_ref()
                .unwrap()
                .bytes(),
            prior_fee
        );
        assert_eq!(
            state.world.state.material_ledgers[&paid]
                .keys()
                .next()
                .unwrap()
                .as_ptr(),
            paid_key
        );
        let s = &state.world.state;
        assert!(s.material_ledgers[&actor].is_empty());
        assert_eq!(
            s.material_ledgers[&other].keys().next().unwrap().as_ptr(),
            kept
        );
        assert_eq!(s.materials, s.material_ledgers[&MaterialLedgerId::World]);
        assert_eq!(s.materials["stale"], 4);
        let (owner, result) = with_live_owner_frame(owner, no_stop, |frame, _| {
            let writes = frame
                .contribute(|ctx| {
                    frame
                        .materials
                        .prepare_raw_agent_material_write(&actor, "ore", 3, MAX, ctx)
                })
                .unwrap();
            writes.apply(&mut frame.materials);
            frame.prepare_industry_output(1)
        });
        assert!(result.is_err());
        assert!(owner.state().world.state.material_ledgers[&actor].is_empty());
    }
}
