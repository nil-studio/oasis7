//! Same sealed libtest image and an actual Store. The fixture has no
//! production dispatch path, process quota protocol or execution grant.
use super::*;
use oasis7_wasm_abi::{ModuleCallRequest, ModuleRegistry};
use oasis7_wasm_executor::{
    WasmExecutionUsageV1, WasmExecutor, WasmExecutorConfig,
    worker_usage_frame::{
        UsageBodyErrorV1, UsageFrameErrorV1, read_usage_body_v1, usage_body_len_v1,
        write_usage_body_v1,
    },
};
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
        _ => {
            subprocess_for(INVOCATION, &std::env::current_exe().unwrap(), "scoped", &[]);
        }
    }
}

// Mirror the field order of NativeBoundRequestV1. The parent borrows
// the descriptor from the signed original; the child owns decoded bytes.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Bound<R, D> {
    request: R,
    descriptor: D,
}

const RAW: usize = 71;
const RECEIPT: &str = "native-usage-response=";

fn measured() {
    use crate::native_environment_capture::worker::ActualNativeVerifierV1;
    let mut bytes = Vec::new();
    std::io::stdin()
        .take((8 << 20) + 1)
        .read_to_end(&mut bytes)
        .unwrap();
    assert!(bytes.len() <= 8 << 20);
    let Bound {
        request,
        descriptor,
    }: Bound<ModuleCallRequest, Vec<u8>> = serde_cbor::from_slice(&bytes).unwrap();
    let mut verifier = ActualNativeVerifierV1::default();
    let guard = verifier.before(&descriptor).unwrap();
    assert_eq!(
        request.wasm_bytes.as_ref(),
        wasm_fixture::WASM_EXECUTOR_TEST_MODULE
    );
    assert_eq!(
        request.wasm_hash,
        hex::encode(Sha256::digest(request.wasm_bytes.as_ref()))
    );
    assert_eq!(request.limits.max_emits, 2);
    assert_eq!(request.limits.max_call_rate, 1);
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
        request.wasm_bytes.last_chunk::<RAW>().unwrap().as_slice()
    );
    let mut frame = vec![0];
    frame.extend_from_slice(&usage_body_len_v1(usage.output_bytes).unwrap().to_be_bytes());
    write_usage_body_v1(&mut frame, Sha256::digest(&bytes).into(), &output, usage).unwrap();
    // Hex keeps the worker response separate from libtest's own stdout.
    println!("\n{RECEIPT}{}", hex::encode(frame));
}

fn verify_body(
    body: &[u8],
    input: &[u8],
    request: &ModuleCallRequest,
    admit: impl FnMut(u64) -> bool,
) -> Result<WasmExecutionUsageV1, UsageBodyErrorV1> {
    let mut raw = [0; RAW];
    let mut reader = body;
    let usage = read_usage_body_v1(
        &mut reader,
        body.len() as u64,
        Sha256::digest(input).into(),
        request.limits.max_gas,
        request.limits.max_output_bytes,
        &mut raw,
        admit,
    )?;
    assert!(reader.is_empty());
    assert_eq!(&raw, request.wasm_bytes.last_chunk::<RAW>().unwrap());
    assert_eq!(usage.output_bytes, RAW as u64);
    assert!((1..usage.fuel_limit).contains(&usage.fuel_used));
    Ok(usage)
}

fn round_trip<C: FnMut() -> bool>(
    image: &Path,
    descriptor: &[u8],
    request: &ModuleCallRequest,
    ctx: &mut ControlPageContext<'_, C>,
) -> WasmExecutionUsageV1 {
    let input = serde_cbor::to_vec(&Bound {
        request,
        descriptor,
    })
    .unwrap();
    let stdout = subprocess_for(INVOCATION, image, "measured", &input);
    let mut lines = stdout.lines().filter_map(|line| line.strip_prefix(RECEIPT));
    let encoded = lines.next().unwrap();
    assert!(lines.next().is_none());
    let len = usage_body_len_v1(RAW as u64).unwrap();
    assert_eq!(encoded.len(), 2 * (9 + len as usize));
    let frame = hex::decode(encoded).unwrap();
    assert_eq!(frame[0], 0);
    assert_eq!(&frame[1..9], &len.to_be_bytes());
    let body = &frame[9..];

    let mut other = descriptor.to_vec();
    other[0] ^= 1;
    for wrong in [
        serde_cbor::to_vec(request).unwrap(),
        serde_cbor::to_vec(&Bound {
            request,
            descriptor: other.as_slice(),
        })
        .unwrap(),
    ] {
        assert!(matches!(
            verify_body(body, &wrong, request, |_| true),
            Err(UsageBodyErrorV1::Frame(UsageFrameErrorV1::Request))
        ));
    }
    let mut changed = body.to_vec();
    *changed.last_mut().unwrap() ^= 1;
    assert!(matches!(
        verify_body(&changed, &input, request, |_| true),
        Err(UsageBodyErrorV1::Frame(UsageFrameErrorV1::Output))
    ));
    assert!(matches!(
        verify_body(body, &input, request, |n| n != 0),
        Err(UsageBodyErrorV1::Interrupted)
    ));
    let mut final_check = false;
    let usage = verify_body(body, &input, request, |n| {
        final_check |= n == 0;
        ctx.charge_work(1, n).is_ok()
    })
    .unwrap();
    assert!(final_check);
    usage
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
    let snapshot =
        oasis7_world_state::codec::snapshot_from_cbor(token.bytes_for(frozen.material()).unwrap())
            .unwrap();
    // Resolve bytes and limits from this exact test snapshot. The call itself
    // is synthetic and is not proof that any production invocation was approved.
    let registry = &snapshot.module_registry;
    let version = &registry.active["m.wasm"];
    let key = ModuleRegistry::record_key("m.wasm", version);
    let manifest = &registry.records[&key].manifest;
    assert_eq!(manifest.module_id, "m.wasm");
    assert_eq!(&manifest.version, version);
    assert!(manifest.exports.iter().any(|name| name == "call"));
    let request = ModuleCallRequest {
        module_id: manifest.module_id.clone(),
        wasm_hash: manifest.wasm_hash.clone(),
        trace_id: "signed-native-test".into(),
        entrypoint: "call".into(),
        input: vec![0],
        limits: manifest.limits.clone(),
        wasm_bytes: std::sync::Arc::from(
            snapshot.module_artifact_bytes[&manifest.wasm_hash].as_slice(),
        ),
    };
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
                    let receipt = match case {
                        Case::Success | Case::LateCancel => {
                            let path = format!("/proc/self/fd/{}", file.as_raw_fd());
                            Some(round_trip(Path::new(&path), descriptor, &request, active))
                        }
                        Case::Refusal => return Err(ControlPageError::Invalid("consumer refused")),
                        Case::Suppressed => {
                            assert!(active.charge_work(u64::MAX, 0).is_err());
                            None
                        }
                        Case::Unwind => panic!("consumer unwind"),
                    };
                    // Cancellation is armed only after successful receipt validation.
                    done.set(receipt.is_some());
                    Ok(receipt)
                },
            )
        }));
        match case {
            Case::Success => {
                let usage = outcome.unwrap().unwrap().unwrap();
                assert_eq!(usage.fuel_limit, request.limits.max_gas);
                assert_eq!(usage.output_bytes, RAW as u64);
            }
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
