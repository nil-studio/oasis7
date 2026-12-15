//! Candidate-only checks for the existing immutable module manifest.
//! This module does not authenticate a plan, an activation, or a system instance.

use oasis7_wasm_abi::{
    ModuleKind, ModuleManifest, ModuleRole,
    rule_plan::{RuleDescriptorRefV1, RuleHashV1, RuleNodeV1, RulePlanV1, rule_hash_hex_v1},
};

use super::World;
use crate::modules::ModuleRegistry;
use crate::util::{hash_json, sha256_hex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NodeManifestError {
    Identity,
    ManifestHash,
    UnsupportedContract,
    Limits,
    MissingInstance,
    MissingManifest,
    MissingArtifact,
    ArtifactLimit,
    ArtifactHash,
    DescriptorMismatch,
    MeteringMismatch,
    SystemMismatch,
    PlanShape,
    PlanLimit,
}

/// Compare a node's declared immutable identity with a resolved manifest.
/// A successful comparison is deliberately not an execution capability.
/// The caller must separately resolve the authoritative active system instance,
/// activation, descriptor and metering schedule, and verify the artifact bytes.
pub(super) fn check_node_manifest(
    node: &RuleNodeV1,
    manifest: &ModuleManifest,
) -> Result<(), NodeManifestError> {
    if node.module_id != manifest.module_id
        || node.module_version != manifest.version
        || node.interface_version != manifest.interface_version
        || manifest.wasm_hash != rule_hash_hex_v1(&node.wasm_hash)
    {
        return Err(NodeManifestError::Identity);
    }
    if hash_json(manifest).map_err(|_| NodeManifestError::ManifestHash)?
        != rule_hash_hex_v1(&node.module_manifest_hash)
    {
        return Err(NodeManifestError::ManifestHash);
    }
    if manifest.interface_version != "wasm-1"
        || manifest.kind != ModuleKind::Pure
        || manifest.role != ModuleRole::Domain
        || !manifest.exports.iter().any(|export| export == "call")
        || !manifest.subscriptions.is_empty()
        || !manifest.required_caps.is_empty()
        || !manifest.abi_contract.cap_slots.is_empty()
        || !manifest.abi_contract.policy_hooks.is_empty()
        || manifest.abi_contract.gameplay.is_some()
        || !manifest.abi_contract.declarations.is_empty()
    {
        return Err(NodeManifestError::UnsupportedContract);
    }
    if manifest.limits.max_gas == 0
        || manifest.limits.max_call_rate == 0
        || manifest.limits.max_emits == 0
    {
        return Err(NodeManifestError::Limits);
    }
    Ok(())
}

/// Compare the references against independently resolved inputs. This does
/// not resolve, authenticate, or authorize those inputs. In particular a
/// caller must not obtain them by echoing fields from the candidate plan.
pub(super) fn check_resolved_node_binding(
    node: &RuleNodeV1,
    system_id: &str,
    instance_id: &str,
    descriptor: &RuleDescriptorRefV1,
    metering_schedule_hash: &RuleHashV1,
) -> Result<(), NodeManifestError> {
    if node.system_id != system_id || node.instance_id != instance_id {
        return Err(NodeManifestError::SystemMismatch);
    }
    if &node.schema != descriptor {
        return Err(NodeManifestError::DescriptorMismatch);
    }
    if &node.metering_schedule_hash != metering_schedule_hash {
        return Err(NodeManifestError::MeteringMismatch);
    }
    Ok(())
}

/// A borrowed, read-only candidate. This does not prove a system assignment,
/// the activation closure, or the right to invoke or publish.
pub(super) struct ResolvedRuleNodeCandidate<'a> {
    pub(super) manifest: &'a ModuleManifest,
    pub(super) artifact_bytes: &'a [u8],
}

fn check_artifact_bytes(
    expected: &RuleHashV1,
    bytes: &[u8],
    max_bytes: usize,
) -> Result<(), NodeManifestError> {
    if bytes.is_empty() || bytes.len() > max_bytes {
        return Err(NodeManifestError::ArtifactLimit);
    }
    if sha256_hex(bytes) != rule_hash_hex_v1(expected) {
        return Err(NodeManifestError::ArtifactHash);
    }
    Ok(())
}

impl World {
    /// Inspect the exact explicit instance in the ordinary World view.
    /// No module-id singleton fallback, loading, cache promotion or guest call.
    /// The caller supplies an independently admitted artifact byte bound;
    /// real execution must also account for the hashing work and memory.
    pub(super) fn resolve_rule_node_candidate(
        &self,
        node: &RuleNodeV1,
        max_artifact_bytes: usize,
    ) -> Result<ResolvedRuleNodeCandidate<'_>, NodeManifestError> {
        let instance = self
            .state
            .module_instances
            .get(&node.instance_id)
            .ok_or(NodeManifestError::MissingInstance)?;
        if !instance.active
            || instance.instance_id != node.instance_id
            || instance.module_id != node.module_id
            || instance.module_version != node.module_version
            || instance.wasm_hash != rule_hash_hex_v1(&node.wasm_hash)
        {
            return Err(NodeManifestError::Identity);
        }
        let key = ModuleRegistry::record_key(&instance.module_id, &instance.module_version);
        let record = self
            .module_registry
            .records
            .get(&key)
            .ok_or(NodeManifestError::MissingManifest)?;
        let manifest = &record.manifest;
        check_node_manifest(node, manifest)?;
        if !self.module_artifacts.contains(&manifest.wasm_hash) {
            return Err(NodeManifestError::MissingArtifact);
        }
        let bytes = self
            .module_artifact_bytes
            .get(&manifest.wasm_hash)
            .ok_or(NodeManifestError::MissingArtifact)?;
        check_artifact_bytes(&node.wasm_hash, bytes.as_ref(), max_artifact_bytes)?;
        Ok(ResolvedRuleNodeCandidate {
            manifest,
            artifact_bytes: bytes.as_ref(),
        })
    }
}

/// Independent resolver output, in the declaration order of a decoded plan.
/// These references are comparison inputs, not proof of authority.
pub(super) struct CandidateNodeBinding<'a> {
    pub(super) group_id: &'a str,
    pub(super) node_id: &'a str,
    pub(super) system_id: &'a str,
    pub(super) instance_id: &'a str,
    pub(super) module_id: &'a str,
    pub(super) module_version: &'a str,
    pub(super) module_manifest_hash: &'a RuleHashV1,
    pub(super) wasm_hash: &'a RuleHashV1,
    pub(super) descriptor: &'a RuleDescriptorRefV1,
    pub(super) metering_schedule_hash: &'a RuleHashV1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CandidatePlanLimits {
    pub(super) groups: usize,
    pub(super) nodes: usize,
    pub(super) artifact_bytes: usize,
    pub(super) total_artifact_bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CandidateNodeSummary {
    pub(super) nodes: usize,
    pub(super) artifact_bytes: usize,
}

impl World {
    /// Check every node of an already bounded, decoded plan. No execution,
    /// authorization, graph compilation or cache promotion takes place.
    /// Count repeated artifacts each time: every hash has a work cost.
    /// The independent caller must admit the supplied limits and resolve
    /// governance, source/sink descriptors and actual execution resources.
    pub(super) fn check_rule_plan_node_candidates(
        &self,
        plan: &RulePlanV1,
        bindings: &[CandidateNodeBinding<'_>],
        limits: CandidatePlanLimits,
    ) -> Result<CandidateNodeSummary, NodeManifestError> {
        if plan.groups.len() > limits.groups || bindings.len() > limits.nodes {
            return Err(NodeManifestError::PlanLimit);
        }
        if plan.groups.is_empty() {
            return Err(NodeManifestError::PlanShape);
        }
        let mut count = 0usize;
        for group in &plan.groups {
            if group.nodes.is_empty() {
                return Err(NodeManifestError::PlanShape);
            }
            count = count
                .checked_add(group.nodes.len())
                .filter(|count| *count <= limits.nodes)
                .ok_or(NodeManifestError::PlanLimit)?;
        }
        if count != bindings.len() {
            return Err(NodeManifestError::PlanShape);
        }
        let mut index = 0usize;
        let mut total = 0usize;
        for group in &plan.groups {
            for node in &group.nodes {
                let binding = &bindings[index];
                if binding.group_id != group.group_id || binding.node_id != node.node_id {
                    return Err(NodeManifestError::PlanShape);
                }
                check_resolved_node_binding(
                    node,
                    binding.system_id,
                    binding.instance_id,
                    binding.descriptor,
                    binding.metering_schedule_hash,
                )?;
                // A matching installed instance alone cannot establish which
                // executable the independently resolved plan selected. Compare
                // the complete immutable module identity before artifact work.
                if binding.module_id != node.module_id
                    || binding.module_version != node.module_version
                    || binding.module_manifest_hash != &node.module_manifest_hash
                    || binding.wasm_hash != &node.wasm_hash
                {
                    return Err(NodeManifestError::Identity);
                }
                let remaining = limits.total_artifact_bytes - total;
                let resolved = self.resolve_rule_node_candidate(
                    node,
                    limits.artifact_bytes.min(remaining),
                )?;
                total += resolved.artifact_bytes.len();
                index += 1;
            }
        }
        Ok(CandidateNodeSummary {
            nodes: count,
            artifact_bytes: total,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_wasm_abi::{
        ModuleLimits,
        rule_plan::RuleBatchLimitsV1,
    };

    fn fixture() -> (RuleNodeV1, ModuleManifest) {
        let manifest = ModuleManifest {
            module_id: "rule.power".into(),
            name: "Power".into(),
            version: "1".into(),
            kind: ModuleKind::Pure,
            role: ModuleRole::Domain,
            wasm_hash: rule_hash_hex_v1(&[2; 32]),
            interface_version: "wasm-1".into(),
            exports: vec!["call".into()],
            subscriptions: vec![],
            required_caps: vec![],
            abi_contract: Default::default(),
            artifact_identity: None,
            limits: ModuleLimits {
                max_gas: 100,
                max_output_bytes: 10,
                max_call_rate: 2,
                max_emits: 1,
                ..Default::default()
            },
        };
        let mut node = RuleNodeV1 {
            node_id: "n".into(),
            system_id: "s".into(),
            instance_id: "i".into(),
            module_id: manifest.module_id.clone(),
            module_version: manifest.version.clone(),
            module_manifest_hash: [0; 32],
            wasm_hash: [2; 32],
            interface_version: manifest.interface_version.clone(),
            metering_schedule_hash: [3; 32],
            schema: RuleDescriptorRefV1 {
                id: "d".into(),
                version: "1".into(),
                hash: [4; 32],
            },
            inputs: vec![],
            batch_limits: RuleBatchLimitsV1 {
                rows: 1,
                input_bytes: 10,
                request_bytes: 20,
                output_bytes: 10,
                batches: 1,
            },
        };
        bind_hash(&mut node, &manifest);
        (node, manifest)
    }

    fn bind_hash(node: &mut RuleNodeV1, manifest: &ModuleManifest) {
        hex::decode_to_slice(hash_json(manifest).unwrap(), &mut node.module_manifest_hash)
            .unwrap();
    }

    #[test]
    fn exact_identity_and_manifest_hash_are_required() {
        let (mut node, manifest) = fixture();
        assert_eq!(check_node_manifest(&node, &manifest), Ok(()));
        node.module_manifest_hash[0] ^= 1;
        assert_eq!(
            check_node_manifest(&node, &manifest),
            Err(NodeManifestError::ManifestHash)
        );
        bind_hash(&mut node, &manifest);
        node.wasm_hash[0] ^= 1;
        assert_eq!(
            check_node_manifest(&node, &manifest),
            Err(NodeManifestError::Identity)
        );
    }

    #[test]
    fn matching_hash_is_not_enough_for_a_rule_node() {
        let (mut node, mut manifest) = fixture();
        manifest.kind = ModuleKind::Reducer;
        bind_hash(&mut node, &manifest);
        assert_eq!(
            check_node_manifest(&node, &manifest),
            Err(NodeManifestError::UnsupportedContract)
        );
        manifest.kind = ModuleKind::Pure;
        manifest.required_caps.push("external".into());
        bind_hash(&mut node, &manifest);
        assert_eq!(
            check_node_manifest(&node, &manifest),
            Err(NodeManifestError::UnsupportedContract)
        );
        manifest.required_caps.clear();
        manifest.limits.max_gas = 0;
        bind_hash(&mut node, &manifest);
        assert_eq!(
            check_node_manifest(&node, &manifest),
            Err(NodeManifestError::Limits)
        );
    }

    #[test]
    fn artifact_bytes_are_bounded_before_identity_check() {
        let bytes = b"fixture";
        let mut expected = [0; 32];
        hex::decode_to_slice(sha256_hex(bytes), &mut expected).unwrap();
        assert_eq!(check_artifact_bytes(&expected, bytes, bytes.len()), Ok(()));
        assert_eq!(
            check_artifact_bytes(&expected, bytes, bytes.len() - 1),
            Err(NodeManifestError::ArtifactLimit)
        );
        assert_eq!(
            check_artifact_bytes(&expected, b"", bytes.len()),
            Err(NodeManifestError::ArtifactLimit)
        );
        expected[0] ^= 1;
        assert_eq!(
            check_artifact_bytes(&expected, bytes, bytes.len()),
            Err(NodeManifestError::ArtifactHash)
        );
    }

    #[test]
    fn registry_activation_without_explicit_instance_is_not_a_candidate() {
        let (mut node, manifest) = fixture();
        let mut world = World::new();
        node.instance_id = manifest.module_id.clone();
        world
            .module_registry
            .active
            .insert(manifest.module_id.clone(), manifest.version.clone());
        assert!(matches!(
            world.resolve_rule_node_candidate(&node, 1024),
            Err(NodeManifestError::MissingInstance)
        ));
        assert_eq!(world.module_cache_len(), 0);
    }

    #[test]
    fn explicit_instance_and_artifact_must_match_without_cache_promotion() {
        use crate::state::ModuleInstanceState;
        use oasis7_wasm_abi::ModuleRecord;
        use std::sync::Arc;

        let (mut node, mut manifest) = fixture();
        let bytes = b"rule artifact fixture";
        manifest.wasm_hash = sha256_hex(bytes);
        hex::decode_to_slice(&manifest.wasm_hash, &mut node.wasm_hash).unwrap();
        bind_hash(&mut node, &manifest);
        let mut world = World::new();
        let key = ModuleRegistry::record_key(&manifest.module_id, &manifest.version);
        world.module_registry.records.insert(
            key,
            ModuleRecord {
                manifest: manifest.clone(),
                registered_at: 0,
                registered_by: "fixture".into(),
                audit_event_id: None,
            },
        );
        world.state.module_instances.insert(
            node.instance_id.clone(),
            ModuleInstanceState {
                instance_id: node.instance_id.clone(),
                module_id: node.module_id.clone(),
                module_version: node.module_version.clone(),
                wasm_hash: manifest.wasm_hash.clone(),
                owner_agent_id: "fixture".into(),
                install_target: Default::default(),
                active: true,
                installed_at: 0,
            },
        );
        let cache_len = world.module_cache_len();
        assert!(matches!(
            world.resolve_rule_node_candidate(&node, bytes.len()),
            Err(NodeManifestError::MissingArtifact)
        ));
        world.module_artifacts.insert(manifest.wasm_hash.clone());
        world
            .module_artifact_bytes
            .insert(manifest.wasm_hash.clone(), Arc::from(bytes.as_slice()));
        let candidate = world
            .resolve_rule_node_candidate(&node, bytes.len())
            .unwrap();
        assert_eq!(candidate.manifest, &manifest);
        assert_eq!(candidate.artifact_bytes, bytes);
        assert_compiler_adapter(&world, &node, bytes.len());

        use oasis7_wasm_abi::rule_plan::{RuleGroupV1, RulePlanLimitsV1};
        let plan = RulePlanV1 {
            limits: RulePlanLimitsV1 {
                groups: 1,
                nodes: 2,
                edges: 1,
                chain: 1,
                fanout: 1,
                rows: 1,
                calls: 2,
                input_bytes: 10,
                request_bytes: 20,
                output_bytes: 10,
                fuel: 10,
                work: 10,
                live_bytes: 10,
                original_events: 1,
            },
            groups: vec![RuleGroupV1 {
                group_id: "g".into(),
                source: node.schema.clone(),
                max_rows: 1,
                nodes: vec![
                    node.clone(),
                    RuleNodeV1 {
                        node_id: "n2".into(),
                        ..node.clone()
                    },
                ],
                sinks: vec![],
            }],
        };
        let binding = |node_id| CandidateNodeBinding {
            group_id: "g",
            node_id,
            system_id: "s",
            instance_id: "i",
            module_id: &node.module_id,
            module_version: &node.module_version,
            module_manifest_hash: &node.module_manifest_hash,
            wasm_hash: &node.wasm_hash,
            descriptor: &node.schema,
            metering_schedule_hash: &node.metering_schedule_hash,
        };
        let bindings = [binding("n"), binding("n2")];
        let limits = CandidatePlanLimits {
            groups: 1,
            nodes: 2,
            artifact_bytes: bytes.len(),
            total_artifact_bytes: bytes.len() * 2,
        };
        assert_eq!(
            world.check_rule_plan_node_candidates(&plan, &bindings, limits),
            Ok(CandidateNodeSummary {
                nodes: 2,
                artifact_bytes: bytes.len() * 2,
            })
        );
        assert_eq!(
            world.check_rule_plan_node_candidates(
                &plan,
                &bindings,
                CandidatePlanLimits {
                    total_artifact_bytes: bytes.len() * 2 - 1,
                    ..limits
                },
            ),
            Err(NodeManifestError::ArtifactLimit)
        );
        assert_eq!(
            world.check_rule_plan_node_candidates(&plan, &bindings[..1], limits),
            Err(NodeManifestError::PlanShape)
        );
        assert_eq!(
            world.check_rule_plan_node_candidates(
                &plan,
                &[binding("n2"), binding("n")],
                limits,
            ),
            Err(NodeManifestError::PlanShape)
        );
        assert_eq!(
            world.check_rule_plan_node_candidates(
                &plan,
                &bindings,
                CandidatePlanLimits { nodes: 1, ..limits },
            ),
            Err(NodeManifestError::PlanLimit)
        );
        assert_eq!(world.module_cache_len(), cache_len);
        assert!(matches!(
            world.resolve_rule_node_candidate(&node, bytes.len() - 1),
            Err(NodeManifestError::ArtifactLimit)
        ));
        world
            .state
            .module_instances
            .get_mut(&node.instance_id)
            .unwrap()
            .wasm_hash = rule_hash_hex_v1(&[9; 32]);
        assert!(matches!(
            world.resolve_rule_node_candidate(&node, bytes.len()),
            Err(NodeManifestError::Identity)
        ));
        assert_eq!(world.module_cache_len(), cache_len);
    }

    fn assert_compiler_adapter(world: &World, node: &RuleNodeV1, artifact_len: usize) {
        use super::super::rule_plan_activation_history::{Cut, History, Scope, Selection};
        use super::super::rule_plan_compile_candidate::{
            PlanCandidateError, PlanCompileInput, PlanIdentityInput, RuntimeCompiledRuleCandidate,
        };
        use oasis7_wasm_abi::rule_plan::{
            RuleGroupV1, RuleInputRefV1, RulePlanLimitsV1, RuleSinkV1, RuleWireBoundsV1,
            encode_rule_plan_v1, rule_plan_hash_v1,
        };
        use oasis7_wasm_orchestrator::{
            ColumnContract, CompileContracts, GroupColumns, GroupResourceBound, InputContract,
            LogicalUsage, NodeColumns, NodeResourceBound, RequiredSettlement, ResolvedSettlement,
            SettlementGroup, SettlementLimits, SinkColumns,
        };

        fn compile(
            world: &World,
            wire: &[u8],
            input: PlanCompileInput<'_>,
        ) -> Result<RuntimeCompiledRuleCandidate, PlanCandidateError> {
            use crate::world::paged_actions::tests::{quota, work};
            use oasis7_proto::memory_budget::MemoryBudget;
            use oasis7_world_state::control_page_cbor::ControlPageContext;

            let memory = MemoryBudget::new(1 << 20, 0).unwrap();
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
            let baseline = memory.used();
            let result = world.compile_rule_plan_candidate(wire, input, &mut ctx);
            assert_eq!(ctx.is_poisoned(), result.is_err());
            assert_eq!(memory.used(), baseline);
            result
        }

        let d = &node.schema;
        let from_source = RuleInputRefV1::Source(0);
        let from_node = RuleInputRefV1::EarlierNode { node: 0, column: 0 };
        let limits = RulePlanLimitsV1 {
            groups: 1,
            nodes: 1,
            edges: 2,
            chain: 1,
            fanout: 1,
            rows: 1,
            calls: 1,
            input_bytes: 10,
            request_bytes: 20,
            output_bytes: 10,
            fuel: 4,
            work: 5,
            live_bytes: 100,
            original_events: 1,
        };
        let plan = RulePlanV1 {
            limits: limits.clone(),
            groups: vec![RuleGroupV1 {
                group_id: "g".into(),
                source: d.clone(),
                max_rows: 1,
                nodes: vec![RuleNodeV1 {
                    inputs: vec![from_source.clone()],
                    ..node.clone()
                }],
                sinks: vec![RuleSinkV1 {
                    adapter: d.clone(),
                    inputs: vec![from_node.clone()],
                }],
            }],
        };
        let bounds = RuleWireBoundsV1 {
            max_bytes: 4096,
            max_items: 4096,
        };
        let wire = encode_rule_plan_v1(&plan, bounds).unwrap();
        let mut world_manifest_hash = [0; 32];
        hex::decode_to_slice(world.current_manifest_hash().unwrap(), &mut world_manifest_hash)
            .unwrap();
        let expected =
            rule_plan_hash_v1("v1", world_manifest_hash, [8; 32], &plan, bounds).unwrap();
        let col = ColumnContract {
            semantic: "power",
            unit: "W",
            min: 0,
            max: 10,
        };
        let source_columns = [col];
        let node_inputs = [InputContract {
            column: col,
            permitted: &from_source,
        }];
        let sink_inputs = [InputContract {
            column: col,
            permitted: &from_node,
        }];
        let node_columns = [NodeColumns {
            node_id: "n",
            descriptor: d,
            inputs: &node_inputs,
            outputs: &source_columns,
        }];
        let sinks = [SinkColumns {
            descriptor: d,
            inputs: &sink_inputs,
        }];
        let columns = [GroupColumns {
            group_id: "g",
            source: d,
            source_columns: &source_columns,
            nodes: &node_columns,
            sinks: &sinks,
        }];
        let required = [RequiredSettlement {
            id: "settle",
            group_id: "g",
            read_point: "entry",
        }];
        let terminals = [ResolvedSettlement {
            adapter: d,
            id: "settle",
            read_point: "entry",
            writes: &["power"],
            must_be_unmodified: &[],
        }];
        let settlements = [SettlementGroup {
            group_id: "g",
            terminals: &terminals,
        }];
        let node_resources = [NodeResourceBound {
            node_id: "n",
            instance_id: "i",
            batches: 1,
            input_per_call: 10,
            request_per_call: 20,
            output_per_call: 10,
            fuel_per_call: 4,
            work_per_call: 3,
            instance_call_limit: 1,
        }];
        let resources = [GroupResourceBound {
            group_id: "g",
            nodes: &node_resources,
            other_work: 2,
            original_events: 1,
            live_bytes: 80,
        }];
        let bindings = [CandidateNodeBinding {
            group_id: "g",
            node_id: "n",
            system_id: "s",
            instance_id: "i",
            module_id: &node.module_id,
            module_version: &node.module_version,
            module_manifest_hash: &node.module_manifest_hash,
            wasm_hash: &node.wasm_hash,
            descriptor: d,
            metering_schedule_hash: &node.metering_schedule_hash,
        }];
        let usage = LogicalUsage {
            calls: 1,
            input_bytes: 10,
            request_bytes: 20,
            output_bytes: 10,
            fuel: 4,
            work: 5,
            live_bytes: 100,
            original_events: 1,
        };
        let target = Cut {
            scope: Scope {
                world: "fixture",
                branch: "main",
                profile: "fixture",
            },
            height: 10,
            block: [9; 32],
        };
        let input = || PlanCompileInput {
            target,
            max_transitions: 1,
            history: History {
                anchor: target,
                initial: Selection {
                    activation: [8; 32],
                    manifest: world_manifest_hash,
                    version: "v1",
                    metering: node.metering_schedule_hash,
                },
                covered_through: target,
                transitions: &[],
            },
            wire_bounds: bounds,
            host_limits: &limits,
            host_usage: usage,
            contracts: CompileContracts {
                columns: &columns,
                max_columns: 4,
                required: &required,
                settlements: &settlements,
                ordered_writes: &[],
                settlement_limits: SettlementLimits {
                    terminals: 1,
                    scope_atoms: 1,
                    ordered_permissions: 0,
                    comparisons: 0,
                },
                resources: &resources,
                persistent_live_bytes: 20,
            },
            bindings: &bindings,
            node_limits: CandidatePlanLimits {
                groups: 1,
                nodes: 1,
                artifact_bytes: artifact_len,
                total_artifact_bytes: artifact_len,
            },
            identity: PlanIdentityInput {
                execution_version: "v1",
                governing_manifest_hash: world_manifest_hash,
                activation_id: [8; 32],
                expected_plan_hash: expected,
            },
        };
        let cache_len = world.module_cache_len();
        let result = compile(world, &wire, input()).unwrap();
        assert_eq!(result.compiled.plan(), &plan);
        assert_eq!(result.compiled.usage(), usage);
        assert_eq!(result.plan_hash, expected);
        assert_eq!(result.nodes.artifact_bytes, artifact_len);
        // A matching digest cannot substitute for the selected historical
        // version, its metering schedule or a complete cut at this block.
        let mut stale = input();
        stale.history.covered_through.height -= 1;
        assert!(matches!(
            compile(world, &wire, stale),
            Err(PlanCandidateError::ActivationHistory)
        ));
        let mut changed = input();
        changed.history.initial.metering[0] ^= 1;
        assert!(matches!(
            compile(world, &wire, changed),
            Err(PlanCandidateError::ActivationHistory)
        ));
        let mut replay = input();
        replay.identity.execution_version = "v2";
        replay.identity.expected_plan_hash =
            rule_plan_hash_v1("v2", world_manifest_hash, [8; 32], &plan, bounds).unwrap();
        assert!(matches!(
            compile(world, &wire, replay),
            Err(PlanCandidateError::PlanIdentity)
        ));
        // A self-consistent plan digest for a different manifest does not
        // describe this World. Reject even when the supplied digest matches.
        let mut foreign = input();
        let mut other_manifest_hash = world_manifest_hash;
        other_manifest_hash[0] ^= 1;
        foreign.identity.governing_manifest_hash = other_manifest_hash;
        foreign.identity.expected_plan_hash =
            rule_plan_hash_v1("v1", other_manifest_hash, [8; 32], &plan, bounds).unwrap();
        assert!(matches!(
            compile(world, &wire, foreign),
            Err(PlanCandidateError::WorldManifestMismatch)
        ));
        let mut invalid = input();
        invalid.identity.activation_id = [9; 32];
        assert!(matches!(
            compile(world, &wire, invalid),
            Err(PlanCandidateError::PlanIdentity)
        ));
        let mut invalid = input();
        invalid.identity.execution_version = "v2";
        assert!(matches!(
            compile(world, &wire, invalid),
            Err(PlanCandidateError::PlanIdentity)
        ));
        let mut invalid = input();
        invalid.identity.expected_plan_hash[0] ^= 1;
        assert!(matches!(
            compile(world, &wire, invalid),
            Err(PlanCandidateError::PlanIdentity)
        ));
        // Keep the wire digest, explicit installation and local artifact
        // unchanged. An independently selected executable must agree as well.
        let mut wrong_manifest = node.module_manifest_hash;
        wrong_manifest[0] ^= 1;
        let mut wrong_wasm = node.wasm_hash;
        wrong_wasm[0] ^= 1;
        for mismatch in 0..4 {
            let mut other = [CandidateNodeBinding { ..bindings[0] }];
            match mismatch {
                0 => other[0].module_id = "other",
                1 => other[0].module_version = "other",
                2 => other[0].module_manifest_hash = &wrong_manifest,
                _ => other[0].wasm_hash = &wrong_wasm,
            }
            let mut invalid = input();
            invalid.bindings = &other;
            assert!(matches!(
                compile(world, &wire, invalid),
                Err(PlanCandidateError::Nodes(NodeManifestError::Identity))
            ));
        }
        let mut invalid = input();
        invalid.node_limits.total_artifact_bytes = artifact_len - 1;
        assert!(matches!(
            compile(world, &wire, invalid),
            Err(PlanCandidateError::Nodes(NodeManifestError::ArtifactLimit))
        ));
        assert_eq!(world.module_cache_len(), cache_len);
    }

    #[test]
    fn resolved_binding_checks_system_instance_descriptor_and_metering() {
        let (node, _) = fixture();
        let mut descriptor = RuleDescriptorRefV1 {
            id: "d".into(),
            version: "1".into(),
            hash: [4; 32],
        };
        let schedule = [3; 32];
        assert_eq!(
            check_resolved_node_binding(&node, "s", "i", &descriptor, &schedule),
            Ok(())
        );
        assert_eq!(
            check_resolved_node_binding(&node, "other", "i", &descriptor, &schedule),
            Err(NodeManifestError::SystemMismatch)
        );
        assert_eq!(
            check_resolved_node_binding(&node, "s", "other", &descriptor, &schedule),
            Err(NodeManifestError::SystemMismatch)
        );
        assert_eq!(
            check_resolved_node_binding(&node, "s", "i", &descriptor, &[9; 32]),
            Err(NodeManifestError::MeteringMismatch)
        );
        descriptor.version = "2".into();
        assert_eq!(
            check_resolved_node_binding(&node, "s", "i", &descriptor, &schedule),
            Err(NodeManifestError::DescriptorMismatch)
        );
        descriptor.version = "1".into();
        descriptor.hash = [9; 32];
        assert_eq!(
            check_resolved_node_binding(&node, "s", "i", &descriptor, &schedule),
            Err(NodeManifestError::DescriptorMismatch)
        );
    }
}
