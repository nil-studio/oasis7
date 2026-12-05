//! Shared ownership of the two mutable audit fields and authorization root.
//! Metadata is prepared before an audit's new graph charge is partitioned.
use super::*;
struct NewKey {
    id: String,
    fee: MemoryReservation,
}
struct Metadata {
    slots: Vec<Slot>,
    new_key: Option<NewKey>,
    previous: Option<usize>,
    capacity: MemoryReservation,
}
pub(in crate::world::paged_actions) struct PreparedAuditData {
    metadata: Option<Metadata>,
    data: Option<MemoryReservation>,
}
impl PreparedAuditData {
    pub(in crate::world::paged_actions) fn prepare<C: FnMut() -> bool>(
        id: &str,
        bytes: usize,
        previous: &ReceiptAllocations,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(previous.slots.len() as u64, 0)?;
        let mut position = None;
        for (i, slot) in previous.slots.iter().enumerate() {
            ctx.charge_work(1, add(slot.id.len(), id.len())? as u64)?;
            if slot.id == id {
                position = Some(i);
                break;
            }
        }
        if bytes == 0 && position.is_none() {
            return Ok(Self {
                metadata: None,
                data: None,
            });
        }
        let count = add(previous.slots.len(), usize::from(position.is_none()))?;
        let capacity = ctx
            .memory_budget()
            .reserve(mul(count, size_of::<Slot>())?, MemoryClass::Ordinary)?;
        let slots = Vec::with_capacity(count);
        if slots.capacity() != count {
            return Err(PagedActionError::Invalid("audit ledger capacity"));
        }
        let new_key = if position.is_none() {
            ctx.charge_work(1, id.len() as u64)?;
            let fee = ctx
                .memory_budget()
                .reserve(id.len(), MemoryClass::Ordinary)?;
            Some(NewKey {
                id: id.to_owned(),
                fee,
            })
        } else {
            None
        };
        Ok(Self {
            metadata: Some(Metadata {
                slots,
                new_key,
                previous: position,
                capacity,
            }),
            data: None,
        })
    }
    /// The caller holds the whole new Audit and its original charge together.
    /// All errors leave that original charge intact. No fallible operation
    /// follows the successful split before its new funder is installed here.
    pub(in crate::world::paged_actions) fn partition(
        &mut self,
        whole: &mut MemoryReservation,
        bytes: usize,
    ) -> Result<(), PagedActionError> {
        if bytes == 0 {
            return Ok(());
        }
        if self.metadata.is_none() {
            return Err(PagedActionError::Invalid("audit data ledger plan"));
        }
        let fee = whole.split(bytes).map_err(PagedActionError::Invalid)?;
        self.data = Some(fee);
        Ok(())
    }
    /// Called only after the old actual Audit graph has been destroyed.
    pub(in crate::world::paged_actions) fn install(mut self, ledger: &mut ReceiptAllocations) {
        let Some(mut metadata) = self.metadata.take() else {
            return;
        };
        metadata.slots.append(&mut ledger.slots);
        if let Some(position) = metadata.previous {
            drop(std::mem::replace(
                &mut metadata.slots[position].data,
                self.data.take(),
            ));
        } else {
            let NewKey { id, fee } = metadata.new_key.take().expect("prepared audit key");
            metadata.slots.push(Slot {
                id,
                _key: fee,
                data: self.data.take(),
            });
        }
        ledger.slots = metadata.slots;
        ledger.capacity = Some(metadata.capacity);
    }
}
impl ReceiptAllocations {
    /// The old World's actual root String must have dropped first.
    pub(in crate::world::paged_actions) fn replace_root_fee(&mut self, fee: MemoryReservation) {
        self.root = Some(fee)
    }
}

#[path = "paged_mixed_audit_allocations.rs"]
mod mixed;
pub(in crate::world::paged_actions) use mixed::{PreparedAuditBatch, ReadyAuditBatch};
