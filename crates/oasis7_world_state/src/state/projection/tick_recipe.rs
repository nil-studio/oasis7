//! Borrowed native recipe results in canonical WorldState order.
use super::tick_material_replay::visit_sorted;
use super::{LogisticsPathAuthorityV1, WorldState};
use crate::events::MaterialMarketQuote;
use serde::ser::{SerializeMap, SerializeStruct};
use serde::{Serialize, Serializer};
use std::collections::BTreeMap;

/// Paid replacements for completed-path quantities and current market quotes.
#[derive(Debug, Clone, Copy)]
pub struct TickRecipeFields<'a> {
    pub remaining: &'a [(&'a str, &'a i64)],
    pub quotes: &'a [(&'a str, &'a MaterialMarketQuote)],
}

impl TickRecipeFields<'_> {
    pub(super) fn ordered(&self) -> bool {
        self.remaining.windows(2).all(|rows| rows[0].0 < rows[1].0)
            && self.quotes.windows(2).all(|rows| rows[0].0 < rows[1].0)
    }
}

pub(super) fn serialize_paths<S: SerializeStruct>(
    fields: Option<&TickRecipeFields<'_>>,
    state: &WorldState,
    output: &mut S,
) -> Result<(), S::Error> {
    if let Some(fields) = fields.filter(|fields| !fields.remaining.is_empty()) {
        output.serialize_field(
            "completed_logistics_paths",
            &RecipePaths {
                base: &state.completed_logistics_paths,
                remaining: fields.remaining,
            },
        )
    } else {
        output.serialize_field(
            "completed_logistics_paths",
            &state.completed_logistics_paths,
        )
    }
}

struct RecipePaths<'a> {
    base: &'a BTreeMap<String, LogisticsPathAuthorityV1>,
    remaining: &'a [(&'a str, &'a i64)],
}

#[derive(Serialize)]
#[serde(rename = "LogisticsPathAuthorityV1")]
struct RecipePath<'a> {
    path_id: &'a str,
    route_ids: &'a [String],
    from_ledger: &'a super::MaterialLedgerId,
    to_ledger: &'a super::MaterialLedgerId,
    kind: &'a str,
    settled_amount: i64,
    remaining_recipe_amount: i64,
}

impl Serialize for RecipePaths<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut output = serializer.serialize_map(Some(self.base.len()))?;
        visit_sorted(
            self.base.iter().map(|(id, path)| (id.as_str(), path)),
            self.remaining.iter().copied(),
            |id, path, remaining| {
                let path = path
                    .ok_or_else(|| serde::ser::Error::custom("recipe projection path missing"))?;
                if let Some(remaining) = remaining {
                    output.serialize_entry(
                        id,
                        &RecipePath {
                            path_id: &path.path_id,
                            route_ids: &path.route_ids,
                            from_ledger: &path.from_ledger,
                            to_ledger: &path.to_ledger,
                            kind: &path.kind,
                            settled_amount: path.settled_amount,
                            remaining_recipe_amount: *remaining,
                        },
                    )
                } else {
                    output.serialize_entry(id, path)
                }
            },
        )?;
        output.end()
    }
}

pub(super) struct Quotes<'a> {
    pub(super) base: &'a BTreeMap<String, MaterialMarketQuote>,
    pub(super) changes: &'a [(&'a str, &'a MaterialMarketQuote)],
}

impl Serialize for Quotes<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let new_count = self
            .changes
            .iter()
            .filter(|(key, _)| !self.base.contains_key(*key))
            .count();
        let mut output = serializer.serialize_map(Some(self.base.len() + new_count))?;
        visit_sorted(
            self.base.iter().map(|(kind, quote)| (kind.as_str(), quote)),
            self.changes.iter().copied(),
            |key, base, update| output.serialize_entry(key, update.or(base).expect("union quote")),
        )?;
        output.end()
    }
}
