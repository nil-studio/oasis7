use super::*;
#[test]
fn actual_tcp_final_authority_and_bad_tail_never_emit_completion() {
    for fault in ["revoke", "expiry", "bad-tail"] {
        let f = Storage::with_extra(Fixture::new(), HTTP_ADMISSION_BYTES);
        let data = vec![42; 65536];
        f.upload(&data);
        let path = f.store.blobs_dir().join(format!(
            "{}.blob",
            hex::encode(blake3::hash(&data).as_bytes())
        ));
        assert!(path.is_file());
        if fault == "bad-tail" {
            let mut bad = data.clone();
            *bad.last_mut().unwrap() ^= 1;
            std::fs::write(&path, bad).unwrap();
        }
        let (credit, receiver) = std::sync::mpsc::sync_channel(1);
        let receiver = Mutex::new(receiver);
        let current = Observed {
            real: &f.current,
            calls: Default::default(),
            before: |n| {
                if n == 3 {
                    assert!(matches!(
                        f.provider.expire(1000),
                        Err(BlobError::Retention(RetentionError::Backpressure))
                    ));
                    f.store.prune_orphan_blobs().unwrap();
                    assert!(path.is_file());
                }
                if n >= 4 {
                    receiver
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(3))
                        .unwrap();
                }
            },
        };
        let signer = SigningKey::from_bytes(&[31; 32]);
        let service = http(&f, &current, &signer);
        let baseline = f.budget.used();
        with_connection(&service, |socket| {
            socket.write_all(carrier(&f, &data).0.as_bytes()).unwrap();
            assert!(head(socket).starts_with(b"HTTP/1.1 200 "));
            let mut received = 0;
            while received < data.len() {
                let bytes = frame(socket);
                assert!(!bytes.is_empty());
                received += bytes.len();
                if received == data.len() {
                    if fault == "revoke" {
                        f.revoke();
                    }
                    if fault == "expiry" {
                        f.current.tick.store(101, Ordering::Release);
                    }
                }
                credit.try_send(()).unwrap();
            }
            let mut tail = Vec::new();
            socket.read_to_end(&mut tail).unwrap();
            assert!(
                tail.is_empty(),
                "no footer or second error response: {fault}"
            );
        });
        assert_eq!(f.budget.used(), baseline);
        if fault == "bad-tail" {
            assert!(f.provider.expire(1000).is_err());
            f.store.prune_orphan_blobs().unwrap();
            assert!(path.is_file());
        } else {
            assert_eq!(f.provider.expire(1000).unwrap(), 1);
            f.store.prune_orphan_blobs().unwrap();
            assert!(!path.exists());
        }
    }
}
#[test]
fn actual_tcp_disconnect_releases_read_lease_and_all_sixteen_slots() {
    let f = Storage::with_extra(Fixture::new(), HTTP_ADMISSION_BYTES);
    let data = vec![53; 32 * 1024 * 1024];
    f.store.put_bytes(&data).unwrap();
    assert!(matches!(
        f.provider.presign(&f.current, f.authorize(&data)),
        Ok(BlobAdmission::Existing(_))
    ));
    let signer = SigningKey::from_bytes(&[31; 32]);
    let service = http(&f, &f.current, &signer);
    let baseline = f.budget.used();
    with_connection(&service, |socket| {
        socket.write_all(carrier(&f, &data).0.as_bytes()).unwrap();
        assert!(head(socket).starts_with(b"HTTP/1.1 200 "));
        let mut byte = [0];
        socket.read_exact(&mut byte).unwrap();
        socket.shutdown(std::net::Shutdown::Both).unwrap();
    });
    assert_eq!(f.budget.used(), baseline);
    let permits: Vec<_> = (0..16)
        .map(|n| f.provider.presign(&f.current, f.authorize(&[n])).unwrap())
        .collect();
    assert_eq!(permits.len(), 16);
    drop(permits);
    assert_eq!(f.provider.expire(1000).unwrap(), 1);
    f.store.prune_orphan_blobs().unwrap();
    assert!(
        !f.store
            .has(&hex::encode(blake3::hash(&data).as_bytes()))
            .unwrap()
    );
}
