use super::*;
use crate::libp2p_net::transport_paths::{
    DialedTransportPath, bootstrap_transport_path_state, take_retryable_transport_path,
};
use libp2p::swarm::{DialError, dial_opts::DialOpts};

struct DropTrace {
    label: &'static str,
    order: Arc<Mutex<Vec<&'static str>>>,
}

impl Drop for DropTrace {
    fn drop(&mut self) {
        self.order.lock().unwrap().push(self.label);
    }
}

#[test]
fn cancelling_outbound_and_inbound_attempts_drops_future_before_permit() {
    let order = Arc::new(Mutex::new(Vec::new()));
    let fut_trace = DropTrace {
        label: "outbound_future",
        order: Arc::clone(&order),
    };
    let permit_trace = DropTrace {
        label: "outbound_permit",
        order: Arc::clone(&order),
    };
    let pending_outbound: BoxedDialFuture = async move {
        let _hold = fut_trace;
        futures::future::pending().await
    }
    .boxed();
    let attempt = hold_outbound_permit(
        pending_outbound,
        TransportAdmission::unbounded(Box::new(permit_trace)),
    );
    drop(attempt);
    assert_eq!(
        order.lock().unwrap().as_slice(),
        &["outbound_future", "outbound_permit"]
    );

    order.lock().unwrap().clear();
    let in_fut_trace = DropTrace {
        label: "inbound_future",
        order: Arc::clone(&order),
    };
    let in_permit_trace = DropTrace {
        label: "inbound_permit",
        order: Arc::clone(&order),
    };
    let pending_inbound: BoxedDialFuture = async move {
        let _hold = in_fut_trace;
        futures::future::pending().await
    }
    .boxed();
    let mut upgrade = BudgetedListenerUpgrade::<BoxedDialFuture> {
        state: InboundUpgradeState::Running(pending_inbound),
        permit: Some(Box::new(in_permit_trace)),
        slot: None,
    };
    let waker = futures::task::noop_waker();
    let mut cx = Context::from_waker(&waker);
    assert!(Pin::new(&mut upgrade).poll(&mut cx).is_pending());
    drop(upgrade);
    assert_eq!(
        order.lock().unwrap().as_slice(),
        &["inbound_future", "inbound_permit"]
    );
}

#[test]
fn inner_inbound_rejection_pops_listener_slot_without_shifting_next_connection() {
    let admitted_ids = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&admitted_ids);
    let gate = TransportAdmissionGate::inbound_only(move |id, _, _| {
        recorded.lock().unwrap().push(id);
        Ok(Box::new(()))
    });

    let slot_one = Arc::new(Mutex::new(None));
    let slot_two = Arc::new(Mutex::new(None));
    {
        let mut state = gate.0.lock().unwrap();
        state.pending_inbound.push_back(Arc::downgrade(&slot_one));
        state.pending_inbound.push_back(Arc::downgrade(&slot_two));
    }

    let addr: Multiaddr = "/ip4/127.0.0.1/tcp/4001".parse().unwrap();
    let first_id = DialOpts::unknown_peer_id()
        .address(addr.clone())
        .build()
        .connection_id();
    let second_id = DialOpts::unknown_peer_id()
        .address(addr.clone())
        .build()
        .connection_id();

    assert_transport_admission_err(
        &gate.handle_pending_inbound(first_id, &addr, &addr, || {
            Err(ConnectionDenied::new(io::Error::other("inner rejected")))
        }),
        "gate.handle_pending_inbound(first_id, &addr, &addr, || { Err(Connecti...",
    );
    assert!(slot_one.lock().unwrap().is_none());
    drop(slot_one);

    gate.handle_pending_inbound(second_id, &addr, &addr, || Ok(()))
        .unwrap();
    assert!(slot_two.lock().unwrap().is_some());
    assert_eq!(admitted_ids.lock().unwrap().as_slice(), &[second_id]);
}

#[test]
fn local_outbound_budget_denial_does_not_mark_tracked_path_retryable() {
    let peer = PeerId::random();
    let addr: Multiaddr = format!("/ip4/127.0.0.1/tcp/4001/p2p/{peer}")
        .parse()
        .unwrap();
    let (known, _, _) = bootstrap_transport_path_state(std::slice::from_ref(&addr));
    let path = known[&peer][0].clone();
    let connection_id = DialOpts::peer_id(peer)
        .addresses(vec![addr.clone()])
        .build()
        .connection_id();
    let mut pending = HashMap::from([(
        peer,
        DialedTransportPath {
            connection_id,
            path,
        },
    )]);

    // Simulate `libp2p::core::transport::Boxed` wrapping `io::Error::other(OutboundAttemptBudgetDenied)`.
    let boxed_err = io::Error::other(io::Error::other(OutboundAttemptBudgetDenied));
    let dial_err = DialError::Transport(vec![(addr, TransportError::Other(boxed_err))]);

    assert!(take_retryable_transport_path(&mut pending, peer, connection_id, &dial_err).is_none());
    assert!(!pending.contains_key(&peer));
}

#[test]
fn explicit_opts_denial_and_conflicting_peer_addrs_never_pre_reserve_augmented_candidates() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct LivePermit(Arc<AtomicUsize>);
    impl Drop for LivePermit {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    let live_permits = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&live_permits);
    let peer = PeerId::random();
    let other_peer = PeerId::random();
    let denied_raw: Multiaddr = "/ip4/127.0.0.1/tcp/4101".parse().unwrap();
    let denied_dial = denied_raw.clone().with_p2p(peer).unwrap();
    let aug_raw: Multiaddr = "/ip4/127.0.0.1/tcp/4102".parse().unwrap();
    let conflicting: Multiaddr = format!("/ip4/127.0.0.1/tcp/4103/p2p/{other_peer}")
        .parse()
        .unwrap();

    let denied_target = denied_dial.clone();
    let gate = TransportAdmissionGate::outbound_only(move |_, _, addr| {
        if addr == &denied_target {
            return Err(ConnectionDenied::new(io::Error::other("denied opts")));
        }
        counter.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(LivePermit(Arc::clone(&counter))))
    });

    // 1. Explicit `opts` denied while `augmented` has an admissible candidate:
    //    must return synchronous `Err(ConnectionDenied)` without reserving `aug_raw`.
    let id_denied = DialOpts::peer_id(peer)
        .addresses(vec![denied_raw.clone()])
        .build()
        .connection_id();
    assert_transport_admission_err(
        &gate.handle_pending_outbound(id_denied, Some(peer), &[denied_raw], vec![aug_raw.clone()]),
        "gate.handle_pending_outbound(id_denied, Some(peer), &[denied_raw], ve...",
    );
    assert_eq!(live_permits.load(Ordering::SeqCst), 0);
    assert!(gate.0.lock().unwrap().outbound_session.is_none());

    // 2. Explicit `opts` has only a conflicting `/p2p/<other>` multiaddr while `augmented`
    //    has an admissible candidate: must NOT pre-reserve `aug_raw`.
    let id_conflict = DialOpts::peer_id(peer)
        .addresses(vec![conflicting.clone()])
        .build()
        .connection_id();
    let passthrough = gate
        .handle_pending_outbound(
            id_conflict,
            Some(peer),
            &[conflicting],
            vec![aug_raw.clone()],
        )
        .unwrap();
    assert_eq!(passthrough, vec![aug_raw.clone()]);
    assert_eq!(live_permits.load(Ordering::SeqCst), 0);

    // 3. Unknown-peer dial (`peer = None`) never reserves or forwards `augmented`.
    let unknown_addr: Multiaddr = "/ip4/127.0.0.1/tcp/4104".parse().unwrap();
    let id_unknown = DialOpts::unknown_peer_id()
        .address(unknown_addr.clone())
        .build()
        .connection_id();
    let unknown_aug = gate
        .handle_pending_outbound(id_unknown, None, &[unknown_addr], vec![aug_raw])
        .unwrap();
    assert!(unknown_aug.is_empty());
    assert_eq!(live_permits.load(Ordering::SeqCst), 1);
    gate.clear_outbound_session();
    assert_eq!(live_permits.load(Ordering::SeqCst), 0);
}

fn assert_transport_admission_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
