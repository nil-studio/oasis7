//! Compact (`<= 1.2 KiB`) audience-redacted Wave P4-1 snapshot projection (`#11108`).

use oasis7_agent_api::phase4_duo_rd_and_frontier::ChunkCoord3iV1;
use oasis7_world_projection::frontier_survey_projection::{
    SurveyFieldNoteContextV1, project_survey_field_note_v1, verify_authoritative_replenish_band_v1,
};
use oasis7_world_state::duo_rd_fast_track::{
    DuoRdFastTrackLedgerV1, M4_PHASE4_DUO_RD_FAST_TRACK_STATE_KEY,
};
use oasis7_world_state::frontier_survey_ledger::{
    FrontierSurveyLedgerV1, M4_PHASE4_FRONTIER_SURVEY_STATE_KEY,
};
use oasis7_world_state::spatial_tradeoff_and_substitution::{
    M4_PHASE4_SPATIAL_SUBSTITUTION_STATE_KEY, Phase4SpatialSubstitutionLedgerV1,
};
use serde_json::{Value, json};

use crate::runtime::WorldState;

/// Hard serialized byte ceiling (`1.2 KiB = 1_228 bytes`) for Wave P4-1 snapshot payload.
pub const MAX_PHASE4_WAVE1_SURFACE_BYTES: usize = 1_228;

pub(crate) fn project_phase4_wave1_card(
    state: &WorldState,
    viewer_owner_id: Option<&str>,
) -> Option<Value> {
    let sp = state
        .module_states
        .get(M4_PHASE4_SPATIAL_SUBSTITUTION_STATE_KEY)
        .and_then(|b| serde_json::from_slice::<Phase4SpatialSubstitutionLedgerV1>(b).ok())
        .filter(|l| l.mode.is_active());
    let rd = state
        .module_states
        .get(M4_PHASE4_DUO_RD_FAST_TRACK_STATE_KEY)
        .and_then(|b| serde_json::from_slice::<DuoRdFastTrackLedgerV1>(b).ok())
        .filter(|l| l.mode.is_active());
    let fr = state
        .module_states
        .get(M4_PHASE4_FRONTIER_SURVEY_STATE_KEY)
        .and_then(|b| serde_json::from_slice::<FrontierSurveyLedgerV1>(b).ok())
        .filter(|l| l.mode.is_active());
    if sp.is_none() && rd.is_none() && fr.is_none() {
        return None;
    }

    let site_tradeoff = sp.as_ref().and_then(|l| {
        let r = l.site_tradeoff_receipts.values().next_back()?;
        Some(json!({
            "factory_id": r.factory_id,
            "chosen_site_id": r.chosen_site_id,
            "chosen_archetype": r.chosen_archetype,
            "input_haul_loss_delta_ppm": r.input_haul_loss_delta_ppm,
            "mitigation_pressure_band": r.mitigation_pressure_band,
        }))
    });
    let blueprint = rd.as_ref().and_then(|l| {
        let b = l.blueprint_editions.values().next_back()?;
        Some(json!({
            "lineage_id": b.lineage_id,
            "efficiency_discount_bps": b.efficiency_discount_bps,
            "edition_serial": b.edition_serial,
        }))
    });
    let field_note = fr.as_ref().and_then(|l| {
        let site = l.frontier_sites.values().next_back()?;
        let win = l.pioneer_window(site.chunk_coord);
        let note = project_survey_field_note_v1(
            site,
            win,
            viewer_owner_id,
            SurveyFieldNoteContextV1 {
                current_tick: state.time,
                recorded_storm_count: state.crises.len() as u32,
                settled_depot_plaque_count: 0,
            },
        );
        let rep = verify_authoritative_replenish_band_v1(
            None,
            "live",
            ChunkCoord3iV1::default(),
            None,
        );
        Some(json!({
            "site_id": note.site_id,
            "chunk": note.chunk_coord_label,
            "audience": note.audience,
            "hazard": note.public_hazard_tier,
            "anomaly": note.anomaly_kind,
            "band": note.mineral_band,
            "expires_at_tick": note.pioneer_expires_at_tick,
            "text_zh": note.text_zh,
            "text_en": note.text_en,
            "replenish_status": match rep {
                oasis7_agent_api::phase4_duo_rd_and_frontier::AuthoritativeReplenishBandV1::Unavailable { .. } => "unavailable",
                oasis7_agent_api::phase4_duo_rd_and_frontier::AuthoritativeReplenishBandV1::Verified { .. } => "verified",
            },
        }))
    });
    if site_tradeoff.is_none() && blueprint.is_none() && field_note.is_none() {
        return None;
    }
    let payload = json!({
        "site_tradeoff": site_tradeoff,
        "blueprint": blueprint,
        "frontier_note": field_note,
    });
    (serde_json::to_vec(&payload).map_or(usize::MAX, |b| b.len()) <= MAX_PHASE4_WAVE1_SURFACE_BYTES)
        .then_some(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_agent_api::phase4_duo_rd_and_frontier::PioneerAllowedStepV1;
    use oasis7_world_projection::frontier_survey_projection::FRONTIER_SURVEY_FORBIDDEN_PUBLIC_KEYS;
    use oasis7_world_state::frontier_survey_ledger::SettleDeepSurveyInputV1;

    #[test]
    fn wave1_card_stays_within_1_2_kib_and_redacts_stranger_pioneer_fields() {
        let mut st = WorldState::default();
        assert!(project_phase4_wave1_card(&st, Some("owner-a")).is_none());

        let mut fr = FrontierSurveyLedgerV1::new_active(19, 1);
        let c0 = ChunkCoord3iV1::new(0, 0, 0);
        let c1 = ChunkCoord3iV1::new(1, 0, 0);
        fr.active_core_chunks.insert(c0);
        fr.admit_adjacent_frontier_chunk_v1(c1, c0, true).unwrap();
        fr.settle_deep_survey_and_issue_pioneer_window_v1(SettleDeepSurveyInputV1 {
            request_id: "r1".into(),
            chunk_coord: c1,
            explorer_owner_id: "owner-a".into(),
            has_valid_sensor_pack: true,
            allowed_step: PioneerAllowedStepV1::FirstExtractionBatch,
            settled_at_tick: 10,
            window_duration_ticks: 100,
        })
        .unwrap();
        st.time = 20;
        st.module_states.insert(
            M4_PHASE4_FRONTIER_SURVEY_STATE_KEY.into(),
            serde_json::to_vec(&fr).unwrap(),
        );

        let holder = project_phase4_wave1_card(&st, Some("owner-a")).expect("holder card");
        assert!(serde_json::to_vec(&holder).unwrap().len() <= MAX_PHASE4_WAVE1_SURFACE_BYTES);
        assert_eq!(holder["frontier_note"]["expires_at_tick"], 110);

        let stranger = project_phase4_wave1_card(&st, Some("owner-b")).expect("stranger card");
        let raw = serde_json::to_string(&stranger).unwrap();
        assert!(raw.len() <= MAX_PHASE4_WAVE1_SURFACE_BYTES);
        assert!(stranger["frontier_note"]["band"].is_null());
        for k in FRONTIER_SURVEY_FORBIDDEN_PUBLIC_KEYS {
            assert!(!raw.contains(k));
        }
    }
}
