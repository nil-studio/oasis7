//! The one original-event replay fold, shared by Hot and indexed owners.
use super::*;
use crate::{CapabilityAuthorizationAuditReceipt, CapabilityAuthorizationNonceRecord};
#[path = "event_replay_tracking.rs"]
mod tracking;
use tracking::{Tracking, trace_matches};

/// Internal replay effects. The original event fold owns ordering and the
/// per-context activity/commit closure for both Hot and indexed consumers.
pub(in crate::world) trait ReplayEventControl {
    /// Supply the actual event borrowed for this invocation. Indexed recovery
    /// decodes one paid temporary row so mutating World never borrows its own
    /// already-installed journal. There is deliberately no raw-DATA default.
    fn with_original<T, F>(
        &mut self,
        world: &mut World,
        original: &WorldEvent,
        apply: F,
    ) -> Result<T, WorldError>
    where
        Self: Sized,
        F: FnOnce(&mut Self, &mut World, &WorldEvent) -> Result<T, WorldError>;
    fn tracking_work(&mut self, visits: u64, bytes: u64) -> Result<(), WorldError>;
    fn tracking_reserve(
        &mut self,
        bytes: usize,
    ) -> Result<Option<oasis7_proto::memory_budget::MemoryReservation>, WorldError>;
    fn compare_context(
        &mut self,
        context: &CapabilityInvocationContext,
        event: &WorldEvent,
        grant: Option<&oasis7_wasm_abi::CapabilityGrantV2>,
    ) -> Result<(), WorldError>;
    fn before_event(&mut self, world: &World, event: &WorldEvent) -> Result<(), WorldError>;
    fn context_completed(
        &mut self,
        world: &World,
        context: &CapabilityInvocationContext,
    ) -> Result<bool, WorldError>;
    fn effect_grant(
        &mut self,
        world: &World,
        cap_ref: &str,
    ) -> Result<Option<ReplayGrant>, WorldError>;
    fn apply(&mut self, world: &mut World, event: &WorldEvent) -> Result<(), WorldError>;
    fn finish_tick(&mut self, world: &mut World, tick: WorldTime) -> Result<(), WorldError>;
}
pub(in crate::world) enum ReplayGrant {
    Hot(oasis7_wasm_abi::CapabilityGrantV2),
    Paid(oasis7_proto::memory_budget::ReservedValue<oasis7_wasm_abi::CapabilityGrantV2>),
}
impl std::ops::Deref for ReplayGrant {
    type Target = oasis7_wasm_abi::CapabilityGrantV2;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Hot(value) => value,
            Self::Paid(value) => value,
        }
    }
}
struct HotReplayControl;
impl ReplayEventControl for HotReplayControl {
    fn with_original<T, F>(
        &mut self,
        world: &mut World,
        original: &WorldEvent,
        apply: F,
    ) -> Result<T, WorldError>
    where
        F: FnOnce(&mut Self, &mut World, &WorldEvent) -> Result<T, WorldError>,
    {
        apply(self, world, original)
    }
    fn tracking_work(&mut self, _: u64, _: u64) -> Result<(), WorldError> {
        Ok(())
    }
    fn tracking_reserve(
        &mut self,
        _: usize,
    ) -> Result<Option<oasis7_proto::memory_budget::MemoryReservation>, WorldError> {
        Ok(None)
    }
    fn compare_context(
        &mut self,
        _: &CapabilityInvocationContext,
        _: &WorldEvent,
        _: Option<&oasis7_wasm_abi::CapabilityGrantV2>,
    ) -> Result<(), WorldError> {
        Ok(())
    }
    fn before_event(&mut self, _: &World, _: &WorldEvent) -> Result<(), WorldError> {
        Ok(())
    }
    fn context_completed(
        &mut self,
        world: &World,
        context: &CapabilityInvocationContext,
    ) -> Result<bool, WorldError> {
        Ok(world.capability_context_has_durable_completion(context))
    }
    fn effect_grant(
        &mut self,
        world: &World,
        cap_ref: &str,
    ) -> Result<Option<ReplayGrant>, WorldError> {
        Ok(world
            .capability_grants_v2
            .get(cap_ref)
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .map(ReplayGrant::Hot))
    }
    fn apply(&mut self, world: &mut World, event: &WorldEvent) -> Result<(), WorldError> {
        world.apply_event_body_at(&event.body, event.time, Some(event.id))
    }
    fn finish_tick(&mut self, world: &mut World, tick: WorldTime) -> Result<(), WorldError> {
        world.record_tick_consensus_for_tick(tick)
    }
}

impl World {
    pub(crate) fn replay_from_inner(&mut self, start_index: usize) -> Result<(), WorldError> {
        let start_index = start_index.min(self.journal.events.len());
        let events: Vec<WorldEvent> = self.journal.events[start_index..].to_vec();
        self.replay_original_events(&events, &mut HotReplayControl)
    }

    pub(in crate::world) fn replay_original_events<T: ReplayEventControl>(
        &mut self,
        events: &[WorldEvent],
        control: &mut T,
    ) -> Result<(), WorldError> {
        let mut tracking = Tracking::default();
        let mut replaying_tick: Option<WorldTime> = None;
        let mut previous_event_time = self.state.time;
        // A stale snapshot can contain historical receipts and more than one
        // pending invocation context.  Recovery must not use either of those
        // facts as a global gate: a state update for one nonce needs its own
        // command commit, even when another nonce already has a receipt or a
        // commit in the same journal tail.  Keep the identity pair rather than
        // the hashed map key so this also covers legacy grant-id map entries.
        tracking::iteration(self.capability_invocation_contexts.len(), control)?;
        for context in self.capability_invocation_contexts.values() {
            control.tracking_work(1, 0)?;
            if !control.context_completed(self, context)? {
                let identity =
                    tracking.identity(&context.grant_id, &context.response_nonce, control)?;
                tracking.pending.insert(identity, control)?;
            }
        }
        for original in events {
            control.with_original(self, original, |control, world, event| {
                control.before_event(world, event)?;
                if event.time < previous_event_time {
                    return Err(WorldError::ResourceBalanceInvalid {
                        reason: format!(
                            "journal event time {} cannot precede prior event time {}",
                            event.time, previous_event_time
                        ),
                    });
                }
                if let Some(tick) = replaying_tick
                    && event.time != tick
                {
                    control.finish_tick(world, tick)?;
                }
                tracking.action(world, event, control)?;
                match &event.body {
                    WorldEventBody::PolicyDecisionRecorded(record) => {
                        tracking.intent(world, record.intent_id.as_str(), control)?;
                    }
                    WorldEventBody::ModuleStateUpdated(update) => {
                        // ModuleStateUpdated is also emitted by ordinary module
                        // ticks and commands.  Only a state update carrying the
                        // trace and resolved state key (instance_id for
                        // module_instance targets, or module_id / sole instance_id
                        // for world targets) of a pending trusted invocation
                        // context indicates a capability command that may have
                        // crashed before its CommandCommitted journal event.
                        tracking::iteration(world.capability_invocation_contexts.len(), control)?;
                        for context in world.capability_invocation_contexts.values() {
                            control.compare_context(context, event, None)?;
                            let identity = tracking.identity(
                                &context.grant_id,
                                &context.response_nonce,
                                control,
                            )?;
                            if !tracking.pending.contains(&identity, control)? {
                                continue;
                            }
                            let key_matches = if context.audience.target_kind == "module_instance" {
                                context.audience.target_id.as_deref()
                                    == Some(update.module_id.as_str())
                            } else if context.module_id == update.module_id {
                                true
                            } else {
                                let count = world.state.module_instances.len();
                                let height =
                                    (usize::BITS - count.max(1).leading_zeros()) as u64 + 1;
                                let visits = height.saturating_mul(11).saturating_add(1);
                                let bytes = height
                                    .saturating_mul(11)
                                    .saturating_mul(update.module_id.len() as u64)
                                    .saturating_add(update.module_id.len() as u64)
                                    .saturating_add(context.module_id.len() as u64);
                                control.tracking_work(visits, bytes)?;
                                world
                                    .state
                                    .module_instances
                                    .get(&update.module_id)
                                    .is_some_and(|instance| instance.module_id == context.module_id)
                            };
                            if key_matches
                                && trace_matches(
                                    &update.trace_id,
                                    &context.response_nonce,
                                    control,
                                )?
                            {
                                tracking.activity.insert(identity, control)?;
                                break;
                            }
                        }
                    }
                    WorldEventBody::ModuleRuntimeCharged(charge) => {
                        // Trusted commands charge runtime resources before their
                        // output events.  Treat that charge as command activity
                        // so an effect-only or emit-only tail cannot be replayed
                        // without the following CommandCommitted event.
                        tracking::iteration(world.capability_invocation_contexts.len(), control)?;
                        for context in world.capability_invocation_contexts.values() {
                            control.compare_context(context, event, None)?;
                            let identity = tracking.identity(
                                &context.grant_id,
                                &context.response_nonce,
                                control,
                            )?;
                            if tracking.pending.contains(&identity, control)?
                                && context.module_id == charge.module_id
                                && trace_matches(
                                    &charge.trace_id,
                                    &context.response_nonce,
                                    control,
                                )?
                            {
                                tracking.activity.insert(identity, control)?;
                                break;
                            }
                        }
                    }
                    WorldEventBody::EffectQueued(intent) => {
                        tracking.intent(world, intent.intent_id.as_str(), control)?;
                        // EffectIntent does not carry the command nonce, so use
                        // the durable v2 effect grant and its audience/subject
                        // binding to distinguish a trusted command effect from a
                        // legacy or unrelated module effect.  This covers hosts
                        // without an artifact owner (and therefore without a
                        // ModuleRuntimeCharged event).
                        if let crate::EffectOrigin::Module { module_id } = &intent.origin
                            && let Some(effect_grant) =
                                control.effect_grant(world, &intent.cap_ref)?
                        {
                            tracking::iteration(
                                world.capability_invocation_contexts.len(),
                                control,
                            )?;
                            for context in world.capability_invocation_contexts.values() {
                                control.compare_context(context, event, Some(&effect_grant))?;
                                let identity = tracking.identity(
                                    &context.grant_id,
                                    &context.response_nonce,
                                    control,
                                )?;
                                if tracking.pending.contains(&identity, control)?
                                    && module_id == &context.module_id
                                    && effect_grant.scope.object_kind == "effect"
                                    && effect_grant.scope.module_id == context.module_id
                                    && effect_grant.subject == context.subject
                                    && effect_grant.audience == context.audience
                                {
                                    tracking.activity.insert(identity, control)?;
                                    break;
                                }
                            }
                        }
                    }
                    WorldEventBody::ModuleEmitted(emitted) => {
                        // ModuleEmitted carries the same host-bound trusted trace
                        // as state updates.  It is therefore independently
                        // sufficient to identify a command tail that still needs
                        // its durable authorization commit.
                        tracking::iteration(world.capability_invocation_contexts.len(), control)?;
                        for context in world.capability_invocation_contexts.values() {
                            control.compare_context(context, event, None)?;
                            let identity = tracking.identity(
                                &context.grant_id,
                                &context.response_nonce,
                                control,
                            )?;
                            if tracking.pending.contains(&identity, control)?
                                && context.module_id == emitted.module_id
                                && trace_matches(
                                    &emitted.trace_id,
                                    &context.response_nonce,
                                    control,
                                )?
                            {
                                tracking.activity.insert(identity, control)?;
                                break;
                            }
                        }
                    }
                    WorldEventBody::CapabilityAuthorization(
                        crate::CapabilityAuthorizationEvent::CommandCommitted {
                            grant,
                            receipt,
                            ..
                        },
                    ) => {
                        if let Some(response_nonce) = receipt.response_nonce.as_deref() {
                            let identity =
                                tracking.identity(&grant.grant_id, response_nonce, control)?;
                            if tracking.pending.contains(&identity, control)? {
                                tracking.commits.insert(identity, control)?;
                            }
                        }
                    }
                    WorldEventBody::CapabilityAuthorization(
                        crate::CapabilityAuthorizationEvent::InvocationContextInstalled {
                            context,
                            ..
                        },
                    ) => {
                        // A snapshot may precede the context-install event itself.
                        // Include that context once its durable installation is
                        // replayed so a later state update cannot bypass the
                        // per-context crash-window check.
                        let identity = tracking.identity(
                            &context.grant_id,
                            &context.response_nonce,
                            control,
                        )?;
                        if !control.context_completed(world, context)? {
                            tracking.pending.insert(identity, control)?;
                        }
                    }
                    _ => {}
                }
                control.apply(world, event)?;
                world.state.time = event.time;
                let (expected_event_id, next_event_id, next_event_id_era) =
                    Self::preview_next_event_id(world.next_event_id, world.next_event_id_era);
                if expected_event_id == event.id {
                    world.next_event_id = next_event_id;
                    world.next_event_id_era = next_event_id_era;
                } else {
                    // Legacy snapshots did not persist enough allocator context
                    // to prove the first event in a tail.  Preserve the old
                    // monotonic recovery fallback, while still advancing the era
                    // when a replayed event is the rolling maximum.
                    world.next_event_id = event.id.saturating_add(1).max(1);
                    if event.id == u64::MAX {
                        world.next_event_id_era = world.next_event_id_era.saturating_add(1);
                    }
                }
                replaying_tick = Some(event.time);
                previous_event_time = event.time;
                Ok(())
            })?;
        }
        if let Some(tick) = replaying_tick {
            control.finish_tick(self, tick)?;
        }
        if tracking.unfinished(control)? {
            return Err(WorldError::JournalMismatch);
        }
        Ok(())
    }
}

/// Borrowed JSON operands of the original completion predicate. This is DATA,
/// not a commitment, authorization verdict, or authority to install anything.
pub(in crate::world) struct CompletionJson<'a> {
    pub(in crate::world) subject: &'a serde_json::Value,
    pub(in crate::world) presenter: &'a serde_json::Value,
    pub(in crate::world) audience: &'a serde_json::Value,
}
pub(in crate::world) fn capability_context_completion_matches(
    context: &CapabilityInvocationContext,
    nonce_record: &CapabilityAuthorizationNonceRecord,
    receipt: &CapabilityAuthorizationAuditReceipt,
    nonce_key: &str,
    json: CompletionJson<'_>,
) -> bool {
    receipt.decision == "accepted"
        && receipt.grant_id.as_deref() == Some(context.grant_id.as_str())
        && receipt.response_nonce.as_deref() == Some(context.response_nonce.as_str())
        && receipt.authorization_nonce_key_hash.as_deref() == Some(nonce_key)
        && receipt.subject == *json.subject
        && receipt.presenter.as_ref() == Some(json.presenter)
        && receipt.audience == *json.audience
        && receipt.catalog_snapshot_id.as_deref() == Some(context.catalog_snapshot_id.as_str())
        && receipt.module_id.as_deref() == Some(context.module_id.as_str())
        && receipt.module_version.as_deref() == Some(context.module_version.as_str())
        && nonce_record.request_hash == receipt.canonical_request_hash
        && nonce_record.outcome_hash == receipt.canonical_result_hash
}
