#![allow(improper_ctypes_definitions)]

use oasis7_wasm_rule_sdk::{decode_rule_batch, rule_batch_output};
use oasis7_wasm_sdk::{
    LifecycleStage, WasmModuleLifecycle, export_wasm_module,
    wire::{ModuleCallInput, decode_input, encode_output},
};

const MAX_WIRE_BYTES: usize = 65_536;
const MAX_WIRE_ITEMS: usize = 32_768;
const LOSS_BPS_MAX: u64 = 10_000;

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

const MODULE_ID: &str = "module.rule_plan.transit_loss_v1";

fn eval_call(input: &ModuleCallInput) -> Vec<u8> {
    assert_eq!(input.ctx.module_id, MODULE_ID, "module_id mismatch");
    let batch = decode_rule_batch(input, MAX_WIRE_BYTES, MAX_WIRE_ITEMS).expect("valid rule batch");
    let mut out = Vec::with_capacity(batch.rows.len());
    for row in &batch.rows {
        assert_eq!(
            row.len(),
            3,
            "transit_loss_v1 expects [amount, distance_km, loss_bps]"
        );
        let amount = row[0];
        let distance_km = row[1];
        let loss_bps = row[2];
        assert!(amount <= i64::MAX as u64, "amount > i64::MAX");
        assert!(distance_km <= i64::MAX as u64, "distance_km > i64::MAX");
        assert!(loss_bps <= LOSS_BPS_MAX, "loss_bps > 10_000");

        let loss = ((i128::from(amount)
            .saturating_mul(i128::from(distance_km))
            .saturating_mul(i128::from(loss_bps)))
            / 10_000)
            .clamp(0, i128::from(amount)) as u64;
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
