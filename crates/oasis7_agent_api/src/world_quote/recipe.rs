use super::*;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltinRecipeStartPreview {
    pub consume_ledger: MaterialLedgerId,
    pub output_ledger: MaterialLedgerId,
    pub consume: Vec<MaterialStack>,
    pub produce: Vec<MaterialStack>,
    pub byproducts: Vec<MaterialStack>,
    pub power_required: i64,
    pub duration_ticks: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeBuiltinRecipeQuote {
    pub action: Action,
    pub quoted_at_tick: u64,
    pub authorization: AgentDelegationAuthorizationV1,
    pub electricity_before: i64,
    pub electricity_after: Option<i64>,
    pub rejection: Option<RejectReason>,
    pub preview: Option<BuiltinRecipeStartPreview>,
}

impl NativeBuiltinRecipeQuote {
    pub fn validate_selection(
        &self,
        agent: &str,
        factory: &str,
        recipe: &str,
        batches: u32,
    ) -> Result<(), String> {
        match self.validate_selection_with_work_v1(
            agent,
            factory,
            recipe,
            batches,
            &mut |_, _, _| Ok::<_, std::convert::Infallible>(()),
        ) {
            Ok(value) => value,
            Err(never) => match never {},
        }
    }
    /// Original quote predicates, with resource observations paid before the
    /// canonical plan, expected action and complete comparison phase.
    pub fn validate_selection_with_work_v1<E>(
        &self,
        agent: &str,
        factory: &str,
        recipe: &str,
        batches: u32,
        work: &mut impl FnMut(u64, usize, usize) -> Result<(), E>,
    ) -> Result<Result<(), String>, E> {
        self.validate_paced_selection_with_work_v1(
            agent,
            factory,
            recipe,
            batches,
            BuiltinRecipePacingParams::default(),
            work,
        )
    }

    pub fn validate_paced_selection(
        &self,
        agent: &str,
        factory: &str,
        recipe: &str,
        batches: u32,
        pacing: BuiltinRecipePacingParams,
    ) -> Result<(), String> {
        match self.validate_paced_selection_with_work_v1(
            agent,
            factory,
            recipe,
            batches,
            pacing,
            &mut |_, _, _| Ok::<_, std::convert::Infallible>(()),
        ) {
            Ok(value) => value,
            Err(never) => match never {},
        }
    }

    /// Exact paced/durability-aware quote predicate verifying frozen plan,
    /// delegation cost units, and post-debit electricity balance.
    pub fn validate_paced_selection_with_work_v1<E>(
        &self,
        agent: &str,
        factory: &str,
        recipe: &str,
        batches: u32,
        pacing: BuiltinRecipePacingParams,
        work: &mut impl FnMut(u64, usize, usize) -> Result<(), E>,
    ) -> Result<Result<(), String>, E> {
        work(1, 0, std::mem::size_of::<String>() + 128)?;
        let Some(plan) =
            super::builtin_paced_recipe_plan_with_work_v1(recipe, batches, pacing, work)?
        else {
            return Ok(Err("unsupported builtin recipe selection".into()));
        };
        self.validate_plan_selection_with_work_v1(agent, factory, recipe, plan, work)
    }

    /// Validates a native recipe quote against either the 11 starter built-in
    /// recipes or the progression mining extraction recipes.
    pub fn validate_builtin_or_progression_selection(
        &self,
        agent: &str,
        factory: &str,
        recipe: &str,
        batches: u32,
    ) -> Result<(), String> {
        self.validate_paced_builtin_or_progression_selection(
            agent,
            factory,
            recipe,
            batches,
            BuiltinRecipePacingParams::default(),
        )
    }

    pub fn validate_paced_builtin_or_progression_selection(
        &self,
        agent: &str,
        factory: &str,
        recipe: &str,
        batches: u32,
        pacing: BuiltinRecipePacingParams,
    ) -> Result<(), String> {
        match self.validate_paced_builtin_or_progression_selection_with_work_v1(
            agent,
            factory,
            recipe,
            batches,
            pacing,
            &mut |_, _, _| Ok::<_, std::convert::Infallible>(()),
        ) {
            Ok(value) => value,
            Err(never) => match never {},
        }
    }

    pub fn validate_paced_builtin_or_progression_selection_with_work_v1<E>(
        &self,
        agent: &str,
        factory: &str,
        recipe: &str,
        batches: u32,
        pacing: BuiltinRecipePacingParams,
        work: &mut impl FnMut(u64, usize, usize) -> Result<(), E>,
    ) -> Result<Result<(), String>, E> {
        work(1, 0, std::mem::size_of::<String>() + 128)?;
        let Some(plan) = super::builtin_or_progression_paced_recipe_plan_with_work_v1(
            recipe, batches, pacing, work,
        )?
        else {
            return Ok(Err("unsupported builtin recipe selection".into()));
        };
        self.validate_plan_selection_with_work_v1(agent, factory, recipe, plan, work)
    }

    /// Validates a native recipe quote produced by world-side pacing
    /// (`World::builtin_paced_recipe_quote`), allowing world-paced `duration_ticks`,
    /// durability power surcharges (`power_required >= base.power_required`), and
    /// bounded spatial mining yield scaling on `preview.produce` (for progression
    /// mining recipes only) while keeping `action.plan` produce/byproducts exact
    /// and all grant, budget, and electricity balance invariants strictly enforced.
    pub fn validate_world_paced_builtin_or_progression_selection(
        &self,
        agent: &str,
        factory: &str,
        recipe: &str,
        batches: u32,
    ) -> Result<(), String> {
        const MAX_SPATIAL_YIELD_BPS: u32 = 15_000;
        fn valid_scaled_produce(actual: &[MaterialStack], base: &[MaterialStack]) -> bool {
            actual.len() == base.len()
                && actual.iter().zip(base.iter()).all(|(a, b)| {
                    a.kind == b.kind
                        && a.amount > 0
                        && a.amount
                            <= crate::spatial_beacon::scale_mining_yield_amount(
                                b.amount,
                                MAX_SPATIAL_YIELD_BPS,
                            )
                })
        }

        let Some(base_plan) = super::builtin_or_progression_recipe_plan(recipe, batches) else {
            return Err("unsupported builtin recipe selection".into());
        };
        let Action::ScheduleRecipe {
            requester_agent_id,
            factory_id,
            recipe_id,
            plan,
            logistics_route_ids,
            logistics_path_ids,
        } = &self.action
        else {
            return Err("native recipe quote selection or authority mismatch".into());
        };
        if requester_agent_id != agent
            || factory_id != factory
            || recipe_id != recipe
            || !logistics_route_ids.is_empty()
            || !logistics_path_ids.is_empty()
            || plan.accepted_batches != batches
            || plan.reject_reason.is_some()
            || plan.consume != base_plan.consume
            || plan.produce != base_plan.produce
            || plan.byproducts != base_plan.byproducts
            || plan.power_required < base_plan.power_required
            || plan.duration_ticks < 1
        {
            return Err("native recipe quote selection or authority mismatch".into());
        }
        let normalized;
        let target = if let Some(preview) = &self.preview {
            if preview.byproducts != base_plan.byproducts {
                return Err("native recipe quote projection mismatch".into());
            }
            if super::is_progression_mining_recipe_id(recipe) {
                if !valid_scaled_produce(&preview.produce, &base_plan.produce) {
                    return Err("native recipe quote projection mismatch".into());
                }
                if preview.produce != plan.produce {
                    let mut cloned = self.clone();
                    if let Some(pv) = cloned.preview.as_mut() {
                        pv.produce = plan.produce.clone();
                    }
                    normalized = cloned;
                    &normalized
                } else {
                    self
                }
            } else if preview.produce != base_plan.produce {
                return Err("native recipe quote projection mismatch".into());
            } else {
                self
            }
        } else {
            self
        };
        match target.validate_plan_selection_with_work_v1(
            agent,
            factory,
            recipe,
            plan.clone(),
            &mut |_, _, _| Ok::<_, std::convert::Infallible>(()),
        ) {
            Ok(value) => value,
            Err(never) => match never {},
        }
    }

    fn validate_plan_selection_with_work_v1<E>(
        &self,
        agent: &str,
        factory: &str,
        recipe: &str,
        plan: crate::RecipeExecutionPlan,
        work: &mut impl FnMut(u64, usize, usize) -> Result<(), E>,
    ) -> Result<Result<(), String>, E> {
        let mut heap = agent
            .len()
            .saturating_add(factory.len())
            .saturating_add(recipe.len());
        let mut visits = 16u64;
        let mut compare_bytes = heap;
        for stacks in [&plan.consume, &plan.produce, &plan.byproducts] {
            heap = heap.saturating_add(
                stacks
                    .len()
                    .saturating_mul(std::mem::size_of::<MaterialStack>()),
            );
            for stack in stacks {
                work(1, stack.kind.len(), 0)?;
                heap = heap.saturating_add(stack.kind.len());
                visits = visits.saturating_add(1);
                compare_bytes = compare_bytes.saturating_add(stack.kind.len());
            }
        }
        heap = heap.saturating_add(plan.reject_reason.as_ref().map_or(0, String::len));
        if let Action::ScheduleRecipe {
            requester_agent_id,
            factory_id,
            recipe_id,
            plan,
            logistics_route_ids,
            logistics_path_ids,
        } = &self.action
        {
            compare_bytes = compare_bytes
                .saturating_add(requester_agent_id.len())
                .saturating_add(factory_id.len())
                .saturating_add(recipe_id.len());
            for stack in plan
                .consume
                .iter()
                .chain(&plan.produce)
                .chain(&plan.byproducts)
            {
                work(1, stack.kind.len(), 0)?;
                visits = visits.saturating_add(1);
                compare_bytes = compare_bytes.saturating_add(stack.kind.len());
            }
            for text in logistics_route_ids.iter().chain(logistics_path_ids) {
                work(1, text.len(), 0)?;
                visits = visits.saturating_add(1);
                compare_bytes = compare_bytes.saturating_add(text.len());
            }
        }
        for kind in &self.authorization.grant.action_kinds {
            work(1, kind.len(), 0)?;
            visits = visits.saturating_add(1);
            compare_bytes = compare_bytes.saturating_add(kind.len());
        }
        if let Some(preview) = &self.preview {
            for stack in preview.produce.iter().chain(&preview.byproducts) {
                work(1, stack.kind.len(), 0)?;
                visits = visits.saturating_add(1);
                compare_bytes = compare_bytes.saturating_add(stack.kind.len());
            }
        }
        compare_bytes = compare_bytes
            .saturating_add(self.authorization.grant.agent_id.len())
            .saturating_add(self.authorization.grant.object_id.len());
        work(visits, compare_bytes, heap)?;
        let result = (|| -> Result<(), String> {
            let expected = Action::ScheduleRecipe {
                requester_agent_id: agent.into(),
                factory_id: factory.into(),
                recipe_id: recipe.into(),
                plan: plan.clone(),
                logistics_route_ids: vec![],
                logistics_path_ids: vec![],
            };
            let a = &self.authorization;
            if self.action != expected
                || a.grant.agent_id != agent
                || a.grant.object_id != factory
                || !a.grant.action_kinds.iter().any(|k| k == "ScheduleRecipe")
                || a.grant.revoked
                || self.quoted_at_tick < a.grant.valid_from_tick
                || self.quoted_at_tick > a.grant.valid_until_tick
                || a.cost_units
                    != u64::try_from(plan.power_required).map_err(|_| "invalid canonical power")?
                || a.spent_units.checked_add(a.remaining_units) != Some(a.grant.limit_units)
                || a.remaining_units < a.cost_units
                || self.electricity_before < 0
            {
                return Err("native recipe quote selection or authority mismatch".into());
            }
            match (&self.rejection, &self.preview, self.electricity_after) {
                (None, Some(preview), Some(after))
                    if after >= 0
                        && self.electricity_before.checked_sub(plan.power_required)
                            == Some(after)
                        && preview.produce == plan.produce
                        && preview.byproducts == plan.byproducts
                        && preview.power_required == plan.power_required
                        && preview.duration_ticks >= plan.duration_ticks.max(1) =>
                {
                    Ok(())
                }
                (Some(_), None, None) => Ok(()),
                _ => Err("native recipe quote projection mismatch".into()),
            }
        })();
        work(1, 0, 0)?;
        Ok(result)
    }
}

#[cfg(test)]
mod paid_selection_tests {
    use super::*;
    fn quote() -> NativeBuiltinRecipeQuote {
        let plan = builtin_recipe_plan("recipe.smelter.iron_ingot", 1).unwrap();
        NativeBuiltinRecipeQuote {
            action: Action::ScheduleRecipe {
                requester_agent_id: "a".into(),
                factory_id: "f".into(),
                recipe_id: "recipe.smelter.iron_ingot".into(),
                plan: plan.clone(),
                logistics_route_ids: vec![],
                logistics_path_ids: vec![],
            },
            quoted_at_tick: 5,
            authorization: AgentDelegationAuthorizationV1 {
                grant: AgentDelegationGrantV1 {
                    grant_id: "g".into(),
                    source_id: "s".into(),
                    issuer_id: "p".into(),
                    owner_id: "p".into(),
                    organization_id: None,
                    agent_id: "a".into(),
                    object_id: "f".into(),
                    action_kinds: vec!["ScheduleRecipe".into()],
                    revision: 1,
                    period_id: "q".into(),
                    valid_from_tick: 0,
                    valid_until_tick: 10,
                    limit_units: 100,
                    resource_kind: "electricity".into(),
                    revoked: false,
                },
                cost_units: 8,
                spent_units: 0,
                remaining_units: 100,
            },
            electricity_before: 100,
            electricity_after: Some(92),
            rejection: None,
            preview: Some(BuiltinRecipeStartPreview {
                consume_ledger: MaterialLedgerId::agent("a"),
                output_ledger: MaterialLedgerId::agent("a"),
                consume: plan.consume,
                produce: plan.produce,
                byproducts: plan.byproducts,
                power_required: 8,
                duration_ticks: plan.duration_ticks.max(1),
            }),
        }
    }
    #[test]
    fn original_selection_and_refusal_preserved() {
        let mut value = quote();
        assert_eq!(
            value.validate_selection("a", "f", "recipe.smelter.iron_ingot", 1),
            Ok(())
        );
        let mut paid = 0u64;
        assert_eq!(
            value.validate_selection_with_work_v1(
                "a",
                "f",
                "recipe.smelter.iron_ingot",
                1,
                &mut |s, _, _| {
                    paid += s;
                    Ok::<_, ()>(())
                }
            ),
            Ok(Ok(()))
        );
        assert!(paid > 0);
        value.authorization.cost_units = 9;
        assert_eq!(
            value.validate_selection("a", "f", "recipe.smelter.iron_ingot", 1),
            Err("native recipe quote selection or authority mismatch".into())
        );
    }
    #[test]
    fn resource_failure_keeps_its_outer_type() {
        let value = quote();
        let mut remaining = 1u64;
        let result = value.validate_selection_with_work_v1(
            "a",
            "f",
            "recipe.smelter.iron_ingot",
            1,
            &mut |steps, _, _| {
                remaining = remaining.checked_sub(steps).ok_or("steps")?;
                Ok(())
            },
        );
        assert_eq!(result, Err("steps"));
        assert_eq!(remaining, 0);
    }
    #[test]
    fn paced_selection_validates_duration_ladder_and_degraded_power_surcharge() {
        let pacing = BuiltinRecipePacingParams {
            throughput_quantum_k: Some(2),
            durability_ppm: 499_999,
            degraded_power_surcharge_bps: 2_500,
        };
        let plan = builtin_paced_recipe_plan("recipe.smelter.iron_ingot", 6, pacing).unwrap();
        assert_eq!(plan.duration_ticks, 3);
        assert_eq!(plan.power_required, 60);
        let mut value = quote();
        value.action = Action::ScheduleRecipe {
            requester_agent_id: "a".into(),
            factory_id: "f".into(),
            recipe_id: "recipe.smelter.iron_ingot".into(),
            plan: plan.clone(),
            logistics_route_ids: vec![],
            logistics_path_ids: vec![],
        };
        value.authorization.cost_units = 60;
        value.electricity_before = 132;
        value.electricity_after = Some(72);
        value.preview = Some(BuiltinRecipeStartPreview {
            consume_ledger: MaterialLedgerId::agent("a"),
            output_ledger: MaterialLedgerId::agent("a"),
            consume: plan.consume,
            produce: plan.produce,
            byproducts: plan.byproducts,
            power_required: 60,
            duration_ticks: 3,
        });
        assert_eq!(
            value.validate_paced_selection("a", "f", "recipe.smelter.iron_ingot", 6, pacing),
            Ok(())
        );
        assert!(
            value
                .validate_selection("a", "f", "recipe.smelter.iron_ingot", 6)
                .is_err()
        );
    }
    #[test]
    fn progression_mining_quote_validates_when_enabled() {
        let plan = progression_mining_recipe_plan(RECIPE_MINER_EXTRACT_IRON_ORE, 2).unwrap();
        let mut value = quote();
        value.action = Action::ScheduleRecipe {
            requester_agent_id: "a".into(),
            factory_id: "factory.miner.mk1".into(),
            recipe_id: RECIPE_MINER_EXTRACT_IRON_ORE.into(),
            plan: plan.clone(),
            logistics_route_ids: vec![],
            logistics_path_ids: vec![],
        };
        value.authorization.grant.object_id = "factory.miner.mk1".into();
        value.authorization.cost_units = 6;
        value.electricity_before = 12;
        value.electricity_after = Some(6);
        value.preview = Some(BuiltinRecipeStartPreview {
            consume_ledger: MaterialLedgerId::site("site-miner"),
            output_ledger: MaterialLedgerId::site("site-miner"),
            consume: plan.consume,
            produce: plan.produce,
            byproducts: plan.byproducts,
            power_required: 6,
            duration_ticks: 1,
        });
        assert_eq!(
            value.validate_builtin_or_progression_selection(
                "a",
                "factory.miner.mk1",
                RECIPE_MINER_EXTRACT_IRON_ORE,
                2
            ),
            Ok(())
        );
        assert!(
            value
                .validate_selection("a", "factory.miner.mk1", RECIPE_MINER_EXTRACT_IRON_ORE, 2)
                .is_err()
        );
    }

    #[test]
    fn world_paced_validation_accepts_unpaced_scaled_and_surcharged_mining_quotes() {
        let base = progression_mining_recipe_plan(RECIPE_MINER_EXTRACT_IRON_ORE, 2).unwrap();
        let make_mining_quote =
            |plan: crate::RecipeExecutionPlan, preview_produce: Vec<MaterialStack>| {
                let mut value = quote();
                value.action = Action::ScheduleRecipe {
                    requester_agent_id: "a".into(),
                    factory_id: "factory.miner.mk1".into(),
                    recipe_id: RECIPE_MINER_EXTRACT_IRON_ORE.into(),
                    plan: plan.clone(),
                    logistics_route_ids: vec![],
                    logistics_path_ids: vec![],
                };
                value.authorization.grant.object_id = "factory.miner.mk1".into();
                value.authorization.cost_units = u64::try_from(plan.power_required).unwrap();
                value.electricity_before = 100;
                value.electricity_after = Some(100 - plan.power_required);
                value.preview = Some(BuiltinRecipeStartPreview {
                    consume_ledger: MaterialLedgerId::site("site-met"),
                    output_ledger: MaterialLedgerId::site("site-met"),
                    consume: plan.consume,
                    produce: preview_produce,
                    byproducts: plan.byproducts,
                    power_required: plan.power_required,
                    duration_ticks: plan.duration_ticks.max(1),
                });
                value
            };

        // 1. Unpaced baseline quote passes.
        let unpaced = make_mining_quote(base.clone(), base.produce.clone());
        assert_eq!(
            unpaced.validate_world_paced_builtin_or_progression_selection(
                "a",
                "factory.miner.mk1",
                RECIPE_MINER_EXTRACT_IRON_ORE,
                2
            ),
            Ok(())
        );

        // 2. Spatially yield-scaled preview (Metal fragment 15_000 bps: 16 -> 24)
        //    plus durability surcharge (power 6 -> 8, duration 2 ticks) passes.
        let pacing = BuiltinRecipePacingParams {
            throughput_quantum_k: Some(1),
            durability_ppm: 499_999,
            degraded_power_surcharge_bps: 2_500,
        };
        let paced_plan =
            builtin_or_progression_paced_recipe_plan(RECIPE_MINER_EXTRACT_IRON_ORE, 2, pacing)
                .unwrap();
        assert_eq!(paced_plan.power_required, 8);
        assert_eq!(paced_plan.duration_ticks, 2);
        let scaled_preview = vec![MaterialStack::new("iron_ore", 24)];
        let scaled_and_surcharged = make_mining_quote(paced_plan, scaled_preview);
        assert_eq!(
            scaled_and_surcharged.validate_world_paced_builtin_or_progression_selection(
                "a",
                "factory.miner.mk1",
                RECIPE_MINER_EXTRACT_IRON_ORE,
                2
            ),
            Ok(())
        );
    }

    #[test]
    fn world_paced_validation_rejects_tampered_consume_discount_power_or_bad_produce() {
        let base = progression_mining_recipe_plan(RECIPE_MINER_EXTRACT_IRON_ORE, 2).unwrap();
        let make_quote = |plan: crate::RecipeExecutionPlan, preview_produce: Vec<MaterialStack>| {
            let mut value = quote();
            value.action = Action::ScheduleRecipe {
                requester_agent_id: "a".into(),
                factory_id: "factory.miner.mk1".into(),
                recipe_id: RECIPE_MINER_EXTRACT_IRON_ORE.into(),
                plan: plan.clone(),
                logistics_route_ids: vec![],
                logistics_path_ids: vec![],
            };
            value.authorization.grant.object_id = "factory.miner.mk1".into();
            value.authorization.cost_units = u64::try_from(plan.power_required.max(0)).unwrap();
            value.electricity_before = 100;
            value.electricity_after = Some(100 - plan.power_required);
            value.preview = Some(BuiltinRecipeStartPreview {
                consume_ledger: MaterialLedgerId::site("site-met"),
                output_ledger: MaterialLedgerId::site("site-met"),
                consume: plan.consume,
                produce: preview_produce,
                byproducts: plan.byproducts,
                power_required: plan.power_required,
                duration_ticks: plan.duration_ticks.max(1),
            });
            value
        };

        // Tampered consume.
        let mut tampered_consume = base.clone();
        tampered_consume.consume[0].amount = 1;
        assert!(
            make_quote(tampered_consume, base.produce.clone())
                .validate_world_paced_builtin_or_progression_selection(
                    "a",
                    "factory.miner.mk1",
                    RECIPE_MINER_EXTRACT_IRON_ORE,
                    2
                )
                .is_err()
        );

        // Discounted power_required < base_plan.power_required.
        let mut discounted = base.clone();
        discounted.power_required = base.power_required - 1;
        assert!(
            make_quote(discounted, base.produce.clone())
                .validate_world_paced_builtin_or_progression_selection(
                    "a",
                    "factory.miner.mk1",
                    RECIPE_MINER_EXTRACT_IRON_ORE,
                    2
                )
                .is_err()
        );

        // Wrong produce material kind.
        assert!(
            make_quote(base.clone(), vec![MaterialStack::new("copper_ore", 16)])
                .validate_world_paced_builtin_or_progression_selection(
                    "a",
                    "factory.miner.mk1",
                    RECIPE_MINER_EXTRACT_IRON_ORE,
                    2
                )
                .is_err()
        );

        // Extra produce material kind.
        assert!(
            make_quote(
                base.clone(),
                vec![
                    MaterialStack::new("iron_ore", 16),
                    MaterialStack::new("copper_ore", 1),
                ]
            )
            .validate_world_paced_builtin_or_progression_selection(
                "a",
                "factory.miner.mk1",
                RECIPE_MINER_EXTRACT_IRON_ORE,
                2
            )
            .is_err()
        );

        // Non-positive produce amount.
        assert!(
            make_quote(base.clone(), vec![MaterialStack::new("iron_ore", 0)])
                .validate_world_paced_builtin_or_progression_selection(
                    "a",
                    "factory.miner.mk1",
                    RECIPE_MINER_EXTRACT_IRON_ORE,
                    2
                )
                .is_err()
        );

        // Spoofed unbounded produce amount exceeding max spatial yield (15_000 bps).
        assert!(
            make_quote(base.clone(), vec![MaterialStack::new("iron_ore", i64::MAX)])
                .validate_world_paced_builtin_or_progression_selection(
                    "a",
                    "factory.miner.mk1",
                    RECIPE_MINER_EXTRACT_IRON_ORE,
                    2
                )
                .is_err()
        );

        // Altering action.plan.produce (even to a valid scaled yield) must be rejected;
        // runtime commits canonical plan.produce and only scales preview.produce.
        let mut altered_plan = base.clone();
        altered_plan.produce = vec![MaterialStack::new("iron_ore", 24)];
        assert!(
            make_quote(altered_plan, vec![MaterialStack::new("iron_ore", 24)])
                .validate_world_paced_builtin_or_progression_selection(
                    "a",
                    "factory.miner.mk1",
                    RECIPE_MINER_EXTRACT_IRON_ORE,
                    2
                )
                .is_err()
        );

        // Non-mining recipes must not allow altered preview.produce.
        let mut smelter_quote = quote();
        smelter_quote.preview.as_mut().unwrap().produce[0].amount += 1;
        assert!(
            smelter_quote
                .validate_world_paced_builtin_or_progression_selection(
                    "a",
                    "f",
                    "recipe.smelter.iron_ingot",
                    1
                )
                .is_err()
        );
    }
}
