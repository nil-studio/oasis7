//! Rule-gated runtime director for seeded periodic spatial storms.

use std::collections::BTreeSet;

use oasis7_agent_api::world_geometry::ChunkCoord;
use oasis7_world_state::spatial_storm_upside::{
    SpatialStormDirectorModeV1, derive_periodic_chunk_crisis_candidate_v1,
};

use super::World;
use crate::WorldError;

impl World {
    /// Advances the rule-gated seeded spatial storm director for `candidate_chunks`.
    ///
    /// Under `SpatialStormDirectorModeV1::LegacyDisabled`, performs zero state writes,
    /// emits zero events, and immediately returns `Ok(Vec::new())`.
    pub fn advance_seeded_spatial_storm_director_v1(
        &mut self,
        world_seed: &[u8],
        candidate_chunks: &[ChunkCoord],
        rule_version: u32,
        mode: &SpatialStormDirectorModeV1,
    ) -> Result<Vec<String>, WorldError> {
        let SpatialStormDirectorModeV1::SeededPeriodicV1 {
            epoch_period_ticks, ..
        } = *mode
        else {
            return Ok(Vec::new());
        };

        if epoch_period_ticks == 0 || candidate_chunks.is_empty() {
            return Ok(Vec::new());
        }

        let now = self.state.time;
        let epoch_index = now / epoch_period_ticks;
        let existing_ids: BTreeSet<String> = self
            .state
            .spatial_beacon_registry()
            .map(|reg| reg.spatial_crises_v2.keys().cloned().collect())
            .unwrap_or_default();

        let mut registered_ids = Vec::new();
        let mut seen_this_call = BTreeSet::new();

        for &chunk in candidate_chunks {
            let Some(candidate) = derive_periodic_chunk_crisis_candidate_v1(
                world_seed,
                chunk,
                epoch_index,
                rule_version,
                mode,
            ) else {
                continue;
            };
            if existing_ids.contains(&candidate.crisis_id)
                || !seen_this_call.insert(candidate.crisis_id.clone())
            {
                continue;
            }
            let crisis_id = candidate.crisis_id.clone();
            self.register_spatial_crisis_v2(candidate)?;
            registered_ids.push(crisis_id);
        }

        Ok(registered_ids)
    }
}
