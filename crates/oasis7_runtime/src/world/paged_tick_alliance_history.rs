//! Accepted original membership history within the private Tick.

use super::super::agents::pay_lookup;
use crate::WorldState;
use crate::world::paged_actions::PagedActionError;
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};
use oasis7_world_state::state::{
    TickMembershipBinding, TickMembershipInterval, TickMembershipMember,
    TickOrganizationMembershipRow,
};
use oasis7_world_state::world_rules::OrganizationMembershipChange;
use oasis7_world_state::{
    control_page_cbor::ControlPageContext, world_rules::OwnedOrganizationMembershipDelta,
};
use std::mem::size_of;
use std::ops::Range;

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

struct MemberHistory<'a> {
    member: &'a str,
    intervals: Vec<TickMembershipInterval<'a>>,
    binding: TickMembershipBinding<'a>,
    _fee: MemoryReservation,
}

type OrderedChange<'a> = (
    &'a str,
    &'a str,
    usize,
    &'a OwnedOrganizationMembershipDelta,
);

pub(in crate::world) struct ProjectedMembership<'a> {
    base: &'a WorldState,
    histories: Vec<MemberHistory<'a>>,
    organizations: Vec<(&'a str, Range<usize>)>,
    _fee: MemoryReservation,
}

pub(in crate::world) struct MembershipLoan<T> {
    rows: Vec<T>,
    owner: usize,
    _fee: MemoryReservation,
}

impl<T> MembershipLoan<T> {
    pub(in crate::world) fn rows(&self) -> &[T] {
        &self.rows
    }
}

impl MembershipHistory<'_> {
    pub(in crate::world) fn project<C: FnMut() -> bool>(
        &self,
        base: &WorldState,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<ProjectedMembership<'_>>> {
        self.qualify(ctx)?;
        if !std::ptr::eq(self.base, base) {
            return Err(invalid());
        }
        if self.rows.is_empty() {
            return Ok(None);
        }
        let continuity = &self
            .base
            .world_rules
            .as_ref()
            .ok_or_else(invalid)?
            .organization_continuity;
        let total = self.rows.len();
        let sorted_bytes = bytes::<OrderedChange<'_>>(total)?;
        let _sorting = reserve(total, sorted_bytes, maximum, ctx)?;
        let mut ordered = Vec::with_capacity(total);
        if ordered.capacity() != total {
            return Err(invalid());
        }
        let mut max_key_bytes = 0;
        for (ordinal, row) in self.rows.iter().enumerate() {
            if !row.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            let change = row.change();
            let key_bytes = change
                .organization_id
                .len()
                .checked_add(change.member_id.len())
                .ok_or_else(invalid)?;
            ctx.charge_work(1, key_bytes as u64)?;
            max_key_bytes = max_key_bytes.max(key_bytes);
            ordered.push((
                change.organization_id.as_str(),
                change.member_id.as_str(),
                ordinal,
                &**row,
            ));
        }
        let height = (usize::BITS - total.leading_zeros()) as u64;
        let visits = 32_u64
            .saturating_mul(total as u64)
            .saturating_mul(height + 1);
        ctx.charge_work(
            visits,
            visits.saturating_mul(max_key_bytes.saturating_add(size_of::<usize>()) as u64),
        )?;
        ordered.sort_unstable_by_key(|&(organization, member, ordinal, _)| {
            (organization, member, ordinal)
        });
        let count = ordered.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)).count();
        let backing_bytes = bytes::<MemberHistory<'_>>(count)?
            .checked_add(bytes::<(&str, Range<usize>)>(count)?)
            .ok_or_else(invalid)?;
        let mut remaining = maximum.checked_sub(sorted_bytes).ok_or_else(invalid)?;
        let fee = reserve(count, backing_bytes, remaining, ctx)?;
        remaining -= backing_bytes;
        let mut histories = Vec::with_capacity(count);
        let mut organizations: Vec<(&str, Range<usize>)> = Vec::with_capacity(count);
        if histories.capacity() != count || organizations.capacity() != count {
            return Err(invalid());
        }
        for changes in ordered.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
            let (organization, member, _, _) = changes[0];
            pay_lookup(continuity.membership_history.len(), organization, ctx)?;
            let retained = if let Some(members) = continuity.membership_history.get(organization) {
                pay_lookup(members.len(), member, ctx)?;
                members.get(member).map_or(&[][..], Vec::as_slice)
            } else {
                &[]
            };
            let index = histories.len();
            if let Some((last, positions)) = organizations.last_mut()
                && *last == organization
            {
                positions.end += 1;
            } else {
                organizations.push((organization, index..index + 1));
            }
            histories.push(project_member(
                member,
                retained,
                changes,
                &mut remaining,
                ctx,
            )?);
        }
        Ok(Some(ProjectedMembership {
            base: self.base,
            histories,
            organizations,
            _fee: fee,
        }))
    }
}

fn project_member<'a, C: FnMut() -> bool>(
    member: &'a str,
    retained: &'a [(u64, Option<u64>, String)],
    changes: &[OrderedChange<'a>],
    remaining: &mut usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<MemberHistory<'a>> {
    let count = retained
        .len()
        .checked_add(changes.len())
        .ok_or_else(invalid)?;
    let capacity = bytes::<TickMembershipInterval<'_>>(count)?;
    let fee = reserve(count, capacity, *remaining, ctx)?;
    *remaining -= capacity;
    let mut intervals = Vec::with_capacity(count);
    if intervals.capacity() != count {
        return Err(invalid());
    }
    intervals.extend(
        retained
            .iter()
            .map(|(joined, left, key)| TickMembershipInterval(*joined, *left, key)),
    );
    let mut binding = TickMembershipBinding::Retain;
    for &(_, _, _, change) in changes {
        match &change.change().change {
            OrganizationMembershipChange::Join {
                joined,
                event_ref,
                binding: owner,
            } => {
                intervals.push(TickMembershipInterval(*joined, None, event_ref));
                binding = TickMembershipBinding::Replace(owner);
            }
            OrganizationMembershipChange::Leave { left } => {
                let last = intervals.last_mut().ok_or_else(invalid)?;
                if last.1.replace(*left).is_some() {
                    return Err(invalid());
                }
                binding = TickMembershipBinding::Remove;
            }
            OrganizationMembershipChange::CreateHistory => {}
        }
    }
    Ok(MemberHistory {
        member,
        intervals,
        binding,
        _fee: fee,
    })
}

impl ProjectedMembership<'_> {
    fn qualify<C: FnMut() -> bool>(&self, ctx: &mut ControlPageContext<'_, C>) -> Result<()> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        self._fee
            .uses_budget(ctx.memory_budget())
            .then_some(())
            .ok_or_else(invalid)
    }

    pub(in crate::world) fn lend_members<C: FnMut() -> bool>(
        &self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<MembershipLoan<TickMembershipMember<'_>>> {
        self.qualify(ctx)?;
        let count = self.histories.len();
        let fee = reserve(
            count,
            bytes::<TickMembershipMember<'_>>(count)?,
            maximum,
            ctx,
        )?;
        let mut rows = Vec::with_capacity(count);
        if rows.capacity() != count {
            return Err(invalid());
        }
        rows.extend(self.histories.iter().map(|row| TickMembershipMember {
            member_id: row.member,
            intervals: &row.intervals,
            binding: row.binding,
        }));
        Ok(MembershipLoan {
            rows,
            owner: std::ptr::from_ref(self) as usize,
            _fee: fee,
        })
    }

    pub(in crate::world) fn lend_organizations<'a, C: FnMut() -> bool>(
        &'a self,
        members: &'a MembershipLoan<TickMembershipMember<'a>>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<MembershipLoan<TickOrganizationMembershipRow<'a>>> {
        self.qualify(ctx)?;
        let owner = std::ptr::from_ref(self) as usize;
        ctx.charge_work(2, 0)?;
        if members.owner != owner || !members._fee.uses_budget(ctx.memory_budget()) {
            return Err(invalid());
        }
        let count = self.organizations.len();
        let fee = reserve(
            count,
            bytes::<TickOrganizationMembershipRow<'_>>(count)?,
            maximum,
            ctx,
        )?;
        let mut rows = Vec::with_capacity(count);
        if rows.capacity() != count {
            return Err(invalid());
        }
        for (organization_id, positions) in &self.organizations {
            let group = members.rows.get(positions.clone()).ok_or_else(invalid)?;
            rows.push(TickOrganizationMembershipRow {
                organization_id,
                members: group,
            });
        }
        Ok(MembershipLoan {
            rows,
            owner,
            _fee: fee,
        })
    }
}

impl ProjectedMembership<'_> {
    pub(in crate::world) fn pay_serialization<C: FnMut() -> bool>(
        &self,
        base: &WorldState,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        self.qualify(ctx)?;
        if !std::ptr::eq(self.base, base) {
            return Err(invalid());
        }
        let continuity = &base
            .world_rules
            .as_ref()
            .ok_or_else(invalid)?
            .organization_continuity;
        ctx.charge_work(self.organizations.len() as u64, 0)?;
        let longest_organization = self
            .organizations
            .iter()
            .map(|(key, _)| key.len())
            .max()
            .unwrap_or(0);
        // Each pass merges retained and edited organization keys and verifies
        // the sorted input. Cover both passes before hashing the borrowed rows.
        for key in continuity
            .registrations
            .keys()
            .chain(continuity.membership_history.keys())
        {
            let comparison = key.len().saturating_add(longest_organization);
            ctx.charge_work(8, 8_u64.saturating_mul(comparison as u64))?;
        }
        for (organization, range) in &self.organizations {
            ctx.charge_work(12, 12_u64.saturating_mul(longest_organization as u64))?;
            for _ in 0..3 {
                pay_lookup(continuity.registrations.len(), organization, ctx)?;
                pay_lookup(continuity.membership_history.len(), organization, ctx)?;
            }
            let registration = continuity
                .registrations
                .get(*organization)
                .ok_or_else(invalid)?;
            let history = continuity.membership_history.get(*organization);
            let members = self.histories.get(range.clone()).ok_or_else(invalid)?;
            ctx.charge_work(members.len() as u64, 0)?;
            let longest_member = members
                .iter()
                .map(|row| row.member.len())
                .max()
                .unwrap_or(0);
            let bindings = &registration.membership_controller_bindings;
            for key in bindings
                .keys()
                .chain(history.into_iter().flat_map(|rows| rows.keys()))
            {
                let comparison = key.len().saturating_add(longest_member);
                ctx.charge_work(8, 8_u64.saturating_mul(comparison as u64))?;
            }
            for row in members {
                ctx.charge_work(12, 12_u64.saturating_mul(longest_member as u64))?;
                for _ in 0..2 {
                    pay_lookup(bindings.len(), row.member, ctx)?;
                    pay_lookup(history.map_or(0, |rows| rows.len()), row.member, ctx)?;
                }
            }
        }
        Ok(())
    }
}
