//! Actual Hot control operations and owned publication candidates.
use super::transition::RootInstallContext;
use super::{World, WorldError};
use crate::{ActionEnvelope, CapabilityEffectReceiptLink, EffectIntent};
use std::{
    borrow::Cow,
    collections::{BTreeMap, VecDeque},
};

fn bound_actions(queue: &mut VecDeque<ActionEnvelope>, maximum: usize) -> u64 {
    let count = queue.len().saturating_sub(maximum.max(1));
    drop(queue.drain(..count));
    count as u64
}
fn bound_effects(
    queue: &mut VecDeque<EffectIntent>,
    links: &BTreeMap<String, CapabilityEffectReceiptLink>,
    maximum: usize,
) -> u64 {
    let mut count = 0u64;
    while queue.len() > maximum.max(1) {
        let Some(index) = queue
            .iter()
            .position(|intent| !links.contains_key(&intent.identity_key()))
        else {
            break;
        };
        queue.remove(index);
        count = count.saturating_add(1);
    }
    count
}
fn admit_effect(
    queue: &VecDeque<EffectIntent>,
    links: &BTreeMap<String, CapabilityEffectReceiptLink>,
    maximum: usize,
) -> Result<(), WorldError> {
    if queue.len() >= maximum.max(1)
        && !queue
            .iter()
            .any(|intent| !links.contains_key(&intent.identity_key()))
    {
        return Err(WorldError::CapabilityAuthorizationDenied {
            reason: "effect queue is full of authorization-linked intents".into(),
        });
    }
    Ok(())
}
fn remove_identity(
    queue: &mut VecDeque<EffectIntent>,
    inflight: &mut BTreeMap<String, EffectIntent>,
    identity: &str,
) -> bool {
    let inflight_removed = inflight.remove(identity).is_some();
    let before = queue.len();
    queue.retain(|intent| intent.identity_key() != identity);
    inflight_removed || before != queue.len()
}

/// Borrowed action decision shared by Hot publication and indexed replay.
pub(super) enum SafeAlternativePlan<'a> {
    None,
    RemoveId(u64),
    Move {
        id: u64,
        agent: &'a str,
        to: oasis7_agent_api::world_action::GeoPos,
    },
}
pub(super) trait SafeAlternativeWork {
    type Error;
    fn field<'a>(
        &mut self,
        value: &'a serde_json::Value,
        key: &str,
    ) -> Result<&'a serde_json::Value, Self::Error>;
    fn next(&mut self) -> Result<(), Self::Error>;
    fn text_equal(&mut self, left: &str, right: &str) -> Result<bool, Self::Error>;
    fn equal(
        &mut self,
        left: &serde_json::Value,
        right: &serde_json::Value,
    ) -> Result<bool, Self::Error>;
    fn position(
        &mut self,
        value: &serde_json::Value,
    ) -> Result<oasis7_agent_api::world_action::GeoPos, Self::Error>;
    fn missing(&mut self) -> Self::Error;
}
pub(super) struct HotSafeAlternativeWork;
impl SafeAlternativeWork for HotSafeAlternativeWork {
    type Error = WorldError;
    fn field<'a>(
        &mut self,
        value: &'a serde_json::Value,
        key: &str,
    ) -> Result<&'a serde_json::Value, WorldError> {
        Ok(&value[key])
    }
    fn next(&mut self) -> Result<(), WorldError> {
        Ok(())
    }
    fn text_equal(&mut self, left: &str, right: &str) -> Result<bool, WorldError> {
        Ok(left == right)
    }
    fn equal(
        &mut self,
        left: &serde_json::Value,
        right: &serde_json::Value,
    ) -> Result<bool, WorldError> {
        Ok(left == right)
    }
    fn position(
        &mut self,
        value: &serde_json::Value,
    ) -> Result<oasis7_agent_api::world_action::GeoPos, WorldError> {
        Ok(serde_json::from_value(value.clone())?)
    }
    fn missing(&mut self) -> WorldError {
        WorldError::CapabilityAuthorizationDenied {
            reason: "safe alternative candidate missing during control preparation".into(),
        }
    }
}
pub(super) fn safe_alternative_plan<'a, W: SafeAlternativeWork>(
    previous: Option<&serde_json::Value>,
    record: &'a serde_json::Value,
    work: &mut W,
) -> Result<SafeAlternativePlan<'a>, W::Error> {
    if !work.field(record, "outcome")?.is_null() {
        let auth = work.field(record, "authorization")?;
        return Ok(work
            .field(auth, "action_id")?
            .as_u64()
            .map_or(SafeAlternativePlan::None, SafeAlternativePlan::RemoveId));
    }
    if let Some(old) = previous {
        let auth = work.field(old, "authorization")?;
        if !work.field(auth, "execution_id")?.is_null() {
            return Ok(SafeAlternativePlan::None);
        }
    }
    let auth = work.field(record, "authorization")?;
    if work.field(auth, "action_id")?.is_null() {
        return Ok(SafeAlternativePlan::None);
    }
    let auth = work.field(record, "authorization")?;
    let id = work.field(auth, "action_id")?.as_u64();
    let agent = work.field(record, "agent_id")?.as_str();
    if let (Some(id), Some(agent)) = (id, agent) {
        if let Some(rows) = work.field(record, "candidates")?.as_array() {
            let mut rows = rows.iter();
            loop {
                work.next()?;
                let Some(row) = rows.next() else {
                    break;
                };
                let left = work.field(row, "candidate_id")?;
                let confirmation = work.field(record, "confirmation")?;
                let right = work.field(confirmation, "candidate_id")?;
                if work.equal(left, right)? {
                    let value = work.field(row, "to")?;
                    let to = work.position(value)?;
                    return Ok(SafeAlternativePlan::Move { id, agent, to });
                }
            }
        }
        return Err(work.missing());
    }
    Ok(SafeAlternativePlan::None)
}

/// Same immutable World; touched collections alone become owned candidates.
pub(crate) struct HotControlProjection<'a> {
    base: &'a World,
    actions: Cow<'a, VecDeque<ActionEnvelope>>,
    effects: Cow<'a, VecDeque<EffectIntent>>,
    inflight: Cow<'a, BTreeMap<String, EffectIntent>>,
    links: Cow<'a, BTreeMap<String, CapabilityEffectReceiptLink>>,
    next_action: Option<(u64, u64)>,
    actions_evicted: u64,
    effects_evicted: u64,
}
impl<'a> HotControlProjection<'a> {
    pub(crate) fn new(base: &'a World) -> Self {
        Self {
            base,
            actions: Cow::Borrowed(&base.pending_actions),
            effects: Cow::Borrowed(&base.pending_effects),
            inflight: Cow::Borrowed(&base.inflight_effects),
            links: Cow::Borrowed(&base.capability_effect_receipt_links),
            next_action: None,
            actions_evicted: 0,
            effects_evicted: 0,
        }
    }
    pub(super) fn effects(&self) -> &VecDeque<EffectIntent> {
        &self.effects
    }
    pub(crate) fn allocate_action(&mut self) -> u64 {
        let (next, era) = self
            .next_action
            .unwrap_or((self.base.next_action_id, self.base.next_action_id_era));
        let (id, next, era) = World::preview_rolling_sequence_id(next, era);
        self.next_action = Some((next, era));
        id
    }
    pub(super) fn push_action(&mut self, action: ActionEnvelope) {
        self.actions.to_mut().push_back(action);
        self.actions_evicted = self.actions_evicted.saturating_add(bound_actions(
            self.actions.to_mut(),
            self.base.runtime_memory_limits.max_pending_actions,
        ));
    }
    pub(super) fn remove_actions(&mut self, id: u64) {
        if self.actions.iter().any(|action| action.id == id) {
            self.actions.to_mut().retain(|action| action.id != id);
        }
    }
    pub(super) fn push_effect(&mut self, intent: EffectIntent) -> Result<(), WorldError> {
        admit_effect(
            &self.effects,
            &self.links,
            self.base.runtime_memory_limits.max_pending_effects,
        )?;
        self.effects.to_mut().push_back(intent);
        self.effects_evicted = self.effects_evicted.saturating_add(bound_effects(
            self.effects.to_mut(),
            &self.links,
            self.base.runtime_memory_limits.max_pending_effects,
        ));
        Ok(())
    }
    pub(super) fn remove_effect(&mut self, identity: &str) -> bool {
        remove_identity(self.effects.to_mut(), self.inflight.to_mut(), identity)
    }
    pub(super) fn remove_link(&mut self, identity: &str) {
        self.links.to_mut().remove(identity);
    }
    pub(super) fn replace_links(&mut self, links: BTreeMap<String, CapabilityEffectReceiptLink>) {
        self.links = Cow::Owned(links);
    }
    pub(super) fn prepare_safe_alternatives(
        &mut self,
        previous: &BTreeMap<String, serde_json::Value>,
        next: &BTreeMap<String, serde_json::Value>,
    ) -> Result<(), WorldError> {
        for (key, record) in next {
            self.prepare_safe_alternative(previous.get(key), record)?;
        }
        Ok(())
    }
    pub(super) fn prepare_safe_alternative(
        &mut self,
        previous: Option<&serde_json::Value>,
        record: &serde_json::Value,
    ) -> Result<(), WorldError> {
        match safe_alternative_plan(previous, record, &mut HotSafeAlternativeWork)? {
            SafeAlternativePlan::None => {}
            SafeAlternativePlan::RemoveId(id) => self.remove_actions(id),
            SafeAlternativePlan::Move { id, agent, to } => {
                if self.allocate_action() != id {
                    return Err(WorldError::CapabilityAuthorizationDenied {
                        reason:
                            "safe alternative action allocator changed during control preparation"
                                .into(),
                    });
                }
                self.push_action(ActionEnvelope {
                    id,
                    action: crate::Action::MoveAgent {
                        agent_id: agent.into(),
                        to,
                    },
                    governance_authorization: None,
                    committed_recipe_origin: None,
                });
            }
        }
        Ok(())
    }
    pub(crate) fn finish(self) -> PreparedControlDelta {
        fn owned<T: Clone>(value: Cow<'_, T>) -> Option<T> {
            match value {
                Cow::Borrowed(_) => None,
                Cow::Owned(value) => Some(value),
            }
        }
        PreparedControlDelta {
            actions: owned(self.actions),
            effects: owned(self.effects),
            inflight: owned(self.inflight),
            links: owned(self.links),
            next_action: self.next_action,
            actions_evicted: self.actions_evicted,
            effects_evicted: self.effects_evicted,
        }
    }
}

/// Ready Hot data, not a durable permission or an independent commit.
#[derive(Clone, Default)]
pub(crate) struct PreparedControlDelta {
    actions: Option<VecDeque<ActionEnvelope>>,
    effects: Option<VecDeque<EffectIntent>>,
    inflight: Option<BTreeMap<String, EffectIntent>>,
    links: Option<BTreeMap<String, CapabilityEffectReceiptLink>>,
    next_action: Option<(u64, u64)>,
    actions_evicted: u64,
    effects_evicted: u64,
}
impl PreparedControlDelta {
    pub(super) fn replace_links(&mut self, links: BTreeMap<String, CapabilityEffectReceiptLink>) {
        self.links = Some(links);
    }
}
impl RootInstallContext<'_> {
    pub(crate) fn install_control(&mut self, delta: PreparedControlDelta) {
        let world = self.world_mut();
        if let Some(value) = delta.actions {
            world.pending_actions = value;
        }
        if let Some(value) = delta.effects {
            world.pending_effects = value;
        }
        if let Some(value) = delta.inflight {
            world.inflight_effects = value;
        }
        if let Some(value) = delta.links {
            world.capability_effect_receipt_links = value;
        }
        if let Some((id, era)) = delta.next_action {
            world.next_action_id = id;
            world.next_action_id_era = era;
        }
        let stats = &mut world.runtime_backpressure_stats;
        stats.pending_actions_evicted = stats
            .pending_actions_evicted
            .saturating_add(delta.actions_evicted);
        stats.pending_effects_evicted = stats
            .pending_effects_evicted
            .saturating_add(delta.effects_evicted);
    }
}

// Existing nonfallible Hot operations keep their in-place complexity. These
// never run inside prepared installation and do not add a cold IO branch.
impl World {
    pub(super) fn prepare_control_links(
        &self,
        links: BTreeMap<String, CapabilityEffectReceiptLink>,
    ) -> PreparedControlDelta {
        let mut control = HotControlProjection::new(self);
        control.replace_links(links);
        control.finish()
    }
    pub(super) fn allocate_control_action_hot(&mut self) -> u64 {
        Self::allocate_rolling_sequence_id(&mut self.next_action_id, &mut self.next_action_id_era)
    }
    pub(super) fn bound_control_inflight_hot(&mut self) {
        let maximum = self.runtime_memory_limits.max_inflight_effects.max(1);
        while self.inflight_effects.len() > maximum {
            let Some(key) = self
                .inflight_effects
                .keys()
                .find(|key| !self.capability_effect_receipt_links.contains_key(*key))
                .cloned()
            else {
                break;
            };
            self.inflight_effects.remove(&key);
            self.runtime_backpressure_stats.inflight_effects_evicted = self
                .runtime_backpressure_stats
                .inflight_effects_evicted
                .saturating_add(1);
        }
    }
    pub(super) fn pop_control_action_hot(&mut self) -> Option<ActionEnvelope> {
        self.pending_actions.pop_front()
    }
    pub(super) fn push_control_action_hot(&mut self, action: ActionEnvelope) {
        self.pending_actions.push_back(action);
        self.enforce_pending_action_limit();
    }
    pub(super) fn bound_control_actions_hot(&mut self) {
        let evicted = bound_actions(
            &mut self.pending_actions,
            self.runtime_memory_limits.max_pending_actions,
        );
        self.runtime_backpressure_stats.pending_actions_evicted = self
            .runtime_backpressure_stats
            .pending_actions_evicted
            .saturating_add(evicted);
    }
    pub(super) fn push_control_effect_hot(
        &mut self,
        intent: EffectIntent,
    ) -> Result<(), WorldError> {
        admit_effect(
            &self.pending_effects,
            &self.capability_effect_receipt_links,
            self.runtime_memory_limits.max_pending_effects,
        )?;
        self.pending_effects.push_back(intent);
        self.enforce_pending_effect_limit();
        Ok(())
    }
    pub(super) fn bound_control_effects_hot(&mut self) {
        let evicted = bound_effects(
            &mut self.pending_effects,
            &self.capability_effect_receipt_links,
            self.runtime_memory_limits.max_pending_effects,
        );
        self.runtime_backpressure_stats.pending_effects_evicted = self
            .runtime_backpressure_stats
            .pending_effects_evicted
            .saturating_add(evicted);
    }
    pub(super) fn remove_control_effect_hot(&mut self, identity: &str) -> bool {
        remove_identity(
            &mut self.pending_effects,
            &mut self.inflight_effects,
            identity,
        )
    }
    pub(super) fn dispatch_control_effect_hot(&mut self) -> Option<EffectIntent> {
        if self.inflight_effect_capacity_reached() {
            self.record_inflight_effect_dispatch_blocked();
            return None;
        }
        let identity = self.pending_effects.front()?.identity_key();
        if self.inflight_effects.contains_key(&identity) {
            return None;
        }
        let intent = self.pending_effects.pop_front()?;
        self.inflight_effects.insert(identity, intent.clone());
        Some(intent)
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "control_prepare_tests.rs"]
mod tests;
