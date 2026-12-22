//! One verified control change per journal position. An ordinary capability
//! batch, a raw event append and an unqualified journal tail all fail closed.
//! Only ControlPublisher can install a change. A preview cannot grant access.
use super::{
    BorrowedWorldView, CapabilityAuthorizationBatchDelta, CapabilityAuthorizationEvent,
    CapabilityRevocationState, PreparedStagedCommit, StagedTransition, SynchronousEventTransition,
    TickConsensusRecord, TransitionContext, TransitionReject, World, WorldError, WorldEvent,
    WorldEventBody, WorldEventId, publish_synchronous_event,
};
use crate::service_admission::participant_handover::{
    Preview,
    transaction::{
        ControlJournalPosition, ControlPublication, ControlPublisher, project_one, replay_one,
    },
};
use crate::world::capability_authorization::deny;
use oasis7_world_state::service_admission::participant_control::{
    ControlOutcomeV1, Fingerprint, ParticipantControlV1, proof::ControlProofV1,
    transaction::transaction_digest,
};

#[path = "participant_production_publication.rs"]
mod production;

/// Constructed only after the current World has verified the operation.
pub(super) struct VerifiedChange {
    key: String,
    digest: Fingerprint,
    row: ParticipantControlV1,
}

impl VerifiedChange {
    pub(super) fn matches(&self, events: &[CapabilityAuthorizationEvent]) -> bool {
        matches!(events, [CapabilityAuthorizationEvent::ParticipantControlCommittedV1 {
            account_key, transaction_bytes,
        }] if account_key == &self.key && transaction_digest(transaction_bytes) == self.digest)
    }

    pub(super) fn install(self, state: &mut CapabilityRevocationState) {
        state.participant_controls.insert(self.key, self.row);
    }
}

impl World {
    /// Construct a private journal proposal without reserving its position.
    /// Only the exclusive writer can determine what actually commits.
    pub fn preview_participant_control(
        &self,
        key: &str,
        proof: &ControlProofV1,
    ) -> Result<(Preview, Option<ControlPublication>), WorldError> {
        self.verify_capability_authorization_root()?;
        let (preview, change) = project_one(self, key, proof).map_err(deny)?;
        let Some((transaction_bytes, row)) = change else {
            return Ok((preview, None));
        };
        let digest = transaction_digest(&transaction_bytes);
        let change = VerifiedChange {
            key: key.to_owned(),
            digest,
            row,
        };
        let event = CapabilityAuthorizationEvent::ParticipantControlCommittedV1 {
            account_key: key.to_owned(),
            transaction_bytes,
        };
        let (mut delta, _) = self.prepare_authorization_batch(&[event], Some(change))?;
        let event = delta
            .events
            .pop()
            .ok_or_else(|| deny("missing participant control event"))?;
        let position = ControlJournalPosition {
            era: self.next_event_id_era,
            event_id: event.id,
            tick: event.time,
            previous_root: self.capability_authorization_root.clone(),
            next_root: delta.capability_authorization_root,
            transaction_digest: digest,
        };
        Ok((preview, Some(ControlPublication { event, position })))
    }

    /// Check a prospective replay against the independently authenticated
    /// journal position. This does not install a controller or open recovery.
    pub fn verify_participant_control_event(
        &self,
        event: &WorldEvent,
        expected: &ControlJournalPosition,
    ) -> Result<(), WorldError> {
        Publication { event, expected }.stage(self).map(|_| ())
    }
}

struct Publication<'a> {
    event: &'a WorldEvent,
    expected: &'a ControlJournalPosition,
}

impl Publication<'_> {
    fn stage(
        &self,
        world: &World,
    ) -> Result<(CapabilityAuthorizationBatchDelta, TickConsensusRecord), WorldError> {
        let position = self.expected;
        if self.event.id != position.event_id
            || self.event.time != position.tick
            || self.event.caused_by.is_some()
            || world.state().time != position.tick
            || world.next_event_id_era != position.era
            || world.capability_authorization_root != position.previous_root
        {
            return Err(deny("participant control journal position mismatch"));
        }
        let WorldEventBody::CapabilityAuthorization(
            authorization @ CapabilityAuthorizationEvent::ParticipantControlCommittedV1 {
                account_key,
                transaction_bytes,
            },
        ) = &self.event.body
        else {
            return Err(deny("not a participant control event"));
        };
        world.verify_capability_authorization_root()?;
        let digest = position.transaction_digest;
        let row = replay_one(world, account_key, transaction_bytes, digest).map_err(deny)?;
        let change = VerifiedChange {
            key: account_key.clone(),
            digest,
            row,
        };
        let (delta, consensus) =
            world.prepare_authorization_batch(std::slice::from_ref(authorization), Some(change))?;
        // Compare the whole envelope regenerated at the actual head, not
        // only the embedded transition or caller-provided position.
        if delta.events.as_slice() != std::slice::from_ref(self.event)
            || delta.capability_authorization_root != position.next_root
        {
            return Err(deny("participant control journal projection mismatch"));
        }
        Ok((delta, consensus))
    }
}

impl StagedTransition for Publication<'_> {
    type Delta = CapabilityAuthorizationBatchDelta;

    fn prepare(
        &self,
        view: &BorrowedWorldView<'_>,
        _ctx: &TransitionContext,
    ) -> Result<PreparedStagedCommit<Self::Delta>, TransitionReject> {
        let (delta, consensus) = self.stage(view.world())?;
        Ok(PreparedStagedCommit::new(
            view.base_head().clone(),
            Some(consensus),
            delta,
        ))
    }
}

impl SynchronousEventTransition for Publication<'_> {
    fn prepare_event(
        &self,
        world: &World,
        _ctx: &TransitionContext,
    ) -> Result<(WorldEventId, TickConsensusRecord, Self::Delta), TransitionReject> {
        let (delta, consensus) = self.stage(world)?;
        Ok((delta.last_event_id(), consensus, delta))
    }
}

impl ControlPublisher<'_> {
    /// A retry is authenticated and returns the original outcome without
    /// a fresh event. No success escapes a failed install. A Host must still
    /// wait for its durable commit before releasing a receipt or capability.
    pub fn commit(
        &mut self,
        key: &str,
        proof: &ControlProofV1,
    ) -> Result<(ControlOutcomeV1, Option<ControlPublication>), WorldError> {
        let decision = self.target().preview_participant_control(key, proof)?;
        if let Some(publication) = &decision.1 {
            self.replay(&publication.event, &publication.position)?;
        }
        let outcome = match decision.0 {
            Preview::Proposed(outcome) | Preview::Replayed(outcome) => outcome,
        };
        Ok((outcome, decision.1))
    }

    /// Only for an already authenticated log, at the exact pre-event state.
    /// Live writers use commit, never caller-supplied replay metadata.
    pub fn replay(
        &mut self,
        event: &WorldEvent,
        expected: &ControlJournalPosition,
    ) -> Result<(), WorldError> {
        let world = self.target();
        let context = TransitionContext::new(world.state().time, None);
        publish_synchronous_event(world, &Publication { event, expected }, &context)?;
        Ok(())
    }
}
