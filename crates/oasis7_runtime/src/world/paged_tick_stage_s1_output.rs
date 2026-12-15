//! Retain real ordered originals and their sole autonomous suffix. These
//! provisional outputs convey neither durable authority nor an ACK.
use super::*;
use crate::world::step_staged_clock::TickClockDelta;
use oasis7_proto::orthogonal_intent::IntentEnvelope;
use oasis7_world_state::control_page_cbor::{
    StageS1OriginalOperation as Operation, StageS1OriginalReceipt as Receipt,
};
use serde::ser::{Serialize, SerializeSeq, Serializer};

pub(in super::super::super::super) struct Commitments {
    pub(in super::super::super::super) tick: u64,
    pub(in super::super::super::super) state: ReservedValue<String>,
    pub(in super::super::super::super) authorization: ReservedValue<String>,
    pub(in super::super::super::super) receipts: ReservedValue<String>,
    pub(in super::super::super::super) tail: std::ops::Range<usize>,
}

struct Receipts<'a>(&'a [Operation]);
impl Serialize for Receipts<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if let [only] = self.0 {
            return match &only.receipt {
                Receipt::Intent(r) => r.serialize(serializer),
                Receipt::Register(r) | Receipt::Revoke(r) => r.serialize(serializer),
            };
        }
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for op in self.0 {
            match &op.receipt {
                Receipt::Intent(r) => seq.serialize_element(r)?,
                Receipt::Register(r) | Receipt::Revoke(r) => seq.serialize_element(r)?,
            }
        }
        seq.end()
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // Choose the time before creating the private journal. This bounded
    // lookahead is not admission. Every original is reverified in order.
    pub(super) fn select_batch_clock(
        &mut self,
        authority: &[SessionAuthorityOriginal<'_>],
        wires: &[&[u8]],
        maximum: usize,
    ) -> Result<bool, PagedActionError> {
        let advance = self.contribute(|ctx| {
            let tick = self
                .stage_s1_parent_roots
                .height
                .checked_add(1)
                .ok_or_else(invalid)?;
            if (wires.is_empty() && authority.is_empty())
                || wires.len() > 128
                || authority.len() > 128 - wires.len()
            {
                return Err(invalid());
            }
            if !authority.is_empty() {
                return Ok(!wires.is_empty());
            }
            for bytes in wires {
                if bytes.len() > MAX_INTENT_BYTES || 4 * MAX_INTENT_BYTES > maximum {
                    return Err(invalid());
                }
                ctx.charge_work(bytes.len() as u64, (8 * bytes.len()) as u64)?;
                let _scratch = ctx
                    .memory_budget()
                    .reserve(4 * MAX_INTENT_BYTES, MemoryClass::Ordinary)?;
                if IntentEnvelope::decode(bytes)
                    .map_err(|_| invalid())?
                    .max_tick_expiry
                    >= tick
                {
                    return Ok(true);
                }
            }
            Ok(false)
        })?;
        if !advance {
            self.clock = TickClockDelta::unchanged(self.base.state.time);
        }
        self.contribute(|ctx| {
            let cognition = self.base.cognition();
            let n = cognition.as_object().map_or(0, |o| o.len());
            ctx.charge_work(n as u64 + 1, (n as u64).saturating_mul(16))?;
            if self.base.persistence_dir.borrow().is_some()
                || cognition
                    .get("scheduler_state")
                    .is_some_and(|s| !s.is_null())
            {
                return Err(PagedActionError::Unsupported(
                    "batch requires sole WAL and no scheduler",
                ));
            }
            Ok(())
        })?;
        Ok(advance)
    }

    pub(super) fn batch_commitments(
        &mut self,
        batch: &Admitted<'_>,
        maximum: usize,
    ) -> Result<Commitments, PagedActionError> {
        let tick = batch.tick;
        let state = self.prefix_state_root(maximum)?;
        let authorization = self.prepare_stage_s1_authorization_root(tick, maximum)?;
        let ops = self.stage_s1_batch_operations(batch)?;
        let events = self
            .commands
            .stage
            .as_ref()
            .ok_or_else(invalid)?
            .private_batch_events(self.control)?;
        self.contribute(|ctx| {
            // Keep the predecessor journal intact for the retained Hot group reader.
            if (!events.is_empty() || self.clock.time() != self.base.state.time)
                && (events.first().map(|e| e.id) != Some(self.base.next_event_id)
                    || self
                        .base
                        .journal
                        .len()
                        .checked_add(events.len())
                        .ok_or_else(invalid)?
                        > self.base.runtime_memory_limits.max_journal_events.max(1))
            {
                return Err(invalid());
            }
            let mut cursor = 0;
            if ops.is_empty() {
                return Err(invalid());
            }
            for (i, op) in ops.iter().enumerate() {
                ctx.charge_work(5, std::mem::size_of_val(op) as u64)?;
                if op.ordinal as usize != i
                    || op.event_start != cursor
                    || op.event_end < cursor
                    || op.event_end > events.len()
                {
                    return Err(invalid());
                }
                cursor = op.event_end;
            }
            for e in &events[cursor..] {
                ctx.charge_work(1, 0)?;
                if matches!(
                    e.body,
                    crate::WorldEventBody::Domain(crate::DomainEvent::FactoryBuildStarted { .. })
                ) {
                    return Err(invalid());
                }
            }
            Ok(Commitments {
                tick,
                state,
                authorization,
                receipts: ctx.canonical_sha256(&Receipts(ops))?,
                tail: cursor..events.len(),
            })
        })
    }
}
