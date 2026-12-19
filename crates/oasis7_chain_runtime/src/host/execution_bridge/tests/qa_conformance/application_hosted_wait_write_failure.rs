//! Actual App-private atomic-rename failure at the unique Wait cleanup persist.
use super::*;
pub(super) use application_hosted_write_failure_harness::HostedWriteFailureProof as FaultProof;
use application_hosted_write_failure_harness::{
    HostedSuccessWriteFailureProfile, finish_success_write_failure,
    start_success_write_failure_worker,
};
use std::path::{Path, PathBuf};

const PROFILE: HostedSuccessWriteFailureProfile = HostedSuccessWriteFailureProfile {
    prefix: "wait-cleanup",
    marker_kind: "cleanup",
    lineage_file: "hosted-wait-private-lineage.json",
    third_checkpoint_file: "wait-cleanup-after.json",
    artifact_log_key: "hosted_wait_fs_artifact",
    failure_log_key: "hosted_wait_actual_fs_failure",
    identity_log_key: "hosted_wait_fs_original_identity",
    include_wait_fields: true,
    canonical_label: "Wait Admit",
    check_original_economy_and_trace: false,
};

#[test]
fn real_tcp_hosted_wait_cleanup_write_failure_rolls_back_and_recovers() {
    application_harness::run_isolated_application_mode(
        false,
        false,
        false,
        true,
        false,
        false,
        "hosted-wait-write-failure",
    );
}

pub(super) fn verify(client: &RemoteWorldServiceClient) {
    // The ordinary listener drives the production pipeline; no direct persistence invocation.
    application_hosted_wait::verify(client);
}

pub(super) fn start(root: PathBuf) -> thread::JoinHandle<Result<FaultProof, String>> {
    start_success_write_failure_worker(root, None, &PROFILE)
}

pub(super) fn finish(
    fixture: &Fixture,
    root: &Path,
    output: &std::process::Output,
    worker: thread::JoinHandle<Result<FaultProof, String>>,
    model_count: usize,
) {
    let cleanup = cleanup_deadline::CleanupDeadline::start("wait_write_failure_finish");
    finish_success_write_failure(fixture, root, output, worker, model_count, &PROFILE, |op| {
        matches!(op, SchedulerOperationV1::AdmitContinuation { .. })
    });
    cleanup.complete();
}
