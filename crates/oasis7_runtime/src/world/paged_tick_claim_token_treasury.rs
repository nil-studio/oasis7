//! Bounded arbitrary treasury writes for native terminal claim settlements.

use super::{
    Admitted, ClaimTokenWrite, ControlPageContext, ECOSYSTEM, MapGrowth, MemoryClass,
    MemoryReservation, PreparedTokens, Result, StarterRows, Update, invalid, pay_lookup,
};
use crate::world::claim_acquisition_admission::LIVEOPS;
use oasis7_world_state::world::agent_claim_terminal_replay::AgentClaimTerminalPlan;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct OtherTreasuries {
    pub(super) rows: BTreeMap<String, Update<u128>>,
    pub(super) nodes: Option<MemoryReservation>,
}

impl OtherTreasuries {
    pub(super) fn accepted<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<u128>> {
        if self.rows.is_empty() {
            return Ok(None);
        }
        pay_lookup(self.rows.len(), key, ctx)?;
        let Some(row) = self.rows.get(key) else {
            return Ok(None);
        };
        StarterRows::check_row(row, ctx)?;
        Ok(Some(row.value))
    }
}

struct PreparedOtherTreasuries {
    rows: [Option<Update<u128>>; 3],
    growth: MapGrowth,
}

pub(in super::super) struct PreparedTerminalTokens {
    account: Option<PreparedTokens>,
    ecosystem: Option<u128>,
    liveops: Option<u128>,
    remaining: Option<PreparedOtherTreasuries>,
}

impl PreparedTerminalTokens {
    pub(in super::super) fn apply(self, tokens: &mut StarterRows<'_>) {
        if let Some(account) = self.account {
            account.apply(tokens);
        }
        if let Some(ecosystem) = self.ecosystem {
            tokens.ecosystem_treasury = Some(ecosystem);
        }
        if let Some(liveops) = self.liveops {
            tokens.liveops_treasury = Some(liveops);
        }
        if let Some(extra) = self.remaining {
            extra.growth.apply(&mut tokens.other_treasury.nodes);
            for mut update in extra.rows.into_iter().flatten() {
                tokens
                    .other_treasury
                    .rows
                    .insert(std::mem::take(&mut update.key), update);
            }
        }
    }
}

impl StarterRows<'_> {
    /// Borrow only accepted treasury changes, preserving a present zero.
    // dark: #8600
    pub(in super::super) fn accepted_terminal_treasury<C: FnMut() -> bool>(
        &self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<u128>> {
        self.qualify(ctx)?;
        ctx.charge_work(1, key.len() as u64)?;
        match key {
            ECOSYSTEM | LIVEOPS => Ok(self.accepted_treasury(key)),
            _ => self.other_treasury.accepted(key, ctx),
        }
    }

    /// Apply eventual absolute token effects from the actual terminal replay.
    /// The preceding upkeep's Ecosystem credit survives unless terminal replay
    /// read and replaced the same bucket. Its other token effects are already
    /// reflected in the plan. An absent account remains absent.
    pub(in super::super) fn prepare_terminal_token_write<C: FnMut() -> bool>(
        &self,
        owner: &str,
        plan: AgentClaimTerminalPlan<'_>,
        preceding_ecosystem: Option<u128>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedTerminalTokens> {
        self.qualify(ctx)?;
        let mut ecosystem = preceding_ecosystem;
        let mut liveops = None;
        let mut remaining = std::array::from_fn(|_| None);
        let mut count = self.other_treasury.rows.len();
        let mut additional_bytes = 0_usize;
        for (slot, change) in remaining.iter_mut().zip(plan.treasury) {
            let Some((key, value)) = change else {
                continue;
            };
            ctx.charge_work(1, key.len() as u64)?;
            match key {
                ECOSYSTEM => ecosystem = Some(value),
                LIVEOPS => liveops = Some(value),
                key => {
                    let present = self.other_treasury.accepted(key, ctx)?.is_some();
                    count = count
                        .checked_add(usize::from(!present))
                        .ok_or_else(invalid)?;
                    additional_bytes = additional_bytes
                        .checked_add(key.len())
                        .ok_or_else(invalid)?;
                    if additional_bytes > maximum {
                        return Err(invalid());
                    }
                    pay_lookup(count, key, ctx)?;
                    let fee = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
                    *slot = Some(Update::new(key, Admitted::new(value, fee), ctx)?);
                }
            }
        }
        let remaining = if remaining.iter().any(Option::is_some) {
            let growth = MapGrowth::prepare::<String, Update<u128>, _>(
                count,
                self.other_treasury.nodes.as_ref(),
                ctx,
            )?;
            Some(PreparedOtherTreasuries {
                rows: remaining,
                growth,
            })
        } else {
            None
        };
        let account = plan
            .account
            .map(|account| {
                self.prepare_token_write(
                    ClaimTokenWrite {
                        key: owner,
                        account_id: account.account_id,
                        liquid: account.liquid,
                        vested: account.vested,
                        restricted: account.restricted,
                        fee_grant: account.fee_grant,
                        supply: plan.supply,
                        ecosystem: None,
                        liveops: None,
                    },
                    maximum - additional_bytes,
                    ctx,
                )
            })
            .transpose()?;
        Ok(PreparedTerminalTokens {
            account,
            ecosystem,
            liveops,
            remaining,
        })
    }
}
