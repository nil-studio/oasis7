use super::super::{
    M1_AGENT_DEFAULT_MODULE_VERSION, M1_MEMORY_MAX_ENTRIES, M1_MEMORY_MODULE_ID,
    M1_MOBILITY_MODULE_ID, M1_POWER_MODULE_VERSION, M1_RADIATION_POWER_MODULE_ID,
    M1_SENSOR_MODULE_ID, M1_STORAGE_CARGO_MODULE_ID, M1_STORAGE_POWER_MODULE_ID,
    M1_STORAGE_POWER_MODULE_VERSION, Manifest, ModuleAbiContract, ModuleActivation,
    ModuleArtifactIdentity, ModuleChangeSet, ModuleKind, ModuleLimits, ModuleManifest,
    ModuleRegistry, ModuleRole, ModuleSubscription, ModuleSubscriptionStage, ProposalDecision,
    WorldError, util,
};
use super::World;
use super::module_runtime::ModuleSelectionSources;

const M1_BOOTSTRAP_WASM_MAX_MEM_BYTES: u64 = 64 * 1024 * 1024;
const M1_BOOTSTRAP_WASM_MAX_GAS: u64 = 2_000_000;
pub(in crate::world) const M1_STORAGE_MOVEMENT_ERA_REASON: &str = "M1 storage 0.2.0 requires event era 0; movement needs a qualified-outcome version and approved migration";

#[derive(Debug, PartialEq, Eq)]
pub(in crate::world) enum M1StorageMovementEraCheckFailure<E> {
    Work(E),
    RequiresEraZero,
}

fn charge_era_work<E, F>(
    charge: &mut F,
    visits: u64,
    bytes: u64,
) -> Result<(), M1StorageMovementEraCheckFailure<E>>
where
    F: FnMut(u64, u64) -> Result<(), E>,
{
    charge(visits, bytes).map_err(M1StorageMovementEraCheckFailure::Work)
}

fn charge_era_string_compare<E, F>(
    charge: &mut F,
    left: &str,
    right: &str,
) -> Result<(), M1StorageMovementEraCheckFailure<E>>
where
    F: FnMut(u64, u64) -> Result<(), E>,
{
    let bytes = u64::try_from(left.len().max(right.len()))
        .unwrap_or(u64::MAX)
        .saturating_mul(2);
    charge_era_work(charge, 1, bytes)
}

fn charge_era_active_lookup<E, F>(
    charge: &mut F,
    count: usize,
    key: &str,
) -> Result<(), M1StorageMovementEraCheckFailure<E>>
where
    F: FnMut(u64, u64) -> Result<(), E>,
{
    let height = (usize::BITS - count.max(1).leading_zeros()) as u64;
    let visits = (height + 2) * 12;
    let bytes = visits
        .saturating_mul(u64::try_from(key.len()).unwrap_or(u64::MAX))
        .saturating_mul(2);
    charge_era_work(charge, visits, bytes)
}

/// Shared borrowed predicate for Hot and the paid ordinary movement precheck.
/// The caller supplies the era and the latest selection view from its actual
/// Stage; this helper does not substitute a base World view.
pub(in crate::world) fn validate_m1_storage_movement_event_era_from_sources<E, F>(
    event_era: u64,
    sources: ModuleSelectionSources<'_>,
    mut charge: F,
) -> Result<(), M1StorageMovementEraCheckFailure<E>>
where
    F: FnMut(u64, u64) -> Result<(), E>,
{
    if event_era == 0 {
        return Ok(());
    }

    let mut has_instances = false;
    let mut active_v2_instance = false;
    let mut instances = sources.instances.values();
    loop {
        // Charge the iterator step before it visits an entry, including its
        // terminal `None`, so cancellation and limits precede every scan.
        charge_era_work(&mut charge, 1, 0)?;
        let Some(instance) = instances.next() else {
            break;
        };
        charge_era_string_compare(&mut charge, &instance.module_id, M1_STORAGE_POWER_MODULE_ID)?;
        if instance.module_id == M1_STORAGE_POWER_MODULE_ID {
            has_instances = true;
            if instance.active {
                charge_era_string_compare(
                    &mut charge,
                    &instance.module_version,
                    M1_STORAGE_POWER_MODULE_VERSION,
                )?;
                active_v2_instance |= instance.module_version == M1_STORAGE_POWER_MODULE_VERSION;
            }
        }
    }

    let active_v2 = if has_instances {
        active_v2_instance
    } else {
        charge_era_active_lookup(
            &mut charge,
            sources.registry.active.len(),
            M1_STORAGE_POWER_MODULE_ID,
        )?;
        match sources.registry.active.get(M1_STORAGE_POWER_MODULE_ID) {
            Some(version) => {
                charge_era_string_compare(&mut charge, version, M1_STORAGE_POWER_MODULE_VERSION)?;
                version == M1_STORAGE_POWER_MODULE_VERSION
            }
            None => false,
        }
    };
    if active_v2 {
        return Err(M1StorageMovementEraCheckFailure::RequiresEraZero);
    }
    Ok(())
}

#[cfg(test)]
#[path = "bootstrap_power_movement_era_tests.rs"]
mod era_check_tests;
#[cfg(all(test, feature = "wasmtime", feature = "test_tier_full"))]
#[path = "m1_movement_era_tests.rs"]
mod era_tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M1ScenarioBootstrapConfig {
    pub install_default_module_package: bool,
}

impl Default for M1ScenarioBootstrapConfig {
    fn default() -> Self {
        Self {
            install_default_module_package: true,
        }
    }
}

impl World {
    pub(in crate::world) fn validate_m1_storage_movement_event_era(
        &self,
    ) -> Result<(), WorldError> {
        let sources = ModuleSelectionSources {
            registry: &self.module_registry,
            instances: &self.state.module_instances,
            installed_targets: &self.state.installed_module_targets,
        };
        match validate_m1_storage_movement_event_era_from_sources(
            self.next_event_id_era,
            sources,
            |_, _| Ok::<_, std::convert::Infallible>(()),
        ) {
            Ok(()) => Ok(()),
            Err(M1StorageMovementEraCheckFailure::RequiresEraZero) => {
                Err(WorldError::ModuleChangeInvalid {
                    reason: M1_STORAGE_MOVEMENT_ERA_REASON.to_owned(),
                })
            }
            Err(M1StorageMovementEraCheckFailure::Work(never)) => match never {},
        }
    }

    pub(super) fn validate_m1_storage_activation(
        &self,
        module_id: &str,
        version: &str,
    ) -> Result<(), WorldError> {
        if module_id != M1_STORAGE_POWER_MODULE_ID || version != M1_STORAGE_POWER_MODULE_VERSION {
            return Ok(());
        }
        for (state_key, bytes) in &self.state.module_states {
            let belongs = state_key == M1_STORAGE_POWER_MODULE_ID
                || self
                    .state
                    .module_instances
                    .get(state_key)
                    .is_some_and(|instance| instance.module_id == M1_STORAGE_POWER_MODULE_ID);
            if !belongs || bytes.is_empty() {
                continue;
            }
            let compatible = serde_cbor::from_slice::<serde_json::Value>(bytes)
                .ok()
                .is_some_and(|state| {
                    let marker = state.get("last_settled_event_id");
                    marker.is_some_and(|value| value.is_null() || value.as_u64().is_some())
                        && state
                            .get("agents")
                            .and_then(serde_json::Value::as_object)
                            .is_some_and(|agents| {
                                agents.iter().all(|(agent_id, battery)| {
                                    let Some(agent) = self.state.agents.get(agent_id) else {
                                        return false;
                                    };
                                    let position_matches = battery.get("pos")
                                        == serde_json::to_value(agent.state.pos).ok().as_ref();
                                    let bounded_level = battery
                                        .get("level")
                                        .and_then(serde_json::Value::as_i64)
                                        .is_some_and(|level| (0..=12).contains(&level));
                                    position_matches && bounded_level
                                })
                            })
                });
            if !compatible {
                return Err(WorldError::ModuleChangeInvalid {
                    reason: "M1 storage 0.2.0 activation requires explicit migration of historical battery state".into(),
                });
            }
        }
        Ok(())
    }

    pub fn install_m1_power_bootstrap_modules(
        &mut self,
        actor: impl Into<String>,
    ) -> Result<(), WorldError> {
        self.validate_m1_storage_activation(
            M1_STORAGE_POWER_MODULE_ID,
            M1_STORAGE_POWER_MODULE_VERSION,
        )?;
        if let Some(entry) = self
            .builtin_release_manifest
            .module_sets
            .get("m1")
            .and_then(|entries| entries.get(M1_STORAGE_POWER_MODULE_ID))
            && entry.hash_tokens.iter().any(|token| {
                let hash = token
                    .split_once('=')
                    .map_or(token.as_str(), |(_, hash)| hash)
                    .trim();
                !crate::m1_builtin_wasm_artifact::storage_power_v2_hash_matches(hash)
            })
        {
            return Err(WorldError::ModuleChangeInvalid {
                reason: "M1 storage 0.2.0 requires an approved version-specific release artifact; selected release entry is incompatible".into(),
            });
        }
        let radiation_power_artifact =
            self.load_builtin_wasm_artifact_for_module("m1", M1_RADIATION_POWER_MODULE_ID)?;
        let storage_power_artifact =
            self.load_builtin_wasm_artifact_for_module("m1", M1_STORAGE_POWER_MODULE_ID)?;
        if !crate::m1_builtin_wasm_artifact::storage_power_v2_hash_matches(&util::sha256_hex(
            &storage_power_artifact,
        )) {
            return Err(WorldError::ModuleChangeInvalid {
                reason: "M1 storage 0.2.0 selected an incompatible artifact".into(),
            });
        }
        let actor = actor.into();
        let mut changes = ModuleChangeSet::default();

        ensure_bootstrap_module(
            self,
            &mut changes,
            M1_RADIATION_POWER_MODULE_ID,
            &radiation_power_artifact,
            M1_POWER_MODULE_VERSION,
            "m1",
            m1_radiation_power_manifest,
        )?;
        ensure_bootstrap_module(
            self,
            &mut changes,
            M1_STORAGE_POWER_MODULE_ID,
            &storage_power_artifact,
            M1_STORAGE_POWER_MODULE_VERSION,
            "m1",
            m1_storage_power_manifest,
        )?;

        if changes.is_empty() {
            return Ok(());
        }

        let mut content = serde_json::Map::new();
        content.insert(
            "module_changes".to_string(),
            serde_json::to_value(&changes)?,
        );
        let manifest = Manifest {
            version: self.manifest.version.saturating_add(1),
            content: serde_json::Value::Object(content),
        };

        let proposal_id = self.propose_manifest_update(manifest, actor.clone())?;
        self.shadow_proposal(proposal_id)?;
        self.approve_proposal(proposal_id, actor.clone(), ProposalDecision::Approve)?;
        self.apply_proposal(proposal_id)?;

        Ok(())
    }

    pub fn install_m1_scenario_bootstrap_modules(
        &mut self,
        actor: impl Into<String>,
        config: M1ScenarioBootstrapConfig,
    ) -> Result<(), WorldError> {
        let actor = actor.into();
        self.install_m1_power_bootstrap_modules(actor.clone())?;
        if config.install_default_module_package {
            self.install_m1_agent_default_modules(actor)?;
        }
        Ok(())
    }

    pub fn install_m1_agent_default_modules(
        &mut self,
        actor: impl Into<String>,
    ) -> Result<(), WorldError> {
        let sensor_artifact =
            self.load_builtin_wasm_artifact_for_module("m1", M1_SENSOR_MODULE_ID)?;
        let mobility_artifact =
            self.load_builtin_wasm_artifact_for_module("m1", M1_MOBILITY_MODULE_ID)?;
        let memory_artifact =
            self.load_builtin_wasm_artifact_for_module("m1", M1_MEMORY_MODULE_ID)?;
        let storage_cargo_artifact =
            self.load_builtin_wasm_artifact_for_module("m1", M1_STORAGE_CARGO_MODULE_ID)?;
        let actor = actor.into();
        let mut changes = ModuleChangeSet::default();

        ensure_bootstrap_module(
            self,
            &mut changes,
            M1_SENSOR_MODULE_ID,
            &sensor_artifact,
            M1_AGENT_DEFAULT_MODULE_VERSION,
            "m1",
            m1_sensor_manifest,
        )?;
        ensure_bootstrap_module(
            self,
            &mut changes,
            M1_MOBILITY_MODULE_ID,
            &mobility_artifact,
            M1_AGENT_DEFAULT_MODULE_VERSION,
            "m1",
            m1_mobility_manifest,
        )?;
        ensure_bootstrap_module(
            self,
            &mut changes,
            M1_MEMORY_MODULE_ID,
            &memory_artifact,
            M1_AGENT_DEFAULT_MODULE_VERSION,
            "m1",
            m1_memory_manifest,
        )?;
        ensure_bootstrap_module(
            self,
            &mut changes,
            M1_STORAGE_CARGO_MODULE_ID,
            &storage_cargo_artifact,
            M1_AGENT_DEFAULT_MODULE_VERSION,
            "m1",
            m1_storage_cargo_manifest,
        )?;

        if changes.is_empty() {
            return Ok(());
        }

        let mut content = serde_json::Map::new();
        content.insert(
            "module_changes".to_string(),
            serde_json::to_value(&changes)?,
        );
        let manifest = Manifest {
            version: self.manifest.version.saturating_add(1),
            content: serde_json::Value::Object(content),
        };

        let proposal_id = self.propose_manifest_update(manifest, actor.clone())?;
        self.shadow_proposal(proposal_id)?;
        self.approve_proposal(proposal_id, actor.clone(), ProposalDecision::Approve)?;
        self.apply_proposal(proposal_id)?;

        Ok(())
    }
}

fn ensure_bootstrap_module(
    world: &mut World,
    changes: &mut ModuleChangeSet,
    module_id: &str,
    artifact: &[u8],
    version: &str,
    module_set: &str,
    make_manifest: fn(String, ModuleArtifactIdentity) -> ModuleManifest,
) -> Result<(), WorldError> {
    if world
        .module_registry
        .active
        .get(module_id)
        .is_some_and(|active_version| active_version == version)
    {
        return Ok(());
    }

    let record_key = ModuleRegistry::record_key(module_id, version);
    if !world.module_registry.records.contains_key(&record_key) {
        let wasm_hash = util::sha256_hex(artifact);
        world.register_module_artifact(wasm_hash.clone(), artifact)?;
        let identity =
            world.resolve_builtin_module_artifact_identity(module_set, module_id, &wasm_hash)?;
        changes.register.push(make_manifest(wasm_hash, identity));
    }

    changes.activate.push(ModuleActivation {
        module_id: module_id.to_string(),
        version: version.to_string(),
    });

    Ok(())
}

fn m1_radiation_power_manifest(
    wasm_hash: String,
    artifact_identity: ModuleArtifactIdentity,
) -> ModuleManifest {
    ModuleManifest {
        module_id: M1_RADIATION_POWER_MODULE_ID.to_string(),
        name: "M1RadiationPower".to_string(),
        version: M1_POWER_MODULE_VERSION.to_string(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Domain,
        wasm_hash: wasm_hash.clone(),
        interface_version: "wasm-1".to_string(),
        abi_contract: ModuleAbiContract::default(),
        exports: vec!["reduce".to_string()],
        subscriptions: vec![
            ModuleSubscription {
                event_kinds: vec![
                    "domain.agent_registered".to_string(),
                    "domain.agent_moved".to_string(),
                ],
                action_kinds: Vec::new(),
                stage: Some(ModuleSubscriptionStage::PostEvent),
                filters: None,
            },
            ModuleSubscription {
                event_kinds: Vec::new(),
                action_kinds: vec!["action.*".to_string()],
                stage: Some(ModuleSubscriptionStage::PreAction),
                filters: None,
            },
        ],
        required_caps: Vec::new(),
        artifact_identity: Some(artifact_identity),
        limits: ModuleLimits {
            max_mem_bytes: M1_BOOTSTRAP_WASM_MAX_MEM_BYTES,
            max_gas: M1_BOOTSTRAP_WASM_MAX_GAS,
            max_call_rate: 32,
            max_output_bytes: 4096,
            max_effects: 0,
            max_emits: 1,
        },
    }
}

fn m1_storage_power_manifest(
    wasm_hash: String,
    artifact_identity: ModuleArtifactIdentity,
) -> ModuleManifest {
    ModuleManifest {
        module_id: M1_STORAGE_POWER_MODULE_ID.to_string(),
        name: "M1StoragePower".to_string(),
        version: M1_STORAGE_POWER_MODULE_VERSION.to_string(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Body,
        wasm_hash: wasm_hash.clone(),
        interface_version: "wasm-1".to_string(),
        abi_contract: ModuleAbiContract::default(),
        exports: vec!["reduce".to_string()],
        subscriptions: vec![
            ModuleSubscription {
                event_kinds: vec![
                    "domain.agent_registered".to_string(),
                    "domain.agent_moved".to_string(),
                ],
                action_kinds: Vec::new(),
                stage: Some(ModuleSubscriptionStage::PostEvent),
                filters: None,
            },
            ModuleSubscription {
                event_kinds: Vec::new(),
                action_kinds: vec!["action.move_agent".to_string()],
                stage: Some(ModuleSubscriptionStage::PreAction),
                filters: None,
            },
        ],
        required_caps: Vec::new(),
        artifact_identity: Some(artifact_identity),
        limits: ModuleLimits {
            max_mem_bytes: M1_BOOTSTRAP_WASM_MAX_MEM_BYTES,
            max_gas: M1_BOOTSTRAP_WASM_MAX_GAS,
            max_call_rate: 64,
            max_output_bytes: 4096,
            max_effects: 0,
            max_emits: 1,
        },
    }
}

fn m1_sensor_manifest(
    wasm_hash: String,
    artifact_identity: ModuleArtifactIdentity,
) -> ModuleManifest {
    ModuleManifest {
        module_id: M1_SENSOR_MODULE_ID.to_string(),
        name: "M1SensorBasic".to_string(),
        version: M1_AGENT_DEFAULT_MODULE_VERSION.to_string(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Body,
        wasm_hash: wasm_hash.clone(),
        interface_version: "wasm-1".to_string(),
        abi_contract: ModuleAbiContract::default(),
        exports: vec!["reduce".to_string()],
        subscriptions: vec![
            ModuleSubscription {
                event_kinds: vec![
                    "domain.agent_registered".to_string(),
                    "domain.agent_moved".to_string(),
                ],
                action_kinds: Vec::new(),
                stage: Some(ModuleSubscriptionStage::PostEvent),
                filters: None,
            },
            ModuleSubscription {
                event_kinds: Vec::new(),
                action_kinds: vec!["action.query_observation".to_string()],
                stage: Some(ModuleSubscriptionStage::PreAction),
                filters: None,
            },
        ],
        required_caps: Vec::new(),
        artifact_identity: Some(artifact_identity),
        limits: ModuleLimits {
            max_mem_bytes: M1_BOOTSTRAP_WASM_MAX_MEM_BYTES,
            max_gas: M1_BOOTSTRAP_WASM_MAX_GAS,
            max_call_rate: 32,
            max_output_bytes: 4096,
            max_effects: 0,
            max_emits: 1,
        },
    }
}

fn m1_mobility_manifest(
    wasm_hash: String,
    artifact_identity: ModuleArtifactIdentity,
) -> ModuleManifest {
    ModuleManifest {
        module_id: M1_MOBILITY_MODULE_ID.to_string(),
        name: "M1MobilityBasic".to_string(),
        version: M1_AGENT_DEFAULT_MODULE_VERSION.to_string(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Body,
        wasm_hash: wasm_hash.clone(),
        interface_version: "wasm-1".to_string(),
        abi_contract: ModuleAbiContract::default(),
        exports: vec!["reduce".to_string()],
        subscriptions: vec![
            ModuleSubscription {
                event_kinds: vec![
                    "domain.agent_registered".to_string(),
                    "domain.agent_moved".to_string(),
                ],
                action_kinds: Vec::new(),
                stage: Some(ModuleSubscriptionStage::PostEvent),
                filters: None,
            },
            ModuleSubscription {
                event_kinds: Vec::new(),
                action_kinds: vec!["action.move_agent".to_string()],
                stage: Some(ModuleSubscriptionStage::PreAction),
                filters: None,
            },
        ],
        required_caps: Vec::new(),
        artifact_identity: Some(artifact_identity),
        limits: ModuleLimits {
            max_mem_bytes: M1_BOOTSTRAP_WASM_MAX_MEM_BYTES,
            max_gas: M1_BOOTSTRAP_WASM_MAX_GAS,
            max_call_rate: 32,
            max_output_bytes: 4096,
            max_effects: 0,
            max_emits: 1,
        },
    }
}

fn m1_memory_manifest(
    wasm_hash: String,
    artifact_identity: ModuleArtifactIdentity,
) -> ModuleManifest {
    ModuleManifest {
        module_id: M1_MEMORY_MODULE_ID.to_string(),
        name: "M1MemoryCore".to_string(),
        version: M1_AGENT_DEFAULT_MODULE_VERSION.to_string(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::AgentInternal,
        wasm_hash: wasm_hash.clone(),
        interface_version: "wasm-1".to_string(),
        abi_contract: ModuleAbiContract::default(),
        exports: vec!["reduce".to_string()],
        subscriptions: vec![ModuleSubscription {
            event_kinds: vec!["domain.*".to_string()],
            action_kinds: Vec::new(),
            stage: Some(ModuleSubscriptionStage::PostEvent),
            filters: None,
        }],
        required_caps: Vec::new(),
        artifact_identity: Some(artifact_identity),
        limits: ModuleLimits {
            max_mem_bytes: M1_BOOTSTRAP_WASM_MAX_MEM_BYTES,
            max_gas: M1_BOOTSTRAP_WASM_MAX_GAS,
            max_call_rate: 64,
            max_output_bytes: 8 * 1024,
            max_effects: 0,
            max_emits: 0,
        },
    }
}

fn m1_storage_cargo_manifest(
    wasm_hash: String,
    artifact_identity: ModuleArtifactIdentity,
) -> ModuleManifest {
    let max_output = (M1_MEMORY_MAX_ENTRIES as u64).saturating_mul(64).max(4096);
    ModuleManifest {
        module_id: M1_STORAGE_CARGO_MODULE_ID.to_string(),
        name: "M1StorageCargo".to_string(),
        version: M1_AGENT_DEFAULT_MODULE_VERSION.to_string(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Body,
        wasm_hash: wasm_hash.clone(),
        interface_version: "wasm-1".to_string(),
        abi_contract: ModuleAbiContract::default(),
        exports: vec!["reduce".to_string()],
        subscriptions: vec![ModuleSubscription {
            event_kinds: vec![
                "domain.body_interface_expanded".to_string(),
                "domain.body_interface_expand_rejected".to_string(),
            ],
            action_kinds: Vec::new(),
            stage: Some(ModuleSubscriptionStage::PostEvent),
            filters: None,
        }],
        required_caps: Vec::new(),
        artifact_identity: Some(artifact_identity),
        limits: ModuleLimits {
            max_mem_bytes: M1_BOOTSTRAP_WASM_MAX_MEM_BYTES,
            max_gas: M1_BOOTSTRAP_WASM_MAX_GAS,
            max_call_rate: 64,
            max_output_bytes: max_output,
            max_effects: 0,
            max_emits: 0,
        },
    }
}
