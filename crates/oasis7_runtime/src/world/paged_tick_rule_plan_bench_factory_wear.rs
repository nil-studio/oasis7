//! F8 candidate (`rule_factory_wear_v0_1_0.bin`, `182,572`-byte `wasm32-unknown-unknown`)
//! full-tick benchmark fixture (`native_v0` vs `wasm_synonymous_1mod`) (#9170).

use super::fixture::{
    BENCH_GENESIS_ACTIVATION, BENCH_METERING_HASH, BENCH_SIGNER_NODE, BenchPages, bench_cbor_work,
    bench_no_stop, bench_prologue_budget, bench_quota, paid_artifact_identity_hash, wire_bounds,
};
use crate::{
    Action, GovernanceFinalityCertificate, GovernanceFinalitySignerRegistry, MaterialLedgerId,
    ProposalDecision, WorldEventBody,
    rule_builtin_wasm_artifact::{
        RULE_FACTORY_WEAR_V0_1_0_VERSION, RULE_FACTORY_WEAR_V1_MODULE_ID,
        hydrate_rule_factory_wear_v0_1_0_to_distfs,
        register_rule_factory_wear_v0_1_0_inactive_with_finality,
        rule_builtin_wasm_module_artifact_bytes,
    },
    state::ModuleInstanceState,
    util::{hash_json, sha256_hex},
    world::{
        ActiveRuleBinding, GovernedActivationInput, GovernedActivationLimits, GovernedAnchorOrigin,
        GovernedCompileContracts, GovernedNodeContract, GovernedNodeLimits, GovernedRuleCut,
        GovernedRuleResolutionRequest, GovernedRuleScope, PagedActionError, World,
        activation_evidence::{
            EXECUTION_VERSION_NATIVE_V0,
            core::{Binding, Core, Hash32, Reference, Scope as CoreScope, domain_hash},
        },
        paged_actions::commands::authorization::tick::{
            TickFrame, rule_plan::RuntimeRuleDomainPort,
        },
        rules::factory_wear_rule_adapter::{
            FACTORY_WEAR_SOURCE_COLUMNS, FACTORY_WEAR_V1_GROUP_ID, FACTORY_WEAR_V1_NODE_ID,
            FactoryWearDomainAdapter, FactoryWearPlanNodeConfig, build_factory_wear_v1_rule_plan,
            factory_wear_node_schema_descriptor_v1, factory_wear_output_column_ranges_v1,
            factory_wear_sink_descriptor_v1, factory_wear_source_column_ranges_v1,
            factory_wear_source_descriptor_v1,
        },
    },
};
use ed25519_dalek::{Signer, SigningKey};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    FactoryModuleSpec, ModuleRegistry, encode_canonical_cbor,
    rule_plan::{
        EXECUTION_VERSION_RULE_PLAN_V1, MANIFEST_FIELD_RULE_PLAN_V1, RuleBatchLimitsV1,
        RuleDescriptorRefV1, RuleHashV1, RuleInputRefV1, RulePlanLimitsV1, encode_rule_plan_v1,
    },
};
use oasis7_wasm_orchestrator::{
    ColumnContract, CompileContracts, ExecutionBinding, FrozenRows, GroupColumns,
    GroupResourceBound, InputContract, NodeColumns, NodeResourceBound, PortError,
    RequiredSettlement, ResolvedSettlement, SettlementGroup, SettlementLimits, SinkColumns,
    SinkPort, SourcePort,
};
use oasis7_world_state::{
    control_page_cbor::{ControlPageContext, DomainEventParts},
    state::{FactoryProductionState, FactoryState},
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    sync::atomic::{AtomicU64, Ordering},
};

static BENCH_DISTFS_SEQ: AtomicU64 = AtomicU64::new(0);

pub(super) struct BenchFactoryWearPort<'a> {
    world: &'a World,
    adapter: Option<FactoryWearDomainAdapter<'a>>,
}

impl<'a> BenchFactoryWearPort<'a> {
    pub(super) fn new(world: &'a World) -> Self {
        Self {
            world,
            adapter: None,
        }
    }
}

impl<C: FnMut() -> bool> RuntimeRuleDomainPort<BenchPages, BenchPages, C>
    for BenchFactoryWearPort<'_>
{
    fn candidate_overlay_digest(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<RuleHashV1, PagedActionError> {
        ctx.charge_work(1, 32)?;
        Ok(*Sha256::digest(b"bench.factory_wear.overlay.v1").as_ref())
    }

    fn freeze_group(
        &mut self,
        frame: &TickFrame<'_, '_, '_, '_, BenchPages, BenchPages, C>,
        binding: &ExecutionBinding,
        source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        let mut adapter = FactoryWearDomainAdapter::new(self.world, frame.clock.time());
        let rows = adapter.freeze(binding, source, max_rows, max_columns)?;
        self.adapter = Some(adapter);
        Ok(rows)
    }

    fn stage_terminal(
        &mut self,
        frame: &mut TickFrame<'_, '_, '_, '_, BenchPages, BenchPages, C>,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
        maximum: usize,
    ) -> Result<(), PortError> {
        let Some(mut adapter) = self.adapter.take() else {
            return Err(PortError::Refused);
        };
        adapter.stage(binding, sink, rows)?;
        let staged = adapter.into_staged()?;
        for body in staged.staged_event_bodies() {
            let WorldEventBody::Domain(domain_event) = body else {
                return Err(PortError::InvalidData);
            };
            let owned_body = frame
                .contribute(|ctx| {
                    Ok(ctx.construct_tick_domain_event_body(
                        DomainEventParts::borrow_fields(domain_event),
                        maximum,
                    )?)
                })
                .map_err(|_| PortError::Refused)?;
            frame
                .publish_depreciation(owned_body, maximum)
                .map_err(|_| PortError::Refused)?;
        }
        Ok(())
    }
}

fn mk_bench_factory(id: &str, durability_ppm: i64, maintenance_per_tick: i64) -> FactoryState {
    FactoryState {
        factory_id: id.to_owned(),
        site_id: "site-alpha".to_owned(),
        builder_agent_id: "operator".to_owned(),
        spec: FactoryModuleSpec {
            factory_id: id.to_owned(),
            display_name: format!("Bench {id}"),
            tier: 1,
            tags: Vec::new(),
            build_cost: Vec::new(),
            build_time_ticks: 1,
            base_power_draw: 0,
            recipe_slots: 2,
            throughput_bps: 10_000,
            maintenance_per_tick,
        },
        input_ledger: MaterialLedgerId::world(),
        output_ledger: MaterialLedgerId::world(),
        durability_ppm,
        production: FactoryProductionState::default(),
        site_authority_revision: None,
        site_location_id: None,
        location_anchor_revision: None,
        construction_power_profile_key: None,
        construction_power_profile_revision: None,
        built_at: 0,
    }
}

pub(super) struct GovernedFactoryWearBenchWorld {
    pub(super) target_world: Box<World>,
    pub(super) binding: ActiveRuleBinding,
    pub(super) wasm_sha256: String,
}

impl GovernedFactoryWearBenchWorld {
    pub(super) fn build(
        factory_count: usize,
        batch_rows: u64,
        wasm_enabled: bool,
        memory: &MemoryBudget,
    ) -> Self {
        let key = SigningKey::from_bytes(&[0x62; 32]);
        let mut base = Box::new(World::new());
        base.state.time = 10;
        base.chain_resource_manifest.world_id = "world".into();
        base.chain_resource_manifest.chain_id = "canonical".into();
        base.set_governance_finality_signer_registry(GovernanceFinalitySignerRegistry {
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
        let snap = base.governance_effective_finality_epoch_snapshot(0);
        base.set_governance_finality_epoch_snapshot(snap.clone())
            .unwrap();

        for idx in 0..factory_count {
            let fid = format!("factory-{idx:04}");
            let maint = if idx < 8 { 1 } else { 0 };
            base.state
                .factories
                .insert(fid.clone(), mk_bench_factory(&fid, 900_000, maint));
        }

        let sign_cert = |pid: u64, manifest_hash: &str, height: u64| {
            let payload = GovernanceFinalityCertificate::signing_payload_v1(
                pid,
                manifest_hash,
                height,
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
                hex::encode(key.sign(&payload).to_bytes())
            );
            GovernanceFinalityCertificate {
                proposal_id: pid,
                manifest_hash: manifest_hash.into(),
                consensus_height: height,
                epoch_id: 0,
                min_unique_signers: snap.effective_min_unique_signers(),
                threshold: snap.threshold,
                validator_set_hash: snap.validator_set_hash.clone(),
                stake_root: snap.stake_root.clone(),
                threshold_bps: snap.threshold_bps,
                signatures: BTreeMap::from([(BENCH_SIGNER_NODE.into(), sig)]),
            }
        };

        let distfs_dir = std::env::temp_dir().join(format!(
            "oasis7_bench_fw_distfs_{}_{}",
            std::process::id(),
            BENCH_DISTFS_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&distfs_dir);
        hydrate_rule_factory_wear_v0_1_0_to_distfs(&distfs_dir).unwrap();
        let wasm_bytes =
            rule_builtin_wasm_module_artifact_bytes(RULE_FACTORY_WEAR_V1_MODULE_ID).unwrap();
        let wasm_len = wasm_bytes.len();
        let wasm_sha256 = register_rule_factory_wear_v0_1_0_inactive_with_finality(
            &mut base,
            "operator",
            Some(&distfs_dir),
            |w, pid| {
                let approved = hash_json(&w.proposals[&pid].manifest).unwrap();
                Ok(sign_cert(pid, &approved, 1))
            },
        )
        .unwrap();
        let _ = fs::remove_dir_all(&distfs_dir);

        let record_key = ModuleRegistry::record_key(
            RULE_FACTORY_WEAR_V1_MODULE_ID,
            RULE_FACTORY_WEAR_V0_1_0_VERSION,
        );
        let module_manifest = base.module_registry.records[&record_key].manifest.clone();
        let max_rows = (factory_count as u64).max(batch_rows).max(4);
        let max_batches = max_rows.div_ceil(batch_rows.max(1)).max(1);
        assert!(
            max_batches <= 64,
            "factory_wear_v1 max_call_rate is 64 (got max_batches={max_batches})"
        );
        let plan_limits = RulePlanLimitsV1 {
            groups: 1,
            nodes: 1,
            edges: 16,
            chain: 1,
            fanout: 2,
            rows: max_rows.max(16),
            calls: 64,
            input_bytes: 8 << 20,
            request_bytes: 64 << 20,
            output_bytes: 8 << 20,
            fuel: 128_000_000,
            work: 16_000_000,
            live_bytes: 4 << 20,
            original_events: 8192,
        };
        let raw_plan = build_factory_wear_v1_rule_plan(FactoryWearPlanNodeConfig {
            system_id: "system.economy.factory_wear".into(),
            instance_id: "inst.rule_plan.factory_wear_v1".into(),
            module_version: RULE_FACTORY_WEAR_V0_1_0_VERSION.into(),
            module_manifest_hash: Hash32::hex(&hash_json(&module_manifest).unwrap())
                .unwrap()
                .0,
            wasm_hash: Hash32::hex(&wasm_sha256).unwrap().0,
            metering_schedule_hash: BENCH_METERING_HASH,
            max_rows,
            batch_limits: RuleBatchLimitsV1 {
                rows: batch_rows,
                input_bytes: 65_536,
                request_bytes: 524_288,
                output_bytes: 32_768,
                batches: max_batches,
            },
            plan_limits: plan_limits.clone(),
        });
        let plan_bytes = encode_rule_plan_v1(&raw_plan, wire_bounds()).unwrap();
        let plan_digest = sha256_hex(&plan_bytes);

        let mut wasm_before = base.clone();
        let mut next_manifest = wasm_before.manifest().clone();
        next_manifest.version += 1;
        next_manifest.content = json!({
            MANIFEST_FIELD_RULE_PLAN_V1: {
                "digest": plan_digest,
                "byte_length": plan_bytes.len().to_string(),
            },
            "module_changes": {
                "activate": [{
                    "module_id": RULE_FACTORY_WEAR_V1_MODULE_ID,
                    "version": RULE_FACTORY_WEAR_V0_1_0_VERSION,
                }],
            },
        });
        let pid = wasm_before
            .propose_manifest_update(next_manifest, "operator")
            .unwrap();
        let approved = wasm_before.shadow_proposal(pid).unwrap();
        wasm_before
            .approve_proposal(pid, "operator", ProposalDecision::Approve)
            .unwrap();
        let cert = sign_cert(pid, &approved, 1);
        let receipt_bytes = encode_canonical_cbor(&cert).unwrap();
        let mut wasm_after = wasm_before.clone();
        let applied_hash = wasm_after.apply_proposal_with_finality(pid, &cert).unwrap();

        let mut target_world = wasm_after.clone();
        target_world.state.module_instances.insert(
            "inst.rule_plan.factory_wear_v1".into(),
            ModuleInstanceState {
                instance_id: "inst.rule_plan.factory_wear_v1".into(),
                module_id: RULE_FACTORY_WEAR_V1_MODULE_ID.into(),
                module_version: RULE_FACTORY_WEAR_V0_1_0_VERSION.into(),
                wasm_hash: wasm_sha256.clone(),
                owner_agent_id: "operator".into(),
                install_target: Default::default(),
                active: true,
                installed_at: 0,
            },
        );
        target_world.submit_action(Action::RegisterAgent {
            agent_id: "fifo-fw-bench-alice".into(),
            pos: GeoPos {
                x_cm: 5_000,
                y_cm: 6_000,
                z_cm: 0,
            },
        });

        let artifact_identities = vec![Binding {
            module_id: module_manifest.module_id.clone(),
            module_version: module_manifest.version.clone(),
            wasm_hash: Hash32::hex(&wasm_sha256).unwrap(),
            artifact_identity_hash: paid_artifact_identity_hash(
                module_manifest.artifact_identity.as_ref().unwrap(),
            ),
        }];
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
            compatibility_declaration_hash: Hash32([0x5a; 32]),
            migrations: Vec::new(),
            governance_receipt_ref: Reference {
                digest: Hash32(Sha256::digest(&receipt_bytes).into()),
                byte_length: receipt_bytes.len() as u64,
            },
        };
        let core_bytes = encode_canonical_cbor(&core).unwrap();
        let activation_id = domain_hash(b"oasis7/version-activation/v1", &core_bytes);

        let d_src = factory_wear_source_descriptor_v1();
        let d_node = factory_wear_node_schema_descriptor_v1();
        let d_sink = factory_wear_sink_descriptor_v1();
        let src_ranges = factory_wear_source_column_ranges_v1();
        let out_ranges = factory_wear_output_column_ranges_v1();
        let labels = [
            ("built_at", "tick"),
            ("current_ppm", "ppm"),
            ("maintenance", "units_per_tick"),
            ("slots", "slots"),
            ("jobs", "jobs"),
        ];
        let src_cols: [ColumnContract<'_>; FACTORY_WEAR_SOURCE_COLUMNS] =
            std::array::from_fn(|i| ColumnContract {
                semantic: labels[i].0,
                unit: labels[i].1,
                min: src_ranges[i].0,
                max: src_ranges[i].1,
            });
        let node_out = [ColumnContract {
            semantic: "loss_ppm",
            unit: "ppm",
            min: out_ranges[0].0,
            max: out_ranges[0].1,
        }];
        let permitted_src: [RuleInputRefV1; FACTORY_WEAR_SOURCE_COLUMNS] =
            std::array::from_fn(|i| RuleInputRefV1::Source(i as u64));
        let permitted_sink = [RuleInputRefV1::EarlierNode { node: 0, column: 0 }];
        let node_in: [InputContract<'_>; FACTORY_WEAR_SOURCE_COLUMNS] =
            std::array::from_fn(|i| InputContract {
                column: src_cols[i],
                permitted: &permitted_src[i],
            });
        let sink_in = [InputContract {
            column: node_out[0],
            permitted: &permitted_sink[0],
        }];
        let node_cols = [NodeColumns {
            node_id: FACTORY_WEAR_V1_NODE_ID,
            descriptor: &d_node,
            inputs: &node_in,
            outputs: &node_out,
        }];
        let sink_cols = [SinkColumns {
            descriptor: &d_sink,
            inputs: &sink_in,
        }];
        let group_cols = [GroupColumns {
            group_id: FACTORY_WEAR_V1_GROUP_ID,
            source: &d_src,
            source_columns: &src_cols,
            nodes: &node_cols,
            sinks: &sink_cols,
        }];
        let req_settle = [RequiredSettlement {
            id: "settle.factory_wear",
            group_id: FACTORY_WEAR_V1_GROUP_ID,
            read_point: "tick_start",
        }];
        let term_settle = [ResolvedSettlement {
            adapter: &d_sink,
            id: "settle.factory_wear",
            read_point: "tick_start",
            writes: &["factory_durability"],
            must_be_unmodified: &[],
        }];
        let settle_groups = [SettlementGroup {
            group_id: FACTORY_WEAR_V1_GROUP_ID,
            terminals: &term_settle,
        }];
        let nr = [NodeResourceBound {
            node_id: FACTORY_WEAR_V1_NODE_ID,
            instance_id: "inst.rule_plan.factory_wear_v1",
            batches: max_batches,
            input_per_call: 65_536,
            request_per_call: 524_288,
            output_per_call: 32_768,
            fuel_per_call: 2_000_000,
            work_per_call: 50_000,
            instance_call_limit: max_batches.clamp(16, 64),
        }];
        let res_groups = [GroupResourceBound {
            group_id: FACTORY_WEAR_V1_GROUP_ID,
            nodes: &nr,
            other_work: 50_000,
            original_events: max_rows,
            live_bytes: 1 << 20,
        }];
        let gnc = [GovernedNodeContract {
            group_id: FACTORY_WEAR_V1_GROUP_ID,
            node_id: FACTORY_WEAR_V1_NODE_ID,
            system_id: "system.economy.factory_wear",
            instance_id: "inst.rule_plan.factory_wear_v1",
            descriptor: &d_node,
        }];

        let scope = GovernedRuleScope {
            world_id: "world",
            branch_id: "canonical",
            profile_id: "profile-9170-factory-wear",
        };
        let cut = |h: u64| GovernedRuleCut {
            scope,
            height: h,
            block_hash: if h == 1 {
                [0xbb; 32]
            } else {
                [u8::try_from(h + 1).unwrap(); 32]
            },
        };
        let genesis_hash = Hash32::hex(&wasm_before.current_manifest_hash().unwrap())
            .unwrap()
            .0;
        let binding = if wasm_enabled {
            let transitions = [GovernedActivationInput {
                inclusion_height: 1,
                inclusion_block_hash: [0xbb; 32],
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
                            node_contracts: &gnc,
                            node_limits: GovernedNodeLimits {
                                groups: 1,
                                nodes: 1,
                                artifact_bytes: wasm_len,
                                total_artifact_bytes: wasm_len,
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
            wasm_sha256,
        }
    }
}

/// Preserve the original sparse workload. Vary density at a fixed scale and
/// batch size separately, so neither its roots nor its deltas mix with F8.
pub(super) fn measure_matrix(
    worker: &std::fs::File,
    cfg: super::RulePlanBenchRunConfig,
    digests: &mut BTreeMap<String, String>,
    scenarios: &mut Vec<super::BenchScenarioJson>,
) {
    let mut pair = |rows, active, batch, name: String| {
        let mut measure = |wasm, suffix| {
            super::measure_factory_wear_scenario(
                active,
                None,
                worker,
                format!("{name}_{suffix}"),
                wasm,
                rows,
                batch,
                cfg.steady_ticks_matrix,
                digests,
            )
        };
        let native = measure(false, "native_v0");
        let wasm = measure(true, "wasm_1mod");
        assert_eq!(native.state_root_after, wasm.state_root_after, "{name}");
        scenarios.extend([native, wasm]);
    };
    for &rows in cfg.row_scales {
        pair(
            rows,
            None,
            cfg.batch_rows,
            format!("f8_factory_wear_r{rows}"),
        );
    }
    if cfg.row_scales.contains(&256) {
        // Headroom for dense rows under the existing per-call fuel limit.
        for pct in [0, 25, 50, 100] {
            pair(
                256,
                Some(256 * pct / 100),
                cfg.batch_rows.min(128),
                format!("factory_wear_r256_active_{pct}pct"),
            );
        }
    }
}

pub(super) fn measure_advancing_pair<C: FnMut() -> bool + Copy + 'static>(
    worker: super::advancing::AdvancingWorker<'_, C>,
    cfg: super::RulePlanBenchRunConfig,
    steady_rows: usize,
    digests: &mut BTreeMap<String, String>,
    scenarios: &mut Vec<super::BenchScenarioJson>,
) {
    let fw_adv_ticks = cfg.long_steady_ticks;
    let mut measure_wear = |wasm, suffix: &str| {
        super::advancing::measure_advancing_factory_wear_scenario(
            worker,
            format!("advancing_{fw_adv_ticks}t_f8_factory_wear_r{steady_rows}_{suffix}"),
            wasm,
            steady_rows,
            cfg.batch_rows,
            fw_adv_ticks,
            digests,
        )
    };
    let adv_fw_native = measure_wear(false, "native_v0");
    let adv_fw_wasm = measure_wear(true, "wasm_1mod");
    assert_eq!(adv_fw_native.state_root_after, adv_fw_wasm.state_root_after);
    for run in [&adv_fw_native, &adv_fw_wasm] {
        assert_eq!(run.samples_ns.len() as u64, cfg.long_steady_ticks);
    }
    scenarios.push(adv_fw_native);
    scenarios.push(adv_fw_wasm);
}

#[derive(Clone, Copy)]
enum Clock {
    Cpu(fn() -> u64),
    Floor(fn() -> [u64; 5]),
}

pub(super) struct ThreadTimer {
    clock: Clock,
    samples: Vec<u64>,
    events: Vec<[u64; 4]>,
}

impl ThreadTimer {
    pub(super) fn start(&self) -> [u64; 5] {
        match self.clock {
            Clock::Cpu(now) => [now(), 0, 0, 0, 0],
            Clock::Floor(now) => now(),
        }
    }

    pub(super) fn finish(&mut self, start: [u64; 5]) {
        let end = self.start();
        let delta = |i: usize| {
            end[i]
                .checked_sub(start[i])
                .expect("non-monotonic thread counter")
        };
        self.samples.push(delta(0));
        if matches!(self.clock, Clock::Floor(_)) {
            self.events.push([delta(1), delta(2), delta(3), delta(4)]);
        }
    }
}

impl super::RulePlanBenchRunConfig {
    /// Fixed-snapshot NativeV0 only. This cannot supply full-matrix or migration evidence.
    pub fn run_native_tail(
        self,
        worker: &std::fs::File,
        worker_sha: &str,
        path: &std::path::Path,
        order: usize,
        now: fn() -> u64,
    ) -> Result<(), String> {
        self.native_tail_report(worker, worker_sha, path, order, Clock::Cpu(now))
    }

    /// Fixed NativeV0 snapshots at 256, 257 and 4096 rows. The sampler returns
    /// thread CPU ns, voluntary and involuntary switches, minor and major faults.
    pub fn run_native_floor_tail(
        self,
        worker: &std::fs::File,
        worker_sha: &str,
        path: &std::path::Path,
        order: usize,
        now: fn() -> [u64; 5],
    ) -> Result<(), String> {
        self.native_tail_report(worker, worker_sha, path, order, Clock::Floor(now))
    }

    fn native_tail_report(
        self,
        worker: &std::fs::File,
        worker_sha: &str,
        path: &std::path::Path,
        order: usize,
        clock: Clock,
    ) -> Result<(), String> {
        const ORDERS: [[usize; 3]; 6] = [
            [255, 256, 257],
            [257, 256, 255],
            [256, 257, 255],
            [255, 257, 256],
            [257, 255, 256],
            [256, 255, 257],
        ];
        if self.batch_rows != 256 || self.steady_ticks_matrix == 0 {
            return Err("native tail needs 256-row batches and positive ticks".into());
        }
        let mut digests = BTreeMap::new();
        let mut results = Vec::new();
        let floor = matches!(clock, Clock::Floor(_));
        for &scale in ORDERS.get(order).ok_or("invalid native tail order")? {
            let rows = if floor && scale == 255 { 4096 } else { scale };
            let mut timer = ThreadTimer {
                clock,
                samples: Vec::with_capacity(self.steady_ticks_matrix as usize),
                events: if floor {
                    Vec::with_capacity(self.steady_ticks_matrix as usize)
                } else {
                    Vec::new()
                },
            };
            let scenario = super::measure_factory_wear_scenario(
                None,
                Some(&mut timer),
                worker,
                format!("f8_factory_wear_r{rows}_native_v0"),
                false,
                rows,
                self.batch_rows,
                self.steady_ticks_matrix,
                &mut digests,
            );
            let before: Vec<_> = scenario
                .host_ticks
                .iter()
                .map(|h| h.native_before_fifo_ns)
                .collect();
            let mut result = json!({
                "scenario": scenario,
                "thread_cpu_ns": timer.samples,
                "before_fifo_ns": before,
            });
            if floor {
                result["thread_events"] = json!(timer.events);
            }
            results.push(result);
        }
        let schema = if floor {
            "oasis7.rule_plan.native_floor_tail.v1"
        } else {
            "oasis7.rule_plan.native_tail.v1"
        };
        let report = json!({
            "schema": schema,
            "worker_sha256": worker_sha,
            "artifact_digests": digests,
            "results": results,
        });
        fs::write(path, report.to_string()).map_err(|e| e.to_string())
    }
}
