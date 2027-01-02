use super::control_plane::{
    ensure_agent_player_access_runtime, map_auth_verify_error_code, normalize_optional_public_key,
};
use super::*;
use oasis7_agent_api::world_quote::{
    BatchPreset, FactoryDurabilityTier, builtin_or_progression_recipe_plan,
    factory_durability_exhausted_note,
};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(in crate::viewer::runtime_live) struct ScheduleRecipeBatchPresetView {
    pub preset: BatchPreset,
    pub action_id: Option<String>,
    pub batches: u32,
    pub effective_duration_ticks: u32,
    pub finished_product_id: String,
    pub finished_product_units: i64,
    pub base_electricity_cost: i64,
    pub durability_power_surcharge: i64,
    pub electricity_cost: i64,
    pub electricity_after: Option<i64>,
    pub can_afford_next_factory_build: bool,
    pub can_afford_build_and_transfer: bool,
    pub feasible: bool,
    pub blocked_reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(in crate::viewer::runtime_live) struct ScheduleRecipeLiquidityQuoteView {
    #[serde(flatten)]
    pub base: ScheduleRecipeQuotePreflight,
    pub throughput_quantum_k: Option<u32>,
    pub durability_ppm: i64,
    pub durability_tier: FactoryDurabilityTier,
    pub base_electricity_cost: i64,
    pub durability_power_surcharge: i64,
    pub unlocked_concurrent_job_slots: u16,
    pub effective_concurrent_job_slots: u16,
    pub batch_presets: Vec<ScheduleRecipeBatchPresetView>,
}
use crate::viewer::{
    GameplayActionError, ScheduleRecipeQuotePreflight, ScheduleRecipeQuoteRequest,
    VerifiedPlayerAuth, verify_schedule_recipe_quote_auth_proof,
};
use oasis7_agent_api::world_action::ResourceKind;
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "production_quote_tests.rs"]
mod production_quote_tests;

fn runtime_schedule_quote(
    state: &crate::runtime::WorldState,
    config: &WorldConfig,
    agent_id: &str,
    factory_id: &str,
    recipe_id: &str,
    batches: i64,
) -> Result<oasis7_simulator::ScheduleQuote, SimulatorRejectReason> {
    // Mapping replaces seed factories by their embedded IDs in map iteration
    // order. The last matching row wins even for a noncanonical map key.
    // Its location follows the builder, so seed position cannot split the two.
    let factory = state
        .factories
        .values()
        .rev()
        .find(|factory| factory.factory_id == factory_id)
        .map(|factory| {
            (
                factory.builder_agent_id.as_str(),
                factory.spec.factory_id.as_str(),
            )
        });
    let power = super::power_projection::runtime_agent_power(state, agent_id);
    let agent = state
        .agents
        .get(agent_id)
        .map(|cell| (&cell.state.resources, &power));
    config
        .clone()
        .sanitized()
        .quote_builder_recipe(agent_id, agent, factory_id, factory, recipe_id, batches)
}

impl ViewerRuntimeLiveServer {
    /// Computes the canonical ScheduleRecipe quote for the authenticated player's bound Agent.
    /// This is a read-only mapping: it neither consumes the auth proof nor schedules production.
    pub(super) fn handle_schedule_recipe_quote(
        &mut self,
        request: ScheduleRecipeQuoteRequest,
    ) -> Result<ScheduleRecipeQuotePreflight, GameplayActionError> {
        let verified = self.verify_schedule_recipe_quote_auth(&request)?;
        self.session_policy
            .validate_known_session_key(verified.player_id.as_str(), verified.public_key.as_str())
            .map_err(|message| GameplayActionError {
                code: map_session_policy_error_code(message.as_str()).to_string(),
                message,
                action_id: Some("quote_schedule_recipe".to_string()),
                target_agent_id: None,
            })?;
        let agent_id = self
            .llm_sidecar
            .bound_agent_for_player(verified.player_id.as_str())
            .ok_or_else(|| GameplayActionError {
                code: "player_agent_binding_required".to_string(),
                message: "quote_schedule_recipe requires a bound player Agent session".to_string(),
                action_id: Some("quote_schedule_recipe".to_string()),
                target_agent_id: None,
            })?;
        let public_key = normalize_optional_public_key(request.public_key.as_deref());
        ensure_agent_player_access_runtime(
            self.world.read_world(),
            &self.llm_sidecar,
            agent_id,
            verified.player_id.as_str(),
            public_key.as_deref(),
        )
        .map_err(|err| GameplayActionError {
            code: err.code,
            message: err.message,
            action_id: Some("quote_schedule_recipe".to_string()),
            target_agent_id: err.agent_id,
        })?;

        // Factory electricity is held by its canonical builder.  Keep the
        // quote's requester/owner boundary explicit here instead of allowing
        // the simulator snapshot or the world pool to select a payer.
        let (factory_builder_agent_id, factory_durability_ppm) = self
            .world
            .state()
            .factories
            .get(request.factory_id.as_str())
            .ok_or_else(|| GameplayActionError {
                code: "schedule_recipe_quote_rejected".to_string(),
                message: format!(
                    "quote_schedule_recipe rejected: factory not found: {}",
                    request.factory_id
                ),
                action_id: Some("quote_schedule_recipe".to_string()),
                target_agent_id: Some(agent_id.to_string()),
            })
            .map(|factory| (factory.builder_agent_id.clone(), factory.durability_ppm))?;
        if factory_builder_agent_id != agent_id {
            return Err(GameplayActionError {
                code: "schedule_recipe_quote_rejected".to_string(),
                message: format!(
                    "quote_schedule_recipe rejected: factory owner mismatch: {}",
                    request.factory_id
                ),
                action_id: Some("quote_schedule_recipe".to_string()),
                target_agent_id: Some(agent_id.to_string()),
            });
        }
        if factory_durability_ppm <= 0 {
            return Err(GameplayActionError {
                code: "schedule_recipe_quote_rejected".to_string(),
                message: format!(
                    "quote_schedule_recipe rejected: {}",
                    factory_durability_exhausted_note(request.factory_id.as_str())
                ),
                action_id: Some("quote_schedule_recipe".to_string()),
                target_agent_id: Some(agent_id.to_string()),
            });
        }

        let quote = runtime_schedule_quote(
            self.world.state(),
            &self.snapshot_config,
            agent_id,
            &request.factory_id,
            &request.recipe_id,
            request.batches,
        )
        .map_err(|reason| GameplayActionError {
            code: "schedule_recipe_quote_rejected".to_string(),
            message: format!("quote_schedule_recipe rejected: {reason:?}"),
            action_id: Some("quote_schedule_recipe".to_string()),
            target_agent_id: Some(agent_id.to_string()),
        })?;
        let batches_u32 = u32::try_from(request.batches).map_err(|_| GameplayActionError {
            code: "schedule_recipe_quote_rejected".to_string(),
            message: "quote_schedule_recipe batches exceed supported range".to_string(),
            action_id: Some("quote_schedule_recipe".to_string()),
            target_agent_id: Some(agent_id.to_string()),
        })?;
        let Some(canonical_plan) = crate::runtime::build_world_paced_builtin_recipe_plan(
            self.world.state(),
            &request.factory_id,
            &request.recipe_id,
            batches_u32,
        )
        .or_else(|| {
            let act = crate::viewer::gameplay_actions::runtime_schedule_recipe_action(
                agent_id,
                &request.factory_id,
                &request.recipe_id,
                batches_u32,
            )?;
            match act {
                crate::runtime::Action::ScheduleRecipe { plan, .. } => Some(plan),
                _ => None,
            }
        }) else {
            return Err(GameplayActionError {
                code: "schedule_recipe_quote_rejected".to_string(),
                message: format!(
                    "quote_schedule_recipe has no canonical runtime plan for recipe `{}`",
                    request.recipe_id
                ),
                action_id: Some("quote_schedule_recipe".to_string()),
                target_agent_id: Some(agent_id.to_string()),
            });
        };
        if canonical_plan.power_required < 0 {
            return Err(GameplayActionError {
                code: "schedule_recipe_quote_rejected".to_string(),
                message: "quote_schedule_recipe canonical runtime plan has negative power cost"
                    .to_string(),
                action_id: Some("quote_schedule_recipe".to_string()),
                target_agent_id: Some(agent_id.to_string()),
            });
        }
        let available_electricity = self
            .world
            .state()
            .agents
            .get(factory_builder_agent_id.as_str())
            .ok_or_else(|| GameplayActionError {
                code: "schedule_recipe_quote_rejected".to_string(),
                message: format!(
                    "quote_schedule_recipe rejected: factory builder agent is missing: {}",
                    factory_builder_agent_id
                ),
                action_id: Some("quote_schedule_recipe".to_string()),
                target_agent_id: Some(agent_id.to_string()),
            })?
            .state
            .resources
            .get(ResourceKind::Electricity);
        if available_electricity < canonical_plan.power_required {
            return Err(GameplayActionError {
                code: "schedule_recipe_quote_rejected".to_string(),
                message: format!(
                    "quote_schedule_recipe canonical runtime plan requires {} electricity, available {}",
                    canonical_plan.power_required, available_electricity
                ),
                action_id: Some("quote_schedule_recipe".to_string()),
                target_agent_id: Some(agent_id.to_string()),
            });
        }
        let Some(primary_output) = canonical_plan.produce.iter().find(|stack| stack.amount > 0)
        else {
            return Err(GameplayActionError {
                code: "schedule_recipe_quote_rejected".to_string(),
                message: "quote_schedule_recipe canonical runtime plan has no primary output"
                    .to_string(),
                action_id: Some("quote_schedule_recipe".to_string()),
                target_agent_id: Some(agent_id.to_string()),
            });
        };
        let readiness = self
            .world
            .read_world()
            .quote_recipe_execution_readiness(
                request.factory_id.as_str(),
                request.recipe_id.as_str(),
                &canonical_plan,
            )
            .map_err(|message| GameplayActionError {
                code: "schedule_recipe_quote_rejected".to_string(),
                message,
                action_id: Some("quote_schedule_recipe".to_string()),
                target_agent_id: Some(agent_id.to_string()),
            })?;
        let local_shortage_delay_ticks = readiness.local_shortage_delay_ticks;
        let shortage_reason = readiness.shortage_reason;
        Ok(ScheduleRecipeQuotePreflight {
            owner_agent_id: agent_id.to_string(),
            factory_id: quote.factory_id,
            recipe_id: quote.recipe_id,
            batches: quote.batches,
            // The runtime action plan is the duration authority.  In particular,
            // batches scale resource/material quantities, while the built-in
            // plan's one-tick duration is the execution base duration.
            base_duration_ticks: i64::from(canonical_plan.duration_ticks.max(1)),
            electricity_cost: canonical_plan.power_required,
            electricity_after: available_electricity.saturating_sub(canonical_plan.power_required),
            // Runtime execution has no generic hardware/data accounting for this action;
            // material-ledger inputs and primary output below are the authoritative fields.
            hardware_cost: 0,
            data_output: 0,
            finished_product_id: primary_output.kind.clone(),
            finished_product_units: primary_output.amount,
            local_shortage_delay_ticks,
            shortage_reason,
            recommended_pre_step: quote.recommended_pre_step,
            runway_before_ticks: quote.runway_before_ticks,
            runway_after_ticks: quote.runway_after_ticks,
            downtime_threshold_ppm: quote.downtime_threshold_ppm,
            continue_production_risk: quote.continue_production_risk,
            maintenance_pressure_delta: quote.maintenance_pressure_delta,
            recommended_maintenance_action: quote.recommended_maintenance_action,
        })
    }

    pub(in crate::viewer::runtime_live) fn handle_schedule_recipe_liquidity_quote(
        &mut self,
        request: ScheduleRecipeQuoteRequest,
    ) -> Result<ScheduleRecipeLiquidityQuoteView, GameplayActionError> {
        let base = self.handle_schedule_recipe_quote(request)?;
        let batches_u32 = u32::try_from(base.batches).unwrap_or(1);
        let base_electricity_cost =
            builtin_or_progression_recipe_plan(base.recipe_id.as_str(), batches_u32)
                .map_or(base.electricity_cost, |plan| plan.power_required);
        let durability_power_surcharge =
            base.electricity_cost.saturating_sub(base_electricity_cost);
        let st = self.world.state();
        let (fid, rid) = (base.factory_id.as_str(), base.recipe_id.as_str());
        let step = crate::runtime::evaluate_world_factory_durability_for_recipe(
            st,
            fid,
            rid,
            base_electricity_cost,
        );
        let pacing = crate::runtime::resolve_world_recipe_pacing_params(st, fid, rid);
        let presets = self
            .world
            .read_world()
            .optional_recipe_liquidity_quote(&base.owner_agent_id, fid, rid)
            .map_err(|_| GameplayActionError {
                code: "recipe_quote_decision_unavailable".into(),
                message: "Recipe affordability is unavailable".into(),
                action_id: Some("quote_schedule_recipe".into()),
                target_agent_id: Some(base.owner_agent_id.clone()),
            })?;
        let (throughput_quantum_k, batch_presets) = match presets {
            Some(liquidity) => (
                Some(liquidity.throughput_quantum_k),
                liquidity
                    .presets
                    .into_iter()
                    .map(|opt| {
                        let (finished_product_id, finished_product_units) =
                            builtin_or_progression_recipe_plan(base.recipe_id.as_str(), opt.batches)
                                .and_then(|p| p.produce.into_iter().find(|s| s.amount > 0))
                                .map_or_else(
                                    || (base.finished_product_id.clone(), 0),
                                    |s| (s.kind, s.amount),
                                );
                        ScheduleRecipeBatchPresetView {
                            preset: opt.preset,
                            action_id: crate::viewer::gameplay_actions::schedule_recipe_preset_gameplay_action_id(
                                base.factory_id.as_str(),
                                base.recipe_id.as_str(),
                                opt.preset,
                            ),
                            batches: opt.batches,
                            effective_duration_ticks: opt.effective_duration_ticks,
                            finished_product_id,
                            finished_product_units,
                        base_electricity_cost: opt.base_electricity_cost,
                        durability_power_surcharge: opt.durability_power_surcharge,
                        electricity_cost: opt.total_electricity_cost,
                        electricity_after: opt.electricity_after,
                        can_afford_next_factory_build: opt
                            .downstream_affordability
                            .can_afford_next_factory_build,
                        can_afford_build_and_transfer: opt
                            .downstream_affordability
                            .can_afford_build_and_transfer,
                            feasible: opt.rejection.is_none(),
                            blocked_reason: opt.rejection.map(|reason| format!("{reason:?}")),
                        }
                    })
                    .collect(),
            ),
            None => (pacing.throughput_quantum_k, Vec::new()),
        };
        let (durability_ppm, durability_tier, unlocked_slots, effective_slots) = match step {
            Some(summary) => (
                summary.durability_ppm,
                summary.tier,
                summary.unlocked_concurrent_job_slots,
                summary.effective_concurrent_job_slots,
            ),
            None => (
                pacing.durability_ppm,
                FactoryDurabilityTier::classify(pacing.durability_ppm),
                1,
                1,
            ),
        };
        Ok(ScheduleRecipeLiquidityQuoteView {
            base,
            throughput_quantum_k,
            durability_ppm,
            durability_tier,
            base_electricity_cost,
            durability_power_surcharge,
            unlocked_concurrent_job_slots: unlocked_slots,
            effective_concurrent_job_slots: effective_slots,
            batch_presets,
        })
    }

    pub(in crate::viewer::runtime_live) fn dispatch_schedule_recipe_quote(
        &mut self,
        request: ScheduleRecipeQuoteRequest,
        writer: &mut dyn Write,
    ) -> Result<(), ViewerRuntimeLiveServerError> {
        match self.handle_schedule_recipe_liquidity_quote(request) {
            Ok(quote) => {
                serde_json::to_writer(
                    &mut *writer,
                    &serde_json::json!({
                        "type": "schedule_recipe_quote_preflight",
                        "quote": quote,
                    }),
                )
                .map_err(|err| ViewerRuntimeLiveServerError::Serde(err.to_string()))?;
                writer.write_all(
                    b"
",
                )?;
                writer.flush()?;
                Ok(())
            }
            Err(error) => send_response(writer, &ViewerResponse::GameplayActionError { error }),
        }
    }

    fn verify_schedule_recipe_quote_auth(
        &self,
        request: &ScheduleRecipeQuoteRequest,
    ) -> Result<VerifiedPlayerAuth, GameplayActionError> {
        let auth = request.auth.as_ref().ok_or_else(|| GameplayActionError {
            code: "auth_proof_required".to_string(),
            message: "quote_schedule_recipe requires auth proof".to_string(),
            action_id: Some("quote_schedule_recipe".to_string()),
            target_agent_id: None,
        })?;
        verify_schedule_recipe_quote_auth_proof(request, auth).map_err(|message| {
            GameplayActionError {
                code: map_auth_verify_error_code(message.as_str()).to_string(),
                message,
                action_id: Some("quote_schedule_recipe".to_string()),
                target_agent_id: None,
            }
        })
    }
}
