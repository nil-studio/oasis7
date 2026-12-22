//! Build-pinned, opt-in worker experiments for #10363. The CI build is the
//! trust boundary. No digest, path or native code is accepted from the guest,
//! transaction, response frame or runtime environment.
use super::*;
use crate::{ModuleLimits, worker_bench};
use std::{
    cell::Cell,
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process::Command,
    time::Instant,
};

#[path = "prepared_worker_catalog.rs"]
pub mod catalog;

const WASM: &str = "e1f0dca0c7e94ba9e4a0b605873eac07a2bffeeb31b666cffd3583e917c51b9c";
const MODULE: &str = "module.rule_plan.factory_wear_v1";
const DOMAIN: &[u8; 32] = b"oasis7.bench.factory.wear.v1.aot";
const FLAG: &str = "OASIS7_BENCH_WEAR_AOT";
const OUTPUT: u64 = 131_072;

thread_local! {
    static ACTIVE: Cell<bool> = const {Cell::new(false)};
}

pub(crate) fn configure() {
    catalog::configure();
    ACTIVE.set(std::env::var_os(FLAG).as_deref() == Some(std::ffi::OsStr::new("1")));
}

pub(crate) fn configure_child(command: &mut Command, request: &ModuleCallRequest, output_max: u64) {
    if catalog::dispatch(command, request, output_max) {
        return;
    }
    if ACTIVE.get() && request.module_id == MODULE {
        command.env(FLAG, "1");
    }
}

// These are the *effective* limits after admission, not the manifest maxima.
// The real call must independently match the resulting binding key.
fn fixture(bytes: Vec<u8>) -> ModuleCallRequest {
    ModuleCallRequest {
        module_id: MODULE.into(),
        trace_id: "prepare".into(),
        entrypoint: "call".into(),
        wasm_hash: WASM.into(),
        wasm_bytes: bytes.into(),
        input: vec![],
        limits: ModuleLimits {
            max_mem_bytes: 16 << 20,
            max_gas: 2_000_000,
            max_output_bytes: 32_768,
            ..ModuleLimits::default()
        },
    }
}

fn read_bounded(path: &Path, cap: usize) -> Result<Vec<u8>, &'static str> {
    let file = File::open(path).map_err(|_| "open")?;
    let metadata = file.metadata().map_err(|_| "metadata")?;
    if !metadata.is_file() || metadata.len() > cap as u64 {
        return Err("invalid size or type");
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(metadata.len() as usize)
        .map_err(|_| "allocation")?;
    file.take(cap as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "read")?;
    if bytes.len() as u64 != metadata.len() {
        return Err("changed length");
    }
    Ok(bytes)
}

/// Offline benchmark preparation only. CI invokes this with an address-space
/// limit and timeout. Print the pin computed over the original in-memory
/// image, never one inferred by re-reading a mutable file.
pub fn prepare_fixture(source: &Path, dest: &Path) -> Result<(), &'static str> {
    let r = fixture(read_bounded(source, MAX_WASM_BYTES)?);
    let started = Instant::now();
    let prepared = PreparedWorkerModuleV1::prepare(&r, OUTPUT, DOMAIN, || false)
        .map_err(|_| "fixture preparation")?;
    let prepare_ns = started.elapsed().as_nanos();
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o400)
        .open(dest)
        .map_err(|_| "create")?;
    file.write_all(&prepared.image).map_err(|_| "write")?;
    file.sync_all().map_err(|_| "sync")?;
    println!(
        "{} {} {}",
        sha256_hex(&prepared.image),
        prepared.image_bytes(),
        prepare_ns
    );
    Ok(())
}

// Only the build which consumed the trusted preparer's stdout can load its
// artifact. Check the bytes of the exact private allocation passed to Wasmtime.
fn pinned_image() -> Result<PreparedWorkerModuleV1, &'static str> {
    let pin = option_env!("OASIS7_BENCH_BUILD_PIN").ok_or("no build pin")?;
    let path = option_env!("OASIS7_BENCH_BUILD_IMAGE").ok_or("no build image")?;
    checked_image(Path::new(path), pin)
}

fn checked_image(path: &Path, pin: &str) -> Result<PreparedWorkerModuleV1, &'static str> {
    let image = read_bounded(path, MAX_IMAGE_BYTES)?.into_boxed_slice();
    if sha256_hex(&image) != pin {
        return Err("build pin mismatch");
    }
    let digest = Sha256::digest(&image).into();
    Ok(PreparedWorkerModuleV1 { image, digest })
}

pub(crate) fn load(
    r: &ModuleCallRequest,
    output_max: u64,
) -> Result<Option<WasmExecutor>, &'static str> {
    if !ACTIVE.get() {
        return catalog::load(r, output_max);
    }
    if r.module_id != MODULE || r.wasm_hash != WASM || output_max != OUTPUT {
        return Err("unmatched benchmark request");
    }
    let start = Instant::now();
    let executor = pinned_image()?
        .fresh_executor(r, output_max, DOMAIN, || false)
        .map_err(|_| "incompatible prepared module")?;
    worker_bench::interval(worker_bench::LOAD, start);
    Ok(Some(executor))
}

/// Exercise the exact loader before collecting the six matrices.
pub fn verify_fixture(source: &Path) -> Result<(), &'static str> {
    let r = fixture(read_bounded(source, MAX_WASM_BYTES)?);
    pinned_image()?
        .fresh_executor(&r, OUTPUT, DOMAIN, || false)
        .map_err(|_| "loader check")?;
    Ok(())
}
