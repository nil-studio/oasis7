#![cfg(all(not(target_arch = "wasm32"), feature = "test_tier_full"))]

pub(crate) use oasis7_provider_decision::provider_loopback_http;
pub(crate) use oasis7_runtime_agent_host::{hosted_service_probes, provider_loopback_adapter};
pub(crate) use oasis7_runtime_host::viewer;

#[path = "viewer_qa_conformance/qa_conformance_test_support.rs"]
mod qa_conformance;
