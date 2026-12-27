use super::schedule_readiness::factory_build_offset_disabled_reason;
use super::*;
use crate::runtime::{Action as RuntimeAction, MaterialLedgerId as Lid, WorldState};
use oasis7_agent_api::world_action::*;
use oasis7_world_state::{LedgerSpatialEndpoint, resolve_ledger_spatial_endpoint};
use serde_json::json;
type Cmd = CapabilityBackpressureCommandV1;
type Tgt = CapabilityHostTarget;
type Kind = CapabilityItemKind;

pub(in crate::viewer::runtime_live) fn is_capability_backpressure_action_id(id: &str) -> bool {
    let s = id.trim();
    s == ACTION_CLEAR_BYPRODUCT_TO_SINK
        || s == ACTION_BUILD_ASSEMBLER_MK1_WITH_SLAG_BACKFILL
        || s.starts_with("commission_capability_")
        || s.starts_with("clear_byproduct_to_sink:")
        || s.starts_with("m4_capability_backpressure:")
}

pub(super) fn try_build_capability_backpressure_runtime_action(
    st: &WorldState,
    req: &GameplayActionRequest,
) -> Result<Option<RuntimeAction>, GameplayActionError> {
    let (aid, id) = (req.target_agent_id.trim(), req.action_id.trim());
    if aid.is_empty() || !is_capability_backpressure_action_id(id) {
        return Ok(None);
    }
    let bad = |m: String| -> GameplayActionError {
        serde_json::from_value(json!({"code": "invalid_capability_action", "message": m, "action_id": req.action_id, "target_agent_id": req.target_agent_id})).unwrap()
    };
    if let Some(raw) = id.strip_prefix("m4_capability_backpressure:") {
        let cmd: Cmd = serde_json::from_str(raw).map_err(|e| bad(e.to_string()))?;
        return Ok(Some(encode_capability_backpressure_body_action(aid, &cmd)));
    }
    let n = req.auth.as_ref().map_or(st.time, |a| a.nonce);
    let (rid, ds) = (format!("{aid}:{id}:{n}"), site_name(st));
    let val = if let Some((k, t)) = mount_spec(st, aid, id) {
        let cl = pick_colocated_l(st, aid, k, &t).unwrap_or_else(|| Lid::agent(aid));
        json!({"op": "commission_capability", "request_id": rid, "consume_ledger": cl, "host_target": t, "kind": k})
    } else if id == ACTION_COMMISSION_FACTORY_CORE_MICRO_DEPOT {
        let fc_o = pick_colocated_l(
            st,
            aid,
            Kind::FactoryCore,
            &Tgt::Site { site_id: ds.into() },
        );
        let cl = fc_o.unwrap_or_else(|| Lid::agent(aid));
        json!({"op": "deploy_micro_depot_with_factory_core", "request_id": rid, "facility_id": format!("micro-depot-{ds}"), "site_id": ds, "consume_ledger": cl})
    } else if id == ACTION_BUILD_ASSEMBLER_MK1_WITH_SLAG_BACKFILL {
        let (site_id, spec) = asm_spec(aid)?;
        json!({"op": "backfill_slag_subgrade", "request_id": rid, "slag_ledger": Lid::site("site-smelter"), "consume_ledger": Lid::agent(aid), "target": {"target_type": "build_factory", "site_id": site_id, "spec": spec}, "requested_structural_frame_offset": slag_off(st, aid)})
    } else {
        let (fid, k, amt) = parse_clear(st, aid, id).map_err(bad)?;
        json!({"op": "clear_byproduct_to_sink", "request_id": rid, "factory_id": fid, "kind": k, "amount": amt})
    };
    let cmd: Cmd = serde_json::from_value(val).map_err(|e| bad(e.to_string()))?;
    Ok(Some(encode_capability_backpressure_body_action(aid, &cmd)))
}

pub(super) fn extend_capability_backpressure_actions(
    st: &WorldState,
    aid: &str,
    out: &mut Vec<PlayerGameplayAction>,
) {
    let has_reg = st
        .module_states
        .contains_key(M4_CAPABILITY_BACKPRESSURE_STATE_KEY);
    let (sl, asm_id) = (Lid::site("site-smelter"), FACTORY_ASSEMBLER_MK1);
    let (slag, has_asm) = (bal(st, &sl, "slag"), st.factories.contains_key(asm_id));
    let reg = st.capability_backpressure_registry().unwrap_or_default();
    let mut push = |id: &str, lbl: String, dis: Option<String>| {
        out.push(serde_json::from_value(json!({"action_id": id, "label": lbl, "protocol_action": GAMEPLAY_ACTION_PROTOCOL, "target_agent_id": aid, "disabled_reason": dis})).unwrap());
    };
    for id in [
        ACTION_COMMISSION_LOGISTICS_DRONE,
        ACTION_COMMISSION_SENSOR_PACK,
        ACTION_COMMISSION_MODULE_RACK,
    ] {
        let Some((kind, tgt)) = mount_spec(st, aid, id) else {
            continue;
        };
        let (mut tot, mut act, mut rem) = (0usize, 0usize, 0u32);
        for s in reg.mounted_slots.values() {
            if s.kind == kind && s.host_target == tgt {
                tot += 1;
                if s.is_active() {
                    act += 1;
                    let su = s.remaining_service_units;
                    rem += su * u32::from(su < u32::MAX);
                }
            }
        }
        let mk = kind.material_kind();
        if tot == 0 && total(st, aid, mk) == 0 {
            continue;
        }
        let cap = tgt.max_active_slots_for_kind(kind);
        let finite_sensor = kind == Kind::SensorPack && rem > 0 && rem < u32::MAX;
        let life = if kind == Kind::LogisticsDrone || finite_sensor {
            format!(" · remaining_service_units={rem} · retired={}", tot - act)
        } else {
            String::new()
        };
        let tk = tgt.canonical_target_key();
        let dis = if act >= cap {
            Some(format!("mounted slot cap reached ({act}/{cap})"))
        } else if pick_colocated_l(st, aid, kind, &tgt).is_none() {
            Some(format!("requires 1 co-located authorized {mk} for {tk}"))
        } else {
            None
        };
        let lbl = format!("Mount {mk} on {tk} (slots={act}/{cap}{life})");
        push(id, lbl, dis);
    }
    if let Some(raw) = st
        .module_states
        .get(oasis7_world_state::regional_charter_sink::M4_REGIONAL_CHARTER_SINK_STATE_KEY)
        && let Ok(ledger) = serde_json::from_slice::<
            oasis7_world_state::regional_charter_sink::RegionalCharterLedgerStateV1,
        >(raw)
        && ledger.mode.is_active()
    {
        for slot in ledger.slots.values() {
            if slot.remaining_qty == 0 {
                continue;
            }
            let cid = format!("fulfill_regional_charter:{}", slot.charter_id);
            let lbl = format!(
                "Charter {} ({} {}/{} · ≤t{})",
                slot.charter_id,
                slot.demanded_material,
                slot.matched_qty,
                slot.target_qty,
                slot.expires_at_tick
            );
            push(&cid, lbl, None);
        }
    }
    if let Some(raw) = st.module_states.get(
        oasis7_world_state::pitstop_and_regional_recognition::M4_REGIONAL_SUPPLY_RECOGNITION_STATE_KEY,
    ) && let Ok(rec_ledger) = serde_json::from_slice::<
        oasis7_world_state::pitstop_and_regional_recognition::RegionalSupplyRecognitionLedgerV1,
    >(raw)
        && rec_ledger.mode.is_active()
        && let Some(&cred) = rec_ledger.recognition_credit_by_supplier.get(aid)
        && cred > 0
    {
        let rid = format!("native_regional_supply_use:{aid}");
        let lbl = format!("Regional supply recognition (+{cred} verified downstream credit)");
        push(&rid, lbl, Some("read-only reciprocal recognition summary".into()));
    }
    let ds = site_name(st);
    let fc_o = pick_colocated_l(
        st,
        aid,
        Kind::FactoryCore,
        &Tgt::Site { site_id: ds.into() },
    );
    let fc_l = fc_o.unwrap_or_else(|| Lid::agent(aid));
    let dc = MICRO_DEPOT_DEFAULT_DATA_COST;
    let dr = st.validate_micro_depot_deployment_prerequisites(aid, ds, &fc_l, dc);
    if dr.active_mounted_factory_core_slots > 0 || total(st, aid, "factory_core") > 0 {
        let lbl = format!(
            "Deploy micro_depot at {ds} (1 factory_core + {} Data; upkeep required)",
            dr.data_required
        );
        let fid = ACTION_COMMISSION_FACTORY_CORE_MICRO_DEPOT;
        push(fid, lbl, dr.blocking_reason);
    }
    for fid in [FACTORY_SMELTER_MK1, FACTORY_ASSEMBLER_MK1] {
        let Some(v) = st.project_factory_capability_backpressure_view(aid, fid) else {
            continue;
        };
        let tag = if v.is_backpressured {
            "[BACKPRESSURE] "
        } else {
            ""
        };
        for c in v.clearance_comparisons {
            let (bk, amt, q) = (c.byproduct_kind, c.available_amount, c.clear_to_sink_quote);
            let ec = q.electricity_cost;
            let lbl =
                format!("{tag}Clear {bk} × {amt} from {fid} to waste sink (Electricity={ec})");
            let cid = format!("{ACTION_CLEAR_BYPRODUCT_TO_SINK}:{fid}:{bk}:{amt}");
            push(&cid, lbl, q.blocking_reason);
        }
    }
    if !has_asm
        && (slag >= 4 || has_reg)
        && let Ok((site_id, spec)) = asm_spec(aid)
    {
        let (al, tgt) = (
            Lid::agent(aid),
            BackfillTargetV1::BuildFactory { site_id, spec },
        );
        let q = st.quote_backfill_slag_subgrade(aid, &sl, &al, &tgt, slag_off(st, aid));
        let b_id = ACTION_BUILD_ASSEMBLER_MK1;
        let b_dis = factory_build_offset_disabled_reason(st, aid, b_id, q.structural_frame_offset);
        let qd = st
            .pending_factory_builds
            .values()
            .any(|j| j.spec.factory_id == asm_id);
        let dis = if qd {
            b_dis.or(q.blocking_reason)
        } else {
            q.blocking_reason.or(b_dis)
        };
        let lbl = format!(
            "Backfill {} slag (4:1 -> -{} structural_frame, net {} frames) & build Assembler MK1",
            q.slag_required, q.structural_frame_offset, q.net_structural_frame_cost
        );
        push(ACTION_BUILD_ASSEMBLER_MK1_WITH_SLAG_BACKFILL, lbl, dis);
    }
}

fn site_name(st: &WorldState) -> &'static str {
    ["site-smelter", "site-assembler"]
        [usize::from(st.factory_site_authorities.contains_key("site-assembler"))]
}
fn mount_spec(st: &WorldState, aid: &str, id: &str) -> Option<(Kind, Tgt)> {
    let fid = [FACTORY_SMELTER_MK1, FACTORY_ASSEMBLER_MK1]
        [usize::from(st.factories.contains_key(FACTORY_ASSEMBLER_MK1))];
    let (k, tk, fk, fv) = match id {
        ACTION_COMMISSION_LOGISTICS_DRONE if site_name(st) == "site-assembler" => {
            (Kind::LogisticsDrone, "site", "site_id", "site-assembler")
        }
        ACTION_COMMISSION_LOGISTICS_DRONE => (Kind::LogisticsDrone, "agent", "agent_id", aid),
        ACTION_COMMISSION_SENSOR_PACK => (Kind::SensorPack, "agent", "agent_id", aid),
        ACTION_COMMISSION_MODULE_RACK => (Kind::ModuleRack, "factory", "factory_id", fid),
        _ => return None,
    };
    let v = json!({"target_kind": tk, fk: fv});
    Some((k, serde_json::from_value(v).ok()?))
}
fn asm_spec(
    aid: &str,
) -> Result<(String, oasis7_agent_api::FactoryModuleSpec), GameplayActionError> {
    let j =
        json!({"action_id": ACTION_BUILD_ASSEMBLER_MK1, "target_agent_id": aid, "player_id": ""});
    let p = serde_json::from_value(j).unwrap();
    match build_runtime_action_from_gameplay_request(&p)? {
        RuntimeAction::BuildFactory { site_id, spec, .. } => Ok((site_id, spec)),
        _ => unreachable!(),
    }
}
fn parse_clear(st: &WorldState, aid: &str, id: &str) -> Result<(String, String, i64), String> {
    if let Some(r) = id.strip_prefix("clear_byproduct_to_sink:") {
        let mut p = r.splitn(3, ':');
        if let (Some(f), Some(k), Some(Ok(a))) = (p.next(), p.next(), p.next().map(str::parse)) {
            return Ok((f.into(), k.into(), a));
        }
        return Err(id.into());
    }
    for fid in [FACTORY_SMELTER_MK1, FACTORY_ASSEMBLER_MK1] {
        if let Some(v) = st.project_factory_capability_backpressure_view(aid, fid)
            && let Some(c) = v
                .clearance_comparisons
                .into_iter()
                .find(|c| c.available_amount > 0)
        {
            return Ok((fid.into(), c.byproduct_kind, c.available_amount));
        }
    }
    Ok((FACTORY_SMELTER_MK1.into(), "slag".into(), 2))
}
fn slag_off(st: &WorldState, aid: &str) -> i64 {
    let d = 8 - bal(st, &Lid::agent(aid), "structural_frame");
    let s = bal(st, &Lid::site("site-smelter"), "slag") / 4;
    (if d > 0 { d } else { s }).clamp(1, MAX_STRUCTURAL_FRAME_SLAG_OFFSET)
}
fn ledger_loc(st: &WorldState, aid: &str, l: &Lid) -> Option<String> {
    match resolve_ledger_spatial_endpoint(st, l) {
        LedgerSpatialEndpoint::Active {
            location_id: loc,
            owner_agent_id: own,
            authorized_agent_ids: a,
            ..
        } if own == aid || a.iter().any(|x| x == aid) => Some(loc),
        _ => None,
    }
}
fn pick_colocated_l(st: &WorldState, aid: &str, k: Kind, tgt: &Tgt) -> Option<Lid> {
    let tl = match tgt {
        Tgt::Site { site_id } => Lid::site(site_id),
        Tgt::Agent { agent_id } if st.agents.contains_key(agent_id) => Lid::agent(agent_id),
        Tgt::Factory { factory_id: f }
            if !st.retired_factory_ids.contains(f) && st.factories.contains_key(f) =>
        {
            Lid::factory(f)
        }
        _ => return None,
    };
    let (tloc, mk) = (ledger_loc(st, aid, &tl)?, k.material_kind());
    let (a, b, c) = (
        Lid::agent(aid),
        Lid::site("site-assembler"),
        Lid::site("site-smelter"),
    );
    [a, b, c]
        .into_iter()
        .find(|l| ledger_loc(st, aid, l).as_deref() == Some(&tloc) && bal(st, l, mk) > 0)
}
fn total(st: &WorldState, aid: &str, k: &str) -> i64 {
    let s = bal(st, &Lid::site("site-assembler"), k) + bal(st, &Lid::site("site-smelter"), k);
    s + bal(st, &Lid::agent(aid), k)
}
fn bal(st: &WorldState, l: &Lid, k: &str) -> i64 {
    let Some(m) = st.material_ledgers.get(l) else {
        return 0;
    };
    m.get(k).copied().unwrap_or(0)
}
