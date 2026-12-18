use super::*;
use crate::{
    GovernanceFinalityCertificate, GovernanceFinalitySignerRegistry, ProposalDecision,
    state::{ModuleAdmissionFreeze, ModuleInstanceState},
    util::{hash_json, sha256_hex},
    world::{
        activation_evidence::core::{
            Binding, Core, Hash32, Reference, Scope as CoreScope, domain_hash,
        },
        paged_actions::tests::{quota, work},
    },
};
use ed25519_dalek::{Signer, SigningKey};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleArtifactIdentity, ModuleKind, ModuleLimits, ModuleManifest, ModuleRole,
    encode_canonical_cbor,
    rule_plan::{
        EXECUTION_VERSION_RULE_PLAN_V1, MANIFEST_FIELD_RULE_PLAN_V1, RULE_PLAN_V1_EXECUTION_SPEC,
        RuleBatchLimitsV1, RuleDescriptorRefV1, RuleGroupV1, RuleInputRefV1, RuleNodeV1,
        RulePlanLimitsV1, RuleSinkV1, encode_rule_plan_v1,
    },
};
use oasis7_wasm_orchestrator::{
    ColumnContract, CompileContracts, GroupColumns, GroupResourceBound, InputContract,
    LogicalUsage, NodeColumns, NodeResourceBound, RequiredSettlement, ResolvedSettlement,
    SettlementGroup, SettlementLimits, SinkColumns,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

const WASM: &[u8] = b"\0asm\x01\0\0\0";
const SIGNER_NODE: &str = "historical-signer";
const INSTANCE_ID: &str = "inst-power-1";
const METERING_HASH: RuleHashV1 = [4; 32];
const GENESIS_ACTIVATION: RuleHashV1 = [1; 32];

fn wire_bounds() -> RuleWireBoundsV1 {
    RuleWireBoundsV1 {
        max_bytes: 4096,
        max_items: 1024,
    }
}

fn activation_limits() -> GovernedActivationLimits {
    GovernedActivationLimits {
        core_bytes: 65536,
        receipt_bytes: 16384,
        total_manifest_bytes: 131072,
        total_wasm_bytes: 16384,
        wire_bounds: wire_bounds(),
        max_transitions: 4,
    }
}

fn scope() -> GovernedRuleScope<'static> {
    GovernedRuleScope {
        world_id: "world",
        branch_id: "canonical",
        profile_id: "profile-2",
    }
}

fn cut(height: u64, tag: u8) -> GovernedRuleCut<'static> {
    GovernedRuleCut {
        scope: scope(),
        height,
        block_hash: [tag; 32],
    }
}

fn reference(bytes: &[u8]) -> Reference {
    Reference {
        digest: Hash32(Sha256::digest(bytes).into()),
        byte_length: bytes.len() as u64,
    }
}

fn manifest_digest(world: &World) -> RuleHashV1 {
    Hash32::hex(&world.current_manifest_hash().unwrap())
        .unwrap()
        .0
}

fn paid_artifact_identity_hash(identity: &ModuleArtifactIdentity) -> Hash32 {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let bound = 1
        + 2 * 34
        + 3 * 3
        + identity.signer_node_id.len()
        + identity.signature_scheme.len()
        + identity.artifact_signature.len();
    let bytes = ctx
        .canonical_bytes(
            &(
                Hash32::hex(&identity.source_hash).unwrap(),
                Hash32::hex(&identity.build_manifest_hash).unwrap(),
                &identity.signer_node_id,
                &identity.signature_scheme,
                &identity.artifact_signature,
            ),
            bound,
        )
        .unwrap();
    Hash32(domain_hash(b"oasis7/module-artifact-identity/v1", &bytes))
}

fn signed_module_manifest(key: &SigningKey) -> ModuleManifest {
    let wasm_hash = sha256_hex(WASM);
    let source_hash = sha256_hex(b"source");
    let build_manifest_hash = sha256_hex(b"build");
    let payload = ModuleArtifactIdentity::signing_payload_v1(
        &wasm_hash,
        &source_hash,
        &build_manifest_hash,
        SIGNER_NODE,
    );
    let identity = ModuleArtifactIdentity {
        source_hash,
        build_manifest_hash,
        signer_node_id: SIGNER_NODE.into(),
        signature_scheme: ModuleArtifactIdentity::SIGNATURE_SCHEME_ED25519.into(),
        artifact_signature: format!(
            "{}{}",
            ModuleArtifactIdentity::SIGNATURE_PREFIX_ED25519_V1,
            hex::encode(key.sign(&payload).to_bytes())
        ),
    };
    ModuleManifest {
        module_id: "rule.power".into(),
        name: "Power".into(),
        version: "1".into(),
        kind: ModuleKind::Pure,
        role: ModuleRole::Domain,
        wasm_hash,
        interface_version: "wasm-1".into(),
        exports: vec!["call".into()],
        subscriptions: Vec::new(),
        required_caps: Vec::new(),
        abi_contract: Default::default(),
        artifact_identity: Some(identity),
        limits: ModuleLimits {
            max_gas: 100,
            max_output_bytes: 10,
            max_call_rate: 2,
            max_emits: 1,
            ..Default::default()
        },
    }
}

fn descriptor() -> RuleDescriptorRefV1 {
    RuleDescriptorRefV1 {
        id: "power.v1".into(),
        version: "1".into(),
        hash: [3; 32],
    }
}

fn plan_limits() -> RulePlanLimitsV1 {
    RulePlanLimitsV1 {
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
    }
}

fn sample_plan(manifest: &ModuleManifest) -> RulePlanV1 {
    let d = descriptor();
    let node = RuleNodeV1 {
        node_id: "n".into(),
        system_id: "s".into(),
        instance_id: INSTANCE_ID.into(),
        module_id: manifest.module_id.clone(),
        module_version: manifest.version.clone(),
        module_manifest_hash: Hash32::hex(&hash_json(manifest).unwrap()).unwrap().0,
        wasm_hash: Hash32::hex(&manifest.wasm_hash).unwrap().0,
        interface_version: manifest.interface_version.clone(),
        metering_schedule_hash: METERING_HASH,
        schema: d.clone(),
        inputs: vec![RuleInputRefV1::Source(0)],
        batch_limits: RuleBatchLimitsV1 {
            rows: 1,
            input_bytes: 10,
            request_bytes: 20,
            output_bytes: 10,
            batches: 1,
        },
    };
    RulePlanV1 {
        limits: plan_limits(),
        groups: vec![RuleGroupV1 {
            group_id: "g".into(),
            source: d.clone(),
            max_rows: 1,
            nodes: vec![node],
            sinks: vec![RuleSinkV1 {
                adapter: d,
                inputs: vec![RuleInputRefV1::EarlierNode { node: 0, column: 0 }],
            }],
        }],
    }
}

struct GovernedFixture {
    key: SigningKey,
    genesis_world: Box<World>,
    wasm_before: Box<World>,
    wasm_after: Box<World>,
    wasm_target_world: Box<World>,
    wasm_core: Core,
    wasm_core_bytes: Vec<u8>,
    wasm_activation_id: RuleHashV1,
    wasm_receipt: Vec<u8>,
    plan_bytes: Vec<u8>,
    module_manifest: ModuleManifest,
}

impl GovernedFixture {
    fn new(effective_height: u64) -> Self {
        let key = SigningKey::from_bytes(&[42; 32]);
        let mut genesis = Box::new(World::new());
        genesis.chain_resource_manifest.world_id = "world".into();
        genesis.chain_resource_manifest.chain_id = "canonical".into();
        genesis
            .set_governance_finality_signer_registry(GovernanceFinalitySignerRegistry {
                slot_id: "activation".into(),
                threshold: 1,
                threshold_bps: 10000,
                signer_bindings: BTreeMap::from([(
                    SIGNER_NODE.into(),
                    hex::encode(key.verifying_key().to_bytes()),
                )]),
                validator_stakes: BTreeMap::from([(SIGNER_NODE.into(), 100)]),
            })
            .unwrap();
        let snapshot = genesis.governance_effective_finality_epoch_snapshot(0);
        genesis
            .set_governance_finality_epoch_snapshot(snapshot.clone())
            .unwrap();

        let module_manifest = signed_module_manifest(&key);
        let mut wasm_before = genesis.clone();
        wasm_before
            .module_artifacts
            .insert(module_manifest.wasm_hash.clone());
        wasm_before
            .module_artifact_bytes
            .insert(module_manifest.wasm_hash.clone(), Arc::from(WASM));

        let plan_bytes =
            encode_rule_plan_v1(&sample_plan(&module_manifest), wire_bounds()).unwrap();
        let mut gov_manifest = wasm_before.manifest().clone();
        gov_manifest.version += 1;
        gov_manifest.content = json!({
            MANIFEST_FIELD_RULE_PLAN_V1: {
                "digest": sha256_hex(&plan_bytes),
                "byte_length": plan_bytes.len().to_string(),
            },
            "module_changes": {
                "register": [&module_manifest],
                "activate": [{
                    "module_id": &module_manifest.module_id,
                    "version": &module_manifest.version,
                }],
            },
        });
        let proposal_id = wasm_before
            .propose_manifest_update(gov_manifest, "operator")
            .unwrap();
        let approved_hash = wasm_before.shadow_proposal(proposal_id).unwrap();
        wasm_before
            .approve_proposal(proposal_id, "operator", ProposalDecision::Approve)
            .unwrap();
        let payload = GovernanceFinalityCertificate::signing_payload_v1(
            proposal_id,
            &approved_hash,
            7,
            0,
            &snapshot.validator_set_hash,
            &snapshot.stake_root,
            snapshot.threshold_bps,
            snapshot.effective_min_unique_signers(),
            SIGNER_NODE,
        );
        let signature = format!(
            "{}{}",
            GovernanceFinalityCertificate::SIGNATURE_PREFIX_ED25519_V1,
            hex::encode(key.sign(&payload).to_bytes())
        );
        let certificate = GovernanceFinalityCertificate {
            proposal_id,
            manifest_hash: approved_hash,
            consensus_height: 7,
            epoch_id: 0,
            min_unique_signers: snapshot.effective_min_unique_signers(),
            threshold: snapshot.threshold,
            validator_set_hash: snapshot.validator_set_hash,
            stake_root: snapshot.stake_root,
            threshold_bps: snapshot.threshold_bps,
            signatures: BTreeMap::from([(SIGNER_NODE.into(), signature)]),
        };
        let wasm_receipt = encode_canonical_cbor(&certificate).unwrap();
        let mut wasm_after = wasm_before.clone();
        let applied_hash = wasm_after
            .apply_proposal_with_finality(certificate.proposal_id, &certificate)
            .unwrap();

        let mut wasm_target_world = wasm_after.clone();
        wasm_target_world.state.module_instances.insert(
            INSTANCE_ID.into(),
            ModuleInstanceState {
                instance_id: INSTANCE_ID.into(),
                module_id: module_manifest.module_id.clone(),
                module_version: module_manifest.version.clone(),
                wasm_hash: module_manifest.wasm_hash.clone(),
                owner_agent_id: "operator".into(),
                install_target: Default::default(),
                active: true,
                installed_at: 0,
            },
        );

        let binding = Binding {
            module_id: module_manifest.module_id.clone(),
            module_version: module_manifest.version.clone(),
            wasm_hash: Hash32::hex(&module_manifest.wasm_hash).unwrap(),
            artifact_identity_hash: paid_artifact_identity_hash(
                module_manifest.artifact_identity.as_ref().unwrap(),
            ),
        };
        let wasm_core = Core {
            schema_version: "VersionActivationV1".into(),
            scope: CoreScope {
                world_id: "world".into(),
                branch_id: "canonical".into(),
            },
            proposal_id: certificate.proposal_id.to_string(),
            prior_activation_id: Some(Hash32(GENESIS_ACTIVATION)),
            base_manifest_hash: Hash32(manifest_digest(&wasm_before)),
            new_manifest_hash: Hash32::hex(&applied_hash).unwrap(),
            from_execution_version: EXECUTION_VERSION_NATIVE_V0.into(),
            to_execution_version: EXECUTION_VERSION_RULE_PLAN_V1.into(),
            effective_canonical_height: effective_height,
            metering_schedule_version: "schedule-1".into(),
            metering_schedule_hash: Hash32(METERING_HASH),
            artifact_identities: vec![binding],
            compatibility_declaration_hash: Hash32([5; 32]),
            migrations: Vec::new(),
            governance_receipt_ref: reference(&wasm_receipt),
        };
        let wasm_core_bytes = encode_canonical_cbor(&wasm_core).unwrap();
        let wasm_activation_id = domain_hash(b"oasis7/version-activation/v1", &wasm_core_bytes);

        Self {
            key,
            genesis_world: genesis,
            wasm_before,
            wasm_after,
            wasm_target_world,
            wasm_core,
            wasm_core_bytes,
            wasm_activation_id,
            wasm_receipt,
            plan_bytes,
            module_manifest,
        }
    }

    fn wasm_transition(&self, inclusion_height: u64, tag: u8) -> GovernedActivationInput<'_> {
        GovernedActivationInput {
            inclusion_height,
            inclusion_block_hash: [tag; 32],
            core_bytes: &self.wasm_core_bytes,
            activation_id: self.wasm_activation_id,
            before: &self.wasm_before,
            governance_receipt: &self.wasm_receipt,
            after: &self.wasm_after,
            plan_bytes: Some(&self.plan_bytes),
        }
    }

    fn rollback_to_native(
        &self,
        consensus_height: u64,
        effective_height: u64,
    ) -> (Box<World>, Box<World>, Core, Vec<u8>, RuleHashV1, Vec<u8>) {
        let mut before = self.wasm_target_world.clone();
        let snapshot = before.governance_effective_finality_epoch_snapshot(0);
        let mut rollback_manifest = before.manifest().clone();
        rollback_manifest.version += 1;
        rollback_manifest.content = json!({
            "module_changes": {
                "deactivate": [{
                    "module_id": &self.module_manifest.module_id,
                    "reason": "governed rollback to native/v0",
                }],
            },
        });
        let proposal_id = before
            .propose_manifest_update(rollback_manifest, "operator")
            .unwrap();
        let approved_hash = before.shadow_proposal(proposal_id).unwrap();
        before
            .approve_proposal(proposal_id, "operator", ProposalDecision::Approve)
            .unwrap();
        let payload = GovernanceFinalityCertificate::signing_payload_v1(
            proposal_id,
            &approved_hash,
            consensus_height,
            0,
            &snapshot.validator_set_hash,
            &snapshot.stake_root,
            snapshot.threshold_bps,
            snapshot.effective_min_unique_signers(),
            SIGNER_NODE,
        );
        let signature = format!(
            "{}{}",
            GovernanceFinalityCertificate::SIGNATURE_PREFIX_ED25519_V1,
            hex::encode(self.key.sign(&payload).to_bytes())
        );
        let certificate = GovernanceFinalityCertificate {
            proposal_id,
            manifest_hash: approved_hash,
            consensus_height,
            epoch_id: 0,
            min_unique_signers: snapshot.effective_min_unique_signers(),
            threshold: snapshot.threshold,
            validator_set_hash: snapshot.validator_set_hash,
            stake_root: snapshot.stake_root,
            threshold_bps: snapshot.threshold_bps,
            signatures: BTreeMap::from([(SIGNER_NODE.into(), signature)]),
        };
        let receipt = encode_canonical_cbor(&certificate).unwrap();
        let mut after = before.clone();
        let applied_hash = after
            .apply_proposal_with_finality(certificate.proposal_id, &certificate)
            .unwrap();
        let core = Core {
            schema_version: "VersionActivationV1".into(),
            scope: CoreScope {
                world_id: "world".into(),
                branch_id: "canonical".into(),
            },
            proposal_id: certificate.proposal_id.to_string(),
            prior_activation_id: Some(Hash32(self.wasm_activation_id)),
            base_manifest_hash: Hash32(manifest_digest(&before)),
            new_manifest_hash: Hash32::hex(&applied_hash).unwrap(),
            from_execution_version: EXECUTION_VERSION_RULE_PLAN_V1.into(),
            to_execution_version: EXECUTION_VERSION_NATIVE_V0.into(),
            effective_canonical_height: effective_height,
            metering_schedule_version: "schedule-native".into(),
            metering_schedule_hash: Hash32([7; 32]),
            artifact_identities: Vec::new(),
            compatibility_declaration_hash: Hash32([8; 32]),
            migrations: Vec::new(),
            governance_receipt_ref: reference(&receipt),
        };
        let core_bytes = encode_canonical_cbor(&core).unwrap();
        let activation_id = domain_hash(b"oasis7/version-activation/v1", &core_bytes);
        (before, after, core, core_bytes, activation_id, receipt)
    }
}

fn with_compile_contracts<T>(f: impl FnOnce(GovernedCompileContracts<'_>) -> T) -> T {
    let d = descriptor();
    let limits = plan_limits();
    let from_source = RuleInputRefV1::Source(0);
    let from_node = RuleInputRefV1::EarlierNode { node: 0, column: 0 };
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
        descriptor: &d,
        inputs: &node_inputs,
        outputs: &source_columns,
    }];
    let sinks = [SinkColumns {
        descriptor: &d,
        inputs: &sink_inputs,
    }];
    let columns = [GroupColumns {
        group_id: "g",
        source: &d,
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
        adapter: &d,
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
        instance_id: INSTANCE_ID,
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
    let node_contracts = [GovernedNodeContract {
        group_id: "g",
        node_id: "n",
        system_id: "s",
        instance_id: INSTANCE_ID,
        descriptor: &d,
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
    f(GovernedCompileContracts {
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
        node_contracts: &node_contracts,
        node_limits: GovernedNodeLimits {
            groups: 1,
            nodes: 1,
            artifact_bytes: WASM.len(),
            total_artifact_bytes: WASM.len(),
        },
    })
}

#[test]
fn resolve_active_rule_binding_mints_paid_governed_plan_and_handles_announced_or_rolled_back_cuts()
{
    let fx = GovernedFixture::new(10);
    let genesis_hash = manifest_digest(&fx.genesis_world);
    let origin = GovernedAnchorOrigin::GenesisNativeV0 {
        activation_id: GENESIS_ACTIVATION,
        governing_manifest_hash: genesis_hash,
        metering_schedule_hash: [2; 32],
    };

    // 1. Announced at height 7, effective at height 10: at target height 8, the upgrade
    // is cryptographically authenticated but NativeV0 remains the active binding.
    {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 200_000, || false).unwrap();
        let transitions = [fx.wasm_transition(7, 0xaa)];
        let target = cut(8, 0xbb);
        let binding = fx
            .genesis_world
            .resolve_active_rule_binding(
                GovernedRuleResolutionRequest {
                    anchor: cut(0, 0x01),
                    origin,
                    target,
                    covered_through: target,
                    transitions: &transitions,
                    limits: activation_limits(),
                    compile: None,
                },
                &mut ctx,
            )
            .unwrap();
        drop(ctx);
        assert!(matches!(
            binding,
            ActiveRuleBinding::NativeV0 {
                activation_id,
                governing_manifest_hash,
                metering_schedule_hash,
            } if activation_id == GENESIS_ACTIVATION
                && governing_manifest_hash == genesis_hash
                && metering_schedule_hash == [2; 32]
        ));
        assert_eq!(memory.used(), 0);
    }

    // 2. At target height 10 (inclusive effective boundary), GovernedPlan is minted on paid memory.
    {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 200_000, || false).unwrap();
        let transitions = [fx.wasm_transition(7, 0xaa)];
        let target = cut(10, 0xcc);
        let binding = with_compile_contracts(|compile| {
            fx.wasm_target_world.resolve_active_rule_binding(
                GovernedRuleResolutionRequest {
                    anchor: cut(0, 0x01),
                    origin,
                    target,
                    covered_through: target,
                    transitions: &transitions,
                    limits: activation_limits(),
                    compile: Some(compile),
                },
                &mut ctx,
            )
        })
        .unwrap();
        drop(ctx);
        let ActiveRuleBinding::GovernedPlan(token) = binding else {
            panic!("expected GovernedPlan at height 10");
        };
        assert_eq!(token.spec(), &RULE_PLAN_V1_EXECUTION_SPEC);
        assert_eq!(token.execution_version(), EXECUTION_VERSION_RULE_PLAN_V1);
        assert_eq!(token.activation_id(), fx.wasm_activation_id);
        assert_eq!(
            token.governing_manifest_hash(),
            fx.wasm_core.new_manifest_hash.0
        );
        assert_eq!(token.metering_schedule_hash(), METERING_HASH);
        assert_eq!(
            token.node_summary(),
            GovernedNodeSummary {
                nodes: 1,
                artifact_bytes: WASM.len(),
            }
        );
        assert!(token.reserved_bytes() > 0);
        assert_eq!(memory.used(), token.reserved_bytes());
        drop(token);
        assert_eq!(memory.used(), 0);
    }

    // 3. Compacted checkpoint anchor already at GovernedActivation ("wasm/v1") mints token directly.
    {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 200_000, || false).unwrap();
        let anchor_ev = fx.wasm_transition(7, 0xaa);
        let anchor_cut = cut(10, 0xcc);
        let target = cut(12, 0xdd);
        let binding = with_compile_contracts(|compile| {
            fx.wasm_target_world.resolve_active_rule_binding(
                GovernedRuleResolutionRequest {
                    anchor: anchor_cut,
                    origin: GovernedAnchorOrigin::GovernedActivation(anchor_ev),
                    target,
                    covered_through: target,
                    transitions: &[],
                    limits: activation_limits(),
                    compile: Some(compile),
                },
                &mut ctx,
            )
        })
        .unwrap();
        drop(ctx);
        let ActiveRuleBinding::GovernedPlan(token) = binding else {
            panic!("expected GovernedPlan from compacted anchor");
        };
        assert_eq!(token.activation_id(), fx.wasm_activation_id);
        assert_eq!(memory.used(), token.reserved_bytes());
        drop(token);
        assert_eq!(memory.used(), 0);
    }

    // 4. Governed rollback ("wasm/v1" -> "native/v0") authenticates deactivation & carrier removal.
    {
        let (rb_before, rb_after, rb_core, rb_core_bytes, rb_activation_id, rb_receipt) =
            fx.rollback_to_native(14, 15);
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 400_000, || false).unwrap();
        let transitions = [
            fx.wasm_transition(7, 0xaa),
            GovernedActivationInput {
                inclusion_height: 14,
                inclusion_block_hash: [0xee; 32],
                core_bytes: &rb_core_bytes,
                activation_id: rb_activation_id,
                before: &rb_before,
                governance_receipt: &rb_receipt,
                after: &rb_after,
                plan_bytes: None,
            },
        ];
        let target = cut(15, 0xff);
        let binding = rb_after
            .resolve_active_rule_binding(
                GovernedRuleResolutionRequest {
                    anchor: cut(0, 0x01),
                    origin,
                    target,
                    covered_through: target,
                    transitions: &transitions,
                    limits: activation_limits(),
                    compile: None,
                },
                &mut ctx,
            )
            .unwrap();
        drop(ctx);
        assert!(matches!(
            binding,
            ActiveRuleBinding::NativeV0 {
                activation_id,
                governing_manifest_hash,
                metering_schedule_hash,
            } if activation_id == rb_activation_id
                && governing_manifest_hash == rb_core.new_manifest_hash.0
                && metering_schedule_hash == [7; 32]
        ));
        assert_eq!(memory.used(), 0);

        // Smuggling plan_bytes into a "native/v0" rollback must fail closed.
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 400_000, || false).unwrap();
        let bad_transitions = [
            fx.wasm_transition(7, 0xaa),
            GovernedActivationInput {
                plan_bytes: Some(&fx.plan_bytes),
                ..transitions[1]
            },
        ];
        assert!(matches!(
            rb_after.resolve_active_rule_binding(
                GovernedRuleResolutionRequest {
                    anchor: cut(0, 0x01),
                    origin,
                    target,
                    covered_through: target,
                    transitions: &bad_transitions,
                    limits: activation_limits(),
                    compile: None,
                },
                &mut ctx,
            ),
            Err(GovernedRuleBindingError::ActivationEvidence(
                "native execution version forbids rule plan material"
            ))
        ));
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn resolve_active_rule_binding_fails_closed_on_inactive_frozen_or_mismatched_target_world_and_memory_deficit()
 {
    let fx = GovernedFixture::new(10);
    let genesis_hash = manifest_digest(&fx.genesis_world);
    let origin = GovernedAnchorOrigin::GenesisNativeV0 {
        activation_id: GENESIS_ACTIVATION,
        governing_manifest_hash: genesis_hash,
        metering_schedule_hash: [2; 32],
    };
    let transitions = [fx.wasm_transition(7, 0xaa)];
    let target = cut(10, 0xcc);

    // 1. Target World manifest mismatch fails closed.
    {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 200_000, || false).unwrap();
        let err = with_compile_contracts(|compile| {
            fx.genesis_world.resolve_active_rule_binding(
                GovernedRuleResolutionRequest {
                    anchor: cut(0, 0x01),
                    origin,
                    target,
                    covered_through: target,
                    transitions: &transitions,
                    limits: activation_limits(),
                    compile: Some(compile),
                },
                &mut ctx,
            )
        });
        assert!(matches!(
            err,
            Err(GovernedRuleBindingError::WorldManifestMismatch)
        ));
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }

    // 2. Module deactivated in target World fails closed.
    {
        let mut deactivated_world = fx.wasm_target_world.clone();
        deactivated_world
            .module_registry
            .active
            .remove(&fx.module_manifest.module_id);
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 200_000, || false).unwrap();
        let err = with_compile_contracts(|compile| {
            deactivated_world.resolve_active_rule_binding(
                GovernedRuleResolutionRequest {
                    anchor: cut(0, 0x01),
                    origin,
                    target,
                    covered_through: target,
                    transitions: &transitions,
                    limits: activation_limits(),
                    compile: Some(compile),
                },
                &mut ctx,
            )
        });
        assert!(matches!(
            err,
            Err(GovernedRuleBindingError::InactiveOrFrozenModule)
        ));
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }

    // 3. Module admission-frozen in target World fails closed.
    {
        let mut frozen_world = fx.wasm_target_world.clone();
        let freeze_key = ModuleAdmissionFreeze::key(
            &fx.module_manifest.module_id,
            &fx.module_manifest.version,
            &fx.module_manifest.wasm_hash,
        );
        frozen_world.state.module_admission_freezes.insert(
            freeze_key,
            ModuleAdmissionFreeze {
                module_id: fx.module_manifest.module_id.clone(),
                module_version: fx.module_manifest.version.clone(),
                wasm_hash: fx.module_manifest.wasm_hash.clone(),
                rollback_proposal_id: 99,
                source_release_request_id: None,
                reason: "incident freeze".into(),
            },
        );
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 200_000, || false).unwrap();
        let err = with_compile_contracts(|compile| {
            frozen_world.resolve_active_rule_binding(
                GovernedRuleResolutionRequest {
                    anchor: cut(0, 0x01),
                    origin,
                    target,
                    covered_through: target,
                    transitions: &transitions,
                    limits: activation_limits(),
                    compile: Some(compile),
                },
                &mut ctx,
            )
        });
        assert!(matches!(
            err,
            Err(GovernedRuleBindingError::InactiveOrFrozenModule)
        ));
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }

    // 4. NativeV0 target World smuggling "rule_plan_v1" carrier fails closed.
    {
        let mut smuggled_native = fx.genesis_world.clone();
        smuggled_native.manifest.content = json!({
            MANIFEST_FIELD_RULE_PLAN_V1: {
                "digest": sha256_hex(&fx.plan_bytes),
                "byte_length": fx.plan_bytes.len().to_string(),
            }
        });
        let smuggled_hash = manifest_digest(&smuggled_native);
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 200_000, || false).unwrap();
        let err = smuggled_native.resolve_active_rule_binding(
            GovernedRuleResolutionRequest {
                anchor: cut(0, 0x01),
                origin: GovernedAnchorOrigin::GenesisNativeV0 {
                    activation_id: GENESIS_ACTIVATION,
                    governing_manifest_hash: smuggled_hash,
                    metering_schedule_hash: [2; 32],
                },
                target: cut(0, 0x01),
                covered_through: cut(0, 0x01),
                transitions: &[],
                limits: activation_limits(),
                compile: None,
            },
            &mut ctx,
        );
        assert!(matches!(
            err,
            Err(GovernedRuleBindingError::CarrierPresence)
        ));
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }

    // 5. Tight MemoryBudget deficit fails closed with zero leaked bytes.
    {
        let memory = MemoryBudget::new(2048, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 200_000, || false).unwrap();
        let err = with_compile_contracts(|compile| {
            fx.wasm_target_world.resolve_active_rule_binding(
                GovernedRuleResolutionRequest {
                    anchor: cut(0, 0x01),
                    origin,
                    target,
                    covered_through: target,
                    transitions: &transitions,
                    limits: activation_limits(),
                    compile: Some(compile),
                },
                &mut ctx,
            )
        });
        assert!(matches!(err, Err(GovernedRuleBindingError::Control(_))));
        assert!(ctx.is_poisoned());
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }

    // 6. Unbound, wrong-world_id, or wrong-chain_id target or historical World fails closed.
    for case in 0..4 {
        let mut target_w = fx.wasm_target_world.clone();
        let mut before_w = fx.wasm_before.clone();
        match case {
            0 => target_w.chain_resource_manifest.world_id = "unbound".into(),
            1 => target_w.chain_resource_manifest.world_id = "other-world".into(),
            2 => target_w.chain_resource_manifest.chain_id = "other-branch".into(),
            _ => before_w.chain_resource_manifest.chain_id = "unbound".into(),
        }
        let custom_transitions = [GovernedActivationInput {
            inclusion_height: 10,
            inclusion_block_hash: [0x10; 32],
            core_bytes: &fx.wasm_core_bytes,
            activation_id: fx.wasm_activation_id,
            before: &before_w,
            governance_receipt: &fx.wasm_receipt,
            after: &fx.wasm_after,
            plan_bytes: Some(&fx.plan_bytes),
        }];
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 200_000, || false).unwrap();
        let err = with_compile_contracts(|compile| {
            target_w.resolve_active_rule_binding(
                GovernedRuleResolutionRequest {
                    anchor: cut(0, 0x01),
                    origin,
                    target,
                    covered_through: target,
                    transitions: &custom_transitions,
                    limits: activation_limits(),
                    compile: Some(compile),
                },
                &mut ctx,
            )
        });
        assert!(matches!(
            err,
            Err(GovernedRuleBindingError::ActivationHistory)
        ));
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }

    // 7. Selecting a governed RulePlanV1 without compile contracts fails closed with MissingPlanContracts.
    {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 200_000, || false).unwrap();
        let err = fx.wasm_target_world.resolve_active_rule_binding(
            GovernedRuleResolutionRequest {
                anchor: cut(0, 0x01),
                origin,
                target,
                covered_through: target,
                transitions: &transitions,
                limits: activation_limits(),
                compile: None,
            },
            &mut ctx,
        );
        assert!(matches!(
            err,
            Err(GovernedRuleBindingError::MissingPlanContracts)
        ));
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
