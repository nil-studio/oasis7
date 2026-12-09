//! A provisional Event suffix query never establishes accepted-prefix absence.
use super::*;
use oasis7_proto::memory_budget::MemoryReservation;

pub(super) struct ProbeRows<'a> {
    digests: &'a [[u8; 32]],
    matched: Vec<bool>,
    per_event_bytes: u64,
}

impl<'a> ProbeRows<'a> {
    pub(super) fn new(
        digests: &'a [[u8; 32]],
        owner_bytes: usize,
        memory: &MemoryBudget,
        work: &mut CognitionHistoryCborWorkV1,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<(MemoryReservation, Self), ValueTreeError> {
        let count = u64::try_from(digests.len()).map_err(|_| limit())?;
        // Charge both operands of each adjacent comparison and the results
        // vector initialization before touching the caller's query list.
        spend(work, count.checked_mul(65).ok_or_else(limit)?)?;
        for pair in digests.windows(2) {
            if cancelled() {
                return Err(ValueTreeError::Cancelled);
            }
            if pair[0] >= pair[1] {
                return Err(ValueTreeError::Invalid("Cognition Journal probe order"));
            }
        }
        let per_event_bytes = if count == 0 {
            0
        } else {
            (u64::from(u64::BITS - count.leading_zeros()) + 1) * 64 + 1
        };
        let charge = memory.reserve(
            owner_bytes.checked_add(digests.len()).ok_or_else(limit)?,
            MemoryClass::Ordinary,
        )?;
        if cancelled() {
            return Err(ValueTreeError::Cancelled);
        }
        Ok((
            charge,
            Self {
                digests,
                matched: vec![false; digests.len()],
                per_event_bytes,
            },
        ))
    }

    pub(super) fn match_at(&self, ordinal: usize) -> Option<([u8; 32], bool)> {
        self.digests
            .get(ordinal)
            .map(|digest| (*digest, self.matched[ordinal]))
    }

    pub(super) fn observe(
        &mut self,
        digest: [u8; 32],
        work: &mut CognitionHistoryCborWorkV1,
    ) -> Result<(), ValueTreeError> {
        spend(work, self.per_event_bytes)?;
        if let Ok(index) = self.digests.binary_search(&digest) {
            self.matched[index] = true;
        }
        Ok(())
    }
}

/// Matches for this exact provisional Event suffix. An unmatched query says
/// nothing about the accepted predecessor's Events.
pub struct PreparedCognitionJournalSuffixProbesV2<'a> {
    frontier: ReservedValue<PreparedCognitionJournalFrontierV2>,
    rows: ReservedValue<ProbeRows<'a>>,
}

impl PreparedCognitionJournalSuffixProbesV2<'_> {
    pub fn frontier(&self) -> &ReservedValue<PreparedCognitionJournalFrontierV2> {
        &self.frontier
    }

    /// Read the original digest at the query position and its suffix result.
    /// An out-of-range position denotes no query.
    pub fn suffix_match<K: MerkleNodeReader>(
        &self,
        ordinal: usize,
        transaction: &ExecutionTransaction<'_, K>,
        live: &ExecutionFence,
        work: &mut CognitionHistoryCborWorkV1,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<Option<([u8; 32], bool)>, WorldFieldOverlayErrorV1> {
        spend_guard(work)?;
        spend(work, 65)?;
        transaction.validate_guard(&self.frontier.operation, live)?;
        if cancelled() {
            return Err(ValueTreeError::Cancelled.into());
        }
        Ok(self.rows.match_at(ordinal))
    }
}

/// Join strictly ascending native Event digest queries to the same physical
/// originals that build the next native frontier, without reading old Events.
// dark: #8600
pub fn prepare_cognition_journal_suffix_probes_v2<'a, K: MerkleNodeReader, C: FnMut() -> bool>(
    request: CognitionJournalFrontierRequestV2<'_>,
    digests: &'a [[u8; 32]],
    transaction: &mut ExecutionTransaction<'_, K>,
    source: &mut CognitionJournalFrontierReadV2<'_, '_, '_>,
    work: &mut CognitionJournalFrontierWorkV2,
    cancelled: C,
) -> Result<PreparedCognitionJournalSuffixProbesV2<'a>, WorldFieldOverlayErrorV1> {
    let cancelled = RefCell::new(cancelled);
    transaction.contribute(|tx| {
        spend_guard(&mut work.cbor)?;
        tx.validate_guard(request.guard, request.live)?;
        if !tx.uses_budget(source.memory) {
            return Err(ValueTreeError::Invalid("Cognition Journal probe source pool").into());
        }
        let (charge, mut rows) = ProbeRows::new(
            digests,
            size_of::<PreparedCognitionJournalSuffixProbesV2<'_>>(),
            source.memory,
            &mut work.cbor,
            || (cancelled.borrow_mut())(),
        )?;
        let frontier = prepare_journal_frontier(
            request,
            tx,
            source,
            work,
            || (cancelled.borrow_mut())(),
            false,
            Some(&mut rows),
        )?;
        Ok(PreparedCognitionJournalSuffixProbesV2 {
            frontier,
            rows: charge.retain(rows),
        })
    })
}

fn limit() -> ValueTreeError {
    ValueTreeError::ResourceLimited("Cognition Journal probe work")
}

pub(super) fn spend(
    work: &mut CognitionHistoryCborWorkV1,
    bytes: u64,
) -> Result<(), ValueTreeError> {
    work.key_bytes_remaining = work
        .key_bytes_remaining
        .checked_sub(bytes)
        .ok_or_else(limit)?;
    Ok(())
}

pub(super) fn spend_guard(work: &mut CognitionHistoryCborWorkV1) -> Result<(), ValueTreeError> {
    // Two whole-fence comparisons and fixed branch/revision and pool checks.
    const BYTES: u64 = (4 * size_of::<ExecutionFence>()
        + size_of::<PreparedGuard>()
        + 2 * size_of::<MemoryBudget>()) as u64;
    work.bytes_remaining = work.bytes_remaining.checked_sub(BYTES).ok_or_else(limit)?;
    Ok(())
}
