use super::*;

impl ViewerRuntimeLiveServer {
    /// Keep an async provider turn's captured Runtime base stable until its
    /// lease is committed or terminalized.
    pub(super) fn should_advance_compatibility_tick(&self, iteration_logical_time: u64) -> bool {
        self.world.state().time == iteration_logical_time
            && !self
                .llm_sidecar
                .provider_cognition_lease_in_flight(self.world.read_world())
    }

    pub(super) fn advance_spatial_storm_director_if_enabled(
        &mut self,
        world_seed: &[u8],
        candidate_chunks: &[oasis7_agent_api::world_geometry::ChunkCoord],
        rule_version: u32,
    ) -> Result<Vec<String>, crate::runtime::WorldError> {
        use oasis7_world_state::spatial_storm_upside::SpatialStormDirectorModeV1;
        let Some(world) = self.world.local_world_mut() else {
            return Ok(Vec::new());
        };
        let mode = if std::env::var("OASIS7_ENABLE_SPATIAL_STORM_DIRECTOR_V1").as_deref() == Ok("1")
        {
            SpatialStormDirectorModeV1::SeededPeriodicV1 {
                epoch_period_ticks: 60,
                lead_ticks: 6,
                active_duration_ticks: 12,
                outcrop_ttl_ticks: 18,
            }
        } else {
            SpatialStormDirectorModeV1::LegacyDisabled
        };
        world.advance_seeded_spatial_storm_director_v1(
            world_seed,
            candidate_chunks,
            rule_version,
            &mode,
        )
    }
}
