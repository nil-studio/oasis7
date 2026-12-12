//! Borrowed FactoryState serialization with one sparse durability replacement.
//!
//! This projection keeps the canonical FactoryState shape and field order. It
//! is used when a tick candidate changes only durability; every other field
//! remains borrowed from the original state.
use super::FactoryState;
use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};

/// Preserve the canonical FactoryDurabilityChanged reducer's numeric rule.
/// This does not validate an event or authorize a Factory update.
pub fn normalized_factory_durability_ppm(durability_ppm: i64) -> i64 {
    durability_ppm.clamp(0, 1_000_000)
}

pub struct FactoryDurabilityProjection<'a> {
    factory: &'a FactoryState,
    durability_ppm: i64,
    paused: bool,
}

impl<'a> FactoryDurabilityProjection<'a> {
    pub fn new(factory: &'a FactoryState, durability_ppm: i64) -> Self {
        Self {
            factory,
            durability_ppm,
            paused: false,
        }
    }

    pub(super) fn with_paused_production(mut self, paused: bool) -> Self {
        self.paused = paused;
        self
    }
}

impl Serialize for FactoryDurabilityProjection<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let FactoryState {
            factory_id,
            site_id,
            builder_agent_id,
            spec,
            input_ledger,
            output_ledger,
            durability_ppm: _,
            production,
            site_authority_revision,
            site_location_id,
            location_anchor_revision,
            construction_power_profile_key,
            construction_power_profile_revision,
            built_at,
        } = self.factory;

        let mut serialized_fields = 9;
        if site_authority_revision.is_some() {
            serialized_fields += 1;
        }
        if site_location_id.is_some() {
            serialized_fields += 1;
        }
        if location_anchor_revision.is_some() {
            serialized_fields += 1;
        }
        if construction_power_profile_key.is_some() {
            serialized_fields += 1;
        }
        if construction_power_profile_revision.is_some() {
            serialized_fields += 1;
        }
        let mut state = serializer.serialize_struct("FactoryState", serialized_fields)?;
        state.serialize_field("factory_id", factory_id)?;
        state.serialize_field("site_id", site_id)?;
        state.serialize_field("builder_agent_id", builder_agent_id)?;
        state.serialize_field("spec", spec)?;
        state.serialize_field("input_ledger", input_ledger)?;
        state.serialize_field("output_ledger", output_ledger)?;
        state.serialize_field("durability_ppm", &self.durability_ppm)?;
        if self.paused {
            state.serialize_field(
                "production",
                &super::industry_transition::paused_factory_production(production),
            )?;
        } else {
            state.serialize_field("production", production)?;
        }
        if let Some(value) = site_authority_revision {
            state.serialize_field("site_authority_revision", value)?;
        }
        if let Some(value) = site_location_id {
            state.serialize_field("site_location_id", value)?;
        }
        if let Some(value) = location_anchor_revision {
            state.serialize_field("location_anchor_revision", value)?;
        }
        if let Some(value) = construction_power_profile_key {
            state.serialize_field("construction_power_profile_key", value)?;
        }
        if let Some(value) = construction_power_profile_revision {
            state.serialize_field("construction_power_profile_revision", value)?;
        }
        state.serialize_field("built_at", built_at)?;
        state.end()
    }
}

#[cfg(test)]
#[path = "factory_durability_projection_tests.rs"]
mod tests;
