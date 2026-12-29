//! Actual App-private atomic-rename failure at the unique Resume rejection cleanup persist.
use super::*;
pub(super) use application_hosted_write_failure_harness::HostedWriteFailureProof as FaultProof;
use application_hosted_write_failure_harness::{
    HostedWriteFailureProfile, collect_canonical_results, start_write_failure_worker,
    verify_write_failure_restoration,
};
use std::path::{Path, PathBuf};

const PROFILE: HostedWriteFailureProfile = HostedWriteFailureProfile {
    pre_marker: None,
    prefix: "resume-rejection",
    lineage_file: "hosted-wait-private-lineage.json",
    third_checkpoint_file: "resume-rejection-after.json",
    dispatch_error: "unpublished Resume checkpoint dispatched new work",
    economy_error: "unpublished Resume checkpoint changed economy",
    artifact_log_key: "hosted_resume_fs_artifact",
    failure_log_key: "hosted_wait_actual_fs_failure",
    include_wait_fields: false,
    unpublished_must_be_file: true,
};

#[test]
fn real_tcp_hosted_rejected_resume_rejection_cleanup_write_failure_restores_runtime_and_sidecar() {
    application_harness::run_isolated_application_mode(
        false,
        false,
        false,
        true,
        false,
        false,
        "resume-rejection-write-failure",
    );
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
    let proof = worker.join().expect("actual fault worker must join");
    let canonical = collect_canonical_results(fixture);
    verify_write_failure_restoration(root, output, &canonical, proof, &PROFILE);
    application_hosted_resume_rejection_recovery::assert_original_terminal(fixture, root);
    println!("PRE2_REJECTED_RESUME_RUNTIME_AND_SIDECAR_OWNED_RETRY_PASSED runtime_ledgers=5");
}
