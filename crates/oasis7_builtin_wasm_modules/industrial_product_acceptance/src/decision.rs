//! Accept a bound M4 product result or resume a persisted job. Host pins
//! (job, optional validation index), caller, stack and metered overlay.
//! Keys intern exact typed values. Keep original diagnostics and field
//! bodies on the host. A failed lookup is never a missing record.
//! Snapshot both selected events and eras before routing either one.
//! Delivery cursor checks, trace lookups, sandbox and writes remain private.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    actor: Key,
    stack: Key,
    module: Key,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Product {
    accepted: bool,
    product: Key,
    kind: Key,
    amount: i64,
    limit: u32,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // External and newly computed results. Charge raw module byte length
    // only after requester lookup. A long module can use paid UTF-8 chunks.
    Requester {
        present: bool,
    },
    Module {
        chunk: String,
        last: bool,
        seen_text: bool,
    },
    Verdict {
        accepted: bool,
        notes: u64,
    },
    Stack {
        product: Key,
        stack_kind: Key,
        amount: i64,
        limit: u32,
    },
    // Inspect the first matching receipt, then the first matching attempt.
    Receipt {
        actor: Key,
        stack: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        receipt: Option<Identity>,
    },
    Attempt {
        actor: Key,
        stack: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        receipt_module: Option<Key>,
        #[serde(deserialize_with = "Option::deserialize")]
        attempt: Option<Identity>,
    },
    Stored {
        result: Product,
    },
    Rejected {
        has_disposition: bool,
    },
    Fresh {
        has_validator: bool,
        job: u64,
        index: u64,
        tick: u64,
    },
    // Hot starts directly at the reverse search. Paged checks the staged
    // delivery first, then prepays the full recovery scan and trace buffer.
    PagedDelivery {
        already_delivered: bool,
    },
    Reverse {
        receipt: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        recorded: Option<Key>,
    },
    // Exhaustion or no matching recorded event means append the delivery.
    Exhausted {},
    // Forward search from immediately after the last exact receipt.
    // Stop at the next recording for this job and optional validation index,
    // even if that newer recording's body differs.
    Recording {
        job: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        index: Option<u32>,
        other_job: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        other_index: Option<u32>,
    },
    // Delivery tuple is (requester, module, full stack, stack limit,
    // tradable, ordered quality levels, ordered notes), with no other fields.
    Delivery {
        expected: Key,
        actual: Key,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    MissingRequester,
    ReadModule,
    NextChunk { seen_text: bool },
    ReadVerdict,
    EmptyModule,
    RejectedDefault,
    RejectedWithNotes,
    ChargeStackKind,
    KindMismatch,
    Nonpositive,
    OverLimit,
    Validated,
    ReceiptConflict,
    ReadAttempt { receipt_module: Option<Key> },
    AttemptConflict,
    PayStoredDecision,
    Interrupted { module: Key },
    ReadValidator,
    Invoke { seed: u64 },
    NoModule,
    Resume,
    ReadDisposition,
    KeepDisposition,
    AppendBlocker,
    AlreadyDelivered,
    PrepayRecovery,
    PreviousEvent,
    CheckRecordedRoute,
    NextEvent,
    CheckDeliveryRoute,
    AppendDelivery,
}

fn stack(product: Key, kind: Key, amount: i64, limit: u32) -> Decision {
    use self::Decision::*;
    if product != kind {
        KindMismatch
    } else if amount <= 0 {
        Nonpositive
    } else if amount > i64::from(limit) {
        OverLimit
    } else {
        Validated
    }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};
    match input {
        I::Requester { present: false } => MissingRequester,
        I::Requester { present: true } => ReadModule,
        I::Module { chunk, last, seen_text } => {
            let seen_text = seen_text || !chunk.trim().is_empty();
            if !last {
                NextChunk { seen_text }
            } else if seen_text {
                ReadVerdict
            } else {
                EmptyModule
            }
        }
        I::Verdict { accepted: true, .. } => ChargeStackKind,
        I::Verdict { notes: 0, .. } => RejectedDefault,
        I::Verdict { .. } => RejectedWithNotes,
        I::Stack { product, stack_kind, amount, limit } => stack(product, stack_kind, amount, limit),
        I::Receipt { actor, stack, receipt } => {
            if receipt.is_some_and(|r| r.actor != actor || r.stack != stack) {
                ReceiptConflict
            } else {
                ReadAttempt { receipt_module: receipt.map(|r| r.module) }
            }
        }
        I::Attempt { actor, stack, receipt_module, attempt } => {
            if attempt.is_some_and(|a| {
                a.actor != actor || a.stack != stack || receipt_module.is_some_and(|id| id != a.module)
            }) {
                AttemptConflict
            } else if receipt_module.is_some() {
                PayStoredDecision
            } else if let Some(row) = attempt {
                Interrupted { module: row.module }
            } else {
                ReadValidator
            }
        }
        I::Stored { result: r } => {
            if r.accepted && stack(r.product, r.kind, r.amount, r.limit) == Validated {
                Resume
            } else {
                ReadDisposition
            }
        }
        I::Rejected { has_disposition: true } => KeepDisposition,
        I::Rejected { has_disposition: false } => AppendBlocker,
        I::Fresh { has_validator: false, .. } => NoModule,
        I::Fresh { job, index, tick, .. } => Invoke {
            seed: job.wrapping_mul(1_000_003).wrapping_add(index).wrapping_add(tick),
        },
        I::PagedDelivery { already_delivered: true } => AlreadyDelivered,
        I::PagedDelivery { already_delivered: false } => PrepayRecovery,
        I::Reverse { receipt, recorded } if recorded == Some(receipt) => CheckRecordedRoute,
        I::Reverse { .. } => PreviousEvent,
        I::Exhausted {} => AppendDelivery,
        I::Recording { job, index, other_job, other_index } => {
            if job == other_job && index == other_index { AppendDelivery } else { NextEvent }
        }
        I::Delivery { expected, actual } if expected == actual => CheckDeliveryRoute,
        I::Delivery { .. } => NextEvent,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input as I, *};

    const ROW: Identity = Identity { actor: 1, stack: 2, module: 3 };

    #[test]
    fn requester_and_module_precede_verdict() {
        assert_eq!(decide(I::Requester { present: false }), MissingRequester);
        let chunk = |s: &str, last, seen_text| decide(I::Module { chunk: s.into(), last, seen_text });
        assert_eq!(chunk("　", true, false), EmptyModule);
        assert_eq!(chunk("a", false, false), NextChunk { seen_text: true });
        assert_eq!(chunk(" ", true, true), ReadVerdict);
    }

    #[test]
    fn notes_preserved_on_rejection_and_stack_charged_only_on_accept() {
        let verdict = |accepted, notes| decide(I::Verdict { accepted, notes });
        assert_eq!(verdict(false, 0), RejectedDefault);
        assert_eq!(verdict(false, 1), RejectedWithNotes);
        assert_eq!(verdict(true, 2), ChargeStackKind);
    }

    #[test]
    fn kind_precedes_amount_and_ceiling_is_inclusive() {
        assert_eq!(stack(1, 2, 0, 0), KindMismatch);
        assert_eq!(stack(1, 1, 0, 0), Nonpositive);
        assert_eq!(stack(1, 1, 1, 0), OverLimit);
        assert_eq!(stack(1, 1, u32::MAX.into(), u32::MAX), Validated);
        assert_eq!(stack(1, 1, i64::MAX, u32::MAX), OverLimit);
    }

    #[test]
    fn conflicting_receipt_stops_before_attempt() {
        let inspect = |actor| decide(I::Receipt { actor, stack: 2, receipt: Some(ROW) });
        assert_eq!(inspect(9), ReceiptConflict);
        assert_eq!(inspect(1), ReadAttempt { receipt_module: Some(3) });
    }

    #[test]
    fn no_new_invocation_after_an_attempt_or_receipt() {
        let path = |receipt_module, attempt| decide(I::Attempt {
            actor: 1, stack: 2, receipt_module, attempt,
        });
        assert_eq!(path(None, None), ReadValidator);
        assert_eq!(path(None, Some(ROW)), Interrupted { module: 3 });
        assert_eq!(path(Some(4), Some(ROW)), AttemptConflict);
        assert_eq!(path(Some(3), Some(ROW)), PayStoredDecision);
        assert_eq!(path(Some(3), None), PayStoredDecision);
    }

    #[test]
    fn invalid_persisted_result_uses_existing_disposition() {
        let stored = |amount| decide(I::Stored {
            result: Product { accepted: true, product: 1, kind: 1, amount, limit: 2 },
        });
        assert_eq!(stored(2), Resume);
        assert_eq!(stored(3), ReadDisposition);
        assert_eq!(decide(I::Rejected { has_disposition: true }), KeepDisposition);
        assert_eq!(decide(I::Rejected { has_disposition: false }), AppendBlocker);
    }

    #[test]
    fn seed_wraps_only_after_fresh_admission() {
        let fresh = |has_validator| decide(I::Fresh {
            has_validator, job: u64::MAX, index: 1_000_003, tick: 5,
        });
        assert_eq!(fresh(false), NoModule);
        assert_eq!(fresh(true), Invoke { seed: 5 });
    }

    #[test]
    fn delivery_is_bounded_by_the_next_record_of_the_same_slot() {
        let record = |other_job, other_index| decide(I::Recording {
            job: 5, index: None, other_job, other_index,
        });
        assert_eq!(record(5, Some(0)), NextEvent);
        assert_eq!(record(6, None), NextEvent);
        assert_eq!(record(5, None), AppendDelivery);
        assert_eq!(decide(I::Delivery { expected: 1, actual: 2 }), NextEvent);
        assert_eq!(decide(I::Delivery { expected: 1, actual: 1 }), CheckDeliveryRoute);
        assert_eq!(decide(I::Exhausted {}), AppendDelivery);
    }

    #[test]
    fn staged_delivery_and_last_exact_record() {
        let staged = |already_delivered| decide(I::PagedDelivery { already_delivered });
        assert_eq!(staged(true), AlreadyDelivered);
        assert_eq!(staged(false), PrepayRecovery);
        let lookup = |recorded| decide(I::Reverse { receipt: 5, recorded });
        assert_eq!(lookup(None), PreviousEvent);
        assert_eq!(lookup(Some(6)), PreviousEvent);
        assert_eq!(lookup(Some(5)), CheckRecordedRoute);
    }
}
