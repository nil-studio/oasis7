//! Sparse, owned instance lifecycle state prepared before any canonical write.
use super::*;
use serde::ser::SerializeMap;

#[path = "module_instance_transition/instance_plan.rs"]
mod instance_plan;
pub use instance_plan::{
    ModuleInstancePlan, ModuleInstancePlanFailure, ModuleInstancePlanView, ModuleInstanceRequest,
};
#[path = "module_instance_transition/action_fee_plan.rs"]
mod action_fee_plan;
pub use action_fee_plan::{
    ModuleActionFeeFailure, ModuleActionFeePlan, ModuleActionFeeRequest, ModuleActionFeeWork,
    prepare_module_action_fee_plan,
};
#[cfg(test)]
#[path = "module_instance_transition/action_fee_plan_tests.rs"]
mod action_fee_plan_tests;
#[cfg(test)]
#[path = "module_instance_transition/instance_plan_tests.rs"]
mod instance_plan_tests;

#[derive(Debug)]
pub struct PreparedModuleInstance {
    event: DomainEvent,
    pub agents: BTreeMap<String, AgentCell>,
    pub resources: BTreeMap<ResourceKind, i64>,
    instance: ModuleInstanceState,
    instance_key: String,
    target: ModuleInstallTarget,
    next_instance_id: u64,
    world_materials: BTreeMap<String, i64>,
    admission_freeze: Option<(String, ModuleAdmissionFreeze)>,
}

impl PreparedModuleInstance {
    pub fn matches_event(&self, event: &DomainEvent) -> bool {
        &self.event == event
    }

    pub fn routed_agents(&self) -> BTreeMap<String, AgentCell> {
        let mut agents = self.agents.clone();
        if let Some(agent_id) = self.event.agent_id()
            && let Some(cell) = agents.get_mut(agent_id)
        {
            cell.mailbox.push_back(self.event.clone());
        }
        agents
    }

    pub fn install_infallible(self, state: &mut WorldState) {
        state.agents.extend(self.agents);
        state.resources.extend(self.resources);
        state
            .installed_module_targets
            .insert(self.instance.module_id.clone(), self.target);
        state
            .module_instances
            .insert(self.instance_key, self.instance);
        state.next_module_instance_id = self.next_instance_id;
        if let Some((key, marker)) = self.admission_freeze {
            state.module_admission_freezes.entry(key).or_insert(marker);
        }
        state.materials = self.world_materials.clone();
        state
            .material_ledgers
            .insert(MaterialLedgerId::world(), self.world_materials);
    }

    pub fn serialize_fields<S: serde::ser::SerializeStruct>(
        &self,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        output.serialize_field(
            "module_instances",
            &SingleEntryProjection {
                base: &state.module_instances,
                key: &self.instance_key,
                value: &self.instance,
            },
        )?;
        if let Some((key, marker)) = &self.admission_freeze {
            output.serialize_field(
                "module_admission_freezes",
                &SingleEntryProjection {
                    base: &state.module_admission_freezes,
                    key,
                    value: marker,
                },
            )?;
        } else if !state.module_admission_freezes.is_empty() {
            output.serialize_field("module_admission_freezes", &state.module_admission_freezes)?;
        }
        Ok(())
    }

    pub fn has_admission_freeze(&self) -> bool {
        self.admission_freeze.is_some()
    }

    pub fn serialize_target_fields<S: serde::ser::SerializeStruct>(
        &self,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        output.serialize_field(
            "installed_module_targets",
            &SingleEntryProjection {
                base: &state.installed_module_targets,
                key: &self.instance.module_id,
                value: &self.target,
            },
        )?;
        output.serialize_field("next_module_instance_id", &self.next_instance_id)
    }

    pub fn serialize_material_fields<S: serde::ser::SerializeStruct>(
        &self,
        state: &WorldState,
        output: &mut S,
    ) -> Result<(), S::Error> {
        output.serialize_field("materials", &self.world_materials)?;
        output.serialize_field(
            "material_ledgers",
            &SingleEntryProjection {
                base: &state.material_ledgers,
                key: &MaterialLedgerId::world(),
                value: &self.world_materials,
            },
        )
    }
}

/// Ordered map replacement/insertion borrowing all unaffected entries.
struct SingleEntryProjection<'a, K, V> {
    base: &'a BTreeMap<K, V>,
    key: &'a K,
    value: &'a V,
}

impl<K: Ord + Serialize, V: Serialize> Serialize for SingleEntryProjection<'_, K, V> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(
            self.base.len() + usize::from(!self.base.contains_key(self.key)),
        ))?;
        let mut inserted = false;
        for (key, value) in self.base {
            if !inserted && key >= self.key {
                map.serialize_entry(self.key, self.value)?;
                inserted = true;
            }
            if key != self.key {
                map.serialize_entry(key, value)?;
            }
        }
        if !inserted {
            map.serialize_entry(self.key, self.value)?;
        }
        map.end()
    }
}

impl WorldState {
    fn prepare_module_action_fee(
        &self,
        agent_id: &str,
        fee_kind: ResourceKind,
        fee_amount: i64,
        now: WorldTime,
    ) -> Result<(AgentCell, BTreeMap<ResourceKind, i64>), WorldError> {
        let mut cell = None;
        let planned = prepare_module_action_fee_plan(
            ModuleActionFeeRequest {
                agent_id,
                fee_kind,
                fee_amount,
                now,
            },
            |_| Ok::<_, std::convert::Infallible>(()),
            |id| {
                let Some(source) = self.agents.get(id) else {
                    return Ok(None);
                };
                // Preserve the original full-cell clone phase: after the
                // nonnegative check and actor lookup, before debit validation.
                cell = Some(source.clone());
                Ok(Some(&source.state.resources))
            },
            |kind| Ok(self.resources.get(&kind).copied().unwrap_or(0)),
        );
        let plan = match planned {
            Ok(Ok(plan)) => plan,
            Ok(Err(failure)) => return Err(failure.into_world_error()),
            Err(never) => match never {},
        };
        let cell = cell.expect("a successful module action fee has an actor cell");
        action_fee_plan::apply_hot_module_action_fee_plan(cell, plan)
    }

    pub fn prepare_module_instance_event(
        &self,
        event: &DomainEvent,
        now: WorldTime,
    ) -> Result<PreparedModuleInstance, WorldError> {
        self.prepare_module_instance_event_with_registry(event, now, None)
    }

    pub fn prepare_module_instance_event_with_registry(
        &self,
        event: &DomainEvent,
        now: WorldTime,
        registry: Option<&oasis7_wasm_abi::ModuleRegistry>,
    ) -> Result<PreparedModuleInstance, WorldError> {
        let request =
            instance_plan::ModuleInstanceRequest::try_from_event(event).unwrap_or_else(|| {
                unreachable!("module instance preparation requires a lifecycle event")
            });
        let (agent_id, fee_kind, fee_amount) = request.actor_fee();
        let (cell, resources) =
            self.prepare_module_action_fee(agent_id, fee_kind, fee_amount, now)?;
        let plan_result = match request.prepare_plan(
            now,
            self.next_module_instance_id,
            |instance_id, _work| {
                Ok::<_, std::convert::Infallible>(self.module_instances.get(instance_id))
            },
            |_, _| Ok::<_, std::convert::Infallible>(()),
        ) {
            Ok(result) => result,
            Err(never) => match never {},
        };
        let plan = plan_result.map_err(|failure| WorldError::ResourceBalanceInvalid {
            reason: failure.to_string(),
        })?;
        let planned = plan.materialize();
        let instance = planned.instance;
        let target = planned.target;
        let next_instance_id = planned.next_module_instance_id;
        let world_materials = self
            .material_ledgers
            .get(&MaterialLedgerId::world())
            .filter(|ledger| !ledger.is_empty())
            .unwrap_or(&self.materials)
            .clone();
        let instance_key = planned.instance_key.to_owned();
        let admission_freeze = match event {
            DomainEvent::ModuleRollbackApplied {
                module_id,
                from_module_version,
                from_wasm_hash: Some(hash),
                from_release_request_id,
                proposal_id,
                ..
            } => {
                let previous = &self.module_instances[&instance_key];
                let source_hash = if previous.wasm_hash.is_empty() {
                    registry
                        .and_then(|registry| {
                            registry
                                .records
                                .get(&oasis7_wasm_abi::ModuleRegistry::record_key(
                                    &previous.module_id,
                                    &previous.module_version,
                                ))
                        })
                        .map(|record| record.manifest.wasm_hash.as_str())
                } else {
                    Some(previous.wasm_hash.as_str())
                };
                if hash.is_empty() || source_hash != Some(hash.as_str()) {
                    return Err(WorldError::ResourceBalanceInvalid {
                        reason: "rollback FROM artifact identity mismatch".into(),
                    });
                }
                let key = ModuleAdmissionFreeze::key(module_id, from_module_version, hash);
                let marker = self
                    .module_admission_freezes
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| ModuleAdmissionFreeze {
                        module_id: module_id.clone(),
                        module_version: from_module_version.clone(),
                        wasm_hash: hash.clone(),
                        rollback_proposal_id: *proposal_id,
                        source_release_request_id: *from_release_request_id,
                        reason: "rollback_stop_new_admission".into(),
                    });
                Some((key, marker))
            }
            _ => None,
        };
        Ok(PreparedModuleInstance {
            event: event.clone(),
            agents: BTreeMap::from([(agent_id.to_owned(), cell)]),
            resources,
            instance,
            instance_key,
            target,
            next_instance_id,
            world_materials,
            admission_freeze,
        })
    }
}
