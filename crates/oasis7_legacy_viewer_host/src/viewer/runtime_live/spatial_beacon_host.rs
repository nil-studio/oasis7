use crate::runtime::{Action as RuntimeAction, MaterialLedgerId as Lid, WorldState};
use crate::simulator::PlayerGameplayAction;
use crate::viewer::protocol::{GameplayActionError, GameplayActionRequest};
use oasis7_agent_api::spatial_beacon::{
    DEFAULT_BASE_CRISIS_OBSERVATION_RADIUS_CHUNKS, SiteBeaconCommandV1,
    encode_site_beacon_body_action,
};
use serde_json::json;

const GAMEPLAY_ACTION_PROTOCOL: &str = "gameplay_action.submit";

pub(in crate::viewer::runtime_live) const MICRO_DEPOT_SERVICE_ACTION_PREFIX: &str =
    "m4_micro_depot_service:";

pub(in crate::viewer::runtime_live) fn is_spatial_beacon_action_id(id: &str) -> bool {
    id.trim().starts_with("m4_site_escrow_beacon:")
}

#[allow(dead_code)]
pub(in crate::viewer::runtime_live) fn is_micro_depot_service_action_id(id: &str) -> bool {
    id.trim().starts_with(MICRO_DEPOT_SERVICE_ACTION_PREFIX)
}

pub(super) fn try_build_spatial_beacon_runtime_action(
    req: &GameplayActionRequest,
) -> Result<Option<RuntimeAction>, GameplayActionError> {
    let (aid, id) = (req.target_agent_id.trim(), req.action_id.trim());
    let Some(raw) = id.strip_prefix("m4_site_escrow_beacon:") else {
        return Ok(None);
    };
    if aid.is_empty() {
        return Ok(None);
    }
    let cmd: SiteBeaconCommandV1 = serde_json::from_str(raw).map_err(|e| GameplayActionError {
        code: "invalid_spatial_beacon_action".into(),
        message: e.to_string(),
        action_id: Some(req.action_id.clone()),
        target_agent_id: Some(req.target_agent_id.clone()),
    })?;
    Ok(Some(encode_site_beacon_body_action(aid, &cmd)))
}

#[allow(dead_code)]
pub(super) fn try_build_micro_depot_service_action(
    req: &GameplayActionRequest,
) -> Result<Option<crate::simulator::Action>, GameplayActionError> {
    let (aid, id) = (req.target_agent_id.trim(), req.action_id.trim());
    let Some(raw) = id.strip_prefix(MICRO_DEPOT_SERVICE_ACTION_PREFIX) else {
        return Ok(None);
    };
    if aid.is_empty() {
        return Ok(None);
    }
    let payload: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| GameplayActionError {
            code: "invalid_micro_depot_service_action".into(),
            message: e.to_string(),
            action_id: Some(req.action_id.clone()),
            target_agent_id: Some(req.target_agent_id.clone()),
        })?;
    let mut normalized = payload;
    if let Some(obj) = normalized.as_object_mut() {
        obj.entry("agent_id".to_string())
            .or_insert_with(|| serde_json::Value::String(aid.to_string()));
    }
    let action: crate::simulator::Action =
        serde_json::from_value(normalized).map_err(|e| GameplayActionError {
            code: "invalid_micro_depot_service_action".into(),
            message: e.to_string(),
            action_id: Some(req.action_id.clone()),
            target_agent_id: Some(req.target_agent_id.clone()),
        })?;
    match action {
        crate::simulator::Action::ServiceMicroDepotRepair { .. }
        | crate::simulator::Action::ServiceMicroDepotLogistics { .. }
        | crate::simulator::Action::PayMicroDepotUpkeep { .. }
        | crate::simulator::Action::SuspendMicroDepot { .. }
        | crate::simulator::Action::ReclaimMicroDepot { .. } => Ok(Some(action)),
        _ => Err(GameplayActionError {
            code: "invalid_micro_depot_service_action".into(),
            message: "expected a MicroDepot service action variant".into(),
            action_id: Some(req.action_id.clone()),
            target_agent_id: Some(req.target_agent_id.clone()),
        }),
    }
}

pub(super) fn extend_spatial_beacon_actions(
    st: &WorldState,
    aid: &str,
    out: &mut Vec<PlayerGameplayAction>,
) {
    if !st.has_spatial_beacon_registry() {
        return;
    }
    let radius = DEFAULT_BASE_CRISIS_OBSERVATION_RADIUS_CHUNKS;
    for b in st.project_readable_site_beacons_for_agent(aid, st.time, radius) {
        let (cmd, lbl, dis) = if b.maker_owner_id == aid {
            (
                json!({"op":"cancel_site_beacon","request_id":format!("cancel:{}:{}:{}:{}",b.beacon_id,b.revision,aid,st.time),"site_id":b.site_id,"beacon_id":b.beacon_id,"expected_revision":b.revision}),
                format!(
                    "Cancel escrow beacon {} at {} ({} × {})",
                    b.beacon_id, b.site_id, b.material_kind, b.remaining_qty
                ),
                None,
            )
        } else {
            (
                json!({"op":"fulfill_site_beacon","request_id":format!("fill:{}:{}:{}:{}",b.beacon_id,b.revision,aid,st.time),"site_id":b.site_id,"beacon_id":b.beacon_id,"taker_material_ledger":Lid::agent(aid),"expected_revision":b.revision,"fill_qty":b.remaining_qty}),
                format!(
                    "Fulfill escrow beacon {} at {} ({} × {} @ {})",
                    b.beacon_id,
                    b.site_id,
                    b.material_kind,
                    b.remaining_qty,
                    b.unit_price_electricity_or_oc
                ),
                (!b.observer_colocated).then(|| format!("requires co-location at {}", b.site_id)),
            )
        };
        out.push(PlayerGameplayAction {
            action_id: format!("m4_site_escrow_beacon:{cmd}"),
            label: lbl,
            protocol_action: GAMEPLAY_ACTION_PROTOCOL.into(),
            target_agent_id: Some(aid.into()),
            disabled_reason: dis,
        });
    }
    if std::env::var("OASIS7_ENABLE_POST_SITE_BEACON_ACTIONS").as_deref() == Ok("1")
        && let Some(site_id) = st
            .agent_location_authorities
            .get(aid)
            .filter(|a| a.active && a.effective_at <= st.time)
            .map(|a| a.location_id.as_str())
    {
        let cmd = json!({
            "op": "post_site_beacon",
            "request_id": format!("post:{site_id}:{aid}:{}", st.time),
            "beacon_id": format!("beacon-{site_id}-{}", st.time),
            "site_id": site_id,
            "maker_material_ledger": Lid::site(site_id),
            "side": "sell_material",
            "material_kind": "hardware_part",
            "qty": 1,
            "settlement_currency": "electricity",
            "unit_price_electricity_or_oc": 1,
            "expires_at_tick": st.time.saturating_add(20),
        });
        out.push(PlayerGameplayAction {
            action_id: format!("m4_site_escrow_beacon:{cmd}"),
            label: format!("Post escrow beacon at {site_id}"),
            protocol_action: GAMEPLAY_ACTION_PROTOCOL.into(),
            target_agent_id: Some(aid.into()),
            disabled_reason: None,
        });
    }
}
