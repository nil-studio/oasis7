//! Metered native wake evaluation over borrowed predicate input data.
use super::*;
use oasis7_domain_types::canonical_digest::{
    PaidCanonicalBlake3DataV1, canonical_blake3_data_with_work_v1,
};
use oasis7_wasm_abi::{CanonicalCborStreamError as Error, CapabilityCanonicalWorkV1};

/// Native wake verdict data. Source authentication and lease authority remain
/// with the Runtime owner that supplied the context.
pub struct PaidWakeEvaluationV1<C> {
    status: &'static str,
    reason: &'static str,
    evaluation_tick: u64,
    conditions_digest: PaidCanonicalBlake3DataV1<C>,
    evaluation_digest: PaidCanonicalBlake3DataV1<C>,
}

impl<C> PaidWakeEvaluationV1<C> {
    pub fn status(&self) -> &'static str {
        self.status
    }

    pub fn reason(&self) -> &'static str {
        self.reason
    }

    pub fn evaluation_tick(&self) -> u64 {
        self.evaluation_tick
    }

    pub fn conditions_digest(&self) -> &str {
        self.conditions_digest.as_str()
    }

    pub fn evaluation_digest(&self) -> &str {
        self.evaluation_digest.as_str()
    }
}

impl WakeConditionValidator {
    /// Evaluate the native condition list and reproduce both native digests
    /// under one continuing allowance. The context supplies predicate DATA.
    // dark: #8600
    pub fn evaluate_with_work_v1<A: CapabilityCanonicalWorkV1>(
        conditions: &[WakeConditionV1],
        context: &WakeEvaluationContext,
        source: &A,
    ) -> Result<PaidWakeEvaluationV1<A::Charge>, WakeConditionWorkErrorV1> {
        Self::evaluate_in_scheme_with_work(conditions, context, WakeSchemeV2::Legacy, source)
    }

    pub(super) fn evaluate_in_scheme_with_work<A: CapabilityCanonicalWorkV1>(
        conditions: &[WakeConditionV1],
        context: &WakeEvaluationContext,
        scheme: WakeSchemeV2,
        source: &A,
    ) -> Result<PaidWakeEvaluationV1<A::Charge>, WakeConditionWorkErrorV1> {
        source.charge_work(1, 0)?;
        Self::validate_internal_with_source_v1(conditions, false, scheme, source)?;
        let mut sorted = [0usize; MAX_CONDITIONS];
        let mut keys: [Option<work::Bytes<A::Charge>>; MAX_CONDITIONS] =
            std::array::from_fn(|_| None);
        for (index, condition) in conditions.iter().enumerate() {
            sorted[index] = index;
            keys[index] = Some(work::canonical_condition(condition, source)?);
        }
        let count = conditions.len() as u64;
        // A quadratic comparison bound covers the small in-place sort,
        // including native equal-prefix encoded keys.
        source.charge_work(
            1 + 4 * count * count,
            4 * count * count * MAX_ITEM_BYTES as u64,
        )?;
        let sort_key = |index: usize| {
            keys[index]
                .as_ref()
                .map_or(&[][..], |encoded| encoded.value.as_slice())
        };
        sorted[..conditions.len()]
            .sort_unstable_by(|left, right| sort_key(*left).cmp(sort_key(*right)));
        drop(keys);

        // Present a borrowed canonical sequence to the existing codec. The
        // original outer preimage hashes the Vec<u8> from that sequence.
        let mut refs = [&conditions[0]; MAX_CONDITIONS];
        let canonical = &mut refs[..conditions.len()];
        let mut expired = false;
        let mut all_met = true;
        for (slot, index) in canonical.iter_mut().zip(sorted) {
            *slot = &conditions[index];
            let (met, reference_expired) = evaluate_one(context, slot, source)?;
            expired |= reference_expired;
            all_met &= met;
        }
        let ordered = work::encode_value(canonical, source)?;
        let conditions_digest = canonical_blake3_data_with_work_v1(
            &(scheme.conditions_domain(), &ordered.value),
            source,
        )?;
        drop(ordered);
        let (status, reason) = wake_verdict(expired, all_met);
        let evaluation_digest = canonical_blake3_data_with_work_v1(
            &(
                scheme.evaluation_domain(),
                context.evaluation_preimage(conditions_digest.as_str(), status, reason),
            ),
            source,
        )?;
        source.charge_work(1, 0)?;
        Ok(PaidWakeEvaluationV1 {
            status,
            reason,
            evaluation_tick: context.logical_tick,
            conditions_digest,
            evaluation_digest,
        })
    }
}

fn pay_search<A: CapabilityCanonicalWorkV1>(
    rows: usize,
    key_bytes: usize,
    source: &A,
) -> Result<(), Error> {
    let visits = (rows as u64)
        .checked_add(1)
        .and_then(|n| n.checked_mul(4))
        .ok_or(Error::ResourceLimited("wake predicate lookup visits"))?;
    let compared = visits
        .checked_mul(key_bytes as u64)
        .ok_or(Error::ResourceLimited("wake predicate lookup bytes"))?;
    source.charge_work(visits, compared)
}

fn evaluate_one<A: CapabilityCanonicalWorkV1>(
    context: &WakeEvaluationContext,
    condition: &WakeConditionV1,
    source: &A,
) -> Result<(bool, bool), Error> {
    match condition.kind.as_str() {
        "world_event_committed" => {
            let key = condition.event_digest.as_deref().unwrap_or_default();
            pay_search(context.event_digests.len(), key.len(), source)?;
            pay_search(context.gc_references.len(), key.len(), source)?;
        }
        "receipt_linked" => {
            let key = condition.receipt_id.as_deref().unwrap_or_default();
            pay_search(context.receipt_ids.len(), key.len(), source)?;
            pay_search(context.gc_references.len(), key.len(), source)?;
        }
        "state_predicate" => {
            let path = condition.path_or_rule.as_deref().unwrap_or_default();
            let subject_bytes = condition
                .subject
                .as_ref()
                .map_or(0, |subject| subject.kind.len() + subject.id.len());
            // Condition validation has capped both subject strings and path.
            pay_search(
                context.predicate_values.len(),
                subject_bytes + path.len(),
                source,
            )?;
            pay_search(context.predicate_values.len(), path.len(), source)?;
            let lookup_bytes = subject_bytes + 2 * path.len();
            source.charge_work(1, lookup_bytes as u64)?;
            let lookup_fee = source.reserve(lookup_bytes + 6 * std::mem::size_of::<String>())?;
            let actual = context.predicate_value(condition);
            drop(lookup_fee);
            let Some(actual) = actual else {
                return Ok((false, false));
            };
            let expected = condition
                .expected_value_bytes
                .as_deref()
                .unwrap_or_default();
            // Hold both native decode graphs and pay their comparison. Actual
            // input comes from the owner and may have a distinct byte length.
            let _actual_fee = work::before_expected(actual, source)?;
            let _expected_fee = work::before_expected(expected, source)?;
            let visits = actual
                .len()
                .checked_add(expected.len())
                .ok_or(Error::ResourceLimited("wake predicate comparison"))?
                as u64;
            source.charge_work(1, visits)?;
            return Ok((predicate_matches(condition, actual), false));
        }
        _ => source.charge_work(1, 0)?,
    }
    Ok(context.evaluate_one(condition))
}

#[cfg(test)]
#[path = "legacy_scheduler_evaluation_work_tests.rs"]
mod tests;
