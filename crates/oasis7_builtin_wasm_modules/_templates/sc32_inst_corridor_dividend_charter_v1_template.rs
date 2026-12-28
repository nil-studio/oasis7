//! Canonical source template for the `SC-32` Peacetime Co-op Institution #2
//! (**Corridor Dividend Charter**) `wasm32-unknown-unknown` guest
//! (`module.sc32.inst_corridor_dividend_charter`, namespace
//! `inst.corridor_dividend_charter.v1`) used by `P3` Phase-2 verification
//! (`doc/world-runtime/runtime/sc32-institution-wasm-vertical-exemplar.design.md` §10.3).
//!
//! Design invariants:
//! - Single charter escrow slot (`charter:{charter_id}`) with dual subledgers
//!   (`pledged_principal` + `fee_pool`) requiring zero `WorldState` top-level fields
//!   and zero relaxation of Tier-2 `KernelEscrowAdapter` authorization rules.
//! - Public free-passage redline: declares only `escrow.hold.v1` and `outbox.notice.v1`
//!   capability slots and never intercepts spatial movement or charges non-consenting
//!   passersby.
//! - Single-step combined `retire_charter`: atomically sweeps any positive `fee_pool`
//!   currencies via deterministic zero-dust `Settle` intents and refunds `100%` of
//!   shareholder `pledged_principal` via `Release` in the same transaction.
//! - Strictly a test/verification fixture artifact; never auto-registered in genesis
//!   `builtin_module_manifest_map.txt`, preserving governance pilot authority.

#![allow(improper_ctypes_definitions)]

use std::collections::{BTreeMap, BTreeSet};

use oasis7_wasm_sdk::{
    LifecycleStage, WasmModuleLifecycle, export_wasm_module,
    wire::{ModuleEffectIntent, ModuleOutput, empty_output, encode_output},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

const MODULE_ID: &str = "module.sc32.inst_corridor_dividend_charter";
const NAMESPACE: &str = "inst.corridor_dividend_charter.v1";
const CAP_SLOT_ESCROW: &str = "escrow_hold_slot";
const CAP_SLOT_OUTBOX: &str = "outbox_notice_slot";
const EFFECT_KIND_ESCROW: &str = "escrow.hold.v1";
const EFFECT_KIND_OUTBOX: &str = "outbox.notice.v1";

const TOTAL_BASIS_POINTS: u32 = 10_000;
const MAX_CHARTER_SHAREHOLDERS: usize = 8;
const MAX_ESCROW_AUTHORIZED_PARTIES: usize = 32;
const MAX_ESCROW_IDENTIFIER_BYTES: usize = 256;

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
enum CharterStatusV1 {
    Pledging,
    Active,
    Retired,
}

impl CharterStatusV1 {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Pledging => "pledging",
            Self::Active => "active",
            Self::Retired => "retired",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ShareholderSpecV1 {
    bps: u16,
    pledge_kind: String,
    pledge_amount: i64,
    pledged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CharterRecordV1 {
    authorized_parties: BTreeSet<String>,
    charter_id: String,
    checkpoint_seq: u64,
    created_at_tick: u64,
    fee_pool: BTreeMap<String, i64>,
    founder: String,
    pledged_principal: BTreeMap<String, BTreeMap<String, i64>>,
    shareholders: BTreeMap<String, ShareholderSpecV1>,
    status: CharterStatusV1,
    updated_at_tick: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct InstanceStateV1 {
    #[serde(default)]
    bound_instance_id: Option<String>,
    charters: BTreeMap<String, CharterRecordV1>,
}

#[derive(Debug, Clone, Deserialize)]
struct ShareholderInputV1 {
    agent_id: String,
    bps: u16,
    pledge_kind: String,
    pledge_amount: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct RegisterCharterPayload {
    instance_id: String,
    charter_id: String,
    shareholders: Vec<ShareholderInputV1>,
    /// Optional untrusted self-reported caller ignored in favor of host-injected `ctx.caller`.
    #[serde(default)]
    untrusted_claimed_caller: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct PledgeCorridorStockPayload {
    instance_id: String,
    charter_id: String,
    /// Optional negative-test probe emitting a non-conserving escrow credit so Tier-2
    /// `KernelEscrowAdapter` proves fail-closed rejection of faulty guest intents.
    #[serde(default)]
    inject_unbalanced_delta: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct ContributeVoluntaryFeePayload {
    instance_id: String,
    charter_id: String,
    resource_kind: String,
    amount: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct DistributeCheckpointDividendPayload {
    instance_id: String,
    charter_id: String,
    resource_kind: String,
}

#[derive(Debug, Clone, Deserialize)]
struct RetireCharterPayload {
    instance_id: String,
    charter_id: String,
}

struct DividendRow {
    agent_id: String,
    payout: i64,
    rem: i64,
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
        !value.is_empty() && value.trim() == value && value.len() <= MAX_ESCROW_IDENTIFIER_BYTES,
        "{label} must be non-empty, trimmed, and <= {MAX_ESCROW_IDENTIFIER_BYTES} bytes"
    );
}

fn charter_slot_id(charter_id: &str) -> String {
    let slot_id = format!("charter:{charter_id}");
    assert!(
        slot_id.len() <= MAX_ESCROW_IDENTIFIER_BYTES,
        "escrow_slot_id exceeds MAX_ESCROW_IDENTIFIER_BYTES"
    );
    slot_id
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

fn assert_charter_subledger_invariants(charter: &CharterRecordV1) {
    let bps_sum: u32 = charter
        .shareholders
        .values()
        .map(|s| u32::from(s.bps))
        .sum();
    assert_eq!(bps_sum, TOTAL_BASIS_POINTS, "shareholder bps sum != 10_000");
    assert!(
        (1..=MAX_CHARTER_SHAREHOLDERS).contains(&charter.shareholders.len()),
        "shareholders count out of bounds"
    );
    assert!(
        charter.authorized_parties.len() <= MAX_ESCROW_AUTHORIZED_PARTIES,
        "authorized_parties exceeds MAX_ESCROW_AUTHORIZED_PARTIES"
    );
    for amount in charter.fee_pool.values() {
        assert!(*amount >= 0, "negative fee_pool balance");
    }
    match charter.status {
        CharterStatusV1::Pledging => {
            assert!(
                charter.fee_pool.values().all(|&v| v == 0),
                "fee_pool must be zero while Pledging"
            );
            for (agent_id, spec) in &charter.shareholders {
                let recorded = charter
                    .pledged_principal
                    .get(agent_id)
                    .and_then(|m| m.get(&spec.pledge_kind))
                    .copied()
                    .unwrap_or(0);
                let expected = if spec.pledged { spec.pledge_amount } else { 0 };
                assert_eq!(
                    recorded, expected,
                    "pledged_principal mismatch while Pledging"
                );
            }
        }
        CharterStatusV1::Active => {
            for (agent_id, spec) in &charter.shareholders {
                assert!(spec.pledged, "Active charter has unpledged shareholder");
                assert!(
                    charter.authorized_parties.contains(agent_id),
                    "Active shareholder missing from authorized_parties"
                );
                let recorded = charter
                    .pledged_principal
                    .get(agent_id)
                    .and_then(|m| m.get(&spec.pledge_kind))
                    .copied()
                    .unwrap_or(0);
                assert_eq!(
                    recorded, spec.pledge_amount,
                    "Active charter principal mismatch"
                );
            }
        }
        CharterStatusV1::Retired => {
            assert!(
                charter.fee_pool.values().all(|&v| v == 0),
                "Retired charter must have zero fee_pool"
            );
            assert!(
                charter.pledged_principal.is_empty(),
                "Retired charter must have empty pledged_principal"
            );
        }
    }
}

fn escrow_effect(
    instance_id: &str,
    slot_id: &str,
    operation: &str,
    legs: serde_json::Value,
) -> ModuleEffectIntent {
    ModuleEffectIntent {
        kind: EFFECT_KIND_ESCROW.to_string(),
        params: json!({
            "instance_id": instance_id,
            "escrow_slot_id": slot_id,
            "operation": operation,
            "legs": legs,
            "cap_slot": CAP_SLOT_ESCROW,
        }),
        cap_ref: String::new(),
        cap_slot: Some(CAP_SLOT_ESCROW.to_string()),
    }
}

fn outbox_effect(params: serde_json::Value) -> ModuleEffectIntent {
    ModuleEffectIntent {
        kind: EFFECT_KIND_OUTBOX.to_string(),
        params,
        cap_ref: String::new(),
        cap_slot: Some(CAP_SLOT_OUTBOX.to_string()),
    }
}

/// Computes deterministic zero-dust dividend payouts:
/// `q_i = floor(pool * bps_i / 10_000)`, `r_i = (pool * bps_i) % 10_000`,
/// and assigns `+1` to the first `R = pool - sum(q_i)` shareholders sorted by
/// `((-r_i), agent_id_asc)`. Guarantees `sum(d_i) == pool` with zero dust.
fn compute_zero_dust_dividend(
    pool: i64,
    shareholders: &BTreeMap<String, ShareholderSpecV1>,
) -> BTreeMap<String, i64> {
    assert!(pool > 0, "dividend pool must be positive");
    let p = i128::from(pool);
    let mut rows: Vec<DividendRow> = shareholders
        .iter()
        .map(|(agent_id, spec)| {
            let prod = p * i128::from(spec.bps);
            let payout = i64::try_from(prod / i128::from(TOTAL_BASIS_POINTS))
                .expect("dividend quotient fits i64");
            let rem = (prod % i128::from(TOTAL_BASIS_POINTS)) as i64;
            DividendRow {
                agent_id: agent_id.clone(),
                payout,
                rem,
            }
        })
        .collect();

    let base_sum: i64 = rows.iter().fold(0i64, |acc, r| {
        acc.checked_add(r.payout).expect("sum fits i64")
    });
    let remainder_units = usize::try_from(pool.checked_sub(base_sum).expect("remainder underflow"))
        .expect("non-negative remainder");
    assert!(
        remainder_units < rows.len(),
        "remainder_units must be strictly less than shareholder count"
    );

    rows.sort_by(|a, b| b.rem.cmp(&a.rem).then_with(|| a.agent_id.cmp(&b.agent_id)));
    for row in rows.iter_mut().take(remainder_units) {
        row.payout = row.payout.checked_add(1).expect("payout overflow");
    }

    let mut allocations = BTreeMap::new();
    let mut total_distributed = 0i64;
    for row in rows {
        total_distributed = total_distributed
            .checked_add(row.payout)
            .expect("total_distributed overflow");
        allocations.insert(row.agent_id, row.payout);
    }
    assert_eq!(total_distributed, pool, "dividend conservation violation");
    allocations
}

fn build_dividend_settlement_effects(
    instance_id: &str,
    slot_id: &str,
    charter: &mut CharterRecordV1,
    resource_kind: &str,
    pool: i64,
    trigger: &str,
    tick: u64,
) -> (ModuleEffectIntent, ModuleEffectIntent) {
    let allocations = compute_zero_dust_dividend(pool, &charter.shareholders);
    charter.fee_pool.insert(resource_kind.to_string(), 0);
    charter.checkpoint_seq = charter.checkpoint_seq.saturating_add(1);

    let mut legs = Vec::with_capacity(1 + allocations.len());
    legs.push(json!({
        "account_id": format!("escrow:{slot_id}"),
        "resource_kind": resource_kind,
        "delta": -pool,
    }));
    for (agent_id, payout) in &allocations {
        if *payout > 0 {
            legs.push(json!({
                "account_id": format!("agent:{agent_id}"),
                "resource_kind": resource_kind,
                "delta": *payout,
            }));
        }
    }
    let settle = escrow_effect(
        instance_id,
        slot_id,
        "settle",
        serde_json::Value::Array(legs),
    );
    let notice = outbox_effect(json!({
        "schema": "corridor_dividend_checkpoint.v1",
        "instance_id": instance_id,
        "charter_id": charter.charter_id,
        "checkpoint_seq": charter.checkpoint_seq,
        "trigger": trigger,
        "resource_kind": resource_kind,
        "pool_distributed": pool,
        "allocations": allocations,
        "tick": tick,
    }));
    (settle, notice)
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
        "register_charter" => {
            let cmd: RegisterCharterPayload =
                serde_json::from_slice(&envelope.payload).expect("decode RegisterCharterPayload");
            let _ignored_untrusted_caller = cmd.untrusted_claimed_caller.as_deref();
            bind_or_verify_instance_id(&mut state, &cmd.instance_id);
            check_trimmed_id("charter_id", &cmd.charter_id);
            let _ = charter_slot_id(&cmd.charter_id);
            assert!(
                !state.charters.contains_key(&cmd.charter_id),
                "duplicate charter_id `{}` in instance",
                cmd.charter_id
            );
            assert!(
                (1..=MAX_CHARTER_SHAREHOLDERS).contains(&cmd.shareholders.len()),
                "shareholders count must be in 1..={MAX_CHARTER_SHAREHOLDERS}"
            );

            let mut shareholders = BTreeMap::new();
            let mut bps_sum: u32 = 0;
            for entry in cmd.shareholders {
                check_trimmed_id("shareholder.agent_id", &entry.agent_id);
                assert!(entry.bps > 0, "shareholder bps must be positive");
                validate_resource_kind(&entry.pledge_kind);
                assert!(
                    entry.pledge_amount > 0,
                    "shareholder pledge_amount must be positive"
                );
                bps_sum = bps_sum
                    .checked_add(u32::from(entry.bps))
                    .expect("bps sum overflow");
                let prev = shareholders.insert(
                    entry.agent_id.clone(),
                    ShareholderSpecV1 {
                        bps: entry.bps,
                        pledge_kind: entry.pledge_kind,
                        pledge_amount: entry.pledge_amount,
                        pledged: false,
                    },
                );
                assert!(prev.is_none(), "duplicate shareholder `{}`", entry.agent_id);
            }
            assert_eq!(
                bps_sum, TOTAL_BASIS_POINTS,
                "shareholder bps must sum to 10_000, got {bps_sum}"
            );
            assert!(
                shareholders.contains_key(&caller),
                "founder `{caller}` must be a registered shareholder"
            );

            let charter = CharterRecordV1 {
                authorized_parties: BTreeSet::new(),
                charter_id: cmd.charter_id.clone(),
                checkpoint_seq: 0,
                created_at_tick: tick,
                fee_pool: BTreeMap::new(),
                founder: caller.clone(),
                pledged_principal: BTreeMap::new(),
                shareholders,
                status: CharterStatusV1::Pledging,
                updated_at_tick: tick,
            };
            assert_charter_subledger_invariants(&charter);
            let notice = outbox_effect(json!({
                "schema": "corridor_charter_registered.v1",
                "instance_id": cmd.instance_id,
                "charter_id": charter.charter_id,
                "founder": charter.founder,
                "shareholder_count": charter.shareholders.len(),
                "status": charter.status.as_str(),
                "tick": tick,
            }));
            state.charters.insert(cmd.charter_id, charter);
            finish_mutation(&state, vec![notice])
        }
        "pledge_corridor_stock" => {
            let cmd: PledgeCorridorStockPayload = serde_json::from_slice(&envelope.payload)
                .expect("decode PledgeCorridorStockPayload");
            bind_or_verify_instance_id(&mut state, &cmd.instance_id);
            check_trimmed_id("charter_id", &cmd.charter_id);
            let slot_id = charter_slot_id(&cmd.charter_id);
            let charter = state
                .charters
                .get_mut(&cmd.charter_id)
                .expect("charter not found");
            assert_eq!(
                charter.status,
                CharterStatusV1::Pledging,
                "charter is not in Pledging state"
            );
            let spec = charter
                .shareholders
                .get_mut(&caller)
                .expect("caller is not a charter shareholder");
            assert!(!spec.pledged, "shareholder `{caller}` already pledged");

            let pledge_kind = spec.pledge_kind.clone();
            let pledge_amount = spec.pledge_amount;
            spec.pledged = true;

            charter
                .pledged_principal
                .entry(caller.clone())
                .or_default()
                .insert(pledge_kind.clone(), pledge_amount);
            charter.authorized_parties.insert(caller.clone());
            if charter.shareholders.values().all(|s| s.pledged) {
                charter.status = CharterStatusV1::Active;
            }
            charter.updated_at_tick = tick;
            assert_charter_subledger_invariants(charter);

            let escrow_credit = pledge_amount
                .checked_add(cmd.inject_unbalanced_delta)
                .expect("escrow credit overflow");
            let hold = escrow_effect(
                &cmd.instance_id,
                &slot_id,
                "hold",
                json!([
                    {
                        "account_id": format!("agent:{caller}"),
                        "resource_kind": pledge_kind,
                        "delta": -pledge_amount,
                    },
                    {
                        "account_id": format!("escrow:{slot_id}"),
                        "resource_kind": pledge_kind,
                        "delta": escrow_credit,
                    }
                ]),
            );
            let notice = outbox_effect(json!({
                "schema": "corridor_charter_pledged.v1",
                "instance_id": cmd.instance_id,
                "charter_id": charter.charter_id,
                "shareholder": caller,
                "resource_kind": pledge_kind,
                "amount": pledge_amount,
                "status": charter.status.as_str(),
                "tick": tick,
            }));
            finish_mutation(&state, vec![hold, notice])
        }
        "contribute_voluntary_fee" => {
            let cmd: ContributeVoluntaryFeePayload = serde_json::from_slice(&envelope.payload)
                .expect("decode ContributeVoluntaryFeePayload");
            bind_or_verify_instance_id(&mut state, &cmd.instance_id);
            check_trimmed_id("charter_id", &cmd.charter_id);
            validate_resource_kind(&cmd.resource_kind);
            assert!(cmd.amount > 0, "voluntary fee amount must be positive");
            let slot_id = charter_slot_id(&cmd.charter_id);
            let charter = state
                .charters
                .get_mut(&cmd.charter_id)
                .expect("charter not found");
            assert_eq!(
                charter.status,
                CharterStatusV1::Active,
                "charter must be Active to accept voluntary corridor fees"
            );
            assert!(
                charter.authorized_parties.contains(&caller)
                    || charter.authorized_parties.len() < MAX_ESCROW_AUTHORIZED_PARTIES,
                "charter authorized_parties capacity reached"
            );
            charter.authorized_parties.insert(caller.clone());
            let pool_entry = charter
                .fee_pool
                .entry(cmd.resource_kind.clone())
                .or_insert(0);
            *pool_entry = pool_entry
                .checked_add(cmd.amount)
                .expect("fee_pool overflow");
            let next_pool_balance = *pool_entry;
            charter.updated_at_tick = tick;
            assert_charter_subledger_invariants(charter);

            let hold = escrow_effect(
                &cmd.instance_id,
                &slot_id,
                "hold",
                json!([
                    {
                        "account_id": format!("agent:{caller}"),
                        "resource_kind": cmd.resource_kind,
                        "delta": -cmd.amount,
                    },
                    {
                        "account_id": format!("escrow:{slot_id}"),
                        "resource_kind": cmd.resource_kind,
                        "delta": cmd.amount,
                    }
                ]),
            );
            let notice = outbox_effect(json!({
                "schema": "corridor_voluntary_fee_contributed.v1",
                "instance_id": cmd.instance_id,
                "charter_id": charter.charter_id,
                "contributor": caller,
                "resource_kind": cmd.resource_kind,
                "amount": cmd.amount,
                "fee_pool_after": next_pool_balance,
                "tick": tick,
            }));
            finish_mutation(&state, vec![hold, notice])
        }
        "distribute_checkpoint_dividend" => {
            let cmd: DistributeCheckpointDividendPayload =
                serde_json::from_slice(&envelope.payload)
                    .expect("decode DistributeCheckpointDividendPayload");
            bind_or_verify_instance_id(&mut state, &cmd.instance_id);
            check_trimmed_id("charter_id", &cmd.charter_id);
            validate_resource_kind(&cmd.resource_kind);
            let slot_id = charter_slot_id(&cmd.charter_id);
            let charter = state
                .charters
                .get_mut(&cmd.charter_id)
                .expect("charter not found");
            assert_eq!(
                charter.status,
                CharterStatusV1::Active,
                "charter must be Active to distribute checkpoint dividends"
            );
            assert!(
                charter.shareholders.contains_key(&caller),
                "only a charter shareholder may trigger checkpoint distribution"
            );
            let pool = charter
                .fee_pool
                .get(&cmd.resource_kind)
                .copied()
                .unwrap_or(0);
            assert!(
                pool > 0,
                "no positive fee_pool balance to distribute for `{}`",
                cmd.resource_kind
            );

            let (settle, notice) = build_dividend_settlement_effects(
                &cmd.instance_id,
                &slot_id,
                charter,
                &cmd.resource_kind,
                pool,
                "checkpoint",
                tick,
            );
            charter.updated_at_tick = tick;
            assert_charter_subledger_invariants(charter);
            finish_mutation(&state, vec![settle, notice])
        }
        "retire_charter" => {
            let cmd: RetireCharterPayload =
                serde_json::from_slice(&envelope.payload).expect("decode RetireCharterPayload");
            bind_or_verify_instance_id(&mut state, &cmd.instance_id);
            check_trimmed_id("charter_id", &cmd.charter_id);
            let slot_id = charter_slot_id(&cmd.charter_id);
            let charter = state
                .charters
                .get_mut(&cmd.charter_id)
                .expect("charter not found");
            assert_ne!(
                charter.status,
                CharterStatusV1::Retired,
                "charter is already Retired"
            );
            let caller_spec = charter
                .shareholders
                .get(&caller)
                .expect("only a charter shareholder may retire charter");
            if !charter.pledged_principal.is_empty() {
                assert!(
                    caller_spec.pledged,
                    "caller must have pledged into charter escrow slot to authorize retirement release"
                );
            }

            let mut escrow_effects = Vec::new();
            let mut outbox_effects = Vec::new();

            // Step 1 (single-step combined sweep): atomically settle any positive fee_pool
            // currencies via zero-dust `Settle` intents before releasing shareholder principal.
            let pending_fee_currencies: Vec<(String, i64)> = charter
                .fee_pool
                .iter()
                .filter(|&(_, &v)| v > 0)
                .map(|(k, &v)| (k.clone(), v))
                .collect();
            let mut swept_fees = BTreeMap::new();
            for (kind, pool) in pending_fee_currencies {
                swept_fees.insert(kind.clone(), pool);
                let (settle, notice) = build_dividend_settlement_effects(
                    &cmd.instance_id,
                    &slot_id,
                    charter,
                    &kind,
                    pool,
                    "retire_charter_final_sweep",
                    tick,
                );
                escrow_effects.push(settle);
                outbox_effects.push(notice);
            }

            // Step 2: refund 100% of pledged_principal to each pledged shareholder via `Release`.
            let mut refunded_by_agent: BTreeMap<String, BTreeMap<String, i64>> = BTreeMap::new();
            if !charter.pledged_principal.is_empty() {
                let mut totals_by_kind: BTreeMap<String, i64> = BTreeMap::new();
                let mut agent_legs = Vec::new();
                for (agent_id, by_kind) in &charter.pledged_principal {
                    for (kind, &amount) in by_kind {
                        if amount > 0 {
                            let entry = totals_by_kind.entry(kind.clone()).or_insert(0);
                            *entry = entry.checked_add(amount).expect("principal sum overflow");
                            refunded_by_agent
                                .entry(agent_id.clone())
                                .or_default()
                                .insert(kind.clone(), amount);
                            agent_legs.push(json!({
                                "account_id": format!("agent:{agent_id}"),
                                "resource_kind": kind,
                                "delta": amount,
                            }));
                        }
                    }
                }
                if !agent_legs.is_empty() {
                    let mut release_legs =
                        Vec::with_capacity(totals_by_kind.len() + agent_legs.len());
                    for (kind, total) in &totals_by_kind {
                        release_legs.push(json!({
                            "account_id": format!("escrow:{slot_id}"),
                            "resource_kind": kind,
                            "delta": -*total,
                        }));
                    }
                    release_legs.extend(agent_legs);
                    escrow_effects.push(escrow_effect(
                        &cmd.instance_id,
                        &slot_id,
                        "release",
                        serde_json::Value::Array(release_legs),
                    ));
                }
                charter.pledged_principal.clear();
            }

            charter.status = CharterStatusV1::Retired;
            charter.updated_at_tick = tick;
            assert_charter_subledger_invariants(charter);

            outbox_effects.push(outbox_effect(json!({
                "schema": "corridor_charter_retired.v1",
                "instance_id": cmd.instance_id,
                "charter_id": charter.charter_id,
                "retired_by": caller,
                "swept_fees": swept_fees,
                "refunded_principal": refunded_by_agent,
                "status": charter.status.as_str(),
                "tick": tick,
            })));

            let mut effects = escrow_effects;
            effects.extend(outbox_effects);
            finish_mutation(&state, effects)
        }
        other => panic!("unsupported {NAMESPACE} command `{other}`"),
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
