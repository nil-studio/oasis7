use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;

use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
    CanonicalCborWorkV1, FactoryModuleSpec, ModuleArtifactIdentity, ModuleCallFailure,
    ModuleCallInput, ModuleCallRequest, ModuleEmit, ModuleKind, ModuleLimits, ModuleManifest,
    ModuleOutput, ModuleRole, ModuleSandbox, ModuleSubscription, ModuleSubscriptionStage,
    rule_plan::{
        RuleBatchLimitsV1, RuleDescriptorRefV1, RuleGroupV1, RuleInputRefV1, RulePlanLimitsV1,
        RuleSinkV1, RuleWireBoundsV1, decode_rule_batch_input_v1, encode_rule_plan_v1,
    },
};
use oasis7_wasm_orchestrator::{
    BatchRange, CancellationPort, ColumnContract, ColumnSpec, ColumnWidth, CompileContracts,
    CompiledCandidate, ExecutionBinding, FrozenRows, GroupColumns, GroupPreparationLimits,
    GroupResourceBound, InputContract, LogicalBudgetArithmetic, LogicalBudgetPort, LogicalUsage,
    NodeColumns, NodeResourceBound, PortError, RequiredSettlement, ResolvedSettlement,
    SerialCallSite, SerialGroupInputs, SerialNodeRunner, SerialStage, SettlementGroup,
    SettlementLimits, SinkColumns, SinkPort, SourcePort, TerminalColumn, TerminalGroupLimits,
    TerminalSpec, WireEnvelopeFixed, WireNode, canonical_head_len, compile_candidate,
};
use oasis7_world_state::{
    agent_cell::AgentCell,
    agent_state::AgentState,
    state::{FactoryProductionState, FactoryState, RecipeJobState},
    world_rules::{
        AgentIndustrialOrderV1, AgentIndustrialPhaseV1, AgentManufacturingQuoteV1,
        WorldRulesStateV1,
    },
};

use super::*;
use crate::{Action, CausedBy, DomainEvent, Manifest, MaterialLedgerId, WorldEventBody};

struct NeverCancel;
impl CancellationPort for NeverCancel {
    fn check(&mut self) -> Result<(), PortError> {
        Ok(())
    }
}

struct UnboundedTestCborAlloc;
impl CanonicalCborAllocator for UnboundedTestCborAlloc {
    type Charge = ();

    fn reserve(&self, _bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        Ok(())
    }

    fn charge_work(&self, _visits: u64, _bytes: u64) -> Result<(), CanonicalCborStreamError> {
        Ok(())
    }
}

struct TestLedger(LogicalBudgetArithmetic);

impl LogicalBudgetPort for TestLedger {
    type Reservation = LogicalUsage;

    fn reserve(&mut self, upper: LogicalUsage) -> Result<Self::Reservation, PortError> {
        self.0.reserve(upper)?;
        Ok(upper)
    }

    fn settle(
        &mut self,
        reservation: Self::Reservation,
        actual: LogicalUsage,
    ) -> Result<(), PortError> {
        self.0.settle(reservation, actual)
    }

    fn release(&mut self, reservation: Self::Reservation) {
        let _ = self.0.settle(reservation, LogicalUsage::default());
    }
}

fn sample_binding() -> ExecutionBinding {
    ExecutionBinding {
        execution: [0x11; 32],
        plan: [0x22; 32],
        candidate_read_point: [0x33; 32],
    }
}

fn make_factory(
    factory_id: &str,
    site_id: &str,
    durability_ppm: i64,
    maintenance_per_tick: i64,
    recipe_slots: u16,
    built_at: u64,
) -> FactoryState {
    FactoryState {
        factory_id: factory_id.to_owned(),
        site_id: site_id.to_owned(),
        builder_agent_id: "builder".to_owned(),
        spec: FactoryModuleSpec {
            factory_id: factory_id.to_owned(),
            display_name: format!("Factory {factory_id}"),
            tier: 1,
            tags: Vec::new(),
            build_cost: Vec::new(),
            build_time_ticks: 1,
            base_power_draw: 0,
            recipe_slots,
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
        built_at,
    }
}

fn make_pending_job(job_id: u64, factory_id: &str, ready_at: u64) -> RecipeJobState {
    RecipeJobState {
        industrial_root_ref: None,
        emergency_power_world_binding: None,
        committed_recipe_origin: None,
        job_id,
        requester_agent_id: "builder".to_owned(),
        factory_id: factory_id.to_owned(),
        recipe_id: format!("recipe-{job_id}"),
        accepted_batches: 1,
        consume: Vec::new(),
        produce: Vec::new(),
        byproducts: Vec::new(),
        power_required: 0,
        power_owner_agent_id: None,
        duration_ticks: 1,
        consume_ledger: MaterialLedgerId::world(),
        output_ledger: MaterialLedgerId::world(),
        bottleneck_tags: Vec::new(),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
        ready_at,
    }
}

fn compile_factory_wear_candidate(
    max_rows: u64,
    batch_rows: u64,
) -> (RulePlanV1, CompiledCandidate) {
    let max_batches = max_rows.div_ceil(batch_rows.max(1)).max(1);
    let plan_limits = RulePlanLimitsV1 {
        groups: 4,
        nodes: 4,
        edges: 16,
        chain: 4,
        fanout: 4,
        rows: max_rows.max(16),
        calls: max_batches.max(16),
        input_bytes: 1 << 20,
        request_bytes: 2 << 20,
        output_bytes: 1 << 20,
        fuel: 10_000_000,
        work: 1_000_000,
        live_bytes: 4 << 20,
        original_events: max_rows.max(16),
    };
    let plan = build_factory_wear_v1_rule_plan(FactoryWearPlanNodeConfig {
        system_id: "system.rule_plan.industrial".to_owned(),
        instance_id: "inst.factory_wear_v1".to_owned(),
        module_version: "0.1.0".to_owned(),
        module_manifest_hash: [0x44; 32],
        wasm_hash: [0x55; 32],
        metering_schedule_hash: [0x66; 32],
        max_rows,
        batch_limits: RuleBatchLimitsV1 {
            rows: batch_rows,
            input_bytes: 65_536,
            request_bytes: 131_072,
            output_bytes: 65_536,
            batches: max_batches,
        },
        plan_limits: plan_limits.clone(),
    });
    let wire_bounds = RuleWireBoundsV1 {
        max_bytes: 65_536,
        max_items: 16_384,
    };
    let encoded =
        encode_rule_plan_v1(&plan, wire_bounds).expect("canonical factory-wear RulePlanV1");
    let src_ranges = factory_wear_source_column_ranges_v1();
    let out_ranges = factory_wear_output_column_ranges_v1();
    let src_desc = factory_wear_source_descriptor_v1();
    let sink_desc = factory_wear_sink_descriptor_v1();
    let node_schema = factory_wear_node_schema_descriptor_v1();

    let labels = [
        ("built_at", "tick"),
        ("current_ppm", "ppm"),
        ("maintenance", "units_per_tick"),
        ("slots", "slots"),
        ("jobs", "jobs"),
    ];
    let src_contracts: [ColumnContract<'_>; 5] = std::array::from_fn(|i| ColumnContract {
        semantic: labels[i].0,
        unit: labels[i].1,
        min: src_ranges[i].0,
        max: src_ranges[i].1,
    });
    let out_contracts = [ColumnContract {
        semantic: "loss_ppm",
        unit: "ppm",
        min: out_ranges[0].0,
        max: out_ranges[0].1,
    }];
    let group0 = &plan.groups[0];
    let node_inputs: [InputContract<'_>; 5] = std::array::from_fn(|i| InputContract {
        column: src_contracts[i],
        permitted: &group0.nodes[0].inputs[i],
    });
    let sink_inputs = [InputContract {
        column: out_contracts[0],
        permitted: &group0.sinks[0].inputs[0],
    }];
    let node_cols = [NodeColumns {
        node_id: FACTORY_WEAR_V1_NODE_ID,
        descriptor: &node_schema,
        inputs: &node_inputs,
        outputs: &out_contracts,
    }];
    let sink_cols = [SinkColumns {
        descriptor: &sink_desc,
        inputs: &sink_inputs,
    }];
    let group_cols = [GroupColumns {
        group_id: FACTORY_WEAR_V1_GROUP_ID,
        source: &src_desc,
        source_columns: &src_contracts,
        nodes: &node_cols,
        sinks: &sink_cols,
    }];
    let required = [RequiredSettlement {
        id: "settlement.industrial.factory_wear_v1",
        group_id: FACTORY_WEAR_V1_GROUP_ID,
        read_point: "tick_prologue",
    }];
    let resolved_terminals = [ResolvedSettlement {
        adapter: &sink_desc,
        id: "settlement.industrial.factory_wear_v1",
        read_point: "tick_prologue",
        writes: &["industrial.factory_durability"],
        must_be_unmodified: &["industrial.factories", "industrial.workload"],
    }];
    let settlements = [SettlementGroup {
        group_id: FACTORY_WEAR_V1_GROUP_ID,
        terminals: &resolved_terminals,
    }];
    let node_res = [NodeResourceBound {
        node_id: FACTORY_WEAR_V1_NODE_ID,
        instance_id: "inst.factory_wear_v1",
        batches: max_batches,
        input_per_call: 65_536,
        request_per_call: 131_072,
        output_per_call: 65_536,
        fuel_per_call: 50_000,
        work_per_call: 100,
        instance_call_limit: max_batches.max(16),
    }];
    let group_res = [GroupResourceBound {
        group_id: FACTORY_WEAR_V1_GROUP_ID,
        nodes: &node_res,
        other_work: 50,
        live_bytes: 262_144,
        original_events: max_rows,
    }];
    let host_usage = LogicalUsage {
        calls: plan_limits.calls,
        fuel: plan_limits.fuel,
        work: plan_limits.work,
        input_bytes: plan_limits.input_bytes,
        request_bytes: plan_limits.request_bytes,
        output_bytes: plan_limits.output_bytes,
        live_bytes: plan_limits.live_bytes,
        original_events: plan_limits.original_events,
    };
    let compiled = compile_candidate(
        &encoded,
        wire_bounds,
        &plan_limits,
        host_usage,
        CompileContracts {
            columns: &group_cols,
            max_columns: 16,
            required: &required,
            settlements: &settlements,
            ordered_writes: &[],
            settlement_limits: SettlementLimits {
                terminals: 4,
                scope_atoms: 8,
                ordered_permissions: 4,
                comparisons: 16,
            },
            resources: &group_res,
            persistent_live_bytes: 0,
        },
    )
    .expect("factory-wear RulePlanV1 compiles");
    (plan, compiled)
}

/// Wire-faithful runner exercising `SerialCallSite::prepare` -> guest CBOR decode ->
/// `compute_factory_wear_v1_loss_ppm` -> `runtime.rule_result.v1` CBOR encode ->
/// `PreparedSerialCall::into_columns`.
struct WireFaithfulFactoryWearRunner {
    calls: usize,
    override_loss: Option<Vec<(usize, u64)>>,
}

impl WireFaithfulFactoryWearRunner {
    fn new() -> Self {
        Self {
            calls: 0,
            override_loss: None,
        }
    }
}

impl SerialNodeRunner<TestLedger, FrozenRows> for WireFaithfulFactoryWearRunner {
    fn run_node(
        &mut self,
        budget: &mut TestLedger,
        site: &SerialCallSite<'_>,
        batch: BatchRange,
        inputs: &[&[u64]],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<FrozenRows, PortError> {
        assert_eq!(site.node.module_id, FACTORY_WEAR_V1_MODULE_ID);
        assert_eq!(inputs.len(), FACTORY_WEAR_SOURCE_COLUMNS);

        let alloc = UnboundedTestCborAlloc;
        let mut stop_fn = || false;
        let mut stream_ctx = CanonicalCborStreamContextV1::new(
            &alloc,
            CanonicalCborWorkV1 {
                visits_remaining: 1_000_000,
                bytes_remaining: 16 << 20,
                max_depth: 64,
                max_map_keys: 256,
                max_key_bytes: 256,
            },
            &mut stop_fn,
        );
        let prepared = site.prepare(batch, inputs, &mut stream_ctx, cancellation)?;
        let req = prepared.request();
        let decoded_input: ModuleCallInput =
            serde_cbor::from_slice(&req.input).map_err(|_| PortError::InvalidData)?;
        assert_eq!(decoded_input.ctx.module_id, FACTORY_WEAR_V1_MODULE_ID);
        let action_bytes = decoded_input
            .action
            .as_deref()
            .ok_or(PortError::InvalidData)?;
        let decoded_batch = decode_rule_batch_input_v1(
            action_bytes,
            RuleWireBoundsV1 {
                max_bytes: 65_536,
                max_items: 32_768,
            },
        )
        .map_err(|_| PortError::InvalidData)?;
        assert_eq!(decoded_batch.first, batch.first);

        let upper = LogicalUsage {
            calls: 1,
            fuel: 1_000,
            input_bytes: req.input.len() as u64,
            request_bytes: prepared.request_bytes(),
            output_bytes: site.effective.output_bytes,
            ..LogicalUsage::default()
        };
        let reservation = budget.reserve(upper)?;
        self.calls += 1;

        let mut json_rows = Vec::with_capacity(decoded_batch.rows.len());
        for (i, row) in decoded_batch.rows.iter().enumerate() {
            let ordinal = usize::try_from(batch.first).unwrap() + i;
            let mut loss = compute_factory_wear_v1_loss_ppm(
                decoded_input.ctx.time,
                row[0],
                row[1],
                row[2],
                row[3],
                row[4],
            )?;
            if let Some(overrides) = &self.override_loss
                && let Some((_, forced)) = overrides.iter().find(|(idx, _)| *idx == ordinal)
            {
                loss = *forced;
            }
            json_rows.push(serde_json::json!([ordinal as u64, [loss]]));
        }

        let emit_payload = serde_json::json!([1, req.trace_id, json_rows]);
        let mut raw_output = serde_cbor::to_vec(&ModuleOutput {
            new_state: None,
            effects: Vec::new(),
            emits: vec![ModuleEmit {
                kind: "runtime.rule_result.v1".to_owned(),
                payload: emit_payload.clone(),
            }],
            tick_lifecycle: None,
            output_bytes: 1,
        })
        .map_err(|_| PortError::InvalidData)?;
        // Set `output_bytes` to exact outer CBOR byte length (matching SDK/executor contract)
        let exact_len = raw_output.len() as u64 + 8;
        raw_output = serde_cbor::to_vec(&ModuleOutput {
            new_state: None,
            effects: Vec::new(),
            emits: vec![ModuleEmit {
                kind: "runtime.rule_result.v1".to_owned(),
                payload: emit_payload.clone(),
            }],
            tick_lifecycle: None,
            output_bytes: exact_len,
        })
        .map_err(|_| PortError::InvalidData)?;
        let final_len = raw_output.len() as u64;
        if final_len != exact_len {
            raw_output = serde_cbor::to_vec(&ModuleOutput {
                new_state: None,
                effects: Vec::new(),
                emits: vec![ModuleEmit {
                    kind: "runtime.rule_result.v1".to_owned(),
                    payload: emit_payload,
                }],
                tick_lifecycle: None,
                output_bytes: final_len,
            })
            .map_err(|_| PortError::InvalidData)?;
        }

        let actual_out_len = raw_output.len() as u64;
        let actual_in_len = req.input.len() as u64;
        let actual_req_len = prepared.request_bytes();
        let columns = prepared.into_columns(&raw_output, cancellation)?;

        budget.settle(
            reservation,
            LogicalUsage {
                calls: 1,
                fuel: 250,
                input_bytes: actual_in_len,
                request_bytes: actual_req_len,
                output_bytes: actual_out_len,
                ..LogicalUsage::default()
            },
        )?;
        Ok(columns)
    }
}

fn execute_compiled_factory_wear(
    world: &World,
    tick_time: u64,
    max_rows: u64,
    batch_rows: u64,
    runner: &mut WireFaithfulFactoryWearRunner,
) -> Result<StagedFactoryWearPrologue, PortError> {
    let (plan, compiled) = compile_factory_wear_candidate(max_rows, batch_rows);
    let group = &plan.groups[0];
    let node = &group.nodes[0];
    let src_ranges = factory_wear_source_column_ranges_v1();
    let out_ranges = factory_wear_output_column_ranges_v1();
    let input_widths: Vec<ColumnWidth> = (0..FACTORY_WEAR_SOURCE_COLUMNS)
        .map(ColumnWidth::Source)
        .collect();
    let output_values_bytes = canonical_head_len(1) + canonical_head_len(out_ranges[0].1);
    let wire_nodes = [WireNode {
        node_id: &node.node_id,
        input_columns: &input_widths,
        output_values_bytes,
        fixed: WireEnvelopeFixed {
            input: 32,
            request: 128,
            output: 32,
        },
        limits: &node.batch_limits,
    }];
    let sched = &compiled.schedules()[0];
    let specs: [ColumnSpec<'_>; 6] = std::array::from_fn(|i| {
        if i < 5 {
            ColumnSpec {
                consumers: sched.source(i).unwrap(),
                min: src_ranges[i].0,
                max: src_ranges[i].1,
            }
        } else {
            ColumnSpec {
                consumers: sched.output(0, 0).unwrap(),
                min: out_ranges[0].0,
                max: out_ranges[0].1,
            }
        }
    });
    let module_limits = ModuleLimits {
        max_mem_bytes: 16 << 20,
        max_gas: 1_000_000,
        max_call_rate: 64,
        max_output_bytes: 65_536,
        max_effects: 0,
        max_emits: 1,
    };
    let binding = sample_binding();
    let sites = [SerialCallSite {
        binding,
        group_id: &group.group_id,
        node,
        time: tick_time,
        journal_height: world.journal.events.len() as u64,
        world_config_hash: [0x77; 32],
        wasm: Arc::from(&b"\0asm\x01\0\0\0"[..]),
        module_limits: &module_limits,
        effective: &node.batch_limits,
        outputs: &out_ranges,
        bounds: RuleWireBoundsV1 {
            max_bytes: 65_536,
            max_items: 32_768,
        },
    }];
    let term_cols = [TerminalColumn {
        min: out_ranges[0].0,
        max: out_ranges[0].1,
    }];
    let terminals = [TerminalSpec {
        descriptor: &group.sinks[0].adapter,
        columns: &term_cols,
    }];
    let cell = RefCell::new(FactoryWearDomainAdapter::new(world, tick_time));
    struct CellSource<'c, 'w>(&'c RefCell<FactoryWearDomainAdapter<'w>>);
    impl SourcePort for CellSource<'_, '_> {
        fn freeze(
            &mut self,
            b: &ExecutionBinding,
            s: &RuleDescriptorRefV1,
            mr: usize,
            mc: usize,
        ) -> Result<FrozenRows, PortError> {
            self.0.borrow_mut().freeze(b, s, mr, mc)
        }
    }
    struct CellSink<'c, 'w>(&'c RefCell<FactoryWearDomainAdapter<'w>>);
    impl SinkPort for CellSink<'_, '_> {
        fn stage(
            &mut self,
            b: &ExecutionBinding,
            s: &RuleDescriptorRefV1,
            r: &FrozenRows,
        ) -> Result<(), PortError> {
            self.0.borrow_mut().stage(b, s, r)
        }
    }
    let mut src_port = CellSource(&cell);
    let mut sink_port = CellSink(&cell);
    let mut ledger = TestLedger(LogicalBudgetArithmetic::new(LogicalUsage {
        calls: 64,
        fuel: 10_000_000,
        work: 1_000_000,
        input_bytes: 1 << 20,
        request_bytes: 2 << 20,
        output_bytes: 1 << 20,
        live_bytes: 4 << 20,
        original_events: 128,
    }));
    let inputs = SerialGroupInputs {
        nodes: &wire_nodes,
        specs: &specs,
        preparation: GroupPreparationLimits {
            max_rows: max_rows as usize,
            columns: FACTORY_WEAR_SOURCE_COLUMNS,
            live_bytes: 262_144,
            planning_work: 50,
            max_batches: node.batch_limits.batches,
        },
        max_nodes: 4,
        max_columns: 16,
        max_positions: 16,
        arena_bytes: 262_144,
    };
    let stage = SerialStage {
        binding,
        sites: &sites,
        source: &mut src_port,
        runner,
        terminals: &terminals,
        limits: TerminalGroupLimits {
            max_rows: max_rows as usize,
            max_terminals: 1,
            max_columns: 1,
            live_bytes: 262_144,
        },
        sink: &mut sink_port,
    };
    let mut cancel = NeverCancel;
    compiled.stage_serial_group(0, inputs, stage, &mut ledger, &mut cancel)?;
    cell.into_inner().into_staged()
}

#[test]
fn four_tick_4500_ppm_vector_and_edge_arithmetic_match_contract() {
    let mut world = World::new();
    world.state.factories.insert(
        "factory-smelter".to_owned(),
        make_factory("factory-smelter", "site-1", 1_000_000, 1, 2, 9),
    );
    let mut losses = Vec::new();
    for (tick, has_job) in [(10u64, false), (11, true), (12, false), (13, false)] {
        world.state.time = tick;
        world.state.pending_recipe_jobs.clear();
        if has_job {
            world
                .state
                .pending_recipe_jobs
                .insert(1, make_pending_job(1, "factory-smelter", tick));
        }
        let mut runner = WireFaithfulFactoryWearRunner::new();
        let staged = execute_compiled_factory_wear(&world, tick, 16, 8, &mut runner)
            .expect("stage factory-wear");
        assert_eq!(runner.calls, 1);
        let applied = staged
            .apply_to_world_candidate(&mut world, None)
            .expect("apply candidate");
        assert_eq!(applied.original_events.len(), 1);
        let WorldEventBody::Domain(DomainEvent::FactoryDurabilityChanged {
            previous_durability_ppm,
            durability_ppm,
            ..
        }) = &applied.original_events[0].body
        else {
            panic!("expected FactoryDurabilityChanged");
        };
        losses.push(previous_durability_ppm - durability_ppm);
    }
    assert_eq!(losses, vec![1_000, 1_500, 1_000, 1_000]);
    assert_eq!(losses.iter().sum::<i64>(), 4_500);
    assert_eq!(
        world.state.factories["factory-smelter"].durability_ppm,
        995_500
    );

    for ((t, built, cur, maint, slots, jobs), expected) in [
        ((10, 10, 800_000, 1, 2, 4), 0),
        ((10, 0, 0, 1, 2, 4), 0),
        ((10, 0, 800_000, 0, 2, 4), 0),
        ((10, 0, 800_000, 1, 2, 9), 2_000),
        ((10, 0, 800_000, 1, 3, 1), 1_333),
        ((10, 0, 750, 1, 2, 2), 750),
    ] {
        assert_eq!(
            compute_factory_wear_v1_loss_ppm(t, built, cur, maint, slots, jobs),
            Ok(expected)
        );
    }
}

#[test]
fn manufacturing_plus_pending_jobs_combine_and_exclude_ineligible_orders() {
    let mut world = World::new();
    world.state.time = 15;
    let mut owner_cell = AgentCell::new(AgentState::new("owner", GeoPos::new(0, 0, 0)), 0);
    owner_cell
        .state
        .resources
        .set(ResourceKind::Electricity, 1_000)
        .unwrap();
    world.state.agents.insert("owner".to_owned(), owner_cell);
    let mut assembler = make_factory("m4.factory.assembler.mk1", "site-a", 900_000, 1, 2, 0);
    assembler.builder_agent_id = "owner".to_owned();
    world
        .state
        .factories
        .insert("f-assembler".to_owned(), assembler);
    world.state.factories.insert(
        "f-miner".to_owned(),
        make_factory("f-miner", "site-m", 900_000, 1, 1, 0),
    );
    world.state.factories.insert(
        "f-smelter".to_owned(),
        make_factory("f-smelter", "site-s", 900_000, 1, 2, 0),
    );

    let dummy_quote = AgentManufacturingQuoteV1 {
        policy_version: 1,
        world_binding: None,
        recipe_id: "recipe.smelter".to_owned(),
        owner_id: "owner".to_owned(),
        owner_player_id: "player".to_owned(),
        owner_source_id: "owner".to_owned(),
        factory_id: "f-smelter".to_owned(),
        quoted_at: 1,
        expires_at: 50,
        quote_digest: "00".repeat(32),
        dependency_digest: "11".repeat(32),
        delivery_location_id: "loc-1".to_owned(),
        inputs: BTreeMap::new(),
        input_ledger: MaterialLedgerId::agent("owner"),
        electricity: 0,
        claim_cost: oasis7_world_state::AgentClaimCostQuote {
            reputation_tier: 0,
            claim_cap: 1,
            slot_index: 0,
            activation_fee_amount: 0,
            activation_fee_burn_amount: 0,
            activation_fee_treasury_amount: 0,
            claim_bond_amount: 0,
            upkeep_per_epoch: 0,
            release_cooldown_epochs: 0,
            grace_epochs: 0,
            idle_warning_epochs: 0,
            forced_idle_reclaim_epochs: 0,
            forced_reclaim_penalty_bps: 0,
        },
        upfront_liquid: 0,
        liquid_after_reservation: 0,
        electricity_after_reservation: 1_000,
        maintenance_per_tick: 1,
    };
    let mk_order = |id: &str, phase: AgentIndustrialPhaseV1| AgentIndustrialOrderV1 {
        order_id: id.to_owned(),
        owner_id: "owner".to_owned(),
        factory_id: "f-smelter".to_owned(),
        target_agent_id: format!("target-{id}"),
        policy_version: 1,
        inputs: BTreeMap::new(),
        confirmed_at: 1,
        ready_at: 10,
        delivered_at: matches!(phase, AgentIndustrialPhaseV1::Delivered).then_some(6),
        phase,
        quote: dummy_quote.clone(),
        started_at: Some(2),
        produced_at: matches!(phase, AgentIndustrialPhaseV1::Delivered).then_some(5),
        blocked_at: None,
        completed_work_ticks: 1,
        last_progress_tick: Some(2),
        terminal_reason: None,
        refund_pending: false,
        refunded_at: None,
    };
    let mut rules = WorldRulesStateV1::default();
    rules.agent_orders.insert(
        "ord-delivered".to_owned(),
        mk_order("ord-delivered", AgentIndustrialPhaseV1::Delivered),
    );
    rules.agent_orders.insert(
        "ord-blocked-producing".to_owned(),
        mk_order("ord-blocked-producing", AgentIndustrialPhaseV1::Producing),
    );
    world.state.world_rules = Some(rules);
    world
        .state
        .pending_recipe_jobs
        .insert(10, make_pending_job(10, "m4.factory.assembler.mk1", 25));

    assert_eq!(
        compute_factory_wear_v1_loss_ppm(15, 0, 900_000, 1, 2, 1).unwrap(),
        1_500
    );
    assert_eq!(
        compute_factory_wear_v1_loss_ppm(15, 0, 900_000, 1, 2, 2).unwrap(),
        2_000
    );

    let expected_native = world.prepare_factory_depreciation_event_bodies_for_test();
    let mut runner = WireFaithfulFactoryWearRunner::new();
    let staged = execute_compiled_factory_wear(&world, 15, 16, 2, &mut runner)
        .expect("multi-batch 3-factory wear");
    assert_eq!(runner.calls, 2);
    assert_eq!(staged.staged_event_bodies(), expected_native.as_slice());
}

struct EmittingSubscriberSandbox;
impl ModuleSandbox for EmittingSubscriberSandbox {
    fn call(&mut self, request: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        let decoded: ModuleCallInput =
            serde_cbor::from_slice(&request.input).expect("decode subscriber input");
        assert!(decoded.event.is_some());
        Ok(ModuleOutput {
            new_state: None,
            effects: Vec::new(),
            emits: vec![ModuleEmit {
                kind: "audit.wear_seen".to_owned(),
                payload: serde_json::json!({"ok": true}),
            }],
            tick_lifecycle: None,
            output_bytes: 32,
        })
    }
}

#[test]
fn event_ids_41_42_zero_loss_skip_subscriber_after_42_and_823500_repair_with_legacy_materials() {
    let mut world = World::new();
    world.state.time = 5;
    world.state.agents.insert(
        "builder".to_owned(),
        AgentCell::new(AgentState::new("builder", GeoPos::new(0, 0, 0)), 0),
    );
    world.state.factories = BTreeMap::from([
        (
            "factory-a".to_owned(),
            make_factory("factory-a", "site-a", 800_000, 1, 2, 0),
        ),
        (
            "factory-b-zero".to_owned(),
            make_factory("factory-b-zero", "site-b", 800_000, 0, 2, 0),
        ),
        (
            "factory-c".to_owned(),
            make_factory("factory-c", "site-c", 800_000, 1, 2, 0),
        ),
    ]);
    world
        .state
        .pending_recipe_jobs
        .insert(7, make_pending_job(7, "factory-a", 8));
    world
        .state
        .material_ledgers
        .remove(&MaterialLedgerId::World);
    world.state.materials.insert("hardware_part".to_owned(), 3);

    let wasm_bytes = b"\0asm\x01\0\0\0";
    let wasm_hash = crate::util::sha256_hex(wasm_bytes);
    world
        .register_module_artifact(wasm_hash.clone(), wasm_bytes)
        .expect("register subscriber dummy artifact");
    let source_hash = crate::util::sha256_hex(b"m.test.wear_subscriber.src");
    let build_manifest_hash = crate::util::sha256_hex(b"m.test.wear_subscriber.build");
    let id_hash = crate::util::sha256_hex(
        format!("m.test.wear_subscriber:{source_hash}:{build_manifest_hash}").as_bytes(),
    );
    let manifest = ModuleManifest {
        module_id: "m.test.wear_subscriber".to_owned(),
        name: "WearSubscriber".to_owned(),
        version: "0.1.0".to_owned(),
        kind: ModuleKind::Pure,
        role: ModuleRole::Domain,
        wasm_hash,
        interface_version: "wasm-1".to_owned(),
        artifact_identity: Some(ModuleArtifactIdentity {
            source_hash,
            build_manifest_hash,
            signer_node_id: "test.signer".to_owned(),
            signature_scheme: "identity_hash_v1".to_owned(),
            artifact_signature: format!("idhash:{id_hash}"),
        }),
        exports: vec!["call".to_owned()],
        subscriptions: vec![ModuleSubscription {
            event_kinds: vec!["domain.economy.factory_durability_changed".to_owned()],
            action_kinds: Vec::new(),
            stage: Some(ModuleSubscriptionStage::PostEvent),
            filters: None,
        }],
        required_caps: Vec::new(),
        abi_contract: Default::default(),
        limits: ModuleLimits {
            max_mem_bytes: 4 << 20,
            max_gas: 100_000,
            max_call_rate: 16,
            max_output_bytes: 16_384,
            max_effects: 0,
            max_emits: 4,
        },
    };
    let changes = oasis7_wasm_abi::ModuleChangeSet {
        register: vec![manifest.clone()],
        activate: vec![oasis7_wasm_abi::ModuleActivation {
            module_id: manifest.module_id.clone(),
            version: manifest.version.clone(),
        }],
        ..Default::default()
    };
    let manifest_doc = Manifest {
        version: world.manifest().version.saturating_add(1),
        content: serde_json::json!({ "module_changes": changes }),
    };
    let pid = world
        .propose_manifest_update(manifest_doc, "author")
        .expect("propose subscriber");
    world.shadow_proposal(pid).expect("shadow subscriber");
    world
        .approve_proposal(pid, "approver", crate::ProposalDecision::Approve)
        .expect("approve subscriber");
    world.apply_proposal(pid).expect("apply subscriber");
    world.next_event_id = 41;

    let mut runner = WireFaithfulFactoryWearRunner::new();
    let staged = execute_compiled_factory_wear(&world, 5, 16, 2, &mut runner)
        .expect("stage 3-row factory wear");
    assert_eq!(staged.frozen_rows().len(), 3);
    assert!(staged.frozen_rows()[1].exempt);
    assert_eq!(staged.frozen_rows()[1].jobs, 0);
    assert_eq!(staged.staged_event_bodies().len(), 2);

    let mut sb = EmittingSubscriberSandbox;
    let applied = staged
        .apply_to_world_candidate(&mut world, Some(&mut sb))
        .expect("apply and route");
    assert_eq!(applied.original_events.len(), 2);
    assert_eq!(applied.original_events[0].id, 41);
    assert_eq!(applied.original_events[1].id, 42);
    assert!(applied.original_events[0].caused_by.is_none());
    assert!(applied.original_events[1].caused_by.is_none());

    let subscriber_events: Vec<_> = world.journal.events.iter().filter(|e| e.id > 42).collect();
    assert!(
        !subscriber_events.is_empty(),
        "subscriber emit must be recorded strictly after original event 42"
    );
    assert_eq!(subscriber_events[0].id, 43);

    assert_eq!(world.state.factories["factory-a"].durability_ppm, 798_500);
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::World, "hardware_part"),
        3
    );

    let maintain = crate::ActionEnvelope {
        id: 99,
        action: Action::MaintainFactory {
            operator_agent_id: "builder".to_owned(),
            factory_id: "factory-a".to_owned(),
            parts: 1,
        },
        governance_authorization: None,
        committed_recipe_origin: None,
    };
    let body = world.action_to_event(&maintain).expect("maintain action");
    assert!(matches!(
        body,
        WorldEventBody::Domain(DomainEvent::FactoryMaintained {
            durability_ppm: 823_500,
            consumed_parts: 1,
            consume_ledger: MaterialLedgerId::World,
            ..
        })
    ));
    world
        .append_event(body, Some(CausedBy::Action(maintain.id)))
        .expect("append maintain event");
    assert_eq!(world.state.factories["factory-a"].durability_ppm, 823_500);
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::World, "hardware_part"),
        2
    );
    assert_eq!(world.state.materials.get("hardware_part").copied(), Some(2));
}

#[test]
fn duplicate_embedded_ids_across_batches_missing_outer_key_and_empty_or_all_zero_invariants() {
    let mut empty_world = World::new();
    empty_world.state.time = 10;
    empty_world
        .state
        .material_ledgers
        .remove(&MaterialLedgerId::World);
    empty_world
        .state
        .materials
        .insert("hardware_part".to_owned(), 3);
    let mut empty_runner = WireFaithfulFactoryWearRunner::new();
    let empty_staged = execute_compiled_factory_wear(&empty_world, 10, 16, 2, &mut empty_runner)
        .expect("empty world");
    assert_eq!(empty_runner.calls, 0);
    assert!(empty_staged.staged_event_bodies().is_empty());
    empty_staged
        .apply_to_world_candidate(&mut empty_world, None)
        .expect("apply empty");
    assert!(
        !empty_world
            .state
            .material_ledgers
            .contains_key(&MaterialLedgerId::World)
    );

    let mut zero_world = empty_world.clone();
    zero_world.state.factories.insert(
        "f-new".to_owned(),
        make_factory("f-new", "site-1", 1_000_000, 1, 2, 10),
    );
    let mut reader_called = false;
    {
        let mut adapter =
            FactoryWearDomainAdapter::with_workload_reader(&zero_world, 10, |_, _| {
                reader_called = true;
                Ok(BTreeMap::new())
            });
        let frozen = adapter
            .freeze(
                &sample_binding(),
                &factory_wear_source_descriptor_v1(),
                16,
                5,
            )
            .expect("freeze exempt row");
        assert_eq!(frozen.row_count(), 1);
        drop(adapter);
        assert!(!reader_called);
    }
    let mut zero_runner = WireFaithfulFactoryWearRunner::new();
    let zero_staged = execute_compiled_factory_wear(&zero_world, 10, 16, 1, &mut zero_runner)
        .expect("all-zero world");
    assert_eq!(zero_runner.calls, 1);
    assert!(zero_staged.staged_event_bodies().is_empty());
    zero_staged
        .apply_to_world_candidate(&mut zero_world, None)
        .expect("apply all-zero");
    assert!(
        !zero_world
            .state
            .material_ledgers
            .contains_key(&MaterialLedgerId::World)
    );

    let mut dup_world = empty_world;
    dup_world.state.factories.insert(
        "outer-z".to_owned(),
        make_factory("dup-id", "site-z", 800_000, 1, 2, 0),
    );
    dup_world.state.factories.insert(
        "outer-a".to_owned(),
        make_factory("dup-id", "site-a", 700_000, 1, 2, 0),
    );
    dup_world.state.factories.insert(
        "outer-alias".to_owned(),
        make_factory("missing-inner", "site-m", 600_000, 1, 2, 0),
    );
    dup_world
        .state
        .retired_factory_ids
        .insert("missing-inner".to_owned());

    let mut dup_runner = WireFaithfulFactoryWearRunner::new();
    let dup_staged = execute_compiled_factory_wear(&dup_world, 10, 16, 1, &mut dup_runner)
        .expect("duplicate embedded IDs across 3 single-row batches");
    assert_eq!(dup_runner.calls, 3);
    let keys: Vec<(&str, &str, u64)> = dup_staged
        .frozen_rows()
        .iter()
        .map(|r| (r.factory_id.as_str(), r.outer_key.as_str(), r.current_ppm))
        .collect();
    assert_eq!(
        keys,
        vec![
            ("dup-id", "outer-a", 700_000),
            ("dup-id", "outer-z", 800_000),
            ("missing-inner", "outer-alias", 600_000),
        ]
    );
    assert_eq!(dup_staged.staged_event_bodies().len(), 3);
    dup_staged
        .apply_to_world_candidate(&mut dup_world, None)
        .expect("apply duplicate and missing-outer-key events");
    assert!(!dup_world.state.factories.contains_key("missing-inner"));
    assert!(
        dup_world
            .state
            .retired_factory_ids
            .contains("missing-inner")
    );
    assert_eq!(
        dup_world.ledger_material_balance(&MaterialLedgerId::World, "hardware_part"),
        3
    );
}

#[test]
fn terminal_rejects_illegal_losses_workload_failure_fails_closed_and_plan_exclusivity_holds() {
    let mut world = World::new();
    world.state.time = 10;
    world.state.factories.insert(
        "f-active".to_owned(),
        make_factory("f-active", "site-1", 5_000, 1, 2, 0),
    );
    world.state.factories.insert(
        "f-exempt".to_owned(),
        make_factory("f-exempt", "site-2", 5_000, 0, 2, 0),
    );

    let mut bad_exempt = WireFaithfulFactoryWearRunner::new();
    bad_exempt.override_loss = Some(vec![(1, 1)]);
    assert_eq!(
        execute_compiled_factory_wear(&world, 10, 16, 4, &mut bad_exempt).unwrap_err(),
        PortError::InvalidData
    );

    let mut bad_over = WireFaithfulFactoryWearRunner::new();
    bad_over.override_loss = Some(vec![(0, 5_001)]);
    assert_eq!(
        execute_compiled_factory_wear(&world, 10, 16, 4, &mut bad_over).unwrap_err(),
        PortError::InvalidData
    );

    let mut failing_adapter = FactoryWearDomainAdapter::with_workload_reader(&world, 10, |_, _| {
        Err(PortError::Unavailable)
    });
    assert_eq!(
        failing_adapter
            .freeze(
                &sample_binding(),
                &factory_wear_source_descriptor_v1(),
                16,
                5,
            )
            .unwrap_err(),
        PortError::Unavailable
    );

    let (valid_plan, _) = compile_factory_wear_candidate(16, 4);
    assert_eq!(
        validate_factory_wear_plan_exclusivity(&valid_plan, |_| false),
        Ok(0)
    );

    let mut empty_plan = valid_plan.clone();
    empty_plan.groups.clear();
    assert_eq!(
        validate_factory_wear_plan_exclusivity(&empty_plan, |_| false),
        Err(FactoryWearPlanExclusivityError::MissingFactoryWearGroup)
    );

    let mut dup_group_plan = valid_plan.clone();
    dup_group_plan.groups.push(valid_plan.groups[0].clone());
    assert_eq!(
        validate_factory_wear_plan_exclusivity(&dup_group_plan, |_| false),
        Err(FactoryWearPlanExclusivityError::DuplicateFactoryWearBinding)
    );

    let mut dup_sink_plan = valid_plan.clone();
    dup_sink_plan.groups[0].sinks.push(RuleSinkV1 {
        adapter: factory_wear_sink_descriptor_v1(),
        inputs: vec![RuleInputRefV1::EarlierNode { node: 0, column: 0 }],
    });
    assert_eq!(
        validate_factory_wear_plan_exclusivity(&dup_sink_plan, |_| false),
        Err(FactoryWearPlanExclusivityError::DuplicateFactoryWearBinding)
    );

    let other_group = RuleGroupV1 {
        group_id: "group.other.pre_mutation".to_owned(),
        source: RuleDescriptorRefV1 {
            id: "domain.other.source".to_owned(),
            version: "v1".to_owned(),
            hash: [0x99; 32],
        },
        max_rows: 8,
        nodes: Vec::new(),
        sinks: vec![RuleSinkV1 {
            adapter: RuleDescriptorRefV1 {
                id: "domain.other.sink".to_owned(),
                version: "v1".to_owned(),
                hash: [0x9a; 32],
            },
            inputs: Vec::new(),
        }],
    };
    let mut preceded_plan = valid_plan;
    preceded_plan.groups.insert(0, other_group);
    assert_eq!(
        validate_factory_wear_plan_exclusivity(&preceded_plan, |g| {
            g.group_id == "group.other.pre_mutation"
        }),
        Err(FactoryWearPlanExclusivityError::PrecededByFactoryOrWorkloadMutation)
    );
    assert_eq!(
        validate_factory_wear_plan_exclusivity(&preceded_plan, |_| false),
        Ok(1)
    );
}
