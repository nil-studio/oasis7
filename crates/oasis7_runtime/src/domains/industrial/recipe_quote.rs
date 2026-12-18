//! Conditional native production preview; never applies events or reserves assets.
use super::*;
use crate::{
    Action, AgentDecisionCausalContextV1, DomainEvent, RejectReason, WorldEventBody,
    builtin_or_progression_recipe_plan,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_quote::{
    BuiltinRecipePacingParams, FACTORY_DURABILITY_MAX_PPM, FACTORY_DURABILITY_NORMAL_FLOOR_PPM,
    RecipeBatchPresetSpec, builtin_or_progression_paced_recipe_plan,
    canonical_recipe_preset_batches, effective_batch_duration_ticks,
    evaluate_factory_durability_step, progression_mining_recipe_batch_preset_counts,
    resolve_recipe_batch_preset_specs,
};

pub use oasis7_agent_api::world_quote::{
    BatchPreset, BuiltinRecipeDownstreamAffordability, BuiltinRecipePresetOptionQuote,
    BuiltinRecipeStartPreview, FactoryDurabilityStepEvaluation, FactoryDurabilityTier,
    NativeBuiltinRecipeLiquidityQuote, NativeBuiltinRecipeQuote,
};
pub use oasis7_world_state::state::industry_transition::batch_durability::{
    build_world_paced_builtin_recipe_plan, build_world_preset_builtin_recipe_plan,
    evaluate_world_downstream_affordability, evaluate_world_factory_durability_for_recipe,
    resolve_world_liquidity_preset_pacing_params, resolve_world_recipe_pacing_params,
};

type ExtractedRecipePreview = (
    Option<RejectReason>,
    Option<BuiltinRecipeStartPreview>,
    Option<i64>,
);

impl World {
    /// Legacy v1 quote endpoint consumed by `TaskRecipeQuoteV1::validate_against` and
    /// `ResourceBasisFactV1::verify`, guaranteed to satisfy `validate_selection`.
    pub fn builtin_recipe_quote(
        &self,
        agent: &str,
        factory: &str,
        recipe: &str,
        batches: u32,
    ) -> Result<NativeBuiltinRecipeQuote, WorldError> {
        let invalid = |reason: &str| WorldError::DistributedValidationFailed {
            reason: reason.into(),
        };
        let plan = builtin_or_progression_recipe_plan(recipe, batches)
            .ok_or_else(|| invalid("unsupported builtin recipe selection"))?;
        let pacing = resolve_world_recipe_pacing_params(&self.state, factory, recipe);
        let action = Action::ScheduleRecipe {
            requester_agent_id: agent.into(),
            factory_id: factory.into(),
            recipe_id: recipe.into(),
            plan: plan.clone(),
            logistics_route_ids: vec![],
            logistics_path_ids: vec![],
        };
        let mut preview_world = self.clone();
        if pacing.durability_ppm < FACTORY_DURABILITY_NORMAL_FLOOR_PPM
            && let Some(row) = preview_world.state.factories.get_mut(factory)
        {
            row.durability_ppm = FACTORY_DURABILITY_MAX_PPM;
        }
        let request_id = "builtin-recipe-read-only-preview";
        preview_world.bind_agent_causal_decision_preview(
            request_id,
            agent,
            &action,
            AgentDecisionCausalContextV1::default(),
        )?;
        preview_world.prepare_agent_delegation_commit(request_id, &action)?;
        let mut authorization = preview_world
            .bound_agent_delegation_authorization(request_id, &action)?
            .ok_or_else(|| invalid("native recipe grant required"))?;
        authorization.cost_units =
            u64::try_from(plan.power_required).map_err(|_| invalid("invalid canonical power"))?;
        let electricity_before = self
            .state
            .agents
            .get(agent)
            .ok_or_else(|| invalid("recipe agent unavailable"))?
            .state
            .resources
            .get(ResourceKind::Electricity);
        let (mut rejection, mut preview, mut electricity_after) =
            self.preview_recipe_domain_only(agent, factory, recipe, &plan, electricity_before)?;
        if let Some(ref started) = preview
            && started.power_required != plan.power_required
        {
            rejection = Some(RejectReason::RuleDenied {
                notes: vec![format!(
                    "FactoryDurabilitySurchargeRequired: factory_id={factory} durability_ppm={} requires power_required={} (v1 unpaced quote base={}); maintain factory to >= 500000 ppm or use paced liquidity quote",
                    pacing.durability_ppm, started.power_required, plan.power_required
                )],
            });
            preview = None;
            electricity_after = None;
        }
        let output = NativeBuiltinRecipeQuote {
            action,
            quoted_at_tick: self.state.time,
            authorization,
            electricity_before,
            electricity_after,
            rejection,
            preview,
        };
        self.validate_spatially_scaled_recipe_quote(
            &output, agent, factory, recipe, batches, &plan, None,
        )
        .map_err(|_| invalid("native recipe quote inconsistent"))?;
        Ok(output)
    }

    // dark: #9836
    /// Quotes `(agent, factory, recipe, batches)` freezing active `throughput_quantum_k`
    /// duration and degraded `durability_ppm` power surcharge into `NativeBuiltinRecipeQuote`.
    pub fn builtin_paced_recipe_quote(
        &self,
        agent: &str,
        factory: &str,
        recipe: &str,
        batches: u32,
    ) -> Result<NativeBuiltinRecipeQuote, WorldError> {
        let pacing = resolve_world_recipe_pacing_params(&self.state, factory, recipe);
        self.builtin_recipe_quote_with_pacing(agent, factory, recipe, batches, pacing)
    }

    // dark: #9836
    /// Quotes one canonical [`BatchPreset`] (`Small | Balanced | FullLoad`) using the
    /// `D = ceil(b / K)` batch duration ladder and current `durability_ppm` step.
    pub fn builtin_recipe_quote_for_preset(
        &self,
        agent: &str,
        factory: &str,
        recipe: &str,
        preset: BatchPreset,
    ) -> Result<NativeBuiltinRecipeQuote, WorldError> {
        let invalid = |reason: &str| WorldError::DistributedValidationFailed {
            reason: reason.into(),
        };
        let batches = canonical_recipe_preset_batches(recipe, preset)
            .or_else(|| {
                let counts = progression_mining_recipe_batch_preset_counts(recipe)?;
                Some(match preset {
                    BatchPreset::Small => counts[0],
                    BatchPreset::Balanced => counts[1],
                    BatchPreset::FullLoad => counts[2],
                })
            })
            .ok_or_else(|| invalid("unsupported builtin recipe selection"))?;
        let pacing = resolve_world_liquidity_preset_pacing_params(&self.state, factory, recipe)
            .ok_or_else(|| invalid("unsupported builtin recipe selection"))?;
        self.builtin_recipe_quote_with_pacing(agent, factory, recipe, batches, pacing)
    }

    // dark: #9836
    /// Evaluates all three canonical liquidity presets (`Small`, `Balanced`, `FullLoad`)
    /// on the same immutable world snapshot without mutating state or spending authority.
    pub fn builtin_recipe_liquidity_quote(
        &self,
        agent: &str,
        factory: &str,
        recipe: &str,
    ) -> Result<NativeBuiltinRecipeLiquidityQuote, WorldError> {
        let invalid = |reason: &str| WorldError::DistributedValidationFailed {
            reason: reason.into(),
        };
        let electricity_before = self
            .state
            .agents
            .get(agent)
            .ok_or_else(|| invalid("recipe agent unavailable"))?
            .state
            .resources
            .get(ResourceKind::Electricity);
        let pacing = resolve_world_liquidity_preset_pacing_params(&self.state, factory, recipe)
            .ok_or_else(|| invalid("unsupported builtin recipe selection"))?;
        let throughput_quantum_k = pacing
            .throughput_quantum_k
            .ok_or_else(|| invalid("missing throughput quantum"))?;
        let specs = resolve_recipe_batch_preset_specs(recipe, Some(throughput_quantum_k))
            .or_else(|| {
                let counts = progression_mining_recipe_batch_preset_counts(recipe)?;
                Some([
                    RecipeBatchPresetSpec {
                        preset: BatchPreset::Small,
                        batches: counts[0],
                        throughput_quantum_k,
                        effective_duration_ticks: effective_batch_duration_ticks(
                            counts[0],
                            throughput_quantum_k,
                        )?,
                    },
                    RecipeBatchPresetSpec {
                        preset: BatchPreset::Balanced,
                        batches: counts[1],
                        throughput_quantum_k,
                        effective_duration_ticks: effective_batch_duration_ticks(
                            counts[1],
                            throughput_quantum_k,
                        )?,
                    },
                    RecipeBatchPresetSpec {
                        preset: BatchPreset::FullLoad,
                        batches: counts[2],
                        throughput_quantum_k,
                        effective_duration_ticks: effective_batch_duration_ticks(
                            counts[2],
                            throughput_quantum_k,
                        )?,
                    },
                ])
            })
            .ok_or_else(|| invalid("unsupported builtin recipe selection"))?;
        let unlocked_slots = self.state.effective_factory_concurrent_job_slots(factory);
        let step_summary = evaluate_factory_durability_step(
            pacing.durability_ppm,
            unlocked_slots,
            0,
            pacing.degraded_power_surcharge_bps,
        )
        .ok_or_else(|| invalid("invalid factory durability step"))?;
        let has_agent_grants = !self.agent_delegation_authorizations(agent)?.is_empty();

        let evaluate_option = |spec: oasis7_agent_api::world_quote::RecipeBatchPresetSpec|
         -> Result<BuiltinRecipePresetOptionQuote, WorldError> {
            let base_plan = builtin_or_progression_recipe_plan(recipe, spec.batches)
                .ok_or_else(|| invalid("unsupported builtin recipe selection"))?;
            let paced_plan = builtin_or_progression_paced_recipe_plan(recipe, spec.batches, pacing)
                .ok_or_else(|| invalid("unsupported builtin recipe selection"))?;
            let base_electricity_cost = base_plan.power_required;
            let total_electricity_cost = paced_plan.power_required;
            let durability_power_surcharge = total_electricity_cost
                .checked_sub(base_electricity_cost)
                .ok_or_else(|| invalid("invalid durability power surcharge"))?;

            if has_agent_grants {
                match self.builtin_recipe_quote_with_pacing(
                    agent,
                    factory,
                    recipe,
                    spec.batches,
                    pacing,
                ) {
                    Ok(quote) => {
                        let electricity_after = quote.electricity_after;
                        let downstream_affordability =
                            evaluate_world_downstream_affordability(&self.state, electricity_after);
                        Ok(BuiltinRecipePresetOptionQuote {
                            preset: spec.preset,
                            batches: spec.batches,
                            throughput_quantum_k: spec.throughput_quantum_k,
                            effective_duration_ticks: paced_plan.duration_ticks,
                            base_electricity_cost,
                            durability_power_surcharge,
                            total_electricity_cost,
                            electricity_after,
                            downstream_affordability,
                            authorization: Some(quote.authorization.clone()),
                            rejection: quote.rejection.clone(),
                            preview: quote.preview.clone(),
                            quote: Some(quote),
                        })
                    }
                    Err(err) => {
                        let domain_outcome = self.preview_recipe_domain_only(
                            agent,
                            factory,
                            recipe,
                            &paced_plan,
                            electricity_before,
                        )?;
                        let rejection = domain_outcome.0.or_else(|| {
                            Some(RejectReason::RuleDenied {
                                notes: vec![format!("delegation denied: {err:?}")],
                            })
                        });
                        let downstream_affordability =
                            evaluate_world_downstream_affordability(&self.state, None);
                        Ok(BuiltinRecipePresetOptionQuote {
                            preset: spec.preset,
                            batches: spec.batches,
                            throughput_quantum_k: spec.throughput_quantum_k,
                            effective_duration_ticks: paced_plan.duration_ticks,
                            base_electricity_cost,
                            durability_power_surcharge,
                            total_electricity_cost,
                            electricity_after: None,
                            downstream_affordability,
                            authorization: None,
                            rejection,
                            preview: None,
                            quote: None,
                        })
                    }
                }
            } else {
                let (rejection, preview, electricity_after) = self.preview_recipe_domain_only(
                    agent,
                    factory,
                    recipe,
                    &paced_plan,
                    electricity_before,
                )?;
                let downstream_affordability =
                    evaluate_world_downstream_affordability(&self.state, electricity_after);
                Ok(BuiltinRecipePresetOptionQuote {
                    preset: spec.preset,
                    batches: spec.batches,
                    throughput_quantum_k: spec.throughput_quantum_k,
                    effective_duration_ticks: paced_plan.duration_ticks,
                    base_electricity_cost,
                    durability_power_surcharge,
                    total_electricity_cost,
                    electricity_after,
                    downstream_affordability,
                    authorization: None,
                    rejection,
                    preview,
                    quote: None,
                })
            }
        };

        let presets = [
            evaluate_option(specs[0])?,
            evaluate_option(specs[1])?,
            evaluate_option(specs[2])?,
        ];
        Ok(NativeBuiltinRecipeLiquidityQuote {
            requester_agent_id: agent.to_string(),
            factory_id: factory.to_string(),
            recipe_id: recipe.to_string(),
            quoted_at_tick: self.state.time,
            electricity_before,
            throughput_quantum_k,
            durability_ppm: step_summary.durability_ppm,
            durability_tier: step_summary.tier,
            degraded_power_surcharge_bps: pacing.degraded_power_surcharge_bps,
            unlocked_concurrent_job_slots: step_summary.unlocked_concurrent_job_slots,
            effective_concurrent_job_slots: step_summary.effective_concurrent_job_slots,
            presets,
        })
    }

    fn builtin_recipe_quote_with_pacing(
        &self,
        agent: &str,
        factory: &str,
        recipe: &str,
        batches: u32,
        pacing: BuiltinRecipePacingParams,
    ) -> Result<NativeBuiltinRecipeQuote, WorldError> {
        let invalid = |reason: &str| WorldError::DistributedValidationFailed {
            reason: reason.into(),
        };
        let plan = builtin_or_progression_paced_recipe_plan(recipe, batches, pacing)
            .ok_or_else(|| invalid("unsupported builtin recipe selection"))?;
        let action = Action::ScheduleRecipe {
            requester_agent_id: agent.into(),
            factory_id: factory.into(),
            recipe_id: recipe.into(),
            plan: plan.clone(),
            logistics_route_ids: vec![],
            logistics_path_ids: vec![],
        };
        let mut preview_world = self.clone();
        let request_id = "builtin-recipe-read-only-preview";
        preview_world.bind_agent_causal_decision_preview(
            request_id,
            agent,
            &action,
            AgentDecisionCausalContextV1::default(),
        )?;
        preview_world.prepare_agent_delegation_commit(request_id, &action)?;
        let mut authorization = preview_world
            .bound_agent_delegation_authorization(request_id, &action)?
            .ok_or_else(|| invalid("native recipe grant required"))?;
        let body = preview_world.action_to_event(&ActionEnvelope {
            id: 0,
            action: action.clone(),
            governance_authorization: None,
            committed_recipe_origin: None,
        })?;
        authorization.cost_units =
            u64::try_from(plan.power_required).map_err(|_| invalid("invalid canonical power"))?;
        let electricity_before = self
            .state
            .agents
            .get(agent)
            .ok_or_else(|| invalid("recipe agent unavailable"))?
            .state
            .resources
            .get(ResourceKind::Electricity);
        let (rejection, preview, electricity_after) =
            Self::extract_recipe_preview_from_event_body(body, electricity_before)?;
        let output = NativeBuiltinRecipeQuote {
            action,
            quoted_at_tick: self.state.time,
            authorization,
            electricity_before,
            electricity_after,
            rejection,
            preview,
        };
        self.validate_spatially_scaled_recipe_quote(
            &output,
            agent,
            factory,
            recipe,
            batches,
            &plan,
            Some(pacing),
        )
        .map_err(|_| invalid("native recipe quote inconsistent"))?;
        Ok(output)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Quote validator checks canonical action selection alongside site-bound spatial output preview."
    )]
    fn validate_spatially_scaled_recipe_quote(
        &self,
        output: &NativeBuiltinRecipeQuote,
        agent: &str,
        factory: &str,
        recipe: &str,
        batches: u32,
        nominal_plan: &oasis7_wasm_abi::RecipeExecutionPlan,
        pacing: Option<BuiltinRecipePacingParams>,
    ) -> Result<(), String> {
        let mut check_target = None;
        if let Some(ref preview) = output.preview
            && self.state.has_spatial_beacon_registry()
            && let Some(fac) = self.state.factories.get(factory)
        {
            let expected_produce = self.evaluate_site_mining_recipe_output(
                &fac.site_id,
                recipe,
                &nominal_plan.produce,
            );
            if expected_produce != nominal_plan.produce {
                if preview.produce != expected_produce {
                    return Err("spatially scaled recipe preview mismatch".into());
                }
                let mut normalized = output.clone();
                if let Some(ref mut p) = normalized.preview {
                    p.produce = nominal_plan.produce.clone();
                }
                check_target = Some(normalized);
            }
        }
        let target = check_target.as_ref().unwrap_or(output);
        match pacing {
            Some(p) => target.validate_paced_builtin_or_progression_selection(
                agent, factory, recipe, batches, p,
            ),
            None => {
                target.validate_builtin_or_progression_selection(agent, factory, recipe, batches)
            }
        }
    }

    fn preview_recipe_domain_only(
        &self,
        agent: &str,
        factory: &str,
        recipe: &str,
        plan: &oasis7_wasm_abi::RecipeExecutionPlan,
        electricity_before: i64,
    ) -> Result<ExtractedRecipePreview, WorldError> {
        let action = Action::ScheduleRecipe {
            requester_agent_id: agent.into(),
            factory_id: factory.into(),
            recipe_id: recipe.into(),
            plan: plan.clone(),
            logistics_route_ids: vec![],
            logistics_path_ids: vec![],
        };
        let mut domain_world = self.clone();
        if let Some(obj) = domain_world.cognition.as_object_mut() {
            obj.remove("agent_delegation");
            obj.remove("agent_delegation_active_decision");
        }
        let body = domain_world.action_to_event(&ActionEnvelope {
            id: 0,
            action,
            governance_authorization: None,
            committed_recipe_origin: None,
        })?;
        Self::extract_recipe_preview_from_event_body(body, electricity_before)
    }

    fn extract_recipe_preview_from_event_body(
        body: WorldEventBody,
        electricity_before: i64,
    ) -> Result<ExtractedRecipePreview, WorldError> {
        match body {
            WorldEventBody::Domain(DomainEvent::RecipeStarted {
                consume_ledger,
                output_ledger,
                consume,
                produce,
                byproducts,
                power_required,
                duration_ticks,
                ..
            }) => Ok((
                None,
                Some(BuiltinRecipeStartPreview {
                    consume_ledger,
                    output_ledger,
                    consume,
                    produce,
                    byproducts,
                    power_required,
                    duration_ticks,
                }),
                electricity_before.checked_sub(power_required),
            )),
            WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) => {
                Ok((Some(reason), None, None))
            }
            _ => Err(WorldError::DistributedValidationFailed {
                reason: "native recipe preview unavailable".into(),
            }),
        }
    }
}
