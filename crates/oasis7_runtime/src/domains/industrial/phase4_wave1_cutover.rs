//! Journaled runtime admission & settlement entrypoints for Phase-4 Wave P4-1 (`#11108`).

use oasis7_agent_api::phase4_duo_rd_and_frontier::{
    ChunkCoord3iV1, Phase4DuoRdFrontierRuleModeV1, PioneerAllowedStepV1, PioneerWindowV1,
};
use oasis7_agent_api::phase4_spatial_and_substitution::{
    Phase4SpatialIndustrialRuleModeV1, SiteTopologyCandidateInputV1,
    SiteTradeoffEvaluationOutcomeV1,
};
use oasis7_world_state::duo_rd_fast_track::{
    ActivateDuoRdCharterInputV1, DuoRdActivationReceiptV1, DuoRdFastTrackLedgerV1,
    M4_PHASE4_DUO_RD_FAST_TRACK_STATE_KEY,
};
use oasis7_world_state::frontier_survey_ledger::{
    FrontierSurveyLedgerV1, M4_PHASE4_FRONTIER_SURVEY_STATE_KEY, SettleDeepSurveyInputV1,
};
use oasis7_world_state::spatial_tradeoff_and_substitution::{
    M4_PHASE4_SPATIAL_SUBSTITUTION_STATE_KEY, Phase4SpatialSubstitutionLedgerV1,
};

use crate::{World, WorldError};

fn ser_err<E: std::fmt::Display>(err: E) -> WorldError {
    WorldError::DistributedStateInvalid(format!("phase4_wave1: {err}"))
}

impl World {
    fn put_wave1_mod(
        &mut self,
        key: &str,
        trace: String,
        bytes: Vec<u8>,
    ) -> Result<(), WorldError> {
        let mut ms = self.state.module_states.clone();
        ms.insert(key.into(), bytes);
        let mut st = self.state.clone();
        st.module_states = ms;
        self.commit_journaled_system_state_update(trace, st)
    }

    /// Enables Wave P4-1 spatial industrial, duo RD fast-track, and frontier survey ledgers.
    pub fn enable_phase4_wave1_industrial_and_frontier(
        &mut self,
        world_seed: u64,
        rules_version: u32,
        core_chunks: &[ChunkCoord3iV1],
    ) -> Result<(), WorldError> {
        let sp = Phase4SpatialSubstitutionLedgerV1 {
            mode: Phase4SpatialIndustrialRuleModeV1::ActiveV1,
            ..Default::default()
        };
        let rd = DuoRdFastTrackLedgerV1 {
            mode: Phase4DuoRdFrontierRuleModeV1::ActiveV1,
            ..Default::default()
        };
        let mut fr = FrontierSurveyLedgerV1::new_active(world_seed, rules_version);
        fr.active_core_chunks.extend(core_chunks.iter().copied());
        self.put_wave1_mod(
            M4_PHASE4_SPATIAL_SUBSTITUTION_STATE_KEY,
            "phase4-wave1-enable-spatial".into(),
            serde_json::to_vec(&sp).map_err(ser_err)?,
        )?;
        self.put_wave1_mod(
            M4_PHASE4_DUO_RD_FAST_TRACK_STATE_KEY,
            "phase4-wave1-enable-duo-rd".into(),
            serde_json::to_vec(&rd).map_err(ser_err)?,
        )?;
        self.put_wave1_mod(
            M4_PHASE4_FRONTIER_SURVEY_STATE_KEY,
            "phase4-wave1-enable-frontier".into(),
            serde_json::to_vec(&fr).map_err(ser_err)?,
        )
    }

    /// Evaluates and journals an immutable `SiteTradeoffReceiptV1` at current world time.
    pub fn record_factory_site_tradeoff_journaled(
        &mut self,
        factory_id: &str,
        chosen_site_id: &str,
        candidates: &[SiteTopologyCandidateInputV1],
    ) -> Result<SiteTradeoffEvaluationOutcomeV1, WorldError> {
        let mut ledger = self
            .state
            .module_states
            .get(M4_PHASE4_SPATIAL_SUBSTITUTION_STATE_KEY)
            .map(|b| serde_json::from_slice::<Phase4SpatialSubstitutionLedgerV1>(b))
            .transpose()
            .map_err(ser_err)?
            .unwrap_or_default();
        let out = ledger
            .record_factory_built_site_tradeoff_v1(
                factory_id,
                chosen_site_id,
                candidates,
                self.state.time,
            )
            .map_err(ser_err)?;
        if matches!(out, SiteTradeoffEvaluationOutcomeV1::Evaluated { .. }) {
            self.put_wave1_mod(
                M4_PHASE4_SPATIAL_SUBSTITUTION_STATE_KEY,
                format!("phase4-site-tradeoff-{factory_id}"),
                serde_json::to_vec(&ledger).map_err(ser_err)?,
            )?;
        }
        Ok(out)
    }

    /// Admits a 6-adjacent frontier chunk and settles first `SensorPack` deep survey into `PioneerWindowV1`.
    pub fn admit_and_survey_frontier_site_journaled(
        &mut self,
        request_id: &str,
        frontier_chunk: ChunkCoord3iV1,
        anchor_active_chunk: ChunkCoord3iV1,
        explorer_owner_id: &str,
        allowed_step: PioneerAllowedStepV1,
        window_duration_ticks: u64,
    ) -> Result<PioneerWindowV1, WorldError> {
        let mut ledger = self
            .state
            .module_states
            .get(M4_PHASE4_FRONTIER_SURVEY_STATE_KEY)
            .map(|b| serde_json::from_slice::<FrontierSurveyLedgerV1>(b))
            .transpose()
            .map_err(ser_err)?
            .unwrap_or_default();
        ledger
            .admit_adjacent_frontier_chunk_v1(frontier_chunk, anchor_active_chunk, true)
            .map_err(ser_err)?;
        let win = ledger
            .settle_deep_survey_and_issue_pioneer_window_v1(SettleDeepSurveyInputV1 {
                request_id: request_id.into(),
                chunk_coord: frontier_chunk,
                explorer_owner_id: explorer_owner_id.into(),
                has_valid_sensor_pack: true,
                allowed_step,
                settled_at_tick: self.state.time,
                window_duration_ticks,
            })
            .map_err(ser_err)?;
        self.put_wave1_mod(
            M4_PHASE4_FRONTIER_SURVEY_STATE_KEY,
            format!("phase4-frontier-survey-{request_id}"),
            serde_json::to_vec(&ledger).map_err(ser_err)?,
        )?;
        Ok(win)
    }

    /// Journals activation of a `duo-expedition-rd-preset-v1` charter on funded payer balances.
    pub fn activate_duo_rd_fast_charter_journaled(
        &mut self,
        input: ActivateDuoRdCharterInputV1,
    ) -> Result<DuoRdActivationReceiptV1, WorldError> {
        let mut ledger = self
            .state
            .module_states
            .get(M4_PHASE4_DUO_RD_FAST_TRACK_STATE_KEY)
            .map(|b| serde_json::from_slice::<DuoRdFastTrackLedgerV1>(b))
            .transpose()
            .map_err(ser_err)?
            .unwrap_or_default();
        let cid = input.charter_id.clone();
        let rec = ledger.activate_duo_rd_charter_v1(input).map_err(ser_err)?;
        self.put_wave1_mod(
            M4_PHASE4_DUO_RD_FAST_TRACK_STATE_KEY,
            format!("phase4-duo-rd-activate-{cid}"),
            serde_json::to_vec(&ledger).map_err(ser_err)?,
        )?;
        Ok(rec)
    }
}

#[cfg(test)]
mod tests;
