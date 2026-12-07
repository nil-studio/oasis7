//! Borrowed selection and validation shared by Hot and paid module-instance
//! lifecycle preparation. This plan does not allocate or authorize a write.
use super::super::*;
use std::fmt;

#[derive(Clone, Copy)]
/// Borrowed actor and instance fields for one lifecycle event.
pub struct ModuleInstanceRequest<'event> {
    kind: ModuleInstanceRequestKind<'event>,
}

#[derive(Clone, Copy)]
enum ModuleInstanceRequestKind<'event> {
    Install(InstallPlanInput<'event>),
    Update(UpdatePlanInput<'event>),
}

#[derive(Clone, Copy)]
struct InstallPlanInput<'event> {
    actor_agent_id: &'event str,
    fee_kind: ResourceKind,
    fee_amount: i64,
    instance_id: &'event str,
    module_id: &'event str,
    module_version: &'event str,
    wasm_hash: &'event str,
    install_target: &'event ModuleInstallTarget,
    active: bool,
}

#[derive(Clone, Copy)]
struct UpdatePlanInput<'event> {
    actor_agent_id: &'event str,
    fee_kind: ResourceKind,
    fee_amount: i64,
    instance_id: &'event str,
    module_id: &'event str,
    from_module_version: &'event str,
    to_module_version: &'event str,
    wasm_hash: &'event str,
    install_target: &'event ModuleInstallTarget,
    active: bool,
    operation: &'static str,
    actor_label: &'static str,
}

impl<'event> ModuleInstanceRequest<'event> {
    /// Selects one of the three instance lifecycle events without allocating.
    pub fn try_from_event(event: &'event DomainEvent) -> Option<Self> {
        Some(Self {
            kind: match event {
                DomainEvent::ModuleInstalled {
                    installer_agent_id,
                    fee_kind,
                    fee_amount,
                    instance_id,
                    module_id,
                    module_version,
                    wasm_hash,
                    install_target,
                    active,
                    ..
                } => ModuleInstanceRequestKind::Install(InstallPlanInput {
                    actor_agent_id: installer_agent_id,
                    fee_kind: *fee_kind,
                    fee_amount: *fee_amount,
                    instance_id,
                    module_id,
                    module_version,
                    wasm_hash,
                    install_target,
                    active: *active,
                }),
                DomainEvent::ModuleUpgraded {
                    upgrader_agent_id,
                    fee_kind,
                    fee_amount,
                    instance_id,
                    module_id,
                    from_module_version,
                    to_module_version,
                    wasm_hash,
                    install_target,
                    active,
                    ..
                } => ModuleInstanceRequestKind::Update(UpdatePlanInput {
                    actor_agent_id: upgrader_agent_id,
                    fee_kind: *fee_kind,
                    fee_amount: *fee_amount,
                    instance_id,
                    module_id,
                    from_module_version,
                    to_module_version,
                    wasm_hash,
                    install_target,
                    active: *active,
                    operation: "upgrade",
                    actor_label: "upgrader",
                }),
                DomainEvent::ModuleRollbackApplied {
                    operator_agent_id,
                    fee_kind,
                    fee_amount,
                    instance_id,
                    module_id,
                    from_module_version,
                    to_module_version,
                    wasm_hash,
                    install_target,
                    active,
                    ..
                } => ModuleInstanceRequestKind::Update(UpdatePlanInput {
                    actor_agent_id: operator_agent_id,
                    fee_kind: *fee_kind,
                    fee_amount: *fee_amount,
                    instance_id,
                    module_id,
                    from_module_version,
                    to_module_version,
                    wasm_hash,
                    install_target,
                    active: *active,
                    operation: "rollback",
                    actor_label: "operator",
                }),
                _ => return None,
            },
        })
    }

    /// Returns the original actor and fee inputs without changing fee policy.
    pub fn actor_fee(self) -> (&'event str, ResourceKind, i64) {
        match self.kind {
            ModuleInstanceRequestKind::Install(input) => {
                (input.actor_agent_id, input.fee_kind, input.fee_amount)
            }
            ModuleInstanceRequestKind::Update(input) => {
                (input.actor_agent_id, input.fee_kind, input.fee_amount)
            }
        }
    }

    /// Produces an allocation-free, borrowed instance plan.
    ///
    /// The lookup callback must charge any collection-specific search work
    /// through its supplied callback before reading the collection. Work and
    /// cancellation failures are the outer error; original business rejection
    /// is returned as the inner result.
    pub fn prepare_plan<'state, E>(
        self,
        now: WorldTime,
        next_module_instance_id: u64,
        mut lookup: impl FnMut(
            &str,
            &mut dyn FnMut(u64, u64) -> Result<(), E>,
        ) -> Result<Option<&'state ModuleInstanceState>, E>,
        mut work: impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<
        Result<ModuleInstancePlan<'event, 'state>, ModuleInstancePlanFailure<'event, 'state>>,
        E,
    > {
        match self.kind {
            ModuleInstanceRequestKind::Install(input) => {
                // `trim().is_empty()` and the selected borrowed source are
                // covered before either string operation runs.
                work(1, input.instance_id.len() as u64)?;
                let trimmed_instance_id = input.instance_id.trim();
                let resolved_instance_id = if trimmed_instance_id.is_empty() {
                    input.module_id
                } else {
                    trimmed_instance_id
                };
                // Charge the selected reference/scalar copies before building
                // the heapless plan, then charge before saturating arithmetic.
                work(9, 0)?;
                work(1, 0)?;
                let next_module_instance_id = next_module_instance_id.saturating_add(1);
                Ok(Ok(ModuleInstancePlan {
                    kind: ModuleInstancePlanKind::Install {
                        instance_id: resolved_instance_id,
                        module_id: input.module_id,
                        module_version: input.module_version,
                        wasm_hash: input.wasm_hash,
                        owner_agent_id: input.actor_agent_id,
                        install_target: input.install_target,
                        active: input.active,
                        installed_at: now,
                        next_module_instance_id,
                    },
                }))
            }
            ModuleInstanceRequestKind::Update(input) => {
                prepare_update_plan(input, next_module_instance_id, &mut lookup, &mut work)
            }
        }
    }
}

fn prepare_update_plan<'event, 'state, E>(
    input: UpdatePlanInput<'event>,
    next_module_instance_id: u64,
    lookup: &mut impl FnMut(
        &str,
        &mut dyn FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Option<&'state ModuleInstanceState>, E>,
    work: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<Result<ModuleInstancePlan<'event, 'state>, ModuleInstancePlanFailure<'event, 'state>>, E>
{
    let UpdatePlanInput {
        actor_agent_id,
        instance_id,
        module_id,
        from_module_version,
        to_module_version,
        wasm_hash,
        install_target,
        active,
        operation,
        actor_label,
        ..
    } = input;
    // The shared key-byte charge is the lower bound. A map-specific callback
    // can add its actual tree-search work through this same Work loan before
    // performing the lookup.
    work(1, instance_id.len() as u64)?;
    let previous = {
        let mut charge_lookup_work = |visits, bytes| work(visits, bytes);
        lookup(instance_id, &mut charge_lookup_work)?
    };
    let Some(previous) = previous else {
        return Ok(Err(ModuleInstancePlanFailure::Missing {
            operation,
            instance_id,
        }));
    };

    work(1, previous.owner_agent_id.len() as u64)?;
    work(1, actor_agent_id.len() as u64)?;
    if previous.owner_agent_id.as_str() != actor_agent_id {
        return Ok(Err(ModuleInstancePlanFailure::OwnerMismatch {
            operation,
            instance_id,
            owner_agent_id: &previous.owner_agent_id,
            actor_label,
            actor_agent_id,
        }));
    }

    work(1, previous.module_id.len() as u64)?;
    work(1, module_id.len() as u64)?;
    if previous.module_id.as_str() != module_id {
        return Ok(Err(ModuleInstancePlanFailure::ModuleIdMismatch {
            operation,
            instance_id,
            state_module_id: &previous.module_id,
            event_module_id: module_id,
        }));
    }

    work(1, previous.module_version.len() as u64)?;
    work(1, from_module_version.len() as u64)?;
    if previous.module_version.as_str() != from_module_version {
        return Ok(Err(ModuleInstancePlanFailure::FromVersionMismatch {
            operation,
            instance_id,
            state_version: &previous.module_version,
            event_from_version: from_module_version,
        }));
    }

    // These copies select borrowed event/previous fields only; no String or
    // ModuleInstanceState is created until the explicit Hot materializer.
    work(7, 0)?;
    Ok(Ok(ModuleInstancePlan {
        kind: ModuleInstancePlanKind::Update {
            instance_key: instance_id,
            previous,
            module_version: to_module_version,
            wasm_hash,
            install_target,
            active,
            next_module_instance_id,
        },
    }))
}

/// A validated read-only selection; it has no install or authorization method.
pub struct ModuleInstancePlan<'event, 'state> {
    kind: ModuleInstancePlanKind<'event, 'state>,
}

enum ModuleInstancePlanKind<'event, 'state> {
    Install {
        instance_id: &'event str,
        module_id: &'event str,
        module_version: &'event str,
        wasm_hash: &'event str,
        owner_agent_id: &'event str,
        install_target: &'event ModuleInstallTarget,
        active: bool,
        installed_at: WorldTime,
        next_module_instance_id: u64,
    },
    Update {
        instance_key: &'event str,
        previous: &'state ModuleInstanceState,
        module_version: &'event str,
        wasm_hash: &'event str,
        install_target: &'event ModuleInstallTarget,
        active: bool,
        next_module_instance_id: u64,
    },
}

#[derive(Clone, Copy)]
/// Read-only borrowed fields selected by [`ModuleInstancePlan`].
pub enum ModuleInstancePlanView<'event, 'state> {
    Install {
        instance_id: &'event str,
        module_id: &'event str,
        module_version: &'event str,
        wasm_hash: &'event str,
        owner_agent_id: &'event str,
        install_target: &'event ModuleInstallTarget,
        active: bool,
        installed_at: WorldTime,
        next_module_instance_id: u64,
    },
    Update {
        instance_key: &'event str,
        previous: &'state ModuleInstanceState,
        module_version: &'event str,
        wasm_hash: &'event str,
        install_target: &'event ModuleInstallTarget,
        active: bool,
        next_module_instance_id: u64,
    },
}

pub(super) struct MaterializedModuleInstance<'event> {
    pub(super) instance: ModuleInstanceState,
    pub(super) instance_key: &'event str,
    pub(super) target: ModuleInstallTarget,
    pub(super) next_module_instance_id: u64,
}

impl<'event, 'state> ModuleInstancePlan<'event, 'state> {
    /// Borrows the selected fields without allocating or materializing state.
    pub fn view(&self) -> ModuleInstancePlanView<'event, 'state> {
        match &self.kind {
            ModuleInstancePlanKind::Install {
                instance_id,
                module_id,
                module_version,
                wasm_hash,
                owner_agent_id,
                install_target,
                active,
                installed_at,
                next_module_instance_id,
            } => ModuleInstancePlanView::Install {
                instance_id,
                module_id,
                module_version,
                wasm_hash,
                owner_agent_id,
                install_target,
                active: *active,
                installed_at: *installed_at,
                next_module_instance_id: *next_module_instance_id,
            },
            ModuleInstancePlanKind::Update {
                instance_key,
                previous,
                module_version,
                wasm_hash,
                install_target,
                active,
                next_module_instance_id,
            } => ModuleInstancePlanView::Update {
                instance_key,
                previous,
                module_version,
                wasm_hash,
                install_target,
                active: *active,
                next_module_instance_id: *next_module_instance_id,
            },
        }
    }

    pub(super) fn materialize(self) -> MaterializedModuleInstance<'event> {
        match self.kind {
            ModuleInstancePlanKind::Install {
                instance_id,
                module_id,
                module_version,
                wasm_hash,
                owner_agent_id,
                install_target,
                active,
                installed_at,
                next_module_instance_id,
            } => MaterializedModuleInstance {
                instance: ModuleInstanceState {
                    instance_id: instance_id.to_owned(),
                    module_id: module_id.to_owned(),
                    module_version: module_version.to_owned(),
                    wasm_hash: wasm_hash.to_owned(),
                    owner_agent_id: owner_agent_id.to_owned(),
                    install_target: install_target.clone(),
                    active,
                    installed_at,
                },
                instance_key: instance_id,
                target: install_target.clone(),
                next_module_instance_id,
            },
            ModuleInstancePlanKind::Update {
                instance_key,
                previous,
                module_version,
                wasm_hash,
                install_target,
                active,
                next_module_instance_id,
            } => MaterializedModuleInstance {
                instance: ModuleInstanceState {
                    instance_id: previous.instance_id.clone(),
                    module_id: previous.module_id.clone(),
                    module_version: module_version.to_owned(),
                    wasm_hash: wasm_hash.to_owned(),
                    owner_agent_id: previous.owner_agent_id.clone(),
                    install_target: install_target.clone(),
                    active,
                    installed_at: previous.installed_at,
                },
                instance_key,
                target: install_target.clone(),
                next_module_instance_id,
            },
        }
    }
}

/// Typed original business rejection with borrowed diagnostic fields.
#[derive(Debug)]
pub enum ModuleInstancePlanFailure<'event, 'state> {
    Missing {
        operation: &'static str,
        instance_id: &'event str,
    },
    OwnerMismatch {
        operation: &'static str,
        instance_id: &'event str,
        owner_agent_id: &'state str,
        actor_label: &'static str,
        actor_agent_id: &'event str,
    },
    ModuleIdMismatch {
        operation: &'static str,
        instance_id: &'event str,
        state_module_id: &'state str,
        event_module_id: &'event str,
    },
    FromVersionMismatch {
        operation: &'static str,
        instance_id: &'event str,
        state_version: &'state str,
        event_from_version: &'event str,
    },
}

impl ModuleInstancePlanFailure<'_, '_> {
    /// Saturating UTF-8 byte bound for the legacy diagnostic.
    ///
    /// The sum saturates at `usize::MAX`, which may not be allocatable.
    pub fn maximum_display_bytes(&self) -> usize {
        self.display_parts()
            .into_iter()
            .fold(0usize, |length, part| length.saturating_add(part.len()))
    }

    fn display_parts(&self) -> [&str; 10] {
        match self {
            Self::Missing {
                operation,
                instance_id,
            } => [
                "module instance missing for ",
                operation,
                " ",
                instance_id,
                "",
                "",
                "",
                "",
                "",
                "",
            ],
            Self::OwnerMismatch {
                operation,
                instance_id,
                owner_agent_id,
                actor_label,
                actor_agent_id,
            } => [
                "module instance owner mismatch for ",
                operation,
                ": instance=",
                instance_id,
                " owner=",
                owner_agent_id,
                " ",
                actor_label,
                "=",
                actor_agent_id,
            ],
            Self::ModuleIdMismatch {
                operation,
                instance_id,
                state_module_id,
                event_module_id,
            } => [
                "module instance module_id mismatch for ",
                operation,
                ": instance=",
                instance_id,
                " state_module_id=",
                state_module_id,
                " event_module_id=",
                event_module_id,
                "",
                "",
            ],
            Self::FromVersionMismatch {
                operation,
                instance_id,
                state_version,
                event_from_version,
            } => [
                "module instance from_version mismatch for ",
                operation,
                ": instance=",
                instance_id,
                " state_version=",
                state_version,
                " event_from=",
                event_from_version,
                "",
                "",
            ],
        }
    }
}

impl fmt::Display for ModuleInstancePlanFailure<'_, '_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for part in self.display_parts() {
            fmt::Write::write_str(formatter, part)?;
        }
        Ok(())
    }
}
