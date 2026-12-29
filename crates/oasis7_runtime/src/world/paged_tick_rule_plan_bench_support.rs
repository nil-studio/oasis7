//! Shared paged-world, control-page, and identity helpers for full-tick
//! `RulePlan` benchmark fixtures (#9170).

use crate::world::{
    PagedActionWorld, World,
    activation_evidence::core::{Hash32, domain_hash},
    capability_authorization_command_stage::RawCommandWorker,
    paged_actions::commands::authorization::tick::rule_plan::RulePlanPrologueBudget,
    paid_rule_budget_scope::LaterBounds,
};
use oasis7_formal_protocol::{
    incremental_execution::{AuthorityBinding, ExecutionParent, RootSetV1, TransactionLimits},
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueIoBudget, ValueNodeReader, ValueNodeWriter, ValueTreeError},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_wasm_abi::{
    CanonicalCborWorkV1, ModuleArtifactIdentity,
    rule_plan::{RuleHashV1, RuleWireBoundsV1},
};
use oasis7_wasm_executor::bounded_worker::{
    BoundedWorkerObservationSnapshotV1, WorkerExecutableV1, WorkerLimitsV1,
};
use oasis7_wasm_orchestrator::LogicalUsage;
use oasis7_world_state::control_page_cbor::{ControlBudgetFloor, ControlPageContext};
use std::{
    collections::BTreeMap,
    fs::File,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

pub(super) const BENCH_MAX_OWNED: usize = 4 << 20;
pub(super) const BENCH_SIGNER_NODE: &str = "rule-plan-bench-signer";
pub(super) const BENCH_METERING_HASH: RuleHashV1 = [0x47; 32];
pub(super) const BENCH_GENESIS_ACTIVATION: RuleHashV1 = [0x17; 32];

type NodeStore = BTreeMap<[u8; 32], Arc<ReservedValue<Vec<u8>>>>;

#[derive(Clone)]
pub(super) struct BenchPages {
    pub(super) memory: MemoryBudget,
    nodes: Arc<Mutex<NodeStore>>,
    ephemeral: Arc<Mutex<NodeStore>>,
    ephemeral_mode: Arc<AtomicBool>,
    reads: Arc<AtomicUsize>,
}

impl BenchPages {
    /// Route subsequent per-tick `put_node` writes into the shared `ephemeral`
    /// overlay (visible to `owner`, `tx`, `source`, and `sink`) so `clear_ephemeral`
    /// reclaims 100% of unsealed per-tick `ReservedValue` nodes at tick end.
    pub(super) fn enable_ephemeral_overlay(&self) {
        self.ephemeral_mode.store(true, Ordering::Release);
    }

    pub(super) fn clear_ephemeral(&self) {
        self.ephemeral
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Promote sealed `StateNodeWriteV1` pages plus any provisional value pages
    /// written during the committed transaction into the durable `nodes` map.
    pub(super) fn promote_sealed_nodes(
        &self,
        new_nodes: &[oasis7_formal_protocol::incremental_state::StateNodeWriteV1],
    ) {
        let mut durable = self.nodes.lock().unwrap_or_else(|e| e.into_inner());
        let mut eph = self.ephemeral.lock().unwrap_or_else(|e| e.into_inner());
        for (id, bytes) in std::mem::take(&mut *eph) {
            durable.insert(id, bytes);
        }
        for page in new_nodes {
            let id = *blake3::hash(&page.bytes).as_bytes();
            if let std::collections::btree_map::Entry::Vacant(slot) = durable.entry(id) {
                let fee = self
                    .memory
                    .reserve(page.bytes.len(), MemoryClass::Ordinary)
                    .expect("bench page promotion memory budget");
                slot.insert(Arc::new(fee.retain(page.bytes.clone())));
            }
        }
    }

    /// Exact mark-and-sweep GC retaining only Merkle state and value pages
    /// reachable from `roots.state` (`#8604` checkpoint GC semantics).
    pub(super) fn gc_to_roots(&self, roots: &RootSetV1) {
        use oasis7_formal_protocol::{
            incremental_state::{StateNodeWriteV1, StatePageLinksV1},
            incremental_value::{ValuePageLinksV1, verified_value_links},
        };
        let mut durable = self.nodes.lock().unwrap_or_else(|e| e.into_inner());
        self.ephemeral
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        let mut reachable = std::collections::BTreeSet::<[u8; 32]>::new();
        let mut state_stack = Vec::<[u8; 32]>::new();
        let mut value_stack = Vec::<[u8; 32]>::new();

        for sroot in &roots.state {
            if sroot.leaf_count > 0 {
                let id = *blake3::Hash::from_hex(&sroot.node_root)
                    .expect("valid state root hex")
                    .as_bytes();
                state_stack.push(id);
            }
        }

        while let Some(id) = state_stack.pop() {
            if !reachable.insert(id) {
                continue;
            }
            let Some(bytes) = durable.get(&id) else {
                continue;
            };
            let node = StateNodeWriteV1 {
                digest: hex::encode(id),
                bytes: bytes.as_ref().to_vec(),
            };
            match node.verified_links().expect("valid state page links") {
                StatePageLinksV1::Branch { children, .. } => {
                    for child_hex in children.into_iter().flatten() {
                        let cid = *blake3::Hash::from_hex(&child_hex)
                            .expect("valid child hex")
                            .as_bytes();
                        state_stack.push(cid);
                    }
                }
                StatePageLinksV1::Value(entry) => {
                    value_stack.push(entry.value);
                }
            }
        }

        while let Some(vid) = value_stack.pop() {
            if !reachable.insert(vid) {
                continue;
            }
            let Some(bytes) = durable.get(&vid) else {
                continue;
            };
            match verified_value_links(&vid, bytes).expect("valid value page links") {
                ValuePageLinksV1::Root(r) => value_stack.push(r.id),
                ValuePageLinksV1::Index(children) => {
                    for c in children {
                        value_stack.push(c.id);
                    }
                }
                ValuePageLinksV1::Data { .. } => {}
            }
        }

        durable.retain(|id, _| reachable.contains(id));
    }
}

pub(super) struct BenchNode(Arc<ReservedValue<Vec<u8>>>);

impl AsRef<[u8]> for BenchNode {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl MerkleNodeReader for BenchPages {
    type Node = BenchNode;
    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        Some(&self.memory)
    }
    fn allocation_class(&self) -> Option<MemoryClass> {
        Some(MemoryClass::Ordinary)
    }
    fn read_node(&self, id: &str, max: usize) -> Result<Option<BenchNode>, String> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        let key = *blake3::Hash::from_hex(id)
            .map_err(|e| e.to_string())?
            .as_bytes();
        let found = self
            .ephemeral
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned()
            .or_else(|| {
                self.nodes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&key)
                    .cloned()
            });
        found
            .map(|n| {
                if n.len() > max {
                    Err("node bound".into())
                } else {
                    Ok(BenchNode(n))
                }
            })
            .transpose()
    }
}

impl ValueNodeReader for BenchPages {
    fn read_node(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        let value = self
            .ephemeral
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
            .or_else(|| {
                self.nodes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(id)
                    .cloned()
            })
            .ok_or(ValueTreeError::Invalid("missing bench page"))?;
        if value.len() > max || !value.uses_budget(memory) || class != MemoryClass::Ordinary {
            return Err(ValueTreeError::Invalid("bench page pool/class/bound"));
        }
        Ok(value)
    }
}

impl ValueNodeWriter for BenchPages {
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> Result<(), ValueTreeError> {
        debug_assert_eq!(id, *blake3::hash(&bytes).as_bytes());
        let target = if self.ephemeral_mode.load(Ordering::Acquire) {
            &self.ephemeral
        } else {
            &self.nodes
        };
        target
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, Arc::new(bytes));
        Ok(())
    }
}

pub(super) fn bench_pages(memory: &MemoryBudget) -> BenchPages {
    BenchPages {
        memory: memory.clone(),
        nodes: Arc::new(Mutex::new(BTreeMap::new())),
        ephemeral: Arc::new(Mutex::new(BTreeMap::new())),
        ephemeral_mode: Arc::new(AtomicBool::new(false)),
        reads: Arc::new(AtomicUsize::new(0)),
    }
}

pub(super) fn bench_no_stop() -> bool {
    false
}

pub(super) fn bench_quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100_000_000,
        read_bytes_remaining: 64 << 30,
        write_bytes_remaining: 64 << 30,
    }
}

pub(super) fn bench_cbor_work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 4_000_000_000,
        bytes_remaining: 64 << 30,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 8192,
    }
}

pub(super) fn bench_tx_limits() -> TransactionLimits {
    use oasis7_formal_protocol::incremental_execution::{
        EXECUTION_MAX_FACTS, EXECUTION_MAX_READS, EXECUTION_MAX_WRITES,
    };
    TransactionLimits {
        max_reads: EXECUTION_MAX_READS,
        max_writes: EXECUTION_MAX_WRITES,
        max_facts: EXECUTION_MAX_FACTS,
        max_pending_node_bytes: 64 << 20,
    }
}

pub(super) fn bench_parent(roots: RootSetV1) -> ExecutionParent {
    ExecutionParent {
        commit: [6; 32],
        roots,
        authority: AuthorityBinding {
            token: [7; 32],
            epoch: 1,
        },
    }
}

pub(super) fn bench_raw_worker<'a>(
    sealed_worker: &'a File,
    stop: &'a AtomicBool,
) -> RawCommandWorker<'a> {
    RawCommandWorker {
        executable: WorkerExecutableV1::SealedFd(sealed_worker),
        limits: WorkerLimitsV1 {
            address_space_bytes: 512 << 20,
            max_request_bytes: 4 << 20,
            max_output_bytes: 131_072,
            wall_time_ms: 15_000,
        },
        cancelled: stop,
        maximum_owned: BENCH_MAX_OWNED,
    }
}

pub(super) fn bootstrap_bench_owner(
    world: World,
    memory: &MemoryBudget,
) -> (PagedActionWorld<BenchPages>, BenchPages) {
    let p = bench_pages(memory);
    let mut roots = RootSetV1::empty("world".into(), [9; 32]).unwrap();
    roots.simulation_tick = world.state.time;
    let mut q = bench_quota();
    let mut ctx =
        ControlPageContext::new(memory, &mut q, bench_cbor_work(), 64_000_000, bench_no_stop)
            .unwrap();
    let owner = PagedActionWorld::bootstrap(
        Box::new(world),
        &roots,
        Arc::new(p.clone()),
        &mut p.clone(),
        &mut ctx,
    )
    .map_err(|(_, e)| e)
    .unwrap();
    let mut q2 = bench_quota();
    let mut ctx2 = ControlPageContext::new(
        memory,
        &mut q2,
        bench_cbor_work(),
        64_000_000,
        bench_no_stop,
    )
    .unwrap();
    let ready = owner
        .bootstrap_effects(&mut p.clone(), &mut ctx2)
        .map_err(|(_, e)| e)
        .unwrap();
    p.enable_ephemeral_overlay();
    (ready, p)
}

pub(super) fn bench_prologue_budget() -> RulePlanPrologueBudget {
    RulePlanPrologueBudget {
        floor: ControlBudgetFloor {
            visits: 4_000,
            work_bytes: 65_536,
            ordinary_bytes: 262_144,
            nodes: 64,
            read_bytes: 65_536,
            write_bytes: 65_536,
            operations: 64,
        },
        logical_limit: LogicalUsage {
            calls: 32_768,
            fuel: 128_000_000_000,
            work: 512_000_000,
            input_bytes: 512 << 20,
            request_bytes: 4 << 30,
            output_bytes: 512 << 20,
            live_bytes: 16 << 20,
            original_events: 16_384,
        },
        later_bounds: LaterBounds {
            fifo: LogicalUsage {
                calls: 4,
                work: 100_000,
                live_bytes: 32_768,
                original_events: 8,
                ..Default::default()
            },
            due: LogicalUsage {
                work: 50_000,
                ..Default::default()
            },
            commit_preparation: LogicalUsage {
                work: 50_000,
                ..Default::default()
            },
        },
        cbor_work: bench_cbor_work(),
    }
}

pub(super) fn wire_bounds() -> RuleWireBoundsV1 {
    RuleWireBoundsV1 {
        max_bytes: 65_536,
        max_items: 32_768,
    }
}

pub(super) fn paid_artifact_identity_hash(identity: &ModuleArtifactIdentity) -> Hash32 {
    let memory = MemoryBudget::new(2 << 20, 0).unwrap();
    let mut io = bench_quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, bench_cbor_work(), 200_000, bench_no_stop)
            .unwrap();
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

#[derive(Debug, Clone, serde::Serialize)]
pub(super) struct BenchEnvironmentJson {
    pub(super) os: String,
    pub(super) arch: String,
    pub(super) rustc_version: String,
    pub(super) profile: String,
    pub(super) cpu_logical_cores: u32,
    pub(super) worker_sha256: String,
    pub(super) artifact_digests: BTreeMap<String, String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub(super) struct BenchRssSampleJson {
    pub(super) parent_vm_rss_kib: u64,
    pub(super) parent_vm_hwm_kib: u64,
    pub(super) waited_child_max_rss_kib: u64,
    pub(super) cgroup_memory_peak_bytes: Option<u64>,
    pub(super) exact_tree_peak: bool,
}

pub(super) const STATE_PROGRESSION_FIXED_SNAPSHOT_SHADOW_TICK: &str = "fixed_snapshot_shadow_tick";
pub(super) const STATE_PROGRESSION_ADVANCING_COMMITTED_STATE: &str = "advancing_committed_state";

#[derive(Debug, Clone, serde::Serialize)]
pub(super) struct AdvancingProgress {
    pub(super) route: &'static str,
    pub(super) requested_ticks: u64,
    pub(super) first_height: u64,
    pub(super) last_height: u64,
    pub(super) first_tick: u64,
    pub(super) last_tick: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) prefix_roots: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) maintenance_operators: Option<Vec<String>>,
    pub(super) active_rows: Vec<u64>,
    pub(super) submit_ns: Vec<u64>,
    pub(super) gc_ns: Vec<u64>,
    pub(super) end_to_end_ns: Vec<u64>,
}

// Keep per-tick observations aligned with samples_ns. Snapshot after the
// timed work, outside the latency interval but inside the throughput window.
#[derive(Debug, Clone, serde::Serialize)]
pub(super) struct WorkerTick {
    #[cfg(all(feature = "wasmtime", target_os = "linux"))]
    #[serde(skip_serializing_if = "Option::is_none")]
    transport:
        Option<oasis7_wasm_executor::prepared_worker::benchmark::catalog::reference::Transport>,
    #[cfg(all(feature = "wasmtime", target_os = "linux"))]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    serial_stages: Vec<oasis7_wasm_executor::worker_bench::SerialStages>,
    #[cfg(all(
        feature = "wasmtime",
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    parallel_stages: Vec<oasis7_wasm_executor::worker_bench::ParallelStages>,
    calls: u64,
    spawns: u64,
    request_bytes: u64,
    response_bytes: u64,
    prepare_ns: u64,
    wait_and_verify_ns: u64,
}

pub(super) struct WorkerTrace {
    previous: BoundedWorkerObservationSnapshotV1,
    pub(super) ticks: Vec<WorkerTick>,
}

impl WorkerTrace {
    pub(super) fn new(count: u64) -> Self {
        // Discard startup and cold samples before observing steady ticks.
        #[cfg(all(feature = "wasmtime", target_os = "linux"))]
        let _ = oasis7_wasm_executor::prepared_worker::benchmark::catalog::reference::take();
        Self {
            previous: BoundedWorkerObservationSnapshotV1::default(),
            ticks: Vec::with_capacity(count as usize),
        }
    }

    pub(super) fn record(&mut self, snapshot: BoundedWorkerObservationSnapshotV1) {
        let d = snapshot.saturating_delta_since(&self.previous);
        self.previous = snapshot;
        self.ticks.push(WorkerTick {
            #[cfg(all(feature = "wasmtime", target_os = "linux"))]
            transport: oasis7_wasm_executor::prepared_worker::benchmark::catalog::reference::take(),
            #[cfg(all(feature = "wasmtime", target_os = "linux"))]
            serial_stages: oasis7_wasm_executor::worker_bench::take(),
            #[cfg(all(
                feature = "wasmtime",
                target_os = "linux",
                any(target_arch = "x86_64", target_arch = "aarch64")
            ))]
            parallel_stages: oasis7_wasm_executor::worker_bench::take_parallel(),
            calls: d.completed_calls,
            spawns: d.spawns_succeeded,
            request_bytes: d.request_wire_bytes,
            response_bytes: d.response_wire_bytes,
            prepare_ns: d.prepare_stage_ns,
            wait_and_verify_ns: d.wait_and_verify_stage_ns,
        });
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub(super) struct BenchScenarioJson {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) host_ticks: Vec<super::host::HostTick>,
    pub(super) worker_ticks: Vec<WorkerTick>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) wear_progress: Option<AdvancingProgress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) graph_progress: Option<AdvancingProgress>,
    pub(super) scenario_id: String,
    pub(super) workload_shape: String,
    pub(super) mode: String,
    pub(super) state_progression: String,
    pub(super) row_count: u64,
    pub(super) batch_rows: u64,
    pub(super) group_count: u32,
    pub(super) node_count: u32,
    pub(super) subscriber_fanout: u32,
    pub(super) cold_start_ns: u64,
    pub(super) steady_state_ticks: u64,
    pub(super) samples_ns: Vec<u64>,
    pub(super) total_wall_ns: u64,
    pub(super) pending_fifo_backlog_before: u64,
    pub(super) pending_fifo_backlog_after: u64,
    pub(super) worker_calls: u64,
    pub(super) worker_spawns: u64,
    pub(super) parallel_worker_spawns: u64,
    pub(super) request_wire_bytes: u64,
    pub(super) response_wire_bytes: u64,
    pub(super) fuel_used_total: u64,
    pub(super) state_root_after: String,
    pub(super) rss: BenchRssSampleJson,
    pub(super) rss_checkpoints_1000_kib: Vec<u64>,
}

pub(super) fn clone_worker<'a>(worker: &RawCommandWorker<'a>) -> RawCommandWorker<'a> {
    let executable = match &worker.executable {
        WorkerExecutableV1::FixturePath(p) => WorkerExecutableV1::FixturePath(p),
        WorkerExecutableV1::SealedFd(f) => WorkerExecutableV1::SealedFd(f),
        WorkerExecutableV1::NativeBoundSealedFd { file, descriptor } => {
            WorkerExecutableV1::NativeBoundSealedFd { file, descriptor }
        }
    };
    RawCommandWorker {
        executable,
        limits: WorkerLimitsV1 {
            address_space_bytes: worker.limits.address_space_bytes,
            max_request_bytes: worker.limits.max_request_bytes,
            max_output_bytes: worker.limits.max_output_bytes,
            wall_time_ms: worker.limits.wall_time_ms,
        },
        cancelled: worker.cancelled,
        maximum_owned: worker.maximum_owned,
    }
}

pub(super) fn copy_work(work: &CanonicalCborWorkV1) -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: work.visits_remaining,
        bytes_remaining: work.bytes_remaining,
        max_depth: work.max_depth,
        max_map_keys: work.max_map_keys,
        max_key_bytes: work.max_key_bytes,
    }
}

pub(super) fn write_bench_report_json(
    schema: &str,
    rustc_version: &str,
    worker_sha256: &str,
    artifact_digests: BTreeMap<String, String>,
    scenarios: &[BenchScenarioJson],
    out_path: &std::path::Path,
) -> Result<(), String> {
    let env = BenchEnvironmentJson {
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        rustc_version: rustc_version.into(),
        profile: if cfg!(debug_assertions) {
            "debug".into()
        } else {
            "release".into()
        },
        cpu_logical_cores: std::thread::available_parallelism()
            .map(|n| u32::try_from(n.get()).unwrap_or(1))
            .unwrap_or(1),
        worker_sha256: worker_sha256.into(),
        artifact_digests,
    };
    let env_json = serde_json::to_string(&env).map_err(|e| e.to_string())?;
    let mut text = String::new();
    text.push_str("{\n");
    text.push_str(&format!("  \"schema\": \"{schema}\",\n"));
    text.push_str(&format!("  \"environment\": {env_json},\n"));
    text.push_str("  \"scenarios\": [\n");
    for (idx, sc) in scenarios.iter().enumerate() {
        let line = serde_json::to_string(sc).map_err(|e| e.to_string())?;
        let comma = if idx + 1 == scenarios.len() { "" } else { "," };
        text.push_str(&format!("    {line}{comma}\n"));
    }
    text.push_str("  ]\n}\n");

    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| format!("create dir failed: {e}"))?;
    }
    std::fs::write(out_path, text)
        .map_err(|e| format!("write {} failed: {e}", out_path.display()))?;
    Ok(())
}
