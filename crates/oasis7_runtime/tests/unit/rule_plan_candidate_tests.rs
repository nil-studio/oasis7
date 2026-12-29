use super::*;
use crate::{
    modules::ModuleRegistry,
    util::{hash_json, sha256_hex},
    world::paged_actions::tests::{quota, work},
};
use oasis7_formal_protocol::incremental_value::ValueTreeError;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleLimits,
    rule_plan::{RuleBatchLimitsV1, rule_hash_hex_v1},
};
#[path = "rule_plan_artifact_identity_tests.rs"]
mod artifact_identity;
use artifact_identity::signed_identity;

fn inspect<T>(
    f: impl FnOnce(&mut ControlPageContext<'_, fn() -> bool>) -> Result<T, PlanCandidateError>,
) -> Result<T, NodeManifestError> {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let never: fn() -> bool = || false;
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, never).unwrap();
    let baseline = memory.used();
    let result = ctx.contribute(f);
    assert_eq!(ctx.is_poisoned(), result.is_err());
    assert_eq!(memory.used(), baseline);
    match result {
        Ok(value) => Ok(value),
        Err(PlanCandidateError::Nodes(error)) => Err(error),
        Err(other) => panic!("unexpected candidate failure: {other:?}"),
    }
}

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
            request_bytes: 64,
            output_bytes: 10,
            batches: 1,
        },
    };
    bind_hash(&mut node, &manifest);
    (node, manifest)
}

fn bind_hash(node: &mut RuleNodeV1, manifest: &ModuleManifest) {
    hex::decode_to_slice(hash_json(manifest).unwrap(), &mut node.module_manifest_hash).unwrap();
}

#[test]
fn exact_identity_and_manifest_hash_are_required() {
    let (mut node, manifest) = fixture();
    assert_eq!(
        inspect(|ctx| check_node_manifest(&node, &manifest, ctx)),
        Ok(())
    );
    node.module_manifest_hash[0] ^= 1;
    assert_eq!(
        inspect(|ctx| check_node_manifest(&node, &manifest, ctx)),
        Err(NodeManifestError::ManifestHash)
    );
    bind_hash(&mut node, &manifest);
    node.wasm_hash[0] ^= 1;
    assert_eq!(
        inspect(|ctx| check_node_manifest(&node, &manifest, ctx)),
        Err(NodeManifestError::Identity)
    );
}

#[test]
fn matching_hash_is_not_enough_for_a_rule_node() {
    let (mut node, mut manifest) = fixture();
    manifest.kind = ModuleKind::Reducer;
    bind_hash(&mut node, &manifest);
    assert_eq!(
        inspect(|ctx| check_node_manifest(&node, &manifest, ctx)),
        Err(NodeManifestError::UnsupportedContract)
    );
    manifest.kind = ModuleKind::Pure;
    manifest.abi_contract.abi_version = Some(2);
    bind_hash(&mut node, &manifest);
    assert_eq!(
        inspect(|ctx| check_node_manifest(&node, &manifest, ctx)),
        Err(NodeManifestError::UnsupportedContract)
    );
    manifest.abi_contract.abi_version = Some(1);
    manifest.required_caps.push("external".into());
    bind_hash(&mut node, &manifest);
    assert_eq!(
        inspect(|ctx| check_node_manifest(&node, &manifest, ctx)),
        Err(NodeManifestError::UnsupportedContract)
    );
    manifest.required_caps.clear();
    manifest.limits.max_gas = 0;
    bind_hash(&mut node, &manifest);
    assert_eq!(
        inspect(|ctx| check_node_manifest(&node, &manifest, ctx)),
        Err(NodeManifestError::Limits)
    );
}

#[test]
fn artifact_bytes_are_bounded_before_identity_check() {
    let bytes = b"fixture";
    let mut expected = [0; 32];
    hex::decode_to_slice(sha256_hex(bytes), &mut expected).unwrap();
    assert_eq!(
        inspect(|ctx| check_artifact_bytes(&expected, bytes, bytes.len(), ctx)),
        Ok(())
    );
    assert_eq!(
        inspect(|ctx| check_artifact_bytes(&expected, bytes, bytes.len() - 1, ctx)),
        Err(NodeManifestError::ArtifactLimit)
    );
    assert_eq!(
        inspect(|ctx| check_artifact_bytes(&expected, b"", bytes.len(), ctx)),
        Err(NodeManifestError::ArtifactLimit)
    );
    expected[0] ^= 1;
    assert_eq!(
        inspect(|ctx| check_artifact_bytes(&expected, bytes, bytes.len(), ctx)),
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
        inspect(|ctx| world.resolve_rule_node_candidate(&node, 1024, ctx)),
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
    let mut world = World::new();
    let identity = signed_identity(&mut world, &manifest.wasm_hash);
    manifest.artifact_identity = Some(identity.clone());
    bind_hash(&mut node, &manifest);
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
        inspect(|ctx| world.resolve_rule_node_candidate(&node, bytes.len(), ctx)),
        Err(NodeManifestError::MissingArtifact)
    ));
    world.module_artifacts.insert(manifest.wasm_hash.clone());
    world
        .module_artifact_bytes
        .insert(manifest.wasm_hash.clone(), Arc::from(bytes.as_slice()));
    let candidate =
        inspect(|ctx| world.resolve_rule_node_candidate(&node, bytes.len(), ctx)).unwrap();
    assert_eq!(candidate.manifest, &manifest);
    assert_eq!(candidate.artifact_bytes, bytes);
    assert_compiler_adapter(&world, &node, &identity, bytes.len());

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
        artifact_identity: &identity,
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
        inspect(|ctx| world.check_rule_plan_node_candidates(&plan, &bindings, limits, ctx)),
        Ok(CandidateNodeSummary {
            nodes: 2,
            artifact_bytes: bytes.len() * 2,
        })
    );
    assert_eq!(
        inspect(|ctx| {
            world.check_rule_plan_node_candidates(
                &plan,
                &bindings,
                CandidatePlanLimits {
                    total_artifact_bytes: bytes.len() * 2 - 1,
                    ..limits
                },
                ctx,
            )
        }),
        Err(NodeManifestError::ArtifactLimit)
    );
    assert_eq!(
        inspect(|ctx| world.check_rule_plan_node_candidates(&plan, &bindings[..1], limits, ctx)),
        Err(NodeManifestError::PlanShape)
    );
    assert_eq!(
        inspect(|ctx| {
            world.check_rule_plan_node_candidates(
                &plan,
                &[binding("n2"), binding("n")],
                limits,
                ctx,
            )
        }),
        Err(NodeManifestError::PlanShape)
    );
    assert_eq!(
        inspect(|ctx| {
            world.check_rule_plan_node_candidates(
                &plan,
                &bindings,
                CandidatePlanLimits { nodes: 1, ..limits },
                ctx,
            )
        }),
        Err(NodeManifestError::PlanLimit)
    );
    assert_eq!(world.module_cache_len(), cache_len);
    assert!(matches!(
        inspect(|ctx| world.resolve_rule_node_candidate(&node, bytes.len() - 1, ctx)),
        Err(NodeManifestError::ArtifactLimit)
    ));
    world
        .state
        .module_instances
        .get_mut(&node.instance_id)
        .unwrap()
        .wasm_hash = rule_hash_hex_v1(&[9; 32]);
    assert!(matches!(
        inspect(|ctx| world.resolve_rule_node_candidate(&node, bytes.len(), ctx)),
        Err(NodeManifestError::Identity)
    ));
    assert_eq!(world.module_cache_len(), cache_len);
}

fn assert_compiler_adapter(
    world: &World,
    node: &RuleNodeV1,
    identity: &ModuleArtifactIdentity,
    artifact_len: usize,
) {
    use super::super::rule_plan_activation_history::{Cut, History, Scope, Selection};
    use super::super::rule_plan_compile_candidate::{
        PlanCandidateError, PlanCompileInput, PlanIdentityInput, RuntimeCompiledRuleCandidate,
    };
    use crate::world::paged_actions::PagedActionError;
    use oasis7_formal_protocol::incremental_execution::ExecutionError;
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
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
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
        request_bytes: 64,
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
    hex::decode_to_slice(
        world.current_manifest_hash().unwrap(),
        &mut world_manifest_hash,
    )
    .unwrap();
    let expected = rule_plan_hash_v1("v1", world_manifest_hash, [8; 32], &plan, bounds).unwrap();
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
        request_per_call: 64,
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
        artifact_identity: identity,
        descriptor: d,
        metering_schedule_hash: &node.metering_schedule_hash,
    }];
    let usage = LogicalUsage {
        calls: 1,
        input_bytes: 10,
        request_bytes: 64,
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

    // The existing compiler cannot enter with an unfunded World hash,
    // even for a self-consistent plan with no transitions.
    {
        let memory = MemoryBudget::new(1024, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        assert!(matches!(
            world.compile_rule_plan_candidate(&wire, input(), &mut ctx),
            Err(PlanCandidateError::Read(PagedActionError::Execution(
                ExecutionError::Memory(_)
            )))
        ));
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), 1024);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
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
    let mut other_identity = identity.clone();
    other_identity.build_manifest_hash = sha256_hex(b"other build");
    let other = [CandidateNodeBinding {
        artifact_identity: &other_identity,
        ..bindings[0]
    }];
    let mut invalid = input();
    invalid.bindings = &other;
    assert!(matches!(
        compile(world, &wire, invalid),
        Err(PlanCandidateError::Nodes(
            NodeManifestError::ArtifactIdentity
        ))
    ));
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
    // Exceeding any of the module manifest's max_call_rate (2), max_gas (100),
    // or max_output_bytes (10) ceilings must reject with ModuleResourceLimit.
    {
        let over_rate_node = [NodeResourceBound {
            instance_call_limit: 3,
            ..node_resources[0]
        }];
        let over_rate_group = [GroupResourceBound {
            nodes: &over_rate_node,
            ..resources[0]
        }];
        let mut invalid = input();
        invalid.contracts.resources = &over_rate_group;
        assert!(matches!(
            compile(world, &wire, invalid),
            Err(PlanCandidateError::ModuleResourceLimit)
        ));
    }
    {
        let mut over_fuel_limits = limits.clone();
        over_fuel_limits.fuel = 101;
        let mut over_fuel_plan = plan.clone();
        over_fuel_plan.limits = over_fuel_limits.clone();
        let over_fuel_wire = encode_rule_plan_v1(&over_fuel_plan, bounds).unwrap();
        let over_fuel_hash =
            rule_plan_hash_v1("v1", world_manifest_hash, [8; 32], &over_fuel_plan, bounds).unwrap();
        let over_fuel_node = [NodeResourceBound {
            fuel_per_call: 101,
            ..node_resources[0]
        }];
        let over_fuel_group = [GroupResourceBound {
            nodes: &over_fuel_node,
            ..resources[0]
        }];
        let mut invalid = input();
        invalid.host_limits = &over_fuel_limits;
        invalid.host_usage.fuel = 101;
        invalid.contracts.resources = &over_fuel_group;
        invalid.identity.expected_plan_hash = over_fuel_hash;
        assert!(matches!(
            compile(world, &over_fuel_wire, invalid),
            Err(PlanCandidateError::ModuleResourceLimit)
        ));
    }
    {
        let mut over_out_limits = limits.clone();
        over_out_limits.output_bytes = 11;
        let mut over_out_plan = plan.clone();
        over_out_plan.limits = over_out_limits.clone();
        over_out_plan.groups[0].nodes[0].batch_limits.output_bytes = 11;
        let over_out_wire = encode_rule_plan_v1(&over_out_plan, bounds).unwrap();
        let over_out_hash =
            rule_plan_hash_v1("v1", world_manifest_hash, [8; 32], &over_out_plan, bounds).unwrap();
        let over_out_node = [NodeResourceBound {
            output_per_call: 11,
            ..node_resources[0]
        }];
        let over_out_group = [GroupResourceBound {
            nodes: &over_out_node,
            ..resources[0]
        }];
        let mut invalid = input();
        invalid.host_limits = &over_out_limits;
        invalid.host_usage.output_bytes = 11;
        invalid.contracts.resources = &over_out_group;
        invalid.identity.expected_plan_hash = over_out_hash;
        assert!(matches!(
            compile(world, &over_out_wire, invalid),
            Err(PlanCandidateError::ModuleResourceLimit)
        ));
    }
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

#[test]
fn artifact_hash_charges_every_chunk_and_fails_before_comparing_on_short_work() {
    let bytes = [0x5a; 8193];
    let mut expected = [0; 32];
    hex::decode_to_slice(sha256_hex(&bytes), &mut expected).unwrap();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    // First chunk, second chunk and final comparison each cost separately.
    for available in [8192, 8193 + 63, 8193 + 64] {
        let mut allowance = work();
        allowance.bytes_remaining = available;
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, allowance, 100_000, || false).unwrap();
        let result =
            ctx.contribute(|ctx| check_artifact_bytes(&expected, &bytes, bytes.len(), ctx));
        if available == 8193 + 64 {
            result.unwrap();
            assert!(!ctx.is_poisoned());
        } else {
            assert!(matches!(
                result,
                Err(PlanCandidateError::Control(ControlPageError::Value(
                    ValueTreeError::ResourceLimited("control consumer bytes")
                )))
            ));
            assert!(ctx.is_poisoned());
        }
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn module_manifest_cancellation_preserves_the_original_cause_and_releases_scratch() {
    use std::cell::Cell;

    let (node, manifest) = fixture();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let baseline = Cell::new(usize::MAX);
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || {
        memory.used() > baseline.get()
    })
    .unwrap();
    baseline.set(memory.used());
    let result = ctx.contribute(|ctx| check_node_manifest(&node, &manifest, ctx));
    assert!(matches!(
        result,
        Err(PlanCandidateError::Control(ControlPageError::Value(
            ValueTreeError::Cancelled
        )))
    ));
    assert!(ctx.is_poisoned());
    assert_eq!(memory.used(), baseline.get());
    drop(ctx);
    assert_eq!(memory.used(), 0);
}
