use super::*;

#[test]
fn completed_mailboxes_hold_admission_until_consumed_or_disconnected() {
    let outstanding = Arc::new(AtomicUsize::new(0));
    let first = Permit::acquire(&outstanding).unwrap();
    let second = Permit::acquire(&outstanding).unwrap();
    let (sender, receiver) = mpsc::sync_channel(1);
    sender
        .try_send(first)
        .unwrap_or_else(|_| panic!("mailbox accepts its sole result"));
    assert!(
        Permit::acquire(&outstanding).is_none(),
        "completed but unread results consume capacity"
    );
    drop(receiver);
    let recovered = Permit::acquire(&outstanding).expect("disconnect releases mailbox capacity");
    assert!(Permit::acquire(&outstanding).is_none());
    drop(second);
    drop(recovered);
    assert_eq!(outstanding.load(Ordering::Acquire), 0);
}

#[test]
fn configuration_fence_rejects_trust_scope_world_and_private_identity_drift() {
    let config = WorldServiceClientConfig {
        formal_read_trust: None,
        endpoint: "http://127.0.0.1:1".into(),
        trusted_service_public_key: "service".into(),
        expected_world: oasis7_client_api::world_service::WorldIdentity {
            world_id: "world".into(),
            genesis_digest: "genesis".into(),
        },
        scope_id: "public".into(),
        read_private_key_hex: "private".into(),
        timeout: Duration::from_secs(1),
        max_response_bytes: 1024,
    };
    assert!(same_config(&config, &config.clone()));
    for index in 0..5 {
        let mut changed = config.clone();
        match index {
            0 => changed.endpoint.push('2'),
            1 => changed.trusted_service_public_key.push('2'),
            2 => changed.expected_world.genesis_digest.push('2'),
            3 => changed.scope_id.push('2'),
            _ => changed.read_private_key_hex.push('2'),
        }
        assert!(!same_config(&config, &changed));
    }
}

#[test]
fn lifecycle_events_cover_a_blocked_read_and_its_queued_terminal() {
    let cursor = TraceCursor {
        commit_position: 4,
        event_sequence: 7,
    };
    let (trace, observations) = PeriodicIoTrace::for_test(cursor);
    let admission = trace.admission_event();
    let (job_tx, job_rx) = mpsc::sync_channel(1);
    job_tx
        .try_send(trace)
        .unwrap_or_else(|_| panic!("worker queue accepts the admitted test job"));
    admission.emit();

    let (read_started_tx, read_started_rx) = mpsc::sync_channel(1);
    let (release_read_tx, release_read_rx) = mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        let mut trace = Some(job_rx.recv().unwrap());
        let outcome = run_periodic_read(&mut trace, || {
            read_started_tx.send(()).unwrap();
            release_read_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("test releases the blocked read");
            Err(ViewerRuntimeLiveServerError::Init(
                "fixed test failure".into(),
            ))
        });
        assert!(outcome.is_err());
        let terminal = trace.as_ref().map(PeriodicIoTrace::terminal_event);
        let (completion_tx, completion_rx) = mpsc::sync_channel(1);
        send_traced_completion(&completion_tx, (), terminal);
        completion_rx.recv().expect("test completion was queued");
    });

    read_started_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("worker reaches the read stage");
    assert_eq!(
        *observations.lock().unwrap(),
        vec![
            TraceObservation {
                stage: TraceStage::Admitted,
                status: "accepted",
            },
            TraceObservation {
                stage: TraceStage::Started,
                status: "running",
            },
        ],
        "a pending read must already expose admission and worker start"
    );

    release_read_tx.send(()).unwrap();
    worker.join().unwrap();
    let observed = observations.lock().unwrap();
    assert_eq!(
        observed.len(),
        3,
        "one read emits at most four lifecycle events"
    );
    assert_eq!(observed[0].stage, TraceStage::Admitted);
    assert_eq!(observed[1].stage, TraceStage::Started);
    assert_eq!(observed[2].stage, TraceStage::Terminal);
    assert_eq!(observed[2].status, "queued");
}

#[test]
fn delivery_event_uses_the_actual_response_outbox_result() {
    for expect_success in [true, false] {
        let config = ViewerRuntimeLiveServerConfig::new(oasis7_simulator::WorldScenario::Minimal);
        let mut output = super::super::response_outbox::ResponseOutbox::new(
            super::super::response_outbox::ResponseLimits::from_config(&config),
        );
        output.write_all(b"snapshot\n").unwrap();
        output.flush().unwrap();
        if !expect_success {
            let oversized = vec![b'x'; config.response_frame_max_bytes + 1];
            assert!(output.write_all(&oversized).is_err());
        }

        let (socket, mut peer) = local_tcp_pair();
        let mut socket = SessionSocket::native(socket).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let (mut trace, observations) = PeriodicIoTrace::for_test(TraceCursor {
            commit_position: 1,
            event_sequence: 1,
        });
        trace.snapshot_count = 1;
        trace.buffer_result = if expect_success {
            TraceBufferResult::Ok
        } else {
            TraceBufferResult::Error
        };
        let mut poll = SessionPoll::default();
        poll.trace = Some(trace);

        let delivery = poll.deliver_output(&mut output, &mut socket);
        assert_eq!(delivery.is_ok(), expect_success);
        let mut received = [0_u8; 9];
        peer.read_exact(&mut received).unwrap();
        assert_eq!(&received, b"snapshot\n");
        assert_eq!(
            *observations.lock().unwrap(),
            vec![TraceObservation {
                stage: TraceStage::ConsumedDelivery,
                status: if expect_success {
                    "write_success"
                } else {
                    "write_error"
                },
            }]
        );
    }
}

#[test]
fn disabled_trace_creates_no_lifecycle_and_delivery_still_runs() {
    assert!(
        create_trace(
            TraceCursor {
                commit_position: 1,
                event_sequence: 1,
            },
            1,
            0,
            None,
        )
        .is_none()
    );

    let mut poll = SessionPoll::default();
    let config = ViewerRuntimeLiveServerConfig::new(oasis7_simulator::WorldScenario::Minimal);
    let mut output = super::super::response_outbox::ResponseOutbox::new(
        super::super::response_outbox::ResponseLimits::from_config(&config),
    );
    output.write_all(b"ok\n").unwrap();
    output.flush().unwrap();
    let (socket, mut peer) = local_tcp_pair();
    let mut socket = SessionSocket::native(socket).unwrap();
    poll.deliver_output(&mut output, &mut socket).unwrap();
    let mut received = [0_u8; 3];
    peer.read_exact(&mut received).unwrap();
    assert_eq!(&received, b"ok\n");
    assert!(poll.trace.is_none());
}

fn local_tcp_pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (peer, _) = listener.accept().unwrap();
    socket.set_nodelay(true).unwrap();
    (socket, peer)
}
