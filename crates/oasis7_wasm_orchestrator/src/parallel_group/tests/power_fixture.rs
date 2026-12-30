use super::*;

pub(super) struct PowerSource(pub(super) Option<Vec<Vec<u64>>>);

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
pub(super) struct PowerSink {
    pub(super) staged: Vec<(String, Vec<Vec<u64>>)>,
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

pub(super) struct PowerFixture {
    pub(super) compiled: CompiledCandidate,
    pub(super) plan: RulePlanV1,
    pub(super) module_limits: ModuleLimits,
    pub(super) wasm: Arc<[u8]>,
}

impl PowerFixture {
    pub(super) fn build(rows_per_batch: u64, max_batches: u64) -> Self {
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

    pub(super) fn specs(&self) -> Vec<ColumnSpec<'_>> {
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

    pub(super) fn sites(&self) -> Vec<SerialCallSite<'_>> {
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
