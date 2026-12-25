//! Canonical source template for the `SC-32` open-institution vertical exemplar
//! `wasm32-unknown-unknown` guest (`module.sc32.inst_escrow_exchange`, namespace
//! `inst.escrow_exchange`) used by `institution-migration-v1` validation
//! (`doc/world-runtime/runtime/sc32-institution-wasm-vertical-exemplar.design.md`).
//!
//! Strictly a test/verification fixture artifact (`crates/oasis7_runtime/tests/fixtures/world_runtime/institution-migration-v1/`);
//! never registered in production builtin release manifests, and never preempts
//! governance's authority to choose the single `SC-32` production pilot.

#![allow(improper_ctypes_definitions)]

use std::collections::BTreeMap;

use oasis7_wasm_sdk::{
    LifecycleStage, WasmModuleLifecycle, export_wasm_module,
    wire::{ModuleEffectIntent, ModuleOutput, empty_output, encode_output},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

const MODULE_ID: &str = "module.sc32.inst_escrow_exchange";
const NAMESPACE: &str = "inst.escrow_exchange";
const CAP_SLOT_ESCROW: &str = "escrow_hold_slot";
const CAP_SLOT_OUTBOX: &str = "outbox_notice_slot";
const EFFECT_KIND_ESCROW: &str = "escrow.hold.v1";
const EFFECT_KIND_OUTBOX: &str = "outbox.notice.v1";

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum GuestCaller {
    LegacyUnspecified,
    System { system_id: String },
    Agent { agent_id: String },
    Module { module_id: String },
}

#[derive(Debug, Clone, Deserialize)]
struct GuestContext {
    module_id: String,
    time: u64,
    #[serde(default = "default_caller")]
    caller: GuestCaller,
}

fn default_caller() -> GuestCaller {
    GuestCaller::LegacyUnspecified
}

#[derive(Debug, Clone, Deserialize)]
struct GuestCallInput {
    ctx: GuestContext,
    #[serde(default)]
    action: Option<Vec<u8>>,
    #[serde(default)]
    state: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Deserialize)]
struct GuestCommandEnvelope {
    namespace: String,
    name: String,
    schema_version: u32,
    schema_hash: String,
    payload: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DealStatusV1 {
    Offered,
    Accepted,
    Fulfilled,
    Cancelled,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct DealRecordV1 {
    counterparty: String,
    created_at_tick: u64,
    deal_id: String,
    expires_at_tick: u64,
    offer_amount: i64,
    offer_kind: String,
    proposer: String,
    request_amount: i64,
    request_kind: String,
    status: DealStatusV1,
    updated_at_tick: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct InstanceStateV1 {
    #[serde(default)]
    bound_instance_id: Option<String>,
    deals: BTreeMap<String, DealRecordV1>,
}

#[derive(Debug, Clone, Deserialize)]
struct ProposeTermsPayload {
    instance_id: String,
    deal_id: String,
    counterparty: String,
    offer_kind: String,
    offer_amount: i64,
    request_kind: String,
    request_amount: i64,
    expires_at_tick: u64,
    /// Optional negative-test probe emitting a non-conserving escrow intent so Tier-2
    /// `KernelEscrowAdapter` proves fail-closed rejection of faulty guest intents.
    #[serde(default)]
    inject_unbalanced_delta: i64,
    /// Optional untrusted self-reported caller ignored in favor of `ctx.caller`.
    #[serde(default)]
    untrusted_claimed_caller: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct DealActionPayload {
    instance_id: String,
    deal_id: String,
    #[serde(default)]
    noop_if_active: bool,
}

fn read_input_bytes(input_ptr: i32, input_len: i32) -> Vec<u8> {
    assert!(input_ptr > 0 && input_len > 0, "invalid input slice");
    // SAFETY: host allocates `input_len` bytes via `alloc` prior to `call`/`reduce`.
    unsafe { std::slice::from_raw_parts(input_ptr as *const u8, input_len as usize).to_vec() }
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

fn authenticated_agent_caller(ctx: &GuestContext) -> &str {
    match &ctx.caller {
        GuestCaller::Agent { agent_id } => agent_id.as_str(),
        GuestCaller::System { system_id } => panic!("system caller `{system_id}` not allowed"),
        GuestCaller::Module { module_id } => panic!("module caller `{module_id}` not allowed"),
        GuestCaller::LegacyUnspecified => panic!("missing host-injected caller provenance"),
    }
}

fn check_trimmed_id(label: &str, value: &str) {
    assert!(
        !value.is_empty() && value.trim() == value,
        "{label} must be non-empty without surrounding whitespace"
    );
}

fn bind_or_verify_instance_id(state: &mut InstanceStateV1, instance_id: &str) {
    check_trimmed_id("instance_id", instance_id);
    match state.bound_instance_id.as_deref() {
        Some(bound) => assert_eq!(
            bound, instance_id,
            "target_instance_mismatch: guest state bound to `{bound}`, got `{instance_id}`"
        ),
        None => state.bound_instance_id = Some(instance_id.to_string()),
    }
}

fn validate_resource_kind(kind: &str) {
    assert!(
        matches!(kind, "Electricity" | "Data"),
        "unsupported ResourceKind `{kind}`"
    );
}

fn escrow_effect(
    instance_id: &str,
    deal_id: &str,
    operation: &str,
    legs: serde_json::Value,
) -> ModuleEffectIntent {
    ModuleEffectIntent {
        kind: EFFECT_KIND_ESCROW.to_string(),
        params: json!({
            "instance_id": instance_id,
            "escrow_slot_id": deal_id,
            "operation": operation,
            "legs": legs,
            "cap_slot": CAP_SLOT_ESCROW,
        }),
        cap_ref: String::new(),
        cap_slot: Some(CAP_SLOT_ESCROW.to_string()),
    }
}

fn outbox_notice_effect(
    instance_id: &str,
    deal: &DealRecordV1,
    stage: &str,
    tick: u64,
) -> ModuleEffectIntent {
    ModuleEffectIntent {
        kind: EFFECT_KIND_OUTBOX.to_string(),
        params: json!({
            "schema": "contract_lifecycle_notice.v1",
            "instance_id": instance_id,
            "deal_id": deal.deal_id,
            "proposer": deal.proposer,
            "counterparty": deal.counterparty,
            "stage": stage,
            "offer_kind": deal.offer_kind,
            "offer_amount": deal.offer_amount,
            "request_kind": deal.request_kind,
            "request_amount": deal.request_amount,
            "tick": tick,
        }),
        cap_ref: String::new(),
        cap_slot: Some(CAP_SLOT_OUTBOX.to_string()),
    }
}

fn finish_mutation(state: &InstanceStateV1, effects: Vec<ModuleEffectIntent>) -> ModuleOutput {
    let encoded_state = serde_cbor::to_vec(state).expect("encode instance state CBOR");
    let output_bytes = encoded_state.len() as u64;
    ModuleOutput {
        new_state: Some(encoded_state),
        effects,
        emits: Vec::new(),
        tick_lifecycle: None,
        output_bytes,
    }
}

fn eval_command(input: &GuestCallInput) -> ModuleOutput {
    assert_eq!(input.ctx.module_id, MODULE_ID, "module_id mismatch");
    let caller = authenticated_agent_caller(&input.ctx).to_string();
    let tick = input.ctx.time;

    let raw_action = input.action.as_deref().expect("command envelope required");
    let envelope: GuestCommandEnvelope =
        serde_cbor::from_slice(raw_action).expect("decode ModuleCommandEnvelope CBOR");
    assert_eq!(envelope.namespace, NAMESPACE, "command namespace mismatch");
    assert_eq!(
        envelope.schema_version, 1,
        "command schema_version mismatch"
    );
    assert!(
        !envelope.schema_hash.is_empty(),
        "command schema_hash required"
    );

    let mut state: InstanceStateV1 = match input.state.as_deref() {
        None | Some(&[]) => InstanceStateV1::default(),
        Some(bytes) => serde_cbor::from_slice(bytes).expect("decode InstanceStateV1 CBOR"),
    };

    match envelope.name.as_str() {
        "inspect_noop" => empty_output(),
        "propose_terms" => {
            let cmd: ProposeTermsPayload =
                serde_json::from_slice(&envelope.payload).expect("decode ProposeTermsPayload");
            let _ignored_self_reported_caller = cmd.untrusted_claimed_caller.as_deref();
            bind_or_verify_instance_id(&mut state, &cmd.instance_id);
            check_trimmed_id("deal_id", &cmd.deal_id);
            check_trimmed_id("counterparty", &cmd.counterparty);
            assert_ne!(caller, cmd.counterparty, "self-dealing forbidden");
            assert!(
                cmd.offer_amount > 0 && cmd.request_amount > 0,
                "amounts must be positive"
            );
            assert!(cmd.expires_at_tick > tick, "deal already expired");
            validate_resource_kind(&cmd.offer_kind);
            validate_resource_kind(&cmd.request_kind);
            assert!(
                !state.deals.contains_key(&cmd.deal_id),
                "duplicate deal_id in instance"
            );

            let deal = DealRecordV1 {
                counterparty: cmd.counterparty,
                created_at_tick: tick,
                deal_id: cmd.deal_id.clone(),
                expires_at_tick: cmd.expires_at_tick,
                offer_amount: cmd.offer_amount,
                offer_kind: cmd.offer_kind.clone(),
                proposer: caller.clone(),
                request_amount: cmd.request_amount,
                request_kind: cmd.request_kind,
                status: DealStatusV1::Offered,
                updated_at_tick: tick,
            };
            let escrow_credit = cmd
                .offer_amount
                .checked_add(cmd.inject_unbalanced_delta)
                .expect("escrow credit overflow");
            let hold = escrow_effect(
                &cmd.instance_id,
                &cmd.deal_id,
                "hold",
                json!([
                    {
                        "account_id": format!("agent:{caller}"),
                        "resource_kind": cmd.offer_kind,
                        "delta": -cmd.offer_amount,
                    },
                    {
                        "account_id": format!("escrow:{}", cmd.deal_id),
                        "resource_kind": cmd.offer_kind,
                        "delta": escrow_credit,
                    }
                ]),
            );
            let notice = outbox_notice_effect(&cmd.instance_id, &deal, "offered", tick);
            state.deals.insert(cmd.deal_id, deal);
            finish_mutation(&state, vec![hold, notice])
        }
        "accept_terms" => {
            let cmd: DealActionPayload =
                serde_json::from_slice(&envelope.payload).expect("decode DealActionPayload");
            bind_or_verify_instance_id(&mut state, &cmd.instance_id);
            check_trimmed_id("deal_id", &cmd.deal_id);
            let deal = state.deals.get_mut(&cmd.deal_id).expect("deal not found");
            assert_eq!(deal.status, DealStatusV1::Offered, "deal is not Offered");
            assert!(tick <= deal.expires_at_tick, "deal has expired");
            assert_eq!(caller, deal.counterparty, "only counterparty may accept");

            deal.status = DealStatusV1::Accepted;
            deal.updated_at_tick = tick;
            let hold = escrow_effect(
                &cmd.instance_id,
                &deal.deal_id,
                "hold",
                json!([
                    {
                        "account_id": format!("agent:{caller}"),
                        "resource_kind": deal.request_kind,
                        "delta": -deal.request_amount,
                    },
                    {
                        "account_id": format!("escrow:{}", deal.deal_id),
                        "resource_kind": deal.request_kind,
                        "delta": deal.request_amount,
                    }
                ]),
            );
            let notice = outbox_notice_effect(&cmd.instance_id, deal, "accepted", tick);
            finish_mutation(&state, vec![hold, notice])
        }
        "settle_escrow" => {
            let cmd: DealActionPayload =
                serde_json::from_slice(&envelope.payload).expect("decode DealActionPayload");
            bind_or_verify_instance_id(&mut state, &cmd.instance_id);
            check_trimmed_id("deal_id", &cmd.deal_id);
            let deal = state.deals.get_mut(&cmd.deal_id).expect("deal not found");
            assert_eq!(deal.status, DealStatusV1::Accepted, "deal is not Accepted");
            assert!(
                caller == deal.proposer || caller == deal.counterparty,
                "caller is not a party to deal"
            );

            deal.status = DealStatusV1::Fulfilled;
            deal.updated_at_tick = tick;
            let settle = escrow_effect(
                &cmd.instance_id,
                &deal.deal_id,
                "settle",
                json!([
                    {
                        "account_id": format!("escrow:{}", deal.deal_id),
                        "resource_kind": deal.offer_kind,
                        "delta": -deal.offer_amount,
                    },
                    {
                        "account_id": format!("agent:{}", deal.counterparty),
                        "resource_kind": deal.offer_kind,
                        "delta": deal.offer_amount,
                    },
                    {
                        "account_id": format!("escrow:{}", deal.deal_id),
                        "resource_kind": deal.request_kind,
                        "delta": -deal.request_amount,
                    },
                    {
                        "account_id": format!("agent:{}", deal.proposer),
                        "resource_kind": deal.request_kind,
                        "delta": deal.request_amount,
                    }
                ]),
            );
            let notice = outbox_notice_effect(&cmd.instance_id, deal, "fulfilled", tick);
            finish_mutation(&state, vec![settle, notice])
        }
        "cancel_or_expire" => {
            let cmd: DealActionPayload =
                serde_json::from_slice(&envelope.payload).expect("decode DealActionPayload");
            check_trimmed_id("instance_id", &cmd.instance_id);
            check_trimmed_id("deal_id", &cmd.deal_id);
            if let Some(bound) = state.bound_instance_id.as_deref() {
                assert_eq!(
                    bound, cmd.instance_id,
                    "target_instance_mismatch: guest state bound to `{bound}`, got `{}`",
                    cmd.instance_id
                );
            }
            let Some(deal) = state.deals.get_mut(&cmd.deal_id) else {
                return empty_output();
            };
            if cmd.noop_if_active && tick <= deal.expires_at_tick {
                return empty_output();
            }
            match deal.status {
                DealStatusV1::Offered => {
                    let stage = if tick > deal.expires_at_tick {
                        deal.status = DealStatusV1::Expired;
                        "expired"
                    } else {
                        assert_eq!(
                            caller, deal.proposer,
                            "only proposer may cancel before expiry"
                        );
                        deal.status = DealStatusV1::Cancelled;
                        "cancelled"
                    };
                    deal.updated_at_tick = tick;
                    let release = escrow_effect(
                        &cmd.instance_id,
                        &deal.deal_id,
                        "release",
                        json!([
                            {
                                "account_id": format!("escrow:{}", deal.deal_id),
                                "resource_kind": deal.offer_kind,
                                "delta": -deal.offer_amount,
                            },
                            {
                                "account_id": format!("agent:{}", deal.proposer),
                                "resource_kind": deal.offer_kind,
                                "delta": deal.offer_amount,
                            }
                        ]),
                    );
                    let notice = outbox_notice_effect(&cmd.instance_id, deal, stage, tick);
                    finish_mutation(&state, vec![release, notice])
                }
                DealStatusV1::Accepted => {
                    assert!(
                        caller == deal.proposer || caller == deal.counterparty,
                        "caller is not a party to deal"
                    );
                    deal.status = if tick > deal.expires_at_tick {
                        DealStatusV1::Expired
                    } else {
                        DealStatusV1::Cancelled
                    };
                    let stage = if deal.status == DealStatusV1::Expired {
                        "expired"
                    } else {
                        "cancelled"
                    };
                    deal.updated_at_tick = tick;
                    let release = escrow_effect(
                        &cmd.instance_id,
                        &deal.deal_id,
                        "release",
                        json!([
                            {
                                "account_id": format!("escrow:{}", deal.deal_id),
                                "resource_kind": deal.offer_kind,
                                "delta": -deal.offer_amount,
                            },
                            {
                                "account_id": format!("agent:{}", deal.proposer),
                                "resource_kind": deal.offer_kind,
                                "delta": deal.offer_amount,
                            },
                            {
                                "account_id": format!("escrow:{}", deal.deal_id),
                                "resource_kind": deal.request_kind,
                                "delta": -deal.request_amount,
                            },
                            {
                                "account_id": format!("agent:{}", deal.counterparty),
                                "resource_kind": deal.request_kind,
                                "delta": deal.request_amount,
                            }
                        ]),
                    );
                    let notice = outbox_notice_effect(&cmd.instance_id, deal, stage, tick);
                    finish_mutation(&state, vec![release, notice])
                }
                DealStatusV1::Fulfilled | DealStatusV1::Cancelled | DealStatusV1::Expired => {
                    empty_output()
                }
            }
        }
        other => panic!("unsupported inst.escrow_exchange command `{other}`"),
    }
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

    fn on_reduce(&mut self, input_ptr: i32, input_len: i32) -> (i32, i32) {
        let raw = read_input_bytes(input_ptr, input_len);
        let decoded: GuestCallInput =
            serde_cbor::from_slice(&raw).expect("valid ModuleCallInput CBOR");
        let out = encode_output(eval_command(&decoded));
        write_bytes_to_memory(&out)
    }

    fn on_call(&mut self, input_ptr: i32, input_len: i32) -> (i32, i32) {
        self.on_reduce(input_ptr, input_len)
    }
}

export_wasm_module!(GuestModule);
