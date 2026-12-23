use super::*;
use crate::verified_retention::tests::{DATA, Fixture};
use crate::{
    BlobStore,
    bao_stream::{BaoVerifiedStreamWriter, leaf_hash},
};
use oasis7_proto::orthogonal_intent::BlobKind;
use std::io::Write;

fn reference(data: &[u8]) -> BlobRef {
    BlobRef {
        cid: *blake3::hash(data).as_bytes(),
        byte_len: data.len() as u32,
        kind: BlobKind::Blueprint,
    }
}
fn install(f: &Fixture, scope: &VerifiedAssetScope, data: &[u8]) -> BlobRef {
    let asset = reference(data);
    f.store.put_bytes(data).unwrap();
    assert!(
        scope
            .begin_publication(0)
            .unwrap()
            .commit_existing(asset.cid, asset.byte_len)
            .unwrap()
    );
    asset
}
fn frame(data: &[u8], log: u32) -> Vec<u8> {
    let mut encoder = zstd::stream::Encoder::new(Vec::new(), 3).unwrap();
    encoder.window_log(log).unwrap();
    encoder.include_checksum(true).unwrap();
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}
fn wire(asset: &BlobRef, frames: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = b"O7CBLOB1".to_vec();
    bytes.extend_from_slice(&u64::from(asset.byte_len).to_le_bytes());
    bytes.extend_from_slice(hex::encode(asset.cid).as_bytes());
    for frame in frames {
        bytes.extend(frame);
    }
    bytes
}
fn reparse_fixture(fixture: &Fixture, path: &std::path::Path) {
    let mut command = std::process::Command::new(if cfg!(windows) { "cmd" } else { "ln" });
    if cfg!(windows) {
        // A real directory junction does not require file-symlink privileges.
        let target = fixture.store.root().join("read-reparse-target");
        std::fs::create_dir(&target).unwrap();
        command.args(["/C", "mklink", "/J"]).arg(path).arg(target);
    } else {
        // Preserve the original Unix dangling file symlink.
        command.arg("-s").arg("absent").arg(path);
    }
    assert!(
        command
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn raw_and_compressed_reads_verify_the_complete_object_without_a_result_vec() {
    for data in [DATA.to_vec(), vec![17; 1024 * 1024]] {
        let f = Fixture::new();
        let scope = f.create().unwrap();
        let asset = install(&f, &scope, &data);
        let mut count = 0;
        let receipt = scope
            .stream_verified_asset(&asset, 600, |bytes| {
                assert!(!bytes.is_empty() && bytes.len() <= 64 * 1024);
                assert_eq!(bytes, &data[count..count + bytes.len()]);
                count += bytes.len();
                assert_eq!(f.budget.used(), INDEX_BYTES + 512 * 1024);
                Ok(())
            })
            .unwrap();
        assert_eq!(
            (receipt.cid(), receipt.byte_len()),
            (asset.cid, asset.byte_len)
        );
        assert_eq!(count, data.len());
        assert_eq!(f.budget.used(), INDEX_BYTES);
        scope
            .reconcile(
                RetentionCheckpoint {
                    commit_tick: 1,
                    root_digest: [5; 32],
                },
                [BlobDescriptor {
                    cid: asset.cid,
                    byte_len: asset.byte_len,
                    expiry: None,
                }],
                0,
            )
            .unwrap();
        assert!(
            scope
                .stream_verified_asset(&asset, u64::MAX, |_| Ok(()))
                .is_ok()
        );
    }
}

#[test]
fn the_real_io_lease_blocks_retirement_and_gc_through_the_callback() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    f.publish(&scope, 0);
    let asset = reference(DATA);
    scope
        .stream_verified_asset(&asset, 0, |_| {
            assert_eq!(scope.core.state.lock().unwrap().leases, 1);
            assert_eq!(scope.expire(601), Err(Error::Backpressure));
            assert_eq!(
                scope.reconcile(
                    RetentionCheckpoint {
                        commit_tick: 1,
                        root_digest: [8; 32]
                    },
                    std::iter::empty(),
                    601
                ),
                Err(Error::Backpressure)
            );
            f.alive();
            Ok(())
        })
        .unwrap();
    assert_eq!(scope.core.state.lock().unwrap().leases, 0);
    assert_eq!(scope.expire(601).unwrap(), 1);
    f.store.prune_orphan_blobs().unwrap();
    assert!(!f.store.blob_path(&hex::encode(asset.cid)).unwrap().exists());
}

#[test]
fn invalid_missing_expired_and_budget_rejections_never_call_the_consumer() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    f.publish(&scope, 0);
    let asset = reference(DATA);
    for (bad, tick) in [
        (
            BlobRef {
                byte_len: 0,
                ..asset
            },
            0,
        ),
        (
            BlobRef {
                byte_len: asset.byte_len + 1,
                ..asset
            },
            0,
        ),
        (
            BlobRef {
                cid: [9; 32],
                ..asset
            },
            0,
        ),
        (
            BlobRef {
                byte_len: u32::MAX,
                ..asset
            },
            0,
        ),
        (asset, 601),
    ] {
        assert_verified_read_err(
            &scope.stream_verified_asset(&bad, tick, |_| panic!("rejected before IO")),
            "scope .stream_verified_asset(&bad, tick, |_| panic!(\"rejected before...",
        );
        assert_eq!(f.budget.used(), INDEX_BYTES);
        assert!(scope.contains(&asset.cid, asset.byte_len, 0).unwrap());
    }
    let held = f
        .budget
        .reserve(
            (8 << 20) - INDEX_BYTES - 512 * 1024 + 1,
            MemoryClass::Ordinary,
        )
        .unwrap();
    assert!(matches!(
        scope.stream_verified_asset(&asset, 0, |_| panic!("no workspace")),
        Err(Error::Backpressure)
    ));
    assert_eq!(scope.core.state.lock().unwrap().leases, 0);
    assert_eq!(f.budget.used(), INDEX_BYTES + held.bytes());
    drop(held);
    assert!(scope.stream_verified_asset(&asset, 0, |_| Ok(())).is_ok());
}

#[test]
fn socket_failure_is_retryable_but_unknown_scope_outcome_cannot_mint_a_receipt() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    f.publish(&scope, 0);
    let asset = reference(DATA);
    assert_verified_read_err(
        &scope.stream_verified_asset(&asset, 0, |_| Err(std::io::ErrorKind::BrokenPipe.into())),
        "scope .stream_verified_asset(&asset, 0, |_| Err(std::io::ErrorKind::B...",
    );
    assert!(scope.renew_existing(asset.cid, asset.byte_len, 0).unwrap());
    assert!(scope.stream_verified_asset(&asset, 0, |_| Ok(())).is_ok());
    assert!(matches!(
        scope.stream_verified_asset(&asset, 0, |_| {
            scope.require_recovery();
            Ok(())
        }),
        Err(Error::RecoveryRequired)
    ));
    assert_eq!(scope.core.state.lock().unwrap().leases, 0);
    assert_eq!(f.budget.used(), INDEX_BYTES);
    f.alive();
}

#[test]
fn damaged_or_missing_physical_objects_stop_the_scope_and_keep_private_pins() {
    for fault in 0..9 {
        let f = Fixture::new();
        let scope = f.create().unwrap();
        f.publish(&scope, 0);
        let asset = reference(DATA);
        let path = f.store.blob_path(&hex::encode(asset.cid)).unwrap();
        match fault {
            0 => std::fs::write(&path, b"tampered").unwrap(),
            1 => std::fs::write(&path, []).unwrap(),
            2 => std::fs::remove_file(&path).unwrap(),
            3 => {
                std::fs::remove_file(&path).unwrap();
                std::fs::create_dir(&path).unwrap();
            }
            4 => {
                std::fs::remove_file(&path).unwrap();
                reparse_fixture(&f, &path);
            }
            5 => {
                let mut encoded = wire(&asset, &[frame(DATA, 16)]);
                encoded.pop();
                std::fs::write(&path, encoded).unwrap();
            }
            6 => {
                let mut second = frame(&DATA[4..], 16);
                *second.last_mut().unwrap() ^= 1;
                std::fs::write(&path, wire(&asset, &[frame(&DATA[..4], 16), second])).unwrap();
            }
            7 => std::fs::write(&path, b"too long raw payload").unwrap(),
            8 => {
                let mut encoded = wire(&asset, &[frame(DATA, 16)]);
                encoded[8..16].copy_from_slice(&7_u64.to_le_bytes());
                std::fs::write(&path, encoded).unwrap();
            }
            _ => unreachable!(),
        }
        assert_verified_read_err(
            &scope.stream_verified_asset(&asset, 0, |_| Ok(())),
            format!("fault {fault}"),
        );
        assert_eq!(
            scope.renew_existing(asset.cid, asset.byte_len, 0),
            Err(Error::RecoveryRequired)
        );
        assert_eq!(scope.core.state.lock().unwrap().leases, 0);
        assert_eq!(f.budget.used(), INDEX_BYTES);
        assert!(
            f.store
                .pin_scope_shard_path(&scope.core.scope, &hex::encode(asset.cid))
                .unwrap()
                .exists()
        );
    }
}

#[test]
fn typed_window_limit_keeps_explicit_serial_preparation_available() {
    let mut f = Fixture::new();
    f.budget = MemoryBudget::new(16 << 20, 0).unwrap();
    let scope = f.create().unwrap();
    let data = vec![31; 1024 * 1024];
    let asset = install(&f, &scope, &data);
    let path = f.store.blob_path(&hex::encode(asset.cid)).unwrap();
    for frames in [
        vec![frame(&data, 18)],
        vec![frame(&data[..8], 16), frame(&data[8..], 18)],
    ] {
        std::fs::write(&path, wire(&asset, &frames)).unwrap();
        assert!(matches!(
            scope.stream_verified_asset(&asset, 0, |_| Ok(())),
            Err(Error::MaintenanceRequired)
        ));
        assert_eq!(f.budget.used(), INDEX_BYTES);
    }
    assert!(
        scope
            .prepare_existing_legacy(asset.cid, asset.byte_len, 0)
            .unwrap()
    );
    assert!(scope.stream_verified_asset(&asset, 0, |_| Ok(())).is_ok());
    assert_eq!(f.budget.used(), INDEX_BYTES);
}

#[test]
fn sixteen_actual_read_and_upload_phases_share_exactly_eight_mib() {
    let mut f = Fixture::new();
    f.budget = MemoryBudget::new(INDEX_BYTES + (8 << 20), 0).unwrap();
    let scope = f.create().unwrap();
    f.publish(&scope, 0);
    let (ready, received) = std::sync::mpsc::sync_channel(16);
    let release = (std::sync::Mutex::new(false), std::sync::Condvar::new());
    let hold = || {
        ready.send(()).unwrap();
        let (lock, wake) = &release;
        let (released, _) = wake
            .wait_timeout_while(
                lock.lock().unwrap(),
                std::time::Duration::from_secs(30),
                |released| !*released,
            )
            .unwrap();
        assert!(*released, "bounded mixed-stream release");
    };
    std::thread::scope(|threads| {
        for index in 0..16 {
            let (f, scope, hold) = (&f, &scope, &hold);
            threads.spawn(move || {
                if index < 8 {
                    scope
                        .stream_verified_asset(&reference(DATA), 0, |_| {
                            hold();
                            Ok(())
                        })
                        .unwrap();
                } else {
                    let publication = scope.begin_publication(0).unwrap();
                    let phase = publication.ordinary_phase().unwrap();
                    let mut writer = BaoVerifiedStreamWriter::new(
                        f.store.root().join(format!("mixed-{index}")),
                        reference(DATA).cid,
                        leaf_hash(0, DATA),
                        DATA.len() as u64,
                    )
                    .unwrap();
                    writer.push_chunk(DATA, &[]).unwrap();
                    let mut publication = publication;
                    let receipt = publication.publish_verified(&phase, &mut writer).unwrap();
                    hold();
                    publication.commit(receipt).unwrap();
                }
            });
        }
        for _ in 0..16 {
            received
                .recv_timeout(std::time::Duration::from_secs(30))
                .unwrap();
        }
        assert_eq!(f.budget.used(), INDEX_BYTES + (8 << 20));
        assert!(matches!(
            scope.stream_verified_asset(&reference(DATA), 0, |_| panic!("pool is full")),
            Err(Error::Backpressure)
        ));
        *release.0.lock().unwrap() = true;
        release.1.notify_all();
    });
    assert_eq!(f.budget.used(), INDEX_BYTES);
    assert_eq!(scope.core.state.lock().unwrap().leases, 0);
    assert_eq!(scope.core.state.lock().unwrap().publications, 0);
    f.alive();
}

fn leased<'a>(scope: &'a VerifiedAssetScope, asset: BlobRef) -> AssetLease<'a> {
    let mut refs = BlobRefList::default();
    refs.push(asset).unwrap();
    scope.lease_assets(&refs, 0).unwrap()
}

#[test]
fn caller_lease_protects_the_completion_tail_after_workspace_release() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let asset = install(&f, &scope, DATA);
    let mut lease = leased(&scope, asset);
    let tail_charge = f.budget.used();
    let receipt = lease
        .stream_verified_asset(&asset, |bytes| {
            assert_eq!(bytes, DATA);
            assert_eq!(f.budget.used(), INDEX_BYTES + 512 * 1024);
            Ok(())
        })
        .unwrap();
    assert_eq!(
        (receipt.cid(), receipt.byte_len()),
        (asset.cid, asset.byte_len)
    );
    assert_eq!(f.budget.used(), tail_charge);
    assert_eq!(scope.core.state.lock().unwrap().publications, 0);
    assert_eq!(scope.expire(601), Err(Error::Backpressure));
    assert_eq!(
        scope.reconcile(
            RetentionCheckpoint {
                commit_tick: 1,
                root_digest: [7; 32],
            },
            std::iter::empty(),
            601
        ),
        Err(Error::Backpressure)
    );
    f.alive();
    drop(lease);
    assert_eq!(f.budget.used(), INDEX_BYTES);
    assert_eq!(scope.expire(601).unwrap(), 1);
    f.store.prune_orphan_blobs().unwrap();
    assert!(!f.store.blob_path(&hex::encode(asset.cid)).unwrap().exists());
}

#[test]
fn borrowed_reader_rejects_nonmembers_and_retains_retryable_failed_reads() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let asset = install(&f, &scope, DATA);
    let mut lease = leased(&scope, asset);
    let charge = f.budget.used();
    for bad in [
        BlobRef {
            cid: [9; 32],
            ..asset
        },
        BlobRef {
            byte_len: asset.byte_len + 1,
            ..asset
        },
        BlobRef {
            byte_len: 0,
            ..asset
        },
        BlobRef {
            kind: BlobKind::WasmModule,
            ..asset
        },
    ] {
        assert!(matches!(
            lease.stream_verified_asset(&bad, |_| panic!("not leased")),
            Err(Error::Invalid)
        ));
        assert_eq!(f.budget.used(), charge);
        assert!(
            scope.lock().is_ok(),
            "wrong reference must not touch corrupt/missing storage"
        );
    }
    assert_verified_read_err(
        &lease.stream_verified_asset(&asset, |_| Err(std::io::ErrorKind::BrokenPipe.into())),
        "lease .stream_verified_asset(&asset, |_| Err(std::io::ErrorKind::Brok...",
    );
    assert_eq!(f.budget.used(), charge);
    assert_eq!(scope.expire(601), Err(Error::Backpressure));
    let mut bytes = 0;
    assert!(
        lease
            .stream_verified_asset(&asset, |part| {
                bytes += part.len();
                Ok(())
            })
            .is_ok()
    );
    assert_eq!(bytes, DATA.len());
    f.alive();
    drop(lease);
    assert_eq!(scope.expire(601).unwrap(), 1);
    f.store.prune_orphan_blobs().unwrap();
    assert!(!f.store.blob_path(&hex::encode(asset.cid)).unwrap().exists());
}

#[test]
fn sixteen_caller_owned_readers_release_workspaces_before_their_tail_leases() {
    let mut f = Fixture::new();
    f.budget = MemoryBudget::new(INDEX_BYTES + (8 << 20), 0).unwrap();
    let scope = f.create().unwrap();
    f.publish(&scope, 0);
    let (ready, received) = std::sync::mpsc::sync_channel(32);
    let gates = (std::sync::Mutex::new(0), std::sync::Condvar::new());
    let hold = |stage| {
        ready.send(stage).unwrap();
        let (released, _) = gates
            .1
            .wait_timeout_while(
                gates.0.lock().unwrap(),
                std::time::Duration::from_secs(30),
                |released| *released < stage,
            )
            .unwrap();
        assert!(*released >= stage, "bounded caller-owned stream release");
    };
    std::thread::scope(|threads| {
        for _ in 0..16 {
            let (scope, hold) = (&scope, &hold);
            threads.spawn(move || {
                let asset = reference(DATA);
                let mut lease = leased(scope, asset);
                lease
                    .stream_verified_asset(&asset, |_| {
                        hold(1);
                        Ok(())
                    })
                    .unwrap();
                hold(2);
                drop(lease);
            });
        }
        for stage in [1, 2] {
            for _ in 0..16 {
                assert_eq!(
                    received
                        .recv_timeout(std::time::Duration::from_secs(30))
                        .unwrap(),
                    stage
                );
            }
            assert_eq!(
                f.budget.used(),
                if stage == 1 {
                    INDEX_BYTES + (8 << 20)
                } else {
                    INDEX_BYTES
                        + 16 * (std::mem::size_of::<AssetLease<'_>>()
                            + std::mem::size_of::<TicketCore>()
                            + 128)
                }
            );
            assert_eq!(scope.core.state.lock().unwrap().leases, 16);
            assert_eq!(scope.core.state.lock().unwrap().publications, 0);
            assert_eq!(scope.expire(601), Err(Error::Backpressure));
            f.alive();
            *gates.0.lock().unwrap() = stage;
            gates.1.notify_all();
        }
    });
    assert_eq!(f.budget.used(), INDEX_BYTES);
    assert_eq!(scope.core.state.lock().unwrap().leases, 0);
}

#[test]
fn retained_lease_cannot_restart_io_after_scope_requires_recovery() {
    let f = Fixture::new();
    let scope = f.create().unwrap();
    let asset = install(&f, &scope, DATA);
    let mut lease = leased(&scope, asset);
    let charge = f.budget.used();
    scope.require_recovery();
    assert!(matches!(
        lease.stream_verified_asset(&asset, |_| panic!("poisoned owner")),
        Err(Error::RecoveryRequired)
    ));
    assert_eq!(f.budget.used(), charge);
    drop(lease);
    assert_eq!(f.budget.used(), INDEX_BYTES);
    f.alive();
    assert_eq!(scope.expire(601), Err(Error::RecoveryRequired));
}

fn assert_verified_read_err<T, E: std::fmt::Debug>(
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
