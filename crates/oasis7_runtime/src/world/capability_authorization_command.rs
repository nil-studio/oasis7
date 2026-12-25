//! Trusted v2 module-command execution and staged commit.
//!
//! Provider values are candidates only. Every value is validated against the
//! live module registry and the governed issuer/revocation view before a
//! borrowed-base stage is allowed to call the sandbox. The typed stage is
//! installed only after the call and its output have passed all checks.

#[path = "paged_command_projected.rs"]
mod projected;
pub(in crate::world) use projected::ProjectedCommandInput;

use oasis7_wasm_abi::{
    AgentCommandResponse, CapabilityCatalogSnapshot, CapabilityGrantV2, ModuleCallInput,
    ModuleCallOrigin, ModuleKind, ModuleSandbox, canonical_hash, capability_scope_hash,
};
use std::collections::{BTreeMap, BTreeSet};

use super::super::capability_authorization::{
    CapabilityAuthorizationAuditReceipt, CapabilityAuthorizationNonceRecord,
    CapabilityBudgetAccount, CapabilityEffectReceiptLink,
};
use super::super::{
    CapabilityAuthorizationEvent, EffectIntent, EffectOrigin, PolicyDecisionRecord, WorldError,
    WorldEventBody,
};
use super::World;
use super::capability_authorization::deny;
use super::capability_authorization_command_stage::TrustedCommandStage;
use super::capability_authorization_state::capability_actual_units;

/// Unified zero-debit free-gate outcome (`DES-WR-SC32-V1` §5.3).
#[derive(Clone, Debug, PartialEq)]
pub enum TrustedCommandFreeGateOutcome {
    Preview {
        module_id: String,
        module_version: String,
        state_key: String,
        reservation_units: i64,
        remaining_budget_units: i64,
    },
    Idempotent {
        receipt: CapabilityAuthorizationAuditReceipt,
    },
    NoEffect,
    Committed {
        receipt: CapabilityAuthorizationAuditReceipt,
        effect_count: u64,
        debit_count: u64,
        world_receipt_linked_count: u64,
        world_event_count: u64,
    },
}

pub(in crate::world) enum CommandPreflight<'a> {
    Idempotent(Box<CapabilityAuthorizationAuditReceipt>),
    Execute(CommandValidation<'a>),
}
pub(in crate::world) struct CommandValidation<'a> {
    pub(in crate::world) manifest: &'a oasis7_wasm_abi::ModuleManifest,
    pub(in crate::world) state_key: &'a str,
    pub(in crate::world) request_hash: String,
    pub(in crate::world) nonce_key_hash: String,
    pub(in crate::world) state_hash_before: String,
    pub(in crate::world) world_head_before: u64,
    pub(in crate::world) budget_key: String,
    pub(in crate::world) budget_before: i64,
    pub(in crate::world) budget_before_spent: i64,
    pub(in crate::world) reservation_units: i64,
}

#[path = "paged_command_validation.rs"]
mod ordered_validation;

impl World {
    /// Read-only zero-debit `preview` preflight for a direct trusted v2 command.
    pub fn preview_trusted_module_command(
        &self,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
    ) -> Result<TrustedCommandFreeGateOutcome, WorldError> {
        self.preview_trusted_module_command_with_staged_context(grant, catalog, response, None)
    }

    pub(crate) fn preview_trusted_module_command_with_staged_context(
        &self,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
        staged_context: Option<&(
            String,
            super::super::capability_authorization::CapabilityInvocationContext,
        )>,
    ) -> Result<TrustedCommandFreeGateOutcome, WorldError> {
        let checked = self.validate_trusted_command_inputs(
            grant,
            catalog,
            response,
            staged_context,
            &mut |world| world.verify_capability_authorization_root(),
        )?;
        match checked {
            CommandPreflight::Idempotent(receipt) => {
                Ok(TrustedCommandFreeGateOutcome::Idempotent { receipt: *receipt })
            }
            CommandPreflight::Execute(validation) => {
                let state = (validation.manifest.kind == ModuleKind::Reducer).then(|| {
                    self.state
                        .module_states
                        .get(validation.state_key)
                        .cloned()
                        .unwrap_or_default()
                });
                let _ = self.encode_and_preflight_trusted_module_call_input(
                    state,
                    validation.manifest,
                    response,
                    &grant.subject,
                )?;
                Ok(TrustedCommandFreeGateOutcome::Preview {
                    module_id: validation.manifest.module_id.clone(),
                    module_version: validation.manifest.version.clone(),
                    state_key: validation.state_key.to_string(),
                    reservation_units: validation.reservation_units,
                    remaining_budget_units: validation.budget_before,
                })
            }
        }
    }

    /// Execute one authenticated v2 command through the unified zero-debit free gate.
    pub fn execute_trusted_module_command_zero_debit<E>(
        &mut self,
        grant: CapabilityGrantV2,
        catalog: CapabilityCatalogSnapshot,
        response: AgentCommandResponse,
        _executor: &mut E,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<TrustedCommandFreeGateOutcome, WorldError> {
        let (outcome, prepared) = self.prepare_trusted_module_command_with_policy(
            grant, catalog, response, sandbox, None, true,
        )?;
        if let Some(prepared) = prepared {
            if self.take_fail_next_append_after_publication_prepare_for_test() {
                return Err(WorldError::ResourceBalanceInvalid {
                    reason: "injected append_event failure after publication preparation"
                        .to_string(),
                });
            }
            prepared.install(self)?;
        }
        Ok(outcome)
    }

    /// Execute one authenticated v2 command. The executor argument is kept
    /// generic so the runtime remains buildable on wasm targets where the
    /// native executor dependency is unavailable; sandbox is the actual call
    /// boundary, as in the existing module runtime.
    pub fn execute_trusted_module_command<E>(
        &mut self,
        grant: CapabilityGrantV2,
        catalog: CapabilityCatalogSnapshot,
        response: AgentCommandResponse,
        _executor: &mut E,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<CapabilityAuthorizationAuditReceipt, WorldError> {
        let (receipt, prepared) = self.prepare_trusted_module_command_with_staged_context(
            grant, catalog, response, sandbox, None,
        )?;
        if let Some(prepared) = prepared {
            if self.take_fail_next_append_after_publication_prepare_for_test() {
                return Err(WorldError::ResourceBalanceInvalid {
                    reason: "injected append_event failure after publication preparation"
                        .to_string(),
                });
            }
            prepared.install(self)?;
        }
        Ok(receipt)
    }

    pub(crate) fn prepare_trusted_module_command_with_staged_context(
        &self,
        grant: CapabilityGrantV2,
        catalog: CapabilityCatalogSnapshot,
        response: AgentCommandResponse,
        sandbox: &mut dyn ModuleSandbox,
        staged_context: Option<(
            String,
            super::super::capability_authorization::CapabilityInvocationContext,
        )>,
    ) -> Result<
        (
            CapabilityAuthorizationAuditReceipt,
            Option<super::capability_authorization_command_stage::PreparedTrustedCommand>,
        ),
        WorldError,
    > {
        let (outcome, prepared) = self.prepare_trusted_module_command_with_policy(
            grant,
            catalog,
            response,
            sandbox,
            staged_context,
            false,
        )?;
        let receipt = match outcome {
            TrustedCommandFreeGateOutcome::Idempotent { receipt }
            | TrustedCommandFreeGateOutcome::Committed { receipt, .. } => receipt,
            TrustedCommandFreeGateOutcome::Preview { .. }
            | TrustedCommandFreeGateOutcome::NoEffect => {
                unreachable!("non-discarding command preparation always yields a receipt")
            }
        };
        Ok((receipt, prepared))
    }

    pub(crate) fn prepare_trusted_module_command_with_policy(
        &self,
        grant: CapabilityGrantV2,
        catalog: CapabilityCatalogSnapshot,
        response: AgentCommandResponse,
        sandbox: &mut dyn ModuleSandbox,
        staged_context: Option<(
            String,
            super::super::capability_authorization::CapabilityInvocationContext,
        )>,
        discard_no_effect: bool,
    ) -> Result<
        (
            TrustedCommandFreeGateOutcome,
            Option<super::capability_authorization_command_stage::PreparedTrustedCommand>,
        ),
        WorldError,
    > {
        let checked = self.validate_trusted_command_inputs(
            &grant,
            &catalog,
            &response,
            staged_context.as_ref(),
            &mut |world| world.verify_capability_authorization_root(),
        )?;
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
        }) = checked
        else {
            let CommandPreflight::Idempotent(receipt) = checked else {
                unreachable!()
            };
            return Ok((
                TrustedCommandFreeGateOutcome::Idempotent { receipt: *receipt },
                None,
            ));
        };
        let mut budget_account = self
            .capability_budget_accounts
            .get(&budget_key)
            .cloned()
            .ok_or_else(|| deny("capability budget account is not available"))?;
        let mut staged = TrustedCommandStage::new(self)?;
        staged.reserve_capability_budget(&mut budget_account, reservation_units)?;
        let output = self.execute_trusted_module_sandbox(
            &mut staged,
            manifest,
            state_key,
            &response,
            &grant.subject,
            sandbox,
        )?;
        if discard_no_effect && !staged.has_recognized_command_effect() {
            return Ok((TrustedCommandFreeGateOutcome::NoEffect, None));
        }
        let effect_count = staged.staged_effect_count();
        let effect_intent_ids = staged.effect_intent_ids(world_head_before);
        let budget_after = staged.settle_capability_budget(
            &mut budget_account,
            reservation_units,
            capability_actual_units(response.envelope.payload.len(), &output)?,
        )?;
        self.verify_live_authorization_before_commit(
            crate::world::paged_actions::commands::authorization::input::CommandLiveInputs {
                grant: &grant,
                catalog: &catalog,
                response: &response,
                manifest,
                state_key,
                world_head_before,
                staged_context: staged_context.as_ref().map(|(k, c)| (k.as_str(), c)),
            },
        )?;
        let state_hash_after = staged.state_hash()?;
        let result_hash =
            canonical_hash(&output).map_err(|error| deny(format!("result hash: {error}")))?;
        let receipt_id = format!("capability-authz-{request_hash}");
        let finality_block_hash = self
            .capability_revocation_state
            .authority_records
            .get(&grant.issuer.issuer_id)
            .map(|record| record.finality_block_hash.clone());
        let receipt = CapabilityAuthorizationAuditReceipt {
            receipt_id: receipt_id.clone(),
            root_receipt_id: None,
            grant_id: Some(grant.grant_id.clone()),
            subject: serde_json::to_value(&grant.subject)?,
            presenter: Some(serde_json::to_value(&response.presenter)?),
            audience: serde_json::to_value(&grant.audience)?,
            scope_hash: capability_scope_hash(&grant.scope)
                .map_err(|error| deny(format!("scope hash: {error}")))?,
            module_id: Some(manifest.module_id.clone()),
            module_version: Some(manifest.version.clone()),
            manifest_hash: Some(
                canonical_hash(manifest)
                    .map_err(|error| deny(format!("manifest hash: {error}")))?,
            ),
            catalog_snapshot_id: Some(catalog.snapshot_id.clone()),
            response_nonce: Some(response.response_nonce.clone()),
            authorization_nonce_key_hash: Some(nonce_key_hash.clone()),
            decision: "accepted".to_string(),
            denial_code: None,
            budget_before,
            budget_after: Some(budget_after),
            world_head_before,
            // `CommandCommitted` is the next journal event. Capture its
            // allocated id before append_event applies and journals it so the
            // audit receipt's after-head includes the authorization commit,
            // not merely the sandbox/output events that precede it.
            world_head_after: Some(staged.next_event_id()),
            branch_id: grant.audience.branch_id.clone(),
            finality_epoch: grant.audience.finality_epoch,
            finality_block_hash,
            finality_status: "verified".to_string(),
            state_hash_before,
            state_hash_after: Some(state_hash_after.clone()),
            committed_effect_receipt_id: None,
            committed_effect_receipt_ids: BTreeSet::new(),
            canonical_request_hash: request_hash.clone(),
            canonical_result_hash: result_hash.clone(),
        };
        let nonce_record = CapabilityAuthorizationNonceRecord {
            request_hash,
            outcome_hash: result_hash,
            committed_receipt_id: Some(receipt_id.clone()),
            state: "committed".to_string(),
        };
        let mut effect_receipt_links = BTreeMap::new();
        for intent_id in effect_intent_ids {
            effect_receipt_links.insert(
                intent_id,
                CapabilityEffectReceiptLink {
                    authorization_receipt_id: receipt_id.clone(),
                },
            );
        }
        let mut projected_grants_v2 = self.capability_grants_v2.clone();
        projected_grants_v2.insert(grant.grant_id.clone(), serde_json::to_value(&grant)?);
        let mut projected_nonce_records = self.capability_nonce_records.clone();
        projected_nonce_records.insert(nonce_key_hash.clone(), nonce_record.clone());
        let mut projected_receipts = self.capability_authorization_receipts.clone();
        projected_receipts.insert(receipt.receipt_id.clone(), receipt.clone());
        let mut projected_budget_accounts = self.capability_budget_accounts.clone();
        projected_budget_accounts.insert(budget_key.clone(), budget_account.clone());
        let mut projected_effect_receipt_links = self.capability_effect_receipt_links.clone();
        projected_effect_receipt_links.extend(effect_receipt_links.clone());
        let staged_context_ref = staged_context.as_ref().map(|(k, c)| (k.as_str(), c));
        self.validate_projected_command_commit(
            &budget_key,
            budget_before,
            budget_before_spent,
            &receipt,
            &budget_account,
            &grant,
            &nonce_key_hash,
            &nonce_record,
            &effect_receipt_links,
            &staged,
            staged_context_ref,
        )?;
        let projected_invocation_contexts = if let Some((ref key, ref context)) = staged_context {
            let mut contexts = self.capability_invocation_contexts.clone();
            contexts
                .entry(key.clone())
                .or_insert_with(|| context.clone());
            Some(contexts)
        } else {
            None
        };
        let capability_authorization_root = self
            .compute_capability_authorization_root_with_full_projection(
                &projected_grants_v2,
                &self.capability_revocation_state,
                projected_invocation_contexts
                    .as_ref()
                    .unwrap_or(&self.capability_invocation_contexts),
                &projected_budget_accounts,
                &projected_nonce_records,
                &projected_receipts,
                &projected_effect_receipt_links,
            )?;
        staged.append_event(WorldEventBody::CapabilityAuthorization(
            CapabilityAuthorizationEvent::CommandCommitted {
                budget_key,
                budget_before_remaining_units: budget_before,
                budget_before_spent_units: budget_before_spent,
                state_hash_before: receipt.state_hash_before.clone(),
                receipt_hash: super::capability_authorization_events::authorization_receipt_hash(
                    &receipt,
                )?,
                budget_account,
                grant,
                nonce_key: nonce_key_hash,
                nonce_record,
                receipt: receipt.clone(),
                effect_receipt_links,
            },
        ))?;
        if let Some((key, context)) = staged_context
            && !self.capability_invocation_contexts.contains_key(&key)
        {
            staged.append_event(WorldEventBody::CapabilityAuthorization(
                CapabilityAuthorizationEvent::InvocationContextInstalled { key, context },
            ))?;
        }
        let debit_count = projected_receipts
            .len()
            .saturating_sub(self.capability_authorization_receipts.len())
            as u64;
        let world_receipt_linked_count = projected_effect_receipt_links
            .len()
            .saturating_sub(self.capability_effect_receipt_links.len())
            as u64;
        let world_event_count = staged.staged_event_count();
        let consensus_state_root = staged.consensus_state_root_hash()?;
        let prepared = staged.prepare(consensus_state_root)?.with_capability_authorization_projection(
            super::capability_authorization_command_stage::PreparedCapabilityAuthorizationProjection {
                capability_grants_v2: projected_grants_v2,
                capability_nonce_records: projected_nonce_records,
                capability_authorization_receipts: projected_receipts,
                capability_budget_accounts: projected_budget_accounts,
                capability_effect_receipt_links: projected_effect_receipt_links,
                capability_invocation_contexts: projected_invocation_contexts,
                capability_authorization_root,
            },
        );
        Ok((
            TrustedCommandFreeGateOutcome::Committed {
                receipt,
                effect_count,
                debit_count,
                world_receipt_linked_count,
                world_event_count,
            },
            Some(prepared),
        ))
    }

    /// One validator/order for Hot and the indexed command consumer. Root DATA
    /// is obtained from the caller's actual backend, never an empty Hot map.
    pub(in crate::world) fn validate_trusted_command_inputs(
        &self,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
        staged_context: Option<&(
            String,
            super::super::capability_authorization::CapabilityInvocationContext,
        )>,
        verify_root: &mut impl FnMut(&World) -> Result<(), WorldError>,
    ) -> Result<CommandPreflight<'_>, WorldError> {
        self.validate_trusted_command_inputs_with_work(
            grant,
            catalog,
            response,
            staged_context,
            &mut crate::world::paged_actions::commands::authorization::input::HotInputWork {
                root: verify_root,
            },
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(in crate::world) fn validate_projected_command_commit(
        &self,
        budget_key: &str,
        budget_before: i64,
        budget_before_spent: i64,
        receipt: &CapabilityAuthorizationAuditReceipt,
        budget_account: &CapabilityBudgetAccount,
        grant: &CapabilityGrantV2,
        nonce_key: &str,
        nonce_record: &CapabilityAuthorizationNonceRecord,
        effect_receipt_links: &BTreeMap<String, CapabilityEffectReceiptLink>,
        staged: &TrustedCommandStage<'_>,
        staged_context: Option<(
            &str,
            &super::super::capability_authorization::CapabilityInvocationContext,
        )>,
    ) -> Result<(), WorldError> {
        projected::validate_hot(
            self,
            &ProjectedCommandInput {
                budget_key,
                budget_before,
                budget_before_spent,
                receipt,
                budget_account,
                grant,
                nonce_key,
                nonce_record,
                effect_receipt_links,
                staged,
                staged_context,
            },
        )
    }

    pub(in crate::world) fn verify_invocation_context_with_staged(
        &self,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
        staged_context: Option<(
            &str,
            &super::super::capability_authorization::CapabilityInvocationContext,
        )>,
    ) -> Result<(), WorldError> {
        let mut root = |world: &World| world.verify_capability_authorization_root();
        self.verify_invocation_context_with_input_work(
            grant,
            catalog,
            response,
            staged_context,
            &mut crate::world::paged_actions::commands::authorization::input::HotInputWork {
                root: &mut root,
            },
        )
    }
    pub(in crate::world) fn verify_live_authorization_before_commit(
        &self,
        inputs: crate::world::paged_actions::commands::authorization::input::CommandLiveInputs<'_>,
    ) -> Result<(), WorldError> {
        let mut root = |world: &World| world.verify_capability_authorization_root();
        self.verify_live_authorization_with_input_work(
            inputs,
            &mut crate::world::paged_actions::commands::authorization::input::HotInputWork {
                root: &mut root,
            },
        )
    }
    pub(super) fn verify_catalog_freshness(
        &self,
        catalog: &CapabilityCatalogSnapshot,
        manifest: &oasis7_wasm_abi::ModuleManifest,
    ) -> Result<(), WorldError> {
        let mut root = |world: &World| world.verify_capability_authorization_root();
        self.verify_catalog_freshness_with_input_work(
            catalog,
            manifest,
            self.journal.events.last().map_or(0, |event| event.id),
            &mut crate::world::paged_actions::commands::authorization::input::HotInputWork {
                root: &mut root,
            },
        )
    }
    pub(crate) fn encode_trusted_module_call_input_bytes_for_envelope(
        &self,
        state: Option<Vec<u8>>,
        manifest: &oasis7_wasm_abi::ModuleManifest,
        envelope: &oasis7_wasm_abi::ModuleCommandEnvelope,
        response_nonce: &str,
        subject: &oasis7_wasm_abi::CapabilitySubject,
    ) -> Result<(String, Vec<u8>), WorldError> {
        let trace_id = format!("trusted-command-{response_nonce}");
        let input = envelope
            .encode_canonical()
            .map_err(|error| deny(format!("command encoding: {error}")))?;
        let call_input = ModuleCallInput {
            ctx: oasis7_wasm_abi::ModuleContext {
                v: "wasm-1".to_string(),
                module_id: manifest.module_id.clone(),
                trace_id: trace_id.clone(),
                time: self.state.time,
                origin: ModuleCallOrigin {
                    kind: "trusted_module_command".to_string(),
                    id: response_nonce.to_string(),
                },
                caller: super::capability_authorization_events::module_call_caller(subject),
                limits: manifest.limits.clone(),
                stage: Some("trusted_module_command".to_string()),
                world_config_hash: Some(self.current_manifest_hash()?),
                manifest_hash: Some(super::super::util::hash_json(manifest)?),
                journal_height: Some(self.journal.events.len() as u64),
                module_version: Some(manifest.version.clone()),
                module_kind: Some(format!("{:?}", manifest.kind)),
                module_role: Some(format!("{:?}", manifest.role)),
            },
            event: None,
            action: Some(input),
            state,
        };
        let input_bytes = super::super::util::to_canonical_cbor(&call_input)?;
        Ok((trace_id, input_bytes))
    }

    pub(in crate::world) fn encode_and_preflight_trusted_module_call_input(
        &self,
        state: Option<Vec<u8>>,
        manifest: &oasis7_wasm_abi::ModuleManifest,
        response: &AgentCommandResponse,
        subject: &oasis7_wasm_abi::CapabilitySubject,
    ) -> Result<(String, Vec<u8>), WorldError> {
        let (trace_id, input_bytes) = self.encode_trusted_module_call_input_bytes_for_envelope(
            state,
            manifest,
            &response.envelope,
            &response.response_nonce,
            subject,
        )?;
        self.check_module_runtime_resources(
            &manifest.module_id,
            &trace_id,
            manifest,
            input_bytes.len() as u64,
        )
        .map_err(|failure| deny(format!("runtime upper-bound charge: {}", failure.detail)))?;
        Ok((trace_id, input_bytes))
    }

    fn execute_trusted_module_sandbox(
        &self,
        staged: &mut TrustedCommandStage<'_>,
        manifest: &oasis7_wasm_abi::ModuleManifest,
        state_key: &str,
        response: &AgentCommandResponse,
        subject: &oasis7_wasm_abi::CapabilitySubject,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<oasis7_wasm_abi::ModuleOutput, WorldError> {
        // The provider-supplied trace id is observability data, not an
        // authority binding. Use the host-bound response nonce for the
        // durable trusted-command trace so replay can distinguish this
        // command's state update from an unrelated module tail event.
        let state = (manifest.kind == ModuleKind::Reducer).then(|| staged.module_state(state_key));
        let (trace_id, input_bytes) = self
            .encode_and_preflight_trusted_module_call_input(state, manifest, response, subject)?;
        let output = staged
            .call_module_raw(
                &manifest.module_id,
                &trace_id,
                input_bytes.clone(),
                manifest,
                sandbox,
            )
            .map_err(|failure| deny(format!("sandbox: {}", failure.detail)))?;
        if manifest.kind == ModuleKind::Pure && output.new_state.is_some() {
            return Err(deny("pure module returned state in trusted command"));
        }
        if output.tick_lifecycle.is_some() {
            return Err(deny(
                "trusted module commands cannot return tick lifecycle directives",
            ));
        }
        self.validate_module_output_limits(
            &manifest.module_id,
            &manifest.limits,
            output.effects.len(),
            output.emits.len(),
            output.output_bytes,
        )?;
        let mut intents = Vec::with_capacity(output.effects.len());
        for effect in &output.effects {
            let cap_ref = self.resolve_trusted_effect_cap_ref(manifest, effect)?;
            self.verify_trusted_effect_grant(&cap_ref, manifest, response, effect)?;
            let intent = EffectIntent {
                birth_era: staged.next_effect_birth_era(),
                intent_id: format!("intent-{}", staged.allocate_next_intent_seq()),
                kind: effect.kind.clone(),
                params: effect.params.clone(),
                cap_ref,
                origin: EffectOrigin::Module {
                    module_id: manifest.module_id.clone(),
                },
            };
            let decision = self.policies.decide(&intent);
            staged.append_event(WorldEventBody::PolicyDecisionRecorded(
                PolicyDecisionRecord::from_intent(&intent, decision.clone()),
            ))?;
            if !decision.is_allowed() {
                return Err(deny(format!(
                    "trusted effect policy denied {}",
                    decision
                        .reason()
                        .unwrap_or_else(|| "policy_deny".to_string())
                )));
            }
            intents.push(intent);
        }
        staged
            .try_charge_module_runtime(
                &manifest.module_id,
                &trace_id,
                manifest,
                input_bytes.len() as u64,
                &output,
            )
            .map_err(|failure| deny(format!("runtime charge: {}", failure.detail)))?;
        if let Some(state) = &output.new_state {
            staged.append_event(WorldEventBody::ModuleStateUpdated(
                oasis7_wasm_abi::ModuleStateUpdate {
                    module_id: state_key.to_owned(),
                    trace_id: trace_id.clone(),
                    state: state.clone(),
                },
            ))?;
        }
        for intent in intents {
            staged.append_event(WorldEventBody::EffectQueued(intent))?;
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
        Ok(output)
    }

    fn resolve_trusted_effect_cap_ref(
        &self,
        manifest: &oasis7_wasm_abi::ModuleManifest,
        effect: &oasis7_wasm_abi::ModuleEffectIntent,
    ) -> Result<String, WorldError> {
        let cap_ref = if let Some(slot) = effect.cap_slot.as_deref() {
            let bound = manifest
                .abi_contract
                .cap_slots
                .get(slot)
                .ok_or_else(|| deny(format!("trusted effect cap slot is not bound: {slot}")))?;
            if !effect.cap_ref.trim().is_empty() && effect.cap_ref != *bound {
                return Err(deny("trusted effect cap slot conflicts with cap_ref"));
            }
            bound.clone()
        } else if effect.cap_ref.trim().is_empty() {
            return Err(deny("trusted effect cap_ref is empty"));
        } else {
            effect.cap_ref.clone()
        };
        if !manifest
            .required_caps
            .iter()
            .any(|required| required == &cap_ref)
        {
            return Err(deny("trusted effect cap_ref is not declared by manifest"));
        }
        Ok(cap_ref)
    }

    pub(super) fn verify_trusted_effect_grant(
        &self,
        cap_ref: &str,
        manifest: &oasis7_wasm_abi::ModuleManifest,
        response: &AgentCommandResponse,
        effect: &oasis7_wasm_abi::ModuleEffectIntent,
    ) -> Result<(), WorldError> {
        self.verify_trusted_effect_grant_with_policy(cap_ref, manifest, response, effect, false)
    }

    pub(in crate::world) fn verify_institution_effect_grant(
        &self,
        cap_ref: &str,
        manifest: &oasis7_wasm_abi::ModuleManifest,
        response: &AgentCommandResponse,
        effect: &oasis7_wasm_abi::ModuleEffectIntent,
    ) -> Result<(), WorldError> {
        self.verify_trusted_effect_grant_with_policy(cap_ref, manifest, response, effect, true)
    }

    fn verify_trusted_effect_grant_with_policy(
        &self,
        cap_ref: &str,
        manifest: &oasis7_wasm_abi::ModuleManifest,
        response: &AgentCommandResponse,
        effect: &oasis7_wasm_abi::ModuleEffectIntent,
        allow_unconstrained_instance_domain_ids: bool,
    ) -> Result<(), WorldError> {
        let encoded = self
            .capability_grants_v2
            .get(cap_ref)
            .ok_or_else(|| deny("trusted effect grant is not in the durable registry"))?;
        let grant: CapabilityGrantV2 = serde_json::from_value(encoded.clone())
            .map_err(|_| deny("trusted effect grant is malformed"))?;
        grant
            .validate()
            .map_err(|error| deny(format!("trusted effect grant validation: {error}")))?;
        if !grant
            .body_hash_matches()
            .map_err(|error| deny(format!("trusted effect grant body hash: {error}")))?
            || grant
                .expected_grant_id()
                .map_err(|error| deny(format!("trusted effect grant id hash: {error}")))?
                != grant.grant_id
        {
            return Err(deny("trusted effect grant canonical hash mismatch"));
        }
        if grant.grant_id != cap_ref
            || grant.status != "verified"
            || grant.subject != response.subject
            || grant.audience != response.audience
            || grant.expires_at_tick.is_none()
            || grant
                .expires_at_tick
                .is_some_and(|expiry| self.state.time > expiry)
            || grant.issued_at_tick > self.state.time
            || grant.scope.module_id != manifest.module_id
            || grant.scope.module_version != manifest.version
            || grant.scope.object_kind != "effect"
            || grant.scope.object_name != effect.kind
            || !matches!(grant.scope.operation.as_str(), "invoke" | "execute")
        {
            return Err(deny("trusted effect grant scope does not match output"));
        }
        let unconstrained_instance_grant = allow_unconstrained_instance_domain_ids
            && grant.audience.target_kind == "module_instance"
            && grant
                .audience
                .target_id
                .as_deref()
                .is_some_and(|id| !id.trim().is_empty())
            && grant.scope.entity_selector.is_none()
            && grant.scope.resource_selector.is_none();
        if !unconstrained_instance_grant
            && !super::capability_authorization_events::scope_selectors_match_json(
                &grant.scope,
                &effect.params,
            )
        {
            return Err(deny("trusted effect output is outside the grant selectors"));
        }
        let params_bytes = serde_json::to_vec(&effect.params)?;
        if !grant
            .scope
            .max_payload_bytes
            .is_some_and(|limit| u64::try_from(params_bytes.len()).is_ok_and(|size| size <= limit))
        {
            return Err(deny("trusted effect payload exceeds grant bound"));
        }
        self.verify_issuer(&grant)?;
        self.verify_live_revocation(&grant)?;
        self.verify_parent_chain(&grant)
    }

    pub(in crate::world) fn validate_institution_command_inputs(
        &self,
        grant: &CapabilityGrantV2,
        catalog: &CapabilityCatalogSnapshot,
        response: &AgentCommandResponse,
        verify_root: &mut impl FnMut(&World) -> Result<(), WorldError>,
    ) -> Result<CommandPreflight<'_>, WorldError> {
        let mut work = InstitutionInputWork(
            crate::world::paged_actions::commands::authorization::input::HotInputWork {
                root: verify_root,
            },
        );
        self.validate_trusted_command_inputs_with_work(grant, catalog, response, None, &mut work)
    }

    pub(in crate::world) fn verify_institution_live_authorization_before_commit(
        &self,
        inputs: crate::world::paged_actions::commands::authorization::input::CommandLiveInputs<'_>,
    ) -> Result<(), WorldError> {
        let mut root = |world: &World| world.verify_capability_authorization_root();
        let mut work = InstitutionInputWork(
            crate::world::paged_actions::commands::authorization::input::HotInputWork {
                root: &mut root,
            },
        );
        self.verify_live_authorization_with_input_work(inputs, &mut work)
    }
}

fn institution_scope_matches_command(
    grant: &CapabilityGrantV2,
    entry: &oasis7_wasm_abi::CapabilityCatalogEntry,
    payload: &[u8],
) -> bool {
    let instance_scoped = grant.audience.target_kind == "module_instance"
        && grant
            .audience
            .target_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty());
    if !instance_scoped
        || grant.scope.module_id != entry.module_id
        || grant.scope.module_version != entry.module_version
        || grant.scope.namespace != entry.namespace
        || grant.scope.object_kind != "command"
        || grant.scope.object_name != entry.command
        || grant.scope.operation != "execute"
        || !grant
            .scope
            .max_payload_bytes
            .is_some_and(|max| u64::try_from(payload.len()).is_ok_and(|len| len <= max))
    {
        return false;
    }
    let Some(value) = serde_json::from_slice::<serde_json::Value>(payload)
        .ok()
        .or_else(|| serde_cbor::from_slice::<serde_json::Value>(payload).ok())
    else {
        return false;
    };
    if grant.scope.entity_selector.is_some() || grant.scope.resource_selector.is_some() {
        super::capability_authorization_events::scope_selectors_match_json(&grant.scope, &value)
    } else {
        true
    }
}

struct InstitutionInputWork<'a, F>(
    crate::world::paged_actions::commands::authorization::input::HotInputWork<'a, F>,
);

impl<F: FnMut(&World) -> Result<(), WorldError>>
    crate::world::paged_actions::commands::authorization::input::CommandInputWork
    for InstitutionInputWork<'_, F>
{
    type Error = WorldError;
    fn hash_data<T: serde::Serialize>(
        &mut self,
        v: &T,
        l: &'static str,
    ) -> Result<String, WorldError> {
        self.0.hash_data(v, l)
    }
    fn context_key(&mut self, gid: &str, nonce: &str) -> Result<String, WorldError> {
        self.0.context_key(gid, nonce)
    }
    fn retained_context(
        &mut self,
        w: &World,
        k: &str,
    ) -> Result<Option<oasis7_agent_api::CapabilityInvocationContext>, WorldError> {
        self.0.retained_context(w, k)
    }
    fn context_fields(
        &mut self,
        ctx: &oasis7_agent_api::CapabilityInvocationContext,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
    ) -> Result<(), WorldError> {
        self.0.context_fields(ctx, g, c, r)
    }
    fn manifest_equal(
        &mut self,
        a: &oasis7_wasm_abi::ModuleManifest,
        b: &oasis7_wasm_abi::ModuleManifest,
    ) -> Result<(), WorldError> {
        self.0.manifest_equal(a, b)
    }
    fn catalog_declarations(
        &mut self,
        d: &oasis7_wasm_abi::ModuleSchemaDeclarations,
        c: &CapabilityCatalogSnapshot,
    ) -> Result<(), WorldError> {
        self.0.catalog_declarations(d, c)
    }
    fn invocation_parts(
        &mut self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
        s: Option<(&str, &oasis7_agent_api::CapabilityInvocationContext)>,
    ) -> Result<(), WorldError> {
        self.0.invocation_parts(view, g, c, r, s)
    }
    fn denied(&mut self, message: &'static str) -> WorldError {
        self.0.denied(message)
    }
    fn grant_shape(&mut self, g: &CapabilityGrantV2) -> Result<(), WorldError> {
        self.0.grant_shape(g)
    }
    fn grant_hashes(&mut self, g: &CapabilityGrantV2) -> Result<bool, WorldError> {
        self.0.grant_hashes(g)
    }
    fn root(
        &mut self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
    ) -> Result<(), WorldError> {
        self.0.root(view)
    }
    fn catalog_shape(&mut self, v: &CapabilityCatalogSnapshot) -> Result<(), WorldError> {
        self.0.catalog_shape(v)
    }
    fn response_shape(&mut self, v: &AgentCommandResponse) -> Result<(), WorldError> {
        self.0.response_shape(v)
    }
    fn catalog_hash(&mut self, v: &CapabilityCatalogSnapshot) -> Result<String, WorldError> {
        self.0.catalog_hash(v)
    }
    fn matches_catalog(
        &mut self,
        r: &AgentCommandResponse,
        c: &CapabilityCatalogSnapshot,
    ) -> Result<bool, WorldError> {
        self.0.matches_catalog(r, c)
    }
    fn invocation(
        &mut self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
        s: Option<&(String, oasis7_agent_api::CapabilityInvocationContext)>,
    ) -> Result<(), WorldError> {
        self.0.invocation(view, g, c, r, s)
    }
    fn request_hash(&mut self, r: &AgentCommandResponse) -> Result<String, WorldError> {
        self.0.request_hash(r)
    }
    fn nonce_key(&mut self, g: &CapabilityGrantV2, n: &str) -> Result<String, WorldError> {
        self.0.nonce_key(g, n)
    }
    fn lookup(&mut self, count: usize, key: &str) -> Result<(), WorldError> {
        self.0.lookup(count, key)
    }
    fn compare(&mut self, values: &[&str], passes: u64) -> Result<(), WorldError> {
        self.0.compare(values, passes)
    }
    fn nonce_conflict(&mut self, key: String, committed: &str, supplied: String) -> WorldError {
        self.0.nonce_conflict(key, committed, supplied)
    }
    fn idempotent(
        &mut self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        key: &str,
        value: &CapabilityAuthorizationAuditReceipt,
    ) -> Result<CapabilityAuthorizationAuditReceipt, WorldError> {
        self.0.idempotent(view, key, value)
    }
    fn retained_nonce(
        &mut self,
        world: &World,
        key: &str,
        request: &str,
    ) -> Result<Option<CapabilityAuthorizationAuditReceipt>, WorldError> {
        self.0.retained_nonce(world, key, request)
    }
    fn bindings(
        &mut self,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
    ) -> Result<(), WorldError> {
        self.0.bindings(g, c, r)
    }
    fn audience(
        &mut self,
        w: &World,
        g: &CapabilityGrantV2,
        c: &CapabilityCatalogSnapshot,
        r: &AgentCommandResponse,
    ) -> Result<(), WorldError> {
        self.0.audience(w, g, c, r)
    }
    fn authority(
        &mut self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        g: &CapabilityGrantV2,
    ) -> Result<(), WorldError> {
        self.0.authority(view, g)
    }
    fn manifest<'w>(
        &mut self,
        w: &'w World,
        id: &str,
        label: &'static str,
    ) -> Result<&'w oasis7_wasm_abi::ModuleManifest, WorldError> {
        self.0.manifest(w, id, label)
    }
    fn target_manifest_and_state_key<'w>(
        &mut self,
        w: &'w World,
        a: &oasis7_wasm_abi::CapabilityAudience,
        mid: &str,
        label: &'static str,
    ) -> Result<(&'w oasis7_wasm_abi::ModuleManifest, &'w str), WorldError> {
        self.0.target_manifest_and_state_key(w, a, mid, label)
    }
    fn declarations(
        &mut self,
        v: &oasis7_wasm_abi::ModuleSchemaDeclarations,
    ) -> Result<(), WorldError> {
        self.0.declarations(v)
    }
    fn envelope(
        &mut self,
        v: &oasis7_wasm_abi::ModuleCommandEnvelope,
        d: &oasis7_wasm_abi::ModuleSchemaDeclarations,
    ) -> Result<(), WorldError> {
        self.0.envelope(v, d)
    }
    fn search(&mut self, count: usize, query: &[&str]) -> Result<(), WorldError> {
        self.0.search(count, query)
    }
    fn subject(
        &mut self,
        w: &World,
        s: &oasis7_wasm_abi::CapabilitySubject,
        m: &oasis7_wasm_abi::ModuleManifest,
    ) -> Result<(), WorldError> {
        self.0.subject(w, s, m)
    }
    fn scope(
        &mut self,
        grant: &CapabilityGrantV2,
        entry: &oasis7_wasm_abi::CapabilityCatalogEntry,
        bytes: &[u8],
    ) -> Result<bool, WorldError> {
        Ok(institution_scope_matches_command(grant, entry, bytes))
    }
    fn freshness(
        &mut self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        c: &CapabilityCatalogSnapshot,
        m: &oasis7_wasm_abi::ModuleManifest,
    ) -> Result<(), WorldError> {
        self.0.freshness(view, c, m)
    }
    fn immutable(
        &mut self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
        g: &CapabilityGrantV2,
    ) -> Result<(), WorldError> {
        self.0.immutable(view, g)
    }
    fn state_hash(
        &mut self,
        view: &crate::world::paged_actions::commands::authorization::read_view::CommandReadView<'_>,
    ) -> Result<String, WorldError> {
        self.0.state_hash(view)
    }
    fn budget_key(&mut self, g: &CapabilityGrantV2) -> Result<String, WorldError> {
        self.0.budget_key(g)
    }
    fn reservation(
        &mut self,
        bytes: usize,
        limits: &oasis7_wasm_abi::ModuleLimits,
    ) -> Result<i64, WorldError> {
        self.0.reservation(bytes, limits)
    }
}
