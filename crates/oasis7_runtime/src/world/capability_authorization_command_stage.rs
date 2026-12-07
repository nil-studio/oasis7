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
#[path = "capability_authorization_module_state.rs"]
mod module_state;
pub(in crate::world) use super::paged_actions::commands::authorization::tick::module_failure::{
    ModuleBusinessErrorParts, PaidModuleBusinessError, PaidModuleVm,
    construct_module_business_error, construct_vm_failure,
};
pub(in crate::world) use module_state::FactoryStateCandidate;
#[path = "paged_command_sandbox.rs"]
mod indexed_sandbox;
#[path = "capability_authorization_module_raw.rs"]
mod module_raw;
pub(in crate::world) use module_raw::OrdinaryRawModuleInput;
#[path = "paged_command_visual.rs"]
mod indexed_visual;
#[path = "capability_authorization_module_charge.rs"]
pub(in crate::world) mod module_charge;
#[path = "capability_authorization_module_event.rs"]
mod module_event;
#[path = "capability_authorization_module_intent.rs"]
mod module_intent;
#[path = "capability_authorization_module_target.rs"]
pub(in crate::world) mod module_target;
#[path = "capability_authorization_rule_output.rs"]
pub(in crate::world) mod rule_output;
pub use indexed_sandbox::PaidCommandWorkerFailure;
pub(super) use indexed_sandbox::{IndexedCommandInput, IndexedCommandSandbox, RawCommandWorker};
pub(in crate::world) use indexed_sandbox::{
    PaidRawModuleFailure, PaidRawModuleOutcome, execute_outcome, execute_outcome_borrowed,
};
#[cfg(test)]
pub(in crate::world) use indexed_sandbox::{run_raw_call, run_raw_outcome};
pub(in crate::world) use indexed_visual::{
    PaidVisualTarget, admit_visual_target, apply_paid_visual_event,
};

#[path = "module_call_ports.rs"]
mod module_call_ports;
pub(super) use module_call_ports::{
    ModuleBusinessFailureView, ModuleCallFailureForTarget, ModuleCallFaultOf, ModuleCallOutput,
    ModuleCallTarget, ModuleManifestView, ModulePreparationFailure, ModulePreparationFaultOf,
    ModuleTraceOwner, ModuleVmFailureView, PreparedPolicyCall, execute_module_call_for_target,
    legacy_module_call_error,
};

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
    pub(super) next_event_id: u64,
    pub(super) next_event_id_era: u64,
    pub(super) next_intent_id: u64,
    pub(super) next_intent_id_era: u64,
    pub(super) journal_events: Vec<WorldEvent>,
    pub(super) journal_events_evicted: u64,
    pub(super) module_tick_schedule: BTreeMap<String, WorldTime>,
    pub(super) module_tick_routing_sample: Option<PreparedModuleTickRoutingSample>,
    pub(in crate::world) consensus_record: Option<super::super::TickConsensusRecord>,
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
    agent_updates: BTreeMap<String, super::super::agent_cell::AgentCell>,
    agent_resource_updates: BTreeMap<String, super::super::state::CommandAgentResourceUpdate>,
    resource_updates: BTreeMap<ResourceKind, i64>,
    control: CommandControl<'a>,
    next_event_id: u64,
    next_event_id_era: u64,
    next_intent_id: u64,
    next_intent_id_era: u64,
    events: Vec<WorldEvent>,
    module_tick_schedule: BTreeMap<String, WorldTime>,
    module_tick_routing_sample: Option<PreparedModuleTickRoutingSample>,
    indexed_allocations: Option<oasis7_proto::memory_budget::MemoryReservation>,
    indexed_seed_fees: Option<indexed_memory::CommandSeedFees>,
    indexed_event_fee: Option<oasis7_proto::memory_budget::MemoryReservation>,
    indexed_visual_extent: usize,
    indexed_resource_patch_bytes: usize,
}

impl<'a> TrustedCommandStage<'a> {
    /// Check this concrete consumer/control pair before any caller allocation.
    pub(in crate::world) fn check_indexed_control<R, W, C>(
        &self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    ) -> Result<(), crate::world::paged_actions::PagedActionError>
    where
        R: oasis7_formal_protocol::incremental_state::MerkleNodeReader
            + oasis7_formal_protocol::incremental_value::ValueNodeReader,
        W: oasis7_formal_protocol::incremental_value::ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let same = matches!(self.control, CommandControl::Indexed(actual)
            if std::ptr::addr_eq(actual, io as &dyn CommandEffectBackend));
        io.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    if !same {
                        return Err(crate::world::paged_actions::PagedActionError::Invalid(
                            "Stage control mismatch",
                        ));
                    }
                    ctx.charge_work(1, 0)?;
                    Ok(())
                })
            })
        })
    }

    pub(in crate::world) fn at_ordinary_tick(
        mut self,
        clock: super::step_staged_clock::TickClockDelta,
    ) -> Self {
        self.now = clock.time();
        self
    }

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

    #[cfg(test)]
    pub(super) fn pending_effects(&self) -> &VecDeque<EffectIntent> {
        self.control.hot_effects()
    }

    pub(super) fn effect_is_durable(&self, reference: &str) -> Result<bool, WorldError> {
        self.control.contains(reference, self.base)
    }
    pub(in crate::world) fn queued_effect_scan_len(&self) -> usize {
        self.events.len()
    }
    pub(super) fn prefix_journal_len(&self) -> Result<usize, WorldError> {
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
            self,
            module_id,
            state_key,
            manifest,
            ModuleTraceOwner::Legacy(trace_id),
            input,
            sandbox,
        )
        .map_err(legacy_module_call_error)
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
        if grant.is_expired(self.now) {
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
            time: Some(self.now),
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
                    time: Some(self.now),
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
                    time: Some(self.now),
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
                    time: Some(self.now),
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
    fn apply_event_effects(
        &mut self,
        body: &WorldEventBody,
        allow_module_failure: bool,
    ) -> Result<(), WorldError> {
        match body {
            WorldEventBody::CapabilityAuthorization(
                CapabilityAuthorizationEvent::CommandCommitted { .. }
                | CapabilityAuthorizationEvent::InvocationContextInstalled { .. }
                | CapabilityAuthorizationEvent::EffectReceiptCommitted { .. },
            ) => {}
            WorldEventBody::ReceiptAppended(_) => {}
            WorldEventBody::PolicyDecisionRecorded(_) => {}
            WorldEventBody::ModuleEmitted(event) => {
                if self.control.is_indexed() {
                    self.apply_indexed_visual_event(event)?;
                } else if let Some(next) = self
                    .base
                    .state
                    .prepare_module_visual_event_at_with_entities(
                        event,
                        self.now,
                        &self.module_visual_entities,
                    )?
                {
                    self.module_visual_entities = next;
                }
            }
            WorldEventBody::ModuleStateUpdated(update) => {
                if let CommandControl::Indexed(io) = self.control {
                    let entries = self
                        .module_states
                        .len()
                        .checked_add(1)
                        .ok_or(WorldError::JournalMismatch)?;
                    let height = usize::BITS as usize - entries.leading_zeros() as usize;
                    let probes = (height + 2)
                        .checked_mul(12)
                        .ok_or(WorldError::JournalMismatch)?;
                    let work = probes
                        .checked_mul(update.module_id.len())
                        .and_then(|n| n.checked_mul(2))
                        .and_then(|n| n.checked_add(update.state.len()))
                        .ok_or(WorldError::JournalMismatch)?;
                    io.charge_work_at_depth(probes as u64, work as u64, 2)?;
                    let bytes =
                        oasis7_proto::memory_budget::requested_btree_bytes::<String, Vec<u8>>(
                            entries,
                        )
                        .and_then(|n| n.checked_add(update.module_id.len()))
                        .and_then(|n| n.checked_add(update.state.len()))
                        .ok_or(WorldError::JournalMismatch)?;
                    self.merge_indexed_fee(io.reserve_owned(bytes)?)?;
                }
                self.module_states
                    .insert(update.module_id.clone(), update.state.clone());
            }
            WorldEventBody::ModuleRuntimeCharged(charge) => {
                self.apply_module_runtime_charge(charge)?;
            }
            WorldEventBody::EffectQueued(intent) => {
                self.push_pending_effect(intent)?;
            }
            WorldEventBody::Domain(crate::DomainEvent::ModuleTickScheduleUpdated {
                instance_id,
                next_tick,
            }) => match next_tick {
                Some(wake) => {
                    self.module_tick_schedule.insert(instance_id.clone(), *wake);
                }
                None => {
                    self.module_tick_schedule.remove(instance_id);
                }
            },
            WorldEventBody::ModuleCallFailed(_) if allow_module_failure => {}
            _ => {
                return Err(super::capability_authorization::deny(
                    "trusted command stage received unsupported event body",
                ));
            }
        }
        Ok(())
    }
    pub(super) fn append_event_with_cause(
        &mut self,
        body: WorldEventBody,
        cause: Option<crate::CausedBy>,
    ) -> Result<u64, WorldError> {
        self.ensure_indexed_event_capacity(1)?;
        self.apply_event_effects(&body, false)?;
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

    pub(super) fn try_charge_module_runtime(
        &mut self,
        module_id: &str,
        trace_id: &str,
        manifest: &ModuleManifest,
        input_bytes: u64,
        output: &ModuleOutput,
    ) -> Result<(), ModuleCallFailure> {
        let Some(payer_agent_id) = self
            .base
            .state
            .module_artifact_owners
            .get(manifest.wasm_hash.as_str())
            .filter(|owner| self.base.state.agents.contains_key(owner.as_str()))
            .cloned()
        else {
            return Ok(());
        };

        let (available_compute, available_electricity) = self
            .agent_updates
            .get(&payer_agent_id)
            .or_else(|| self.base.state.agents.get(&payer_agent_id))
            .map(|cell| {
                (
                    cell.state.resources.get(ResourceKind::Data),
                    cell.state.resources.get(ResourceKind::Electricity),
                )
            })
            .unwrap_or((0, 0));
        let plan = match module_charge::plan_runtime_charge(
            Some(module_charge::RuntimeChargePayer {
                id: &payer_agent_id,
                compute: available_compute,
                electricity: available_electricity,
            }),
            input_bytes,
            output,
        ) {
            module_charge::RuntimeChargeDecision::Skip => return Ok(()),
            module_charge::RuntimeChargeDecision::Insufficient(plan) => {
                return Err(plan.legacy_insufficient(module_id, trace_id));
            }
            module_charge::RuntimeChargeDecision::Charge(plan) => plan,
        };
        let module_charge::RuntimeChargePlan {
            compute,
            electricity,
            input_bytes,
            output_bytes,
            effect_count,
            emit_count,
            payer: _,
        } = plan;
        let charge = ModuleRuntimeChargeEvent {
            module_id: module_id.to_owned(),
            trace_id: trace_id.to_owned(),
            payer_agent_id,
            compute_fee_kind: ResourceKind::Data,
            compute_fee_amount: compute,
            electricity_fee_kind: ResourceKind::Electricity,
            electricity_fee_amount: electricity,
            input_bytes,
            output_bytes,
            effect_count,
            emit_count,
        };
        self.append_event(WorldEventBody::ModuleRuntimeCharged(charge))
            .map_err(|err| ModuleCallFailure {
                module_id: module_id.to_string(),
                trace_id: trace_id.to_string(),
                code: ModuleCallErrorCode::PolicyDenied,
                detail: format!("module runtime fee apply failed: {err:?}"),
            })?;
        Ok(())
    }

    fn push_pending_effect(&mut self, intent: &EffectIntent) -> Result<(), WorldError> {
        self.control.push_effect(intent)
    }

    fn apply_module_runtime_charge(
        &mut self,
        charge: &ModuleRuntimeChargeEvent,
    ) -> Result<(), WorldError> {
        if self.control.is_indexed() {
            return self.apply_indexed_module_runtime_charge(charge);
        }
        if charge.compute_fee_amount < 0 || charge.electricity_fee_amount < 0 {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "module runtime fee must be >= 0: compute={} electricity={}",
                    charge.compute_fee_amount, charge.electricity_fee_amount
                ),
            });
        }
        let mut cell = self
            .agent_updates
            .get(&charge.payer_agent_id)
            .cloned()
            .or_else(|| self.base.state.agents.get(&charge.payer_agent_id).cloned())
            .ok_or_else(|| WorldError::AgentNotFound {
                agent_id: charge.payer_agent_id.clone(),
            })?;
        let available_compute = cell.state.resources.get(charge.compute_fee_kind);
        let available_electricity = cell.state.resources.get(charge.electricity_fee_kind);
        if available_compute < charge.compute_fee_amount {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "module runtime compute fee debit failed: payer={} kind={:?} amount={} err=Insufficient",
                    charge.payer_agent_id, charge.compute_fee_kind, charge.compute_fee_amount
                ),
            });
        }
        if available_electricity < charge.electricity_fee_amount {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "module runtime electricity fee debit failed: payer={} kind={:?} amount={} err=Insufficient",
                    charge.payer_agent_id,
                    charge.electricity_fee_kind,
                    charge.electricity_fee_amount
                ),
            });
        }
        if charge.compute_fee_amount > 0 {
            cell.state
                .resources
                .remove(charge.compute_fee_kind, charge.compute_fee_amount)
                .map_err(|err| WorldError::ResourceBalanceInvalid {
                    reason: format!(
                        "module runtime compute fee debit failed: payer={} kind={:?} amount={} err={err:?}",
                        charge.payer_agent_id,
                        charge.compute_fee_kind,
                        charge.compute_fee_amount
                    ),
                })?;
        }
        if charge.electricity_fee_amount > 0 {
            cell.state
                .resources
                .remove(charge.electricity_fee_kind, charge.electricity_fee_amount)
                .map_err(|err| WorldError::ResourceBalanceInvalid {
                    reason: format!(
                        "module runtime electricity fee debit failed: payer={} kind={:?} amount={} err={err:?}",
                        charge.payer_agent_id,
                        charge.electricity_fee_kind,
                        charge.electricity_fee_amount
                    ),
                })?;
        }
        cell.last_active = self.now;
        self.agent_updates
            .insert(charge.payer_agent_id.clone(), cell);
        self.add_resource_update(charge.compute_fee_kind, charge.compute_fee_amount);
        self.add_resource_update(charge.electricity_fee_kind, charge.electricity_fee_amount);
        Ok(())
    }

    fn add_resource_update(&mut self, kind: ResourceKind, amount: i64) {
        if amount <= 0 {
            return;
        }
        let current = self
            .resource_updates
            .get(&kind)
            .copied()
            .unwrap_or_else(|| self.base.state.resources.get(&kind).copied().unwrap_or(0));
        self.resource_updates
            .insert(kind, current.saturating_add(amount));
    }

    pub(super) fn prepare(self, state_root: String) -> Result<PreparedTrustedCommand, WorldError> {
        self.control.require_hot()?;
        let (journal_events, overflow) = self.journal_projection();
        let tick_events: Vec<WorldEvent> = journal_events
            .iter()
            .filter(|event| event.time == self.now)
            .cloned()
            .collect();
        let consensus_record = self.base.build_tick_consensus_record_for_prepared_events(
            self.now,
            tick_events.as_slice(),
            state_root.as_str().to_string(),
        )?;
        self.base
            .validate_tick_consensus_candidate_for_prepared_publication(
                &consensus_record,
                tick_events.as_slice(),
                state_root.as_str(),
            )?;
        Ok(PreparedTrustedCommand {
            base_head: self.base_head.ok_or(WorldError::JournalMismatch)?,
            module_cache_additions: self.module_cache_additions,
            module_states: self.module_states,
            module_visual_entities: self.module_visual_entities,
            agent_updates: self.agent_updates,
            resource_updates: self.resource_updates,
            control: self.control.finish_hot()?,
            next_event_id: self.next_event_id,
            next_event_id_era: self.next_event_id_era,
            next_intent_id: self.next_intent_id,
            next_intent_id_era: self.next_intent_id_era,
            journal_events,
            journal_events_evicted: overflow as u64,
            module_tick_schedule: self.module_tick_schedule,
            module_tick_routing_sample: self.module_tick_routing_sample,
            consensus_record: Some(consensus_record),
            capability_authorization: None,
        })
    }

    pub(super) fn prepare_tick_route(
        self,
        routed: Result<usize, WorldError>,
    ) -> Result<Option<(usize, PreparedTrustedCommand)>, WorldError> {
        self.control.require_hot()?;
        match routed {
            Ok(invoked) => {
                let (journal_events, overflow) = self.journal_projection();
                Ok(Some((
                    invoked,
                    PreparedTrustedCommand {
                        base_head: self.base_head.ok_or(WorldError::JournalMismatch)?,
                        module_cache_additions: self.module_cache_additions,
                        module_states: self.module_states,
                        module_visual_entities: self.module_visual_entities,
                        agent_updates: self.agent_updates,
                        resource_updates: self.resource_updates,
                        control: self.control.finish_hot()?,
                        next_event_id: self.next_event_id,
                        next_event_id_era: self.next_event_id_era,
                        next_intent_id: self.next_intent_id,
                        next_intent_id_era: self.next_intent_id_era,
                        journal_events,
                        journal_events_evicted: overflow as u64,
                        module_tick_schedule: self.module_tick_schedule,
                        module_tick_routing_sample: self.module_tick_routing_sample,
                        consensus_record: None,
                        capability_authorization: None,
                    },
                )))
            }
            Err(error) => Err(error),
        }
    }

    fn journal_projection(&self) -> (Vec<WorldEvent>, usize) {
        let mut journal_events = self.base.journal.events.clone();
        journal_events.extend(self.events.iter().cloned());
        let max_len = self.base.runtime_memory_limits.max_journal_events.max(1);
        let overflow = journal_events.len().saturating_sub(max_len);
        if overflow > 0 {
            journal_events.drain(0..overflow);
        }
        (journal_events, overflow)
    }
}

impl ModuleCallTarget for TrustedCommandStage<'_> {
    type Output = ModuleOutput;
    type Backend<'backend> = dyn ModuleSandbox + 'backend;
    type Manifest = ModuleManifest;
    type Hash = String;
    type Intent = EffectIntent;
    type Scratch = ();
    type Input = Vec<u8>;
    type VmFailure = ModuleCallFailure;
    type BusinessFailure = WorldError;
    type FatalError = WorldError;

    fn reserve_module_call_scratch(
        &mut self,
        _count: usize,
        _element_bytes: usize,
    ) -> Result<(), WorldError> {
        self.control.require_hot()
    }

    fn active_manifest_for_call(
        &self,
        module_id: &str,
    ) -> Result<ModuleManifest, ModulePreparationFaultOf<Self>> {
        self.base
            .active_module_manifest(module_id)
            .cloned()
            .map_err(ModulePreparationFailure::Business)
    }

    fn current_manifest_hash_for_call(&self) -> Result<Self::Hash, ModulePreparationFaultOf<Self>> {
        self.base
            .current_manifest_hash()
            .map_err(ModulePreparationFailure::Business)
    }

    fn state_time_for_call(&self) -> WorldTime {
        self.now
    }

    fn journal_height_for_call(&self) -> u64 {
        self.base.journal.events.len() as u64 + self.events.len() as u64
    }

    fn call_module_raw_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        input: Vec<u8>,
        manifest: &ModuleManifest,
        sandbox: &mut Self::Backend<'_>,
    ) -> Result<ModuleOutput, ModuleCallFaultOf<Self>> {
        self.control
            .require_hot()
            .map_err(ModuleCallFailureForTarget::Fatal)?;
        self.call_module_raw(module_id, trace_id, input, manifest, sandbox)
            .map_err(ModuleCallFailureForTarget::Vm)
    }

    fn module_call_failed_for_call(
        &mut self,
        _failure: &ModuleCallFailure,
    ) -> Result<(), WorldError> {
        // The original staged Hot call publishes no failure event here; its
        // real outer publication boundary records a failed attempt once.
        self.control.require_hot()
    }

    fn prepare_policy_hook_input_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        policy_module_id: &str,
        manifest: &ModuleManifest,
        effect: &oasis7_wasm_abi::ModuleEffectIntent,
        resolved_cap_ref: &str,
    ) -> Result<PreparedPolicyCall<Vec<u8>>, ModuleCallFaultOf<Self>> {
        self.control
            .require_hot()
            .map_err(ModuleCallFailureForTarget::Fatal)?;
        super::module_runtime::prepare_legacy_policy_hook_input(
            self,
            module_id,
            trace_id,
            policy_module_id,
            manifest,
            effect,
            resolved_cap_ref,
        )
    }
    fn append_module_state_for_call(
        &mut self,
        state_key: &str,
        trace_id: &str,
        state: &[u8],
    ) -> Result<u64, WorldError> {
        self.append_event(WorldEventBody::ModuleStateUpdated(
            oasis7_wasm_abi::ModuleStateUpdate {
                module_id: state_key.to_owned(),
                trace_id: trace_id.to_owned(),
                state: state.to_vec(),
            },
        ))
    }

    fn append_module_emit_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        kind: &str,
        payload: &JsonValue,
    ) -> Result<u64, WorldError> {
        self.append_event(WorldEventBody::ModuleEmitted(
            oasis7_wasm_abi::ModuleEmitEvent {
                module_id: module_id.to_owned(),
                trace_id: trace_id.to_owned(),
                kind: kind.to_owned(),
                payload: payload.clone(),
            },
        ))
    }

    fn append_module_effect_for_call(&mut self, intent: EffectIntent) -> Result<u64, WorldError> {
        self.append_event(WorldEventBody::EffectQueued(intent))
    }

    fn module_call_rejected_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        code: ModuleCallErrorCode,
        detail: std::fmt::Arguments<'_>,
    ) -> Result<ModuleCallFailure, WorldError> {
        self.control.require_hot()?;
        Ok(ModuleCallFailure {
            module_id: module_id.to_owned(),
            trace_id: trace_id.to_owned(),
            code,
            detail: detail.to_string(),
        })
    }

    fn try_charge_module_runtime_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        manifest: &ModuleManifest,
        input_bytes: u64,
        output: &ModuleOutput,
    ) -> Result<(), ModuleCallFaultOf<Self>> {
        self.control
            .require_hot()
            .map_err(ModuleCallFailureForTarget::Fatal)?;
        self.try_charge_module_runtime(module_id, trace_id, manifest, input_bytes, output)
            .map_err(ModuleCallFailureForTarget::Vm)
    }

    fn build_effect_intent_for_call(
        &mut self,
        kind: &str,
        params: &JsonValue,
        cap_ref: &str,
        module_id: &str,
    ) -> Result<EffectIntent, ModulePreparationFaultOf<Self>> {
        self.control
            .require_hot()
            .map_err(ModulePreparationFailure::Fatal)?;
        self.build_effect_intent(
            kind.to_owned(),
            params.clone(),
            cap_ref.to_owned(),
            EffectOrigin::Module {
                module_id: module_id.to_owned(),
            },
        )
        .map_err(ModulePreparationFailure::Business)
    }
}

impl PreparedTrustedCommand {
    pub(super) fn with_capability_authorization_projection(
        mut self,
        mut projection: PreparedCapabilityAuthorizationProjection,
    ) -> Self {
        self.control.replace_links(std::mem::take(
            &mut projection.capability_effect_receipt_links,
        ));
        self.capability_authorization = Some(projection);
        self
    }

    pub(super) fn apply_fields_infallible(self, world: &mut World) {
        for artifact in self.module_cache_additions {
            world.module_cache.insert(artifact);
        }
        for (module_id, state) in self.module_states {
            world.state.module_states.insert(module_id, state);
        }
        world.state.module_visual_entities = self.module_visual_entities;
        for (agent_id, cell) in self.agent_updates {
            world.state.agents.insert(agent_id, cell);
        }
        for (kind, amount) in self.resource_updates {
            world.state.resources.insert(kind, amount);
        }
        RootInstallContext::new(world).install_control(self.control);
        world.next_event_id = self.next_event_id;
        world.next_event_id_era = self.next_event_id_era;
        world.next_intent_id = self.next_intent_id;
        world.next_intent_id_era = self.next_intent_id_era;
        world.journal.events = self.journal_events;
        world.module_tick_schedule = self.module_tick_schedule;
        if let Some(sample) = self.module_tick_routing_sample {
            world.record_module_tick_routing_metrics(
                sample.schedule_len,
                sample.due_count,
                sample.invoked_count,
                sample.missing_invocation_count,
                sample.oldest_overdue_ticks,
                sample.duration,
            );
        }
        world.runtime_backpressure_stats.journal_events_evicted = world
            .runtime_backpressure_stats
            .journal_events_evicted
            .saturating_add(self.journal_events_evicted);
        if let Some(projection) = self.capability_authorization {
            world.capability_grants_v2 = projection.capability_grants_v2;
            world.capability_nonce_records = projection.capability_nonce_records;
            world.capability_authorization_receipts = projection.capability_authorization_receipts;
            world.capability_budget_accounts = projection.capability_budget_accounts;
            if let Some(contexts) = projection.capability_invocation_contexts {
                world.capability_invocation_contexts = contexts;
            }
            world.capability_authorization_root = projection.capability_authorization_root;
        }
    }

    pub(super) fn install(mut self, world: &mut World) -> Result<(), WorldError> {
        let base_head = self.base_head.clone();
        let consensus_record = self.consensus_record.take();
        super::transition::PreparedStagedCommit::new(
            base_head,
            consensus_record,
            TrustedCommandDelta(self),
        )
        .install_confirmed(
            world,
            super::transition::DurableCommitConfirmation::Confirmed,
        )
        .map_err(super::transition::TransitionReject::into_world_error)
    }
}

pub(crate) struct TrustedCommandDelta(pub(crate) PreparedTrustedCommand);

impl SubsystemDelta for TrustedCommandDelta {
    fn apply_infallible(self, ctx: &mut RootInstallContext<'_>) {
        self.0.apply_fields_infallible(ctx.world_mut());
    }
}
