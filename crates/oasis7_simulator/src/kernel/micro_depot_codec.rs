//! Micro-depot wire data types, quote evaluation, and WASM call/proposal codecs.

use oasis7_domain_types::chain_resource_hash::sha256_hex;
use oasis7_wasm_abi::{
    ModuleCallCaller, ModuleCallInput, ModuleCallOrigin, ModuleCallRequest, ModuleContext,
    ModuleLimits, ModuleOutput, ModuleSandbox,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use super::super::types::{ActionId, FacilityId, LocationId, ResourceKind};
use super::micro_depot_validation::{validate_micro_depot_input, validate_micro_depot_proposal};
use super::to_canonical_cbor;
use super::types::MicroDepotProposalResourceDebit;

pub const MICRO_DEPOT_PROPOSAL_EMIT_KIND: &str = "micro_depot.proposal";
pub const MICRO_DEPOT_DEBIT_AMOUNT_NONE: i64 = 0;
pub const MICRO_DEPOT_DEBIT_AMOUNT_LOW: i64 = 1;
pub const MICRO_DEPOT_DEBIT_AMOUNT_MEDIUM: i64 = 3;
pub const MICRO_DEPOT_DEBIT_AMOUNT_HIGH: i64 = 5;
pub const MICRO_DEPOT_DEBIT_AMOUNT_CRITICAL: i64 = 8;
pub const MICRO_DEPOT_INSTALL_DATA_COST: i64 = 10;
pub const MICRO_DEPOT_INSTALL_SINK_DATA_COST: i64 = 2;
pub const MICRO_DEPOT_UPKEEP_DATA_COST: i64 = 1;
pub const MICRO_DEPOT_INITIAL_INVENTORY_UNITS_PER_KIND: i64 = 8;
pub const MICRO_DEPOT_THROUGHPUT_LIMIT_UNITS_PER_EPOCH: i64 = 16;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicroDepotEvalInput {
    pub schema_version: String,
    pub module_id: String,
    pub module_version: String,
    pub action: MicroDepotActionContext,
    pub player: MicroDepotPlayerContext,
    pub depot: MicroDepotFacilityContext,
    pub context: MicroDepotRegionContext,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicroDepotActionContext {
    pub action_id: ActionId,
    pub kind: MicroDepotActionKind,
    pub target_id: String,
    pub base_cost_class: MicroDepotPressureClass,
    pub base_risk_class: MicroDepotPressureClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker_type: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MicroDepotActionKind {
    Repair,
    Logistics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MicroDepotPressureClass {
    None,
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicroDepotPlayerContext {
    pub account_id: String,
    pub claim_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicroDepotFacilityContext {
    pub facility_id: String,
    pub status: MicroDepotStatus,
    pub owner_claim_id: String,
    pub capacity_class: MicroDepotPressureClass,
    #[serde(default)]
    pub inventory_revision: u64,
    #[serde(default)]
    pub current_epoch: u64,
    #[serde(default)]
    pub available_units_by_kind: BTreeMap<String, i64>,
    #[serde(default)]
    pub throughput_remaining_units: i64,
    #[serde(default)]
    pub throughput_limit_units_per_epoch: i64,
    #[serde(default)]
    pub supported_resource_kinds: Vec<String>,
    pub service_radius_cm: i64,
    pub upkeep_paid: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MicroDepotStatus {
    Active,
    Degraded,
    UpkeepGrace,
    Suspended,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicroDepotRegionContext {
    pub distance_to_target_cm: i64,
    pub resource_gap_class: MicroDepotPressureClass,
    pub route_pressure_class: MicroDepotPressureClass,
    pub region_pressure_class: MicroDepotPressureClass,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicroDepotProposal {
    pub action_id: ActionId,
    pub facility_id: String,
    pub decision: MicroDepotDecision,
    pub cost_delta_class: MicroDepotDeltaClass,
    pub risk_delta_class: MicroDepotDeltaClass,
    pub wait_delta_class: MicroDepotDeltaClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker_change: Option<String>,
    #[serde(default)]
    pub consumed_resource_classes: Vec<MicroDepotConsumedResourceClass>,
    #[serde(default)]
    pub resource_debits: Vec<MicroDepotProposalResourceDebit>,
    #[serde(default)]
    pub evaluated_inventory_revision: u64,
    #[serde(default)]
    pub evaluated_epoch: u64,
    pub explanation_code: String,
    pub proposal_hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MicroDepotDecision {
    Applicable,
    NotApplicable,
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MicroDepotDeltaClass {
    MajorDecrease,
    MinorDecrease,
    None,
    MinorIncrease,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicroDepotConsumedResourceClass {
    pub resource_kind: String,
    pub amount_class: MicroDepotPressureClass,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicroDepotQuotePreview {
    pub module_id: String,
    pub wasm_hash: String,
    pub entrypoint: String,
    pub proposal: MicroDepotProposal,
    pub effect: MicroDepotEffectPreview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicroDepotEffectPreview {
    pub cost_delta_class: MicroDepotDeltaClass,
    pub risk_delta_class: MicroDepotDeltaClass,
    pub wait_delta_class: MicroDepotDeltaClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker_change: Option<String>,
    #[serde(default)]
    pub consumed_resource_classes: Vec<MicroDepotConsumedResourceClass>,
    pub explanation_code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicroDepotPlayerFacilitySnapshot {
    pub facility_id: FacilityId,
    #[serde(default)]
    pub owner_claim_id: String,
    pub status: String,
    pub location_id: LocationId,
    pub service_radius_cm: i64,
    #[serde(default)]
    pub inventory_revision: u64,
    #[serde(default)]
    pub available_units_by_kind: BTreeMap<String, i64>,
    #[serde(default)]
    pub throughput_epoch: u64,
    #[serde(default)]
    pub throughput_remaining_units: i64,
    #[serde(default)]
    pub throughput_limit_units_per_epoch: i64,
    #[serde(default)]
    pub supported_resource_kinds: Vec<String>,
    pub module_id: String,
    pub module_version: String,
    pub wasm_hash: String,
    pub upkeep_paid: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_receipt_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_proposal_hash: Option<String>,
    #[serde(default)]
    pub available_actions: Vec<String>,
}

#[derive(Serialize)]
struct MicroDepotProposalHashPayload<'a> {
    input: &'a MicroDepotEvalInput,
    proposal: MicroDepotProposal,
}

pub fn compute_micro_depot_proposal_hash(
    input: &MicroDepotEvalInput,
    proposal: &MicroDepotProposal,
) -> Result<String, String> {
    if input.schema_version == "micro_depot.eval.v1" {
        return super::micro_depot_v1::proposal_hash(input, proposal);
    }
    let mut canonical_proposal = proposal.clone();
    canonical_proposal.proposal_hash.clear();
    if input.schema_version == "micro_depot.eval.v2" {
        canonical_proposal.consumed_resource_classes.clear();
    }
    let payload = MicroDepotProposalHashPayload {
        input,
        proposal: canonical_proposal,
    };
    let bytes = to_canonical_cbor(&payload)?;
    Ok(format!("sha256:{}", sha256_hex(&bytes)))
}

pub fn evaluate_micro_depot_quote_with_module<S>(
    input: &MicroDepotEvalInput,
    module_id: impl Into<String>,
    wasm_hash: impl Into<String>,
    entrypoint: impl Into<String>,
    wasm_bytes: Vec<u8>,
    limits: ModuleLimits,
    sandbox: Arc<Mutex<S>>,
) -> Result<MicroDepotQuotePreview, String>
where
    S: ModuleSandbox + Send + 'static,
{
    validate_micro_depot_input(input)?;

    let module_id = module_id.into();
    let wasm_hash = wasm_hash.into();
    let entrypoint = entrypoint.into();
    if module_id.trim().is_empty() {
        return Err("micro_depot module_id is empty".to_string());
    }
    if wasm_hash.trim().is_empty() {
        return Err("micro_depot wasm_hash is empty".to_string());
    }
    if entrypoint.trim().is_empty() {
        return Err("micro_depot entrypoint is empty".to_string());
    }
    if wasm_bytes.is_empty() {
        return Err(format!(
            "micro_depot wasm bytes are empty for hash {wasm_hash}"
        ));
    }

    let request = build_micro_depot_wasm_call_request(
        input,
        &module_id,
        &wasm_hash,
        &entrypoint,
        wasm_bytes,
        limits,
    )?;
    let output = {
        let mut locked = sandbox
            .lock()
            .map_err(|_| "micro_depot wasm sandbox mutex poisoned".to_string())?;
        locked.call(&request).map_err(|failure| {
            format!(
                "micro_depot module call failed {:?}: {}",
                failure.code, failure.detail
            )
        })?
    };
    let proposal = parse_micro_depot_proposal(input, &output)?;
    let effect = MicroDepotEffectPreview {
        cost_delta_class: proposal.cost_delta_class,
        risk_delta_class: proposal.risk_delta_class,
        wait_delta_class: proposal.wait_delta_class,
        blocker_change: proposal.blocker_change.clone(),
        consumed_resource_classes: if input.schema_version == "micro_depot.eval.v1" {
            proposal.consumed_resource_classes.clone()
        } else {
            Vec::new()
        },
        explanation_code: proposal.explanation_code.clone(),
    };

    Ok(MicroDepotQuotePreview {
        module_id,
        wasm_hash,
        entrypoint,
        proposal,
        effect,
    })
}

pub(super) fn micro_depot_resource_debits(
    proposal: &MicroDepotProposal,
) -> Result<Vec<MicroDepotProposalResourceDebit>, String> {
    if !proposal.resource_debits.is_empty() {
        return Ok(proposal.resource_debits.clone());
    }
    proposal
        .consumed_resource_classes
        .iter()
        .map(|consumed| {
            let kind = micro_depot_resource_kind(&consumed.resource_kind)?;
            let amount = micro_depot_amount_for_pressure(consumed.amount_class);
            Ok(MicroDepotProposalResourceDebit {
                resource_kind: kind,
                units: amount,
            })
        })
        .filter(|result| match result {
            Ok(debit) => debit.units > 0,
            Err(_) => true,
        })
        .collect()
}

fn micro_depot_resource_kind(value: &str) -> Result<ResourceKind, String> {
    match value.trim() {
        "data" => Ok(ResourceKind::Data),
        "electricity" => Ok(ResourceKind::Electricity),
        other => Err(format!("unsupported micro_depot resource kind: {other}")),
    }
}

pub(super) fn ensure_micro_depot_supported_resources(
    supported_resource_kinds: &[String],
    debits: &[MicroDepotProposalResourceDebit],
) -> Result<(), String> {
    for debit in debits {
        let required = micro_depot_resource_kind_label(debit.resource_kind);
        if !supported_resource_kinds.iter().any(|kind| kind == required) {
            return Err(format!(
                "micro_depot resource kind {required} is not supported by facility"
            ));
        }
    }
    Ok(())
}

pub(super) fn micro_depot_resource_kind_label(kind: ResourceKind) -> &'static str {
    match kind {
        ResourceKind::Data => "data",
        ResourceKind::Electricity => "electricity",
    }
}

fn micro_depot_amount_for_pressure(class: MicroDepotPressureClass) -> i64 {
    match class {
        MicroDepotPressureClass::None => MICRO_DEPOT_DEBIT_AMOUNT_NONE,
        MicroDepotPressureClass::Low => MICRO_DEPOT_DEBIT_AMOUNT_LOW,
        MicroDepotPressureClass::Medium => MICRO_DEPOT_DEBIT_AMOUNT_MEDIUM,
        MicroDepotPressureClass::High => MICRO_DEPOT_DEBIT_AMOUNT_HIGH,
        MicroDepotPressureClass::Critical => MICRO_DEPOT_DEBIT_AMOUNT_CRITICAL,
    }
}

pub(super) fn micro_depot_action_kind_label(kind: MicroDepotActionKind) -> &'static str {
    match kind {
        MicroDepotActionKind::Repair => "repair",
        MicroDepotActionKind::Logistics => "logistics",
    }
}

pub(super) fn micro_depot_delta_class_label(class: MicroDepotDeltaClass) -> &'static str {
    match class {
        MicroDepotDeltaClass::MajorDecrease => "major_decrease",
        MicroDepotDeltaClass::MinorDecrease => "minor_decrease",
        MicroDepotDeltaClass::None => "none",
        MicroDepotDeltaClass::MinorIncrease => "minor_increase",
    }
}

pub(super) fn build_micro_depot_wasm_call_request(
    input: &MicroDepotEvalInput,
    module_id: &str,
    wasm_hash: &str,
    entrypoint: &str,
    wasm_bytes: Vec<u8>,
    limits: ModuleLimits,
) -> Result<ModuleCallRequest, String> {
    let action_bytes = if input.schema_version == "micro_depot.eval.v1" {
        super::micro_depot_v1::input_bytes(input)?
    } else {
        to_canonical_cbor(input)?
    };
    let trace_id = format!(
        "micro-depot-quote-{}-{}",
        input.depot.facility_id, input.action.action_id
    );
    let call_input = ModuleCallInput {
        ctx: ModuleContext {
            v: "wasm-1".to_string(),
            module_id: module_id.to_string(),
            trace_id: trace_id.clone(),
            time: 0,
            origin: ModuleCallOrigin {
                kind: "micro_depot_quote".to_string(),
                id: input.action.action_id.to_string(),
            },
            caller: ModuleCallCaller::System {
                system_id: "micro_depot_quote".to_string(),
            },
            limits: limits.clone(),
            stage: Some("micro_depot_evaluate_quote".to_string()),
            world_config_hash: None,
            manifest_hash: None,
            journal_height: None,
            module_version: Some(input.module_version.clone()),
            module_kind: Some("pure".to_string()),
            module_role: Some("gameplay".to_string()),
        },
        event: None,
        action: Some(action_bytes),
        state: None,
    };
    let input_bytes = to_canonical_cbor(&call_input)?;

    Ok(ModuleCallRequest {
        module_id: module_id.to_string(),
        wasm_hash: wasm_hash.to_string(),
        trace_id,
        entrypoint: entrypoint.to_string(),
        input: input_bytes,
        limits,
        wasm_bytes: wasm_bytes.into(),
    })
}

pub(super) fn parse_micro_depot_proposal(
    input: &MicroDepotEvalInput,
    output: &ModuleOutput,
) -> Result<MicroDepotProposal, String> {
    let mut proposal = None;
    for emit in &output.emits {
        if emit.kind != MICRO_DEPOT_PROPOSAL_EMIT_KIND {
            continue;
        }
        if proposal.is_some() {
            return Err("multiple micro_depot.proposal emits in wasm module output".to_string());
        }
        let parsed: MicroDepotProposal = serde_json::from_value(emit.payload.clone())
            .map_err(|err| format!("failed to decode micro_depot.proposal payload: {err}"))?;
        proposal = Some(parsed);
    }

    let proposal = proposal
        .ok_or_else(|| "missing micro_depot.proposal emit in wasm module output".to_string())?;
    validate_micro_depot_proposal(input, &proposal)?;
    Ok(proposal)
}
