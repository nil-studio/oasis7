//! Preserve numeric key ordering when an industrial job terminates in FIFO.
use super::{
    TickPendingRecipeJobs,
    tick_material_replay::{PatchedRows, visit_sorted},
};
use crate::{WorldState, world_rules::TickSupplyChanges};
use serde::{
    Serialize, Serializer,
    ser::{SerializeMap, SerializeSeq, SerializeStruct},
};

struct Pending<'a>(
    &'a WorldState,
    Option<&'a TickPendingRecipeJobs<'a>>,
    &'a TickSupplyChanges<'a>,
);
impl Serialize for Pending<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let base = &self.0.pending_recipe_jobs;
        let remove = &self.2.failures;
        let edits = self.1;
        let count = base.keys().filter(|k| !remove.contains_key(*k)).count()
            + edits
                .into_iter()
                .flat_map(|r| r.keys())
                .filter(|k| !base.contains_key(*k) && !remove.contains_key(*k))
                .count();
        let mut map = s.serialize_map(Some(count))?;
        visit_sorted(
            base.iter(),
            edits.into_iter().flat_map(|rows| rows.iter()),
            |id, old, new| {
                if !remove.contains_key(id) {
                    map.serialize_entry(id, new.copied().or(old).expect("union"))?;
                }
                Ok::<_, S::Error>(())
            },
        )?;
        map.end()
    }
}
struct Finished<'a>(&'a WorldState, &'a TickSupplyChanges<'a>);
impl Serialize for Finished<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let base = &self.0.settled_recipe_job_ids;
        let added = &self.1.failures;
        let n = base.len() + added.keys().filter(|k| !base.contains(*k)).count();
        let mut seq = s.serialize_seq(Some(n))?;
        visit_sorted(base.iter().map(|id| (id, ())), added.iter(), |id, _, _| {
            seq.serialize_element(id)
        })?;
        seq.end()
    }
}
pub(super) fn jobs<S: SerializeStruct>(
    state: &WorldState,
    edits: Option<&TickSupplyChanges<'_>>,
    pending: Option<&TickPendingRecipeJobs<'_>>,
    out: &mut S,
) -> Result<(), S::Error> {
    if let Some(rows) = edits.filter(|r| !r.failures.is_empty()) {
        out.serialize_field("pending_recipe_jobs", &Pending(state, pending, rows))?;
        out.serialize_field("settled_recipe_job_ids", &Finished(state, rows))
    } else {
        if let Some(changes) = pending {
            out.serialize_field(
                "pending_recipe_jobs",
                &PatchedRows {
                    base: &state.pending_recipe_jobs,
                    changes,
                },
            )?;
        } else {
            out.serialize_field("pending_recipe_jobs", &state.pending_recipe_jobs)?;
        }
        out.serialize_field("settled_recipe_job_ids", &state.settled_recipe_job_ids)
    }
}
pub(super) fn orders<S: SerializeStruct>(
    state: &WorldState,
    industrial: Option<&TickSupplyChanges<'_>>,
    output: &mut S,
) -> Result<(), S::Error> {
    if let Some(r) = industrial {
        output.serialize_field(
            "next_industry_settlement_order",
            &r.next_order.unwrap_or(state.next_industry_settlement_order),
        )?;
        output.serialize_field(
            "industry_settlement_orders",
            &PatchedRows {
                base: &state.industry_settlement_orders,
                changes: &r.orders,
            },
        )?;
    } else {
        output.serialize_field(
            "next_industry_settlement_order",
            &state.next_industry_settlement_order,
        )?;
        output.serialize_field(
            "industry_settlement_orders",
            &state.industry_settlement_orders,
        )?;
    }
    Ok(())
}
