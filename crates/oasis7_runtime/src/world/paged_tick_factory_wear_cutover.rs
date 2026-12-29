//! Governed `ActiveRuleBinding` active-path cutover on [`TickFrame`] and Stage S1
//! for `factory-wear` v1 (`#9175`).

use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_wasm_abi::{ModuleKind, ModuleRole, rule_plan::rule_hash_hex_v1};
use oasis7_world_state::control_page_cbor::ControlPageContext;

use super::{
    TickFrame,
    factory_depreciation::{FactoryDepreciationRoute, TickBeforeFifo},
    manifest_hash::ManifestHashSource,
};
use crate::world::{
    ActiveRuleBinding,
    capability_authorization_command_stage::{
        IndexedCommandControl, event_route::EventRouteFailure,
    },
    factory_wear_cutover::manifest_has_governed_rule_plan_carrier,
    paged_actions::{PagedActionError, PagedActionWorld},
    rule_plan_candidate::{matches_manifest, read_manifest},
    rule_plan_compile_candidate::PlanCandidateError,
    rules::factory_wear_rule_adapter::validate_factory_wear_plan_exclusivity,
};

fn map_plan_candidate_error(
    err: PlanCandidateError,
    invalid_msg: &'static str,
) -> PagedActionError {
    match err {
        PlanCandidateError::Control(c) => PagedActionError::Page(c),
        PlanCandidateError::Read(p) => p,
        _ => PagedActionError::Invalid(invalid_msg),
    }
}

pub(super) enum GovernedBeforeFifoOutcome<
    'frame,
    'io,
    'parent,
    'ctx,
    'a,
    'worker,
    R: MerkleNodeReader,
    W,
    C,
> {
    Executed(TickBeforeFifo<'frame, 'io, 'parent, 'ctx, R, W, C>),
    Native(
        TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>,
        FactoryDepreciationRoute<'a, 'worker>,
    ),
}

impl<'frame, 'io, 'parent, 'ctx, R, W, C> TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    #[allow(dead_code)] // keep(dead_code): disposable NativeV0 shadow oracle for compare_paged_factory_wear_shadow_tick
    pub(super) fn begin_native_v0_shadow_before_fifo(
        owner: &'frame PagedActionWorld<R>,
        control: &'frame IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
        route: FactoryDepreciationRoute<'_, '_>,
        maximum: usize,
    ) -> Result<TickBeforeFifo<'frame, 'io, 'parent, 'ctx, R, W, C>, EventRouteFailure> {
        let result = Self::begin(owner, control)
            .map_err(EventRouteFailure::from)
            .and_then(|f| f.depreciate_native_v0_before_fifo(route, maximum));
        if result.is_err() {
            let failed = || {
                oasis7_world_state::control_page_cbor::ControlPageError::Invalid(
                    "shadow native depreciation prologue aborted",
                )
            };
            control.with_io(|tx, _, _, ctx| {
                let _ = tx.contribute::<(), _>(|_| Err(failed()));
                let _ = ctx.contribute::<(), _>(|_| Err(failed()));
            });
        }
        result
    }

    pub(super) fn depreciate_before_fifo(
        self,
        route: FactoryDepreciationRoute<'_, '_>,
        maximum: usize,
    ) -> Result<TickBeforeFifo<'frame, 'io, 'parent, 'ctx, R, W, C>, EventRouteFailure> {
        match self.try_governed_depreciate_before_fifo(route, maximum)? {
            GovernedBeforeFifoOutcome::Executed(phase) => Ok(phase),
            GovernedBeforeFifoOutcome::Native(frame, route) => {
                frame.depreciate_native_v0_before_fifo(route, maximum)
            }
        }
    }

    pub(super) fn validate_stage_s1_module_profile(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        let modules = self.modules.view();
        let unsupported = || PagedActionError::Unsupported("Stage S1 FIFO module replay");
        let invalid_msg = "Stage S1 governed RulePlan binding mismatch";
        let invalid = || PagedActionError::Invalid(invalid_msg);

        ctx.charge_work(4, 64)?;
        let has_carrier = manifest_has_governed_rule_plan_carrier(&self.base.manifest);
        match (has_carrier, self.base.active_rule_binding.as_deref()) {
            (false, None) => {
                if modules.iter_active(ctx)?.next(ctx)?.is_some() {
                    return Err(unsupported());
                }
                let mut instances = modules.iter_instances(ctx)?;
                while let Some((_, instance)) = instances.next(ctx)? {
                    if instance.active {
                        return Err(unsupported());
                    }
                }
                Ok(())
            }
            (
                false,
                Some(ActiveRuleBinding::NativeV0 {
                    governing_manifest_hash,
                    ..
                }),
            ) => {
                if !matches_manifest(
                    ManifestHashSource::World(&self.base.manifest),
                    governing_manifest_hash,
                    ctx,
                )
                .map_err(|err| map_plan_candidate_error(err, invalid_msg))?
                {
                    return Err(invalid());
                }
                if modules.iter_active(ctx)?.next(ctx)?.is_some() {
                    return Err(unsupported());
                }
                let mut instances = modules.iter_instances(ctx)?;
                while let Some((_, instance)) = instances.next(ctx)? {
                    if instance.active {
                        return Err(unsupported());
                    }
                }
                Ok(())
            }
            (true, Some(ActiveRuleBinding::GovernedPlan(plan))) => {
                if !plan.uses_budget(ctx.memory_budget()) || plan.plan().groups.len() != 1 {
                    return Err(invalid());
                }
                let has_spec_field = self
                    .base
                    .manifest
                    .content
                    .as_object()
                    .is_some_and(|obj| obj.contains_key(plan.spec().manifest_field));
                if !has_spec_field
                    || !matches_manifest(
                        ManifestHashSource::World(&self.base.manifest),
                        &plan.governing_manifest_hash(),
                        ctx,
                    )
                    .map_err(|err| map_plan_candidate_error(err, invalid_msg))?
                    || validate_factory_wear_plan_exclusivity(plan.plan(), |_| true) != Ok(0)
                {
                    return Err(invalid());
                }
                let mut active = modules.iter_active(ctx)?;
                while let Some((module_id, version)) = active.next(ctx)? {
                    ctx.charge_work(2, (module_id.len() + version.len()) as u64)?;
                    let Some(node) = plan
                        .plan()
                        .groups
                        .iter()
                        .flat_map(|g| g.nodes.iter())
                        .find(|n| n.module_id == module_id && n.module_version == version)
                    else {
                        return Err(unsupported());
                    };
                    let manifest = read_manifest(modules, node, ctx)
                        .map_err(|err| map_plan_candidate_error(err, invalid_msg))?;
                    if manifest.kind != ModuleKind::Pure
                        || manifest.role != ModuleRole::Domain
                        || !manifest.subscriptions.is_empty()
                    {
                        return Err(unsupported());
                    }
                }
                let mut instances = modules.iter_instances(ctx)?;
                while let Some((instance_id, instance)) = instances.next(ctx)? {
                    if !instance.active {
                        continue;
                    }
                    ctx.charge_work(2, instance_id.len() as u64)?;
                    let authorized =
                        plan.plan()
                            .groups
                            .iter()
                            .flat_map(|g| g.nodes.iter())
                            .any(|n| {
                                n.instance_id == instance_id
                                    && n.module_id == instance.module_id
                                    && n.module_version == instance.module_version
                                    && instance.wasm_hash == rule_hash_hex_v1(&n.wasm_hash)
                            });
                    if !authorized {
                        return Err(unsupported());
                    }
                }
                Ok(())
            }
            _ => Err(invalid()),
        }
    }

    pub(super) fn try_governed_depreciate_before_fifo<'a, 'worker>(
        self,
        route: FactoryDepreciationRoute<'a, 'worker>,
        maximum: usize,
    ) -> Result<
        GovernedBeforeFifoOutcome<'frame, 'io, 'parent, 'ctx, 'a, 'worker, R, W, C>,
        EventRouteFailure,
    > {
        let base = self.base;
        let has_carrier = self.contribute(|ctx| {
            ctx.charge_work(4, 64)?;
            let carrier = manifest_has_governed_rule_plan_carrier(&base.manifest);
            if !carrier {
                match base.active_rule_binding.as_deref() {
                    None => {}
                    Some(ActiveRuleBinding::NativeV0 {
                        governing_manifest_hash,
                        ..
                    }) => {
                        if !matches_manifest(
                            ManifestHashSource::World(&base.manifest),
                            governing_manifest_hash,
                            ctx,
                        )
                        .map_err(|err| {
                            map_plan_candidate_error(
                                err,
                                "NativeV0 ActiveRuleBinding manifest hash mismatch",
                            )
                        })? {
                            return Err(PagedActionError::Invalid(
                                "NativeV0 ActiveRuleBinding manifest hash mismatch",
                            ));
                        }
                    }
                    Some(ActiveRuleBinding::GovernedPlan(_)) => {
                        return Err(PagedActionError::Invalid(
                            "stale GovernedPlan ActiveRuleBinding on native manifest",
                        ));
                    }
                }
            }
            Ok(carrier)
        })?;

        if !has_carrier {
            return Ok(GovernedBeforeFifoOutcome::Native(self, route));
        }

        let FactoryDepreciationRoute::WithModules(worker) = route else {
            return Err(PagedActionError::Invalid(
                "governed RulePlan manifest cannot execute without module worker",
            )
            .into());
        };
        let Some(ActiveRuleBinding::GovernedPlan(plan)) = base.active_rule_binding.as_deref()
        else {
            return Err(PagedActionError::Invalid(
                "governed RulePlan manifest missing VerifiedActiveRulePlan binding",
            )
            .into());
        };
        self.contribute(|ctx| {
            if !plan.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid(
                    "governed RulePlan binding budget pool mismatch",
                ));
            }
            Ok(())
        })?;
        let has_spec_field = base
            .manifest
            .content
            .as_object()
            .is_some_and(|obj| obj.contains_key(plan.spec().manifest_field));
        if !has_spec_field
            || plan.plan().groups.len() != 1
            || validate_factory_wear_plan_exclusivity(plan.plan(), |_| true) != Ok(0)
        {
            return Err(PagedActionError::Invalid(
                "governed factory-wear RulePlan exclusivity or carrier check failed",
            )
            .into());
        }

        #[cfg(all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64"),
            feature = "wasmtime"
        ))]
        {
            use oasis7_formal_protocol::incremental_value::ValueTreeError;
            use oasis7_wasm_orchestrator::{LogicalUsage, PortError};
            use oasis7_world_state::control_page_cbor::{ControlBudgetFloor, ControlPageError};

            use super::rule_plan::{
                RulePlanPrologueBudget, RulePlanPrologueFailure,
                factory_wear_shadow::PagedFactoryWearRulePort,
            };
            use crate::world::{
                factory_wear_cutover::default_cutover_cbor_work,
                paid_rule_budget_scope::{LaterBounds, PaidRuleBudgetError},
            };

            let budget = RulePlanPrologueBudget {
                floor: ControlBudgetFloor {
                    visits: 64,
                    work_bytes: 4_096,
                    ordinary_bytes: 8_192,
                    nodes: 0,
                    read_bytes: 0,
                    write_bytes: 0,
                    operations: 0,
                },
                logical_limit: plan.host_usage(),
                later_bounds: LaterBounds {
                    fifo: LogicalUsage::default(),
                    due: LogicalUsage::default(),
                    commit_preparation: LogicalUsage::default(),
                },
                cbor_work: default_cutover_cbor_work(),
            };
            let stop = worker.cancelled;
            let mut domain = PagedFactoryWearRulePort::with_maximum(base, maximum);
            let outcome = self
                .run_governed_plan_on_frame(plan, &budget, &mut domain, worker, stop, maximum)
                .map_err(|err| match err {
                    RulePlanPrologueFailure::EventRoute(r) => r,
                    RulePlanPrologueFailure::Control(c) => EventRouteFailure::Fatal(c),
                    RulePlanPrologueFailure::RuleAdapter(a) => match a.into_budget() {
                        PaidRuleBudgetError::Control(c) => {
                            EventRouteFailure::Fatal(PagedActionError::Page(c))
                        }
                        PaidRuleBudgetError::Logical(PortError::Cancelled) => {
                            EventRouteFailure::Fatal(PagedActionError::Page(
                                ControlPageError::Value(ValueTreeError::Cancelled),
                            ))
                        }
                        _ => EventRouteFailure::Fatal(PagedActionError::Invalid(
                            "governed factory-wear RulePlan execution failed",
                        )),
                    },
                })?;
            Ok(GovernedBeforeFifoOutcome::Executed(outcome.phase))
        }

        #[cfg(not(all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64"),
            feature = "wasmtime"
        )))]
        {
            let _ = (self, worker, maximum);
            Err(PagedActionError::Unsupported(
                "governed RulePlan worker execution requires Linux x86_64/aarch64 with wasmtime",
            )
            .into())
        }
    }
}

#[cfg(all(
    test,
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
#[path = "../../tests/unit/factory_wear_cutover_tests.rs"]
mod tests;
