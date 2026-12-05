use super::super::{
    EffectIntent, PolicyDecisionRecord, TickConsensusRecord, WorldError, WorldEvent,
    WorldEventBody, WorldEventId,
};
use super::World;
use super::control_prepare::{HotControlProjection, PreparedControlDelta};
use super::transition::RootInstallContext;
use std::collections::BTreeSet;

struct PreparedNoStateEventBatch {
    events: Vec<WorldEvent>,
    next_event_id: WorldEventId,
    next_event_id_era: u64,
    journal_events: Vec<WorldEvent>,
    journal_events_evicted: u64,
    consensus_record: TickConsensusRecord,
    consensus_records: Vec<TickConsensusRecord>,
    consensus_replace: Option<usize>,
}

impl World {
    /// Reconcile the intent allocator while replaying an effect tail.  Both
    /// the policy audit and queue event carry the same intent id, so the
    /// numeric sequence is de-duplicated before advancing the rolling
    /// allocator.  When the max value is replayed, the shared preview helper
    /// advances the era exactly as live allocation does.
    pub(super) fn reconcile_replayed_intent_allocator(
        &mut self,
        intent_id: &str,
        seen_sequences: &mut BTreeSet<u64>,
    ) {
        self.reconcile_replayed_intent_allocator_with(intent_id, &mut |id| {
            Ok(seen_sequences.insert(id))
        })
        .expect("Hot seen insertion is infallible");
    }
    pub(super) fn reconcile_replayed_intent_allocator_with(
        &mut self,
        intent_id: &str,
        seen_sequences: &mut impl FnMut(u64) -> Result<bool, WorldError>,
    ) -> Result<(), WorldError> {
        let Some(raw_sequence) = intent_id.strip_prefix("intent-") else {
            return Ok(());
        };
        let Ok(sequence) = raw_sequence.parse::<u64>() else {
            return Ok(());
        };
        if !seen_sequences(sequence)? {
            return Ok(());
        }
        let (allocated, next_intent_id, next_intent_id_era) =
            Self::preview_next_intent_seq(self.next_intent_id, self.next_intent_id_era);
        if sequence != allocated {
            return Ok(());
        }
        self.next_intent_id = next_intent_id;
        self.next_intent_id_era = next_intent_id_era;
        Ok(())
    }

    /// Atomically publish the public effect audit and queue transition.
    ///
    /// Effect emission has one additional allocator and one bounded queue
    /// beside the normal event publication state. Preparing those values
    /// together with both events ensures a queue-full or late publication
    /// failure cannot leave a policy audit, intent id, journal, consensus
    /// record, or eviction counter partially committed.
    pub(super) fn append_effect_publication_atomically(
        &mut self,
        policy_record: PolicyDecisionRecord,
        intent: EffectIntent,
    ) -> Result<WorldEventId, WorldError> {
        if !policy_record.decision.is_allowed() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "effect publication requires an allowed policy decision".to_string(),
            });
        }
        let expected_record =
            PolicyDecisionRecord::from_intent(&intent, policy_record.decision.clone());
        if policy_record != expected_record {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "effect policy record does not match intent".to_string(),
            });
        }
        let (allocated_intent_seq, next_intent_id, next_intent_id_era) =
            Self::preview_next_intent_seq(self.next_intent_id, self.next_intent_id_era);
        let expected_intent_id = format!("intent-{allocated_intent_seq}");
        if intent.intent_id != expected_intent_id
            || policy_record.intent_id != expected_intent_id
            || intent.birth_era != self.effect_birth_era_for(self.next_intent_id_era)
        {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "effect intent sequence does not match the world allocator".to_string(),
            });
        }

        let control = self.prepare_pending_effect_queue(intent.clone())?;
        let prepared = self.prepare_no_state_event_batch(vec![
            WorldEventBody::PolicyDecisionRecorded(policy_record),
            WorldEventBody::EffectQueued(intent),
        ])?;
        if self.take_fail_next_append_after_publication_prepare_for_test() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "injected append_event failure after publication preparation".to_string(),
            });
        }

        let effect_event_id = prepared
            .events
            .last()
            .map(|event| event.id)
            .expect("effect publication batch contains policy and effect events");
        self.install_prepared_no_state_event_batch(prepared);
        self.next_intent_id = next_intent_id;
        self.next_intent_id_era = next_intent_id_era;
        RootInstallContext::new(self).install_control(control);
        Ok(effect_event_id)
    }

    /// Commit the sole policy disposition for a deterministic policy deny.
    /// The intent allocator advances with the audit record, while no queue
    /// entry is installed. Capability preflight never reaches this seam.
    pub(super) fn append_effect_policy_decision_atomically(
        &mut self,
        policy_record: PolicyDecisionRecord,
    ) -> Result<WorldEventId, WorldError> {
        if policy_record.decision.is_allowed() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "policy disposition publication requires a deny decision".to_string(),
            });
        }
        let (allocated_intent_seq, next_intent_id, next_intent_id_era) =
            Self::preview_next_intent_seq(self.next_intent_id, self.next_intent_id_era);
        let expected_intent_id = format!("intent-{allocated_intent_seq}");
        if policy_record.intent_id != expected_intent_id {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "policy decision sequence does not match the world allocator".to_string(),
            });
        }
        let prepared =
            self.prepare_no_state_event_batch(vec![WorldEventBody::PolicyDecisionRecorded(
                policy_record,
            )])?;
        if self.take_fail_next_append_after_publication_prepare_for_test() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "injected append_event failure after publication preparation".to_string(),
            });
        }

        let event_id = prepared
            .events
            .first()
            .map(|event| event.id)
            .expect("policy disposition batch contains one event");
        self.install_prepared_no_state_event_batch(prepared);
        self.next_intent_id = next_intent_id;
        self.next_intent_id_era = next_intent_id_era;
        Ok(event_id)
    }

    pub(super) fn prepare_pending_effect_queue(
        &self,
        intent: EffectIntent,
    ) -> Result<PreparedControlDelta, WorldError> {
        let mut control = HotControlProjection::new(self);
        control.push_effect(intent)?;
        Ok(control.finish())
    }

    fn prepare_no_state_event_batch(
        &self,
        bodies: Vec<WorldEventBody>,
    ) -> Result<PreparedNoStateEventBatch, WorldError> {
        if bodies.is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "prepared event batch cannot be empty".to_string(),
            });
        }
        let mut events = Vec::with_capacity(bodies.len());
        let mut next_event_id = self.next_event_id;
        let mut next_event_id_era = self.next_event_id_era;
        for body in bodies {
            if !matches!(
                body,
                WorldEventBody::PolicyDecisionRecorded(_) | WorldEventBody::EffectQueued(_)
            ) {
                return Err(WorldError::ResourceBalanceInvalid {
                    reason: "prepared effect event batch contains an unsupported body".to_string(),
                });
            }
            let (event_id, next_id, next_era) =
                Self::preview_next_event_id(next_event_id, next_event_id_era);
            events.push(WorldEvent {
                id: event_id,
                time: self.state.time,
                caused_by: None,
                body,
            });
            next_event_id = next_id;
            next_event_id_era = next_era;
        }

        let max_len = self.runtime_memory_limits.max_journal_events.max(1);
        let total = self.journal.events.len() + events.len();
        let overflow = total.saturating_sub(max_len);
        let prefix = self
            .journal
            .events
            .iter()
            .chain(events.iter())
            .skip(overflow);
        let tick_events = prefix.filter(|event| event.time == self.state.time);
        let state_root = self.current_state_root_hash()?;
        let source = self
            .validate_tick_consensus_source_node(self.tick_consensus_authority_source.as_str())?;
        let consensus_record = self.build_tick_consensus_record_from_event_refs(
            super::tick_consensus::EventTickBlockInputs {
                tick: self.state.time,
                source_node_id: &source,
                submission_role: crate::TickConsensusSubmissionRole::Authority,
                committed_context: None,
                state_root: state_root.clone(),
            },
            tick_events.clone(),
            None,
            &mut |_, _| Ok(()),
        )?;
        self.validate_tick_consensus_candidate_for_event_refs(
            &consensus_record,
            tick_events,
            &state_root,
            None,
            &mut |_, _| Ok(()),
        )?;
        let consensus_replace = self
            .tick_consensus_records
            .iter()
            .position(|r| r.block.header.tick == self.state.time);
        let consensus_records = Vec::with_capacity(
            self.tick_consensus_records.len() + usize::from(consensus_replace.is_none()),
        );
        let journal_events = Vec::with_capacity(total.min(max_len));

        Ok(PreparedNoStateEventBatch {
            events,
            next_event_id,
            next_event_id_era,
            journal_events,
            journal_events_evicted: overflow as u64,
            consensus_record,
            consensus_records,
            consensus_replace,
        })
    }

    fn install_prepared_no_state_event_batch(&mut self, mut prepared: PreparedNoStateEventBatch) {
        // The public Hot call holds the exclusive World borrow throughout
        // prepare/install. Candidate validation and all capacity growth precede
        // the injected late failure; installation only moves existing values.
        let mut candidate = Some(prepared.consensus_record);
        for (i, record) in std::mem::take(&mut self.tick_consensus_records)
            .into_iter()
            .enumerate()
        {
            if prepared.consensus_replace == Some(i) {
                prepared
                    .consensus_records
                    .push(candidate.take().expect("prepared TC"));
            } else {
                prepared.consensus_records.push(record);
            }
        }
        if let Some(candidate) = candidate {
            prepared.consensus_records.push(candidate);
        }
        self.tick_consensus_records = prepared.consensus_records;
        let overflow = prepared.journal_events_evicted as usize;
        let old_len = self.journal.events.len();
        for (i, event) in std::mem::take(&mut self.journal.events)
            .into_iter()
            .enumerate()
        {
            if i >= overflow {
                prepared.journal_events.push(event);
            }
        }
        for (i, event) in prepared.events.into_iter().enumerate() {
            if old_len + i >= overflow {
                prepared.journal_events.push(event);
            }
        }
        self.next_event_id = prepared.next_event_id;
        self.next_event_id_era = prepared.next_event_id_era;
        self.journal.events = prepared.journal_events;
        self.runtime_backpressure_stats.journal_events_evicted = self
            .runtime_backpressure_stats
            .journal_events_evicted
            .saturating_add(prepared.journal_events_evicted);
    }
}
