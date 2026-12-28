//! Single-commit `SC-32` open-institution vertical exemplar execution pipeline,
//! governed single-pilot activation & `admission_freeze` lifecycle, `CommandOperationKeyV1`
//! idempotency / zero-replay-credit enforcement, Tier-2 `KernelEscrowAdapter` + `P3-3`
//! `DurableEffectOutboxRecordV1` staging, and snapshot/replay delta projection
//! (`DES-WR-SC32-V1` §4.2, §5.1–§5.4, §6, §7, §10.1; `AC-43` / `PRD-WORLD_RUNTIME-045`).

use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::ContinuousAgentTurnContextV1;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_domain_types::chain_resource_hash::is_sha256_hex;
use oasis7_wasm_abi::{
    AgentCommandResponse, CapabilityCatalogSnapshot, CapabilityGrantV2, CapabilitySubject,
    ModuleCommandEnvelope, ModuleEffectIntent, ModuleKind, ModuleManifest, ModuleSandbox,
    canonical_hash, capability_scope_hash,
};
use oasis7_world_state::{
    AgentCell, AgentEscrowResourceDeltaV1, CapabilityAuthorizationAuditReceipt,
    CapabilityAuthorizationEvent, CapabilityAuthorizationNonceRecord, CapabilityBudgetAccount,
    CapabilityEffectReceiptLink, CommandOperationKeyV1, DurableEffectOutboxKeyV1,
    DurableEffectOutboxRecordV1, DurableEffectOutboxSpecV1, EscrowHoldEffectIntentV1,
    EscrowHoldKeyV1, EscrowSlotRecordV1, GovernedSc32PilotActivationV1, InstitutionEscrowError,
    InstitutionExecutionReceiptV1, InstitutionJournalEventV1, MAX_ESCROW_HOLDS_RECORDS,
    MAX_INSTITUTION_EXECUTION_RECEIPTS, ModuleInstanceCommandTargetV1, WorldError, WorldEventBody,
    WorldTime, derive_escrow_updates_digest_v1, derive_institution_execution_receipt_id_v1,
};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::domains::institutions::{
    EFFECT_KIND_STORM_RECEIPT_VERIFY_V1, EscrowPlanningContext, KernelEscrowAdapter,
    KernelStormReceiptVerifier, SC32_CONSUMED_STORM_CLAIM_RECEIPTS_KEY,
    StormReceiptVerifyEffectIntentV1, resolve_sc32_command_target, sc32_classification_matrix,
    validate_governed_pilot_activation,
};
use crate::state::CommandStateOverlay;
use crate::util::{sha256_hex, to_canonical_cbor};

use super::World;
use super::capability_authorization::deny;
use super::capability_authorization_command::{CommandPreflight, CommandValidation};
use super::capability_authorization_command_stage::{
    PreparedCapabilityAuthorizationProjection, PreparedTrustedCommand, TrustedCommandStage,
};
use super::capability_authorization_state::capability_actual_units;

const EFFECT_KIND_ESCROW_HOLD_V1: &str = "escrow.hold.v1";
const EFFECT_KIND_OUTBOX_NOTICE_V1: &str = "outbox.notice.v1";
const OUTBOX_NOTICE_RECORD_KIND_V1: &str = "contract_lifecycle_notice.v1";
const COST_QUOTE_SCHEMA_V1: &str = "module-command-cost-quote.v1";

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PreparedInstitutionMigrationEvent {
    expected_event: CapabilityAuthorizationEvent,
    next_pilot_activation: Option<Option<GovernedSc32PilotActivationV1>>,
    updated_agents: BTreeMap<String, AgentCell>,
    updated_escrow_holds: BTreeMap<EscrowHoldKeyV1, EscrowSlotRecordV1>,
    inserted_receipt: Option<(CommandOperationKeyV1, InstitutionExecutionReceiptV1)>,
}

impl PreparedInstitutionMigrationEvent {
    pub(crate) fn matches_event(&self, event: &CapabilityAuthorizationEvent) -> bool {
        &self.expected_event == event
    }

    pub(crate) fn prospective_state_root_hash(&self, world: &World) -> Result<String, WorldError> {
        if self.updated_agents.is_empty() {
            return world.current_state_root_hash();
        }
        let (empty_states, empty_resources) = (BTreeMap::new(), BTreeMap::new());
        world.state_root_hash_with_command_and_module_visual_overlay(
            CommandStateOverlay {
                module_states: &empty_states,
                resources: &empty_resources,
                agents: &self.updated_agents,
            },
            &world.state.module_visual_entities,
        )
    }

    pub(crate) fn install_infallible(self, world: &mut World) {
        if let Some(pilot_state) = self.next_pilot_activation {
            world.sc32_pilot_activation = pilot_state;
        }
        world.state.agents.extend(self.updated_agents);
        world.escrow_holds.extend(self.updated_escrow_holds);
        if let Some((op_key, receipt)) = self.inserted_receipt {
            world.institution_execution_receipts.insert(op_key, receipt);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstitutionCommandOutcomeV1 {
    Preview {
        target: ModuleInstanceCommandTargetV1,
        reservation_units: i64,
        remaining_budget_units: i64,
    },
    Idempotent {
        receipt: Box<InstitutionExecutionReceiptV1>,
    },
    NoEffect,
    Committed {
        receipt: Box<InstitutionExecutionReceiptV1>,
        outbox_records: Vec<DurableEffectOutboxRecordV1>,
    },
}

#[derive(Debug, Clone)]
pub struct TrustedInstitutionCommandInputV1 {
    pub operation_key: CommandOperationKeyV1,
    pub grant: CapabilityGrantV2,
    pub catalog: CapabilityCatalogSnapshot,
    pub response: AgentCommandResponse,
}

#[derive(Debug, Clone)]
pub struct GovernedInstitutionCommandInputV1 {
    pub operation_key: CommandOperationKeyV1,
    pub grant: CapabilityGrantV2,
    pub catalog: CapabilityCatalogSnapshot,
    pub response: AgentCommandResponse,
    pub turn_context: ContinuousAgentTurnContextV1,
    pub quote: JsonValue,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct GovernedInstitutionQuoteV1 {
    schema_version: String,
    quote_id: String,
    quote_digest: String,
    units: u64,
    valid_until_tick: u64,
    module_id: String,
    module_version: String,
    #[serde(default)]
    instance_id: Option<String>,
    schema_hash: String,
}

impl GovernedInstitutionQuoteV1 {
    fn validate_for(
        &self,
        world: &World,
        response: &AgentCommandResponse,
        expected_inst: &str,
    ) -> Result<(), WorldError> {
        let sel = &response.selected_entry;
        if self.schema_version != COST_QUOTE_SCHEMA_V1
            || self.quote_id.trim().is_empty()
            || self.module_id != sel.module_id
            || self.module_version != sel.module_version
            || self.schema_hash != sel.schema_hash
        {
            return Err(deny("runtime_denied: governed cost quote binding mismatch"));
        }
        let Some(qi) = self.instance_id.as_deref() else {
            return Err(InstitutionEscrowError::target_missing("quote instance").into_world_error());
        };
        if qi != expected_inst {
            return Err(
                InstitutionEscrowError::target_mismatch("quote instance").into_world_error()
            );
        }
        let ok_digest = self
            .quote_digest
            .strip_prefix("blake3:")
            .is_some_and(is_sha256_hex);
        if self.units == 0
            || self.valid_until_tick < world.state.time
            || !ok_digest
            || !is_sha256_hex(&self.schema_hash)
        {
            return Err(deny("stale: governed cost quote expired or digest invalid"));
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct CanonicalInstitutionInputHashPreimage<'a> {
    operation_key: &'a CommandOperationKeyV1,
    envelope: &'a ModuleCommandEnvelope,
}

pub fn canonical_institution_command_input_hash(
    operation_key: &CommandOperationKeyV1,
    envelope: &ModuleCommandEnvelope,
) -> Result<String, InstitutionEscrowError> {
    operation_key.validate()?;
    let cbor = to_canonical_cbor(&CanonicalInstitutionInputHashPreimage {
        operation_key,
        envelope,
    })
    .map_err(|e| InstitutionEscrowError::codec(format!("input hash cbor: {e:?}")))?;
    Ok(blake3::hash(&cbor).to_hex().to_string())
}

fn subject_identifier(subject: &CapabilitySubject) -> &str {
    match subject {
        CapabilitySubject::Agent { agent_id, .. } => agent_id.as_str(),
        CapabilitySubject::Module { module_id, .. } => module_id.as_str(),
        CapabilitySubject::System { system_id, .. } => system_id.as_str(),
    }
}

fn validate_outer_operation_binding(
    op_key: &CommandOperationKeyV1,
    grant: &CapabilityGrantV2,
    catalog: &CapabilityCatalogSnapshot,
    resp: &AgentCommandResponse,
) -> Result<(), WorldError> {
    if resp.audience.target_kind != "module_instance" {
        return Err(InstitutionEscrowError::target_missing("audience kind").into_world_error());
    }
    let Some(resp_inst) = resp.audience.target_id.as_deref() else {
        return Err(InstitutionEscrowError::target_missing("audience target_id").into_world_error());
    };
    let exp = Some(op_key.instance_id.as_str());
    if resp_inst != op_key.instance_id
        || grant.audience.target_kind != "module_instance"
        || grant.audience.target_id.as_deref() != exp
        || catalog.audience.target_kind != "module_instance"
        || catalog.audience.target_id.as_deref() != exp
    {
        return Err(InstitutionEscrowError::target_mismatch("audience target").into_world_error());
    }
    if op_key.world_id != grant.audience.world_id
        || op_key.grant_id != grant.grant_id
        || op_key.subject_id != subject_identifier(&grant.subject)
    {
        return Err(deny("operation_key mismatches authenticated grant"));
    }
    Ok(())
}

impl TrustedCommandStage<'_> {
    fn stage_institution_escrow_settlement(
        &mut self,
        updated_agents: BTreeMap<String, AgentCell>,
        updated_slots: BTreeMap<EscrowHoldKeyV1, EscrowSlotRecordV1>,
    ) {
        self.agent_updates.extend(updated_agents);
        self.escrow_holds_updates.extend(updated_slots);
    }

    fn record_staged_institution_settlement(
        &mut self,
        receipt: InstitutionExecutionReceiptV1,
        escrow_updates: Vec<EscrowSlotRecordV1>,
        agent_escrow_deltas: Vec<AgentEscrowResourceDeltaV1>,
    ) -> Result<(), WorldError> {
        let auth_event = InstitutionJournalEventV1::CommandSettled {
            receipt: Box::new(receipt.clone()),
            escrow_updates,
            agent_escrow_deltas,
        }
        .to_capability_authorization_event()
        .map_err(|e| e.into_world_error())?;
        self.append_event(WorldEventBody::CapabilityAuthorization(auth_event))?;
        self.institution_execution_receipt_updates
            .insert(receipt.operation_key.clone(), receipt);
        Ok(())
    }

    fn staged_runtime_resource_fees(&self) -> BTreeMap<ResourceKind, i64> {
        let mut fees = BTreeMap::new();
        for event in &self.events {
            if let WorldEventBody::ModuleRuntimeCharged(c) = &event.body {
                for (k, v) in [
                    (c.compute_fee_kind, c.compute_fee_amount),
                    (c.electricity_fee_kind, c.electricity_fee_amount),
                ] {
                    if v > 0 {
                        *fees.entry(k).or_insert(0) += v;
                    }
                }
            }
        }
        fees
    }
}

#[derive(Serialize)]
struct InstitutionFullStateCommitment<'a> {
    world_state_root: &'a str,
    capability_authorization_root: &'a str,
    sc32_pilot_activation: &'a Option<GovernedSc32PilotActivationV1>,
    escrow_holds: &'a BTreeMap<EscrowHoldKeyV1, EscrowSlotRecordV1>,
    institution_execution_receipts:
        &'a BTreeMap<CommandOperationKeyV1, InstitutionExecutionReceiptV1>,
    durable_effect_outbox: &'a BTreeMap<DurableEffectOutboxKeyV1, DurableEffectOutboxRecordV1>,
}

impl World {
    pub fn escrow_holds(&self) -> &BTreeMap<EscrowHoldKeyV1, EscrowSlotRecordV1> {
        &self.escrow_holds
    }
    pub fn escrow_hold_record(&self, key: &EscrowHoldKeyV1) -> Option<&EscrowSlotRecordV1> {
        self.escrow_holds.get(key)
    }
    pub fn sc32_pilot_activation(&self) -> Option<&GovernedSc32PilotActivationV1> {
        self.sc32_pilot_activation.as_ref()
    }
    pub fn institution_execution_receipts(
        &self,
    ) -> &BTreeMap<CommandOperationKeyV1, InstitutionExecutionReceiptV1> {
        &self.institution_execution_receipts
    }
    pub fn institution_execution_receipt(
        &self,
        key: &CommandOperationKeyV1,
    ) -> Option<&InstitutionExecutionReceiptV1> {
        self.institution_execution_receipts.get(key)
    }
    pub fn sc32_classification_matrix(&self) -> BTreeMap<String, String> {
        sc32_classification_matrix(self)
    }

    pub fn institution_full_state_root_hex(&self) -> Result<String, WorldError> {
        let world_state_root = self.current_state_root_hash()?;
        let cbor = to_canonical_cbor(&InstitutionFullStateCommitment {
            world_state_root: &world_state_root,
            capability_authorization_root: &self.capability_authorization_root,
            sc32_pilot_activation: &self.sc32_pilot_activation,
            escrow_holds: &self.escrow_holds,
            institution_execution_receipts: &self.institution_execution_receipts,
            durable_effect_outbox: &self.durable_effect_outbox,
        })?;
        Ok(sha256_hex(&cbor))
    }

    pub(crate) fn validate_snapshot_institution_sidecars(
        escrow_holds: &BTreeMap<EscrowHoldKeyV1, EscrowSlotRecordV1>,
        pilot_activation: Option<&GovernedSc32PilotActivationV1>,
        receipts: &BTreeMap<CommandOperationKeyV1, InstitutionExecutionReceiptV1>,
    ) -> Result<(), WorldError> {
        if escrow_holds.len() > MAX_ESCROW_HOLDS_RECORDS {
            return Err(InstitutionEscrowError::capacity("escrow_holds").into_world_error());
        }
        for (k, slot) in escrow_holds {
            k.validate().map_err(|e| e.into_world_error())?;
            slot.validate().map_err(|e| e.into_world_error())?;
            if &slot.key() != k {
                return Err(InstitutionEscrowError::codec("escrow key mismatch").into_world_error());
            }
        }
        if let Some(p) = pilot_activation {
            p.validate().map_err(|e| e.into_world_error())?;
        }
        if receipts.len() > MAX_INSTITUTION_EXECUTION_RECEIPTS {
            return Err(InstitutionEscrowError::capacity("receipts").into_world_error());
        }
        for (k, r) in receipts {
            k.validate().map_err(|e| e.into_world_error())?;
            r.validate().map_err(|e| e.into_world_error())?;
            if &r.operation_key != k {
                return Err(
                    InstitutionEscrowError::codec("receipt key mismatch").into_world_error()
                );
            }
        }
        Ok(())
    }

    pub(crate) fn prepare_raw_institution_migration_event(
        &self,
        event: &CapabilityAuthorizationEvent,
        _time: WorldTime,
    ) -> Result<PreparedInstitutionMigrationEvent, WorldError> {
        let decoded = InstitutionJournalEventV1::from_capability_authorization_event(event)
            .map_err(|e| e.into_world_error())?;
        match decoded {
            InstitutionJournalEventV1::PilotActivated { activation } => {
                validate_governed_pilot_activation(self, &activation)
                    .map_err(|e| e.into_world_error())?;
                Ok(PreparedInstitutionMigrationEvent {
                    expected_event: event.clone(),
                    next_pilot_activation: Some(Some(activation)),
                    updated_agents: BTreeMap::new(),
                    updated_escrow_holds: BTreeMap::new(),
                    inserted_receipt: None,
                })
            }
            InstitutionJournalEventV1::PilotFreezeUpdated {
                admission_frozen,
                frozen_reason,
                updated_at_tick,
            } => {
                let mut next = self.sc32_pilot_activation.clone().ok_or_else(|| {
                    InstitutionEscrowError::pilot_not_activated("freeze without active pilot")
                        .into_world_error()
                })?;
                next.admission_frozen = admission_frozen;
                next.frozen_reason = admission_frozen.then_some(frozen_reason).flatten();
                next.updated_at_tick = updated_at_tick;
                next.validate().map_err(|e| e.into_world_error())?;
                Ok(PreparedInstitutionMigrationEvent {
                    expected_event: event.clone(),
                    next_pilot_activation: Some(Some(next)),
                    updated_agents: BTreeMap::new(),
                    updated_escrow_holds: BTreeMap::new(),
                    inserted_receipt: None,
                })
            }
            InstitutionJournalEventV1::CommandSettled {
                receipt,
                escrow_updates,
                agent_escrow_deltas,
            } => {
                receipt.validate().map_err(|e| e.into_world_error())?;
                if self
                    .institution_execution_receipts
                    .contains_key(&receipt.operation_key)
                {
                    return Err(
                        InstitutionEscrowError::idempotency_conflict("dup CommandSettled")
                            .into_world_error(),
                    );
                }
                let (updated_agents, updated_escrow_holds) =
                    KernelEscrowAdapter::verify_and_plan_replayed_settlement(
                        &self.state.agents,
                        &self.escrow_holds,
                        &receipt.target.instance_id,
                        &receipt.escrow_digest,
                        &escrow_updates,
                        &agent_escrow_deltas,
                    )
                    .map_err(|e| e.into_world_error())?;
                let op_key = receipt.operation_key.clone();
                Ok(PreparedInstitutionMigrationEvent {
                    expected_event: event.clone(),
                    next_pilot_activation: None,
                    updated_agents,
                    updated_escrow_holds,
                    inserted_receipt: Some((op_key, *receipt)),
                })
            }
        }
    }

    pub fn activate_governed_sc32_pilot(
        &mut self,
        activation: GovernedSc32PilotActivationV1,
    ) -> Result<(), WorldError> {
        self.ensure_not_status_unknown_fenced()?;
        validate_governed_pilot_activation(self, &activation).map_err(|e| e.into_world_error())?;
        let ev = InstitutionJournalEventV1::PilotActivated { activation }
            .to_capability_authorization_event()
            .map_err(|e| e.into_world_error())?;
        self.append_event(WorldEventBody::CapabilityAuthorization(ev), None)?;
        Ok(())
    }

    pub fn update_governed_sc32_pilot_freeze(
        &mut self,
        admission_frozen: bool,
        frozen_reason: Option<String>,
    ) -> Result<(), WorldError> {
        self.ensure_not_status_unknown_fenced()?;
        let ev = InstitutionJournalEventV1::PilotFreezeUpdated {
            admission_frozen,
            frozen_reason,
            updated_at_tick: self.state.time,
        }
        .to_capability_authorization_event()
        .map_err(|e| e.into_world_error())?;
        self.append_event(WorldEventBody::CapabilityAuthorization(ev), None)?;
        Ok(())
    }

    pub fn preview_trusted_institution_command(
        &self,
        input: &TrustedInstitutionCommandInputV1,
    ) -> Result<InstitutionCommandOutcomeV1, WorldError> {
        Ok(self
            .prepare_institution_command(
                &input.operation_key,
                input.grant.clone(),
                input.catalog.clone(),
                input.response.clone(),
                None,
                None,
            )?
            .0)
    }

    pub fn execute_trusted_institution_command(
        &mut self,
        input: TrustedInstitutionCommandInputV1,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<InstitutionCommandOutcomeV1, WorldError> {
        let (outcome, prepared) = self.prepare_institution_command(
            &input.operation_key,
            input.grant,
            input.catalog,
            input.response,
            None,
            Some(sandbox),
        )?;
        self.install_prepared_institution_command(prepared)?;
        Ok(outcome)
    }

    pub fn preview_governed_institution_command(
        &self,
        input: &GovernedInstitutionCommandInputV1,
    ) -> Result<InstitutionCommandOutcomeV1, WorldError> {
        Ok(self
            .prepare_institution_command(
                &input.operation_key,
                input.grant.clone(),
                input.catalog.clone(),
                input.response.clone(),
                Some((&input.turn_context, &input.quote)),
                None,
            )?
            .0)
    }

    pub fn execute_governed_institution_command(
        &mut self,
        input: GovernedInstitutionCommandInputV1,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<InstitutionCommandOutcomeV1, WorldError> {
        let (outcome, prepared) = self.prepare_institution_command(
            &input.operation_key,
            input.grant,
            input.catalog,
            input.response,
            Some((&input.turn_context, &input.quote)),
            Some(sandbox),
        )?;
        self.install_prepared_institution_command(prepared)?;
        Ok(outcome)
    }

    fn install_prepared_institution_command(
        &mut self,
        prepared: Option<PreparedTrustedCommand>,
    ) -> Result<(), WorldError> {
        if let Some(prepared) = prepared {
            if self.take_fail_next_append_after_publication_prepare_for_test() {
                return Err(WorldError::ResourceBalanceInvalid {
                    reason: "injected append_event failure after publication preparation".into(),
                });
            }
            prepared.install(self)?;
        }
        Ok(())
    }

    fn prepare_institution_command(
        &self,
        operation_key: &CommandOperationKeyV1,
        grant: CapabilityGrantV2,
        catalog: CapabilityCatalogSnapshot,
        response: AgentCommandResponse,
        governed: Option<(&ContinuousAgentTurnContextV1, &JsonValue)>,
        sandbox: Option<&mut dyn ModuleSandbox>,
    ) -> Result<(InstitutionCommandOutcomeV1, Option<PreparedTrustedCommand>), WorldError> {
        self.ensure_not_status_unknown_fenced()?;
        operation_key.validate().map_err(|e| e.into_world_error())?;
        validate_outer_operation_binding(operation_key, &grant, &catalog, &response)?;

        let input_hash =
            canonical_institution_command_input_hash(operation_key, &response.envelope)
                .map_err(|e| e.into_world_error())?;
        if let Some(existing) = self.institution_execution_receipts.get(operation_key) {
            if existing.input_hash != input_hash {
                return Err(
                    InstitutionEscrowError::idempotency_conflict("mutated input_hash")
                        .into_world_error(),
                );
            }
            return Ok((
                InstitutionCommandOutcomeV1::Idempotent {
                    receipt: Box::new(existing.as_idempotent_view()),
                },
                None,
            ));
        }

        let (active_pilot, target) =
            resolve_sc32_command_target(self, &operation_key.world_id, &operation_key.instance_id)
                .map_err(|e| e.into_world_error())?;

        if let Some((turn_ctx, raw_quote)) = governed {
            serde_json::from_value::<GovernedInstitutionQuoteV1>(raw_quote.clone())
                .map_err(|_| deny("runtime_denied: malformed governed cost quote"))?
                .validate_for(self, &response, &target.instance_id)?;
            turn_ctx
                .validate_for_agent(&turn_ctx.agent_id)
                .map_err(|e| deny(format!("turn context: {e}")))?;
            if subject_identifier(&grant.subject) != turn_ctx.agent_id
                || !matches!(grant.subject, CapabilitySubject::Agent { .. })
            {
                return Err(deny("turn context agent is not the granted subject"));
            }
        }

        let CommandPreflight::Execute(CommandValidation {
            manifest,
            state_key,
            request_hash,
            nonce_key_hash,
            state_hash_before,
            world_head_before,
            budget_key,
            budget_before,
            budget_before_spent,
            reservation_units,
        }) = self.validate_institution_command_inputs(&grant, &catalog, &response, &mut |w| {
            w.verify_capability_authorization_root()
        })?
        else {
            return Err(
                InstitutionEscrowError::idempotency_conflict("nonce consumed").into_world_error(),
            );
        };
        if state_key != target.instance_id {
            return Err(InstitutionEscrowError::target_mismatch("state_key").into_world_error());
        }

        let Some(sandbox) = sandbox else {
            let cur_state = (manifest.kind == ModuleKind::Reducer).then(|| {
                self.state
                    .module_states
                    .get(state_key)
                    .cloned()
                    .unwrap_or_default()
            });
            self.encode_and_preflight_trusted_module_call_input(
                cur_state,
                manifest,
                &response,
                &grant.subject,
            )?;
            return Ok((
                InstitutionCommandOutcomeV1::Preview {
                    target,
                    reservation_units,
                    remaining_budget_units: budget_before,
                },
                None,
            ));
        };

        let CapabilitySubject::Agent {
            agent_id: caller_agent_id,
            ..
        } = &grant.subject
        else {
            return Err(
                InstitutionEscrowError::unauthorized("Agent subject required").into_world_error(),
            );
        };
        let caller_agent_id = caller_agent_id.clone();
        let pre_state_root = self.current_state_root_hash()?;
        let mut budget_account = self
            .capability_budget_accounts
            .get(&budget_key)
            .cloned()
            .ok_or_else(|| deny("capability budget account is not available"))?;
        let mut staged = TrustedCommandStage::new(self)?;
        staged.reserve_capability_budget(&mut budget_account, reservation_units)?;

        let inst_state =
            (manifest.kind == ModuleKind::Reducer).then(|| staged.module_state(state_key));
        let (trace_id, input_bytes) = self.encode_and_preflight_trusted_module_call_input(
            inst_state,
            manifest,
            &response,
            &grant.subject,
        )?;
        let output = staged
            .call_module_raw(
                &manifest.module_id,
                &trace_id,
                input_bytes.clone(),
                manifest,
                sandbox,
            )
            .map_err(|f| deny(format!("sandbox: {}", f.detail)))?;
        if (manifest.kind == ModuleKind::Pure && output.new_state.is_some())
            || output.tick_lifecycle.is_some()
        {
            return Err(deny("invalid institution module output envelope"));
        }
        self.validate_module_output_limits(
            &manifest.module_id,
            &manifest.limits,
            output.effects.len(),
            output.emits.len(),
            output.output_bytes,
        )?;

        let (escrow_intents, storm_receipt_intents, outbox_payloads) =
            self.collect_institution_effects(manifest, &response, &output.effects)?;
        if output.new_state.is_none()
            && escrow_intents.is_empty()
            && storm_receipt_intents.is_empty()
            && outbox_payloads.is_empty()
            && output.emits.is_empty()
        {
            return Ok((InstitutionCommandOutcomeV1::NoEffect, None));
        }

        let execution_receipt_id =
            derive_institution_execution_receipt_id_v1(operation_key, &input_hash)
                .map_err(|e| e.into_world_error())?;
        let updated_consumed_storm_receipts = if storm_receipt_intents.is_empty() {
            None
        } else {
            Some(
                KernelStormReceiptVerifier::verify_and_encode_consumption(
                    &self.state,
                    &target.instance_id,
                    &caller_agent_id,
                    &execution_receipt_id,
                    &storm_receipt_intents,
                )
                .map_err(|e| e.into_world_error())?,
            )
        };

        // Charge runtime fees BEFORE escrow holds so the same unit cannot double-spend.
        staged
            .try_charge_module_runtime(
                &manifest.module_id,
                &trace_id,
                manifest,
                input_bytes.len() as u64,
                &output,
            )
            .map_err(|f| deny(format!("runtime charge: {}", f.detail)))?;
        if let Some(new_state) = &output.new_state {
            staged.append_event(WorldEventBody::ModuleStateUpdated(
                oasis7_wasm_abi::ModuleStateUpdate {
                    module_id: state_key.to_owned(),
                    trace_id: trace_id.clone(),
                    state: new_state.clone(),
                },
            ))?;
        }
        if let Some(consumed_bytes) = updated_consumed_storm_receipts {
            staged.append_event(WorldEventBody::ModuleStateUpdated(
                oasis7_wasm_abi::ModuleStateUpdate {
                    module_id: SC32_CONSUMED_STORM_CLAIM_RECEIPTS_KEY.to_owned(),
                    trace_id: trace_id.clone(),
                    state: consumed_bytes,
                },
            ))?;
        }
        for emit in &output.emits {
            staged.append_event(WorldEventBody::ModuleEmitted(
                oasis7_wasm_abi::ModuleEmitEvent {
                    module_id: manifest.module_id.clone(),
                    trace_id: trace_id.clone(),
                    kind: emit.kind.clone(),
                    payload: emit.payload.clone(),
                },
            ))?;
        }

        let (ordered_slot_updates, ordered_agent_deltas, escrow_digest) = if escrow_intents
            .is_empty()
        {
            (
                Vec::new(),
                Vec::new(),
                derive_escrow_updates_digest_v1(&[]).map_err(|e| e.into_world_error())?,
            )
        } else {
            let planned = KernelEscrowAdapter::plan_command_escrow_intents(
                &EscrowPlanningContext {
                    target_instance_id: &target.instance_id,
                    authenticated_caller_agent_id: &caller_agent_id,
                    admission_frozen: active_pilot.admission_frozen,
                    now: self.state.time,
                    base_agents: &self.state.agents,
                    staged_agents: &staged.agent_updates,
                    base_escrow_holds: &self.escrow_holds,
                },
                &escrow_intents,
            )
            .map_err(|e| e.into_world_error())?;
            staged
                .stage_institution_escrow_settlement(planned.updated_agents, planned.updated_slots);
            (
                planned.ordered_slot_updates,
                planned.ordered_agent_deltas,
                planned.escrow_digest,
            )
        };

        let post_state_root = staged.consensus_state_root_hash()?;

        let outbox_specs: Vec<DurableEffectOutboxSpecV1> = outbox_payloads
            .into_iter()
            .enumerate()
            .map(
                |(idx, (intent_hash, canonical_payload))| DurableEffectOutboxSpecV1 {
                    world_id: target.world_id.clone(),
                    execution_receipt_id: execution_receipt_id.clone(),
                    effect_ordinal: idx as u64,
                    effect_kind: OUTBOX_NOTICE_RECORD_KIND_V1.to_string(),
                    descriptor_hash: target.manifest_hash.clone(),
                    pre_state_root: pre_state_root.clone(),
                    post_state_root: post_state_root.clone(),
                    intent_hash,
                    canonical_payload,
                },
            )
            .collect();
        let outbox_records = staged.stage_durable_effect_outbox_specs(&outbox_specs)?;
        let outbox_effect_ids = outbox_records.iter().map(|r| r.effect_id.clone()).collect();

        let budget_after = staged.settle_capability_budget(
            &mut budget_account,
            reservation_units,
            capability_actual_units(response.envelope.payload.len(), &output)?,
        )?;
        self.verify_institution_live_authorization_before_commit(
            crate::world::paged_actions::commands::authorization::input::CommandLiveInputs {
                grant: &grant,
                catalog: &catalog,
                response: &response,
                manifest,
                state_key,
                world_head_before,
                staged_context: None,
            },
        )?;
        if self.institution_execution_receipts.len().saturating_add(1)
            > MAX_INSTITUTION_EXECUTION_RECEIPTS
        {
            return Err(InstitutionEscrowError::capacity("receipts").into_world_error());
        }

        let authorization_receipt_id = format!("capability-authz-{request_hash}");
        let inst_receipt = InstitutionExecutionReceiptV1 {
            execution_receipt_id,
            authorization_receipt_id: authorization_receipt_id.clone(),
            operation_key: operation_key.clone(),
            target,
            command_namespace: response.envelope.namespace.clone(),
            command_name: response.envelope.name.clone(),
            input_hash,
            disposition: "committed".to_string(),
            pre_state_root,
            post_state_root: post_state_root.clone(),
            budget_before,
            budget_after,
            resource_fees: staged.staged_runtime_resource_fees(),
            escrow_digest,
            outbox_effect_ids,
            committed_at_tick: self.state.time,
        };
        inst_receipt.validate().map_err(|e| e.into_world_error())?;

        // Emit `CommandSettled` BEFORE `staged.state_hash()` + `CommandCommitted`.
        staged.record_staged_institution_settlement(
            inst_receipt.clone(),
            ordered_slot_updates,
            ordered_agent_deltas,
        )?;

        let result_hash = canonical_hash(&output).map_err(|e| deny(format!("result hash: {e}")))?;
        let projection = self.commit_institution_capability_audit(
            &mut staged,
            CapabilityCommitAuditArgs {
                authorization_receipt_id,
                grant,
                catalog_snapshot_id: catalog.snapshot_id,
                response,
                manifest,
                nonce_key_hash,
                request_hash,
                result_hash,
                budget_key,
                budget_before,
                budget_before_spent,
                budget_after,
                budget_account,
                world_head_before,
                state_hash_before,
            },
        )?;
        let prepared = staged
            .prepare(post_state_root)?
            .with_capability_authorization_projection(projection);

        Ok((
            InstitutionCommandOutcomeV1::Committed {
                receipt: Box::new(inst_receipt),
                outbox_records,
            },
            Some(prepared),
        ))
    }

    fn collect_institution_effects(
        &self,
        manifest: &ModuleManifest,
        response: &AgentCommandResponse,
        effects: &[ModuleEffectIntent],
    ) -> Result<CollectedInstitutionEffects, WorldError> {
        let mut escrow_intents = Vec::new();
        let mut storm_receipt_intents = Vec::new();
        let mut outbox_payloads = Vec::new();
        for effect in effects {
            self.verify_institution_effect_capability(manifest, response, effect)?;
            match effect.kind.as_str() {
                EFFECT_KIND_ESCROW_HOLD_V1 => {
                    let normalized = normalize_escrow_intent_params(&effect.params);
                    let parsed: EscrowHoldEffectIntentV1 = serde_json::from_value(normalized)
                        .map_err(|e| {
                            InstitutionEscrowError::codec(format!("escrow intent: {e}"))
                                .into_world_error()
                        })?;
                    if Some(parsed.cap_slot.as_str()) != effect.cap_slot.as_deref() {
                        return Err(deny(
                            "escrow intent cap_slot mismatches outer effect cap_slot",
                        ));
                    }
                    escrow_intents.push(parsed);
                }
                EFFECT_KIND_STORM_RECEIPT_VERIFY_V1 => {
                    let parsed: StormReceiptVerifyEffectIntentV1 =
                        serde_json::from_value(effect.params.clone()).map_err(|e| {
                            InstitutionEscrowError::codec(format!("storm receipt intent: {e}"))
                                .into_world_error()
                        })?;
                    if Some(parsed.cap_slot.as_str()) != effect.cap_slot.as_deref() {
                        return Err(deny(
                            "storm receipt intent cap_slot mismatches outer effect cap_slot",
                        ));
                    }
                    storm_receipt_intents.push(parsed);
                }
                EFFECT_KIND_OUTBOX_NOTICE_V1 => {
                    let cbor = to_canonical_cbor(&effect.params)?;
                    outbox_payloads.push((blake3::hash(&cbor).to_hex().to_string(), cbor));
                }
                other => return Err(deny(format!("unsupported SC-32 effect `{other}`"))),
            }
        }
        Ok((escrow_intents, storm_receipt_intents, outbox_payloads))
    }

    fn verify_institution_effect_capability(
        &self,
        manifest: &ModuleManifest,
        response: &AgentCommandResponse,
        effect: &ModuleEffectIntent,
    ) -> Result<(), WorldError> {
        let Some(slot) = effect.cap_slot.as_deref() else {
            return Err(deny("institution effect must bind an explicit cap_slot"));
        };
        let bound_cap = manifest
            .abi_contract
            .cap_slots
            .get(slot)
            .ok_or_else(|| deny("institution effect cap_slot unbound"))?;
        if (!effect.cap_ref.trim().is_empty() && &effect.cap_ref != bound_cap)
            || !manifest.required_caps.iter().any(|c| c == bound_cap)
            || bound_cap != &effect.kind
        {
            return Err(deny("institution effect cap_slot binding mismatch"));
        }
        if self.capability_grants_v2.keys().any(|gid| {
            self.verify_institution_effect_grant(gid, manifest, response, effect)
                .is_ok()
        }) {
            Ok(())
        } else {
            Err(deny(format!(
                "no live CapabilityGrantV2 authorizes `{}`",
                effect.kind
            )))
        }
    }

    fn commit_institution_capability_audit(
        &self,
        staged: &mut TrustedCommandStage<'_>,
        args: CapabilityCommitAuditArgs<'_>,
    ) -> Result<PreparedCapabilityAuthorizationProjection, WorldError> {
        let state_hash_after = staged.state_hash()?;
        let finality_block_hash = self
            .capability_revocation_state
            .authority_records
            .get(&args.grant.issuer.issuer_id)
            .map(|r| r.finality_block_hash.clone());
        let auth_receipt = CapabilityAuthorizationAuditReceipt {
            receipt_id: args.authorization_receipt_id.clone(),
            root_receipt_id: None,
            grant_id: Some(args.grant.grant_id.clone()),
            subject: serde_json::to_value(&args.grant.subject)?,
            presenter: Some(serde_json::to_value(&args.response.presenter)?),
            audience: serde_json::to_value(&args.grant.audience)?,
            scope_hash: capability_scope_hash(&args.grant.scope)
                .map_err(|e| deny(format!("scope hash: {e}")))?,
            module_id: Some(args.manifest.module_id.clone()),
            module_version: Some(args.manifest.version.clone()),
            manifest_hash: Some(
                canonical_hash(args.manifest).map_err(|e| deny(format!("manifest hash: {e}")))?,
            ),
            catalog_snapshot_id: Some(args.catalog_snapshot_id),
            response_nonce: Some(args.response.response_nonce),
            authorization_nonce_key_hash: Some(args.nonce_key_hash.clone()),
            decision: "accepted".into(),
            denial_code: None,
            budget_before: args.budget_before,
            budget_after: Some(args.budget_after),
            world_head_before: args.world_head_before,
            world_head_after: Some(staged.next_event_id()),
            branch_id: args.grant.audience.branch_id.clone(),
            finality_epoch: args.grant.audience.finality_epoch,
            finality_block_hash,
            finality_status: "verified".into(),
            state_hash_before: args.state_hash_before,
            state_hash_after: Some(state_hash_after),
            committed_effect_receipt_id: None,
            committed_effect_receipt_ids: BTreeSet::new(),
            canonical_request_hash: args.request_hash.clone(),
            canonical_result_hash: args.result_hash.clone(),
        };
        let nonce_record = CapabilityAuthorizationNonceRecord {
            request_hash: args.request_hash,
            outcome_hash: args.result_hash,
            committed_receipt_id: Some(args.authorization_receipt_id),
            state: "committed".into(),
        };
        let links: BTreeMap<String, CapabilityEffectReceiptLink> = BTreeMap::new();
        let mut grants = self.capability_grants_v2.clone();
        grants.insert(
            args.grant.grant_id.clone(),
            serde_json::to_value(&args.grant)?,
        );
        let mut nonces = self.capability_nonce_records.clone();
        nonces.insert(args.nonce_key_hash.clone(), nonce_record.clone());
        let mut receipts = self.capability_authorization_receipts.clone();
        receipts.insert(auth_receipt.receipt_id.clone(), auth_receipt.clone());
        let mut budgets = self.capability_budget_accounts.clone();
        budgets.insert(args.budget_key.clone(), args.budget_account.clone());
        let effect_links = self.capability_effect_receipt_links.clone();

        self.validate_projected_command_commit(
            &args.budget_key,
            args.budget_before,
            args.budget_before_spent,
            &auth_receipt,
            &args.budget_account,
            &args.grant,
            &args.nonce_key_hash,
            &nonce_record,
            &links,
            staged,
            None,
        )?;
        let capability_authorization_root = self
            .compute_capability_authorization_root_with_full_projection(
                &grants,
                &self.capability_revocation_state,
                &self.capability_invocation_contexts,
                &budgets,
                &nonces,
                &receipts,
                &effect_links,
            )?;
        staged.append_event(WorldEventBody::CapabilityAuthorization(
            CapabilityAuthorizationEvent::CommandCommitted {
                budget_key: args.budget_key,
                budget_before_remaining_units: args.budget_before,
                budget_before_spent_units: args.budget_before_spent,
                state_hash_before: auth_receipt.state_hash_before.clone(),
                receipt_hash: super::capability_authorization_events::authorization_receipt_hash(
                    &auth_receipt,
                )?,
                budget_account: args.budget_account,
                grant: args.grant,
                nonce_key: args.nonce_key_hash,
                nonce_record,
                receipt: auth_receipt,
                effect_receipt_links: links,
            },
        ))?;
        Ok(PreparedCapabilityAuthorizationProjection {
            capability_grants_v2: grants,
            capability_nonce_records: nonces,
            capability_authorization_receipts: receipts,
            capability_budget_accounts: budgets,
            capability_effect_receipt_links: effect_links,
            capability_invocation_contexts: None,
            capability_authorization_root,
        })
    }
}

fn normalize_escrow_intent_params(params: &JsonValue) -> JsonValue {
    let mut normalized = params.clone();
    if let Some(legs) = normalized.get_mut("legs").and_then(JsonValue::as_array_mut) {
        for leg in legs {
            if let Some(kind) = leg.get_mut("resource_kind") {
                match kind.as_str() {
                    Some("Electricity") => *kind = JsonValue::String("electricity".to_string()),
                    Some("Data") => *kind = JsonValue::String("data".to_string()),
                    _ => {}
                }
            }
        }
    }
    normalized
}

type OutboxNoticePayload = (String, Vec<u8>);
type CollectedInstitutionEffects = (
    Vec<EscrowHoldEffectIntentV1>,
    Vec<StormReceiptVerifyEffectIntentV1>,
    Vec<OutboxNoticePayload>,
);

struct CapabilityCommitAuditArgs<'a> {
    authorization_receipt_id: String,
    grant: CapabilityGrantV2,
    catalog_snapshot_id: String,
    response: AgentCommandResponse,
    manifest: &'a ModuleManifest,
    nonce_key_hash: String,
    request_hash: String,
    result_hash: String,
    budget_key: String,
    budget_before: i64,
    budget_before_spent: i64,
    budget_after: i64,
    budget_account: CapabilityBudgetAccount,
    world_head_before: u64,
    state_hash_before: String,
}

#[cfg(test)]
#[path = "institution_migration_v1_test_support.rs"]
mod institution_migration_v1_test_support;

#[cfg(test)]
#[path = "institution_migration_v1_tests.rs"]
mod institution_migration_v1_tests;

#[cfg(test)]
#[path = "institution_migration_v1_report_tests.rs"]
mod institution_migration_v1_report_tests;

#[cfg(test)]
#[path = "institution_corridor_dividend_v1_test_support.rs"]
mod institution_corridor_dividend_v1_test_support;

#[cfg(test)]
#[path = "institution_corridor_dividend_v1_tests.rs"]
mod institution_corridor_dividend_v1_tests;

#[cfg(test)]
#[path = "institution_storm_insurance_v1_test_support.rs"]
mod institution_storm_insurance_v1_test_support;

#[cfg(test)]
#[path = "institution_storm_insurance_v1_tests.rs"]
mod institution_storm_insurance_v1_tests;

#[cfg(test)]
#[path = "institution_megaproject_syndicate_v1_test_support.rs"]
mod institution_megaproject_syndicate_v1_test_support;

#[cfg(test)]
#[path = "institution_megaproject_syndicate_v1_tests.rs"]
mod institution_megaproject_syndicate_v1_tests;
