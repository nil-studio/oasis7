//! One final audit-field ledger for all command proposals and closures.
//! No graph is installed here: the caller installs maps and closure fields first.
use super::*;

struct Change {
    slot: usize,
    command: Option<MemoryReservation>,
    closure: Option<MemoryReservation>,
    command_supplied: bool,
    closure_supplied: bool,
}
pub(in crate::world::paged_actions) struct PreparedAuditBatch {
    slots: Vec<Slot>,
    changes: Vec<Change>,
    changed: Vec<u8>,
    capacity: MemoryReservation,
    _temporary: MemoryReservation,
}
pub(in crate::world::paged_actions) struct ReadyAuditBatch(PreparedAuditBatch);
impl PreparedAuditBatch {
    pub(in crate::world::paged_actions) fn prepare<'a, C: FnMut() -> bool>(
        previous: &ReceiptAllocations,
        ids: impl ExactSizeIterator<Item = &'a str>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        let count = ids.len();
        let maximum = add(previous.slots.len(), count)?;
        let capacity = ctx
            .memory_budget()
            .reserve(mul(maximum, size_of::<Slot>())?, MemoryClass::Ordinary)?;
        let temporary = ctx.memory_budget().reserve(
            add(mul(count, size_of::<Change>())?, maximum)?,
            MemoryClass::Ordinary,
        )?;
        let mut slots = Vec::with_capacity(maximum);
        let changes = Vec::with_capacity(count);
        let mut changed = Vec::with_capacity(maximum);
        if slots.capacity() != maximum
            || changes.capacity() != count
            || changed.capacity() != maximum
        {
            return Err(PagedActionError::Invalid("mixed audit ledger capacity"));
        }
        ctx.charge_work(add(maximum, previous.slots.len())? as u64, 0)?;
        changed.resize(maximum, 0);
        for old in &previous.slots {
            if !old._key.uses_budget(ctx.memory_budget())
                || old
                    .data
                    .as_ref()
                    .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
            {
                return Err(PagedActionError::Invalid("mixed audit ledger pool"));
            }
            slots.push(Self::slot(&old.id, ctx)?);
        }
        if previous
            .capacity
            .as_ref()
            .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(PagedActionError::Invalid("mixed audit ledger pool"));
        }
        let mut result = Self {
            slots,
            changes,
            changed,
            capacity,
            _temporary: temporary,
        };
        ctx.charge_work(add(count, 1)? as u64, 0)?;
        let mut last = None;
        for id in ids {
            if let Some(before) = last {
                ctx.charge_work(1, add(str::len(before), id.len())? as u64)?;
                if before >= id {
                    return Err(PagedActionError::Invalid("mixed audit key order"));
                }
            }
            last = Some(id);
            ctx.charge_work(add(result.slots.len(), 1)? as u64, 0)?;
            let mut position = None;
            for (i, slot) in result.slots.iter().enumerate() {
                ctx.charge_work(1, add(slot.id.len(), id.len())? as u64)?;
                if slot.id == id {
                    position = Some(i);
                    break;
                }
            }
            let slot = match position {
                Some(position) => position,
                None => {
                    let i = result.slots.len();
                    result.slots.push(Self::slot(id, ctx)?);
                    i
                }
            };
            result.changed[slot] = 1;
            result.changes.push(Change {
                slot,
                command: None,
                closure: None,
                command_supplied: false,
                closure_supplied: false,
            });
        }
        Ok(result)
    }
    fn slot<C: FnMut() -> bool>(
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Slot, PagedActionError> {
        ctx.charge_work(1, id.len() as u64)?;
        let fee = ctx
            .memory_budget()
            .reserve(id.len(), MemoryClass::Ordinary)?;
        Ok(Slot {
            id: id.to_owned(),
            _key: fee,
            data: None,
        })
    }
    fn change<C: FnMut() -> bool>(
        &mut self,
        id: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<&mut Change, PagedActionError> {
        ctx.charge_work(add(self.changes.len(), 1)? as u64, 0)?;
        for change in &mut self.changes {
            let key = &self.slots[change.slot].id;
            ctx.charge_work(1, add(key.len(), id.len())? as u64)?;
            if key == id {
                return Ok(change);
            }
        }
        Err(PagedActionError::Invalid("mixed audit unplanned key"))
    }
    /// Call after the final audit map has been prepared. A failure preserves
    /// the original whole-value reservation; zero bytes still replaces old data.
    pub(in crate::world::paged_actions) fn partition<C: FnMut() -> bool>(
        &mut self,
        id: &str,
        whole: &mut MemoryReservation,
        bytes: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        if !whole.uses_budget(ctx.memory_budget()) {
            return Err(PagedActionError::Invalid("mixed audit data pool"));
        }
        let change = self.change(id, ctx)?;
        if change.command_supplied || change.closure_supplied {
            return Err(PagedActionError::Invalid("mixed audit duplicate partition"));
        }
        if bytes != 0 {
            change.command = Some(whole.split(bytes).map_err(PagedActionError::Invalid)?);
        }
        change.command_supplied = true;
        Ok(())
    }
    /// Adopt the final closure funder before seal, while retaining the command
    /// funder until Ready has physically destroyed its superseded two fields.
    pub(in crate::world::paged_actions) fn adopt<C: FnMut() -> bool>(
        &mut self,
        id: &str,
        data: &mut MemoryReservation,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        if !data.uses_budget(ctx.memory_budget()) {
            return Err(PagedActionError::Invalid("mixed audit data pool"));
        }
        let change = self.change(id, ctx)?;
        if change.closure_supplied {
            return Err(PagedActionError::Invalid("mixed audit duplicate closure"));
        }
        change.closure = Some(
            data.split(data.bytes())
                .map_err(PagedActionError::Invalid)?,
        );
        change.closure_supplied = true;
        Ok(())
    }
    /// Validate while borrowing: failure must leave all partitioned funders in
    /// the caller's batch, whose enclosing field order drops graphs first.
    pub(in crate::world::paged_actions) fn finish<C: FnMut() -> bool>(
        &mut self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        // Validation, into_ready's second change walk, and the future old-slot
        // move are all paid before seal; install has no context or allocator.
        ctx.charge_work(
            add(add(mul(self.changes.len(), 2)?, self.slots.len())?, 1)? as u64,
            0,
        )?;
        for change in &self.changes {
            if !change.command_supplied && !change.closure_supplied {
                return Err(PagedActionError::Invalid("mixed audit missing data"));
            }
        }
        Ok(())
    }
    /// Called after finish succeeds, without further fallible work.
    pub(in crate::world::paged_actions) fn into_ready(mut self) -> ReadyAuditBatch {
        for change in &mut self.changes {
            self.slots[change.slot].data = if change.closure_supplied {
                change.closure.take()
            } else {
                change.command.take()
            };
        }
        ReadyAuditBatch(self)
    }
}
impl ReadyAuditBatch {
    /// All old World audit values and overridden command fields must have
    /// physically dropped before this infallible move. No allocation or search.
    pub(in crate::world::paged_actions) fn install(mut self, ledger: &mut ReceiptAllocations) {
        let old = std::mem::take(&mut ledger.slots);
        for (i, mut slot) in old.into_iter().enumerate() {
            if self.0.changed[i] == 0 {
                self.0.slots[i].data = slot.data.take();
            }
            // old id/key and replaced data physically die before their funders.
        }
        ledger.slots = self.0.slots;
        ledger.capacity = Some(self.0.capacity);
        // changes retains any superseded command-field funder until here.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::paged_actions::tests::{quota, work};
    use oasis7_proto::memory_budget::MemoryBudget;

    fn ledger_bytes(ledger: &ReceiptAllocations) -> usize {
        ledger.capacity.as_ref().map_or(0, MemoryReservation::bytes)
            + ledger
                .slots
                .iter()
                .map(|s| s._key.bytes() + s.data.as_ref().map_or(0, MemoryReservation::bytes))
                .sum::<usize>()
    }
    #[test]
    fn mixed_audit_batch_retains_baseline_and_superseded_funders_until_field_drop() {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut quota = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, || false).unwrap();
        let baseline = memory.used();
        let mut ledger = ReceiptAllocations::default();
        let mut old_fee = memory.reserve(4096, MemoryClass::Ordinary).unwrap();
        let old_fields = vec![1u8; 4096];
        let mut single = PreparedAuditData::prepare("external-A", 4096, &ledger, &mut ctx).unwrap();
        single.partition(&mut old_fee, 4096).unwrap();
        single.install(&mut ledger);
        let mut command_fee = memory.reserve(8192, MemoryClass::Ordinary).unwrap();
        let command_fields = vec![2u8; 8192];
        let mut closure_fee = memory.reserve(16384, MemoryClass::Ordinary).unwrap();
        let closure_fields = vec![3u8; 16384];
        let mut batch =
            PreparedAuditBatch::prepare(&ledger, ["external-A"].into_iter(), &mut ctx).unwrap();
        batch
            .partition("external-A", &mut command_fee, 8192, &mut ctx)
            .unwrap();
        batch
            .adopt("external-A", &mut closure_fee, &mut ctx)
            .unwrap();
        batch.finish(&mut ctx).unwrap();
        let ready = batch.into_ready();
        assert_eq!(command_fee.bytes(), 0);
        assert_eq!(closure_fee.bytes(), 0);
        assert!(memory.used() >= baseline + 4096 + 8192 + 16384);
        // Real graph order required by the consuming Ready: old Audit and the
        // command fields overridden by the closure die before ledger install.
        drop(old_fields);
        drop(command_fields);
        ready.install(&mut ledger);
        assert_eq!(ledger.slots.len(), 1);
        assert_eq!(ledger.slots[0].id, "external-A");
        assert_eq!(ledger.slots[0].data.as_ref().unwrap().bytes(), 16384);
        assert_eq!(memory.used(), baseline + ledger_bytes(&ledger));
        drop(closure_fields);
        drop(ledger);
        drop(old_fee);
        drop(command_fee);
        drop(closure_fee);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
    #[test]
    fn mixed_audit_batch_unions_existing_and_new_keys_and_zero_data_replacement() {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut quota = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, || false).unwrap();
        let baseline = memory.used();
        let mut ledger = ReceiptAllocations::default();
        let mut fees = Vec::new();
        for (id, bytes) in [("unchanged", 4096), ("zeroed", 8192)] {
            let mut fee = memory.reserve(bytes, MemoryClass::Ordinary).unwrap();
            let mut plan = PreparedAuditData::prepare(id, bytes, &ledger, &mut ctx).unwrap();
            plan.partition(&mut fee, bytes).unwrap();
            plan.install(&mut ledger);
            fees.push(fee);
        }
        let mut batch = PreparedAuditBatch::prepare(
            &ledger,
            ["new-external-key", "zeroed"].into_iter(),
            &mut ctx,
        )
        .unwrap();
        let mut new_data = memory.reserve(31, MemoryClass::Ordinary).unwrap();
        let mut empty = memory.reserve(0, MemoryClass::Ordinary).unwrap();
        batch
            .partition("new-external-key", &mut new_data, 31, &mut ctx)
            .unwrap();
        batch.partition("zeroed", &mut empty, 0, &mut ctx).unwrap();
        batch.finish(&mut ctx).unwrap();
        batch.into_ready().install(&mut ledger);
        assert_eq!(ledger.slots.len(), 3);
        let data = |id: &str| {
            ledger
                .slots
                .iter()
                .find(|s| s.id == id)
                .unwrap()
                .data
                .as_ref()
                .map(MemoryReservation::bytes)
        };
        assert_eq!(data("unchanged"), Some(4096));
        assert_eq!(data("zeroed"), None);
        assert_eq!(data("new-external-key"), Some(31));
        assert_eq!(memory.used(), baseline + ledger_bytes(&ledger));
        drop(ledger);
        drop(fees);
        drop(new_data);
        drop(empty);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
    #[test]
    fn mixed_audit_batch_failed_finish_preserves_partitioned_funder_and_new_key_plan() {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut quota = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, || false).unwrap();
        let baseline = memory.used();
        let ledger = ReceiptAllocations::default();
        let mut batch =
            PreparedAuditBatch::prepare(&ledger, ["a", "b"].into_iter(), &mut ctx).unwrap();
        let mut whole = memory.reserve(4096, MemoryClass::Ordinary).unwrap();
        let fields = vec![1u8; 4096];
        batch.partition("a", &mut whole, 4096, &mut ctx).unwrap();
        let before = memory.used();
        assert!(matches!(
            batch.finish(&mut ctx),
            Err(PagedActionError::Invalid("mixed audit missing data"))
        ));
        assert_eq!(
            memory.used(),
            before,
            "failed validation borrows the funder instead of destroying it"
        );
        assert_eq!(whole.bytes(), 0);
        drop(fields);
        drop(batch);
        drop(whole);
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
