//! Real legacy world workload; consumes a verified fixed input bundle.
use crate::support::{Failure, Input, Result, validate};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_runtime::{
    Action, CausedBy, DomainEvent, Manifest, ModuleActivation, ModuleChangeSet, ProposalDecision,
    World, WorldEventBody, WorldRuntimeMemoryLimits,
};
use oasis7_wasm_executor::{WasmEngineKind, WasmExecutor, WasmExecutorConfig};
use serde::Serialize;

const MODULE: &str = "m1.rule.transfer";
const PUBLISHER: &str = "legacy-publisher";
const FUND: i64 = 1_000_000_000_000;
const BALANCE: i64 = 1_000_000;

impl From<oasis7_runtime::WorldError> for Failure {
    fn from(error: oasis7_runtime::WorldError) -> Self {
        format!("world operation: {error:?}").into()
    }
}
impl From<oasis7_wasm_executor::WasmExecutorInitError> for Failure {
    fn from(error: oasis7_wasm_executor::WasmExecutorInitError) -> Self {
        format!("WASM executor: {error:?}").into()
    }
}
fn require(ok: bool, reason: &str) -> Result<()> {
    if !ok {
        return Err(reason.into());
    }
    Ok(())
}

#[derive(Debug, Serialize)]
pub(crate) struct Report {
    pub compilation_policy: &'static str,
    pub completed_ticks: u64,
    pub bootstrap_tick: u64,
    pub bootstrap_events: usize,
    pub final_events: usize,
    pub bootstrap_consensus_records: u64,
    pub final_consensus_records: u64,
    pub transfers: u64,
    pub runtime_charges: u64,
    pub compute_fees: i64,
    pub electricity_fees: i64,
    pub module_input_bytes_sum: u64,
    pub module_output_bytes_sum: u64,
    pub events_per_tick_min: u64,
    pub events_per_tick_max: u64,
    pub events_per_tick_sum: u64,
    pub journal_events_evicted: u64,
}

pub(crate) struct Workload {
    pub world: World,
    sandbox: WasmExecutor,
    input: Input,
    bootstrap_tick: u64,
    bootstrap_events: usize,
    bootstrap_records: u64,
    bootstrap_publisher: [i64; 2],
    bootstrap_treasury: [i64; 2],
    completed: u64,
    charges: u64,
    fees: [i64; 2],
    module_bytes: [u64; 2],
    event_counts: [u64; 3],
}

fn register(world: &mut World, name: &str) {
    world.submit_action(Action::RegisterAgent {
        agent_id: name.into(),
        pos: GeoPos {
            x_cm: 0,
            y_cm: 0,
            z_cm: 0,
        },
    });
}

impl Workload {
    pub(crate) fn bootstrap(input: &Input, wasm: Vec<u8>) -> Result<Self> {
        validate(input, &wasm)?;
        let mut world = World::new().with_runtime_memory_limits(WorldRuntimeMemoryLimits {
            max_journal_events: input.max_journal_events,
            ..WorldRuntimeMemoryLimits::default()
        });
        let mut sandbox = WasmExecutor::new(WasmExecutorConfig {
            engine: WasmEngineKind::Wasmtime,
            max_fuel: 10_000_000,
            max_mem_bytes: 64 * 1024 * 1024,
            max_output_bytes: 4 * 1024 * 1024,
            max_call_ms: 2_000,
            max_cache_entries: 32,
            compiled_cache_dir: None,
        })?;
        // Keep cold compilation before the first bounded guest call. Whole-process
        // observation still includes preparation; the call deadline is unchanged.
        sandbox
            .prepare_module(&input.wasm_sha256, &wasm)
            .map_err(|error| Failure::from(format!("WASM preparation: {error:?}")))?;
        register(&mut world, PUBLISHER);
        world.step_with_modules(&mut sandbox)?;
        // Explicit finite legacy fixture setup, not a journaled funding grant.
        // No balance setter is used during the measured transfer sequence.
        for kind in [ResourceKind::Data, ResourceKind::Electricity] {
            world.set_agent_resource_balance(PUBLISHER, kind, FUND)?;
        }
        let treasury = [
            world.resource_balance(ResourceKind::Data),
            world.resource_balance(ResourceKind::Electricity),
        ];
        let deploy = world.submit_action(Action::DeployModuleArtifact {
            publisher_agent_id: PUBLISHER.into(),
            wasm_hash: input.wasm_sha256.clone(),
            wasm_bytes: wasm,
        });
        let start = world.journal().events.len();
        world.step_with_modules(&mut sandbox)?;
        require(
            world.journal().events[start..].iter().any(|e| {
                e.caused_by == Some(CausedBy::Action(deploy))
                    && matches!(
                        &e.body,
                        WorldEventBody::Domain(DomainEvent::ModuleArtifactDeployed {
                            publisher_agent_id,
                            wasm_hash,
                            ..
                        }) if publisher_agent_id == PUBLISHER && wasm_hash == &input.wasm_sha256
                    )
            }),
            "missing real publisher deployment",
        )?;
        let changes = ModuleChangeSet {
            register: vec![input.module.clone()],
            activate: vec![ModuleActivation {
                module_id: MODULE.into(),
                version: "0.1.0".into(),
            }],
            ..ModuleChangeSet::default()
        };
        let proposal = world.propose_manifest_update(
            Manifest {
                version: 2,
                content: serde_json::json!({"module_changes": changes}),
            },
            "alice",
        )?;
        world.shadow_proposal(proposal)?;
        world.approve_proposal(proposal, "bob", ProposalDecision::Approve)?;
        world.apply_proposal(proposal)?;
        // Rule learns A/B positions through real post-registration module calls.
        register(&mut world, "A");
        register(&mut world, "B");
        world.step_with_modules(&mut sandbox)?;
        for actor in ["A", "B"] {
            for kind in [ResourceKind::Data, ResourceKind::Electricity] {
                world.set_agent_resource_balance(actor, kind, BALANCE)?;
            }
        }
        require(
            world
                .state()
                .module_artifact_owners
                .get(&input.wasm_sha256)
                .is_some_and(|owner| owner == PUBLISHER),
            "publisher ownership missing",
        )?;
        let mut setup_fees = [0_i64; 2];
        for event in &world.journal().events[start..] {
            match &event.body {
                WorldEventBody::Domain(DomainEvent::ModuleArtifactDeployed {
                    fee_kind,
                    fee_amount,
                    ..
                }) => {
                    require(
                        *fee_kind == ResourceKind::Electricity && *fee_amount > 0,
                        "invalid deployment fee",
                    )?;
                    setup_fees[1] += fee_amount;
                }
                WorldEventBody::ModuleRuntimeCharged(fee) => {
                    require(
                        fee.payer_agent_id == PUBLISHER,
                        "bootstrap runtime payer mismatch",
                    )?;
                    setup_fees[0] += fee.compute_fee_amount;
                    setup_fees[1] += fee.electricity_fee_amount;
                }
                _ => {}
            }
        }
        for (i, kind) in [ResourceKind::Data, ResourceKind::Electricity]
            .into_iter()
            .enumerate()
        {
            require(
                world.agent_resource_balance(PUBLISHER, kind)? == FUND - setup_fees[i]
                    && world.resource_balance(kind) == treasury[i] + setup_fees[i],
                "bootstrap fee conservation mismatch",
            )?;
        }
        require(
            !world.journal().events.iter().any(|e| {
                matches!(
                    e.body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                        | WorldEventBody::ModuleCallFailed(_)
                )
            }),
            "bootstrap rejected action/module call",
        )?;
        let mut baseline = Self {
            bootstrap_tick: world.state().time,
            bootstrap_events: world.journal().events.len(),
            bootstrap_records: world.tick_consensus_record_count(),
            bootstrap_publisher: [0; 2],
            bootstrap_treasury: [0; 2],
            world,
            sandbox,
            input: input.clone(),
            completed: 0,
            charges: 0,
            fees: [0; 2],
            module_bytes: [0; 2],
            event_counts: [u64::MAX, 0, 0],
        };
        for (i, kind) in [ResourceKind::Data, ResourceKind::Electricity]
            .into_iter()
            .enumerate()
        {
            baseline.bootstrap_publisher[i] =
                baseline.world.agent_resource_balance(PUBLISHER, kind)?;
            baseline.bootstrap_treasury[i] = baseline.world.resource_balance(kind);
        }
        Ok(baseline)
    }

    pub(crate) fn tick(&mut self) -> Result<()> {
        require(
            self.completed < self.input.horizon,
            "horizon already complete",
        )?;
        let (from, to) = if self.completed.is_multiple_of(2) {
            ("A", "B")
        } else {
            ("B", "A")
        };
        let action = self.world.submit_action(Action::TransferResource {
            from_agent_id: from.into(),
            to_agent_id: to.into(),
            kind: ResourceKind::Electricity,
            amount: self.input.amount,
        });
        let start = self.world.journal().events.len();
        let previous_id = self.world.journal().events.last().map(|e| e.id);
        self.world.step_with_modules(&mut self.sandbox)?;
        require(
            self.world
                .runtime_backpressure_stats()
                .journal_events_evicted
                == 0,
            "history evicted",
        )?;
        let mut transfers = 0;
        let mut charges = 0;
        let mut last_id = previous_id;
        for event in &self.world.journal().events[start..] {
            require(
                last_id.is_none_or(|id| event.id == id + 1),
                "journal event ID gap",
            )?;
            last_id = Some(event.id);
            match &event.body {
                WorldEventBody::Domain(DomainEvent::ResourceTransferred {
                    from_agent_id,
                    to_agent_id,
                    kind,
                    amount,
                }) => {
                    require(
                        from_agent_id == from
                            && to_agent_id == to
                            && *kind == ResourceKind::Electricity
                            && *amount == self.input.amount
                            && event.caused_by == Some(CausedBy::Action(action)),
                        "transfer oracle mismatch",
                    )?;
                    transfers += 1;
                }
                WorldEventBody::ModuleRuntimeCharged(fee) => {
                    require(
                        fee.module_id == MODULE
                            && fee.trace_id == format!("action-{action}-{MODULE}")
                            && fee.payer_agent_id == PUBLISHER
                            && fee.compute_fee_kind == ResourceKind::Data
                            && fee.electricity_fee_kind == ResourceKind::Electricity
                            && fee.compute_fee_amount > 0
                            && fee.electricity_fee_amount > 0
                            && event.caused_by.is_none(),
                        "runtime payer/fee oracle mismatch",
                    )?;
                    // This fixed transfer rule emits one decision, no effects/state update.
                    // Compute independently from the fee event's measured byte counts.
                    let units = |n: u64| -> i64 { n.div_ceil(1024) as i64 };
                    require(
                        fee.effect_count == 0
                            && fee.emit_count == 1
                            && fee.compute_fee_amount
                                == units(fee.input_bytes) + units(fee.output_bytes) + 1
                            && fee.electricity_fee_amount == 2,
                        "runtime fee arithmetic mismatch",
                    )?;
                    self.fees[0] = self.fees[0]
                        .checked_add(fee.compute_fee_amount)
                        .ok_or("fee overflow")?;
                    self.fees[1] = self.fees[1]
                        .checked_add(fee.electricity_fee_amount)
                        .ok_or("fee overflow")?;
                    self.module_bytes[0] = self.module_bytes[0]
                        .checked_add(fee.input_bytes)
                        .ok_or("input byte count overflow")?;
                    self.module_bytes[1] = self.module_bytes[1]
                        .checked_add(fee.output_bytes)
                        .ok_or("output byte count overflow")?;
                    charges += 1;
                }
                WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                | WorldEventBody::ModuleCallFailed(_) => {
                    return Err("workload rejected action/module call".into());
                }
                _ => {}
            }
        }
        require(
            transfers == 1 && charges == 1,
            "missing/extra real transfer/runtime charge",
        )?;
        let count = u64::try_from(self.world.journal().events.len() - start)?;
        self.event_counts[0] = self.event_counts[0].min(count);
        self.event_counts[1] = self.event_counts[1].max(count);
        self.event_counts[2] = self.event_counts[2]
            .checked_add(count)
            .ok_or("event count overflow")?;
        self.completed += 1;
        self.charges += charges;
        self.check_balances()?;
        Ok(())
    }

    fn check_balances(&self) -> Result<()> {
        let delta = if self.completed % 2 == 1 {
            self.input.amount
        } else {
            0
        };
        require(
            self.world
                .agent_resource_balance("A", ResourceKind::Electricity)?
                == BALANCE - delta
                && self
                    .world
                    .agent_resource_balance("B", ResourceKind::Electricity)?
                    == BALANCE + delta,
            "actor transfer balances mismatch",
        )?;
        for (i, kind) in [ResourceKind::Data, ResourceKind::Electricity]
            .into_iter()
            .enumerate()
        {
            require(
                self.world.agent_resource_balance(PUBLISHER, kind)?
                    == self.bootstrap_publisher[i] - self.fees[i]
                    && self.world.resource_balance(kind)
                        == self.bootstrap_treasury[i] + self.fees[i],
                "publisher/treasury fee conservation mismatch",
            )?;
        }
        require(
            self.world.agent_resource_balance("A", ResourceKind::Data)? == BALANCE
                && self.world.agent_resource_balance("B", ResourceKind::Data)? == BALANCE,
            "unexpected actor compute debit",
        )?;
        require(
            self.world.state().time - self.bootstrap_tick == self.completed
                && self.world.tick_consensus_record_count() - self.bootstrap_records
                    == self.completed,
            "H/tick consensus record mismatch",
        )
    }

    pub(crate) fn report(&self) -> Result<Report> {
        require(self.completed == self.input.horizon, "incomplete workload")?;
        self.check_balances()?;
        let evicted = self
            .world
            .runtime_backpressure_stats()
            .journal_events_evicted;
        require(evicted == 0, "history evicted")?;
        Ok(Report {
            compilation_policy: "verified module precompiled before bootstrap guest calls; included in whole-process observation",
            completed_ticks: self.completed,
            bootstrap_tick: self.bootstrap_tick,
            bootstrap_events: self.bootstrap_events,
            final_events: self.world.journal().events.len(),
            bootstrap_consensus_records: self.bootstrap_records,
            final_consensus_records: self.world.tick_consensus_record_count(),
            transfers: self.completed,
            runtime_charges: self.charges,
            compute_fees: self.fees[0],
            electricity_fees: self.fees[1],
            journal_events_evicted: evicted,
            module_input_bytes_sum: self.module_bytes[0],
            module_output_bytes_sum: self.module_bytes[1],
            events_per_tick_min: self.event_counts[0],
            events_per_tick_max: self.event_counts[1],
            events_per_tick_sum: self.event_counts[2],
        })
    }
}
