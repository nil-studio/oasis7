//! Real paged Runtime, independent physical page sessions and a killed writer.
use super::*;
use crate::stage_s1_intent_classification::factory_runtime::{FactoryHost, FactoryPages};
use oasis7_formal_protocol::incremental_execution::TransactionLimits;
use oasis7_runtime::stage_s1_batch::FactoryProfile;
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};

const MODE: &str = "OASIS7_INDEXED_FACTORY_CHILD";
const MAX: usize = 8 << 20;

#[test]
fn indexed_group_survives_sigkill_before_host_reply() {
    exercise_indexed(
        "indexed_group_survives_sigkill_before_host_reply",
        false,
        false,
    );
}

#[cfg(target_os = "linux")]
#[test]
fn indexed_group_retries_over_tls_after_sigkill() {
    exercise_indexed("indexed_group_retries_over_tls_after_sigkill", true, false);
}

#[cfg(target_os = "linux")]
#[test]
fn indexed_archive_replays_signed_history_after_sigkill_and_three_checkpoints() {
    exercise_indexed(
        "indexed_archive_replays_signed_history_after_sigkill_and_three_checkpoints",
        true,
        true,
    );
}

#[cfg(target_os = "linux")]
#[test]
fn indexed_archive_requires_the_previous_namespace_before_advancing() {
    let dir =
        CaseDirectory(std::env::temp_dir().join(format!("o7-archive-pin-{}", std::process::id())));
    fs::create_dir(&dir.0).unwrap();
    run(&dir.0, ChildMode::Commit, false, true);
}

fn exercise_indexed(name: &str, tls: bool, archive: bool) {
    if let Some(mode) = std::env::var_os(MODE) {
        return run(
            &PathBuf::from(std::env::var_os(DIRECTORY).unwrap()),
            match mode.to_str() {
                Some("commit") => ChildMode::Commit,
                Some("recover") => ChildMode::Recover,
                Some("reopen-mixed") => ChildMode::ReopenMixed,
                Some("checkpoint") => ChildMode::Checkpoint,
                Some("reject") => ChildMode::Reject,
                Some("retry") => ChildMode::Retry,
                _ => panic!("unknown indexed factory child mode"),
            },
            tls,
            archive,
        );
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let directory = format!("o7-indexed-{}-{nonce}", std::process::id());
    let dir = CaseDirectory(std::env::temp_dir().join(directory));
    fs::create_dir(&dir.0).unwrap();
    let test = format!("{}::{name}", module_path!().split_once("::").unwrap().1);
    let spawn = |mode: &str| {
        KillOnDrop(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &test, "--nocapture"])
                .env(MODE, mode)
                .env(DIRECTORY, &dir.0)
                .spawn()
                .unwrap(),
        )
    };
    #[cfg(target_os = "linux")]
    if tls {
        tls_crash::exercise_paged(&dir.0, spawn);
        let wal = dir.0.join(WRITER_DIRECTORY).join("wal");
        if archive {
            // The signed tail was recovered from cold history and then
            // extended on the new writer. Seal the three live frames too.
            assert!(!wal.join("wal_00000000000000000001.seg").exists());
            assert!(!wal.join("wal_00000000000000000002.seg").exists());
            assert!(wal.join("wal_00000000000000000003.seg").is_file());
            let latest = wal.parent().unwrap().join("LATEST_CHECKPOINT");
            let old_head = fs::read(&latest).unwrap();
            let raw = fs::read(wal.join("wal_00000000000000000003.seg")).unwrap();
            let mut checkpoint = spawn("checkpoint");
            assert!(checkpoint.0.wait().unwrap().success());
            assert!(!wal.join("wal_00000000000000000003.seg").exists());
            assert!(wal.join("wal_00000000000000000004.seg").is_file());
            // Recreate a kill between the two projection renames.
            // The previous committed inventory must drive the exact retry.
            let finished = wal_bytes(&wal);
            fs::write(&latest, old_head).unwrap();
            fs::write(wal.join("wal_00000000000000000003.seg"), raw).unwrap();
            fs::copy(dir.0.join("sealed-inventory"), wal.join("INVENTORY")).unwrap();
            let mut retry = spawn("retry");
            assert!(retry.0.wait().unwrap().success());
            assert_eq!(wal_bytes(&wal), finished);
        }
        let before = wal_bytes(&wal);
        let (recovered_pid, _) = mixed_checkpoint(&dir.0);
        let first_pid =
            u32::from_le_bytes(fs::read(dir.0.join("durable")).unwrap().try_into().unwrap());
        let mut reopened = spawn("reopen-mixed");
        assert_ne!(reopened.0.id(), first_pid);
        assert_ne!(reopened.0.id(), recovered_pid);
        let deadline = Instant::now() + Duration::from_secs(90);
        let status = loop {
            if let Some(status) = reopened.0.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "five-frame recovery timed out");
            thread::sleep(Duration::from_millis(25));
        };
        assert!(status.success(), "five-frame recovery exited with {status}");
        assert_eq!(
            before,
            wal_bytes(&wal),
            "read-only recovery changed the WAL"
        );
        if archive {
            // A pinned namespace cannot stand in for missing originals,
            // and a valid WAL cannot hide a missing checkpoint.
            let parent = wal.parent().unwrap();
            let head = fs::read(parent.join("ARCHIVE_HEAD")).unwrap();
            let pins = parent.join("archive/pin_scopes/archive");
            for path in [
                pins.join("namespace-5.json"),
                pins.join(format!(
                    "{}.json",
                    fs::read_to_string(dir.0.join("first-cold-cid")).unwrap()
                )),
                pins.join(format!("{}.json", hex::encode(&head[52..84]))),
                parent.join("LATEST_CHECKPOINT"),
            ] {
                let hidden = parent.join("unavailable");
                fs::rename(&path, &hidden).unwrap();
                let mut rejected = spawn("reject");
                assert!(rejected.0.wait().unwrap().success());
                assert_eq!(before, wal_bytes(&wal));
                if path.ends_with("LATEST_CHECKPOINT") {
                    // A rejected trial must not have repaired an unrelated
                    // torn active tail before discovering the missing head.
                    use std::io::Write;
                    let tail = wal.join("wal_00000000000000000004.seg");
                    let original = fs::read(&tail).unwrap();
                    fs::OpenOptions::new()
                        .append(true)
                        .open(&tail)
                        .unwrap()
                        .write_all(&[0])
                        .unwrap();
                    let torn = wal_bytes(&wal);
                    let mut rejected = spawn("reject");
                    assert!(rejected.0.wait().unwrap().success());
                    assert_eq!(wal_bytes(&wal), torn);
                    fs::write(tail, original).unwrap();
                }
                fs::rename(hidden, path).unwrap();
            }
        }
        return;
    }
    {
        let mut writer = spawn("commit");
        let deadline = Instant::now() + Duration::from_secs(90);
        while !dir.0.join("durable").exists() {
            assert!(
                writer.0.try_wait().unwrap().is_none(),
                "writer exited before durable cut"
            );
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(
            fs::read(dir.0.join("durable")).unwrap(),
            writer.0.id().to_le_bytes()
        );
        assert!(!dir.0.join("reply").exists());
        writer.0.kill().unwrap();
        assert_eq!(writer.0.wait().unwrap().signal(), Some(9));
        let wal = dir.0.join(WRITER_DIRECTORY).join("wal");
        let before = wal_bytes(&wal);
        assert!(!before.is_empty());
        let mut reader = spawn("recover");
        assert_ne!(reader.0.id(), writer.0.id());
        assert!(reader.0.wait().unwrap().success());
        assert_eq!(
            fs::read(dir.0.join("reply")).unwrap(),
            fs::read(dir.0.join("expected")).unwrap()
        );
        assert_eq!(before, wal_bytes(&wal));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChildMode {
    Commit,
    Recover,
    ReopenMixed,
    Checkpoint,
    Reject,
    Retry,
}

fn run(dir: &Path, mode: ChildMode, _tls: bool, archive: bool) {
    let commit = mode == ChildMode::Commit;
    let snapshot = dir.join("genesis");
    let journal = dir.join("journal");
    let world = if commit {
        let world = initial_world(true);
        serde_cbor::to_writer(fs::File::create(snapshot).unwrap(), &world.snapshot()).unwrap();
        serde_cbor::to_writer(fs::File::create(journal).unwrap(), world.journal()).unwrap();
        world
    } else {
        Box::new(
            oasis7_runtime_world_host::world::from_snapshot(
                serde_cbor::from_reader(fs::File::open(snapshot).unwrap()).unwrap(),
                serde_cbor::from_reader(fs::File::open(journal).unwrap()).unwrap(),
            )
            .unwrap(),
        )
    };
    let manifest = world.chain_resource_manifest();
    let id = world_wire_id(&manifest.world_id, manifest.genesis_ref.as_deref().unwrap());
    let (certificate, mut request) = group_tail::sign_original(id, true);
    let session = SigningKey::from_bytes(&[90; 32]);
    let mut prelude = request.clone();
    prelude.max_tick_expiry = 0;
    prelude.sign(&session).unwrap();
    let prelude = prelude.encode().unwrap();
    request.client_seq = 2;
    request.sign(&session).unwrap();
    let first = request.encode().unwrap();
    // The missing blueprint expires before the paid group at tick two.
    let mut expired = request.clone();
    expired.client_seq = 3;
    expired.max_tick_expiry = 1;
    expired
        .blob_refs
        .push(oasis7_proto::orthogonal_intent::BlobRef {
            cid: [7; 32],
            byte_len: 20,
            kind: oasis7_proto::orthogonal_intent::BlobKind::Blueprint,
        })
        .unwrap();
    expired.sign(&SigningKey::from_bytes(&[90; 32])).unwrap();
    request.client_seq = 4;
    request.action.action_id = ACTION_BUILD_ASSEMBLER_MK1.into();
    request.sign(&session).unwrap();
    let group = [first, expired.encode().unwrap(), request.encode().unwrap()];
    let wires = group.each_ref().map(Vec::as_slice);
    let initial = world.snapshot();
    let ledger = MaterialLedgerId::agent(BUILDER);
    let electricity = world
        .agent_resource_balance(BUILDER, ResourceKind::Electricity)
        .unwrap();
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let mut values = ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 256 << 20,
        write_bytes_remaining: 256 << 20,
    };
    let mut ctx = ControlPageContext::new(
        &memory,
        &mut values,
        CanonicalCborWorkV1 {
            visits_remaining: 100_000_000,
            bytes_remaining: 1 << 30,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        },
        1_000_000,
        no_stop,
    )
    .unwrap();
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
    // Include both the immutable trie and the physical pack recipe checks.
    let allowance = PageIoBudget {
        reads_remaining: 500_000,
        read_bytes_remaining: 1 << 30,
        writes_remaining: 100_000,
        write_bytes_remaining: 256 << 20,
    };
    let pages = FactoryPages {
        store: Arc::new(store),
        reads: allowance.clone(),
        writes: allowance,
    };
    let root = dir.join(WRITER_DIRECTORY);
    let lock = LocalFlockSequencer::acquire(&root).unwrap();
    let wal = root.join("wal");
    let cancelled = AtomicBool::new(false);
    let limits = StageS1OriginalLimits {
        payload_bytes: MAX,
        metadata_bytes: MAX,
        event_bytes: MAX,
    };
    let profile = || FactoryProfile {
        transaction: TransactionLimits {
            max_reads: 4096,
            max_writes: 1024,
            max_facts: 64,
            max_pending_node_bytes: 16 << 20,
        },
        original: limits,
        maximum_owned: MAX,
        executable: WorkerExecutableV1::FixturePath(Path::new("no-build-rule-module")),
        worker: WorkerLimitsV1 {
            address_space_bytes: MAX as u64,
            max_request_bytes: MAX as u64,
            max_output_bytes: MAX as u64,
            wall_time_ms: 1000,
        },
        cancelled: &cancelled,
    };
    let frame_budget = if archive {
        128
    } else {
        match mode {
            // Reopen, prove the retained assets from every original, then
            // answer a historical authority request.
            ChildMode::ReopenMixed => 8 + 5,
            _ if _tls => 32 + 18,
            _ => 32,
        }
    };
    let mut work = AnchorRecoveryWork {
        metadata_ops: if archive { 32_768 } else { 4096 },
        // The TLS tail may scan 4 + 4 + 5 + 5 more committed frames for
        // registration redelivery, resume, revocation redelivery, and the
        // historical registration read after revocation.
        frames: frame_budget,
        bytes: if archive { 256 << 20 } else { 32 << 20 },
    };
    if mode == ChildMode::Reject {
        assert!(
            FactoryHost::recover(&wal, &lock, world, pages, &mut work, profile, &mut ctx).is_err()
        );
        return;
    }
    let mut host = if commit {
        FactoryHost::create(&wal, &lock, world, pages, &mut ctx).unwrap()
    } else {
        let host =
            FactoryHost::recover(&wal, &lock, world, pages, &mut work, profile, &mut ctx).unwrap();
        #[cfg(target_os = "linux")]
        if mode == ChildMode::Retry {
            assert_eq!(
                host.owner
                    .writer
                    .archive_selection()
                    .unwrap()
                    .checkpoint_tick(),
                5
            );
            return;
        }
        assert_eq!(
            frame_budget - work.frames,
            if matches!(mode, ChildMode::ReopenMixed | ChildMode::Checkpoint) {
                5
            } else {
                2
            },
            "one recovery pass over the physical frames"
        );
        host
    };
    #[cfg(target_os = "linux")]
    if mode == ChildMode::Checkpoint {
        use oasis7_runtime::stage_s1::local_archive;
        let binding = host.owner.checkpoint_binding();
        let fence = host.reborrow_fence();
        host.owner
            .writer
            .seal_at_checkpoint(binding.tick, binding.ledger, &mut work, fence)
            .unwrap();
        fs::copy(wal.join("INVENTORY"), dir.join("sealed-inventory")).unwrap();
        host.checkpoint_local(&mut work, limits, &mut ctx).unwrap();
        let selected = host.owner.writer.archive_selection().unwrap();
        assert_eq!(selected.retired_up_to_index(), 3);
        assert_eq!(selected.checkpoint_tick(), 5);
        let store = local_archive::archive_store(&wal, false).unwrap();
        let manifest =
            local_archive::retained_manifest(&store, binding.scope, selected, &memory, &mut work)
                .unwrap();
        fs::write(
            dir.join("first-cold-cid"),
            hex::encode(manifest.segments()[0].bundle.cid),
        )
        .unwrap();
        return;
    }
    #[cfg(target_os = "linux")]
    if mode == ChildMode::ReopenMixed {
        assert!(_tls);
        let actual = verify_tls_authority_wal(
            dir,
            &mut host,
            &certificate,
            initial.state.time + 2,
            limits,
            &mut ctx,
        );
        let (previous, expected) = mixed_checkpoint(dir);
        assert_ne!(std::process::id(), previous);
        assert_eq!(actual.root, expected.root);
        assert_eq!(actual.ledger, expected.ledger);
        assert_eq!(actual.view, expected.view);
        assert_eq!(actual.receipts, expected.receipts);
        assert!(
            actual.snapshot == expected.snapshot,
            "terminal snapshot changed after replay"
        );
        tls_crash::gateway::verify_reopened(
            dir,
            &mut host,
            &profile,
            &certificate,
            expected.root,
            &mut work,
            &mut ctx,
        );
        return;
    }
    let inspect = |host: &FactoryHost<'_>, ctx: &mut ControlPageContext<'_, _>| {
        let view = host.runtime.snapshot(ctx, MAX).unwrap();
        let state = &view.state;
        assert_eq!(host.runtime.roots().height, 2);
        assert_eq!(state.time, initial.state.time + 2);
        assert_eq!(
            state.agents[BUILDER]
                .state
                .resources
                .get(ResourceKind::Electricity),
            electricity - 20
        );
        let mut remaining = initial.state.material_ledgers[&ledger].clone();
        let mut spend = 20;
        let mut sites = Vec::new();
        for job in state.pending_factory_builds.values() {
            sites.push(job.site_id.as_str());
            for stack in &job.spec.build_cost {
                *remaining.get_mut(&stack.kind).unwrap() -= stack.amount;
                spend += stack.amount;
            }
        }
        assert_eq!(sites, ["site-smelter", "site-assembler"]);
        for (kind, amount) in remaining {
            assert_eq!(
                state.material_ledgers[&ledger]
                    .get(&kind)
                    .copied()
                    .unwrap_or_default(),
                amount
            );
        }
        let row = view
            .capability_revocation_state
            .session_delegations
            .row(request.actor_id)
            .unwrap();
        assert_eq!(row.cumulative_quota_spend, spend as u64);
        (
            ctx.root_digest(host.runtime.roots()).unwrap(),
            serde_cbor::to_vec(&*view).unwrap(),
        )
    };
    if commit {
        let scope =
            VerifiedAssetScope::create_new(LocalCasStore::new(dir.join("cas")), &memory, id)
                .unwrap();
        #[cfg(target_os = "linux")]
        let genesis = _tls.then(|| writer_cut(&mut host, &mut ctx));
        let setup = host
            .commit(
                &[SessionAuthorityOriginal::Register(&certificate.encode())],
                &[&prelude],
                &scope,
                profile(),
                &mut ctx,
            )
            .unwrap();
        assert_eq!(setup[0].outcome_code, 1);
        #[cfg(target_os = "linux")]
        if archive {
            host.checkpoint_local(&mut work, limits, &mut ctx).unwrap();
        }
        #[cfg(target_os = "linux")]
        let first_cut = _tls.then(|| writer_cut(&mut host, &mut ctx));
        let receipts = host
            .commit(&[], &wires, &scope, profile(), &mut ctx)
            .unwrap();
        assert_eq!(receipts.len(), 3);
        assert_eq!(receipts[1].outcome_code, 1);
        for (i, r) in receipts.iter().enumerate() {
            assert_eq!(r.client_seq.get(), i as u64 + 2);
            assert_eq!(r.commit_tick.get(), 2);
        }
        #[cfg(target_os = "linux")]
        if archive && !_tls {
            let name = root.join("archive/pin_scopes/archive/namespace-0.json");
            let heads =
                || ["ARCHIVE_HEAD", "LATEST_CHECKPOINT"].map(|n| fs::read(root.join(n)).unwrap());
            let current = heads();
            let segment = wal.join("wal_00000000000000000002.seg");
            let raw = fs::read(&segment).unwrap();
            fs::rename(name, dir.join("missing-genesis")).unwrap();
            assert!(host.checkpoint_local(&mut work, limits, &mut ctx).is_err());
            assert!(host.owner.writer.is_poisoned());
            assert_eq!(heads(), current);
            assert_eq!(fs::read(segment).unwrap(), raw);
            return;
        }
        #[cfg(target_os = "linux")]
        if archive {
            host.checkpoint_local(&mut work, limits, &mut ctx).unwrap();
        }
        #[cfg(target_os = "linux")]
        if _tls {
            // Test observations only. Neither writer recovery nor Runtime
            // replay reads this file, even after the pre-reply crash.
            let prefix = [
                genesis.unwrap(),
                first_cut.unwrap(),
                writer_cut(&mut host, &mut ctx),
            ];
            fs::write(
                dir.join("live-prefix"),
                serde_cbor::to_vec(&prefix).unwrap(),
            )
            .unwrap();
            let originals: Vec<&[u8]> = std::iter::once(prelude.as_slice()).chain(wires).collect();
            let receipts: Vec<_> = setup.iter().chain(receipts.iter()).cloned().collect();
            fs::write(
                dir.join("originals"),
                serde_cbor::to_vec(&originals).unwrap(),
            )
            .unwrap();
            fs::write(dir.join("receipts"), serde_cbor::to_vec(&receipts).unwrap()).unwrap();
            let _ = inspect(&host, &mut ctx);
            drop(scope);
            tls_crash::serve_paged(dir, &mut host, &profile, true, &mut work, limits, &mut ctx);
            panic!("the TLS response did not reach the pre-ACK crash cut");
        }
        // Test oracle only. Neither the recovery nor classification path
        // reads this file. No client response has been published.
        fs::write(
            dir.join("expected"),
            serde_cbor::to_vec(&(&*receipts, inspect(&host, &mut ctx))).unwrap(),
        )
        .unwrap();
        wait_for_kill(dir);
    }
    let before = inspect(&host, &mut ctx);
    #[cfg(target_os = "linux")]
    if _tls {
        // Both the all-expired third frame and subsequent session writes keep this clock.
        let recovered_time = host.runtime.roots().simulation_tick;
        // Compare before the retry or any of the three clock-stable frames.
        assert_eq!(writer_cut(&mut host, &mut ctx), live_prefix(dir)[2]);
        tls_crash::serve_paged(dir, &mut host, &profile, false, &mut work, limits, &mut ctx);
        let evidence = verify_tls_authority_wal(
            dir,
            &mut host,
            &certificate,
            recovered_time,
            limits,
            &mut ctx,
        );
        fs::write(
            dir.join("view-wal"),
            serde_cbor::to_vec(&evidence.view).unwrap(),
        )
        .unwrap();
        fs::write(
            dir.join("authority-wal"),
            serde_cbor::to_vec(&evidence.receipts).unwrap(),
        )
        .unwrap();
        // The new process rebuilds from genesis and the real WAL before
        // opening this test oracle. Recovery itself never reads the file.
        fs::write(
            dir.join("mixed-expected"),
            serde_cbor::to_vec(&(std::process::id(), evidence)).unwrap(),
        )
        .unwrap();
        return;
    }
    for _ in 0..2 {
        let replies = wires.map(|wire| host.redeliver(wire, &mut work, limits, &mut ctx).unwrap());
        assert_eq!(before, inspect(&host, &mut ctx));
        fs::write(
            dir.join("reply"),
            serde_cbor::to_vec(&(replies, &before)).unwrap(),
        )
        .unwrap();
    }
    request.max_tick_expiry += 1;
    request.sign(&SigningKey::from_bytes(&[90; 32])).unwrap();
    assert!(
        host.redeliver(&request.encode().unwrap(), &mut work, limits, &mut ctx)
            .is_err()
    );
}

// #9410: only the physical side of the frame comparison. These observed
// positions cannot select a formal Frozen, execution version or worker.
#[cfg(target_os = "linux")]
#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(in super::super) struct WriterCut {
    scope: [u8; 32],
    world: [u8; 16],
    tick: u64,
    epoch: u64,
    ledger: [u8; 32],
    root: [u8; 32],
    clock: u64,
}

#[cfg(target_os = "linux")]
pub(in super::super) fn writer_cut<C: FnMut() -> bool>(
    host: &mut FactoryHost<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> WriterCut {
    let parent = host
        .owner
        .qualify_intent_parent(host.reborrow_fence(), ctx)
        .unwrap();
    let tip = parent.append.tip();
    let roots = host.runtime.roots();
    assert_eq!(roots.height, tip.tick());
    WriterCut {
        scope: tip.dedup_binding().scope.scope_digest(),
        world: tip.world(),
        tick: tip.tick(),
        epoch: tip.committed_epoch(),
        ledger: tip.ledger(),
        root: ctx.root_digest(roots).unwrap(),
        clock: roots.simulation_tick,
    }
}

#[cfg(target_os = "linux")]
fn live_prefix(dir: &Path) -> [WriterCut; 3] {
    serde_cbor::from_slice(&fs::read(dir.join("live-prefix")).unwrap()).unwrap()
}

#[cfg(target_os = "linux")]
#[derive(serde::Serialize, serde::Deserialize)]
struct MixedCheckpoint {
    root: [u8; 32],
    ledger: [u8; 32],
    snapshot: Vec<u8>,
    view: ([u8; 32], u64, i64, i64),
    receipts: Vec<oasis7_client_api::orthogonal_response::AuthorityOperation>,
}

#[cfg(target_os = "linux")]
fn mixed_checkpoint(dir: &Path) -> (u32, MixedCheckpoint) {
    serde_cbor::from_slice(&fs::read(dir.join("mixed-expected")).unwrap()).unwrap()
}

#[cfg(target_os = "linux")]
fn verify_tls_authority_wal<C: FnMut() -> bool>(
    dir: &Path,
    host: &mut FactoryHost<'_>,
    certificate: &SessionDelegationCert,
    recovered_time: u64,
    limits: StageS1OriginalLimits,
    ctx: &mut ControlPageContext<'_, C>,
) -> MixedCheckpoint {
    use oasis7_world_state::control_page_cbor::{
        StageS1OriginalExpectation, StageS1OriginalKind, StageS1OriginalReceipt,
    };

    let (successor, revocation) = tls_crash::successor_session(certificate);
    let registration = successor.encode();
    let revoked = revocation.encode();
    let memory = ctx.memory_budget().clone();
    let mut work = AnchorRecoveryWork {
        metadata_ops: 1024,
        frames: 8,
        bytes: 32 << 20,
    };
    let mut receipts = Vec::new();
    let mut view_root = None;
    let prefix = live_prefix(dir);
    let end = writer_cut(host, ctx);
    let live: Vec<WriterCut> =
        serde_cbor::from_slice(&fs::read(dir.join("live-requests")).unwrap()).unwrap();
    // One observation after each completed request in exercise_paged.
    // Eight historical requests, six at the expired intent, nine at
    // registration and six at revocation. Only the first request of
    // each new group appends, despite an unchanged simulation clock.
    assert_eq!(live.len(), 29);
    for (group, cut) in [
        (&live[..8], &prefix[2]),
        (&live[8..14], &live[8]),
        (&live[14..23], &live[14]),
        (&live[23..], &end),
    ] {
        for observed in group {
            assert_eq!(observed, cut, "retry, refusal or read changed the writer");
        }
    }
    let expired_original = fs::read(dir.join("expired-original")).unwrap();
    let originals: Vec<Vec<u8>> =
        serde_cbor::from_slice(&fs::read(dir.join("originals")).unwrap()).unwrap();
    assert_eq!(originals.len(), 4);
    assert_eq!(end.world, certificate.world_id);
    assert_eq!(end.tick, 5);
    assert_eq!(prefix[0].ledger, [0; 32]);
    for (index, cut) in prefix.iter().enumerate() {
        assert_eq!(cut.tick, index as u64);
        assert_eq!(cut.scope, end.scope);
        assert_eq!(cut.world, end.world);
    }
    let mut previous_root = prefix[0].root;
    let mut previous_ledger = prefix[0].ledger;
    let mut final_ledger = None;
    let mut height = 0;
    let expected_root = ctx.root_digest(host.runtime.roots()).unwrap();
    use oasis7_runtime::stage_s1::FactoryHistory;
    let fence = host.reborrow_fence();
    host.owner
        .writer
        .qualify_intent_append(host.reborrow_fence(), |_, _| Ok(()))
        .unwrap()
        .scan_factory_history(
            &memory,
            &mut work,
            fence,
            |frame, parent_ledger| {
                height += 1;
                assert_eq!(frame.tick, height);
                let original = ctx
                    .decode_stage_s1_original_record(
                        &frame.payload,
                        StageS1OriginalExpectation {
                            tick: frame.tick,
                            leader_epoch: frame.epoch,
                            parent_ledger,
                        },
                        limits,
                    )
                    .unwrap();
                let metadata = original.metadata();
                assert_eq!(parent_ledger, previous_ledger);
                assert_eq!(*blake3::hash(metadata.parent_roots).as_bytes(), previous_root);
                let next_root = *blake3::hash(metadata.next_roots).as_bytes();
                previous_root = next_root;
                previous_ledger = metadata.ledger;
                final_ledger = Some(metadata.ledger);
                let next = oasis7_formal_protocol::incremental_execution::RootSetV1::from_canonical_bytes(metadata.next_roots).unwrap();
                assert_eq!(next.height, frame.tick);
                assert_eq!(next.simulation_tick, recovered_time - u64::from(frame.tick == 1));
                // Each batch has one committed position, regardless of the
                // number of originals or the simulation clock.
                let observed = WriterCut {
                    scope: end.scope,
                    world: end.world,
                    tick: frame.tick,
                    epoch: frame.epoch,
                    ledger: metadata.ledger,
                    root: next_root,
                    clock: next.simulation_tick,
                };
                match frame.tick {
                    1 => {
                        assert_eq!(observed, prefix[1]);
                        assert_eq!(metadata.operations[0].original, certificate.encode());
                        assert_eq!(metadata.operations[1].original, originals[0]);
                    }
                    2 => {
                        assert_eq!(observed, prefix[2]);
                        assert!(metadata.operations.iter().map(|op| &op.original).eq(&originals[1..]));
                    }
                    3 => {
                        assert_eq!(observed, live[8]);
                        assert_eq!(metadata.operations[0].original, expired_original);
                    }
                    4 => assert_eq!(observed, live[14]),
                    5 => assert_eq!(observed, end),
                    _ => panic!("unexpected physical frame"),
                }
                let kinds = metadata.operations.iter().map(|op| (op.kind, op.sequence));
                match frame.tick {
                    1 => assert!(kinds.eq([(StageS1OriginalKind::Register, 0), (StageS1OriginalKind::Intent, 1)])),
                    2 => assert!(kinds.eq([2, 3, 4].map(|seq| (StageS1OriginalKind::Intent, seq)))),
                    3 => {
                        assert!(kinds.eq([(StageS1OriginalKind::Intent, 5)]));
                        let expired = &metadata.operations[0];
                        assert_eq!(expired.spend, 0);
                        assert!(matches!(&expired.receipt, StageS1OriginalReceipt::Intent(receipt) if receipt.outcome_code == 1));
                    }
                    _ => {}
                }
                if frame.tick >= 4 {
                    let [operation] = metadata.operations else {
                        panic!("one authority original")
                    };
                    let [event] = original.events() else {
                        panic!("one authority event")
                    };
                    assert_eq!(event.time, recovered_time);
                    assert!(metadata.tail.is_empty());
                    let receipt = match (&operation.receipt, frame.tick) {
                        (StageS1OriginalReceipt::Register(receipt), 4) => {
                            assert_eq!(operation.original, registration);
                            view_root = Some(next_root);
                            receipt
                        }
                        (StageS1OriginalReceipt::Revoke(receipt), 5) => {
                            assert_eq!(operation.original.as_slice(), revoked.as_slice());
                            assert_eq!(next_root, expected_root);
                            receipt
                        }
                        _ => panic!("authority WAL receipt"),
                    };
                    assert_eq!(
                        ctx.canonical_sha256(event).unwrap().as_str(),
                        hex::encode(receipt.receipt_hash)
                    );
                    receipts.push(receipt.clone());
                }
                Ok(metadata.ledger)
            },
        )
        .unwrap();
    assert_eq!(height, 5);
    assert_eq!(host.owner.writer.last_tick(), 5);
    assert_eq!(host.runtime.roots().height, 5);
    {
        let parent = host
            .owner
            .qualify_intent_parent(host.reborrow_fence(), ctx)
            .unwrap();
        assert_eq!(Some(parent.binding.ledger), final_ledger);
        let [slot] = parent.watermarks.slots() else {
            panic!("one durable intent watermark")
        };
        assert_eq!(
            (slot.session_epoch, slot.last_seq, slot.outcome_code),
            (0, 5, 1)
        );
    }
    let snapshot = host.runtime.snapshot(ctx, MAX).unwrap();
    assert_eq!(snapshot.state.time, recovered_time);
    let row = snapshot
        .capability_revocation_state
        .session_delegations
        .row(successor.actor_id)
        .unwrap();
    assert!(!row.active);
    assert_eq!(row.active_epoch, 2);
    assert_eq!(row.last_revocation_nonce, 1);
    assert_eq!(row.certificate_bytes, registration);
    let resources = &snapshot.state.agents[BUILDER].state.resources;
    assert_eq!(receipts.len(), 2);
    MixedCheckpoint {
        root: expected_root,
        ledger: final_ledger.unwrap(),
        snapshot: serde_cbor::to_vec(&*snapshot).unwrap(),
        view: (
            view_root.unwrap(),
            snapshot.state.time,
            resources.get(ResourceKind::Electricity),
            resources.get(ResourceKind::Data),
        ),
        receipts,
    }
}
