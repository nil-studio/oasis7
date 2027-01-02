//! Bind every step to the same paid request, row, cursor and prior output.
//! Use injective handles for exact strings. Null means absence or end.
//! Host retains authorization, reads, validation and atomic ledger writes.
//! Abort on failed reads or calls. ProbeBlocked uses the original escalation
//! probe and reports whether an update was staged. Intern fallback reasons
//! only on absence. Scan all IDs starting at null. Restart for Event,
//! exhausting each recipe's [material, amount] rows before advancing.
//! Send Loss.action unchanged to logistics.material_handoff and use only
//! its read_destination result. Ready and Reject feed Settle with exact
//! receipt or reason and sequence. Reconciliation enters Settle directly.
//! Preserve keeps status. Copy policy ID, revision, tick and sequence to
//! any event. Build escalation detail from the original request.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, Serialize)]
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
pub enum Outcome {
    Applied { receipt: u64, delta: u64 },
    RejectedNoEffect { reason: u64 },
    MarkOutcomeUnknown {},
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Fold {
    seq: u64,
    planned: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    target: Option<u64>,
    tracked: bool,
    units: u64,
}

impl Fold {
    fn accepts(self, material: u64, amount: i64) -> bool {
        self.target.is_none_or(|id| id == material) && amount > 0
    }

    fn add(&mut self, amount: i64) {
        self.units = self.units.saturating_add(u64::try_from(amount).unwrap_or(0));
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Row {
    Recipe {},
    Transfer {
        material: u64,
        amount: i64,
    },
    Transit {
        material: u64,
        amount: i64,
        distance_km: i64,
        loss_bps: i64,
    },
    Other {},
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ResultRow {
    ReadDestination { incoming: i64 },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Begin {
        decision: bool,
    },
    Commit {
        policy: bool,
        applied: bool,
    },
    Blocked {
        inserted: bool,
    },
    Policy {
        found: bool,
    },
    Last {
        request: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        last: Option<u64>,
    },
    Id {
        #[serde(deserialize_with = "Option::deserialize")]
        maximum: Option<u64>,
        id: u64,
    },
    EndIds {
        #[serde(deserialize_with = "Option::deserialize")]
        maximum: Option<u64>,
        fallback: u64,
        applied: bool,
        cycles: bool,
        planned: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        target: Option<u64>,
    },
    Event {
        fold: Fold,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Row>,
    },
    Stack {
        fold: Fold,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<(u64, i64)>,
    },
    Net {
        fold: Fold,
        amount: i64,
        result: ResultRow,
    },
    Settle {
        #[serde(deserialize_with = "Option::deserialize")]
        last: Option<Last>,
        request: u64,
        active: bool,
        revision: u64,
        reserved: u64,
        settled: u64,
        cap: u64,
        tick: u64,
        seq: u64,
        outcome: Outcome,
    },
}

#[derive(Serialize)]
pub struct Incoming {
    kind: &'static str,
    amount: i64,
    distance_km: i64,
    routed: bool,
    loss_bps: i64,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    Completed {
        committed_progress: u64,
        stop_cap: u64,
    },
    Escalated {
        trigger: &'static str,
        observed: u64,
        threshold: u64,
        blocking_cut_seq: u64,
        blocking_request_id: u64,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Skip,
    ReadPolicyId,
    ProbeBlocked {
        fallback: &'static str,
    },
    ReadPolicy,
    ReadLast,
    ScanIds,
    NextId {
        maximum: u64,
    },
    Reject {
        seq: u64,
        fallback: &'static str,
    },
    NextEvent {
        fold: Fold,
    },
    NextStack {
        fold: Fold,
    },
    Loss {
        fold: Fold,
        action: Incoming,
    },
    Ready {
        seq: u64,
        delta: u64,
    },
    InvalidStep,
    Error {
        reason: &'static str,
    },
    SettledPolicy {
        request: u64,
        revision: u64,
        reserved: u64,
        settled: u64,
        tick: u64,
        seq: u64,
        disposition: Disposition,
        receipt: Option<u64>,
        reason: Option<u64>,
        status: &'static str,
        event: Option<Event>,
    },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Begin { decision: true } => ReadPolicyId,
        I::Begin { decision: false } | I::Commit { policy: false, .. } => Skip,
        I::Commit { applied: false, .. } => ProbeBlocked {
            fallback: "domain_action_guardrail_denied",
        },
        I::Commit { .. } | I::Blocked { inserted: false } => ReadPolicy,
        I::Blocked { inserted: true } | I::Policy { found: false } => Skip,
        I::Policy { found: true } => ReadLast,
        I::Last { request, last } if last == Some(request) => ScanIds,
        I::Last { .. } => Skip,
        I::Id { maximum, id } => NextId {
            maximum: maximum.unwrap_or(0).max(id),
        },
        I::EndIds {
            maximum,
            fallback,
            applied,
            cycles,
            planned,
            target,
        } => {
            let seq = maximum.unwrap_or(fallback);
            if !applied {
                return Reject {
                    seq,
                    fallback: "domain_action_not_applied",
                };
            }
            if cycles {
                return Ready {
                    seq,
                    delta: planned.min(1),
                };
            }
            let fold = Fold {
                seq,
                planned,
                target,
                tracked: false,
                units: 0,
            };
            NextEvent { fold }
        }
        I::Event { mut fold, row } => {
            if !fold.tracked && fold.units != 0 {
                return InvalidStep;
            }
            let Some(row) = row else {
                let seq = fold.seq;
                let planned = fold.planned;
                let delta = if fold.tracked { fold.units } else { planned };
                return Ready { seq, delta };
            };
            fold.tracked |= !matches!(row, Row::Other {});
            match row {
                Row::Recipe {} => return NextStack { fold },
                Row::Transfer { material, amount } if fold.accepts(material, amount) => {
                    fold.add(amount);
                }
                Row::Transit {
                    material,
                    amount,
                    distance_km,
                    loss_bps,
                } if fold.accepts(material, amount) => {
                    let action = Incoming {
                        kind: "incoming",
                        amount,
                        distance_km,
                        routed: true,
                        loss_bps,
                    };
                    return Loss { fold, action };
                }
                _ => {}
            }
            NextEvent { fold }
        }
        I::Stack { mut fold, row } => {
            if !fold.tracked {
                return InvalidStep;
            }
            let Some((material, amount)) = row else {
                return NextEvent { fold };
            };
            if fold.accepts(material, amount) {
                fold.add(amount);
            }
            NextStack { fold }
        }
        I::Net {
            mut fold,
            amount,
            result: ResultRow::ReadDestination { incoming },
        } => {
            if !fold.tracked || amount <= 0 || !(0..=amount).contains(&incoming) {
                return InvalidStep;
            }
            fold.add(incoming);
            NextEvent { fold }
        }
        I::Settle {
            last,
            request,
            active,
            revision,
            mut reserved,
            mut settled,
            cap,
            tick,
            seq,
            outcome,
        } => {
            let Some(last) = last else {
                return Error {
                    reason: "standing policy has no last_submitted_request",
                };
            };
            if last.request != request {
                return Error {
                    reason: "standing policy request_id mismatch",
                };
            }
            let unresolved = matches!(
                last.disposition,
                Disposition::Pending | Disposition::OutcomeUnknown
            );
            let mut status = "preserve";
            let mut event = None;
            let (disposition, receipt, reason) = match outcome {
                Outcome::Applied { receipt, delta } => {
                    if unresolved {
                        reserved = reserved.saturating_sub(last.planned);
                        settled = settled.saturating_add(delta);
                    }
                    if active && settled >= cap && reserved == 0 {
                        status = "completed";
                        event = Some(Event::Completed {
                            committed_progress: settled,
                            stop_cap: cap,
                        });
                    }
                    (Disposition::Applied, Some(receipt), None)
                }
                Outcome::RejectedNoEffect { reason } => {
                    if unresolved {
                        reserved = reserved.saturating_sub(last.planned);
                    }
                    (Disposition::RejectedNoEffect, None, Some(reason))
                }
                Outcome::MarkOutcomeUnknown {} => {
                    if active {
                        status = "escalated";
                        event = Some(Event::Escalated {
                            trigger: "prior_outcome_unknown",
                            observed: 1,
                            threshold: 0,
                            blocking_cut_seq: seq,
                            blocking_request_id: request,
                        });
                    }
                    (Disposition::OutcomeUnknown, None, None)
                }
            };
            SettledPolicy {
                request,
                revision: revision.saturating_add(1),
                reserved,
                settled,
                tick,
                seq,
                disposition,
                receipt,
                reason,
                status,
                event,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, decide};
    use serde_json::{Value, json};

    fn run(action: Value) -> Value {
        let wire = serde_cbor::to_vec(&action).unwrap();
        let input: Input = serde_cbor::from_slice(&wire).unwrap();
        serde_json::to_value(decide(input)).unwrap()
    }

    fn plan() -> Value {
        json!({
            "kind":"end_ids","maximum":14,"fallback":20,"applied":true,
            "cycles":false,"planned":7,"target":3
        })
    }

    fn settle() -> Value {
        json!({
            "kind":"settle","last":{"request":9,"disposition":"pending","planned":7},
            "request":9,"active":true,"revision":2,"reserved":7,"settled":5,
            "cap":10,"tick":12,"seq":14,"outcome":{"kind":"applied","receipt":21,"delta":6}
        })
    }

    #[test]
    fn escalation_precedes_policy_read() {
        let input = json!({"kind":"commit","policy":true,"applied":false});
        assert_eq!(run(input)["fallback"], "domain_action_guardrail_denied");
        let done = json!({"kind":"blocked","inserted":true});
        assert_eq!(run(done)["kind"], "skip");
    }

    #[test]
    fn maximum_precedes_cycle_and_rejection() {
        let mut end = plan();
        end["cycles"] = json!(true);
        let ready = json!({"kind":"ready","seq":14,"delta":1});
        assert_eq!(run(end.clone()), ready);
        end["maximum"] = Value::Null;
        end["applied"] = json!(false);
        let out = run(end);
        assert_eq!(out["seq"], 20);
        assert_eq!(out["fallback"], "domain_action_not_applied");
    }

    fn event(previous: &Value, row: Value) -> Value {
        run(json!({"kind":"event","fold":previous["fold"],"row":row}))
    }

    #[test]
    fn a_filtered_transfer_suppresses_the_fallback() {
        let untracked = event(&run(plan()), json!({"kind":"other"}));
        assert_eq!(event(&untracked, Value::Null)["delta"], 7);
        let row = json!({"kind":"transfer","material":0,"amount":8});
        let tracked = event(&untracked, row);
        assert_eq!(event(&tracked, Value::Null)["delta"], 0);
    }

    #[test]
    fn recipe_then_transit_uses_the_net_only() {
        let mut scan = event(&run(plan()), json!({"kind":"recipe"}));
        for row in [json!([3, -1]), json!([3, 2]), Value::Null] {
            scan = run(json!({"kind":"stack","fold":scan["fold"],"row":row}));
        }
        let row = json!({
            "kind":"transit","material":3,"amount":8,"distance_km":1,"loss_bps":2500
        });
        let loss = event(&scan, row);
        assert_eq!(loss["action"]["kind"], "incoming");
        let mut net = json!({
            "kind":"net","amount":8,"fold":loss["fold"],
            "result":{"kind":"read_destination","incoming":6}
        });
        assert_eq!(event(&run(net.clone()), Value::Null)["delta"], 8);
        net["result"]["incoming"] = json!(9);
        assert_eq!(run(net)["kind"], "invalid_step");
    }

    #[test]
    fn applied_releases_planned_and_adds_actual() {
        let mut input = settle();
        let out = run(input.clone());
        input["request"] = json!(0);
        assert_eq!(run(input)["kind"], "error");
        assert_eq!(out["reserved"], 0);
        assert_eq!(out["event"]["committed_progress"], 11);
        assert_eq!(out["receipt"], 21);
    }

    #[test]
    fn no_double_debit_but_refresh_disposition_and_revision() {
        let mut input = settle();
        input["last"]["disposition"] = json!("rejected_no_effect");
        let out = run(input);
        assert_eq!(out["disposition"], "applied");
        assert_eq!(out["revision"], 3);
        assert_eq!(out["settled"], 5);
        assert_eq!(out["reserved"], 7);
    }

    #[test]
    fn rejection_after_unknown_releases_without_advancing() {
        let mut input = settle();
        input["last"]["disposition"] = json!("outcome_unknown");
        input["outcome"] = json!({"kind":"rejected_no_effect","reason":0});
        let out = run(input);
        assert_eq!(out["reason"], 0);
        assert_eq!(out["reserved"], 0);
        assert_eq!(out["settled"], 5);
    }

    #[test]
    fn unknown_keeps_reservations_and_escalates_only_active() {
        let mut input = settle();
        input["outcome"] = json!({"kind":"mark_outcome_unknown"});
        let out = run(input.clone());
        assert_eq!(out["reserved"], 7);
        assert_eq!(out["event"]["blocking_request_id"], 9);
        input["active"] = json!(false);
        assert_eq!(run(input)["status"], "preserve");
    }

    #[test]
    fn saturated_progress_still_waits_for_other_reservations() {
        let mut input = settle();
        input["revision"] = json!(u64::MAX);
        input["settled"] = json!(u64::MAX);
        input["reserved"] = json!(8);
        let out = run(input);
        assert_eq!(out["revision"], u64::MAX);
        assert_eq!(out["settled"], u64::MAX);
        assert_eq!(out["reserved"], 1);
        assert!(out["event"].is_null());
    }
}
