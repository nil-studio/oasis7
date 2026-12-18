//! Runtime adapter for `#9840` (Slice 2a/4): fragment material physics,
//! spatial hazard forecast (`CrisisInstanceV2`), and site escrow beacons.
// dark: #9840
use super::World;
use crate::{
    ActionEnvelope, CausedBy, DomainEvent, RejectReason, WorldError, WorldEvent, WorldEventBody,
};
use oasis7_agent_api::spatial_beacon::*;
use oasis7_wasm_abi::{MaterialStack, ModuleStateUpdate};

pub(in crate::world) fn world_error_to_reject_reason(err: WorldError) -> RejectReason {
    match err {
        WorldError::AgentNotFound { agent_id } => RejectReason::AgentNotFound { agent_id },
        other => RejectReason::RuleDenied {
            notes: vec![format!("{other:?}")],
        },
    }
}

impl World {
    fn append_reg(
        &mut self,
        key: &str,
        trace_id: String,
        state: Vec<u8>,
        cause: Option<CausedBy>,
    ) -> Result<(), WorldError> {
        if self.state.module_states.get(key) == Some(&state) {
            return Ok(());
        }
        let upd = ModuleStateUpdate {
            module_id: key.into(),
            trace_id,
            state,
        };
        self.append_event(WorldEventBody::ModuleStateUpdated(upd), cause)
            .map(|_| ())
    }

    pub fn bind_site_fragment_environment(
        &mut self,
        binding: SiteFragmentEnvironmentBindingV1,
    ) -> Result<(), WorldError> {
        let id = binding.site_id.clone();
        let enc = self.state.clone().bind_site_fragment_environment(binding)?;
        self.append_reg(
            M4_SPATIAL_BEACON_STATE_KEY,
            format!("bind-site-fragment-env-{id}-{}", self.state.time),
            enc,
            None,
        )
    }

    pub fn register_mounted_sensor_pack(
        &mut self,
        slot_id: impl Into<String>,
        owner: impl Into<String>,
        site: Option<String>,
    ) -> Result<(), WorldError> {
        let slot_id = slot_id.into();
        let enc = self.state.clone().register_mounted_sensor_pack(
            slot_id.clone(),
            owner,
            site,
            self.state.time,
        )?;
        self.append_reg(
            M4_SPATIAL_BEACON_STATE_KEY,
            format!("mount-sensor-pack-{slot_id}-{}", self.state.time),
            enc,
            None,
        )
    }

    pub fn register_spatial_crisis_v2(
        &mut self,
        crisis: CrisisInstanceV2,
    ) -> Result<(), WorldError> {
        let cid = crisis.crisis_id.clone();
        let enc = self
            .state
            .clone()
            .register_spatial_crisis_v2(crisis, self.state.time)?;
        self.append_reg(
            M4_SPATIAL_BEACON_STATE_KEY,
            format!("register-spatial-crisis-{cid}-{}", self.state.time),
            enc,
            None,
        )
    }

    pub fn evaluate_site_mining_recipe_output(
        &self,
        site: &str,
        recipe: &str,
        prod: &[MaterialStack],
    ) -> Vec<MaterialStack> {
        prod.iter()
            .map(|s| {
                MaterialStack::new(
                    &s.kind,
                    self.state
                        .scale_site_mining_output_amount(site, recipe, &s.kind, s.amount),
                )
            })
            .filter(|s| s.amount > 0)
            .collect()
    }

    fn reject_beacon_hot(
        &mut self,
        aid: u64,
        reason: RejectReason,
        cause: Option<CausedBy>,
    ) -> Result<bool, WorldError> {
        self.append_event(
            WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id: aid,
                reason,
            }),
            cause,
        )?;
        Ok(true)
    }

    pub(crate) fn apply_site_beacon_body_action(
        &mut self,
        envelope: &ActionEnvelope,
    ) -> Result<bool, WorldError> {
        let Some((actor, parsed)) = decode_site_beacon_body_action(&envelope.action) else {
            return Ok(false);
        };
        let (aid, actor_id, cause) = (
            envelope.id,
            actor.to_string(),
            Some(CausedBy::Action(envelope.id)),
        );
        if !self.state.agents.contains_key(&actor_id) {
            return self.reject_beacon_hot(
                aid,
                RejectReason::AgentNotFound { agent_id: actor_id },
                cause,
            );
        }
        let cmd = match parsed {
            Ok(c) => c,
            Err(n) => {
                return self.reject_beacon_hot(
                    aid,
                    RejectReason::RuleDenied { notes: vec![n] },
                    cause,
                );
            }
        };
        match self
            .state
            .clone()
            .execute_site_beacon_command(aid, &actor_id, &cmd, self.state.time)
        {
            Ok((_, evs, state)) => {
                for ev in evs {
                    self.append_event(WorldEventBody::Domain(ev), cause.clone())?;
                }
                let upd = ModuleStateUpdate {
                    module_id: M4_SPATIAL_BEACON_STATE_KEY.into(),
                    trace_id: format!("action-{aid}-site-escrow-beacon"),
                    state,
                };
                self.append_event(WorldEventBody::ModuleStateUpdated(upd), cause)?;
                Ok(true)
            }
            Err(e) => self.reject_beacon_hot(aid, world_error_to_reject_reason(e), cause),
        }
    }

    pub(in crate::world) fn process_spatial_beacon_tick_lifecycle(
        &mut self,
        emitted: &mut Vec<WorldEvent>,
    ) -> Result<(), WorldError> {
        if !self.state.has_spatial_beacon_registry() {
            return Ok(());
        }
        let now = self.state.time;
        let c_enc = self.state.clone().advance_spatial_crises_to_tick(now)?;
        if self.state.module_states.get(M4_SPATIAL_BEACON_STATE_KEY) != Some(&c_enc) {
            self.append_reg(
                M4_SPATIAL_BEACON_STATE_KEY,
                format!("tick-{now}-spatial-crisis-advance"),
                c_enc,
                None,
            )?;
            emitted.extend(self.journal.events.last().cloned());
        }
        let (expired, refunds, b_enc) = self
            .state
            .clone()
            .expire_due_site_beacons((1u64 << 60) | now.saturating_mul(256), now)?;
        if !expired.is_empty() {
            for ev in refunds {
                self.append_event(WorldEventBody::Domain(ev), None)?;
                emitted.extend(self.journal.events.last().cloned());
            }
            self.append_reg(
                M4_SPATIAL_BEACON_STATE_KEY,
                format!("tick-{now}-site-beacon-expiry"),
                b_enc,
                None,
            )?;
            emitted.extend(self.journal.events.last().cloned());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../tests/spatial_beacon_conflict_runtime_tests.rs"]
mod tests;
