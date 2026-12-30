//! Validated startup restoration, endpoint prewarm, and runtime identity binding
//! for `FormalLiveRuntime`.
use super::*;

impl FormalLiveRuntime {
    pub(super) fn open_validated_with_startup(
        validated: ValidatedFormalLiveConfigV1,
        history: Arc<dyn FormalLiveHistoryResolver>,
        business_reader: Arc<RemoteBusinessIndexReader>,
        startup: Option<super::super::formal_live_history::FormalLiveStartupAnchorV1>,
        timing: &OpenTiming,
        identity_lease: Arc<super::super::node_keypair_config::RuntimeIdentityLease>,
        pending_owner: (
            Option<Arc<Mutex<super::super::formal_live_original_pending_producer::OriginalPendingProducerV1>>>,
            Option<PathBuf>,
        ),
    ) -> Result<Self, String> {
        validate_loaded_execution_policy(&validated)?;
        let (original_pending, original_pending_directory) = pending_owner;
        // Seed only content-addressed bytes from the exact configured initial
        // closure. Native restore still verifies the protected current state,
        // inclusion, proof and typed material beneath the external pin.
        if let Some(initial) = &validated.approved_initial {
            business_reader.seed_verified_writes(
                super::super::execution_bridge::formal_writer::initial_business_nodes(
                    &initial.candidate,
                )?,
            )?;
        }
        let world = WorldIdentity {
            world_id: validated.anchor.head().record().world.world_id.clone(),
            genesis_digest: validated
                .anchor
                .head()
                .record()
                .world
                .genesis_digest
                .clone(),
        };
        world.validate().map_err(|error| error.to_string())?;
        let node_signer = existing_node_signer(&validated)?;
        let node_id = validated.config.node_id.clone();
        let primary_address = validated.config.primary;
        let replica_address = validated.config.replica;
        let timeout = validated.timeout;
        let writer_key = validated.writer_key.clone();
        let startup_anchor = startup
            .as_ref()
            .map_or(&validated.anchor, |startup| &startup.anchor);
        let authority = startup
            .as_ref()
            .and_then(|startup| startup.activation.as_ref())
            .map_or_else(
                || validated.active_authority().clone(),
                |activation| activation.successor().clone(),
            );
        let minimum = validated.recovery.as_ref().map_or_else(
            || startup_anchor.head().head().clone(),
            |permission| permission.external_anchor().head().head().clone(),
        );

        let primary = RemoteFormalEndpoint::new(
            primary_address,
            timeout,
            authority.clone(),
            EndpointRole::Primary,
            writer_key.clone(),
            minimum.clone(),
        )
        .map_err(|error| format!("formal primary endpoint: {error}"))?;
        let replica = RemoteFormalEndpoint::new(
            replica_address,
            timeout,
            authority.clone(),
            EndpointRole::Replica,
            writer_key.clone(),
            minimum.clone(),
        )
        .map_err(|error| format!("formal replica endpoint: {error}"))?;

        let prewarm = timing.stage("protected_head_hint_prewarm");
        let prewarm_receipt = prewarm_from_matching_native_heads(
            &validated,
            startup_anchor,
            &authority,
            &*history,
            &*business_reader,
        )?;
        timing.flag("hint_prewarm_completed", prewarm_receipt.is_some());
        drop(prewarm);

        let writer_root = validated.config.writer_directory.clone();
        let release_policy = validated.release_policy.clone();
        // Approved initial material does not reset an existing writer to C0.
        // Every open starts from both protected native heads beneath the same
        // external origin, including the first already-qualified activation.
        let writer = {
            let restore = timing.stage("dual_native_restore");
            // The request carries the original trusted authority. A signed
            // raw head or endpoint checkpoint is never used as a new pin.
            let dual = if let Some(activation) = startup
                .as_ref()
                .and_then(|startup| startup.activation.as_ref())
            {
                if validated.recovery.is_some() {
                    return Err(
                        "formal healthy durable-set startup cannot combine with recovery bootstrap"
                            .into(),
                    );
                }
                super::super::formal_live_reconcile::restore_dual_native_with_durable_set(
                    primary,
                    replica,
                    activation.predecessor(),
                    activation,
                    &*business_reader,
                )?
            } else {
                super::super::formal_live_reconcile::restore_dual_native(
                    primary,
                    replica,
                    validated
                        .recovery
                        .as_ref()
                        .map_or(&authority, |p| p.original_authority()),
                    validated.recovery.as_ref().map(|p| p.recovery()),
                    validated.recovery.as_ref().map(|p| p.cut()),
                    &*business_reader,
                )?
            };
            drop(restore);
            let _writer = timing.stage("writer_open_and_verified_material");
            let primary_restore = dual.primary;
            let replica_restore = dual.replica;
            if let Some(initial) = validated.approved_initial.as_ref()
                && primary_restore.1.commit().record().position == 1
                && (primary_restore.1.candidate() != &initial.candidate
                    || primary_restore.1.proof() != &initial.proof)
            {
                return Err(
                    "native initial publication differs from exact approved closure".into(),
                );
            }
            if startup
                .as_ref()
                .and_then(|startup| startup.activation.as_ref())
                .is_some()
            {
                FormalWriter::open_native(
                    writer_root,
                    writer_key,
                    release_policy,
                    startup_anchor.clone(),
                    &primary_restore.1,
                    &replica_restore.1,
                    writer_endpoint(primary_restore.0, EndpointRole::Primary),
                    writer_endpoint(replica_restore.0, EndpointRole::Replica),
                    business_reader.clone(),
                )
            } else if let Some(permission) = validated.recovery.as_ref() {
                FormalWriter::open_native_recovery(
                    writer_root,
                    writer_key,
                    release_policy,
                    permission.external_anchor().clone(),
                    permission,
                    &primary_restore.1,
                    &replica_restore.1,
                    writer_endpoint(primary_restore.0, EndpointRole::Primary),
                    writer_endpoint(replica_restore.0, EndpointRole::Replica),
                    business_reader.clone(),
                )
            } else {
                FormalWriter::open_native(
                    writer_root,
                    writer_key,
                    release_policy,
                    validated.anchor.clone(),
                    &primary_restore.1,
                    &replica_restore.1,
                    writer_endpoint(primary_restore.0, EndpointRole::Primary),
                    writer_endpoint(replica_restore.0, EndpointRole::Replica),
                    business_reader.clone(),
                )
            }
            .map_err(|error| format!("open restored formal native writer: {error}"))?
        };
        let attach = timing.stage("writer_business_reader");
        let writer = writer
            .with_business_reader(business_reader.clone())
            .map_err(|error| format!("open formal profile-2 business reader: {error}"))?;
        drop(attach);
        let active_authority = writer.anchor().authority().clone();
        let prewarm = timing.stage("exact_writer_prewarm");
        let reused = history
            .prewarm_qualified_business_history_after_hint(
                writer.anchor(),
                business_reader.as_ref(),
                prewarm_receipt,
            )
            .map_err(|error| format!("prewarm verified formal business history: {error}"))?;
        timing.flag("exact_prewarm_reused", reused);
        drop(prewarm);
        let seed = timing.stage("seed_committed_business_nodes");
        let committed_business_nodes = writer
            .committed_business_nodes()
            .map_err(|error| format!("read exact qualified formal business nodes: {error}"))?;
        business_reader.seed_verified_writes(committed_business_nodes)?;
        drop(seed);
        let governance_anchor = startup_governance_history_anchor(
            writer.anchor(),
            validated.recovery.as_ref(),
            &validated.trust.initial_trust,
            &validated.trust.checkpoint.initial_certificate,
        )?;
        history
            .verify_governance_history(&governance_anchor)
            .map_err(|error| format!("verify restored formal governance history: {error}"))?;

        let _bootstrap = timing.stage("publication_and_node_bootstrap");
        let published = Arc::new(PublishedReadState::default());
        let (effect_delivery, sink): (
            _,
            Arc<dyn super::super::execution_bridge::formal_node_hook::FormalPublicationSink>,
        ) = if let Some(config) = &validated.config.effect_delivery {
            let (delivery, sink) =
                super::super::formal_live_effect_delivery::FormalEffectDeliveryRuntime::open(
                    config,
                    &validated.config.writer_directory,
                    node_signer.clone(),
                    published.clone(),
                    history.clone(),
                )?;
            (
                Some(delivery.with_identity_lease(Arc::clone(&identity_lease))),
                sink,
            )
        } else {
            (None, published.clone())
        };
        let admission_gate = Arc::new(Mutex::new(()));
        let durable_set_arm = Arc::new(
            super::super::execution_bridge::formal_durable_set_arm::FormalDurableSetArmControlV1::new(
                validated.config.writer_directory.clone(),
                false,
            )?,
        );
        let hook = FormalNodeHook::new(writer)?
            .with_identity_lease(Arc::clone(&identity_lease))
            .with_durable_set_arm(Arc::clone(&durable_set_arm), Arc::clone(&admission_gate))?;
        let hook = match &original_pending {
            Some(pending) => hook.with_original_pending_producer(Arc::clone(pending)),
            None => hook,
        };
        let hook = hook.with_publication_sink(sink)?;
        let node_config = local_single_authority_node_config(&node_id, &world.world_id)?;
        let genesis = hook.genesis_bootstrap()?;
        let mut runtime = NodeRuntime::new(node_config)
            .with_bound_chain_id(active_authority.definition().world.chain_id.clone());
        if let Some(genesis) = genesis {
            runtime = runtime.with_local_execution_genesis_bootstrap(genesis);
        } else {
            let bootstrap = hook.bootstrap()?;
            runtime = runtime.with_local_execution_bootstrap(bootstrap);
        }
        runtime = runtime.with_execution_hook(hook);

        Ok(Self {
            _identity_lease: identity_lease,
            validated,
            active_authority,
            world,
            node_signer,
            runtime: Arc::new(Mutex::new(runtime)),
            published,
            history,
            state: FormalLiveState::default(),
            admission_gate,
            original_pending,
            original_pending_directory,
            durable_set_arm,
            server: None,
            stop_worker: None,
            #[cfg(test)]
            stop_entry_signal: None,
            effect_delivery,
            started: false,
        })
    }
}

/// Separate probes keep the restore clients' original external minimum intact.
/// A protected head locates bytes; only canonical C0 replay authorizes seeding.
fn prewarm_from_matching_native_heads(
    validated: &ValidatedFormalLiveConfigV1,
    minimum_anchor: &oasis7_distfs::controlled_authority::formal::VerifiedFormalReadAnchorV1,
    authority: &oasis7_distfs::controlled_authority::formal::VerifiedAuthorityV1,
    history: &dyn FormalLiveHistoryResolver,
    reader: &dyn BusinessIndexNodeReader,
) -> Result<Option<super::super::formal_live_history::VerifiedBusinessPrewarmReceipt>, String> {
    let probe = |address, role| {
        let mut endpoint = RemoteFormalEndpoint::new(
            address,
            validated.timeout,
            authority.clone(),
            role,
            validated.writer_key.clone(),
            minimum_anchor.head().head().clone(),
        )
        .map_err(|error| format!("formal prewarm endpoint: {error}"))?;
        match endpoint.head() {
            Ok(head) => Ok(Some(head)),
            Err(oasis7_distfs::controlled_authority::formal::FormalError::Io(_)) => Ok(None),
            Err(error) => Err(format!("formal prewarm protected head: {error}")),
        }
    };
    let Some(primary) = probe(validated.config.primary, EndpointRole::Primary)? else {
        return Ok(None);
    };
    let Some(replica) = probe(validated.config.replica, EndpointRole::Replica)? else {
        return Ok(None);
    };
    if primary != replica {
        return Ok(None);
    }
    let hint = oasis7_client_api::world_service::FormalReadAnchorRefV1 {
        position: primary.position,
        record_id: primary.record_id,
        active_authority_id: authority
            .authority_id()
            .map_err(|error| error.to_string())?,
    };
    history.prewarm_qualified_business_history_hint(&hint, reader)
}

fn validate_loaded_execution_policy(validated: &ValidatedFormalLiveConfigV1) -> Result<(), String> {
    let (_policy_material, executable_digest, policy_digest) =
        formal_package::execution_policy_material(&validated.release_policy)?;
    if executable_digest.trim().is_empty() {
        return Err("formal loaded executable digest is empty".into());
    }
    validated.require_execution_policy_digest(&policy_digest)
}

#[cfg(all(test, feature = "test_tier_required", unix))]
fn writer_endpoint(
    endpoint: RemoteFormalEndpoint,
    role: EndpointRole,
) -> super::super::formal_live_crash_endpoint::CrashBoundaryFormalEndpoint {
    super::super::formal_live_crash_endpoint::CrashBoundaryFormalEndpoint::new(endpoint, role)
}
#[cfg(not(all(test, feature = "test_tier_required", unix)))]
fn writer_endpoint(endpoint: RemoteFormalEndpoint, _: EndpointRole) -> RemoteFormalEndpoint {
    endpoint
}

pub(super) fn acquire_runtime_identity(
    validated: &ValidatedFormalLiveConfigV1,
) -> Result<Arc<super::super::node_keypair_config::RuntimeIdentityLease>, String> {
    use super::super::node_keypair_config::{
        RuntimeIdentityBindingV1, acquire_runtime_identity_lease,
    };
    if validated.anchor.authority().definition().profile_version != 2 {
        return Err("runtime identity lease requires controlled profile v2".into());
    }
    // Check original paths before canonicalization so an alias cannot cause
    // public binding writes before a later key reread rejects the alias.
    super::super::controlled_live_config::require_private_owned(
        &validated.config.node_keypair_directory,
        true,
    )?;
    super::super::controlled_live_config::require_private_owned(
        &validated.config.writer_directory,
        true,
    )?;
    super::super::controlled_live_config::require_private_owned(
        &validated
            .config
            .node_keypair_directory
            .join(super::super::node_keypair_config::PROVISIONED_NODE_KEYPAIR_FILE),
        false,
    )?;
    let key_path = std::fs::canonicalize(
        validated
            .config
            .node_keypair_directory
            .join(super::super::node_keypair_config::PROVISIONED_NODE_KEYPAIR_FILE),
    )
    .map_err(|error| format!("canonical node identity path: {error}"))?;
    let derived = super::super::derive_node_libp2p_identity_keypair_config(
        &validated.config.node_id,
        &validated.node_keypair,
    )?;
    let peer_id = oasis7_node::derive_libp2p_identity_keypair(&derived.private_key_hex)
        .map_err(|error| format!("derive formal node peer identity: {error:?}"))?
        .public()
        .to_peer_id()
        .to_string();
    let world = &validated.anchor.head().record().world;
    let binding = RuntimeIdentityBindingV1 {
        version: 1,
        key_path: key_path.clone(),
        data_directory: std::fs::canonicalize(&validated.config.writer_directory)
            .map_err(|error| format!("canonical formal writer directory: {error}"))?,
        node_id: validated.config.node_id.clone(),
        root_public_key: validated.node_keypair.public_key_hex.clone(),
        peer_id,
        world_id: world.world_id.clone(),
        chain_id: world.chain_id.clone(),
        genesis_digest: world.genesis_digest.clone(),
        profile: "controlled-v2".into(),
    };
    let lease = acquire_runtime_identity_lease(&key_path, &binding)?;
    let (current, _) =
        super::super::node_keypair_config::read_existing_node_keypair_in_secure_config_dir(
            &validated.config.node_keypair_directory,
        )
        .map_err(|_| "formal node identity verification failed after lease acquisition")?;
    if current.public_key_hex != validated.node_keypair.public_key_hex
        || current.private_key_hex != validated.node_keypair.private_key_hex
    {
        return Err("formal node identity changed after configuration validation".into());
    }
    Ok(Arc::new(lease))
}

pub(super) fn local_single_authority_node_config(
    node_id: &str,
    world_id: &str,
) -> Result<NodeConfig, String> {
    let mut config = NodeConfig::new(node_id, world_id, NodeRole::Sequencer)
        .map_err(|error| format!("formal local Node configuration: {error:?}"))?;
    config.network_policy = NodeNetworkPolicy::for_runtime_role(NodeRole::Sequencer);
    config.allow_local_proposals = true;
    config.auto_attest_all_validators = false;
    config.require_execution_on_commit = true;
    config.require_peer_execution_hashes = false;
    config.gossip = None;
    config.replication = None;
    config.feedback_p2p = None;
    if config.auto_attest_all_validators
        || !config.allow_local_proposals
        || config.network_policy != NodeNetworkPolicy::for_runtime_role(NodeRole::Sequencer)
        || config.gossip.is_some()
        || config.replication.is_some()
        || config.feedback_p2p.is_some()
    {
        return Err("formal runtime local-authority Node profile is not closed".into());
    }
    Ok(config)
}

fn existing_node_signer(validated: &ValidatedFormalLiveConfigV1) -> Result<SigningKey, String> {
    let bytes = hex::decode(&validated.node_keypair.private_key_hex)
        .map_err(|_| "existing Node private key encoding invalid")?;
    let secret: [u8; 32] = bytes
        .try_into()
        .map_err(|_| "existing Node private key length invalid")?;
    let signer = SigningKey::from_bytes(&secret);
    if hex::encode(signer.verifying_key().to_bytes()) != validated.node_keypair.public_key_hex {
        return Err("existing Node signer keypair mismatch".into());
    }
    Ok(signer)
}
