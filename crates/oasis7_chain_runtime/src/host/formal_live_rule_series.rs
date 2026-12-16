//! Match a separate certificate commitment for every manifest publication
//! after the external origin, in event order. This is not an activation set.
//! Neither a submission nor its agreement with Applied proves causality,
//! signer eligibility, a canonical block position or authority to execute.
use super::*;
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};

#[derive(Clone, Copy)]
pub(crate) struct ReceiptRef<'a> {
    pub publication: PublicationRef<'a>,
    pub certificate: original_input::Commitment,
}

/// Independent references for *all* supported module WithFinality
/// submissions, including those with no corresponding Applied event.
/// Supply the original submitter and envelope independently of replay.
/// Node action IDs do not identify locally allocated World actions.
#[derive(Clone, Copy)]
pub(crate) struct SubmissionRef<'a> {
    pub source: PublicationRef<'a>,
    pub submission: original_input::Submission<'a>,
}

pub(crate) struct Inventory<'a> {
    pub receipts: &'a [ReceiptRef<'a>],
    pub submissions: &'a [SubmissionRef<'a>],
}

#[derive(Debug)]
pub(crate) struct Series {
    pub interval: Interval,
    /// In the same order as the changes flattened over interval.steps.
    pub inputs: ReservedValue<Vec<original_input::Match>>,
}

/// The query supplies per-input limits and one cumulative CBOR scan allowance.
/// Only the ordered references can supply expected certificate commitments.
pub(crate) fn read(
    validated: &ValidatedFormalLiveConfigV1,
    target: &FormalReadAnchorRefV1,
    limits: Limits,
    receipts: &[ReceiptRef<'_>],
    query: original_input::Query<'_>,
    deadline: Instant,
    cancelled: impl Fn() -> bool,
) -> Read<Series> {
    check_read(deadline, &cancelled)?;
    let reader =
        formal_live_runtime::business_reader_for(validated).map_err(FormalReadError::Internal)?;
    let resolver = resolver_from_validated(validated, reader).map_err(FormalReadError::Internal)?;
    resolver.rule_publication_series(target, limits, receipts, query, deadline, cancelled)
}

/// Strict projection for #9415. An empty submitted list still requires a
/// supported, exact original input at each execution after the initial cut.
/// This says nothing about non-module actions or pending activations.
pub(crate) fn read_with_submissions(
    validated: &ValidatedFormalLiveConfigV1,
    target: &FormalReadAnchorRefV1,
    limits: Limits,
    inventory: Inventory<'_>,
    query: original_input::Query<'_>,
    deadline: Instant,
    cancelled: impl Fn() -> bool,
) -> Read<Series> {
    check_read(deadline, &cancelled)?;
    let reader =
        formal_live_runtime::business_reader_for(validated).map_err(FormalReadError::Internal)?;
    let resolver = resolver_from_validated(validated, reader).map_err(FormalReadError::Internal)?;
    resolver.rule_series(
        target,
        limits,
        (inventory.receipts, Some(inventory.submissions)),
        query,
        deadline,
        cancelled,
    )
}

impl NativeHistoryResolver {
    pub(in super::super) fn rule_publication_series(
        &self,
        target: &FormalReadAnchorRefV1,
        limits: Limits,
        receipts: &[ReceiptRef<'_>],
        query: original_input::Query<'_>,
        deadline: Instant,
        cancelled: impl Fn() -> bool,
    ) -> Read<Series> {
        self.rule_series(target, limits, (receipts, None), query, deadline, cancelled)
    }

    pub(in super::super) fn rule_series(
        &self,
        target: &FormalReadAnchorRefV1,
        limits: Limits,
        (receipts, mut submissions): (&[ReceiptRef<'_>], Option<&[SubmissionRef<'_>]>),
        query: original_input::Query<'_>,
        deadline: Instant,
        cancelled: impl Fn() -> bool,
    ) -> Read<Series> {
        check_read(deadline, &cancelled)?;
        target
            .validate()
            .map_err(|_| invalid("publication series target"))?;
        if query.expected.is_some() {
            return Err(invalid("unexpected single certificate commitment"));
        }
        if receipts.len() > limits.publications {
            return Err(unavailable("publication count limit"));
        }
        let bytes = receipts
            .len()
            .checked_mul(size_of::<original_input::Match>())
            .ok_or_else(|| unavailable("series storage overflow"))?;
        let fee = query
            .memory
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| unavailable("series memory limit"))?;
        let mut inputs = Vec::new();
        inputs
            .try_reserve_exact(receipts.len())
            .map_err(|_| unavailable("series allocation"))?;
        if inputs.capacity() != receipts.len() {
            return Err(unavailable("series capacity"));
        }
        let mut scan = query.scan_budget();
        let strict = submissions.is_some();
        let interval = self.rule_interval_with_input(
            target,
            limits,
            deadline,
            &cancelled,
            PublicationCheck::Series,
            |step, candidate, budget| {
                let facts = step
                    .publications
                    .as_ref()
                    .ok_or_else(|| invalid("missing series step"))?;
                if facts.changes.is_empty() && submissions.is_none() {
                    return Ok(());
                }
                let roles = roles::original(candidate, budget)?;
                let mut consume = |actual: original_input::Submission<'_>| {
                    let pending = submissions
                        .as_mut()
                        .ok_or_else(|| invalid("missing inventory"))?;
                    let (pin, rest) = pending
                        .split_first()
                        .ok_or_else(|| unavailable("missing submission"))?;
                    if pin.source.position != step.position
                        || pin.source.record_id != step.record_id
                        || !pin.submission.matches(actual, || budget.check())?
                    {
                        return Err(unavailable("wrong submission"));
                    }
                    *pending = rest;
                    Ok(())
                };
                let mut visitor: Option<
                    &mut dyn FnMut(original_input::Submission<'_>) -> Read<()>,
                > = if strict { Some(&mut consume) } else { None };
                if facts.changes.is_empty() {
                    original_input::scan_submissions(
                        candidate,
                        roles,
                        &self.release,
                        (&query, &mut scan),
                        || budget.check(),
                        visitor,
                    )?;
                    return Ok(());
                }
                for (index, change) in facts.changes.iter().enumerate() {
                    budget.check()?;
                    let receipt = receipts
                        .get(inputs.len())
                        .ok_or_else(|| unavailable("missing publication receipt"))?;
                    if receipt.publication.position != step.position
                        || receipt.publication.record_id != step.record_id
                    {
                        return Err(unavailable("wrong publication receipt position"));
                    }
                    let current = original_input::Query {
                        expected: Some(receipt.certificate),
                        ..query
                    };
                    // Further lookups at this step must still check uniqueness,
                    // but cannot consume the same submissions a second time.
                    let found = original_input::scan_submissions(
                        candidate,
                        roles,
                        &self.release,
                        (&current, &mut scan),
                        || budget.check(),
                        visitor.take(),
                    )?
                    .ok_or_else(|| unavailable("missing publication certificate"))?;
                    let claim = found
                        .proposal
                        .as_ref()
                        .ok_or_else(|| unavailable("missing proposal digest"))?;
                    if found.position != step.position
                        || claim.id != change.proposal_id
                        || claim.approved_hash != change.proposal_hash.as_bytes()
                    {
                        return Err(unavailable("different approved publication"));
                    }
                    check_finality(&step.finality, facts.changes.len(), index, &claim.finality)?;
                    inputs.push(found);
                }
                Ok(())
            },
        )?;
        if submissions.is_some_and(|pending| !pending.is_empty()) {
            return Err(unavailable("extra submission"));
        }
        if inputs.len() != receipts.len() {
            return Err(unavailable("extra publication receipt"));
        }
        check_read(deadline, &cancelled)?;
        Ok(Series {
            interval,
            inputs: fee.retain(inputs),
        })
    }
}
