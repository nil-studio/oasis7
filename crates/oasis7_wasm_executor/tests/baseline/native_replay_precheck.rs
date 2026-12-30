use super::*;
use oasis7_wasm_executor::bounded_worker::NativeReplayRequestErrorV1 as Error;

fn wire(req: &ModuleCallRequest, descriptor: &[u8]) -> (u64, [u8; 32]) {
    #[derive(serde::Serialize)]
    struct Bound<'a> {
        request: &'a ModuleCallRequest,
        descriptor: &'a [u8],
    }
    let bytes = serde_cbor::to_vec(&Bound {
        request: req,
        descriptor,
    })
    .unwrap();
    (bytes.len() as u64, Sha256::digest(&bytes).into())
}

#[test]
fn native_precheck_matches_the_dispatch_writer_without_resolving_the_image() {
    let req = request(false);
    let (length, expected) = wire(&req, b"original");
    let file = File::open(executable()).unwrap();
    let pool = Pool::new(600 << 20);
    let mut worker = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::NativeBoundSealedFd {
            file: &file,
            descriptor: b"original",
        },
        allocator: &Allocator(&pool),
        limits: replay_limits(),
        cancelled: &AtomicBool::new(false),
    };
    let mut checked = Vec::new();
    worker
        .check_native_replay_request_v1(&req, expected, &mut || false, &mut |v, b| {
            checked.push((v, b));
            true
        })
        .unwrap();
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
    assert_eq!(checked.last(), Some(&(1, 32)));
    assert_eq!(
        checked.iter().map(|&(_, bytes)| bytes).sum::<u64>(),
        2 * length + 32
    );

    // An unsealed file reaches image resolution only after the real
    // writer has encoded, hashed and compared the same request.
    let mut charges = Vec::new();
    let mut sink = Sink::default();
    let failure = expect_failure(worker.call_to_replayed_usage_v1(
        &req,
        expected,
        &mut sink,
        &mut || false,
        &mut |v, b| {
            charges.push((v, b));
            true
        },
    ));
    let WorkerExecutionErrorV1::Host(error) = failure.cause else {
        panic!("expected host refusal")
    };
    assert_eq!(
        error.legacy_failure().detail,
        "worker executable kernel seals"
    );
    assert!(charges.ends_with(&checked));
    assert_eq!(sink.calls, 0);
    assert_eq!(pool.used.load(Ordering::Acquire), 0);
}

#[test]
fn native_precheck_distinguishes_wire_limits_and_substitutions() {
    let mut req = request(false);
    let (length, expected) = wire(&req, b"original");
    let file = File::open(executable()).unwrap();
    let mut worker = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::NativeBoundSealedFd {
            file: &file,
            descriptor: b"original",
        },
        allocator: &(),
        limits: WorkerLimitsV1 {
            max_request_bytes: length,
            ..replay_limits()
        },
        cancelled: &AtomicBool::new(false),
    };
    let check = |w: &BoundedWorkerSandboxV1<'_, ()>, r: &ModuleCallRequest, hash| {
        w.check_native_replay_request_v1(r, hash, &mut || false, &mut |_, _| true)
    };
    let logical = Sha256::digest(serde_cbor::to_vec(&req).unwrap()).into();
    assert_eq!(check(&worker, &req, expected), Ok(()));
    assert_eq!(check(&worker, &req, logical), Err(Error::DigestMismatch));
    req.input.push(0);
    let (second_length, second_hash) = wire(&req, b"original");
    assert_eq!(second_length, length + 1);
    assert_eq!(
        check(&worker, &req, second_hash),
        Err(Error::RequestTooLarge)
    );
    worker.limits.max_request_bytes = second_length;
    assert_eq!(check(&worker, &req, second_hash), Ok(()));
    assert_eq!(check(&worker, &req, expected), Err(Error::DigestMismatch));
    worker.executable = WorkerExecutableV1::NativeBoundSealedFd {
        file: &file,
        descriptor: b"replaced",
    };
    assert_eq!(
        check(&worker, &req, second_hash),
        Err(Error::DigestMismatch)
    );

    let oversized = vec![1; (1 << 20) + 1];
    for descriptor in [&[][..], oversized.as_slice()] {
        worker.executable = WorkerExecutableV1::NativeBoundSealedFd {
            file: &file,
            descriptor,
        };
        assert_eq!(
            check(&worker, &req, second_hash),
            Err(Error::InvalidDescriptorLength)
        );
    }
    for executable in [
        WorkerExecutableV1::SealedFd(&file),
        WorkerExecutableV1::FixturePath(executable()),
    ] {
        worker.executable = executable;
        assert_eq!(
            check(&worker, &req, second_hash),
            Err(Error::NotNativeBound)
        );
    }
}

#[test]
fn native_precheck_stops_at_encoding_digest_and_final_comparison() {
    let req = request(false);
    let (_, expected) = wire(&req, b"original");
    let file = File::open(executable()).unwrap();
    let stop = AtomicBool::new(false);
    let worker = BoundedWorkerSandboxV1 {
        executable: WorkerExecutableV1::NativeBoundSealedFd {
            file: &file,
            descriptor: b"original",
        },
        allocator: &(),
        limits: replay_limits(),
        cancelled: &stop,
    };
    let mut total = 0;
    worker
        .check_native_replay_request_v1(&req, expected, &mut || false, &mut |_, _| {
            total += 1;
            true
        })
        .unwrap();
    assert!(total > 4);
    for at in [1, 2, total - 2, total - 1, total] {
        for mode in ["work", "stop", "cancel", "set_during_poll"] {
            stop.store(false, Ordering::Release);
            let armed = std::cell::Cell::new(false);
            let mut calls = 0;
            let result = worker.check_native_replay_request_v1(
                &req,
                [0; 32],
                &mut || {
                    if armed.get() && mode == "set_during_poll" {
                        stop.store(true, Ordering::Release)
                    }
                    armed.get() && mode == "cancel"
                },
                &mut |_, _| {
                    calls += 1;
                    if calls == at {
                        armed.set(true);
                        if mode == "stop" {
                            stop.store(true, Ordering::Release)
                        }
                        return mode != "work";
                    }
                    true
                },
            );
            assert_eq!(calls, at);
            let error = if mode == "work" {
                Error::WorkRefused
            } else {
                Error::Cancelled
            };
            assert_eq!(result, Err(error), "{mode} at {at}");
        }
    }
}
