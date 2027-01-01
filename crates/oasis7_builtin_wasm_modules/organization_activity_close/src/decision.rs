//! One step of CloseActivityTick on the latest paid prefix. The host
//! pins the exact command, watermark, catalogue, ordered cursors and clock.
//! Key values represent exact equality classes within a request, not hashes.
//! Hash preimages, identity verification, authority, fees and commit stay
//! on the host. Only source term codec and borrowed-owner *domain* failures
//! map to failed integrity. Control and budget errors always abort.
//! Prepay the whole catalogue scan. First failed row ends it. Run EndScan
//! only on exhaustion or the first IntegrityFailed. Fund the delta, count
//! cancellations, fund the list and repeat with the same effective cases.
//! Charge for sorting by storage key. Commit watermark and changes together.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Contract {
    Accepted,
    Settled,
    Other,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pause {
    Integrity,
    Gap,
    Other,
    Running,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Resolved,
    Cancelled,
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Registration { present: bool },
    Watermark {
        #[serde(deserialize_with = "Option::deserialize")]
        observation_started: Option<u64>,
    },
    Size { count: u64, now: u64, world_binding: String },
    Binding {
        catalogue: Key,
        requested: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        previous: Option<Key>,
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<Key>,
        through: u64,
        event_hash: String,
    },
    Cursor {
        expected: Key,
        provided: Key,
        now: u64,
        close_cursor: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        close_hash: Option<Key>,
        through: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        last_event: Option<u64>,
    },
    Source { present: bool },
    Terms {
        #[serde(deserialize_with = "Option::deserialize")]
        calculated: Option<Key>,
        stored: Key,
        binding: Key,
        registered: Key,
        status: Contract,
    },
    Creator { matches: bool },
    Counterparty { matches: bool },
    Owner { resolved: bool },
    Membership { external: bool },
    Settlement {
        #[serde(deserialize_with = "Option::deserialize")]
        success: Option<bool>,
        transfer: Key,
        settlement: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        settled_at: Option<u64>,
    },
    Receipt {
        settled_at: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        receipt_tick: Option<u64>,
        external_atomic_exchange_settlement: bool,
    },
    EndScan {
        integrity: bool,
        now: u64,
        close_cursor: u64,
        started_at: u64,
        pause: Pause,
    },
    Case { organization: Key, target: Key, dormancy: bool, phase: Phase, counting: bool },
    Cancellation { revision: u64, has_receipt: bool },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    NotEnabled,
    ReadWatermark,
    CatalogueEmpty,
    ReadSize,
    InvalidBinding,
    HashCatalogue,
    HashClose,
    HashMismatch,
    Duplicate,
    StaleTick,
    StaleEvent,
    ScanSources,
    IntegrityFailed,
    HashTerms,
    CheckCreator,
    CheckCounterparty,
    ResolveOwner,
    CheckExternal,
    CheckSettlement,
    ReadReceipt { tick: u64 },
    NextSource,
    PauseAndCancel { reason: &'static str, prefix: &'static str },
    Complete { through: u64, restart: Option<u64> },
    NextCase,
    Count,
    CheckReceipt,
    Cancel { revision: u64, append_receipt: bool },
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};
    match input {
        I::Registration { present: false } => NotEnabled,
        I::Registration { present: true } => ReadWatermark,
        I::Watermark { observation_started: None } | I::Size { count: 0, .. } => CatalogueEmpty,
        I::Watermark { .. } => ReadSize,
        I::Size { now, world_binding, .. } => {
            if now == 0 || world_binding.is_empty() { InvalidBinding } else { HashCatalogue }
        }
        I::Binding { catalogue, requested, previous, current, through, event_hash } => {
            if catalogue != requested || previous != current || through == 0
                || event_hash.len() != 64 || !event_hash.bytes().all(|b| b.is_ascii_hexdigit())
            {
                InvalidBinding
            } else {
                HashClose
            }
        }
        I::Cursor { expected, provided, now, close_cursor, close_hash, through, last_event } => {
            if expected != provided {
                HashMismatch
            } else if now == close_cursor && close_hash == Some(provided) {
                Duplicate
            } else if now <= close_cursor {
                StaleTick
            } else if through <= last_event.unwrap_or(0) {
                StaleEvent
            } else {
                ScanSources
            }
        }
        I::Source { present: true } => HashTerms,
        I::Source { present: false } => IntegrityFailed,
        I::Terms { calculated, stored, binding, registered, status } => {
            if calculated != Some(stored) || binding != registered {
                return IntegrityFailed;
            }
            match status {
                Contract::Accepted => CheckCreator,
                Contract::Settled => CheckSettlement,
                Contract::Other => NextSource,
            }
        }
        I::Creator { matches: true } => CheckCounterparty,
        I::Counterparty { matches: true } => ResolveOwner,
        I::Owner { resolved: true } => CheckExternal,
        I::Membership { external: true } => NextSource,
        I::Creator { .. } | I::Counterparty { .. } | I::Owner { .. } | I::Membership { .. } => {
            IntegrityFailed
        }
        I::Settlement { success: Some(true), transfer, settlement, settled_at: Some(tick) }
            if transfer == settlement => ReadReceipt { tick },
        I::Settlement { .. } => IntegrityFailed,
        I::Receipt { settled_at, receipt_tick, external_atomic_exchange_settlement } => {
            if receipt_tick == Some(settled_at) && external_atomic_exchange_settlement {
                NextSource
            } else {
                IntegrityFailed
            }
        }
        I::EndScan { integrity, now, close_cursor, started_at, pause } => {
            if !integrity {
                PauseAndCancel {
                    reason: "activity_source_integrity_failed",
                    prefix: "activity-source-integrity-failed:",
                }
            } else if now != close_cursor.saturating_add(1) || now < started_at {
                PauseAndCancel {
                    reason: "activity_evidence_gap",
                    prefix: "activity-evidence-gap:",
                }
            } else {
                Complete {
                    through: now,
                    restart: matches!(pause, Pause::Integrity | Pause::Gap).then_some(now),
                }
            }
        }
        I::Case { organization, target, dormancy, phase, counting } => {
            if organization != target || !dormancy || matches!(phase, Phase::Resolved | Phase::Cancelled) {
                NextCase
            } else if counting {
                Count
            } else {
                CheckReceipt
            }
        }
        I::Cancellation { revision, has_receipt } => Cancel {
            revision: revision.saturating_add(1),
            append_receipt: !has_receipt,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Contract, Decision::*, Input::*, Pause, Phase, decide};

    #[test]
    fn empty_catalogue_precedes_bad_binding() {
        assert_eq!(decide(Registration { present: false }), NotEnabled);
        assert_eq!(decide(Watermark { observation_started: None }), CatalogueEmpty);
        let check = |count, now, raw: &str| decide(Size { count, now, world_binding: raw.into() });
        assert_eq!(check(0, 0, ""), CatalogueEmpty);
        assert_eq!(check(1, 0, "a"), InvalidBinding);
        assert_eq!(check(1, 1, ""), InvalidBinding);
        assert_eq!(check(1, 1, " "), HashCatalogue);
    }

    #[test]
    fn binding_needs_exact_predecessor_and_ascii_hex() {
        let check = |previous, through, event_hash| decide(Binding {
            catalogue: 1, requested: 1, previous, current: None, through, event_hash,
        });
        assert_eq!(check(None, 1, "F0".repeat(32)), HashClose);
        assert_eq!(check(Some(0), 1, "F".repeat(64)), InvalidBinding);
        assert_eq!(check(None, 0, "f".repeat(64)), InvalidBinding);
        assert_eq!(check(None, 1, "f".repeat(63)), InvalidBinding);
        assert_eq!(check(None, 1, "g".repeat(64)), InvalidBinding);
    }

    #[test]
    fn hash_before_duplicate_before_event_cursor() {
        let check = |now, expected, close_hash, through| decide(Cursor {
            expected, provided: 2, now, close_cursor: 8, close_hash, through, last_event: Some(7),
        });
        assert_eq!(check(8, 1, Some(2), 7), HashMismatch);
        assert_eq!(check(8, 2, Some(2), 7), Duplicate);
        assert_eq!(check(8, 2, None, 7), StaleTick);
        assert_eq!(check(7, 2, Some(2), 7), StaleTick);
        assert_eq!(check(9, 2, Some(2), 7), StaleEvent);
        assert_eq!(check(9, 2, Some(2), 8), ScanSources);
    }

    #[test]
    fn terms_and_party_bindings_short_circuit() {
        let check = |calculated, binding, status| decide(Terms {
            calculated, stored: 4, binding, registered: 5, status,
        });
        assert_eq!(decide(Source { present: false }), IntegrityFailed);
        assert_eq!(check(None, 5, Contract::Other), IntegrityFailed);
        assert_eq!(check(Some(4), 6, Contract::Accepted), IntegrityFailed);
        assert_eq!(check(Some(4), 5, Contract::Accepted), CheckCreator);
        assert_eq!(check(Some(4), 5, Contract::Other), NextSource);
        assert_eq!(decide(Creator { matches: false }), IntegrityFailed);
        assert_eq!(decide(Creator { matches: true }), CheckCounterparty);
        assert_eq!(decide(Counterparty { matches: true }), ResolveOwner);
        assert_eq!(decide(Owner { resolved: false }), IntegrityFailed);
        assert_eq!(decide(Membership { external: false }), IntegrityFailed);
    }

    #[test]
    fn settlement_must_match_amount_tick_and_receipt_kind() {
        let check = |success, settlement, settled_at| decide(Settlement {
            success, transfer: 1, settlement, settled_at,
        });
        assert_eq!(check(None, 1, Some(3)), IntegrityFailed);
        assert_eq!(check(Some(true), 2, Some(3)), IntegrityFailed);
        assert_eq!(check(Some(true), 1, None), IntegrityFailed);
        assert_eq!(check(Some(true), 1, Some(3)), ReadReceipt { tick: 3 });
        let row = |receipt_tick, flag| decide(Receipt {
            settled_at: 3, receipt_tick, external_atomic_exchange_settlement: flag,
        });
        assert_eq!(row(None, true), IntegrityFailed);
        assert_eq!(row(Some(4), true), IntegrityFailed);
        assert_eq!(row(Some(3), false), IntegrityFailed);
        assert_eq!(row(Some(3), true), NextSource);
    }

    #[test]
    fn source_failure_precedes_gap_and_restart_is_selective() {
        let end = |integrity, now, pause| decide(EndScan {
            integrity, now, close_cursor: 3, started_at: 4, pause,
        });
        assert_eq!(end(false, 6, Pause::Running), PauseAndCancel {
            reason: "activity_source_integrity_failed", prefix: "activity-source-integrity-failed:",
        });
        assert_eq!(end(true, 6, Pause::Integrity), PauseAndCancel {
            reason: "activity_evidence_gap", prefix: "activity-evidence-gap:",
        });
        for pause in [Pause::Integrity, Pause::Gap] {
            assert_eq!(end(true, 4, pause), Complete { through: 4, restart: Some(4) });
        }
        assert_eq!(end(true, 4, Pause::Other), Complete { through: 4, restart: None });
    }

    #[test]
    fn cancellation_counts_only_open_dormancy_cases_and_deduplicates_receipts() {
        let check = |organization, dormancy, phase, counting| decide(Case {
            organization, target: 1, dormancy, phase, counting,
        });
        assert_eq!(check(2, true, Phase::Other, true), NextCase);
        assert_eq!(check(1, false, Phase::Other, true), NextCase);
        assert_eq!(check(1, true, Phase::Cancelled, false), NextCase);
        assert_eq!(check(1, true, Phase::Resolved, true), NextCase);
        assert_eq!(check(1, true, Phase::Other, true), Count);
        assert_eq!(check(1, true, Phase::Other, false), CheckReceipt);
        assert_eq!(decide(Cancellation { revision: u64::MAX, has_receipt: true }),
                   Cancel { revision: u64::MAX, append_receipt: false });
        assert_eq!(decide(Cancellation { revision: 2, has_receipt: false }),
                   Cancel { revision: 3, append_receipt: true });
    }
}
