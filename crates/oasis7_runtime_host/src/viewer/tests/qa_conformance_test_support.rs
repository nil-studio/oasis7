//! Shared ViewerRuntimeLiveServer conformance test support and loopback WorldService harness.
#![cfg_attr(
    not(all(test, feature = "test_tier_full")),
    allow(dead_code, unused_imports)
)]

#[allow(unused_imports)]
pub(crate) use oasis7_runtime::{Action, WorldState};
pub(crate) use oasis7_world_service::client::{
    RemoteWorldServiceClient, WorldServiceClientConfig, WorldServicePort,
};
pub(crate) use oasis7_world_service::*;
pub(crate) use std::fs;
pub(crate) use std::io::{Read, Write};
pub(crate) use std::net::{TcpListener, TcpStream};
pub(crate) use std::path::{Path, PathBuf};
pub(crate) use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
pub(crate) use std::thread;
pub(crate) use std::time::{Duration, Instant};

static NEXT_TEMP_DIR_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub fn temp_dir(prefix: &str) -> PathBuf {
    let seq = NEXT_TEMP_DIR_ID.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "oasis7-rh-{prefix}-{}-{seq}-{nanos}",
        std::process::id()
    ))
}

pub fn publish_marker(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let seq = NEXT_TEMP_DIR_ID.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let stage = path.with_extension(format!("staging-{}-{seq}-{nanos}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&stage)?;
    let result = (|| {
        file.write_all(bytes)?;
        drop(file);
        fs::rename(&stage, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&stage);
    }
    result
}

pub fn private_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::write(path, bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn observe_admission_counts(root: &Path, label: &str) -> Result<serde_json::Value, String> {
    fs::write(
        root.join(format!("admission-observe-{label}")),
        b"actual parent counters",
    )
    .map_err(|e| e.to_string())?;
    let path = root.join(format!("admission-observed-{label}.json"));
    let deadline = Instant::now() + Duration::from_secs(1);
    while !path.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    let value = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    println!("fresh_admission_boundary label={label} actual_counts={value}");
    Ok(value)
}

#[path = "qa_conformance/application_completion.rs"]
pub mod application_completion;
#[path = "qa_conformance/application_fairness.rs"]
pub mod application_fairness;
#[path = "qa_conformance/application_fresh.rs"]
pub mod application_fresh;
#[path = "qa_conformance/application_hosted.rs"]
pub mod application_hosted;
#[path = "qa_conformance/application_memory_recovery.rs"]
pub mod application_memory_recovery;
#[path = "qa_conformance/application_stream_boundaries.rs"]
pub mod application_stream_boundaries;
#[path = "qa_conformance/application_stream_budget_diagnostics.rs"]
pub mod application_stream_budget_diagnostics;
#[path = "qa_conformance/checkpoint_service_cleanup.rs"]
pub mod checkpoint_service_cleanup;
#[path = "qa_conformance/cleanup_deadline.rs"]
pub mod cleanup_deadline;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "qa_conformance/application_admission_boundaries.rs"]
mod application_admission_boundaries;
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "qa_conformance/application_harness.rs"]
mod application_harness;
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "qa_conformance/application_metadata.rs"]
mod application_metadata;
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "qa_conformance/application_sandbox.rs"]
mod application_sandbox;
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "qa_conformance/application_world_coherence.rs"]
mod application_world_coherence;
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "qa_conformance/loopback_world_service.rs"]
mod loopback_world_service;
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "qa_conformance/loopback_world_service_ops.rs"]
mod loopback_world_service_ops;
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "qa_conformance/provider_metadata.rs"]
mod provider_metadata;

#[cfg(all(test, feature = "test_tier_full"))]
use application_harness::run_isolated_application;
#[cfg(all(test, feature = "test_tier_full"))]
use loopback_world_service::Fixture;
