use super::*;
#[test]
fn formal_rpc_frame_deadline_is_not_reset_by_slow_fragments() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let sender = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let payload = serde_cbor::to_vec(&serde_cbor::Value::Bytes(vec![7; 16])).unwrap();
        let mut frame = (payload.len() as u32).to_be_bytes().to_vec();
        frame.extend(payload);
        for byte in frame {
            if stream.write_all(&[byte]).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    });
    let mut stream = TcpStream::connect(address).unwrap();
    let result = read_before_deadline::<serde_cbor::Value>(
        &mut stream,
        Instant::now() + Duration::from_millis(60),
    );
    assert!(
        matches!(result, Err(FormalError::Io(_))),
        "a slow peer must not renew the absolute frame deadline: {result:?}"
    );
    drop(stream);
    sender.join().unwrap();
    prepaid_frame_is_charged_before_allocation_and_retained_across_decode();
    prepaid_frame_work_cannot_reset_between_connections();
    prepaid_response_frame_preserves_wire_and_owner();
}

#[test]
fn formal_rpc_paid_outbound_cancellation_after_encoding_does_not_connect() {
    use oasis7_formal_protocol::controlled_authority::formal::bounded_cbor_data::{
        CborDataLimitsV1, encode_closed_cbor_data_v1,
    };
    use oasis7_proto::memory_budget::MemoryBudget;

    let value = vec![42u64, 77];
    let limits = CborDataLimitsV1 {
        max_wire_bytes: LIMIT,
        max_graph_bytes: LIMIT,
        max_depth: 128,
    };
    let reference_pool = MemoryBudget::new(1 << 20, 0).unwrap();
    let reference_work =
        super::super::super::endpoint::FormalArchiveReadWorkV1::new(1000, 4096).unwrap();
    let mut encode_checks = 0;
    {
        let mut count = || {
            encode_checks += 1;
            false
        };
        let owner = encode_closed_cbor_data_v1(
            &value,
            &limits,
            &mut reference_work.bounded_context(&reference_pool, &mut count),
        )
        .unwrap()
        .unwrap_or_else(|_| panic!("reference encoding must succeed"));
        drop(owner);
    }
    assert!(encode_checks > 0);
    assert_eq!(reference_pool.used(), 0);

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let pool = MemoryBudget::new(1 << 20, 0).unwrap();
    let work = super::super::super::endpoint::FormalArchiveReadWorkV1::new(1000, 4096).unwrap();
    let mut checks = 0;
    let result = connect_and_write_paid_before_deadline(
        &listener.local_addr().unwrap(),
        &value,
        Instant::now() + Duration::from_secs(10),
        &pool,
        &work,
        &mut || {
            checks += 1;
            checks > encode_checks
        },
    );
    assert!(matches!(
        result,
        Err(FormalError::Invalid(reason)) if reason == "bounded archive read cancelled"
    ));
    assert_eq!(checks, encode_checks + 1);
    assert_eq!(work.remaining_steps(), reference_work.remaining_steps());
    assert_eq!(
        work.remaining_read_bytes(),
        reference_work.remaining_read_bytes()
    );
    assert_eq!(pool.used(), 0);
    assert!(matches!(
        listener.accept(),
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
    ));
}

#[test]
fn formal_rpc_prepaid_server_deadline_rejects_before_read_and_allocation() {
    use oasis7_proto::memory_budget::MemoryBudget;

    // The actual paid TCP reader must consume the server's original
    // deadline callback before waiting for a first byte or allocating a
    // raw Request frame. A connected peer deliberately sends nothing.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut inbound, _) = listener.accept().unwrap();
    configure(&inbound, Duration::from_secs(1)).unwrap();

    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let work = super::super::super::endpoint::FormalArchiveReadWorkV1::new(100, 4096).unwrap();
    let before = work.remaining_steps();
    let deadline = Instant::now() - Duration::from_millis(1);
    let error = read_prepaid_frame::<u64>(&mut inbound, deadline, &memory, &work, &mut || {
        Instant::now() >= deadline
    })
    .unwrap_err();
    assert!(error.to_string().contains("cancelled"), "{error:?}");
    assert_eq!(memory.used(), 0);
    assert_eq!(work.remaining_steps(), before);
    drop(peer);
}

#[test]
fn formal_rpc_prepaid_server_deadline_is_not_renewed_by_short_reads() {
    use oasis7_proto::memory_budget::MemoryBudget;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let sender = std::thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        let payload = serde_cbor::to_vec(&serde_cbor::Value::Bytes(vec![7; 16])).unwrap();
        let mut frame = (payload.len() as u32).to_be_bytes().to_vec();
        frame.extend(payload);
        for byte in frame {
            if peer.write_all(&[byte]).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    });
    let mut inbound = TcpStream::connect(address).unwrap();
    configure(&inbound, Duration::from_secs(1)).unwrap();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let work = super::super::super::endpoint::FormalArchiveReadWorkV1::new(1000, 1 << 20).unwrap();
    let deadline = Instant::now() + Duration::from_millis(60);
    let result = read_prepaid_frame::<serde_cbor::Value>(
        &mut inbound,
        deadline,
        &memory,
        &work,
        &mut || Instant::now() >= deadline,
    );
    assert!(
        matches!(result, Err(FormalError::Io(_) | FormalError::Invalid(_))),
        "short reads must not extend the RPC window: {result:?}"
    );
    assert_eq!(memory.used(), 0);
    drop(inbound);
    sender.join().unwrap();
}

#[test]
fn formal_rpc_prepaid_server_deadline_caps_stalled_body_read() {
    use oasis7_proto::memory_budget::MemoryBudget;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut inbound, _) = listener.accept().unwrap();
    configure(&inbound, Duration::from_secs(4)).unwrap();
    peer.write_all(&16u32.to_be_bytes()).unwrap();
    peer.write_all(&[0x50]).unwrap();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let work = super::super::super::endpoint::FormalArchiveReadWorkV1::new(100, 4096).unwrap();
    let start = Instant::now();
    let deadline = start + Duration::from_millis(100);
    let result = read_prepaid_frame::<serde_cbor::Value>(
        &mut inbound,
        deadline,
        &memory,
        &work,
        &mut || Instant::now() >= deadline,
    );
    assert!(
        matches!(result, Err(FormalError::Io(_) | FormalError::Invalid(_))),
        "{result:?}"
    );
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(work.remaining_steps() < 99);
    assert_eq!(memory.used(), 0);
    drop(peer);
}

#[test]
fn formal_rpc_prepaid_server_deadline_caps_blocked_physical_write() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut outbound = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (peer, _) = listener.accept().unwrap();
    configure(&outbound, Duration::from_secs(4)).unwrap();
    let start = Instant::now();
    let mut writer = DeadlineTcpWriter {
        stream: &mut outbound,
        deadline: start + Duration::from_millis(200),
    };
    // Keep the peer open without reading. The blocked write must use
    // the remaining deadline, not the original socket timeout.
    let chunk = [0u8; 8192];
    let mut failed = false;
    for _ in 0..8192 {
        if writer.write_all(&chunk).is_err() {
            failed = true;
            break;
        }
    }
    assert!(failed, "the non-reading TCP peer must exhaust the window");
    assert!(start.elapsed() < Duration::from_secs(2));
    drop(peer);
}

fn prepaid_frame_is_charged_before_allocation_and_retained_across_decode() {
    use oasis7_proto::memory_budget::MemoryBudget;
    let wire = serde_cbor::to_vec(&42u64).unwrap();
    for capacity in [0, 1 << 20] {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let bytes = wire.clone();
        let sender = std::thread::spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            let _ = peer.write_all(&(bytes.len() as u32).to_be_bytes());
            let _ = peer.write_all(&bytes);
        });
        let mut client = TcpStream::connect(addr).unwrap();
        configure(&client, Duration::from_secs(2)).unwrap();
        let memory = MemoryBudget::new(capacity, 0).unwrap();
        let work = super::super::super::endpoint::FormalArchiveReadWorkV1::new(100, 4096).unwrap();
        let original_steps = work.remaining_steps();
        let result: Result<_, FormalError> = read_prepaid_frame::<u64>(
            &mut client,
            Instant::now() + Duration::from_secs(2),
            &memory,
            &work,
            &mut || false,
        );
        if capacity == 0 {
            assert!(result.unwrap_err().to_string().contains("heap admission"));
            assert_eq!(memory.used(), 0);
        } else {
            let (value, owner) = result.unwrap();
            assert_eq!(value, 42);
            assert!(owner.uses_budget(&memory));
            assert!(memory.used() > 0);
            drop(owner);
            assert_eq!(memory.used(), 0);
        }
        assert!(work.remaining_steps() < original_steps);
        sender.join().unwrap();
    }
}
fn prepaid_frame_work_cannot_reset_between_connections() {
    use oasis7_proto::memory_budget::MemoryBudget;
    let bytes = serde_cbor::to_vec(&77u64).unwrap();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let work = super::super::super::endpoint::FormalArchiveReadWorkV1::new(100, 1024).unwrap();
    for attempt in 0..2 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let frame = bytes.clone();
        let sender = std::thread::spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            let _ = peer.write_all(&(frame.len() as u32).to_be_bytes());
            let _ = peer.write_all(&frame);
        });
        let mut stream = TcpStream::connect(addr).unwrap();
        configure(&stream, Duration::from_secs(2)).unwrap();
        let result = read_prepaid_frame::<u64>(
            &mut stream,
            Instant::now() + Duration::from_secs(2),
            &memory,
            &work,
            &mut || false,
        );
        if attempt == 0 {
            let (value, retained) = result.unwrap();
            assert_eq!(value, 77);
            assert!(retained.uses_budget(&memory));
            drop(retained);
            // Exhaust the *same* original meter after the first successful
            // frame, independent of physical TCP short-read boundaries.
            assert!(work.remaining_read_bytes() < 1024);
            let remaining = work.remaining_read_bytes();
            work.consume_read_bytes(remaining, &mut || false).unwrap();
        } else {
            assert!(
                matches!(result, Err(FormalError::Invalid(ref msg)) if msg.contains("bounded archive read")),
                "second RPC must not renew work quota: {result:?}"
            );
        }
        assert_eq!(memory.used(), 0);
        sender.join().unwrap();
    }
    assert_eq!(work.remaining_read_bytes(), 0);
}
fn prepaid_response_frame_preserves_wire_and_owner() {
    use oasis7_proto::memory_budget::MemoryBudget;
    struct Inspect<'a> {
        memory: &'a MemoryBudget,
        sent: Vec<u8>,
        interrupted: bool,
    }
    impl Write for Inspect<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            assert!(self.memory.used() > 0);
            if !self.interrupted {
                self.interrupted = true;
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            let n = bytes.len().min(2);
            self.sent.extend_from_slice(&bytes[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let value = vec![42u64, 77];
    let payload = serde_cbor::to_vec(&value).unwrap();
    let mut expected = (payload.len() as u32).to_be_bytes().to_vec();
    expected.extend_from_slice(&payload);
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let work = super::super::super::endpoint::FormalArchiveReadWorkV1::new(1000, 4096).unwrap();
    let mut writer = Inspect {
        memory: &memory,
        sent: Vec::new(),
        interrupted: false,
    };
    write_prepaid_frame(&mut writer, &value, &memory, &work, &mut || false).unwrap();
    assert_eq!(writer.sent, expected);
    assert!(writer.interrupted);
    assert_eq!(memory.used(), 0);
    assert!(work.remaining_steps() < 1000);
    assert!(work.remaining_read_bytes() < 4096);

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    configure(&client, Duration::from_secs(2)).unwrap();
    configure(&peer, Duration::from_secs(2)).unwrap();
    write_prepaid_frame_before_deadline(
        &mut peer,
        &value,
        Instant::now() + Duration::from_secs(2),
        &memory,
        &work,
        &mut || false,
    )
    .unwrap();
    assert_eq!(read::<Vec<u64>>(&mut client).unwrap(), value);
    assert_eq!(memory.used(), 0);

    let empty_pool = MemoryBudget::new(0, 0).unwrap();
    let mut refused = Vec::new();
    assert!(matches!(
        write_prepaid_frame(&mut refused, &value, &empty_pool, &work, &mut || false),
        Err(FormalError::Invalid(_))
    ));
    assert!(refused.is_empty());
    assert_eq!(empty_pool.used(), 0);
    assert!(matches!(
        write_prepaid_frame(&mut refused, &value, &memory, &work, &mut || true),
        Err(FormalError::Invalid(ref msg)) if msg.contains("cancelled")
    ));
    assert!(refused.is_empty());
    assert_eq!(memory.used(), 0);

    let remaining = work.remaining_read_bytes();
    work.consume_read_bytes(remaining, &mut || false).unwrap();
    assert!(matches!(
        write_prepaid_frame(&mut refused, &value, &memory, &work, &mut || false),
        Err(FormalError::Invalid(ref msg)) if msg.contains("bounded archive read")
    ));
    assert!(
        refused.is_empty(),
        "exhaustion must not start a new response frame"
    );
    assert_eq!(memory.used(), 0);

    // Outgoing paid Request uses the original pool and monotonic Work;
    // signed production Query calls this exact function as well.
    let request_pool = MemoryBudget::new(1 << 20, 0).unwrap();
    let request_work =
        super::super::super::endpoint::FormalArchiveReadWorkV1::new(1000, 4096).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let _outgoing = connect_and_write_paid_before_deadline(
        &address,
        &value,
        Instant::now() + Duration::from_secs(2),
        &request_pool,
        &request_work,
        &mut || false,
    )
    .unwrap();
    let (mut incoming, _) = listener.accept().unwrap();
    assert_eq!(read::<Vec<u64>>(&mut incoming).unwrap(), value);
    assert_eq!(request_pool.used(), 0);
    assert!(request_work.remaining_read_bytes() < 4096);
    let zero = MemoryBudget::new(0, 0).unwrap();
    assert!(matches!(
        connect_and_write_paid_before_deadline(
            &address,
            &value,
            Instant::now() + Duration::from_secs(2),
            &zero,
            &request_work,
            &mut || false,
        ),
        Err(FormalError::Invalid(_))
    ));
    assert_eq!(zero.used(), 0);
    let before_cancel = request_work.remaining_steps();
    assert!(matches!(
        connect_and_write_paid_before_deadline(
            &address,
            &value,
            Instant::now() + Duration::from_secs(2),
            &request_pool,
            &request_work,
            &mut || true,
        ),
        Err(FormalError::Invalid(ref msg)) if msg.contains("cancelled")
    ));
    assert!(request_work.remaining_steps() <= before_cancel);
    assert_eq!(request_pool.used(), 0);
    let remaining = request_work.remaining_read_bytes();
    request_work
        .consume_read_bytes(remaining, &mut || false)
        .unwrap();
    assert!(matches!(
        connect_and_write_paid_before_deadline(
            &address,
            &value,
            Instant::now() + Duration::from_secs(2),
            &request_pool,
            &request_work,
            &mut || false,
        ),
        Err(FormalError::Invalid(ref msg)) if msg.contains("bounded archive read")
    ));
    assert_eq!(request_pool.used(), 0);
}
