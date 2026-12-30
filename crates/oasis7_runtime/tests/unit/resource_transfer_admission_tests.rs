use super::{Action, Decision, ResourceKind, Transfer};
use Decision::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Read {
    Sender,
    Receiver,
    Lease,
    Distance,
    Compare,
    Grant,
    Stock,
}
use Read::*;

const ORDER: [Read; 7] = [Sender, Receiver, Lease, Distance, Compare, Grant, Stock];

fn request() -> Transfer<'static> {
    Transfer {
        from: "源",
        to: "to",
        kind: ResourceKind::Data,
        amount: 7,
        emitted: true,
    }
}

fn probe<'a>(
    transfer: Transfer<'a>,
    deny: Option<Read>,
    fail: Option<Read>,
    trace: &mut Vec<Read>,
) -> Result<Decision<'a, Read>, Read> {
    let read = |trace: &mut Vec<Read>, step| {
        trace.push(step);
        if fail == Some(step) {
            Err(step)
        } else {
            Ok(deny == Some(step))
        }
    };
    transfer.admit(
        trace,
        |trace, id| {
            let step = if trace.is_empty() { Sender } else { Receiver };
            assert_eq!(
                id,
                if step == Sender {
                    transfer.from
                } else {
                    transfer.to
                }
            );
            Ok((!read(trace, step)?).then_some(step))
        },
        |trace| read(trace, Lease),
        |trace, sender, receiver| {
            assert_eq!((*sender, *receiver), (Sender, Receiver));
            let distance = i64::from(read(trace, Distance)?);
            transfer.relation(distance, |bytes| {
                assert_eq!(bytes, transfer.from.len() + transfer.to.len());
                read(trace, Compare).map(|_| ())
            })
        },
        |trace| Ok(!read(trace, Grant)?),
        |trace, actor| {
            assert_eq!(*actor, Sender);
            Ok(if read(trace, Stock)? { 6 } else { 7 })
        },
    )
}

#[test]
fn resource_transfer_fallback_reads_both_actors_before_rule_denial() {
    let action = Action::TransferResource {
        from_agent_id: "源".into(),
        to_agent_id: "to".into(),
        kind: ResourceKind::Data,
        amount: 0,
    };
    let transfer = Transfer::from_action(&action).unwrap();
    for (deny, decision, count) in [
        (Some(Sender), Missing("源"), 1),
        (Some(Receiver), Missing("to"), 2),
        (None, Denied("transfer requires rule module"), 2),
    ] {
        let mut trace = vec![];
        assert_eq!(probe(transfer, deny, None, &mut trace), Ok(decision));
        assert_eq!(trace, ORDER[..count]);
    }
    let emitted = Action::EmitResourceTransfer {
        from_agent_id: "源".into(),
        to_agent_id: "to".into(),
        kind: ResourceKind::Data,
        amount: 0,
    };
    let mut trace = vec![];
    assert_eq!(
        probe(
            Transfer::from_action(&emitted).unwrap(),
            None,
            Some(Sender),
            &mut trace
        ),
        Ok(InvalidAmount)
    );
    assert!(trace.is_empty());
}

#[test]
fn resource_transfer_preserves_rejection_and_read_failure_order() {
    for (deny, decision, count) in [
        (Sender, Missing("源"), 1),
        (Receiver, Missing("to"), 2),
        (
            Lease,
            Denied("pioneer_lease_escrow_requires_starter_factory_built"),
            3,
        ),
        (Distance, Distant, 4),
        (Grant, MissingGrant, 6),
        (Stock, Insufficient(6), 7),
    ] {
        let mut trace = vec![];
        assert_eq!(probe(request(), Some(deny), None, &mut trace), Ok(decision));
        assert_eq!(trace, ORDER[..count]);
    }
    for (i, step) in ORDER.into_iter().enumerate() {
        let mut trace = vec![];
        assert_eq!(probe(request(), None, Some(step), &mut trace), Err(step));
        assert_eq!(trace, ORDER[..=i]);
    }
}

#[test]
fn resource_transfer_self_and_power_skip_only_the_grant_read() {
    for (transfer, same, requires_grant) in [
        (request(), false, true),
        (
            Transfer {
                to: "源",
                ..request()
            },
            true,
            false,
        ),
        (
            Transfer {
                kind: ResourceKind::Electricity,
                ..request()
            },
            false,
            false,
        ),
    ] {
        let mut trace = vec![];
        assert_eq!(
            probe(transfer, None, None, &mut trace),
            Ok(Accepted {
                sender: Sender,
                receiver: Receiver,
                available: 7,
                same,
            })
        );
        let expected: Vec<_> = ORDER
            .into_iter()
            .filter(|step| requires_grant || *step != Grant)
            .collect();
        assert_eq!(trace, expected);
    }
}
