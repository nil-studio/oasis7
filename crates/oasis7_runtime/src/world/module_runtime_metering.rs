use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleCallFailure, ModuleOutput};

use super::super::{ModuleManifest, ModuleRuntimeChargeEvent, WorldError, WorldEventBody};
use super::World;
use oasis7_agent_api::world_action::ResourceKind;
use std::collections::BTreeMap;

pub(in crate::world) struct ModuleRuntimeResourceShortage<'a> {
    pub(in crate::world) payer_agent_id: &'a str,
    pub(in crate::world) available_compute: i64,
    pub(in crate::world) compute_fee_amount: i64,
    pub(in crate::world) available_electricity: i64,
    pub(in crate::world) electricity_fee_amount: i64,
}

fn preflight_lookup_work<E>(
    count: usize,
    probe_bytes: usize,
    work: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<(), E> {
    let levels = u64::from(usize::BITS - count.leading_zeros());
    let comparisons = levels.saturating_mul(11).saturating_add(1);
    work(
        comparisons.saturating_add(levels),
        comparisons.saturating_mul((probe_bytes as u64).saturating_mul(2)),
    )
}

pub(super) struct PreparedModuleRuntimeCharge {
    pub(super) agents: BTreeMap<String, super::super::agent_cell::AgentCell>,
    pub(super) resources: BTreeMap<ResourceKind, i64>,
}

impl PreparedModuleRuntimeCharge {
    pub(super) fn install_infallible(self, world: &mut World) {
        world.state.agents.extend(self.agents);
        world.state.resources.extend(self.resources);
    }
}

impl World {
    /// Check the worst-case deterministic runtime charge before entering a
    /// sandbox.  The actual charge is still appended after the returned
    /// output is validated, but a caller can never spend sandbox work that
    /// the live resource account cannot afford.
    pub(super) fn check_module_runtime_resources(
        &self,
        module_id: &str,
        trace_id: &str,
        manifest: &ModuleManifest,
        input_bytes: u64,
    ) -> Result<(), ModuleCallFailure> {
        let shortage =
            self.module_runtime_resource_shortage_with_work(manifest, input_bytes, &mut |_, _| {
                Ok::<(), std::convert::Infallible>(())
            });
        let shortage = match shortage {
            Ok(value) => value,
            Err(never) => match never {},
        };
        if let Some(ModuleRuntimeResourceShortage {
            payer_agent_id,
            available_compute,
            compute_fee_amount,
            available_electricity,
            electricity_fee_amount,
        }) = shortage
        {
            return Err(ModuleCallFailure {
                module_id: module_id.to_string(),
                trace_id: trace_id.to_string(),
                code: ModuleCallErrorCode::PolicyDenied,
                detail: format!(
                    "module runtime upper-bound fee insufficient payer={} data {}/{} electricity {}/{}",
                    payer_agent_id,
                    available_compute,
                    compute_fee_amount,
                    available_electricity,
                    electricity_fee_amount
                ),
            });
        }
        Ok(())
    }

    /// Borrow the payer account and charge lookup work before accessing it.
    /// Diagnostic allocation remains the caller's responsibility.
    pub(in crate::world) fn module_runtime_resource_shortage_with_work<'a, E>(
        &'a self,
        manifest: &ModuleManifest,
        input_bytes: u64,
        work: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Option<ModuleRuntimeResourceShortage<'a>>, E> {
        self.module_runtime_resource_shortage_in_overlay(manifest, input_bytes, None, work)
    }

    pub(in crate::world) fn module_runtime_resource_shortage_in_overlay<'a, E>(
        &'a self,
        manifest: &ModuleManifest,
        input_bytes: u64,
        updates: Option<
            &std::collections::BTreeMap<
                String,
                oasis7_world_state::state::CommandAgentResourceUpdate,
            >,
        >,
        work: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Option<ModuleRuntimeResourceShortage<'a>>, E> {
        preflight_lookup_work(
            self.state.module_artifact_owners.len(),
            manifest.wasm_hash.len(),
            work,
        )?;
        let Some(payer_agent_id) = self.state.module_artifact_owners.get(&manifest.wasm_hash)
        else {
            return Ok(None);
        };
        preflight_lookup_work(self.state.agents.len(), payer_agent_id.len(), work)?;
        let Some(cell) = self.state.agents.get(payer_agent_id) else {
            return Ok(None);
        };
        let resources = if let Some(updates) = updates {
            preflight_lookup_work(updates.len(), payer_agent_id.len(), work)?;
            updates
                .get(payer_agent_id)
                .map_or(&cell.state.resources, |patch| &patch.resources)
        } else {
            &cell.state.resources
        };
        work(32, 0)?;
        let amounts = super::incremental_module_fee::upper_bound(&manifest.limits, input_bytes);
        let available_compute = resources.get(ResourceKind::Data);
        let available_electricity = resources.get(ResourceKind::Electricity);
        Ok(
            (available_compute < amounts.compute || available_electricity < amounts.electricity)
                .then_some(ModuleRuntimeResourceShortage {
                    payer_agent_id,
                    available_compute,
                    compute_fee_amount: amounts.compute,
                    available_electricity,
                    electricity_fee_amount: amounts.electricity,
                }),
        )
    }

    pub(super) fn apply_module_runtime_charge_event(
        &mut self,
        charge: &ModuleRuntimeChargeEvent,
        now: super::super::WorldTime,
    ) -> Result<(), WorldError> {
        let prepared = self.prepare_module_runtime_charge_event(charge, now)?;
        prepared.install_infallible(self);
        Ok(())
    }

    pub(super) fn prepare_module_runtime_charge_event(
        &self,
        charge: &ModuleRuntimeChargeEvent,
        now: super::super::WorldTime,
    ) -> Result<PreparedModuleRuntimeCharge, WorldError> {
        super::incremental_module_fee::validate_amounts(charge)?;
        let mut cell = self
            .state
            .agents
            .get(&charge.payer_agent_id)
            .ok_or_else(|| WorldError::AgentNotFound {
                agent_id: charge.payer_agent_id.clone(),
            })?
            .clone();
        let resources = super::incremental_module_fee::prepare_balances(
            charge,
            &mut cell.state.resources,
            |kind| self.state.resources.get(&kind).copied(),
        )?;
        cell.last_active = now;
        Ok(PreparedModuleRuntimeCharge {
            agents: BTreeMap::from([(charge.payer_agent_id.clone(), cell)]),
            resources,
        })
    }

    pub(super) fn try_charge_module_runtime(
        &mut self,
        module_id: &str,
        trace_id: &str,
        manifest: &ModuleManifest,
        input_bytes: u64,
        output: &ModuleOutput,
    ) -> Result<(), ModuleCallFailure> {
        let Some(payer_agent_id) = self
            .state
            .module_artifact_owners
            .get(manifest.wasm_hash.as_str())
            .filter(|owner| self.state.agents.contains_key(owner.as_str()))
            .cloned()
        else {
            return Ok(());
        };

        let amounts = super::incremental_module_fee::actual(input_bytes, output);
        let compute_fee_amount = amounts.compute;
        let electricity_fee_amount = amounts.electricity;
        let available_compute = self
            .state
            .agents
            .get(&payer_agent_id)
            .map(|cell| cell.state.resources.get(ResourceKind::Data))
            .unwrap_or(0);
        let available_electricity = self
            .state
            .agents
            .get(&payer_agent_id)
            .map(|cell| cell.state.resources.get(ResourceKind::Electricity))
            .unwrap_or(0);
        if available_compute < compute_fee_amount || available_electricity < electricity_fee_amount
        {
            return Err(ModuleCallFailure {
                module_id: module_id.to_string(),
                trace_id: trace_id.to_string(),
                code: ModuleCallErrorCode::PolicyDenied,
                detail: format!(
                    "module runtime fee insufficient payer={} data {}/{} electricity {}/{}",
                    payer_agent_id,
                    available_compute,
                    compute_fee_amount,
                    available_electricity,
                    electricity_fee_amount
                ),
            });
        }

        let charge = ModuleRuntimeChargeEvent {
            module_id: module_id.to_string(),
            trace_id: trace_id.to_string(),
            payer_agent_id,
            compute_fee_kind: ResourceKind::Data,
            compute_fee_amount,
            electricity_fee_kind: ResourceKind::Electricity,
            electricity_fee_amount,
            input_bytes,
            output_bytes: output.output_bytes,
            effect_count: u32::try_from(output.effects.len()).unwrap_or(u32::MAX),
            emit_count: u32::try_from(output.emits.len()).unwrap_or(u32::MAX),
        };
        self.append_event(WorldEventBody::ModuleRuntimeCharged(charge), None)
            .map_err(|err| ModuleCallFailure {
                module_id: module_id.to_string(),
                trace_id: trace_id.to_string(),
                code: ModuleCallErrorCode::PolicyDenied,
                detail: format!("module runtime fee apply failed: {err:?}"),
            })?;
        Ok(())
    }
}

#[cfg(test)]
mod preflight_tests {
    use super::*;
    use crate::{ModuleAbiContract, ModuleKind, ModuleLimits, ModuleRole};

    fn manifest() -> ModuleManifest {
        let mut limits = ModuleLimits::unbounded();
        limits.max_output_bytes = 2048;
        limits.max_effects = 1;
        limits.max_emits = 2;
        ModuleManifest {
            module_id: "module".into(),
            name: "test".into(),
            version: "1".into(),
            kind: ModuleKind::Reducer,
            role: ModuleRole::Domain,
            wasm_hash: "hash".into(),
            interface_version: "wasm-1".into(),
            exports: vec![],
            subscriptions: vec![],
            required_caps: vec![],
            artifact_identity: None,
            abi_contract: ModuleAbiContract::default(),
            limits,
        }
    }

    #[test]
    fn resource_preflight_borrows_payer_and_preserves_hot_diagnostics() {
        use crate::{AgentCell, agent_state::AgentState};
        use oasis7_agent_api::world_action::GeoPos;
        let mut world = World::new();
        let manifest = manifest();
        world
            .state
            .module_artifact_owners
            .insert("hash".into(), "payer".into());
        let mut cell = AgentCell::new(AgentState::new("payer", GeoPos::new(0, 0, 0)), 0);
        cell.state.resources.amounts.insert(ResourceKind::Data, 7);
        cell.state
            .resources
            .amounts
            .insert(ResourceKind::Electricity, 5);
        world.state.agents.insert("payer".into(), cell);
        let mut calls = 0;
        let shortage = world
            .module_runtime_resource_shortage_with_work(&manifest, 1025, &mut |_, _| {
                calls += 1;
                Ok::<_, ()>(())
            })
            .unwrap()
            .unwrap();
        assert_eq!(calls, 3);
        assert!(std::ptr::eq(
            shortage.payer_agent_id.as_ptr(),
            world.state.module_artifact_owners["hash"].as_ptr()
        ));
        assert_eq!(
            (
                shortage.available_compute,
                shortage.compute_fee_amount,
                shortage.available_electricity,
                shortage.electricity_fee_amount
            ),
            (7, 8, 5, 5)
        );
        let error = world
            .check_module_runtime_resources("module", "trace", &manifest, 1025)
            .unwrap_err();
        assert_eq!(error.code, ModuleCallErrorCode::PolicyDenied);
        assert_eq!(error.module_id, "module");
        assert_eq!(error.trace_id, "trace");
        assert_eq!(
            error.detail,
            "module runtime upper-bound fee insufficient payer=payer data 7/8 electricity 5/5"
        );
        for balance in [8, -1] {
            world
                .state
                .agents
                .get_mut("payer")
                .unwrap()
                .state
                .resources
                .amounts
                .insert(ResourceKind::Data, balance);
            let result = world
                .module_runtime_resource_shortage_with_work(&manifest, 1025, &mut |_, _| {
                    Ok::<_, ()>(())
                })
                .unwrap();
            if balance == 8 {
                assert!(result.is_none());
            } else {
                assert_eq!(result.unwrap().available_compute, -1);
            }
        }
        let mut calls = 0;
        assert!(
            world
                .module_runtime_resource_shortage_with_work(&manifest, 1025, &mut |_, _| {
                    calls += 1;
                    if calls == 3 { Err(()) } else { Ok(()) }
                })
                .is_err()
        );
        assert_eq!(calls, 3);
        assert_eq!(
            world.state.agents["payer"]
                .state
                .resources
                .get(ResourceKind::Data),
            -1
        );
    }

    #[test]
    fn resource_preflight_missing_accounts_and_work_failure() {
        let mut world = World::new();
        let manifest = manifest();
        assert!(
            world
                .module_runtime_resource_shortage_with_work(
                    &manifest,
                    1025,
                    &mut |_, _| Ok::<_, ()>(())
                )
                .unwrap()
                .is_none()
        );
        world
            .state
            .module_artifact_owners
            .insert("hash".into(), "payer".into());
        let mut visits = 0;
        assert!(
            world
                .module_runtime_resource_shortage_with_work(&manifest, 1025, &mut |_, _| {
                    visits += 1;
                    Ok::<_, ()>(())
                })
                .unwrap()
                .is_none()
        );
        assert_eq!(visits, 2);
        for fail_at in 1..=2 {
            let mut calls = 0;
            assert!(
                world
                    .module_runtime_resource_shortage_with_work(&manifest, 1025, &mut |_, _| {
                        calls += 1;
                        if calls == fail_at {
                            Err("work")
                        } else {
                            Ok(())
                        }
                    })
                    .is_err()
            );
            assert_eq!(calls, fail_at);
        }
        assert_eq!(
            world.state.module_artifact_owners.get("hash").unwrap(),
            "payer"
        );
        assert!(
            world
                .check_module_runtime_resources("module", "trace", &manifest, 1025)
                .is_ok()
        );
    }
}
