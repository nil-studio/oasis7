use super::World;
use crate::{
    ActionEnvelope, CausedBy, DomainEvent, RejectReason, WorldError, WorldEvent, WorldEventBody,
};
use oasis7_agent_api::spatial_beacon::*;
use oasis7_wasm_abi::{MaterialStack, ModuleStateUpdate};
type Res<T> = Result<T, WorldError>;
pub(in crate::world) fn world_error_to_reject_reason(err: WorldError) -> RejectReason {
    match err {
        WorldError::AgentNotFound { agent_id } => RejectReason::AgentNotFound { agent_id },
        other => RejectReason::RuleDenied {
            notes: vec![format!("{other:?}")],
        },
    }
}
impl World {
    fn append_reg(&mut self, trace_id: String, state: Vec<u8>) -> Res<()> {
        let k = M4_SPATIAL_BEACON_STATE_KEY;
        if self.state.module_states.get(k) == Some(&state) {
            return Ok(());
        }
        let u = ModuleStateUpdate {
            module_id: k.into(),
            trace_id,
            state,
        };
        self.append_event(WorldEventBody::ModuleStateUpdated(u), None)
            .map(|_| ())
    }
    pub fn bind_site_fragment_environment(
        &mut self,
        b: SiteFragmentEnvironmentBindingV1,
    ) -> Res<()> {
        let (id, t) = (b.site_id.clone(), self.state.time);
        let enc = self.state.clone().bind_site_fragment_environment(b)?;
        self.append_reg(format!("bind-site-fragment-env-{id}-{t}"), enc)
    }
    pub fn register_mounted_sensor_pack(
        &mut self,
        sl: impl Into<String>,
        ow: impl Into<String>,
        st: Option<String>,
    ) -> Res<()> {
        let (sl, t) = (sl.into(), self.state.time);
        let enc = self
            .state
            .clone()
            .register_mounted_sensor_pack(sl.clone(), ow, st, t)?;
        self.append_reg(format!("mount-sensor-pack-{sl}-{t}"), enc)
    }
    pub fn register_spatial_crisis_v2(&mut self, c: CrisisInstanceV2) -> Res<()> {
        let (cid, t) = (c.crisis_id.clone(), self.state.time);
        let enc = self.state.clone().register_spatial_crisis_v2(c, t)?;
        self.append_reg(format!("register-spatial-crisis-{cid}-{t}"), enc)
    }
    pub fn evaluate_site_mining_recipe_output(
        &self,
        s: &str,
        r: &str,
        prod: &[MaterialStack],
    ) -> Vec<MaterialStack> {
        prod.iter()
            .map(|m| {
                MaterialStack::new(
                    &m.kind,
                    self.state
                        .scale_site_mining_output_amount(s, r, &m.kind, m.amount),
                )
            })
            .filter(|m| m.amount > 0)
            .collect()
    }
    fn rej_hot(&mut self, action_id: u64, reason: RejectReason, c: Option<CausedBy>) -> Res<bool> {
        let b = WorldEventBody::Domain(DomainEvent::ActionRejected { action_id, reason });
        self.append_event(b, c).map(|_| true)
    }
    pub(crate) fn apply_site_beacon_body_action(&mut self, env: &ActionEnvelope) -> Res<bool> {
        let crate::Action::BodyAction {
            agent_id,
            kind,
            payload,
        } = &env.action
        else {
            return Ok(false);
        };
        if kind != BODY_ACTION_KIND_SITE_ESCROW_BEACON_V1 {
            return Ok(false);
        }
        let (aid, c) = (env.id, Some(CausedBy::Action(env.id)));
        if !self.state.agents.contains_key(agent_id) {
            return self.rej_hot(
                aid,
                RejectReason::AgentNotFound {
                    agent_id: agent_id.clone(),
                },
                c,
            );
        }
        let Ok(cmd) = <SiteBeaconCommandV1 as serde::Deserialize>::deserialize(payload) else {
            let notes = vec!["invalid SiteBeaconCommandV1 payload".into()];
            return self.rej_hot(aid, RejectReason::RuleDenied { notes }, c);
        };
        match self
            .state
            .clone()
            .execute_site_beacon_command(aid, agent_id, &cmd, self.state.time)
        {
            Ok((_, evs, state)) => {
                for ev in evs {
                    self.append_event(WorldEventBody::Domain(ev), c.clone())?;
                }
                let trace_id = format!("action-{aid}-site-escrow-beacon");
                let module_id = M4_SPATIAL_BEACON_STATE_KEY.into();
                let u = ModuleStateUpdate {
                    module_id,
                    trace_id,
                    state,
                };
                self.append_event(WorldEventBody::ModuleStateUpdated(u), c)
                    .map(|_| true)
            }
            Err(e) => self.rej_hot(aid, world_error_to_reject_reason(e), c),
        }
    }
    pub(in crate::world) fn process_spatial_beacon_tick_lifecycle(
        &mut self,
        out: &mut Vec<WorldEvent>,
    ) -> Res<()> {
        if !self.state.has_spatial_beacon_registry() {
            return Ok(());
        }
        let now = self.state.time;
        let c_enc = self.state.clone().advance_spatial_crises_to_tick(now)?;
        if self.state.module_states.get(M4_SPATIAL_BEACON_STATE_KEY) != Some(&c_enc) {
            self.append_reg(format!("tick-{now}-spatial-crisis-advance"), c_enc)?;
            out.extend(self.journal.events.last().cloned());
        }
        let base_id = (1u64 << 60) | now.saturating_mul(256);
        let (exp, refunds, b_enc) = self.state.clone().expire_due_site_beacons(base_id, now)?;
        if !exp.is_empty() {
            for ev in refunds {
                self.append_event(WorldEventBody::Domain(ev), None)?;
                out.extend(self.journal.events.last().cloned());
            }
            self.append_reg(format!("tick-{now}-site-beacon-expiry"), b_enc)?;
            out.extend(self.journal.events.last().cloned());
        }
        Ok(())
    }
}
#[cfg(test)]
#[path = "../tests/spatial_beacon_conflict_runtime_tests.rs"]
mod tests;
