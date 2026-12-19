//! Actual App-private atomic-rename failure at the unique Resume handoff persist.
use super::*;
pub(super) use application_hosted_write_failure_harness::HostedWriteFailureProof as FaultProof;
use application_hosted_write_failure_harness::{
    HostedSuccessWriteFailureProfile, finish_success_write_failure,
    start_success_write_failure_worker,
};
use std::path::{Path, PathBuf};

const PROFILE: HostedSuccessWriteFailureProfile = HostedSuccessWriteFailureProfile {
    prefix: "resume-handoff",
    marker_kind: "handoff",
    lineage_file: "hosted-wait-private-lineage.json",
    third_checkpoint_file: "resume-handoff-after.json",
    artifact_log_key: "hosted_resume_fs_artifact",
    failure_log_key: "hosted_resume_actual_fs_failure",
    identity_log_key: "hosted_resume_fs_original_identity",
    include_wait_fields: false,
    canonical_label: "Resume",
    check_original_economy_and_trace: true,
};

#[test]
fn real_tcp_hosted_resume_handoff_write_failure_rolls_back_and_recovers() {
    application_harness::run_isolated_application_mode(
        false,
        false,
        false,
        true,
        false,
        false,
        "hosted-resume-write-failure",
    );
}

pub(super) fn verify(client: &RemoteWorldServiceClient) {
    // The ordinary listener drives the production pipeline; no direct persistence invocation.
    application_hosted_wait::verify(client);
}

pub(super) fn start(
    root: PathBuf,
    fixture: &Fixture,
) -> thread::JoinHandle<Result<FaultProof, String>> {
    start_success_write_failure_worker(root, Some(fixture), &PROFILE)
}

pub(super) fn finish(
    fixture: &Fixture,
    root: &Path,
    output: &std::process::Output,
    worker: thread::JoinHandle<Result<FaultProof, String>>,
    model_count: usize,
) {
    finish_success_write_failure(fixture, root, output, worker, model_count, &PROFILE, |op| {
        matches!(op, SchedulerOperationV1::ResumeWake { .. })
    });
}
