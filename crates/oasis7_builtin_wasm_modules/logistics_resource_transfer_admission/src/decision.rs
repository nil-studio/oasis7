//! Admission after rule dispatch, including unresolved TransferResource.
//! Preserve m1.rule.transfer and bind the actual settled action, FIFO frame
//! and both borrowed actor rows. Supply an ordered prefix of paid facts.
//! Never read ahead or translate a failed read into an absent row.
//!
//! Use starter.pioneer_lease Escrow with the original owner lookup order.
//! MeasureDistance uses the current actors and the native space_distance_cm.
//! PayIdentity charges both original ID byte lengths before assigning shared
//! injective handles for the exact IDs, even for electricity and self sends.
//! Keep grant authority, origin checks, paid diagnostics, conservation and
//! publication on the host. Accepted is a proposal only. Recheck the bound
//! identities and required permission against the retained evidence. A self
//! send still requires the full sender balance, without a recipient read
//! or second stock update. Other sends retain recipient read and checked
//! remove/add in native order. InvalidPrefix aborts the private evaluation.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Entry {
    TransferResource,
    EmitResourceTransfer,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resource {
    Electricity,
    Data,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Read {
    Sender { found: bool },
    Receiver { found: bool },
    Lease { escrow: bool },
    Distance { cm: i64 },
    Identity { from: u64, to: u64 },
    Grant { granted: bool },
    Balance { available: i64 },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    entry: Entry,
    resource: Resource,
    amount: i64,
    reads: Vec<Read>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidPrefix,
    InvalidAmount,
    ReadSender,
    MissingSender,
    ReadReceiver,
    MissingReceiver,
    RuleRequired,
    ReadLease,
    PioneerEscrow,
    MeasureDistance,
    Distant,
    PayIdentity,
    ReadGrant,
    MissingGrant,
    ReadBalance { same: bool },
    Insufficient { available: i64 },
    Accepted { same: bool, available: i64 },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Read as R;

    if input.reads.len() > 7 {
        return InvalidPrefix;
    }
    let emitted = matches!(input.entry, Entry::EmitResourceTransfer);
    let mut step = if emitted && input.amount <= 0 {
        InvalidAmount
    } else {
        ReadSender
    };
    for read in input.reads {
        step = match (step, read) {
            (ReadSender, R::Sender { found: false }) => MissingSender,
            (ReadSender, R::Sender { found: true }) => ReadReceiver,
            (ReadReceiver, R::Receiver { found: false }) => MissingReceiver,
            (ReadReceiver, R::Receiver { found: true }) if !emitted => RuleRequired,
            (ReadReceiver, R::Receiver { found: true }) => ReadLease,
            (ReadLease, R::Lease { escrow: true }) => PioneerEscrow,
            (ReadLease, R::Lease { escrow: false }) => MeasureDistance,
            (MeasureDistance, R::Distance { cm }) if cm > 0 => Distant,
            (MeasureDistance, R::Distance { .. }) => PayIdentity,
            (PayIdentity, R::Identity { from, to }) => {
                let same = from == to;
                if !same && matches!(input.resource, Resource::Data) {
                    ReadGrant
                } else {
                    ReadBalance { same }
                }
            }
            (ReadGrant, R::Grant { granted: false }) => MissingGrant,
            (ReadGrant, R::Grant { granted: true }) => ReadBalance { same: false },
            (ReadBalance { same }, R::Balance { available }) => {
                if available < input.amount {
                    Insufficient { available }
                } else {
                    Accepted { same, available }
                }
            }
            _ => return InvalidPrefix,
        };
    }
    step
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Read::*;
    use super::{Decision, Entry, Input, Read, Resource, decide};

    const ORDER: [Read; 7] = [
        Sender { found: true },
        Receiver { found: true },
        Lease { escrow: false },
        Distance { cm: 0 },
        Identity { from: 1, to: 2 },
        Grant { granted: true },
        Balance { available: 7 },
    ];

    fn request(reads: &[Read]) -> Input {
        Input {
            entry: Entry::EmitResourceTransfer,
            resource: Resource::Data,
            amount: 7,
            reads: reads.to_vec(),
        }
    }

    #[test]
    fn unresolved_transfer_still_reads_both_actors_before_denial() {
        let unresolved = |reads: &[Read]| {
            decide(Input {
                entry: Entry::TransferResource,
                amount: 0,
                ..request(reads)
            })
        };
        assert_eq!(unresolved(&[]), ReadSender);
        assert_eq!(unresolved(&ORDER[..1]), ReadReceiver);
        assert_eq!(unresolved(&ORDER[..2]), RuleRequired);
        assert_eq!(unresolved(&ORDER[..3]), InvalidPrefix);
        let missing = [ORDER[0], Receiver { found: false }];
        assert_eq!(unresolved(&missing), MissingReceiver);
    }

    #[test]
    fn nonpositive_emit_cannot_even_probe_the_sender() {
        for amount in [i64::MIN, 0] {
            let run = |reads: &[Read]| {
                decide(Input {
                    amount,
                    ..request(reads)
                })
            };
            assert_eq!(run(&[]), InvalidAmount);
            assert_eq!(run(&ORDER[..1]), InvalidPrefix);
        }
    }

    #[test]
    fn data_transfer_requests_one_paid_fact_at_a_time() {
        let steps = [
            ReadSender,
            ReadReceiver,
            ReadLease,
            MeasureDistance,
            PayIdentity,
            ReadGrant,
            ReadBalance { same: false },
            Accepted {
                same: false,
                available: 7,
            },
        ];
        for (n, expected) in steps.into_iter().enumerate() {
            assert_eq!(decide(request(&ORDER[..n])), expected);
        }
    }

    #[test]
    fn denial_ends_the_prefix_before_any_later_read() {
        let cases = [
            (0, Sender { found: false }, MissingSender),
            (1, Receiver { found: false }, MissingReceiver),
            (2, Lease { escrow: true }, PioneerEscrow),
            (3, Distance { cm: 1 }, Distant),
            (5, Grant { granted: false }, MissingGrant),
            (6, Balance { available: 6 }, Insufficient { available: 6 }),
        ];
        for (n, fact, expected) in cases {
            let mut trace = ORDER[..n].to_vec();
            trace.push(fact);
            assert_eq!(decide(request(&trace)), expected);
            trace.push(Balance { available: 7 });
            assert_eq!(decide(request(&trace)), InvalidPrefix);
        }
    }

    fn direct(resource: Resource, same: bool, available: i64) -> Decision {
        let mut input = request(&ORDER[..4]);
        input.resource = resource;
        input.reads.push(Identity {
            from: 1,
            to: if same { 1 } else { 2 },
        });
        input.reads.push(Balance { available });
        decide(input)
    }

    #[test]
    fn self_skips_grant_but_still_requires_stock() {
        assert_eq!(
            direct(Resource::Data, true, -1),
            Insufficient { available: -1 }
        );
        assert_eq!(
            direct(Resource::Data, true, 9),
            Accepted {
                same: true,
                available: 9,
            }
        );
    }

    #[test]
    fn distinct_data_cannot_take_the_electricity_path() {
        assert_eq!(direct(Resource::Data, false, 7), InvalidPrefix);
        let mut power = request(&ORDER[..4]);
        power.resource = Resource::Electricity;
        assert_eq!(decide(power), PayIdentity);
        assert_eq!(
            direct(Resource::Electricity, false, i64::MAX),
            Accepted {
                same: false,
                available: i64::MAX,
            }
        );
    }

    #[test]
    fn same_actor_still_requires_receiver_and_identity_reads() {
        let mut trace = ORDER.to_vec();
        trace[4] = Identity { from: 2, to: 2 };
        assert_eq!(decide(request(&trace[..6])), InvalidPrefix);
        trace.remove(5);
        for n in [1, 3, 4] {
            let mut broken = trace.clone();
            broken.remove(n);
            assert_eq!(decide(request(&broken)), InvalidPrefix);
        }
    }

    #[test]
    fn strict_paid_prefix_wire() {
        let mut action = serde_json::json!({
            "entry":"emit_resource_transfer","resource":"data","amount":7,
            "reads":[{"kind":"sender","found":true},{"kind":"receiver","found":true}]
        });
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let input = serde_cbor::from_slice::<Input>(&bytes).unwrap();
        assert_eq!(decide(input), ReadLease);
        action["reads"][0]["approved"] = true.into();
        assert!(serde_json::from_value::<Input>(action).is_err());
    }
}
