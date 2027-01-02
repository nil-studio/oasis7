//! Private reconciliation after host authentication and policy-key checks.
//! Pin one ledger, request and paid read sequence. Intern full identifiers,
//! receipt reasons and the three fallback strings injectively. Use null for
//! missing/non-string commit fields; map status other than prepared/aborted
//! to Other. Visit commit_records in array order, including malformed rows.
//! A null row alone certifies exhaustion. Abort on transport or read error.
//!
//! ReadStaged checks membership even for prepared commits. Use the ledger
//! key in ReadReceipt. A hit wins without comparing its embedded commit.
//! Only on a miss scan values in ledger order. Freeze each decision and
//! forward exactly its lookup or evidence; never accept caller-made proofs.
//! For Resolve, reasons are reconciled_not_applied, reconciled_aborted_no_effect,
//! reconciled_not_committed_no_effect. Receipt status and IDs come from the
//! selected receipt itself, not from the commit record.
//!
//! Settle forwards outcome to agent.policy_settlement with the same last
//! request, time, next event sequence and policy. Persist both policy and
//! optional event before reporting. Failure aborts without a report. For
//! ReportOnly use the original policy and do not write. Report retains the
//! policy status and copies the original typed disposition only on a match.
//! Neither path authorizes replay of the original action.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Prepared,
    Aborted,
    Other,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Commit {
    #[serde(deserialize_with = "Option::deserialize")]
    request: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    commit: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    receipt: Option<u64>,
    status: Status,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    commit: u64,
    receipt: u64,
    disposition: String,
    #[serde(deserialize_with = "Option::deserialize")]
    reason: Option<u64>,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Lookup {
    #[serde(deserialize_with = "Option::deserialize")]
    commit: Option<u64>,
    status: Status,
    staged: bool,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    lookup: Lookup,
    #[serde(deserialize_with = "Option::deserialize")]
    receipt: Option<Receipt>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    Pending,
    OutcomeUnknown,
    Applied,
    RejectedNoEffect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Last {
    request: u64,
    disposition: Disposition,
    planned: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Commit {
        request: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Commit>,
    },
    Staged {
        commit: u64,
        status: Status,
        #[serde(deserialize_with = "Option::deserialize")]
        receipt: Option<u64>,
        present: bool,
    },
    ById {
        lookup: Lookup,
        #[serde(deserialize_with = "Option::deserialize")]
        receipt: Option<Receipt>,
    },
    Scan {
        lookup: Lookup,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Receipt>,
    },
    Resolve {
        request: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        last: Option<Last>,
        evidence: Evidence,
        reasons: [u64; 3],
    },
    Report {
        request: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        last_request: Option<u64>,
        settled: u64,
        reserved: u64,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    Applied { receipt: u64, delta: u64 },
    RejectedNoEffect { reason: u64 },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub struct Authority {
    receipt: Option<u64>,
    disposition: String,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    NextCommit,
    ReadStaged {
        commit: u64,
        status: Status,
        receipt: Option<u64>,
    },
    ReadReceipt {
        lookup: Lookup,
        receipt: u64,
    },
    ScanReceipts {
        lookup: Lookup,
    },
    InspectLast {
        evidence: Evidence,
    },
    ReportOnly {
        authority: Authority,
    },
    Settle {
        authority: Authority,
        outcome: Outcome,
    },
    Report {
        copy_disposition: bool,
        committed_progress: u64,
    },
}

fn selected(lookup: Lookup, receipt: Option<Receipt>) -> Decision {
    Decision::InspectLast {
        evidence: Evidence { lookup, receipt },
    }
}

fn lookup_receipt(lookup: Lookup, receipt: Option<u64>) -> Decision {
    match receipt {
        Some(receipt) => Decision::ReadReceipt { lookup, receipt },
        None if lookup.commit.is_some() => Decision::ScanReceipts { lookup },
        None => selected(lookup, None),
    }
}

fn resolve(request: u64, last: Option<Last>, evidence: Evidence, reasons: [u64; 3]) -> Decision {
    use self::Decision::*;
    use self::Disposition::*;
    let Evidence { lookup, receipt } = evidence;
    let staged = lookup.staged || lookup.status == Status::Prepared;
    let aborted = lookup.status == Status::Aborted;
    let authority = Authority {
        receipt: receipt.as_ref().map(|r| r.receipt),
        disposition: match &receipt {
            Some(r) => r.disposition.clone(),
            None if staged => "staged_in_flight".into(),
            None if aborted => "aborted_no_effect".into(),
            None => "not_committed_no_effect".into(),
        },
    };
    let Some(last) = last.filter(|l| {
        l.request == request && !staged && matches!(l.disposition, Pending | OutcomeUnknown)
    }) else {
        return ReportOnly { authority };
    };
    let outcome = match receipt {
        Some(r) if r.disposition == "applied" => Outcome::Applied {
            receipt: r.receipt,
            delta: last.planned,
        },
        Some(r) => Outcome::RejectedNoEffect {
            reason: r.reason.unwrap_or(reasons[0]),
        },
        None if aborted => Outcome::RejectedNoEffect { reason: reasons[1] },
        None if matches!(last.disposition, OutcomeUnknown) => {
            Outcome::RejectedNoEffect { reason: reasons[2] }
        }
        None => return ReportOnly { authority },
    };
    Settle { authority, outcome }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Commit { request, row } => {
            let Some(row) = row else {
                return selected(
                    Lookup {
                        commit: None,
                        status: Status::Other,
                        staged: false,
                    },
                    None,
                );
            };
            if row.request != Some(request) {
                return NextCommit;
            }
            if let Some(commit) = row.commit {
                return ReadStaged {
                    commit,
                    status: row.status,
                    receipt: row.receipt,
                };
            }
            lookup_receipt(
                Lookup {
                    commit: None,
                    status: row.status,
                    staged: false,
                },
                row.receipt,
            )
        }
        I::Staged {
            commit,
            status,
            receipt,
            present,
        } => lookup_receipt(
            Lookup {
                commit: Some(commit),
                status,
                staged: present,
            },
            receipt,
        ),
        I::ById { lookup, receipt } => match receipt {
            Some(r) => selected(lookup, Some(r)),
            None => lookup_receipt(lookup, None),
        },
        I::Scan { lookup, row } => match row {
            Some(r) if Some(r.commit) != lookup.commit => ScanReceipts { lookup },
            _ => selected(lookup, row),
        },
        I::Resolve {
            request,
            last,
            evidence,
            reasons,
        } => resolve(request, last, evidence, reasons),
        I::Report {
            request,
            last_request,
            settled,
            reserved,
        } => Report {
            copy_disposition: last_request == Some(request),
            committed_progress: settled.saturating_add(reserved),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, decide};
    use serde_json::{Value, json};

    fn run(value: Value) -> Value {
        serde_json::to_value(decide(serde_json::from_value::<Input>(value).unwrap())).unwrap()
    }

    fn receipt() -> Value {
        json!({"commit":7,"receipt":8,"disposition":"applied","reason":null})
    }

    fn reconcile(state: &str, status: &str, staged: bool, found: Value) -> Value {
        run(json!({
            "kind":"resolve","request":1,"reasons":[31,32,33],
            "last":{"request":1,"planned":4,"disposition":state},
            "evidence":{"lookup":{"commit":7,"status":status,"staged":staged},"receipt":found}
        }))
    }

    #[test]
    fn only_a_matching_request_stops_the_outer_scan() {
        for request in [None, Some(0), Some(1)] {
            let step = run(json!({
                "kind":"commit","request":1,
                "row":{"request":request,"commit":0,"status":"prepared","receipt":8}
            }));
            if request == Some(1) {
                assert_eq!(step["kind"], "read_staged");
                assert_eq!(step["commit"], 0);
            } else {
                assert_eq!(step["kind"], "next_commit");
            }
        }
    }

    #[test]
    fn receipt_lookup_is_possible_without_commit_id() {
        let step = run(json!({
            "kind":"commit","request":1,
            "row":{"request":1,"commit":null,"status":"other","receipt":8}
        }));
        assert_eq!(step["kind"], "read_receipt");
        for found in [Value::Null, receipt()] {
            let end = run(json!({"kind":"by_id","lookup":step["lookup"],"receipt":found}));
            assert_eq!(end["kind"], "inspect_last");
            assert_eq!(end["evidence"]["receipt"], found);
        }
    }

    #[test]
    fn keyed_receipt_wins_even_if_embedded_commit_differs() {
        let lookup = json!({"commit":6,"status":"other","staged":false});
        let direct = run(json!({"kind":"by_id","lookup":lookup,"receipt":receipt()}));
        assert_eq!(direct["evidence"]["receipt"], receipt());
        let miss = run(json!({"kind":"by_id","lookup":lookup,"receipt":null}));
        assert_eq!(miss["kind"], "scan_receipts");
        let scan = |row| run(json!({"kind":"scan","lookup":lookup,"row":row}));
        assert_eq!(scan(receipt()), miss);
        assert_eq!(scan(Value::Null)["kind"], "inspect_last");
    }

    #[test]
    fn prepared_and_staged_report_without_settlement() {
        for (status, staged) in [("prepared", false), ("aborted", true)] {
            let found = reconcile("pending", status, staged, receipt());
            assert_eq!(found["kind"], "report_only");
            assert_eq!(found["authority"]["receipt"], 8);
            let absent = reconcile("outcome_unknown", status, staged, Value::Null);
            assert_eq!(absent["kind"], "report_only");
            assert_eq!(absent["authority"]["disposition"], "staged_in_flight");
        }
    }

    #[test]
    fn only_unresolved_matching_requests_can_settle() {
        for state in ["applied", "rejected_no_effect"] {
            let done = reconcile(state, "other", false, receipt());
            assert_eq!(done["kind"], "report_only");
        }
        for last in [
            Value::Null,
            json!({"request":2,"planned":9,"disposition":"pending"}),
        ] {
            let result = run(json!({
                "kind":"resolve","last":last,"request":1,"reasons":[31,32,33],
                "evidence":{"lookup":{"commit":7,"status":"aborted","staged":false},"receipt":null}
            }));
            assert_eq!(result["kind"], "report_only");
        }
    }

    #[test]
    fn absent_receipt_releases_unknown_but_preserves_pending_unless_aborted() {
        let missing = |state: &str, status: &str| reconcile(state, status, false, Value::Null);
        assert_eq!(missing("pending", "other")["kind"], "report_only");
        assert_eq!(missing("outcome_unknown", "other")["outcome"]["reason"], 33);
        for state in ["pending", "outcome_unknown"] {
            let aborted = missing(state, "aborted");
            assert_eq!(aborted["outcome"]["reason"], 32);
            assert_eq!(aborted["authority"]["disposition"], "aborted_no_effect");
        }
    }

    #[test]
    fn receipt_precedes_abort_and_preserves_rejection_reason() {
        let applied = reconcile("outcome_unknown", "aborted", false, receipt());
        assert_eq!(
            applied["outcome"],
            json!({"kind":"applied","receipt":8,"delta":4})
        );
        for reason in [None, Some(0)] {
            let mut rejected = receipt();
            rejected["disposition"] = json!("Applied");
            rejected["reason"] = json!(reason);
            let result = reconcile("pending", "aborted", false, rejected);
            assert_eq!(result["outcome"]["reason"], reason.unwrap_or(31));
        }
    }

    #[test]
    fn reports_use_updated_progress_and_preserve_the_overflow_sentinel() {
        for last in [None, Some(0), Some(1)] {
            let result = run(json!({
                "kind":"report","request":1,"last_request":last,"settled":u64::MAX,"reserved":1
            }));
            assert_eq!(result["committed_progress"], u64::MAX);
            assert_eq!(result["copy_disposition"], last == Some(1));
        }
    }

    #[test]
    fn reject_missing_row_and_partial_receipt_metadata() {
        let mut action = json!({"kind":"commit","request":1});
        assert!(serde_json::from_value::<Input>(action.clone()).is_err());
        action["row"] = json!({"request":1,"commit":7,"status":"prepared"});
        assert!(serde_json::from_value::<Input>(action).is_err());
    }
}
