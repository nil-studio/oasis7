//! Full paid threat replacement after the native Claims epoch.

use super::{
    TickFrame, agents::pay_lookup, build_factory::MapGrowth, claim_due::ClaimGrantStages,
    claims::ClaimRosterStage,
};
use crate::world::{
    paged_actions::PagedActionError,
    threat_heatmap::{ThreatRisk, crisis_risks, war_risks},
};
use crate::{CrisisState, WarState, WorldState};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{
    MemoryClass, MemoryReservation, ReservedValue, requested_btree_bytes,
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{cmp::Ordering, collections::BTreeMap};

type Result<T> = std::result::Result<T, PagedActionError>;
type RawStages<'a, T> = &'a [(&'a str, Option<&'a T>)];
const CAPACITY: &str = "tick threat heatmap capacity or source pool";
const REFUSED: &str = "tick threat heatmap publication refused";

/// Earlier accepted raw war/crisis files at their original outer keys, in
/// order. `None` removes that file. The owner passes the qualified same-pool
/// loan after ordinary actions and gameplay lifecycle have run.
#[derive(Clone, Copy, Default)]
pub(super) struct ThreatStages<'a> {
    pub(super) wars: RawStages<'a, WarState>,
    pub(super) crises: RawStages<'a, CrisisState>,
}

/// These stages immediately precede consensus in the ordinary native order.
// dark: #8600
pub(super) enum ClaimThreatStage<'a> {
    Claim(ClaimRosterStage<'a>),
    Heatmap(&'a BTreeMap<String, i64>),
}

pub(super) struct PaidThreatHeatmap {
    rows: BTreeMap<String, i64>,
    tree: Option<MemoryReservation>,
    keys: MemoryReservation,
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Finish the actual private Claims epoch, then rebuild threat. The caller
    /// propagates failure before consensus/seal, even after earlier Claims
    /// were accepted inside this detached frame.
    // dark: #8600
    pub(super) fn contribute_claims_and_threat(
        self,
        claims: ClaimGrantStages<'_>,
        sources: Option<&ReservedValue<ThreatStages<'_>>>,
        maximum: usize,
        mut admit: impl FnMut(ClaimThreatStage<'_>, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Self> {
        let mut frame = self.contribute_claim_epochs(claims, maximum, |stage, ctx| {
            admit(ClaimThreatStage::Claim(stage), ctx)
        })?;
        let heatmap = frame.contribute(|ctx| {
            let heatmap =
                prepare_heatmap(&frame.agents.projection_base().state, sources, maximum, ctx)?;
            if !admit(ClaimThreatStage::Heatmap(&heatmap.rows), ctx)? {
                return Err(PagedActionError::Invalid(REFUSED));
            }
            Ok(heatmap)
        })?;
        frame.threat = Some(heatmap);
        Ok(frame)
    }

    /// Read the actual accepted replacement, including an empty one. The
    /// enclosing consensus/publication must not substitute the older map.
    // dark: #8600
    pub(super) fn accepted_threat(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&BTreeMap<String, i64>>> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        let Some(heatmap) = &self.threat else {
            return Ok(None);
        };
        if !heatmap.keys.uses_budget(ctx.memory_budget())
            || heatmap
                .tree
                .as_ref()
                .is_some_and(|tree| !tree.uses_budget(ctx.memory_budget()))
        {
            return Err(PagedActionError::Invalid(CAPACITY));
        }
        Ok(Some(&heatmap.rows))
    }
}

fn prepare_heatmap<C: FnMut() -> bool>(
    state: &WorldState,
    sources: Option<&ReservedValue<ThreatStages<'_>>>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidThreatHeatmap> {
    ctx.qualify_owned_control_allocations()?;
    ctx.charge_work(1, 0)?;
    if sources.is_some_and(|source| !source.uses_budget(ctx.memory_budget())) {
        return Err(PagedActionError::Invalid(CAPACITY));
    }
    let stages = sources.map(|source| **source).unwrap_or_default();
    let mut heatmap = PaidThreatHeatmap {
        rows: BTreeMap::new(),
        tree: None,
        keys: ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?,
    };
    visit_latest(&state.wars, stages.wars, ctx, |war, ctx| {
        for risk in war_risks(war) {
            heatmap.add(risk, maximum, ctx)?;
        }
        Ok(())
    })?;
    visit_latest(&state.crises, stages.crises, ctx, |crisis, ctx| {
        for risk in crisis_risks(crisis) {
            heatmap.add(risk, maximum, ctx)?;
        }
        Ok(())
    })?;
    Ok(heatmap)
}

impl PaidThreatHeatmap {
    pub(super) fn prepay_replacement<C: FnMut() -> bool>(
        &self,
        previous: &BTreeMap<String, i64>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        ctx.charge_work(previous.len() as u64, 0)?;
        for key in previous.keys() {
            ctx.charge_work(1, key.capacity() as u64)?;
        }
        Ok(())
    }

    pub(super) fn install(
        self,
        target: &mut BTreeMap<String, i64>,
        previous: &mut Option<(MemoryReservation, Option<MemoryReservation>)>,
    ) {
        *target = self.rows;
        *previous = Some((self.keys, self.tree));
    }

    fn add<C: FnMut() -> bool>(
        &mut self,
        risk: ThreatRisk<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<()> {
        let key_bytes = risk
            .key_len()
            .filter(|&bytes| bytes <= maximum)
            .ok_or(PagedActionError::Invalid(CAPACITY))?;
        ctx.charge_work(1, key_bytes as u64)?;
        let mut key_fee = ctx
            .memory_budget()
            .reserve(key_bytes, MemoryClass::Ordinary)?;
        let key = risk.key(key_bytes);
        pay_lookup(self.rows.len(), &key, ctx)?;
        if let Some(score) = self.rows.get_mut(&key) {
            *score = score
                .checked_add(risk.score)
                .ok_or(PagedActionError::Invalid(CAPACITY))?;
            return Ok(());
        }
        let count = self
            .rows
            .len()
            .checked_add(1)
            .ok_or(PagedActionError::Invalid(CAPACITY))?;
        let bytes = requested_btree_bytes::<String, i64>(count)
            .and_then(|tree| tree.checked_add(self.keys.bytes()))
            .and_then(|bytes| bytes.checked_add(key_bytes))
            .ok_or(PagedActionError::Invalid(CAPACITY))?;
        if bytes > maximum {
            return Err(PagedActionError::Invalid(CAPACITY));
        }
        pay_lookup(count, &key, ctx)?;
        let growth = MapGrowth::prepare::<String, i64, _>(count, self.tree.as_ref(), ctx)?;
        self.keys
            .merge(&mut key_fee)
            .map_err(PagedActionError::Invalid)?;
        growth.apply(&mut self.tree);
        self.rows.insert(key, risk.score);
        Ok(())
    }
}

fn visit_latest<T, C: FnMut() -> bool>(
    base: &BTreeMap<String, T>,
    stages: RawStages<'_, T>,
    ctx: &mut ControlPageContext<'_, C>,
    mut visit: impl FnMut(&T, &mut ControlPageContext<'_, C>) -> Result<()>,
) -> Result<()> {
    // Own only a funded temporary index of borrowed staged keys and rows.
    // Repeated changes replace the same key, leaving the last accepted state.
    let scratch = requested_btree_bytes::<&str, Option<&T>>(stages.len())
        .ok_or(PagedActionError::Invalid(CAPACITY))?;
    let _scratch = ctx
        .memory_budget()
        .reserve(scratch, MemoryClass::Ordinary)?;
    let mut latest = BTreeMap::new();
    for &(key, row) in stages {
        pay_lookup(latest.len().saturating_add(1), key, ctx)?;
        latest.insert(key, row);
    }
    let mut retained = base.iter().peekable();
    let mut staged = latest.into_iter().peekable();
    loop {
        let order = match (retained.peek(), staged.peek()) {
            (Some((left, _)), Some((right, _))) => {
                ctx.charge_work(1, left.len().saturating_add(right.len()) as u64)?;
                left.as_str().cmp(right)
            }
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => break,
        };
        ctx.charge_work(1, 0)?;
        if order == Ordering::Less {
            let (_, row) = retained.next().expect("retained threat row peeked");
            visit(row, ctx)?;
        } else {
            if order == Ordering::Equal {
                let _ = retained.next();
            }
            let (_, row) = staged.next().expect("staged threat row peeked");
            if let Some(row) = row {
                visit(row, ctx)?;
            }
        }
    }
    Ok(())
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_threat_heatmap_tests.rs"]
mod tests;
impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn refresh_paid_threat(&mut self, maximum: usize) -> Result<()> {
        let heatmap = self.contribute(|ctx| {
            let state = &self.base.state;
            let mut heatmap = PaidThreatHeatmap {
                rows: BTreeMap::new(),
                tree: None,
                keys: ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?,
            };
            self.war_declarations.visit(state, ctx, |key, war, ctx| {
                if !self.wars.is_settled(key, ctx)? {
                    for risk in war_risks(war) {
                        heatmap.add(risk, maximum, ctx)?;
                    }
                }
                Ok(false)
            })?;
            let edits = self.crises.project(state, maximum, ctx)?;
            let rows = edits.as_deref().map_or(&[][..], Vec::as_slice);
            visit_latest(&state.crises, rows, ctx, |crisis, ctx| {
                for risk in crisis_risks(crisis) {
                    heatmap.add(risk, maximum, ctx)?;
                }
                Ok(())
            })?;
            Ok(heatmap)
        })?;
        self.threat = Some(heatmap);
        Ok(())
    }
}
#[cfg(test)]
#[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
impl PaidThreatHeatmap {
    pub(super) fn rows(&self) -> &BTreeMap<String, i64> {
        &self.rows
    }
}
