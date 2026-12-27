//! Audience-scoped frontier survey projections (`BeltSurveySiteV1`, `PioneerWindowV1`),
//! fail-closed `AuthoritativeReplenishBandV1` signature verification, and 100% slot-bound
//! bilingual `SurveyFieldNoteV1` generation (`#11108`).

use oasis7_agent_api::phase4_duo_rd_and_frontier::{
    AuthoritativeReplenishBandV1, BeltAnomalyKindV1, BeltSurveySiteV1, ChunkCoord3iV1,
    CoarseFragmentSilhouetteV1, FrontierMineralBandV1, PioneerAllowedStepV1,
    PublicSafetyHazardTierV1, ReplenishBudgetWaterlineV1, SurveyFieldNoteAudienceV1,
    SurveyFieldNoteV1,
};
use oasis7_world_state::frontier_survey_ledger::{PioneerWindowLifecycleV1, PioneerWindowRecordV1};
use serde::{Deserialize, Serialize};

/// Private counterparty and route keys strictly prohibited in public frontier survey projections.
pub const FRONTIER_SURVEY_FORBIDDEN_PUBLIC_KEYS: &[&str] = &[
    "holder_owner_id",
    "explorer_owner_id",
    "scout_route_destination",
    "account_balance",
    "locked_escrow_balance",
    "hidden_anomaly_kind",
    "hidden_mineral_band",
];

/// Novel-specific (`Oasis 2076`) or anthropomorphic tokens strictly banned from `SurveyFieldNoteV1`.
pub const FORBIDDEN_FICTION_AND_ANTHROPOMORPHIC_TOKENS: &[&str] = &[
    "绿洲 2076",
    "绿洲2076",
    "Oasis 2076",
    "Oasis2076",
    "五十位老人",
    "外星遗迹",
    "alien relic",
    "感激",
    "忠诚",
    "委屈",
];

/// Audience-scoped read-only projection of a `BeltSurveySiteV1` and optional `PioneerWindowV1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeltSurveyProjectedViewV1 {
    pub site_id: String,
    pub chunk_coord: ChunkCoord3iV1,
    pub coarse_silhouette: CoarseFragmentSilhouetteV1,
    pub public_hazard_tier: PublicSafetyHazardTierV1,
    pub deep_survey_settled: bool,
    pub audience: SurveyFieldNoteAudienceV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_anomaly_kind: Option<BeltAnomalyKindV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_mineral_band: Option<FrontierMineralBandV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder_allowed_step: Option<PioneerAllowedStepV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pioneer_expires_at_tick: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer_remaining: Option<u8>,
}

/// Projects `site` and `window_record` for `viewer_owner_id` at `current_tick`, enforcing
/// anti-oracle pre-survey masking, minimum public radiation safety disclosure, and private
/// pioneer-window isolation.
pub fn project_belt_survey_site_view_v1(
    site: &BeltSurveySiteV1,
    window_record: Option<&PioneerWindowRecordV1>,
    viewer_owner_id: Option<&str>,
    current_tick: u64,
) -> BeltSurveyProjectedViewV1 {
    if !site.deep_survey_settled {
        return BeltSurveyProjectedViewV1 {
            site_id: site.site_id.clone(),
            chunk_coord: site.chunk_coord,
            coarse_silhouette: site.coarse_silhouette,
            public_hazard_tier: site.public_hazard_tier,
            deep_survey_settled: false,
            audience: SurveyFieldNoteAudienceV1::PublicSafetyBaselineOnly,
            visible_anomaly_kind: None,
            visible_mineral_band: None,
            holder_allowed_step: None,
            pioneer_expires_at_tick: None,
            transfer_remaining: None,
        };
    }

    let active_window = window_record.and_then(|rec| match rec.lifecycle {
        PioneerWindowLifecycleV1::Active if current_tick < rec.window.expires_at_tick => {
            Some(&rec.window)
        }
        _ => None,
    });

    if let Some(win) = active_window {
        if viewer_owner_id == Some(win.holder_owner_id.as_str()) {
            return BeltSurveyProjectedViewV1 {
                site_id: site.site_id.clone(),
                chunk_coord: site.chunk_coord,
                coarse_silhouette: site.coarse_silhouette,
                public_hazard_tier: site.public_hazard_tier,
                deep_survey_settled: true,
                audience: SurveyFieldNoteAudienceV1::PioneerWindowHolderPrivate,
                visible_anomaly_kind: Some(site.hidden_anomaly_kind),
                visible_mineral_band: Some(site.hidden_mineral_band),
                holder_allowed_step: Some(win.allowed_step),
                pioneer_expires_at_tick: Some(win.expires_at_tick),
                transfer_remaining: Some(win.transfer_remaining),
            };
        }
        return BeltSurveyProjectedViewV1 {
            site_id: site.site_id.clone(),
            chunk_coord: site.chunk_coord,
            coarse_silhouette: site.coarse_silhouette,
            public_hazard_tier: site.public_hazard_tier,
            deep_survey_settled: true,
            audience: SurveyFieldNoteAudienceV1::PublicSafetyBaselineOnly,
            visible_anomaly_kind: None,
            visible_mineral_band: None,
            holder_allowed_step: None,
            pioneer_expires_at_tick: None,
            transfer_remaining: None,
        };
    }

    let baseline_ready = site.public_baseline_published
        || window_record.is_some_and(|rec| {
            !matches!(rec.lifecycle, PioneerWindowLifecycleV1::Active)
                || current_tick >= rec.window.expires_at_tick
        });

    if baseline_ready {
        BeltSurveyProjectedViewV1 {
            site_id: site.site_id.clone(),
            chunk_coord: site.chunk_coord,
            coarse_silhouette: site.coarse_silhouette,
            public_hazard_tier: site.public_hazard_tier,
            deep_survey_settled: true,
            audience: SurveyFieldNoteAudienceV1::PublicGeologicalBaseline,
            visible_anomaly_kind: Some(site.hidden_anomaly_kind),
            visible_mineral_band: Some(site.hidden_mineral_band),
            holder_allowed_step: None,
            pioneer_expires_at_tick: None,
            transfer_remaining: None,
        }
    } else {
        BeltSurveyProjectedViewV1 {
            site_id: site.site_id.clone(),
            chunk_coord: site.chunk_coord,
            coarse_silhouette: site.coarse_silhouette,
            public_hazard_tier: site.public_hazard_tier,
            deep_survey_settled: true,
            audience: SurveyFieldNoteAudienceV1::PublicSafetyBaselineOnly,
            visible_anomaly_kind: None,
            visible_mineral_band: None,
            holder_allowed_step: None,
            pioneer_expires_at_tick: None,
            transfer_remaining: None,
        }
    }
}

/// Authoritative snapshot facts injected 1-to-1 into `SurveyFieldNoteV1` template slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurveyFieldNoteContextV1 {
    pub current_tick: u64,
    pub recorded_storm_count: u32,
    pub settled_depot_plaque_count: u32,
}

/// Projects a 100% snapshot-bound bilingual `SurveyFieldNoteV1` for `viewer_owner_id`.
pub fn project_survey_field_note_v1(
    site: &BeltSurveySiteV1,
    window_record: Option<&PioneerWindowRecordV1>,
    viewer_owner_id: Option<&str>,
    ctx: SurveyFieldNoteContextV1,
) -> SurveyFieldNoteV1 {
    let view =
        project_belt_survey_site_view_v1(site, window_record, viewer_owner_id, ctx.current_tick);
    let coord_label = site.chunk_coord.canonical_label();
    let hazard_code = site.public_hazard_tier.code_label();

    let (text_zh, text_en) = match view.audience {
        SurveyFieldNoteAudienceV1::PioneerWindowHolderPrivate => {
            let kind = view
                .visible_anomaly_kind
                .unwrap_or(site.hidden_anomaly_kind);
            let band = view
                .visible_mineral_band
                .unwrap_or(site.hidden_mineral_band)
                .code_label();
            let exp = view.pioneer_expires_at_tick.unwrap_or(ctx.current_tick);
            let zh = format!(
                "科考记录 · 区块 {coord_label} 已确认【{}】（安全等级 {hazard_code}，已记录风暴经过 {} 次，走廊微仓铭牌 {} 处，资源批次档位：{band}）。先驱开发窗口有效至 Tick {exp}，逾期未推进将转入星区公共地理基线。",
                kind.zh_label(),
                ctx.recorded_storm_count,
                ctx.settled_depot_plaque_count,
            );
            let en = format!(
                "Survey Note · Chunk {coord_label} confirmed [{}] (hazard {hazard_code}, {} recorded storm transits, {} depot plaques; yield band: {band}). Pioneer window valid until Tick {exp} before entering public baseline.",
                kind.en_label(),
                ctx.recorded_storm_count,
                ctx.settled_depot_plaque_count,
            );
            (zh, en)
        }
        SurveyFieldNoteAudienceV1::PublicGeologicalBaseline => {
            let kind = view
                .visible_anomaly_kind
                .unwrap_or(site.hidden_anomaly_kind);
            let band = view
                .visible_mineral_band
                .unwrap_or(site.hidden_mineral_band)
                .code_label();
            let zh = format!(
                "星区公共地理基线 · 区块 {coord_label} 已归档【{}】（安全等级 {hazard_code}，已记录风暴经过 {} 次，走廊微仓铭牌 {} 处，基线储量档位：{band}）。实时作业状态需现场观察或授权读取。",
                kind.zh_label(),
                ctx.recorded_storm_count,
                ctx.settled_depot_plaque_count,
            );
            let en = format!(
                "Public Geological Baseline · Chunk {coord_label} archived [{}] (hazard {hazard_code}, {} recorded storm transits, {} depot plaques; baseline band: {band}). Live operations require on-site or authorized read.",
                kind.en_label(),
                ctx.recorded_storm_count,
                ctx.settled_depot_plaque_count,
            );
            (zh, en)
        }
        SurveyFieldNoteAudienceV1::PublicSafetyBaselineOnly => {
            let zh = format!(
                "星区安全基线 · 区块 {coord_label} 已登记辐射/热扰动等级 {hazard_code}（已记录风暴经过 {} 次，走廊微仓铭牌 {} 处），实时储量与作业状态需有效勘探或授权读取。",
                ctx.recorded_storm_count, ctx.settled_depot_plaque_count,
            );
            let en = format!(
                "Sector Safety Baseline · Chunk {coord_label} registered hazard tier {hazard_code} ({} recorded storm transits, {} depot plaques); live reserves and activity require deep survey or authorized read.",
                ctx.recorded_storm_count, ctx.settled_depot_plaque_count,
            );
            (zh, en)
        }
    };

    SurveyFieldNoteV1 {
        site_id: site.site_id.clone(),
        chunk_coord_label: coord_label,
        audience: view.audience,
        public_hazard_tier: site.public_hazard_tier,
        recorded_storm_count: ctx.recorded_storm_count,
        settled_depot_plaque_count: ctx.settled_depot_plaque_count,
        anomaly_kind: view.visible_anomaly_kind,
        mineral_band: view.visible_mineral_band,
        pioneer_expires_at_tick: view.pioneer_expires_at_tick,
        text_zh,
        text_en,
    }
}

/// Validates that a `SurveyFieldNoteV1` contains zero novel fiction or anthropomorphic tokens.
pub fn validate_survey_field_note_fact_only_v1(note: &SurveyFieldNoteV1) -> Result<(), String> {
    for banned in FORBIDDEN_FICTION_AND_ANTHROPOMORPHIC_TOKENS {
        if note.text_zh.contains(banned) || note.text_en.contains(banned) {
            return Err(format!("forbidden_fiction_token_detected:{banned}"));
        }
    }
    Ok(())
}

/// Unsigned replenishment summary claims covered by a service authority digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplenishBandClaimsV1 {
    pub world_id: String,
    pub chunk_coord: ChunkCoord3iV1,
    pub snapshot_tick: u64,
    pub enabled: bool,
    pub next_window_start_tick: Option<u64>,
    pub remaining_budget_band: Option<ReplenishBudgetWaterlineV1>,
}

/// Candidate signed replenishment summary emitted by an authoritative world-service snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedReplenishBandEnvelopeV1 {
    pub claims: ReplenishBandClaimsV1,
    pub authority_digest_hex: String,
}

/// Computes the deterministic authority commitment tag over `ReplenishBandClaimsV1`.
pub fn compute_replenish_band_authority_digest_v1(
    authority_domain_secret: &[u8],
    claims: &ReplenishBandClaimsV1,
) -> String {
    let payload = serde_json::to_vec(claims).unwrap_or_default();
    let domain_digest = oasis7_agent_api::h_v1(authority_domain_secret);
    let combined = [
        domain_digest.as_slice(),
        b":oasis7.replenish_band.v1:",
        payload.as_slice(),
    ]
    .concat();
    let tag = oasis7_agent_api::h_v1(&combined);
    tag.iter().map(|b| format!("{b:02x}")).collect()
}

/// Verifies a `SignedReplenishBandEnvelopeV1`, failing closed to `Unavailable` whenever missing,
/// unsigned/mismatched, or carrying non-future replenishment window ticks.
pub fn verify_authoritative_replenish_band_v1(
    envelope: Option<&SignedReplenishBandEnvelopeV1>,
    expected_world_id: &str,
    expected_chunk_coord: ChunkCoord3iV1,
    authority_domain_secret: Option<&[u8]>,
) -> AuthoritativeReplenishBandV1 {
    let Some(env) = envelope else {
        return AuthoritativeReplenishBandV1::Unavailable {
            reason: "service_replenish_projection_absent".to_string(),
        };
    };
    let Some(secret) = authority_domain_secret.filter(|s| !s.is_empty()) else {
        return AuthoritativeReplenishBandV1::Unavailable {
            reason: "service_authority_verifier_unavailable".to_string(),
        };
    };
    let claims = &env.claims;
    if claims.world_id != expected_world_id || claims.chunk_coord != expected_chunk_coord {
        return AuthoritativeReplenishBandV1::Unavailable {
            reason: "replenish_band_scope_mismatch".to_string(),
        };
    }
    if claims.enabled {
        let Some(next_tick) = claims.next_window_start_tick else {
            return AuthoritativeReplenishBandV1::Unavailable {
                reason: "enabled_replenish_missing_next_window".to_string(),
            };
        };
        if next_tick <= claims.snapshot_tick || claims.remaining_budget_band.is_none() {
            return AuthoritativeReplenishBandV1::Unavailable {
                reason: "enabled_replenish_non_future_or_missing_band".to_string(),
            };
        }
    } else if claims.next_window_start_tick.is_some() || claims.remaining_budget_band.is_some() {
        return AuthoritativeReplenishBandV1::Unavailable {
            reason: "disabled_replenish_carries_active_fields".to_string(),
        };
    }

    let expected_hex = compute_replenish_band_authority_digest_v1(secret, claims);
    if env.authority_digest_hex != expected_hex {
        return AuthoritativeReplenishBandV1::Unavailable {
            reason: "replenish_authority_signature_invalid".to_string(),
        };
    }

    AuthoritativeReplenishBandV1::Verified {
        snapshot_tick: claims.snapshot_tick,
        enabled: claims.enabled,
        next_window_start_tick: claims.next_window_start_tick,
        remaining_budget_band: claims.remaining_budget_band,
        authority_digest_hex: env.authority_digest_hex.clone(),
    }
}

#[cfg(test)]
#[path = "frontier_survey_projection_tests.rs"]
mod tests;
