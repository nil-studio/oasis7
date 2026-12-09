//! Original meta progression replay with paid ownership of one latest row.
use super::{DomainEvent, MetaProgressState, WorldTime};
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use std::{collections::BTreeMap, mem::size_of};

const TIERS: [(&str, i64); 3] = [("bronze", 20), ("silver", 50), ("gold", 100)];

#[derive(Clone, Copy)]
pub struct MetaProgressGrant<'a> {
    pub operator: &'a str,
    pub target: &'a str,
    track: &'a str,
    points: i64,
    achievement: Option<&'a str>,
}

impl<'a> MetaProgressGrant<'a> {
    pub fn from_event(event: &'a DomainEvent) -> Option<Self> {
        let DomainEvent::MetaProgressGranted {
            operator_agent_id,
            target_agent_id,
            track,
            points,
            achievement_id,
        } = event
        else {
            return None;
        };
        Some(Self {
            operator: operator_agent_id,
            target: target_agent_id,
            track,
            points: *points,
            achievement: achievement_id.as_deref(),
        })
    }

    fn next(self, retained: Option<&MetaProgressState>) -> i64 {
        retained
            .and_then(|row| row.track_points.get(self.track).copied())
            .unwrap_or_default()
            .saturating_add(self.points)
    }

    pub(super) fn apply(self, now: WorldTime, progress: &mut MetaProgressState) {
        let next = self.next(Some(progress));
        progress.track_points.insert(self.track.to_owned(), next);
        progress.total_points = progress.total_points.saturating_add(self.points);
        progress.last_granted_at = now;
        if let Some(id) = self.achievement
            && !progress.achievements.iter().any(|value| value == id)
        {
            progress.achievements.push(id.to_owned());
        }
        for (tier, threshold) in TIERS {
            if next >= threshold {
                let tiers = progress
                    .unlocked_tiers
                    .entry(self.track.to_owned())
                    .or_default();
                if !tiers.iter().any(|value| value == tier) {
                    tiers.push(tier.to_owned());
                }
                let mut id = String::with_capacity(6 + self.track.len() + tier.len());
                id.push_str("tier.");
                id.push_str(self.track);
                id.push('.');
                id.push_str(tier);
                if !progress.achievements.contains(&id) {
                    progress.achievements.push(id);
                }
            }
        }
        if let Some(tiers) = progress.unlocked_tiers.get_mut(self.track) {
            tiers.sort_unstable();
            tiers.dedup();
        }
        progress.achievements.sort_unstable();
        progress.achievements.dedup();
    }
}

#[derive(Debug)]
pub struct OwnedMetaProgress {
    row: MetaProgressState,
    fee: MemoryReservation,
}

impl OwnedMetaProgress {
    pub fn value(&self) -> &MetaProgressState {
        &self.row
    }

    pub fn transfer_into(
        mut self,
        fee: &mut MemoryReservation,
    ) -> Result<MetaProgressState, ControlPageError> {
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        Ok(self.row)
    }
}

fn overflow() -> ControlPageError {
    ControlPageError::Invalid("tick meta progress row allocation")
}

fn add(left: usize, right: usize) -> Result<usize, ControlPageError> {
    left.checked_add(right).ok_or_else(overflow)
}

fn bytes<T>(count: usize) -> Result<usize, ControlPageError> {
    count.checked_mul(size_of::<T>()).ok_or_else(overflow)
}

#[derive(Default)]
struct Allocation {
    total: usize,
    longest: usize,
}

impl Allocation {
    fn add(&mut self, amount: usize) -> Result<(), ControlPageError> {
        self.total = add(self.total, amount)?;
        self.longest = self.longest.max(amount);
        Ok(())
    }

    fn strings<C: FnMut() -> bool>(
        &mut self,
        values: &[String],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), ControlPageError> {
        self.total = add(self.total, bytes::<String>(values.len())?)?;
        for value in values {
            ctx.charge_work(1, value.len() as u64)?;
            self.add(value.len())?;
        }
        Ok(())
    }
}

fn pay(
    count: usize,
    width: usize,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<(), ControlPageError> {
    let height = (usize::BITS - count.max(1).leading_zeros()) as u64;
    let comparisons = 32_u64.saturating_mul(count as u64).saturating_mul(height);
    ctx.charge_work(
        comparisons,
        comparisons.saturating_mul(width as u64).saturating_mul(2),
    )
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Prepare the latest original grant while borrowing every untouched Actor row.
    pub fn prepare_meta_progress_row(
        &mut self,
        grant: MetaProgressGrant<'_>,
        current: Option<&MetaProgressState>,
        now: WorldTime,
        maximum: usize,
    ) -> Result<OwnedMetaProgress, ControlPageError> {
        self.run(|ctx| prepare(grant, current, now, maximum, ctx))
    }
}

fn prepare<C: FnMut() -> bool>(
    grant: MetaProgressGrant<'_>,
    current: Option<&MetaProgressState>,
    now: WorldTime,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedMetaProgress, ControlPageError> {
    ctx.qualify_owned_control_allocations()?;
    let mut allocation = Allocation::default();
    let id = current.map_or(grant.target, |row| row.agent_id.as_str());
    allocation.add(id.len())?;
    let points_count = current.map_or(0, |row| row.track_points.len());
    let tier_count = current.map_or(0, |row| row.unlocked_tiers.len());
    pay(points_count.max(1), grant.track.len(), ctx)?;
    pay(tier_count.max(1), grant.track.len(), ctx)?;
    let next = grant.next(current);
    let unlocks = TIERS
        .iter()
        .filter(|(_, threshold)| next >= *threshold)
        .count();
    let mut target_tiers = 0usize;
    if let Some(row) = current {
        for track in row.track_points.keys() {
            ctx.charge_work(1, track.len() as u64)?;
            allocation.add(track.len())?;
        }
        for (track, tiers) in &row.unlocked_tiers {
            ctx.charge_work(1, track.len() as u64)?;
            allocation.add(track.len())?;
            allocation.strings(tiers, ctx)?;
            if track == grant.track {
                target_tiers = tiers.len();
            }
        }
        allocation.strings(&row.achievements, ctx)?;
    }

    let new_points_track = current.is_none_or(|row| !row.track_points.contains_key(grant.track));
    let new_tier_track =
        unlocks > 0 && current.is_none_or(|row| !row.unlocked_tiers.contains_key(grant.track));
    if new_points_track {
        allocation.add(grant.track.len())?;
    }
    if new_tier_track {
        allocation.add(grant.track.len())?;
    }
    let points_tree =
        requested_btree_bytes::<String, i64>(add(points_count, usize::from(new_points_track))?)
            .ok_or_else(overflow)?;
    let tiers_tree =
        requested_btree_bytes::<String, Vec<String>>(add(tier_count, usize::from(new_tier_track))?)
            .ok_or_else(overflow)?;
    let old_achievements = current.map_or(0, |row| row.achievements.len());
    let added_achievements = add(unlocks, usize::from(grant.achievement.is_some()))?;
    let achievements = add(old_achievements, added_achievements)?;
    allocation.add(bytes::<String>(add(unlocks, added_achievements)?)?)?;
    if let Some(id) = grant.achievement {
        allocation.add(id.len())?;
    }
    let scratch = add(grant.track.len(), 6 + "bronze".len())?;
    for (tier, threshold) in TIERS {
        if next >= threshold {
            allocation.add(tier.len())?;
            allocation.add(add(grant.track.len(), 6 + tier.len())?)?;
        }
    }
    let nodes = add(points_tree, tiers_tree)?;
    let total = add(
        add(allocation.total, nodes)?,
        size_of::<OwnedMetaProgress>(),
    )?;
    if add(total, scratch)? > maximum {
        return Err(overflow());
    }
    ctx.charge_work(4, add(total, scratch)? as u64)?;
    pay(add(1, achievements)?, allocation.longest, ctx)?;
    pay(
        add(add(1, target_tiers)?, unlocks)?,
        allocation.longest,
        ctx,
    )?;
    let fee = ctx.memory_budget().reserve(total, MemoryClass::Ordinary)?;
    let _scratch = ctx
        .memory_budget()
        .reserve(scratch, MemoryClass::Ordinary)?;
    let mut staged = MetaProgressState {
        agent_id: id.to_owned(),
        track_points: current.map_or_else(BTreeMap::new, |row| row.track_points.clone()),
        total_points: current.map_or(0, |row| row.total_points),
        achievements: Vec::with_capacity(achievements),
        unlocked_tiers: BTreeMap::new(),
        last_granted_at: now,
    };
    if let Some(row) = current {
        staged.achievements.extend(row.achievements.iter().cloned());
        for (track, tiers) in &row.unlocked_tiers {
            let added = if track == grant.track { unlocks } else { 0 };
            let mut owned = Vec::with_capacity(add(tiers.len(), added)?);
            owned.extend(tiers.iter().cloned());
            staged.unlocked_tiers.insert(track.clone(), owned);
        }
    }
    if new_tier_track {
        staged
            .unlocked_tiers
            .insert(grant.track.to_owned(), Vec::with_capacity(unlocks));
    }
    grant.apply(now, &mut staged);
    Ok(OwnedMetaProgress { row: staged, fee })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AgentCell, WorldState, agent_state::AgentState,
        world::governance_meta_publication::PreparedGovernanceMetaEvent,
    };
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_formal_protocol::incremental_value::ValueIoBudget;
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_abi::CanonicalCborWorkV1;

    #[test]
    fn paid_grants_match_native_rows_with_saturation_and_preexisting_history() {
        const CAP: usize = 1 << 20;
        let mut hot = WorldState::default();
        for id in ["operator", "recipient"] {
            hot.agents.insert(
                id.into(),
                AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
            );
        }
        hot.meta_progress.insert(
            "recipient".into(),
            MetaProgressState {
                agent_id: "legacy-embedded-id".into(),
                track_points: BTreeMap::from([("track".into(), 49), ("other".into(), 12)]),
                total_points: i64::MAX - 25,
                achievements: vec!["z".into(), "repeat".into(), "repeat".into()],
                unlocked_tiers: BTreeMap::from([
                    ("track".into(), vec!["bronze".into(), "bronze".into()]),
                    ("other".into(), vec!["legacy".into()]),
                ]),
                last_granted_at: 1,
            },
        );
        let pool = MemoryBudget::new(CAP, 0).unwrap();
        let mut quota = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let work = CanonicalCborWorkV1 {
            visits_remaining: 1 << 20,
            bytes_remaining: 1 << 22,
            max_depth: 64,
            max_map_keys: 1 << 16,
            max_key_bytes: 1 << 16,
        };
        let mut ctx = ControlPageContext::new(&pool, &mut quota, work, 1 << 20, || false).unwrap();
        let mut paid: Option<OwnedMetaProgress> = None;
        for (now, points) in [(2, 51), (3, i64::MAX), (4, i64::MIN)] {
            let event = DomainEvent::MetaProgressGranted {
                operator_agent_id: "operator".into(),
                target_agent_id: "recipient".into(),
                track: "track".into(),
                points,
                achievement_id: Some("repeat".into()),
            };
            let fields = MetaProgressGrant::from_event(&event).unwrap();
            let current = paid
                .as_ref()
                .map(OwnedMetaProgress::value)
                .or_else(|| hot.meta_progress.get("recipient"));
            let candidate = ctx
                .prepare_meta_progress_row(fields, current, now, CAP)
                .unwrap();
            PreparedGovernanceMetaEvent::prepare(&hot, &event, now)
                .unwrap()
                .install_infallible(&mut hot);
            assert_eq!(candidate.value(), &hot.meta_progress["recipient"]);
            assert_eq!(candidate.value().agent_id, "legacy-embedded-id");
            assert_eq!(
                candidate.value().unlocked_tiers["track"],
                ["bronze", "gold", "silver"]
            );
            assert_eq!(candidate.value().track_points["other"], 12);
            if now == 4 {
                assert_eq!(candidate.value().track_points["track"], -1);
                assert!(
                    ctx.prepare_meta_progress_row(fields, Some(candidate.value()), now, 1)
                        .is_err()
                );
            }
            paid = Some(candidate);
        }
    }
}
