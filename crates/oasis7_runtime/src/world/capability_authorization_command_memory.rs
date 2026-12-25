//! Concrete owned seeds for the indexed command stage. This admits the new
//! copies, not the external sandbox output or the old Hot World allocation.
use super::command_control::CommandEffectBackend;
use super::*;
use oasis7_proto::memory_budget::{MemoryReservation, requested_btree_bytes};
use std::mem::size_of;

type Result<T> = std::result::Result<T, WorldError>;
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or(WorldError::JournalMismatch)
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or(WorldError::JournalMismatch)
}
pub(super) fn artifact_backing_bytes(length: usize) -> Result<usize> {
    // Qualified std Arc<[u8]>: two usize counters, then the byte slice,
    // including the actual allocation layout's trailing alignment padding.
    let payload =
        std::alloc::Layout::array::<u8>(length).map_err(|_| WorldError::JournalMismatch)?;
    let (layout, _) = std::alloc::Layout::new::<[usize; 2]>()
        .extend(payload)
        .map_err(|_| WorldError::JournalMismatch)?;
    Ok(layout.pad_to_align().size())
}
fn tree<K, V>(n: usize) -> Result<usize> {
    requested_btree_bytes::<K, V>(n).ok_or(WorldError::JournalMismatch)
}
fn text(io: &dyn CommandEffectBackend, value: &str, depth: usize) -> Result<usize> {
    io.charge_work_at_depth(1, value.len() as u64, depth)?;
    Ok(value.len())
}
fn visual(io: &dyn CommandEffectBackend, value: &ModuleVisualEntity) -> Result<usize> {
    use oasis7_agent_api::world_entity::ModuleVisualAnchor;
    let ModuleVisualEntity {
        entity_id,
        module_id,
        kind,
        label,
        anchor,
    } = value;
    let mut bytes = 0;
    for value in [entity_id, module_id, kind] {
        bytes = add(bytes, text(io, value, 2)?)?;
    }
    if let Some(value) = label {
        bytes = add(bytes, text(io, value, 2)?)?;
    }
    match anchor {
        ModuleVisualAnchor::Agent { agent_id } => bytes = add(bytes, text(io, agent_id, 3)?)?,
        ModuleVisualAnchor::Location { location_id } => {
            bytes = add(bytes, text(io, location_id, 3)?)?
        }
        ModuleVisualAnchor::Absolute { pos: _ } => io.charge_work_at_depth(4, 0, 3)?,
    }
    Ok(bytes)
}

// Values precede the fee, including on a failed constructor/unwind. Stage
// transfers the fee before its infallible field moves, then keeps it last.
pub(super) struct CommandSeed {
    pub cache: oasis7_wasm_abi::ModuleCache,
    pub visuals: BTreeMap<String, ModuleVisualEntity>,
    pub schedule: BTreeMap<String, WorldTime>,
    pub fees: CommandSeedFees,
    pub fee: MemoryReservation,
}
pub(in crate::world) struct CommandSeedFees {
    pub cache: MemoryReservation,
    pub visuals: MemoryReservation,
    pub schedule: MemoryReservation,
    pub resources: MemoryReservation,
}
impl CommandSeed {
    pub(super) fn new(
        cache: &oasis7_wasm_abi::ModuleCache,
        visuals: &BTreeMap<String, ModuleVisualEntity>,
        schedule: &BTreeMap<String, WorldTime>,
        io: &dyn CommandEffectBackend,
    ) -> Result<Self> {
        let n = cache.len();
        for count in [n, visuals.len(), schedule.len()] {
            let visits = mul(count, 2)?
                .checked_add(1)
                .ok_or(WorldError::JournalMismatch)?;
            io.charge_work_at_depth(
                u64::try_from(visits).map_err(|_| WorldError::JournalMismatch)?,
                0,
                1,
            )?;
        }
        // The actual cache owns three BTree maps. The iterator does not clone
        // an Arc or touch recency; cloning below preserves all three maps and
        // the next-recency counter rather than reconstructing their contents.
        let mut bytes = 0;
        bytes = add(bytes, tree::<String, ModuleArtifact>(n)?)?;
        bytes = add(bytes, tree::<String, u128>(n)?)?;
        bytes = add(bytes, tree::<u128, String>(n)?)?;
        for (key, artifact) in cache.iter() {
            bytes = add(bytes, mul(text(io, key, 2)?, 3)?)?;
            bytes = add(bytes, text(io, &artifact.wasm_hash, 2)?)?;
            // The cloned cache retains the artifact Arc through installation.
            // Charge its byte allocation as well as the two Arc counters;
            // do not assume that a shared Hot reference pays a new owner.
            bytes = add(bytes, artifact_backing_bytes(artifact.bytes.len())?)?;
            io.charge_work_at_depth(1, artifact.bytes.len() as u64, 2)?;
        }
        let cache_fee = io.reserve_owned(bytes)?;
        bytes = tree::<String, ModuleVisualEntity>(visuals.len())?;
        for (key, value) in visuals {
            bytes = add(bytes, add(text(io, key, 1)?, visual(io, value)?)?)?;
        }
        let visual_fee = io.reserve_owned(bytes)?;
        bytes = tree::<String, WorldTime>(schedule.len())?;
        for key in schedule.keys() {
            bytes = add(bytes, text(io, key, 1)?)?;
        }
        let schedule_fee = io.reserve_owned(bytes)?;
        let resource_fee = io.reserve_owned(tree::<ResourceKind, i64>(2)?)?;
        let fee = io.reserve_owned(size_of::<Self>())?;
        Ok(Self {
            cache: cache.clone(),
            visuals: visuals.clone(),
            schedule: schedule.clone(),
            fees: CommandSeedFees {
                cache: cache_fee,
                visuals: visual_fee,
                schedule: schedule_fee,
                resources: resource_fee,
            },
            fee,
        })
    }
}

/// Prepared command values only. No borrowed World, independent journal
/// candidate, control projection, authorization grant, or seal is embedded.
pub(in crate::world) struct IndexedCommandParts {
    pub module_cache: oasis7_wasm_abi::ModuleCache,
    pub module_states: BTreeMap<String, Vec<u8>>,
    pub module_visual_entities: BTreeMap<String, ModuleVisualEntity>,
    pub agent_updates: BTreeMap<String, super::super::super::agent_cell::AgentCell>,
    pub agent_resource_updates:
        BTreeMap<String, super::super::super::state::CommandAgentResourceUpdate>,
    pub resource_updates: BTreeMap<ResourceKind, i64>,
    pub module_tick_schedule: BTreeMap<String, WorldTime>,
    pub module_tick_routing_sample: Option<PreparedModuleTickRoutingSample>,
    pub next_intent_id: u64,
    pub next_intent_id_era: u64,
    pub events: Vec<WorldEvent>,
    pub event_parent: crate::world::effect_event_stage::EffectEventParent,
    pub event_fee: Option<MemoryReservation>,
    pub seed_fees: CommandSeedFees,
    pub fee: MemoryReservation,
}
impl<'a> TrustedCommandStage<'a> {
    pub(in crate::world) fn new_indexed(
        base: &'a World,
        backend: &'a dyn CommandEffectBackend,
    ) -> Result<Self> {
        Self::new_indexed_at(base, base.state.time, backend)
    }

    pub(in crate::world) fn new_indexed_at(
        base: &'a World,
        now: crate::WorldTime,
        backend: &'a dyn CommandEffectBackend,
    ) -> Result<Self> {
        Self::from_seed(
            base,
            now,
            backend,
            CommandSeed::new(
                &base.module_cache,
                &base.state.module_visual_entities,
                &base.module_tick_schedule,
                backend,
            )?,
        )
    }

    /// Trial owns its cache, events and fee patches. It borrows the same
    /// World; reducer and actor inputs are lent from the live parent separately.
    pub(super) fn factory_trial(&self) -> Result<Self> {
        let CommandControl::Indexed(backend) = self.control else {
            return Err(WorldError::JournalMismatch);
        };
        let seed = CommandSeed::new(
            &self.module_cache,
            &self.module_visual_entities,
            &self.module_tick_schedule,
            backend,
        )?;
        let mut trial = Self::from_seed(self.base, self.now, backend, seed)?;
        trial.next_event_id = self.next_event_id;
        trial.next_event_id_era = self.next_event_id_era;
        trial.next_intent_id = self.next_intent_id;
        trial.next_intent_id_era = self.next_intent_id_era;
        trial.indexed_visual_extent = self.indexed_visual_extent;
        backend.charge_work_at_depth(8, 128, 1)?;
        trial.resource_updates = self.resource_updates.clone();
        Ok(trial)
    }
    fn from_seed(
        base: &'a World,
        now: crate::WorldTime,
        backend: &'a dyn CommandEffectBackend,
        seed: CommandSeed,
    ) -> Result<Self> {
        let CommandSeed {
            cache,
            visuals,
            schedule,
            fees,
            fee,
        } = seed;
        Ok(Self {
            base,
            now,
            base_head: None,
            module_cache: cache,
            module_cache_additions: Vec::new(),
            module_states: BTreeMap::new(),
            module_visual_entities: visuals,
            agent_updates: BTreeMap::new(),
            agent_resource_updates: BTreeMap::new(),
            resource_updates: BTreeMap::new(),
            control: CommandControl::indexed(backend),
            durable_effect_outbox_updates: BTreeMap::new(),
            escrow_holds_updates: BTreeMap::new(),
            institution_execution_receipt_updates: BTreeMap::new(),
            next_event_id: base.next_event_id,
            next_event_id_era: base.next_event_id_era,
            next_intent_id: base.next_intent_id,
            next_intent_id_era: base.next_intent_id_era,
            events: Vec::new(),
            module_tick_schedule: schedule,
            module_tick_routing_sample: None,
            indexed_allocations: Some(fee),
            indexed_seed_fees: Some(fees),
            indexed_event_fee: None,
            indexed_visual_extent: base.state.module_visual_entities.len(),
            indexed_resource_patch_bytes: 0,
        })
    }
    pub(in crate::world) fn into_indexed_parts(mut self) -> Result<IndexedCommandParts> {
        if self.base_head.is_some() {
            return Err(WorldError::JournalMismatch);
        }
        // Execution-cache hits touch recency, but the legacy command install
        // only applies cache misses to the original cache. Preserve that exact
        // behavior; moving the execution cache would persist discarded hits.
        let backend = match self.control {
            CommandControl::Indexed(backend) => backend,
            CommandControl::Hot(_) => return Err(WorldError::JournalMismatch),
        };
        let n = add(
            self.base.module_cache.len(),
            self.module_cache_additions.len(),
        )?;
        backend.charge_work_at_depth(add(mul(n, 2)?, 1)? as u64, 0, 1)?;
        let mut bytes = add(
            tree::<String, ModuleArtifact>(n)?,
            add(tree::<String, u128>(n)?, tree::<u128, String>(n)?)?,
        )?;
        for (key, artifact) in self.base.module_cache.iter() {
            bytes = add(
                bytes,
                add(
                    mul(text(backend, key, 2)?, 3)?,
                    add(
                        text(backend, &artifact.wasm_hash, 2)?,
                        artifact_backing_bytes(artifact.bytes.len())?,
                    )?,
                )?,
            )?;
        }
        for artifact in &self.module_cache_additions {
            bytes = add(
                bytes,
                add(
                    mul(text(backend, &artifact.wasm_hash, 2)?, 4)?,
                    artifact_backing_bytes(artifact.bytes.len())?,
                )?,
            )?;
        }
        // Includes the transient key/artifact copies and three-tree insert
        // comparisons, even when an insertion immediately evicts an old key.
        let height = usize::BITS as usize - n.max(1).leading_zeros() as usize;
        let probes = mul(add(height, 2)?, 72)?;
        for artifact in &self.module_cache_additions {
            backend.charge_work_at_depth(
                probes as u64,
                mul(mul(probes, artifact.wasm_hash.len())?, 2)? as u64,
                2,
            )?;
        }
        let fee = backend.reserve_owned(bytes)?;
        let mut installed = self.base.module_cache.clone();
        for artifact in &self.module_cache_additions {
            installed.insert(artifact.clone());
        }
        let execution = std::mem::replace(&mut self.module_cache, installed);
        drop(execution);
        let previous = std::mem::replace(
            &mut self
                .indexed_seed_fees
                .as_mut()
                .ok_or(WorldError::JournalMismatch)?
                .cache,
            fee,
        );
        drop(previous);
        Ok(IndexedCommandParts {
            module_cache: self.module_cache,
            module_states: self.module_states,
            module_visual_entities: self.module_visual_entities,
            agent_updates: self.agent_updates,
            agent_resource_updates: self.agent_resource_updates,
            resource_updates: self.resource_updates,
            module_tick_schedule: self.module_tick_schedule,
            module_tick_routing_sample: self.module_tick_routing_sample,
            next_intent_id: self.next_intent_id,
            next_intent_id_era: self.next_intent_id_era,
            events: self.events,
            event_parent: crate::world::effect_event_stage::EffectEventParent::of(self.base),
            event_fee: self.indexed_event_fee,
            seed_fees: self.indexed_seed_fees.ok_or(WorldError::JournalMismatch)?,
            fee: self
                .indexed_allocations
                .ok_or(WorldError::JournalMismatch)?,
        })
    }
}

impl TrustedCommandStage<'_> {
    pub(super) fn ensure_indexed_event_capacity(&mut self, additional: usize) -> Result<()> {
        let CommandControl::Indexed(io) = self.control else {
            return Ok(());
        };
        let capacity = self
            .events
            .len()
            .checked_add(additional)
            .ok_or(WorldError::JournalMismatch)?;
        if capacity <= self.events.capacity() {
            return Ok(());
        }
        let bytes = mul(capacity, size_of::<WorldEvent>())?;
        io.charge_work_at_depth(capacity as u64, 0, 1)?;
        let fee = io.reserve_owned(bytes)?;
        let mut candidate = Vec::with_capacity(capacity);
        if candidate.capacity() > capacity {
            return Err(WorldError::JournalMismatch);
        }
        candidate.append(&mut self.events);
        let old = std::mem::replace(&mut self.events, candidate);
        drop(old);
        drop(self.indexed_event_fee.replace(fee));
        Ok(())
    }
    pub(super) fn reserve_indexed_output_events(
        &mut self,
        output: &oasis7_wasm_abi::ModuleOutput,
    ) -> Result<()> {
        let count = output
            .effects
            .len()
            .checked_mul(2)
            .and_then(|n| n.checked_add(output.emits.len()))
            .and_then(|n| n.checked_add(usize::from(output.new_state.is_some())))
            // One runtime charge, one authorization commit, and optional
            // invocation context. No manifest maximum is used as a size.
            .and_then(|n| n.checked_add(3))
            .ok_or(WorldError::JournalMismatch)?;
        self.ensure_indexed_event_capacity(count)
    }
    pub(super) fn apply_indexed_module_runtime_charge(
        &mut self,
        charge: &ModuleRuntimeChargeEvent,
    ) -> Result<()> {
        let CommandControl::Indexed(io) = self.control else {
            return Err(WorldError::JournalMismatch);
        };
        let base = self.base;
        let count = base
            .state
            .agents
            .len()
            .max(self.agent_resource_updates.len());
        let height = usize::BITS as usize - count.max(1).leading_zeros() as usize;
        let comparisons = mul(height + 2, 24)?;
        io.charge_work_at_depth(
            comparisons as u64,
            mul(comparisons, mul(charge.payer_agent_id.len(), 2)?)? as u64,
            1,
        )?;
        let current = self
            .agent_resource_updates
            .get(&charge.payer_agent_id)
            .map(|value| &value.resources)
            .or_else(|| {
                base.state
                    .agents
                    .get(&charge.payer_agent_id)
                    .map(|value| &value.state.resources)
            });
        let Some(current) = current else {
            io.charge_work_at_depth(1, charge.payer_agent_id.len() as u64, 1)?;
            let fee =
                io.reserve_owned(add(size_of::<WorldError>(), charge.payer_agent_id.len())?)?;
            return Err(io.retain_world_error(
                WorldError::AgentNotFound {
                    agent_id: charge.payer_agent_id.clone(),
                },
                fee,
            ));
        };
        // ResourceKind is closed to Data/Electricity. Preserve every original
        // entry (including public legacy zero/negative balances), not just the
        // two fields which this event happens to debit.
        io.charge_work_at_depth(current.amounts.len() as u64 + 1, 0, 2)?;
        let bytes = add(
            tree::<ResourceKind, i64>(current.amounts.len())?,
            add(
                charge.payer_agent_id.len(),
                tree::<String, super::super::super::state::CommandAgentResourceUpdate>(
                    self.agent_resource_updates.len() + 1,
                )?,
            )?,
        )?;
        let fee = io.reserve_owned(bytes)?;
        let mut resources = current.clone();
        self.merge_indexed_fee(fee)?;
        let failure = if charge.compute_fee_amount < 0 || charge.electricity_fee_amount < 0 {
            Some("module runtime fee must be nonnegative")
        } else if resources.get(charge.compute_fee_kind) < charge.compute_fee_amount {
            Some("module runtime compute fee debit failed")
        } else if resources.get(charge.electricity_fee_kind) < charge.electricity_fee_amount {
            Some("module runtime electricity fee debit failed")
        } else {
            None
        };
        if let Some(message) = failure {
            // Keep the original Hot diagnostics, including the selected payer
            // and resource kinds, in the paid error owner returned to callers.
            let bytes = add(charge.payer_agent_id.len(), 384)?;
            io.charge_work_at_depth(1, bytes as u64, 1)?;
            let fee = io.reserve_owned(add(size_of::<WorldError>(), bytes)?)?;
            let mut reason = String::with_capacity(bytes);
            use std::fmt::Write;
            if charge.compute_fee_amount < 0 || charge.electricity_fee_amount < 0 {
                write!(&mut reason, "module runtime fee must be >= 0: compute={} electricity={}", charge.compute_fee_amount, charge.electricity_fee_amount)
            } else if message == "module runtime compute fee debit failed" {
                write!(&mut reason, "module runtime compute fee debit failed: payer={} kind={:?} amount={} err=Insufficient", charge.payer_agent_id, charge.compute_fee_kind, charge.compute_fee_amount)
            } else {
                write!(&mut reason, "module runtime electricity fee debit failed: payer={} kind={:?} amount={} err=Insufficient", charge.payer_agent_id, charge.electricity_fee_kind, charge.electricity_fee_amount)
            }.expect("String write");
            return Err(io.retain_world_error(WorldError::ResourceBalanceInvalid { reason }, fee));
        }
        for (kind, amount) in [
            (charge.compute_fee_kind, charge.compute_fee_amount),
            (charge.electricity_fee_kind, charge.electricity_fee_amount),
        ] {
            if amount > 0
                && let Err(error) = resources.remove(kind, amount)
            {
                let bytes = add(charge.payer_agent_id.len(), 384)?;
                io.charge_work_at_depth(1, bytes as u64, 1)?;
                let fee = io.reserve_owned(add(size_of::<WorldError>(), bytes)?)?;
                let mut reason = String::with_capacity(bytes);
                use std::fmt::Write;
                // The second debit can fail when both configured kinds
                // are identical. Preserve the old typed StockError text.
                write!(&mut reason, "module runtime electricity fee debit failed: payer={} kind={:?} amount={} err={error:?}", charge.payer_agent_id, kind, amount).expect("String write");
                return Err(
                    io.retain_world_error(WorldError::ResourceBalanceInvalid { reason }, fee)
                );
            }
        }
        let patch_bytes = super::module_charge::next_resource_patch_bytes(
            self.indexed_resource_patch_bytes,
            self.agent_resource_updates
                .contains_key(&charge.payer_agent_id),
            &charge.payer_agent_id,
        )?;
        self.agent_resource_updates.insert(
            charge.payer_agent_id.clone(),
            super::super::super::state::CommandAgentResourceUpdate {
                resources,
                last_active: self.now,
            },
        );
        self.indexed_resource_patch_bytes = patch_bytes;
        self.add_resource_update(charge.compute_fee_kind, charge.compute_fee_amount);
        self.add_resource_update(charge.electricity_fee_kind, charge.electricity_fee_amount);
        Ok(())
    }
    /// The paid authorization body remains in its caller on failure. Borrowing
    /// its charge prevents an Err path from retiring it before the body drops.
    pub(in crate::world) fn merge_indexed_authorization_fee(
        &mut self,
        fee: &mut MemoryReservation,
    ) -> Result<()> {
        self.indexed_allocations
            .as_mut()
            .ok_or(WorldError::JournalMismatch)?
            .merge(fee)
            .map_err(|_| WorldError::JournalMismatch)
    }
    pub(super) fn merge_indexed_fee(&mut self, mut fee: MemoryReservation) -> Result<()> {
        self.indexed_allocations
            .as_mut()
            .ok_or(WorldError::JournalMismatch)?
            .merge(&mut fee)
            .map_err(|_| WorldError::JournalMismatch)
    }
    pub(super) fn admit_indexed_effect_parts(
        &mut self,
        kind: &str,
        params: &serde_json::Value,
        cap_ref: &str,
        module_id: &str,
    ) -> Result<()> {
        let CommandControl::Indexed(io) = self.control else {
            return Ok(());
        };
        let mut bytes = add(size_of::<EffectIntent>(), 27)?;
        for value in [kind, cap_ref, module_id] {
            bytes = add(bytes, text(io, value, 1)?)?;
        }
        bytes = add(bytes, io.json_clone_allocation(params, 1)?)?;
        io.charge_work_at_depth(1, 27, 1)?;
        self.merge_indexed_fee(io.reserve_owned(bytes)?)
    }
    pub(super) fn build_indexed_effect_intent_parts(
        &mut self,
        kind: &str,
        params: &serde_json::Value,
        cap_ref: &str,
        module_id: &str,
    ) -> Result<EffectIntent> {
        let CommandControl::Indexed(io) = self.control else {
            return Err(WorldError::JournalMismatch);
        };
        let base = self.base;
        let height =
            usize::BITS as usize - self.base.capabilities.len().max(1).leading_zeros() as usize;
        let comparisons = mul(height + 2, 12)?;
        io.charge_work_at_depth(
            comparisons as u64,
            mul(comparisons, mul(cap_ref.len(), 2)?)? as u64,
            1,
        )?;
        let error_kind = match self.base.capabilities.get(cap_ref) {
            None => Some(0),
            Some(grant) if grant.is_expired(self.base.state.time) => Some(1),
            Some(grant) => {
                for allowed in &grant.effect_kinds {
                    io.charge_work_at_depth(1, add(allowed.len(), kind.len())? as u64, 2)?;
                }
                if grant.allows(kind) { None } else { Some(2) }
            }
        };
        if let Some(error_kind) = error_kind {
            let bytes = add(cap_ref.len(), kind.len())?;
            io.charge_work_at_depth(1, bytes as u64, 1)?;
            let fee = io.reserve_owned(add(size_of::<WorldError>(), bytes)?)?;
            let error = match error_kind {
                0 => WorldError::CapabilityMissing {
                    cap_ref: cap_ref.to_owned(),
                },
                1 => WorldError::CapabilityExpired {
                    cap_ref: cap_ref.to_owned(),
                },
                _ => WorldError::CapabilityNotAllowed {
                    cap_ref: cap_ref.to_owned(),
                    kind: kind.to_owned(),
                },
            };
            return Err(io.retain_world_error(error, fee));
        }
        self.admit_indexed_effect_parts(kind, params, cap_ref, module_id)?;
        let birth_era = self.base.effect_birth_era_for(self.next_intent_id_era);
        let allocated = self.allocate_next_intent_seq();
        let mut intent_id = String::with_capacity(27);
        {
            use std::fmt::Write;
            write!(&mut intent_id, "intent-{allocated}").expect("String write");
        }
        let intent = EffectIntent {
            birth_era,
            intent_id,
            kind: kind.to_owned(),
            params: params.clone(),
            cap_ref: cap_ref.to_owned(),
            origin: EffectOrigin::Module {
                module_id: module_id.to_owned(),
            },
        };
        let mut selected = None;
        for rule in &base.policies.rules {
            let bytes = add(
                add(
                    rule.when.effect_kind.as_ref().map_or(0, String::len),
                    rule.when.cap_name.as_ref().map_or(0, String::len),
                )?,
                add(kind.len(), cap_ref.len())?,
            )?;
            io.charge_work_at_depth(1, bytes as u64, 2)?;
            if rule.when.matches(&intent) {
                selected = Some(&rule.decision);
                break;
            }
        }
        let reason = match selected {
            Some(crate::PolicyDecision::Allow) => None,
            Some(crate::PolicyDecision::Deny { reason }) => Some(reason.as_str()),
            None => Some("default_deny"),
        };
        let bytes = add(
            add(intent.intent_id.len(), kind.len())?,
            add(cap_ref.len(), reason.map_or(0, str::len))?,
        )?;
        io.charge_work_at_depth(4, bytes as u64, 3)?;
        self.merge_indexed_fee(io.reserve_owned(add(size_of::<PolicyDecisionRecord>(), bytes)?)?)?;
        let decision = reason.map_or(crate::PolicyDecision::Allow, |reason| {
            crate::PolicyDecision::Deny {
                reason: reason.to_owned(),
            }
        });
        let record = PolicyDecisionRecord::from_intent(&intent, decision);
        self.append_event(WorldEventBody::PolicyDecisionRecorded(record))?;
        if let Some(reason) = reason {
            let bytes = add(intent.intent_id.len(), reason.len())?;
            io.charge_work_at_depth(2, bytes as u64, 1)?;
            let fee = io.reserve_owned(add(size_of::<WorldError>(), bytes)?)?;
            return Err(io.retain_world_error(
                WorldError::PolicyDenied {
                    intent_id: intent.intent_id.clone(),
                    reason: reason.to_owned(),
                },
                fee,
            ));
        }
        Ok(intent)
    }
}

impl IndexedCommandParts {
    #[cfg(test)]
    #[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
    pub(in crate::world) fn reserved_owned_bytes(&self) -> usize {
        self.fee.bytes()
            + self.event_fee.as_ref().map_or(0, MemoryReservation::bytes)
            + self.seed_fees.cache.bytes()
            + self.seed_fees.visuals.bytes()
            + self.seed_fees.schedule.bytes()
            + self.seed_fees.resources.bytes()
    }
}
