//! Canonical source template for the four independent `wasm32-unknown-unknown`
//! `Pure/Domain` `RulePlan` power-allocation reference guests (`A`, `B`, `C`, `D`)
//! and negative row-drop fault-injection guest (`C_drop_row`) used by `#9173` / `#9172`
//! end-to-end validation (`doc/world-runtime/runtime/runtime-integration.md#rule-plan-example`).
//!
//! These guests are strictly test-only validation fixtures (`crates/oasis7_runtime/tests/fixtures/rule_plan_four_guests_v1/`)
//! and are never registered in the 37 production builtin module release manifests.
//! Select the target variant at compile time via `--cfg rule_guest_variant="..."`:
//! - `node_a` (`module.rule_plan.power_available`): `max(supply - reserve, 0)`
//! - `node_b` (`module.rule_plan.power_demand_cap`): `min(demand, line_cap)`
//! - `node_c` (`module.rule_plan.power_allocated`): `min(available, capped_demand)`
//! - `node_d` (`module.rule_plan.power_unused_available`): `checked_sub(available, allocated)`
//! - `node_c_drop_row` (`module.rule_plan.power_allocated_drop_row`): drops final row in batch

#![allow(improper_ctypes_definitions)]

use oasis7_wasm_rule_sdk::decode_rule_batch;
#[cfg(not(rule_guest_variant = "node_c_drop_row"))]
use oasis7_wasm_rule_sdk::rule_batch_output;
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

#[cfg(any(
    rule_guest_variant = "node_a",
    not(any(
        rule_guest_variant = "node_b",
        rule_guest_variant = "node_c",
        rule_guest_variant = "node_d",
        rule_guest_variant = "node_c_drop_row"
    ))
))]
const MODULE_ID: &str = "module.rule_plan.power_available";

#[cfg(rule_guest_variant = "node_b")]
const MODULE_ID: &str = "module.rule_plan.power_demand_cap";

#[cfg(rule_guest_variant = "node_c")]
const MODULE_ID: &str = "module.rule_plan.power_allocated";

#[cfg(rule_guest_variant = "node_d")]
const MODULE_ID: &str = "module.rule_plan.power_unused_available";

#[cfg(rule_guest_variant = "node_c_drop_row")]
const MODULE_ID: &str = "module.rule_plan.power_allocated_drop_row";

#[cfg(not(rule_guest_variant = "node_c_drop_row"))]
fn eval_row(row: &[u64]) -> u64 {
    assert_eq!(row.len(), 2, "2-column input expected");
    #[cfg(any(
        rule_guest_variant = "node_a",
        not(any(
            rule_guest_variant = "node_b",
            rule_guest_variant = "node_c",
            rule_guest_variant = "node_d"
        ))
    ))]
    {
        row[0].saturating_sub(row[1])
    }
    #[cfg(any(rule_guest_variant = "node_b", rule_guest_variant = "node_c"))]
    {
        row[0].min(row[1])
    }
    #[cfg(rule_guest_variant = "node_d")]
    {
        row[0]
            .checked_sub(row[1])
            .expect("allocated exceeds available")
    }
}

#[cfg(not(rule_guest_variant = "node_c_drop_row"))]
fn eval_call(input: &ModuleCallInput) -> Vec<u8> {
    assert_eq!(input.ctx.module_id, MODULE_ID, "module_id mismatch");
    let batch =
        decode_rule_batch(input, MAX_WIRE_BYTES, MAX_WIRE_ITEMS).expect("valid rule batch");
    let mut out = Vec::with_capacity(batch.rows.len());
    for row in &batch.rows {
        out.push(vec![eval_row(row)]);
    }
    let output = rule_batch_output(&batch, out, 1).expect("valid rule batch output");
    encode_output(output)
}

#[cfg(rule_guest_variant = "node_c_drop_row")]
fn eval_call(input: &ModuleCallInput) -> Vec<u8> {
    use oasis7_wasm_sdk::wire::{ModuleEmit, ModuleOutput};
    assert_eq!(input.ctx.module_id, MODULE_ID, "module_id mismatch");
    let batch =
        decode_rule_batch(input, MAX_WIRE_BYTES, MAX_WIRE_ITEMS).expect("valid rule batch");
    let trace = input.ctx.trace_id.clone().expect("trace_id");
    let keep = batch.rows.len().saturating_sub(1);
    let mut values = Vec::with_capacity(keep);
    for (idx, row) in batch.rows.iter().take(keep).enumerate() {
        assert_eq!(row.len(), 2);
        values.push(serde_json::json!([
            batch.first + idx as u64,
            [row[0].min(row[1])]
        ]));
    }
    encode_output(ModuleOutput {
        new_state: None,
        effects: vec![],
        emits: vec![ModuleEmit {
            kind: String::from("runtime.rule_result.v1"),
            payload: serde_json::json!([1, trace, values]),
        }],
        tick_lifecycle: None,
        output_bytes: 0,
    })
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
