//! Typed, borrowed-base staging for trusted capability commands.
//!
//! This stage owns only the projections a command can touch.  The canonical
//! [`World`] remains read-only until [`PreparedTrustedCommand::install`], whose
//! assignments are deliberately infallible after preparation has completed.

use oasis7_wasm_abi::{
    ModuleArtifact, ModuleCallErrorCode, ModuleCallFailure, ModuleCallRequest, ModuleOutput,
    ModuleSandbox, canonical_hash,
};
use serde_json::Value as JsonValue;
use std::collections::BTreeMap;
#[cfg(test)]
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use super::super::capability_authorization::CapabilityInvocationContext;
use super::super::state::{CommandStateOverlay, WorldStateProjection};
use super::super::{
    CapabilityAuthorizationEvent, EffectIntent, EffectOrigin, ModuleManifest,
    ModuleRuntimeChargeEvent, PolicyDecisionRecord, WorldError, WorldEvent, WorldEventBody,
    WorldTime,
};
use super::World;
use super::control_prepare::{HotControlProjection, PreparedControlDelta};
use super::prepared_base_head::WorldPreparedBaseHead;
use super::transition::{RootInstallContext, SubsystemDelta};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_entity::ModuleVisualEntity;

#[path = "command_control.rs"]
mod command_control;
use command_control::CommandControl;
pub(super) use command_control::{CommandEffectBackend, IndexedCommandControl};
#[path = "capability_authorization_command_memory.rs"]
mod indexed_memory;
pub(super) use indexed_memory::IndexedCommandParts;
#[path = "paged_command_sandbox.rs"]
mod indexed_sandbox;
// dark: #8600
#[path = "paged_command_visual.rs"]
mod indexed_visual;
// dark: #8600 — ordinary Tick raw module worker integration.
#[allow(dead_code)]
#[path = "capability_authorization_module_raw.rs"]
pub(in crate::world) mod module_raw;
#[allow(unused_imports)]
pub use indexed_sandbox::PaidCommandWorkerFailure;
pub(in crate::world) use indexed_sandbox::raw::PaidRawModuleFailure;
#[cfg(any(
    all(test, any(feature = "test_tier_full", feature = "wasmtime")),
    all(
        feature = "wasmtime",
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
pub(in crate::world) use indexed_sandbox::raw::PaidRawModuleOutcome;
#[cfg(all(
    feature = "wasmtime",
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(in crate::world) use indexed_sandbox::raw::audited_ordinary_worker;
#[cfg(all(test, any(feature = "test_tier_full", feature = "wasmtime")))]
pub(in crate::world) use indexed_sandbox::raw::run_ordinary_raw_call;
#[cfg(all(test, feature = "test_tier_full"))]
pub(in crate::world) use indexed_sandbox::run_raw_call;
pub(super) use indexed_sandbox::{IndexedCommandInput, IndexedCommandSandbox, RawCommandWorker};
pub(in crate::world) use indexed_visual::{
    PaidVisualTarget, admit_visual_target, apply_paid_visual_event,
};

// dark: #8600
#[allow(dead_code)]
#[path = "module_call_ports.rs"]
pub(super) mod module_call_ports;
pub(super) use module_call_ports::{
    ModuleBusinessFailureView, ModuleCallFailureForTarget, ModuleCallFaultOf, ModuleCallOutput,
    ModuleCallTarget, ModuleManifestView, ModulePreparationFailure, ModulePreparationFaultOf,
    ModuleTraceOwner, ModuleVmFailureView, PreparedPolicyCall, execute_module_call_for_target,
};

// dark: #8600
#[path = "capability_authorization_economy_call.rs"]
pub(in crate::world) mod economy_call;
// dark: #8600
#[allow(dead_code)]
#[path = "capability_authorization_module_rule_input.rs"]
pub(in crate::world) mod module_rule_input;

// dark: #8600
#[allow(dead_code)]
#[path = "capability_authorization_module_event.rs"]
mod module_event;
pub(in crate::world) use module_event::MaterialTransferEventKind;

// dark: #8600
#[allow(dead_code)]
#[path = "capability_authorization_module_instance_schedule.rs"]
pub(in crate::world) mod module_instance_schedule;

// dark: #8600
#[allow(dead_code)]
#[path = "capability_authorization_module_charge.rs"]
pub(in crate::world) mod module_charge;

// dark: #8600
#[allow(dead_code)]
#[path = "capability_authorization_module_intent.rs"]
mod module_intent;

// dark: #8600
#[allow(dead_code)]
#[path = "capability_authorization_module_target.rs"]
pub(in crate::world) mod module_target;

#[path = "capability_authorization_module_hot_target.rs"]
mod module_hot_target;

// dark: #8600
#[allow(dead_code)]
#[path = "capability_authorization_rule_output.rs"]
pub(in crate::world) mod rule_output;

// dark: #8600
#[allow(dead_code)]
#[path = "capability_authorization_rule_phase.rs"]
pub(in crate::world) mod rule_phase;

// dark: #8600
#[allow(dead_code)]
#[path = "capability_authorization_event_input.rs"]
mod event_input;

// dark: #8600
#[allow(dead_code)]
#[path = "capability_authorization_event_route.rs"]
pub(in crate::world) mod event_route;

// dark: #8600
#[allow(dead_code)]
#[path = "capability_authorization_rule_override.rs"]
mod rule_override;

// dark: #8600
#[allow(dead_code)]
#[path = "capability_authorization_rule_fee.rs"]
pub(in crate::world) mod rule_fee;

// dark: #8600
#[allow(dead_code)]
#[path = "capability_authorization_tick_event_prefix.rs"]
mod tick_event_prefix;

// dark: #8600
#[allow(dead_code)]
#[path = "capability_authorization_state_root.rs"]
mod state_root;
pub(super) struct PreparedCapabilityAuthorizationProjection {
    pub(super) capability_grants_v2: BTreeMap<String, JsonValue>,
    pub(super) capability_nonce_records:
        BTreeMap<String, super::super::CapabilityAuthorizationNonceRecord>,
    pub(super) capability_authorization_receipts:
        BTreeMap<String, super::super::CapabilityAuthorizationAuditReceipt>,
    pub(super) capability_budget_accounts: BTreeMap<String, super::super::CapabilityBudgetAccount>,
    pub(super) capability_effect_receipt_links:
        BTreeMap<String, super::super::CapabilityEffectReceiptLink>,
    pub(super) capability_invocation_contexts:
        Option<BTreeMap<String, CapabilityInvocationContext>>,
    pub(super) capability_authorization_root: String,
}

pub(super) struct PreparedModuleTickRoutingSample {
    pub(super) schedule_len: usize,
    pub(super) due_count: usize,
    pub(super) invoked_count: usize,
    pub(super) missing_invocation_count: usize,
    pub(super) oldest_overdue_ticks: Option<u64>,
    pub(super) duration: Duration,
}

/// All state that a trusted command can publish after validation.
pub(crate) struct PreparedTrustedCommand {
    pub(in crate::world) base_head: WorldPreparedBaseHead,
    pub(super) module_cache_additions: Vec<ModuleArtifact>,
    pub(super) module_states: BTreeMap<String, Vec<u8>>,
    pub(super) module_visual_entities: BTreeMap<String, ModuleVisualEntity>,
    pub(super) agent_updates: BTreeMap<String, super::super::agent_cell::AgentCell>,
    pub(super) resource_updates: BTreeMap<ResourceKind, i64>,
    pub(super) control: PreparedControlDelta,
    pub(super) durable_effect_outbox_updates:
        BTreeMap<super::super::DurableEffectOutboxKeyV1, super::super::DurableEffectOutboxRecordV1>,
    pub(super) escrow_holds_updates:
        BTreeMap<super::super::EscrowHoldKeyV1, super::super::EscrowSlotRecordV1>,
    pub(super) institution_execution_receipt_updates:
        BTreeMap<super::super::CommandOperationKeyV1, super::super::InstitutionExecutionReceiptV1>,
    pub(super) next_event_id: u64,
    pub(super) next_event_id_era: u64,
    pub(super) next_intent_id: u64,
    pub(super) next_intent_id_era: u64,
    pub(super) journal_events: Vec<WorldEvent>,
    pub(super) journal_events_evicted: u64,
    pub(super) module_tick_schedule: BTreeMap<String, WorldTime>,
    pub(super) module_tick_routing_sample: Option<PreparedModuleTickRoutingSample>,
    pub(crate) consensus_record: Option<super::super::TickConsensusRecord>,
    pub(super) capability_authorization: Option<PreparedCapabilityAuthorizationProjection>,
}

/// A command-local overlay over immutable canonical state.
pub(super) struct TrustedCommandStage<'a> {
    base: &'a World,
    now: WorldTime,
    base_head: Option<WorldPreparedBaseHead>,
    module_cache: oasis7_wasm_abi::ModuleCache,
    module_cache_additions: Vec<ModuleArtifact>,
    module_states: BTreeMap<String, Vec<u8>>,
    module_visual_entities: BTreeMap<String, ModuleVisualEntity>,
    pub(in crate::world) agent_updates: BTreeMap<String, super::super::agent_cell::AgentCell>,
    agent_resource_updates: BTreeMap<String, super::super::state::CommandAgentResourceUpdate>,
    resource_updates: BTreeMap<ResourceKind, i64>,
    control: CommandControl<'a>,
    durable_effect_outbox_updates:
        BTreeMap<super::super::DurableEffectOutboxKeyV1, super::super::DurableEffectOutboxRecordV1>,
    pub(in crate::world) escrow_holds_updates:
        BTreeMap<super::super::EscrowHoldKeyV1, super::super::EscrowSlotRecordV1>,
    pub(in crate::world) institution_execution_receipt_updates:
        BTreeMap<super::super::CommandOperationKeyV1, super::super::InstitutionExecutionReceiptV1>,
    next_event_id: u64,
    next_event_id_era: u64,
    next_intent_id: u64,
    next_intent_id_era: u64,
    pub(in crate::world) events: Vec<WorldEvent>,
    module_tick_schedule: BTreeMap<String, WorldTime>,
    module_tick_routing_sample: Option<PreparedModuleTickRoutingSample>,
    indexed_allocations: Option<oasis7_proto::memory_budget::MemoryReservation>,
    indexed_seed_fees: Option<indexed_memory::CommandSeedFees>,
    indexed_event_fee: Option<oasis7_proto::memory_budget::MemoryReservation>,
    indexed_visual_extent: usize,
    indexed_resource_patch_bytes: usize,
}

impl<'a> TrustedCommandStage<'a> {
    pub(super) fn new(base: &'a World) -> Result<Self, WorldError> {
        Ok(Self {
            base,
            now: base.state.time,
            base_head: Some(WorldPreparedBaseHead::capture(base)?),
            module_cache: base.module_cache.clone(),
            module_cache_additions: Vec::new(),
            module_states: BTreeMap::new(),
            module_visual_entities: base.state.module_visual_entities.clone(),
            agent_updates: BTreeMap::new(),
            agent_resource_updates: BTreeMap::new(),
            resource_updates: BTreeMap::new(),
            control: CommandControl::hot(base),
            durable_effect_outbox_updates: BTreeMap::new(),
            escrow_holds_updates: BTreeMap::new(),
            institution_execution_receipt_updates: BTreeMap::new(),
            next_event_id: base.next_event_id,
            next_event_id_era: base.next_event_id_era,
            next_intent_id: base.next_intent_id,
            next_intent_id_era: base.next_intent_id_era,
            events: Vec::new(),
            module_tick_schedule: base.module_tick_schedule.clone(),
            module_tick_routing_sample: None,
            indexed_allocations: None,
            indexed_seed_fees: None,
            indexed_event_fee: None,
            indexed_visual_extent: base.state.module_visual_entities.len(),
            indexed_resource_patch_bytes: 0,
        })
    }

    pub(super) fn base_world(&self) -> &'a World {
        self.base
    }

    pub(super) fn state_time(&self) -> WorldTime {
        self.now
    }

    pub(super) fn staged_durable_effect_outbox_updates(
        &self,
    ) -> &BTreeMap<super::super::DurableEffectOutboxKeyV1, super::super::DurableEffectOutboxRecordV1>
    {
        &self.durable_effect_outbox_updates
    }

    pub(super) fn record_staged_durable_effect_outbox_commit(
        &mut self,
        inserts: BTreeMap<
            super::super::DurableEffectOutboxKeyV1,
            super::super::DurableEffectOutboxRecordV1,
        >,
        records: Vec<super::super::DurableEffectOutboxRecordV1>,
    ) -> Result<(), WorldError> {
        let auth_event = super::super::DurableEffectOutboxJournalEventV1::Committed { records }
            .to_capability_authorization_event()
            .map_err(|err| WorldError::DistributedValidationFailed {
                reason: err.to_string(),
            })?;
        self.append_event(WorldEventBody::CapabilityAuthorization(auth_event))?;
        for (key, record) in inserts {
            self.durable_effect_outbox_updates.insert(key, record);
        }
        Ok(())
    }

    pub(in crate::world) fn effect_allocator(&self) -> (u64, u64) {
        (self.next_intent_id, self.next_intent_id_era)
    }
    pub(super) fn next_event_id(&self) -> u64 {
        self.next_event_id.max(1)
    }

    /// Finish a staged route without borrowing the canonical world.  The
    /// caller may then apply the common failpoint/audit publication policy.
    pub(super) fn prepare_route(
        self,
        routed: Result<usize, WorldError>,
    ) -> Result<Option<(usize, PreparedTrustedCommand)>, WorldError> {
        match routed {
            Ok(0) => Ok(None),
            Ok(invoked) => {
                let state_root = self.consensus_state_root_hash()?;
                Ok(Some((invoked, self.prepare(state_root)?)))
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn current_head(&self) -> u64 {
        self.events
            .last()
            .map(|event| event.id)
            .or_else(|| self.base.journal.events.last().map(|event| event.id))
            .unwrap_or(0)
    }

    /// Read the birth era before allocation can roll the stage into a new era.
    pub(super) fn next_effect_birth_era(&self) -> Option<u64> {
        self.base.effect_birth_era_for(self.next_intent_id_era)
    }

    pub(super) fn allocate_next_intent_seq(&mut self) -> u64 {
        let (allocated, next_id, next_era) =
            World::preview_next_intent_seq(self.next_intent_id, self.next_intent_id_era);
        self.next_intent_id = next_id;
        self.next_intent_id_era = next_era;
        allocated
    }

    pub(super) fn effect_intent_ids(&self, world_head_before: u64) -> Vec<String> {
        self.events
            .iter()
            .filter(|event| event.id > world_head_before)
            .filter_map(|event| match &event.body {
                WorldEventBody::EffectQueued(intent) => Some(intent.identity_key()),
                _ => None,
            })
            .collect()
    }

    pub(super) fn has_recognized_command_effect(&self) -> bool {
        !self.durable_effect_outbox_updates.is_empty()
            || !self.escrow_holds_updates.is_empty()
            || self.events.iter().any(|event| match &event.body {
                WorldEventBody::EffectQueued(_)
                | WorldEventBody::ModuleStateUpdated(_)
                | WorldEventBody::ModuleEmitted(_) => true,
                WorldEventBody::CapabilityAuthorization(
                    CapabilityAuthorizationEvent::WorldServiceIntentRecorded { key, .. },
                ) => {
                    key == super::super::DURABLE_EFFECT_OUTBOX_JOURNAL_COMMITTED_KEY_V1
                        || key == super::super::INSTITUTION_MIGRATION_JOURNAL_COMMAND_SETTLED_KEY_V1
                }
                _ => false,
            })
    }

    pub(super) fn staged_effect_count(&self) -> u64 {
        self.events
            .iter()
            .filter(|event| matches!(event.body, WorldEventBody::EffectQueued(_)))
            .count() as u64
    }

    pub(super) fn staged_event_count(&self) -> u64 {
        self.events.len() as u64
    }

    #[cfg(test)]
    #[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
    pub(super) fn pending_effects(&self) -> &VecDeque<EffectIntent> {
        self.control.hot_effects()
    }

    pub(super) fn effect_is_durable(&self, reference: &str) -> Result<bool, WorldError> {
        self.control.contains(reference, self.base)
    }
    pub(in crate::world) fn queued_effect_scan_len(&self) -> usize {
        self.events.len()
    }
    pub(in crate::world) fn prefix_journal_len(&self) -> Result<usize, WorldError> {
        Ok(self
            .base
            .journal
            .events
            .len()
            .checked_add(self.events.len())
            .ok_or(WorldError::JournalMismatch)?
            .min(self.base.runtime_memory_limits.max_journal_events.max(1)))
    }
    pub(super) fn retained_event_prefix(
        &self,
    ) -> Result<impl Iterator<Item = &WorldEvent> + Clone, WorldError> {
        let total = self
            .base
            .journal
            .events
            .len()
            .checked_add(self.events.len())
            .ok_or(WorldError::JournalMismatch)?;
        let overflow =
            total.saturating_sub(self.base.runtime_memory_limits.max_journal_events.max(1));
        Ok(self
            .base
            .journal
            .events
            .iter()
            .chain(self.events.iter())
            .skip(overflow))
    }
    pub(super) fn queued_effects_from(&self, start: usize) -> impl Iterator<Item = &EffectIntent> {
        self.events
            .get(start..)
            .expect("command event range")
            .iter()
            .filter_map(|event| match &event.body {
                WorldEventBody::EffectQueued(intent) => Some(intent),
                _ => None,
            })
    }

    pub(super) fn reserve_capability_budget(
        &self,
        account: &mut super::super::CapabilityBudgetAccount,
        reservation_units: i64,
    ) -> Result<(), WorldError> {
        if reservation_units < 0 || account.remaining_units < reservation_units {
            return Err(super::capability_authorization::deny(
                "capability budget is insufficient before sandbox",
            ));
        }
        account.remaining_units -= reservation_units;
        account.reserved_units = account
            .reserved_units
            .checked_add(reservation_units)
            .ok_or_else(|| {
                super::capability_authorization::deny("capability budget reservation overflow")
            })?;
        Ok(())
    }

    pub(super) fn settle_capability_budget(
        &self,
        account: &mut super::super::CapabilityBudgetAccount,
        reservation_units: i64,
        actual_units: i64,
    ) -> Result<i64, WorldError> {
        if actual_units < 0 || actual_units > reservation_units {
            return Err(super::capability_authorization::deny(
                "capability budget actual cost exceeds reservation",
            ));
        }
        account.reserved_units = account
            .reserved_units
            .checked_sub(reservation_units)
            .ok_or_else(|| {
                super::capability_authorization::deny("capability budget reservation underflow")
            })?;
        account.remaining_units = account
            .remaining_units
            .checked_add(reservation_units - actual_units)
            .ok_or_else(|| {
                super::capability_authorization::deny("capability budget release overflow")
            })?;
        account.spent_units = account
            .spent_units
            .checked_add(actual_units)
            .ok_or_else(|| {
                super::capability_authorization::deny("capability budget spend overflow")
            })?;
        Ok(account.remaining_units)
    }

    pub(in crate::world) fn pending_reducer_rows(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.module_states
    }
    pub(super) fn module_state(&self, module_id: &str) -> Vec<u8> {
        self.module_states
            .get(module_id)
            .cloned()
            .or_else(|| self.base.state.module_states.get(module_id).cloned())
            .unwrap_or_default()
    }

    pub(super) fn state_time_for_route(&self) -> WorldTime {
        self.now
    }

    pub(super) fn journal_height_for_route(&self) -> u64 {
        self.journal_height_for_call()
    }

    pub(super) fn remove_tick_schedule(&mut self, instance_id: &str) {
        self.module_tick_schedule.remove(instance_id);
    }

    pub(super) fn schedule_tick(&mut self, instance_id: String, wake_at: WorldTime) {
        self.module_tick_schedule.insert(instance_id, wake_at);
    }

    pub(super) fn record_tick_routing_metrics(
        &mut self,
        schedule_len: usize,
        due_count: usize,
        invoked_count: usize,
        missing_invocation_count: usize,
        oldest_overdue_ticks: Option<u64>,
        duration: std::time::Duration,
    ) {
        self.module_tick_routing_sample = Some(PreparedModuleTickRoutingSample {
            schedule_len,
            due_count,
            invoked_count,
            missing_invocation_count,
            oldest_overdue_ticks,
            duration,
        });
    }

    pub(super) fn execute_module_call_with_manifest_and_state_key(
        &mut self,
        module_id: &str,
        state_key: &str,
        manifest: &ModuleManifest,
        trace_id: String,
        input: Vec<u8>,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<ModuleOutput, WorldError> {
        execute_module_call_for_target(
            self, module_id, state_key, manifest, trace_id, input, sandbox,
        )
    }

    fn build_effect_intent(
        &mut self,
        kind: String,
        params: serde_json::Value,
        cap_ref: String,
        origin: EffectOrigin,
    ) -> Result<EffectIntent, WorldError> {
        let birth_era = self.base.effect_birth_era_for(self.next_intent_id_era);
        let intent_id = format!("intent-{}", self.allocate_next_intent_seq());
        let intent = EffectIntent {
            birth_era,
            intent_id: intent_id.clone(),
            kind: kind.clone(),
            params,
            cap_ref: cap_ref.clone(),
            origin,
        };
        let grant =
            self.base
                .capabilities
                .get(&cap_ref)
                .ok_or_else(|| WorldError::CapabilityMissing {
                    cap_ref: cap_ref.clone(),
                })?;
        if grant.is_expired(self.base.state.time) {
            return Err(WorldError::CapabilityExpired { cap_ref });
        }
        if !grant.allows(&kind) {
            return Err(WorldError::CapabilityNotAllowed { cap_ref, kind });
        }

        let decision = self.base.policies.decide(&intent);
        self.append_event(WorldEventBody::PolicyDecisionRecorded(
            PolicyDecisionRecord::from_intent(&intent, decision.clone()),
        ))?;
        if !decision.is_allowed() {
            return Err(WorldError::PolicyDenied {
                intent_id,
                reason: decision
                    .reason()
                    .unwrap_or_else(|| "policy_deny".to_string()),
            });
        }
        Ok(intent)
    }

    pub(super) fn state_hash(&self) -> Result<String, WorldError> {
        let overlay = CommandStateOverlay {
            module_states: &self.module_states,
            resources: &self.resource_updates,
            agents: &self.agent_updates,
        };
        let projection = WorldStateProjection::borrowed(&self.base.state)
            .with_command_overlay(overlay)
            .with_module_visual_entities_overlay(&self.module_visual_entities);
        let projection = if self.control.is_indexed() {
            projection.with_command_agent_resources(&self.agent_resource_updates)
        } else {
            projection
        };
        canonical_hash(&projection)
            .map_err(|error| super::capability_authorization::deny(format!("state hash: {error}")))
    }

    /// The paid opt-in command uses the original canonical-CBOR state hash,
    /// with the same real overlays and retained-history validation.
    pub(in crate::world) fn indexed_state_hash<R, W, C>(
        &self,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    ) -> Result<
        oasis7_proto::memory_budget::ReservedValue<String>,
        crate::world::effect_event_stage::StageError,
    >
    where
        R: oasis7_formal_protocol::incremental_state::MerkleNodeReader
            + oasis7_formal_protocol::incremental_value::ValueNodeReader,
        W: oasis7_formal_protocol::incremental_value::ValueNodeWriter,
        C: FnMut() -> bool,
    {
        use crate::world::effect_event_stage::StageError;
        control.with_io(|_, _, _, ctx| {
            ctx.contribute(|ctx| {
                let validation =
                    World::admit_state_rotation_validation(&self.base.state, ctx, 1, 0)?;
                let overlay = CommandStateOverlay {
                    module_states: &self.module_states,
                    resources: &self.resource_updates,
                    agents: &self.agent_updates,
                };
                let projection = WorldStateProjection::borrowed(validation.state())
                    .with_command_overlay(overlay)
                    .with_module_visual_entities_overlay(&self.module_visual_entities)
                    .with_command_agent_resources(&self.agent_resource_updates);
                let result = ctx
                    .canonical_sha256(&projection)
                    .map_err(StageError::Control);
                validation.finish(result)
            })
        })
    }

    pub(super) fn consensus_state_root_hash(&self) -> Result<String, WorldError> {
        if self.control.is_indexed() {
            return self.base.state_root_hash_with_indexed_command_overlay(
                CommandStateOverlay {
                    module_states: &self.module_states,
                    resources: &self.resource_updates,
                    agents: &self.agent_updates,
                },
                &self.module_visual_entities,
                &self.agent_resource_updates,
            );
        }
        self.base
            .state_root_hash_with_command_and_module_visual_overlay(
                CommandStateOverlay {
                    module_states: &self.module_states,
                    resources: &self.resource_updates,
                    agents: &self.agent_updates,
                },
                &self.module_visual_entities,
            )
    }

    pub(super) fn call_module_raw(
        &mut self,
        module_id: &str,
        trace_id: &str,
        input: Vec<u8>,
        manifest: &ModuleManifest,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<ModuleOutput, ModuleCallFailure> {
        let wasm_hash = manifest.wasm_hash.clone();
        // Keep the process-local cache in the stage as well.  A failed command
        // discards its cache insert, while a successful command installs the
        // same cache projection the legacy clone path would have published.
        let bytes: Arc<[u8]> = if let Some(artifact) = self.module_cache.get(&wasm_hash) {
            artifact.bytes
        } else {
            let bytes = self
                .base
                .module_artifact_bytes
                .get(&wasm_hash)
                .cloned()
                .ok_or_else(|| ModuleCallFailure {
                    module_id: module_id.to_string(),
                    trace_id: trace_id.to_string(),
                    code: ModuleCallErrorCode::SandboxUnavailable,
                    detail: format!(
                        "load module failed: {:?}",
                        WorldError::ModuleChangeInvalid {
                            reason: format!("module artifact bytes missing {wasm_hash}"),
                        }
                    ),
                })?;
            self.module_cache.insert(oasis7_wasm_abi::ModuleArtifact {
                wasm_hash: wasm_hash.clone(),
                bytes: bytes.clone(),
            });
            self.module_cache_additions.push(ModuleArtifact {
                wasm_hash: wasm_hash.clone(),
                bytes: bytes.clone(),
            });
            bytes
        };
        let request = ModuleCallRequest {
            module_id: module_id.to_string(),
            wasm_hash,
            trace_id: trace_id.to_string(),
            entrypoint: manifest.kind.entrypoint().to_string(),
            input,
            limits: manifest.limits.clone(),
            wasm_bytes: bytes,
        };
        sandbox.call(&request)
    }

    pub(super) fn append_event(&mut self, body: WorldEventBody) -> Result<u64, WorldError> {
        self.append_event_with_cause(body, None)
    }
    pub(super) fn append_event_with_cause(
        &mut self,
        body: WorldEventBody,
        cause: Option<crate::CausedBy>,
    ) -> Result<u64, WorldError> {
        self.ensure_indexed_event_capacity(1)?;
        self.apply_event_effects(&body)?;
        let (event_id, next_event_id, next_event_id_era) =
            World::preview_next_event_id(self.next_event_id, self.next_event_id_era);
        self.events.push(WorldEvent {
            id: event_id,
            time: self.now,
            caused_by: cause,
            body,
        });
        self.next_event_id = next_event_id;
        self.next_event_id_era = next_event_id_era;
        Ok(event_id)
    }
}

pub(crate) struct TrustedCommandDelta(pub(crate) PreparedTrustedCommand);

#[path = "capability_authorization_command_stage_commit.rs"]
mod stage_commit;
