//! Canonical source template for the `SC-32` Peacetime Co-op Institution #1
//! (**Storm Insurance Pool**) `wasm32-unknown-unknown` guest
//! (`module.sc32.inst_storm_insurance_pool`, namespace `inst.storm_insurance_pool.v1`)
//! used by `P3` Phase-2 Wave 2 verification
//! (`doc/world-runtime/runtime/sc32-institution-wasm-vertical-exemplar.design.md` §10.3).
//!
//! Design invariants:
//! - Single pool escrow slot (`storm_pool:{pool_id}`) reusing Tier-2 `KernelEscrowAdapter`
//!   (zero `WorldState` top-level fields, zero relaxation of party authorization rules;
//!   `restricted` startup funds are structurally excluded from `AgentCell` escrow holds).
//! - Authoritative storm loss verification via Tier-2 `storm.receipt_verify.v1`
//!   (`KernelStormReceiptVerifier`): consumes only real same-window `CrisisInstanceV2`
//!   emergency beacon receipts (`<= total_payment_settled`) with global single-claim
//!   anti-double-claim lineage across all pool instances.
//! - Zero-deficit, zero-dust pro-rata math: when verified claims exceed the pool reserve,
//!   settles `floor(pool_reserve * claim_i / total_claimed)` + top-`R` remainder sorted by
//!   `((-rem_i), agent_id_asc)` so `sum(payout_i) == pool_reserve`; when under-subscribed,
//!   pays `100%` of verified claims and refunds unused reserve pro-rata to contributors.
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

const MODULE_ID: &str = "module.sc32.inst_storm_insurance_pool";
const NAMESPACE: &str = "inst.storm_insurance_pool.v1";
const CAP_SLOT_ESCROW: &str = "escrow_hold_slot";
const CAP_SLOT_STORM_VERIFY: &str = "storm_receipt_verify_slot";
const CAP_SLOT_OUTBOX: &str = "outbox_notice_slot";
const EFFECT_KIND_ESCROW: &str = "escrow.hold.v1";
const EFFECT_KIND_STORM_VERIFY: &str = "storm.receipt_verify.v1";
const EFFECT_KIND_OUTBOX: &str = "outbox.notice.v1";

const MAX_POOL_MEMBERS: usize = 16;
const MAX_ESCROW_IDENTIFIER_BYTES: usize = 256;
const MAX_STORM_RECEIPT_ID_BYTES: usize = 256 + "site-beacon-fulfilled:".len();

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
enum PoolStatusV1 {
    Open,
    Closed,
}

impl PoolStatusV1 {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Closed => "closed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StormPoolRecordV1 {
    claim_deadline_tick: u64,
    consumed_receipt_ids: BTreeSet<String>,
    created_at_tick: u64,
    crisis_id: String,
    founder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    insured_site_id: Option<String>,
    member_contributions: BTreeMap<String, i64>,
    pool_id: String,
    resource_kind: String,
    status: PoolStatusV1,
    total_claimed: i64,
    total_reserve: i64,
    updated_at_tick: u64,
    verified_claims: BTreeMap<String, i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct InstanceStateV1 {
    #[serde(default)]
    bound_instance_id: Option<String>,
    pools: BTreeMap<String, StormPoolRecordV1>,
}

#[derive(Debug, Clone, Deserialize)]
struct OpenPoolPayload {
    instance_id: String,
    pool_id: String,
    crisis_id: String,
    #[serde(default)]
    insured_site_id: Option<String>,
    resource_kind: String,
    claim_deadline_tick: u64,
    /// Optional untrusted self-reported caller ignored in favor of host-injected `ctx.caller`.
    #[serde(default)]
    untrusted_claimed_caller: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ContributeReservePayload {
    instance_id: String,
    pool_id: String,
    amount: i64,
    /// Optional negative-test probe emitting a non-conserving escrow credit so Tier-2
    /// `KernelEscrowAdapter` proves fail-closed rejection of faulty guest intents.
    #[serde(default)]
    inject_unbalanced_delta: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct ClaimVerifiedStormLossPayload {
    instance_id: String,
    pool_id: String,
    receipt_request_id: String,
    receipt_id: String,
    claimed_loss_amount: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct CloseAndRefundPayload {
    instance_id: String,
    pool_id: String,
    #[serde(default)]
    emergency_drain: bool,
}

struct ProRataRow {
    agent_id: String,
    amount: i64,
    rem: i128,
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

fn check_trimmed_id(label: &str, value: &str, max_len: usize) {
    assert!(
        !value.is_empty() && value.trim() == value && value.len() <= max_len,
        "{label} must be non-empty, trimmed, and <= {max_len} bytes"
    );
}

fn pool_slot_id(pool_id: &str) -> String {
    let slot_id = format!("storm_pool:{pool_id}");
    assert!(
        slot_id.len() <= MAX_ESCROW_IDENTIFIER_BYTES,
        "escrow_slot_id exceeds MAX_ESCROW_IDENTIFIER_BYTES"
    );
    slot_id
}

fn bind_or_verify_instance_id(state: &mut InstanceStateV1, instance_id: &str) {
    check_trimmed_id("instance_id", instance_id, MAX_ESCROW_IDENTIFIER_BYTES);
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

fn assert_pool_invariants(pool: &StormPoolRecordV1) {
    assert!(
        pool.member_contributions.len() <= MAX_POOL_MEMBERS,
        "member_contributions exceeds MAX_POOL_MEMBERS"
    );
    let contrib_sum: i64 = pool.member_contributions.values().fold(0i64, |acc, &v| {
        assert!(v > 0, "non-positive contribution");
        acc.checked_add(v).expect("contribution sum overflow")
    });
    assert_eq!(contrib_sum, pool.total_reserve, "total_reserve mismatch");
    let claim_sum: i64 = pool.verified_claims.values().fold(0i64, |acc, &v| {
        assert!(v > 0, "non-positive verified claim");
        acc.checked_add(v).expect("verified_claims sum overflow")
    });
    assert_eq!(claim_sum, pool.total_claimed, "total_claimed mismatch");
    if pool.status == PoolStatusV1::Closed {
        assert_eq!(pool.total_reserve, 0, "Closed pool must have zero reserve");
        assert_eq!(pool.total_claimed, 0, "Closed pool must have zero claims");
        assert!(pool.member_contributions.is_empty());
        assert!(pool.verified_claims.is_empty());
    }
}

/// Deterministic zero-dust pro-rata allocation:
/// `q_i = floor(total * w_i / total_weight)`, `r_i = (total * w_i) % total_weight`,
/// assigning `+1` to the first `R = total - sum(q_i)` recipients sorted by
/// `((-r_i), agent_id_asc)`. Guarantees `sum(a_i) == total` with zero dust and zero deficit.
fn compute_zero_dust_pro_rata(
    total: i64,
    weights: &BTreeMap<String, i64>,
    total_weight: i64,
) -> BTreeMap<String, i64> {
    assert!(total > 0 && total_weight > 0 && !weights.is_empty());
    let t = i128::from(total);
    let denom = i128::from(total_weight);
    let mut rows: Vec<ProRataRow> = weights
        .iter()
        .map(|(agent_id, &w)| {
            assert!(w > 0, "pro-rata weight must be positive");
            let prod = t * i128::from(w);
            let amount = i64::try_from(prod / denom).expect("pro-rata quotient fits i64");
            let rem = prod % denom;
            ProRataRow {
                agent_id: agent_id.clone(),
                amount,
                rem,
            }
        })
        .collect();

    let base_sum: i64 = rows.iter().fold(0i64, |acc, r| {
        acc.checked_add(r.amount).expect("sum overflow")
    });
    let remainder_units =
        usize::try_from(total.checked_sub(base_sum).expect("remainder underflow"))
            .expect("non-negative remainder");
    assert!(remainder_units < rows.len(), "remainder_units >= len");

    rows.sort_by(|a, b| b.rem.cmp(&a.rem).then_with(|| a.agent_id.cmp(&b.agent_id)));
    for row in rows.iter_mut().take(remainder_units) {
        row.amount = row.amount.checked_add(1).expect("pro-rata overflow");
    }

    let mut out = BTreeMap::new();
    let mut check_sum = 0i64;
    for row in rows {
        check_sum = check_sum
            .checked_add(row.amount)
            .expect("check_sum overflow");
        out.insert(row.agent_id, row.amount);
    }
    assert_eq!(check_sum, total, "pro-rata conservation violation");
    out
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

fn build_slot_payout_effect(
    instance_id: &str,
    slot_id: &str,
    operation: &str,
    resource_kind: &str,
    allocations: &BTreeMap<String, i64>,
) -> Option<ModuleEffectIntent> {
    let total: i64 = allocations
        .values()
        .copied()
        .filter(|&v| v > 0)
        .fold(0i64, |acc, v| {
            acc.checked_add(v).expect("payout sum overflow")
        });
    if total == 0 {
        return None;
    }
    let mut legs = Vec::with_capacity(1 + allocations.len());
    legs.push(json!({
        "account_id": format!("escrow:{slot_id}"),
        "resource_kind": resource_kind,
        "delta": -total,
    }));
    for (agent_id, &amount) in allocations {
        if amount > 0 {
            legs.push(json!({
                "account_id": format!("agent:{agent_id}"),
                "resource_kind": resource_kind,
                "delta": amount,
            }));
        }
    }
    Some(escrow_effect(
        instance_id,
        slot_id,
        operation,
        serde_json::Value::Array(legs),
    ))
}

fn outbox_effect(params: serde_json::Value) -> ModuleEffectIntent {
    ModuleEffectIntent {
        kind: EFFECT_KIND_OUTBOX.to_string(),
        params,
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
        "open_pool" => {
            let cmd: OpenPoolPayload =
                serde_json::from_slice(&envelope.payload).expect("decode OpenPoolPayload");
            let _ignored_untrusted = cmd.untrusted_claimed_caller.as_deref();
            bind_or_verify_instance_id(&mut state, &cmd.instance_id);
            check_trimmed_id("pool_id", &cmd.pool_id, MAX_ESCROW_IDENTIFIER_BYTES);
            check_trimmed_id("crisis_id", &cmd.crisis_id, MAX_ESCROW_IDENTIFIER_BYTES);
            if let Some(site) = cmd.insured_site_id.as_deref() {
                check_trimmed_id("insured_site_id", site, MAX_ESCROW_IDENTIFIER_BYTES);
            }
            let _ = pool_slot_id(&cmd.pool_id);
            validate_resource_kind(&cmd.resource_kind);
            assert!(
                cmd.claim_deadline_tick > tick,
                "claim_deadline_tick must be in the future"
            );
            assert!(
                !state.pools.contains_key(&cmd.pool_id),
                "duplicate pool_id `{}`",
                cmd.pool_id
            );

            let pool = StormPoolRecordV1 {
                claim_deadline_tick: cmd.claim_deadline_tick,
                consumed_receipt_ids: BTreeSet::new(),
                created_at_tick: tick,
                crisis_id: cmd.crisis_id,
                founder: caller,
                insured_site_id: cmd.insured_site_id,
                member_contributions: BTreeMap::new(),
                pool_id: cmd.pool_id.clone(),
                resource_kind: cmd.resource_kind,
                status: PoolStatusV1::Open,
                total_claimed: 0,
                total_reserve: 0,
                updated_at_tick: tick,
                verified_claims: BTreeMap::new(),
            };
            assert_pool_invariants(&pool);
            let notice = outbox_effect(json!({
                "schema": "storm_pool_opened.v1",
                "instance_id": cmd.instance_id,
                "pool_id": pool.pool_id,
                "crisis_id": pool.crisis_id,
                "insured_site_id": pool.insured_site_id,
                "founder": pool.founder,
                "resource_kind": pool.resource_kind,
                "claim_deadline_tick": pool.claim_deadline_tick,
                "status": pool.status.as_str(),
                "tick": tick,
            }));
            state.pools.insert(cmd.pool_id, pool);
            finish_mutation(&state, vec![notice])
        }
        "contribute_reserve" => {
            let cmd: ContributeReservePayload =
                serde_json::from_slice(&envelope.payload).expect("decode ContributeReservePayload");
            bind_or_verify_instance_id(&mut state, &cmd.instance_id);
            check_trimmed_id("pool_id", &cmd.pool_id, MAX_ESCROW_IDENTIFIER_BYTES);
            assert!(cmd.amount > 0, "reserve contribution must be positive");
            let slot_id = pool_slot_id(&cmd.pool_id);
            let pool = state.pools.get_mut(&cmd.pool_id).expect("pool not found");
            assert_eq!(pool.status, PoolStatusV1::Open, "pool is not Open");
            assert!(
                tick < pool.claim_deadline_tick,
                "reserve contribution window closed"
            );
            assert!(
                pool.member_contributions.contains_key(&caller)
                    || pool.member_contributions.len() < MAX_POOL_MEMBERS,
                "pool member capacity reached"
            );

            let entry = pool.member_contributions.entry(caller.clone()).or_insert(0);
            *entry = entry
                .checked_add(cmd.amount)
                .expect("member contribution overflow");
            pool.total_reserve = pool
                .total_reserve
                .checked_add(cmd.amount)
                .expect("total_reserve overflow");
            pool.updated_at_tick = tick;
            assert_pool_invariants(pool);

            let escrow_credit = cmd
                .amount
                .checked_add(cmd.inject_unbalanced_delta)
                .expect("escrow credit overflow");
            let hold = escrow_effect(
                &cmd.instance_id,
                &slot_id,
                "hold",
                json!([
                    {
                        "account_id": format!("agent:{caller}"),
                        "resource_kind": pool.resource_kind,
                        "delta": -cmd.amount,
                    },
                    {
                        "account_id": format!("escrow:{slot_id}"),
                        "resource_kind": pool.resource_kind,
                        "delta": escrow_credit,
                    }
                ]),
            );
            let notice = outbox_effect(json!({
                "schema": "storm_pool_reserve_contributed.v1",
                "instance_id": cmd.instance_id,
                "pool_id": pool.pool_id,
                "member": caller,
                "resource_kind": pool.resource_kind,
                "amount": cmd.amount,
                "total_reserve_after": pool.total_reserve,
                "tick": tick,
            }));
            finish_mutation(&state, vec![hold, notice])
        }
        "claim_verified_storm_loss" => {
            let cmd: ClaimVerifiedStormLossPayload = serde_json::from_slice(&envelope.payload)
                .expect("decode ClaimVerifiedStormLossPayload");
            bind_or_verify_instance_id(&mut state, &cmd.instance_id);
            check_trimmed_id("pool_id", &cmd.pool_id, MAX_ESCROW_IDENTIFIER_BYTES);
            check_trimmed_id(
                "receipt_request_id",
                &cmd.receipt_request_id,
                MAX_ESCROW_IDENTIFIER_BYTES,
            );
            check_trimmed_id("receipt_id", &cmd.receipt_id, MAX_STORM_RECEIPT_ID_BYTES);
            assert!(
                cmd.claimed_loss_amount > 0,
                "claimed_loss_amount must be positive"
            );

            let pool = state.pools.get_mut(&cmd.pool_id).expect("pool not found");
            assert_eq!(pool.status, PoolStatusV1::Open, "pool is not Open");
            assert!(tick <= pool.claim_deadline_tick, "claim window expired");
            assert!(
                pool.member_contributions.contains_key(&caller),
                "only pool contributors may file verified storm loss claims"
            );
            assert!(
                pool.consumed_receipt_ids.insert(cmd.receipt_id.clone()),
                "receipt `{}` already claimed in pool",
                cmd.receipt_id
            );

            let claim_entry = pool.verified_claims.entry(caller.clone()).or_insert(0);
            *claim_entry = claim_entry
                .checked_add(cmd.claimed_loss_amount)
                .expect("claimant verified_claims overflow");
            pool.total_claimed = pool
                .total_claimed
                .checked_add(cmd.claimed_loss_amount)
                .expect("total_claimed overflow");
            pool.updated_at_tick = tick;
            assert_pool_invariants(pool);

            let mut verify_params = json!({
                "instance_id": cmd.instance_id,
                "crisis_id": pool.crisis_id,
                "receipt_request_id": cmd.receipt_request_id,
                "receipt_id": cmd.receipt_id,
                "claimant_agent_id": caller,
                "claimed_loss_amount": cmd.claimed_loss_amount,
                "cap_slot": CAP_SLOT_STORM_VERIFY,
            });
            if let Some(site_id) = &pool.insured_site_id {
                verify_params["expected_site_id"] = json!(site_id);
            }
            let verify_effect = ModuleEffectIntent {
                kind: EFFECT_KIND_STORM_VERIFY.to_string(),
                params: verify_params,
                cap_ref: String::new(),
                cap_slot: Some(CAP_SLOT_STORM_VERIFY.to_string()),
            };
            let notice = outbox_effect(json!({
                "schema": "storm_claim_verified.v1",
                "instance_id": cmd.instance_id,
                "pool_id": pool.pool_id,
                "crisis_id": pool.crisis_id,
                "claimant": caller,
                "receipt_id": cmd.receipt_id,
                "claimed_loss_amount": cmd.claimed_loss_amount,
                "total_claimed_after": pool.total_claimed,
                "tick": tick,
            }));
            finish_mutation(&state, vec![verify_effect, notice])
        }
        "close_and_refund" => {
            let cmd: CloseAndRefundPayload =
                serde_json::from_slice(&envelope.payload).expect("decode CloseAndRefundPayload");
            bind_or_verify_instance_id(&mut state, &cmd.instance_id);
            check_trimmed_id("pool_id", &cmd.pool_id, MAX_ESCROW_IDENTIFIER_BYTES);
            let slot_id = pool_slot_id(&cmd.pool_id);
            let pool = state.pools.get_mut(&cmd.pool_id).expect("pool not found");
            assert_eq!(pool.status, PoolStatusV1::Open, "pool is already Closed");
            assert!(
                tick >= pool.claim_deadline_tick || (cmd.emergency_drain && caller == pool.founder),
                "claim_deadline_tick not reached"
            );
            if pool.total_reserve > 0 {
                assert!(
                    pool.member_contributions.contains_key(&caller),
                    "only a pool contributor may authorize escrow drain on close"
                );
            } else {
                assert_eq!(caller, pool.founder, "only founder may close empty pool");
            }

            let mut effects = Vec::new();
            let (claim_payouts, reserve_refunds, oversubscribed) = if pool.total_reserve == 0 {
                (BTreeMap::new(), BTreeMap::new(), false)
            } else if pool.total_claimed == 0 {
                (BTreeMap::new(), pool.member_contributions.clone(), false)
            } else if pool.total_claimed <= pool.total_reserve {
                let payouts = pool.verified_claims.clone();
                let unused = pool
                    .total_reserve
                    .checked_sub(pool.total_claimed)
                    .expect("unused reserve underflow");
                let refunds = if unused > 0 {
                    compute_zero_dust_pro_rata(
                        unused,
                        &pool.member_contributions,
                        pool.total_reserve,
                    )
                } else {
                    BTreeMap::new()
                };
                (payouts, refunds, false)
            } else {
                let payouts = compute_zero_dust_pro_rata(
                    pool.total_reserve,
                    &pool.verified_claims,
                    pool.total_claimed,
                );
                (payouts, BTreeMap::new(), true)
            };

            if let Some(settle) = build_slot_payout_effect(
                &cmd.instance_id,
                &slot_id,
                "settle",
                &pool.resource_kind,
                &claim_payouts,
            ) {
                effects.push(settle);
            }
            if let Some(release) = build_slot_payout_effect(
                &cmd.instance_id,
                &slot_id,
                "release",
                &pool.resource_kind,
                &reserve_refunds,
            ) {
                effects.push(release);
            }

            let reserve_before = pool.total_reserve;
            let claimed_before = pool.total_claimed;
            pool.member_contributions.clear();
            pool.verified_claims.clear();
            pool.total_reserve = 0;
            pool.total_claimed = 0;
            pool.status = PoolStatusV1::Closed;
            pool.updated_at_tick = tick;
            assert_pool_invariants(pool);

            effects.push(outbox_effect(json!({
                "schema": "storm_pool_closed.v1",
                "instance_id": cmd.instance_id,
                "pool_id": pool.pool_id,
                "closed_by": caller,
                "resource_kind": pool.resource_kind,
                "reserve_settled": reserve_before,
                "total_claimed": claimed_before,
                "oversubscribed": oversubscribed,
                "claim_payouts": claim_payouts,
                "reserve_refunds": reserve_refunds,
                "status": pool.status.as_str(),
                "tick": tick,
            })));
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
