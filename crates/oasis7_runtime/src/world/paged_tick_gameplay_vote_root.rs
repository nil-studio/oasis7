//! Borrow paid native vote edits for canonical Tick state serialization.
use super::super::claims::root::{Edit, pay_projection};
use super::*;
use oasis7_world_state::state::TickVoteRow;

pub(in super::super) struct ProjectedVotes<'a> {
    pub(in super::super) rows: Vec<TickVoteRow<'a>>,
    _memory: MemoryReservation,
}

impl GameplayVoteRows<'_> {
    pub(in super::super) fn project<C: FnMut() -> bool>(
        &self,
        base: &WorldState,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<ProjectedVotes<'_>>> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(2, 0)?;
        if !std::ptr::eq(self.base, base) || !self.pool.same_pool(ctx.memory_budget()) {
            return Err(invalid());
        }
        if self.rows.is_empty() {
            return Ok(None);
        }
        let outer_bytes = self
            .rows
            .len()
            .checked_mul(size_of::<TickVoteRow<'_>>())
            .ok_or_else(invalid)?;
        let bytes = self.rows.values().try_fold(outer_bytes, |bytes, row| {
            ctx.charge_work(1, 0)?;
            row.ballots
                .len()
                .checked_mul(size_of::<Edit<'_, GovernanceVoteBallotState>>())
                .and_then(|ballots| bytes.checked_add(ballots))
                .and_then(|bytes| {
                    bytes.checked_add(row.tallies.len().checked_mul(size_of::<Edit<'_, u64>>())?)
                })
                .filter(|&bytes| bytes <= maximum)
                .ok_or_else(invalid)
        })?;
        ctx.charge_work(1, bytes as u64)?;
        let memory = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut rows = Vec::with_capacity(self.rows.len());
        if rows.capacity() != self.rows.len() {
            return Err(invalid());
        }

        // The outer canonical map merges retained and changed keys. Each
        // changed key also performs one membership lookup per hash pass.
        for key in base.governance_votes.keys().chain(self.rows.keys()) {
            ctx.charge_work(8, (key.len() as u64).saturating_mul(16))?;
        }
        let empty_ballots = BTreeMap::new();
        let empty_tallies = BTreeMap::new();
        for key in self.rows.keys() {
            let row = self.row(key, ctx)?.ok_or_else(invalid)?;
            for _ in 0..3 {
                pay_lookup(base.governance_votes.len(), key, ctx)?;
            }
            let retained = base.governance_votes.get(key);
            let mut ballots = Vec::with_capacity(row.ballots.len());
            let mut tallies = Vec::with_capacity(row.tallies.len());
            if ballots.capacity() != row.ballots.len() || tallies.capacity() != row.tallies.len() {
                return Err(invalid());
            }
            for (voter, ballot) in &row.ballots {
                check_vote_projection_row(ballot, ctx)?;
                ballots.push((voter.as_str(), Some(&ballot.value)));
            }
            for (option, tally) in &row.tallies {
                check_vote_projection_row(tally, ctx)?;
                tallies.push((option.as_str(), tally.value.as_ref()));
            }
            pay_projection(
                retained.map_or(&empty_ballots, |row| &row.votes_by_agent),
                &ballots,
                ctx,
            )?;
            pay_projection(
                retained.map_or(&empty_tallies, |row| &row.tallies),
                &tallies,
                ctx,
            )?;
            rows.push(TickVoteRow {
                key,
                ballots,
                tallies,
                total_weight: row.total_weight,
                last_updated_at: row.updated_at,
            });
        }
        Ok(Some(ProjectedVotes {
            rows,
            _memory: memory,
        }))
    }
}

fn check_vote_projection_row<V>(
    row: &Update<V>,
    ctx: &mut ControlPageContext<'_, impl FnMut() -> bool>,
) -> Result<()> {
    ctx.charge_work(1, 0)?;
    if !row.fee.uses_budget(ctx.memory_budget()) || !row._key_fee.uses_budget(ctx.memory_budget()) {
        return Err(invalid());
    }
    Ok(())
}
