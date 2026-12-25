//! Complete borrowed module maps of the current native candidate.
//! This is serialization DATA, not proof of latest-source or install authority.
use super::*;
use serde::ser::{SerializeMap, SerializeStruct};
use serde::{Serialize, Serializer};

/// Each slice is the complete selected map in strictly increasing outer-key
/// order. Empty slices mean an empty selected map, never a base fallback.
/// The caller retains every actual value owner through serialization.
#[derive(Debug, Clone, Copy)]
pub struct TickModuleStateFields<'a> {
    pub review: Option<&'a module_release_transition::TickReview>,
    pub market: Option<&'a TickMarket>,
    pub instances: &'a [(&'a str, &'a ModuleInstanceState)],
    pub targets: &'a [(&'a str, &'a ModuleInstallTarget)],
    pub artifact_owners: &'a [(&'a str, &'a str)],
    pub admission_freezes: &'a [(&'a str, &'a ModuleAdmissionFreeze)],
    pub next_instance_id: u64,
}

fn ordered<V: ?Sized>(rows: &[(&str, &V)]) -> bool {
    rows.windows(2).all(|pair| pair[0].0 < pair[1].0)
}

impl TickModuleStateFields<'_> {
    // Runtime must admit both serialization passes' hidden work separately
    // from JSON output/source scanning. For each pass, 32+4*sum(lengths)
    // visits bounds all four validation/serialization slice iterators and
    // terminals; key-comparison bytes are sum over all adjacent key lengths.
    // Also charge actual tuple/slice/scalar metadata bytes, before this call.
    pub(super) fn ordered_keys(&self) -> bool {
        ordered(self.instances)
            && ordered(self.targets)
            && ordered(self.artifact_owners)
            && ordered(self.admission_freezes)
    }
    pub(super) fn has_freezes(&self) -> bool {
        !self.admission_freezes.is_empty()
    }

    pub(super) fn serialize_owners<S: SerializeStruct>(&self, out: &mut S) -> Result<(), S::Error> {
        out.serialize_field("module_artifact_owners", &Rows(self.artifact_owners))
    }
    pub(super) fn serialize_instances<S: SerializeStruct>(
        &self,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field("module_instances", &Rows(self.instances))?;
        if self.has_freezes() {
            out.serialize_field("module_admission_freezes", &Rows(self.admission_freezes))?;
        }
        Ok(())
    }
    pub(super) fn serialize_targets<S: SerializeStruct>(
        &self,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field("installed_module_targets", &Rows(self.targets))?;
        out.serialize_field("next_module_instance_id", &self.next_instance_id)
    }
}

struct Rows<'a, V: ?Sized>(&'a [(&'a str, &'a V)]);
impl<V: Serialize + ?Sized> Serialize for Rows<'_, V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut output = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in self.0 {
            output.serialize_entry(key, value)?;
        }
        output.end()
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "tick_modules_tests.rs"]
mod tests;

/// Complete order book for one touched artifact. An absent value removes
/// the original map entry, including a final bid removed by settlement.
#[derive(Debug, Default)]
pub struct TickMarketBook {
    pub listing: Option<ModuleArtifactListingState>,
    pub bids: Option<Vec<ModuleArtifactBidState>>,
}

#[derive(Debug, Default)]
pub struct TickMarket {
    pub books: BTreeMap<String, oasis7_proto::memory_budget::ReservedValue<TickMarketBook>>,
    pub order: Option<u64>,
    pub sale: Option<u64>,
}
struct MarketMap<'a, V> {
    base: &'a BTreeMap<String, V>,
    market: &'a TickMarket,
    select: fn(&TickMarketBook) -> Option<&V>,
}
impl<V: Serialize> Serialize for MarketMap<'_, V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut count = self.base.len();
        for (key, book) in &self.market.books {
            match (self.base.contains_key(key), (self.select)(book).is_some()) {
                (true, false) => count -= 1,
                (false, true) => count += 1,
                _ => {}
            }
        }
        let mut out = serializer.serialize_map(Some(count))?;
        super::tick_material_replay::visit_sorted(
            self.base.iter(),
            self.market.books.iter(),
            |key, base, change| {
                if let Some(value) = change.map_or(base, |book| (self.select)(book)) {
                    out.serialize_entry(key, value)?;
                }
                Ok::<_, S::Error>(())
            },
        )?;
        out.end()
    }
}
impl TickMarket {
    pub(super) fn serialize_books<S: SerializeStruct>(
        &self,
        state: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "module_artifact_listings",
            &MarketMap {
                base: &state.module_artifact_listings,
                market: self,
                select: |row| row.listing.as_ref(),
            },
        )?;
        out.serialize_field(
            "module_artifact_bids",
            &MarketMap {
                base: &state.module_artifact_bids,
                market: self,
                select: |row| row.bids.as_ref(),
            },
        )
    }
}
