//! Paid latest alliance rows for the ordinary Tick.
use super::super::{Admitted, Update};
use super::{agents::pay_lookup, build_factory::MapGrowth};
use crate::world::{
    event_processing::{WAR_MAX_ALLIANCE_MEMBERS, WAR_MIN_ALLIANCE_MEMBERS, canonical_alliance_id},
    paged_actions::PagedActionError,
};
use crate::{AllianceState, DomainEvent, WorldState};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use oasis7_world_state::state::TickAllianceRows;
use std::{collections::BTreeMap, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;
type AllianceEdit = Update<Option<AllianceState>>;

pub(super) struct AllianceRows<'world> {
    base: &'world WorldState,
    rows: BTreeMap<String, AllianceEdit>,
    nodes: Option<MemoryReservation>,
}

pub(super) struct ProjectedAlliances<'a> {
    edits: Vec<(&'a str, Option<&'a AllianceState>)>,
    _fee: MemoryReservation,
}

impl ProjectedAlliances<'_> {
    pub(super) fn settlement_edits(&self) -> &[(&str, Option<&AllianceState>)] {
        &self.edits
    }

    pub(super) fn bytes(&self) -> usize {
        self._fee.bytes()
    }

    pub(super) fn fields(&self) -> TickAllianceRows<'_> {
        TickAllianceRows::new(&self.edits)
    }
}

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("ordinary alliance state row")
}

impl<'world> AllianceRows<'world> {
    pub(super) fn new(base: &'world WorldState) -> Self {
        Self {
            base,
            rows: BTreeMap::new(),
            nodes: None,
        }
    }

    pub(super) fn project<C: FnMut() -> bool>(
        &self,
        base: &WorldState,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<ProjectedAlliances<'_>>> {
        let projection = self.settlement_rows(base, maximum, ctx)?;
        if projection.is_some() {
            for key in base.alliances.keys().chain(self.rows.keys()) {
                // Both serialization passes compare the sorted retained and edited keys.
                ctx.charge_work(6, (key.len() as u64).saturating_mul(6))?;
            }
            for key in self.rows.keys() {
                // Each pass also calculates the final map length.
                pay_lookup(base.alliances.len(), key, ctx)?;
                pay_lookup(base.alliances.len(), key, ctx)?;
            }
        }
        Ok(projection)
    }

    // Settlement only needs the paid edits, never a walk over retained alliances.
    pub(super) fn settlement_rows<C: FnMut() -> bool>(
        &self,
        base: &WorldState,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<ProjectedAlliances<'_>>> {
        if !std::ptr::eq(base, self.base) {
            return Err(invalid());
        }
        let count = self.rows.len();
        if count == 0 {
            return Ok(None);
        }
        let bytes = count
            .checked_mul(size_of::<(&str, Option<&AllianceState>)>())
            .filter(|bytes| *bytes <= maximum)
            .ok_or_else(invalid)?;
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(count as u64, bytes as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut edits = Vec::with_capacity(count);
        if edits.capacity() != count {
            return Err(invalid());
        }
        for (key, row) in &self.rows {
            edits.push((key.as_str(), self.qualify_row(row, ctx)?));
        }
        Ok(Some(ProjectedAlliances { edits, _fee: fee }))
    }

    fn qualify_row<'a, C: FnMut() -> bool>(
        &'a self,
        row: &'a AllianceEdit,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&'a AllianceState>> {
        if !row.fee.uses_budget(ctx.memory_budget())
            || !row._key_fee.uses_budget(ctx.memory_budget())
            || self
                .nodes
                .as_ref()
                .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        Ok(row.value.as_ref())
    }

    pub(super) fn get<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&AllianceState>> {
        pay_lookup(self.rows.len(), key, ctx)?;
        if let Some(row) = self.rows.get(key) {
            return self.qualify_row(row, ctx);
        }
        pay_lookup(self.base.alliances.len(), key, ctx)?;
        Ok(self.base.alliances.get(key))
    }

    pub(super) fn current_alliance<C: FnMut() -> bool>(
        &self,
        actor: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&str>> {
        let member_of = |row: &AllianceState, ctx: &mut ControlPageContext<'_, C>| {
            ctx.charge_work(1, 0)?;
            for member in &row.members {
                ctx.charge_work(1, member.len().min(actor.len()) as u64)?;
                if actor == member {
                    return Ok::<_, PagedActionError>(true);
                }
            }
            Ok(false)
        };

        let mut retained = None;
        for (key, row) in &self.base.alliances {
            pay_lookup(self.rows.len(), key, ctx)?;
            if let Some(edit) = self.rows.get(key) {
                self.qualify_row(edit, ctx)?;
            } else if member_of(row, ctx)? {
                retained = Some(key.as_str());
                break;
            }
        }
        for (key, row) in &self.rows {
            if let Some(original) = retained {
                ctx.charge_work(1, original.len().min(key.len()) as u64)?;
                if key.as_str() >= original {
                    break;
                }
            }
            if let Some(row) = self.qualify_row(row, ctx)?
                && member_of(row, ctx)?
            {
                return Ok(Some(key.as_str()));
            }
        }
        Ok(retained)
    }

    pub(super) fn prepare_founding<C: FnMut() -> bool>(
        &self,
        fields: (&str, &str, &[String], &str),
        now: u64,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedAlliance> {
        ctx.qualify_owned_control_allocations()?;
        let (key, proposer, members, charter) = fields;
        if self.get(key, ctx)?.is_some() {
            return Err(invalid());
        }
        self.prepare_live(
            key,
            (key, proposer, charter, now),
            members.iter().map(String::as_str),
            maximum,
            ctx,
        )
    }

    /// Prepare only the alliance-row effect of a native result. This is not
    /// authorization or journal admission; the later publisher owns both.
    // dark: #8600
    #[allow(dead_code)]
    pub(super) fn prepare_membership<C: FnMut() -> bool>(
        &mut self,
        event: &DomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedMembership<'_, 'world>> {
        let edit = self.prepare_membership_edit(event, maximum, ctx)?;
        Ok(PreparedMembership { target: self, edit })
    }

    // dark: #8600
    pub(super) fn prepare_membership_edit<C: FnMut() -> bool>(
        &self,
        event: &DomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedAlliance> {
        enum MembershipEdit<'a> {
            Join(&'a str),
            Leave(&'a str),
            Dissolve(&'a [String]),
        }

        let (key, operator, edit) = match event {
            DomainEvent::AllianceJoined {
                alliance_id,
                operator_agent_id,
                member_agent_id,
            } => (
                alliance_id,
                operator_agent_id,
                MembershipEdit::Join(member_agent_id),
            ),
            DomainEvent::AllianceLeft {
                alliance_id,
                operator_agent_id,
                member_agent_id,
            } => (
                alliance_id,
                operator_agent_id,
                MembershipEdit::Leave(member_agent_id),
            ),
            DomainEvent::AllianceDissolved {
                alliance_id,
                operator_agent_id,
                former_members,
                ..
            } => (
                alliance_id,
                operator_agent_id,
                MembershipEdit::Dissolve(former_members),
            ),
            _ => return Err(invalid()),
        };
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, key.len() as u64)?;
        if key.is_empty() || canonical_alliance_id(key) != key.as_str() {
            return Err(invalid());
        }
        let current = self.get(key, ctx)?.ok_or_else(invalid)?;
        let equal = |left: &str, right: &str, ctx: &mut ControlPageContext<'_, C>| {
            ctx.charge_work(1, left.len().min(right.len()) as u64)?;
            Ok::<_, PagedActionError>(left == right)
        };
        let mut operator_present = false;
        for member in &current.members {
            operator_present |= equal(member, operator, ctx)?;
        }
        if !operator_present {
            return Err(invalid());
        }
        let fields = (
            current.alliance_id.as_str(),
            current.formed_by_agent_id.as_str(),
            current.charter.as_str(),
            current.formed_at,
        );
        match edit {
            MembershipEdit::Join(member) => {
                if current.members.len() >= WAR_MAX_ALLIANCE_MEMBERS {
                    return Err(invalid());
                }
                for original in &current.members {
                    if equal(original, member, ctx)? {
                        return Err(invalid());
                    }
                }
                // The native result sorts and deduplicates the retained
                // strings, but never trims or reassigns the embedded ID.
                let mut sorted = [""; WAR_MAX_ALLIANCE_MEMBERS];
                let mut len = 0;
                for original in current.members.iter().map(String::as_str).chain([member]) {
                    let mut index = 0;
                    while index < len {
                        ctx.charge_work(1, original.len().min(sorted[index].len()) as u64)?;
                        if sorted[index] >= original {
                            break;
                        }
                        index += 1;
                    }
                    if index < len && equal(sorted[index], original, ctx)? {
                        continue;
                    }
                    ctx.charge_work(1, ((len - index + 1) * size_of::<&str>()) as u64)?;
                    sorted.copy_within(index..len, index + 1);
                    sorted[index] = original;
                    len += 1;
                }
                self.prepare_live(key, fields, sorted[..len].iter().copied(), maximum, ctx)
            }
            MembershipEdit::Leave(member) => {
                let mut count = 0;
                for original in &current.members {
                    if !equal(original, member, ctx)? {
                        count += 1;
                    }
                    // prepare_live compares once for sizing and once for copying.
                    ctx.charge_work(2, 2 * original.len().min(member.len()) as u64)?;
                }
                if count == current.members.len() || count < WAR_MIN_ALLIANCE_MEMBERS {
                    return Err(invalid());
                }
                self.prepare_live(
                    key,
                    fields,
                    current
                        .members
                        .iter()
                        .map(String::as_str)
                        .filter(|original| *original != member),
                    maximum,
                    ctx,
                )
            }
            MembershipEdit::Dissolve(former) => {
                if former.len() != current.members.len() {
                    return Err(invalid());
                }
                for (old, exact) in current.members.iter().zip(former) {
                    if !equal(old, exact, ctx)? {
                        return Err(invalid());
                    }
                }
                // Keep a paid tombstone, rather than removing the map entry
                // and accidentally making the retained base visible again.
                self.prepare_edit(key, 0, maximum, || Ok(None), ctx)
            }
        }
    }

    fn prepare_live<'a, C: FnMut() -> bool>(
        &self,
        key: &str,
        fields: (&str, &str, &str, u64),
        members: impl Iterator<Item = &'a str> + Clone,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedAlliance> {
        let (id, founder, charter, time) = fields;
        let mut count = 0usize;
        let mut bytes = 0usize;
        for text in [id, founder, charter] {
            ctx.charge_work(1, text.len() as u64)?;
            bytes = bytes.checked_add(text.len()).ok_or_else(invalid)?;
        }
        for member in members.clone() {
            ctx.charge_work(1, member.len() as u64)?;
            count = count.checked_add(1).ok_or_else(invalid)?;
            bytes = bytes.checked_add(member.len()).ok_or_else(invalid)?;
        }
        let bytes = count
            .checked_mul(size_of::<String>())
            .and_then(|entries| entries.checked_add(bytes))
            .ok_or_else(invalid)?;
        self.prepare_edit(
            key,
            bytes,
            maximum,
            || {
                let mut roster = Vec::with_capacity(count);
                if roster.capacity() != count {
                    return Err(invalid());
                }
                for member in members {
                    roster.push(member.to_owned());
                }
                Ok(Some(AllianceState {
                    alliance_id: id.to_owned(),
                    formed_by_agent_id: founder.to_owned(),
                    members: roster,
                    charter: charter.to_owned(),
                    formed_at: time,
                }))
            },
            ctx,
        )
    }

    fn prepare_edit<C: FnMut() -> bool>(
        &self,
        key: &str,
        bytes: usize,
        maximum: usize,
        build: impl FnOnce() -> Result<Option<AllianceState>>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedAlliance> {
        if bytes
            .checked_add(key.len())
            .and_then(|bytes| bytes.checked_add(size_of::<AllianceState>()))
            .is_none_or(|bytes| bytes > maximum)
        {
            return Err(invalid());
        }
        pay_lookup(self.rows.len(), key, ctx)?;
        let old = self.rows.get(key);
        if let Some(old) = old
            && let Some(row) = self.qualify_row(old, ctx)?
        {
            ctx.charge_work((row.members.len() as u64).saturating_add(4), 0)?;
        }
        let count = self
            .rows
            .len()
            .checked_add(usize::from(old.is_none()))
            .ok_or_else(invalid)?;
        pay_lookup(count, key, ctx)?;
        let growth =
            MapGrowth::prepare::<String, AllianceEdit, _>(count, self.nodes.as_ref(), ctx)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut row = Update::new(key, Admitted::new(None, fee), ctx)?;
        row.value = build()?;
        Ok(PreparedAlliance { row, growth })
    }
}

pub(super) struct PreparedAlliance {
    row: AllianceEdit,
    growth: MapGrowth,
}

impl PreparedAlliance {
    pub(super) fn apply(mut self, rows: &mut AllianceRows<'_>) {
        self.growth.apply(&mut rows.nodes);
        rows.rows
            .insert(std::mem::take(&mut self.row.key), self.row);
    }
}

/// Hold an exclusive loan on the real source bank until the caller installs
/// the prepaid edit after its journal checks. An out-of-order or cross-bank
/// install cannot be expressed through this token.
// dark: #8600
#[allow(dead_code)]
pub(super) struct PreparedMembership<'rows, 'world> {
    target: &'rows mut AllianceRows<'world>,
    edit: PreparedAlliance,
}

impl PreparedMembership<'_, '_> {
    // dark: #8600
    #[allow(dead_code)]
    pub(super) fn apply(self) {
        self.edit.apply(self.target);
    }
}
