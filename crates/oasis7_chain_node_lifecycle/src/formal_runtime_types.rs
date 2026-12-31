//! Shared formal runtime owner data records and dependency-inverted operation
//! hooks keeping `oasis7_chain_node_lifecycle` free of `oasis7_chain_runtime`.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormalRuntimeInstanceV1 {
    pub api_version: String,
    pub operation_id: String,
    pub request_digest: String,
    pub incarnation: String,
    pub config_digest: String,
    pub node_id: String,
    pub world_id: String,
    pub chain_id: String,
    pub authority_id: String,
    pub authority_epoch: u64,
    pub profile_version: u32,
    /// Diagnostic only. Control always uses the private socket and incarnation.
    pub process_id: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormalRuntimeOwnerSnapshotV1 {
    pub api_version: String,
    pub instance: FormalRuntimeInstanceV1,
    pub state: String,
    pub last_error: Option<String>,
}

pub fn bounded_reason(error: &str) -> String {
    error
        .chars()
        .filter(|character| !character.is_control())
        .take(1024)
        .collect()
}

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
#[allow(clippy::type_complexity)]
mod unix_hooks {
    use super::{FormalRuntimeInstanceV1, FormalRuntimeOwnerSnapshotV1};
    use oasis7_chain_live_services::formal_live_config::ValidatedFormalLiveConfigV1;
    use oasis7_chain_node_ops::formal_live_original_pending_producer::OriginalPendingPinV1;
    use oasis7_client_api::world_service::FormalReadAnchorRefV1;
    use oasis7_distfs::controlled_authority::formal::{
        EndpointSignerBindingV1, SignedNormalDurableSetTransitionV1,
        VerifiedDurableSetActivationV1, VerifiedFormalReadAnchorV1,
        business_index::{BusinessIndexNodeReader, BusinessIndexNodeWriteV1},
    };
    use oasis7_world_service::formal_read::FormalNormalDurableSetReadStepV1;
    use std::{
        cell::Cell,
        path::Path,
        sync::Arc,
        time::{Duration, Instant},
    };

    pub struct FormalLiveStartupAnchorV1 {
        pub anchor: VerifiedFormalReadAnchorV1,
        pub activation: Option<VerifiedDurableSetActivationV1>,
    }

    pub type BusinessReaderDyn = Arc<dyn BusinessIndexNodeReader + Send + Sync>;
    pub type RuntimeCliArgValidatorFn = fn(&[String]) -> Result<(), String>;
    pub type BusinessReaderForFn =
        fn(&ValidatedFormalLiveConfigV1) -> Result<BusinessReaderDyn, String>;
    pub type FromValidatedForRuntimeFn = fn(
        &ValidatedFormalLiveConfigV1,
        BusinessReaderDyn,
    ) -> Result<((), FormalLiveStartupAnchorV1), String>;
    pub type ReplayOperationAnchorFn = fn(
        &ValidatedFormalLiveConfigV1,
        &FormalReadAnchorRefV1,
        Instant,
    ) -> Result<VerifiedFormalReadAnchorV1, String>;
    pub type PersistDurableSetActivationMarkerFn = fn(
        &Path,
        &FormalNormalDurableSetReadStepV1,
        &VerifiedDurableSetActivationV1,
    ) -> Result<(), String>;
    pub type PrepareHandoffBusinessReaderFn = fn(
        &ValidatedFormalLiveConfigV1,
        Option<Vec<BusinessIndexNodeWriteV1>>,
        &VerifiedFormalReadAnchorV1,
    ) -> Result<BusinessReaderDyn, String>;
    pub type ColdReadOriginalRequestCountFn =
        fn(&Path, &FormalRuntimeInstanceV1, &str, &str, usize) -> Result<usize, String>;
    pub type FreezeOriginalPendingFn =
        fn(&Path, &FormalRuntimeInstanceV1, Duration) -> Result<OriginalPendingPinV1, String>;
    pub type RunOperationOwnerWorkerWithFixedTrustFn = fn(
        &Path,
        &str,
        &str,
        &str,
        Option<&str>,
        oasis7_task_read_api::formal::Decoder,
    ) -> Result<(), String>;
    pub type ObserveFormalStatusJsonFn =
        fn(Option<&Path>, Option<&Path>) -> Result<serde_json::Value, String>;
    pub type ObserveProtectedOwnerJsonFn = fn(&Path) -> Result<serde_json::Value, String>;
    pub type CurrentOperationOwnerFn = fn(&Path) -> Result<FormalRuntimeOwnerSnapshotV1, String>;
    pub type QueryOperationOwnerFn = fn(
        &Path,
        &str,
        &str,
        &str,
        Option<&str>,
    )
        -> Result<Option<FormalRuntimeOwnerSnapshotV1>, String>;
    pub type QueryOperationOwnerWithFixedTrustFn =
        fn(
            &Path,
            &str,
            &str,
            &str,
            Option<&str>,
            &str,
        ) -> Result<Option<FormalRuntimeOwnerSnapshotV1>, String>;
    pub type StopOperationOwnerFn = fn(
        &Path,
        &FormalRuntimeInstanceV1,
        Duration,
    ) -> Result<FormalRuntimeOwnerSnapshotV1, String>;
    pub type LaunchOperationOwnerFn =
        fn(&Path, &str, &str, &str, Duration) -> Result<FormalRuntimeOwnerSnapshotV1, String>;
    pub type LaunchOperationOwnerWithFixedTrustFn =
        fn(&Path, &str, &str, &str, &str, Duration) -> Result<FormalRuntimeOwnerSnapshotV1, String>;
    pub type ControlPrepareDurableSetTransitionFn =
        fn(
            &Path,
            &FormalRuntimeInstanceV1,
            &str,
            EndpointSignerBindingV1,
            Duration,
        ) -> Result<SignedNormalDurableSetTransitionV1, String>;

    #[derive(Clone, Copy)]
    pub struct FormalLiveOperationHooks {
        pub business_reader_for: BusinessReaderForFn,
        pub from_validated_for_runtime: FromValidatedForRuntimeFn,
        pub replay_operation_anchor_from_fixed_origin: ReplayOperationAnchorFn,
        pub persist_durable_set_activation_marker: PersistDurableSetActivationMarkerFn,
        pub prepare_handoff_business_reader: PrepareHandoffBusinessReaderFn,
        pub cold_read_original_request_count: ColdReadOriginalRequestCountFn,
        pub freeze_original_pending: FreezeOriginalPendingFn,
        pub run_operation_owner_worker_with_fixed_trust: RunOperationOwnerWorkerWithFixedTrustFn,
        pub observe_formal_status_json: ObserveFormalStatusJsonFn,
        pub observe_protected_owner_json: ObserveProtectedOwnerJsonFn,
        pub current_operation_owner: CurrentOperationOwnerFn,
        pub query_operation_owner: QueryOperationOwnerFn,
        pub query_operation_owner_with_fixed_trust: QueryOperationOwnerWithFixedTrustFn,
        pub stop_operation_owner: StopOperationOwnerFn,
        pub launch_operation_owner: LaunchOperationOwnerFn,
        pub launch_operation_owner_with_fixed_trust: LaunchOperationOwnerWithFixedTrustFn,
        pub control_prepare_durable_set_transition: ControlPrepareDurableSetTransitionFn,
    }

    fn unconfigured<T>() -> Result<T, String> {
        Err("formal live runtime operation hooks are not installed".into())
    }

    pub static DEFAULT_UNCONFIGURED_HOOKS: FormalLiveOperationHooks = FormalLiveOperationHooks {
        business_reader_for: |_| unconfigured(),
        from_validated_for_runtime: |_, _| unconfigured(),
        replay_operation_anchor_from_fixed_origin: |_, _, _| unconfigured(),
        persist_durable_set_activation_marker: |_, _, _| unconfigured(),
        prepare_handoff_business_reader: |_, _, _| unconfigured(),
        cold_read_original_request_count: |_, _, _, _, _| unconfigured(),
        freeze_original_pending: |_, _, _| unconfigured(),
        run_operation_owner_worker_with_fixed_trust: |_, _, _, _, _, _| unconfigured(),
        observe_formal_status_json: |_, _| unconfigured(),
        observe_protected_owner_json: |_| unconfigured(),
        current_operation_owner: |_| unconfigured(),
        query_operation_owner: |_, _, _, _, _| unconfigured(),
        query_operation_owner_with_fixed_trust: |_, _, _, _, _, _| unconfigured(),
        stop_operation_owner: |_, _, _| unconfigured(),
        launch_operation_owner: |_, _, _, _, _| unconfigured(),
        launch_operation_owner_with_fixed_trust: |_, _, _, _, _, _| unconfigured(),
        control_prepare_durable_set_transition: |_, _, _, _, _| unconfigured(),
    };

    fn parse_host_port(raw: &str, label: &str) -> Result<(String, u16), String> {
        let trimmed = raw.trim();
        let (host, port_text) = trimmed
            .rsplit_once(':')
            .ok_or_else(|| format!("{label} must be in <host:port> format"))?;
        if host.trim().is_empty() {
            return Err(format!("{label} host cannot be empty"));
        }
        let port = port_text
            .parse::<u16>()
            .map_err(|_| format!("{label} port must be an integer in 1..=65535"))?;
        if port == 0 {
            return Err(format!("{label} port must be in 1..=65535"));
        }
        Ok((host.trim().to_string(), port))
    }

    pub fn default_validate_runtime_cli_args(args: &[String]) -> Result<(), String> {
        let mut idx = 0;
        while idx < args.len() {
            let flag = args[idx].as_str();
            match flag {
                "--node-no-auto-attest-all" | "--reward-runtime-disable" => {
                    idx += 1;
                }
                "--node-id"
                | "--world-id"
                | "--node-role"
                | "--storage-profile"
                | "--config"
                | "--genesis-validator-registry"
                | "--runtime-root"
                | "--execution-world-dir"
                | "--execution-records-dir"
                | "--storage-root"
                | "--replication-root"
                | "--replication-network-peer" => {
                    let val = args
                        .get(idx + 1)
                        .filter(|v| !v.trim().is_empty())
                        .ok_or_else(|| format!("missing value for {flag}"))?;
                    let _ = val;
                    idx += 2;
                }
                "--status-bind" => {
                    let val = args.get(idx + 1).ok_or("missing value for --status-bind")?;
                    parse_host_port(val, "--status-bind")?;
                    idx += 2;
                }
                "--network-tier-manifest" => {
                    let val = args
                        .get(idx + 1)
                        .ok_or("missing value for --network-tier-manifest")?;
                    let path = Path::new(val);
                    let loaded =
                        oasis7_client_api::network_tier_manifest::LoadedNetworkTierManifest::load(
                            path,
                        )?;
                    loaded.validate_runtime_support()?;
                    let (bundle_path, expected_sha256) =
                        crate::network_tier_bundle::approved_runtime_sha256_for_network_tier_bundle(
                            path, &loaded,
                        )?;
                    let exe = std::env::current_exe().map_err(|err| {
                        format!("resolve current runtime executable path failed: {err}")
                    })?;
                    let actual_sha256 =
                        oasis7_chain_host_services::runtime_file_io::sha256_file_hex(&exe)
                            .map_err(|err| {
                                format!(
                                    "hash current runtime executable {} failed: {err}",
                                    exe.display()
                                )
                            })?;
                    if actual_sha256 != expected_sha256 {
                        return Err(format!(
                            "network tier runtime bundle hash mismatch: executable={} actual_sha256={} bundle_path={} expected_sha256={}",
                            exe.display(),
                            actual_sha256,
                            bundle_path.display(),
                            expected_sha256
                        ));
                    }
                    idx += 2;
                }
                _ => return Err(format!("unknown runtime option: {flag}")),
            }
        }
        Ok(())
    }

    thread_local! {
        static SCOPED_HOOKS: Cell<&'static FormalLiveOperationHooks> =
            const { Cell::new(&DEFAULT_UNCONFIGURED_HOOKS) };
        static SCOPED_ARG_VALIDATOR: Cell<RuntimeCliArgValidatorFn> =
            Cell::new(default_validate_runtime_cli_args);
    }

    pub fn operation_hooks() -> &'static FormalLiveOperationHooks {
        SCOPED_HOOKS.with(Cell::get)
    }

    pub fn validate_runtime_cli_args(args: &[String]) -> Result<(), String> {
        let validator = SCOPED_ARG_VALIDATOR.with(Cell::get);
        validator(args)
    }

    pub fn with_operation_hooks<R>(
        hooks: &'static FormalLiveOperationHooks,
        validator: RuntimeCliArgValidatorFn,
        f: impl FnOnce() -> R,
    ) -> R {
        struct Guard {
            prev_hooks: &'static FormalLiveOperationHooks,
            prev_validator: RuntimeCliArgValidatorFn,
        }
        impl Drop for Guard {
            fn drop(&mut self) {
                SCOPED_HOOKS.with(|c| c.set(self.prev_hooks));
                SCOPED_ARG_VALIDATOR.with(|c| c.set(self.prev_validator));
            }
        }
        let prev_hooks = SCOPED_HOOKS.with(|c| c.replace(hooks));
        let prev_validator = SCOPED_ARG_VALIDATOR.with(|c| c.replace(validator));
        let _guard = Guard {
            prev_hooks,
            prev_validator,
        };
        f()
    }

    pub fn with_runtime_arg_validator<R>(
        validator: RuntimeCliArgValidatorFn,
        f: impl FnOnce() -> R,
    ) -> R {
        struct Guard(RuntimeCliArgValidatorFn);
        impl Drop for Guard {
            fn drop(&mut self) {
                SCOPED_ARG_VALIDATOR.with(|c| c.set(self.0));
            }
        }
        let prev = SCOPED_ARG_VALIDATOR.with(|c| c.replace(validator));
        let _guard = Guard(prev);
        f()
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "node-libp2p", unix))]
pub use unix_hooks::{
    BusinessReaderDyn, DEFAULT_UNCONFIGURED_HOOKS, FormalLiveOperationHooks,
    FormalLiveStartupAnchorV1, RuntimeCliArgValidatorFn, default_validate_runtime_cli_args,
    operation_hooks, validate_runtime_cli_args, with_operation_hooks, with_runtime_arg_validator,
};
