//! Accepted original membership history within the private Tick.

use crate::WorldState;
use crate::world::paged_actions::PagedActionError;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};
use oasis7_world_state::{
    control_page_cbor::ControlPageContext, world_rules::OwnedOrganizationMembershipDelta,
};
use std::mem::size_of;

type Result<T> = std::result::Result<T, PagedActionError>;

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("ordinary organization membership history")
}

fn bytes<T>(count: usize) -> Result<usize> {
    count.checked_mul(size_of::<T>()).ok_or_else(invalid)
}

fn reserve<C: FnMut() -> bool>(
    visits: usize,
    bytes: usize,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<MemoryReservation> {
    if bytes > maximum {
        return Err(invalid());
    }
    ctx.charge_work(visits as u64, bytes as u64)?;
    Ok(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
}

pub(in crate::world) struct MembershipHistory<'world> {
    base: &'world WorldState,
    rows: Vec<ReservedValue<OwnedOrganizationMembershipDelta>>,
    backing: Option<MemoryReservation>,
}

pub(in crate::world) struct PriorMemberships<'a> {
    pub(in crate::world) rows: Vec<&'a OwnedOrganizationMembershipDelta>,
    _fee: MemoryReservation,
}

pub(super) struct MembershipAppend {
    row: ReservedValue<OwnedOrganizationMembershipDelta>,
    growth: Option<(
        Vec<ReservedValue<OwnedOrganizationMembershipDelta>>,
        MemoryReservation,
    )>,
}

impl<'world> MembershipHistory<'world> {
    pub(in crate::world) fn new(base: &'world WorldState) -> Self {
        Self {
            base,
            rows: Vec::new(),
            backing: None,
        }
    }

    pub(in super::super) fn require_empty<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        self.qualify(ctx)?;
        if self.rows.is_empty() {
            Ok(())
        } else {
            Err(PagedActionError::Invalid(
                "unprojected organization membership",
            ))
        }
    }

    fn qualify<C: FnMut() -> bool>(&self, ctx: &mut ControlPageContext<'_, C>) -> Result<()> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        if self
            .backing
            .as_ref()
            .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub(in crate::world) fn prior<C: FnMut() -> bool>(
        &self,
        base: &WorldState,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PriorMemberships<'_>> {
        self.qualify(ctx)?;
        if !std::ptr::eq(self.base, base) {
            return Err(invalid());
        }
        let count = self.rows.len();
        let fee = reserve(
            count,
            bytes::<&OwnedOrganizationMembershipDelta>(count)?,
            maximum,
            ctx,
        )?;
        let mut rows = Vec::with_capacity(count);
        if rows.capacity() != count {
            return Err(invalid());
        }
        for row in &self.rows {
            if !row.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            rows.push(&**row);
        }
        Ok(PriorMemberships { rows, _fee: fee })
    }

    pub(super) fn prepare_append<C: FnMut() -> bool>(
        &self,
        row: ReservedValue<OwnedOrganizationMembershipDelta>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<MembershipAppend> {
        self.qualify(ctx)?;
        if !row.uses_budget(ctx.memory_budget()) {
            return Err(invalid());
        }
        let count = self.rows.len().checked_add(1).ok_or_else(invalid)?;
        let capacity = self.rows.capacity();
        if count <= capacity {
            return Ok(MembershipAppend { row, growth: None });
        }
        let next = count.max(
            capacity
                .saturating_mul(2)
                .min(maximum / size_of::<ReservedValue<OwnedOrganizationMembershipDelta>>()),
        );
        let fee = reserve(
            count,
            bytes::<ReservedValue<OwnedOrganizationMembershipDelta>>(next)?,
            maximum,
            ctx,
        )?;
        let rows = Vec::with_capacity(next);
        if rows.capacity() != next {
            return Err(invalid());
        }
        Ok(MembershipAppend {
            row,
            growth: Some((rows, fee)),
        })
    }
}

impl MembershipAppend {
    pub(super) fn apply(self, history: &mut MembershipHistory<'_>) {
        if let Some((mut rows, backing)) = self.growth {
            rows.append(&mut history.rows);
            history.rows = rows;
            history.backing = Some(backing);
        }
        history.rows.push(self.row);
    }
}
