use super::*;
use crate::{ModuleLimits, WasmExecutionUsageV1};

const DOMAIN: [u8; 32] = [1; 32];
const OUTPUT: u64 = 131_072;

fn request() -> ModuleCallRequest {
    let wasm = wat::parse_str(
        r#"(module
        (memory (export "memory") 1)
        (global $counter (mut i32) (i32.const 0))
        (func (export "alloc") (param i32) (result i32) i32.const 1024)
        (func (export "call") (param i32 i32) (result i32 i32)
            global.get $counter i32.const 1 i32.add global.set $counter
            i32.const 32 global.get $counter i32.store8
            i32.const 32 i32.const 1))"#,
    )
    .unwrap();
    ModuleCallRequest {
        module_id: "worker.test".to_owned(),
        trace_id: "tick-1".to_owned(),
        entrypoint: "call".to_owned(),
        wasm_hash: sha256_hex(&wasm),
        wasm_bytes: wasm.into(),
        input: vec![5],
        limits: ModuleLimits {
            max_mem_bytes: 16 << 20,
            max_gas: 8_000_000,
            max_output_bytes: 65_536,
            ..ModuleLimits::default()
        },
    }
}

fn prepare(r: &ModuleCallRequest) -> PreparedWorkerModuleV1 {
    PreparedWorkerModuleV1::prepare(r, OUTPUT, &DOMAIN, || false).unwrap()
}

fn observed(e: &WasmExecutor, r: &ModuleCallRequest) -> (Vec<u8>, WasmExecutionUsageV1) {
    e.call_with_observed_usage_v1(r, &mut None, |bytes| Ok(bytes.to_vec()))
        .unwrap()
}

#[test]
fn cold_and_prepared_calls_have_identical_usage_and_fresh_guest_state() {
    let mut r = request();
    let cold = bounded_executor(&r, OUTPUT).unwrap();
    assert_eq!(cold.compiled_cache.lock().unwrap().len(), 0);
    let baseline = observed(&cold, &r);
    assert_eq!(baseline.0, [1]);
    assert!(baseline.1.fuel_used > 0);
    let image = prepare(&r);
    assert!(image.image_bytes() > KEY_BYTES);
    for i in 0..2 {
        r.trace_id = format!("other-{i}");
        r.input[0] += 1;
        let hot = image.fresh_executor(&r, OUTPUT, &DOMAIN, || false).unwrap();
        assert!(hot.compiled_disk_cache.is_none());
        assert!(
            hot.compiled_cache
                .lock()
                .unwrap()
                .get(&r.wasm_hash)
                .is_some()
        );
        assert_eq!(observed(&hot, &r), baseline);
        assert_eq!(observed(&hot, &r), baseline);
    }
}

#[test]
fn scope_and_configuration_mismatch_never_publish_a_warm_executor() {
    let r = request();
    let image = prepare(&r);
    let miss = |req: &ModuleCallRequest, max, domain| {
        assert_eq!(
            image.fresh_executor(req, max, &domain, || false).err(),
            Some(PreparationError::Incompatible)
        );
    };
    miss(&r, OUTPUT, [2; 32]);
    miss(&r, OUTPUT + 1, DOMAIN);
    let mut other = request();
    other.module_id.push('2');
    miss(&other, OUTPUT, DOMAIN);
    let mut other = request();
    other.limits.max_mem_bytes *= 2;
    miss(&other, OUTPUT, DOMAIN);
    let mut other = request();
    other.limits.max_gas -= 1;
    miss(&other, OUTPUT, DOMAIN);
    let mut other = request();
    other.limits.max_output_bytes -= 1;
    miss(&other, OUTPUT, DOMAIN);
    let mut other = request();
    other.wasm_bytes = wat::parse_str("(module)").unwrap().into();
    assert_eq!(
        image
            .fresh_executor(&other, OUTPUT, &DOMAIN, || false)
            .err(),
        Some(PreparationError::Request)
    );
    other.wasm_hash = sha256_hex(&other.wasm_bytes);
    miss(&other, OUTPUT, DOMAIN);
    let next = prepare(&other);
    assert!(
        next.fresh_executor(&other, OUTPUT, &DOMAIN, || false)
            .is_ok()
    );
    assert!(image.fresh_executor(&r, OUTPUT, &DOMAIN, || false).is_ok());
}

#[test]
fn corruption_and_invalid_source_are_rejected_before_use() {
    let mut r = request();
    let mut image = prepare(&r);
    image.image[KEY_BYTES] ^= 1;
    assert_eq!(
        image.fresh_executor(&r, OUTPUT, &DOMAIN, || false).err(),
        Some(PreparationError::Corrupt)
    );
    image.image = Box::default();
    assert_eq!(
        image.fresh_executor(&r, OUTPUT, &DOMAIN, || false).err(),
        Some(PreparationError::Corrupt)
    );
    r.wasm_bytes = vec![0xff; 4].into();
    r.wasm_hash = sha256_hex(&r.wasm_bytes);
    assert_eq!(
        PreparedWorkerModuleV1::prepare(&r, OUTPUT, &DOMAIN, || false).err(),
        Some(PreparationError::Compilation)
    );
    r.limits.max_gas = 0;
    assert_eq!(
        PreparedWorkerModuleV1::prepare(&r, OUTPUT, &DOMAIN, || false).err(),
        Some(PreparationError::Request)
    );
}

#[test]
fn cancellation_before_and_after_wasmtime_does_not_poison_retries() {
    let r = request();
    let image = prepare(&r);
    for stop in 1..=5 {
        let mut polls = 0;
        assert_eq!(
            PreparedWorkerModuleV1::prepare(&r, OUTPUT, &DOMAIN, || {
                polls += 1;
                polls == stop
            })
            .err(),
            Some(PreparationError::Cancelled)
        );
    }
    for stop in 1..=4 {
        let mut polls = 0;
        assert_eq!(
            image
                .fresh_executor(&r, OUTPUT, &DOMAIN, || {
                    polls += 1;
                    polls == stop
                })
                .err(),
            Some(PreparationError::Cancelled)
        );
    }
    assert!(image.fresh_executor(&r, OUTPUT, &DOMAIN, || false).is_ok());
}
