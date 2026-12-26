//! Real Linux worker -> paid raw decoder -> the one existing command frame.
use super::tests::{Pages, bootstrap, limits, pages, parent, quota, work};
use super::*;
use crate::tests::capability_command_raw_publication_transaction_regressions::indexed_command_fixture_with_artifact;
use oasis7_wasm_abi::ModuleOutput;
use oasis7_wasm_executor::{
    WasmExecutor, WasmExecutorConfig,
    bounded_worker::{WorkerExecutableV1, WorkerLimitsV1},
};
use std::{
    fs::File,
    io::Read,
    os::fd::{AsRawFd, FromRawFd},
    sync::atomic::AtomicBool,
};
pub(in crate::world) struct InstalledWorker {
    pub(in crate::world) file: File,
    _fee: MemoryReservation,
}
pub(in crate::world) fn binary() -> (File, usize) {
    let path = std::env::var_os("OASIS7_WASM_WORKER_TEST_BIN")
        .expect("Linux Runtime raw-worker banks require OASIS7_WASM_WORKER_TEST_BIN");
    assert!(
        std::path::Path::new(&path).is_absolute(),
        "worker test path must be explicit and absolute"
    );
    let file = File::open(path).expect("open explicitly installed worker");
    let length = usize::try_from(file.metadata().unwrap().len()).unwrap();
    assert!(length > 0);
    (file, length)
}
pub(in crate::world) fn install(
    file: File,
    length: usize,
    memory: &MemoryBudget,
) -> InstalledWorker {
    let fee = memory
        .reserve(length.checked_add(4096).unwrap(), MemoryClass::Ordinary)
        .unwrap();
    let fd = unsafe {
        libc::memfd_create(
            c"oasis7-runtime-raw-worker".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    assert!(fd >= 0);
    let mut sealed = unsafe { File::from_raw_fd(fd) };
    assert_eq!(
        std::io::copy(&mut file.take(length as u64 + 1), &mut sealed).unwrap(),
        length as u64
    );
    assert_eq!(
        unsafe { libc::fcntl(sealed.as_raw_fd(), libc::F_ADD_SEALS, 15) },
        0
    );
    InstalledWorker {
        file: sealed,
        _fee: fee,
    }
}
fn artifact() -> Vec<u8> {
    let raw = serde_cbor::to_vec(&ModuleOutput {
        new_state: Some(vec![0x38]),
        effects: vec![],
        emits: vec![],
        tick_lifecycle: None,
        output_bytes: 0,
    })
    .unwrap();
    let escaped = raw.iter().map(|b| format!("\\{b:02x}")).collect::<String>();
    // Wasmtime's retained WAT support is exercised by the real old and worker
    // executors, avoiding a second test-only compiler or generated binary.
    format!(
        r#"(module (memory (export "memory") 1 1)
        (data (i32.const 16) "{escaped}")
        (func (export "alloc") (param i32) (result i32) i32.const 4096)
        (func (export "reduce") (param i32 i32) (result i32 i32)
            i32.const 16 i32.const {}))"#,
        raw.len()
    )
    .into_bytes()
}
fn owner(world: World, p: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, e)| e)
        .unwrap()
}
fn persist(
    p: &Pages,
    sealed: &oasis7_formal_protocol::incremental_execution::SealedExecutionTransitionV1,
) {
    for node in &sealed.transition().new_nodes {
        p.clone()
            .put_node(
                *blake3::hash(&node.bytes).as_bytes(),
                p.memory
                    .reserve(node.bytes.len(), MemoryClass::Ordinary)
                    .unwrap()
                    .retain(node.bytes.clone()),
            )
            .unwrap();
    }
}
#[test]
fn raw_command_real_linux_worker_matches_the_original_command_frame() {
    let (source, length) = binary();
    // 640MiB is the explicit invocation fixture envelope, plus exact native
    // installation bytes. This is not a claim of M1 512MiB/RSS compliance.
    let memory = MemoryBudget::new(
        (640usize << 20)
            .checked_add(length)
            .and_then(|n| n.checked_add(4096))
            .unwrap(),
        0,
    )
    .unwrap();
    let worker = install(source, length, &memory);
    let p = pages(&memory);
    let (world, grant, catalog, response) =
        indexed_command_fixture_with_artifact(4, 4, &artifact());
    let mut legacy = owner(world.clone(), &p);
    let mut raw = owner(world, &p);
    let address = std::ptr::from_ref(&*raw.state().world);
    // This positive parity oracle compares deterministic execution, not host
    // JIT/runner latency. The raw worker below retains its real wall deadline.
    let mut oracle = WasmExecutor::new_for_deterministic_replay(WasmExecutorConfig {
        max_fuel: 10_000_000,
        max_mem_bytes: 64 << 20,
        max_output_bytes: 4 << 20,
        ..WasmExecutorConfig::default()
    })
    .unwrap();
    let command_limits = PagedCommandLimits {
        maximum_grant_owned_bytes: 1 << 20,
        maximum_effect_original_bytes: 1 << 20,
    };
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let base = parent(legacy.roots().clone());
    let fence = base.fence().unwrap();
    let tick = base.roots.simulation_tick;
    let mut tx = ExecutionTransaction::begin(base, [8; 32], &p, &memory, limits()).unwrap();
    let prepared = legacy
        .prepare_trusted_command(
            &mut tx,
            &mut p.clone(),
            &mut ctx,
            PagedCommandRequest {
                grant: &grant,
                catalog: &catalog,
                response: &response,
                sandbox: &mut oracle,
                staged_context: None,
            },
            command_limits,
        )
        .unwrap();
    let expected_audit = prepared.audit().clone();
    let guard = tx.guard();
    let sealed = tx.seal_with_binding(&guard, &fence, tick).unwrap();
    persist(&p, &sealed);
    prepared
        .qualify(
            sealed.binding(),
            &sealed.transition().record.after,
            &mut ctx,
        )
        .unwrap()
        .install();
    drop(sealed);
    drop(guard);
    drop(ctx);

    let base = parent(raw.roots().clone());
    let fence = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [9; 32], &p, &memory, limits()).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let stop = AtomicBool::new(false);
    let prepared = raw
        .prepare_trusted_command_raw(
            &mut tx,
            &mut p.clone(),
            &mut ctx,
            PagedRawCommandRequest {
                grant: &grant,
                catalog: &catalog,
                response: &response,
                staged_context: None,
                executable: WorkerExecutableV1::SealedFd(&worker.file),
                worker_limits: WorkerLimitsV1 {
                    address_space_bytes: 512 << 20,
                    max_request_bytes: 4 << 20,
                    max_output_bytes: 1 << 20,
                    wall_time_ms: 10_000,
                },
                cancelled: &stop,
                maximum_output_owned_bytes: 4 << 20,
            },
            command_limits,
        )
        .unwrap();
    assert_eq!(prepared.audit(), &expected_audit);
    let guard = tx.guard();
    let sealed = tx.seal_with_binding(&guard, &fence, tick).unwrap();
    persist(&p, &sealed);
    prepared
        .qualify(
            sealed.binding(),
            &sealed.transition().record.after,
            &mut ctx,
        )
        .unwrap()
        .install();
    assert_eq!(std::ptr::from_ref(&*raw.state().world), address);
    let a = raw.snapshot(&mut ctx, 16 << 20).unwrap();
    let b = legacy.snapshot(&mut ctx, 16 << 20).unwrap();
    assert_eq!(&*a, &*b);
    drop(a);
    drop(b);
    drop(sealed);
    drop(guard);
    drop(ctx);
    drop(raw);
    drop(legacy);
    drop(p);
    drop(worker);
    assert_eq!(memory.used(), 0);
}
