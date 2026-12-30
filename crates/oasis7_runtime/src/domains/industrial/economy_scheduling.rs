//! Due industrial job completion, factory depreciation, and production queue priority scheduling.

use std::collections::BTreeMap;

use oasis7_agent_api::ProductValidationRequest;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_wasm_abi::ModuleSandbox;

pub(crate) use oasis7_runtime_kernel::world::factory_depreciation;

use super::World;
use crate::{
    DomainEvent, FactoryBuildJobState, ProductValidationReceiptV1, RecipeJobState, WorldError,
    WorldEvent, WorldEventBody,
};

const SURVIVAL_KEYWORDS: &[&str] = &[
    "survival",
    "lifeline",
    "life",
    "repair",
    "maintenance",
    "critical",
    "bootstrap",
    "food",
    "oxygen",
    "water",
];
const ENERGY_KEYWORDS: &[&str] = &["power", "energy", "electricity", "battery", "grid"];
const SCALE_KEYWORDS: &[&str] = &[
    "throughput",
    "automation",
    "industry",
    "production",
    "factory",
];
const EXPANSION_KEYWORDS: &[&str] = &["expand", "outpost", "colony", "colonize", "frontier"];
const CRITICAL_ELECTRICITY_FLOOR: i64 = 5;
const CRITICAL_HARDWARE_PART_FLOOR: i64 = 3;
const BOTTLENECK_LOW_STOCK_THRESHOLDS: &[(&str, i64)] = &[
    ("iron_ingot", 8),
    ("copper_wire", 8),
    ("control_chip", 4),
    ("motor_mk1", 4),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ProductionQueuePriority {
    Survival = 0,
    Energy = 1,
    Scale = 2,
    Expansion = 3,
}

impl World {
    #[cfg(test)]
    fn prepare_due_economy_event_bodies_at(&self, now: crate::WorldTime) -> Vec<WorldEventBody> {
        let mut due_builds: Vec<_> = self
            .state
            .pending_factory_builds
            .values()
            .filter(|job| job.ready_at <= now)
            .cloned()
            .collect();
        due_builds.sort_by_key(|job| {
            (
                self.production_priority_for_factory_job(job) as u8,
                job.ready_at,
                job.job_id,
            )
        });

        let mut bodies = Vec::with_capacity(due_builds.len());
        for job in due_builds {
            bodies.push(WorldEventBody::Domain(DomainEvent::FactoryBuilt {
                job_id: job.job_id,
                builder_agent_id: job.builder_agent_id,
                site_id: job.site_id,
                spec: job.spec,
            }));
        }

        let current_world_binding = self.world_rule_binding();
        let mut due_recipes: Vec<_> = self
            .state
            .pending_recipe_jobs
            .values()
            .filter(|job| {
                job.ready_at <= now
                    && job
                        .emergency_power_world_binding
                        .as_ref()
                        .is_none_or(|binding| current_world_binding.as_ref() == Some(binding))
            })
            .cloned()
            .collect();
        due_recipes.sort_by_key(|job| {
            (
                self.production_priority_for_recipe_job(job) as u8,
                job.ready_at,
                job.job_id,
            )
        });

        bodies.reserve(due_recipes.len());
        for job in due_recipes {
            if let crate::domains::industrial::IndustrialCompletionGuard::Blocked(body) =
                self.industrial_completion_guard(&job)
            {
                bodies.extend(body.map(|body| *body));
                continue;
            }
            bodies.push(Self::recipe_completion_body(job));
        }
        bodies
    }

    #[cfg(test)]
    pub(crate) fn prepared_due_economy_event_bodies_for_test(
        &self,
        now: crate::WorldTime,
    ) -> Vec<WorldEventBody> {
        self.prepare_due_economy_event_bodies_at(now)
    }

    pub(crate) fn process_due_economy_jobs(&mut self) -> Result<Vec<WorldEvent>, WorldError> {
        self.process_due_industrial_completions()
    }

    pub(crate) fn process_due_economy_jobs_with_modules(
        &mut self,
        sandbox: &mut dyn ModuleSandbox,
        product_validation_checkpoint: &mut dyn FnMut(&World) -> Result<(), WorldError>,
    ) -> Result<Vec<WorldEvent>, WorldError> {
        let now = self.state.time;
        let mut emitted = Vec::new();
        let mut due_builds: Vec<_> = self
            .state
            .pending_factory_builds
            .values()
            .filter(|job| job.ready_at <= now)
            .cloned()
            .collect();
        due_builds.sort_by_key(|job| {
            (
                self.production_priority_for_factory_job(job) as u8,
                job.ready_at,
                job.job_id,
            )
        });

        for job in due_builds {
            let (fid, sid) = (job.spec.factory_id.clone(), job.site_id.clone());
            self.append_event(
                WorldEventBody::Domain(DomainEvent::FactoryBuilt {
                    job_id: job.job_id,
                    builder_agent_id: job.builder_agent_id,
                    site_id: job.site_id,
                    spec: job.spec,
                }),
                None,
            )?;
            if let Some(event) = self.journal.events.last() {
                emitted.push(event.clone());
            }
            self.on_factory_built_record_site_tradeoff(&fid, &sid)?;
        }

        let mut due_recipes: Vec<_> = self
            .state
            .pending_recipe_jobs
            .values()
            .filter(|job| job.ready_at <= now)
            .cloned()
            .collect();
        due_recipes.sort_by_key(|job| {
            (
                self.production_priority_for_recipe_job(job) as u8,
                job.ready_at,
                job.job_id,
            )
        });

        for job in due_recipes {
            if let crate::domains::industrial::IndustrialCompletionGuard::Blocked(_) =
                self.industrial_completion_guard(&job)
            {
                if let Some(event) = self.install_staged_industrial_completion(&job)? {
                    emitted.push(event);
                }
                continue;
            }
            let mut validation_rejected = false;
            let outputs = job.produce.iter().chain(job.byproducts.iter());
            for (output_index, stack) in outputs.enumerate() {
                let validation_index = Some(output_index as u32);
                if let Some(rejected) = self.resume_product_validation_receipt(
                    job.job_id,
                    validation_index,
                    job.requester_agent_id.as_str(),
                    job.factory_id.as_str(),
                    job.recipe_id.as_str(),
                    stack,
                    sandbox,
                    &mut emitted,
                )? {
                    validation_rejected = rejected;
                    if rejected {
                        break;
                    }
                    continue;
                }
                let prior_attempt = self.product_validation_attempt_for_output(
                    job.job_id,
                    validation_index,
                    job.requester_agent_id.as_str(),
                    stack,
                    None,
                )?;
                let Some(module_id) = prior_attempt
                    .as_ref()
                    .map(|attempt| attempt.module_id.clone())
                    .or_else(|| self.resolve_product_module_for_stack(stack.kind.as_str()))
                else {
                    continue;
                };
                let request = ProductValidationRequest {
                    product_id: stack.kind.clone(),
                    stack: stack.clone(),
                    deterministic_seed: job
                        .job_id
                        .wrapping_mul(1_000_003)
                        .wrapping_add(output_index as u64)
                        .wrapping_add(self.state.time),
                };
                let mut failure_detail = None;
                let decision = if let Some(cached) = self.cached_product_validation_decision(
                    job.job_id,
                    validation_index,
                    job.requester_agent_id.as_str(),
                    module_id.as_str(),
                    stack,
                )? {
                    cached
                } else if let Some(attempt) = prior_attempt {
                    if attempt.requester_agent_id != job.requester_agent_id
                        || attempt.module_id != module_id
                        || attempt.stack != *stack
                    {
                        return Err(WorldError::ResourceBalanceInvalid {
                            reason: format!(
                                "product validation retry conflicts with persisted attempt: job_id={} index={validation_index:?}",
                                job.job_id
                            ),
                        });
                    }
                    let (decision, detail) = Self::fail_closed_product_validation(
                        module_id.as_str(),
                        stack,
                        "attempt had no committed decision; module call was not retried",
                    );
                    failure_detail = Some(detail);
                    decision
                } else {
                    self.record_product_validation_attempt(
                        job.job_id,
                        validation_index,
                        job.requester_agent_id.as_str(),
                        module_id.as_str(),
                        stack,
                        sandbox,
                        &mut emitted,
                    )?;
                    product_validation_checkpoint(self)?;
                    match self.evaluate_product_with_module(
                        module_id.as_str(),
                        job.job_id,
                        Some(output_index),
                        &request,
                        sandbox,
                    ) {
                        Ok(decision) => decision,
                        Err(error) => {
                            let (decision, detail) = Self::fail_closed_product_validation(
                                module_id.as_str(),
                                stack,
                                format!("{error:?}"),
                            );
                            failure_detail = Some(detail);
                            decision
                        }
                    }
                };
                let validation_receipt = ProductValidationReceiptV1 {
                    job_id: job.job_id,
                    validation_index,
                    requester_agent_id: job.requester_agent_id.clone(),
                    module_id: module_id.clone(),
                    stack: stack.clone(),
                    decision: decision.clone(),
                    failure_detail: failure_detail.clone(),
                };
                // A due job consumes its bound module result, not another
                // externally delegated action from the production Agent.
                let validation_event = self.product_validation_result_to_event(
                    job.job_id,
                    &job.requester_agent_id,
                    &module_id,
                    stack,
                    &decision,
                );
                let rejected = matches!(
                    validation_event,
                    WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                );
                let recorded_event_id = self.append_event(
                    WorldEventBody::Domain(DomainEvent::ProductValidationRecorded {
                        receipt: validation_receipt,
                    }),
                    None,
                )?;
                let recorded_event_id_era =
                    self.product_validation_event_id_era_after_append(recorded_event_id);
                if let Some(event) = self.journal.events.last().cloned() {
                    self.route_product_validation_event_at(&event, recorded_event_id_era, sandbox)?;
                }
                let validation_event_id = self.append_event(validation_event, None)?;
                let validation_event_id_era =
                    self.product_validation_event_id_era_after_append(validation_event_id);
                if let Some(event) = self.journal.events.last().cloned() {
                    self.route_product_validation_event_at(
                        &event,
                        validation_event_id_era,
                        sandbox,
                    )?;
                }
                if rejected {
                    let blocker_detail = failure_detail.unwrap_or_else(|| {
                        format!(
                            "product validation rejected for {} before production settlement",
                            stack.kind
                        )
                    });
                    self.append_event(
                        WorldEventBody::Domain(DomainEvent::FactoryProductionBlocked {
                            action_id: job.job_id,
                            requester_agent_id: job.requester_agent_id.clone(),
                            factory_id: job.factory_id.clone(),
                            recipe_id: job.recipe_id.clone(),
                            blocker_kind: "product_validation".to_string(),
                            blocker_detail,
                        }),
                        None,
                    )?;
                    if let Some(event) = self.journal.events.last() {
                        emitted.push(event.clone());
                    }
                    // The input/power sink happened at RecipeStarted, but a
                    // rejected validation never reaches production settlement.
                    validation_rejected = true;
                    break;
                }
            }

            if validation_rejected {
                continue;
            }
            if let Some(event) = self.install_staged_industrial_completion(&job)? {
                emitted.push(event);
            }
        }
        Ok(emitted)
    }

    fn prepare_factory_depreciation_event_bodies(&self) -> Vec<WorldEventBody> {
        let now = self.state.time;
        let mut prepared = Vec::new();
        let mut factories: Vec<_> = self.state.factories.values().cloned().collect();
        factories.sort_by(|lhs, rhs| lhs.factory_id.cmp(&rhs.factory_id));
        let mut active_jobs_by_factory = BTreeMap::<String, i64>::new();
        for job in self.state.pending_recipe_jobs.values() {
            active_jobs_by_factory
                .entry(job.factory_id.clone())
                .and_modify(|count| *count = count.saturating_add(1))
                .or_insert(1);
        }

        self.add_manufacturing_factory_workload(&mut active_jobs_by_factory, now);
        let mut wear_sweep = factory_depreciation::HotSpatialWearSweep::new(&self.state);
        for factory in factories {
            let Some(change) =
                factory_depreciation::for_factory_in_sweep(&mut wear_sweep, &factory, now, || {
                    active_jobs_by_factory
                        .get(factory.factory_id.as_str())
                        .copied()
                        .unwrap_or(0)
                })
            else {
                continue;
            };

            prepared.push(WorldEventBody::Domain(
                DomainEvent::FactoryDurabilityChanged {
                    factory_id: change.factory_id.to_owned(),
                    previous_durability_ppm: change.previous_durability_ppm,
                    durability_ppm: change.durability_ppm,
                    reason: change.reason.to_owned(),
                },
            ));
        }
        prepared
    }

    #[cfg(test)]
    pub(crate) fn prepare_factory_depreciation_event_bodies_for_test(&self) -> Vec<WorldEventBody> {
        self.prepare_factory_depreciation_event_bodies()
    }

    pub(crate) fn process_factory_depreciation(&mut self) -> Result<Vec<WorldEvent>, WorldError> {
        let prepared = self.prepare_factory_depreciation_event_bodies();
        let mut emitted = Vec::with_capacity(prepared.len());
        for body in prepared {
            self.append_event(body, None)?;
            if let Some(event) = self.journal.events.last() {
                emitted.push(event.clone());
            }
        }
        Ok(emitted)
    }

    pub(crate) fn production_priority_for_factory_job(
        &self,
        job: &FactoryBuildJobState,
    ) -> ProductionQueuePriority {
        factory_build_priority(
            &job.spec,
            self.resource_balance(ResourceKind::Electricity),
            self.material_balance("hardware_part"),
        )
    }

    pub(crate) fn production_priority_for_recipe_job(
        &self,
        job: &RecipeJobState,
    ) -> ProductionQueuePriority {
        recipe_priority(
            job,
            &mut (),
            |_, kind| {
                Ok::<_, std::convert::Infallible>(
                    self.product_profile(kind)
                        .map(|profile| profile.role_tag.as_str()),
                )
            },
            |_, tag| Ok(self.total_material_balance(tag)),
            || {
                (
                    self.resource_balance(ResourceKind::Electricity),
                    self.material_balance("hardware_part"),
                )
            },
        )
        .unwrap_or_else(|never| match never {})
    }

    fn total_material_balance(&self, material_kind: &str) -> i64 {
        self.state
            .material_ledgers
            .values()
            .filter_map(|ledger| ledger.get(material_kind))
            .copied()
            .sum()
    }
}

pub(crate) fn factory_build_priority(
    spec: &oasis7_agent_api::FactoryModuleSpec,
    electricity: i64,
    hardware: i64,
) -> ProductionQueuePriority {
    production_priority_from_keywords(
        |keyword| priority_match(factory_priority_tokens(spec), keyword),
        electricity <= CRITICAL_ELECTRICITY_FLOOR,
        hardware <= CRITICAL_HARDWARE_PART_FLOOR,
        ProductionQueuePriority::Expansion,
    )
}

fn factory_priority_tokens(
    spec: &oasis7_agent_api::FactoryModuleSpec,
) -> impl Iterator<Item = &str> {
    [spec.factory_id.as_str(), spec.display_name.as_str()]
        .into_iter()
        .chain(spec.tags.iter().map(String::as_str))
}

pub(crate) fn charge_factory_build_priority<C: FnMut() -> bool>(
    spec: &oasis7_agent_api::FactoryModuleSpec,
    ctx: &mut oasis7_world_state::control_page_cbor::ControlPageContext<'_, C>,
) -> Result<(), oasis7_world_state::control_page_cbor::ControlPageError> {
    charge_priority_tokens(factory_priority_tokens(spec), ctx)
}

pub(crate) fn charge_recipe_priority<C: FnMut() -> bool>(
    job: &crate::RecipeJobState,
    ctx: &mut oasis7_world_state::control_page_cbor::ControlPageContext<'_, C>,
) -> Result<(), oasis7_world_state::control_page_cbor::ControlPageError> {
    charge_priority_tokens(recipe_priority_tokens(job), ctx)
}

fn charge_priority_tokens<'a, C: FnMut() -> bool>(
    tokens: impl Iterator<Item = &'a str>,
    ctx: &mut oasis7_world_state::control_page_cbor::ControlPageContext<'_, C>,
) -> Result<(), oasis7_world_state::control_page_cbor::ControlPageError> {
    // A keyword try can scan all tokens and every possible start byte. Charge
    // all branches even when a preceding match takes the short path.
    const KEYWORDS: usize = SURVIVAL_KEYWORDS.len()
        + ENERGY_KEYWORDS.len()
        + SCALE_KEYWORDS.len()
        + EXPANSION_KEYWORDS.len()
        + 1;
    ctx.charge_work(KEYWORDS as u64, 0)?;
    let keyword_bytes: u64 = SURVIVAL_KEYWORDS
        .iter()
        .chain(ENERGY_KEYWORDS)
        .chain(SCALE_KEYWORDS)
        .chain(EXPANSION_KEYWORDS)
        .chain(std::iter::once(&"repair"))
        .map(|keyword| keyword.len() as u64)
        .sum();
    for token in tokens {
        ctx.charge_work(1, 0)?;
        let starts = (token.len() as u64).saturating_add(1);
        ctx.charge_work(
            starts.saturating_mul(KEYWORDS as u64),
            starts.saturating_mul(keyword_bytes).saturating_mul(2),
        )?;
    }
    Ok(())
}

fn recipe_priority_tokens(job: &crate::RecipeJobState) -> impl Iterator<Item = &str> {
    std::iter::once(job.recipe_id.as_str()).chain(
        job.produce
            .iter()
            .chain(&job.byproducts)
            .map(|stack| stack.kind.as_str()),
    )
}

/// Evaluate one job at the host's frozen read point. Inspect every output
/// (even after a Survival match) but stop at the first bottleneck under
/// pressure. This order determines paid reads and the first failure.
pub(crate) fn recipe_priority<'a, C, E>(
    job: &RecipeJobState,
    ctx: &mut C,
    mut read_role: impl FnMut(&mut C, &str) -> Result<Option<&'a str>, E>,
    mut read_stock: impl FnMut(&mut C, &str) -> Result<i64, E>,
    balances: impl FnOnce() -> (i64, i64),
) -> Result<ProductionQueuePriority, E> {
    let mut role = None;
    for stack in job.produce.iter().chain(&job.byproducts) {
        if let Some(rank) = read_role(ctx, &stack.kind)?.and_then(production_priority_from_role_tag)
        {
            role = Some(role.map_or(rank, |prior: ProductionQueuePriority| prior.min(rank)));
        }
    }
    let mut pressure = false;
    for tag in &job.bottleneck_tags {
        if read_stock(ctx, tag)? <= bottleneck_low_stock_threshold(tag) {
            pressure = true;
            break;
        }
    }
    let (electricity, hardware) = balances();
    let baseline = role.unwrap_or_else(|| {
        production_priority_from_keywords(
            |keyword| priority_match(recipe_priority_tokens(job), keyword),
            electricity <= CRITICAL_ELECTRICITY_FLOOR,
            hardware <= CRITICAL_HARDWARE_PART_FLOOR,
            ProductionQueuePriority::Scale,
        )
    });
    Ok(if pressure {
        bump_recipe_priority_under_bottleneck(baseline)
    } else {
        baseline
    })
}

fn priority_match<'a>(mut tokens: impl Iterator<Item = &'a str>, keyword: &str) -> bool {
    tokens.any(|token| {
        token
            .as_bytes()
            .windows(keyword.len())
            .any(|w| w.eq_ignore_ascii_case(keyword.as_bytes()))
    })
}

fn production_priority_from_keywords(
    contains: impl Fn(&str) -> bool,
    electricity_critical: bool,
    hardware_critical: bool,
    default_priority: ProductionQueuePriority,
) -> ProductionQueuePriority {
    if SURVIVAL_KEYWORDS.iter().any(|keyword| contains(keyword)) {
        return ProductionQueuePriority::Survival;
    }
    if hardware_critical && contains("repair") {
        return ProductionQueuePriority::Survival;
    }
    if ENERGY_KEYWORDS.iter().any(|keyword| contains(keyword)) {
        if electricity_critical {
            return ProductionQueuePriority::Survival;
        }
        return ProductionQueuePriority::Energy;
    }
    if SCALE_KEYWORDS.iter().any(|keyword| contains(keyword)) {
        return ProductionQueuePriority::Scale;
    }
    if EXPANSION_KEYWORDS.iter().any(|keyword| contains(keyword)) {
        return ProductionQueuePriority::Expansion;
    }
    default_priority
}

fn bump_recipe_priority_under_bottleneck(
    priority: ProductionQueuePriority,
) -> ProductionQueuePriority {
    match priority {
        ProductionQueuePriority::Survival => ProductionQueuePriority::Survival,
        ProductionQueuePriority::Energy => ProductionQueuePriority::Survival,
        ProductionQueuePriority::Scale => ProductionQueuePriority::Energy,
        ProductionQueuePriority::Expansion => ProductionQueuePriority::Scale,
    }
}

fn bottleneck_low_stock_threshold(tag: &str) -> i64 {
    BOTTLENECK_LOW_STOCK_THRESHOLDS
        .iter()
        .find_map(|(kind, threshold)| (*kind == tag).then_some(*threshold))
        .unwrap_or(4)
}

fn production_priority_from_role_tag(role_tag: &str) -> Option<ProductionQueuePriority> {
    use ProductionQueuePriority::*;
    [
        ("survival", Survival),
        ("energy", Energy),
        ("scale", Scale),
        ("explore", Expansion),
        ("governance", Expansion),
    ]
    .into_iter()
    .find_map(|(tag, p)| role_tag.trim().eq_ignore_ascii_case(tag).then_some(p))
}

#[cfg(test)]
#[path = "../../../tests/unit/industrial_recipe_priority_tests.rs"]
mod industrial_recipe_priority_tests;
