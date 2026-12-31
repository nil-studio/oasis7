//! Local Unix node lifecycle management, formal observer supervision, runtime
//! compatibility probes, and operating-domain lifecycle orchestration.

pub mod formal_runtime_types;
#[cfg(not(target_arch = "wasm32"))]
pub mod network_tier_bundle;

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_execution_bridge::{controlled_live_config, execution_bridge};
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[allow(unused_imports)]
pub(crate) use oasis7_chain_host_services::controlled_execution_policy;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test, unix))]
pub(crate) use oasis7_chain_live_services::governance_registry;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_live_services::{formal_live_config, runtime_authority};
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_chain_node_ops::node_keypair_config;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_executable_image as executable_image;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) use oasis7_task_read_api as task_read;

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
pub(crate) mod cli {
    #[allow(unused_imports)]
    pub(crate) use crate::network_tier_bundle::approved_runtime_sha256_for_network_tier_bundle;
}

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
pub(crate) mod formal_live_runtime {
    pub(crate) use crate::formal_runtime_types::{
        BusinessReaderDyn, FormalRuntimeInstanceV1, FormalRuntimeOwnerSnapshotV1, bounded_reason,
        operation_hooks,
    };
    use oasis7_chain_live_services::formal_live_config::ValidatedFormalLiveConfigV1;
    use oasis7_chain_node_ops::formal_live_original_pending_producer::OriginalPendingPinV1;
    use oasis7_distfs::controlled_authority::formal::{
        EndpointSignerBindingV1, SignedNormalDurableSetTransitionV1,
    };
    use std::{path::Path, time::Duration};

    pub(crate) fn business_reader_for(
        validated: &ValidatedFormalLiveConfigV1,
    ) -> Result<BusinessReaderDyn, String> {
        (operation_hooks().business_reader_for)(validated)
    }

    pub(crate) fn current_operation_owner(
        config_path: &Path,
    ) -> Result<FormalRuntimeOwnerSnapshotV1, String> {
        (operation_hooks().current_operation_owner)(config_path)
    }

    pub(crate) fn query_operation_owner(
        config_path: &Path,
        operation_id: &str,
        request_digest: &str,
        expected_config_digest: &str,
        expected_incarnation: Option<&str>,
    ) -> Result<Option<FormalRuntimeOwnerSnapshotV1>, String> {
        (operation_hooks().query_operation_owner)(
            config_path,
            operation_id,
            request_digest,
            expected_config_digest,
            expected_incarnation,
        )
    }

    pub(crate) fn query_operation_owner_with_fixed_trust(
        config: &Path,
        operation: &str,
        request: &str,
        config_digest: &str,
        incarnation: Option<&str>,
        expected_trust: &str,
    ) -> Result<Option<FormalRuntimeOwnerSnapshotV1>, String> {
        (operation_hooks().query_operation_owner_with_fixed_trust)(
            config,
            operation,
            request,
            config_digest,
            incarnation,
            expected_trust,
        )
    }

    pub(crate) fn stop_operation_owner(
        config_path: &Path,
        instance: &FormalRuntimeInstanceV1,
        timeout: Duration,
    ) -> Result<FormalRuntimeOwnerSnapshotV1, String> {
        (operation_hooks().stop_operation_owner)(config_path, instance, timeout)
    }

    pub(crate) fn launch_operation_owner(
        config_path: &Path,
        operation_id: &str,
        request_digest: &str,
        expected_config_digest: &str,
        timeout: Duration,
    ) -> Result<FormalRuntimeOwnerSnapshotV1, String> {
        (operation_hooks().launch_operation_owner)(
            config_path,
            operation_id,
            request_digest,
            expected_config_digest,
            timeout,
        )
    }

    pub(crate) fn launch_operation_owner_with_fixed_trust(
        config: &Path,
        operation: &str,
        request: &str,
        config_digest: &str,
        expected_trust: &str,
        timeout: Duration,
    ) -> Result<FormalRuntimeOwnerSnapshotV1, String> {
        (operation_hooks().launch_operation_owner_with_fixed_trust)(
            config,
            operation,
            request,
            config_digest,
            expected_trust,
            timeout,
        )
    }

    pub(crate) fn run_operation_owner_worker_with_fixed_trust(
        config: &Path,
        operation: &str,
        request: &str,
        config_digest: &str,
        expected_trust: Option<&str>,
        decode_task: oasis7_task_read_api::formal::Decoder,
    ) -> Result<(), String> {
        (operation_hooks().run_operation_owner_worker_with_fixed_trust)(
            config,
            operation,
            request,
            config_digest,
            expected_trust,
            decode_task,
        )
    }

    pub(crate) fn control_prepare_durable_set_transition(
        config_path: &Path,
        instance: &FormalRuntimeInstanceV1,
        operation_id: &str,
        replica: EndpointSignerBindingV1,
        timeout: Duration,
    ) -> Result<SignedNormalDurableSetTransitionV1, String> {
        (operation_hooks().control_prepare_durable_set_transition)(
            config_path,
            instance,
            operation_id,
            replica,
            timeout,
        )
    }

    pub(crate) fn freeze_original_pending(
        config_path: &Path,
        instance: &FormalRuntimeInstanceV1,
        timeout: Duration,
    ) -> Result<OriginalPendingPinV1, String> {
        (operation_hooks().freeze_original_pending)(config_path, instance, timeout)
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
pub(crate) mod formal_live_history {
    use crate::formal_runtime_types::{
        BusinessReaderDyn, FormalLiveStartupAnchorV1, operation_hooks,
    };
    use oasis7_chain_live_services::formal_live_config::ValidatedFormalLiveConfigV1;
    use oasis7_client_api::world_service::FormalReadAnchorRefV1;
    use oasis7_distfs::controlled_authority::formal::{
        VerifiedDurableSetActivationV1, VerifiedFormalReadAnchorV1,
    };
    use oasis7_world_service::formal_read::FormalNormalDurableSetReadStepV1;
    use std::{path::Path, time::Instant};

    pub(crate) fn from_validated_for_runtime(
        validated: &ValidatedFormalLiveConfigV1,
        business_reader: BusinessReaderDyn,
    ) -> Result<((), FormalLiveStartupAnchorV1), String> {
        (operation_hooks().from_validated_for_runtime)(validated, business_reader)
    }

    pub(crate) fn replay_operation_anchor_from_fixed_origin(
        validated: &ValidatedFormalLiveConfigV1,
        requested: &FormalReadAnchorRefV1,
        deadline: Instant,
    ) -> Result<VerifiedFormalReadAnchorV1, String> {
        (operation_hooks().replay_operation_anchor_from_fixed_origin)(
            validated, requested, deadline,
        )
    }

    pub(crate) fn persist_durable_set_activation_marker(
        writer_directory: &Path,
        step: &FormalNormalDurableSetReadStepV1,
        activation: &VerifiedDurableSetActivationV1,
    ) -> Result<(), String> {
        (operation_hooks().persist_durable_set_activation_marker)(
            writer_directory,
            step,
            activation,
        )
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/node_lifecycle.rs"]
pub mod node_lifecycle;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p"))]
#[path = "host/node_operations.rs"]
pub mod node_operations;

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/test_support/formal_read_fixtures.rs"]
pub(crate) mod formal_read_fixtures;
#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", test))]
#[path = "host/test_support/submit_api_test_support.rs"]
pub(crate) mod submit_api_test_support;
