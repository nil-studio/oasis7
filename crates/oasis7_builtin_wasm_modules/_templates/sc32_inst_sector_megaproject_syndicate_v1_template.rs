//! Canonical source template for the `SC-32` Peacetime Co-op Institution #3
//! (**Sector Megaproject Syndicate**) `wasm32-unknown-unknown` guest
//! (`module.sc32.inst_sector_megaproject_syndicate`, namespace
//! `inst.sector_megaproject_syndicate.v1`) used by `P3` Phase-2 Wave 3 verification
//! (`doc/world-runtime/runtime/sc32-institution-wasm-vertical-exemplar.design.md` §10.3).
//!
//! Design invariants:
//! - Single project escrow slot (`megaproject:{project_id}`) reusing Tier-2 `KernelEscrowAdapter`
//!   (zero `WorldState` top-level fields, zero new Tier-2 ports, zero relaxation of party
//!   authorization rules).
//! - Staged milestone escrow (`M1..Mk`, `1 <= k <= 8`): each stage requires full locked
//!   `Electricity` and `Data` before `verify_milestone_cut` settles the stage to the bonded
//!   `public_steward_agent_id` and advances to the next stage.
//! - Exact `100%` unspent refund on failure: if any stage misses `deadline_tick` (including
//!   under `admission_frozen` where new `Hold`s are blocked while `Release` drains cleanly
//!   at `deadline_tick`), `abort_and_release` releases `100%` of the current unspent stage's
//!   lots back to original contributors plus the steward bond, preserving already-completed
//!   stages without double-refunding.
//! - Read-only public completion: completing all milestones activates a read-only public
//!   facility identifier and commemorative `contributor_plaques` with zero private monopoly
//!   veto and zero governance vote amplification (`required_caps` strictly `escrow.hold.v1`
//!   and `outbox.notice.v1`).
//! - Strictly a test/verification fixture artifact; never auto-registered in genesis
//!   `builtin_module_manifest_map.txt`, preserving governance pilot authority.

#![allow(improper_ctypes_definitions)]

use std::collections::{BTreeMap, BTreeSet};

use oasis7_wasm_sdk::{
    LifecycleStage, WasmModuleLifecycle, export_wasm_module,
    wire::{ModuleEffectIntent, ModuleOutput, empty_output, encode_output},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value as JsonValue, json};

const MODULE_ID: &str = "module.sc32.inst_sector_megaproject_syndicate";
const NAMESPACE: &str = "inst.sector_megaproject_syndicate.v1";
const CAP_SLOT_ESCROW: &str = "escrow_hold_slot";
const CAP_SLOT_OUTBOX: &str = "outbox_notice_slot";
const EFFECT_KIND_ESCROW: &str = "escrow.hold.v1";
const EFFECT_KIND_OUTBOX: &str = "outbox.notice.v1";

const MAX_MILESTONES: usize = 8;
// Worst-case dual-currency `abort_and_release` legs: (1 + 14 + steward) + (1 + 14) = 31 <= 32.
const MAX_STAGE_CONTRIBUTORS: usize = 14;
// Matches `EscrowSlotRecordV1::validate` persistent `authorized_parties` cap across all stages.
const MAX_LIFETIME_SLOT_PARTICIPANTS: usize = 32;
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
enum MegaprojectStatusV1 {
    Active,
    Completed,
    Aborted,
}

impl MegaprojectStatusV1 {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Completed => "completed",
            Self::Aborted => "aborted",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct PlaqueTotalsV1 {
    data: i64,
    electricity: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct MilestoneStageV1 {
    completed_at_tick: Option<u64>,
    contributions_data: BTreeMap<String, i64>,
    contributions_electricity: BTreeMap<String, i64>,
    deadline_tick: u64,
    funded_data: i64,
    funded_electricity: i64,
    stage_id: String,
    target_data: i64,
    target_electricity: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct MegaprojectRecordV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    activated_public_facility_id: Option<String>,
    contributor_plaques: BTreeMap<String, PlaqueTotalsV1>,
    created_at_tick: u64,
    current_stage_idx: usize,
    facility_kind: String,
    lifetime_participants: BTreeSet<String>,
    locked_data: i64,
    locked_electricity: i64,
    milestones: Vec<MilestoneStageV1>,
    project_id: String,
    public_steward_agent_id: String,
    sector_id: String,
    status: MegaprojectStatusV1,
    steward_bond_electricity: i64,
    updated_at_tick: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct InstanceStateV1 {
    #[serde(default)]
    bound_instance_id: Option<String>,
    projects: BTreeMap<String, MegaprojectRecordV1>,
}

#[derive(Debug, Clone, Deserialize)]
struct MilestoneSpecInput {
    stage_id: String,
    #[serde(default)]
    target_electricity: i64,
    #[serde(default)]
    target_data: i64,
    deadline_tick: u64,
}

#[derive(Debug, Clone, Deserialize)]
struct ProposeMegaprojectPayload {
    instance_id: String,
    project_id: String,
    facility_kind: String,
    sector_id: String,
    steward_bond_electricity: i64,
    milestones: Vec<MilestoneSpecInput>,
    /// Optional untrusted self-reported caller ignored in favor of host-injected `ctx.caller`.
    #[serde(default)]
    untrusted_claimed_caller: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct CommitMilestoneLotPayload {
    instance_id: String,
    project_id: String,
    resource_kind: String,
    amount: i64,
    /// Optional negative-test probe emitting a non-conserving escrow credit so Tier-2
    /// `KernelEscrowAdapter` proves fail-closed rejection of faulty guest intents.
    #[serde(default)]
    inject_unbalanced_delta: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct VerifyMilestoneCutPayload {
    instance_id: String,
    project_id: String,
    stage_id: String,
}

#[derive(Debug, Clone, Deserialize)]
struct AbortAndReleasePayload {
    instance_id: String,
    project_id: String,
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

fn project_slot_id(project_id: &str) -> String {
    let slot_id = format!("megaproject:{project_id}");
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

fn validate_facility_kind(kind: &str) {
    assert!(
        matches!(kind, "sector_shield_array" | "shared_refinery_hub"),
        "unsupported public facility_kind `{kind}`"
    );
}

fn sum_positive_map(map: &BTreeMap<String, i64>, label: &str) -> i64 {
    map.values().fold(0i64, |acc, &v| {
        assert!(v > 0, "non-positive entry in {label}");
        acc.checked_add(v).expect("contribution sum overflow")
    })
}

fn assert_project_invariants(project: &MegaprojectRecordV1) {
    assert!(
        !project.milestones.is_empty() && project.milestones.len() <= MAX_MILESTONES,
        "milestones count out of range"
    );
    assert!(
        project.lifetime_participants.len() <= MAX_LIFETIME_SLOT_PARTICIPANTS,
        "lifetime_participants exceeds MAX_LIFETIME_SLOT_PARTICIPANTS"
    );
    match project.status {
        MegaprojectStatusV1::Active => {
            assert!(
                project.current_stage_idx < project.milestones.len(),
                "Active project must have valid current_stage_idx"
            );
            assert!(
                project.steward_bond_electricity > 0,
                "Active project must hold positive steward bond"
            );
            let active = &project.milestones[project.current_stage_idx];
            assert!(
                active.completed_at_tick.is_none(),
                "active milestone already completed"
            );
            let elec_sum = sum_positive_map(
                &active.contributions_electricity,
                "contributions_electricity",
            );
            let data_sum = sum_positive_map(&active.contributions_data, "contributions_data");
            assert_eq!(elec_sum, active.funded_electricity);
            assert_eq!(data_sum, active.funded_data);
            assert_eq!(
                project.locked_electricity,
                project
                    .steward_bond_electricity
                    .checked_add(active.funded_electricity)
                    .expect("locked_electricity overflow")
            );
            assert_eq!(project.locked_data, active.funded_data);
            assert!(project.activated_public_facility_id.is_none());
        }
        MegaprojectStatusV1::Completed => {
            assert_eq!(project.current_stage_idx, project.milestones.len());
            assert_eq!(project.locked_electricity, 0);
            assert_eq!(project.locked_data, 0);
            assert_eq!(project.steward_bond_electricity, 0);
            assert!(project.activated_public_facility_id.is_some());
        }
        MegaprojectStatusV1::Aborted => {
            assert_eq!(project.locked_electricity, 0);
            assert_eq!(project.locked_data, 0);
            assert_eq!(project.steward_bond_electricity, 0);
            assert!(project.activated_public_facility_id.is_none());
        }
    }
}

fn escrow_effect(
    instance_id: &str,
    slot_id: &str,
    operation: &str,
    legs: Vec<JsonValue>,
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

fn outbox_effect(payload: JsonValue) -> ModuleEffectIntent {
    ModuleEffectIntent {
        kind: EFFECT_KIND_OUTBOX.to_string(),
        params: json!({
            "cap_slot": CAP_SLOT_OUTBOX,
            "payload": payload,
        }),
        cap_ref: String::new(),
        cap_slot: Some(CAP_SLOT_OUTBOX.to_string()),
    }
}

fn build_multi_resource_drain_legs(
    slot_id: &str,
    elec_credits: &BTreeMap<String, i64>,
    data_credits: &BTreeMap<String, i64>,
) -> Vec<JsonValue> {
    let mut legs = Vec::new();
    let total_elec = sum_positive_map(elec_credits, "elec_credits");
    if total_elec > 0 {
        legs.push(json!({
            "account_id": format!("escrow:{slot_id}"),
            "resource_kind": "Electricity",
            "delta": -total_elec,
        }));
        for (agent_id, &amt) in elec_credits {
            legs.push(json!({
                "account_id": format!("agent:{agent_id}"),
                "resource_kind": "Electricity",
                "delta": amt,
            }));
        }
    }
    let total_data = sum_positive_map(data_credits, "data_credits");
    if total_data > 0 {
        legs.push(json!({
            "account_id": format!("escrow:{slot_id}"),
            "resource_kind": "Data",
            "delta": -total_data,
        }));
        for (agent_id, &amt) in data_credits {
            legs.push(json!({
                "account_id": format!("agent:{agent_id}"),
                "resource_kind": "Data",
                "delta": amt,
            }));
        }
    }
    legs
}

fn finish_mutation(state: &InstanceStateV1, effects: Vec<ModuleEffectIntent>) -> ModuleOutput {
    ModuleOutput {
        new_state: Some(serde_cbor::to_vec(state).expect("encode InstanceStateV1 CBOR")),
        effects,
        emits: Vec::new(),
        tick_lifecycle: None,
        output_bytes: 0,
    }
}

fn eval_command(input: &GuestCallInput) -> ModuleOutput {
    assert_eq!(input.ctx.module_id, MODULE_ID, "module_id mismatch");
    let raw_action = match input.action.as_deref() {
        Some(bytes) if !bytes.is_empty() => bytes,
        _ => return empty_output(),
    };
    let envelope: GuestCommandEnvelope =
        serde_cbor::from_slice(raw_action).expect("decode ModuleCommandEnvelope CBOR");
    assert_eq!(envelope.namespace, NAMESPACE, "namespace mismatch");
    assert_eq!(envelope.schema_version, 1, "unsupported schema_version");
    assert!(
        !envelope.schema_hash.is_empty(),
        "missing envelope schema_hash"
    );

    if envelope.name == "inspect_noop" {
        return empty_output();
    }

    let caller = authenticated_agent_caller(&input.ctx).to_string();
    let tick = input.ctx.time;
    let mut state: InstanceStateV1 = match input.state.as_deref() {
        Some(bytes) if !bytes.is_empty() => {
            serde_cbor::from_slice(bytes).expect("decode InstanceStateV1 CBOR")
        }
        _ => InstanceStateV1::default(),
    };

    match envelope.name.as_str() {
        "propose_megaproject" => {
            let cmd: ProposeMegaprojectPayload = serde_json::from_slice(&envelope.payload)
                .expect("decode ProposeMegaprojectPayload");
            let _ = cmd.untrusted_claimed_caller.as_deref();
            bind_or_verify_instance_id(&mut state, &cmd.instance_id);
            check_trimmed_id("project_id", &cmd.project_id);
            check_trimmed_id("sector_id", &cmd.sector_id);
            validate_facility_kind(&cmd.facility_kind);
            let slot_id = project_slot_id(&cmd.project_id);
            assert!(
                cmd.steward_bond_electricity > 0,
                "steward_bond_electricity must be positive"
            );
            assert!(
                !cmd.milestones.is_empty() && cmd.milestones.len() <= MAX_MILESTONES,
                "milestones count must be in 1..={MAX_MILESTONES}"
            );
            assert!(
                !state.projects.contains_key(&cmd.project_id),
                "duplicate project_id `{}`",
                cmd.project_id
            );

            let mut seen_stages = BTreeSet::new();
            let mut prev_deadline = tick;
            let mut milestones = Vec::with_capacity(cmd.milestones.len());
            for spec in cmd.milestones {
                check_trimmed_id("stage_id", &spec.stage_id);
                assert!(
                    seen_stages.insert(spec.stage_id.clone()),
                    "duplicate stage_id `{}`",
                    spec.stage_id
                );
                assert!(
                    spec.target_electricity >= 0 && spec.target_data >= 0,
                    "milestone targets must be non-negative"
                );
                assert!(
                    spec.target_electricity
                        .checked_add(spec.target_data)
                        .expect("milestone target sum overflow")
                        > 0,
                    "milestone must require positive total resources"
                );
                assert!(
                    spec.deadline_tick > prev_deadline,
                    "milestone deadlines must be strictly increasing and in the future"
                );
                prev_deadline = spec.deadline_tick;
                milestones.push(MilestoneStageV1 {
                    completed_at_tick: None,
                    contributions_data: BTreeMap::new(),
                    contributions_electricity: BTreeMap::new(),
                    deadline_tick: spec.deadline_tick,
                    funded_data: 0,
                    funded_electricity: 0,
                    stage_id: spec.stage_id,
                    target_data: spec.target_data,
                    target_electricity: spec.target_electricity,
                });
            }

            let project = MegaprojectRecordV1 {
                activated_public_facility_id: None,
                contributor_plaques: BTreeMap::new(),
                created_at_tick: tick,
                current_stage_idx: 0,
                facility_kind: cmd.facility_kind,
                lifetime_participants: BTreeSet::from([caller.clone()]),
                locked_data: 0,
                locked_electricity: cmd.steward_bond_electricity,
                milestones,
                project_id: cmd.project_id.clone(),
                public_steward_agent_id: caller.clone(),
                sector_id: cmd.sector_id,
                status: MegaprojectStatusV1::Active,
                steward_bond_electricity: cmd.steward_bond_electricity,
                updated_at_tick: tick,
            };
            assert_project_invariants(&project);

            let hold = escrow_effect(
                &cmd.instance_id,
                &slot_id,
                "hold",
                vec![
                    json!({
                        "account_id": format!("agent:{caller}"),
                        "resource_kind": "Electricity",
                        "delta": -cmd.steward_bond_electricity,
                    }),
                    json!({
                        "account_id": format!("escrow:{slot_id}"),
                        "resource_kind": "Electricity",
                        "delta": cmd.steward_bond_electricity,
                    }),
                ],
            );
            let notice = outbox_effect(json!({
                "schema": "megaproject_proposed.v1",
                "instance_id": cmd.instance_id,
                "project_id": project.project_id,
                "facility_kind": project.facility_kind,
                "sector_id": project.sector_id,
                "public_steward_agent_id": project.public_steward_agent_id,
                "steward_bond_electricity": project.steward_bond_electricity,
                "milestone_count": project.milestones.len(),
                "status": project.status.as_str(),
                "tick": tick,
            }));
            state.projects.insert(cmd.project_id, project);
            finish_mutation(&state, vec![hold, notice])
        }
        "commit_milestone_lot" => {
            let cmd: CommitMilestoneLotPayload = serde_json::from_slice(&envelope.payload)
                .expect("decode CommitMilestoneLotPayload");
            bind_or_verify_instance_id(&mut state, &cmd.instance_id);
            check_trimmed_id("project_id", &cmd.project_id);
            assert!(cmd.amount > 0, "lot amount must be positive");
            let slot_id = project_slot_id(&cmd.project_id);
            let project = state
                .projects
                .get_mut(&cmd.project_id)
                .expect("megaproject not found");
            assert_eq!(
                project.status,
                MegaprojectStatusV1::Active,
                "megaproject is not Active"
            );
            assert!(
                project.lifetime_participants.contains(&caller)
                    || project.lifetime_participants.len() < MAX_LIFETIME_SLOT_PARTICIPANTS,
                "project lifetime escrow participant capacity reached"
            );
            let stage = &mut project.milestones[project.current_stage_idx];
            assert!(
                tick < stage.deadline_tick,
                "milestone funding window closed"
            );
            let stage_id = stage.stage_id.clone();

            match cmd.resource_kind.as_str() {
                "Electricity" => {
                    let next = stage
                        .funded_electricity
                        .checked_add(cmd.amount)
                        .expect("funded_electricity overflow");
                    assert!(
                        next <= stage.target_electricity,
                        "lot exceeds stage Electricity target"
                    );
                    assert!(
                        stage.contributions_electricity.contains_key(&caller)
                            || stage.contributions_electricity.len() < MAX_STAGE_CONTRIBUTORS,
                        "stage contributor capacity reached"
                    );
                    let entry = stage
                        .contributions_electricity
                        .entry(caller.clone())
                        .or_insert(0);
                    *entry = entry.checked_add(cmd.amount).expect("contrib overflow");
                    stage.funded_electricity = next;
                    project.locked_electricity = project
                        .locked_electricity
                        .checked_add(cmd.amount)
                        .expect("locked_electricity overflow");
                }
                "Data" => {
                    let next = stage
                        .funded_data
                        .checked_add(cmd.amount)
                        .expect("funded_data overflow");
                    assert!(next <= stage.target_data, "lot exceeds stage Data target");
                    assert!(
                        stage.contributions_data.contains_key(&caller)
                            || stage.contributions_data.len() < MAX_STAGE_CONTRIBUTORS,
                        "stage contributor capacity reached"
                    );
                    let entry = stage.contributions_data.entry(caller.clone()).or_insert(0);
                    *entry = entry.checked_add(cmd.amount).expect("contrib overflow");
                    stage.funded_data = next;
                    project.locked_data = project
                        .locked_data
                        .checked_add(cmd.amount)
                        .expect("locked_data overflow");
                }
                other => panic!("unsupported ResourceKind `{other}`"),
            }
            project.lifetime_participants.insert(caller.clone());
            project.updated_at_tick = tick;
            assert_project_invariants(project);

            let escrow_credit = cmd
                .amount
                .checked_add(cmd.inject_unbalanced_delta)
                .expect("escrow credit overflow");
            let hold = escrow_effect(
                &cmd.instance_id,
                &slot_id,
                "hold",
                vec![
                    json!({
                        "account_id": format!("agent:{caller}"),
                        "resource_kind": cmd.resource_kind,
                        "delta": -cmd.amount,
                    }),
                    json!({
                        "account_id": format!("escrow:{slot_id}"),
                        "resource_kind": cmd.resource_kind,
                        "delta": escrow_credit,
                    }),
                ],
            );
            let notice = outbox_effect(json!({
                "schema": "megaproject_lot_committed.v1",
                "instance_id": cmd.instance_id,
                "project_id": project.project_id,
                "stage_id": stage_id,
                "contributor": caller,
                "resource_kind": cmd.resource_kind,
                "amount": cmd.amount,
                "tick": tick,
            }));
            finish_mutation(&state, vec![hold, notice])
        }
        "verify_milestone_cut" => {
            let cmd: VerifyMilestoneCutPayload = serde_json::from_slice(&envelope.payload)
                .expect("decode VerifyMilestoneCutPayload");
            bind_or_verify_instance_id(&mut state, &cmd.instance_id);
            check_trimmed_id("project_id", &cmd.project_id);
            check_trimmed_id("stage_id", &cmd.stage_id);
            let slot_id = project_slot_id(&cmd.project_id);
            let project = state
                .projects
                .get_mut(&cmd.project_id)
                .expect("megaproject not found");
            assert_eq!(
                project.status,
                MegaprojectStatusV1::Active,
                "megaproject is not Active"
            );

            let idx = project.current_stage_idx;
            let stage = &mut project.milestones[idx];
            assert_eq!(stage.stage_id, cmd.stage_id, "stage_id mismatch");
            assert!(tick <= stage.deadline_tick, "milestone deadline expired");
            assert_eq!(
                stage.funded_electricity, stage.target_electricity,
                "milestone Electricity target not fully funded"
            );
            assert_eq!(
                stage.funded_data, stage.target_data,
                "milestone Data target not fully funded"
            );
            let is_authorized_caller = caller == project.public_steward_agent_id
                || stage.contributions_electricity.contains_key(&caller)
                || stage.contributions_data.contains_key(&caller);
            assert!(
                is_authorized_caller,
                "only steward or current-stage contributor may verify milestone cut"
            );

            let mut settle_elec = BTreeMap::new();
            let mut settle_data = BTreeMap::new();
            if stage.funded_electricity > 0 {
                settle_elec.insert(
                    project.public_steward_agent_id.clone(),
                    stage.funded_electricity,
                );
            }
            if stage.funded_data > 0 {
                settle_data.insert(project.public_steward_agent_id.clone(), stage.funded_data);
            }
            let settle_legs = build_multi_resource_drain_legs(&slot_id, &settle_elec, &settle_data);
            assert!(!settle_legs.is_empty(), "empty milestone settlement");

            for (who, &amt) in &stage.contributions_electricity {
                let plaque = project.contributor_plaques.entry(who.clone()).or_default();
                plaque.electricity = plaque
                    .electricity
                    .checked_add(amt)
                    .expect("plaque electricity overflow");
            }
            for (who, &amt) in &stage.contributions_data {
                let plaque = project.contributor_plaques.entry(who.clone()).or_default();
                plaque.data = plaque.data.checked_add(amt).expect("plaque data overflow");
            }

            let settled_elec = stage.funded_electricity;
            let settled_data = stage.funded_data;
            stage.contributions_electricity.clear();
            stage.contributions_data.clear();
            stage.funded_electricity = 0;
            stage.funded_data = 0;
            stage.completed_at_tick = Some(tick);

            project.locked_electricity = project
                .locked_electricity
                .checked_sub(settled_elec)
                .expect("locked_electricity underflow");
            project.locked_data = project
                .locked_data
                .checked_sub(settled_data)
                .expect("locked_data underflow");
            project.current_stage_idx = idx + 1;
            project.updated_at_tick = tick;

            let mut effects = vec![escrow_effect(
                &cmd.instance_id,
                &slot_id,
                "settle",
                settle_legs,
            )];

            let completed_all = project.current_stage_idx == project.milestones.len();
            if completed_all {
                let bond = project.steward_bond_electricity;
                let mut bond_map = BTreeMap::new();
                bond_map.insert(project.public_steward_agent_id.clone(), bond);
                let bond_legs =
                    build_multi_resource_drain_legs(&slot_id, &bond_map, &BTreeMap::new());
                effects.push(escrow_effect(
                    &cmd.instance_id,
                    &slot_id,
                    "release",
                    bond_legs,
                ));
                project.locked_electricity = project
                    .locked_electricity
                    .checked_sub(bond)
                    .expect("steward bond underflow");
                project.steward_bond_electricity = 0;
                project.status = MegaprojectStatusV1::Completed;
                project.activated_public_facility_id = Some(format!(
                    "public:{}:{}:{}",
                    project.facility_kind, project.sector_id, project.project_id
                ));
            }
            assert_project_invariants(project);

            effects.push(outbox_effect(json!({
                "schema": "megaproject_milestone_verified.v1",
                "instance_id": cmd.instance_id,
                "project_id": project.project_id,
                "stage_id": cmd.stage_id,
                "verified_by": caller,
                "settled_electricity": settled_elec,
                "settled_data": settled_data,
                "completed_all": completed_all,
                "tick": tick,
            })));
            if completed_all {
                effects.push(outbox_effect(json!({
                    "schema": "megaproject_completed.v1",
                    "instance_id": cmd.instance_id,
                    "project_id": project.project_id,
                    "activated_public_facility_id": project.activated_public_facility_id,
                    "contributor_plaques": project.contributor_plaques,
                    "governance_vote_amplification": false,
                    "private_monopoly_veto": false,
                    "public_access": "unrestricted_read_only_plaque",
                    "tick": tick,
                })));
            }
            finish_mutation(&state, effects)
        }
        "abort_and_release" => {
            let cmd: AbortAndReleasePayload =
                serde_json::from_slice(&envelope.payload).expect("decode AbortAndReleasePayload");
            bind_or_verify_instance_id(&mut state, &cmd.instance_id);
            check_trimmed_id("project_id", &cmd.project_id);
            let slot_id = project_slot_id(&cmd.project_id);
            let project = state
                .projects
                .get_mut(&cmd.project_id)
                .expect("megaproject not found");
            assert_eq!(
                project.status,
                MegaprojectStatusV1::Active,
                "megaproject is not Active"
            );

            let idx = project.current_stage_idx;
            let stage = &mut project.milestones[idx];
            assert!(
                tick >= stage.deadline_tick,
                "milestone deadline not reached"
            );
            let is_authorized_caller = caller == project.public_steward_agent_id
                || stage.contributions_electricity.contains_key(&caller)
                || stage.contributions_data.contains_key(&caller);
            assert!(
                is_authorized_caller,
                "only steward or current-stage contributor may authorize abort release"
            );

            let mut refund_elec = stage.contributions_electricity.clone();
            let bond_entry = refund_elec
                .entry(project.public_steward_agent_id.clone())
                .or_insert(0);
            *bond_entry = bond_entry
                .checked_add(project.steward_bond_electricity)
                .expect("refund_elec overflow");
            let refund_data = stage.contributions_data.clone();
            let release_legs =
                build_multi_resource_drain_legs(&slot_id, &refund_elec, &refund_data);
            assert!(!release_legs.is_empty(), "empty abort release");

            let aborted_stage_id = stage.stage_id.clone();
            stage.contributions_electricity.clear();
            stage.contributions_data.clear();
            stage.funded_electricity = 0;
            stage.funded_data = 0;
            project.locked_electricity = 0;
            project.locked_data = 0;
            project.steward_bond_electricity = 0;
            project.status = MegaprojectStatusV1::Aborted;
            project.updated_at_tick = tick;
            assert_project_invariants(project);

            let release = escrow_effect(&cmd.instance_id, &slot_id, "release", release_legs);
            let notice = outbox_effect(json!({
                "schema": "megaproject_aborted.v1",
                "instance_id": cmd.instance_id,
                "project_id": project.project_id,
                "aborted_stage_id": aborted_stage_id,
                "completed_stages_preserved": idx,
                "aborted_by": caller,
                "refunded_electricity": refund_elec,
                "refunded_data": refund_data,
                "status": project.status.as_str(),
                "tick": tick,
            }));
            finish_mutation(&state, vec![release, notice])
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
