//! Governed activation binding builder and `RuntimeRuleDomainPort` adapter for the 4-guest `RulePlan` fixture.

use super::*;

impl FourGuestPowerGovernedWorld {
    pub(in super::super) fn rollback_activation_id(&self) -> Option<RuleHashV1> {
        self.rollback.as_ref().map(|r| r.activation_id)
    }

    pub(in super::super) fn mint_binding(
        &self,
        memory: &MemoryBudget,
        target_height: u64,
    ) -> ActiveRuleBinding {
        let mut io = quota();
        let mut ctx = ControlPageContext::new(memory, &mut io, work(), 8_000_000, no_stop).unwrap();
        let scope = GovernedRuleScope {
            world_id: "world",
            branch_id: "canonical",
            profile_id: "profile-9173-four-guests",
        };
        let cut = |h: u64| GovernedRuleCut {
            scope,
            height: h,
            block_hash: match h {
                1 => [0xaa; 32],
                2 if self.rollback.is_some() => [0xbb; 32],
                _ => [u8::try_from(h + 1).unwrap(); 32],
            },
        };
        let anchor = cut(0);
        let target = cut(target_height);
        let covered_through = target;
        let genesis_hash = Hash32::hex(&self.genesis_world.current_manifest_hash().unwrap())
            .unwrap()
            .0;
        let origin = GovernedAnchorOrigin::GenesisNativeV0 {
            activation_id: GENESIS_ACTIVATION,
            governing_manifest_hash: genesis_hash,
            metering_schedule_hash: [0x22; 32],
        };
        let mut transitions = Vec::new();
        if target_height >= 1 {
            transitions.push(GovernedActivationInput {
                inclusion_height: 1,
                inclusion_block_hash: [0xaa; 32],
                core_bytes: &self.core_bytes,
                activation_id: self.activation_id,
                before: &self.wasm_before,
                governance_receipt: &self.receipt_bytes,
                after: &self.wasm_after,
                plan_bytes: Some(&self.plan_bytes),
            });
        }
        if target_height >= 2
            && let Some(rb) = &self.rollback
        {
            transitions.push(GovernedActivationInput {
                inclusion_height: 2,
                inclusion_block_hash: [0xbb; 32],
                core_bytes: &rb.core_bytes,
                activation_id: rb.activation_id,
                before: &rb.before,
                governance_receipt: &rb.receipt_bytes,
                after: &rb.after,
                plan_bytes: None,
            });
        }

        let target_is_wasm = target_height >= 1 && !(self.rollback.is_some() && target_height >= 3);
        let world_ref = if target_height == 0 {
            &self.genesis_world
        } else if let Some(rb) = &self.rollback
            && target_height >= 3
        {
            &rb.target_world
        } else {
            &self.target_world
        };

        let limits = plan_limits();
        let d_src0 = desc("power.four.src.g0");
        let d_src1 = desc("power.four.src.g1");
        let d_node = desc("power.four.node.v1");
        let d_sink0 = desc("power.four.sink.g0");
        let d_sink1 = desc("power.four.sink.g1");
        let col = |semantic: &'static str| ColumnContract {
            semantic,
            unit: "mw",
            min: 0,
            max: 10_000,
        };
        let c_supply = col("supply");
        let c_reserve = col("reserve");
        let c_demand = col("demand");
        let c_cap = col("line_cap");
        let c_avail = col("available");
        let c_capped = col("capped_demand");
        let c_alloc = col("allocated");
        let c_unused = col("unused_available");

        let r_s0 = RuleInputRefV1::Source(0);
        let r_s1 = RuleInputRefV1::Source(1);
        let r_s2 = RuleInputRefV1::Source(2);
        let r_s3 = RuleInputRefV1::Source(3);
        let r_n0 = RuleInputRefV1::EarlierNode { node: 0, column: 0 };
        let r_n1 = RuleInputRefV1::EarlierNode { node: 1, column: 0 };
        let r_n2 = RuleInputRefV1::EarlierNode { node: 2, column: 0 };
        let r_n3 = RuleInputRefV1::EarlierNode { node: 3, column: 0 };

        let ic = |column, permitted| InputContract { column, permitted };
        let nc = |node_id, inputs, outputs| NodeColumns {
            node_id,
            descriptor: &d_node,
            inputs,
            outputs,
        };
        let gnc = |group_id, node_id, instance_id| GovernedNodeContract {
            group_id,
            node_id,
            system_id: "sys.power_four",
            instance_id,
            descriptor: &d_node,
        };
        let na_in = [ic(c_supply, &r_s0), ic(c_reserve, &r_s1)];
        let nb_in = [ic(c_demand, &r_s2), ic(c_cap, &r_s3)];
        let nc_in = [ic(c_avail, &r_n0), ic(c_capped, &r_n1)];
        let nd_in = [ic(c_avail, &r_n0), ic(c_alloc, &r_n2)];
        let sink0_in = [ic(c_alloc, &r_n2), ic(c_unused, &r_n3)];
        let g1_sink_in = [ic(c_avail, &r_n0)];
        let out_avail = [c_avail];
        let out_capped = [c_capped];
        let out_alloc = [c_alloc];
        let out_unused = [c_unused];
        let g0_src_cols = [c_supply, c_reserve, c_demand, c_cap];
        let g1_src_cols = [c_supply, c_reserve];

        let g0_nodes = [
            nc("node_a", &na_in, &out_avail),
            nc("node_b", &nb_in, &out_capped),
            nc("node_c", &nc_in, &out_alloc),
            nc("node_d", &nd_in, &out_unused),
        ];
        let g1_nodes = [nc("g1_surplus", &na_in, &out_avail)];
        let g0_sinks = [SinkColumns {
            descriptor: &d_sink0,
            inputs: &sink0_in,
        }];
        let g1_sinks = [SinkColumns {
            descriptor: &d_sink1,
            inputs: &g1_sink_in,
        }];

        let mut columns = vec![GroupColumns {
            group_id: "g0",
            source: &d_src0,
            source_columns: &g0_src_cols,
            nodes: &g0_nodes,
            sinks: &g0_sinks,
        }];
        let mut required = vec![RequiredSettlement {
            id: "settle.four.g0",
            group_id: "g0",
            read_point: "tick_start",
        }];
        let t0 = [ResolvedSettlement {
            adapter: &d_sink0,
            id: "settle.four.g0",
            read_point: "tick_start",
            writes: &["power_allocation"],
            must_be_unmodified: &[],
        }];
        let t1 = [ResolvedSettlement {
            adapter: &d_sink1,
            id: "settle.four.g1",
            read_point: "after_g0",
            writes: &["power_allocation"],
            must_be_unmodified: &[],
        }];
        let mut settlements = vec![SettlementGroup {
            group_id: "g0",
            terminals: &t0,
        }];
        let mut ordered_writes = Vec::new();
        let mk_nr = |node_id: &'static str, instance_id: &'static str| NodeResourceBound {
            node_id,
            instance_id,
            batches: 4,
            input_per_call: 8192,
            request_per_call: 524_288,
            output_per_call: 4096,
            fuel_per_call: 2_000_000,
            work_per_call: 20_000,
            instance_call_limit: 8,
        };
        let nr0 = [
            mk_nr("node_a", "inst.g0.node_a"),
            mk_nr("node_b", "inst.g0.node_b"),
            mk_nr("node_c", "inst.g0.node_c"),
            mk_nr("node_d", "inst.g0.node_d"),
        ];
        let nr1 = [mk_nr("g1_surplus", "inst.g1.surplus")];
        let mut resources = vec![GroupResourceBound {
            group_id: "g0",
            nodes: &nr0,
            other_work: 20_000,
            original_events: 4,
            live_bytes: 32_768,
        }];
        let mut node_contracts = vec![
            gnc("g0", "node_a", "inst.g0.node_a"),
            gnc("g0", "node_b", "inst.g0.node_b"),
            gnc("g0", "node_c", "inst.g0.node_c"),
            gnc("g0", "node_d", "inst.g0.node_d"),
        ];
        if self.cfg.second_group {
            columns.push(GroupColumns {
                group_id: "g1",
                source: &d_src1,
                source_columns: &g1_src_cols,
                nodes: &g1_nodes,
                sinks: &g1_sinks,
            });
            required.push(RequiredSettlement {
                id: "settle.four.g1",
                group_id: "g1",
                read_point: "after_g0",
            });
            settlements.push(SettlementGroup {
                group_id: "g1",
                terminals: &t1,
            });
            ordered_writes.push(OrderedWrite {
                earlier: "settle.four.g0",
                later: "settle.four.g1",
                atom: "power_allocation",
            });
            resources.push(GroupResourceBound {
                group_id: "g1",
                nodes: &nr1,
                other_work: 20_000,
                original_events: 4,
                live_bytes: 32_768,
            });
            node_contracts.push(gnc("g1", "g1_surplus", "inst.g1.surplus"));
        }

        world_ref
            .resolve_active_rule_binding(
                GovernedRuleResolutionRequest {
                    anchor,
                    origin,
                    target,
                    covered_through,
                    transitions: &transitions,
                    limits: GovernedActivationLimits {
                        core_bytes: 65_536,
                        receipt_bytes: 16_384,
                        total_manifest_bytes: 262_144,
                        total_wasm_bytes: 2 << 20,
                        wire_bounds: wire_bounds(),
                        max_transitions: 4,
                    },
                    compile: target_is_wasm.then_some(GovernedCompileContracts {
                        host_limits: &limits,
                        host_usage: LogicalUsage {
                            calls: 32,
                            fuel: 128_000_000,
                            work: 4_000_000,
                            input_bytes: 524_288,
                            request_bytes: 33_554_432,
                            output_bytes: 262_144,
                            live_bytes: 524_288,
                            original_events: 24,
                        },
                        contracts: CompileContracts {
                            columns: &columns,
                            max_columns: 64,
                            required: &required,
                            settlements: &settlements,
                            ordered_writes: &ordered_writes,
                            settlement_limits: SettlementLimits {
                                terminals: 2,
                                scope_atoms: 2,
                                ordered_permissions: 1,
                                comparisons: 8,
                            },
                            resources: &resources,
                            persistent_live_bytes: 16_384,
                        },
                        node_contracts: &node_contracts,
                        node_limits: GovernedNodeLimits {
                            groups: columns.len(),
                            nodes: node_contracts.len(),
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

/// Power-allocation domain adapter for the 4-guest diamond DAG (`[supply, reserve, demand, cap]`
/// -> `[allocated, unused_available]`) plus optional Group 1 candidate chaining.
pub(in super::super) struct FourGuestPowerDomain<'a> {
    source_rows: Vec<[u64; 4]>,
    pub(in super::super) staged_g0_rows: Vec<(u64, u64)>,
    pub(in super::super) staged_g1_rows: Vec<u64>,
    pub(in super::super) seen_read_points: Vec<RuleHashV1>,
    pub(in super::super) freeze_calls: usize,
    pub(in super::super) stage_calls: usize,
    pub(in super::super) cancel_on_final_sink: Option<&'a AtomicBool>,
}

impl<'a> FourGuestPowerDomain<'a> {
    pub(in super::super) fn new(source_rows: Vec<[u64; 4]>) -> Self {
        Self {
            source_rows,
            staged_g0_rows: Vec::new(),
            staged_g1_rows: Vec::new(),
            seen_read_points: Vec::new(),
            freeze_calls: 0,
            stage_calls: 0,
            cancel_on_final_sink: None,
        }
    }
}

fn power_committed_event(world: &World, now: u64, tag: &str, value: u64) -> DomainEvent {
    DomainEvent::WorldRuleCommitted {
        action_id: 0,
        actor_id: "system.rule_plan".into(),
        request_id: format!("req-four-{tag}-{value}"),
        governance_epoch: world.governance_epoch_for_time(now),
        command: WorldRuleCommandV1::DepositOrganizationEstate {
            organization_id: "org-power-grid".into(),
            material: format!("power-{tag}"),
            amount: i64::try_from(value).unwrap(),
            held_in_trust: false,
        },
        world_binding: world.world_rule_binding(),
    }
}

impl<C: FnMut() -> bool> RuntimeRuleDomainPort<Pages, Pages, C> for FourGuestPowerDomain<'_> {
    fn candidate_overlay_digest(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<RuleHashV1, PagedActionError> {
        ctx.charge_work(
            2,
            ((self.staged_g0_rows.len() * 16) + (self.staged_g1_rows.len() * 8) + 16) as u64,
        )?;
        let mut h = Sha256::new();
        h.update(b"test.power.four_guest.overlay.v1");
        h.update((self.staged_g0_rows.len() as u64).to_be_bytes());
        for &(alloc, unused) in &self.staged_g0_rows {
            h.update(alloc.to_be_bytes());
            h.update(unused.to_be_bytes());
        }
        h.update((self.staged_g1_rows.len() as u64).to_be_bytes());
        for &surplus in &self.staged_g1_rows {
            h.update(surplus.to_be_bytes());
        }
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
        self.freeze_calls += 1;
        self.seen_read_points.push(binding.candidate_read_point);
        match source.id.as_str() {
            "power.four.src.g0" => {
                let mut cols: Vec<Vec<u64>> = (0..4)
                    .map(|_| Vec::with_capacity(self.source_rows.len()))
                    .collect();
                for row in &self.source_rows {
                    for (c, &v) in row.iter().enumerate() {
                        cols[c].push(v);
                    }
                }
                FrozenRows::try_new(self.source_rows.len(), cols, max_rows, max_columns)
            }
            "power.four.src.g1" => {
                let mut alloc_col = Vec::new();
                let mut unused_col = Vec::new();
                for &(alloc, unused) in &self.staged_g0_rows {
                    if alloc > 0 || unused > 0 {
                        alloc_col.push(alloc);
                        unused_col.push(unused);
                    }
                }
                FrozenRows::try_new(
                    alloc_col.len(),
                    vec![alloc_col, unused_col],
                    max_rows,
                    max_columns,
                )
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
        self.stage_calls += 1;
        match sink.id.as_str() {
            "power.four.sink.g0" => {
                let alloc_col = rows.column(0).ok_or(PortError::InvalidData)?;
                let unused_col = rows.column(1).ok_or(PortError::InvalidData)?;
                if alloc_col.len() != self.source_rows.len() || unused_col.len() != alloc_col.len()
                {
                    return Err(PortError::InvalidData);
                }
                let mut staged = Vec::with_capacity(alloc_col.len());
                for (idx, (&alloc, &unused)) in alloc_col.iter().zip(unused_col.iter()).enumerate()
                {
                    let expected_avail =
                        self.source_rows[idx][0].saturating_sub(self.source_rows[idx][1]);
                    if alloc.checked_add(unused) != Some(expected_avail) {
                        return Err(PortError::InvalidData);
                    }
                    if alloc > 0 || unused > 0 {
                        let encoded = alloc * 1000 + unused;
                        let ev = power_committed_event(
                            frame.base,
                            frame.clock.time(),
                            &format!("g0-r{idx}"),
                            encoded,
                        );
                        frame
                            .publish_system_rule_event(&ev, maximum)
                            .map_err(|_| PortError::Refused)?;
                    }
                    staged.push((alloc, unused));
                }
                self.staged_g0_rows = staged;
                Ok(())
            }
            "power.four.sink.g1" => {
                if let Some(flag) = self.cancel_on_final_sink {
                    flag.store(true, Ordering::Release);
                }
                let surplus_col = rows.column(0).ok_or(PortError::InvalidData)?;
                let mut staged = Vec::with_capacity(surplus_col.len());
                for (idx, &surplus) in surplus_col.iter().enumerate() {
                    if surplus > 0 {
                        let ev = power_committed_event(
                            frame.base,
                            frame.clock.time(),
                            &format!("g1-r{idx}"),
                            surplus,
                        );
                        frame
                            .publish_system_rule_event(&ev, maximum)
                            .map_err(|_| PortError::Refused)?;
                    }
                    staged.push(surplus);
                }
                self.staged_g1_rows = staged;
                Ok(())
            }
            _ => Err(PortError::InvalidData),
        }
    }
}
