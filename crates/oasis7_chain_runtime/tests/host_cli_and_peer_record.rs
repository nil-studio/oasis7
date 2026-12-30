#![cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]

pub(crate) use oasis7_chain_runtime::__host_test_support::*;

#[cfg(unix)]
pub(crate) fn run_cli(raw_args: Vec<String>) -> Result<(), String> {
    run_cli_with_reads(raw_args, oasis7_client_gateway::task_read::DECODERS)
}

#[cfg(unix)]
pub(crate) fn run_chain_runtime(options: CliOptions) -> Result<(), String> {
    run_configured(options, oasis7_client_gateway::task_read::DECODERS)
}

pub(crate) mod submit_api_test_support {
    pub(crate) fn assert_non_empty_debug_err<T, E: std::fmt::Debug>(
        result: &std::result::Result<T, E>,
        context: impl std::fmt::Display,
    ) {
        match result {
            Ok(_) => panic!("expected {context} to fail"),
            Err(err) => {
                let rendered = format!("{err:?}");
                assert!(
                    !rendered.trim().is_empty(),
                    "expected non-empty error for {context}"
                );
            }
        }
    }
}

#[path = "host_cli_and_peer_record/identity_receipt_tests.rs"]
mod identity_receipt_tests;
#[path = "host_cli_and_peer_record/node_points_runtime_closure.rs"]
mod node_points_runtime_closure;
#[path = "host_cli_and_peer_record/peer_record_publication_tests.rs"]
mod peer_record_publication_tests;
#[path = "host_cli_and_peer_record/peer_record_receiver_tests.rs"]
mod peer_record_receiver_tests;
#[path = "host_cli_and_peer_record/peer_record_transition_tests.rs"]
mod peer_record_transition_tests;
#[path = "host_cli_and_peer_record/rebuild_status_tests.rs"]
mod rebuild_status_tests;
#[cfg(unix)]
#[path = "host_cli_and_peer_record/receiver_upgrade_process_tests.rs"]
mod receiver_upgrade_process_tests;
#[path = "host_cli_and_peer_record/oasis7_chain_runtime_tests.rs"]
mod tests;
