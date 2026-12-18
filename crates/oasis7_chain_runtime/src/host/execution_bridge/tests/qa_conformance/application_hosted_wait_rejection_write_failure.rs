//! Actual App-private atomic-rename failure at the unique Wait cleanup persist.
use super::*;
pub(super) use application_hosted_write_failure_harness::HostedWriteFailureProof as FaultProof;
use application_hosted_write_failure_harness::{
    HostedWriteFailureProfile, collect_canonical_results, start_write_failure_worker,
    verify_write_failure_restoration,
};
use std::path::{Path, PathBuf};

const PROFILE: HostedWriteFailureProfile = HostedWriteFailureProfile {
    pre_marker: None,
    prefix: "wait-rejection",
    lineage_file: "hosted-wait-private-lineage.json",
    third_checkpoint_file: "wait-rejection-publication-original.json",
    dispatch_error: "unpublished rejected Wait dispatched new work",
    economy_error: "unpublished rejected Wait changed economy",
    artifact_log_key: "hosted_wait_fs_artifact",
    failure_log_key: "hosted_wait_actual_fs_failure",
    include_wait_fields: true,
    unpublished_must_be_file: true,
};

#[test]
fn real_tcp_hosted_rejected_wait_cleanup_write_failure_restores_runtime_and_sidecar() {
    application_harness::run_isolated_application_mode(
        false,
        false,
        false,
        true,
        false,
        false,
        "wait-rejection-write-failure",
    );
}

pub(super) fn verify(client: &RemoteWorldServiceClient) {
    // The ordinary listener drives the production pipeline; no direct persistence invocation.
    application_hosted_wait_rejection::verify(client);
}

pub(super) fn start(
    root: PathBuf,
    fixture: &Fixture,
) -> thread::JoinHandle<Result<FaultProof, String>> {
    start_write_failure_worker(root, fixture, &PROFILE)
}

pub(super) fn finish(
    fixture: &Fixture,
    root: &Path,
    output: &std::process::Output,
    worker: thread::JoinHandle<Result<FaultProof, String>>,
) {
    let cleanup = cleanup_deadline::CleanupDeadline::start("wait_rejection_write_failure_finish");
    application_hosted_wait_rejection::secure_artifact(fixture, root, output, "fs");
    let proof = worker.join().expect("actual fault worker must join");
    let canonical = collect_canonical_results(fixture);
    verify_write_failure_restoration(root, output, &canonical, proof, &PROFILE);
    application_hosted_wait_rejection_recovery::assert_original_terminal(fixture, root);
    println!("PRE2_REJECTED_WAIT_RUNTIME_AND_SIDECAR_OWNED_RETRY_PASSED runtime_ledgers=5");
    cleanup.complete();
}
