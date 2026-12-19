//! Actual App-private atomic-rename failure at the unique final Consume cleanup persist.
use super::*;
pub(super) use application_hosted_write_failure_harness::HostedWriteFailureProof as FaultProof;
use application_hosted_write_failure_harness::{
    HostedWriteFailureProfile, collect_canonical_results, start_write_failure_worker,
    verify_write_failure_restoration,
};
use std::path::{Path, PathBuf};

const PROFILE: HostedWriteFailureProfile = HostedWriteFailureProfile {
    pre_marker: Some((
        "hosted-final-budget-selected.json",
        application_hosted_final_budget::PRODUCER_BUDGET,
    )),
    prefix: "final-budget",
    lineage_file: "hosted-final-budget-private-lineage.json",
    third_checkpoint_file: "final-budget-after.json",
    dispatch_error: "unpublished final-budget checkpoint dispatched another operation",
    economy_error: "unpublished final-budget checkpoint changed economic state",
    artifact_log_key: "hosted_final_budget_fs_artifact",
    failure_log_key: "hosted_final_budget_actual_fs_failure",
    include_wait_fields: false,
    unpublished_must_be_file: false,
};

#[test]
fn real_tcp_hosted_final_budget_cleanup_write_failure_restores_runtime_and_sidecar() {
    application_harness::run_isolated_application_mode(
        false,
        false,
        false,
        true,
        false,
        false,
        "hosted-final-budget-write-failure",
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
    fixture
        .finish_http_workers()
        .expect("actual final-budget fault HTTP workers joined before assertions");
    let canonical = collect_canonical_results(fixture);
    println!(
        "hosted_final_budget_canonical_diagnostic={}",
        application_hosted_final_budget::canonical_diagnostic(canonical.iter())
    );
    println!(
        "hosted_final_budget_fault_boundaries before_persist={} rollback={}",
        root.join("final-budget-before-persist").exists(),
        root.join("final-budget-rollback").exists()
    );
    verify_write_failure_restoration(root, output, &canonical, proof, &PROFILE);
    application_hosted_final_budget_recovery::assert_original_terminal(fixture, root);
    println!("PRE2_FINAL_BUDGET_RUNTIME_AND_SIDECAR_OWNED_RETRY_PASSED runtime_ledgers=5");
}
