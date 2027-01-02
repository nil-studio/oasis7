//! Converged single-Action execution pipeline and tick lifecycle orchestration
//! shared by ordinary (`step_inner`) and module (`run_modules_for_current_tick`)
//! ticks inside the single authoritative `StagedRootTransaction` seam.
//!
//! Ordinary and module execution modes are kept explicit so module-only stages
//! (`Economy -> PreAction(General/Pricing) -> Modify stripping -> MoveAgent
//! two-phase -> PostAction -> PostEvent`) and `resume_after_product_validation_intent`
//! prologue skipping preserve their exact behavior without being collapsed into
//! lossy boolean flags.
use oasis7_wasm_abi::ModuleSandbox;

use super::super::{
    Action, ActionEnvelope, CausedBy, DomainEvent, ModuleSubscriptionStage, RejectReason,
    RuleVerdict, WorldError, WorldEvent, WorldEventBody,
};
use super::World;
use super::economy::EconomyActionResolution;
use crate::RuntimeCommittedTickContext;

enum GuardOutcome {
    Proceed,
    Rejected,
}

pub(super) enum TickExecutionMode<'a> {
    Ordinary,
    WithModules {
        sandbox: &'a mut dyn ModuleSandbox,
        committed_context: Option<&'a RuntimeCommittedTickContext>,
        resume_after_product_validation_intent: bool,
        product_validation_checkpoint: &'a mut dyn FnMut(&World) -> Result<(), WorldError>,
    },
}

impl World {
    fn preflight_action_guard(
        &mut self,
        envelope: &ActionEnvelope,
    ) -> Result<GuardOutcome, WorldError> {
        self.validate_governance_action_authorization(envelope)?;
        if let Err(reason) = self.safe_alternative_action_guard(envelope) {
            self.append_action_accepted_event(envelope)?;
            let event_id = self.append_event(
                WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id: envelope.id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![reason],
                    },
                }),
                Some(CausedBy::Action(envelope.id)),
            )?;
            self.finalize_safe_alternative(envelope, event_id)?;
            return Ok(GuardOutcome::Rejected);
        }
        Ok(GuardOutcome::Proceed)
    }

    pub(super) fn route_events_to_optional_sandbox(
        &mut self,
        events: Vec<WorldEvent>,
        sandbox: &mut Option<&mut dyn ModuleSandbox>,
    ) -> Result<(), WorldError> {
        if let Some(sandbox) = sandbox.as_mut() {
            for event in events {
                self.route_event_to_modules(&event, *sandbox)?;
            }
        }
        Ok(())
    }

    fn install_action_and_followups(
        &mut self,
        envelope: &ActionEnvelope,
        action_envelope: &ActionEnvelope,
        from_module_resolution: bool,
        precomputed_outcome: Option<WorldEventBody>,
        mut sandbox: Option<&mut dyn ModuleSandbox>,
    ) -> Result<Option<WorldEvent>, WorldError> {
        let followup_context = self.factory_production_followup_context(envelope);
        let event_body = match precomputed_outcome {
            Some(outcome) => outcome,
            None => self
                .action_to_event_with_module_provenance(action_envelope, from_module_resolution)?,
        };
        self.preflight_domain_event(&event_body)?;
        self.append_action_accepted_event(envelope)?;
        let installed_event_id = self.install_action_or_factory_event(
            action_envelope.id,
            &action_envelope.action,
            event_body.clone(),
            Some(CausedBy::Action(envelope.id)),
        )?;
        if matches!(
            event_body,
            WorldEventBody::Domain(DomainEvent::MainTokenPolicyUpdateScheduled { .. })
        ) && let Some(proof) = action_envelope.governance_authorization.as_ref()
        {
            self.record_tick_governance_nonce(&proof.controller_account_id, proof.nonce);
        }
        let result_event = self.journal.events.last().cloned();

        // Ordinary ticks finalize safe-alternative state immediately after
        // installing the action event; module ticks finalize once all
        // rule/fee/action branches converge before PostAction routing.
        if sandbox.is_none() {
            self.finalize_safe_alternative(envelope, installed_event_id)?;
        }

        if let Some(event) =
            self.append_logistics_reroute_receipt(&action_envelope.action, &event_body)?
            && let Some(sandbox) = sandbox.as_mut()
        {
            self.route_event_to_modules(&event, *sandbox)?;
        }
        if let Some(sandbox) = sandbox.as_mut()
            && let Some(event) = self.journal.events.last().cloned()
        {
            self.route_event_to_modules(&event, *sandbox)?;
        }
        if let Some(event) = self.append_factory_production_followup_event(
            envelope,
            &event_body,
            followup_context.as_ref(),
        )? && let Some(sandbox) = sandbox.as_mut()
        {
            self.route_event_to_modules(&event, *sandbox)?;
        }
        self.drain_held_outputs_after_domain_event(
            &event_body,
            Some(CausedBy::Action(envelope.id)),
        )?;
        let _ = self.persist_phase4_corridor_logistics_events(&[(
            installed_event_id,
            self.state.time,
            event_body,
        )])?;
        Ok(result_event)
    }

    fn execute_ordinary_action(&mut self, envelope: &ActionEnvelope) -> Result<(), WorldError> {
        if matches!(
            self.preflight_action_guard(envelope)?,
            GuardOutcome::Rejected
        ) {
            return Ok(());
        }
        if self.try_apply_runtime_module_action(envelope)? {
            return Ok(());
        }
        let _ = self.install_action_and_followups(envelope, envelope, false, None, None)?;
        Ok(())
    }

    fn execute_module_action(
        &mut self,
        envelope: &ActionEnvelope,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<(), WorldError> {
        if matches!(
            self.preflight_action_guard(envelope)?,
            GuardOutcome::Rejected
        ) {
            return Ok(());
        }
        let mut action_envelope = envelope.clone();
        let mut from_module_resolution =
            matches!(envelope.action, Action::ScheduleRecipeWithModule { .. });
        let post_action_result_event: Option<WorldEvent>;
        let module_resolution = match self.resolve_module_backed_economy_action(envelope, sandbox) {
            Ok(resolution) => resolution,
            Err(error @ WorldError::ModuleCallFailed { .. }) => {
                // Module traps and malformed outputs are action-scoped
                // failures. The module runtime has already journaled the
                // failure; convert it to the same durable correlated
                // ActionRejected path as a declared module denial.
                EconomyActionResolution::Rejected(RejectReason::RuleDenied {
                    notes: vec![format!(
                        "economy module evaluation failed; action rejected: {error:?}"
                    )],
                })
            }
            Err(error) => return Err(error),
        };
        match module_resolution {
            EconomyActionResolution::Resolved(action) => {
                action_envelope.action = action;
            }
            EconomyActionResolution::Rejected(reason) => {
                let followup_context = self.factory_production_followup_context(envelope);
                self.append_action_accepted_event(envelope)?;
                let rejection_body = WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id: envelope.id,
                    reason,
                });
                self.append_event(rejection_body.clone(), Some(CausedBy::Action(envelope.id)))?;
                post_action_result_event = self.journal.events.last().cloned();
                self.route_action_to_modules_with_stage_and_event(
                    envelope,
                    ModuleSubscriptionStage::PostAction,
                    post_action_result_event.as_ref(),
                    sandbox,
                )?;
                if let Some(event) = self.journal.events.last().cloned() {
                    self.route_event_to_modules(&event, sandbox)?;
                }
                if let Some(event) = self.append_factory_production_followup_event(
                    envelope,
                    &rejection_body,
                    followup_context.as_ref(),
                )? {
                    self.route_event_to_modules(&event, sandbox)?;
                }
                return Ok(());
            }
        }

        let (decision, movement_rejection_cost) =
            self.evaluate_rule_decisions(&action_envelope, sandbox)?;
        if decision.verdict == RuleVerdict::Modify
            && let Some(override_action) = decision.override_action.clone()
        {
            self.record_action_override(
                super::super::ActionOverrideRecord {
                    action_id: envelope.id,
                    original_action: envelope.action.clone(),
                    override_action: override_action.clone(),
                },
                Some(CausedBy::Action(envelope.id)),
            )?;
            from_module_resolution = false;
            action_envelope = ActionEnvelope {
                governance_authorization: None,
                committed_recipe_origin: None,
                id: envelope.id,
                action: override_action,
            };
        }

        // A preliminary rule allow does not authorize distance settlement.
        // Resolve the final move before any movement-specific rule debit.
        let movement_outcome = if decision.verdict != RuleVerdict::Deny
            && matches!(action_envelope.action, Action::MoveAgent { .. })
        {
            Some(self.action_to_event(&action_envelope)?)
        } else {
            None
        };

        if decision.verdict == RuleVerdict::Deny {
            self.append_action_accepted_event(envelope)?;
            self.append_event(
                WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id: envelope.id,
                    reason: RejectReason::RuleDenied {
                        notes: decision.notes.clone(),
                    },
                }),
                Some(CausedBy::Action(envelope.id)),
            )?;
            post_action_result_event = self.journal.events.last().cloned();
        } else {
            let (general_cost, fee_disposition) = match (
                &movement_outcome,
                movement_rejection_cost.as_ref(),
            ) {
                (
                    Some(WorldEventBody::Domain(DomainEvent::ActionRejected { .. })),
                    Some(rejection_cost),
                ) => (
                    rejection_cost,
                    oasis7_domain_types::rule_settlement::RuleActionDisposition::RejectedMovement,
                ),
                _ => (
                    &decision.cost,
                    oasis7_domain_types::rule_settlement::RuleActionDisposition::Accepted,
                ),
            };
            let fee_settlement = crate::domains::monetary::StagedRuleFeeSettlement {
                general: general_cost,
                with_distance: &decision.cost,
                disposition: fee_disposition,
            };
            let deficits = fee_settlement
                .selected_delta()
                .deficits(&self.state.resources);
            if !deficits.is_empty() {
                self.append_action_accepted_event(envelope)?;
                self.append_event(
                    WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id: envelope.id,
                        reason: RejectReason::InsufficientResources { deficits },
                    }),
                    Some(CausedBy::Action(envelope.id)),
                )?;
                post_action_result_event = self.journal.events.last().cloned();
            } else {
                match self.apply_rule_fee_settlement(&fee_settlement) {
                    Ok(()) => {
                        if !self.try_apply_runtime_module_action(&action_envelope)? {
                            post_action_result_event = self.install_action_and_followups(
                                envelope,
                                &action_envelope,
                                from_module_resolution,
                                movement_outcome,
                                Some(sandbox),
                            )?;
                        } else {
                            post_action_result_event = self.journal.events.last().cloned();
                        }
                    }
                    Err(err) => {
                        self.append_action_accepted_event(envelope)?;
                        self.append_event(
                            WorldEventBody::Domain(DomainEvent::ActionRejected {
                                action_id: envelope.id,
                                reason: RejectReason::RuleDenied {
                                    notes: vec![format!(
                                        "rule decision cost apply rejected: {err:?}"
                                    )],
                                },
                            }),
                            Some(CausedBy::Action(envelope.id)),
                        )?;
                        post_action_result_event = self.journal.events.last().cloned();
                    }
                }
            }
        }

        if let Some(event) = post_action_result_event.as_ref() {
            self.finalize_safe_alternative(envelope, event.id)?;
        }
        self.route_action_to_modules_with_stage_and_event(
            &action_envelope,
            ModuleSubscriptionStage::PostAction,
            post_action_result_event.as_ref(),
            sandbox,
        )?;
        if let Some(event) = self.journal.events.last().cloned() {
            self.route_event_to_modules(&event, sandbox)?;
        }
        Ok(())
    }

    pub(super) fn run_tick_lifecycle(
        &mut self,
        mode: TickExecutionMode<'_>,
    ) -> Result<(), WorldError> {
        let mut post_fifo_native = false;
        let (mut sandbox, committed_context, mut tick_ledger) = match mode {
            TickExecutionMode::Ordinary => {
                self.process_pre_fifo_factory_depreciation_without_modules()?;
                while let Some(envelope) = self.pop_control_action_hot() {
                    self.execute_ordinary_action(&envelope)?;
                }
                let _ = self.process_due_economy_jobs()?;
                post_fifo_native = true;
                (None, None, None)
            }
            TickExecutionMode::WithModules {
                sandbox,
                committed_context,
                resume_after_product_validation_intent,
                product_validation_checkpoint,
            } => {
                // A product-validation intent is persisted only after the tick
                // prologue (depreciation and committed action application) has
                // completed. Re-running that prologue on recovery would append a
                // second depreciation event and apply the same work against a later
                // in-memory generation. Continue at due-job processing instead.
                let tick_ledger = if !resume_after_product_validation_intent {
                    let (ledger, post_native) =
                        self.process_pre_fifo_factory_depreciation_with_modules(sandbox)?;
                    post_fifo_native = post_native;
                    while let Some(envelope) = self.pop_control_action_hot() {
                        self.execute_module_action(&envelope, sandbox)?;
                    }
                    ledger
                } else {
                    // Reject a lost governed prefix before due jobs or checkpoint callbacks.
                    self.resume_rule_tick_ledger()?
                };
                let events = self.process_due_economy_jobs_with_modules(
                    sandbox,
                    product_validation_checkpoint,
                )?;
                for event in events {
                    self.route_event_to_modules(&event, sandbox)?;
                }
                (Some(sandbox), committed_context, tick_ledger)
            }
        };

        self.process_post_fifo_material_transits_with_optional_modules(
            &mut sandbox,
            tick_ledger.as_mut(),
            post_fifo_native,
        )?;
        let rule_events = self.process_world_rule_lifecycle()?;
        self.route_events_to_optional_sandbox(rule_events, &mut sandbox)?;
        let frontier_events = self.expand_canonical_frontier_ring_if_needed();
        self.route_events_to_optional_sandbox(frontier_events, &mut sandbox)?;
        let gameplay_events = match sandbox.as_mut() {
            Some(sb) => self.process_gameplay_cycles_with_modules(*sb)?,
            None => self.process_gameplay_cycles()?,
        };
        self.route_events_to_optional_sandbox(gameplay_events, &mut sandbox)?;
        let org_close_events = self.process_organization_activity_tick_close()?;
        self.route_events_to_optional_sandbox(org_close_events, &mut sandbox)?;
        let org_continuity_events = self.process_organization_continuity_lifecycle()?;
        self.route_events_to_optional_sandbox(org_continuity_events, &mut sandbox)?;
        let issuance_events = self.process_main_token_epoch_issuance()?;
        self.route_events_to_optional_sandbox(issuance_events, &mut sandbox)?;
        let grant_events = self.process_restricted_starter_claim_grant_epochs()?;
        self.route_events_to_optional_sandbox(grant_events, &mut sandbox)?;
        let claim_events = self.process_agent_claim_epochs()?;
        self.route_events_to_optional_sandbox(claim_events, &mut sandbox)?;

        self.refresh_threat_heatmap();
        if let Some(context) = committed_context {
            self.record_tick_consensus_for_committed_context(context)?;
        } else {
            self.record_tick_consensus()?;
        }
        let _ = self.service_cognition_scheduler_tick(self.state.time)?;
        Ok(())
    }

    pub(super) fn run_ordinary_tick_pipeline(&mut self) -> Result<(), WorldError> {
        self.state.time =
            super::step_staged_clock::TickClockDelta::ordinary_after(self.state.time).time();
        self.run_tick_lifecycle(TickExecutionMode::Ordinary)
    }

    pub(super) fn run_module_tick_pipeline(
        &mut self,
        sandbox: &mut dyn ModuleSandbox,
        committed_context: Option<&RuntimeCommittedTickContext>,
        resume_after_product_validation_intent: bool,
        product_validation_checkpoint: &mut dyn FnMut(&World) -> Result<(), WorldError>,
    ) -> Result<(), WorldError> {
        self.run_tick_lifecycle(TickExecutionMode::WithModules {
            sandbox,
            committed_context,
            resume_after_product_validation_intent,
            product_validation_checkpoint,
        })
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "action_execution_pipeline_tests.rs"]
mod tests;
