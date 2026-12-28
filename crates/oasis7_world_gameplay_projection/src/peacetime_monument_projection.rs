//! Privacy-redacted, budget-enforced (`<= 716 B` UTF-8 JSON for `RenderInputV1 <= +0.7 KiB`)
//! Wave P4-3 peacetime chapter monument, non-P2W escrow summary, and organization milestone
//! read projection (`#11110`).

use oasis7_agent_api::phase4_peacetime_escrow_and_season::{
    ChapterPublicPlaqueEntryV1, EscrowSlotLifecycleV1, MAX_WAVE3_RENDER_SURFACE_BYTES,
    OrgCollaborativeMilestoneTierV1, PeacetimeInstitutionExemplarIdV1, Phase4Wave3ContractErrorV1,
};
use oasis7_world_state::peacetime_coordination_and_season::PeacetimeCoordinationAndSeasonLedgerV1;
use serde::{Deserialize, Serialize};

pub const WAVE3_SURFACE_FORBIDDEN_WIRE_KEYS: &[&str] = &[
    "private_key",
    "session_token",
    "system_prompt",
    "raw_prompt",
    "email",
    "available_liquid_oc",
    "restricted_starter_claim_oc",
    "held_oc",
    "contributions_by_principal",
    "verified_claims_by_principal",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeacetimeMonumentPlaqueSummaryV1 {
    pub label: String,
    pub tag: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeacetimeChapterSurfaceViewV1 {
    pub active_season_id: Option<String>,
    pub chapter_theme_code: Option<String>,
    pub chapter_remaining_ticks: Option<u64>,
    pub recorded_milestone_count: u32,
    pub archived_monument_count: u32,
    pub active_bounty_count: u32,
    pub active_storm_pool_count: u32,
    pub viewer_org_tier: OrgCollaborativeMilestoneTierV1,
    pub active_sc32_pilot: Option<PeacetimeInstitutionExemplarIdV1>,
    pub featured_plaques: Vec<PeacetimeMonumentPlaqueSummaryV1>,
    pub truncated: bool,
}

fn pick_active_chapter<'a>(
    ledger: &'a PeacetimeCoordinationAndSeasonLedgerV1,
    now_tick: u64,
) -> Option<&'a oasis7_agent_api::phase4_peacetime_escrow_and_season::PeacetimeChapterWindowV1> {
    ledger
        .peacetime_chapters
        .values()
        .filter(|c| !c.finalized && now_tick >= c.opens_at_tick && now_tick < c.end_tick)
        .min_by(|a, b| {
            a.end_tick
                .cmp(&b.end_tick)
                .then_with(|| a.season_id.cmp(&b.season_id))
        })
}

/// Projects a compact, deterministic `PeacetimeChapterSurfaceViewV1` strictly bounded within
/// `MAX_WAVE3_RENDER_SURFACE_BYTES` (`716 B` <= `+0.7 KiB` `RenderInputV1` Wave P4-3 delta).
/// Returns `Ok(None)` when `ledger.mode` is `LegacyDisabled` so legacy worlds incur `0 B` delta.
pub fn project_peacetime_chapter_surface_v1(
    ledger: &PeacetimeCoordinationAndSeasonLedgerV1,
    viewer_org_id: Option<&str>,
    now_tick: u64,
) -> Result<Option<PeacetimeChapterSurfaceViewV1>, Phase4Wave3ContractErrorV1> {
    if !ledger.mode.is_active() {
        return Ok(None);
    }

    let active_chapter = pick_active_chapter(ledger, now_tick);
    let viewer_org_tier = viewer_org_id
        .and_then(|oid| ledger.org_collaborative_profiles.get(oid))
        .map(|p| p.current_tier)
        .unwrap_or_default();

    let active_bounty_count = ledger
        .outcome_bounties
        .values()
        .filter(|b| {
            b.lifecycle == EscrowSlotLifecycleV1::ActiveLocked && now_tick < b.expires_at_tick
        })
        .count() as u32;
    let active_storm_pool_count = ledger
        .storm_mutual_aid_pools
        .values()
        .filter(|p| !p.settled && now_tick >= p.opens_at_tick && now_tick < p.closes_at_tick)
        .count() as u32;

    let mut plaques: Vec<PeacetimeMonumentPlaqueSummaryV1> = Vec::new();
    for archive in ledger.chapter_monument_archives.values().rev().take(2) {
        for ChapterPublicPlaqueEntryV1 {
            contributor_display_id,
            fact_tag,
            ..
        } in archive.public_plaque_entries.iter().take(2)
        {
            plaques.push(PeacetimeMonumentPlaqueSummaryV1 {
                label: truncate_chars(contributor_display_id, 24),
                tag: truncate_chars(fact_tag, 32),
            });
        }
    }
    for sp in ledger.commemorative_sponsorships.values().rev().take(2) {
        plaques.push(PeacetimeMonumentPlaqueSummaryV1 {
            label: truncate_chars(&sp.sponsor_principal_id, 24),
            tag: truncate_chars(&sp.display_attribution_tag, 32),
        });
    }
    for former in ledger.former_org_monuments.values().rev().take(1) {
        plaques.push(PeacetimeMonumentPlaqueSummaryV1 {
            label: truncate_chars(&former.former_org_id, 24),
            tag: format!("former:{:?}", former.frozen_tier),
        });
    }
    plaques.truncate(4);

    let mut view = PeacetimeChapterSurfaceViewV1 {
        active_season_id: active_chapter.map(|c| truncate_chars(&c.season_id, 32)),
        chapter_theme_code: active_chapter.map(|c| truncate_chars(&c.chapter_theme_code, 32)),
        chapter_remaining_ticks: active_chapter.map(|c| c.end_tick.saturating_sub(now_tick)),
        recorded_milestone_count: active_chapter
            .map_or(0, |c| c.deduplicated_milestones.len() as u32),
        archived_monument_count: ledger.chapter_monument_archives.len() as u32,
        active_bounty_count,
        active_storm_pool_count,
        viewer_org_tier,
        active_sc32_pilot: ledger.active_sc32_pilot,
        featured_plaques: plaques,
        truncated: false,
    };

    loop {
        let encoded = serde_json::to_vec(&view)
            .map_err(|_| Phase4Wave3ContractErrorV1::SerializationFailed)?;
        if encoded.len() <= MAX_WAVE3_RENDER_SURFACE_BYTES {
            return Ok(Some(view));
        }
        view.truncated = true;
        if !view.featured_plaques.is_empty() {
            view.featured_plaques.pop();
            continue;
        }
        if view.chapter_theme_code.is_some() {
            view.chapter_theme_code = None;
            continue;
        }
        if view.active_season_id.is_some() {
            view.active_season_id = None;
            continue;
        }
        return Err(Phase4Wave3ContractErrorV1::PeacetimeChapterBudgetExceeded {
            actual_bytes: encoded.len(),
            max_bytes: MAX_WAVE3_RENDER_SURFACE_BYTES,
        });
    }
}

pub fn validate_peacetime_surface_wire_value_v1(
    val: &serde_json::Value,
) -> Result<PeacetimeChapterSurfaceViewV1, String> {
    let encoded =
        serde_json::to_string(val).map_err(|e| format!("peacetime_surface encode failed: {e}"))?;
    if encoded.len() > MAX_WAVE3_RENDER_SURFACE_BYTES {
        return Err(format!(
            "peacetime_surface exceeds 716B RenderInputV1 delta budget: actual={}",
            encoded.len()
        ));
    }
    for forbidden in WAVE3_SURFACE_FORBIDDEN_WIRE_KEYS {
        let needle = format!("\"{forbidden}\":");
        if encoded.contains(&needle) {
            return Err(format!(
                "peacetime_surface leaked forbidden wire key `{forbidden}`"
            ));
        }
    }
    serde_json::from_value::<PeacetimeChapterSurfaceViewV1>(val.clone())
        .map_err(|e| format!("peacetime_surface schema mismatch: {e}"))
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

#[cfg(test)]
#[path = "peacetime_monument_projection_tests.rs"]
mod tests;
