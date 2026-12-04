use super::super::state::CommandStateOverlay;
use super::super::util::{hash_json, sha256_hex};
use super::super::{
    BodyOverlay, CausedBy, ProductValidationDeliveryCursor, RuntimeCommittedTickContext,
    TICK_BLOCK_HEADER_SCHEMA_V1, TICK_BLOCK_HEADER_SCHEMA_V2, TickBlock, TickBlockHeader,
    TickCertificate, TickConsensusDriftReport, TickConsensusRecord,
    TickConsensusRejectionAuditEvent, TickConsensusSubmissionRole, TickExecutionDigest, WorldError,
    WorldEvent, WorldEventBody, WorldEventId, WorldStateProjection, WorldTime,
};
use super::World;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[path = "tick_consensus_effect_stage.rs"]
mod effect_stage;
pub(super) use effect_stage::EventTickBlockInputs;
#[path = "tick_consensus_events.rs"]
mod retained_events;

const TICK_CONSENSUS_EPOCH_LEN: u64 = 360;
pub(super) const TICK_CONSENSUS_GENESIS_PARENT_HASH: &str = "genesis";
const TICK_CERT_SIGNATURE_PREFIX: &str = "sha256:";
const MAX_TICK_CONSENSUS_REJECTION_AUDIT_EVENTS: usize = 2_048;

#[derive(Serialize)]
struct TickEventHashInput<'a> {
    id: WorldEventId,
    caused_by: &'a Option<CausedBy>,
    body: &'a WorldEventBody,
}

pub(super) use oasis7_world_state::codec::StateRootProjection;
use oasis7_world_state::codec::state_root_hash;

impl World {
    pub fn latest_tick_consensus_record(&self) -> Option<&TickConsensusRecord> {
        self.tick_consensus_records.last()
    }

    pub fn first_tick_consensus_drift(&self) -> Option<TickConsensusDriftReport> {
        let boundary = match self.formal_tick_consensus_boundary() {
            Ok(boundary) => boundary,
            Err(err) => {
                return Some(TickConsensusDriftReport {
                    tick: self.state.time,
                    reason: format!("{err:?}"),
                });
            }
        };
        let mut expected_parent = boundary
            .as_ref()
            .map(|r| r.certificate.block_hash.clone())
            .unwrap_or_else(|| TICK_CONSENSUS_GENESIS_PARENT_HASH.to_string());
        let Some(mut expected_height) = self.formal_archived_tick_consensus_count.checked_add(1)
        else {
            return Some(TickConsensusDriftReport {
                tick: self.state.time,
                reason: "Tick height overflow".into(),
            });
        };
        for record in &self.tick_consensus_records {
            if let Err(err) = self.validate_tick_consensus_record_metadata(record) {
                return Some(TickConsensusDriftReport {
                    tick: record.block.header.tick,
                    reason: format!("{err:?}"),
                });
            }
            if record.block.header.parent_hash != expected_parent {
                return Some(TickConsensusDriftReport {
                    tick: record.block.header.tick,
                    reason: format!(
                        "tick consensus parent hash mismatch tick={} expected={} found={}",
                        record.block.header.tick, expected_parent, record.block.header.parent_hash
                    ),
                });
            }
            if record.certificate.consensus_height != expected_height {
                return Some(TickConsensusDriftReport {
                    tick: record.block.header.tick,
                    reason: format!(
                        "tick consensus height mismatch tick={} expected={} found={}",
                        record.block.header.tick,
                        expected_height,
                        record.certificate.consensus_height
                    ),
                });
            }
            let block_hash = record.block.block_hash();
            if record.certificate.block_hash != block_hash {
                return Some(TickConsensusDriftReport {
                    tick: record.block.header.tick,
                    reason: format!(
                        "tick consensus block hash mismatch tick={} expected={} found={}",
                        record.block.header.tick, block_hash, record.certificate.block_hash
                    ),
                });
            }
            let events_hash = match self.hash_tick_events_from_ids(
                record.block.header.tick,
                &record.block.ordered_event_ids,
            ) {
                Ok(value) => value,
                Err(err) => {
                    return Some(TickConsensusDriftReport {
                        tick: record.block.header.tick,
                        reason: format!("{err:?}"),
                    });
                }
            };
            if events_hash != record.block.header.events_hash {
                return Some(TickConsensusDriftReport {
                    tick: record.block.header.tick,
                    reason: format!(
                        "tick events hash mismatch tick={} expected={} found={}",
                        record.block.header.tick, events_hash, record.block.header.events_hash
                    ),
                });
            }
            expected_parent = record.certificate.block_hash.clone();
            expected_height = expected_height.saturating_add(1);
        }
        if let Some(record) = self.tick_consensus_records.last() {
            let current_state_root = match self.current_state_root_hash() {
                Ok(value) => value,
                Err(err) => {
                    return Some(TickConsensusDriftReport {
                        tick: record.block.header.tick,
                        reason: format!("{err:?}"),
                    });
                }
            };
            if record.block.header.state_root != current_state_root {
                return Some(TickConsensusDriftReport {
                    tick: record.block.header.tick,
                    reason: format!(
                        "latest state root mismatch tick={} expected={} found={}",
                        record.block.header.tick,
                        current_state_root,
                        record.block.header.state_root
                    ),
                });
            }
        }
        None
    }

    pub fn set_tick_consensus_authority_source(
        &mut self,
        source_node_id: &str,
    ) -> Result<(), WorldError> {
        let validated = self.validate_tick_consensus_source_node(source_node_id)?;
        self.tick_consensus_authority_source = validated;
        Ok(())
    }

    pub fn clear_tick_consensus_rejection_audit_events(&mut self) {
        self.tick_consensus_rejection_audit_events.clear();
    }

    pub fn record_tick_consensus_propagation_for_tick(
        &mut self,
        tick: WorldTime,
        source_node_id: &str,
    ) -> Result<(), WorldError> {
        self.record_tick_consensus_submission_for_tick(
            tick,
            source_node_id,
            TickConsensusSubmissionRole::Propagation,
        )
    }

    pub fn record_tick_consensus_authority_for_tick(
        &mut self,
        tick: WorldTime,
        source_node_id: &str,
    ) -> Result<(), WorldError> {
        self.record_tick_consensus_submission_for_tick(
            tick,
            source_node_id,
            TickConsensusSubmissionRole::Authority,
        )
    }

    pub fn verify_tick_consensus_chain(&self) -> Result<(), WorldError> {
        if let Some(report) = self.first_tick_consensus_drift() {
            return Err(WorldError::DistributedValidationFailed {
                reason: report.reason,
            });
        }
        Ok(())
    }

    pub(super) fn record_tick_consensus(&mut self) -> Result<(), WorldError> {
        self.record_tick_consensus_for_tick(self.state.time)
    }

    pub(super) fn record_tick_consensus_for_tick(
        &mut self,
        tick: WorldTime,
    ) -> Result<(), WorldError> {
        let authority_source = self.tick_consensus_authority_source.clone();
        self.record_tick_consensus_submission_for_tick(
            tick,
            authority_source.as_str(),
            TickConsensusSubmissionRole::Authority,
        )
    }

    pub(super) fn record_tick_consensus_for_committed_context(
        &mut self,
        context: &RuntimeCommittedTickContext,
    ) -> Result<(), WorldError> {
        let authority_source = self.tick_consensus_authority_source.clone();
        self.record_tick_consensus_submission_for_tick_with_context(
            context.height,
            authority_source.as_str(),
            TickConsensusSubmissionRole::Authority,
            Some(context),
        )
    }

    fn record_tick_consensus_submission_for_tick(
        &mut self,
        tick: WorldTime,
        source_node_id: &str,
        submission_role: TickConsensusSubmissionRole,
    ) -> Result<(), WorldError> {
        self.record_tick_consensus_submission_for_tick_with_context(
            tick,
            source_node_id,
            submission_role,
            None,
        )
    }

    fn record_tick_consensus_submission_for_tick_with_context(
        &mut self,
        tick: WorldTime,
        source_node_id: &str,
        submission_role: TickConsensusSubmissionRole,
        committed_context: Option<&RuntimeCommittedTickContext>,
    ) -> Result<(), WorldError> {
        let source_node_id = self.validate_tick_consensus_source_node(source_node_id)?;
        let record = self.build_tick_consensus_record_for_submission(
            tick,
            source_node_id.as_str(),
            submission_role,
            committed_context,
        )?;
        self.commit_tick_consensus_record_submission(record)?;
        self.verify_latest_tick_consensus_record()
    }

    fn build_tick_consensus_record_for_submission(
        &self,
        tick: WorldTime,
        source_node_id: &str,
        submission_role: TickConsensusSubmissionRole,
        committed_context: Option<&RuntimeCommittedTickContext>,
    ) -> Result<TickConsensusRecord, WorldError> {
        let tick_events: Vec<WorldEvent> = self
            .journal
            .events
            .iter()
            .filter(|event| event.time == tick)
            .cloned()
            .collect();
        let state_root = self.current_state_root_hash()?;
        self.build_tick_consensus_record_from_events(
            tick,
            source_node_id,
            submission_role,
            committed_context,
            &tick_events,
            state_root,
        )
    }

    pub(crate) fn build_tick_consensus_record_for_prepared_events(
        &self,
        tick: WorldTime,
        tick_events: &[WorldEvent],
        state_root: String,
    ) -> Result<TickConsensusRecord, WorldError> {
        let source_node_id = self
            .validate_tick_consensus_source_node(self.tick_consensus_authority_source.as_str())?;
        self.build_tick_consensus_record_from_events(
            tick,
            source_node_id.as_str(),
            TickConsensusSubmissionRole::Authority,
            None,
            tick_events,
            state_root,
        )
    }

    pub(super) fn build_tick_consensus_record_from_events(
        &self,
        tick: WorldTime,
        source_node_id: &str,
        submission_role: TickConsensusSubmissionRole,
        committed_context: Option<&RuntimeCommittedTickContext>,
        tick_events: &[WorldEvent],
        state_root: String,
    ) -> Result<TickConsensusRecord, WorldError> {
        self.build_tick_consensus_record_from_event_refs(
            EventTickBlockInputs {
                tick,
                source_node_id,
                submission_role,
                committed_context,
                state_root,
            },
            tick_events.iter(),
            None,
            &mut |_, _| Ok(()),
        )
    }

    pub(crate) fn validate_tick_consensus_candidate_for_prepared_publication(
        &self,
        candidate: &TickConsensusRecord,
        prepared_tick_events: &[WorldEvent],
        prepared_state_root: &str,
    ) -> Result<(), WorldError> {
        self.validate_tick_consensus_candidate_for_event_refs(
            candidate,
            prepared_tick_events.iter(),
            prepared_state_root,
            None,
            &mut |_, _| Ok(()),
        )
    }

    pub(super) fn install_prepared_tick_consensus_record(
        &mut self,
        candidate: TickConsensusRecord,
    ) -> Result<(), WorldError> {
        self.validate_formal_tick_immutability(&candidate)?;
        if let Some(index) = self
            .tick_consensus_records
            .iter()
            .position(|record| record.block.header.tick == candidate.block.header.tick)
        {
            self.tick_consensus_records[index] = candidate;
        } else {
            self.tick_consensus_records.push(candidate);
        }
        Ok(())
    }

    fn commit_tick_consensus_record_submission(
        &mut self,
        candidate: TickConsensusRecord,
    ) -> Result<(), WorldError> {
        self.validate_formal_tick_immutability(&candidate)?;
        let tick = candidate.block.header.tick;
        let existing_index = self
            .tick_consensus_records
            .iter()
            .position(|record| record.block.header.tick == tick);
        if let Some(index) = existing_index {
            let existing = self.tick_consensus_records[index].clone();
            self.validate_tick_consensus_candidate_against_policy(&candidate, Some(&existing))?;
            self.validate_tick_consensus_candidate_against_existing(&candidate, &existing)?;
            self.tick_consensus_records[index] = candidate;
            return Ok(());
        }
        self.validate_tick_consensus_candidate_against_policy(&candidate, None)?;
        self.tick_consensus_records.push(candidate);
        Ok(())
    }

    fn validate_tick_consensus_candidate_against_policy(
        &mut self,
        candidate: &TickConsensusRecord,
        existing: Option<&TickConsensusRecord>,
    ) -> Result<(), WorldError> {
        let source = candidate.certificate.authority_source.trim();
        if source.is_empty() {
            return self.reject_tick_consensus_submission(
                candidate,
                existing,
                "tick consensus authority_source cannot be empty".to_string(),
            );
        }
        if self.node_identity_public_key(source).is_none() {
            return self.reject_tick_consensus_submission(
                candidate,
                existing,
                format!("tick consensus source node is not trusted: {source}"),
            );
        }
        if !candidate.certificate.signatures.contains_key(source) {
            return self.reject_tick_consensus_submission(
                candidate,
                existing,
                format!("tick consensus signatures missing source signer: {source}"),
            );
        }
        if candidate.certificate.submission_role == TickConsensusSubmissionRole::Authority
            && source != self.tick_consensus_authority_source
        {
            return self.reject_tick_consensus_submission(
                candidate,
                existing,
                format!(
                    "authority submission source mismatch: expected={} found={source}",
                    self.tick_consensus_authority_source
                ),
            );
        }
        Ok(())
    }

    fn validate_tick_consensus_candidate_against_existing(
        &mut self,
        candidate: &TickConsensusRecord,
        existing: &TickConsensusRecord,
    ) -> Result<(), WorldError> {
        let existing_role = existing.certificate.submission_role;
        let candidate_role = candidate.certificate.submission_role;
        if existing_role == TickConsensusSubmissionRole::Authority {
            if candidate_role != TickConsensusSubmissionRole::Authority {
                return self.reject_tick_consensus_submission(
                    candidate,
                    Some(existing),
                    format!(
                        "non-authoritative submission rejected at tick {} because authoritative commitment already exists",
                        candidate.block.header.tick
                    ),
                );
            }
            if existing.certificate.authority_source != candidate.certificate.authority_source {
                return self.reject_tick_consensus_submission(
                    candidate,
                    Some(existing),
                    format!(
                        "conflicting authority sources at tick {}: existing={} attempted={}",
                        candidate.block.header.tick,
                        existing.certificate.authority_source,
                        candidate.certificate.authority_source
                    ),
                );
            }
            return Ok(());
        }

        if candidate_role == TickConsensusSubmissionRole::Propagation
            && existing.certificate.authority_source != candidate.certificate.authority_source
            && existing.certificate.block_hash != candidate.certificate.block_hash
        {
            return self.reject_tick_consensus_submission(
                candidate,
                Some(existing),
                format!(
                    "propagation conflict at tick {} requires authoritative adjudication",
                    candidate.block.header.tick
                ),
            );
        }
        Ok(())
    }

    fn reject_tick_consensus_submission(
        &mut self,
        candidate: &TickConsensusRecord,
        existing: Option<&TickConsensusRecord>,
        reason: String,
    ) -> Result<(), WorldError> {
        self.push_tick_consensus_rejection_audit_event(TickConsensusRejectionAuditEvent {
            recorded_at_tick: self.state.time,
            tick: candidate.block.header.tick,
            consensus_height: candidate.certificate.consensus_height,
            attempted_source: candidate.certificate.authority_source.clone(),
            attempted_role: candidate.certificate.submission_role,
            existing_source: existing.map(|record| record.certificate.authority_source.clone()),
            existing_role: existing.map(|record| record.certificate.submission_role),
            reason: reason.clone(),
        });
        Err(WorldError::DistributedValidationFailed { reason })
    }

    fn push_tick_consensus_rejection_audit_event(
        &mut self,
        event: TickConsensusRejectionAuditEvent,
    ) {
        if self.tick_consensus_rejection_audit_events.len()
            >= MAX_TICK_CONSENSUS_REJECTION_AUDIT_EVENTS
        {
            self.tick_consensus_rejection_audit_events.remove(0);
        }
        self.tick_consensus_rejection_audit_events.push(event);
    }

    pub(super) fn validate_tick_consensus_source_node(
        &self,
        source_node_id: &str,
    ) -> Result<String, WorldError> {
        let source_node_id = source_node_id.trim();
        if source_node_id.is_empty() {
            return Err(WorldError::DistributedValidationFailed {
                reason: "tick consensus source_node_id cannot be empty".to_string(),
            });
        }
        if self.node_identity_public_key(source_node_id).is_none() {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!("tick consensus source node is not trusted: {source_node_id}"),
            });
        }
        Ok(source_node_id.to_string())
    }

    fn validate_tick_consensus_record_metadata(
        &self,
        record: &TickConsensusRecord,
    ) -> Result<(), WorldError> {
        let source = record.certificate.authority_source.trim();
        if source.is_empty() {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "tick consensus authority_source is empty at tick {}",
                    record.block.header.tick
                ),
            });
        }
        if self.node_identity_public_key(source).is_none() {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "tick consensus authority_source is untrusted at tick {}: {}",
                    record.block.header.tick, source
                ),
            });
        }
        if !record.certificate.signatures.contains_key(source) {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "tick consensus source signature missing at tick {} source={}",
                    record.block.header.tick, source
                ),
            });
        }
        Ok(())
    }

    fn verify_latest_tick_consensus_record(&self) -> Result<(), WorldError> {
        let Some(record) = self.tick_consensus_records.last() else {
            return Ok(());
        };
        self.validate_tick_consensus_record_metadata(record)?;
        let events_hash = self.hash_tick_events_from_ids(
            record.block.header.tick,
            record.block.ordered_event_ids.as_slice(),
        )?;
        if events_hash != record.block.header.events_hash {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "latest tick events hash mismatch tick={} expected={} found={}",
                    record.block.header.tick, events_hash, record.block.header.events_hash
                ),
            });
        }
        let block_hash = record.block.block_hash();
        if block_hash != record.certificate.block_hash {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "latest tick block hash mismatch tick={} expected={} found={}",
                    record.block.header.tick, block_hash, record.certificate.block_hash
                ),
            });
        }
        let current_state_root = self.current_state_root_hash()?;
        if record.block.header.tick == self.state.time
            && current_state_root != record.block.header.state_root
        {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "latest tick state root mismatch tick={} expected={} found={}",
                    record.block.header.tick, current_state_root, record.block.header.state_root
                ),
            });
        }
        Ok(())
    }

    fn hash_tick_event_refs<'a>(
        &self,
        events: impl IntoIterator<Item = &'a WorldEvent>,
    ) -> Result<String, WorldError> {
        let inputs: Vec<TickEventHashInput<'_>> = events
            .into_iter()
            .map(|event| TickEventHashInput {
                id: event.id,
                caused_by: &event.caused_by,
                body: &event.body,
            })
            .collect();
        hash_json(&inputs)
    }

    pub(super) fn state_root_hash_with_body_overlay(
        &self,
        body_overlay: &BodyOverlay,
    ) -> Result<String, WorldError> {
        let manifest_hash = self.current_manifest_hash()?;
        let policy_hash = hash_json(&self.policies)?;
        let state_projection =
            WorldStateProjection::borrowed(&self.state).with_body_overlay(body_overlay.clone());
        let projection = StateRootProjection {
            state: &state_projection,
            manifest_hash: manifest_hash.as_str(),
            policy_hash: policy_hash.as_str(),
        };
        state_root_hash(&projection)
    }

    pub(super) fn state_root_hash_with_product_validation_delivery_cursor(
        &self,
        cursor: &ProductValidationDeliveryCursor,
    ) -> Result<String, WorldError> {
        let manifest_hash = self.current_manifest_hash()?;
        let policy_hash = hash_json(&self.policies)?;
        let state_projection = WorldStateProjection::borrowed(&self.state)
            .with_product_validation_delivery_cursor(cursor);
        state_root_hash(&StateRootProjection {
            state: &state_projection,
            manifest_hash: manifest_hash.as_str(),
            policy_hash: policy_hash.as_str(),
        })
    }

    pub(super) fn state_root_hash_with_command_overlay(
        &self,
        command_overlay: CommandStateOverlay<'_>,
    ) -> Result<String, WorldError> {
        let manifest_hash = self.current_manifest_hash()?;
        let policy_hash = hash_json(&self.policies)?;
        let state_projection =
            WorldStateProjection::borrowed(&self.state).with_command_overlay(command_overlay);
        let projection = StateRootProjection {
            state: &state_projection,
            manifest_hash: manifest_hash.as_str(),
            policy_hash: policy_hash.as_str(),
        };
        state_root_hash(&projection)
    }

    pub(super) fn state_root_hash_with_command_and_module_visual_overlay(
        &self,
        command_overlay: CommandStateOverlay<'_>,
        module_visual_entities: &BTreeMap<
            String,
            oasis7_agent_api::world_entity::ModuleVisualEntity,
        >,
    ) -> Result<String, WorldError> {
        let manifest_hash = self.current_manifest_hash()?;
        let policy_hash = hash_json(&self.policies)?;
        let state_projection = WorldStateProjection::borrowed(&self.state)
            .with_command_overlay(command_overlay)
            .with_module_visual_entities_overlay(module_visual_entities);
        let projection = StateRootProjection {
            state: &state_projection,
            manifest_hash: manifest_hash.as_str(),
            policy_hash: policy_hash.as_str(),
        };
        state_root_hash(&projection)
    }

    pub(super) fn state_root_hash_with_indexed_command_overlay(
        &self,
        command_overlay: CommandStateOverlay<'_>,
        module_visual_entities: &BTreeMap<
            String,
            oasis7_agent_api::world_entity::ModuleVisualEntity,
        >,
        agent_resources: &BTreeMap<String, super::super::state::CommandAgentResourceUpdate>,
    ) -> Result<String, WorldError> {
        let manifest_hash = self.current_manifest_hash()?;
        let policy_hash = hash_json(&self.policies)?;
        let state_projection = WorldStateProjection::borrowed(&self.state)
            .with_command_overlay(command_overlay)
            .with_module_visual_entities_overlay(module_visual_entities)
            .with_command_agent_resources(agent_resources);
        state_root_hash(&StateRootProjection {
            state: &state_projection,
            manifest_hash: &manifest_hash,
            policy_hash: &policy_hash,
        })
    }

    pub(super) fn state_root_hash_with_module_visual_overlay(
        &self,
        module_visual_entities: &BTreeMap<
            String,
            oasis7_agent_api::world_entity::ModuleVisualEntity,
        >,
    ) -> Result<String, WorldError> {
        let manifest_hash = self.current_manifest_hash()?;
        let policy_hash = hash_json(&self.policies)?;
        let state_projection = WorldStateProjection::borrowed(&self.state)
            .with_module_visual_entities_overlay(module_visual_entities);
        let projection = StateRootProjection {
            state: &state_projection,
            manifest_hash: manifest_hash.as_str(),
            policy_hash: policy_hash.as_str(),
        };
        state_root_hash(&projection)
    }

    pub(super) fn state_root_hash_with_module_instance_overlay(
        &self,
        prepared: &super::super::state::module_instance_transition::PreparedModuleInstance,
    ) -> Result<String, WorldError> {
        let manifest_hash = self.current_manifest_hash()?;
        self.state_root_hash_with_module_instance_and_manifest_hash(prepared, &manifest_hash)
    }

    pub(super) fn state_root_hash_with_module_instance_and_manifest_hash(
        &self,
        prepared: &super::super::state::module_instance_transition::PreparedModuleInstance,
        manifest_hash: &str,
    ) -> Result<String, WorldError> {
        let policy_hash = hash_json(&self.policies)?;
        let agents = prepared.routed_agents();
        let module_states = std::collections::BTreeMap::new();
        let state_projection = WorldStateProjection::borrowed(&self.state)
            .with_command_overlay(CommandStateOverlay {
                module_states: &module_states,
                resources: &prepared.resources,
                agents: &agents,
            })
            .with_module_instance_overlay(prepared);
        state_root_hash(&StateRootProjection {
            state: &state_projection,
            manifest_hash,
            policy_hash: policy_hash.as_str(),
        })
    }

    pub(crate) fn state_root_hash_with_module_release_overlay(
        &self,
        instance: Option<&super::super::state::module_instance_transition::PreparedModuleInstance>,
        release: &super::super::state::module_release_transition::PreparedModuleRelease,
        manifest_hash: &str,
    ) -> Result<String, WorldError> {
        let policy_hash = hash_json(&self.policies)?;
        let agents = release.routed_agents();
        let empty_resources = std::collections::BTreeMap::new();
        let module_states = std::collections::BTreeMap::new();
        let mut projection = WorldStateProjection::borrowed(&self.state)
            .with_command_overlay(CommandStateOverlay {
                module_states: &module_states,
                resources: instance
                    .map(|delta| &delta.resources)
                    .unwrap_or(&empty_resources),
                agents: &agents,
            })
            .with_module_release_overlay(release);
        if let Some(instance) = instance {
            projection = projection.with_module_instance_overlay(instance);
        }
        state_root_hash(&StateRootProjection {
            state: &projection,
            manifest_hash,
            policy_hash: &policy_hash,
        })
    }

    pub(super) fn state_root_hash_with_agent_intent_overlay(
        &self,
        prepared: &super::agent_intent_publication::PreparedAgentIntent,
    ) -> Result<String, WorldError> {
        let policy_hash = hash_json(&self.policies)?;
        let agents = prepared.routed_agents();
        let empty_resources = std::collections::BTreeMap::new();
        let empty_module_states = std::collections::BTreeMap::new();
        let projection = WorldStateProjection::borrowed(&self.state)
            .with_command_overlay(CommandStateOverlay {
                module_states: &empty_module_states,
                resources: &empty_resources,
                agents: &agents,
            })
            .with_agent_intent_overlay(prepared);
        state_root_hash(&StateRootProjection {
            state: &projection,
            manifest_hash: &self.current_manifest_hash()?,
            policy_hash: &policy_hash,
        })
    }

    pub(super) fn state_root_hash_with_economy_data_overlay(
        &self,
        prepared: &super::economy_data_publication::PreparedEconomyDataEvent,
    ) -> Result<String, WorldError> {
        let projection =
            WorldStateProjection::borrowed(&self.state).with_economy_data_overlay(prepared);
        state_root_hash(&StateRootProjection {
            state: &projection,
            manifest_hash: &self.current_manifest_hash()?,
            policy_hash: &hash_json(&self.policies)?,
        })
    }

    pub(super) fn state_root_hash_with_economic_contract_overlay(
        &self,
        prepared: &super::economic_contract_publication::PreparedEconomicContractEvent,
    ) -> Result<String, WorldError> {
        let projection =
            WorldStateProjection::borrowed(&self.state).with_economic_contract_overlay(prepared);
        state_root_hash(&StateRootProjection {
            state: &projection,
            manifest_hash: &self.current_manifest_hash()?,
            policy_hash: &hash_json(&self.policies)?,
        })
    }

    pub(super) fn state_root_hash_with_alliance_war_overlay(
        &self,
        prepared: &super::alliance_war_publication::PreparedAllianceWarEvent,
    ) -> Result<String, WorldError> {
        let projection =
            WorldStateProjection::borrowed(&self.state).with_alliance_war_overlay(prepared);
        state_root_hash(&StateRootProjection {
            state: &projection,
            manifest_hash: &self.current_manifest_hash()?,
            policy_hash: &hash_json(&self.policies)?,
        })
    }

    pub(super) fn state_root_hash_with_governance_meta_overlay(
        &self,
        prepared: &super::governance_meta_publication::PreparedGovernanceMetaEvent,
    ) -> Result<String, WorldError> {
        let projection =
            WorldStateProjection::borrowed(&self.state).with_governance_meta_overlay(prepared);
        state_root_hash(&StateRootProjection {
            state: &projection,
            manifest_hash: &self.current_manifest_hash()?,
            policy_hash: &hash_json(&self.policies)?,
        })
    }

    pub(super) fn state_root_hash_with_power_redemption_overlay(
        &self,
        prepared: &super::power_redemption_publication::PreparedPowerRedemptionEvent,
    ) -> Result<String, WorldError> {
        let projection =
            WorldStateProjection::borrowed(&self.state).with_power_redemption_overlay(prepared);
        state_root_hash(&StateRootProjection {
            state: &projection,
            manifest_hash: &self.current_manifest_hash()?,
            policy_hash: &hash_json(&self.policies)?,
        })
    }

    pub(super) fn state_root_hash_with_node_points_settlement_overlay(
        &self,
        prepared: &super::node_points_settlement_publication::PreparedNodePointsSettlement,
    ) -> Result<String, WorldError> {
        let projection = WorldStateProjection::borrowed(&self.state)
            .with_node_points_settlement_overlay(prepared);
        state_root_hash(&StateRootProjection {
            state: &projection,
            manifest_hash: &self.current_manifest_hash()?,
            policy_hash: &hash_json(&self.policies)?,
        })
    }

    pub(super) fn state_root_hash_with_main_token_monetary_overlay(
        &self,
        prepared: &super::main_token_monetary_publication::PreparedMainTokenMonetaryEvent,
    ) -> Result<String, WorldError> {
        let projection =
            WorldStateProjection::borrowed(&self.state).with_main_token_monetary_overlay(prepared);
        state_root_hash(&StateRootProjection {
            state: &projection,
            manifest_hash: &self.current_manifest_hash()?,
            policy_hash: &hash_json(&self.policies)?,
        })
    }

    pub(super) fn state_root_hash_with_main_token_governance_monetary_overlay(
        &self,
        prepared: &super::main_token_governance_monetary_publication::PreparedMainTokenGovernanceMonetaryEvent,
    ) -> Result<String, WorldError> {
        let projection = WorldStateProjection::borrowed(&self.state)
            .with_main_token_governance_monetary_overlay(prepared);
        state_root_hash(&StateRootProjection {
            state: &projection,
            manifest_hash: &self.current_manifest_hash()?,
            policy_hash: &hash_json(&self.policies)?,
        })
    }

    pub(super) fn state_root_hash_with_main_token_restricted_claim_overlay(
        &self,
        prepared: &super::main_token_restricted_claim_publication::PreparedMainTokenRestrictedClaimEvent,
    ) -> Result<String, WorldError> {
        let projection = WorldStateProjection::borrowed(&self.state)
            .with_main_token_restricted_claim_overlay(prepared);
        state_root_hash(&StateRootProjection {
            state: &projection,
            manifest_hash: &self.current_manifest_hash()?,
            policy_hash: &hash_json(&self.policies)?,
        })
    }

    pub(super) fn state_root_hash_with_starter_oc_claim_overlay(
        &self,
        prepared: &super::starter_oc_claim_publication::PreparedStarterOcClaimed,
    ) -> Result<String, WorldError> {
        let projection =
            WorldStateProjection::borrowed(&self.state).with_starter_oc_claim_overlay(prepared);
        state_root_hash(&StateRootProjection {
            state: &projection,
            manifest_hash: &self.current_manifest_hash()?,
            policy_hash: &hash_json(&self.policies)?,
        })
    }

    pub(super) fn state_root_hash_with_agent_claim_light_lifecycle_overlay(
        &self,
        prepared: &super::agent_claim_light_lifecycle_publication::PreparedAgentClaimLightLifecycle,
    ) -> Result<String, WorldError> {
        let projection = WorldStateProjection::borrowed(&self.state)
            .with_agent_claim_light_lifecycle_overlay(prepared);
        state_root_hash(&StateRootProjection {
            state: &projection,
            manifest_hash: &self.current_manifest_hash()?,
            policy_hash: &hash_json(&self.policies)?,
        })
    }
    pub(super) fn state_root_hash_with_agent_claim_economic_overlay(
        &self,
        prepared: &super::agent_claim_economic_publication::PreparedAgentClaimEconomic,
    ) -> Result<String, WorldError> {
        let projection =
            WorldStateProjection::borrowed(&self.state).with_agent_claim_economic_overlay(prepared);
        state_root_hash(&StateRootProjection {
            state: &projection,
            manifest_hash: &self.current_manifest_hash()?,
            policy_hash: &hash_json(&self.policies)?,
        })
    }

    pub(super) fn state_root_hash_with_agent_claim_terminal_overlay(
        &self,
        prepared: &super::agent_claim_terminal_publication::PreparedAgentClaimTerminal,
    ) -> Result<String, WorldError> {
        let projection =
            WorldStateProjection::borrowed(&self.state).with_agent_claim_terminal_overlay(prepared);
        state_root_hash(&StateRootProjection {
            state: &projection,
            manifest_hash: &self.current_manifest_hash()?,
            policy_hash: &hash_json(&self.policies)?,
        })
    }

    pub(super) fn state_root_hash_with_industry_overlay(
        &self,
        prepared: &super::super::state::industry_transition::PreparedIndustryEvent,
    ) -> Result<String, WorldError> {
        let projection =
            WorldStateProjection::borrowed(&self.state).with_industry_overlay(prepared);
        state_root_hash(&StateRootProjection {
            state: &projection,
            manifest_hash: &self.current_manifest_hash()?,
            policy_hash: &hash_json(&self.policies)?,
        })
    }

    pub(crate) fn state_root_hash_with_module_marketplace_overlay(
        &self,
        market: &super::super::state::module_marketplace_transition::PreparedModuleMarketplace,
    ) -> Result<String, WorldError> {
        let policy_hash = hash_json(&self.policies)?;
        let manifest_hash = self.current_manifest_hash()?;
        let agents = market.routed_agents();
        let module_states = std::collections::BTreeMap::new();
        let projection = WorldStateProjection::borrowed(&self.state)
            .with_command_overlay(CommandStateOverlay {
                module_states: &module_states,
                resources: &market.resources,
                agents: &agents,
            })
            .with_module_marketplace_overlay(market);
        state_root_hash(&StateRootProjection {
            state: &projection,
            manifest_hash: &manifest_hash,
            policy_hash: &policy_hash,
        })
    }

    fn derive_tick_randomness_seed(parent_hash: &str, tick: WorldTime) -> String {
        sha256_hex(format!("tick-rand:v1|{parent_hash}|{tick}").as_bytes())
    }
}
