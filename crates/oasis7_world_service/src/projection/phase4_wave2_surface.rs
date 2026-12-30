//! Compact (`<= 1,126 B` = `<= +1.1 KiB`) audience-redacted Wave P4-2 snapshot projection (`#11109`).
use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    CORRIDOR_RESOLUTION_MODE as MODE_AUTO, DoctrineCardStateV1 as CSt,
    OperationalDoctrineCardV1 as Card, Phase4Wave2RuleModeV1 as Mode,
};
use oasis7_runtime::WorldState as WS;
use oasis7_world_state::merit_reputation_tracks::{
    M4_PHASE4_MERIT_REPUTATION_STATE_KEY as KEY_MR, MeritReputationLedgerV1 as MrLed,
    authoritative_principal_tenure_generation as auth_gen,
};
use oasis7_world_state::veteran_doctrine_and_corridor::{
    M4_PHASE4_DOCTRINE_CORRIDOR_STATE_KEY as KEY_DC, VeteranDoctrineAndCorridorLedgerV1 as DcLed,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

pub const MAX_PHASE4_WAVE2_SURFACE_BYTES: usize = 1_126;
pub const W2_SURFACE_KEY: &str = "phase4_wave2_surface_v1";

fn dec<T: DeserializeOwned>(s: &WS, k: &str) -> Option<T> {
    serde_json::from_slice(s.module_states.get(k)?).ok()
}
fn ledgers(s: &WS) -> (Option<DcLed>, Option<MrLed>) {
    let dc = dec::<DcLed>(s, KEY_DC).filter(|l| l.mode.is_active());
    (dc, dec::<MrLed>(s, KEY_MR).filter(|l| l.mode.is_active()))
}
fn clip32(s: &str) -> &str {
    let mut i = s.len().min(32);
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    &s[..i]
}
fn state_gen(s: &WS, ag: &str) -> u64 {
    if let Some(o) = s.resolved_agent_owner(ag) {
        return o.generation.max(1);
    }
    if let Some(o) = s.resolve_live_agent_ownership(ag) {
        return o.owner_generation.max(1);
    }
    let seq = s.agent_claim_acquisition_sequences.get(ag);
    seq.map_or(1, |n| n.saturating_add(1).max(1))
}
pub fn resolve_wave2_agent_doctrines(s: &WS, ag: &str) -> (Mode, Vec<Card>, u64) {
    let sg = state_gen(s, ag);
    let Some(dc) = dec::<DcLed>(s, KEY_DC).filter(|l| l.mode.is_active()) else {
        return (Mode::LegacyDisabled, Vec::new(), sg);
    };
    let Some(p) = dc.agent_doctrines.get(ag) else {
        return (dc.mode, Vec::new(), sg);
    };
    let g = p.current_owner_generation.max(sg);
    let cs = p.cards.values().filter(|c| c.owner_generation == g);
    (dc.mode, cs.cloned().collect(), g)
}
fn build_card(s: &WS, dc: Option<&DcLed>, mr: Option<&MrLed>, ag: &str, o: bool) -> Option<Value> {
    let sg = state_gen(s, ag);
    let mut doctrines: Vec<Value> = dc.filter(|_| o).and_then(|l| l.agent_doctrines.get(ag)).map(|p| {
        let eff = p.current_owner_generation.max(sg);
        let mut cs: Vec<_> = p.cards.values().filter(|c| c.owner_generation == eff).collect();
        cs.sort_by_key(|c| (!c.pinned, c.slot_index));
        cs.into_iter().take(6).map(|c| json!({"slot": c.slot_index, "kind": c.doctrine_kind, "pinned": c.pinned, "state": c.state})).collect()
    }).unwrap_or_default();
    let mut corridor = dc.and_then(|l| {
        let c = l.corridors.values().filter(|c| c.template.provider_principal_id == ag || c.template.receiver_principal_id == ag).max_by_key(|c| (c.checkpoints.iter().any(|x| !x.tail_closed), c.activated_at_tick, &c.template.corridor_id))?;
        let closed = c.checkpoints.iter().filter(|x| x.tail_closed).count();
        Some(json!({"corridor_id": clip32(&c.template.corridor_id), "checkpoints_total": c.checkpoints.len(), "checkpoints_closed": closed, "resolution_mode": MODE_AUTO}))
    });
    let merit_tracks = mr.map(|base| {
        let mut l = base.clone();
        let g = auth_gen(s, &l, ag);
        l.principal_tenure_generations.insert(ag.into(), g);
        let t = l.project_contextual_track_summary_v1(ag, s.time.saturating_add(1), None);
        let (cr, fu, cs) = (&t.corridor_reliability, &t.frontier_survey_utility, &t.crisis_steward);
        json!({"tenure_generation": t.tenure_generation, "corridor_reliability": {"on_time": cr.on_time_checkpoint_batches, "grace_cured": cr.grace_cured_checkpoint_batches, "storm_exempt": cr.neutral_storm_exempt_closures, "shortfall": cr.shortfall_default_closures}, "frontier_survey_utility": {"pioneer_windows": fu.consumed_pioneer_windows, "blueprint_editions": fu.co_authored_blueprint_editions}, "crisis_steward": {"beacon_resupplies": cs.emergency_beacon_resupplies, "depot_escorts": cs.public_micro_depot_escorts, "post_storm_repairs": cs.post_storm_facility_repairs}})
    });
    let mut chronicle_seed = dc.filter(|_| o).and_then(|l| {
        let d = l.agent_doctrines.get(ag)?;
        let eff = d.current_owner_generation.max(sg);
        let c = d.cards.values().filter(|c| c.owner_generation == eff && !c.trigger_receipt_refs.is_empty()).max_by_key(|c| (c.state != CSt::Retired, c.unlocked_at_tick, c.slot_index))?;
        let mut refs: Vec<&str> = c.trigger_receipt_refs.iter().map(String::as_str).collect();
        refs.sort_unstable();
        let hex = blake3::hash(serde_json::to_vec(&(&refs, ag, eff, c.doctrine_kind, c.unlocked_at_tick)).ok()?.as_slice()).to_hex();
        Some(json!({"schema_version": 1, "world_epoch_label": "epoch-1", "rules_version": 1, "tick_range": [c.unlocked_at_tick, s.time.max(c.unlocked_at_tick)], "milestone_kind": format!("{:?}", c.doctrine_kind), "landmark_glyph_flags": ["veteran_plaque"], "receipt_commitment_prefix": &hex[..12]}))
    });
    if doctrines.is_empty() && corridor.is_none() && merit_tracks.is_none() {
        chronicle_seed.as_ref()?;
    }
    loop {
        let out = json!({"doctrines": doctrines, "corridor": corridor, "merit_tracks": merit_tracks, "chronicle_seed": chronicle_seed});
        if serde_json::to_vec(&out).is_ok_and(|b| b.len() <= MAX_PHASE4_WAVE2_SURFACE_BYTES) {
            return Some(out);
        }
        if doctrines.len() > 1 {
            doctrines.pop();
        } else if chronicle_seed.take().is_none() && corridor.take().is_none() {
            (!doctrines.is_empty()).then(|| doctrines.clear())?;
        }
    }
}
pub fn project_w2_card(s: &WS, ag: Option<&str>, own: bool) -> Option<Value> {
    let (dc, mr) = ledgers(s);
    let a = (dc.is_some() || mr.is_some()).then_some(ag?)?;
    build_card(s, dc.as_ref(), mr.as_ref(), a, own)
}
pub fn attach_w2_rule_status(s: &WS, ag: Option<&str>, own: bool, rs: &mut Option<Value>) {
    let (dc, mr) = ledgers(s);
    if dc.is_none() && mr.is_none() {
        return;
    }
    let mut map = Map::new();
    let list: Vec<_> = ag.map_or_else(
        || s.agents.keys().map(|a| (a.as_str(), false)).collect(),
        |a| vec![(a, own)],
    );
    for (id, io) in list {
        if let Some(c) = build_card(s, dc.as_ref(), mr.as_ref(), id, io) {
            map.insert(id.into(), c);
        }
    }
    if !map.is_empty() {
        rs.get_or_insert_with(|| json!({}))[W2_SURFACE_KEY] = Value::Object(map);
    }
}
pub fn resolve_w2_card(s: &WS, rs: Option<&Value>, ag: Option<&str>, o: bool) -> Option<Value> {
    let a = ag?;
    let pre = rs.and_then(|r| r.get(W2_SURFACE_KEY)?.get(a)).cloned();
    if let Some(mut c) = pre.filter(|v| v.is_object()) {
        if !o {
            (c["doctrines"], c["chronicle_seed"]) = (json!([]), Value::Null);
            if c["corridor"].is_null() && c["merit_tracks"].is_null() {
                return None;
            }
        }
        return Some(c);
    }
    project_w2_card(s, Some(a), o)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projection::{
        from_committed_world as commit_w, read_contract_tests::populated_world_with_binding as mk_w,
    };
    use ed25519_dalek::SigningKey;
    use oasis7_agent_api::phase4_veteran_corridor_reputation::{
        CorridorTemplateV1 as Tpl, OperationalDoctrineKindV1::FrontierScoutInstinct as Scout,
    };
    use oasis7_runtime::World;

    #[test]
    fn wave2_card_compacts_6_slot_deck_and_survives_world_service_redaction() {
        let (w, mut dc) = (mk_w("read-world"), DcLed::new_active());
        assert!(project_w2_card(w.state(), Some("7"), true).is_none());
        for r in ["r1", "r2", "r3", "r4"] {
            let _ = dc.record_agent_milestone_receipt_v1("7", 1, Scout, r);
        }
        for i in 0..6_u8 {
            let r3 = if i == 5 { "r4" } else { "r3" };
            let u = serde_json::from_value(json!({"request_id": format!("u{i}"), "agent_id": "7", "owner_generation": 1, "slot_index": i, "doctrine_kind": "frontier_scout_instinct", "trigger_receipt_refs": ["r1", "r2", r3], "pinned": true, "existing_non_doctrine_memory_bytes": 0, "unlocked_at_tick": 20})).unwrap();
            dc.unlock_veteran_doctrine_card_v1(u).unwrap();
        }
        let mk_tpl = |id: &str| -> Tpl {
            serde_json::from_str(&format!(r#"{{"corridor_id":"{id}","lineage_id":"l1","provider_principal_id":"7","receiver_principal_id":"8","subject":{{"kind":"colocated_electricity_delivery","location_id":"loc-1"}},"grace_ticks_q":10,"dispute_mode":"deterministic_receipt_auto_settle","operational_fee_hold_data":5,"closure_fee_hold_data":5,"checkpoints":[{{"checkpoint_index":0,"opens_at_tick":10,"due_at_tick":30,"quantity_q":10,"unit_price_data_p":10,"unit_collateral_c":2}},{{"checkpoint_index":1,"opens_at_tick":40,"due_at_tick":60,"quantity_q":10,"unit_price_data_p":10,"unit_collateral_c":2}}]}}"#)).unwrap()
        };
        dc.activate_corridor_template_v1("z-old", mk_tpl("zz-closed"), 5)
            .unwrap();
        for cp in &mut dc.corridors.get_mut("zz-closed").unwrap().checkpoints {
            cp.tail_closed = true;
        }
        dc.activate_corridor_template_v1("c-act", mk_tpl(&"c".repeat(64)), 8)
            .unwrap();
        let pk7 = hex::encode(SigningKey::from_bytes(&[7; 32]).verifying_key().to_bytes());
        let mut wj = serde_json::to_value(&w).unwrap();
        wj["state"]["time"] = json!(40);
        wj["state"]["module_states"][KEY_DC] = json!(serde_json::to_vec(&dc).unwrap());
        wj["state"]["module_states"][KEY_MR] =
            json!(serde_json::to_vec(&MrLed::new_active()).unwrap());
        let w: World = serde_json::from_value(wj).unwrap();
        let op = commit_w(&w, Some("7"), &pk7).unwrap();
        let (ms, rs_o) = (&op.state.module_states, op.world_rule_status.as_ref());
        assert!(!ms.contains_key(KEY_DC) && !ms.contains_key(KEY_MR));
        let own = resolve_w2_card(&op.state, rs_o, Some("7"), true).unwrap();
        let raw = serde_json::to_string(&own).unwrap();
        let red = |v: &Value| v["doctrines"] == json!([]) && v["chronicle_seed"].is_null();
        assert!(raw.len() <= MAX_PHASE4_WAVE2_SURFACE_BYTES && !red(&own));
        assert!(!raw.contains("total_score"));
        let pp = commit_w(&w, None, "").unwrap();
        let pc =
            resolve_w2_card(&pp.state, pp.world_rule_status.as_ref(), Some("7"), false).unwrap();
        assert!(red(&pc) && pc["corridor"]["corridor_id"] == "c".repeat(32));
        let mut rs2 = w.state().clone();
        rs2.starter_oc_claims.clear();
        rs2.agent_claim_acquisition_sequences.insert("7".into(), 2);
        let rot = project_w2_card(&rs2, Some("7"), true).unwrap();
        assert!(red(&rot) && rot["merit_tracks"]["tenure_generation"] == 3);
    }
}
