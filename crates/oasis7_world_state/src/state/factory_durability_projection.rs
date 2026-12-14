//! Borrowed FactoryState serialization with sparse Tick replacements.
//!
//! This projection keeps the canonical FactoryState shape and field order. It
//! borrows retained fields when a Tick candidate changes durability or production.
use super::{
    FactoryProductionSnapshot, FactoryProductionState, FactoryProductionStatus, FactoryState,
};
use crate::types::{ActionId, WorldTime};
use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};

/// Preserve the canonical FactoryDurabilityChanged reducer's numeric rule.
/// This does not validate an event or authorize a Factory update.
pub fn normalized_factory_durability_ppm(durability_ppm: i64) -> i64 {
    durability_ppm.clamp(0, 1_000_000)
}

pub struct FactoryDurabilityProjection<'a> {
    terminal: Option<&'a FactoryProductionState>,
    factory: &'a FactoryState,
    durability_ppm: i64,
    paused: bool,
    followup: TickProductionFollowup<'a>,
    recipe_start: Option<TickRecipeProduction<'a>>,
}

impl<'a> FactoryDurabilityProjection<'a> {
    pub fn new(factory: &'a FactoryState, durability_ppm: i64) -> Self {
        Self {
            factory,
            durability_ppm,
            paused: false,
            terminal: None,
            followup: TickProductionFollowup::default(),
            recipe_start: None,
        }
    }

    pub(super) fn with_terminal(mut self, terminal: Option<&'a FactoryProductionState>) -> Self {
        self.terminal = terminal;
        self
    }
    pub(super) fn with_paused_production(mut self, paused: bool) -> Self {
        self.paused = paused;
        self
    }
    pub(super) fn with_followup(mut self, followup: TickProductionFollowup<'a>) -> Self {
        self.followup = followup;
        self
    }
    pub(super) fn with_recipe_start(mut self, start: Option<TickRecipeProduction<'a>>) -> Self {
        self.recipe_start = start;
        self
    }
}

/// Borrowed production fields written by the original recipe-start reducer.
#[derive(Debug, Clone, Copy)]
pub struct TickRecipeProduction<'a> {
    pub job_id: ActionId,
    pub recipe_id: &'a str,
    pub active_jobs: u16,
    pub started_at: WorldTime,
}

/// Sparse nonterminal production changes. A later pause hides both strings
/// but retains the block time. A later start precedes the resume event.
#[derive(Debug, Default, Clone, Copy)]
pub struct TickProductionFollowup<'a> {
    pub blocked: Option<TickProductionBlock<'a>>,
    pub resumed_at: Option<WorldTime>,
}

#[derive(Debug, Clone, Copy)]
pub struct TickProductionBlock<'a> {
    pub at: WorldTime,
    pub kind: &'a str,
    pub detail: &'a str,
}

/// Keep the canonical field order while borrowing unchanged production history.
#[derive(Serialize)]
#[serde(rename = "FactoryProductionState")]
struct ProjectedProduction<'a> {
    status: FactoryProductionStatus,
    active_jobs: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    current_job_id: Option<ActionId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    current_recipe_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_started_at: Option<WorldTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_completed_at: Option<WorldTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_blocked_at: Option<WorldTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_resumed_at: Option<WorldTime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    current_blocker_kind: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    current_blocker_detail: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    current_blocker_action_id: Option<ActionId>,
    completed_jobs: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_completed_recipe_id: Option<&'a str>,
    same_recipe_repeat_count: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_completed_canonical_snapshot: Option<&'a FactoryProductionSnapshot>,
}

impl<'a> ProjectedProduction<'a> {
    fn new(base: &'a FactoryProductionState) -> Self {
        Self {
            status: base.status,
            active_jobs: base.active_jobs,
            current_job_id: base.current_job_id,
            current_recipe_id: base.current_recipe_id.as_deref(),
            last_started_at: base.last_started_at,
            last_completed_at: base.last_completed_at,
            last_blocked_at: base.last_blocked_at,
            last_resumed_at: base.last_resumed_at,
            current_blocker_kind: base.current_blocker_kind.as_deref(),
            current_blocker_detail: base.current_blocker_detail.as_deref(),
            current_blocker_action_id: base.current_blocker_action_id,
            completed_jobs: base.completed_jobs,
            last_completed_recipe_id: base.last_completed_recipe_id.as_deref(),
            same_recipe_repeat_count: base.same_recipe_repeat_count,
            last_completed_canonical_snapshot: base.last_completed_canonical_snapshot.as_ref(),
        }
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
        self.with_production(production, |row| state.serialize_field("production", row))?;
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

impl FactoryDurabilityProjection<'_> {
    fn with_production<T>(
        &self,
        production: &FactoryProductionState,
        read: impl FnOnce(&ProjectedProduction<'_>) -> T,
    ) -> T {
        let production = self.terminal.unwrap_or(production);
        // Both pause and nonterminal block clear the same previous job and
        // stable-line history. Neither replaces current_blocker_action_id.
        let cleared;
        let base = if self.paused || self.followup.blocked.is_some() {
            cleared = super::industry_transition::paused_factory_production(production);
            &cleared
        } else {
            production
        };
        let mut row = ProjectedProduction::new(base);
        if let Some(block) = self.followup.blocked {
            row.last_blocked_at = Some(block.at);
            if !self.paused {
                row.status = FactoryProductionStatus::Blocked;
                row.current_blocker_kind = Some(block.kind);
                row.current_blocker_detail = Some(block.detail);
            }
        }
        if let Some(start) = self.recipe_start {
            row.status = FactoryProductionStatus::Running;
            row.active_jobs = start.active_jobs;
            row.current_job_id = Some(start.job_id);
            row.current_recipe_id = Some(start.recipe_id);
            row.last_started_at = Some(start.started_at);
        }
        if let Some(at) = self.followup.resumed_at {
            row.status = if row.active_jobs > 0 {
                FactoryProductionStatus::Running
            } else {
                FactoryProductionStatus::Idle
            };
            row.last_resumed_at = Some(at);
            row.current_blocker_kind = None;
            row.current_blocker_detail = None;
        }

        read(&row)
    }
}
impl super::TickFactoryFields<'_> {
    /// Materialize only after the caller has funded the projected row.
    pub fn materialize_factory(&self) -> FactoryState {
        let f = self.factory;
        let production = FactoryDurabilityProjection::new(f, self.durability_ppm)
            .with_terminal(self.terminal)
            .with_paused_production(self.paused)
            .with_recipe_start(self.recipe_start)
            .with_followup(self.followup)
            .with_production(&f.production, |r| FactoryProductionState {
                status: r.status,
                active_jobs: r.active_jobs,
                current_job_id: r.current_job_id,
                current_recipe_id: r.current_recipe_id.map(str::to_owned),
                last_started_at: r.last_started_at,
                last_completed_at: r.last_completed_at,
                last_blocked_at: r.last_blocked_at,
                last_resumed_at: r.last_resumed_at,
                current_blocker_kind: r.current_blocker_kind.map(str::to_owned),
                current_blocker_detail: r.current_blocker_detail.map(str::to_owned),
                current_blocker_action_id: r.current_blocker_action_id,
                completed_jobs: r.completed_jobs,
                last_completed_recipe_id: r.last_completed_recipe_id.map(str::to_owned),
                same_recipe_repeat_count: r.same_recipe_repeat_count,
                last_completed_canonical_snapshot: r.last_completed_canonical_snapshot.cloned(),
            });
        FactoryState {
            factory_id: f.factory_id.clone(),
            site_id: f.site_id.clone(),
            builder_agent_id: f.builder_agent_id.clone(),
            spec: f.spec.clone(),
            input_ledger: f.input_ledger.clone(),
            output_ledger: f.output_ledger.clone(),
            durability_ppm: self.durability_ppm,
            production,
            site_authority_revision: f.site_authority_revision,
            site_location_id: f.site_location_id.clone(),
            location_anchor_revision: f.location_anchor_revision,
            construction_power_profile_key: f.construction_power_profile_key.clone(),
            construction_power_profile_revision: f.construction_power_profile_revision,
            built_at: f.built_at,
        }
    }
}
