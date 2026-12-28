//! Compact (`<= 1.2 KiB`) audience-redacted Wave P4-1 snapshot projection (`#11108`).

use oasis7_agent_api::phase4_duo_rd_and_frontier::{
    AuthoritativeReplenishBandV1 as RepBand, ChunkCoord3iV1,
};
use oasis7_world_gameplay_projection::frontier_survey_projection::{
    SurveyFieldNoteContextV1, project_survey_field_note_v1, verify_authoritative_replenish_band_v1,
};
use oasis7_world_state::duo_rd_fast_track::{
    DuoRdFastTrackLedgerV1, M4_PHASE4_DUO_RD_FAST_TRACK_STATE_KEY as KEY_RD,
};
use oasis7_world_state::frontier_survey_ledger::{
    FrontierSurveyLedgerV1, M4_PHASE4_FRONTIER_SURVEY_STATE_KEY as KEY_FR,
};
use oasis7_world_state::spatial_tradeoff_and_substitution::{
    M4_PHASE4_SPATIAL_SUBSTITUTION_STATE_KEY as KEY_SP, Phase4SpatialSubstitutionLedgerV1,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::runtime::WorldState;

pub const MAX_PHASE4_WAVE1_SURFACE_BYTES: usize = 1_228;

fn dec<T: DeserializeOwned>(s: &WorldState, k: &str) -> Option<T> {
    serde_json::from_slice(s.module_states.get(k)?).ok()
}

pub(crate) fn project_phase4_wave1_card(state: &WorldState, viewer: Option<&str>) -> Option<Value> {
    let sp = dec::<Phase4SpatialSubstitutionLedgerV1>(state, KEY_SP).filter(|l| l.mode.is_active());
    let rd = dec::<DuoRdFastTrackLedgerV1>(state, KEY_RD).filter(|l| l.mode.is_active());
    let fr = dec::<FrontierSurveyLedgerV1>(state, KEY_FR).filter(|l| l.mode.is_active());
    let site_tradeoff = sp.as_ref().and_then(|l| {
        let r = l.site_tradeoff_receipts_by_factory.values().next_back()?;
        Some(json!({ "factory_id": r.factory_id, "chosen_site_id": r.chosen_site_id, "chosen_archetype": r.chosen_archetype, "input_haul_loss_delta_ppm": r.input_haul_loss_delta_ppm, "mitigation_pressure_band": r.mitigation_pressure_band }))
    });
    let blueprint = rd.as_ref().and_then(|l| {
        let b = l.blueprint_editions.values().next_back()?;
        Some(json!({ "lineage_id": b.lineage_id, "efficiency_discount_bps": b.efficiency_discount_bps, "edition_serial": b.edition_serial }))
    });
    let field_note = fr.as_ref().and_then(|l| {
        let site = l.frontier_sites.values().next_back()?;
        let ctx = SurveyFieldNoteContextV1 { current_tick: state.time, recorded_storm_count: state.crises.len() as u32, settled_depot_plaque_count: 0 };
        let n = project_survey_field_note_v1(site, l.pioneer_window(site.chunk_coord), viewer, ctx);
        let rep = match verify_authoritative_replenish_band_v1(None, "live", ChunkCoord3iV1::default(), None) {
            RepBand::Unavailable { .. } => "unavailable",
            RepBand::Verified { .. } => "verified",
        };
        Some(json!({ "site_id": n.site_id, "chunk": n.chunk_coord_label, "audience": n.audience, "hazard": n.public_hazard_tier, "anomaly": n.anomaly_kind, "band": n.mineral_band, "expires_at_tick": n.pioneer_expires_at_tick, "text_zh": n.text_zh, "text_en": n.text_en, "replenish_status": rep }))
    });
    if site_tradeoff.is_none() && blueprint.is_none() && field_note.is_none() {
        return None;
    }
    let out = json!({ "site_tradeoff": site_tradeoff, "blueprint": blueprint, "frontier_note": field_note });
    (serde_json::to_vec(&out).map_or(usize::MAX, |b| b.len()) <= MAX_PHASE4_WAVE1_SURFACE_BYTES)
        .then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_agent_api::phase4_duo_rd_and_frontier::PioneerAllowedStepV1::FirstExtractionBatch;
    use oasis7_world_gameplay_projection::frontier_survey_projection::FRONTIER_SURVEY_FORBIDDEN_PUBLIC_KEYS;
    use oasis7_world_state::frontier_survey_ledger::SettleDeepSurveyInputV1;

    #[test]
    fn wave1_card_stays_within_1_2_kib_and_redacts_stranger_pioneer_fields() {
        let mut st = WorldState::default();
        assert!(project_phase4_wave1_card(&st, Some("a")).is_none());
        let (mut fr, c0, c1) = (
            FrontierSurveyLedgerV1::new_active(19, 1),
            ChunkCoord3iV1::new(0, 0, 0),
            ChunkCoord3iV1::new(1, 0, 0),
        );
        fr.active_core_chunks.insert(c0);
        fr.admit_adjacent_frontier_chunk_v1(c1, c0, true).unwrap();
        fr.settle_deep_survey_and_issue_pioneer_window_v1(SettleDeepSurveyInputV1 {
            request_id: "r1".into(),
            chunk_coord: c1,
            explorer_owner_id: "a".into(),
            has_valid_sensor_pack: true,
            allowed_step: FirstExtractionBatch,
            settled_at_tick: 10,
            window_duration_ticks: 100,
        })
        .unwrap();
        st.time = 20;
        st.module_states
            .insert(KEY_FR.into(), serde_json::to_vec(&fr).unwrap());
        let holder = project_phase4_wave1_card(&st, Some("a")).unwrap();
        assert_eq!(holder["frontier_note"]["expires_at_tick"], 110);
        let raw =
            serde_json::to_string(&project_phase4_wave1_card(&st, Some("b")).unwrap()).unwrap();
        assert!(
            raw.len() <= MAX_PHASE4_WAVE1_SURFACE_BYTES
                && FRONTIER_SURVEY_FORBIDDEN_PUBLIC_KEYS
                    .iter()
                    .all(|k| !raw.contains(k))
        );
    }
}
