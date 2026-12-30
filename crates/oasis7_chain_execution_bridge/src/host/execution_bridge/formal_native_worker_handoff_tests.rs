//! Isolate capture and evidence checks from unrelated libtest activity.
use super::super::super::{formal_initial::InitialWorldClosure, formal_native_environment};
use super::*;
use native_worker_handoff::with_native_input;
use oasis7_formal_protocol::{
    incremental_value::ValueIoBudget, native_environment::NativeExecutionEnvironmentV1,
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_wasm_executor::bounded_worker::{NativeEnvironmentVerifierV1, WorkerExecutableV1};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::{
    io::{Read, Write},
    os::fd::AsRawFd,
    process::{Command, Stdio},
};

#[cfg(feature = "wasmtime")]
#[path = "formal_native_worker_invocation_tests.rs"]
mod invocation;

const MODE: &str = "OASIS7_SIGNED_NATIVE_HANDOFF_TEST";
const TEST: &str = concat!(module_path!(), "::native_worker_handoff_from_signed_frozen");

fn subprocess(path: &std::path::Path, mode: &str, input: &[u8]) {
    subprocess_for(TEST, path, mode, input);
}

fn subprocess_for(test: &str, path: &std::path::Path, mode: &str, input: &[u8]) -> String {
    let mut child = Command::new(path)
        .args(["--exact", test.split_once("::").unwrap().1, "--nocapture"])
        .env(MODE, mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        output.status.success() && stdout.contains(&format!("finished-{mode}")),
        "{stdout}"
    );
    stdout
}

#[test]
fn native_worker_handoff_from_signed_frozen() {
    match std::env::var(MODE).as_deref() {
        Ok("sealed") => {
            use crate::native_environment_capture::worker::ActualNativeVerifierV1;
            let mut bytes = Vec::new();
            std::io::stdin()
                .take((1 << 20) + 1)
                .read_to_end(&mut bytes)
                .unwrap();
            let mut wrong = NativeExecutionEnvironmentV1::decode(&bytes).unwrap();
            wrong.target.push('!');
            let wrong = wrong.encode().unwrap();
            assert_worker_handoff_err(
                ActualNativeVerifierV1::default().before(&wrong),
                "ActualNativeVerifierV1::default().before(&wrong)",
            );
            let mut actual = ActualNativeVerifierV1::default();
            let guard = actual.before(&bytes).unwrap();
            actual.after(&bytes, &guard).unwrap();
            println!("finished-sealed");
        }
        Ok("parent") => {
            signed_handoff();
            println!("finished-parent");
        }
        _ => subprocess(&std::env::current_exe().unwrap(), "parent", &[]),
    }
}

fn initial(native: &NativeExecutionEnvironmentV1) -> (World, VerifiedFormalReadAnchorV1) {
    let (world, trust, old, _) = fixtures::actual_world_initial_fixture();
    let draft = InitialWorldClosure::from_existing_world(
        &world,
        &old.authority().definition().world,
        &ReleaseSecurityPolicy::default(),
    )
    .unwrap()
    .with_native_environment(native)
    .unwrap();
    let body = draft
        .activation_body(
            old.authority().definition().clone(),
            old.authority().policy().clone(),
        )
        .unwrap();
    let certificate = SignedInitialActivationV1 {
        signature_hex: fixtures::sign(initial_activation_signing_bytes(&body).unwrap(), 9),
        body,
    };
    let (authority, candidate) = draft
        .authorize(&certificate, &trust, &fixtures::key(4))
        .unwrap();
    let proof = fixtures::qualified_proof(
        candidate.candidate.record,
        None,
        &authority,
        None,
        None,
        4,
        5,
        6,
    );
    let anchor = VerifiedFormalReadAnchorV1::from_initial(&certificate, &trust, &proof).unwrap();
    (world, anchor)
}

fn freeze(
    world: &World,
    anchor: &VerifiedFormalReadAnchorV1,
    native: Option<&NativeExecutionEnvironmentV1>,
) -> ExecutableFormalFrozenV1 {
    let (mut body, mut material) = freeze_material(
        anchor.authority(),
        anchor.head(),
        &continuation(world, anchor.head()),
        world,
        &ReleaseSecurityPolicy::default(),
    )
    .unwrap();
    if let Some(native) = native {
        formal_native_environment::attach_frozen(&mut body, &mut material, native).unwrap();
        let role = ArtifactRole::NativeExecutionEnvironment;
        let id = &material.roots[&role];
        let mut missing = material.clone();
        missing.objects.retain(|o| &o.content_hash != id);
        assert_worker_handoff_err(
            verify_frozen_material(&body, &missing),
            "verify_frozen_material(&body, &missing)",
        );
        let mut altered = material.clone();
        altered
            .objects
            .iter_mut()
            .find(|o| &o.content_hash == id)
            .unwrap()
            .bytes[0] ^= 1;
        assert_worker_handoff_err(
            verify_frozen_material(&body, &altered),
            "verify_frozen_material(&body, &altered)",
        );
    }
    let input = SignedFormalFrozenV1 {
        signature_hex: fixtures::sign(frozen_signing_bytes(&body).unwrap(), 4),
        body,
    };
    let receiver = |role| FrozenReceiver {
        authority: anchor.authority().clone(),
        parent: anchor.head().clone(),
        role,
        retained: None,
    };
    let mut coordinator = FormalCoordinator::new(
        receiver(EndpointRole::Primary),
        receiver(EndpointRole::Replica),
        anchor.authority().clone(),
        anchor.authority().clone(),
        None,
        Some(anchor.head().clone()),
    )
    .unwrap();
    coordinator.freeze(input, material).unwrap()
}

#[derive(Clone, Copy)]
struct Limits {
    image: u64,
    memory: usize,
    bytes: u64,
}

fn check(
    source: &VerifiedFrozenSnapshot<'_>,
    frozen: &ExecutableFormalFrozenV1,
    anchor: &VerifiedFormalReadAnchorV1,
    limits: Limits,
    stop: impl FnMut() -> bool,
    inspect: impl FnOnce(WorkerExecutableV1<'_>),
) -> Result<(), ControlPageError> {
    let memory = MemoryBudget::new(limits.memory, 0).unwrap();
    let mut values = ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    };
    let mut ctx = ControlPageContext::new(
        &memory,
        &mut values,
        CanonicalCborWorkV1 {
            visits_remaining: 1 << 30,
            bytes_remaining: limits.bytes,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        },
        100_000,
        stop,
    )
    .unwrap();
    let result = with_native_input(
        source,
        frozen,
        anchor.authority(),
        anchor.head(),
        limits.image,
        &mut ctx,
        |executable, ctx| {
            assert!(ctx.memory_budget().used() >= limits.image as usize);
            inspect(executable);
            Ok::<_, ControlPageError>(())
        },
    );
    if let Err(err) = &result {
        assert!(ctx.is_poisoned());
        assert!(!format!("{err:?}").is_empty());
    } else {
        assert!(!ctx.is_poisoned());
    }
    drop(ctx);
    assert_eq!(memory.used(), 0);
    result
}

fn signed_handoff() {
    let native = crate::native_environment_capture::capture(|_, _| Ok(())).unwrap();
    let (world, anchor) = initial(&native);
    let frozen = freeze(&world, &anchor, Some(&native));
    let token = VerifiedFrozenSnapshot::new(&frozen, anchor.authority(), anchor.head()).unwrap();
    let image = native.components[0].byte_len;
    let limits = Limits {
        image,
        memory: image as usize + (256 << 20),
        bytes: 32 << 30,
    };
    let reject = |_: WorkerExecutableV1<'_>| panic!("unexpected native input");
    let never = || false;
    let (old_world, old_anchor) = wasm_fixture::world_and_anchor();
    let old = freeze(&old_world, &old_anchor, None);
    let legacy =
        VerifiedFrozenSnapshot::new(&old, old_anchor.authority(), old_anchor.head()).unwrap();
    assert!(matches!(
        check(&legacy, &old, &old_anchor, limits, never, reject),
        Err(ControlPageError::Invalid("native Frozen version"))
    ));
    assert_worker_handoff_err(
        check(&token, &frozen.clone(), &anchor, limits, never, reject),
        "check(&token, &frozen.clone(), &anchor, limits, never, reject)",
    );
    assert_worker_handoff_err(
        check(&token, &frozen, &old_anchor, limits, never, reject),
        "check(&token, &frozen, &old_anchor, limits, never, reject)",
    );
    for small in [
        Limits {
            image: image - 1,
            ..limits
        },
        Limits {
            memory: 4096,
            ..limits
        },
        Limits { bytes: 1, ..limits },
    ] {
        assert_worker_handoff_err(
            check(&token, &frozen, &anchor, small, never, reject),
            "check(&token, &frozen, &anchor, small, never, reject)",
        );
    }
    // A genuine pair of signatures for a different environment cannot
    // convert a capture of today's process into the original descriptor.
    let mut other = native.clone();
    other.target.push('!');
    // Keep the qualified parent unchanged and sign a new Frozen closure.
    // Its token is valid, but the native root differs from the parent's.
    let drift = freeze(&world, &anchor, Some(&other));
    let drift_token =
        VerifiedFrozenSnapshot::new(&drift, anchor.authority(), anchor.head()).unwrap();
    assert!(matches!(
        check(&drift_token, &drift, &anchor, limits, never, reject),
        Err(ControlPageError::Invalid(
            "native Frozen parent or manifest"
        ))
    ));
    let (other_world, other_anchor) = initial(&other);
    let other_frozen = freeze(&other_world, &other_anchor, Some(&other));
    let other_token =
        VerifiedFrozenSnapshot::new(&other_frozen, other_anchor.authority(), other_anchor.head())
            .unwrap();
    assert!(matches!(
        check(
            &other_token,
            &other_frozen,
            &other_anchor,
            limits,
            never,
            reject
        ),
        Err(ControlPageError::Invalid("native capture mismatch"))
    ));
    let polls = std::cell::Cell::new(0usize);
    let mut before_consumer = 0;
    let count = || std::fs::read_dir("/proc/self/fd").unwrap().count();
    let start = count();
    check(
        &token,
        &frozen,
        &anchor,
        limits,
        || {
            polls.set(polls.get() + 1);
            false
        },
        |executable| {
            before_consumer = polls.get();
            let WorkerExecutableV1::NativeBoundSealedFd { file, descriptor } = executable else {
                panic!("unexpected worker material")
            };
            let material = frozen.material();
            let id = &material.roots[&ArtifactRole::NativeExecutionEnvironment];
            let original = material
                .objects
                .iter()
                .find(|o| &o.content_hash == id)
                .unwrap();
            assert!(std::ptr::eq(descriptor, original.bytes.as_slice()));
            assert_eq!(file.metadata().unwrap().len(), image);
            assert_worker_handoff_err(file.set_len(1), "file.set_len(1)");
            // SAFETY: descriptor queries only borrow a live file.
            let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFD) };
            assert!(flags >= 0 && flags & libc::FD_CLOEXEC != 0);
            let path = format!("/proc/self/fd/{}", file.as_raw_fd());
            subprocess(std::path::Path::new(&path), "sealed", descriptor);
        },
    )
    .unwrap();
    assert_eq!(count(), start);
    assert!(polls.get() > before_consumer);
    let mut left = before_consumer;
    assert_worker_handoff_err(
        check(
            &token,
            &frozen,
            &anchor,
            limits,
            || {
                left -= 1;
                left == 0
            },
            reject,
        ),
        "check( &token, &frozen, &anchor, limits, || { left -= 1; left == 0 }, re",
    );
    assert_eq!(left, 0);
    assert_eq!(count(), start);
}

#[test]
fn signed_frozen_fenced_stage_s1_commit_and_recovery_enforces_scope_and_fence_epochs() {
    use crate::stage_s1_intent_classification::factory_runtime::{
        FactoryHost, FactoryPages, Failure,
        frozen_handoff::{FrozenFactoryHostExt, FrozenStageS1Authority, FrozenWorkerBounds},
    };
    use oasis7_agent_api::world_action::MaterialLedgerId;
    use oasis7_cas::{LocalCasStore, verified_retention::VerifiedAssetScope};
    use oasis7_distfs::incremental_page_store::{
        IncrementalPageStore, PageCompression, PageIoBudget,
    };
    use oasis7_formal_protocol::incremental_execution::TransactionLimits;
    use oasis7_proto::{
        orthogonal_intent::{
            BlobRefList, IntentEnvelope, SCOPE_GAMEPLAY, SessionDelegationCert, world_wire_id,
        },
        viewer::GameplayActionRequest,
    };
    use oasis7_runtime::{
        Action, ChainResourceDerivationContext,
        stage_s1::{
            anchored_writer::{AnchorRecoveryWork, WalFence},
            host_contract::HostAdmissionError,
            sequencer::{EpochFencedSequencer, LocalFlockSequencer},
        },
    };
    use oasis7_runtime_world_host::{
        bootstrap::{
            FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID as BUILDER,
            bootstrap_formal_release_runtime_world,
        },
        gameplay_actions::{ACTION_BUILD_ASSEMBLER_MK1, ACTION_BUILD_SMELTER_MK1},
    };
    use oasis7_wasm_executor::bounded_worker::WorkerLimitsV1;
    use oasis7_world_state::{
        control_page_cbor::StageS1OriginalLimits, session_delegation::SessionAuthorityOriginal,
    };
    use std::sync::{Arc, atomic::AtomicBool};

    const PLAYER: &str = "player-9410";
    let native = crate::native_environment_capture::capture(|_, _| Ok(())).unwrap();
    let (frozen_world, anchor) = initial(&native);
    let frozen = freeze(&frozen_world, &anchor, Some(&native));
    let token = VerifiedFrozenSnapshot::new(&frozen, anchor.authority(), anchor.head()).unwrap();
    let image_limit = native.components[0].byte_len;

    let formal_world = &anchor.authority().definition().world;
    let master = ed25519_dalek::SigningKey::from_bytes(&[72; 32]);
    let session = ed25519_dalek::SigningKey::from_bytes(&[90; 32]);
    let (mut raw_world, _) = bootstrap_formal_release_runtime_world().unwrap();
    {
        let mut state = raw_world.snapshot().state;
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
        raw_world = oasis7_runtime_world_host::world::new_with_state(state)
            .with_release_security_policy(raw_world.release_security_policy().clone());
    }
    raw_world.submit_action(Action::ClaimStarterOc {
        agent_id: BUILDER.into(),
        player_id: PLAYER.into(),
        public_key: Some(hex::encode(master.verifying_key().to_bytes())),
    });
    raw_world.step().unwrap();
    raw_world
        .install_capability_agent_identity(BUILDER, PLAYER, 1)
        .unwrap();
    raw_world
        .bind_cognition_runtime(&formal_world.world_id, "main", 0, None, "pending", 0)
        .unwrap();
    let derived_snapshot = raw_world.snapshot_with_chain_resource_context(
        ChainResourceDerivationContext {
            world_id: &formal_world.world_id,
            chain_id: &formal_world.chain_id,
            genesis_ref: Some(&formal_world.genesis_digest),
            created_at_height: 0,
            manifest_height: 0,
            commit_block_hash: None,
            tick: raw_world.state().time,
        },
        hex::encode([8; 32]),
        hex::encode([9; 32]),
    );
    let base_world = oasis7_runtime_world_host::world::from_snapshot(
        derived_snapshot,
        raw_world.journal().clone(),
    )
    .unwrap();
    let wire = world_wire_id(&formal_world.world_id, &formal_world.genesis_digest);

    // Sign a valid delegation certificate and an expired prelude intent for this world wire ID.
    let mut cert = SessionDelegationCert {
        world_id: wire,
        actor_id: master.verifying_key().to_bytes(),
        session_pubkey: session.verifying_key().to_bytes(),
        session_epoch: 0,
        issued_at_tick: 0,
        expires_at_tick: 100,
        allowed_scope_mask: SCOPE_GAMEPLAY,
        max_quota_spend: 1_000_000,
        master_signature: [0; 64],
    };
    cert.sign(&master).unwrap();
    let mut prelude = IntentEnvelope {
        world_id: wire,
        actor_id: cert.actor_id,
        session_epoch: 0,
        client_seq: 1,
        max_tick_expiry: 0,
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
    prelude.sign(&session).unwrap();
    let cert_bytes = cert.encode();
    let prelude_bytes = prelude.encode().unwrap();

    let dir = std::env::temp_dir().join(format!(
        "o7-frozen-s1-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();

    let memory = MemoryBudget::new((image_limit as usize) + (512 << 20), 0).unwrap();
    let make_pages = |subdir: &str, create: bool| {
        let page_dir = dir.join(subdir);
        let store = if create {
            IncrementalPageStore::create(&page_dir, memory.clone(), PageCompression::Raw).unwrap()
        } else {
            IncrementalPageStore::open(
                &page_dir,
                memory.clone(),
                PageCompression::Raw,
                oasis7_proto::memory_budget::MemoryClass::Ordinary,
            )
            .unwrap()
        };
        let allowance = PageIoBudget {
            reads_remaining: 200_000,
            read_bytes_remaining: 512 << 20,
            writes_remaining: 100_000,
            write_bytes_remaining: 256 << 20,
        };
        FactoryPages {
            store: Arc::new(store),
            reads: allowance.clone(),
            writes: allowance,
        }
    };
    let cancelled = AtomicBool::new(false);
    let bounds = || FrozenWorkerBounds {
        transaction: TransactionLimits {
            max_reads: 4096,
            max_writes: 1024,
            max_facts: 64,
            max_pending_node_bytes: 16 << 20,
        },
        original: StageS1OriginalLimits {
            payload_bytes: 8 << 20,
            metadata_bytes: 8 << 20,
            event_bytes: 8 << 20,
        },
        maximum_owned: 8 << 20,
        worker: WorkerLimitsV1 {
            address_space_bytes: 512 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 1 << 20,
            wall_time_ms: 5_000,
        },
        image_limit,
        cancelled: &cancelled,
    };
    let handoff = || FrozenStageS1Authority {
        snapshot: &token,
        frozen: &frozen,
        authority: anchor.authority(),
        parent: anchor.head(),
    };

    let mut values = ValueIoBudget {
        nodes_remaining: 200_000,
        read_bytes_remaining: 512 << 20,
        write_bytes_remaining: 512 << 20,
    };
    let mut ctx = ControlPageContext::new(
        &memory,
        &mut values,
        CanonicalCborWorkV1 {
            visits_remaining: 1 << 30,
            bytes_remaining: 32 << 30,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        },
        1_000_000,
        || false,
    )
    .unwrap();
    let assets =
        VerifiedAssetScope::create_new(LocalCasStore::new(dir.join("cas")), &memory, wire).unwrap();

    // 1. Negative: unfenced LocalFlockSequencer host must be rejected before dispatch.
    {
        let local_root = dir.join("local-writer");
        let local_lock = LocalFlockSequencer::acquire(&local_root).unwrap();
        let mut local_host = FactoryHost::create(
            &local_root.join("wal"),
            &local_lock,
            Box::new(base_world.clone()),
            make_pages("local-pages", true),
            &mut ctx,
        )
        .unwrap();
        assert!(matches!(
            local_host.commit_with_signed_frozen(
                handoff(),
                &mut || 25,
                &[SessionAuthorityOriginal::Register(&cert_bytes)],
                &[&prelude_bytes],
                &assets,
                bounds(),
                &mut ctx,
            ),
            Err(Failure::Admission(HostAdmissionError::Unauthorized(_)))
        ));
    }

    // 1b. Negative: empty runtime chain_id must never wildcard-match formal_world.chain_id.
    {
        let empty_chain_snap = raw_world.snapshot_with_chain_resource_context(
            ChainResourceDerivationContext {
                world_id: &formal_world.world_id,
                chain_id: "",
                genesis_ref: Some(&formal_world.genesis_digest),
                created_at_height: 0,
                manifest_height: 0,
                commit_block_hash: None,
                tick: raw_world.state().time,
            },
            hex::encode([8; 32]),
            hex::encode([9; 32]),
        );
        let empty_chain_world = oasis7_runtime_world_host::world::from_snapshot(
            empty_chain_snap,
            raw_world.journal().clone(),
        )
        .unwrap();
        let empty_dir = dir.join("empty-chain");
        std::fs::create_dir_all(&empty_dir).unwrap();
        let empty_fence =
            EpochFencedSequencer::acquire(&empty_dir.join("LEASE"), wire, 10, 100).unwrap();
        let mut empty_host = FactoryHost::create_with_fence(
            &empty_dir.join("wal"),
            WalFence::Fenced(&empty_fence, 20),
            Box::new(empty_chain_world),
            make_pages("empty-pages", true),
            &mut ctx,
        )
        .unwrap();
        assert!(matches!(
            empty_host.commit_with_signed_frozen(
                handoff(),
                &mut || 25,
                &[SessionAuthorityOriginal::Register(&cert_bytes)],
                &[&prelude_bytes],
                &assets,
                bounds(),
                &mut ctx,
            ),
            Err(Failure::Admission(HostAdmissionError::Unauthorized(_)))
        ));
    }

    // 2. Negative: cross-world Frozen authority mismatch and expired lease deadline (without successor) fail closed.
    let main_lease_dir = dir.join("main-lease");
    std::fs::create_dir_all(&main_lease_dir).unwrap();
    let lease_path = main_lease_dir.join("LEASE");
    let fence1 = EpochFencedSequencer::acquire(&lease_path, wire, 10, 100).unwrap();
    let wal_dir = main_lease_dir.join("wal");
    let mut host = FactoryHost::create_with_fence(
        &wal_dir,
        WalFence::Fenced(&fence1, 20),
        Box::new(base_world.clone()),
        make_pages("main-pages", true),
        &mut ctx,
    )
    .unwrap();
    let foreign_authority = {
        let (_, mut trust, old, _) = fixtures::actual_world_initial_fixture();
        trust.world.world_id = "foreign-world-9410".into();
        let mut foreign_def = old.authority().definition().clone();
        foreign_def.world = trust.world.clone();
        foreign_def.primary.instance.world_id = trust.world.world_id.clone();
        foreign_def.replica.instance.world_id = trust.world.world_id.clone();
        let mut roots = fixtures::roots();
        roots.remove(&ArtifactRole::Input);
        roots.insert(ArtifactRole::Snapshot, trust.initial_state_root.clone());
        let body = InitialActivationBodyV1 {
            schema_version: 1,
            authority: foreign_def,
            recovery_policy: old.authority().policy().clone(),
            initial_state_root: trust.initial_state_root.clone(),
            runtime_manifest_digest: roots[&ArtifactRole::ExecutionManifest].clone(),
            governing_manifest_digest: trust.governing_manifest_digest.clone(),
            execution_policy_digest: fixtures::h(50),
            artifact_roots: roots,
        };
        let certificate = SignedInitialActivationV1 {
            signature_hex: fixtures::sign(initial_activation_signing_bytes(&body).unwrap(), 9),
            body,
        };
        verify_initial_activation(&certificate, &trust).unwrap()
    };
    assert!(matches!(
        host.commit_with_signed_frozen(
            FrozenStageS1Authority {
                authority: &foreign_authority,
                ..handoff()
            },
            &mut || 25,
            &[SessionAuthorityOriginal::Register(&cert_bytes)],
            &[&prelude_bytes],
            &assets,
            bounds(),
            &mut ctx,
        ),
        Err(Failure::Admission(HostAdmissionError::Unauthorized(_)))
    ));
    assert_eq!(host.runtime.roots().height, 0);

    // 3. Positive: fenced live commit succeeds with scoped NativeBoundSealedFd, AND a
    // cancellation signal turning true only AFTER durable WAL fsync does not drop receipts.
    {
        let armed = std::cell::Cell::new(false);
        let armed_polls = std::cell::Cell::new(0u32);
        let mut late_values = ValueIoBudget {
            nodes_remaining: 200_000,
            read_bytes_remaining: 512 << 20,
            write_bytes_remaining: 512 << 20,
        };
        let mut late_ctx = ControlPageContext::new(
            &memory,
            &mut late_values,
            CanonicalCborWorkV1 {
                visits_remaining: 1 << 30,
                bytes_remaining: 32 << 30,
                max_depth: 64,
                max_map_keys: 256,
                max_key_bytes: 4096,
            },
            1_000_000,
            || {
                if !armed.get() {
                    return false;
                }
                let n = armed_polls.get() + 1;
                armed_polls.set(n);
                // commit_prepared_confirmed performs one pre-IO charge_work (3 ctx.check() polls)
                // before writing and fsyncing the WAL; any 4th poll post-confirmation would cancel.
                n > 3
            },
        )
        .unwrap();
        let mut clock_calls = 0u32;
        let receipts = host
            .commit_with_signed_frozen(
                handoff(),
                &mut || {
                    clock_calls += 1;
                    // On the 3rd clock sample (right before commit_prepared_confirmed), arm the
                    // post-charge cancellation detector so any post-fsync ctx.check() would fail.
                    if clock_calls >= 3 {
                        armed.set(true);
                    }
                    30 + u64::from(clock_calls)
                },
                &[SessionAuthorityOriginal::Register(&cert_bytes)],
                &[&prelude_bytes],
                &assets,
                bounds(),
                &mut late_ctx,
            )
            .unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(armed_polls.get(), 3);
        assert!(!late_ctx.is_poisoned());
    }
    assert_eq!(host.runtime.roots().height, 1);

    // 3b. Positive: second batch with two fresh intents referencing overlapping CAS blobs
    // commits non-empty deduplicated `consumed: BlobRefList` and round-trips through WAL recovery.
    use oasis7_cas::bao_stream::{BaoVerifiedStreamWriter, leaf_hash};
    use oasis7_proto::orthogonal_intent::{BlobKind, BlobRef};
    let publish_blob = |bytes: &[u8]| -> BlobRef {
        let cid = *blake3::hash(bytes).as_bytes();
        let mut writer = BaoVerifiedStreamWriter::new(
            dir.join("cas").join(format!("upload-{}", hex::encode(cid))),
            cid,
            leaf_hash(0, bytes),
            bytes.len() as u64,
        )
        .unwrap();
        writer.push_chunk(bytes, &[]).unwrap();
        let mut permit = assets.begin_publication(1).unwrap();
        let phase = permit.ordinary_phase().unwrap();
        let receipt = permit.publish_verified(&phase, &mut writer).unwrap();
        permit.commit(receipt).unwrap();
        BlobRef {
            cid,
            byte_len: bytes.len() as u32,
            kind: BlobKind::Blueprint,
        }
    };
    let ref_a = publish_blob(b"blueprint-alpha-9410");
    let ref_b = publish_blob(b"blueprint-beta-9410");
    let mut fresh1 = prelude.clone();
    fresh1.client_seq = 2;
    fresh1.max_tick_expiry = 50;
    fresh1.blob_refs.push(ref_a).unwrap();
    fresh1.blob_refs.push(ref_b).unwrap();
    fresh1.sign(&session).unwrap();
    let mut fresh2 = prelude.clone();
    fresh2.client_seq = 3;
    fresh2.max_tick_expiry = 50;
    fresh2.action.action_id = ACTION_BUILD_ASSEMBLER_MK1.into();
    // Overlapping ref_a across two fresh intents in the same batch deduplicates cleanly.
    fresh2.blob_refs.push(ref_a).unwrap();
    fresh2.sign(&session).unwrap();
    let fresh1_bytes = fresh1.encode().unwrap();
    let fresh2_bytes = fresh2.encode().unwrap();
    let receipts2 = host
        .commit_with_signed_frozen(
            handoff(),
            &mut || 45,
            &[],
            &[&fresh1_bytes, &fresh2_bytes],
            &assets,
            bounds(),
            &mut ctx,
        )
        .unwrap();
    assert_eq!(receipts2.len(), 2);
    assert_eq!(host.runtime.roots().height, 2);
    let committed_root = ctx.root_digest(host.runtime.roots()).unwrap();
    let committed_ledger = host.owner.checkpoint_binding().ledger;

    // 4a. Negative: expired lease clock (> lease_deadline_ms=100) fails closed EVEN BEFORE any successor overwrites LEASE!
    prelude.client_seq = 4;
    prelude.sign(&session).unwrap();
    let expired_clock_bytes = prelude.encode().unwrap();
    assert_worker_handoff_err(
        host.commit_with_signed_frozen(
            handoff(),
            &mut || 105,
            &[],
            &[&expired_clock_bytes],
            &assets,
            bounds(),
            &mut ctx,
        ),
        "host.commit_with_signed_frozen( handoff(), &mut || 105, &[], &[&expired_",
    );
    assert_eq!(host.runtime.roots().height, 2);
    assert_eq!(host.owner.checkpoint_binding().ledger, committed_ledger);

    // 4b. Negative: fixed (scope, tick, ledger) with superseded writer epoch also fails pre-dispatch.
    drop(ctx);
    let fence2 = EpochFencedSequencer::acquire(&lease_path, wire, 110, 200).unwrap();
    {
        let mut step4b_values = ValueIoBudget {
            nodes_remaining: 200_000,
            read_bytes_remaining: 512 << 20,
            write_bytes_remaining: 512 << 20,
        };
        let mut step4b_ctx = ControlPageContext::new(
            &memory,
            &mut step4b_values,
            CanonicalCborWorkV1 {
                visits_remaining: 1 << 30,
                bytes_remaining: 32 << 30,
                max_depth: 64,
                max_map_keys: 256,
                max_key_bytes: 4096,
            },
            1_000_000,
            || false,
        )
        .unwrap();
        assert_worker_handoff_err(
            host.commit_with_signed_frozen(
                handoff(),
                &mut || 115,
                &[],
                &[&expired_clock_bytes],
                &assets,
                bounds(),
                &mut step4b_ctx,
            ),
            "host.commit_with_signed_frozen( handoff(), &mut || 115, &[], &[&expired_",
        );
    }
    assert_eq!(host.runtime.roots().height, 2);
    assert_eq!(host.owner.checkpoint_binding().ledger, committed_ledger);
    drop(host);
    drop(fence1);

    // 5. Positive: physical WAL recovery under successor fence reconstructs exact roots, ledger & non-empty consumed blobs.
    let mut recovery_values = ValueIoBudget {
        nodes_remaining: 200_000,
        read_bytes_remaining: 512 << 20,
        write_bytes_remaining: 512 << 20,
    };
    let mut recovery_ctx = ControlPageContext::new(
        &memory,
        &mut recovery_values,
        CanonicalCborWorkV1 {
            visits_remaining: 1 << 30,
            bytes_remaining: 32 << 30,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        },
        1_000_000,
        || false,
    )
    .unwrap();
    let mut recovery_work = AnchorRecoveryWork {
        metadata_ops: 4096,
        frames: 16,
        bytes: 16 << 20,
    };
    let recovered = FactoryHost::recover_with_signed_frozen(
        &wal_dir,
        WalFence::Fenced(&fence2, 120),
        handoff(),
        Box::new(base_world),
        make_pages("main-pages", false),
        &mut recovery_work,
        bounds(),
        &mut recovery_ctx,
    )
    .unwrap();
    assert_eq!(recovered.runtime.roots().height, 2);
    assert_eq!(
        recovery_ctx.root_digest(recovered.runtime.roots()).unwrap(),
        committed_root
    );
    let binding = recovered.owner.checkpoint_binding();
    assert_eq!(binding.ledger, committed_ledger);
    drop(recovered);
    // Verify frame 2 recorded the exact deduplicated [ref_a, ref_b] consumed BlobRefList on disk.
    let mut scan_work = AnchorRecoveryWork {
        metadata_ops: 512,
        frames: 8,
        bytes: 16 << 20,
    };
    let mut frame2_consumed = None;
    oasis7_runtime::stage_s1::anchored_writer::AnchoredWriter::recover_genesis_paid_linked(
        &wal_dir,
        binding.scope,
        [0; 32],
        &memory,
        &mut scan_work,
        WalFence::Fenced(&fence2, 125),
        |_world, parent_ledger, frame| {
            let record = recovery_ctx
                .decode_stage_s1_original_record(
                    &frame.payload,
                    oasis7_world_state::control_page_cbor::StageS1OriginalExpectation {
                        tick: frame.tick,
                        leader_epoch: frame.epoch,
                        parent_ledger,
                    },
                    bounds().original,
                )
                .unwrap();
            if frame.tick == 2 {
                frame2_consumed = Some(record.metadata().consumed.clone());
            }
            Ok(record.metadata().ledger)
        },
    )
    .unwrap();
    let mut expected_consumed = BlobRefList::default();
    expected_consumed.push(ref_a).unwrap();
    expected_consumed.push(ref_b).unwrap();
    assert_eq!(frame2_consumed, Some(expected_consumed));
    let _ = std::fs::remove_dir_all(&dir);
}

fn assert_worker_handoff_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected formal native worker handoff rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
