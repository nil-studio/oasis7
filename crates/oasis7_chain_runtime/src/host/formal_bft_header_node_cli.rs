//! Singleton actual-World Node consumer of an independently provisioned wire-3 provider.
use super::*;
#[cfg(not(test))]
use crate::execution_bridge::{
    ArchivedOriginalSourceReaderV1, FormalBftHeaderLedgerExecutionV3, FormalBftHeaderNodeDriverV3,
    OriginalCandidateArchivePinV1, OriginalSourceArchivePinV1,
};
#[cfg(test)]
use crate::execution_bridge_real_tests::real_execution_bridge::{
    ArchivedOriginalSourceReaderV1, FormalBftHeaderLedgerExecutionV3, FormalBftHeaderNodeDriverV3,
    OriginalCandidateArchivePinV1, OriginalSourceArchivePinV1,
};
use oasis7_consensus::tendermint_v1::BftTimeoutsV1;
use oasis7_node::{NodeConfig, NodeReplicationConfig, NodeRole, NodeRuntime};
use oasis7_protected_bft::protected_bft_v3::{
    BftSignerBindingV3, BftSignerKeyIdentityV3, BftSignerTrustV3, RemoteBftSignerProviderV3,
};
use std::{
    net::SocketAddr,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[cfg(feature = "node-libp2p")]
#[path = "formal_bft_header_node_network.rs"]
mod network;

#[path = "formal_bft_header_node_status.rs"]
pub(super) mod status;

#[path = "formal_bft_header_node_output.rs"]
mod output;
#[path = "formal_bft_header_node_source.rs"]
mod private_source;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(default)]
    status_address: Option<SocketAddr>,
    schema_version: u32,
    trust_config_path: PathBuf,
    target: BftProfileTargetV2,
    handoff_material_path: PathBuf,
    cas_directory: PathBuf,
    records_directory: PathBuf,
    replication_directory: PathBuf,
    validator_id: String,
    player_id: String,
    operator_instance_id: String,
    provisioned_signing_keys: Vec<BftSignerKeyIdentityV3>,
    timeouts: BftTimeoutsV1,
    provider_address: SocketAddr,
    provider_trust: Option<BftSignerTrustV3>,
    requester_signing_key_path: PathBuf,
    provider_timeout_ms: u64,
    completion_timeout_ms: u64,
    #[cfg(feature = "node-libp2p")]
    #[serde(default)]
    network: Option<network::Config>,
}

/// Public operator descriptor only. A provider must independently admit H;
/// serializing this report cannot mint the opaque binding capability.
#[derive(Serialize)]
pub(crate) struct BindingReport {
    pub(crate) schema_version: &'static str,
    pub(crate) binding: BftSignerBindingV3,
    pub(crate) binding_digest: String,
}
struct Prepared {
    driver: FormalBftHeaderNodeDriverV3,
    binding: BftSignerBindingV3,
    requester: ed25519_dalek::SigningKey,
    #[cfg(feature = "node-libp2p")]
    initial_trust: oasis7_distfs::controlled_authority::formal::InitialActivationTrustV1,
}

#[derive(Serialize)]
struct Receipt {
    height: u64,
    header_id: String,
    action_root: String,
    action_count: usize,
}
#[derive(Serialize)]
struct Report {
    schema_version: &'static str,
    receipts: Vec<Receipt>,
}

pub(super) fn run<'a>(
    mut args: impl Iterator<Item = &'a str>,
    shutdown: Option<Arc<AtomicBool>>,
) -> Result<(), String> {
    let mut config = None;
    let mut actions = None;
    let mut package = None;
    let mut print_binding = false;
    let mut source_action = None;
    let mut source_config = None;
    let mut serve = false;
    while let Some(option) = args.next() {
        if matches!(
            option,
            "--prepare-private-source"
                | "--activate-private-source"
                | "--archive-first-private-source-input"
                | "--archive-first-received-private-source-input"
                | "--verify-first-private-source-archive"
                | "--reserve-first-private-source-input"
                | "--ready-first-private-source-input"
        ) {
            if source_action.replace(option).is_some() {
                return Err("duplicate private source operation".into());
            }
            continue;
        }
        if option == "--serve" {
            if serve {
                return Err("duplicate header Node option".into());
            }
            serve = true;
            continue;
        }
        if option == "--print-binding" {
            if print_binding {
                return Err("duplicate header Node option".into());
            }
            print_binding = true;
            continue;
        }
        let slot = match option {
            "--config" => &mut config,
            "--actions" => &mut actions,
            "--package" => &mut package,
            "--source-config" => &mut source_config,
            _ => return Err("unsupported header Node option".into()),
        };
        if slot.is_some() {
            return Err("duplicate header Node option".into());
        }
        let path = PathBuf::from(
            args.next()
                .ok_or("header Node option requires an absolute path")?,
        );
        if !path.is_absolute() {
            return Err("header Node paths must be absolute".into());
        }
        *slot = Some(path);
    }
    let config = config.ok_or("bft-header node requires --config")?;
    if let Some(action) = source_action {
        if print_binding || serve {
            return Err("private source operations use a dedicated offline Node command".into());
        }
        let source_config =
            source_config.ok_or("private source operation requires --source-config")?;
        let mode = match (action, actions.as_deref(), package.as_deref()) {
            ("--prepare-private-source", None, None) => private_source::Mode::Prepare,
            ("--activate-private-source", None, None) => private_source::Mode::Activate,
            ("--reserve-first-private-source-input", None, None) => {
                private_source::Mode::ReserveFirst
            }
            ("--ready-first-private-source-input", None, None) => private_source::Mode::ReadyFirst,
            ("--verify-first-private-source-archive", None, None) => {
                private_source::Mode::VerifyArchive
            }
            ("--archive-first-private-source-input", Some(path), None) => {
                private_source::Mode::ArchiveFirst(path)
            }
            ("--archive-first-received-private-source-input", None, Some(path)) => {
                private_source::Mode::ArchiveReceived(path)
            }
            _ => return Err(
                "original Local archive requires --actions; Received archive requires --package"
                    .into(),
            ),
        };
        return private_source::run(&config, &source_config, mode);
    }
    if source_config.is_some() {
        return Err("--source-config requires a private source operation".into());
    }
    if package.is_some() {
        return Err("--package requires original Received archiving".into());
    }
    if print_binding {
        if serve {
            return Err("header Node --print-binding cannot be combined with --serve".into());
        }
        if actions.is_some() {
            return Err("header Node --print-binding cannot be combined with --actions".into());
        }
        let report = super::prepare_node_binding_report(&config)?;
        let encoded =
            serde_json::to_string(&report).map_err(|_| "encode public header Node binding")?;
        return output::write_line(&mut std::io::stdout().lock(), &encoded);
    }
    if !serve && actions.is_none() {
        return Err("bft-header node requires --actions or --serve".into());
    }
    let report = from_paths(&config, actions.as_deref(), serve, shutdown)?;
    let encoded =
        serde_json::to_string(&report).map_err(|_| "encode public header Node receipt")?;
    // The runtime has already stopped. Output failure must not resubmit actions.
    output::write_line(&mut std::io::stdout().lock(), &encoded)
}

fn from_paths(
    config_path: &Path,
    actions_path: Option<&Path>,
    serve: bool,
    shutdown: Option<Arc<AtomicBool>>,
) -> Result<Report, String> {
    let config = load_config(config_path)?;
    if config.status_address.is_some() && !serve {
        return Err("header Node status requires --serve".into());
    }
    #[cfg(feature = "node-libp2p")]
    if config.network.is_some() && !serve {
        return Err("header Node network configuration requires --serve".into());
    }
    if serve {
        #[cfg(feature = "node-libp2p")]
        if config.network.is_none() {
            return Err("header Node --serve requires explicit network configuration".into());
        }
        #[cfg(not(feature = "node-libp2p"))]
        return Err("header Node --serve requires node-libp2p".into());
    }
    let trust = config
        .provider_trust
        .clone()
        .ok_or("header Node actions require explicit pinned provider_trust")?;
    let actions = if let Some(actions_path) = actions_path {
        let input = read_private(actions_path, BFT_MAX_ACTIONS_CBOR_BYTES_V1 as u64)?;
        let memory = oasis7_proto::memory_budget::MemoryBudget::new(16 << 20, 0)
            .map_err(|_| "header Node canonical private actions rejected")?;
        let raw = memory
            .reserve(
                input.capacity(),
                oasis7_proto::memory_budget::MemoryClass::Ordinary,
            )
            .map_err(|_| "header Node canonical private actions rejected")?
            .retain(input);
        let mut work = raw.len().saturating_mul(4).saturating_add(4096);
        let paid = oasis7_consensus::private_actions_budget_v3::PaidPrivateActions::decode_unbound(
            &raw,
            &memory,
            &mut work,
            &mut || false,
        )
        .map_err(|_| "header Node canonical private actions rejected")?;
        drop(raw);
        let actions = paid.actions().to_vec();
        drop(paid);
        if actions.is_empty() {
            return Err("header Node action file must be nonempty".into());
        }
        actions
    } else {
        Vec::new()
    };
    if (!serve && actions.is_empty())
        || actions
            .iter()
            .any(|a| a.submitter_player_id != config.player_id)
    {
        return Err("header Node requires nonempty actions for its configured player".into());
    }
    let Prepared {
        driver,
        binding,
        requester,
        #[cfg(feature = "node-libp2p")]
        initial_trust,
    } = prepare(&config)?;
    // Pin the public status listener to the independently verified qualified-H
    // binding; a running worker alone cannot assert current signing eligibility.
    let status_listener = config
        .status_address
        .map(|address| {
            let expected = oasis7_node::BftNodeObservedIdentityPinsV1 {
                world_id: binding.scope.world_id.clone(),
                chain_id: binding.scope.chain_id.clone(),
                operator_instance_id: binding.operator_instance_id.clone(),
                binding_digest: binding
                    .digest()
                    .map_err(|_| "header Node status binding digest unavailable")?,
            };
            status::Listener::bind(address, expected)
        })
        .transpose()?;
    let provider = Arc::new(
        RemoteBftSignerProviderV3::new(
            config.provider_address,
            Duration::from_millis(config.provider_timeout_ms),
            binding.clone(),
            requester,
            trust,
        )
        .map_err(|_| "header Node explicit remote signer trust rejected")?,
    );
    let node_config = NodeConfig::new(
        config.validator_id.clone(),
        binding.scope.world_id.clone(),
        NodeRole::Sequencer,
    )
    .and_then(|c| c.with_player_id(config.player_id.clone()))
    .map_err(|_| "header Node identity rejected")?
    .with_replication(
        NodeReplicationConfig::new(config.replication_directory.clone())
            .map_err(|_| "header Node replication storage rejected")?,
    );
    let runtime = NodeRuntime::new(node_config).with_replication_network_consensus_enabled(false);
    #[cfg(feature = "node-libp2p")]
    let mut runtime = if let Some(network) = &config.network {
        network::configure(runtime, driver, binding, provider, network, initial_trust)?
    } else {
        runtime
            .with_execution_hook(driver)
            .with_tendermint_v3(binding, provider)
            .map_err(|_| "header Node runtime configuration rejected")?
    };
    #[cfg(not(feature = "node-libp2p"))]
    let mut runtime = runtime
        .with_execution_hook(driver)
        .with_tendermint_v3(binding, provider)
        .map_err(|_| "header Node runtime configuration rejected")?;
    runtime
        .start()
        .map_err(|_| "header Node actual startup recovery rejected")?;
    let result = if serve {
        serve_until_shutdown(&runtime, actions, shutdown, status_listener.as_ref())
    } else {
        submit_and_wait(
            &runtime,
            &actions,
            Duration::from_millis(config.completion_timeout_ms),
            shutdown,
        )
    };
    let stopped = runtime
        .stop()
        .map_err(|_| "header Node could not stop cleanly");
    let report = result?;
    stopped?;
    Ok(report)
}

fn serve_until_shutdown(
    runtime: &NodeRuntime,
    actions: Vec<oasis7_node::NodeConsensusAction>,
    shutdown: Option<Arc<AtomicBool>>,
    status_listener: Option<&status::Listener>,
) -> Result<Report, String> {
    let shutdown = match shutdown {
        Some(shutdown) => shutdown,
        None => {
            let shutdown = Arc::new(AtomicBool::new(false));
            let signal = shutdown.clone();
            ctrlc::set_handler(move || signal.store(true, Ordering::Release))
                .map_err(|_| "header Node shutdown handler unavailable")?;
            shutdown
        }
    };
    for action in actions {
        runtime
            .submit_consensus_action_payload(action.action_id, action.payload_cbor)
            .map_err(|_| "header Node private action admission rejected")?;
    }
    let signal = runtime.committed_action_batches_handle();
    let mut receipts = Vec::new();
    loop {
        if let Some(listener) = status_listener {
            listener.poll(runtime);
        }
        for batch in runtime.drain_committed_action_batches() {
            if receipts.len() >= 64 {
                return Err("header Node report history capacity reached".into());
            }
            receipts.push(Receipt {
                height: batch.height,
                header_id: batch.block_hash,
                action_root: batch.action_root,
                action_count: batch.actions.len(),
            });
        }
        if runtime
            .bft_v3_status()
            .is_some_and(|s| s.blocked_reason.is_some())
        {
            return Err("header Node blocked while serving".into());
        }
        if shutdown.load(Ordering::Acquire) {
            return Ok(Report {
                schema_version: "oasis7.formal_bft_header_node_receipt.v3",
                receipts,
            });
        }
        signal.wait_for_batches(Duration::from_millis(25));
    }
}

fn load_config(config_path: &Path) -> Result<Config, String> {
    let config: Config = serde_json::from_slice(&read_private(config_path, 2 * 1024 * 1024)?)
        .map_err(|_| "invalid header Node config")?;
    if config.schema_version != 1
        || !(1..=60_000).contains(&config.provider_timeout_ms)
        || !(1..=600_000).contains(&config.completion_timeout_ms)
        || config.provider_address.port() == 0
        || config.provider_address.ip().is_unspecified()
    {
        return Err("unsupported header Node schema, endpoint or timeout".into());
    }
    config.target.validate()?;
    Ok(config)
}

pub(super) fn prepare_binding_report(config_path: &Path) -> Result<BindingReport, String> {
    let config = load_config(config_path)?;
    let Prepared { binding, .. } = prepare(&config)?;
    let binding_digest = binding
        .digest()
        .map_err(|_| "header Node binding digest rejected")?;
    Ok(BindingReport {
        schema_version: "oasis7.formal_bft_header_node_binding.v3",
        binding,
        binding_digest,
    })
}

struct PreparedH {
    anchor: oasis7_formal_protocol::controlled_authority::formal::VerifiedFormalReadAnchorV1,
    material: oasis7_distfs::controlled_authority::replicated_protocol::ClosedRecord,
    store: LocalCasStore,
    requester: ed25519_dalek::SigningKey,
    #[cfg(feature = "node-libp2p")]
    initial_trust: oasis7_distfs::controlled_authority::formal::InitialActivationTrustV1,
}

fn prepare_h(config: &Config) -> Result<PreparedH, String> {
    // All private inputs and existing directories are checked before creating Node state.
    let cas = require_existing_directory(&config.cas_directory, "private Node CAS")?;
    crate::controlled_live_config::require_private_owned(&cas, true)?;
    for path in [&config.records_directory, &config.replication_directory] {
        let path = require_existing_directory(path, "private Node state")?;
        crate::controlled_live_config::require_private_owned(&path, true)?;
    }
    let directories = [
        &cas,
        &config.records_directory,
        &config.replication_directory,
    ]
    .into_iter()
    .map(std::fs::canonicalize)
    .collect::<Result<Vec<_>, _>>()
    .map_err(|_| "header Node state directory resolution rejected")?;
    for (index, left) in directories.iter().enumerate() {
        if directories
            .iter()
            .skip(index + 1)
            .any(|right| left.starts_with(right) || right.starts_with(left))
        {
            return Err(
                "header Node CAS, driver and replication directories must be disjoint".into(),
            );
        }
    }
    if !config.requester_signing_key_path.is_absolute() {
        return Err("header Node requester key path must be absolute".into());
    }
    let requester = crate::controlled_live_config::read_existing_signing_key(
        &config.requester_signing_key_path,
    )
    .map_err(|_| "header Node requester key rejected")?;
    let trust = load_handoff_trust_config(&config.trust_config_path)
        .map_err(|_| "header Node qualified H trust rejected")?;
    let anchor = trust
        .verified_anchor()
        .map_err(|_| "header Node qualified H trust rejected")?;
    if !config.handoff_material_path.is_absolute() {
        return Err("header Node H material path must be absolute".into());
    }
    crate::controlled_live_config::require_private_owned(&config.handoff_material_path, false)?;
    let material = read_qualified_handoff_material(&config.handoff_material_path)
        .map_err(|_| "header Node qualified H material rejected")?;
    let store = LocalCasStore::new(cas);
    Ok(PreparedH {
        anchor,
        material,
        store,
        requester,
        #[cfg(feature = "node-libp2p")]
        initial_trust: trust.initial_trust,
    })
}

fn prepare(config: &Config) -> Result<Prepared, String> {
    let PreparedH {
        anchor,
        material,
        store,
        requester,
        #[cfg(feature = "node-libp2p")]
        initial_trust,
    } = prepare_h(config)?;
    let source = Arc::new(CasBusinessIndexReader {
        store: store.clone(),
    });
    #[cfg(feature = "node-libp2p")]
    let open_driver = if config.network.is_some() {
        FormalBftHeaderNodeDriverV3::open_from_handoff_with_peer_network
    } else {
        FormalBftHeaderNodeDriverV3::open_from_handoff
    };
    #[cfg(not(feature = "node-libp2p"))]
    let open_driver = FormalBftHeaderNodeDriverV3::open_from_handoff;
    let driver = open_driver(
        &config.records_directory,
        store,
        anchor,
        config.target.clone(),
        material,
        source,
    )
    .map_err(|error| recovery_rejection(&error))?;
    let binding = BftSignerBindingV3::new(
        driver.handoff().clone(),
        driver.initial_schedule().clone(),
        driver.material_identity().into(),
        config.validator_id.clone(),
        config.provisioned_signing_keys.clone(),
        config.timeouts,
        config.operator_instance_id.clone(),
        hex::encode(requester.verifying_key().to_bytes()),
    )
    .map_err(|_| "header Node trusted signer binding rejected")?;
    Ok(Prepared {
        driver,
        binding,
        requester,
        #[cfg(feature = "node-libp2p")]
        initial_trust,
    })
}

// Keep all original identities available even after an earlier receipt.
// Recovery batches can be unrelated, repeated, or partially overlapping.
fn record_requested_batch(
    requested: &[oasis7_node::NodeConsensusAction],
    remaining: &mut Vec<&oasis7_node::NodeConsensusAction>,
    committed: &[oasis7_node::NodeConsensusAction],
) -> Result<bool, String> {
    if committed.is_empty() {
        return Ok(false);
    }
    if committed.iter().any(|actual| {
        requested
            .iter()
            .any(|expected| expected.action_id == actual.action_id && expected != actual)
    }) {
        return Err("header Node committed identity conflicts with submitted private input".into());
    }
    let before = remaining.len();
    remaining.retain(|action| !committed.contains(*action));
    Ok(remaining.len() != before)
}

fn submit_and_wait(
    runtime: &NodeRuntime,
    actions: &[oasis7_node::NodeConsensusAction],
    timeout: Duration,
    shutdown: Option<Arc<AtomicBool>>,
) -> Result<Report, String> {
    let deadline = Instant::now() + timeout;
    for action in actions {
        runtime
            .submit_consensus_action_payload(action.action_id, action.payload_cbor.clone())
            .map_err(|_| "header Node private action admission rejected")?;
    }
    let mut remaining: Vec<_> = actions.iter().collect();
    let mut receipts = Vec::new();
    let signal = runtime.committed_action_batches_handle();
    loop {
        for batch in runtime.drain_committed_action_batches() {
            if !record_requested_batch(actions, &mut remaining, &batch.actions)? {
                continue;
            }
            // The V3 worker emits this only after actual durable World install and
            // exact protected-provider applied confirmation. Never serialize actions.
            receipts.push(Receipt {
                height: batch.height,
                header_id: batch.block_hash,
                action_root: batch.action_root,
                action_count: batch.actions.len(),
            });
        }
        if remaining.is_empty() {
            return Ok(Report {
                schema_version: "oasis7.formal_bft_header_node_receipt.v3",
                receipts,
            });
        }
        if shutdown.as_ref().is_some_and(|s| s.load(Ordering::Acquire)) {
            return Err("header Node interrupted before complete applied receipt".into());
        }
        if runtime
            .bft_v3_status()
            .is_some_and(|s| s.blocked_reason.is_some())
        {
            return Err("header Node blocked before complete applied receipt".into());
        }
        if Instant::now() >= deadline {
            return Err("header Node timed out before complete applied receipt".into());
        }
        signal.wait_for_batches(Duration::from_millis(25));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn borrowed_receipts_ignore_replays_and_reject_conflicts_before_progress() {
        let action = |id, byte| {
            oasis7_node::NodeConsensusAction::from_payload(id, "player", vec![byte]).unwrap()
        };
        let requested = [action(1, 10), action(2, 20)];
        let mut remaining: Vec<_> = requested.iter().collect();
        assert!(!record_requested_batch(&requested, &mut remaining, &[action(3, 30)]).unwrap());
        assert!(record_requested_batch(&requested, &mut remaining, &requested[..1]).unwrap());
        assert!(!record_requested_batch(&requested, &mut remaining, &requested[..1]).unwrap());
        assert!(
            record_requested_batch(&requested, &mut remaining, &[action(2, 20), action(1, 99)])
                .is_err()
        );
        assert_eq!(remaining.len(), 1);
        assert!(std::ptr::eq(remaining[0], &requested[1]));
        assert!(record_requested_batch(&requested, &mut remaining, &requested).unwrap());
        assert!(remaining.is_empty());
    }

    #[test]
    fn node_options_reject_ambiguous_or_relative_inputs_before_loading() {
        assert!(
            run(
                ["--config", "relative", "--actions", "/private/actions"].into_iter(),
                None
            )
            .is_err()
        );
        assert!(run(["--config", "/one", "--config", "/two"].into_iter(), None).is_err());
        assert!(
            run(
                ["--config", "/one", "--history", "/private/actions"].into_iter(),
                None
            )
            .is_err()
        );
        assert!(run(["--actions", "/private/actions"].into_iter(), None).is_err());
    }
    #[test]
    fn binding_mode_rejects_actions_and_duplicate_mode_before_loading() {
        assert!(
            run(
                [
                    "--config",
                    "/missing",
                    "--print-binding",
                    "--actions",
                    "/missing-actions"
                ]
                .into_iter(),
                None
            )
            .unwrap_err()
            .contains("cannot be combined")
        );
        assert!(
            run(
                ["--config", "/missing", "--print-binding", "--print-binding"].into_iter(),
                None
            )
            .unwrap_err()
            .contains("duplicate")
        );
    }
    #[test]
    fn serving_mode_rejects_duplicate_or_binding_mode_before_loading() {
        for args in [
            vec!["--config", "/missing", "--serve", "--serve"],
            vec!["--config", "/missing", "--serve", "--print-binding"],
        ] {
            let error = run(args.into_iter(), None).unwrap_err();
            assert!(error.contains("duplicate") || error.contains("cannot be combined"));
        }
    }
    #[test]
    fn public_receipt_omits_private_payloads() {
        let report = Report {
            schema_version: "oasis7.formal_bft_header_node_receipt.v3",
            receipts: vec![Receipt {
                height: 9,
                header_id: "a".repeat(64),
                action_root: "b".repeat(64),
                action_count: 2,
            }],
        };
        let value = serde_json::to_value(report).unwrap();
        assert_eq!(value["receipts"][0]["height"], 9);
        assert_eq!(value["receipts"][0].as_object().unwrap().len(), 4);
        assert!(value["receipts"][0].get("actions").is_none());
    }
}

// Never expose paths, private actions, or arbitrary underlying error text.
fn recovery_rejection(error: &str) -> String {
    let stage = [
        "storage_paths",
        "private_store",
        "ledger",
        "ledger_handoff",
        "ledger_open",
        "ledger_preload",
        "ledger_replay",
        "ledger_origin",
        "h_index",
        "bind_origin",
    ]
    .into_iter()
    .find(|stage| error.starts_with(&format!("node_recovery_stage={stage}: ")))
    .unwrap_or("unknown");
    format!("header Node actual qualified H driver recovery rejected; recovery_stage={stage}")
}

#[cfg(test)]
mod recovery_diagnostic_tests {
    use super::recovery_rejection;

    #[test]
    fn recovery_diagnostics_hide_private_error_details() {
        for stage in [
            "storage_paths",
            "private_store",
            "ledger",
            "ledger_handoff",
            "ledger_open",
            "ledger_preload",
            "ledger_replay",
            "ledger_origin",
            "h_index",
            "bind_origin",
        ] {
            let message =
                recovery_rejection(&format!("node_recovery_stage={stage}: private/path/token"));
            assert_eq!(
                message,
                format!(
                    "header Node actual qualified H driver recovery rejected; recovery_stage={stage}"
                )
            );
        }
        for error in [
            "private/path/token",
            "node_recovery_stage=foreign: secret",
            "prefix node_recovery_stage=ledger: secret",
        ] {
            assert_eq!(
                recovery_rejection(error),
                "header Node actual qualified H driver recovery rejected; recovery_stage=unknown"
            );
        }
    }
}
