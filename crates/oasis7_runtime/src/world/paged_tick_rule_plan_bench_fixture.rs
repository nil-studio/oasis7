//! Deterministic governed `World`, `RulePlan`, and `PagedActionWorld` fixtures
//! for full-tick 4-mode power-allocation `RulePlan` Release benchmarking (#9170).

pub(super) use super::support::*;

use super::guests::{
    BenchWatGuestKind, build_bench_audit_subscriber_wat, build_bench_rule_guest_wat,
};
use crate::{
    Action, DomainEvent, GovernanceFinalityCertificate, GovernanceFinalitySignerRegistry,
    ProposalDecision,
    state::ModuleInstanceState,
    util::{hash_json, sha256_hex},
    world::{
        ActiveRuleBinding, GovernedActivationInput, GovernedActivationLimits, GovernedAnchorOrigin,
        GovernedCompileContracts, GovernedNodeContract, GovernedNodeLimits, GovernedRuleCut,
        GovernedRuleResolutionRequest, GovernedRuleScope, PagedActionError, VerifiedActiveRulePlan,
        World,
        activation_evidence::{
            EXECUTION_VERSION_NATIVE_V0,
            core::{Binding, Core, Hash32, Reference, Scope as CoreScope, domain_hash},
        },
        paged_actions::commands::authorization::tick::{
            TickFrame, rule_plan::RuntimeRuleDomainPort,
        },
    },
};
use ed25519_dalek::{Signer, SigningKey};
use oasis7_agent_api::world_action::{GeoPos, WorldRuleCommandV1};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleArtifactIdentity, ModuleKind, ModuleLimits, ModuleManifest, ModuleRecord, ModuleRegistry,
    ModuleRole, ModuleSubscription, encode_canonical_cbor,
    rule_plan::{
        EXECUTION_VERSION_RULE_PLAN_V1, MANIFEST_FIELD_RULE_PLAN_V1, RuleBatchLimitsV1,
        RuleDescriptorRefV1, RuleGroupV1, RuleHashV1, RuleInputRefV1, RuleNodeV1, RulePlanLimitsV1,
        RulePlanV1, RuleSinkV1, encode_rule_plan_v1,
    },
};
use oasis7_wasm_orchestrator::{
    ColumnContract, CompileContracts, ExecutionBinding, FrozenRows, GroupColumns,
    GroupResourceBound, InputContract, NodeColumns, NodeResourceBound, PortError,
    RequiredSettlement, ResolvedSettlement, SettlementGroup, SettlementLimits, SinkColumns,
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, sync::Arc};

fn desc(id: &str) -> RuleDescriptorRefV1 {
    RuleDescriptorRefV1 {
        id: id.into(),
        version: "1".into(),
        hash: [0x39; 32],
    }
}

fn signed_bench_manifest(key: &SigningKey, module_id: &str, wasm_bytes: &[u8]) -> ModuleManifest {
    let wasm_hash = sha256_hex(wasm_bytes);
    let source_hash = sha256_hex(module_id.as_bytes());
    let build_manifest_hash = sha256_hex(b"build-9170-rule-plan-bench-v1");
    let payload = ModuleArtifactIdentity::signing_payload_v1(
        &wasm_hash,
        &source_hash,
        &build_manifest_hash,
        BENCH_SIGNER_NODE,
    );
    let identity = ModuleArtifactIdentity {
        source_hash,
        build_manifest_hash,
        signer_node_id: BENCH_SIGNER_NODE.into(),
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
            max_gas: 8_000_000,
            max_call_rate: 1024,
            max_output_bytes: 65_536,
            max_effects: 0,
            max_emits: 1,
        },
    }
}

fn install_subscribers(
    world: &mut World,
    matching_event_kind: &str,
    subscriber_fanout: u32,
    non_matching_count: u32,
) {
    let mut reg_one = |mod_id: String, inst_id: String, topic: String, wasm: Vec<u8>| {
        let wasm_hash = sha256_hex(&wasm);
        world.module_artifacts.insert(wasm_hash.clone());
        world
            .module_artifact_bytes
            .insert(wasm_hash.clone(), Arc::from(wasm.as_slice()));
        let manifest = ModuleManifest {
            module_id: mod_id.clone(),
            name: mod_id.clone(),
            version: "1.0.0".into(),
            kind: ModuleKind::Pure,
            role: ModuleRole::Rule,
            wasm_hash: wasm_hash.clone(),
            interface_version: "wasm-1".into(),
            exports: vec!["call".into()],
            subscriptions: vec![ModuleSubscription {
                event_kinds: vec![topic],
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
                max_call_rate: 64,
                max_output_bytes: 1024,
                max_effects: 0,
                max_emits: 2,
            },
        };
        world
            .module_registry
            .active
            .insert(mod_id.clone(), "1.0.0".into());
        world.module_registry.records.insert(
            ModuleRegistry::record_key(&mod_id, "1.0.0"),
            ModuleRecord {
                manifest,
                registered_at: 0,
                registered_by: "operator".into(),
                audit_event_id: None,
            },
        );
        world.state.module_instances.insert(
            inst_id.clone(),
            ModuleInstanceState {
                instance_id: inst_id,
                module_id: mod_id,
                module_version: "1.0.0".into(),
                wasm_hash,
                owner_agent_id: "operator".into(),
                install_target: Default::default(),
                active: true,
                installed_at: 0,
            },
        );
    };

    for idx in 0..non_matching_count {
        reg_one(
            format!("sub.bench.unmatched.{idx}"),
            format!("inst.bench.unmatched.{idx}"),
            format!("domain.unmatched.topic_{idx}"),
            build_bench_audit_subscriber_wat(&format!("audit.non_matching.{idx}")),
        );
    }
    for idx in 0..subscriber_fanout {
        reg_one(
            format!("sub.bench.matched.{idx}"),
            format!("inst.bench.matched.{idx}"),
            matching_event_kind.into(),
            build_bench_audit_subscriber_wat(&format!("audit.bench_matched.{idx}")),
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PowerBenchTopology {
    /// `{A, B} -> C, {A, C} -> D` (independent wave `{A, B}` eligible for parallel dispatch).
    DiamondFanin,
    /// `A(s0, s1) -> B(A, s3) -> C(B, s2) -> D(A, C)` (depth-4 linear dependency chain).
    LongChain4,
}

impl PowerBenchTopology {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::DiamondFanin => "power_diamond_fanin",
            Self::LongChain4 => "power_long_chain_4",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PowerBenchPlanShape {
    Synonymous1Mod,
    FourMod(PowerBenchTopology),
}

pub(super) fn deterministic_power_rows(row_count: usize) -> Vec<[u64; 4]> {
    (0..row_count)
        .map(|i| {
            let k = i as u64;
            if k % 11 == 3 {
                [120 + (k % 50), 200 + (k % 50), 300, 400]
            } else {
                let supply = 500 + ((k * 37) % 4_500);
                let reserve = 50 + ((k * 13) % 350);
                let demand = 100 + ((k * 29) % 4_000);
                let cap = 200 + ((k * 19) % 3_800);
                [supply, reserve, demand, cap]
            }
        })
        .collect()
}

pub(super) fn eval_native_power_row(row: [u64; 4]) -> (u64, u64) {
    let avail = row[0].saturating_sub(row[1]);
    let capped = row[2].min(row[3]);
    let alloc = avail.min(capped);
    let unused = avail - alloc;
    (alloc, unused)
}

pub(super) fn power_summary_event(
    row_count: usize,
    total_alloc: u64,
    total_unused: u64,
) -> DomainEvent {
    DomainEvent::WorldRuleCommitted {
        action_id: 0,
        actor_id: "system.rule_plan".into(),
        request_id: format!("req-power-bench-{row_count}-{total_alloc}-{total_unused}"),
        governance_epoch: 0,
        command: WorldRuleCommandV1::DepositOrganizationEstate {
            organization_id: "org-power-bench".into(),
            material: "power_allocated_mw".into(),
            amount: i64::try_from(total_alloc.saturating_add(total_unused)).unwrap_or(i64::MAX),
            held_in_trust: false,
        },
        world_binding: Some("world".into()),
    }
}

pub(super) struct PowerBenchDomain {
    source_rows: Vec<[u64; 4]>,
    pub(super) staged_rows: Vec<(u64, u64)>,
}

impl PowerBenchDomain {
    pub(super) fn new(source_rows: Vec<[u64; 4]>) -> Self {
        Self {
            source_rows,
            staged_rows: Vec::new(),
        }
    }
}

impl<C: FnMut() -> bool> RuntimeRuleDomainPort<BenchPages, BenchPages, C> for PowerBenchDomain {
    fn candidate_overlay_digest(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<RuleHashV1, PagedActionError> {
        ctx.charge_work(2, ((self.staged_rows.len() * 16) + 16) as u64)?;
        let mut h = Sha256::new();
        h.update(b"bench.power.overlay.v1");
        h.update((self.staged_rows.len() as u64).to_be_bytes());
        for &(a, u) in &self.staged_rows {
            h.update(a.to_be_bytes());
            h.update(u.to_be_bytes());
        }
        Ok(h.finalize().into())
    }

    fn freeze_group(
        &mut self,
        frame: &TickFrame<'_, '_, '_, '_, BenchPages, BenchPages, C>,
        _binding: &ExecutionBinding,
        _source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        let rows_len = self.source_rows.len();
        if rows_len > max_rows || max_columns < 4 {
            return Err(PortError::Limit);
        }
        frame
            .contribute(|ctx| {
                ctx.charge_work((rows_len as u64) + 1, (rows_len * 32) as u64)?;
                Ok(())
            })
            .map_err(|_| PortError::Limit)?;
        let mut c0 = Vec::with_capacity(rows_len);
        let mut c1 = Vec::with_capacity(rows_len);
        let mut c2 = Vec::with_capacity(rows_len);
        let mut c3 = Vec::with_capacity(rows_len);
        for &[s, r, d, cap] in &self.source_rows {
            c0.push(s);
            c1.push(r);
            c2.push(d);
            c3.push(cap);
        }
        FrozenRows::try_new(rows_len, vec![c0, c1, c2, c3], max_rows, max_columns)
    }

    fn stage_terminal(
        &mut self,
        frame: &mut TickFrame<'_, '_, '_, '_, BenchPages, BenchPages, C>,
        _binding: &ExecutionBinding,
        _sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
        maximum: usize,
    ) -> Result<(), PortError> {
        if rows.column_count() != 2 {
            return Err(PortError::InvalidData);
        }
        let alloc_col = rows.column(0).ok_or(PortError::InvalidData)?;
        let unused_col = rows.column(1).ok_or(PortError::InvalidData)?;
        self.staged_rows.clear();
        self.staged_rows.reserve(rows.row_count());
        let mut total_alloc = 0u64;
        let mut total_unused = 0u64;
        for (&a, &u) in alloc_col.iter().zip(unused_col.iter()) {
            self.staged_rows.push((a, u));
            total_alloc = total_alloc.saturating_add(a);
            total_unused = total_unused.saturating_add(u);
        }
        if !self.staged_rows.is_empty() {
            let ev = power_summary_event(self.staged_rows.len(), total_alloc, total_unused);
            frame
                .publish_system_rule_event(&ev, maximum)
                .map_err(|_| PortError::Refused)?;
        }
        Ok(())
    }
}

pub(super) struct GovernedPowerBenchWorld {
    pub(super) target_world: Box<World>,
    pub(super) binding: ActiveRuleBinding,
    pub(super) artifact_digests: BTreeMap<String, String>,
}

impl GovernedPowerBenchWorld {
    pub(super) fn verified_plan(&self) -> Option<&VerifiedActiveRulePlan> {
        match &self.binding {
            ActiveRuleBinding::GovernedPlan(plan) => Some(plan),
            ActiveRuleBinding::NativeV0 { .. } => None,
        }
    }

    pub(super) fn build(
        shape: Option<PowerBenchPlanShape>,
        row_count: usize,
        batch_rows: u64,
        subscriber_fanout: u32,
        memory: &MemoryBudget,
    ) -> Self {
        let key = SigningKey::from_bytes(&[0x61; 32]);
        let mut genesis = Box::new(World::new());
        genesis.chain_resource_manifest.world_id = "world".into();
        genesis.chain_resource_manifest.chain_id = "canonical".into();
        genesis
            .set_governance_finality_signer_registry(GovernanceFinalitySignerRegistry {
                slot_id: "activation".into(),
                threshold: 1,
                threshold_bps: 10_000,
                signer_bindings: BTreeMap::from([(
                    BENCH_SIGNER_NODE.into(),
                    hex::encode(key.verifying_key().to_bytes()),
                )]),
                validator_stakes: BTreeMap::from([(BENCH_SIGNER_NODE.into(), 100)]),
            })
            .unwrap();
        let snap = genesis.governance_effective_finality_epoch_snapshot(0);
        genesis
            .set_governance_finality_epoch_snapshot(snap.clone())
            .unwrap();
        install_subscribers(&mut genesis, "world_rule.committed", subscriber_fanout, 4);

        let plan_shape = shape.unwrap_or(PowerBenchPlanShape::Synonymous1Mod);

        let d_src = desc("bench.power.src.v1");
        let d_node = desc("bench.power.node.v1");
        let d_sink = desc("bench.power.sink.v1");
        let max_rows = (row_count as u64).max(batch_rows).max(4);
        let max_batches = max_rows.div_ceil(batch_rows.max(1)).max(1);
        let batch_limits = RuleBatchLimitsV1 {
            rows: batch_rows,
            input_bytes: 65_536,
            request_bytes: 524_288,
            output_bytes: 65_536,
            batches: max_batches,
        };

        let mut wasm_before = genesis.clone();
        let mut artifact_digests = BTreeMap::new();
        let all_guest_specs = [
            (
                "inst.node_syn",
                "module.bench.power_synonymous_1mod",
                BenchWatGuestKind::SynonymousPower1Mod,
            ),
            (
                "inst.node_a",
                "module.bench.power_a",
                BenchWatGuestKind::PowerNodeASub,
            ),
            (
                "inst.node_b",
                "module.bench.power_b",
                BenchWatGuestKind::PowerNodeMin,
            ),
            (
                "inst.node_c",
                "module.bench.power_c",
                BenchWatGuestKind::PowerNodeMin,
            ),
            (
                "inst.node_d",
                "module.bench.power_d",
                BenchWatGuestKind::PowerNodeDCheckedSub,
            ),
        ];
        let mut manifests: Vec<(String, ModuleManifest, Vec<u8>)> = Vec::with_capacity(5);
        for (iid, mid, kind) in all_guest_specs {
            let w = build_bench_rule_guest_wat(kind);
            let m = signed_bench_manifest(&key, mid, &w);
            artifact_digests.insert(m.module_id.clone(), m.wasm_hash.clone());
            manifests.push((iid.into(), m, w));
        }

        let nodes = match plan_shape {
            PowerBenchPlanShape::Synonymous1Mod => {
                let (_, m, _) = &manifests[0];
                vec![RuleNodeV1 {
                    node_id: "node_syn".into(),
                    system_id: "sys.power_bench".into(),
                    instance_id: "inst.node_syn".into(),
                    module_id: m.module_id.clone(),
                    module_version: m.version.clone(),
                    module_manifest_hash: Hash32::hex(&hash_json(m).unwrap()).unwrap().0,
                    wasm_hash: Hash32::hex(&m.wasm_hash).unwrap().0,
                    interface_version: "wasm-1".into(),
                    metering_schedule_hash: BENCH_METERING_HASH,
                    schema: d_node.clone(),
                    inputs: vec![
                        RuleInputRefV1::Source(0),
                        RuleInputRefV1::Source(1),
                        RuleInputRefV1::Source(2),
                        RuleInputRefV1::Source(3),
                    ],
                    batch_limits: batch_limits.clone(),
                }]
            }
            PowerBenchPlanShape::FourMod(topology) => {
                let nids = ["node_a", "node_b", "node_c", "node_d"];
                let inputs_by_idx: [Vec<RuleInputRefV1>; 4] = match topology {
                    PowerBenchTopology::DiamondFanin => [
                        vec![RuleInputRefV1::Source(0), RuleInputRefV1::Source(1)],
                        vec![RuleInputRefV1::Source(2), RuleInputRefV1::Source(3)],
                        vec![
                            RuleInputRefV1::EarlierNode { node: 0, column: 0 },
                            RuleInputRefV1::EarlierNode { node: 1, column: 0 },
                        ],
                        vec![
                            RuleInputRefV1::EarlierNode { node: 0, column: 0 },
                            RuleInputRefV1::EarlierNode { node: 2, column: 0 },
                        ],
                    ],
                    PowerBenchTopology::LongChain4 => [
                        vec![RuleInputRefV1::Source(0), RuleInputRefV1::Source(1)],
                        vec![
                            RuleInputRefV1::EarlierNode { node: 0, column: 0 },
                            RuleInputRefV1::Source(3),
                        ],
                        vec![
                            RuleInputRefV1::EarlierNode { node: 1, column: 0 },
                            RuleInputRefV1::Source(2),
                        ],
                        vec![
                            RuleInputRefV1::EarlierNode { node: 0, column: 0 },
                            RuleInputRefV1::EarlierNode { node: 2, column: 0 },
                        ],
                    ],
                };
                let mut out_nodes = Vec::with_capacity(4);
                for ((nid, (iid, m, _)), inputs) in
                    nids.into_iter().zip(&manifests[1..]).zip(inputs_by_idx)
                {
                    out_nodes.push(RuleNodeV1 {
                        node_id: nid.into(),
                        system_id: "sys.power_bench".into(),
                        instance_id: iid.clone(),
                        module_id: m.module_id.clone(),
                        module_version: m.version.clone(),
                        module_manifest_hash: Hash32::hex(&hash_json(m).unwrap()).unwrap().0,
                        wasm_hash: Hash32::hex(&m.wasm_hash).unwrap().0,
                        interface_version: "wasm-1".into(),
                        metering_schedule_hash: BENCH_METERING_HASH,
                        schema: d_node.clone(),
                        inputs,
                        batch_limits: batch_limits.clone(),
                    });
                }
                out_nodes
            }
        };

        let sink_inputs = match plan_shape {
            PowerBenchPlanShape::Synonymous1Mod => vec![
                RuleInputRefV1::EarlierNode { node: 0, column: 0 },
                RuleInputRefV1::EarlierNode { node: 0, column: 1 },
            ],
            PowerBenchPlanShape::FourMod(_) => vec![
                RuleInputRefV1::EarlierNode { node: 2, column: 0 },
                RuleInputRefV1::EarlierNode { node: 3, column: 0 },
            ],
        };

        let wasm_len_max = manifests.iter().map(|(_, _, b)| b.len()).max().unwrap();
        let wasm_len_sum: usize = manifests.iter().map(|(_, _, b)| b.len()).sum();
        for (_, m, bytes) in &manifests {
            wasm_before.module_artifacts.insert(m.wasm_hash.clone());
            wasm_before
                .module_artifact_bytes
                .insert(m.wasm_hash.clone(), Arc::from(bytes.as_slice()));
        }

        let plan_limits = RulePlanLimitsV1 {
            groups: 1,
            nodes: 4,
            edges: 16,
            chain: 4,
            fanout: 4,
            rows: max_rows.max(16),
            calls: 16_384,
            input_bytes: 256 << 20,
            request_bytes: 2 << 30,
            output_bytes: 256 << 20,
            fuel: 64_000_000_000,
            work: 256_000_000,
            live_bytes: 4 << 20,
            original_events: 16,
        };
        let raw_plan = RulePlanV1 {
            limits: plan_limits.clone(),
            groups: vec![RuleGroupV1 {
                group_id: "g0".into(),
                source: d_src.clone(),
                max_rows,
                nodes,
                sinks: vec![RuleSinkV1 {
                    adapter: d_sink.clone(),
                    inputs: sink_inputs,
                }],
            }],
        };
        let plan_bytes = encode_rule_plan_v1(&raw_plan, wire_bounds()).unwrap();
        let plan_digest = sha256_hex(&plan_bytes);

        let reg_manifests: Vec<&ModuleManifest> = manifests.iter().map(|(_, m, _)| m).collect();
        let act_entries: Vec<serde_json::Value> = manifests
            .iter()
            .map(|(_, m, _)| json!({ "module_id": &m.module_id, "version": &m.version }))
            .collect();
        let mut next_manifest = wasm_before.manifest().clone();
        next_manifest.version += 1;
        next_manifest.content = json!({
            MANIFEST_FIELD_RULE_PLAN_V1: {
                "digest": plan_digest,
                "byte_length": plan_bytes.len().to_string(),
            },
            "module_changes": {
                "register": reg_manifests,
                "activate": act_entries,
            },
        });
        let pid = wasm_before
            .propose_manifest_update(next_manifest, "operator")
            .unwrap();
        let approved = wasm_before.shadow_proposal(pid).unwrap();
        wasm_before
            .approve_proposal(pid, "operator", ProposalDecision::Approve)
            .unwrap();
        let sig_payload = GovernanceFinalityCertificate::signing_payload_v1(
            pid,
            &approved,
            1,
            0,
            &snap.validator_set_hash,
            &snap.stake_root,
            snap.threshold_bps,
            snap.effective_min_unique_signers(),
            BENCH_SIGNER_NODE,
        );
        let sig = format!(
            "{}{}",
            GovernanceFinalityCertificate::SIGNATURE_PREFIX_ED25519_V1,
            hex::encode(key.sign(&sig_payload).to_bytes())
        );
        let cert = GovernanceFinalityCertificate {
            proposal_id: pid,
            manifest_hash: approved,
            consensus_height: 1,
            epoch_id: 0,
            min_unique_signers: snap.effective_min_unique_signers(),
            threshold: snap.threshold,
            validator_set_hash: snap.validator_set_hash,
            stake_root: snap.stake_root,
            threshold_bps: snap.threshold_bps,
            signatures: BTreeMap::from([(BENCH_SIGNER_NODE.into(), sig)]),
        };
        let receipt_bytes = encode_canonical_cbor(&cert).unwrap();
        let mut wasm_after = wasm_before.clone();
        let applied_hash = wasm_after.apply_proposal_with_finality(pid, &cert).unwrap();

        let mut target_world = if shape.is_some() {
            let mut w = wasm_after.clone();
            for (inst_id, m, _) in &manifests {
                w.state.module_instances.insert(
                    inst_id.clone(),
                    ModuleInstanceState {
                        instance_id: inst_id.clone(),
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
            w
        } else {
            genesis.clone()
        };
        target_world.submit_action(Action::RegisterAgent {
            agent_id: "fifo-bench-alice".into(),
            pos: GeoPos {
                x_cm: 10_000,
                y_cm: 20_000,
                z_cm: 0,
            },
        });

        let mut artifact_identities: Vec<Binding> = manifests
            .iter()
            .map(|(_, m, _)| Binding {
                module_id: m.module_id.clone(),
                module_version: m.version.clone(),
                wasm_hash: Hash32::hex(&m.wasm_hash).unwrap(),
                artifact_identity_hash: paid_artifact_identity_hash(
                    m.artifact_identity.as_ref().unwrap(),
                ),
            })
            .collect();
        artifact_identities.sort_by(|a, b| a.key().cmp(&b.key()));

        let core = Core {
            schema_version: "VersionActivationV1".into(),
            scope: CoreScope {
                world_id: "world".into(),
                branch_id: "canonical".into(),
            },
            proposal_id: pid.to_string(),
            prior_activation_id: Some(Hash32(BENCH_GENESIS_ACTIVATION)),
            base_manifest_hash: Hash32::hex(&wasm_before.current_manifest_hash().unwrap()).unwrap(),
            new_manifest_hash: Hash32::hex(&applied_hash).unwrap(),
            from_execution_version: EXECUTION_VERSION_NATIVE_V0.into(),
            to_execution_version: EXECUTION_VERSION_RULE_PLAN_V1.into(),
            effective_canonical_height: 1,
            metering_schedule_version: "zero-fee-v1".into(),
            metering_schedule_hash: Hash32(BENCH_METERING_HASH),
            artifact_identities,
            compatibility_declaration_hash: Hash32([0x59; 32]),
            migrations: Vec::new(),
            governance_receipt_ref: Reference {
                digest: Hash32(Sha256::digest(&receipt_bytes).into()),
                byte_length: receipt_bytes.len() as u64,
            },
        };
        let core_bytes = encode_canonical_cbor(&core).unwrap();
        let activation_id = domain_hash(b"oasis7/version-activation/v1", &core_bytes);

        let col = |semantic: &'static str| ColumnContract {
            semantic,
            unit: "mw",
            min: 0,
            max: 100_000,
        };
        let c_supply = col("supply");
        let c_reserve = col("reserve");
        let c_demand = col("demand");
        let c_cap = col("line_cap");
        let c_avail = col("available");
        let c_mid = col("intermediate");
        let c_alloc = col("allocated");
        let c_unused = col("unused");
        let r_s0 = RuleInputRefV1::Source(0);
        let r_s1 = RuleInputRefV1::Source(1);
        let r_s2 = RuleInputRefV1::Source(2);
        let r_s3 = RuleInputRefV1::Source(3);
        let r_n0_0 = RuleInputRefV1::EarlierNode { node: 0, column: 0 };
        let r_n0_1 = RuleInputRefV1::EarlierNode { node: 0, column: 1 };
        let r_n1_0 = RuleInputRefV1::EarlierNode { node: 1, column: 0 };
        let r_n2_0 = RuleInputRefV1::EarlierNode { node: 2, column: 0 };
        let r_n3_0 = RuleInputRefV1::EarlierNode { node: 3, column: 0 };

        let ic = |column, permitted| InputContract { column, permitted };
        let syn_in = [
            ic(c_supply, &r_s0),
            ic(c_reserve, &r_s1),
            ic(c_demand, &r_s2),
            ic(c_cap, &r_s3),
        ];
        let syn_out = [c_alloc, c_unused];
        let syn_sink = [ic(c_alloc, &r_n0_0), ic(c_unused, &r_n0_1)];

        let na_in = [ic(c_supply, &r_s0), ic(c_reserve, &r_s1)];
        let nb_diamond = [ic(c_demand, &r_s2), ic(c_cap, &r_s3)];
        let nc_diamond = [ic(c_avail, &r_n0_0), ic(c_mid, &r_n1_0)];
        let nb_chain = [ic(c_avail, &r_n0_0), ic(c_cap, &r_s3)];
        let nc_chain = [ic(c_mid, &r_n1_0), ic(c_demand, &r_s2)];
        let nd_in = [ic(c_avail, &r_n0_0), ic(c_alloc, &r_n2_0)];
        let four_sink = [ic(c_alloc, &r_n2_0), ic(c_unused, &r_n3_0)];
        let out_avail = [c_avail];
        let out_mid = [c_mid];
        let out_alloc = [c_alloc];
        let out_unused = [c_unused];

        let (node_cols, sink_cols_in, nr_vec, nc_vec): (
            Vec<NodeColumns<'_>>,
            &[InputContract<'_>],
            Vec<NodeResourceBound<'_>>,
            Vec<GovernedNodeContract<'_>>,
        ) = match plan_shape {
            PowerBenchPlanShape::Synonymous1Mod => (
                vec![NodeColumns {
                    node_id: "node_syn",
                    descriptor: &d_node,
                    inputs: &syn_in,
                    outputs: &syn_out,
                }],
                &syn_sink,
                vec![NodeResourceBound {
                    node_id: "node_syn",
                    instance_id: "inst.node_syn",
                    batches: max_batches,
                    input_per_call: 65_536,
                    request_per_call: 524_288,
                    output_per_call: 65_536,
                    fuel_per_call: 8_000_000,
                    work_per_call: 50_000,
                    instance_call_limit: 1024,
                }],
                vec![GovernedNodeContract {
                    group_id: "g0",
                    node_id: "node_syn",
                    system_id: "sys.power_bench",
                    instance_id: "inst.node_syn",
                    descriptor: &d_node,
                }],
            ),
            PowerBenchPlanShape::FourMod(topo) => {
                let (nb_in_ref, nc_in_ref): (&[InputContract<'_>], &[InputContract<'_>]) =
                    match topo {
                        PowerBenchTopology::DiamondFanin => (&nb_diamond, &nc_diamond),
                        PowerBenchTopology::LongChain4 => (&nb_chain, &nc_chain),
                    };
                let mk_nr = |nid: &'static str, iid: &'static str| NodeResourceBound {
                    node_id: nid,
                    instance_id: iid,
                    batches: max_batches,
                    input_per_call: 65_536,
                    request_per_call: 524_288,
                    output_per_call: 65_536,
                    fuel_per_call: 8_000_000,
                    work_per_call: 50_000,
                    instance_call_limit: 1024,
                };
                let mk_gnc = |nid: &'static str, iid: &'static str| GovernedNodeContract {
                    group_id: "g0",
                    node_id: nid,
                    system_id: "sys.power_bench",
                    instance_id: iid,
                    descriptor: &d_node,
                };
                (
                    vec![
                        NodeColumns {
                            node_id: "node_a",
                            descriptor: &d_node,
                            inputs: &na_in,
                            outputs: &out_avail,
                        },
                        NodeColumns {
                            node_id: "node_b",
                            descriptor: &d_node,
                            inputs: nb_in_ref,
                            outputs: &out_mid,
                        },
                        NodeColumns {
                            node_id: "node_c",
                            descriptor: &d_node,
                            inputs: nc_in_ref,
                            outputs: &out_alloc,
                        },
                        NodeColumns {
                            node_id: "node_d",
                            descriptor: &d_node,
                            inputs: &nd_in,
                            outputs: &out_unused,
                        },
                    ],
                    &four_sink,
                    vec![
                        mk_nr("node_a", "inst.node_a"),
                        mk_nr("node_b", "inst.node_b"),
                        mk_nr("node_c", "inst.node_c"),
                        mk_nr("node_d", "inst.node_d"),
                    ],
                    vec![
                        mk_gnc("node_a", "inst.node_a"),
                        mk_gnc("node_b", "inst.node_b"),
                        mk_gnc("node_c", "inst.node_c"),
                        mk_gnc("node_d", "inst.node_d"),
                    ],
                )
            }
        };

        let src_cols = [c_supply, c_reserve, c_demand, c_cap];
        let sinks_cols = [SinkColumns {
            descriptor: &d_sink,
            inputs: sink_cols_in,
        }];
        let group_cols = [GroupColumns {
            group_id: "g0",
            source: &d_src,
            source_columns: &src_cols,
            nodes: &node_cols,
            sinks: &sinks_cols,
        }];
        let req_settle = [RequiredSettlement {
            id: "settle.bench.power",
            group_id: "g0",
            read_point: "tick_start",
        }];
        let term_settle = [ResolvedSettlement {
            adapter: &d_sink,
            id: "settle.bench.power",
            read_point: "tick_start",
            writes: &["power_allocation"],
            must_be_unmodified: &[],
        }];
        let settle_groups = [SettlementGroup {
            group_id: "g0",
            terminals: &term_settle,
        }];
        let res_groups = [GroupResourceBound {
            group_id: "g0",
            nodes: &nr_vec,
            other_work: 50_000,
            original_events: 4,
            live_bytes: 1 << 20,
        }];

        let scope = GovernedRuleScope {
            world_id: "world",
            branch_id: "canonical",
            profile_id: "profile-9170-bench",
        };
        let cut = |h: u64| GovernedRuleCut {
            scope,
            height: h,
            block_hash: if h == 1 {
                [0xaa; 32]
            } else {
                [u8::try_from(h + 1).unwrap(); 32]
            },
        };
        let genesis_hash = Hash32::hex(&genesis.current_manifest_hash().unwrap())
            .unwrap()
            .0;
        let transitions = [GovernedActivationInput {
            inclusion_height: 1,
            inclusion_block_hash: [0xaa; 32],
            core_bytes: &core_bytes,
            activation_id,
            before: &wasm_before,
            governance_receipt: &receipt_bytes,
            after: &wasm_after,
            plan_bytes: Some(&plan_bytes),
        }];
        let mut io = bench_quota();
        let mut ctx = ControlPageContext::new(
            memory,
            &mut io,
            bench_cbor_work(),
            32_000_000,
            bench_no_stop,
        )
        .unwrap();
        let binding = if shape.is_some() {
            target_world
                .resolve_active_rule_binding(
                    GovernedRuleResolutionRequest {
                        anchor: cut(0),
                        origin: GovernedAnchorOrigin::GenesisNativeV0 {
                            activation_id: BENCH_GENESIS_ACTIVATION,
                            governing_manifest_hash: genesis_hash,
                            metering_schedule_hash: [0x22; 32],
                        },
                        target: cut(1),
                        covered_through: cut(1),
                        transitions: &transitions,
                        limits: GovernedActivationLimits {
                            core_bytes: 65_536,
                            receipt_bytes: 16_384,
                            total_manifest_bytes: 262_144,
                            total_wasm_bytes: 4 << 20,
                            wire_bounds: wire_bounds(),
                            max_transitions: 2,
                        },
                        compile: Some(GovernedCompileContracts {
                            host_limits: &plan_limits,
                            host_usage: bench_prologue_budget().logical_limit,
                            contracts: CompileContracts {
                                columns: &group_cols,
                                max_columns: 64,
                                required: &req_settle,
                                settlements: &settle_groups,
                                ordered_writes: &[],
                                settlement_limits: SettlementLimits {
                                    terminals: 1,
                                    scope_atoms: 1,
                                    ordered_permissions: 0,
                                    comparisons: 4,
                                },
                                resources: &res_groups,
                                persistent_live_bytes: 32_768,
                            },
                            node_contracts: &nc_vec,
                            node_limits: GovernedNodeLimits {
                                groups: 1,
                                nodes: nc_vec.len(),
                                artifact_bytes: wasm_len_max,
                                total_artifact_bytes: wasm_len_sum,
                            },
                        }),
                    },
                    &mut ctx,
                )
                .unwrap()
        } else {
            ActiveRuleBinding::NativeV0 {
                activation_id: BENCH_GENESIS_ACTIVATION,
                governing_manifest_hash: genesis_hash,
                metering_schedule_hash: [0x22; 32],
            }
        };
        Self {
            target_world,
            binding,
            artifact_digests,
        }
    }
}
