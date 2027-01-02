//! Private one-time cognition provisioning. Bind steps to one paid snapshot,
//! validated request, tick, map iterator and every prior decision. Use u64
//! handles injective over exact string bytes. Null means confirmed absence or
//! iterator end. Abort on read failure. Keep authority, request validation,
//! original digests, accounting checks and atomic publication on the host.
//!
//! Lookup uses provision_id. Replay returns the original receipt unchanged.
//! Only on miss derive binding_key and scan provisions.values() in map order,
//! one Binding per row. On exhaustion probe legacy account then resource.
//! If present restart provisions at the beginning for Historical. Stop on
//! the first account/resource match and derive its binding only then.
//!
//! Remove that legacy resource privately. Move receives the removed balance
//! and the account's remaining resource count. Drop an empty legacy account,
//! install both amounts under the historical binding, then scan ALL lease
//! values in map order, including closed leases. Probe lease_binding_keys only
//! on a matching pair, by embedded lease_id. Read through prior staged edits.
//! On BindLease add the historical key and resume with the next lease.
//!
//! Grant uses the original new binding and allowance. After staging that row
//! derive the receipt ID and digest, validate the original-format receipt,
//! then insert provision and receipt in order before Sequence. Only ReadParent
//! reads the last event. Null parent encodes the native empty string, including
//! on a missing tail where native event validation must then fail. Construct,
//! digest and validate the event before advancing the head, appending and
//! recomputing the full journal digest. Validate the entire staged economy
//! even on replay. Expose no balance to reservation before successful commit.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Request {
    schema_version: u64,
    provision_id: u64,
    account_id: u64,
    owner_binding: u64,
    owner_generation: u64,
    world_id: u64,
    branch_id: u64,
    reorg_epoch: u64,
    resource: u64,
    resource_version: u64,
    policy_revision: u64,
    allowance: u64,
    authority_context: u64,
    authority_digest: u64,
    provisioning_digest: u64,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    request: Request,
    receipt_id: u64,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    account: u64,
    resource: u64,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lease {
    id: u64,
    scope: Scope,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Balance {
    available: u64,
    reserved: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Lookup {
        request: Request,
        #[serde(deserialize_with = "Option::deserialize")]
        stored: Option<Box<Record>>,
    },
    Receipt {
        found: bool,
    },
    Binding {
        binding: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        existing: Option<u64>,
    },
    Legacy {
        present: bool,
    },
    Historical {
        scope: Scope,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Scope>,
    },
    Move {
        historical: u64,
        removed: Balance,
        remaining: u64,
    },
    Lease {
        scope: Scope,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Lease>,
    },
    LeaseBinding {
        id: u64,
        historical: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        existing: Option<u64>,
    },
    Grant {
        binding: u64,
        allowance: u64,
        tick: u64,
    },
    Sequence {
        head: u64,
    },
    Parent {
        journal_seq: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        last: Option<u64>,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidContinuation,
    IdempotencyConflict,
    ReadReceipt {
        receipt_id: u64,
    },
    ReceiptMissing,
    Replay,
    ScanBindings,
    BindingConflict,
    ReadLegacyBalance,
    ScanHistorical,
    BalanceAlreadyInitialized,
    DeriveHistoricalThenRemove,
    MoveLegacy {
        binding: u64,
        balance: Balance,
        remove_account: bool,
    },
    NextLease,
    ReadLeaseBinding {
        id: u64,
    },
    BindLease {
        id: u64,
        binding: u64,
    },
    ReadGrant,
    StageBalance {
        binding: u64,
        available: u64,
        reserved: u64,
        issued_at_tick: u64,
    },
    JournalOverflow,
    ReadParent {
        journal_seq: u64,
    },
    StageEvent {
        journal_seq: u64,
        parent: Option<u64>,
        event_kind: &'static str,
    },
}

fn event(journal_seq: u64, parent: Option<u64>) -> Decision {
    Decision::StageEvent {
        journal_seq,
        parent,
        event_kind: "provision",
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Lookup { request, stored } => match stored {
            Some(r) if r.request != request => IdempotencyConflict,
            Some(r) => ReadReceipt {
                receipt_id: r.receipt_id,
            },
            None => ScanBindings,
        },
        I::Receipt { found: true } => Replay,
        I::Receipt { found: false } => ReceiptMissing,
        I::Binding { binding, existing } => match existing {
            Some(old) if old == binding => BindingConflict,
            Some(_) => ScanBindings,
            None => ReadLegacyBalance,
        },
        I::Legacy { present: false } => ReadGrant,
        I::Legacy { present: true } => ScanHistorical,
        I::Historical { scope, row } => match row {
            None => BalanceAlreadyInitialized,
            Some(old) if old == scope => DeriveHistoricalThenRemove,
            Some(_) => ScanHistorical,
        },
        I::Move {
            historical,
            removed,
            remaining,
        } => MoveLegacy {
            binding: historical,
            balance: removed,
            remove_account: remaining == 0,
        },
        I::Lease { scope, row } => match row {
            None => ReadGrant,
            Some(lease) if lease.scope == scope => ReadLeaseBinding { id: lease.id },
            Some(_) => NextLease,
        },
        I::LeaseBinding {
            id,
            historical,
            existing,
        } => match existing {
            Some(_) => NextLease,
            None => BindLease {
                id,
                binding: historical,
            },
        },
        I::Grant { allowance: 0, .. } => InvalidContinuation,
        I::Grant {
            binding,
            allowance,
            tick,
        } => StageBalance {
            binding,
            available: allowance,
            reserved: 0,
            issued_at_tick: tick,
        },
        I::Sequence { head } => match head.checked_add(1) {
            None => JournalOverflow,
            Some(1) => event(1, None),
            Some(journal_seq) => ReadParent { journal_seq },
        },
        I::Parent { journal_seq, last } if journal_seq > 1 => event(journal_seq, last),
        I::Parent { .. } => InvalidContinuation,
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Input as I;
    use super::*;
    use serde_json::json;

    fn request() -> Request {
        Request {
            schema_version: 1,
            provision_id: 2,
            account_id: 3,
            owner_binding: 3,
            owner_generation: 1,
            world_id: 4,
            branch_id: 5,
            reorg_epoch: 0,
            resource: 6,
            resource_version: 7,
            policy_revision: 8,
            allowance: 107,
            authority_context: 10,
            authority_digest: 11,
            provisioning_digest: 12,
        }
    }

    fn lookup(old: Request) -> Decision {
        let request = request();
        let stored = Some(Box::new(Record {
            request: old,
            receipt_id: 13,
        }));
        decide(I::Lookup { request, stored })
    }

    fn scope() -> Scope {
        Scope {
            account: 3,
            resource: 6,
        }
    }

    #[test]
    fn replay_never_visits_bindings_or_reinstalls_funds() {
        assert_eq!(lookup(request()), ReadReceipt { receipt_id: 13 });
        assert_eq!(decide(I::Receipt { found: false }), ReceiptMissing);
        assert_eq!(decide(I::Receipt { found: true }), Replay);
    }

    #[test]
    fn matching_digest_alone_cannot_replay_a_different_request() {
        let mut old = request();
        old.authority_context = 99;
        assert_eq!(lookup(old), IdempotencyConflict);
        old = request();
        old.allowance -= 1;
        assert_eq!(lookup(old), IdempotencyConflict);
    }

    #[test]
    fn first_duplicate_binding_stops_before_legacy_probe() {
        let binding = 42;
        let run = |existing| decide(I::Binding { binding, existing });
        assert_eq!(run(Some(12)), ScanBindings);
        assert_eq!(run(Some(42)), BindingConflict);
        assert_eq!(run(None), ReadLegacyBalance);
    }

    #[test]
    fn legacy_requires_the_first_matching_account_and_resource() {
        assert_eq!(decide(I::Legacy { present: true }), ScanHistorical);
        let scope = scope();
        let run = |row| decide(I::Historical { scope, row });
        let mut other = scope;
        other.resource = 8;
        assert_eq!(run(Some(other)), ScanHistorical);
        assert_eq!(run(Some(scope)), DeriveHistoricalThenRemove);
        assert_eq!(run(None), BalanceAlreadyInitialized);
    }

    #[test]
    fn move_preserves_both_amounts_and_drops_only_an_empty_account() {
        let removed = Balance {
            available: 3,
            reserved: 6,
        };
        for remaining in [0, 1] {
            let moved = decide(I::Move {
                historical: 41,
                removed,
                remaining,
            });
            assert_eq!(
                moved,
                MoveLegacy {
                    binding: 41,
                    balance: removed,
                    remove_account: remaining == 0,
                }
            );
        }
    }

    #[test]
    fn mismatched_lease_skips_binding_lookup() {
        let scope = scope();
        let run = |row| decide(I::Lease { scope, row });
        let mut lease = Lease { id: 17, scope };
        assert_eq!(run(Some(lease)), ReadLeaseBinding { id: 17 });
        lease.scope.account = 18;
        assert_eq!(run(Some(lease)), NextLease);
        assert_eq!(run(None), ReadGrant);
    }

    #[test]
    fn migrate_only_unbound_leases() {
        let run = |existing| {
            decide(I::LeaseBinding {
                id: 17,
                historical: 41,
                existing,
            })
        };
        assert_eq!(run(Some(41)), NextLease);
        assert_eq!(run(Some(22)), NextLease);
        let binding = 41;
        assert_eq!(run(None), BindLease { id: 17, binding });
    }

    #[test]
    fn fresh_allowance_is_fully_available() {
        let request = request();
        let stored = None;
        assert_eq!(decide(I::Lookup { request, stored }), ScanBindings);
        let existing = None;
        let binding = 42;
        assert_eq!(decide(I::Binding { binding, existing }), ReadLegacyBalance);
        assert_eq!(decide(I::Legacy { present: false }), ReadGrant);
        let action = json!({"kind":"grant","binding":42,"allowance":107,"tick":9});
        let wire = serde_cbor::to_vec(&action).unwrap();
        let output = decide(serde_cbor::from_slice(&wire).unwrap());
        let expected = json!({
            "kind":"stage_balance","binding":42,"available":107,"reserved":0,"issued_at_tick":9
        });
        assert_eq!(serde_json::to_value(output).unwrap(), expected);
    }

    #[test]
    fn sequence_precedes_parent_lookup_and_cannot_wrap() {
        let step = |head| decide(I::Sequence { head });
        assert_eq!(step(u64::MAX), JournalOverflow);
        assert_eq!(step(0), event(1, None));
        let journal_seq = u64::MAX;
        assert_eq!(step(journal_seq - 1), ReadParent { journal_seq });
        let parent = |last| decide(I::Parent { journal_seq, last });
        assert_eq!(parent(Some(18)), event(journal_seq, Some(18)));
        assert_eq!(parent(None), event(journal_seq, None));
    }

    #[test]
    fn full_wire_request_replays_only_after_the_receipt_probe() {
        let req = json!({
            "schema_version":1,"provision_id":2,"account_id":3,"owner_binding":3,
            "owner_generation":1,"world_id":4,"branch_id":5,"reorg_epoch":0,
            "resource":6,"resource_version":7,"policy_revision":8,"allowance":107,
            "authority_context":10,"authority_digest":11,"provisioning_digest":12
        });
        let mut row = json!({"kind":"lookup","request":req,"stored":null});
        let read = |value| decide(serde_json::from_value(value).unwrap());
        assert_eq!(read(row.clone()), ScanBindings);
        row["stored"] = json!({"request":req,"receipt_id":13});
        assert_eq!(read(row), ReadReceipt { receipt_id: 13 });
    }

    #[test]
    fn no_implicit_exhaustion_or_injected_grant() {
        let missing = json!({"kind":"binding","binding":42});
        assert!(serde_json::from_value::<I>(missing).is_err());
        let extra = json!({"kind":"legacy","present":false,"allowance":107});
        assert!(serde_json::from_value::<I>(extra).is_err());
    }
}
