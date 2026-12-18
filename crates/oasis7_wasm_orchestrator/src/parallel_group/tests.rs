use super::*;
use crate::{
    ColumnSpec, ColumnWidth, CompileContracts, GroupColumns, GroupPreparationLimits,
    GroupResourceBound, InputContract, LogicalBudgetArithmetic, LogicalUsage, NodeColumns,
    NodeResourceBound, RequiredSettlement, ResolvedSettlement, SerialNodeRunner, SerialStage,
    SettlementGroup, SettlementLimits, SinkColumns, TerminalColumn, WireNode, canonical_head_len,
    compile_candidate, compile_reserved_borrowed_candidate,
    rule_plan::{
        RuleBatchLimitsV1, RuleDescriptorRefV1, RuleGroupV1, RuleInputRefV1, RuleNodeV1,
        RulePlanLimitsV1, RulePlanV1, RuleSinkV1, RuleWireBoundsV1, encode_rule_plan_v1,
    },
};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
    CanonicalCborWorkV1, ModuleEmit, ModuleLimits, ModuleOutput, encode_canonical_cbor,
};
use std::{collections::VecDeque, sync::Arc};

struct Scratch;

impl CanonicalCborAllocator for Scratch {
    type Charge = ();

    fn reserve(&self, bytes: usize) -> Result<(), CanonicalCborStreamError> {
        if bytes > 65536 {
            return Err(CanonicalCborStreamError::ResourceLimited("test scratch"));
        }
        Ok(())
    }
}

struct Running;

impl CancellationPort for Running {
    fn check(&mut self) -> Result<(), PortError> {
        Ok(())
    }
}

const BINDING: ExecutionBinding = ExecutionBinding {
    execution: [11; 32],
    plan: [22; 32],
    candidate_read_point: [33; 32],
};

#[derive(Debug)]
struct DualLedger {
    terminal_held: Option<u64>,
    terminal_releases: usize,
    calls: LogicalBudgetArithmetic,
    outstanding_tickets: usize,
    reserve_order: Vec<(usize, u64)>,
    settle_order: Vec<(usize, u64)>,
}

impl DualLedger {
    fn new(call_limit: LogicalUsage) -> Self {
        Self {
            terminal_held: None,
            terminal_releases: 0,
            calls: LogicalBudgetArithmetic::new(call_limit),
            outstanding_tickets: 0,
            reserve_order: Vec::new(),
            settle_order: Vec::new(),
        }
    }

    fn cancel_call(&mut self, upper: LogicalUsage) -> Result<(), PortError> {
        self.calls.settle(upper, LogicalUsage::default())
    }
}

impl LogicalBudgetPort for DualLedger {
    type Reservation = u64;

    fn reserve(&mut self, upper: LogicalUsage) -> Result<u64, PortError> {
        assert!(self.terminal_held.is_none());
        assert!(upper.live_bytes > 0);
        self.terminal_held = Some(upper.live_bytes);
        Ok(upper.live_bytes)
    }

    fn settle(&mut self, _: u64, _: LogicalUsage) -> Result<(), PortError> {
        panic!("terminal group staging releases live_bytes rather than settling call usage");
    }

    fn release(&mut self, reservation: u64) {
        assert_eq!(
            self.outstanding_tickets, 0,
            "all per-call reservations must settle or release before terminal staging drops"
        );
        assert_eq!(
            self.calls.outstanding(),
            LogicalUsage::default(),
            "all outstanding logical reservations must be zero before terminal staging drops"
        );
        assert_eq!(self.terminal_held.take(), Some(reservation));
        self.terminal_releases += 1;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CompletionOrder {
    Forward,
    Reverse,
    Permuted(u64),
}

#[derive(Clone, Copy)]
struct NodeBehavior {
    upper_fuel: u64,
    actual_fuel: u64,
    admit_error: Option<PortError>,
    exec_error: Option<PortError>,
    short_output: bool,
    force_wait_once: bool,
}

impl Default for NodeBehavior {
    fn default() -> Self {
        Self {
            upper_fuel: 8,
            actual_fuel: 3,
            admit_error: None,
            exec_error: None,
            short_output: false,
            force_wait_once: false,
        }
    }
}

struct SimTicket {
    first: u64,
    upper: LogicalUsage,
    raw_outcome: Result<(Vec<u8>, u64), PortError>,
    expected_rows: usize,
    expected_cols: &'static [(u64, u64)],
    request: oasis7_wasm_abi::ModuleCallRequest,
    bounds: RuleWireBoundsV1,
}

struct SimCompletion {
    first: u64,
    upper: LogicalUsage,
    outcome: Result<(Vec<u8>, u64), PortError>,
    expected_rows: usize,
    expected_cols: &'static [(u64, u64)],
    request: oasis7_wasm_abi::ModuleCallRequest,
    bounds: RuleWireBoundsV1,
}

struct SimRunner {
    order: CompletionOrder,
    local_slot_cap: usize,
    behaviors: [NodeBehavior; 4],
    waited_once: [bool; 4],
    in_flight: VecDeque<(usize, SimTicket)>,
    peak_in_flight: usize,
    admitted_trace_ids: Vec<(u64, String, String)>,
    aborted: Vec<usize>,
    discarded: Vec<usize>,
    wait_for_earlier_count: usize,
}

impl SimRunner {
    fn new(order: CompletionOrder) -> Self {
        Self {
            order,
            local_slot_cap: usize::MAX,
            behaviors: [NodeBehavior::default(); 4],
            waited_once: [false; 4],
            in_flight: VecDeque::new(),
            peak_in_flight: 0,
            admitted_trace_ids: Vec::new(),
            aborted: Vec::new(),
            discarded: Vec::new(),
            wait_for_earlier_count: 0,
        }
    }

    fn eval_node(node_id: &str, inputs: &[&[u64]], row: usize) -> u64 {
        match node_id {
            "a" => inputs[0][row].saturating_sub(inputs[1][row]),
            "b" => inputs[0][row].min(inputs[1][row]),
            "c" => inputs[0][row].min(inputs[1][row]),
            "d" => inputs[0][row] - inputs[1][row],
            other => panic!("unexpected node {other}"),
        }
    }

    fn encode_sdk_result(trace: &str, batch: BatchRange, values: &[u64]) -> Vec<u8> {
        let mut row_items = Vec::with_capacity(values.len());
        for (idx, &val) in values.iter().enumerate() {
            row_items.push(format!("[{},[{val}]]", batch.first + idx as u64));
        }
        let rows_json = format!("[{}]", row_items.join(","));
        encode_canonical_cbor(&ModuleOutput {
            new_state: None,
            effects: vec![],
            emits: vec![ModuleEmit {
                kind: "runtime.rule_result.v1".into(),
                payload: format!("[1,\"{trace}\",{rows_json}]").parse().unwrap(),
            }],
            tick_lifecycle: None,
            output_bytes: 0,
        })
        .unwrap()
    }
}

const SINGLE_COL_0_10: &[(u64, u64)] = &[(0, 10)];

impl ParallelNodeRunner<DualLedger> for SimRunner {
    type Ticket = ();
    type Completion = SimCompletion;

    fn admit(
        &mut self,
        budget: &mut DualLedger,
        node_index: usize,
        site: &SerialCallSite<'_>,
        batch: BatchRange,
        inputs: &[&[u64]],
        has_unsettled_earlier: bool,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<ParallelAdmit<()>, PortError> {
        assert!(budget.terminal_held.is_some());
        let behavior = self.behaviors[node_index];
        if behavior.force_wait_once && !self.waited_once[node_index] {
            self.waited_once[node_index] = true;
            self.wait_for_earlier_count += 1;
            return Ok(ParallelAdmit::WaitForEarlier);
        }
        if self.in_flight.len() >= self.local_slot_cap {
            if has_unsettled_earlier {
                self.wait_for_earlier_count += 1;
                return Ok(ParallelAdmit::WaitForEarlier);
            }
            return Err(PortError::Limit);
        }
        if let Some(err) = behavior.admit_error {
            return Err(err);
        }
        let mut cbor_ctx = CanonicalCborStreamContextV1::new(
            &Scratch,
            CanonicalCborWorkV1 {
                visits_remaining: 100_000,
                bytes_remaining: 100_000,
                max_depth: 64,
                max_map_keys: 128,
                max_key_bytes: 1024,
            },
            || false,
        );
        let call = site.prepare(batch, inputs, &mut cbor_ctx, cancellation)?;
        let upper = LogicalUsage {
            calls: 1,
            fuel: behavior.upper_fuel,
            input_bytes: call.request().input.len() as u64,
            request_bytes: call.request_bytes(),
            output_bytes: site.effective.output_bytes,
            ..LogicalUsage::default()
        };
        if let Err(err) = budget.calls.reserve(upper) {
            if err == PortError::Limit && has_unsettled_earlier {
                self.wait_for_earlier_count += 1;
                return Ok(ParallelAdmit::WaitForEarlier);
            }
            return Err(err);
        }
        budget.outstanding_tickets += 1;
        budget.reserve_order.push((node_index, upper.fuel));
        let trace = call.request().trace_id.clone();
        self.admitted_trace_ids
            .push((batch.first, site.node.node_id.clone(), trace.clone()));

        let count = batch.rows as usize;
        let emit_rows = if behavior.short_output {
            count.saturating_sub(1)
        } else {
            count
        };
        let values: Vec<u64> = (0..emit_rows)
            .map(|r| Self::eval_node(&site.node.node_id, inputs, r))
            .collect();
        let raw_outcome = match behavior.exec_error {
            Some(err) => Err(err),
            None => Ok((
                Self::encode_sdk_result(&trace, batch, &values),
                behavior.actual_fuel,
            )),
        };
        let sim_ticket = SimTicket {
            first: batch.first,
            upper,
            raw_outcome,
            expected_rows: count,
            expected_cols: SINGLE_COL_0_10,
            request: call.request().clone(),
            bounds: RuleWireBoundsV1 {
                max_bytes: site
                    .bounds
                    .max_bytes
                    .min(usize::try_from(site.effective.output_bytes).unwrap_or(usize::MAX)),
                ..site.bounds
            },
        };
        self.in_flight.push_back((node_index, sim_ticket));
        self.peak_in_flight = self.peak_in_flight.max(self.in_flight.len());
        Ok(ParallelAdmit::Dispatched(()))
    }

    fn wait_one(
        &mut self,
        budget: &mut DualLedger,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(usize, SimCompletion), PortError> {
        assert!(budget.terminal_held.is_some());
        cancellation.check()?;
        let len = self.in_flight.len();
        assert!(len > 0);
        let pick = match &mut self.order {
            CompletionOrder::Forward => 0,
            CompletionOrder::Reverse => len - 1,
            CompletionOrder::Permuted(state) => {
                *state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((*state >> 32) as usize) % len
            }
        };
        let (idx, ticket) = self.in_flight.remove(pick).unwrap();
        Ok((
            idx,
            SimCompletion {
                first: ticket.first,
                upper: ticket.upper,
                outcome: ticket.raw_outcome,
                expected_rows: ticket.expected_rows,
                expected_cols: ticket.expected_cols,
                request: ticket.request,
                bounds: ticket.bounds,
            },
        ))
    }

    fn settle(
        &mut self,
        budget: &mut DualLedger,
        node_index: usize,
        _site: &SerialCallSite<'_>,
        completion: SimCompletion,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<FrozenRows, PortError> {
        assert!(budget.terminal_held.is_some());
        let (raw, actual_fuel) = match completion.outcome {
            Ok(pair) => pair,
            Err(err) => {
                budget.cancel_call(completion.upper)?;
                budget.outstanding_tickets -= 1;
                return Err(err);
            }
        };
        let result = match oasis7_wasm_abi::rule_plan::decode_rule_result_v1(
            &raw,
            &completion.request,
            oasis7_wasm_abi::rule_plan::RuleResultExpectationV1 {
                first: completion.first,
                rows: completion.expected_rows,
                columns: completion.expected_cols,
            },
            completion.bounds,
        ) {
            Ok(res) => res,
            Err(err) => {
                budget.cancel_call(completion.upper)?;
                budget.outstanding_tickets -= 1;
                return Err(match err {
                    oasis7_wasm_abi::rule_plan::RuleWireErrorV1::Bounds => PortError::Limit,
                    _ => PortError::InvalidData,
                });
            }
        };
        if let Err(err) = cancellation.check() {
            let _ = budget.cancel_call(completion.upper);
            budget.outstanding_tickets -= 1;
            return Err(err);
        }
        let actual = LogicalUsage {
            calls: 1,
            fuel: actual_fuel,
            input_bytes: completion.upper.input_bytes,
            request_bytes: completion.upper.request_bytes,
            output_bytes: raw.len() as u64,
            ..LogicalUsage::default()
        };
        if let Err(err) = budget.calls.settle(completion.upper, actual) {
            let _ = budget.cancel_call(completion.upper);
            budget.outstanding_tickets -= 1;
            return Err(err);
        }
        budget.outstanding_tickets -= 1;
        budget.settle_order.push((node_index, actual_fuel));
        let mut col = Vec::with_capacity(completion.expected_rows);
        for row in result.rows {
            col.push(row[0]);
        }
        FrozenRows::try_new(
            completion.expected_rows,
            vec![col],
            completion.expected_rows,
            1,
        )
    }

    fn abort_in_flight(&mut self, budget: &mut DualLedger, node_index: usize, (): ()) {
        let pos = self
            .in_flight
            .iter()
            .position(|(idx, _)| *idx == node_index)
            .expect("in-flight ticket must exist");
        let (_, ticket) = self.in_flight.remove(pos).unwrap();
        budget.cancel_call(ticket.upper).unwrap();
        budget.outstanding_tickets -= 1;
        self.aborted.push(node_index);
    }

    fn discard_completed(
        &mut self,
        budget: &mut DualLedger,
        node_index: usize,
        completion: SimCompletion,
    ) {
        budget.cancel_call(completion.upper).unwrap();
        budget.outstanding_tickets -= 1;
        self.discarded.push(node_index);
    }
}

struct SerialOracleRunner {
    behaviors: [NodeBehavior; 4],
    trace_ids: Vec<(u64, String, String)>,
}

impl SerialNodeRunner<DualLedger> for SerialOracleRunner {
    fn run_node(
        &mut self,
        budget: &mut DualLedger,
        site: &SerialCallSite<'_>,
        batch: BatchRange,
        inputs: &[&[u64]],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<FrozenRows, PortError> {
        let idx = match site.node.node_id.as_str() {
            "a" => 0,
            "b" => 1,
            "c" => 2,
            "d" => 3,
            other => panic!("unexpected node {other}"),
        };
        let behavior = self.behaviors[idx];
        if let Some(err) = behavior.admit_error {
            return Err(err);
        }
        let mut cbor_ctx = CanonicalCborStreamContextV1::new(
            &Scratch,
            CanonicalCborWorkV1 {
                visits_remaining: 100_000,
                bytes_remaining: 100_000,
                max_depth: 64,
                max_map_keys: 128,
                max_key_bytes: 1024,
            },
            || false,
        );
        let call = site.prepare(batch, inputs, &mut cbor_ctx, cancellation)?;
        let upper = LogicalUsage {
            calls: 1,
            fuel: behavior.upper_fuel,
            input_bytes: call.request().input.len() as u64,
            request_bytes: call.request_bytes(),
            output_bytes: site.effective.output_bytes,
            ..LogicalUsage::default()
        };
        budget.calls.reserve(upper)?;
        budget.reserve_order.push((idx, upper.fuel));
        let trace = call.request().trace_id.clone();
        self.trace_ids
            .push((batch.first, site.node.node_id.clone(), trace.clone()));
        let count = batch.rows as usize;
        let emit_rows = if behavior.short_output {
            count.saturating_sub(1)
        } else {
            count
        };
        let values: Vec<u64> = (0..emit_rows)
            .map(|r| SimRunner::eval_node(&site.node.node_id, inputs, r))
            .collect();
        let (raw, actual_fuel) = match behavior.exec_error {
            Some(err) => {
                budget.cancel_call(upper)?;
                return Err(err);
            }
            None => (
                SimRunner::encode_sdk_result(&trace, batch, &values),
                behavior.actual_fuel,
            ),
        };
        let rows = match call.into_columns(&raw, cancellation) {
            Ok(rows) => rows,
            Err(err) => {
                budget.cancel_call(upper)?;
                return Err(err);
            }
        };
        let actual = LogicalUsage {
            calls: 1,
            fuel: actual_fuel,
            input_bytes: upper.input_bytes,
            request_bytes: upper.request_bytes,
            output_bytes: raw.len() as u64,
            ..LogicalUsage::default()
        };
        budget.calls.settle(upper, actual)?;
        budget.settle_order.push((idx, actual_fuel));
        Ok(rows)
    }
}

struct PowerSource(Option<Vec<Vec<u64>>>);

impl SourcePort for PowerSource {
    fn freeze(
        &mut self,
        binding: &ExecutionBinding,
        descriptor: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        assert_eq!(binding.execution, BINDING.execution);
        assert_eq!(binding.plan, BINDING.plan);
        assert_eq!(descriptor.id, "power.source");
        let cols = self.0.take().ok_or(PortError::Refused)?;
        let rows = cols.first().map_or(0, Vec::len);
        FrozenRows::try_new(rows, cols, max_rows, max_columns)
    }
}

#[derive(Default)]
struct PowerSink {
    staged: Vec<(String, Vec<Vec<u64>>)>,
}

impl SinkPort for PowerSink {
    fn stage(
        &mut self,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
    ) -> Result<(), PortError> {
        assert_eq!(binding.execution, BINDING.execution);
        assert_eq!(binding.plan, BINDING.plan);
        let mut cols = Vec::new();
        for c in 0..rows.column_count() {
            let col = rows.column(c).unwrap().to_vec();
            cols.push(col);
        }
        if sink.id == "power.sink" && rows.row_count() > 0 {
            for ((&a, &c), &d) in cols[0].iter().zip(&cols[1]).zip(&cols[2]) {
                assert_eq!(c + d, a);
            }
        }
        self.staged.push((sink.id.clone(), cols));
        Ok(())
    }
}

struct PowerFixture {
    compiled: CompiledCandidate,
    plan: RulePlanV1,
    module_limits: ModuleLimits,
    wasm: Arc<[u8]>,
}

impl PowerFixture {
    fn build(rows_per_batch: u64, max_batches: u64) -> Self {
        let desc = |id: &str| RuleDescriptorRefV1 {
            id: id.into(),
            version: "1".into(),
            hash: [4; 32],
        };
        let source_desc = desc("power.source");
        let node_desc = desc("power.node");
        let sink_desc = desc("power.sink");
        let batch_limits = RuleBatchLimitsV1 {
            rows: rows_per_batch,
            input_bytes: 2048,
            request_bytes: 4096,
            output_bytes: 2048,
            batches: max_batches,
        };
        let mk_node = |id: &str, inputs: Vec<RuleInputRefV1>| RuleNodeV1 {
            node_id: id.into(),
            system_id: "power".into(),
            instance_id: format!("inst.{id}"),
            module_id: format!("mod.{id}"),
            module_version: "1.0.0".into(),
            module_manifest_hash: [5; 32],
            wasm_hash: [6; 32],
            interface_version: "wasm-1".into(),
            metering_schedule_hash: [7; 32],
            schema: node_desc.clone(),
            inputs,
            batch_limits: batch_limits.clone(),
        };
        let s = RuleInputRefV1::Source;
        let n = |node| RuleInputRefV1::EarlierNode { node, column: 0 };
        let limits = RulePlanLimitsV1 {
            groups: 2,
            nodes: 8,
            edges: 24,
            chain: 8,
            fanout: 8,
            rows: 8,
            calls: 32,
            input_bytes: 65_536,
            request_bytes: 131_072,
            output_bytes: 65_536,
            fuel: 10_000,
            work: 10_000,
            live_bytes: 65_536,
            original_events: 16,
        };
        let plan = RulePlanV1 {
            limits: limits.clone(),
            groups: vec![RuleGroupV1 {
                group_id: "power".into(),
                source: source_desc.clone(),
                max_rows: rows_per_batch * max_batches,
                nodes: vec![
                    mk_node("a", vec![s(0), s(1)]),
                    mk_node("b", vec![s(2), s(3)]),
                    mk_node("c", vec![n(0), n(1)]),
                    mk_node("d", vec![n(0), n(2)]),
                ],
                sinks: vec![RuleSinkV1 {
                    adapter: sink_desc.clone(),
                    inputs: vec![n(0), n(2), n(3)],
                }],
            }],
        };
        let bounds = RuleWireBoundsV1 {
            max_bytes: 16_384,
            max_items: 16_384,
        };
        let wire = encode_rule_plan_v1(&plan, bounds).unwrap();
        let col = crate::ColumnContract {
            semantic: "mw",
            unit: "MW",
            min: 0,
            max: 10,
        };
        let s0 = s(0);
        let s1 = s(1);
        let s2 = s(2);
        let s3 = s(3);
        let n0 = n(0);
        let n1 = n(1);
        let n2 = n(2);
        let n3 = n(3);
        let a_in = [
            InputContract {
                column: col,
                permitted: &s0,
            },
            InputContract {
                column: col,
                permitted: &s1,
            },
        ];
        let b_in = [
            InputContract {
                column: col,
                permitted: &s2,
            },
            InputContract {
                column: col,
                permitted: &s3,
            },
        ];
        let c_in = [
            InputContract {
                column: col,
                permitted: &n0,
            },
            InputContract {
                column: col,
                permitted: &n1,
            },
        ];
        let d_in = [
            InputContract {
                column: col,
                permitted: &n0,
            },
            InputContract {
                column: col,
                permitted: &n2,
            },
        ];
        let sink_in = [
            InputContract {
                column: col,
                permitted: &n0,
            },
            InputContract {
                column: col,
                permitted: &n2,
            },
            InputContract {
                column: col,
                permitted: &n3,
            },
        ];
        let out_cols = [col];
        let node_cols = [
            NodeColumns {
                node_id: "a",
                descriptor: &node_desc,
                inputs: &a_in,
                outputs: &out_cols,
            },
            NodeColumns {
                node_id: "b",
                descriptor: &node_desc,
                inputs: &b_in,
                outputs: &out_cols,
            },
            NodeColumns {
                node_id: "c",
                descriptor: &node_desc,
                inputs: &c_in,
                outputs: &out_cols,
            },
            NodeColumns {
                node_id: "d",
                descriptor: &node_desc,
                inputs: &d_in,
                outputs: &out_cols,
            },
        ];
        let sink_cols = [SinkColumns {
            descriptor: &sink_desc,
            inputs: &sink_in,
        }];
        let source_cols = [col, col, col, col];
        let group_cols = [GroupColumns {
            group_id: "power",
            source: &source_desc,
            source_columns: &source_cols,
            nodes: &node_cols,
            sinks: &sink_cols,
        }];
        let req = [RequiredSettlement {
            id: "power.settle",
            group_id: "power",
            read_point: "pre_fifo",
        }];
        let term = [ResolvedSettlement {
            adapter: &sink_desc,
            id: "power.settle",
            read_point: "pre_fifo",
            writes: &["power_grid"],
            must_be_unmodified: &[],
        }];
        let settlements = [SettlementGroup {
            group_id: "power",
            terminals: &term,
        }];
        let res_nodes: Vec<NodeResourceBound<'_>> = ["a", "b", "c", "d"]
            .into_iter()
            .zip(["inst.a", "inst.b", "inst.c", "inst.d"])
            .map(|(nid, iid)| NodeResourceBound {
                node_id: nid,
                instance_id: iid,
                batches: max_batches,
                input_per_call: 2048,
                request_per_call: 4096,
                output_per_call: 2048,
                fuel_per_call: 100,
                work_per_call: 10,
                instance_call_limit: max_batches,
            })
            .collect();
        let res_groups = [GroupResourceBound {
            group_id: "power",
            nodes: &res_nodes,
            other_work: 10,
            original_events: 4,
            live_bytes: 4096,
        }];
        let host_usage = LogicalUsage {
            calls: 32,
            fuel: 10_000,
            work: 10_000,
            input_bytes: 65_536,
            request_bytes: 131_072,
            output_bytes: 65_536,
            live_bytes: 65_536,
            original_events: 16,
        };
        let compiled = compile_candidate(
            &wire,
            bounds,
            &limits,
            host_usage,
            CompileContracts {
                columns: &group_cols,
                max_columns: 32,
                required: &req,
                settlements: &settlements,
                ordered_writes: &[],
                settlement_limits: SettlementLimits {
                    terminals: 4,
                    scope_atoms: 4,
                    ordered_permissions: 0,
                    comparisons: 0,
                },
                resources: &res_groups,
                persistent_live_bytes: 128,
            },
        )
        .unwrap();
        Self {
            compiled,
            plan,
            module_limits: ModuleLimits {
                max_mem_bytes: 16 << 20,
                max_gas: 10_000,
                max_output_bytes: 2048,
                max_effects: 0,
                max_emits: 1,
                max_call_rate: 16,
            },
            wasm: Arc::from(&b"\0asm\x01\0\0\0"[..]),
        }
    }

    fn specs(&self) -> Vec<ColumnSpec<'_>> {
        let sched = &self.compiled.schedules()[0];
        (0..8)
            .map(|c| ColumnSpec {
                consumers: if c < 4 {
                    sched.source(c).unwrap()
                } else {
                    sched.output(c - 4, 0).unwrap()
                },
                min: 0,
                max: 10,
            })
            .collect()
    }

    fn sites(&self) -> Vec<SerialCallSite<'_>> {
        let group = &self.compiled.plan().groups[0];
        group
            .nodes
            .iter()
            .map(|node| SerialCallSite {
                binding: BINDING,
                group_id: &group.group_id,
                node,
                time: 42,
                journal_height: 7,
                world_config_hash: [9; 32],
                wasm: self.wasm.clone(),
                module_limits: &self.module_limits,
                effective: &node.batch_limits,
                outputs: SINGLE_COL_0_10,
                bounds: RuleWireBoundsV1 {
                    max_bytes: 4096,
                    max_items: 4096,
                },
            })
            .collect()
    }
}

fn wire_inputs<'a>(
    group: &'a RuleGroupV1,
    specs: &'a [ColumnSpec<'a>],
    arena_bytes: u64,
    widths: &'a [[ColumnWidth; 2]; 4],
) -> (Vec<WireNode<'a>>, crate::WireEnvelopeFixed) {
    let fixed = crate::WireEnvelopeFixed {
        input: 128,
        request: 256,
        output: 160,
    };
    let val_bytes = canonical_head_len(1) + canonical_head_len(10);
    let nodes = group
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| WireNode {
            node_id: &n.node_id,
            limits: &n.batch_limits,
            fixed,
            input_columns: &widths[i],
            output_values_bytes: val_bytes,
        })
        .collect();
    let _ = (specs, arena_bytes);
    (nodes, fixed)
}

const POWER_WIDTHS: [[ColumnWidth; 2]; 4] = [
    [ColumnWidth::Source(0), ColumnWidth::Source(1)],
    [ColumnWidth::Source(2), ColumnWidth::Source(3)],
    [ColumnWidth::UpstreamMax(10), ColumnWidth::UpstreamMax(10)],
    [ColumnWidth::UpstreamMax(10), ColumnWidth::UpstreamMax(10)],
];

fn group_inputs<'a>(
    wire_nodes: &'a [WireNode<'a>],
    specs: &'a [ColumnSpec<'a>],
    max_rows: usize,
    arena_bytes: u64,
) -> SerialGroupInputs<'a> {
    SerialGroupInputs {
        nodes: wire_nodes,
        specs,
        preparation: GroupPreparationLimits {
            max_rows,
            columns: 4,
            live_bytes: 4096,
            planning_work: 4096,
            max_batches: 4,
        },
        max_nodes: 4,
        max_columns: 8,
        max_positions: 11,
        arena_bytes,
    }
}

#[test]
fn parallel_four_node_dag_matches_serial_across_completion_orders_batches_and_tight_arena() {
    // Two rows: [10, 3, 6, 5] -> [C=5, D=2] (A=7), and [2, 4, 7, 9] -> [C=0, D=0] (A=0).
    let rows_cols = || vec![vec![10, 2], vec![3, 4], vec![6, 7], vec![5, 9]];
    let budget_cap = LogicalUsage {
        calls: 16,
        fuel: 200,
        input_bytes: 65_536,
        request_bytes: 131_072,
        output_bytes: 65_536,
        live_bytes: 4096,
        ..LogicalUsage::default()
    };

    for (rows_per_batch, max_batches) in [(2u64, 1u64), (1u64, 2u64)] {
        let fx = PowerFixture::build(rows_per_batch, max_batches);
        let group = &fx.compiled.plan().groups[0];
        let specs = fx.specs();
        let sites = fx.sites();
        // Exact tight arena limit: 8 slots * 32 + 11 consumers * 8 + 4 live columns * 8 * rows_per_batch.
        let tight_arena = 8 * 32 + 11 * 8 + 4 * 8 * rows_per_batch;
        let (wnodes, _) = wire_inputs(group, &specs, tight_arena, &POWER_WIDTHS);
        let term_cols = [TerminalColumn { min: 0, max: 10 }; 3];
        let terminals = [TerminalSpec {
            descriptor: &group.sinks[0].adapter,
            columns: &term_cols,
        }];
        let term_limits = TerminalGroupLimits {
            max_rows: 4,
            max_terminals: 1,
            max_columns: 3,
            live_bytes: 512,
        };

        // 1. Run serial reference oracle.
        let mut serial_ledger = DualLedger::new(budget_cap);
        let mut serial_source = PowerSource(Some(rows_cols()));
        let mut serial_runner = SerialOracleRunner {
            behaviors: [NodeBehavior::default(); 4],
            trace_ids: Vec::new(),
        };
        let mut serial_sink = PowerSink::default();
        fx.compiled
            .stage_serial_group(
                0,
                group_inputs(&wnodes, &specs, 2, tight_arena),
                SerialStage {
                    binding: BINDING,
                    sites: &sites,
                    source: &mut serial_source,
                    runner: &mut serial_runner,
                    terminals: &terminals,
                    limits: term_limits,
                    sink: &mut serial_sink,
                },
                &mut serial_ledger,
                &mut Running,
            )
            .unwrap();
        assert_eq!(serial_sink.staged.len(), 1);
        assert_eq!(
            serial_sink.staged[0].1,
            vec![vec![7, 0], vec![5, 0], vec![2, 0]]
        );

        // 2. Run parallel scheduler across Forward, Reverse (B finishes before A),
        // multiple pseudo-random schedules, and concurrency levels 1, 2, 4.
        let orders = [
            CompletionOrder::Forward,
            CompletionOrder::Reverse,
            CompletionOrder::Permuted(1),
            CompletionOrder::Permuted(42),
            CompletionOrder::Permuted(999_999),
        ];
        for max_in_flight in [1usize, 2, 4] {
            for order in orders {
                let mut par_ledger = DualLedger::new(budget_cap);
                let mut par_source = PowerSource(Some(rows_cols()));
                let mut par_runner = SimRunner::new(order);
                let mut par_sink = PowerSink::default();
                fx.compiled
                    .stage_parallel_group(
                        0,
                        group_inputs(&wnodes, &specs, 2, tight_arena),
                        ParallelStage {
                            binding: BINDING,
                            sites: &sites,
                            source: &mut par_source,
                            parallel: ParallelLimits { max_in_flight },
                            runner: &mut par_runner,
                            terminals: &terminals,
                            limits: term_limits,
                            sink: &mut par_sink,
                        },
                        &mut par_ledger,
                        &mut Running,
                    )
                    .unwrap();
                if max_in_flight >= 2 {
                    assert_eq!(
                        par_runner.peak_in_flight, 2,
                        "A and B must execute concurrently"
                    );
                } else {
                    assert_eq!(par_runner.peak_in_flight, 1);
                }
                assert_eq!(par_sink.staged, serial_sink.staged);
                assert_eq!(par_runner.admitted_trace_ids, serial_runner.trace_ids);
                assert_eq!(par_ledger.calls.used(), serial_ledger.calls.used());
                assert_eq!(par_ledger.reserve_order, serial_ledger.reserve_order);
                assert_eq!(par_ledger.settle_order, serial_ledger.settle_order);
                assert_eq!(par_ledger.terminal_releases, 1);
                assert_eq!(par_ledger.outstanding_tickets, 0);
            }
        }

        // 3. One byte below `tight_arena` must fail identically in parallel with Reverse order.
        let mut short_ledger = DualLedger::new(budget_cap);
        let mut short_source = PowerSource(Some(rows_cols()));
        let mut short_runner = SimRunner::new(CompletionOrder::Reverse);
        let mut short_sink = PowerSink::default();
        assert_eq!(
            fx.compiled.stage_parallel_group(
                0,
                group_inputs(&wnodes, &specs, 2, tight_arena - 1),
                ParallelStage {
                    binding: BINDING,
                    sites: &sites,
                    source: &mut short_source,
                    parallel: ParallelLimits { max_in_flight: 4 },
                    runner: &mut short_runner,
                    terminals: &terminals,
                    limits: term_limits,
                    sink: &mut short_sink,
                },
                &mut short_ledger,
                &mut Running,
            ),
            Err(PortError::Limit)
        );
        assert!(short_sink.staged.is_empty());
        assert_eq!(short_ledger.outstanding_tickets, 0);
        assert_eq!(short_ledger.terminal_releases, 1);
    }
}

mod errors_and_borrowed;
mod plan_and_edge_cases;
mod two_group_plan;
