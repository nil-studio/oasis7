//! Host-level Formal live runtime operation hooks and CLI entrypoints for
//! `oasis7_chain_node_lifecycle::node_operations`.
#![allow(clippy::type_complexity)]

#[cfg(unix)]
use oasis7_chain_node_lifecycle::formal_runtime_types::{
    BusinessReaderDyn, FormalLiveOperationHooks, FormalLiveStartupAnchorV1, FormalRuntimeInstanceV1,
};

#[cfg(unix)]
fn validate_runtime_cli_args(args: &[String]) -> Result<(), String> {
    crate::cli::parse_options(args.iter().map(String::as_str)).map(|_| ())
}

#[cfg(unix)]
fn hook_business_reader_for(
    validated: &crate::formal_live_config::ValidatedFormalLiveConfigV1,
) -> Result<BusinessReaderDyn, String> {
    let reader = crate::formal_live_runtime::business_reader_for(validated)?;
    Ok(reader)
}

#[cfg(unix)]
fn hook_from_validated_for_runtime(
    validated: &crate::formal_live_config::ValidatedFormalLiveConfigV1,
    business_reader: BusinessReaderDyn,
) -> Result<((), FormalLiveStartupAnchorV1), String> {
    let (_, startup) =
        crate::formal_live_history::from_validated_for_runtime(validated, business_reader)?;
    Ok((
        (),
        FormalLiveStartupAnchorV1 {
            anchor: startup.anchor,
            activation: startup.activation,
        },
    ))
}

#[cfg(unix)]
fn hook_prepare_handoff_business_reader(
    validated: &crate::formal_live_config::ValidatedFormalLiveConfigV1,
    seeded_writes: Option<
        Vec<oasis7_distfs::controlled_authority::formal::business_index::BusinessIndexNodeWriteV1>,
    >,
    read_anchor: &oasis7_distfs::controlled_authority::formal::VerifiedFormalReadAnchorV1,
) -> Result<BusinessReaderDyn, String> {
    let business_reader = crate::formal_live_runtime::business_reader_for(validated)?;
    if let Some(writes) = seeded_writes {
        business_reader.seed_verified_writes(writes)?;
    }
    let history = crate::formal_live_history::from_validated(validated, business_reader.clone())?;
    history
        .prewarm_qualified_business_history(read_anchor, business_reader.as_ref())
        .map_err(|error| format!("successor verified business-history prewarm: {error}"))?;
    history
        .verify_governance_history(read_anchor)
        .map_err(|error| format!("successor governance-history verification: {error}"))?;
    Ok(business_reader)
}

#[cfg(unix)]
fn hook_cold_read_original_request_count(
    config: &std::path::Path,
    instance: &FormalRuntimeInstanceV1,
    authority_id: &str,
    independent_root: &str,
    independent_count: usize,
) -> Result<usize, String> {
    let original = crate::formal_live_recovery_original_adapter::cold_read_original_for_config(
        config,
        instance,
        authority_id,
        independent_root,
        independent_count,
    )?;
    Ok(original.pending().handoff().requests.len())
}

#[cfg(unix)]
fn hook_observe_formal_status_json(
    request_path: Option<&std::path::Path>,
    owner_config: Option<&std::path::Path>,
) -> Result<serde_json::Value, String> {
    use crate::formal_live_status_observation::{observe, observe_with_owner, read_pins};
    let pins = match request_path {
        None => read_pins(std::io::stdin().lock())?,
        Some(path) => crate::node_lifecycle::local_io::read(path)?,
    };
    let report = match owner_config {
        Some(path) => observe_with_owner(&pins, path)?,
        None => observe(&pins)?,
    };
    serde_json::to_value(&report).map_err(|_| "serialize formal status observation".into())
}

#[cfg(unix)]
fn hook_observe_protected_owner_json(
    config: &std::path::Path,
) -> Result<serde_json::Value, String> {
    let observation = crate::formal_live_runtime::observe_operation_owner(config)?;
    serde_json::to_value(&observation).map_err(|_| "serialize protected observation".into())
}

#[cfg(unix)]
static FORMAL_LIVE_OPERATION_HOOKS: FormalLiveOperationHooks = FormalLiveOperationHooks {
    business_reader_for: hook_business_reader_for,
    from_validated_for_runtime: hook_from_validated_for_runtime,
    replay_operation_anchor_from_fixed_origin:
        crate::formal_live_history::replay_operation_anchor_from_fixed_origin,
    persist_durable_set_activation_marker:
        crate::formal_live_history::persist_durable_set_activation_marker,
    prepare_handoff_business_reader: hook_prepare_handoff_business_reader,
    cold_read_original_request_count: hook_cold_read_original_request_count,
    freeze_original_pending: crate::formal_live_runtime::freeze_original_pending,
    run_operation_owner_worker_with_fixed_trust:
        crate::formal_live_runtime::run_operation_owner_worker_with_fixed_trust,
    observe_formal_status_json: hook_observe_formal_status_json,
    observe_protected_owner_json: hook_observe_protected_owner_json,
    current_operation_owner: crate::formal_live_runtime::current_operation_owner,
    query_operation_owner: crate::formal_live_runtime::query_operation_owner,
    query_operation_owner_with_fixed_trust:
        crate::formal_live_runtime::query_operation_owner_with_fixed_trust,
    stop_operation_owner: crate::formal_live_runtime::stop_operation_owner,
    launch_operation_owner: crate::formal_live_runtime::launch_operation_owner,
    launch_operation_owner_with_fixed_trust:
        crate::formal_live_runtime::launch_operation_owner_with_fixed_trust,
    control_prepare_durable_set_transition:
        crate::formal_live_runtime::control_prepare_durable_set_transition,
};

#[cfg(all(test, unix))]
pub(crate) fn run<'a>(args: impl Iterator<Item = &'a str>) -> Result<(), String> {
    run_with_reads(args, crate::task_read_adapter::DECODERS)
}

pub(crate) fn run_with_reads<'a>(
    args: impl Iterator<Item = &'a str>,
    reads: crate::task_read::Decoders,
) -> Result<(), String> {
    #[cfg(not(unix))]
    {
        oasis7_chain_node_lifecycle::node_operations::run_with_reads(args, reads)
    }
    #[cfg(unix)]
    {
        oasis7_chain_node_lifecycle::node_operations::run_with_reads_and_hooks(
            args,
            reads,
            &FORMAL_LIVE_OPERATION_HOOKS,
            validate_runtime_cli_args,
        )
    }
}
