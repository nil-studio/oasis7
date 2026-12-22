use super::*;
use crate::stage_s1_intent_classification::no_stop;
use ed25519_dalek::SigningKey;
use oasis7_agent_api::world_action::{MaterialLedgerId, ResourceKind};
use oasis7_cas::{
    BlobStore, LocalCasStore,
    verified_retention::{BlobDescriptor, Recovery, RetentionCheckpoint},
};
use oasis7_distfs::incremental_page_store::PageCompression;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::{
    memory_budget::MemoryBudget,
    orthogonal_intent::{SCOPE_GAMEPLAY, SessionDelegationCert, SessionRevocation, world_wire_id},
    viewer::GameplayActionRequest,
};
use oasis7_runtime::{Action, ChainResourceDerivationContext, DomainEvent, WorldEventBody};
use oasis7_runtime_host::bootstrap::{
    FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID as BUILDER, bootstrap_formal_release_runtime_world,
};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    os::unix::process::ExitStatusExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const CHILD: &str = "OASIS7_STAGE_S1_PAID_CRASH_CHILD";
const DIRECTORY: &str = "OASIS7_STAGE_S1_PAID_CRASH_DIRECTORY";
const WORLD: &str = "paid-smelter-crash-world";
const PLAYER: &str = "paid-smelter-builder";
const COMMIT: u64 = 2;
// Local fence, two live endpoint checks and inventory read. The directory
// walk visits INVENTORY plus each segment, then each segment is opened.
const fn tls_scan_metadata(segments: u64) -> u64 {
    32 + 2 * 32 + 8 + (1 + segments) + segments
}
const WRITER_DIRECTORY: &str = "writer";

struct CaseDirectory(PathBuf);

impl Drop for CaseDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct KillOnDrop(Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn sigkill_after_native_paid_commit_returns_exact_original_without_second_debit() {
    if let Some(mode) = std::env::var_os(CHILD) {
        let dir = PathBuf::from(std::env::var_os(DIRECTORY).unwrap());
        run_child(&dir, mode.to_str().unwrap());
        return;
    }
    #[cfg(target_os = "linux")]
    for mode in ["tls-commit", "tls-window", "group-tls"] {
        exercise_crash_window(mode);
    }
    for mode in [
        "commit",
        "installed",
        "after-expired",
        "pruned",
        "group",
        "group-sync",
    ] {
        exercise_crash_window(mode);
    }
}

fn exercise_crash_window(mode: &str) {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = CaseDirectory(std::env::temp_dir().join(format!(
        "o7-paid-crash-{mode}-{}-{unique}",
        std::process::id()
    )));
    fs::create_dir(&dir.0).unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    let test = format!(
        "{module}::sigkill_after_native_paid_commit_returns_exact_original_without_second_debit"
    );
    let child = |mode: &str| {
        KillOnDrop(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &test, "--nocapture"])
                .stdin(Stdio::piped())
                .env(CHILD, mode)
                .env(DIRECTORY, &dir.0)
                .spawn()
                .unwrap(),
        )
    };

    #[cfg(target_os = "linux")]
    if matches!(mode, "tls-commit" | "tls-window") {
        return tls_crash::exercise(&dir.0, child, mode == "tls-window");
    }
    let mut first = child(if mode == "group-tls" { "group" } else { mode });
    let original_pid = first.0.id();
    let deadline = Instant::now() + Duration::from_secs(40);
    while !dir.0.join("durable").exists() {
        assert!(
            first.0.try_wait().unwrap().is_none(),
            "commit subprocess ended before durability"
        );
        assert!(
            Instant::now() < deadline,
            "commit subprocess did not reach durability"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        fs::read(dir.0.join("durable")).unwrap(),
        original_pid.to_le_bytes()
    );
    assert!(!dir.0.join("ack").exists());
    let wal = dir.0.join(WRITER_DIRECTORY).join("wal");
    let durable_wal = wal_bytes(&wal);
    assert!(!durable_wal.is_empty());
    let wire = fs::read(dir.0.join("signed-intent")).unwrap();
    let expected = fs::read(dir.0.join("original-receipt")).unwrap();
    first.0.kill().unwrap();
    assert_eq!(first.0.wait().unwrap().signal(), Some(9));
    assert!(!dir.0.join("ack").exists());

    #[cfg(target_os = "linux")]
    if mode == "group-tls" {
        let mut restarted = child("recover-group-tls");
        assert_ne!(restarted.0.id(), original_pid);
        tls_crash::retry_group(&dir.0, &mut restarted.0, &wire, &expected);
        assert_eq!(wal_bytes(&wal), durable_wal);
        return;
    }
    if mode == "group-sync" {
        group_tail::exercise_damage(&wal, &durable_wal, || child("reject-group-tail"));
        assert!(!dir.0.join("ack").exists());
    }
    let mut restarted = child(if mode == "after-expired" {
        "recover-expired"
    } else if matches!(mode, "group" | "group-sync") {
        "recover-group"
    } else {
        "recover"
    });
    assert_ne!(restarted.0.id(), original_pid);
    // The caller owns the retry. Close the pipe to delimit the exact original.
    restarted.0.stdin.take().unwrap().write_all(&wire).unwrap();
    let deadline = Instant::now() + Duration::from_secs(40);
    let status = loop {
        if let Some(status) = restarted.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "restart subprocess did not finish"
        );
        thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success(), "recovery subprocess exited with {status}");
    assert_eq!(expected, fs::read(dir.0.join("ack")).unwrap());
    assert_eq!(
        wal_bytes(&wal),
        durable_wal,
        "retry must not append another paid frame"
    );
    eprintln!(
        "paid factory original for {mode}: PID {original_pid} killed at {mode} before ACK; PID {} returned the same receipt without duplicate builds or debits",
        restarted.0.id(),
    );
}

fn wal_bytes(wal: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fs::read_dir(wal)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .map(|path| (path.file_name().unwrap().into(), fs::read(&path).unwrap()))
        .collect()
}

fn wait_for_kill(dir: &Path) -> ! {
    fs::write(dir.join("pid"), std::process::id().to_le_bytes()).unwrap();
    fs::rename(dir.join("pid"), dir.join("durable")).unwrap();
    loop {
        thread::park();
    }
}

#[test]
fn paid_authority_reopens_revoked_session_and_preserves_old_receipts_after_rekey() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = CaseDirectory(
        std::env::temp_dir().join(format!("o7-paid-authority-{}-{unique}", std::process::id())),
    );
    fs::create_dir(&dir.0).unwrap();
    run_child(&dir.0, "authority");
    run_child(&dir.0, "recover-authority");
}

fn run_child(dir: &Path, mode: &str) {
    let grouped = matches!(
        mode,
        "group" | "group-sync" | "recover-group" | "reject-group-tail" | "recover-group-tls"
    );
    let authority = matches!(mode, "authority" | "recover-authority");
    let commit = matches!(
        mode,
        "tls-commit"
            | "tls-window"
            | "authority"
            | "commit"
            | "installed"
            | "after-expired"
            | "pruned"
            | "group"
            | "group-sync"
    );
    let with_expired = matches!(
        mode,
        "after-expired" | "recover-expired" | "tls-window" | "tls-window-recover"
    );
    // Tick one is registration. The third window exercises real client
    // sequences 1..=42 without injecting a synthetic watermark.
    let paid_tick: u64 = if with_expired {
        43
    } else if authority {
        4
    } else {
        COMMIT
    };
    let projections = paid_tick + 1;
    // Scale cumulative I/O and work by the number of four-projection
    // fixtures processed, keeping the same live memory and per-frame caps.
    let batches = projections.div_ceil(4);
    // Each additional original needs its own 256-level sparse tree,
    // leaf and two value pages, including when its state has not changed.
    const PAGES_PER_PROJECTION: u64 = 256 + 1 + 2;
    let snapshot = dir.join("genesis-snapshot");
    let journal = dir.join("genesis-journal");
    let world = if commit {
        let world = initial_world(with_expired || grouped);
        let mut snapshot = fs::File::create(snapshot).unwrap();
        serde_cbor::to_writer(&mut snapshot, &world.snapshot()).unwrap();
        snapshot.sync_all().unwrap();
        let mut journal = fs::File::create(journal).unwrap();
        serde_cbor::to_writer(&mut journal, world.journal()).unwrap();
        journal.sync_all().unwrap();
        world
    } else {
        Box::new(
            oasis7_runtime_host::world::from_snapshot(
                serde_cbor::from_reader(fs::File::open(snapshot).unwrap()).unwrap(),
                serde_cbor::from_reader(fs::File::open(journal).unwrap()).unwrap(),
            )
            .unwrap(),
        )
    };
    let manifest = world.chain_resource_manifest();
    let world_id = world_wire_id(&manifest.world_id, manifest.genesis_ref.as_deref().unwrap());
    let (certificate, mut request) = group_tail::sign_original(
        world_id,
        grouped || with_expired || mode.starts_with("tls-"),
    );
    let group = grouped.then(|| group_tail::factory_group_wires(&mut request));
    let expired_wire = with_expired.then(|| {
        use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef};
        let session = SigningKey::from_bytes(&[90; 32]);
        let mut expired = request.clone();
        expired.client_seq = 41;
        expired.max_tick_expiry = 41;
        expired
            .blob_refs
            .push(BlobRef {
                cid: [7; 32],
                byte_len: 20,
                kind: BlobKind::Blueprint,
            })
            .unwrap();
        expired.sign(&session).unwrap();
        request.client_seq = 42;
        request.action.action_id = ACTION_BUILD_ASSEMBLER_MK1.into();
        request.max_tick_expiry = paid_tick;
        request.sign(&session).unwrap();
        expired.encode().unwrap()
    });
    let memory = MemoryBudget::new(96 << 20, 24 << 20).unwrap();
    let mut values = ValueIoBudget {
        nodes_remaining: 1000 + (paid_tick - COMMIT) * PAGES_PER_PROJECTION,
        read_bytes_remaining: batches * (16 << 20),
        write_bytes_remaining: batches * (16 << 20),
    };
    let mut ctx = ControlPageContext::new(
        &memory,
        &mut values,
        CanonicalCborWorkV1 {
            visits_remaining: batches * 4_000_000,
            bytes_remaining: batches * (64 << 20),
            max_depth: 64,
            max_map_keys: 64,
            max_key_bytes: 512,
        },
        batches * 1000,
        no_stop,
    )
    .unwrap();
    let limits = StageS1OriginalLimits {
        payload_bytes: 2 << 20,
        metadata_bytes: 1 << 20,
        event_bytes: 1 << 20,
    };
    let mut anchor_work = AnchorRecoveryWork {
        // The group also replays three originals twice after the three resume reads.
        metadata_ops: batches * 1000
            + u64::from(grouped || with_expired) * 4 * tls_scan_metadata(1),
        // Recover once, scan direct, HTTP and TLS resume, read 40 and 41, then retry 42 twice.
        // Replay three more exact originals through the TLS listener.
        frames: (11 * paid_tick).max(32),
        bytes: batches * (16 << 20),
    };
    let page_dir = dir.join("pages");
    let store = if commit {
        IncrementalPageStore::create(&page_dir, memory.clone(), PageCompression::Raw)
    } else {
        IncrementalPageStore::open(
            &page_dir,
            memory.clone(),
            PageCompression::Raw,
            MemoryClass::Ordinary,
        )
    }
    .unwrap();
    let allowance = || PageIoBudget {
        reads_remaining: batches * 1000,
        read_bytes_remaining: batches * (16 << 20),
        writes_remaining: batches * 1000,
        write_bytes_remaining: batches * (16 << 20),
    };
    // Each child projects genesis, registration and the paid action. One
    // projection emits 256 sparse branches, a leaf and two value pages.
    // Publishing a full 256-page batch alone verifies two packs (frames
    // and recipes), each with a header, payload/index reads and an EOF
    // probe: 2 * (2 * 256 + 2) reads, before the final small batch.
    // Reopen validates the retained recipe and frame of each existing page.
    // Budget the bounded pack lookups as well as new pack publication.
    let publication_io = PageIoBudget {
        reads_remaining: projections * (24 * PAGES_PER_PROJECTION + 32),
        writes_remaining: projections * (3 * PAGES_PER_PROJECTION + 32),
        ..allowance()
    };
    let pages = GameplayPages::new(Arc::new(store), allowance(), publication_io).unwrap();
    // The fence initializes only in an empty coordination root. Fixture
    // snapshots, pages and process markers stay outside that root.
    let writer_directory = dir.join(WRITER_DIRECTORY);
    let lock = LocalFlockSequencer::acquire(&writer_directory).unwrap();
    let wal = writer_directory.join("wal");
    if authority {
        use SessionAuthorityOriginal::{Register, Revoke};
        let mut host = if commit {
            PaidGameplayHost::create(&wal, &lock, world, pages, &mut ctx).unwrap()
        } else {
            PaidGameplayHost::recover(
                &wal,
                &lock,
                world,
                pages,
                &mut anchor_work,
                limits,
                &mut ctx,
            )
            .unwrap()
        };
        let master = SigningKey::from_bytes(&[72; 32]);
        let registration = certificate.encode();
        let mut revoke = SessionRevocation {
            world_id,
            actor_id: certificate.actor_id,
            revoked_epoch: 0,
            revocation_nonce: 1,
            signature: [0; 64],
        };
        revoke.sign(&master).unwrap();
        let revoked = revoke.encode();
        let proof = dir.join("authority-receipts");
        if commit {
            let stranger = SigningKey::from_bytes(&[93; 32]);
            let mut foreign = certificate.clone();
            foreign.actor_id = stranger.verifying_key().to_bytes();
            foreign.sign(&stranger).unwrap();
            assert!(matches!(
                host.apply_session(
                    Register(&foreign.encode()),
                    &mut anchor_work,
                    limits,
                    &mut ctx
                ),
                Err(HostAdmissionError::Unauthorized(_))
            ));
            assert_eq!(host.owner.writer.last_tick(), 0);
            let registered = host
                .apply_session(Register(&registration), &mut anchor_work, limits, &mut ctx)
                .unwrap();
            let mut forged = revoked;
            forged[127] ^= 1;
            assert!(matches!(
                host.apply_session(Revoke(&forged), &mut anchor_work, limits, &mut ctx),
                Err(HostAdmissionError::Unauthorized(_))
            ));
            assert_eq!(host.owner.writer.last_tick(), 1);
            let scope = VerifiedAssetScope::create_new(
                LocalCasStore::new(dir.join("cas")),
                &memory,
                world_id,
            )
            .unwrap();
            let paid = host
                .submit(
                    &request.encode().unwrap(),
                    &scope,
                    &mut anchor_work,
                    limits,
                    &mut ctx,
                )
                .unwrap();
            assert_eq!(paid.commit_tick.get(), 2);
            fs::write(dir.join("paid-hash"), paid.receipt_hash).unwrap();
            let game_only = host
                .qualified_authority(world_id, certificate.actor_id, &mut ctx)
                .unwrap()
                .1
                .unwrap();
            assert!(matches!(
                host.resume_verified(world_id, certificate.actor_id, &game_only, 0, &mut ctx),
                Err(HostAdmissionError::Unauthorized(_))
            ));
            let removed = host
                .apply_session(Revoke(&revoked), &mut anchor_work, limits, &mut ctx)
                .unwrap();
            assert_eq!(registered.commit_tick.get(), 1);
            assert_eq!(removed.commit_tick.get(), 3);
            assert_eq!(removed.session_epoch, 1);
            fs::write(proof, serde_cbor::to_vec(&[registered, removed]).unwrap()).unwrap();
            return;
        }
        let actor = certificate.actor_id;
        let row = host
            .qualified_authority(world_id, actor, &mut ctx)
            .unwrap()
            .1
            .unwrap();
        assert_eq!(row.current_tick, 3);
        assert!(matches!(
            host.resume_verified(world_id, actor, &row, 0, &mut ctx),
            Err(HostAdmissionError::Unauthorized(_))
        ));
        assert!(!row.active);
        assert_eq!(row.next_registration_epoch, Some(1));
        assert_eq!(row.next_revocation_nonce, Some(2));
        let mut successor = certificate.clone();
        successor.session_epoch = 1;
        successor.session_pubkey = SigningKey::from_bytes(&[91; 32]).verifying_key().to_bytes();
        successor.allowed_scope_mask |= oasis7_proto::orthogonal_intent::SCOPE_PROJECTION_READ;
        successor.sign(&master).unwrap();
        let installed = host
            .apply_session(
                Register(&successor.encode()),
                &mut anchor_work,
                limits,
                &mut ctx,
            )
            .unwrap();
        assert_eq!(installed.commit_tick.get(), 4);
        let before = wal_bytes(&wal);
        let digest = ctx.root_digest(&host.roots).unwrap();
        let receipts: [AuthorityOperation; 2] =
            serde_cbor::from_slice(&fs::read(proof).unwrap()).unwrap();
        revoke.revoked_epoch = 1;
        revoke.sign(&master).unwrap();
        assert!(matches!(
            host.apply_session(Revoke(&revoke.encode()), &mut anchor_work, limits, &mut ctx),
            Err(HostAdmissionError::Invalid(_))
        ));
        for (query, expected) in [
            (Register(&registration), &receipts[0]),
            (Revoke(&revoked), &receipts[1]),
        ] {
            let actual = host
                .apply_session(query, &mut anchor_work, limits, &mut ctx)
                .unwrap();
            assert_eq!(&actual, expected);
        }
        assert_eq!(host.owner.writer.last_tick(), 4);
        assert_eq!(host.owner.watermarks.binding.tick, 4);
        assert_eq!(host.owner.watermarks.slots().len(), 1);
        assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
        assert_eq!(wal_bytes(&wal), before);
        let active = host
            .qualified_authority(world_id, actor, &mut ctx)
            .unwrap()
            .1
            .unwrap();
        assert!(active.active);
        assert_eq!(active.session_pubkey, successor.session_pubkey);
        let mut stale = active;
        stale.session_pubkey = certificate.session_pubkey;
        let mut mismatched = active;
        mismatched.certificate_digest[0] ^= 1;
        let mut other_world = world_id;
        other_world[0] ^= 1;
        for (id, key, auth, epoch) in [
            (other_world, actor, active, 0),
            (world_id, [0; 32], active, 0),
            (world_id, actor, stale, 0),
            (world_id, actor, mismatched, 0),
            (world_id, actor, active, 2),
        ] {
            assert!(matches!(
                host.resume_verified(id, key, &auth, epoch, &mut ctx),
                Err(HostAdmissionError::Unauthorized(_))
            ));
        }
        assert_eq!(
            host.resume_verified(world_id, actor, &active, 1, &mut ctx)
                .unwrap()
                .slot,
            None
        );
        let original = host
            .resume_verified(world_id, actor, &active, 0, &mut ctx)
            .unwrap();
        assert_eq!(original.current_tick, 4);
        let slot = original.slot.unwrap();
        assert_eq!(slot.last_seq, 1);
        assert_eq!(slot.session_epoch, 0);
        assert_eq!(slot.outcome_code, 0);
        assert_eq!(
            slot.receipt_hash.as_slice(),
            fs::read(dir.join("paid-hash")).unwrap()
        );
        let mut query = oasis7_client_api::orthogonal_control::ResumeRequest {
            world_wire_id: world_id,
            actor_pubkey: actor,
            session_epoch: 0,
            nonce: 1u64.into(),
            requested_session_epoch: 0,
        };
        assert!(matches!(
            host.resume_records(&query, &active, &mut anchor_work, limits, &mut ctx),
            Err(HostAdmissionError::Unauthorized(_))
        ));
        query.session_epoch = active.active_session_epoch;
        let (height, retained) = host
            .resume_records(&query, &active, &mut anchor_work, limits, &mut ctx)
            .unwrap();
        assert_eq!(height, 4);
        assert_eq!(retained.last_committed_seq.unwrap().get(), 1);
        let close = retained.closed_epoch.as_ref().unwrap();
        assert_eq!(
            close.registration_digest,
            *blake3::hash(&registration).as_bytes()
        );
        assert_eq!(close.original_digest, *blake3::hash(&revoked).as_bytes());
        assert_eq!(close.receipt, receipts[1]);
        assert_eq!(
            close.cause,
            oasis7_client_api::orthogonal_response::EpochClosure::Revoked { nonce: 1.into() }
        );
        let [record] = retained.records.as_slice() else {
            panic!("one paid intent before rekey")
        };
        assert_eq!(record.actor_pubkey, actor);
        assert_eq!(record.session_epoch, 0);
        assert_eq!(record.client_seq.get(), 1);
        assert_eq!(record.commit_tick.get(), 2);
        assert_eq!(record.receipt_hash, slot.receipt_hash);
        assert_eq!(
            record.original_intent_digest,
            *blake3::hash(&request.encode().unwrap()).as_bytes()
        );
        drop(retained);
        query.requested_session_epoch = 1;
        let (_, empty) = host
            .resume_records(&query, &active, &mut anchor_work, limits, &mut ctx)
            .unwrap();
        assert!(empty.closed_epoch.is_none());
        assert_eq!(empty.last_committed_seq, None);
        assert!(empty.records.is_empty());
        drop(empty);
        assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
        assert_eq!(wal_bytes(&wal), before);
        return;
    }
    let cas = LocalCasStore::new(dir.join("cas"));
    let request_path = dir.join("signed-intent");
    let initial_electricity = world
        .agent_resource_balance(BUILDER, ResourceKind::Electricity)
        .unwrap();
    let ledger = MaterialLedgerId::agent(BUILDER);
    let initial_material = [
        "structural_frame",
        "heat_coil",
        "refractory_brick",
        "iron_ingot",
        "copper_wire",
    ]
    .into_iter()
    .map(|kind| (kind, world.ledger_material_balance(&ledger, kind)))
    .collect();
    if commit {
        let mut host = PaidGameplayHost::create(&wal, &lock, world, pages, &mut ctx).unwrap();
        let scope = VerifiedAssetScope::create_new(cas.clone(), &memory, world_id).unwrap();
        host.apply_session(
            SessionAuthorityOriginal::Register(&certificate.encode()),
            &mut anchor_work,
            limits,
            &mut ctx,
        )
        .unwrap();
        #[cfg(target_os = "linux")]
        if matches!(mode, "tls-commit" | "tls-window") {
            drop(scope);
            tls_crash::serve(
                dir,
                &mut host,
                true,
                with_expired,
                &mut anchor_work,
                limits,
                &mut ctx,
            );
            panic!("first TLS response escaped the crash window");
        }
        if let Some(group) = group {
            let wires = group.each_ref().map(Vec::as_slice);
            fs::write(&request_path, serde_cbor::to_vec(&group).unwrap()).unwrap();
            let before = host.world.as_ref().unwrap().state().time;
            let receipts = host
                .submit_factory_group(&wires, &scope, limits, &mut ctx, |pending, ctx| {
                    if mode == "group-sync" {
                        assert_eq!(pending.world().state().time, before + 1);
                        assert_each_build_paid_once(
                            pending.world(),
                            &initial_material,
                            initial_electricity,
                            &request,
                        );
                        fs::write(
                            dir.join("original-receipt"),
                            ctx.canonical_bytes(pending.receipts(), 8192)
                                .unwrap()
                                .as_slice(),
                        )
                        .unwrap();
                        wait_for_kill(dir);
                    }
                })
                .unwrap();
            assert_eq!(host.owner.writer.last_tick(), COMMIT);
            assert_eq!(host.owner.watermarks.binding.tick, COMMIT);
            assert_eq!(host.owner.watermarks.slots()[0].last_seq, 3);
            assert_eq!(host.world.as_ref().unwrap().state().time, before + 1);
            assert_eq!(receipts.len(), 3);
            for (index, receipt) in receipts.iter().enumerate() {
                assert_eq!(receipt.client_seq.get(), index as u64 + 1);
                assert_eq!(receipt.commit_tick.get(), COMMIT);
                assert_eq!(receipt.outcome_code, u16::from(index == 1));
                assert_eq!(
                    receipt.original_intent_digest,
                    *blake3::hash(wires[index]).as_bytes()
                );
            }
            assert_each_build_paid_once(
                host.world.as_deref().unwrap(),
                &initial_material,
                initial_electricity,
                &request,
            );
            fs::write(
                dir.join("original-receipt"),
                ctx.canonical_bytes(&*receipts, 8192).unwrap().as_slice(),
            )
            .unwrap();
            wait_for_kill(dir);
        }
        if let Some(wire) = &expired_wire {
            let session = SigningKey::from_bytes(&[90; 32]);
            let mut prefix = request.clone();
            prefix.action.action_id = ACTION_BUILD_SMELTER_MK1.into();
            for seq in 1..=40 {
                prefix.client_seq = seq;
                prefix.max_tick_expiry = if seq == 40 { 41 } else { seq };
                prefix.sign(&session).unwrap();
                let bytes = prefix.encode().unwrap();
                let receipt = host
                    .submit(&bytes, &scope, &mut anchor_work, limits, &mut ctx)
                    .unwrap();
                assert_eq!(receipt.client_seq.get(), seq);
                assert_eq!(receipt.commit_tick.get(), seq + 1);
                assert_eq!(receipt.outcome_code, u16::from(seq != 40));
                assert_eq!(host.owner.watermarks.slots()[0].last_seq, seq);
                if seq == 40 {
                    assert_each_build_paid_once(
                        host.world.as_deref().unwrap(),
                        &initial_material,
                        initial_electricity,
                        &prefix,
                    );
                    fs::write(dir.join("signed-40"), &bytes).unwrap();
                    fs::write(
                        dir.join("receipt-40"),
                        ctx.canonical_bytes(&receipt, 2048).unwrap().as_slice(),
                    )
                    .unwrap();
                }
            }
            // Exercise ordered admission at the real signed watermark before
            // committing 41 and 42 separately in this crash fixture.
            {
                use PrefixAdmissionError::{Admission, History, Pending};
                let next = request.encode().unwrap();
                let prior = fs::read(dir.join("signed-40")).unwrap();
                let mut changed = request.clone();
                changed.client_seq = 41;
                changed.sign(&session).unwrap();
                let changed = changed.encode().unwrap();
                let mut forged = next.clone();
                *forged.last_mut().unwrap() ^= 1;
                let before = wal_bytes(&wal);
                let baseline = memory.used();
                assert!(matches!(
                    host.admit_ordered_wires(&[&prior], &scope, &mut ctx),
                    Err(History(0))
                ));
                assert!(matches!(
                    host.admit_ordered_wires(&[wire, &next, wire], &scope, &mut ctx),
                    Err(Pending(2))
                ));
                assert!(matches!(
                    host.admit_ordered_wires(&[wire, &next, &changed], &scope, &mut ctx),
                    Err(Admission(HostAdmissionError::Invalid(
                        "different signed Stage S1 original for pending sequence"
                    )))
                ));
                assert!(matches!(
                    host.admit_ordered_wires(&[wire, &forged], &scope, &mut ctx),
                    Err(Admission(HostAdmissionError::Unauthorized(_)))
                ));
                let admitted = host
                    .admit_ordered_wires(&[wire, &next], &scope, &mut ctx)
                    .unwrap()
                    .into_inputs();
                assert_eq!(admitted.commit_tick, 42);
                assert_eq!(admitted.ordered.len(), 2);
                assert!(admitted.ordered[0].fresh_blob_refs().is_none());
                assert_eq!(admitted.ordered[1].original().signed_bytes, next);
                assert!(admitted.lease.is_some());
                assert_eq!(admitted.authorized_refs.iter().count(), 0);
                drop(admitted);
                assert_eq!(memory.used(), baseline);
                assert_eq!(host.owner.writer.last_tick(), 41);
                assert_eq!(host.owner.watermarks.slots()[0].last_seq, 40);
                assert_eq!(wal_bytes(&wal), before);
            }
            fs::write(dir.join("signed-41"), wire).unwrap();
            let before = host
                .world
                .as_ref()
                .unwrap()
                .commitment_envelope_v2()
                .unwrap();
            let receipt = host
                .submit(wire, &scope, &mut anchor_work, limits, &mut ctx)
                .unwrap();
            assert_eq!(receipt.commit_tick.get(), 42);
            assert_eq!(receipt.outcome_code, 1);
            assert_eq!(
                receipt.original_intent_digest,
                *blake3::hash(wire).as_bytes()
            );
            assert_eq!(host.owner.watermarks.binding.tick, 42);
            assert_eq!(host.owner.watermarks.slots()[0].last_seq, 41);
            assert_eq!(
                before,
                host.world
                    .as_ref()
                    .unwrap()
                    .commitment_envelope_v2()
                    .unwrap()
            );
            fs::write(
                dir.join("expired-receipt"),
                ctx.canonical_bytes(&receipt, 2048).unwrap().as_slice(),
            )
            .unwrap();
        }
        const BLUEPRINT: &[u8] = b"unconsumed starter factory blueprint";
        if mode == "pruned" {
            use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef};
            let item = BlobRef {
                cid: *blake3::hash(BLUEPRINT).as_bytes(),
                byte_len: BLUEPRINT.len() as u32,
                kind: BlobKind::Blueprint,
            };
            request.blob_refs.push(item).unwrap();
            request.sign(&SigningKey::from_bytes(&[90; 32])).unwrap();
            let bytes = request.encode().unwrap();
            // A fresh original needs a real input lease even if its factory
            // does not consume any of the referenced bytes.
            assert!(
                host.submit(&bytes, &scope, &mut anchor_work, limits, &mut ctx)
                    .is_err()
            );
            assert_eq!(host.owner.writer.last_tick(), 1);
            // An actual lease for an empty set is not a lease for this
            // signed input, even on the correct world and memory pool.
            let empty = scope
                .lease_assets_for_world(&BlobRefList::default(), paid_tick, world_id, &memory)
                .unwrap();
            let action = build_runtime_action_from_gameplay_request(&request.action).unwrap();
            let registered = initial_world(false)
                .prepare_stage_s1_paid_session_registration(&certificate.encode(), 1)
                .unwrap()
                .install();
            let (verified, _) = {
                let parent = host
                    .owner
                    .qualify_intent_parent(WalFence::Local(&lock), &mut ctx)
                    .unwrap();
                oasis7_runtime::stage_s1::intent_wire::authenticate_gameplay_wire(
                    &registered,
                    &parent.append,
                    &bytes,
                    &mut ctx,
                )
                .unwrap()
            };
            assert!(matches!(
                registered.prepare_stage_s1_leased_gameplay(
                    &verified, &request.action.player_id,
                    action, paid_tick, Some(&empty),
                ),
                Err(oasis7_runtime::WorldError::DistributedValidationFailed { reason })
                    if reason == "factory input lease differs from signed references"
            ));
            drop(empty);
            assert_eq!(cas.put_bytes(BLUEPRINT).unwrap(), hex::encode(item.cid));
            assert!(
                scope
                    .begin_publication(0)
                    .unwrap()
                    .commit_existing(item.cid, item.byte_len)
                    .unwrap()
            );
        }
        let wire = request.encode().unwrap();
        fs::write(&request_path, &wire).unwrap();
        if mode != "commit" {
            // Exercise normal submission through installation before the caller
            // receives anything. The expected receipt is test evidence only.
            let receipt = host
                .submit(&wire, &scope, &mut anchor_work, limits, &mut ctx)
                .unwrap();
            assert_eq!(receipt.commit_tick.get(), paid_tick);
            assert_eq!(receipt.outcome_code, 0);
            assert_eq!(host.owner.writer.last_tick(), paid_tick);
            assert_eq!(
                host.owner.watermarks.slots()[0].last_seq,
                request.client_seq
            );
            assert_eq!(host.owner.watermarks.binding.tick, paid_tick);
            assert_each_build_paid_once(
                host.world.as_deref().unwrap(),
                &initial_material,
                initial_electricity,
                &request,
            );
            if mode == "pruned" {
                // Drive the CAS retention clock independently to the end of
                // the original TTL. No synthetic Host ticks or receipts.
                let cid = hex::encode(blake3::hash(BLUEPRINT).as_bytes());
                assert!(cas.has(&cid).unwrap());
                assert_eq!(cas.prune_orphan_blobs().unwrap(), 0);
                assert_eq!(scope.expire(601).unwrap(), 1);
                assert_eq!(cas.prune_orphan_blobs().unwrap(), BLUEPRINT.len() as u64);
                assert!(!cas.has(&cid).unwrap());
            }
            fs::write(
                dir.join("original-receipt"),
                ctx.canonical_bytes(&receipt, 2048).unwrap().as_slice(),
            )
            .unwrap();
            wait_for_kill(dir);
        }
        host.submit_with_durability_probe(
            PaidSubmission::Local(&wire, &scope),
            &mut anchor_work,
            limits,
            &mut ctx,
            |durable, ctx| {
                assert_eq!(durable.receipt.outcome_code, 0);
                assert_eq!(durable.receipt.commit_tick.get(), paid_tick);
                assert_each_build_paid_once(
                    durable.pending.world(),
                    &initial_material,
                    initial_electricity,
                    &request,
                );
                fs::write(
                    dir.join("original-receipt"),
                    ctx.canonical_bytes(&durable.receipt, 2048)
                        .unwrap()
                        .as_slice(),
                )
                .unwrap();
                std::hint::black_box(durable);
                wait_for_kill(dir);
            },
        )
        .unwrap();
        panic!("first request must reach the newly durable crash probe");
    } else {
        let recovered = PaidGameplayHost::recover(
            &wal,
            &lock,
            world,
            pages,
            &mut anchor_work,
            limits,
            &mut ctx,
        );
        if mode == "reject-group-tail" {
            let Err(HostAdmissionError::Persistence(error)) = recovered else {
                panic!("damaged committed group must fail recovery")
            };
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert_eq!(error.to_string(), "CorruptCommittedTailFrame");
            return;
        }
        let mut host = recovered.unwrap();
        assert_eq!(host.owner.writer.last_tick(), paid_tick);
        assert_eq!(
            host.owner.watermarks.slots()[0].last_seq,
            request.client_seq
        );
        assert_each_build_paid_once(
            host.world.as_deref().unwrap(),
            &initial_material,
            initial_electricity,
            &request,
        );
        let digest = ctx.root_digest(&host.roots).unwrap();
        #[cfg(target_os = "linux")]
        if matches!(
            mode,
            "tls-recover" | "tls-window-recover" | "recover-group-tls"
        ) {
            tls_crash::serve(
                dir,
                &mut host,
                false,
                with_expired || grouped,
                &mut anchor_work,
                limits,
                &mut ctx,
            );
            assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
            assert_each_build_paid_once(
                host.world.as_deref().unwrap(),
                &initial_material,
                initial_electricity,
                &request,
            );
            return;
        }
        group_tail::check_resume_before_retry(
            dir,
            &mut host,
            &certificate,
            &mut anchor_work,
            limits,
            &mut ctx,
        );
        let scope = VerifiedAssetScope::recover(
            cas.clone(),
            &memory,
            world_id,
            Some(Recovery {
                checkpoint: RetentionCheckpoint {
                    commit_tick: paid_tick,
                    root_digest: digest,
                },
                references: std::iter::empty::<BlobDescriptor>(),
            }),
            paid_tick,
        )
        .unwrap();
        assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
        if grouped {
            let mut bytes = Vec::new();
            std::io::stdin()
                .take((3 * MAX_INTENT_BYTES + 64) as u64)
                .read_to_end(&mut bytes)
                .unwrap();
            let originals: [Vec<u8>; 3] = serde_cbor::from_slice(&bytes).unwrap();
            for _ in 0..2 {
                let receipts = originals.each_ref().map(|wire| {
                    host.submit(wire, &scope, &mut anchor_work, limits, &mut ctx)
                        .unwrap()
                });
                let ack = ctx.canonical_bytes(&receipts, 8192).unwrap();
                assert_eq!(
                    ack.as_slice(),
                    fs::read(dir.join("original-receipt")).unwrap()
                );
                assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
                assert_each_build_paid_once(
                    host.world.as_deref().unwrap(),
                    &initial_material,
                    initial_electricity,
                    &request,
                );
                fs::write(dir.join("ack"), ack.as_slice()).unwrap();
            }
            return;
        }
        let mut wire = Vec::new();
        std::io::stdin()
            .take((MAX_INTENT_BYTES + 1) as u64)
            .read_to_end(&mut wire)
            .unwrap();
        assert!(wire.len() <= MAX_INTENT_BYTES);
        // A cached identity never bypasses original authentication. The
        // parent sends only bytes, without a side channel for session data.
        let mut bad_signature = wire.clone();
        *bad_signature.last_mut().unwrap() ^= 1;
        assert!(matches!(
            host.submit(&bad_signature, &scope, &mut anchor_work, limits, &mut ctx),
            Err(HostAdmissionError::Unauthorized(
                "current session signature/authority"
            ))
        ));
        assert!(matches!(
            host.submit(
                &wire[..wire.len() - 1],
                &scope,
                &mut anchor_work,
                limits,
                &mut ctx
            ),
            Err(HostAdmissionError::Invalid("signed intent wire binding"))
        ));
        assert_eq!(host.owner.writer.last_tick(), paid_tick);
        assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
        let original = IntentEnvelope::decode(&wire).unwrap();
        if with_expired {
            for (seq, expected) in [(40, "receipt-40"), (41, "expired-receipt")] {
                let bytes = fs::read(dir.join(format!("signed-{seq}"))).unwrap();
                let receipt = host
                    .submit(&bytes, &scope, &mut anchor_work, limits, &mut ctx)
                    .unwrap();
                assert_eq!(
                    ctx.canonical_bytes(&receipt, 2048).unwrap().as_slice(),
                    fs::read(dir.join(expected)).unwrap()
                );
                assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
                assert_eq!(receipt.client_seq.get(), seq);
                assert_eq!(host.owner.watermarks.binding.tick, paid_tick);
                assert_eq!(host.owner.watermarks.slots()[0].last_seq, 42);
            }
        }
        if let Some(item) = original.blob_refs.iter().next() {
            assert!(!cas.has(&hex::encode(item.cid)).unwrap());
            let mut changed = original.clone();
            changed.max_tick_expiry += 1;
            changed.sign(&SigningKey::from_bytes(&[90; 32])).unwrap();
            let alternate = changed.encode().unwrap();
            assert!(matches!(
                host.submit(&alternate, &scope, &mut anchor_work, limits, &mut ctx),
                Err(HostAdmissionError::Invalid(
                    "different signed Stage S1 original for committed sequence"
                ))
            ));
            assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
        }
        let mut first_reply = None;
        for _ in 0..2 {
            let receipt = host
                .submit(&wire, &scope, &mut anchor_work, limits, &mut ctx)
                .unwrap();
            assert_eq!(
                receipt.original_intent_digest,
                *blake3::hash(&wire).as_bytes()
            );
            assert_eq!(host.owner.writer.last_tick(), paid_tick);
            assert_eq!(
                host.owner.watermarks.slots()[0].last_seq,
                request.client_seq
            );
            assert_eq!(host.owner.watermarks.binding.tick, paid_tick);
            assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
            assert_each_build_paid_once(
                host.world.as_deref().unwrap(),
                &initial_material,
                initial_electricity,
                &original,
            );
            let reply = ctx.canonical_bytes(&receipt, 2048).unwrap();
            let bytes = reply.as_slice().to_vec();
            if let Some(previous) = &first_reply {
                assert_eq!(previous, &bytes);
            } else {
                first_reply = Some(bytes);
            }
        }
        fs::write(dir.join("ack"), first_reply.unwrap()).unwrap();
    }
}

fn initial_world(with_prior_settlement: bool) -> Box<World> {
    let (mut world, _) = bootstrap_formal_release_runtime_world().unwrap();
    if with_prior_settlement {
        // This fixture covers recovery after a past starter settlement.
        // It does not test earning the industrial milestone from genesis.
        let mut state = world.snapshot().state;
        state.industry_progress.starter_industrial_milestone =
            Some(oasis7_runtime::StarterIndustrialMilestoneV1 {
                settlement_summary: None,
                committed_recipe_origin: None,
                profile_id: oasis7_runtime::STARTER_INDUSTRIAL_PROFILE_ID.into(),
                profile_revision: oasis7_runtime::STARTER_INDUSTRIAL_PROFILE_REVISION,
                factory_id: oasis7_runtime::STARTER_SMELTER_FACTORY_ID.into(),
                recipe_id: oasis7_runtime::STARTER_SMELTER_RECIPE_ID.into(),
                output_ledger: MaterialLedgerId::site("site-smelter"),
                settlement_job_id: 1,
                settled_at: 0,
            });
        // Start a new fixture before sealing its first Tick. Editing a
        // committed snapshot would invalidate its existing consensus root.
        world = oasis7_runtime_host::world::new_with_state(state)
            .with_release_security_policy(world.release_security_policy().clone());
        assert!(
            world
                .state()
                .starter_industrial_feasibility()
                .disabled_reason()
                .is_none()
        );
    }
    let master = SigningKey::from_bytes(&[72; 32]);
    world.submit_action(Action::ClaimStarterOc {
        agent_id: BUILDER.into(),
        player_id: PLAYER.into(),
        public_key: Some(hex::encode(master.verifying_key().to_bytes())),
    });
    world.step().unwrap();
    world
        .install_capability_agent_identity(BUILDER, PLAYER, 1)
        .unwrap();
    world
        .bind_cognition_runtime(WORLD, "main", 0, None, "pending", 0)
        .unwrap();
    let genesis = hex::encode([7; 32]);
    let snapshot = world.snapshot_with_chain_resource_context(
        ChainResourceDerivationContext {
            world_id: WORLD,
            chain_id: "paid-smelter-chain",
            genesis_ref: Some(&genesis),
            created_at_height: 0,
            manifest_height: 0,
            commit_block_hash: None,
            tick: world.state().time,
        },
        hex::encode([8; 32]),
        hex::encode([9; 32]),
    );
    Box::new(oasis7_runtime_host::world::from_snapshot(snapshot, world.journal().clone()).unwrap())
}

use group_tail::assert_each_build_paid_once;
#[path = "stage_s1_paid_group_tail_tests.rs"]
mod group_tail;

#[cfg(target_os = "linux")]
#[path = "stage_s1_paid_tls_crash_tests.rs"]
mod tls_crash;

#[path = "stage_s1_factory_runtime_crash_tests.rs"]
pub(super) mod indexed;
