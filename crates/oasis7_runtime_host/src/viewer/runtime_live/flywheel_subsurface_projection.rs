//! Anti-oracle subsurface discovery projection helper for `PlayerFlywheelReadProjectionV1`.

use oasis7_world_state::subsurface_discovery::SubsurfaceDiscoveryRuleVersionV1;
use oasis7_world_state::{MaterialStack, WorldState};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Default)]
pub(super) struct SubsurfaceHostProjection {
    pub site_masks: BTreeMap<String, Value>,
    pub pocket_reveals: Vec<Value>,
    pub any_revealed: bool,
    pub any_output_buffer_held: bool,
    pub bonus_stacks: Vec<MaterialStack>,
    pub receipt_refs: Vec<String>,
}

pub(super) fn project_subsurface_host_facts(
    runtime_state: &WorldState,
    controlled_agent_id: Option<&str>,
    include_reveals: bool,
) -> SubsurfaceHostProjection {
    let mut out = SubsurfaceHostProjection::default();
    let Ok(registry) = runtime_state.subsurface_discovery_registry() else {
        return out;
    };
    if registry.rule_version == SubsurfaceDiscoveryRuleVersionV1::LegacyDisabled {
        return out;
    }
    for (site_id, slot) in &registry.slots {
        if let Ok(mask_val) = serde_json::to_value(slot.to_public_mask()) {
            out.site_masks.insert(site_id.clone(), mask_val);
        }
    }
    if !include_reveals {
        return out;
    }
    for (site_id, receipt) in &registry.reveal_receipts {
        let attributed = match &receipt.output_ledger {
            oasis7_world_state::MaterialLedgerId::World => true,
            other => controlled_agent_id
                .is_some_and(|aid| *other == oasis7_world_state::MaterialLedgerId::agent(aid)),
        };
        if !attributed {
            continue;
        }
        if let Ok(val) = serde_json::to_value(receipt) {
            out.pocket_reveals.push(val);
        }
        out.any_revealed = true;
        if !receipt.held_in_output_buffer.is_empty() {
            out.any_output_buffer_held = true;
        }
        for stack in receipt
            .delivered_to_container
            .iter()
            .chain(receipt.held_in_output_buffer.iter())
        {
            if stack.amount > 0 {
                out.bonus_stacks.push(stack.clone());
            }
        }
        out.receipt_refs
            .push(format!("subsurface_reveal:{site_id}"));
    }
    out
}

fn str_field<'a>(o: &'a Value, k: &str) -> &'a str {
    o.get(k).and_then(Value::as_str).unwrap_or_default()
}

impl super::ViewerRuntimeLiveServer {
    pub(super) fn handle_custom_flywheel_control_request(
        &mut self,
        v: Value,
    ) -> super::agency_control::AgencyControlResponse {
        use super::agency_control::AgencyControlResponse as Resp;
        use oasis7_world_state::subsurface_discovery::SubsurfaceDiscoveryTriggerKindV1 as Trig;
        let (id, pid, pk, aid, wid) = (
            str_field(&v, "request_id"),
            str_field(&v, "player_id"),
            str_field(&v, "public_key"),
            str_field(&v, "agent_id"),
            str_field(&v, "world_id"),
        );
        let err = |c, m: &str| Resp::error(id, c, m);
        let epoch = v.get("reorg_epoch").and_then(Value::as_u64).unwrap_or(0);
        let Some(cmd) = v.get("command") else {
            return err("invalid_request", "missing command");
        };
        if self.chain_link_enabled() {
            return err("canonical_agency_control_unavailable", "standalone only");
        }
        if self.resolve_authoritative_recovery_write_fence().is_err()
            || self.authoritative_recovery_write_fence.is_some()
        {
            return err("runtime_recovery_fenced", "controls fenced during recovery");
        }
        if wid != self.config.world_id || epoch != self.reorg_epoch {
            return err("stale_world_position", "world or reorg epoch stale");
        }
        let Some(Ok(proof)) = v.get("auth").map(|p| serde_json::from_value(p.clone())) else {
            return err("auth_proof_invalid", "missing or invalid auth proof");
        };
        let auth = crate::viewer::auth::verify_agency_control_auth_proof(
            id, pid, pk, aid, wid, epoch, cmd, &proof,
        );
        let Ok(ver) = auth else {
            return err("auth_proof_invalid", &auth.unwrap_err());
        };
        if let Err(m) = self
            .session_policy
            .validate_known_session_key(&ver.player_id, &ver.public_key)
        {
            return err("player_session_invalid", &m);
        }
        let access = super::control_plane::ensure_agent_player_access_runtime(
            self.world.read_world(),
            &self.llm_sidecar,
            aid,
            &ver.player_id,
            Some(&ver.public_key),
        );
        if access.is_err()
            || self
                .world
                .local_world()
                .and_then(|world| world.current_agent_owner(aid))
                .is_none_or(|c| c.player_id != ver.player_id)
        {
            return err("agent_control_forbidden", "player is not bound owner");
        }
        if let Err(m) = self
            .llm_sidecar
            .validate_player_auth_nonce(&ver.player_id, ver.nonce)
        {
            return err("auth_nonce_replay", &m);
        }
        let Some(local_world) = self.world.local_world_mut() else {
            return err(
                "canonical_agency_control_unavailable",
                "local subsurface mutation is unavailable in WorldService mirror mode",
            );
        };
        let data = match str_field(cmd, "operation") {
            "enable_subsurface_discovery" => {
                let seed = cmd.get("world_seed").and_then(Value::as_u64).unwrap_or(7);
                let mv = cmd
                    .get("rule_manifest_version")
                    .and_then(Value::as_u64)
                    .unwrap_or(1) as u32;
                match local_world.enable_deterministic_subsurface_discovery(seed, mv) {
                    Ok(n) => {
                        serde_json::json!({"operation":"enable_subsurface_discovery","seeded_sites":n})
                    }
                    Err(e) => return err("subsurface_enable_failed", &format!("{e:?}")),
                }
            }
            "survey_subsurface_pocket" => {
                let (site, fac) = (
                    str_field(cmd, "site_id"),
                    str_field(cmd, "target_factory_id"),
                );
                if site.is_empty() || fac.is_empty() {
                    return err("invalid_request", "site_id and target_factory_id required");
                }
                match local_world.settle_subsurface_reveal_journaled(
                    site,
                    fac,
                    aid,
                    Trig::SensorPackSurvey,
                ) {
                    Ok(o) => serde_json::to_value(o).unwrap_or_default(),
                    Err(e) => return err("subsurface_survey_failed", &format!("{e:?}")),
                }
            }
            _ => return err("invalid_request", "unsupported flywheel operation"),
        };
        if let Err(m) = self
            .llm_sidecar
            .consume_player_auth_nonce(&ver.player_id, ver.nonce)
        {
            return err("auth_nonce_replay", &m);
        }
        self.advance_owner_acknowledged_seq(&ver.player_id, aid);
        Resp::success(id, data)
    }
}
