#![allow(improper_ctypes_definitions)]

use oasis7_wasm_rule_sdk::{decode_rule_batch, rule_batch_output};
use oasis7_wasm_sdk::{
    LifecycleStage, WasmModuleLifecycle, export_wasm_module,
    wire::{ModuleCallInput, decode_input, encode_output},
};

const MAX_WIRE_BYTES: usize = 65_536;
const MAX_WIRE_ITEMS: usize = 32_768;

fn read_input_bytes(input_ptr: i32, input_len: i32) -> Vec<u8> {
    if input_ptr <= 0 || input_len <= 0 {
        panic!("invalid input slice");
    }
    let ptr = input_ptr as *const u8;
    let len = input_len as usize;
    // SAFETY: host allocates `input_len` bytes via `alloc` prior to `call`.
    unsafe { std::slice::from_raw_parts(ptr, len).to_vec() }
}

fn write_bytes_to_memory(bytes: &[u8]) -> (i32, i32) {
    let len = i32::try_from(bytes.len()).expect("output length fits i32");
    assert!(len > 0, "empty output");
    let ptr = oasis7_wasm_sdk::default_alloc(len);
    assert!(ptr > 0, "guest alloc failed");
    // SAFETY: `default_alloc` returns a writable region of at least `len` bytes.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, len as usize) };
    (ptr, len)
}

const MODULE_ID: &str = "module.rule_plan.factory_wear_v1";

fn eval_call(input: &ModuleCallInput) -> Vec<u8> {
    assert_eq!(input.ctx.module_id, MODULE_ID, "module_id mismatch");
    let tick_time = input.ctx.time;
    let batch = decode_rule_batch(input, MAX_WIRE_BYTES, MAX_WIRE_ITEMS).expect("valid rule batch");
    let mut out = Vec::with_capacity(batch.rows.len());
    for row in &batch.rows {
        assert_eq!(row.len(), 5, "factory_wear_v1 expects [built_at, current_ppm, maintenance, slots, jobs]");
        let built_at = row[0];
        let current_ppm = row[1];
        let maintenance = row[2];
        let slots = row[3];
        let jobs = row[4];
        assert!(current_ppm <= 1_000_000, "current_ppm > 1_000_000");
        assert!((1..=65_535).contains(&slots), "slots out of 1..=65_535");
        assert!(maintenance <= i64::MAX as u64, "maintenance > i64::MAX");
        assert!(jobs <= i64::MAX as u64, "jobs > i64::MAX");
        let loss = if built_at >= tick_time || current_ppm == 0 || maintenance == 0 {
            0
        } else {
            let base = (i128::from(maintenance) * 1_000).min(1_000_000);
            let util = ((i128::from(jobs) * 10_000) / i128::from(slots)).min(10_000);
            let raw_loss = (base * (10_000 + util)) / 10_000;
            (raw_loss as u64).min(current_ppm)
        };
        out.push(vec![loss]);
    }
    let output = rule_batch_output(&batch, out, 1).expect("valid rule batch output");
    encode_output(output)
}

#[derive(Default)]
struct GuestModule;

impl WasmModuleLifecycle for GuestModule {
    fn module_id(&self) -> &'static str {
        MODULE_ID
    }

    fn alloc(&mut self, len: i32) -> i32 {
        oasis7_wasm_sdk::default_alloc(len)
    }

    fn on_init(&mut self, _stage: LifecycleStage) {}

    fn on_teardown(&mut self, _stage: LifecycleStage) {}

    fn on_reduce(&mut self, _input_ptr: i32, _input_len: i32) -> (i32, i32) {
        panic!("pure rule guest does not accept reduce")
    }

    fn on_call(&mut self, input_ptr: i32, input_len: i32) -> (i32, i32) {
        let raw = read_input_bytes(input_ptr, input_len);
        let decoded = decode_input(&raw).expect("valid ModuleCallInput CBOR");
        let out = eval_call(&decoded);
        write_bytes_to_memory(&out)
    }
}

export_wasm_module!(GuestModule);
