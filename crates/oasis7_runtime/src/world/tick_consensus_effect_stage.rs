//! Shared borrowed-event TC preparation. The caller owns event lifetime/admission.
use super::*;
use std::mem::size_of;
/// Borrowed current facts only. Absence requiring an archive query is explicit,
/// never inferred from an obsolete qualified-parent clock.
pub(in crate::world) struct EventTickContext<'a> {
    parent_hash: &'a str,
    height: u64,
    immutable: Option<&'a TickConsensusRecord>,
}

/// Existing block facts: borrowed source/commit context and the already-owned
/// state-root output. Grouping does not create an authority or a new builder.
pub(in crate::world) struct EventTickBlockInputs<'a> {
    pub(in crate::world) tick: WorldTime,
    pub(in crate::world) source_node_id: &'a str,
    pub(in crate::world) submission_role: TickConsensusSubmissionRole,
    pub(in crate::world) committed_context: Option<&'a RuntimeCommittedTickContext>,
    pub(in crate::world) state_root: String,
}

impl World {
    pub(in crate::world) fn build_tick_consensus_record_from_event_refs<'a>(
        &self,
        inputs: EventTickBlockInputs<'_>,
        tick_events: impl Iterator<Item = &'a WorldEvent> + Clone,
        context: Option<&EventTickContext<'_>>,
        work: &mut dyn FnMut(u64, u64) -> Result<(), WorldError>,
    ) -> Result<TickConsensusRecord, WorldError> {
        let EventTickBlockInputs {
            tick,
            source_node_id,
            submission_role,
            committed_context,
            state_root,
        } = inputs;
        charge_events(tick_events.clone(), work)?;
        let ordered_event_ids: Vec<WorldEventId> =
            tick_events.clone().map(|event| event.id).collect();
        let ordered_action_ids = action_ids(tick_events.clone(), work)?;
        let events_hash = hash_refs(tick_events.clone(), work)?;
        let parent_hash = match context {
            Some(c) => c.parent_hash.to_owned(),
            None => self.parent_hash_for_tick(tick)?,
        };
        work(3, state_root.len() as u64 * 3)?;
        let executor_version = env!("CARGO_PKG_VERSION").to_string();
        let seed_bytes = parent_hash
            .len()
            .checked_add(20 + "tick-rand:v1||".len())
            .ok_or(WorldError::SignatureKeyInvalid)?;
        work(1 + (seed_bytes as u64).div_ceil(64), seed_bytes as u64)?;
        let randomness_seed = Self::derive_tick_randomness_seed(parent_hash.as_str(), tick);
        let consensus_height = match context {
            Some(c) => c.height,
            None => self.consensus_height_for_tick(tick)?,
        };
        let header = TickBlockHeader {
            schema_version: committed_context
                .map(|_| TICK_BLOCK_HEADER_SCHEMA_V2)
                .unwrap_or(TICK_BLOCK_HEADER_SCHEMA_V1),
            epoch: tick / TICK_CONSENSUS_EPOCH_LEN,
            tick,
            parent_hash,
            events_hash: events_hash.clone(),
            state_root: state_root.clone(),
            executor_version,
            randomness_seed,
            chain_height: committed_context.map(|context| context.height),
            chain_slot: committed_context.map(|context| context.slot),
            chain_epoch: committed_context.map(|context| context.epoch),
            node_block_hash: committed_context.and_then(|context| {
                let node_block_hash = context.node_block_hash.trim();
                (!node_block_hash.is_empty()).then(|| node_block_hash.to_string())
            }),
            action_root: committed_context.map(|context| context.action_root.clone()),
            committed_at_unix_ms: committed_context.map(|context| context.committed_at_unix_ms),
        };
        let execution_digest = TickExecutionDigest {
            action_batch_hash: committed_context
                .map(|context| Ok(context.action_root.clone()))
                .unwrap_or_else(|| hash_value(&ordered_action_ids, work))?,
            domain_events_hash: hash_refs(
                tick_events
                    .clone()
                    .filter(|e| matches!(e.body, WorldEventBody::Domain(_))),
                work,
            )?,
            state_projection_hash: state_root,
        };
        let block = TickBlock {
            header,
            ordered_action_ids,
            ordered_event_ids: ordered_event_ids.clone(),
            event_count: ordered_event_ids.len() as u32,
            execution_digest,
        };
        charge_block(&block, work)?;
        let block_hash = block.block_hash();
        work(8, source_node_id.len() as u64 + 256)?;
        let mut signatures = BTreeMap::new();
        signatures.insert(
            source_node_id.to_string(),
            format!(
                "{}{}",
                TICK_CERT_SIGNATURE_PREFIX,
                sha256_hex(format!("tickcert:v1|{}|{}", source_node_id, block_hash).as_bytes())
            ),
        );
        let candidate = TickConsensusRecord {
            block,
            certificate: TickCertificate {
                block_hash,
                consensus_height,
                threshold: 1,
                authority_source: source_node_id.to_string(),
                submission_role,
                signatures,
            },
        };
        validate_immutable(self, &candidate, context)?;
        Ok(candidate)
    }

    pub(in crate::world) fn validate_tick_consensus_candidate_for_event_refs<'a>(
        &self,
        candidate: &TickConsensusRecord,
        prepared_tick_events: impl Iterator<Item = &'a WorldEvent> + Clone,
        prepared_state_root: &str,
        context: Option<&EventTickContext<'_>>,
        work: &mut dyn FnMut(u64, u64) -> Result<(), WorldError>,
    ) -> Result<(), WorldError> {
        validate_immutable(self, candidate, context)?;
        // This candidate is an internal, authority-only publication assembled
        // from the validated configured authority source.  It is never an
        // externally submitted candidate, so a failed check aborts the
        // prepared transaction instead of emitting the mutable rejection
        // audit used by the propagation/submission path.  The source, role,
        // signature, prepared journal, and projected root are all checked
        // before the first canonical install below.
        charge_source_lookup(self, &candidate.certificate.authority_source, work)?;
        charge_lookup(
            candidate.certificate.signatures.len(),
            candidate.certificate.authority_source.len(),
            work,
        )?;
        self.validate_tick_consensus_record_metadata(candidate)?;
        let source = candidate.certificate.authority_source.trim();
        if candidate.certificate.submission_role == TickConsensusSubmissionRole::Authority
            && source != self.tick_consensus_authority_source
        {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "authority submission source mismatch: expected={} found={source}",
                    self.tick_consensus_authority_source
                ),
            });
        }

        charge_events(prepared_tick_events.clone(), work)?;
        let expected_event_ids: Vec<WorldEventId> =
            prepared_tick_events.clone().map(|event| event.id).collect();
        if candidate.block.ordered_event_ids != expected_event_ids {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "prepared tick event ids mismatch tick={}",
                    candidate.block.header.tick
                ),
            });
        }
        let expected_action_ids = action_ids(prepared_tick_events.clone(), work)?;
        if candidate.block.ordered_action_ids != expected_action_ids {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "prepared tick action ids mismatch tick={}",
                    candidate.block.header.tick
                ),
            });
        }
        let expected_action_batch_hash = hash_value(&expected_action_ids, work)?;
        if candidate.block.execution_digest.action_batch_hash != expected_action_batch_hash {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "prepared tick action batch hash mismatch tick={}",
                    candidate.block.header.tick
                ),
            });
        }
        let expected_events_hash = hash_refs(prepared_tick_events.clone(), work)?;
        if candidate.block.header.events_hash != expected_events_hash {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "prepared tick events hash mismatch tick={}",
                    candidate.block.header.tick
                ),
            });
        }
        work(
            2,
            (prepared_state_root.len() as u64)
                .checked_mul(2)
                .ok_or(WorldError::SignatureKeyInvalid)?,
        )?;
        if candidate.block.header.state_root != prepared_state_root
            || candidate.block.execution_digest.state_projection_hash != prepared_state_root
        {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "prepared tick state root mismatch tick={}",
                    candidate.block.header.tick
                ),
            });
        }
        let expected_domain_events_hash = hash_refs(
            prepared_tick_events
                .clone()
                .filter(|e| matches!(e.body, WorldEventBody::Domain(_))),
            work,
        )?;
        if candidate.block.execution_digest.domain_events_hash != expected_domain_events_hash {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "prepared tick domain events hash mismatch tick={}",
                    candidate.block.header.tick
                ),
            });
        }
        charge_block(&candidate.block, work)?;
        if candidate.block.event_count != expected_event_ids.len() as u32
            || candidate.certificate.block_hash != candidate.block.block_hash()
        {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "prepared tick block integrity mismatch tick={}",
                    candidate.block.header.tick
                ),
            });
        }

        if candidate.certificate.consensus_height <= self.formal_archived_tick_consensus_count {
            return Err(WorldError::DistributedValidationFailed {
                reason: "cannot submit an archived Tick slot".into(),
            });
        }
        work(self.tick_consensus_records.len() as u64, 0)?;
        let Some(existing) = self
            .tick_consensus_records
            .iter()
            .find(|record| record.block.header.tick == candidate.block.header.tick)
        else {
            return Ok(());
        };
        if existing.certificate.submission_role == TickConsensusSubmissionRole::Authority {
            if candidate.certificate.submission_role != TickConsensusSubmissionRole::Authority {
                return Err(WorldError::DistributedValidationFailed {
                    reason: format!(
                        "non-authoritative submission rejected at tick {} because authoritative commitment already exists",
                        candidate.block.header.tick
                    ),
                });
            }
            if existing.certificate.authority_source != candidate.certificate.authority_source {
                return Err(WorldError::DistributedValidationFailed {
                    reason: format!(
                        "conflicting authority sources at tick {}: existing={} attempted={}",
                        candidate.block.header.tick,
                        existing.certificate.authority_source,
                        candidate.certificate.authority_source
                    ),
                });
            }
        } else if candidate.certificate.submission_role == TickConsensusSubmissionRole::Propagation
            && existing.certificate.authority_source != candidate.certificate.authority_source
            && existing.certificate.block_hash != candidate.certificate.block_hash
        {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "propagation conflict at tick {} requires authoritative adjudication",
                    candidate.block.header.tick
                ),
            });
        }
        Ok(())
    }
}
fn action_ids<'a>(
    events: impl Iterator<Item = &'a WorldEvent>,
    work: &mut dyn FnMut(u64, u64) -> Result<(), WorldError>,
) -> Result<Vec<u64>, WorldError> {
    let mut seen = BTreeSet::new();
    let mut ordered = Vec::new();
    for event in events {
        work(1, 0)?;
        if let Some(CausedBy::Action(id)) = event.caused_by {
            charge_lookup(seen.len(), size_of::<u64>(), work)?;
            if seen.insert(id) {
                ordered.push(id);
            }
        }
    }
    Ok(ordered)
}

fn hash_refs<'a>(
    events: impl Iterator<Item = &'a WorldEvent> + Clone,
    work: &mut dyn FnMut(u64, u64) -> Result<(), WorldError>,
) -> Result<String, WorldError> {
    struct Events<I>(I);
    impl<'a, I: Iterator<Item = &'a WorldEvent> + Clone> Serialize for Events<I> {
        fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.collect_seq(self.0.clone().map(|e| TickEventHashInput {
                id: e.id,
                caused_by: &e.caused_by,
                body: &e.body,
            }))
        }
    }
    let events = Events(events);
    // Admit borrowed source traversal before JSON searches strings for escapes.
    // Only a typed serializer rejection falls through to its original diagnostic.
    let _walk_complete = oasis7_client_api::world_service_correlation::prepay_json_source_scan_v1(
        &events,
        &mut |visits, bytes| work(visits, bytes),
    )?;
    match oasis7_world_state::util::hash_json_with_work_v1(&events, work) {
        Ok(hash) => Ok(hash),
        Err(oasis7_world_state::util::JsonHashWorkErrorV1::Work(e)) => Err(e),
        Err(oasis7_world_state::util::JsonHashWorkErrorV1::Codec(e)) => Err(e.into()),
    }
}

fn charge_events<'a>(
    events: impl Iterator<Item = &'a WorldEvent>,
    work: &mut dyn FnMut(u64, u64) -> Result<(), WorldError>,
) -> Result<(), WorldError> {
    for _ in events {
        work(1, 0)?;
    }
    Ok(())
}
fn charge_block(
    block: &TickBlock,
    work: &mut dyn FnMut(u64, u64) -> Result<(), WorldError>,
) -> Result<(), WorldError> {
    let h = &block.header;
    let bytes = h
        .parent_hash
        .len()
        .checked_add(h.events_hash.len())
        .and_then(|n| n.checked_add(h.state_root.len()))
        .and_then(|n| n.checked_add(h.executor_version.len()))
        .and_then(|n| n.checked_add(h.node_block_hash.as_ref().map_or(0, String::len)))
        .and_then(|n| n.checked_add(h.action_root.as_ref().map_or(0, String::len)))
        // v2 has six <=20-byte integer texts plus fixed delimiters/prefix;
        // v1 is a strict subset of this fixed textual bound.
        .and_then(|n| n.checked_add(256))
        .ok_or_else(|| WorldError::ResourceBalanceInvalid {
            reason: "block text overflow".into(),
        })?;
    work(1 + (bytes as u64).div_ceil(64), bytes as u64)
}
fn hash_value<T: Serialize>(
    value: &T,
    work: &mut dyn FnMut(u64, u64) -> Result<(), WorldError>,
) -> Result<String, WorldError> {
    match oasis7_world_state::util::hash_json_with_work_v1(value, work) {
        Ok(h) => Ok(h),
        Err(oasis7_world_state::util::JsonHashWorkErrorV1::Work(e)) => Err(e),
        Err(oasis7_world_state::util::JsonHashWorkErrorV1::Codec(e)) => Err(e.into()),
    }
}
fn validate_immutable(
    world: &World,
    candidate: &TickConsensusRecord,
    context: Option<&EventTickContext<'_>>,
) -> Result<(), WorldError> {
    if let Some(context) = context {
        if context
            .immutable
            .is_some_and(|original| original != candidate)
        {
            return Err(WorldError::DistributedValidationFailed {
                reason: "cannot rewrite an already qualified Tick".into(),
            });
        }
        Ok(())
    } else {
        world.validate_formal_tick_immutability(candidate)
    }
}
impl World {
    /// Use the exact accepted archive count and its retained hot parent.
    // dark: #8600 supplies this context to the formal Tick producer.
    pub(in crate::world) fn qualify_archived_tick_append(
        &self,
        expected_parent_snapshot: &str,
        tick: WorldTime,
        work: &mut dyn FnMut(u64, u64) -> Result<(), WorldError>,
    ) -> Result<EventTickContext<'_>, WorldError> {
        let missing = || WorldError::DistributedValidationFailed {
            reason: "paid Tick archive parent is unavailable or does not match".into(),
        };
        let parent = self
            .formal_history_reader
            .as_ref()
            .and_then(|attached| attached.parent.as_ref())
            .ok_or_else(missing)?;
        let snapshot = parent.after_snapshot_root();
        work(
            7,
            snapshot
                .len()
                .saturating_add(expected_parent_snapshot.len()) as u64,
        )?;
        work(8, 768)?;
        let (index, _) = self.attached_formal_history().map_err(|_| missing())?;
        let archived = parent.tick_consensus_archived_count();
        let parent_tick = parent.logical_tick().ok_or_else(missing)?;
        if parent.head().is_none()
            || snapshot != expected_parent_snapshot
            || index.root() != parent.root()
            || archived != self.formal_archived_tick_consensus_count
            || parent_tick != self.state.time
            || tick <= parent_tick
        {
            return Err(missing());
        }
        let records = parent.tick_consensus_records();
        let original = records.last().ok_or_else(missing)?;
        let current = self.tick_consensus_records.last().ok_or_else(missing)?;
        let height = archived
            .checked_add(u64::try_from(records.len()).map_err(|_| missing())?)
            .ok_or_else(missing)?;
        let parent_hash = &original.certificate.block_hash;
        let current_hash = &current.certificate.block_hash;
        work(
            6,
            parent_hash.len().saturating_add(current_hash.len()) as u64,
        )?;
        if self.tick_consensus_records.len() != records.len()
            || original.certificate.consensus_height != height
            || current.certificate.consensus_height != height
            || original.block.header.tick > parent_tick
            || current.block.header.tick != original.block.header.tick
            || current_hash != parent_hash
        {
            return Err(missing());
        }
        self.check_paid_tick_certificate(original, work)?;
        Ok(EventTickContext {
            parent_hash,
            height: height.checked_add(1).ok_or_else(missing)?,
            immutable: None,
        })
    }

    fn check_paid_tick_certificate(
        &self,
        record: &TickConsensusRecord,
        work: &mut dyn FnMut(u64, u64) -> Result<(), WorldError>,
    ) -> Result<(), WorldError> {
        charge_block(&record.block, work)?;
        charge_lookup(
            record.certificate.signatures.len(),
            record.certificate.authority_source.len(),
            work,
        )?;
        let bytes = record
            .certificate
            .authority_source
            .len()
            .checked_add(record.certificate.block_hash.len())
            .and_then(|n| n.checked_add(32))
            .ok_or(WorldError::SignatureKeyInvalid)?;
        work(1 + (bytes as u64).div_ceil(64), bytes as u64)?;
        self.validate_tick_consensus_record_integrity(record)
    }

    pub(in crate::world) fn prepare_event_tick_context(
        &self,
        work: &mut dyn FnMut(u64, u64) -> Result<(), WorldError>,
    ) -> Result<EventTickContext<'_>, WorldError> {
        let missing = || WorldError::DistributedValidationFailed {
            reason: "paid archived Tick context is required".into(),
        };
        work(self.tick_consensus_records.len() as u64, 0)?;
        let existing = self
            .tick_consensus_records
            .iter()
            .find(|r| r.block.header.tick == self.state.time);
        let height = if let Some(r) = existing {
            self.check_paid_tick_certificate(r, work)?;
            r.certificate.consensus_height
        } else if self.formal_archived_tick_consensus_count == 0 {
            (self.tick_consensus_records.len() as u64)
                .checked_add(1)
                .ok_or_else(missing)?
        } else {
            let parent = self
                .formal_history_reader
                .as_ref()
                .and_then(|attached| attached.parent.as_ref())
                .ok_or_else(missing)?;
            return self.qualify_archived_tick_append(parent.after_snapshot_root(), tick, work);
        };
        work(self.tick_consensus_records.len() as u64, 0)?;
        let parent_hash = if let Some(r) = self
            .tick_consensus_records
            .iter()
            .rev()
            .find(|r| r.block.header.tick < self.state.time)
        {
            r.certificate.block_hash.as_str()
        } else if self.formal_archived_tick_consensus_count == 0 {
            TICK_CONSENSUS_GENESIS_PARENT_HASH
        } else {
            return Err(missing());
        };
        let immutable = if let Some(parent) = self
            .formal_history_reader
            .as_ref()
            .and_then(|h| h.parent.as_ref())
        {
            if parent.logical_tick().is_some_and(|t| self.state.time <= t) {
                work(parent.tick_consensus_records().len() as u64, 0)?;
                Some(
                    parent
                        .tick_consensus_records()
                        .iter()
                        .find(|r| r.block.header.tick == self.state.time)
                        .ok_or_else(missing)?,
                )
            } else {
                None
            }
        } else {
            None
        };
        Ok(EventTickContext {
            parent_hash,
            height,
            immutable,
        })
    }
}

fn charge_lookup(
    n: usize,
    key_bytes: usize,
    work: &mut dyn FnMut(u64, u64) -> Result<(), WorldError>,
) -> Result<(), WorldError> {
    let levels = n.checked_ilog2().map_or(1, |v| v as usize + 2);
    let visits = levels
        .checked_mul(11)
        .ok_or(WorldError::SignatureKeyInvalid)?;
    let bytes = key_bytes
        .checked_add(1)
        .and_then(|n| n.checked_mul(visits))
        .ok_or(WorldError::SignatureKeyInvalid)?;
    work(visits as u64, bytes as u64)
}
pub(in crate::world) fn charge_source_lookup(
    world: &World,
    source: &str,
    work: &mut dyn FnMut(u64, u64) -> Result<(), WorldError>,
) -> Result<(), WorldError> {
    work(1, source.len() as u64)?;
    charge_lookup(world.state.node_identity_bindings.len(), source.len(), work)
}

impl World {
    pub(in crate::world) fn charge_event_source_lookup(
        &self,
        source: &str,
        work: &mut dyn FnMut(u64, u64) -> Result<(), WorldError>,
    ) -> Result<(), WorldError> {
        charge_source_lookup(self, source, work)
    }
    pub(in crate::world) fn event_tick_text_allocation_bytes(
        &self,
        work: &mut dyn FnMut(u64, u64) -> Result<(), WorldError>,
    ) -> Result<usize, WorldError> {
        let mut largest = 0usize;
        for record in &self.tick_consensus_records {
            work(1, 0)?;
            let h = &record.block.header;
            let mut bytes = 0usize;
            for text in [
                &h.parent_hash,
                &h.events_hash,
                &h.state_root,
                &h.executor_version,
                &record.certificate.authority_source,
                &record.certificate.block_hash,
            ] {
                work(1, 0)?;
                bytes = bytes
                    .checked_add(text.len())
                    .ok_or(WorldError::SignatureKeyInvalid)?;
            }
            for text in [&h.node_block_hash, &h.action_root].into_iter().flatten() {
                work(1, 0)?;
                bytes = bytes
                    .checked_add(text.len())
                    .ok_or(WorldError::SignatureKeyInvalid)?;
            }
            largest = largest.max(bytes);
        }
        // At most one borrowed old header is formatted at a time. A retained
        // candidate parent copy and a RawVec-growing format buffer coexist:
        // one retained copy + up to twice the written bytes, rounded to four.
        // Fixed decimal/hash texts are covered by the separate fixed TC fee.
        largest
            .checked_mul(4)
            .ok_or(WorldError::SignatureKeyInvalid)
    }
}

#[cfg(test)]
mod hash_source_tests {
    use super::*;

    fn event() -> WorldEvent {
        WorldEvent {
            id: 7,
            time: 1,
            caused_by: Some(CausedBy::Action(3)),
            body: WorldEventBody::PolicyDecisionRecorded(crate::PolicyDecisionRecord {
                intent_id: "\n".repeat(128 << 10),
                decision: crate::PolicyDecision::Allow,
                effect_kind: "request".into(),
                cap_ref: "cap".into(),
                origin_kind: crate::OriginKind::System,
            }),
        }
    }

    #[test]
    fn borrowed_tick_hash_source_scan_preserves_original_json_bytes() {
        let event = event();
        let original = [TickEventHashInput {
            id: event.id,
            caused_by: &event.caused_by,
            body: &event.body,
        }];
        let expected = oasis7_world_state::util::hash_json_with_work_v1(&original, &mut |_, _| {
            Ok::<_, WorldError>(())
        })
        .unwrap();
        assert_eq!(
            hash_refs(std::iter::once(&event), &mut |_, _| Ok(())).unwrap(),
            expected
        );
    }

    #[test]
    fn borrowed_tick_hash_source_scan_stops_before_long_escape_output() {
        let event = event();
        let mut hit = false;
        let error = hash_refs(std::iter::once(&event), &mut |_, bytes| {
            assert!(!hit, "JSON output continued after source work rejection");
            if bytes >= 8192 {
                hit = true;
                return Err(WorldError::SignatureKeyInvalid);
            }
            Ok(())
        })
        .unwrap_err();
        assert!(
            hit,
            "long borrowed source was never admitted before escape scanning"
        );
        assert!(matches!(error, WorldError::SignatureKeyInvalid));
    }
}
