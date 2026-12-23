//! Complete runtime contracts without the full library test harness.
#![cfg(not(target_arch = "wasm32"))]

pub use oasis7_runtime::*;

#[path = "suites/pr_fast_runtime/mod.rs"]
mod tests;
