//! Paid latest alliance rows for the ordinary Tick.
use super::super::{Admitted, Update};
use super::{agents::pay_lookup, build_factory::MapGrowth};
use crate::world::paged_actions::PagedActionError;
use crate::{AllianceState, WorldState};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use oasis7_world_state::state::TickAllianceRows;
use std::{collections::BTreeMap, mem::size_of};

type Result<T> = std::result::Result<T, PagedActionError>;

pub(super) struct AllianceRows<'world> {
    base: &'world WorldState,
    rows: BTreeMap<String, Update<AllianceState>>,
    nodes: Option<MemoryReservation>,
}

pub(super) struct ProjectedAlliances<'a> {
    edits: Vec<(&'a str, Option<&'a AllianceState>)>,
    _fee: MemoryReservation,
}

impl ProjectedAlliances<'_> {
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
        for key in base.alliances.keys().chain(self.rows.keys()) {
            // Both serialization passes compare the sorted retained and edited keys.
            ctx.charge_work(6, (key.len() as u64).saturating_mul(6))?;
        }
        for (key, row) in &self.rows {
            // Each pass also calculates the final map length.
            pay_lookup(base.alliances.len(), key, ctx)?;
            pay_lookup(base.alliances.len(), key, ctx)?;
            edits.push((key.as_str(), Some(self.qualify_row(row, ctx)?)));
        }
        Ok(Some(ProjectedAlliances { edits, _fee: fee }))
    }

    fn qualify_row<'a, C: FnMut() -> bool>(
        &'a self,
        row: &'a Update<AllianceState>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<&'a AllianceState> {
        if !row.fee.uses_budget(ctx.memory_budget())
            || !row._key_fee.uses_budget(ctx.memory_budget())
            || self
                .nodes
                .as_ref()
                .is_some_and(|fee| !fee.uses_budget(ctx.memory_budget()))
        {
            return Err(invalid());
        }
        Ok(&row.value)
    }

    pub(super) fn get<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&AllianceState>> {
        pay_lookup(self.rows.len(), key, ctx)?;
        if let Some(row) = self.rows.get(key) {
            return self.qualify_row(row, ctx).map(Some);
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
            if !self.rows.contains_key(key) && member_of(row, ctx)? {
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
            if member_of(self.qualify_row(row, ctx)?, ctx)? {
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
        let mut bytes = members
            .len()
            .checked_mul(size_of::<String>())
            .ok_or_else(invalid)?;
        for text in [key, proposer, charter]
            .into_iter()
            .chain(members.iter().map(String::as_str))
        {
            ctx.charge_work(1, text.len() as u64)?;
            bytes = bytes.checked_add(text.len()).ok_or_else(invalid)?;
        }
        if bytes
            .checked_add(key.len())
            .and_then(|bytes| bytes.checked_add(size_of::<AllianceState>()))
            .is_none_or(|bytes| bytes > maximum)
        {
            return Err(invalid());
        }
        let count = self.rows.len().checked_add(1).ok_or_else(invalid)?;
        pay_lookup(count, key, ctx)?;
        let growth = MapGrowth::prepare::<String, Update<AllianceState>, _>(
            count,
            self.nodes.as_ref(),
            ctx,
        )?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let row = Update::new(
            key,
            Admitted::new(
                AllianceState {
                    alliance_id: key.to_owned(),
                    formed_by_agent_id: proposer.to_owned(),
                    members: members.to_vec(),
                    charter: charter.to_owned(),
                    formed_at: now,
                },
                fee,
            ),
            ctx,
        )?;
        Ok(PreparedAlliance { row, growth })
    }
}

pub(super) struct PreparedAlliance {
    row: Update<AllianceState>,
    growth: MapGrowth,
}

impl PreparedAlliance {
    pub(super) fn apply(mut self, rows: &mut AllianceRows<'_>) {
        self.growth.apply(&mut rows.nodes);
        rows.rows
            .insert(std::mem::take(&mut self.row.key), self.row);
    }
}
