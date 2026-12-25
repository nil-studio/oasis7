//! Closed module lifecycle DATA owners. No registry/activity/artifact authority.
use super::*;

/// Complete original value; graph is destroyed before its actual fee.
pub struct OwnedTickModuleRecord {
    value: Option<oasis7_wasm_abi::ModuleRecord>,
    fee: MemoryReservation,
}
impl OwnedTickModuleRecord {
    pub fn value(&self) -> &oasis7_wasm_abi::ModuleRecord {
        self.value.as_ref().expect("owned module value")
    }
    pub fn uses_budget(&self, budget: &oasis7_proto::memory_budget::MemoryBudget) -> bool {
        self.fee.uses_budget(budget)
    }
    /// Only an unread empty prepared slot; all checks precede the move.
    pub fn prepare_into_slot(
        mut self,
        slot: &mut Option<oasis7_wasm_abi::ModuleRecord>,
        fee: &mut MemoryReservation,
    ) -> Result<()> {
        if slot.is_some() {
            return Err(ControlPageError::Invalid(
                "module value destination not empty",
            ));
        }
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        *slot = self.value.take();
        Ok(())
    }
}
impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    pub fn clone_tick_module_record_graph(
        &mut self,
        source: &oasis7_wasm_abi::ModuleRecord,
        maximum: usize,
    ) -> Result<OwnedTickModuleRecord> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let dynamic = children::<false, _, _>(
                source,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let fee = reserve(
                ctx,
                add(size_of::<oasis7_wasm_abi::ModuleRecord>(), dynamic)?,
                maximum,
            )?;
            Ok(OwnedTickModuleRecord {
                value: Some(source.clone()),
                fee,
            })
        })
    }
    pub fn construct_tick_module_record(
        &mut self,
        parts: ModuleRecordParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickModuleRecord> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let dynamic = parts.allocation(
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let fee = reserve(
                ctx,
                add(size_of::<oasis7_wasm_abi::ModuleRecord>(), dynamic)?,
                maximum,
            )?;
            Ok(OwnedTickModuleRecord {
                value: Some(parts.build()),
                fee,
            })
        })
    }
    /// Visits actual retained storage only, never reserves an unknown source.
    pub fn visit_tick_module_record_drop_source(
        &mut self,
        source: &oasis7_wasm_abi::ModuleRecord,
        depth: usize,
    ) -> Result<()> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let _ = children::<true, _, _>(
                source,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                depth,
            )?;
            Ok(())
        })
    }
}

/// Complete original value; graph is destroyed before its actual fee.
pub struct OwnedTickModuleInstance {
    value: Option<crate::state::ModuleInstanceState>,
    fee: MemoryReservation,
}
impl OwnedTickModuleInstance {
    pub fn value(&self) -> &crate::state::ModuleInstanceState {
        self.value.as_ref().expect("owned module value")
    }
    pub fn uses_budget(&self, budget: &oasis7_proto::memory_budget::MemoryBudget) -> bool {
        self.fee.uses_budget(budget)
    }
    /// Only an unread empty prepared slot; all checks precede the move.
    pub fn prepare_into_slot(
        mut self,
        slot: &mut Option<crate::state::ModuleInstanceState>,
        fee: &mut MemoryReservation,
    ) -> Result<()> {
        if slot.is_some() {
            return Err(ControlPageError::Invalid(
                "module value destination not empty",
            ));
        }
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        *slot = self.value.take();
        Ok(())
    }
}
impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    pub fn clone_tick_module_instance_graph(
        &mut self,
        source: &crate::state::ModuleInstanceState,
        maximum: usize,
    ) -> Result<OwnedTickModuleInstance> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let dynamic = children::<false, _, _>(
                source,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let fee = reserve(
                ctx,
                add(size_of::<crate::state::ModuleInstanceState>(), dynamic)?,
                maximum,
            )?;
            Ok(OwnedTickModuleInstance {
                value: Some(source.clone()),
                fee,
            })
        })
    }
    pub fn construct_tick_module_instance(
        &mut self,
        parts: ModuleInstanceStateParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickModuleInstance> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let dynamic = parts.allocation(
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let fee = reserve(
                ctx,
                add(size_of::<crate::state::ModuleInstanceState>(), dynamic)?,
                maximum,
            )?;
            Ok(OwnedTickModuleInstance {
                value: Some(parts.build()),
                fee,
            })
        })
    }
    /// Visits actual retained storage only, never reserves an unknown source.
    pub fn visit_tick_module_instance_drop_source(
        &mut self,
        source: &crate::state::ModuleInstanceState,
        depth: usize,
    ) -> Result<()> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let _ = children::<true, _, _>(
                source,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                depth,
            )?;
            Ok(())
        })
    }
}

/// Complete original value; graph is destroyed before its actual fee.
pub struct OwnedTickModuleInstallTarget {
    value: Option<oasis7_agent_api::world_action::ModuleInstallTarget>,
    fee: MemoryReservation,
}
impl OwnedTickModuleInstallTarget {
    pub fn value(&self) -> &oasis7_agent_api::world_action::ModuleInstallTarget {
        self.value.as_ref().expect("owned module value")
    }
    pub fn uses_budget(&self, budget: &oasis7_proto::memory_budget::MemoryBudget) -> bool {
        self.fee.uses_budget(budget)
    }
    /// Only an unread empty prepared slot; all checks precede the move.
    pub fn prepare_into_slot(
        mut self,
        slot: &mut Option<oasis7_agent_api::world_action::ModuleInstallTarget>,
        fee: &mut MemoryReservation,
    ) -> Result<()> {
        if slot.is_some() {
            return Err(ControlPageError::Invalid(
                "module value destination not empty",
            ));
        }
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        *slot = self.value.take();
        Ok(())
    }
}
impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    pub fn clone_tick_module_install_target_graph(
        &mut self,
        source: &oasis7_agent_api::world_action::ModuleInstallTarget,
        maximum: usize,
    ) -> Result<OwnedTickModuleInstallTarget> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let dynamic = children::<false, _, _>(
                source,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let fee = reserve(
                ctx,
                add(
                    size_of::<oasis7_agent_api::world_action::ModuleInstallTarget>(),
                    dynamic,
                )?,
                maximum,
            )?;
            Ok(OwnedTickModuleInstallTarget {
                value: Some(source.clone()),
                fee,
            })
        })
    }
    pub fn construct_tick_module_install_target(
        &mut self,
        parts: ModuleInstallTargetParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickModuleInstallTarget> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let dynamic = parts.allocation(
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let fee = reserve(
                ctx,
                add(
                    size_of::<oasis7_agent_api::world_action::ModuleInstallTarget>(),
                    dynamic,
                )?,
                maximum,
            )?;
            Ok(OwnedTickModuleInstallTarget {
                value: Some(parts.build()),
                fee,
            })
        })
    }
    /// Visits actual retained storage only, never reserves an unknown source.
    pub fn visit_tick_module_install_target_drop_source(
        &mut self,
        source: &oasis7_agent_api::world_action::ModuleInstallTarget,
        depth: usize,
    ) -> Result<()> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let _ = children::<true, _, _>(
                source,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                depth,
            )?;
            Ok(())
        })
    }
}

/// Complete original value; graph is destroyed before its actual fee.
pub struct OwnedTickModuleAdmissionFreeze {
    value: Option<crate::state::ModuleAdmissionFreeze>,
    fee: MemoryReservation,
}
impl OwnedTickModuleAdmissionFreeze {
    pub fn value(&self) -> &crate::state::ModuleAdmissionFreeze {
        self.value.as_ref().expect("owned module value")
    }
    pub fn uses_budget(&self, budget: &oasis7_proto::memory_budget::MemoryBudget) -> bool {
        self.fee.uses_budget(budget)
    }
    /// Only an unread empty prepared slot; all checks precede the move.
    pub fn prepare_into_slot(
        mut self,
        slot: &mut Option<crate::state::ModuleAdmissionFreeze>,
        fee: &mut MemoryReservation,
    ) -> Result<()> {
        if slot.is_some() {
            return Err(ControlPageError::Invalid(
                "module value destination not empty",
            ));
        }
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        *slot = self.value.take();
        Ok(())
    }
}
impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    pub fn clone_tick_module_admission_freeze_graph(
        &mut self,
        source: &crate::state::ModuleAdmissionFreeze,
        maximum: usize,
    ) -> Result<OwnedTickModuleAdmissionFreeze> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let dynamic = children::<false, _, _>(
                source,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let fee = reserve(
                ctx,
                add(size_of::<crate::state::ModuleAdmissionFreeze>(), dynamic)?,
                maximum,
            )?;
            Ok(OwnedTickModuleAdmissionFreeze {
                value: Some(source.clone()),
                fee,
            })
        })
    }
    pub fn construct_tick_module_admission_freeze(
        &mut self,
        parts: ModuleAdmissionFreezeParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickModuleAdmissionFreeze> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let dynamic = parts.allocation(
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let fee = reserve(
                ctx,
                add(size_of::<crate::state::ModuleAdmissionFreeze>(), dynamic)?,
                maximum,
            )?;
            Ok(OwnedTickModuleAdmissionFreeze {
                value: Some(parts.build()),
                fee,
            })
        })
    }
    /// Visits actual retained storage only, never reserves an unknown source.
    pub fn visit_tick_module_admission_freeze_drop_source(
        &mut self,
        source: &crate::state::ModuleAdmissionFreeze,
        depth: usize,
    ) -> Result<()> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let _ = children::<true, _, _>(
                source,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                depth,
            )?;
            Ok(())
        })
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "module_values_tests.rs"]
mod tests;
