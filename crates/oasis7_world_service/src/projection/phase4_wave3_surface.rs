//! Compact (`<= 716 B` = `<= +0.7 KiB`) Wave P4-3 peacetime chapter monument, non-P2W
//! `liquid OC` escrow summary, and organization milestone surface projection (`#11110`).
use oasis7_agent_api::phase4_peacetime_escrow_and_season::{
    ChapterPublicPlaqueEntryV1 as Plaque, EscrowSlotLifecycleV1 as EscSt,
    MAX_WAVE3_RENDER_SURFACE_BYTES as MAX_W3, OrgCollaborativeMilestoneTierV1 as Tier,
    PeacetimeChapterWindowV1 as Chap,
};
use oasis7_runtime::WorldState as WS;
use oasis7_world_state::peacetime_coordination_and_season::{
    M4_PHASE4_PEACETIME_COORDINATION_STATE_KEY as KEY_P3,
    PeacetimeCoordinationAndSeasonLedgerV1 as P3Led,
};
use serde_json::{Map, Value, json};
use std::cmp::Reverse;

pub const W3_SURFACE_KEY: &str = "phase4_wave3_surface_v1";

fn clip_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}
fn pick_active_chapter(l: &P3Led, now: u64) -> Option<&Chap> {
    l.peacetime_chapters
        .values()
        .filter(|c| !c.finalized && now >= c.opens_at_tick && now < c.end_tick)
        .min_by(|a, b| {
            a.end_tick
                .cmp(&b.end_tick)
                .then_with(|| a.season_id.cmp(&b.season_id))
        })
}
fn resolve_org_tier(s: &WS, l: &P3Led, ag: Option<&str>) -> Tier {
    let Some(a) = ag else {
        return Tier::None;
    };
    let Some((k, row)) = s
        .alliances
        .iter()
        .find(|(_, r)| r.members.iter().any(|m| m == a))
    else {
        return Tier::None;
    };
    l.org_collaborative_profiles
        .get(k.as_str())
        .or_else(|| l.org_collaborative_profiles.get(row.alliance_id.as_str()))
        .map_or(Tier::None, |p| p.current_tier)
}
fn compact_w3(mut out: Value) -> Option<Value> {
    loop {
        if serde_json::to_vec(&out).is_ok_and(|b| b.len() <= MAX_W3) {
            return Some(out);
        }
        out["truncated"] = json!(true);
        if out["featured_plaques"]
            .as_array_mut()
            .is_some_and(|p| p.pop().is_some())
        {
            continue;
        }
        if !out["chapter_theme_code"].is_null() {
            out["chapter_theme_code"] = Value::Null;
        } else if !out["active_season_id"].is_null() {
            out["active_season_id"] = Value::Null;
        } else {
            return None;
        }
    }
}
fn build_surface(s: &WS, l: &P3Led, tier: Tier) -> Option<Value> {
    let now = s.time;
    let ch = pick_active_chapter(l, now);
    let bounties = l
        .outcome_bounties
        .values()
        .filter(|b| b.lifecycle == EscSt::ActiveLocked && now < b.expires_at_tick)
        .count() as u32;
    let pools = l
        .storm_mutual_aid_pools
        .values()
        .filter(|p| !p.settled && now >= p.opens_at_tick && now < p.closes_at_tick)
        .count() as u32;
    let mut plaques: Vec<Value> = Vec::new();
    let mut archs: Vec<_> = l.chapter_monument_archives.values().collect();
    archs.sort_by_key(|a| Reverse((a.finalized_at_tick, &a.season_id)));
    for ar in archs.into_iter().take(2) {
        for Plaque {
            contributor_display_id,
            fact_tag,
            ..
        } in ar.public_plaque_entries.iter().take(2)
        {
            plaques.push(
                json!({"label": clip_chars(contributor_display_id, 24), "tag": clip_chars(fact_tag, 32)}),
            );
        }
    }
    let mut sps: Vec<_> = l.commemorative_sponsorships.values().collect();
    sps.sort_by_key(|x| Reverse((x.sponsored_at_tick, &x.sponsorship_id)));
    for sp in sps.into_iter().take(2) {
        plaques.push(json!({"label": clip_chars(&sp.sponsor_principal_id, 24), "tag": clip_chars(&sp.display_attribution_tag, 32)}));
    }
    let mut fms: Vec<_> = l.former_org_monuments.values().collect();
    fms.sort_by_key(|x| Reverse((x.frozen_at_tick, &x.former_org_id)));
    for fm in fms.into_iter().take(1) {
        plaques.push(json!({"label": clip_chars(&fm.former_org_id, 24), "tag": format!("former:{:?}", fm.frozen_tier)}));
    }
    plaques.truncate(4);
    compact_w3(json!({
        "active_season_id": ch.map(|c| clip_chars(&c.season_id, 32)),
        "chapter_theme_code": ch.map(|c| clip_chars(&c.chapter_theme_code, 32)),
        "chapter_remaining_ticks": ch.map(|c| c.end_tick.saturating_sub(now)),
        "recorded_milestone_count": ch.map_or(0, |c| c.deduplicated_milestones.len() as u32),
        "archived_monument_count": l.chapter_monument_archives.len() as u32,
        "active_bounty_count": bounties,
        "active_storm_pool_count": pools,
        "viewer_org_tier": tier,
        "active_sc32_pilot": l.active_sc32_pilot,
        "featured_plaques": plaques,
        "truncated": false,
    }))
}
pub fn project_w3_card(s: &WS, ag: Option<&str>) -> Option<Value> {
    let l: P3Led = serde_json::from_slice(s.module_states.get(KEY_P3)?).ok()?;
    if !l.mode.is_active() {
        return None;
    }
    build_surface(s, &l, resolve_org_tier(s, &l, ag))
}
pub fn attach_w3_rule_status(s: &WS, ag: Option<&str>, rs: &mut Option<Value>) {
    let Some(raw) = s.module_states.get(KEY_P3) else {
        return;
    };
    let Ok(l) = serde_json::from_slice::<P3Led>(raw) else {
        return;
    };
    if !l.mode.is_active() {
        return;
    }
    let Some(surface) = build_surface(s, &l, resolve_org_tier(s, &l, ag)) else {
        return;
    };
    let mut tiers = Map::new();
    if ag.is_none() {
        for (k, row) in &s.alliances {
            if let Some(p) = l
                .org_collaborative_profiles
                .get(k.as_str())
                .or_else(|| l.org_collaborative_profiles.get(row.alliance_id.as_str()))
                && p.current_tier != Tier::None
                && let Ok(tv) = serde_json::to_value(p.current_tier)
            {
                tiers.insert(k.clone(), tv);
            }
        }
    }
    rs.get_or_insert_with(|| json!({}))[W3_SURFACE_KEY] =
        json!({"surface": surface, "org_tiers": tiers});
}
pub fn resolve_w3_card(s: &WS, rs: Option<&Value>, ag: Option<&str>) -> Option<Value> {
    if let Some(entry) = rs.and_then(|r| r.get(W3_SURFACE_KEY))
        && let Some(mut surf) = entry.get("surface").filter(|v| v.is_object()).cloned()
    {
        if let Some(a) = ag
            && let Some(tm) = entry.get("org_tiers").and_then(Value::as_object)
            && !tm.is_empty()
            && let Some((k, row)) = s
                .alliances
                .iter()
                .find(|(_, r)| r.members.iter().any(|m| m == a))
            && let Some(tv) = tm.get(k).or_else(|| tm.get(&row.alliance_id))
        {
            surf["viewer_org_tier"] = tv.clone();
        }
        return compact_w3(surf);
    }
    project_w3_card(s, ag)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projection::{
        from_committed_world as commit_w, read_contract_tests::populated_world_with_binding as mk_w,
    };
    use ed25519_dalek::SigningKey;
    use oasis7_agent_api::phase4_peacetime_escrow_and_season::{
        PeacetimeInstitutionExemplarIdV1 as Pilot, PeacetimeMilestoneDomainV1 as Dom,
        PeacetimeMilestoneEntryV1 as Ms,
    };
    use oasis7_runtime::World;
    use oasis7_world_state::peacetime_coordination_and_season::{
        OrgCollaborativeEvidenceSampleV1 as Ev, OrgMilestoneEvidenceKindV1 as EvK,
    };

    #[test]
    fn wave3_card_survives_world_service_redaction_and_respects_716b_budget() {
        let (w, mut led) = (mk_w("read-world"), P3Led::new_active());
        assert!(project_w3_card(w.state(), Some("7")).is_none());
        led.activate_sc32_peacetime_pilot_v1(true, Pilot::StormInsurancePoolV1)
            .unwrap();
        led.open_peacetime_chapter_window_v1("season-p4-1", "belt_harmony", 10, 100)
            .unwrap();
        led.record_peacetime_chapter_milestone_v1(
            "season-p4-1",
            Ms {
                domain: Dom::CrossFragmentCorridorDelivery,
                origin_receipt_id: "rcpt-1".into(),
                contributor_display_id: "7".into(),
                fact_tag: "corridor_link".into(),
                recorded_at_tick: 20,
            },
        )
        .unwrap();
        for r in ["e1", "e2"] {
            led.record_org_collaborative_evidence_v1(Ev {
                world_receipt_id: r.into(),
                org_id: "org-belt".into(),
                counterparty_or_public_anchor_id: "peer-1".into(),
                kind: EvK::ExternalContractFulfillment,
                is_verified_external_world_receipt: true,
                settled_at_tick: 22,
            })
            .unwrap();
        }
        let pk7 = hex::encode(SigningKey::from_bytes(&[7; 32]).verifying_key().to_bytes());
        let mut wj = serde_json::to_value(&w).unwrap();
        wj["state"]["time"] = json!(30);
        wj["state"]["alliances"]["org-belt"] = json!({"alliance_id": "", "members": ["7", "8"], "charter": "belt", "formed_by_agent_id": "7", "formed_at": 1});
        wj["state"]["module_states"][KEY_P3] = json!(serde_json::to_vec(&led).unwrap());
        let w: World = serde_json::from_value(wj).unwrap();
        let op = commit_w(&w, Some("7"), &pk7).unwrap();
        assert!(!op.state.module_states.contains_key(KEY_P3));
        let own = resolve_w3_card(&op.state, op.world_rule_status.as_ref(), Some("7")).unwrap();
        let raw = serde_json::to_string(&own).unwrap();
        assert!(raw.len() <= MAX_W3 && !raw.contains("available_liquid_oc"));
        assert_eq!(own["active_season_id"], "season-p4-1");
        assert_eq!(own["viewer_org_tier"], "t1_covenant_workshop");
        let pp = commit_w(&w, None, "").unwrap();
        let pub_spec = resolve_w3_card(&pp.state, pp.world_rule_status.as_ref(), None).unwrap();
        assert_eq!(pub_spec["viewer_org_tier"], "none");
        let pub_for_7 =
            resolve_w3_card(&pp.state, pp.world_rule_status.as_ref(), Some("7")).unwrap();
        assert_eq!(pub_for_7["viewer_org_tier"], "t1_covenant_workshop");
        let mut s0 = pub_spec;
        s0["featured_plaques"] = json!([{"label":"x","tag":"y"},{"label":"x","tag":"y"},{"label":"x","tag":"y"},{"label":"x","tag":"y"}]);
        let pad = 710 - serde_json::to_vec(&s0).unwrap().len();
        s0["featured_plaques"][0]["label"] = json!("a".repeat(1 + pad));
        assert_eq!(serde_json::to_vec(&s0).unwrap().len(), 710);
        let rs_tight = json!({W3_SURFACE_KEY: {"surface": s0, "org_tiers": {"org-belt": "t2_corridor_syndicate"}}});
        let recomp = resolve_w3_card(&pp.state, Some(&rs_tight), Some("7")).unwrap();
        assert_eq!(recomp["viewer_org_tier"], "t2_corridor_syndicate");
        assert_eq!(recomp["truncated"], json!(true));
        assert!(serde_json::to_vec(&recomp).unwrap().len() <= MAX_W3);
    }
}
