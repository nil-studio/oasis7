//! Paid sparse Claim edits for the original canonical Tick root.
use super::*;
use oasis7_world_state::state::TickClaimFields;

pub(in super::super) type Edit<'a, V> = (&'a str, Option<&'a V>);

pub(in super::super) struct ProjectedClaims<'a> {
    claims: Vec<Edit<'a, AgentClaimState>>,
    sequences: Vec<Edit<'a, u64>>,
    last_epoch: u64,
    _fee: MemoryReservation,
}

impl ProjectedClaims<'_> {
    pub(in super::super) fn fields(&self) -> TickClaimFields<'_> {
        TickClaimFields {
            claims: &self.claims,
            acquisition_sequences: &self.sequences,
            last_epoch: self.last_epoch,
        }
    }
}

impl ClaimRows<'_> {
    pub(in super::super) fn project<C: FnMut() -> bool>(
        &self,
        base: &WorldState,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<ProjectedClaims<'_>>> {
        self.qualify(ctx)?;
        let invalid = || PagedActionError::Invalid("claim root source or capacity");
        if !std::ptr::eq(self.base, base) {
            return Err(invalid());
        }
        let claim_count = self.claim_stage_count();
        let sequence_count = self.sequences.len();
        if claim_count == 0 && sequence_count == 0 && self.last_epoch.is_none() {
            return Ok(None);
        }
        let bytes = claim_count
            .checked_mul(size_of::<Edit<'_, AgentClaimState>>())
            .and_then(|size| {
                sequence_count
                    .checked_mul(size_of::<Edit<'_, u64>>())
                    .and_then(|sequences| size.checked_add(sequences))
            })
            .filter(|&size| size <= maximum)
            .ok_or_else(invalid)?;
        ctx.charge_work(3, bytes as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut claims = Vec::with_capacity(claim_count);
        let mut sequences = Vec::with_capacity(sequence_count);
        if claims.capacity() != claim_count || sequences.capacity() != sequence_count {
            return Err(invalid());
        }
        self.append_claim_stages(&mut claims, ctx)?;
        if !self.rows.is_empty() && self.tombstones.len() != 0 {
            // Replacement keys and terminal keys each arrive sorted. The
            // combined span is sorted in place after admitting comparisons.
            sort_projection(&mut claims, ctx)?;
        }
        for (key, row) in &self.sequences {
            ctx.charge_work(1, 0)?;
            if !row.fee.uses_budget(ctx.memory_budget())
                || !row._key_fee.uses_budget(ctx.memory_budget())
            {
                return Err(invalid());
            }
            sequences.push((key.as_str(), Some(&row.value)));
        }
        pay_projection(&base.agent_claims, &claims, ctx)?;
        pay_projection(&base.agent_claim_acquisition_sequences, &sequences, ctx)?;
        Ok(Some(ProjectedClaims {
            claims,
            sequences,
            last_epoch: self.last_epoch(ctx)?,
            _fee: fee,
        }))
    }
}

pub(in super::super) fn sort_projection<V, C: FnMut() -> bool>(
    rows: &mut [Edit<'_, V>],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    let invalid = || PagedActionError::Invalid("claim root key order capacity");
    let max_key_len = rows.iter().try_fold(0usize, |maximum, (key, _)| {
        ctx.charge_work(1, 0)?;
        Ok::<_, PagedActionError>(maximum.max(key.len()))
    })?;
    let height = usize::BITS - rows.len().leading_zeros();
    let comparisons = rows
        .len()
        .checked_mul(height as usize + 1)
        .and_then(|count| count.checked_mul(24))
        .ok_or_else(invalid)?;
    let key_bytes = comparisons.checked_mul(max_key_len).ok_or_else(invalid)?;
    ctx.charge_work(comparisons as u64, key_bytes as u64)?;
    rows.sort_unstable_by_key(|(key, _)| *key);
    Ok(())
}

pub(in super::super) fn pay_projection<V, C: FnMut() -> bool>(
    retained: &BTreeMap<String, V>,
    edits: &[Edit<'_, V>],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<()> {
    if edits.is_empty() {
        return Ok(());
    }
    for key in retained
        .keys()
        .map(String::as_str)
        .chain(edits.iter().map(|(key, _)| *key))
    {
        ctx.charge_work(8, (key.len() as u64).saturating_mul(16))?;
    }
    for (key, _) in edits {
        // Acquire sequence presence, length and entries on both hash passes.
        for _ in 0..6 {
            pay_lookup(retained.len(), key, ctx)?;
        }
    }
    Ok(())
}
