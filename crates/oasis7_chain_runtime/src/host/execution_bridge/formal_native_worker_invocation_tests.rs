//! Same sealed libtest image and an actual Store. The fixture has no
//! production dispatch path, process quota protocol or execution grant.
use super::*;
use oasis7_wasm_abi::{ModuleCallRequest, ModuleLimits};
use oasis7_wasm_executor::{WasmExecutor, WasmExecutorConfig};
use sha2::{Digest, Sha256};
use std::{cell::Cell, panic::AssertUnwindSafe, path::Path};

const INVOCATION: &str = concat!(module_path!(), "::signed_frozen_scopes_measured_guest");

#[test]
fn signed_frozen_scopes_measured_guest() {
    match std::env::var(MODE).as_deref() {
        Ok("measured") => {
            measured();
            println!("finished-measured");
        }
        Ok("scoped") => {
            scoped();
            println!("finished-scoped");
        }
        _ => subprocess_for(INVOCATION, &std::env::current_exe().unwrap(), "scoped", &[]),
    }
}

fn measured() {
    use crate::native_environment_capture::worker::ActualNativeVerifierV1;
    let mut bytes = Vec::new();
    std::io::stdin()
        .take((8 << 20) + 1)
        .read_to_end(&mut bytes)
        .unwrap();
    assert!(bytes.len() <= 8 << 20);
    let (descriptor, wasm): (Vec<u8>, Vec<u8>) = serde_cbor::from_slice(&bytes).unwrap();
    let mut verifier = ActualNativeVerifierV1::default();
    let guard = verifier.before(&descriptor).unwrap();
    assert_eq!(wasm.as_slice(), wasm_fixture::WASM_EXECUTOR_TEST_MODULE);
    let request = ModuleCallRequest {
        module_id: "m.wasm".into(),
        wasm_hash: hex::encode(Sha256::digest(&wasm)),
        trace_id: "signed-native-test".into(),
        entrypoint: "call".into(),
        input: vec![0],
        limits: ModuleLimits {
            max_mem_bytes: 65536,
            max_gas: 1024,
            max_output_bytes: 1024,
            ..Default::default()
        },
        wasm_bytes: std::sync::Arc::from(wasm),
    };
    let executor = WasmExecutor::new_for_bounded_worker_v1(WasmExecutorConfig::default()).unwrap();
    let (output, usage) = executor
        .call_with_trusted_usage_v1(&request, |raw| Ok(raw.to_vec()))
        .unwrap();
    verifier.after(&descriptor, &guard).unwrap();
    assert_eq!(usage.fuel_limit, request.limits.max_gas);
    assert!((1..usage.fuel_limit).contains(&usage.fuel_used));
    assert_eq!(usage.output_bytes, output.len() as u64);
    // The fixture returns the 71 byte data segment at the end of this module.
    assert_eq!(
        output.as_slice(),
        request.wasm_bytes.last_chunk::<71>().unwrap().as_slice()
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Success,
    Refusal,
    Suppressed,
    LateCancel,
    Unwind,
}

fn scoped() {
    let native = crate::native_environment_capture::capture(|_, _| Ok(())).unwrap();
    let (world, anchor) = wasm_fixture::world_and_anchor_with_native(Some(&native));
    let frozen = freeze(&world, &anchor, Some(&native));
    let token = VerifiedFrozenSnapshot::new(&frozen, anchor.authority(), anchor.head()).unwrap();
    let snapshot: Snapshot =
        serde_cbor::from_slice(token.bytes_for(frozen.material()).unwrap()).unwrap();
    let hash = hex::encode(Sha256::digest(wasm_fixture::WASM_EXECUTOR_TEST_MODULE));
    let wasm = &snapshot.module_artifact_bytes[&hash];
    let image = native.components[0].byte_len;
    let memory = MemoryBudget::new(image as usize + (256 << 20), 0).unwrap();
    let fds = || std::fs::read_dir("/proc/self/fd").unwrap().count();
    let start = fds();
    for case in [
        Case::Success,
        Case::Refusal,
        Case::Suppressed,
        Case::LateCancel,
        Case::Unwind,
    ] {
        let mut io = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let done = Cell::new(false);
        let held = Cell::new(false);
        let mut ctx = ControlPageContext::new(
            &memory,
            &mut io,
            CanonicalCborWorkV1 {
                visits_remaining: 1 << 30,
                bytes_remaining: 32 << 30,
                max_depth: 64,
                max_map_keys: 256,
                max_key_bytes: 4096,
            },
            100_000,
            || {
                if done.get() {
                    held.set(memory.used() >= image as usize);
                    return case == Case::LateCancel;
                }
                false
            },
        )
        .unwrap();
        let baseline = memory.used();
        let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| {
            with_native_input(
                &token,
                &frozen,
                anchor.authority(),
                anchor.head(),
                image,
                &mut ctx,
                |executable, active| {
                    let WorkerExecutableV1::NativeBoundSealedFd { file, descriptor } = executable
                    else {
                        panic!("unexpected executable")
                    };
                    active.charge_work(1, 1)?;
                    assert!(active.memory_budget().used() >= baseline + image as usize);
                    match case {
                        Case::Success => {
                            let path = format!("/proc/self/fd/{}", file.as_raw_fd());
                            let input = serde_cbor::to_vec(&(descriptor, wasm)).unwrap();
                            subprocess_for(INVOCATION, Path::new(&path), "measured", &input);
                        }
                        Case::Refusal => return Err(ControlPageError::Invalid("consumer refused")),
                        Case::Suppressed => assert!(active.charge_work(u64::MAX, 0).is_err()),
                        Case::Unwind => panic!("consumer unwind"),
                        Case::LateCancel => {}
                    }
                    done.set(true);
                    Ok(17)
                },
            )
        }));
        match case {
            Case::Success => assert_eq!(outcome.unwrap().unwrap(), 17),
            Case::Refusal => assert!(matches!(
                outcome.unwrap(),
                Err(ControlPageError::Invalid("consumer refused"))
            )),
            Case::Suppressed => {
                assert!(matches!(outcome.unwrap(), Err(ControlPageError::Poisoned)))
            }
            Case::LateCancel => assert!(matches!(
                outcome.unwrap(),
                Err(ControlPageError::Value(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled
                ))
            )),
            Case::Unwind => assert_eq!(
                outcome.unwrap_err().downcast_ref::<&str>(),
                Some(&"consumer unwind")
            ),
        }
        if matches!(case, Case::Success | Case::LateCancel) {
            assert!(held.get());
        }
        assert_eq!(ctx.is_poisoned(), case != Case::Success);
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
        assert_eq!(fds(), start);
    }
}
