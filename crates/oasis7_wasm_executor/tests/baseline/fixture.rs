// keep(dead_code): shared across example and bounded_worker integration test targets
#![allow(dead_code)]

use oasis7_wasm_abi::{module_raw_output::ModuleRawOutputSinkV1, *};
use oasis7_wasm_executor::bounded_worker::WorkerLimitsV1;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Debug)]
pub(crate) struct Pool {
    pub(crate) used: AtomicUsize,
    pub(crate) limit: usize,
}
impl Pool {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            used: AtomicUsize::new(0),
            limit,
        }
    }
}
#[derive(Debug)]
pub(crate) struct Charge<'a> {
    pub(crate) pool: &'a Pool,
    pub(crate) bytes: usize,
}
impl Drop for Charge<'_> {
    fn drop(&mut self) {
        self.pool.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}
// This fixture pool uses the same atomic admission for every simultaneous call;
// production supplies the actual invocation's MemoryBudget adapter instead.
pub(crate) struct Allocator<'a>(pub(crate) &'a Pool);
impl<'a> CanonicalCborAllocator for Allocator<'a> {
    type Charge = Charge<'a>;
    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        (&self.0).reserve(bytes)
    }
}
impl<'a> CanonicalCborAllocator for &'a Pool {
    type Charge = Charge<'a>;
    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        self.used
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                n.checked_add(bytes).filter(|n| *n <= self.limit)
            })
            .map_err(|_| CanonicalCborStreamError::ResourceLimited("worker test pool"))?;
        Ok(Charge { pool: self, bytes })
    }
}
#[derive(Default, Debug)]
pub(crate) struct Sink {
    pub(crate) bytes: Vec<u8>,
    pub(crate) calls: usize,
}
impl ModuleRawOutputSinkV1 for Sink {
    fn consume_output(&mut self, b: &[u8]) -> Result<(), ModuleCallFailure> {
        self.calls += 1;
        self.bytes.extend_from_slice(b);
        Ok(())
    }
}
pub(crate) fn request(loop_forever: bool) -> ModuleCallRequest {
    use sha2::{Digest, Sha256};
    let body = if loop_forever {
        "(loop $forever br $forever) i32.const 16 i32.const 1"
    } else {
        "i32.const 16 i32.const 1"
    };
    let wasm = wat::parse_str(format!(
        r#"(module (memory (export "memory") 1) (data (i32.const 16) "\a0") (func (export "alloc") (param i32) (result i32) i32.const 1024) (func (export "call") (param i32 i32) (result i32 i32) {body}))"#
    ))
    .unwrap();
    ModuleCallRequest {
        module_id: "worker-fixture".into(),
        wasm_hash: Sha256::digest(&wasm)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        trace_id: "actual-process".into(),
        entrypoint: "call".into(),
        input: vec![0xa0],
        wasm_bytes: Arc::from(wasm),
        limits: ModuleLimits {
            max_mem_bytes: 1 << 20,
            max_gas: u64::MAX,
            max_output_bytes: 4096,
            max_effects: 1,
            max_emits: 1,
            max_call_rate: 1,
        },
    }
}
pub(crate) fn limits(cap: u64) -> WorkerLimitsV1 {
    WorkerLimitsV1 {
        address_space_bytes: cap,
        max_request_bytes: 1 << 20,
        max_output_bytes: 4096,
        wall_time_ms: 10_000,
    }
}
