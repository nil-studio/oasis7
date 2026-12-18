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
            assert!(ActualNativeVerifierV1::default().before(&wrong).is_err());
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
        assert!(verify_frozen_material(&body, &missing).is_err());
        let mut altered = material.clone();
        altered
            .objects
            .iter_mut()
            .find(|o| &o.content_hash == id)
            .unwrap()
            .bytes[0] ^= 1;
        assert!(verify_frozen_material(&body, &altered).is_err());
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
    assert_eq!(ctx.is_poisoned(), result.is_err());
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
    assert!(check(&token, &frozen.clone(), &anchor, limits, never, reject).is_err());
    assert!(check(&token, &frozen, &old_anchor, limits, never, reject).is_err());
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
        assert!(check(&token, &frozen, &anchor, small, never, reject).is_err());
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
            assert!(file.set_len(1).is_err());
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
    assert!(
        check(
            &token,
            &frozen,
            &anchor,
            limits,
            || {
                left -= 1;
                left == 0
            },
            reject
        )
        .is_err()
    );
    assert_eq!(left, 0);
    assert_eq!(count(), start);
}
