//! Borrowed canonical DATA for build starts and completions in one Tick.
use super::{super::*, tick_material_replay::visit_sorted};
use crate::IndustryStage;
use oasis7_proto::memory_budget::ReservedValue;
use serde::ser::{Error, SerializeMap, SerializeSeq, SerializeStruct};
use serde::{Serialize, Serializer};

type Jobs = BTreeMap<ActionId, ReservedValue<FactoryBuildJobState>>;

#[derive(Debug)]
pub struct TickFactoryBuildFields<'a> {
    pub started: &'a Jobs,
    pub settled: &'a BTreeSet<ActionId>,
    pub receipts: &'a [(&'a str, &'a FactoryBuildPowerObligationV1)],
    pub recycled: &'a [(&'a str, &'a FactoryRecycleReceiptV1)],
    pub stage: Option<(IndustryStage, WorldTime)>,
}

impl TickFactoryBuildFields<'_> {
    pub(in super::super) fn matches_factory_rows(
        &self,
        state: &WorldState,
        rows: &[TickFactoryFields<'_>],
    ) -> bool {
        if state
            .factories
            .len()
            .checked_add(self.settled.len())
            .and_then(|total| total.checked_sub(self.recycled.len()))
            != Some(rows.len())
            || !rows.windows(2).all(|pair| pair[0].id < pair[1].id)
            || !self.recycled.windows(2).all(|pair| pair[0].0 < pair[1].0)
        {
            return false;
        }

        // Reconstitute the ordered factory keys before retirement. Construction
        // receipts survive even when a newly completed row was recycled.
        let mut retained = state.factories.iter().peekable();
        let mut receipts = self.receipts.iter().peekable();
        visit_sorted(
            rows.iter().map(|row| (row.id, row.factory)),
            self.recycled.iter().copied(),
            |id, active, retired| {
                if active.is_some() == retired.is_some()
                    || retired.is_some_and(|receipt| receipt.factory_id != id)
                {
                    return Err(());
                }
                if let Some((key, factory)) = retained.peek() {
                    match id.cmp(key.as_str()) {
                        std::cmp::Ordering::Equal => {
                            if active.is_some_and(|row| !std::ptr::eq(row, *factory)) {
                                return Err(());
                            }
                            retained.next();
                            return Ok(());
                        }
                        std::cmp::Ordering::Greater => return Err(()),
                        std::cmp::Ordering::Less => {}
                    }
                }
                if active.is_some_and(|row| row.factory_id != id) {
                    return Err(());
                }
                if receipts.peek().is_some_and(|(key, _)| *key == id) {
                    receipts.next();
                }
                Ok(())
            },
        )
        .is_ok()
            && retained.next().is_none()
            && receipts.next().is_none()
    }

    pub(super) fn serialize_retired<S: SerializeStruct>(
        &self,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        if self.recycled.is_empty() {
            return output.serialize_field("retired_factory_ids", &state.retired_factory_ids);
        }
        output.serialize_field(
            "retired_factory_ids",
            &RetiredIds {
                retained: &state.retired_factory_ids,
                latest: self.recycled,
            },
        )
    }

    pub(super) fn serialize_recycled<S: SerializeStruct>(
        &self,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        output.serialize_field(
            "factory_recycle_receipts",
            &RecycleReceipts {
                retained: &state.factory_recycle_receipts,
                latest: self.recycled,
            },
        )
    }

    pub(super) fn serialize_jobs<S: SerializeStruct>(
        &self,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        if self.settled.is_empty() {
            output.serialize_field(
                "settled_factory_build_ids",
                &state.settled_factory_build_ids,
            )?;
        } else {
            output.serialize_field(
                "settled_factory_build_ids",
                &SettledBuilds {
                    retained: &state.settled_factory_build_ids,
                    added: self.settled,
                },
            )?;
        }
        output.serialize_field(
            "pending_factory_builds",
            &PendingBuilds {
                retained: &state.pending_factory_builds,
                started: self.started,
                settled: self.settled,
            },
        )
    }

    pub(super) fn serialize_receipts<S: SerializeStruct>(
        &self,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        if self.receipts.is_empty() {
            if !state.factory_construction_receipts.is_empty() {
                output.serialize_field(
                    "factory_construction_receipts",
                    &state.factory_construction_receipts,
                )?;
            }
            return Ok(());
        }
        output.serialize_field(
            "factory_construction_receipts",
            &ConstructionReceipts {
                retained: &state.factory_construction_receipts,
                latest: self.receipts,
            },
        )
    }
}

struct SettledBuilds<'a> {
    retained: &'a BTreeSet<ActionId>,
    added: &'a BTreeSet<ActionId>,
}

impl Serialize for SettledBuilds<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let count = self
            .retained
            .len()
            .checked_add(self.added.len())
            .ok_or_else(|| S::Error::custom("settled build ID count"))?;
        let mut output = serializer.serialize_seq(Some(count))?;
        visit_sorted(
            self.retained.iter().map(|id| (id, ())),
            self.added.iter().map(|id| (id, ())),
            |id, retained, added| {
                if retained.is_some() && added.is_some() {
                    return Err(S::Error::custom("duplicate settled build ID"));
                }
                output.serialize_element(id)
            },
        )?;
        output.end()
    }
}

struct PendingBuilds<'a> {
    retained: &'a BTreeMap<ActionId, FactoryBuildJobState>,
    started: &'a Jobs,
    settled: &'a BTreeSet<ActionId>,
}

impl Serialize for PendingBuilds<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let count = self
            .retained
            .len()
            .checked_add(self.started.len())
            .and_then(|count| count.checked_sub(self.settled.len()))
            .ok_or_else(|| S::Error::custom("pending build ID count"))?;
        let mut output = serializer.serialize_map(Some(count))?;
        let mut settled = self.settled.iter().peekable();
        visit_sorted(
            self.retained.iter(),
            self.started.iter().map(|(id, row)| (id, &**row)),
            |id, retained, started| {
                let row = match (retained, started) {
                    (Some(row), None) | (None, Some(row)) => row,
                    _ => return Err(S::Error::custom("duplicate pending build ID")),
                };
                match settled.peek().map(|next| next.cmp(&id)) {
                    Some(std::cmp::Ordering::Less) => {
                        Err(S::Error::custom("settled build missing pending row"))
                    }
                    Some(std::cmp::Ordering::Equal) => {
                        settled.next();
                        Ok(())
                    }
                    _ => output.serialize_entry(id, row),
                }
            },
        )?;
        if settled.next().is_some() {
            return Err(S::Error::custom("settled build missing pending row"));
        }
        output.end()
    }
}

struct ConstructionReceipts<'a> {
    retained: &'a BTreeMap<String, FactoryBuildPowerObligationV1>,
    latest: &'a [(&'a str, &'a FactoryBuildPowerObligationV1)],
}

impl Serialize for ConstructionReceipts<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.latest.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
            return Err(S::Error::custom("construction receipt key order"));
        }
        let added = self
            .latest
            .iter()
            .filter(|(key, _)| !self.retained.contains_key(*key))
            .count();
        let count = self
            .retained
            .len()
            .checked_add(added)
            .ok_or_else(|| S::Error::custom("construction receipt count"))?;
        let mut output = serializer.serialize_map(Some(count))?;
        visit_sorted(
            self.retained.iter().map(|(key, row)| (key.as_str(), row)),
            self.latest.iter().copied(),
            |key, retained, latest| {
                output.serialize_entry(key, latest.or(retained).expect("receipt row"))
            },
        )?;
        output.end()
    }
}

pub(super) fn serialize_progress<S: SerializeStruct>(
    industrial: Option<&crate::world_rules::TickSupplyChanges<'_>>,
    retained: &IndustryProgressState,
    completions: u64,
    update: Option<(IndustryStage, WorldTime)>,
    recipe: Option<&super::TickRecipeFields<'_>>,
    output: &mut S,
) -> Result<(), S::Error> {
    let (stage, time) = update.unwrap_or((retained.stage, retained.stage_updated_at));
    output.serialize_field(
        "industry_progress",
        &Progress {
            industrial,
            completions,
            retained,
            stage,
            time,
            recipe,
        },
    )
}

struct Progress<'a> {
    industrial: Option<&'a crate::world_rules::TickSupplyChanges<'a>>,
    completions: u64,
    recipe: Option<&'a super::TickRecipeFields<'a>>,
    retained: &'a IndustryProgressState,
    stage: IndustryStage,
    time: WorldTime,
}

impl Serialize for Progress<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let IndustryProgressState {
            stage: _,
            stage_updated_at: _,
            completed_recipe_jobs,
            completed_material_transits,
            starter_industrial_milestone,
            latest_market_quotes,
        } = self.retained;
        let starter_industrial_milestone = self
            .industrial
            .and_then(|r| r.milestone)
            .or(starter_industrial_milestone.as_ref());
        let mut output = serializer.serialize_struct(
            "IndustryProgressState",
            5 + usize::from(starter_industrial_milestone.is_some()),
        )?;
        output.serialize_field("stage", &self.stage)?;
        output.serialize_field("stage_updated_at", &self.time)?;
        output.serialize_field(
            "completed_recipe_jobs",
            &completed_recipe_jobs
                .saturating_add(self.industrial.map_or(0, |r| r.completed.len() as u64)),
        )?;
        output.serialize_field(
            "completed_material_transits",
            &completed_material_transits.saturating_add(self.completions),
        )?;
        if let Some(milestone) = starter_industrial_milestone {
            output.serialize_field("starter_industrial_milestone", milestone)?;
        }
        if let Some(recipe) = self.recipe.filter(|fields| !fields.quotes.is_empty()) {
            output.serialize_field(
                "latest_market_quotes",
                &super::tick_recipe::Quotes {
                    base: latest_market_quotes,
                    changes: recipe.quotes,
                },
            )?;
        } else {
            output.serialize_field("latest_market_quotes", latest_market_quotes)?;
        }
        output.end()
    }
}

struct RetiredIds<'a> {
    retained: &'a BTreeSet<String>,
    latest: &'a [(&'a str, &'a FactoryRecycleReceiptV1)],
}

impl Serialize for RetiredIds<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let count = self
            .retained
            .len()
            .checked_add(self.latest.len())
            .ok_or_else(|| S::Error::custom("retired factory count"))?;
        let mut output = serializer.serialize_seq(Some(count))?;
        visit_sorted(
            self.retained.iter().map(|id| (id.as_str(), ())),
            self.latest.iter().copied(),
            |id, retained, added| {
                if retained.is_some() && added.is_some() {
                    return Err(S::Error::custom("factory already retired"));
                }
                output.serialize_element(id)
            },
        )?;
        output.end()
    }
}

struct RecycleReceipts<'a> {
    retained: &'a BTreeMap<String, FactoryRecycleReceiptV1>,
    latest: &'a [(&'a str, &'a FactoryRecycleReceiptV1)],
}

impl Serialize for RecycleReceipts<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let count = self
            .retained
            .len()
            .checked_add(self.latest.len())
            .ok_or_else(|| S::Error::custom("factory recycle receipt count"))?;
        let mut output = serializer.serialize_map(Some(count))?;
        visit_sorted(
            self.retained.iter().map(|(key, row)| (key.as_str(), row)),
            self.latest.iter().copied(),
            |key, retained, latest| match (retained, latest) {
                (Some(row), None) | (None, Some(row)) => output.serialize_entry(key, row),
                _ => Err(S::Error::custom("duplicate factory recycle receipt")),
            },
        )?;
        output.end()
    }
}

#[test]
fn same_tick_completion_can_retire_once_with_the_matching_receipt() {
    let state = WorldState::default();
    let receipt = FactoryRecycleReceiptV1 {
        factory_id: "f".into(),
        ..Default::default()
    };
    let started = Jobs::new();
    let settled = BTreeSet::from([1]);
    let mut builds = TickFactoryBuildFields {
        started: &started,
        settled: &settled,
        receipts: &[],
        recycled: &[("f", &receipt)],
        stage: None,
    };
    assert!(builds.matches_factory_rows(&state, &[]));
    let wrong = [("other", &receipt)];
    builds.recycled = &wrong;
    assert!(!builds.matches_factory_rows(&state, &[]));
    let double = [("f", &receipt), ("f", &receipt)];
    builds.recycled = &double;
    assert!(!builds.matches_factory_rows(&state, &[]));
    builds.recycled = &[];
    assert!(!builds.matches_factory_rows(&state, &[]));
}
