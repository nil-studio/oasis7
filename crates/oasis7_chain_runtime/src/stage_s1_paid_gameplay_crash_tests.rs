use super::*;
use ed25519_dalek::SigningKey;
use oasis7_agent_api::world_action::{MaterialLedgerId, ResourceKind};
use oasis7_cas::{
    LocalCasStore,
    verified_retention::{BlobDescriptor, Recovery, RetentionCheckpoint},
};
use oasis7_distfs::incremental_page_store::PageCompression;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::{
    memory_budget::MemoryBudget,
    orthogonal_intent::{SCOPE_GAMEPLAY, world_wire_id},
    viewer::GameplayActionRequest,
};
use oasis7_runtime::stage_s1::host_contract::DelegationLimits;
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
    for mode in ["commit", "installed", "after-expired"] {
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
    let child = |mode| {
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

    let mut first = child(mode);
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

    let mut restarted = child(if mode == "after-expired" {
        "recover-expired"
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
        "paid Smelter original for {mode}: PID {original_pid} killed at {mode} before ACK; PID {} returned the same receipt with one build and one debit",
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

fn run_child(dir: &Path, mode: &str) {
    let commit = matches!(mode, "commit" | "installed" | "after-expired");
    let with_expired = matches!(mode, "after-expired" | "recover-expired");
    let paid_tick = COMMIT + u64::from(with_expired);
    let projections = paid_tick + 1;
    // Each additional original needs its own 256-level sparse tree,
    // leaf and two value pages, within the existing byte and memory caps.
    const PAGES_PER_PROJECTION: u64 = 256 + 1 + 2;
    let snapshot = dir.join("genesis-snapshot");
    let journal = dir.join("genesis-journal");
    let world = if commit {
        let world = initial_world();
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
    let (certificate, mut request) = sign_original(world_id);
    let expired_wire = with_expired.then(|| {
        use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef};
        let session = SigningKey::from_bytes(&[90; 32]);
        let mut expired = request.clone();
        expired.max_tick_expiry = COMMIT - 1;
        expired
            .blob_refs
            .push(BlobRef {
                cid: [7; 32],
                byte_len: 20,
                kind: BlobKind::Blueprint,
            })
            .unwrap();
        expired.sign(&session).unwrap();
        request.client_seq += 1;
        request.max_tick_expiry = paid_tick;
        request.sign(&session).unwrap();
        expired.encode().unwrap()
    });
    let memory = MemoryBudget::new(96 << 20, 24 << 20).unwrap();
    let mut values = ValueIoBudget {
        nodes_remaining: 1000 + u64::from(with_expired) * PAGES_PER_PROJECTION,
        read_bytes_remaining: 16 << 20,
        write_bytes_remaining: 16 << 20,
    };
    let mut ctx = ControlPageContext::new(
        &memory,
        &mut values,
        CanonicalCborWorkV1 {
            visits_remaining: 4_000_000,
            bytes_remaining: 64 << 20,
            max_depth: 64,
            max_map_keys: 64,
            max_key_bytes: 512,
        },
        1000,
        || false,
    )
    .unwrap();
    let limits = StageS1OriginalLimits {
        payload_bytes: 2 << 20,
        metadata_bytes: 1 << 20,
        event_bytes: 1 << 20,
    };
    let mut anchor_work = AnchorRecoveryWork {
        metadata_ops: 1000,
        frames: 32,
        bytes: 16 << 20,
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
        reads_remaining: 1000,
        read_bytes_remaining: 16 << 20,
        writes_remaining: 1000,
        write_bytes_remaining: 16 << 20,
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
    let cas = LocalCasStore::new(dir.join("cas"));
    let request_path = dir.join("signed-intent");
    let initial_electricity = world
        .agent_resource_balance(BUILDER, ResourceKind::Electricity)
        .unwrap();
    let ledger = MaterialLedgerId::agent(BUILDER);
    let initial_material = ["structural_frame", "heat_coil", "refractory_brick"]
        .into_iter()
        .map(|kind| (kind, world.ledger_material_balance(&ledger, kind)))
        .collect();
    if commit {
        let mut host = PaidGameplayHost::create(&wal, &lock, world, pages, &mut ctx).unwrap();
        let scope = VerifiedAssetScope::create_new(cas, &memory, world_id).unwrap();
        host.register_session(&certificate.encode(), limits, &mut ctx)
            .unwrap();
        if let Some(wire) = &expired_wire {
            let expired = IntentEnvelope::decode(wire).unwrap();
            let before = host
                .world
                .as_ref()
                .unwrap()
                .commitment_envelope_v2()
                .unwrap();
            let receipt = host
                .submit(
                    verified(&expired, wire, &certificate),
                    &scope,
                    &mut anchor_work,
                    limits,
                    &mut ctx,
                )
                .unwrap();
            assert_eq!(receipt.commit_tick.get(), COMMIT);
            assert_eq!(receipt.outcome_code, 1);
            assert_eq!(
                receipt.original_intent_digest,
                *blake3::hash(wire).as_bytes()
            );
            assert_eq!(host.owner.watermark_tick, COMMIT);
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
        let wire = request.encode().unwrap();
        fs::write(&request_path, &wire).unwrap();
        let intent = verified(&request, &wire, &certificate);
        if mode != "commit" {
            // Exercise normal submission through installation before the caller
            // receives anything. The expected receipt is test evidence only.
            let receipt = host
                .submit(intent, &scope, &mut anchor_work, limits, &mut ctx)
                .unwrap();
            assert_eq!(receipt.commit_tick.get(), paid_tick);
            assert_eq!(receipt.outcome_code, 0);
            assert_eq!(host.owner.writer.last_tick(), paid_tick);
            assert_eq!(host.owner.watermark_tick, paid_tick);
            assert_paid_once(
                host.world.as_deref().unwrap(),
                &initial_material,
                initial_electricity,
                &request,
            );
            fs::write(
                dir.join("original-receipt"),
                ctx.canonical_bytes(&receipt, 2048).unwrap().as_slice(),
            )
            .unwrap();
            wait_for_kill(dir);
        }
        host.submit_with_durability_probe(
            intent,
            &scope,
            &mut anchor_work,
            limits,
            &mut ctx,
            |durable, ctx| {
                assert_eq!(durable.receipt.outcome_code, 0);
                assert_eq!(durable.receipt.commit_tick.get(), paid_tick);
                assert_paid_once(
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
        let mut host = PaidGameplayHost::recover(
            &wal,
            &lock,
            world,
            pages,
            &mut anchor_work,
            limits,
            &mut ctx,
        )
        .unwrap();
        assert_eq!(host.owner.writer.last_tick(), paid_tick);
        assert_paid_once(
            host.world.as_deref().unwrap(),
            &initial_material,
            initial_electricity,
            &request,
        );
        let digest = ctx.root_digest(&host.roots).unwrap();
        let scope = VerifiedAssetScope::recover(
            cas,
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
        let mut wire = Vec::new();
        std::io::stdin()
            .take((MAX_INTENT_BYTES + 1) as u64)
            .read_to_end(&mut wire)
            .unwrap();
        assert!(wire.len() <= MAX_INTENT_BYTES);
        let original = IntentEnvelope::decode(&wire).unwrap();
        if let Some(bytes) = &expired_wire {
            let expired = IntentEnvelope::decode(bytes).unwrap();
            let receipt = host
                .submit(
                    verified(&expired, bytes, &certificate),
                    &scope,
                    &mut anchor_work,
                    limits,
                    &mut ctx,
                )
                .unwrap();
            assert_eq!(
                ctx.canonical_bytes(&receipt, 2048).unwrap().as_slice(),
                fs::read(dir.join("expired-receipt")).unwrap()
            );
            assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
            assert_eq!(host.owner.watermark_tick, paid_tick);
        }
        let mut first_reply = None;
        for _ in 0..2 {
            let receipt = host
                .submit(
                    verified(&original, &wire, &certificate),
                    &scope,
                    &mut anchor_work,
                    limits,
                    &mut ctx,
                )
                .unwrap();
            assert_eq!(
                receipt.original_intent_digest,
                *blake3::hash(&wire).as_bytes()
            );
            assert_eq!(host.owner.writer.last_tick(), paid_tick);
            assert_eq!(host.owner.watermark_tick, paid_tick);
            assert_eq!(ctx.root_digest(&host.roots).unwrap(), digest);
            assert_paid_once(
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

fn initial_world() -> Box<World> {
    let (mut world, _) = bootstrap_formal_release_runtime_world().unwrap();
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

fn sign_original(world_id: [u8; 16]) -> (SessionDelegationCert, IntentEnvelope) {
    let master = SigningKey::from_bytes(&[72; 32]);
    let session = SigningKey::from_bytes(&[90; 32]);
    let mut certificate = SessionDelegationCert {
        world_id,
        actor_id: master.verifying_key().to_bytes(),
        session_pubkey: session.verifying_key().to_bytes(),
        session_epoch: 0,
        issued_at_tick: 0,
        expires_at_tick: 100,
        allowed_scope_mask: SCOPE_GAMEPLAY,
        max_quota_spend: 100,
        master_signature: [0; 64],
    };
    certificate.sign(&master).unwrap();
    let mut request = IntentEnvelope {
        world_id,
        actor_id: certificate.actor_id,
        session_epoch: 0,
        client_seq: 1,
        max_tick_expiry: COMMIT,
        action: GameplayActionRequest {
            action_id: ACTION_BUILD_SMELTER_MK1.into(),
            target_agent_id: BUILDER.into(),
            actor_agent_id: None,
            player_id: PLAYER.into(),
            public_key: None,
            auth: None,
        },
        blob_refs: BlobRefList::default(),
        signature: [0; 64],
    };
    request.sign(&session).unwrap();
    (certificate, request)
}

fn verified<'a>(
    request: &IntentEnvelope,
    wire: &'a [u8],
    certificate: &SessionDelegationCert,
) -> VerifiedIntent<'a> {
    VerifiedIntent {
        world_wire_id: request.world_id,
        actor_pubkey: request.actor_id,
        session_epoch: request.session_epoch,
        client_seq: request.client_seq,
        max_tick_expiry: request.max_tick_expiry,
        signed_bytes: wire,
        delegation: DelegationLimits {
            session_pubkey: certificate.session_pubkey,
            certificate_digest: *blake3::hash(&certificate.encode()).as_bytes(),
            allowed_scope_mask: certificate.allowed_scope_mask,
            max_quota_spend: certificate.max_quota_spend,
        },
    }
}

fn assert_paid_once(
    world: &World,
    initial_material: &BTreeMap<&str, i64>,
    initial_electricity: i64,
    request: &IntentEnvelope,
) {
    assert_eq!(world.state().pending_factory_builds.len(), 1);
    let job = world
        .state()
        .pending_factory_builds
        .values()
        .next()
        .unwrap();
    assert_eq!(
        world
            .agent_resource_balance(BUILDER, ResourceKind::Electricity)
            .unwrap(),
        initial_electricity - 10
    );
    let ledger = MaterialLedgerId::agent(BUILDER);
    let mut spend = 10;
    for stack in &job.spec.build_cost {
        let after = world.ledger_material_balance(&ledger, &stack.kind);
        assert_eq!(after + stack.amount, initial_material[stack.kind.as_str()]);
        spend += u64::try_from(stack.amount).unwrap();
    }
    let authority = world
        .stage_s1_session_authority(request.world_id, request.actor_id, request.max_tick_expiry)
        .unwrap()
        .unwrap();
    assert_eq!(authority.cumulative_quota_spend, spend);
    let starts = world
        .journal()
        .events
        .iter()
        .filter(|event| {
            matches!(
                event.body,
                WorldEventBody::Domain(DomainEvent::FactoryBuildStarted { .. })
            )
        })
        .count();
    assert_eq!(starts, 1);
}
