//! Host-governed typed module-command orchestration for Agent cognition.
//!
//! A provider supplies only the typed command response.  The host supplies
//! the grant, live catalog, invocation context and cost quote; this module
//! validates those bindings before handing the command to the existing staged
//! capability executor.  A staged result is published only when it contains
//! an observable module side effect.

use super::super::WorldError;
use super::World;
use oasis7_agent_api::ContinuousAgentTurnContextV1;
use oasis7_wasm_abi::{
    AgentCommandResponse, CapabilityCatalogSnapshot, CapabilityGrantV2, CapabilitySubject,
    ModuleSandbox,
};
use serde::Deserialize;
use serde_json::{Value as JsonValue, json};

const COST_QUOTE_SCHEMA: &str = "module-command-cost-quote.v1";

/// Host-issued cost evidence for one typed module command.
///
/// The digest is opaque evidence from the host quote service.  Runtime binds
/// the evidence to the selected command and verifies its shape and lifetime;
/// it never accepts provider-supplied accounting or disposition fields.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ModuleCommandCostQuoteV1 {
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

impl ModuleCommandCostQuoteV1 {
    fn from_json(value: JsonValue) -> Result<Self, &'static str> {
        serde_json::from_value(value).map_err(|_| "runtime_denied")
    }

    fn validate_for(
        &self,
        world: &World,
        response: &AgentCommandResponse,
    ) -> Result<(), &'static str> {
        if self.schema_version != COST_QUOTE_SCHEMA
            || self.quote_id.trim().is_empty()
            || self.module_id != response.selected_entry.module_id
            || self.module_version != response.selected_entry.module_version
            || self.schema_hash != response.selected_entry.schema_hash
        {
            return Err("runtime_denied");
        }
        if response.audience.target_kind == "module_instance" {
            let Some(ref quote_instance_id) = self.instance_id else {
                return Err("runtime_denied");
            };
            if quote_instance_id.trim().is_empty()
                || response.audience.target_id.as_deref() != Some(quote_instance_id.as_str())
            {
                return Err("runtime_denied");
            }
        } else if self.instance_id.is_some() {
            return Err("runtime_denied");
        }
        if self.units == 0
            || self.valid_until_tick < world.state().time
            || !valid_blake3_digest(&self.quote_digest)
            || !valid_hex_digest(&self.schema_hash)
        {
            return Err("stale");
        }
        Ok(())
    }
}

impl World {
    /// Execute a host-bound typed command through the staged capability lane.
    /// Invalid input is represented as a deterministic rejection outcome so a
    /// provider cannot turn validation failures into transport retries.
    pub fn execute_governed_module_command(
        &mut self,
        grant: CapabilityGrantV2,
        catalog: CapabilityCatalogSnapshot,
        response: AgentCommandResponse,
        context: ContinuousAgentTurnContextV1,
        quote: JsonValue,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<JsonValue, WorldError> {
        let quote = match ModuleCommandCostQuoteV1::from_json(quote) {
            Ok(quote) => quote,
            Err(reason) => return Ok(rejected_outcome(reason)),
        };
        if let Some(receipt_id) = self.governed_command_replay(&grant, &response, &context)? {
            return Ok(command_outcome(
                "idempotent",
                Some(receipt_id.as_str()),
                0,
                0,
                0,
                0,
                0,
                0,
            ));
        }
        if let Err(reason) = quote.validate_for(self, &response) {
            return Ok(rejected_outcome(reason));
        }
        if let Err(error) = self.validate_governed_turn_context(&grant, &context) {
            return Ok(rejected_outcome(classify_rejection(&error)));
        }

        let outcome = match self.execute_trusted_module_command_zero_debit(
            grant,
            catalog,
            response,
            &mut (),
            sandbox,
        ) {
            Ok(outcome) => outcome,
            Err(error) => return Ok(rejected_outcome(classify_rejection(&error))),
        };

        match outcome {
            super::TrustedCommandFreeGateOutcome::Idempotent { receipt } => Ok(command_outcome(
                "idempotent",
                Some(receipt.receipt_id.as_str()),
                0,
                0,
                0,
                0,
                0,
                0,
            )),
            super::TrustedCommandFreeGateOutcome::NoEffect => Ok(rejected_outcome("no_effect")),
            super::TrustedCommandFreeGateOutcome::Committed {
                receipt,
                effect_count,
                debit_count,
                world_receipt_linked_count,
                world_event_count,
            } => Ok(command_outcome(
                "committed",
                Some(receipt.receipt_id.as_str()),
                effect_count,
                debit_count,
                1,
                world_receipt_linked_count,
                0,
                world_event_count,
            )),
            super::TrustedCommandFreeGateOutcome::Preview { .. } => {
                unreachable!("execute_trusted_module_command_zero_debit never returns Preview")
            }
        }
    }

    /// Preview uses the same host bindings, live authorization checks, and
    /// capability/resource budget preflight on `&self`, never invoking a sandbox
    /// or cloning/mutating the World.
    pub fn preview_governed_module_command(
        &mut self,
        grant: CapabilityGrantV2,
        catalog: CapabilityCatalogSnapshot,
        response: AgentCommandResponse,
        context: ContinuousAgentTurnContextV1,
        quote: JsonValue,
    ) -> Result<JsonValue, WorldError> {
        self.preview_governed_module_command_readonly(&grant, &catalog, &response, &context, quote)
    }

    /// Read-only `&self` governed command preview sharing the unified
    /// `TrustedCommandStage` preflight gate.
    pub fn preview_governed_module_command_readonly(
        &self,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
        context: &ContinuousAgentTurnContextV1,
        quote: JsonValue,
    ) -> Result<JsonValue, WorldError> {
        let quote = match ModuleCommandCostQuoteV1::from_json(quote) {
            Ok(quote) => quote,
            Err(reason) => return Ok(rejected_outcome(reason)),
        };
        if let Some(receipt_id) = self.governed_command_replay(grant, response, context)? {
            return Ok(command_outcome(
                "idempotent",
                Some(receipt_id.as_str()),
                0,
                0,
                0,
                0,
                0,
                0,
            ));
        }
        if let Err(reason) = quote.validate_for(self, response) {
            return Ok(rejected_outcome(reason));
        }
        if let Err(error) = self.validate_governed_turn_context(grant, context) {
            return Ok(rejected_outcome(classify_rejection(&error)));
        }
        match self.preview_trusted_module_command(grant, catalog, response) {
            Ok(super::TrustedCommandFreeGateOutcome::Preview { .. }) => {
                Ok(command_outcome("preview", None, 0, 0, 0, 0, 0, 0))
            }
            Ok(super::TrustedCommandFreeGateOutcome::Idempotent { receipt }) => {
                Ok(command_outcome(
                    "idempotent",
                    Some(receipt.receipt_id.as_str()),
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                ))
            }
            Ok(
                super::TrustedCommandFreeGateOutcome::NoEffect
                | super::TrustedCommandFreeGateOutcome::Committed { .. },
            ) => unreachable!("preview_trusted_module_command never executes sandbox"),
            Err(error) => Ok(rejected_outcome(classify_rejection(&error))),
        }
    }

    fn validate_governed_turn_context(
        &self,
        grant: &CapabilityGrantV2,
        context: &ContinuousAgentTurnContextV1,
    ) -> Result<(), WorldError> {
        context
            .validate_for_agent(&context.agent_id)
            .map_err(|error| command_denied(format!("turn context: {error}")))?;
        if !matches!(
            &grant.subject,
            CapabilitySubject::Agent { agent_id, .. } if agent_id == &context.agent_id
        ) {
            return Err(command_denied(
                "turn context agent is not the granted subject",
            ));
        }
        Ok(())
    }

    fn governed_command_replay(
        &self,
        grant: &CapabilityGrantV2,
        response: &AgentCommandResponse,
        context: &ContinuousAgentTurnContextV1,
    ) -> Result<Option<String>, WorldError> {
        context
            .validate_for_agent(&context.agent_id)
            .map_err(|error| command_denied(format!("turn context: {error}")))?;
        if !matches!(
            &grant.subject,
            CapabilitySubject::Agent { agent_id, .. } if agent_id == &context.agent_id
        ) {
            return Err(command_denied(
                "turn context agent is not the granted subject",
            ));
        }
        let request_hash = response
            .canonical_request_hash()
            .map_err(|error| command_denied(format!("request hash: {error}")))?;
        let nonce_key = super::capability_authorization_events::authorization_nonce_key(
            grant,
            &response.response_nonce,
        )?;
        let Some(record) = self.capability_nonce_records.get(&nonce_key) else {
            return Ok(None);
        };
        if record.request_hash != request_hash {
            return Err(WorldError::CapabilityNonceConflict {
                nonce_key_hash: nonce_key,
                committed_request_hash: record.request_hash.clone(),
                supplied_request_hash: request_hash,
            });
        }
        let receipt_id = record
            .committed_receipt_id
            .as_ref()
            .filter(|receipt_id| {
                self.capability_authorization_receipts
                    .contains_key(*receipt_id)
            })
            .cloned()
            .ok_or_else(|| command_denied("committed nonce has no durable receipt"))?;
        Ok(Some(receipt_id))
    }
}

fn command_denied(reason: impl Into<String>) -> WorldError {
    WorldError::CapabilityAuthorizationDenied {
        reason: reason.into(),
    }
}

fn classify_rejection(error: &WorldError) -> &'static str {
    let reason = match error {
        WorldError::CapabilityAuthorizationDenied { reason } => reason.as_str(),
        WorldError::CapabilityNonceConflict { .. } => "nonce conflict",
        _ => "runtime denied",
    };
    if reason.contains("stale")
        || reason.contains("expired")
        || reason.contains("catalog")
        || reason.contains("live authorization")
        || reason.contains("changed before")
        || reason.contains("does not match live identity")
        || reason.contains("finality epoch")
    {
        "stale"
    } else {
        "runtime_denied"
    }
}

fn valid_blake3_digest(value: &str) -> bool {
    value.strip_prefix("blake3:").is_some_and(valid_hex_digest)
}

use oasis7_domain_types::chain_resource_hash::is_sha256_hex as valid_hex_digest;

fn rejected_outcome(reason: &str) -> JsonValue {
    command_outcome("rejected", None, 0, 0, 0, 0, 0, 0)
        .as_object()
        .map(|base| {
            let mut result = base.clone();
            result.insert("reject_reason".to_string(), json!(reason));
            JsonValue::Object(result)
        })
        .unwrap_or_else(|| json!({"disposition": "rejected", "reject_reason": reason}))
}

#[expect(
    clippy::too_many_arguments,
    reason = "The command outcome keeps its explicit stable telemetry fields for wire compatibility."
)]
fn command_outcome(
    disposition: &str,
    receipt_id: Option<&str>,
    effect_count: u64,
    debit_count: u64,
    receipt_count: u64,
    world_receipt_linked_count: u64,
    provider_invocation_count: u64,
    world_event_count: u64,
) -> JsonValue {
    let mut value = json!({
        "disposition": disposition,
        "provider_invocation_count": provider_invocation_count,
        "world_event_count": world_event_count,
        "effect_count": effect_count,
        "debit_count": debit_count,
        "receipt_count": receipt_count,
        "world_receipt_linked_count": world_receipt_linked_count,
    });
    if let Some(receipt_id) = receipt_id {
        value["receipt_id"] = json!(receipt_id);
    }
    value
}
