//! End-to-end Linux real-worker (`SealedFd`) tests for the Runtime multi-group
//! serial `RulePlan` host and private `TickFrame` transaction (#9173).

use super::super::*;
use crate::{
    Action, DomainEvent, GovernanceFinalityCertificate, GovernanceFinalitySignerRegistry,
    ProposalDecision,
    state::ModuleInstanceState,
    util::{hash_json, sha256_hex},
    world::{
        GovernedActivationInput, GovernedActivationLimits, GovernedAnchorOrigin,
        GovernedCompileContracts, GovernedNodeContract, GovernedNodeLimits, GovernedRuleCut,
        GovernedRuleResolutionRequest, GovernedRuleScope, World,
        activation_evidence::{
            EXECUTION_VERSION_NATIVE_V0,
            core::{Binding, Core, Hash32, Reference, Scope as CoreScope, domain_hash},
        },
        paged_actions::{
            raw_command_worker_tests::{binary, install},
            tests::{Pages, bootstrap_with_roots, no_stop, pages, quota, work},
        },
    },
};
use ed25519_dalek::{Signer, SigningKey};
use oasis7_agent_api::world_action::{GeoPos, WorldRuleCommandV1};
use oasis7_formal_protocol::incremental_execution::RootSetV1;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
    ModuleArtifactIdentity, ModuleEmit, ModuleKind, ModuleLimits, ModuleManifest, ModuleOutput,
    ModuleRecord, ModuleRegistry, ModuleRole, ModuleSubscription, encode_canonical_cbor,
    rule_plan::{
        EXECUTION_VERSION_RULE_PLAN_V1, MANIFEST_FIELD_RULE_PLAN_V1, RuleBatchLimitsV1,
        RuleDescriptorRefV1, RuleGroupV1, RuleInputRefV1, RuleNodeV1, RulePlanLimitsV1, RulePlanV1,
        RuleSinkV1, RuleWireBoundsV1, encode_rule_plan_v1,
    },
};
use oasis7_wasm_orchestrator::{
    BatchRange, CancellationPort, ColumnContract, CompileContracts, GroupColumns,
    GroupResourceBound, InputContract, NodeColumns, NodeResourceBound, OrderedWrite,
    RequiredSettlement, ResolvedSettlement, SerialCallSite, SettlementGroup, SettlementLimits,
    SinkColumns,
};
use serde_json::json;
use std::{collections::BTreeMap, fs::File, sync::Arc};

pub(in crate::world) const MAX_OWNED: usize = 1 << 20;
const SIGNER_NODE: &str = "rule-plan-signer";
const METERING_HASH: RuleHashV1 = [0x44; 32];
const GENESIS_ACTIVATION: RuleHashV1 = [0x11; 32];

static RULE_PLAN_HEAVY_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(in crate::world) fn lock_rule_plan_heavy_test() -> std::sync::MutexGuard<'static, ()> {
    RULE_PLAN_HEAVY_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(in crate::world) fn with_installed_worker(test: impl FnOnce(&MemoryBudget, &File)) {
    let _heavy_guard = lock_rule_plan_heavy_test();
    let (file, len) = binary();
    let total = len + (700 << 20);
    let memory = MemoryBudget::new(total, 0).unwrap();
    let worker = install(file, len, &memory);
    let baseline = memory.used();
    test(&memory, &worker.file);
    assert_eq!(memory.used(), baseline);
    drop(worker);
    assert_eq!(memory.used(), 0);
}

pub(in crate::world) fn raw_worker<'a>(
    file: &'a File,
    stop: &'a AtomicBool,
) -> RawCommandWorker<'a> {
    RawCommandWorker {
        executable: WorkerExecutableV1::SealedFd(file),
        limits: WorkerLimitsV1 {
            address_space_bytes: 512 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 4096,
            wall_time_ms: 10_000,
        },
        cancelled: stop,
        maximum_owned: MAX_OWNED,
    }
}

fn wire_bounds() -> RuleWireBoundsV1 {
    RuleWireBoundsV1 {
        max_bytes: 16_384,
        max_items: 1024,
    }
}

fn desc(id: &str) -> RuleDescriptorRefV1 {
    RuleDescriptorRefV1 {
        id: id.into(),
        version: "1".into(),
        hash: [0x33; 32],
    }
}

#[derive(Clone, Copy)]
pub(in crate::world) enum RuleGuestKind {
    AddDelta(u8),
    Trap,
}

/// Build a real WAT-compiled `Pure/Domain` rule-plan WASM module that extracts
/// `trace_id`, 1-byte `first` ordinal, and 1-byte input value (`0..=21`) from
/// the canonical CBOR `ModuleCallInput` and returns `[[first, [val + delta]]]`.
fn build_rule_guest_wasm(group_id: &str, node_id: &str, kind: RuleGuestKind) -> Vec<u8> {
    struct NeverStop;
    impl CancellationPort for NeverStop {
        fn check(&mut self) -> Result<(), PortError> {
            Ok(())
        }
    }
    struct ProbeAlloc<'a>(&'a MemoryBudget);
    impl CanonicalCborAllocator for ProbeAlloc<'_> {
        type Charge = MemoryReservation;
        fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
            self.0
                .reserve(bytes, MemoryClass::Ordinary)
                .map_err(|_| CanonicalCborStreamError::ResourceLimited("probe"))
        }
    }

    let probe_mem = MemoryBudget::new(4 << 20, 0).unwrap();
    let alloc = ProbeAlloc(&probe_mem);
    let d = desc("probe");
    let batch_limits = RuleBatchLimitsV1 {
        rows: 1,
        input_bytes: 4096,
        request_bytes: 32_768,
        output_bytes: 1024,
        batches: 4,
    };
    let module_limits = ModuleLimits {
        max_mem_bytes: 16 << 20,
        max_gas: 500_000,
        max_call_rate: 8,
        max_output_bytes: 1024,
        max_effects: 0,
        max_emits: 1,
    };
    let probe_node = RuleNodeV1 {
        node_id: node_id.into(),
        system_id: "sys.power".into(),
        instance_id: format!("inst.{group_id}.{node_id}"),
        module_id: format!("mod.{group_id}.{node_id}"),
        module_version: "1.0.0".into(),
        module_manifest_hash: [0x22; 32],
        wasm_hash: [0x55; 32],
        interface_version: "wasm-1".into(),
        metering_schedule_hash: METERING_HASH,
        schema: d,
        inputs: vec![RuleInputRefV1::Source(0)],
        batch_limits: batch_limits.clone(),
    };
    let site = SerialCallSite {
        binding: ExecutionBinding {
            execution: [0x11; 32],
            plan: [0x22; 32],
            candidate_read_point: [0x33; 32],
        },
        group_id,
        node: &probe_node,
        time: 1,
        journal_height: 0,
        world_config_hash: [0x99; 32],
        wasm: Arc::from(&b"\x01"[..]),
        module_limits: &module_limits,
        effective: &batch_limits,
        outputs: &[(0, 23)],
        bounds: wire_bounds(),
    };

    let prep = |first: u64, val: u64| {
        let mut stream = CanonicalCborStreamContextV1::new(&alloc, work(), || false);
        site.prepare(
            BatchRange { first, rows: 1 },
            &[&[val]],
            &mut stream,
            &mut NeverStop,
        )
        .unwrap()
    };
    let c_r0_v3 = prep(0, 3);
    let c_r1_v3 = prep(1, 3);
    let c_r0_v4 = prep(0, 4);

    let req0 = c_r0_v3.request();
    let trace_in_offset = req0
        .input
        .windows(64)
        .position(|s| s == req0.trace_id.as_bytes())
        .unwrap();
    let ord_in_offset = (0..req0.input.len())
        .filter(|&i| !(trace_in_offset..trace_in_offset + 64).contains(&i))
        .find(|&i| req0.input[i] == 0 && c_r1_v3.request().input[i] == 1)
        .expect("CBOR row ordinal offset");
    let val_in_offset = (0..req0.input.len())
        .filter(|&i| !(trace_in_offset..trace_in_offset + 64).contains(&i))
        .find(|&i| req0.input[i] == 3 && c_r0_v4.request().input[i] == 4)
        .expect("CBOR row value offset");

    let trace_placeholder = "x".repeat(64);
    let mk_tpl = |ord: u64, val: u64| {
        encode_canonical_cbor(&ModuleOutput {
            new_state: None,
            effects: vec![],
            tick_lifecycle: None,
            output_bytes: 0,
            emits: vec![ModuleEmit {
                kind: "runtime.rule_result.v1".into(),
                payload: json!([1, trace_placeholder, [[ord, [val]]]]),
            }],
        })
        .unwrap()
    };
    let tpl_0_5 = mk_tpl(0, 5);
    let tpl_1_5 = mk_tpl(1, 5);
    let tpl_0_6 = mk_tpl(0, 6);

    let trace_out_target = 16
        + tpl_0_5
            .windows(64)
            .position(|s| s == trace_placeholder.as_bytes())
            .unwrap();
    let ord_out_target = 16
        + (0..tpl_0_5.len())
            .find(|&i| tpl_0_5[i] != tpl_1_5[i])
            .unwrap();
    let val_out_target = 16
        + (0..tpl_0_5.len())
            .find(|&i| tpl_0_5[i] != tpl_0_6[i])
            .unwrap();
    let escaped = tpl_0_5
        .iter()
        .map(|b| format!("\\{b:02x}"))
        .collect::<String>();
    let op = match kind {
        RuleGuestKind::AddDelta(delta) => format!(
            "i32.const {trace_out_target} local.get 0 i32.const {trace_in_offset} i32.add i32.const 64 memory.copy \
             i32.const {ord_out_target} local.get 0 i32.const {ord_in_offset} i32.add i32.load8_u i32.store8 \
             i32.const {val_out_target} local.get 0 i32.const {val_in_offset} i32.add i32.load8_u i32.const {delta} i32.add i32.store8"
        ),
        RuleGuestKind::Trap => "unreachable".into(),
    };
    let out_len = tpl_0_5.len();
    let wat = format!(
        r#"(module (memory (export "memory") 1 1)
        (data (i32.const 16) "{escaped}")
        (func (export "alloc") (param i32) (result i32) i32.const 4096)
        (func (export "call") (param i32 i32) (result i32 i32)
            {op}
            i32.const 16 i32.const {out_len}))"#
    );
    wat.into_bytes()
}

/// Build a real WAT-compiled `post_event` subscriber (`Pure/Rule`) that either
/// emits `ModuleEmitted` (`audit.rule_seen`) or traps (`unreachable`).
fn build_subscriber_wasm(trap: bool) -> Vec<u8> {
    let raw = encode_canonical_cbor(&ModuleOutput {
        new_state: None,
        effects: vec![],
        tick_lifecycle: None,
        output_bytes: 0,
        emits: vec![ModuleEmit {
            kind: "audit.rule_seen".into(),
            payload: json!({"seen": 1}),
        }],
    })
    .unwrap();
    let escaped = raw.iter().map(|b| format!("\\{b:02x}")).collect::<String>();
    let body = if trap {
        "unreachable".to_string()
    } else {
        format!("i32.const 16 i32.const {}", raw.len())
    };
    let wat = format!(
        r#"(module (memory (export "memory") 1 1)
        (data (i32.const 16) "{escaped}")
        (func (export "alloc") (param i32) (result i32) i32.const 4096)
        (func (export "call") (param i32 i32) (result i32 i32) {body}))"#
    );
    wat.into_bytes()
}

fn signed_rule_manifest(key: &SigningKey, module_id: &str, wasm_bytes: &[u8]) -> ModuleManifest {
    let wasm_hash = sha256_hex(wasm_bytes);
    let source_hash = sha256_hex(module_id.as_bytes());
    let build_manifest_hash = sha256_hex(b"build-9173");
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
        module_id: module_id.into(),
        name: module_id.into(),
        version: "1.0.0".into(),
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
            max_mem_bytes: 16 << 20,
            max_gas: 500_000,
            max_call_rate: 8,
            max_output_bytes: 1024,
            max_effects: 0,
            max_emits: 1,
        },
    }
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

#[derive(Clone, Copy)]
pub(in crate::world) enum SubscriberMode {
    None,
    EmitAudit,
    Trap,
}

pub(in crate::world) struct TwoGroupGovernedWorld {
    pub(super) genesis_world: Box<World>,
    wasm_before: Box<World>,
    wasm_after: Box<World>,
    pub(super) target_world: Box<World>,
    core_bytes: Vec<u8>,
    activation_id: RuleHashV1,
    receipt_bytes: Vec<u8>,
    plan_bytes: Vec<u8>,
    pub(super) g0_wasm_hash: String,
    wasm_len_max: usize,
    wasm_len_sum: usize,
}

impl TwoGroupGovernedWorld {
    pub(in crate::world) fn build(g1_kind: RuleGuestKind, subscriber: SubscriberMode) -> Self {
        let key = SigningKey::from_bytes(&[0x5a; 32]);
        let mut genesis = Box::new(World::new());
        genesis.chain_resource_manifest.world_id = "world".into();
        genesis.chain_resource_manifest.chain_id = "canonical".into();
        genesis
            .set_governance_finality_signer_registry(GovernanceFinalitySignerRegistry {
                slot_id: "activation".into(),
                threshold: 1,
                threshold_bps: 10_000,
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

        let wasm_g0 = build_rule_guest_wasm("g0", "n0", RuleGuestKind::AddDelta(0));
        let wasm_g1 = build_rule_guest_wasm("g1", "n1", g1_kind);
        let m_g0 = signed_rule_manifest(&key, "mod.g0.n0", &wasm_g0);
        let m_g1 = signed_rule_manifest(&key, "mod.g1.n1", &wasm_g1);
        let wasm_len_max = wasm_g0.len().max(wasm_g1.len());
        let wasm_len_sum = wasm_g0.len() + wasm_g1.len();

        let mut wasm_before = genesis.clone();
        for (m, bytes) in [(&m_g0, &wasm_g0), (&m_g1, &wasm_g1)] {
            wasm_before.module_artifacts.insert(m.wasm_hash.clone());
            wasm_before
                .module_artifact_bytes
                .insert(m.wasm_hash.clone(), Arc::from(bytes.as_slice()));
        }

        let d_src0 = desc("power.src.g0");
        let d_src1 = desc("power.src.g1");
        let d_node = desc("power.node.v1");
        let d_sink0 = desc("power.sink.g0");
        let d_sink1 = desc("power.sink.g1");
        let mk_node = |group_id: &str, node_id: &str, m: &ModuleManifest| RuleNodeV1 {
            node_id: node_id.into(),
            system_id: "sys.power".into(),
            instance_id: format!("inst.{group_id}.{node_id}"),
            module_id: m.module_id.clone(),
            module_version: m.version.clone(),
            module_manifest_hash: Hash32::hex(&hash_json(m).unwrap()).unwrap().0,
            wasm_hash: Hash32::hex(&m.wasm_hash).unwrap().0,
            interface_version: "wasm-1".into(),
            metering_schedule_hash: METERING_HASH,
            schema: d_node.clone(),
            inputs: vec![RuleInputRefV1::Source(0)],
            batch_limits: RuleBatchLimitsV1 {
                rows: 1,
                input_bytes: 4096,
                request_bytes: 32_768,
                output_bytes: 1024,
                batches: 4,
            },
        };

        let plan = RulePlanV1 {
            limits: RulePlanLimitsV1 {
                groups: 2,
                nodes: 2,
                edges: 4,
                chain: 2,
                fanout: 2,
                rows: 4,
                calls: 8,
                input_bytes: 65_536,
                request_bytes: 262_144,
                output_bytes: 16_384,
                fuel: 4_000_000,
                work: 500_000,
                live_bytes: 65_536,
                original_events: 8,
            },
            groups: vec![
                RuleGroupV1 {
                    group_id: "g0".into(),
                    source: d_src0,
                    max_rows: 2,
                    nodes: vec![mk_node("g0", "n0", &m_g0)],
                    sinks: vec![RuleSinkV1 {
                        adapter: d_sink0,
                        inputs: vec![RuleInputRefV1::EarlierNode { node: 0, column: 0 }],
                    }],
                },
                RuleGroupV1 {
                    group_id: "g1".into(),
                    source: d_src1,
                    max_rows: 2,
                    nodes: vec![mk_node("g1", "n1", &m_g1)],
                    sinks: vec![RuleSinkV1 {
                        adapter: d_sink1,
                        inputs: vec![RuleInputRefV1::EarlierNode { node: 0, column: 0 }],
                    }],
                },
            ],
        };
        let plan_bytes = encode_rule_plan_v1(&plan, wire_bounds()).unwrap();

        let mut gov_manifest = wasm_before.manifest().clone();
        gov_manifest.version += 1;
        gov_manifest.content = json!({
            MANIFEST_FIELD_RULE_PLAN_V1: {
                "digest": sha256_hex(&plan_bytes),
                "byte_length": plan_bytes.len().to_string(),
            },
            "module_changes": {
                "register": [&m_g0, &m_g1],
                "activate": [
                    {"module_id": &m_g0.module_id, "version": &m_g0.version},
                    {"module_id": &m_g1.module_id, "version": &m_g1.version},
                ],
            },
        });
        let proposal_id = wasm_before
            .propose_manifest_update(gov_manifest, "operator")
            .unwrap();
        let approved_hash = wasm_before.shadow_proposal(proposal_id).unwrap();
        wasm_before
            .approve_proposal(proposal_id, "operator", ProposalDecision::Approve)
            .unwrap();
        let sig_payload = GovernanceFinalityCertificate::signing_payload_v1(
            proposal_id,
            &approved_hash,
            1,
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
            hex::encode(key.sign(&sig_payload).to_bytes())
        );
        let certificate = GovernanceFinalityCertificate {
            proposal_id,
            manifest_hash: approved_hash,
            consensus_height: 1,
            epoch_id: 0,
            min_unique_signers: snapshot.effective_min_unique_signers(),
            threshold: snapshot.threshold,
            validator_set_hash: snapshot.validator_set_hash,
            stake_root: snapshot.stake_root,
            threshold_bps: snapshot.threshold_bps,
            signatures: BTreeMap::from([(SIGNER_NODE.into(), signature)]),
        };
        let receipt_bytes = encode_canonical_cbor(&certificate).unwrap();
        let mut wasm_after = wasm_before.clone();
        let applied_hash = wasm_after
            .apply_proposal_with_finality(certificate.proposal_id, &certificate)
            .unwrap();

        let mut target_world = wasm_after.clone();
        for (inst_id, m) in [("inst.g0.n0", &m_g0), ("inst.g1.n1", &m_g1)] {
            target_world.state.module_instances.insert(
                inst_id.into(),
                ModuleInstanceState {
                    instance_id: inst_id.into(),
                    module_id: m.module_id.clone(),
                    module_version: m.version.clone(),
                    wasm_hash: m.wasm_hash.clone(),
                    owner_agent_id: "operator".into(),
                    install_target: Default::default(),
                    active: true,
                    installed_at: 0,
                },
            );
        }

        if !matches!(subscriber, SubscriberMode::None) {
            let sub_wasm = build_subscriber_wasm(matches!(subscriber, SubscriberMode::Trap));
            let sub_hash = sha256_hex(&sub_wasm);
            target_world.module_artifacts.insert(sub_hash.clone());
            target_world
                .module_artifact_bytes
                .insert(sub_hash.clone(), Arc::from(sub_wasm.as_slice()));
            let sub_manifest = ModuleManifest {
                module_id: "sub.rule.observer".into(),
                name: "sub.rule.observer".into(),
                version: "1.0.0".into(),
                kind: ModuleKind::Pure,
                role: ModuleRole::Rule,
                wasm_hash: sub_hash.clone(),
                interface_version: "wasm-1".into(),
                exports: vec!["call".into()],
                subscriptions: vec![ModuleSubscription {
                    event_kinds: vec!["world_rule.committed".into()],
                    action_kinds: Vec::new(),
                    stage: None,
                    filters: None,
                }],
                required_caps: Vec::new(),
                abi_contract: Default::default(),
                artifact_identity: None,
                limits: ModuleLimits {
                    max_mem_bytes: 16 << 20,
                    max_gas: 500_000,
                    max_call_rate: 8,
                    max_output_bytes: 1024,
                    max_effects: 0,
                    max_emits: 2,
                },
            };
            target_world
                .module_registry
                .active
                .insert(sub_manifest.module_id.clone(), sub_manifest.version.clone());
            target_world.module_registry.records.insert(
                ModuleRegistry::record_key(&sub_manifest.module_id, &sub_manifest.version),
                ModuleRecord {
                    manifest: sub_manifest.clone(),
                    registered_at: 0,
                    registered_by: "operator".into(),
                    audit_event_id: None,
                },
            );
            target_world.state.module_instances.insert(
                "inst.sub.observer".into(),
                ModuleInstanceState {
                    instance_id: "inst.sub.observer".into(),
                    module_id: sub_manifest.module_id,
                    module_version: sub_manifest.version,
                    wasm_hash: sub_hash,
                    owner_agent_id: "operator".into(),
                    install_target: Default::default(),
                    active: true,
                    installed_at: 0,
                },
            );
        }

        // Enqueue a pending FIFO business action (`RegisterAgent`) to prove
        // FIFO executes strictly after all RulePlan groups and stays untouched on rollback.
        target_world.submit_action(Action::RegisterAgent {
            agent_id: "fifo-alice".into(),
            pos: GeoPos {
                x_cm: 100_000,
                y_cm: 200_000,
                z_cm: 0,
            },
        });

        let mk_binding = |m: &ModuleManifest| Binding {
            module_id: m.module_id.clone(),
            module_version: m.version.clone(),
            wasm_hash: Hash32::hex(&m.wasm_hash).unwrap(),
            artifact_identity_hash: paid_artifact_identity_hash(
                m.artifact_identity.as_ref().unwrap(),
            ),
        };
        let core = Core {
            schema_version: "VersionActivationV1".into(),
            scope: CoreScope {
                world_id: "world".into(),
                branch_id: "canonical".into(),
            },
            proposal_id: certificate.proposal_id.to_string(),
            prior_activation_id: Some(Hash32(GENESIS_ACTIVATION)),
            base_manifest_hash: Hash32::hex(&wasm_before.current_manifest_hash().unwrap()).unwrap(),
            new_manifest_hash: Hash32::hex(&applied_hash).unwrap(),
            from_execution_version: EXECUTION_VERSION_NATIVE_V0.into(),
            to_execution_version: EXECUTION_VERSION_RULE_PLAN_V1.into(),
            effective_canonical_height: 1,
            metering_schedule_version: "zero-fee-v1".into(),
            metering_schedule_hash: Hash32(METERING_HASH),
            artifact_identities: vec![mk_binding(&m_g0), mk_binding(&m_g1)],
            compatibility_declaration_hash: Hash32([0x55; 32]),
            migrations: Vec::new(),
            governance_receipt_ref: Reference {
                digest: Hash32(Sha256::digest(&receipt_bytes).into()),
                byte_length: receipt_bytes.len() as u64,
            },
        };
        let core_bytes = encode_canonical_cbor(&core).unwrap();
        let activation_id = domain_hash(b"oasis7/version-activation/v1", &core_bytes);

        Self {
            genesis_world: genesis,
            wasm_before,
            wasm_after,
            target_world,
            core_bytes,
            activation_id,
            receipt_bytes,
            plan_bytes,
            g0_wasm_hash: m_g0.wasm_hash,
            wasm_len_max,
            wasm_len_sum,
        }
    }

    pub(in crate::world) fn mint_binding(
        &self,
        memory: &MemoryBudget,
        target_height: u64,
    ) -> ActiveRuleBinding {
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(memory, &mut io, work(), 2_000_000, || false).unwrap();
        let scope = GovernedRuleScope {
            world_id: "world",
            branch_id: "canonical",
            profile_id: "profile-9173",
        };
        let anchor = GovernedRuleCut {
            scope,
            height: 0,
            block_hash: [0x01; 32],
        };
        let target = GovernedRuleCut {
            scope,
            height: target_height,
            block_hash: if target_height == 0 {
                [0x01; 32]
            } else {
                [0x02; 32]
            },
        };
        let genesis_hash = Hash32::hex(&self.genesis_world.current_manifest_hash().unwrap())
            .unwrap()
            .0;
        let origin = GovernedAnchorOrigin::GenesisNativeV0 {
            activation_id: GENESIS_ACTIVATION,
            governing_manifest_hash: genesis_hash,
            metering_schedule_hash: [0x22; 32],
        };
        let transitions = if target_height == 0 {
            Vec::new()
        } else {
            vec![GovernedActivationInput {
                inclusion_height: 1,
                inclusion_block_hash: [0xaa; 32],
                core_bytes: &self.core_bytes,
                activation_id: self.activation_id,
                before: &self.wasm_before,
                governance_receipt: &self.receipt_bytes,
                after: &self.wasm_after,
                plan_bytes: Some(&self.plan_bytes),
            }]
        };
        let limits = RulePlanLimitsV1 {
            groups: 2,
            nodes: 2,
            edges: 4,
            chain: 2,
            fanout: 2,
            rows: 4,
            calls: 8,
            input_bytes: 65_536,
            request_bytes: 262_144,
            output_bytes: 16_384,
            fuel: 4_000_000,
            work: 500_000,
            live_bytes: 65_536,
            original_events: 8,
        };
        let d_src0 = desc("power.src.g0");
        let d_src1 = desc("power.src.g1");
        let d_node = desc("power.node.v1");
        let d_sink0 = desc("power.sink.g0");
        let d_sink1 = desc("power.sink.g1");
        let col = ColumnContract {
            semantic: "power",
            unit: "mw",
            min: 0,
            max: 23,
        };
        let r_src = RuleInputRefV1::Source(0);
        let r_n0 = RuleInputRefV1::EarlierNode { node: 0, column: 0 };
        let n_in = [InputContract {
            column: col,
            permitted: &r_src,
        }];
        let s_in = [InputContract {
            column: col,
            permitted: &r_n0,
        }];
        let out_cols = [col];
        let src_cols = [col];
        let g0_nodes = [NodeColumns {
            node_id: "n0",
            descriptor: &d_node,
            inputs: &n_in,
            outputs: &out_cols,
        }];
        let g1_nodes = [NodeColumns {
            node_id: "n1",
            descriptor: &d_node,
            inputs: &n_in,
            outputs: &out_cols,
        }];
        let g0_sinks = [SinkColumns {
            descriptor: &d_sink0,
            inputs: &s_in,
        }];
        let g1_sinks = [SinkColumns {
            descriptor: &d_sink1,
            inputs: &s_in,
        }];
        let columns = [
            GroupColumns {
                group_id: "g0",
                source: &d_src0,
                source_columns: &src_cols,
                nodes: &g0_nodes,
                sinks: &g0_sinks,
            },
            GroupColumns {
                group_id: "g1",
                source: &d_src1,
                source_columns: &src_cols,
                nodes: &g1_nodes,
                sinks: &g1_sinks,
            },
        ];
        let required = [
            RequiredSettlement {
                id: "settle.g0",
                group_id: "g0",
                read_point: "tick_start",
            },
            RequiredSettlement {
                id: "settle.g1",
                group_id: "g1",
                read_point: "after_g0",
            },
        ];
        let t0 = [ResolvedSettlement {
            adapter: &d_sink0,
            id: "settle.g0",
            read_point: "tick_start",
            writes: &["power"],
            must_be_unmodified: &[],
        }];
        let t1 = [ResolvedSettlement {
            adapter: &d_sink1,
            id: "settle.g1",
            read_point: "after_g0",
            writes: &["power"],
            must_be_unmodified: &[],
        }];
        let settlements = [
            SettlementGroup {
                group_id: "g0",
                terminals: &t0,
            },
            SettlementGroup {
                group_id: "g1",
                terminals: &t1,
            },
        ];
        let ordered_writes = [OrderedWrite {
            earlier: "settle.g0",
            later: "settle.g1",
            atom: "power",
        }];
        let nr0 = [NodeResourceBound {
            node_id: "n0",
            instance_id: "inst.g0.n0",
            batches: 2,
            input_per_call: 4096,
            request_per_call: 32_768,
            output_per_call: 1024,
            fuel_per_call: 500_000,
            work_per_call: 10_000,
            instance_call_limit: 4,
        }];
        let nr1 = [NodeResourceBound {
            node_id: "n1",
            instance_id: "inst.g1.n1",
            batches: 2,
            input_per_call: 4096,
            request_per_call: 32_768,
            output_per_call: 1024,
            fuel_per_call: 500_000,
            work_per_call: 10_000,
            instance_call_limit: 4,
        }];
        let resources = [
            GroupResourceBound {
                group_id: "g0",
                nodes: &nr0,
                other_work: 10_000,
                original_events: 2,
                live_bytes: 16_384,
            },
            GroupResourceBound {
                group_id: "g1",
                nodes: &nr1,
                other_work: 10_000,
                original_events: 2,
                live_bytes: 16_384,
            },
        ];
        let node_contracts = [
            GovernedNodeContract {
                group_id: "g0",
                node_id: "n0",
                system_id: "sys.power",
                instance_id: "inst.g0.n0",
                descriptor: &d_node,
            },
            GovernedNodeContract {
                group_id: "g1",
                node_id: "n1",
                system_id: "sys.power",
                instance_id: "inst.g1.n1",
                descriptor: &d_node,
            },
        ];
        let world_ref = if target_height == 0 {
            &self.genesis_world
        } else {
            &self.target_world
        };
        world_ref
            .resolve_active_rule_binding(
                GovernedRuleResolutionRequest {
                    anchor,
                    origin,
                    target,
                    covered_through: target,
                    transitions: &transitions,
                    limits: GovernedActivationLimits {
                        core_bytes: 65_536,
                        receipt_bytes: 16_384,
                        total_manifest_bytes: 131_072,
                        total_wasm_bytes: 65_536,
                        wire_bounds: wire_bounds(),
                        max_transitions: 4,
                    },
                    compile: (target_height > 0).then_some(GovernedCompileContracts {
                        host_limits: &limits,
                        host_usage: LogicalUsage {
                            calls: 8,
                            fuel: 4_000_000,
                            work: 500_000,
                            input_bytes: 65_536,
                            request_bytes: 262_144,
                            output_bytes: 16_384,
                            live_bytes: 65_536,
                            original_events: 8,
                        },
                        contracts: CompileContracts {
                            columns: &columns,
                            max_columns: 8,
                            required: &required,
                            settlements: &settlements,
                            ordered_writes: &ordered_writes,
                            settlement_limits: SettlementLimits {
                                terminals: 2,
                                scope_atoms: 2,
                                ordered_permissions: 1,
                                comparisons: 4,
                            },
                            resources: &resources,
                            persistent_live_bytes: 4096,
                        },
                        node_contracts: &node_contracts,
                        node_limits: GovernedNodeLimits {
                            groups: 2,
                            nodes: 2,
                            artifact_bytes: self.wasm_len_max,
                            total_artifact_bytes: self.wasm_len_sum,
                        },
                    }),
                },
                &mut ctx,
            )
            .unwrap()
    }
}

/// Non-factory domain-independent private candidate storing two groups' staged
/// power rows and emitting `WorldRuleCommitted` only for non-zero output rows.
pub(super) struct PowerLedgerDomain<'a> {
    g0_source_rows: Vec<u64>,
    pub(super) staged_g0_total: Option<u64>,
    pub(super) staged_g1_total: Option<u64>,
    pub(super) seen_read_points: Vec<RuleHashV1>,
    pub(super) cancel_on_g1_sink: Option<&'a AtomicBool>,
}

impl<'a> PowerLedgerDomain<'a> {
    pub(super) fn new(g0_source_rows: Vec<u64>) -> Self {
        Self {
            g0_source_rows,
            staged_g0_total: None,
            staged_g1_total: None,
            seen_read_points: Vec::new(),
            cancel_on_g1_sink: None,
        }
    }
}

fn rule_committed_event(tag: &str, value: u64) -> DomainEvent {
    DomainEvent::WorldRuleCommitted {
        action_id: 0,
        actor_id: "system.rule_plan".into(),
        request_id: format!("req-{tag}-{value}"),
        governance_epoch: 0,
        command: WorldRuleCommandV1::DepositOrganizationEstate {
            organization_id: "org-rule".into(),
            material: format!("power-{tag}"),
            amount: i64::try_from(value).unwrap(),
            held_in_trust: false,
        },
        world_binding: Some("world".into()),
    }
}

impl<C: FnMut() -> bool> RuntimeRuleDomainPort<Pages, Pages, C> for PowerLedgerDomain<'_> {
    fn candidate_overlay_digest(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<RuleHashV1, PagedActionError> {
        ctx.charge_work(1, 24)?;
        let mut h = Sha256::new();
        h.update(b"test.power.overlay.v1");
        h.update([u8::from(self.staged_g0_total.is_some())]);
        h.update(self.staged_g0_total.unwrap_or(0).to_be_bytes());
        h.update([u8::from(self.staged_g1_total.is_some())]);
        h.update(self.staged_g1_total.unwrap_or(0).to_be_bytes());
        Ok(h.finalize().into())
    }

    fn freeze_group(
        &mut self,
        _frame: &TickFrame<'_, '_, '_, '_, Pages, Pages, C>,
        binding: &ExecutionBinding,
        source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        self.seen_read_points.push(binding.candidate_read_point);
        match source.id.as_str() {
            "power.src.g0" => FrozenRows::try_new(
                self.g0_source_rows.len(),
                vec![self.g0_source_rows.clone()],
                max_rows,
                max_columns,
            ),
            "power.src.g1" => {
                // Group 2 reads Group 1's applied private candidate!
                let rows = match self.staged_g0_total {
                    Some(0) | None => Vec::new(),
                    Some(v) => vec![v],
                };
                FrozenRows::try_new(rows.len(), vec![rows], max_rows, max_columns)
            }
            _ => Err(PortError::InvalidData),
        }
    }

    fn stage_terminal(
        &mut self,
        frame: &mut TickFrame<'_, '_, '_, '_, Pages, Pages, C>,
        _binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
        maximum: usize,
    ) -> Result<(), PortError> {
        let col = rows.column(0).ok_or(PortError::InvalidData)?;
        match sink.id.as_str() {
            "power.sink.g0" => {
                let mut sum = 0u64;
                for (row_idx, &v) in col.iter().enumerate() {
                    sum = sum.saturating_add(v);
                    // Zero-output rows consume zero business event IDs!
                    if v > 0 {
                        let ev = rule_committed_event(&format!("g0-r{row_idx}"), v);
                        frame
                            .publish_system_rule_event(&ev, maximum)
                            .map_err(|_| PortError::Refused)?;
                    }
                }
                self.staged_g0_total = Some(sum);
                Ok(())
            }
            "power.sink.g1" => {
                if let Some(flag) = self.cancel_on_g1_sink {
                    flag.store(true, Ordering::Release);
                }
                let mut sum = 0u64;
                for (row_idx, &v) in col.iter().enumerate() {
                    sum = sum.saturating_add(v);
                    if v > 0 {
                        let ev = rule_committed_event(&format!("g1-r{row_idx}"), v);
                        frame
                            .publish_system_rule_event(&ev, maximum)
                            .map_err(|_| PortError::Refused)?;
                    }
                }
                self.staged_g1_total = Some(sum);
                Ok(())
            }
            _ => Err(PortError::InvalidData),
        }
    }
}

pub(super) fn default_prologue_budget() -> RulePlanPrologueBudget {
    RulePlanPrologueBudget {
        floor: ControlBudgetFloor {
            visits: 1_000,
            work_bytes: 16_384,
            ordinary_bytes: 65_536,
            nodes: 16,
            read_bytes: 16_384,
            write_bytes: 16_384,
            operations: 16,
        },
        logical_limit: LogicalUsage {
            calls: 16,
            fuel: 8_000_000,
            work: 2_000_000,
            input_bytes: 131_072,
            request_bytes: 524_288,
            output_bytes: 32_768,
            live_bytes: 262_144,
            original_events: 16,
        },
        later_bounds: LaterBounds {
            fifo: LogicalUsage {
                calls: 2,
                work: 50_000,
                live_bytes: 16_384,
                original_events: 4,
                ..Default::default()
            },
            due: LogicalUsage {
                work: 10_000,
                ..Default::default()
            },
            commit_preparation: LogicalUsage {
                work: 10_000,
                ..Default::default()
            },
        },
        cbor_work: work(),
    }
}

pub(in crate::world) fn bootstrap_paged_owner(
    world: World,
    memory: &MemoryBudget,
) -> (PagedActionWorld<Pages>, Pages) {
    let p = pages(memory);
    let mut roots = RootSetV1::empty("world".into(), [9; 32]).unwrap();
    roots.simulation_tick = world.state.time;
    let owner = bootstrap_with_roots(world, &p, &roots);
    let mut sink = p.clone();
    let mut q = quota();
    let mut b_ctx = ControlPageContext::new(memory, &mut q, work(), 2_000_000, no_stop).unwrap();
    let owner = owner
        .bootstrap_effects(&mut sink, &mut b_ctx)
        .map_err(|(_, e)| e)
        .unwrap();
    (owner, p)
}
