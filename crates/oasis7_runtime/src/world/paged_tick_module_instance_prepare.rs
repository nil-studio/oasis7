//! Paid, private preparation for one module-instance lifecycle event.
//!
//! This produces DATA owners only. It does not install them or grant module
//! selection, invocation, or publication authority.
use super::module_read_view::{ModuleReadView, ReadBudget};
use crate::world::{effect_event_stage::StageError, paged_actions::PagedActionError};
use crate::{DomainEvent, WorldError};
use oasis7_agent_api::world_action::ModuleInstallTarget;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ModuleAdmissionFreezeParts, ModuleInstallTargetParts,
    ModuleInstanceStateParts, OwnedTickModuleAdmissionFreeze, OwnedTickModuleInstallTarget,
    OwnedTickModuleInstance,
};
use oasis7_world_state::state::{
    ModuleAdmissionFreeze, ModuleInstanceState,
    module_instance_transition::{
        ModuleInstancePlanFailure, ModuleInstancePlanView, ModuleInstanceRequest,
    },
};
use std::{
    cell::RefCell,
    fmt::{self, Write as _},
    mem::size_of,
};

type Result<T> = std::result::Result<T, PagedActionError>;

fn checked_add(left: usize, right: usize) -> Result<usize> {
    left.checked_add(right).ok_or(PagedActionError::Invalid(
        "module instance preparation size",
    ))
}

fn checked_mul(left: usize, right: usize) -> Result<usize> {
    left.checked_mul(right).ok_or(PagedActionError::Invalid(
        "module instance preparation size",
    ))
}

fn to_work(value: usize) -> Result<u64> {
    u64::try_from(value).map_err(|_| PagedActionError::Invalid("module instance preparation work"))
}

struct InstanceLookupBudget<'a> {
    work: &'a mut dyn FnMut(u64, u64) -> Result<()>,
    memory: MemoryBudget,
}

impl ReadBudget for InstanceLookupBudget<'_> {
    type Error = PagedActionError;

    fn work(&mut self, visits: u64, bytes: u64) -> Result<()> {
        (self.work)(visits, bytes)
    }

    fn invalid(&mut self, reason: &'static str) -> PagedActionError {
        PagedActionError::Invalid(reason)
    }

    fn check_fee(&mut self, fee: &MemoryReservation) -> Result<()> {
        self.work(1, 0)?;
        if fee.uses_budget(&self.memory) {
            Ok(())
        } else {
            Err(PagedActionError::Invalid("module read row pool"))
        }
    }

    fn memory_budget(&self) -> Option<&MemoryBudget> {
        Some(&self.memory)
    }
}

/// A paid key is kept alive alongside the owned freeze marker and through the
/// latest-map insertion that consumes it.
pub(super) struct PaidModuleFreezeKey {
    value: String,
    // The key buffer is destroyed before its reservation is released.
    _fee: MemoryReservation,
}

impl PaidModuleFreezeKey {
    pub(super) fn as_str(&self) -> &str {
        &self.value
    }

    pub(super) fn uses_budget(&self, budget: &MemoryBudget) -> bool {
        self._fee.uses_budget(budget)
    }
}

/// Owners prepared from a validated shared plan. The plan view is retained
/// only until rollback identity/freeze preparation and is dropped by
/// `into_updates` before Root mutates the module rows.
pub(super) struct PreparedModuleInstance<'event, 'state> {
    pub(super) instance_key: &'event str,
    pub(super) instance: OwnedTickModuleInstance,
    pub(super) target: OwnedTickModuleInstallTarget,
    pub(super) next_instance_id: u64,
    event: &'event DomainEvent,
    plan: ModuleInstancePlanView<'event, 'state>,
}

impl<'event, 'state> PreparedModuleInstance<'event, 'state> {
    /// Resolve and prepare the rollback freeze after Root's material phase.
    /// Existing entries are left untouched so their first marker wins.
    pub(super) fn prepare_rollback_freeze<C: FnMut() -> bool>(
        &self,
        modules: ModuleReadView<'state>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<(PaidModuleFreezeKey, OwnedTickModuleAdmissionFreeze)>> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)?;
            let DomainEvent::ModuleRollbackApplied {
                module_id,
                from_module_version,
                from_wasm_hash: Some(from_hash),
                from_release_request_id,
                proposal_id,
                ..
            } = self.event
            else {
                return Ok(None);
            };

            let previous = match self.plan {
                ModuleInstancePlanView::Update { previous, .. } => previous,
                ModuleInstancePlanView::Install { .. } => {
                    return Err(PagedActionError::Invalid("module rollback plan shape"));
                }
            };

            // The legacy branch reads the stored hash first, consulting the
            // latest registry only when that field is empty.
            ctx.charge_work(1, 0)?;
            let source_hash = if previous.wasm_hash.is_empty() {
                latest_registry_hash(modules, previous, maximum, ctx)?
            } else {
                Some(previous.wasm_hash.as_str())
            };
            ctx.charge_work(2, 0)?;
            let comparison_bytes = checked_add(from_hash.len(), source_hash.map_or(0, str::len))?;
            ctx.charge_work(2, to_work(comparison_bytes)?)?;
            if from_hash.is_empty() || source_hash != Some(from_hash.as_str()) {
                return Err(resource_balance_error(
                    ResourceBalanceText::RollbackIdentityMismatch,
                    maximum,
                    ctx,
                )?);
            }

            let key = paid_freeze_key(module_id, from_module_version, from_hash, maximum, ctx)?;
            let existing = modules.admission_freeze(key.as_str(), ctx)?;
            if existing.is_some() {
                drop(key);
                return Ok(None);
            }

            let marker = ctx.construct_tick_module_admission_freeze(
                ModuleAdmissionFreezeParts {
                    module_id,
                    module_version: from_module_version,
                    wasm_hash: from_hash,
                    rollback_proposal_id: *proposal_id,
                    source_release_request_id: from_release_request_id,
                    reason: "rollback_stop_new_admission",
                },
                maximum,
            )?;
            Ok(Some((key, marker)))
        })
    }

    /// Drop the borrowed plan/previous-state view before any candidate map is
    /// mutated. The returned owners remain bound to this actual ctx pool.
    pub(super) fn into_updates(
        self,
    ) -> (
        &'event str,
        OwnedTickModuleInstance,
        OwnedTickModuleInstallTarget,
        u64,
    ) {
        let Self {
            instance_key,
            instance,
            target,
            next_instance_id,
            event: _,
            plan: _,
        } = self;
        (instance_key, instance, target, next_instance_id)
    }
}

/// Prepare instance and target owners from the actual latest module view.
/// Call only after the original actor fee has been prepared; Root performs
/// material normalization between this phase and rollback freeze preparation.
pub(super) fn prepare_module_instance<'event, 'state, C: FnMut() -> bool>(
    event: &'event DomainEvent,
    modules: ModuleReadView<'state>,
    now: u64,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PreparedModuleInstance<'event, 'state>> {
    ctx.contribute(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        let request = ModuleInstanceRequest::try_from_event(event)
            .ok_or(PagedActionError::Invalid("module instance lifecycle event"))?;
        let next_instance_id = modules.next_instance_id(ctx)?;
        let ctx = RefCell::new(ctx);
        let plan_result = request
            .prepare_plan(
                now,
                next_instance_id,
                |instance_id, lookup_work| {
                    let memory = {
                        let mut ctx = ctx.borrow_mut();
                        ctx.charge_work(1, 0)?;
                        ctx.memory_budget().clone()
                    };
                    let mut budget = InstanceLookupBudget {
                        work: lookup_work,
                        memory,
                    };
                    modules.instance(instance_id, &mut budget)
                },
                |visits, bytes| {
                    ctx.borrow_mut()
                        .charge_work(visits, bytes)
                        .map_err(PagedActionError::from)
                },
            )
            .map_err(PagedActionError::from)?;
        let plan = match plan_result {
            Ok(plan) => plan,
            Err(failure) => {
                return Err(resource_balance_error(
                    ResourceBalanceText::Plan(&failure),
                    maximum,
                    &mut ctx.borrow_mut(),
                )?);
            }
        };
        let plan = plan.view();
        let (instance_key, next_instance_id, instance_parts, install_target) = instance_parts(plan);
        let instance = ctx
            .borrow_mut()
            .construct_tick_module_instance(instance_parts, maximum)?;
        let target = ctx.borrow_mut().construct_tick_module_install_target(
            ModuleInstallTargetParts::borrow_fields(install_target),
            maximum,
        )?;
        Ok(PreparedModuleInstance {
            instance_key,
            instance,
            target,
            next_instance_id,
            event,
            plan,
        })
    })
}

fn instance_parts<'event: 'parts, 'state: 'parts, 'parts>(
    plan: ModuleInstancePlanView<'event, 'state>,
) -> (
    &'event str,
    u64,
    ModuleInstanceStateParts<'parts>,
    &'parts ModuleInstallTarget,
) {
    match plan {
        ModuleInstancePlanView::Install {
            instance_id,
            module_id,
            module_version,
            wasm_hash,
            owner_agent_id,
            install_target,
            active,
            installed_at,
            next_module_instance_id,
        } => (
            instance_id,
            next_module_instance_id,
            ModuleInstanceStateParts {
                instance_id,
                module_id,
                module_version,
                wasm_hash,
                owner_agent_id,
                install_target: ModuleInstallTargetParts::borrow_fields(install_target),
                active,
                installed_at,
            },
            install_target,
        ),
        ModuleInstancePlanView::Update {
            instance_key,
            previous,
            module_version,
            wasm_hash,
            install_target,
            active,
            next_module_instance_id,
        } => (
            instance_key,
            next_module_instance_id,
            ModuleInstanceStateParts {
                instance_id: &previous.instance_id,
                module_id: &previous.module_id,
                module_version,
                wasm_hash,
                owner_agent_id: &previous.owner_agent_id,
                install_target: ModuleInstallTargetParts::borrow_fields(install_target),
                active,
                installed_at: previous.installed_at,
            },
            install_target,
        ),
    }
}

fn latest_registry_hash<'state, C: FnMut() -> bool>(
    modules: ModuleReadView<'state>,
    previous: &'state ModuleInstanceState,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Option<&'state str>> {
    let key = paid_registry_key(&previous.module_id, &previous.module_version, maximum, ctx)?;
    let hash = modules
        .record(&key.value, ctx)?
        .map(|record| record.manifest.wasm_hash.as_str());
    drop(key);
    Ok(hash)
}

struct PaidTemporaryString {
    value: String,
    // The string buffer is destroyed before its reservation is released.
    _fee: MemoryReservation,
}

fn paid_registry_key<C: FnMut() -> bool>(
    module_id: &str,
    version: &str,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidTemporaryString> {
    ctx.qualify_owned_control_allocations()?;
    ctx.charge_work(3, 0)?;
    let encoded_len = checked_add(checked_add(module_id.len(), 1)?, version.len())?;
    let growth_peak = registry_format_peak(encoded_len)?;
    let bytes = checked_add(size_of::<String>(), growth_peak)?;
    if bytes > maximum {
        return Err(PagedActionError::Invalid("module registry key maximum"));
    }
    ctx.charge_work(4, to_work(checked_add(encoded_len, growth_peak)?)?)?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let value = oasis7_wasm_abi::ModuleRegistry::record_key(module_id, version);
    if value.len() != encoded_len || value.capacity() > growth_peak {
        return Err(PagedActionError::Invalid("module registry key profile"));
    }
    Ok(PaidTemporaryString { value, _fee: fee })
}

fn registry_format_peak(encoded_len: usize) -> Result<usize> {
    // Rust 1.96's String formatting can grow geometrically. The actual source
    // is the closed `ModuleRegistry::record_key` format string `id@version`.
    Ok(8usize.max(checked_mul(encoded_len, 3)?))
}

fn paid_freeze_key<C: FnMut() -> bool>(
    module_id: &str,
    version: &str,
    wasm_hash: &str,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidModuleFreezeKey> {
    ctx.qualify_owned_control_allocations()?;
    ctx.charge_work(4, 0)?;
    let input_bytes = checked_add(
        checked_add(module_id.len(), version.len())?,
        wasm_hash.len(),
    )?;
    let output_bound = checked_add(checked_mul(input_bytes, 6)?, 10)?;
    // Locked serde_json 1.0.157 `to_string` delegates to `to_vec`, whose Vec
    // starts with capacity 128. During a growth, old + new storage is at most
    // three times the output bound; the root String moves the Vec allocation
    // without an additional backing copy.
    let growth_peak = 128usize.max(checked_mul(output_bound, 3)?);
    let bytes = checked_add(size_of::<String>(), growth_peak)?;
    if bytes > maximum {
        return Err(PagedActionError::Invalid(
            "module admission freeze key maximum",
        ));
    }
    ctx.charge_work(
        12,
        to_work(checked_add(
            checked_add(input_bytes, output_bound)?,
            growth_peak,
        )?)?,
    )?;
    let mut peak_fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let value = ModuleAdmissionFreeze::key(module_id, version, wasm_hash);
    if value.len() > output_bound || value.capacity() > growth_peak {
        return Err(PagedActionError::Invalid(
            "module admission freeze key profile",
        ));
    }
    let retained = checked_add(size_of::<String>(), value.capacity())?;
    let fee = peak_fee
        .split(retained)
        .map_err(PagedActionError::Invalid)?;
    drop(peak_fee);
    Ok(PaidModuleFreezeKey { value, _fee: fee })
}

enum ResourceBalanceText<'a, 'event, 'state> {
    Plan(&'a ModuleInstancePlanFailure<'event, 'state>),
    RollbackIdentityMismatch,
}

impl fmt::Display for ResourceBalanceText<'_, '_, '_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Plan(failure) => fmt::Display::fmt(*failure, formatter),
            Self::RollbackIdentityMismatch => {
                formatter.write_str("rollback FROM artifact identity mismatch")
            }
        }
    }
}

impl ResourceBalanceText<'_, '_, '_> {
    fn maximum_bytes(&self) -> usize {
        match self {
            Self::Plan(failure) => failure.maximum_display_bytes(),
            Self::RollbackIdentityMismatch => "rollback FROM artifact identity mismatch".len(),
        }
    }
}

struct BoundedText<'a> {
    value: &'a mut String,
    maximum: usize,
}

impl fmt::Write for BoundedText<'_> {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        if self
            .value
            .len()
            .checked_add(value.len())
            .is_none_or(|length| length > self.maximum)
        {
            return Err(fmt::Error);
        }
        self.value.push_str(value);
        Ok(())
    }
}

fn resource_balance_error<C: FnMut() -> bool>(
    source: ResourceBalanceText<'_, '_, '_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PagedActionError> {
    ctx.qualify_owned_control_allocations()?;
    ctx.charge_work(12, 0)?;
    let length = source.maximum_bytes();
    let bytes = checked_add(size_of::<WorldError>(), length)?;
    if bytes > maximum {
        return Err(PagedActionError::Invalid(
            "module instance diagnostic maximum",
        ));
    }
    let work_bytes = checked_add(size_of::<WorldError>(), checked_mul(length, 2)?)?;
    ctx.charge_work(to_work(checked_add(length, 16)?)?, to_work(work_bytes)?)?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let mut reason = String::with_capacity(length);
    if reason.capacity() != length {
        return Err(PagedActionError::Invalid(
            "module instance diagnostic capacity",
        ));
    }
    fmt::write(
        &mut BoundedText {
            value: &mut reason,
            maximum: length,
        },
        format_args!("{source}"),
    )
    .map_err(|_| PagedActionError::Invalid("module instance diagnostic changed"))?;
    let error = WorldError::ResourceBalanceInvalid { reason };
    Ok(StageError::PaidWorld { error, _fee: fee }.into())
}

#[cfg(test)]
#[path = "paged_tick_module_instance_prepare_tests.rs"]
mod tests;
