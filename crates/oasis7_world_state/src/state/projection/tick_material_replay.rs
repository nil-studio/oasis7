//! Borrowed Tick logistics and material rows in canonical native field order.
use super::*;
use serde::ser::{SerializeMap, SerializeSeq};
use std::borrow::Borrow;

type Amounts = BTreeMap<String, i64>;
type Ledgers = BTreeMap<MaterialLedgerId, Amounts>;
type AmountEdits = BTreeMap<String, TickMaterialCellEdit>;
static EMPTY_AMOUNTS: Amounts = BTreeMap::new();
static EMPTY_EDITS: AmountEdits = BTreeMap::new();

/// An absolute material edit. Retained raw zero is distinct from removal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TickMaterialCellEdit {
    Set(i64),
    Remove,
}

impl TickMaterialCellEdit {
    pub fn normalized(amount: i64) -> Self {
        if amount == 0 {
            Self::Remove
        } else {
            Self::Set(amount)
        }
    }

    pub fn value(self) -> Option<i64> {
        match self {
            Self::Set(amount) => Some(amount),
            Self::Remove => None,
        }
    }
}

pub type TickMaterialLedgerEdits = BTreeMap<MaterialLedgerId, AmountEdits>;

/// A sparse row kept alive by the ordinary Tick's paid graph.
#[derive(Debug)]
pub struct TickIndustryRow<T>(pub oasis7_proto::memory_budget::ReservedValue<T>);
impl<T> Borrow<T> for TickIndustryRow<T> {
    fn borrow(&self) -> &T {
        &self.0
    }
}

#[derive(Default, Debug)]
pub struct TickIndustryEdits {
    /// Latest completed path rows already include earlier recipe deductions.
    pub paths: BTreeMap<String, LogisticsPathAuthorityV1>,
    /// Only newly settled jobs. Keys tombstone pending jobs and extend the settled set.
    pub settlements: BTreeMap<ActionId, crate::state::LogisticsSettlementReceiptV1>,
    pub routes: BTreeMap<String, TickIndustryRow<LogisticsRouteV1>>,
    pub materials: BTreeMap<String, TickIndustryRow<MaterialProfileV1>>,
    pub products: BTreeMap<String, TickIndustryRow<ProductProfileV1>>,
    pub recipes: BTreeMap<String, TickIndustryRow<RecipeProfileV1>>,
    pub factories: BTreeMap<String, TickIndustryRow<FactoryProfileV1>>,
}

impl TickIndustryEdits {
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
            && self.settlements.is_empty()
            && self.routes.is_empty()
            && self.materials.is_empty()
            && self.products.is_empty()
            && self.recipes.is_empty()
            && self.factories.is_empty()
    }

    /// Routes only support insertion. Both the execution view and the
    /// canonical projection must visit their disjoint union in key order.
    pub fn merged_routes<'a>(
        &'a self,
        state: &'a WorldState,
    ) -> impl Iterator<Item = (&'a String, &'a LogisticsRouteV1)> {
        let mut old = state.logistics_routes.iter().peekable();
        let mut new = self.routes.iter().peekable();
        std::iter::from_fn(move || {
            if let Some((key, _)) = new.peek()
                && old.peek().is_none_or(|(base, _)| key < base)
            {
                return new.next().map(|(id, row)| (id, &*row.0));
            }
            old.next()
        })
    }
}

/// The installer owns these latest rows. A normalized producer supplies the
/// current World compatibility source before applying its sparse edits.
/// Raw-only edits preserve the retained compatibility and ledger layout.
#[derive(Debug, Clone, Copy)]
pub struct TickMaterialReplayFields<'a> {
    pub industry: &'a TickIndustryEdits,
    pub normalized_world: Option<&'a Amounts>,
    pub material_balances: &'a TickMaterialLedgerEdits,
    pub route_reservations: &'a BTreeMap<String, i64>,
    pub route_availability: &'a BTreeMap<String, bool>,
    pub completed_routes: &'a BTreeSet<String>,
    pub direct_receipts: &'a BTreeMap<ActionId, MaterialTransferReceiptV1>,
    pub pending_transits: &'a BTreeMap<ActionId, MaterialTransitJobState>,
}

impl TickMaterialReplayFields<'_> {
    pub(super) fn matches_routes(&self, state: &WorldState) -> bool {
        self.industry
            .routes
            .iter()
            .all(|(id, row)| id == &row.0.route_id && !state.logistics_routes.contains_key(id))
            && self
                .route_reservations
                .keys()
                .chain(self.route_availability.keys())
                .all(|key| {
                    state.logistics_routes.contains_key(key)
                        || self.industry.routes.contains_key(key)
                })
    }

    pub(super) fn serialize_materials<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        let world_amounts = self.normalized_world.map(|base| PatchedAmounts {
            base,
            changes: self
                .material_balances
                .get(&MaterialLedgerId::World)
                .unwrap_or(&EMPTY_EDITS),
        });
        if let Some(world_amounts) = &world_amounts {
            out.serialize_field("materials", world_amounts)?;
        } else {
            out.serialize_field("materials", &state.materials)?;
        }
        out.serialize_field(
            "material_ledgers",
            &PatchedLedgers {
                base: &state.material_ledgers,
                changes: self.material_balances,
                world_amounts,
            },
        )
    }

    pub(super) fn serialize_logistics<S: SerializeStruct>(
        &self,
        state: &WorldState,
        recipe: Option<&TickRecipeFields<'_>>,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "logistics_routes",
            &PatchedRoutes {
                state,
                industry: self.industry,
                reservations: self.route_reservations,
                availability: self.route_availability,
            },
        )?;
        out.serialize_field(
            "completed_logistics_route_ids",
            &RoutesCompleted {
                base: &state.completed_logistics_route_ids,
                extra: self.completed_routes,
            },
        )?;
        super::tick_recipe::serialize_paths(recipe, state, Some(&self.industry.paths), out)?;
        out.serialize_field(
            "settled_logistics_transit_ids",
            &Settled(state, self.industry),
        )?;
        out.serialize_field(
            "logistics_settlement_receipts",
            &PatchedRows {
                base: &state.logistics_settlement_receipts,
                changes: &self.industry.settlements,
            },
        )?;
        out.serialize_field(
            "direct_material_transfer_receipts",
            &PatchedRows {
                base: &state.direct_material_transfer_receipts,
                changes: self.direct_receipts,
            },
        )
    }

    pub(super) fn serialize_pending<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field("pending_material_transits", &Pending(state, self))
    }
}

/// Visit the union by native map order, including insertions before a base key.
fn visit<K: Ord, V, T, E>(
    base: &BTreeMap<K, V>,
    changes: &BTreeMap<K, T>,
    emit: impl FnMut(&K, Option<&V>, Option<&T>) -> Result<(), E>,
) -> Result<(), E> {
    visit_sorted(base.iter(), changes.iter(), emit)
}

pub(super) fn visit_sorted<K: Copy + Ord, V, T, E>(
    base: impl Iterator<Item = (K, V)>,
    changes: impl Iterator<Item = (K, T)>,
    mut emit: impl FnMut(K, Option<V>, Option<T>) -> Result<(), E>,
) -> Result<(), E> {
    let mut changes = changes.peekable();
    for (key, value) in base {
        while let Some((before, update)) = changes.next_if(|(before, _)| *before < key) {
            emit(before, None, Some(update))?;
        }
        let update = changes
            .next_if(|(equal, _)| *equal == key)
            .map(|(_, value)| value);
        emit(key, Some(value), update)?;
    }
    for (key, value) in changes {
        emit(key, None, Some(value))?;
    }
    Ok(())
}

pub(super) struct PatchedRows<'a, K, V, U = V> {
    pub(super) base: &'a BTreeMap<K, V>,
    pub(super) changes: &'a BTreeMap<K, U>,
}
impl<K: Ord + Serialize, V: Serialize, U: Borrow<V>> Serialize for PatchedRows<'_, K, V, U> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let new_count = self
            .changes
            .keys()
            .filter(|key| !self.base.contains_key(*key))
            .count();
        let mut output = serializer.serialize_map(Some(self.base.len() + new_count))?;
        visit(self.base, self.changes, |key, base, update| {
            output.serialize_entry(
                key,
                update
                    .map(Borrow::borrow)
                    .or(base)
                    .expect("union map entry"),
            )
        })?;
        output.end()
    }
}

struct PatchedAmounts<'a> {
    base: &'a Amounts,
    changes: &'a AmountEdits,
}
impl Serialize for PatchedAmounts<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let count = self.base.len()
            + self
                .changes
                .iter()
                .filter(|(key, value)| value.value().is_some() && !self.base.contains_key(*key))
                .count()
            - self
                .changes
                .iter()
                .filter(|(key, value)| value.value().is_none() && self.base.contains_key(*key))
                .count();
        let mut output = serializer.serialize_map(Some(count))?;
        visit(self.base, self.changes, |key, base, update| {
            let value = match update {
                Some(value) => value.value(),
                None => base.copied(),
            };
            if let Some(value) = value {
                output.serialize_entry(key, &value)?;
            }
            Ok(())
        })?;
        output.end()
    }
}

struct PatchedLedgers<'a> {
    base: &'a Ledgers,
    changes: &'a TickMaterialLedgerEdits,
    world_amounts: Option<PatchedAmounts<'a>>,
}
impl Serialize for PatchedLedgers<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let derived_world = self.world_amounts.is_some();
        let count = self.base.len()
            + usize::from(derived_world && !self.base.contains_key(&MaterialLedgerId::World))
            + self
                .changes
                .keys()
                .filter(|key| {
                    !(self.base.contains_key(*key)
                        || derived_world && **key == MaterialLedgerId::World)
                })
                .count();
        let mut output = serializer.serialize_map(Some(count))?;
        // The native enum orders World before the other ledger classes.
        if let Some(world_amounts) = &self.world_amounts {
            output.serialize_entry(&MaterialLedgerId::World, world_amounts)?;
        }
        visit(self.base, self.changes, |key, base, changes| {
            if !(derived_world && key == &MaterialLedgerId::World) {
                output.serialize_entry(
                    key,
                    &PatchedAmounts {
                        base: base.unwrap_or(&EMPTY_AMOUNTS),
                        changes: changes.unwrap_or(&EMPTY_EDITS),
                    },
                )?;
            }
            Ok(())
        })?;
        output.end()
    }
}

struct PatchedRoutes<'a> {
    state: &'a WorldState,
    industry: &'a TickIndustryEdits,
    reservations: &'a BTreeMap<String, i64>,
    availability: &'a BTreeMap<String, bool>,
}
impl Serialize for PatchedRoutes<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut output = serializer.serialize_map(Some(
            self.state.logistics_routes.len() + self.industry.routes.len(),
        ))?;
        for (key, route) in self.industry.merged_routes(self.state) {
            let reserved = self.reservations.get(key).copied();
            let available = self.availability.get(key).copied();
            if reserved.is_some() || available.is_some() {
                output.serialize_entry(
                    key,
                    &RouteReservation {
                        route_id: &route.route_id,
                        from_ledger: &route.from_ledger,
                        to_ledger: &route.to_ledger,
                        kind: &route.kind,
                        distance_km: route.distance_km,
                        priority: route.priority,
                        owner_agent_id: &route.owner_agent_id,
                        available: available.unwrap_or(route.available),
                        capacity_units: route.capacity_units,
                        reserved_capacity_units: reserved.unwrap_or(route.reserved_capacity_units),
                        tariff_electricity_per_unit: route.tariff_electricity_per_unit,
                    },
                )?;
            } else {
                output.serialize_entry(key, route)?;
            }
        }
        output.end()
    }
}

#[derive(Serialize)]
#[serde(rename = "LogisticsRouteV1")]
struct RouteReservation<'a> {
    route_id: &'a str,
    from_ledger: &'a MaterialLedgerId,
    to_ledger: &'a MaterialLedgerId,
    kind: &'a str,
    distance_km: i64,
    priority: MaterialTransitPriority,
    owner_agent_id: &'a str,
    available: bool,
    capacity_units: i64,
    reserved_capacity_units: i64,
    tariff_electricity_per_unit: i64,
}

struct RoutesCompleted<'a> {
    base: &'a BTreeSet<String>,
    extra: &'a BTreeSet<String>,
}
impl Serialize for RoutesCompleted<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let count = self.base.len() + self.extra.difference(self.base).count();
        let mut output = serializer.serialize_seq(Some(count))?;
        for key in self.base.union(self.extra) {
            output.serialize_element(key)?;
        }
        output.end()
    }
}

struct Settled<'a>(&'a WorldState, &'a TickIndustryEdits);
impl Serialize for Settled<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let base = &self.0.settled_logistics_transit_ids;
        let changes = &self.1.settlements;
        let mut output = serializer.serialize_seq(Some(base.len() + changes.len()))?;
        visit_sorted(
            base.iter().map(|key| (key, ())),
            changes.iter(),
            |key, old, new| {
                if old.is_some() && new.is_some() {
                    return Err(serde::ser::Error::custom("repeated transit settlement"));
                }
                output.serialize_element(key)
            },
        )?;
        output.end()
    }
}
struct Pending<'a>(&'a WorldState, &'a TickMaterialReplayFields<'a>);
impl Serialize for Pending<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let base = &self.0.pending_material_transits;
        let new = self.1.pending_transits;
        let done = &self.1.industry.settlements;
        if done.is_empty() {
            return PatchedRows { base, changes: new }.serialize(serializer);
        }
        let n = base
            .len()
            .checked_add(new.len())
            .and_then(|n| n.checked_sub(done.len()))
            .ok_or_else(|| serde::ser::Error::custom("missing transit source"))?;
        let mut output = serializer.serialize_map(Some(n))?;
        let mut remaining = done.len();
        visit(base, new, |key, old, new| {
            let row = old
                .xor(new)
                .ok_or_else(|| serde::ser::Error::custom("duplicate pending transit"))?;
            if let Some(receipt) = done.get(key) {
                if receipt.job_id != *key || row.job_id != *key {
                    return Err(serde::ser::Error::custom("aliased transit settlement"));
                }
                remaining -= 1;
                Ok(())
            } else {
                output.serialize_entry(key, row)
            }
        })?;
        if remaining != 0 {
            return Err(serde::ser::Error::custom("unknown transit settlement"));
        }
        output.end()
    }
}
