//! Atomic submission-boundary evaluation, commit recheck, and settlement for
//! `StandingPolicyV1` hard guardrails (`DES-WR-IA-013`).
// dark: #9838

use super::{
    StandingPolicyLedgerRecord, ledger_material_amount, policy_denied, recipe_output_units,
    state_row_key,
};
use crate::world::World;
use crate::world::agent_delegation::{
    AgentDecisionCausalContextV1, AgentDelegationDecisionV1, Ledger, action_scope, budget_key,
};
use crate::{Action, DomainEvent, WorldError, WorldEvent, WorldEventBody};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_world_state::standing_policy::{
    StandingPolicyAdmissionInputV1, StandingPolicyAdmissionOutcomeV1, StandingPolicyKeyV1,
    StandingPolicyRejectionV1, StandingPolicyRequestDispositionV1,
    StandingPolicySettlementOutcomeV1, StandingPolicyStopKindV1, StandingPolicyV1,
    evaluate_standing_policy_submission, settle_standing_policy_request,
};
use serde_json::Value;

struct DerivedActionMetrics {
    action_kind: &'static str,
    action_object_id: String,
    recipe_id: Option<String>,
    batches: u32,
    planned_delta: u64,
    min_quantum_delta: u64,
    input_sufficient_for_min_batch: bool,
    transit_loss_bps: u32,
    durability_ppm: u32,
}

impl World {
    /// Auto-selects a matching non-Revoked `StandingPolicyV1` when the agent has
    /// one covering `(action_kind, action_object_id)` and no one-shot owner override
    /// was supplied, preventing policy/guardrail bypass via omitted `policy_id`.
    pub(in crate::world) fn resolve_effective_policy_id_for_action(
        &self,
        ledger: &Ledger,
        agent_id: &str,
        action: &Action,
        context: &AgentDecisionCausalContextV1,
    ) -> Result<Option<String>, WorldError> {
        if let Some(explicit) = &context.policy_id {
            return Ok(Some(explicit.clone()));
        }
        if context.override_actor.is_some() {
            return Ok(None);
        }
        let Some(owner) = self.current_agent_owner(agent_id) else {
            return Ok(None);
        };
        let Some((action_kind, action_object_id)) = action_scope(action) else {
            return Ok(None);
        };
        let recipe_id = match action {
            Action::ScheduleRecipe { recipe_id, .. }
            | Action::ScheduleEssentialRecipe { recipe_id, .. } => Some(recipe_id.as_str()),
            _ => None,
        };
        let world_id = self.effective_standing_policy_world_id();
        let candidates: Vec<_> = self
            .standing_policies_in_ledger_for_agent(ledger, &world_id, &owner.player_id, agent_id)
            .into_iter()
            .filter(|policy| {
                !matches!(
                    policy.status,
                    oasis7_world_state::standing_policy::StandingPolicyStatusV1::Revoked
                ) && policy
                    .target_scope
                    .admits_action(action_kind, &action_object_id, recipe_id)
            })
            .collect();
        if candidates.len() > 1 {
            return Err(policy_denied("policy_selection_ambiguous"));
        }
        Ok(candidates.into_iter().next().map(|p| p.policy_id))
    }

    fn derive_action_metrics_for_policy(
        &self,
        policy: &StandingPolicyV1,
        action: &Action,
    ) -> Result<DerivedActionMetrics, WorldError> {
        let (action_kind, action_object_id) =
            action_scope(action).ok_or_else(|| policy_denied("action_unsupported"))?;
        let target_mat = policy.stop_condition.target_material_kind.as_deref();
        let count_cycles = policy.stop_condition.kind == StandingPolicyStopKindV1::CompletedCycles;

        match action {
            Action::ScheduleRecipe {
                factory_id,
                recipe_id,
                plan,
                ..
            } => {
                let min_plan = crate::builtin_recipe_plan(recipe_id, 1)
                    .ok_or_else(|| policy_denied("recipe_plan_unavailable"))?;
                let input_sufficient =
                    self.state.factories.get(factory_id).is_some_and(|factory| {
                        min_plan.consume.iter().all(|stack| {
                            ledger_material_amount(&self.state, &factory.input_ledger, &stack.kind)
                                >= stack.amount
                        })
                    });
                let durability_ppm = self
                    .state
                    .factories
                    .get(factory_id)
                    .map(|f| {
                        u32::try_from(f.durability_ppm.clamp(0, 1_000_000)).unwrap_or(1_000_000)
                    })
                    .unwrap_or(1_000_000);
                let planned_delta = if count_cycles {
                    1
                } else {
                    recipe_output_units(&plan.produce, target_mat).max(1)
                };
                let min_quantum_delta = if count_cycles {
                    1
                } else {
                    recipe_output_units(&min_plan.produce, target_mat).max(1)
                };
                Ok(DerivedActionMetrics {
                    action_kind,
                    action_object_id,
                    recipe_id: Some(recipe_id.clone()),
                    batches: plan.accepted_batches,
                    planned_delta,
                    min_quantum_delta,
                    input_sufficient_for_min_batch: input_sufficient,
                    transit_loss_bps: 0,
                    durability_ppm,
                })
            }
            Action::ScheduleEssentialRecipe {
                factory_id,
                recipe_id,
                batches,
                ..
            } => {
                let plan = crate::builtin_recipe_plan(recipe_id, *batches)
                    .ok_or_else(|| policy_denied("recipe_plan_unavailable"))?;
                let min_plan = crate::builtin_recipe_plan(recipe_id, 1)
                    .ok_or_else(|| policy_denied("recipe_plan_unavailable"))?;
                let input_sufficient =
                    self.state.factories.get(factory_id).is_some_and(|factory| {
                        min_plan.consume.iter().all(|stack| {
                            ledger_material_amount(&self.state, &factory.input_ledger, &stack.kind)
                                >= stack.amount
                        })
                    });
                let durability_ppm = self
                    .state
                    .factories
                    .get(factory_id)
                    .map(|f| {
                        u32::try_from(f.durability_ppm.clamp(0, 1_000_000)).unwrap_or(1_000_000)
                    })
                    .unwrap_or(1_000_000);
                let planned_delta = if count_cycles {
                    1
                } else {
                    recipe_output_units(&plan.produce, target_mat).max(1)
                };
                let min_quantum_delta = if count_cycles {
                    1
                } else {
                    recipe_output_units(&min_plan.produce, target_mat).max(1)
                };
                Ok(DerivedActionMetrics {
                    action_kind,
                    action_object_id,
                    recipe_id: Some(recipe_id.clone()),
                    batches: *batches,
                    planned_delta,
                    min_quantum_delta,
                    input_sufficient_for_min_batch: input_sufficient,
                    transit_loss_bps: 0,
                    durability_ppm,
                })
            }
            Action::TransferMaterial {
                requester_agent_id,
                from_ledger,
                to_ledger,
                kind,
                amount,
                distance_km,
                priority,
                route_id,
                route_ids,
                auto_reroute,
            } => {
                let quote = self
                    .logistics_transfer_quote_with_route_id(
                        requester_agent_id,
                        from_ledger,
                        to_ledger,
                        kind,
                        *amount,
                        *distance_km,
                        *priority,
                        route_id.as_deref(),
                        route_ids,
                        *auto_reroute,
                    )
                    .map_err(|_| policy_denied("domain_quote_unavailable"))?;
                let planned_delta = if count_cycles {
                    1
                } else if target_mat.is_none_or(|expected| expected == kind) {
                    u64::try_from(quote.expected_received_amount.max(0)).unwrap_or(0)
                } else {
                    0
                };
                Ok(DerivedActionMetrics {
                    action_kind,
                    action_object_id,
                    recipe_id: None,
                    batches: 1,
                    planned_delta,
                    min_quantum_delta: 1,
                    input_sufficient_for_min_batch: quote.source_amount_before >= 1,
                    transit_loss_bps: u32::try_from(quote.loss_bps.clamp(0, 10_000)).unwrap_or(0),
                    durability_ppm: 1_000_000,
                })
            }
            _ => Ok(DerivedActionMetrics {
                action_kind,
                action_object_id,
                recipe_id: None,
                batches: 1,
                planned_delta: 1,
                min_quantum_delta: 1,
                input_sufficient_for_min_batch: true,
                transit_loss_bps: 0,
                durability_ppm: 1_000_000,
            }),
        }
    }

    fn evaluate_policy_for_decision_in_ledger(
        &self,
        ledger: &Ledger,
        decision: &AgentDelegationDecisionV1,
        action: &Action,
        allow_same_pending_request: bool,
    ) -> Result<Option<StandingPolicyAdmissionOutcomeV1>, WorldError> {
        let Some(policy_id) = &decision.context.policy_id else {
            return Ok(None);
        };
        let owner = self
            .current_agent_owner(&decision.agent_id)
            .ok_or_else(|| policy_denied("owner_source_unavailable"))?;
        let world_id = self.effective_standing_policy_world_id();
        let key =
            StandingPolicyKeyV1::new(&world_id, &owner.player_id, &decision.agent_id, policy_id);
        let canonical_key = key.canonical_storage_key().map_err(policy_denied)?;
        let Some(mut policy) = ledger
            .controls
            .get(&state_row_key(&canonical_key))
            .and_then(|entry| match entry.as_standing_policy()? {
                StandingPolicyLedgerRecord::StandingPolicyV1 { policy } => Some((**policy).clone()),
                _ => None,
            })
        else {
            return Err(policy_denied("standing_policy_not_found"));
        };

        // When re-checking an already-reserved Pending request at commit time,
        // strip its own Pending reservation so it does not self-block or double-count,
        // while keeping `OutcomeUnknown` or any different request_id strictly blocking.
        if allow_same_pending_request
            && let Some(last_req) = &policy.last_submitted_request
            && last_req.request_id == decision.decision_request_id
            && matches!(
                last_req.disposition,
                StandingPolicyRequestDispositionV1::Pending
            )
        {
            policy.in_flight_reserved_progress = policy
                .in_flight_reserved_progress
                .saturating_sub(last_req.planned_delta);
            policy.last_submitted_request = None;
        }

        let grant = decision
            .grant_id
            .as_ref()
            .and_then(|gid| ledger.grants.get(gid))
            .or_else(|| ledger.grants.get(&policy.bound_grant_id));
        let grant_spent_units = match grant {
            Some(g) => *ledger.spent.get(&budget_key(g)?).unwrap_or(&0),
            None => 0,
        };
        let quoted_grant_units = if decision.grant_id.is_some() {
            decision.quoted_units
        } else {
            self.native_delegation_quote(action).unwrap_or(0)
        };
        let electricity_raw = self
            .state
            .agents
            .get(&decision.agent_id)
            .map(|cell| cell.state.resources.get(ResourceKind::Electricity))
            .unwrap_or(0);
        let electricity_before = u64::try_from(electricity_raw.max(0)).unwrap_or(0);
        let metrics = self.derive_action_metrics_for_policy(&policy, action)?;

        let input = StandingPolicyAdmissionInputV1 {
            current_world_id: &world_id,
            current_owner_id: &owner.player_id,
            current_owner_source_id: &owner.source_id,
            actor_agent_id: &decision.agent_id,
            current_tick: self.state.time,
            blocking_cut_seq: self.next_event_id,
            request_id: &decision.decision_request_id,
            request_digest: &decision.action_digest,
            action_kind: metrics.action_kind,
            action_object_id: &metrics.action_object_id,
            recipe_id: metrics.recipe_id.as_deref(),
            grant,
            grant_spent_units,
            quoted_grant_units,
            planned_delta: metrics.planned_delta,
            min_quantum_delta: metrics.min_quantum_delta,
            input_sufficient_for_min_batch: metrics.input_sufficient_for_min_batch,
            electricity_before,
            electricity_cost: quoted_grant_units,
            batches: metrics.batches,
            transit_loss_bps: metrics.transit_loss_bps,
            durability_ppm: metrics.durability_ppm,
        };
        Ok(Some(evaluate_standing_policy_submission(&policy, &input)))
    }

    fn format_standing_policy_rejection(rejection: &StandingPolicyRejectionV1) -> WorldError {
        match rejection {
            StandingPolicyRejectionV1::PolicyNotActive { status } => {
                policy_denied(format!("policy_not_active:{status}"))
            }
            StandingPolicyRejectionV1::AuthorityMismatch { reason } => {
                policy_denied(format!("authority_mismatch:{reason}"))
            }
            StandingPolicyRejectionV1::OutOfTargetScope { detail } => {
                policy_denied(format!("out_of_target_scope:{detail}"))
            }
            StandingPolicyRejectionV1::ExceedsRemainingStopCap {
                remaining_cap,
                planned_delta,
                min_quantum_delta,
            } => policy_denied(format!(
                "exceeds_remaining_stop_cap:remaining={remaining_cap}:planned={planned_delta}:min_quantum={min_quantum_delta}"
            )),
            StandingPolicyRejectionV1::TransitionedToCompleted {
                committed_progress,
                stop_cap,
            } => policy_denied(format!(
                "completed:committed={committed_progress}:cap={stop_cap}"
            )),
            StandingPolicyRejectionV1::Escalated { record } => policy_denied(format!(
                "escalated:{}:observed={}:threshold={}",
                record.trigger_kind.as_str(),
                record.observed_value,
                record.threshold_value
            )),
        }
    }

    /// Evaluates standing policy guardrails before binding a decision.
    /// On escalation or completion, persists the zero-debit policy transition
    /// and lifecycle event before returning the denial error.
    pub(in crate::world) fn enforce_standing_policy_on_decision_bind(
        &mut self,
        ledger: &mut Ledger,
        decision: &AgentDelegationDecisionV1,
        action: &Action,
    ) -> Result<(), WorldError> {
        let Some(outcome) =
            self.evaluate_policy_for_decision_in_ledger(ledger, decision, action, false)?
        else {
            return Ok(());
        };
        match outcome {
            StandingPolicyAdmissionOutcomeV1::Admitted { updated_policy } => {
                Self::insert_policy_and_event_in_ledger(ledger, *updated_policy, None)
            }
            StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
                updated_policy,
                lifecycle_event,
                rejection,
            } => {
                if let Some(updated) = updated_policy {
                    Self::insert_policy_and_event_in_ledger(ledger, *updated, lifecycle_event)?;
                    self.save_and_persist_delegation_ledger(ledger)?;
                }
                Err(Self::format_standing_policy_rejection(&rejection))
            }
        }
    }

    /// Escalates an active matching `StandingPolicyV1` with `GrantInvalidOrRevoked`
    /// when its bound delegation grant has been revoked prior to decision bind.
    pub(in crate::world) fn escalate_standing_policy_on_revoked_grant_if_applicable(
        &mut self,
        request_id: &str,
        agent_id: &str,
        action: &Action,
        action_digest: &str,
        context: &AgentDecisionCausalContextV1,
    ) -> Result<(), WorldError> {
        let mut ledger = self.delegation_ledger()?;
        let Some(policy_id) =
            self.resolve_effective_policy_id_for_action(&ledger, agent_id, action, context)?
        else {
            return Ok(());
        };
        let mut probe_ctx = context.clone();
        probe_ctx.policy_id = Some(policy_id);
        let probe = AgentDelegationDecisionV1 {
            decision_request_id: request_id.to_string(),
            agent_id: agent_id.to_string(),
            action_digest: action_digest.to_string(),
            grant_id: None,
            grant_revision: None,
            quote_id: None,
            quoted_units: 0,
            quote_valid_until_tick: self.state.time.saturating_add(1),
            context: probe_ctx,
        };
        if let Some(StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            updated_policy: Some(updated),
            lifecycle_event,
            ..
        }) = self.evaluate_policy_for_decision_in_ledger(&ledger, &probe, action, false)?
        {
            Self::insert_policy_and_event_in_ledger(&mut ledger, *updated, lifecycle_event)?;
            self.save_and_persist_delegation_ledger(&ledger)?;
        }
        Ok(())
    }

    /// Read-only commit-boundary recheck of standing policy guardrails against
    /// live world state immediately prior to releasing domain effects.
    pub(in crate::world) fn verify_standing_policy_at_commit(
        &self,
        ledger: &Ledger,
        decision: &AgentDelegationDecisionV1,
        action: &Action,
    ) -> Result<(), WorldError> {
        let Some(outcome) =
            self.evaluate_policy_for_decision_in_ledger(ledger, decision, action, true)?
        else {
            return Ok(());
        };
        match outcome {
            StandingPolicyAdmissionOutcomeV1::Admitted { .. } => Ok(()),
            StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit { rejection, .. } => {
                Err(Self::format_standing_policy_rejection(&rejection))
            }
        }
    }

    /// Atomically releases a `Pending` standing-policy reservation when
    /// `abort_cognition_commit` cancels a prepared cognition commit.
    pub(in crate::world) fn release_standing_policy_reservation_on_abort(
        &mut self,
        request_id: &str,
        reason: &str,
    ) -> Result<(), WorldError> {
        let mut ledger = self.delegation_ledger()?;
        let Some(decision) = ledger.decisions.get(request_id).cloned() else {
            return Ok(());
        };
        let Some(policy_id) = &decision.context.policy_id else {
            return Ok(());
        };
        let Some(owner) = self.current_agent_owner(&decision.agent_id) else {
            return Ok(());
        };
        let world_id = self.effective_standing_policy_world_id();
        let key =
            StandingPolicyKeyV1::new(&world_id, &owner.player_id, &decision.agent_id, policy_id);
        let Ok(canonical_key) = key.canonical_storage_key() else {
            return Ok(());
        };
        let Some(current) = ledger
            .controls
            .get(&state_row_key(&canonical_key))
            .and_then(|entry| match entry.as_standing_policy()? {
                StandingPolicyLedgerRecord::StandingPolicyV1 { policy } => Some((**policy).clone()),
                _ => None,
            })
        else {
            return Ok(());
        };
        if current.last_submitted_request.as_ref().is_some_and(|req| {
            req.request_id == request_id && req.disposition.blocks_new_submission()
        }) && let Ok((settled, ev)) = settle_standing_policy_request(
            &current,
            request_id,
            StandingPolicySettlementOutcomeV1::RejectedNoEffect {
                reason: format!("cognition_commit_aborted:{reason}"),
            },
            self.state.time,
            self.next_event_id,
        ) {
            Self::insert_policy_and_event_in_ledger(&mut ledger, settled, ev)?;
            self.cognition["agent_delegation"] =
                serde_json::to_value(&ledger).map_err(WorldError::from)?;
        }
        Ok(())
    }

    /// Evaluates standing policy escalation on delegation decision denial (such as
    /// `budget_exhausted`, `grant_or_quote_expired`, or `grant_revision_stale`) so
    /// zero-debit `StandingPolicyEscalated` transitions are persisted (`DES-WR-IA-013`).
    pub(in crate::world) fn escalate_standing_policy_on_delegation_denial(
        &mut self,
        decision: &AgentDelegationDecisionV1,
        action: &Action,
    ) -> Result<(), WorldError> {
        let mut ledger = self.delegation_ledger()?;
        let effective_policy_id = match &decision.context.policy_id {
            Some(pid) => Some(pid.clone()),
            None => self.resolve_effective_policy_id_for_action(
                &ledger,
                &decision.agent_id,
                action,
                &decision.context,
            )?,
        };
        let Some(policy_id) = effective_policy_id else {
            return Ok(());
        };
        // Never allow a forged/mismatched decision quote to trigger a false budget escalation.
        let Ok(authoritative_quote) = self.native_delegation_quote(action) else {
            return Ok(());
        };
        if decision.grant_id.is_some() && decision.quoted_units != authoritative_quote {
            return Ok(());
        }
        let mut probe = decision.clone();
        probe.quoted_units = authoritative_quote;
        probe.context.policy_id = Some(policy_id);
        if let Some(StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
            updated_policy: Some(updated),
            lifecycle_event,
            ..
        }) = self.evaluate_policy_for_decision_in_ledger(&ledger, &probe, action, false)?
        {
            Self::insert_policy_and_event_in_ledger(&mut ledger, *updated, lifecycle_event)?;
            self.save_and_persist_delegation_ledger(&ledger)?;
        }
        Ok(())
    }

    /// If a prepared cognition commit fails at `finalize_cognition_commit`,
    /// release any `Pending` standing-policy reservation and persist any live
    /// guardrail escalation/completion transition with zero resource/grant debit.
    pub(in crate::world) fn persist_standing_policy_commit_denial(
        &mut self,
        request_id: &str,
    ) -> Result<(), WorldError> {
        let mut ledger = self.delegation_ledger()?;
        let Some(decision) = ledger.decisions.get(request_id).cloned() else {
            return Ok(());
        };
        if decision.context.policy_id.is_none() {
            return Ok(());
        }
        let action_opt = self
            .cognition
            .get("commit_records")
            .and_then(Value::as_array)
            .and_then(|records| {
                records.iter().find(|r| {
                    r.get("decision_request_id").and_then(Value::as_str) == Some(request_id)
                })
            })
            .and_then(|r| r.get("commit_id"))
            .and_then(Value::as_str)
            .and_then(|cid| self.cognition.get("staged_actions")?.get(cid))
            .and_then(|val| serde_json::from_value::<Action>(val.clone()).ok());

        if let Some(action) = &action_opt
            && let Ok(Some(StandingPolicyAdmissionOutcomeV1::BlockedZeroDebit {
                updated_policy: Some(mut updated),
                lifecycle_event,
                ..
            })) = self.evaluate_policy_for_decision_in_ledger(&ledger, &decision, action, true)
        {
            if let Some(req) = updated.last_submitted_request.as_mut()
                && req.request_id == request_id
            {
                req.disposition = StandingPolicyRequestDispositionV1::RejectedNoEffect {
                    reason: "commit_guardrail_denied".to_string(),
                };
            }
            Self::insert_policy_and_event_in_ledger(&mut ledger, *updated, lifecycle_event)?;
            self.save_and_persist_delegation_ledger(&ledger)?;
            return Ok(());
        }

        // Otherwise release any Pending reservation on the policy as RejectedNoEffect.
        if let Some(policy_id) = &decision.context.policy_id
            && let Some(owner) = self.current_agent_owner(&decision.agent_id)
        {
            let world_id = self.effective_standing_policy_world_id();
            let key = StandingPolicyKeyV1::new(
                &world_id,
                &owner.player_id,
                &decision.agent_id,
                policy_id,
            );
            if let Ok(canonical_key) = key.canonical_storage_key()
                && let Some(current) = ledger
                    .controls
                    .get(&state_row_key(&canonical_key))
                    .and_then(|entry| match entry.as_standing_policy()? {
                        StandingPolicyLedgerRecord::StandingPolicyV1 { policy } => {
                            Some((**policy).clone())
                        }
                        _ => None,
                    })
                && let Ok((settled, ev)) = settle_standing_policy_request(
                    &current,
                    request_id,
                    StandingPolicySettlementOutcomeV1::RejectedNoEffect {
                        reason: "commit_aborted_zero_debit".to_string(),
                    },
                    self.state.time,
                    self.next_event_id,
                )
            {
                Self::insert_policy_and_event_in_ledger(&mut ledger, settled, ev)?;
                self.save_and_persist_delegation_ledger(&ledger)?;
            }
        }
        Ok(())
    }

    /// Settles `in_flight_reserved_progress -> settled_progress` (or `RejectedNoEffect`)
    /// atomically inside `finish_agent_causal_commit`.
    pub(in crate::world) fn settle_standing_policy_in_causal_commit(
        &self,
        ledger: &mut Ledger,
        decision: Option<&AgentDelegationDecisionV1>,
        receipt_id: &str,
        applied: bool,
        rejection_reason: Option<&str>,
        events: &[WorldEvent],
    ) -> Result<(), WorldError> {
        let Some(decision) = decision else {
            return Ok(());
        };
        let Some(policy_id) = &decision.context.policy_id else {
            return Ok(());
        };
        let Some(owner) = self.current_agent_owner(&decision.agent_id) else {
            return Ok(());
        };
        let world_id = self.effective_standing_policy_world_id();
        let key =
            StandingPolicyKeyV1::new(&world_id, &owner.player_id, &decision.agent_id, policy_id);
        let Ok(canonical_key) = key.canonical_storage_key() else {
            return Ok(());
        };
        let Some(current) = ledger
            .controls
            .get(&state_row_key(&canonical_key))
            .and_then(|entry| match entry.as_standing_policy()? {
                StandingPolicyLedgerRecord::StandingPolicyV1 { policy } => Some((**policy).clone()),
                _ => None,
            })
        else {
            return Ok(());
        };
        let Some(last_req) = &current.last_submitted_request else {
            return Ok(());
        };
        if last_req.request_id != decision.decision_request_id {
            return Ok(());
        }

        let event_seq = events
            .iter()
            .map(|e| e.id)
            .max()
            .unwrap_or(self.next_event_id);
        let settled_delta = if applied {
            if current.stop_condition.kind == StandingPolicyStopKindV1::CompletedCycles {
                1
            } else {
                let mut actual_units = 0_u64;
                let target_mat = current.stop_condition.target_material_kind.as_deref();
                for ev in events {
                    if let WorldEventBody::Domain(domain) = &ev.body {
                        match domain {
                            DomainEvent::RecipeStarted { produce, .. } => {
                                actual_units = actual_units
                                    .saturating_add(recipe_output_units(produce, target_mat));
                            }
                            DomainEvent::MaterialTransferred { kind, amount, .. } => {
                                if target_mat.is_none_or(|expected| expected == kind) && *amount > 0
                                {
                                    actual_units = actual_units
                                        .saturating_add(u64::try_from(*amount).unwrap_or(0));
                                }
                            }
                            DomainEvent::MaterialTransitStarted {
                                kind,
                                amount,
                                loss_bps,
                                ..
                            } => {
                                if target_mat.is_none_or(|expected| expected == kind) && *amount > 0
                                {
                                    let loss = (i128::from(*amount)
                                        * i128::from((*loss_bps).clamp(0, 10_000)))
                                        / 10_000;
                                    let net = u64::try_from((i128::from(*amount) - loss).max(0))
                                        .unwrap_or(0);
                                    actual_units = actual_units.saturating_add(net);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                if actual_units > 0 {
                    actual_units
                } else {
                    last_req.planned_delta
                }
            }
        } else {
            0
        };

        let settlement = if applied {
            StandingPolicySettlementOutcomeV1::Applied {
                receipt_id: receipt_id.to_string(),
                settled_delta,
            }
        } else {
            StandingPolicySettlementOutcomeV1::RejectedNoEffect {
                reason: rejection_reason
                    .unwrap_or("domain_action_not_applied")
                    .to_string(),
            }
        };
        if let Ok((updated, emitted)) = settle_standing_policy_request(
            &current,
            &decision.decision_request_id,
            settlement,
            self.state.time,
            event_seq,
        ) {
            Self::insert_policy_and_event_in_ledger(ledger, updated, emitted)?;
        }
        Ok(())
    }
}
