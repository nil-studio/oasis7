use oasis7_agent_api::phase4_duo_rd_and_frontier::{
    AuthoritativeReplenishBandV1, BeltAnomalyKindV1, ChunkCoord3iV1, PioneerAllowedStepV1,
    PublicSafetyHazardTierV1, ReplenishBudgetWaterlineV1, SurveyFieldNoteAudienceV1,
    derive_belt_survey_site_v1,
};
use oasis7_world_state::frontier_survey_ledger::{FrontierSurveyLedgerV1, SettleDeepSurveyInputV1};

use super::{
    FRONTIER_SURVEY_FORBIDDEN_PUBLIC_KEYS, ReplenishBandClaimsV1, SignedReplenishBandEnvelopeV1,
    SurveyFieldNoteContextV1, compute_replenish_band_authority_digest_v1,
    project_belt_survey_site_view_v1, project_survey_field_note_v1,
    validate_survey_field_note_fact_only_v1, verify_authoritative_replenish_band_v1,
};

fn find_radiation_chunk(seed: u64) -> ChunkCoord3iV1 {
    for step in 1..=64 {
        let coord = ChunkCoord3iV1::new(step, 0, 0);
        let site = derive_belt_survey_site_v1(seed, coord, 1);
        if site.hidden_anomaly_kind == BeltAnomalyKindV1::HighRadiationRarePocket {
            return coord;
        }
    }
    panic!("expected at least one HighRadiationRarePocket within 64 chunks");
}

#[test]
fn pre_survey_projection_masks_hidden_tiers_while_disclosing_radiation_safety_floor() {
    let rad_coord = find_radiation_chunk(404);
    let site = derive_belt_survey_site_v1(404, rad_coord, 1);
    assert!(matches!(
        site.public_hazard_tier,
        PublicSafetyHazardTierV1::ElevatedRadiationWarning
            | PublicSafetyHazardTierV1::SevereRadiationHazard
    ));

    let view = project_belt_survey_site_view_v1(&site, None, Some("owner-scout"), 100);
    assert!(!view.deep_survey_settled);
    assert_eq!(
        view.audience,
        SurveyFieldNoteAudienceV1::PublicSafetyBaselineOnly
    );
    assert_eq!(view.visible_anomaly_kind, None);
    assert_eq!(view.visible_mineral_band, None);
    assert_eq!(view.public_hazard_tier, site.public_hazard_tier);

    let json = serde_json::to_string(&view).expect("serialize public view");
    for forbidden in FRONTIER_SURVEY_FORBIDDEN_PUBLIC_KEYS {
        assert!(
            !json.contains(forbidden),
            "public pre-survey JSON leaked forbidden key {forbidden}: {json}"
        );
    }
}

#[test]
fn survey_field_note_enforces_audience_redaction_slot_binding_and_bans_novel_fiction() {
    let mut ledger = FrontierSurveyLedgerV1::new_active(515, 1);
    let anchor = ChunkCoord3iV1::new(0, 0, 0);
    let frontier = ChunkCoord3iV1::new(0, 1, 0);
    ledger.active_core_chunks.insert(anchor);
    ledger
        .admit_adjacent_frontier_chunk_v1(frontier, anchor, true)
        .expect("admit frontier");
    ledger
        .settle_deep_survey_and_issue_pioneer_window_v1(SettleDeepSurveyInputV1 {
            request_id: "srv-note-1".to_string(),
            chunk_coord: frontier,
            explorer_owner_id: "owner-scout".to_string(),
            has_valid_sensor_pack: true,
            allowed_step: PioneerAllowedStepV1::DuoRdSampleLock,
            settled_at_tick: 1_900,
            window_duration_ticks: 176,
        })
        .expect("settle at tick 1900 -> expires at Tick 2076");

    let site = ledger.frontier_site(frontier).expect("site");
    let win_rec = ledger.pioneer_window(frontier);
    let ctx = SurveyFieldNoteContextV1 {
        current_tick: 1_950,
        recorded_storm_count: 3,
        settled_depot_plaque_count: 2,
    };

    let holder_note = project_survey_field_note_v1(site, win_rec, Some("owner-scout"), ctx);
    assert_eq!(
        holder_note.audience,
        SurveyFieldNoteAudienceV1::PioneerWindowHolderPrivate
    );
    assert_eq!(holder_note.pioneer_expires_at_tick, Some(2_076));
    assert!(holder_note.mineral_band.is_some());
    assert!(holder_note.text_zh.contains("Tick 2076"));
    assert!(holder_note.text_en.contains("Tick 2076"));
    validate_survey_field_note_fact_only_v1(&holder_note)
        .expect("legitimate Tick 2076 must pass non-fiction check");

    let stranger_note = project_survey_field_note_v1(site, win_rec, Some("owner-rival"), ctx);
    assert_eq!(
        stranger_note.audience,
        SurveyFieldNoteAudienceV1::PublicSafetyBaselineOnly
    );
    assert_eq!(stranger_note.anomaly_kind, None);
    assert_eq!(stranger_note.mineral_band, None);
    assert_eq!(stranger_note.pioneer_expires_at_tick, None);
    assert!(!stranger_note.text_zh.contains("owner-scout"));
    assert!(!stranger_note.text_en.contains("owner-scout"));
    let stranger_json = serde_json::to_string(&stranger_note).expect("stranger json");
    for forbidden in FRONTIER_SURVEY_FORBIDDEN_PUBLIC_KEYS {
        assert!(!stranger_json.contains(forbidden));
    }

    let post_expiry_note = project_survey_field_note_v1(
        site,
        win_rec,
        None,
        SurveyFieldNoteContextV1 {
            current_tick: 2_080,
            recorded_storm_count: 4,
            settled_depot_plaque_count: 2,
        },
    );
    assert_eq!(
        post_expiry_note.audience,
        SurveyFieldNoteAudienceV1::PublicGeologicalBaseline
    );
    assert_eq!(
        post_expiry_note.anomaly_kind,
        Some(site.hidden_anomaly_kind)
    );
    assert_eq!(
        post_expiry_note.mineral_band,
        Some(site.hidden_mineral_band)
    );
    assert_eq!(post_expiry_note.pioneer_expires_at_tick, None);

    let mut corrupted = holder_note.clone();
    corrupted.text_zh.push_str("（源自绿洲 2076 传说）");
    assert!(validate_survey_field_note_fact_only_v1(&corrupted).is_err());
}

#[test]
fn authoritative_replenish_band_fails_closed_on_missing_or_invalid_signature_and_verifies_signed() {
    let coord = ChunkCoord3iV1::new(1, 0, -1);
    let secret = b"world-service-authority-secret-v1";

    assert!(matches!(
        verify_authoritative_replenish_band_v1(None, "world-alpha", coord, Some(secret)),
        AuthoritativeReplenishBandV1::Unavailable { .. }
    ));

    let valid_claims = ReplenishBandClaimsV1 {
        world_id: "world-alpha".to_string(),
        chunk_coord: coord,
        snapshot_tick: 400,
        enabled: true,
        next_window_start_tick: Some(500),
        remaining_budget_band: Some(ReplenishBudgetWaterlineV1::Medium),
    };
    let digest = compute_replenish_band_authority_digest_v1(secret, &valid_claims);
    let signed = SignedReplenishBandEnvelopeV1 {
        claims: valid_claims.clone(),
        authority_digest_hex: digest,
    };

    assert_eq!(
        verify_authoritative_replenish_band_v1(Some(&signed), "world-alpha", coord, Some(secret)),
        AuthoritativeReplenishBandV1::Verified {
            snapshot_tick: 400,
            enabled: true,
            next_window_start_tick: Some(500),
            remaining_budget_band: Some(ReplenishBudgetWaterlineV1::Medium),
            authority_digest_hex: signed.authority_digest_hex.clone(),
        }
    );

    let mut tampered = signed.clone();
    tampered.claims.remaining_budget_band = Some(ReplenishBudgetWaterlineV1::High);
    assert!(matches!(
        verify_authoritative_replenish_band_v1(Some(&tampered), "world-alpha", coord, Some(secret)),
        AuthoritativeReplenishBandV1::Unavailable { .. }
    ));

    let non_future_claims = ReplenishBandClaimsV1 {
        next_window_start_tick: Some(400),
        ..valid_claims
    };
    let non_future_digest = compute_replenish_band_authority_digest_v1(secret, &non_future_claims);
    let non_future_env = SignedReplenishBandEnvelopeV1 {
        claims: non_future_claims,
        authority_digest_hex: non_future_digest,
    };
    assert!(matches!(
        verify_authoritative_replenish_band_v1(
            Some(&non_future_env),
            "world-alpha",
            coord,
            Some(secret)
        ),
        AuthoritativeReplenishBandV1::Unavailable { .. }
    ));
}
