use super::*;
use crate::orthogonal_blob::*;
use oasis7_cas::{
    BlobStore, LocalCasStore,
    bao_stream::leaf_hash,
    verified_retention::{INDEX_BYTES, RetentionError},
};
use oasis7_proto::memory_budget::MemoryBudget;
use std::{
    io,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
struct Current {
    fixture: Mutex<Fixture>,
    tick: AtomicU64,
}
impl CurrentWorld for Current {
    fn with_current<T>(
        &self,
        read: impl FnOnce(&WorldAuthority<'_>) -> crate::orthogonal_blob::Result<T>,
    ) -> crate::orthogonal_blob::Result<T> {
        let fixture = self.fixture.lock().unwrap();
        let authority =
            WorldAuthority::at_host_tick(&fixture.world, self.tick.load(Ordering::Acquire))
                .unwrap();
        read(&authority)
    }
}
struct Storage {
    path: std::path::PathBuf,
    store: LocalCasStore,
    budget: MemoryBudget,
    provider: BlobProvider,
    current: Current,
}
impl Storage {
    fn new() -> Self {
        Self::with_fixture(Fixture::new())
    }
    fn with_fixture(fixture: Fixture) -> Self {
        Self::with_extra(fixture, 0)
    }
    fn with_extra(fixture: Fixture, extra: usize) -> Self {
        let path = std::env::temp_dir().join(format!(
            "o7-transfer-{}",
            hex::encode({
                let mut b = [0; 16];
                getrandom::fill(&mut b).unwrap();
                b
            })
        ));
        let store = LocalCasStore::new(&path);
        let budget = MemoryBudget::new(
            INDEX_BYTES + 8 * 1024 * 1024 + 14 * 1024 * 1024 + extra,
            14 * 1024 * 1024,
        )
        .unwrap();
        let current = Current {
            fixture: Mutex::new(fixture),
            tick: AtomicU64::new(2),
        };
        let identity = current.with_current(|a| Ok(a.identity().clone())).unwrap();
        let provider =
            BlobProvider::create_new(store.clone(), TransferPool::new(budget.clone()), identity)
                .unwrap();
        Self {
            path,
            store,
            budget,
            provider,
            current,
        }
    }
    fn authorize(&self, data: &[u8]) -> AuthorizedBlob {
        let f = self.current.fixture.lock().unwrap();
        let mut r = f.request();
        r.cid = *blake3::hash(data).as_bytes();
        r.byte_len = data.len() as u32;
        r.proof_root = leaf_hash(0, data);
        WorldAuthority::at_host_tick(&f.world, self.current.tick.load(Ordering::Acquire))
            .unwrap()
            .authorize_blob(&raw(PRESIGN_PATH, r, 8), &f.cert.encode())
            .unwrap()
    }
    fn read_token(&self, data: &[u8]) -> AuthorizedBlobRead {
        let f = self.current.fixture.lock().unwrap();
        let request = BlobReadRequest {
            world_wire_id: f.cert.world_id,
            actor_pubkey: f.cert.actor_id,
            session_epoch: 0,
            nonce: 1.into(),
            cid: *blake3::hash(data).as_bytes(),
            byte_len: data.len() as u32,
        };
        let original = raw(&blob_read_path(&request.cid), &request, 8);
        WorldAuthority::at_host_tick(&f.world, 2)
            .unwrap()
            .authorize_blob_read(&original, &f.cert.encode())
            .unwrap()
    }
    fn upload(&self, data: &[u8]) {
        let BlobAdmission::Upload(permit) = self
            .provider
            .presign(&self.current, self.authorize(data))
            .unwrap()
        else {
            panic!("new object")
        };
        let mut upload = self.provider.start_upload(&self.current, permit).unwrap();
        upload.push_chunk(&self.current, data, &[]).unwrap();
        upload.finish(&self.current).unwrap();
    }
    fn revoke(&self) {
        let mut f = self.current.fixture.lock().unwrap();
        let mut revocation = SessionRevocation {
            world_id: f.cert.world_id,
            actor_id: f.cert.actor_id,
            revoked_epoch: 0,
            revocation_nonce: 1,
            signature: [0; 64],
        };
        revocation.sign(&SigningKey::from_bytes(&[7; 32])).unwrap();
        replay(
            &mut f.world,
            CapabilityAuthorizationEvent::SessionDelegationRevoked {
                revocation_bytes: revocation.encode().to_vec(),
                host_tick: 3,
            },
        );
        self.current.tick.store(3, Ordering::Release);
    }
}
impl Drop for Storage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
#[test]
fn actual_upload_existing_import_and_durable_renewal_round_trip() {
    let f = Storage::new();
    let data = vec![3; 65536];
    f.upload(&data);
    assert_eq!(f.budget.used(), INDEX_BYTES);
    f.current.tick.store(90, Ordering::Release);
    assert!(matches!(
        f.provider.presign(&f.current, f.authorize(&data)),
        Ok(BlobAdmission::Existing(_))
    ));
    assert_eq!(f.provider.expire(650).unwrap(), 0);
    let token = f.read_token(&data);
    f.current.tick.store(90, Ordering::Release);
    let mut output = Vec::new();
    let receipt = f
        .provider
        .read(&f.current, &token, |bytes| {
            assert!(matches!(
                f.provider.expire(1000),
                Err(BlobError::Retention(RetentionError::Backpressure))
            ));
            f.store.prune_orphan_blobs().unwrap();
            output.extend_from_slice(bytes);
            Ok(())
        })
        .unwrap();
    assert_eq!(output, data);
    assert_eq!(receipt.byte_len(), 65536);
    assert_eq!(receipt.cid(), *blake3::hash(&data).as_bytes());
    let other = vec![4; 65536];
    f.store.put_bytes(&other).unwrap();
    assert!(matches!(
        f.provider.presign(&f.current, f.authorize(&other)),
        Ok(BlobAdmission::Existing(_))
    ));
    assert_eq!(f.budget.used(), INDEX_BYTES);
}
#[test]
fn global_upload_and_read_quota_share_real_parent_accounting() {
    let f = Storage::new();
    let data = vec![5; 65536];
    f.upload(&data);
    let token = f.read_token(&data);
    let mut uploads = Vec::new();
    for n in 20..36 {
        let bytes = vec![n; 65536];
        let BlobAdmission::Upload(permit) =
            f.provider.presign(&f.current, f.authorize(&bytes)).unwrap()
        else {
            panic!()
        };
        uploads.push(f.provider.start_upload(&f.current, permit).unwrap());
    }
    assert_eq!(f.budget.used(), INDEX_BYTES + 8 * 1024 * 1024);
    assert!(matches!(
        f.provider.read(&f.current, &token, |_| panic!()),
        Err(BlobError::Retention(RetentionError::Backpressure))
    ));
    assert!(matches!(
        f.provider
            .presign(&f.current, f.authorize(&vec![50; 65536])),
        Err(BlobError::Retention(RetentionError::Backpressure))
    ));
    // Verified O(1) renewal needs neither decoder workspace nor a network slot.
    assert!(matches!(
        f.provider.presign(&f.current, f.authorize(&data)),
        Ok(BlobAdmission::Existing(_))
    ));
    drop(uploads);
    assert_eq!(f.budget.used(), INDEX_BYTES);
    f.provider.read(&f.current, &token, |_| Ok(())).unwrap();
}
#[test]
fn invalid_or_incomplete_upload_does_not_poison_but_revocation_stops_each_phase() {
    let f = Storage::new();
    let data = vec![7; 65536];
    let BlobAdmission::Upload(permit) = f.provider.presign(&f.current, f.authorize(&data)).unwrap()
    else {
        panic!()
    };
    let mut upload = f.provider.start_upload(&f.current, permit).unwrap();
    assert!(matches!(
        upload.push_chunk(&f.current, &vec![8; 65536], &[]),
        Err(BlobError::Stream(_))
    ));
    assert!(matches!(
        upload.finish(&f.current),
        Err(BlobError::Stream(_))
    ));
    assert_eq!(f.budget.used(), INDEX_BYTES);
    f.upload(&data);
    let absent = vec![9; 65536];
    let BlobAdmission::Upload(permit) = f
        .provider
        .presign(&f.current, f.authorize(&absent))
        .unwrap()
    else {
        panic!()
    };
    let mut upload = f.provider.start_upload(&f.current, permit).unwrap();
    f.revoke();
    assert!(matches!(
        upload.push_chunk(&f.current, &absent, &[]),
        Err(BlobError::Authority(_))
    ));
    assert!(matches!(
        upload.finish(&f.current),
        Err(BlobError::Authority(_))
    ));
    assert_eq!(f.budget.used(), INDEX_BYTES);
}
#[test]
fn get_releases_world_lock_and_rechecks_after_network_callback_without_poisoning() {
    let f = Storage::new();
    let data = vec![11; 65536];
    f.upload(&data);
    let token = f.read_token(&data);
    assert!(matches!(
        f.provider.read(
            &f.current,
            &token,
            |_| Err(io::ErrorKind::BrokenPipe.into()),
        ),
        Err(BlobError::Retention(_))
    ));
    f.provider.read(&f.current, &token, |_| Ok(())).unwrap();
    assert!(matches!(
        f.provider.read(&f.current, &token, |_| {
            f.revoke();
            Ok(())
        }),
        Err(BlobError::Authority(_))
    ));
    assert_eq!(f.budget.used(), INDEX_BYTES);
    assert_eq!(f.provider.expire(601).unwrap(), 0);
}
#[test]
fn owned_pending_permit_cannot_cross_provider_or_world_and_scope_never_recreates() {
    let f = Storage::new();
    let other = Storage::new();
    let data = vec![13; 65536];
    let BlobAdmission::Upload(permit) = f.provider.presign(&f.current, f.authorize(&data)).unwrap()
    else {
        panic!()
    };
    assert!(matches!(
        other.provider.start_upload(&other.current, permit),
        Err(BlobError::Retention(RetentionError::Invalid))
    ));
    let identity = f
        .current
        .with_current(|a| Ok(a.identity().clone()))
        .unwrap();
    assert!(matches!(
        BlobProvider::create_new(
            f.store.clone(),
            TransferPool::new(f.budget.clone()),
            identity,
        ),
        Err(BlobError::Retention(_))
    ));
    let foreign = oasis7_client_api::world_service::WorldIdentity {
        world_id: "foreign".into(),
        genesis_digest: "genesis".into(),
    };
    let foreign_provider = BlobProvider::create_new(
        other.store.clone(),
        TransferPool::new(other.budget.clone()),
        foreign,
    )
    .unwrap();
    assert!(matches!(
        foreign_provider.presign(&f.current, f.authorize(&data)),
        Err(BlobError::Authority(ref msg)) if msg == "storage World differs"
    ));
    assert_eq!(f.budget.used(), INDEX_BYTES);
}
#[test]
fn get_request_binds_exact_route_metadata_current_certificate_and_scope() {
    let f = Fixture::new();
    let a = WorldAuthority::at_host_tick(&f.world, 2).unwrap();
    let request = BlobReadRequest {
        world_wire_id: f.cert.world_id,
        actor_pubkey: f.cert.actor_id,
        session_epoch: 0,
        nonce: u64::MAX.into(),
        cid: [4; 32],
        byte_len: 100,
    };
    let original = raw(&blob_read_path(&request.cid), &request, 8);
    assert_eq!(
        a.authorize_blob_read(&original, &f.cert.encode())
            .unwrap()
            .request(),
        &request
    );
    for (bad, expected) in [
        (raw(PRESIGN_PATH, &request, 8), ""),
        (
            raw(&blob_read_path(&request.cid), &request, 7),
            "blob read subject differs",
        ),
    ] {
        let Err(err) = a.authorize_blob_read(&bad, &f.cert.encode()) else {
            panic!("wrong domain or signer must fail");
        };
        assert!(err.contains(expected), "{err}");
    }
    for mutate in 0..5 {
        let mut r = request.clone();
        let expected = match mutate {
            0 => {
                r.world_wire_id[0] ^= 1;
                "registered session differs"
            }
            1 => {
                r.actor_pubkey[0] ^= 1;
                "unregistered actor"
            }
            2 => {
                r.session_epoch += 1;
                "registered session differs"
            }
            3 => {
                r.nonce = 0.into();
                "blob read subject differs"
            }
            _ => {
                r.byte_len = 0;
                "blob read subject differs"
            }
        };
        let Err(err) =
            a.authorize_blob_read(&raw(&blob_read_path(&r.cid), &r, 8), &f.cert.encode())
        else {
            panic!("mutated read metadata must fail");
        };
        assert_eq!(err, expected);
    }
    let upload_only = Fixture::with_scope(SCOPE_BLOB_UPLOAD);
    assert_eq!(
        WorldAuthority::at_host_tick(&upload_only.world, 2)
            .unwrap()
            .authorize_blob_read(&original, &upload_only.cert.encode())
            .err()
            .as_deref(),
        Some("registered session differs")
    );
    assert_eq!(
        WorldAuthority::at_host_tick(&f.world, 101)
            .unwrap()
            .authorize_blob_read(&original, &f.cert.encode())
            .err()
            .as_deref(),
        Some("registered session differs")
    );
}

#[test]
fn manifest_unknown_failure_never_acknowledges_and_preserves_recovery_boundary() {
    let f = Storage::new();
    let data = vec![17; 65536];
    let BlobAdmission::Upload(permit) = f.provider.presign(&f.current, f.authorize(&data)).unwrap()
    else {
        panic!()
    };
    let mut upload = f.provider.start_upload(&f.current, permit).unwrap();
    upload.push_chunk(&f.current, &data, &[]).unwrap();
    let manifest = f.path.join(format!(
        ".orthogonal-leases-{}",
        hex::encode(world_wire_id("world", "genesis"))
    ));
    std::fs::remove_file(&manifest).unwrap();
    std::fs::create_dir(&manifest).unwrap();
    assert!(matches!(
        upload.finish(&f.current),
        Err(BlobError::Retention(_))
    ));
    assert!(matches!(
        f.provider.presign(&f.current, f.authorize(&data)),
        Err(BlobError::Retention(RetentionError::RecoveryRequired))
    ));
    assert!(matches!(
        f.provider.expire(1000),
        Err(BlobError::Retention(RetentionError::RecoveryRequired))
    ));
    assert_eq!(f.budget.used(), INDEX_BYTES);
    // Publication installed the actual bytes before its TTL manifest failed.
    f.store.prune_orphan_blobs().unwrap();
    assert_eq!(
        f.store
            .get(&hex::encode(blake3::hash(&data).as_bytes()))
            .unwrap(),
        data
    );
}

#[cfg(target_os = "linux")]
#[test]
fn funded_terminal_ack_keeps_same_phase_at_full_admission_and_refunds() {
    use oasis7_client_api::orthogonal_blob_upload::{CHUNK_BYTES, MAX_DATA_REPLY};

    const ACK_WORKSPACE: usize = 64 * 1024;
    for refuse_write in [false, true] {
        let f = Storage::new();
        let data = vec![41; CHUNK_BYTES];
        let cid = *blake3::hash(&data).as_bytes();
        let baseline = f.budget.used();
        let BlobAdmission::Upload(permit) =
            f.provider.presign(&f.current, f.authorize(&data)).unwrap()
        else {
            panic!("new object")
        };
        let mut upload = f.provider.start_upload(&f.current, permit).unwrap();
        assert_eq!(f.budget.used(), baseline + 512 * 1024);

        let limit = f
            .budget
            .reserve_ordinary(usize::MAX)
            .unwrap_err()
            .admission_limit;
        let pressure = f.budget.reserve_ordinary(limit - f.budget.used()).unwrap();
        let early_receive = std::cell::Cell::new(false);
        let expired = upload.with_funded_receive(
            || Err(io::ErrorKind::TimedOut.into()),
            |_, _| early_receive.set(true),
        );
        assert!(matches!(expired, Err(e) if e.kind() == io::ErrorKind::TimedOut));
        assert!(!early_receive.get());
        upload
            .with_funded_receive(
                || Ok(()),
                |upload, receive| {
                    assert_eq!(receive.len(), CHUNK_BYTES);
                    assert!(receive.iter().all(|&byte| byte == 0));
                    assert_eq!(f.budget.used(), limit);
                    assert!(matches!(
                        upload.with_funded_receive(|| Ok(()), |_, _| ()),
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock
                    ));
                    receive.copy_from_slice(&data);
                    upload.push_chunk(&f.current, receive, &[]).unwrap();
                },
            )
            .unwrap();
        assert_eq!(f.budget.used(), limit);
        assert_eq!(f.budget.reserve_ordinary(1).unwrap_err().requested, 1);
        let called = std::cell::Cell::new(false);
        let outcome = upload.finish_transport_with_funded_ack(
            &f.current,
            ACK_WORKSPACE,
            MAX_DATA_REPLY,
            |stored, tick, body| {
                called.set(true);
                assert_eq!(stored.request().cid, cid);
                assert_eq!(tick, 2);
                assert_eq!(body.len(), MAX_DATA_REPLY);
                assert!(body.iter().all(|&byte| byte == 0));
                body[..3].copy_from_slice(b"ACK");
                assert_eq!(f.budget.used(), limit);
                assert_eq!(f.budget.reserve_ordinary(1).unwrap_err().requested, 1);
                assert!(matches!(
                    f.provider.expire(1000),
                    Err(BlobError::Retention(RetentionError::Backpressure))
                ));
                if refuse_write {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                Ok(*body.first().unwrap())
            },
        );
        assert!(called.get());
        if refuse_write {
            assert!(matches!(outcome, Err(BlobError::Stream(_))));
        } else {
            assert_eq!(outcome.unwrap(), b'A');
        }
        assert_eq!(f.budget.used(), limit - 512 * 1024);
        drop(pressure);
        assert_eq!(f.budget.used(), baseline);
        assert_eq!(f.store.get(&hex::encode(cid)).unwrap(), data);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn funded_terminal_ack_rejects_a_short_body_credit_before_publishing() {
    use oasis7_transport_storage::Account;

    let f = Storage::new();
    let data = b"body with no terminal buffer";
    let cid = *blake3::hash(data).as_bytes();
    let baseline = f.budget.used();
    let BlobAdmission::Upload(permit) = f.provider.presign(&f.current, f.authorize(data)).unwrap()
    else {
        panic!("new object")
    };
    let mut upload = f.provider.start_upload(&f.current, permit).unwrap();
    upload.push_chunk(&f.current, data, &[]).unwrap();
    let capacity = 64;
    let bytes = capacity + Account::prepaid_control_bytes() - 1;
    let result: crate::orthogonal_blob::Result<()> =
        upload.finish_transport_with_funded_ack(&f.current, bytes, capacity, |_, _, _| {
            panic!("an underfunded reply cannot run")
        });
    assert!(matches!(
        result,
        Err(BlobError::Retention(RetentionError::Backpressure))
    ));
    assert_eq!(f.budget.used(), baseline);
    assert!(!f.store.has(&hex::encode(cid)).unwrap());
}

#[cfg(target_os = "linux")]
#[test]
fn funded_terminal_ack_rechecks_live_world_after_acquiring_reply_credit() {
    struct RevokeBeforeLastCheck<'a> {
        storage: &'a Storage,
        reads: std::cell::Cell<usize>,
    }
    impl CurrentWorld for RevokeBeforeLastCheck<'_> {
        fn with_current<T>(
            &self,
            read: impl FnOnce(&WorldAuthority<'_>) -> crate::orthogonal_blob::Result<T>,
        ) -> crate::orthogonal_blob::Result<T> {
            let reads = self.reads.get() + 1;
            self.reads.set(reads);
            if reads == 5 {
                self.storage.revoke();
            }
            self.storage.current.with_current(read)
        }
    }

    let f = Storage::new();
    let data = b"authority changes during a funded ACK";
    let baseline = f.budget.used();
    let BlobAdmission::Upload(permit) = f.provider.presign(&f.current, f.authorize(data)).unwrap()
    else {
        panic!("new object")
    };
    let mut upload = f.provider.start_upload(&f.current, permit).unwrap();
    upload.push_chunk(&f.current, data, &[]).unwrap();
    let current = RevokeBeforeLastCheck {
        storage: &f,
        reads: std::cell::Cell::new(0),
    };
    let result: crate::orthogonal_blob::Result<()> =
        upload.finish_transport_with_funded_ack(&current, 64 * 1024, 8192, |_, _, _| {
            panic!("revoked authority cannot send its terminal ACK")
        });
    assert_eq!(current.reads.get(), 5);
    assert!(matches!(result, Err(BlobError::Authority(_))));
    assert_eq!(f.budget.used(), baseline);
}

#[test]
fn a_transfer_crossing_its_publication_ttl_never_returns_a_success_ack() {
    let f = Storage::with_fixture(Fixture::with_expiry(
        SCOPE_BLOB_UPLOAD | SCOPE_PROJECTION_READ,
        10000,
    ));
    let data = vec![19; 65536];
    let BlobAdmission::Upload(permit) = f.provider.presign(&f.current, f.authorize(&data)).unwrap()
    else {
        panic!()
    };
    let mut upload = f.provider.start_upload(&f.current, permit).unwrap();
    upload.push_chunk(&f.current, &data, &[]).unwrap();
    f.current.tick.store(500, Ordering::Release);
    let current = Advance(&f.current, std::sync::atomic::AtomicUsize::new(0));
    let upload_rejected = matches!(upload.finish(&current), Err(BlobError::AdmissionExpired));
    f.provider.expire(1150).unwrap();
    struct Advance<'a>(&'a Current, std::sync::atomic::AtomicUsize);
    impl CurrentWorld for Advance<'_> {
        fn with_current<T>(
            &self,
            read: impl FnOnce(&WorldAuthority<'_>) -> crate::orthogonal_blob::Result<T>,
        ) -> crate::orthogonal_blob::Result<T> {
            if self.1.fetch_add(1, Ordering::AcqRel) != 0 {
                self.0.tick.fetch_add(650, Ordering::AcqRel);
            }
            self.0.with_current(read)
        }
    }
    let existing = vec![20; 65536];
    f.store.put_bytes(&existing).unwrap();
    let current = Advance(&f.current, std::sync::atomic::AtomicUsize::new(0));
    let import_rejected = matches!(
        f.provider.presign(&current, f.authorize(&existing)),
        Err(BlobError::AdmissionExpired)
    );
    assert!(
        upload_rejected && import_rejected,
        "expired ACKs: upload_rejected={upload_rejected}, import_rejected={import_rejected}"
    );
    assert!(matches!(
        f.provider.presign(&f.current, f.authorize(&existing)),
        Ok(BlobAdmission::Existing(_))
    ));
    assert_eq!(f.provider.expire(2399).unwrap(), 0);
}

#[test]
fn upload_rejects_a_real_foreign_publication_phase_before_install_or_ack() {
    let f = Storage::new();
    let data = vec![67; 1024];
    let cid = *blake3::hash(&data).as_bytes();
    let manifest = f.path.join(format!(
        ".orthogonal-leases-{}",
        hex::encode(world_wire_id("world", "genesis"))
    ));
    let before = std::fs::read(&manifest).unwrap();
    let BlobAdmission::Upload(permit) = f.provider.presign(&f.current, f.authorize(&data)).unwrap()
    else {
        panic!("new object")
    };
    let mut upload = f.provider.start_upload(&f.current, permit).unwrap();
    upload.push_chunk(&f.current, &data, &[]).unwrap();
    let foreign = upload.replace_with_foreign_phase_for_test();
    let acknowledged = std::cell::Cell::new(false);
    let result = upload.finish_transport(&f.current, |_, _| {
        acknowledged.set(true);
        Ok(())
    });
    assert!(matches!(
        result,
        Err(BlobError::Retention(RetentionError::Invalid))
    ));
    assert!(!acknowledged.get());
    assert!(!f.store.has(&hex::encode(cid)).unwrap());
    assert_eq!(std::fs::read(manifest).unwrap(), before);
    drop(foreign);
    assert_eq!(f.budget.used(), INDEX_BYTES);
}

#[test]
fn upload_existing_target_race_validates_the_actual_decoder_tail_before_ack() {
    for damage in 0..4 {
        let f = Storage::new();
        let data = vec![68; 1024];
        let cid = *blake3::hash(&data).as_bytes();
        let BlobAdmission::Upload(permit) =
            f.provider.presign(&f.current, f.authorize(&data)).unwrap()
        else {
            panic!("target must initially be absent")
        };
        assert!(!f.store.has(&hex::encode(cid)).unwrap());
        let mut upload = f.provider.start_upload(&f.current, permit).unwrap();
        upload.push_chunk(&f.current, &data, &[]).unwrap();
        assert_eq!(f.store.put_bytes(&data).unwrap(), hex::encode(cid));
        let path = f
            .store
            .blobs_dir()
            .join(format!("{}.blob", hex::encode(cid)));
        let mut bytes = std::fs::read(&path).unwrap();
        match damage {
            0 => {}
            1 => *bytes.last_mut().unwrap() ^= 1,
            2 => {
                bytes.pop();
            }
            3 => bytes.push(0),
            _ => unreachable!(),
        }
        std::fs::write(path, bytes).unwrap();
        let acknowledged = std::cell::Cell::new(false);
        let result = upload.finish_transport(&f.current, |_, _| {
            acknowledged.set(true);
            Ok(())
        });
        assert_eq!(result.is_ok(), damage == 0, "damage={damage}: {result:?}");
        assert_eq!(acknowledged.get(), damage == 0);
        assert_eq!(f.budget.used(), INDEX_BYTES);
        if damage == 0 {
            assert_eq!(f.store.get(&hex::encode(cid)).unwrap(), data);
        } else {
            assert!(matches!(
                f.provider.presign(&f.current, f.authorize(&data)),
                Err(BlobError::Retention(RetentionError::RecoveryRequired))
            ));
        }
    }
}

#[path = "orthogonal_blob_read_http_tests.rs"]
mod http;

#[path = "orthogonal_blob_data_http_tests.rs"]
mod data_http;
