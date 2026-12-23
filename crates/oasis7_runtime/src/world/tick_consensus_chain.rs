//! The original chain predicate, with separate Hot and admitted operations.
use super::*;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "tick_consensus_chain_tests.rs"]
mod tests;

trait ChainWork {
    type Hash: AsRef<str>;
    type Error;
    fn scan(&mut self, entries: usize) -> Result<(), Self::Error>;
    fn compare(&mut self, left: &str, right: &str) -> Result<bool, Self::Error>;
    fn boundary(&mut self, world: &World) -> Result<Option<TickConsensusRecord>, Self::Error>;
    fn metadata(&mut self, world: &World, record: &TickConsensusRecord) -> Result<(), Self::Error>;
    fn block_hash(&mut self, record: &TickConsensusRecord) -> Result<Self::Hash, Self::Error>;
    fn events_hash(
        &mut self,
        world: &World,
        record: &TickConsensusRecord,
    ) -> Result<Self::Hash, Self::Error>;
    fn state_hash(&mut self, world: &World, tick: u64) -> Result<Self::Hash, Self::Error>;
    fn report(&mut self, tick: u64, args: std::fmt::Arguments<'_>) -> Self::Error;
}

// This is the one old predicate/order. Operations may charge, but cannot add
// certificate rules, rebuild records, re-sign, or replace a missing history.
fn check_chain<K: ChainWork>(world: &World, work: &mut K) -> Result<(), K::Error> {
    let boundary = work.boundary(world)?;
    let mut expected_parent = boundary
        .as_ref()
        .map(|r| r.certificate.block_hash.as_str())
        .unwrap_or(TICK_CONSENSUS_GENESIS_PARENT_HASH);
    let Some(mut expected_height) = world.formal_archived_tick_consensus_count.checked_add(1)
    else {
        return Err(work.report(world.state.time, format_args!("Tick height overflow")));
    };
    work.scan(world.tick_consensus_records.len())?;
    for record in &world.tick_consensus_records {
        let tick = record.block.header.tick;
        work.metadata(world, record)?;
        if !work.compare(&record.block.header.parent_hash, expected_parent)? {
            return Err(work.report(
                tick,
                format_args!(
                    "tick consensus parent hash mismatch tick={} expected={} found={}",
                    tick, expected_parent, record.block.header.parent_hash
                ),
            ));
        }
        work.scan(1)?;
        if record.certificate.consensus_height != expected_height {
            return Err(work.report(
                tick,
                format_args!(
                    "tick consensus height mismatch tick={} expected={} found={}",
                    tick, expected_height, record.certificate.consensus_height
                ),
            ));
        }
        let block_hash = work.block_hash(record)?;
        if !work.compare(&record.certificate.block_hash, block_hash.as_ref())? {
            return Err(work.report(
                tick,
                format_args!(
                    "tick consensus block hash mismatch tick={} expected={} found={}",
                    tick,
                    block_hash.as_ref(),
                    record.certificate.block_hash
                ),
            ));
        }
        let events_hash = work.events_hash(world, record)?;
        if !work.compare(events_hash.as_ref(), &record.block.header.events_hash)? {
            return Err(work.report(
                tick,
                format_args!(
                    "tick events hash mismatch tick={} expected={} found={}",
                    tick,
                    events_hash.as_ref(),
                    record.block.header.events_hash
                ),
            ));
        }
        expected_parent = &record.certificate.block_hash;
        expected_height = expected_height.saturating_add(1);
    }
    if let Some(record) = world.tick_consensus_records.last() {
        let root = work.state_hash(world, record.block.header.tick)?;
        if !work.compare(&record.block.header.state_root, root.as_ref())? {
            return Err(work.report(
                record.block.header.tick,
                format_args!(
                    "latest state root mismatch tick={} expected={} found={}",
                    record.block.header.tick,
                    root.as_ref(),
                    record.block.header.state_root
                ),
            ));
        }
    }
    Ok(())
}

struct Hot;
impl ChainWork for Hot {
    type Hash = String;
    type Error = TickConsensusDriftReport;
    fn scan(&mut self, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }
    fn compare(&mut self, a: &str, b: &str) -> Result<bool, Self::Error> {
        Ok(a == b)
    }
    fn boundary(&mut self, world: &World) -> Result<Option<TickConsensusRecord>, Self::Error> {
        world
            .formal_tick_consensus_boundary()
            .map_err(|error| self.report(world.state.time, format_args!("{error:?}")))
    }
    fn metadata(&mut self, world: &World, record: &TickConsensusRecord) -> Result<(), Self::Error> {
        world
            .validate_tick_consensus_record_metadata(record)
            .map_err(|error| self.report(record.block.header.tick, format_args!("{error:?}")))
    }
    fn block_hash(&mut self, record: &TickConsensusRecord) -> Result<Self::Hash, Self::Error> {
        Ok(record.block.block_hash())
    }
    fn events_hash(
        &mut self,
        world: &World,
        record: &TickConsensusRecord,
    ) -> Result<Self::Hash, Self::Error> {
        world
            .hash_tick_events_from_ids(record.block.header.tick, &record.block.ordered_event_ids)
            .map_err(|error| self.report(record.block.header.tick, format_args!("{error:?}")))
    }
    fn state_hash(&mut self, world: &World, tick: u64) -> Result<Self::Hash, Self::Error> {
        world
            .current_state_root_hash()
            .map_err(|error| self.report(tick, format_args!("{error:?}")))
    }
    fn report(&mut self, tick: u64, args: std::fmt::Arguments<'_>) -> Self::Error {
        TickConsensusDriftReport {
            tick,
            reason: args.to_string(),
        }
    }
}

pub(super) fn hot(world: &World) -> Option<TickConsensusDriftReport> {
    check_chain(world, &mut Hot).err()
}

use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::effect_event_stage::{EffectEventStage, StageError};
use crate::world::paged_actions::PagedActionError;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{
    MemoryClass, MemoryReservation, ReservedValue, requested_btree_bytes,
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::mem::size_of;

enum PaidHash {
    Text {
        value: String,
        _fee: MemoryReservation,
    },
    Projection(ReservedValue<String>),
}
impl AsRef<str> for PaidHash {
    fn as_ref(&self) -> &str {
        match self {
            Self::Text { value, .. } => value,
            Self::Projection(value) => value.as_str(),
        }
    }
}
struct LegacyError {
    value: WorldError,
    _fee: MemoryReservation,
}
struct Paid<'a, 'io, C> {
    ctx: &'a mut ControlPageContext<'io, C>,
}
fn add(a: usize, b: usize) -> Result<usize, PagedActionError> {
    a.checked_add(b)
        .ok_or(PagedActionError::Invalid("tick chain size"))
}
fn mul(a: usize, b: usize) -> Result<usize, PagedActionError> {
    a.checked_mul(b)
        .ok_or(PagedActionError::Invalid("tick chain size"))
}
impl<C: FnMut() -> bool> Paid<'_, '_, C> {
    fn reserve(&mut self, n: usize) -> Result<MemoryReservation, PagedActionError> {
        Ok(self.ctx.memory_budget().reserve(n, MemoryClass::Ordinary)?)
    }
    fn text(
        &mut self,
        args: std::fmt::Arguments<'_>,
    ) -> Result<(String, MemoryReservation), PagedActionError> {
        struct Counter<'a, 'b, 'io, C> {
            owner: &'a mut Paid<'b, 'io, C>,
            bytes: usize,
            failure: Option<ControlPageError>,
        }
        impl<C: FnMut() -> bool> std::fmt::Write for Counter<'_, '_, '_, C> {
            fn write_str(&mut self, text: &str) -> std::fmt::Result {
                if let Err(e) = self.owner.ctx.charge_work(1, text.len() as u64) {
                    self.failure = Some(e);
                    return Err(std::fmt::Error);
                }
                self.bytes = self.bytes.checked_add(text.len()).ok_or_else(|| {
                    self.failure = Some(ControlPageError::Invalid("tick chain format size"));
                    std::fmt::Error
                })?;
                Ok(())
            }
        }
        let mut count = Counter {
            owner: self,
            bytes: 0,
            failure: None,
        };
        let counted = std::fmt::write(&mut count, args);
        let bytes = count.bytes;
        let failure = count.failure.take();
        drop(count);
        if let Some(e) = failure {
            return Err(e.into());
        }
        counted.map_err(|_| PagedActionError::Invalid("tick chain format"))?;
        self.ctx.charge_work(1, bytes as u64)?;
        let fee = self.reserve(bytes)?;
        let mut text = String::with_capacity(bytes);
        std::fmt::write(&mut text, args)
            .map_err(|_| PagedActionError::Invalid("tick chain format"))?;
        if text.len() != bytes || text.capacity() != bytes {
            return Err(PagedActionError::Invalid("tick chain format capacity"));
        }
        Ok((text, fee))
    }
    fn legacy_error(&mut self, tick: u64, error: LegacyError) -> PagedActionError {
        self.report(tick, format_args!("{:?}", error.value))
    }
    fn lookup(&mut self, n: usize, bytes: usize) -> Result<(), PagedActionError> {
        let height = usize::BITS as usize - n.max(1).leading_zeros() as usize;
        let comparisons = mul(add(height, 2)?, 12)?;
        self.ctx
            .charge_work(comparisons as u64, mul(mul(comparisons, bytes)?, 2)? as u64)?;
        Ok(())
    }
    fn json_hash(
        &mut self,
        value: &[TickEventHashInput<'_>],
        tick: u64,
    ) -> Result<PaidHash, PagedActionError> {
        use oasis7_world_state::util::{JsonHashWorkErrorV1, hash_json_with_work_v1};
        let mut fee = self.reserve(128)?;
        // The closed JSON serializer's own lexical errors are fixed messages;
        // guest/provider diagnostics never enter this private serializer.
        let error_fee = self.reserve(1024)?;
        // A typed serializer rejection belongs to the original JSON kernel;
        // a real work/cancellation failure remains fatal with its exact cause.
        let _walk_complete =
            oasis7_client_api::world_service_correlation::prepay_json_source_scan_v1(
                value,
                &mut |visits, bytes| self.ctx.charge_work(visits, bytes),
            )?;
        let value = match hash_json_with_work_v1(value, &mut |v, b| self.ctx.charge_work(v, b)) {
            Ok(value) => value,
            Err(JsonHashWorkErrorV1::Work(error)) => return Err(error.into()),
            Err(JsonHashWorkErrorV1::Codec(error)) => {
                return Err(self.legacy_error(
                    tick,
                    LegacyError {
                        value: error.into(),
                        _fee: error_fee,
                    },
                ));
            }
        };
        if value.capacity() > fee.bytes() {
            return Err(PagedActionError::Invalid("tick chain hash capacity"));
        }
        drop(
            fee.split(fee.bytes() - value.capacity())
                .map_err(PagedActionError::Invalid)?,
        );
        Ok(PaidHash::Text { value, _fee: fee })
    }
}

impl<C: FnMut() -> bool> ChainWork for Paid<'_, '_, C> {
    type Hash = PaidHash;
    type Error = PagedActionError;
    fn scan(&mut self, n: usize) -> Result<(), Self::Error> {
        self.ctx.charge_work(add(n, 1)? as u64, 0)?;
        Ok(())
    }
    fn compare(&mut self, a: &str, b: &str) -> Result<bool, Self::Error> {
        self.ctx.charge_work(1, add(a.len(), b.len())? as u64)?;
        Ok(a == b)
    }
    fn boundary(&mut self, world: &World) -> Result<Option<TickConsensusRecord>, Self::Error> {
        // The admitted caller rejects attached legacy Formal/BFT profiles
        // before entering this fold. The Hot adapter retains the full old API.
        self.ctx.charge_work(1, 0)?;
        debug_assert_eq!(world.formal_archived_tick_consensus_count, 0);
        Ok(None)
    }
    fn metadata(&mut self, world: &World, record: &TickConsensusRecord) -> Result<(), Self::Error> {
        let source = &record.certificate.authority_source;
        self.ctx.charge_work(8, mul(source.len(), 8)? as u64)?;
        let trimmed = source.trim();
        self.lookup(world.state.node_identity_bindings.len(), trimmed.len())?;
        self.lookup(record.certificate.signatures.len(), trimmed.len())?;
        let bound = add(source.len(), 128)?;
        let fee = self.reserve(add(mul(bound, 4)?, 8)?)?;
        match world.validate_tick_consensus_record_metadata(record) {
            Ok(()) => Ok(()),
            Err(error) => Err(self.legacy_error(
                record.block.header.tick,
                LegacyError {
                    value: error,
                    _fee: fee,
                },
            )),
        }
    }
    fn block_hash(&mut self, record: &TickConsensusRecord) -> Result<Self::Hash, Self::Error> {
        let h = &record.block.header;
        let mut bytes = 256usize; // All fixed separators and five 20-digit scalars.
        for text in [
            &h.parent_hash,
            &h.events_hash,
            &h.state_root,
            &h.executor_version,
        ] {
            bytes = add(bytes, text.len())?;
        }
        if h.schema_version >= TICK_BLOCK_HEADER_SCHEMA_V2 {
            for text in [h.node_block_hash.as_deref(), h.action_root.as_deref()]
                .into_iter()
                .flatten()
            {
                bytes = add(bytes, text.len())?;
            }
        }
        self.ctx.charge_work(
            add(mul(bytes, 8)?, 1024)? as u64,
            add(mul(bytes, 4)?, 128)? as u64,
        )?;
        let temporary = self.reserve(add(mul(bytes, 4)?, 8)?)?;
        let mut fee = self.reserve(128)?;
        let value = record.block.block_hash(); // One unchanged preimage/hash implementation.
        if value.capacity() > fee.bytes() {
            return Err(PagedActionError::Invalid("tick block hash capacity"));
        }
        drop(temporary);
        drop(
            fee.split(fee.bytes() - value.capacity())
                .map_err(PagedActionError::Invalid)?,
        );
        Ok(PaidHash::Text { value, _fee: fee })
    }
    fn events_hash(
        &mut self,
        world: &World,
        record: &TickConsensusRecord,
    ) -> Result<Self::Hash, Self::Error> {
        let tick = record.block.header.tick;
        let ids = &record.block.ordered_event_ids;
        if ids.is_empty() {
            return self.json_hash(&[] as &[TickEventHashInput<'_>], tick);
        }
        self.scan(world.journal.events.len())?;
        let count = world
            .journal
            .events
            .iter()
            .filter(|e| e.time == tick)
            .count();
        let tree = requested_btree_bytes::<u64, &WorldEvent>(count)
            .ok_or(PagedActionError::Invalid("tick event index size"))?;
        let _workspace = self.reserve(add(
            tree,
            mul(
                ids.len(),
                add(
                    size_of::<&WorldEvent>(),
                    size_of::<TickEventHashInput<'_>>(),
                )?,
            )?,
        )?)?;
        let mut by_id = BTreeMap::new();
        self.scan(world.journal.events.len())?;
        for event in world.journal.events.iter().filter(|e| e.time == tick) {
            self.lookup(count, size_of::<u64>())?;
            by_id.entry(event.id).or_insert(event);
        }
        let mut selected = Vec::with_capacity(ids.len());
        if selected.capacity() != ids.len() {
            return Err(PagedActionError::Invalid("tick reference capacity"));
        }
        self.scan(ids.len())?;
        for id in ids {
            self.lookup(count, size_of::<u64>())?;
            let Some(event) = by_id.get(id).copied() else {
                if world.state.retained_history_root.is_some() {
                    // Preserve future-tick/Unavailable ordering on the real
                    // original API. No reader is attached in this profile.
                    let fee = self.reserve(1024)?;
                    match world.read_retained_tick_journal_event(tick, *id) {
                        Err(error) => {
                            return Err(self.legacy_error(
                                tick,
                                LegacyError {
                                    value: error,
                                    _fee: fee,
                                },
                            ));
                        }
                        Ok(_) => {
                            return Err(PagedActionError::Invalid(
                                "unqualified retained Tick read",
                            ));
                        }
                    }
                }
                let (reason, fee) = self.text(format_args!(
                    "tick event missing during hash rebuild tick={tick} event_id={id}"
                ))?;
                return Err(self.legacy_error(
                    tick,
                    LegacyError {
                        value: WorldError::DistributedValidationFailed { reason },
                        _fee: fee,
                    },
                ));
            };
            selected.push(event);
        }
        let mut inputs = Vec::with_capacity(ids.len());
        if inputs.capacity() != ids.len() {
            return Err(PagedActionError::Invalid("tick hash input capacity"));
        }
        self.scan(ids.len())?;
        for event in selected {
            inputs.push(TickEventHashInput {
                id: event.id,
                caused_by: &event.caused_by,
                body: &event.body,
            });
        }
        self.json_hash(&inputs, tick)
    }
    fn state_hash(&mut self, world: &World, tick: u64) -> Result<Self::Hash, Self::Error> {
        // The closed projection's codec errors are literal diagnostics. Keep
        // this fallback scratch admitted before serialization; rotation errors
        // carry their original, separately admitted backing through wrapping.
        let error_fee = self.reserve(1024)?;
        match crate::world::paged_actions::commands::plain_state_root(world, self.ctx) {
            Ok(value) => Ok(PaidHash::Projection(value)),
            Err(StageError::PaidWorld { error, _fee }) => {
                Err(self.legacy_error(tick, LegacyError { value: error, _fee }))
            }
            Err(StageError::World(error)) => Err(self.legacy_error(
                tick,
                LegacyError {
                    value: error,
                    _fee: error_fee,
                },
            )),
            Err(error) => Err(error.into()),
        }
    }
    fn report(&mut self, _tick: u64, args: std::fmt::Arguments<'_>) -> Self::Error {
        let mut root_fee = match self.reserve(size_of::<WorldError>()) {
            Ok(fee) => fee,
            Err(error) => return error,
        };
        match self.text(args) {
            Ok((reason, fee)) => {
                // Value precedes its backing on every success/error exit.
                let mut error = LegacyError {
                    value: WorldError::DistributedValidationFailed { reason },
                    _fee: fee,
                };
                if let Err(reason) = error._fee.merge(&mut root_fee) {
                    return PagedActionError::Invalid(reason);
                }
                StageError::PaidWorld {
                    error: error.value,
                    _fee: error._fee,
                }
                .into()
            }
            Err(error) => error,
        }
    }
}

impl World {
    pub(in crate::world) fn verify_indexed_tick_consensus_chain<
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        &self,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    ) -> Result<(), PagedActionError> {
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    EffectEventStage::validate_profile(self)?;
                    ctx.qualify_owned_control_allocations()?;
                    check_chain(self, &mut Paid { ctx })
                })
            })
        })
    }
}
