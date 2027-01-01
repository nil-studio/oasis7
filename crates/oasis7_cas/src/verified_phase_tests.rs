use super::tests::{DATA, Fixture, WORLD};
use super::*;
use crate::{
    BlobStore,
    bao_stream::{BaoVerifiedStreamWriter, leaf_hash},
};
use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

fn asset(data: &[u8]) -> BlobRef {
    BlobRef {
        cid: *blake3::hash(data).as_bytes(),
        byte_len: data.len() as u32,
        kind: BlobKind::Blueprint,
    }
}
fn install(f: &Fixture, scope: &VerifiedAssetScope, data: &[u8]) -> BlobRef {
    let reference = asset(data);
    f.store.put_bytes(data).unwrap();
    assert!(
        scope
            .begin_publication(0)
            .unwrap()
            .commit_existing(reference.cid, reference.byte_len)
            .unwrap()
    );
    reference
}

#[test]
fn split_zero_retains_the_full_phase_and_commit_does_not_end_its_owner() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let mut publication = scope.begin_publication(0).unwrap();
    let mut phase = publication.ordinary_phase().unwrap();
    let zero = phase.workspace.split(0).unwrap();
    let body = phase
        .workspace
        .split(phase.workspace.bytes())
        .unwrap()
        .downgrade()
        .retain(vec![0u8; 16]);
    drop(body);
    assert_eq!(f.budget.used(), INDEX_BYTES + 512 * 1024);
    assert!(matches!(
        publication.reserve_stream_workspace(),
        Err(Error::Backpressure)
    ));
    let mut writer = f.writer();
    writer.push_chunk(DATA, &[]).unwrap();
    // The empty phase still retains the original owner; the zero split keeps
    // the full charge alive after the typed phase and commit have ended.
    let receipt = publication.publish_verified(&phase, &mut writer).unwrap();
    publication.commit(receipt).unwrap();
    drop(phase);
    assert_eq!(scope.core.state.lock().unwrap().publications, 1);
    assert_eq!(f.budget.used(), INDEX_BYTES + 512 * 1024);
    assert_eq!(scope.expire(601), Err(Error::Backpressure));
    drop(zero);
    assert_eq!(scope.core.state.lock().unwrap().publications, 0);
    assert_eq!(f.budget.used(), INDEX_BYTES);
    assert_eq!(scope.expire(601).unwrap(), 1);
}

#[test]
fn unknown_publication_poison_is_immediate_even_with_a_retained_phase() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    f.publish(&scope, 0);
    let mut publication = scope.begin_publication(0).unwrap();
    let workspace = publication.reserve_stream_workspace().unwrap();
    publication.scope();
    drop(publication);
    assert_eq!(
        scope.contains(&asset(DATA).cid, DATA.len() as u32, 0),
        Err(Error::RecoveryRequired)
    );
    assert_eq!(scope.core.state.lock().unwrap().publications, 1);
    f.alive();
    drop(workspace);
    assert_eq!(scope.core.state.lock().unwrap().publications, 0);
    assert_eq!(f.budget.used(), INDEX_BYTES);
}

#[test]
fn controlled_publication_rejects_foreign_tickets_and_validates_existing_bytes() {
    for corrupt in [false, true] {
        let f = Fixture::new();
        let scope = f.create().unwrap();
        let data = vec![19u8; 64 * 1024];
        let reference = asset(&data);
        f.store.put_bytes(&data).unwrap();
        let mut publication = scope.begin_publication(0).unwrap();
        let phase = publication.ordinary_phase().unwrap();
        assert!(matches!(
            publication.reserve_stream_workspace(),
            Err(Error::Backpressure)
        ));
        let mut writer = BaoVerifiedStreamWriter::new(
            f.store.root().join("typed-upload"),
            reference.cid,
            leaf_hash(0, &data),
            data.len() as u64,
        )
        .unwrap();
        writer.push_chunk(&data, &[]).unwrap();
        let mut foreign = scope.begin_publication(0).unwrap();
        assert!(matches!(
            foreign.publish_verified(&phase, &mut writer),
            Err(Error::Invalid)
        ));
        drop(foreign);
        if corrupt {
            std::fs::write(
                f.store.blob_path(&hex::encode(reference.cid)).unwrap(),
                b"corrupt existing",
            )
            .unwrap();
            assert!(publication.publish_verified(&phase, &mut writer).is_err());
            drop(publication);
            assert_eq!(
                scope.contains(&reference.cid, reference.byte_len, 0),
                Err(Error::RecoveryRequired)
            );
            assert_eq!(
                std::fs::read(f.store.blob_path(&hex::encode(reference.cid)).unwrap()).unwrap(),
                b"corrupt existing"
            );
        } else {
            let receipt = publication.publish_verified(&phase, &mut writer).unwrap();
            publication.commit(receipt).unwrap();
            assert!(
                scope
                    .contains(&reference.cid, reference.byte_len, 0)
                    .unwrap()
            );
            assert_eq!(scope.core.state.lock().unwrap().publications, 1);
        }
        drop(phase);
        assert_eq!(scope.core.state.lock().unwrap().publications, 0);
        assert_eq!(f.budget.used(), INDEX_BYTES);
    }
}

#[test]
fn bytes_owner_keeps_scope_lock_lease_and_all_charge_after_cancelled_decoder_drop() {
    let mut f = Fixture::new();
    f.budget = MemoryBudget::new(32 << 20, 0).unwrap();
    let scope = f.create().unwrap();
    let reference = install(&f, &scope, DATA);
    let mut lease = scope.lease_assets(&f.refs(), 0).unwrap();
    let cancelled = AtomicBool::new(false);
    let mut bytes = None;
    let result = lease.stream_owned_verified_asset(
        &reference,
        Instant::now() + Duration::from_secs(5),
        || {
            assert!(scope.core.state.try_lock().is_ok());
            cancelled.load(Ordering::Acquire)
        },
        |chunk| {
            assert_eq!(chunk.as_ref(), DATA);
            bytes = Some(bytes::Bytes::from_owner(chunk));
            cancelled.store(true, Ordering::Release);
            Ok(())
        },
    );
    assert!(matches!(result, Err(Error::Storage(ref error)) if error.contains("cancelled")));
    assert!(matches!(
        lease.stream_verified_asset(&reference, |_| panic!("second decoder")),
        Err(Error::Backpressure)
    ));
    assert_eq!(scope.expire(1000), Err(Error::Backpressure));
    drop(lease);
    assert_eq!(scope.core.state.lock().unwrap().leases, 1);
    f.alive();
    drop(scope);
    let held = bytes.take().unwrap();
    let clone = held.clone();
    drop(held);
    assert_eq!(&clone[..], DATA);
    assert_eq!(f.budget.used(), INDEX_BYTES + 512 * 1024);
    let checkpoint = RetentionCheckpoint {
        commit_tick: 0,
        root_digest: [1; 32],
    };
    let rejected = VerifiedAssetScope::recover(
        f.store.clone(),
        &f.budget,
        WORLD,
        Some(Recovery {
            checkpoint,
            references: std::iter::empty(),
        }),
        1000,
    )
    .err();
    assert_eq!(
        rejected,
        Some(Error::Backpressure),
        "retained owner recovery result"
    );
    assert_eq!(f.budget.used(), INDEX_BYTES + 512 * 1024);
    drop(clone);
    assert_eq!(f.budget.used(), 0);
    let recovered = VerifiedAssetScope::recover(
        f.store.clone(),
        &f.budget,
        WORLD,
        Some(Recovery {
            checkpoint,
            references: std::iter::empty(),
        }),
        1000,
    )
    .unwrap();
    f.store.prune_orphan_blobs().unwrap();
    assert!(
        !f.store
            .blob_path(&hex::encode(reference.cid))
            .unwrap()
            .exists()
    );
    drop(recovered);
    assert_eq!(f.budget.used(), 0);
}

#[test]
fn owned_output_waits_for_real_bytes_drop_then_continues_the_same_decoder() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let data = vec![37u8; 40_000];
    let reference = install(&f, &scope, &data);
    let mut refs = BlobRefList::default();
    refs.push(reference).unwrap();
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::scope(|threads| {
        let scope = &scope;
        let reference = &reference;
        let read = threads.spawn(move || {
            let mut lease = scope.lease_assets(&refs, 0).unwrap();
            lease
                .stream_owned_verified_asset(
                    reference,
                    Instant::now() + Duration::from_secs(5),
                    || false,
                    |chunk| {
                        send.send(bytes::Bytes::from_owner(chunk)).unwrap();
                        Ok(())
                    },
                )
                .unwrap()
        });
        let first = receive.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(first.len(), 16 * 1024);
        assert_eq!(
            receive.recv_timeout(Duration::from_millis(30)).unwrap_err(),
            mpsc::RecvTimeoutError::Timeout
        );
        let mut total = first.len();
        assert!(first.iter().all(|b| *b == 37));
        assert_eq!(f.budget.used(), INDEX_BYTES + 512 * 1024);
        drop(first);
        while let Ok(bytes) = receive.recv_timeout(Duration::from_secs(5)) {
            assert!(bytes.len() <= 16 * 1024 && bytes.iter().all(|b| *b == 37));
            total += bytes.len();
        }
        assert_eq!(total, data.len());
        assert_eq!(read.join().unwrap().byte_len(), data.len() as u32);
    });
    assert_eq!(f.budget.used(), INDEX_BYTES);
    assert!(
        scope
            .contains(&reference.cid, reference.byte_len, 0)
            .unwrap()
    );
}

#[test]
fn owned_deadline_and_wrong_subset_fail_before_io_without_poisoning_scope() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let reference = install(&f, &scope, DATA);
    let mut lease = scope.lease_assets(&f.refs(), 0).unwrap();
    std::fs::remove_file(f.store.blob_path(&hex::encode(reference.cid)).unwrap()).unwrap();
    let past = Instant::now() - Duration::from_secs(1);
    assert!(
        matches!(lease.stream_owned_verified_asset(&reference, past, || false, |_| panic!("expired")), Err(Error::Storage(ref error)) if error.contains("deadline"))
    );
    let mut wrong = reference;
    wrong.kind = BlobKind::WasmModule;
    assert!(matches!(
        lease.stream_owned_verified_asset(&wrong, past, || false, |_| panic!("wrong subset")),
        Err(Error::Invalid)
    ));
    assert!(
        scope
            .contains(&reference.cid, reference.byte_len, 0)
            .unwrap()
    );
    assert_eq!(scope.core.state.lock().unwrap().leases, 1);
}

#[test]
fn owned_reader_damage_after_a_delivered_chunk_stops_the_scope() {
    use std::io::Write;
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let data = vec![53u8; 40_000];
    let reference = install(&f, &scope, &data);
    let mut wire = b"O7CBLOB1".to_vec();
    wire.extend_from_slice(&(data.len() as u64).to_le_bytes());
    wire.extend_from_slice(hex::encode(reference.cid).as_bytes());
    for (index, part) in data.chunks(16 * 1024).enumerate() {
        let mut encoder = zstd::stream::Encoder::new(Vec::new(), 3).unwrap();
        encoder.window_log(16).unwrap();
        encoder.include_checksum(true).unwrap();
        encoder.write_all(part).unwrap();
        let mut frame = encoder.finish().unwrap();
        if index == 2 {
            *frame.last_mut().unwrap() ^= 1;
        }
        wire.extend(frame);
    }
    std::fs::write(
        f.store.blob_path(&hex::encode(reference.cid)).unwrap(),
        wire,
    )
    .unwrap();
    let mut refs = BlobRefList::default();
    refs.push(reference).unwrap();
    let mut lease = scope.lease_assets(&refs, 0).unwrap();
    let mut delivered = 0;
    assert!(matches!(
        lease.stream_owned_verified_asset(
            &reference,
            Instant::now() + Duration::from_secs(5),
            || false,
            |chunk| {
                delivered += chunk.as_ref().len();
                Ok(())
            },
        ),
        Err(Error::RecoveryRequired | Error::Storage(_))
    ));
    assert!(
        delivered >= 16 * 1024,
        "damage must occur after real provisional delivery"
    );
    assert_eq!(
        scope.contains(&reference.cid, reference.byte_len, 0),
        Err(Error::RecoveryRequired)
    );
}

#[test]
fn final_phase_refund_waits_for_the_real_ticket_counter_drop() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let publication = scope.begin_publication(0).unwrap();
    let phase = publication.ordinary_phase().unwrap();
    drop(publication);
    let state = scope.core.state.lock().unwrap();
    let (entered, started) = mpsc::sync_channel(1);
    let (finish, finished) = mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        entered.send(()).unwrap();
        drop(phase);
        finish.send(()).unwrap();
    });
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(
        finished.recv_timeout(Duration::from_millis(30)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    let while_owner_drop_waits = f.budget.used();
    assert_eq!(state.publications, 1);
    drop(state);
    worker.join().unwrap();
    finished.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(while_owner_drop_waits, INDEX_BYTES + 512 * 1024);
    assert_eq!(f.budget.used(), INDEX_BYTES);
    assert_eq!(scope.core.state.lock().unwrap().publications, 0);
}

#[test]
fn resolved_retained_phases_cannot_skip_full_index_admission() {
    let mut f = Fixture::new();
    f.budget = MemoryBudget::new(16 << 20, 0).unwrap();
    let scope = f.create().unwrap();
    {
        let mut state = scope.lock().unwrap();
        // Old, expired metadata only: these rows grant no physical-object
        // qualification. Only the two new objects below use actual CAS data.
        for n in 0..MAX_VERIFIED_BLOBS - 2 {
            let original = (n as u64).to_le_bytes();
            let cid = *blake3::hash(&original).as_bytes();
            assert!(
                state
                    .entries
                    .insert(
                        cid,
                        BlobDescriptor {
                            cid,
                            byte_len: original.len() as u32,
                            expiry: Some(0),
                        },
                    )
                    .is_none()
            );
        }
        scope.persist(&state).unwrap();
    }
    let first = scope.begin_publication(1).unwrap();
    let second = scope.begin_publication(1).unwrap();
    let data = [
        b"near-full-first".as_slice(),
        b"near-full-second".as_slice(),
    ];
    let mut phases = Vec::new();
    for ((mut publication, data), name) in [first, second]
        .into_iter()
        .zip(data)
        .zip(["near-full-first", "near-full-second"])
    {
        let phase = publication.ordinary_phase().unwrap();
        let reference = asset(data);
        let mut writer = BaoVerifiedStreamWriter::new(
            f.store.root().join(name),
            reference.cid,
            leaf_hash(0, data),
            data.len() as u64,
        )
        .unwrap();
        writer.push_chunk(data, &[]).unwrap();
        let receipt = publication.publish_verified(&phase, &mut writer).unwrap();
        publication.commit(receipt).unwrap();
        phases.push(phase);
    }
    {
        let state = scope.lock().unwrap();
        assert_eq!(state.entries.len(), MAX_VERIFIED_BLOBS);
        assert_eq!(state.publications, 2);
    }
    drop(phases.remove(0));
    assert_eq!(scope.lock().unwrap().publications, 1);
    assert!(matches!(
        scope.begin_publication(1),
        Err(Error::Backpressure)
    ));
    let loaded = lease_store::load(&scope.core.lease_path).unwrap().unwrap();
    assert_eq!(loaded.1.len(), MAX_VERIFIED_BLOBS);
    drop(loaded);
    drop(phases);
    assert_eq!(f.budget.used(), INDEX_BYTES);
    assert!(matches!(
        scope.begin_publication(1),
        Err(Error::Backpressure)
    )); // Releasing all phases cannot add space to a full table.
    drop(scope);
    assert_eq!(f.budget.used(), 0);
    let recovered = VerifiedAssetScope::recover(
        f.store.clone(),
        &f.budget,
        WORLD,
        Some(Recovery {
            checkpoint: RetentionCheckpoint {
                commit_tick: 2,
                root_digest: [7; 32],
            },
            references: [],
        }),
        2,
    )
    .unwrap();
    assert_eq!(recovered.lock().unwrap().entries.len(), 2);
    for data in data {
        let reference = asset(data);
        assert!(
            recovered
                .contains(&reference.cid, reference.byte_len, 2)
                .unwrap()
        );
        assert_eq!(
            f.store.get_verified(&hex::encode(reference.cid)).unwrap(),
            data
        );
    }
    // Recovery loaded the full manifest, then reclaimed expired metadata.
    f.publish(&recovered, 2);
    assert_eq!(recovered.lock().unwrap().entries.len(), 3);
    let loaded = lease_store::load(&recovered.core.lease_path)
        .unwrap()
        .unwrap();
    assert_eq!(loaded.1.len(), 3);
    assert_eq!(f.budget.used(), INDEX_BYTES);
    drop(recovered);
    assert_eq!(f.budget.used(), 0);
}
