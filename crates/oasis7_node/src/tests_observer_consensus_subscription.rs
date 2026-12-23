use super::*;

#[test]
fn observer_consensus_endpoint_subscribes_without_publish() {
    let world_id = "world-observer-consensus-policy";
    let network_impl = Arc::new(TestInMemoryNetwork::default());
    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = network_impl.clone();
    let config =
        NodeConfig::new("observer", world_id, NodeRole::Observer).expect("observer config");
    let endpoint = ConsensusNetworkEndpoint::new(
        &NodeReplicationNetworkHandle::new(Arc::clone(&network)),
        world_id,
        true,
        &config.network_policy,
    )
    .expect("observer consensus subscription endpoint");
    // This fixture exercises transport only; signed runtime authority is tested below.
    let commit = GossipCommitMessage {
        version: 1,
        world_id: world_id.to_string(),
        node_id: "node-observer-fixture".to_string(),
        player_id: "player-observer-fixture".to_string(),
        height: 37,
        slot: 39,
        epoch: 2,
        block_hash: "observer-fixture-block-37".to_string(),
        action_root: empty_action_root(),
        actions: Vec::new(),
        committed_at_ms: 37_000,
        execution_block_hash: Some("observer-fixture-execution-block".to_string()),
        execution_state_root: Some("observer-fixture-state-root".to_string()),
        public_key_hex: None,
        signature_hex: None,
    };
    let commit_topic = super::network_bridge::default_consensus_commit_topic(world_id);
    let payload = serde_json::to_vec(&commit).expect("encode observer transport fixture");
    network
        .publish(commit_topic.as_str(), payload.as_slice())
        .expect("publish subscribed transport fixture");
    assert_eq!(
        endpoint
            .drain_messages()
            .expect("drain subscribed endpoint"),
        vec![GossipMessage::Commit(commit.clone())],
        "subscribed observer must receive exactly the identified commit"
    );

    let unsubscribed_network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(TestInMemoryNetwork::default());
    let unsubscribed_endpoint = ConsensusNetworkEndpoint::new(
        &NodeReplicationNetworkHandle::new(Arc::clone(&unsubscribed_network)),
        world_id,
        false,
        &config.network_policy,
    )
    .expect("unsubscribed observer endpoint");
    unsubscribed_network
        .publish(commit_topic.as_str(), payload.as_slice())
        .expect("publish unsubscribed transport fixture");
    assert!(
        unsubscribed_endpoint
            .drain_messages()
            .expect("drain unsubscribed endpoint")
            .is_empty(),
        "unsubscribed observer must not receive the commit"
    );

    assert!(!endpoint.allows_publish());
    let retained_count = || {
        network_impl
            .retained
            .lock()
            .expect("lock retained observer commits")
            .get(commit_topic.as_str())
            .map_or(0, Vec::len)
    };
    let before_count = retained_count();
    let publish_result = endpoint.publish_commit(&commit);
    let after_count = retained_count();
    let expected_reason = format!(
        "node_role_claim={} cannot {:?} {} on lane={}",
        config.network_policy.node_role_claim,
        oasis7_proto::distributed_net::NetworkLaneOperation::Publish,
        commit_topic,
        oasis7_proto::distributed_net::NetworkLane::ConsensusGossip
    );
    assert_eq!(
        publish_result,
        Err(NodeError::InvalidConfig {
            reason: expected_reason,
        }),
        "observer publish must return the exact policy denial: before={before_count} after={after_count}"
    );
    assert_eq!(
        after_count, before_count,
        "denied observer publish must not send: before={before_count} after={after_count} result={publish_result:?}"
    );
}

#[test]
fn observer_replication_runtime_ingests_signed_commit_before_checkpoint_preflight() {
    let world_id = "world-observer-consensus-preflight";
    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(TestInMemoryNetwork::default());
    let (_, validator_public_key) = deterministic_keypair_hex(207);
    let pos_config = signed_pos_config_with_signer_seeds(
        vec![PosValidator {
            validator_id: "node-a".to_string(),
            stake: 100,
        }],
        &[("node-a", 207)],
    );
    let mut commit = GossipCommitMessage {
        version: 1,
        world_id: world_id.to_string(),
        node_id: "node-a".to_string(),
        player_id: "node-a".to_string(),
        height: 128,
        slot: 128,
        epoch: 0,
        block_hash: "block-128".to_string(),
        action_root: empty_action_root(),
        actions: Vec::new(),
        committed_at_ms: 128_000,
        execution_block_hash: None,
        execution_state_root: None,
        public_key_hex: None,
        signature_hex: None,
    };
    let signing_key = SigningKey::from_bytes(
        &hex::decode(deterministic_keypair_hex(207).0)
            .expect("decode validator private key")
            .try_into()
            .expect("validator private key length"),
    );
    let signer = ConsensusMessageSigner::new(signing_key, validator_public_key)
        .expect("validator commit signer");
    sign_commit_message(&mut commit, &signer).expect("sign validator commit");
    let commit_topic = super::network_bridge::default_consensus_commit_topic(world_id);
    oasis7_proto::distributed_net::DistributedNetwork::publish(
        network.as_ref(),
        commit_topic.as_str(),
        serde_json::to_vec(&commit)
            .expect("encode validator commit")
            .as_slice(),
    )
    .expect("publish validator commit");

    let config = NodeConfig::new("observer", world_id, NodeRole::Observer)
        .expect("observer config")
        .with_tick_interval(Duration::from_millis(10))
        .expect("observer tick")
        .with_pos_config(pos_config)
        .expect("observer validators")
        .with_replication(signed_replication_config(
            temp_dir("observer-consensus-preflight"),
            209,
        ));
    let mut runtime = NodeRuntime::new(config)
        .with_replication_network(NodeReplicationNetworkHandle::new(network))
        // Mirrors the live chain-runtime assembly: ObserverLight subscribes to
        // consensus gossip while its network policy still forbids publishing.
        .with_replication_network_consensus_enabled(true);
    runtime.start().expect("start observer runtime");
    let observed = wait_until(Instant::now() + Duration::from_secs(2), || {
        runtime.snapshot().consensus.known_peer_heads >= 1
    });
    let snapshot = runtime.snapshot();
    runtime.stop().expect("stop observer runtime");
    assert!(
        observed,
        "signed validator commit must populate peer_heads before replication checkpoint preflight: known_peer_heads={} peer_heads={:?} last_error={:?}",
        snapshot.consensus.known_peer_heads, snapshot.consensus.peer_heads, snapshot.last_error
    );
}

#[test]
fn testnet_250_default_consensus_topic_delivers_two_signed_validator_heads_before_preflight() {
    let world_id = "world-testnet-250-default-consensus-topic";
    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(TestInMemoryNetwork::default());
    let validators = vec![
        PosValidator {
            validator_id: "node-a".to_string(),
            stake: 50,
        },
        PosValidator {
            validator_id: "node-c".to_string(),
            stake: 50,
        },
    ];
    let pos_config =
        signed_pos_config_with_signer_seeds(validators, &[("node-a", 250), ("node-c", 251)]);
    let publish_config = NodeConfig::new("node-a", world_id, NodeRole::Sequencer)
        .expect("validator config")
        .with_pos_config(pos_config.clone())
        .expect("validator pos config");
    let publish_endpoint = ConsensusNetworkEndpoint::new(
        &NodeReplicationNetworkHandle::new(Arc::clone(&network)),
        world_id,
        false,
        &publish_config.network_policy,
    )
    .expect("validator consensus endpoint");
    for (node_id, seed, height) in [("node-a", 250_u8, 256_u64), ("node-c", 251, 256)] {
        let mut commit = GossipCommitMessage {
            version: 1,
            world_id: world_id.to_string(),
            node_id: node_id.to_string(),
            player_id: node_id.to_string(),
            height,
            slot: height,
            epoch: 0,
            block_hash: format!("block-{node_id}-{height}"),
            action_root: empty_action_root(),
            actions: Vec::new(),
            committed_at_ms: height as i64 * 1_000,
            execution_block_hash: Some(format!("exec-block-{node_id}-{height}")),
            execution_state_root: Some(format!("exec-state-{node_id}-{height}")),
            public_key_hex: None,
            signature_hex: None,
        };
        let (private_hex, public_hex) = deterministic_keypair_hex(seed);
        let signing_key = SigningKey::from_bytes(
            &hex::decode(private_hex)
                .expect("decode validator private key")
                .try_into()
                .expect("validator private key length"),
        );
        let signer =
            ConsensusMessageSigner::new(signing_key, public_hex).expect("validator commit signer");
        sign_commit_message(&mut commit, &signer).expect("sign validator commit");
        publish_endpoint
            .publish_commit(&commit)
            .expect("validator endpoint publishes signed commit");
    }

    let observer_config = NodeConfig::new("observer", world_id, NodeRole::Observer)
        .expect("observer config")
        .with_tick_interval(Duration::from_millis(10))
        .expect("observer tick")
        .with_pos_config(pos_config)
        .expect("observer validators")
        .with_replication(signed_replication_config(
            temp_dir("testnet-250-consensus"),
            252,
        ));
    let mut runtime = NodeRuntime::new(observer_config)
        .with_replication_network(NodeReplicationNetworkHandle::new(Arc::clone(&network)))
        // RED fixture: this is the pre-enable ObserverLight assembly. The
        // production chain runtime must turn this lane on before preflight.
        .with_replication_network_consensus_enabled(false);
    runtime.start().expect("start observer runtime");
    let converged = wait_until(Instant::now() + Duration::from_secs(2), || {
        let snapshot = runtime.snapshot();
        snapshot.consensus.known_peer_heads >= 2
            && snapshot.consensus.network_committed_height >= 256
    });
    let snapshot = runtime.snapshot();
    runtime.stop().expect("stop observer runtime");
    assert!(
        converged,
        "testnet.250 signed validator authority must arrive on the default consensus commit topic before checkpoint preflight: known_peer_heads={} network_committed_height={} peer_heads={:?} last_error={:?}",
        snapshot.consensus.known_peer_heads,
        snapshot.consensus.network_committed_height,
        snapshot.consensus.peer_heads,
        snapshot.last_error
    );
}

#[derive(Clone)]
struct Testnet250ConnectedOnlyNetwork {
    inner: Arc<TestInMemoryNetwork>,
    peers: Vec<String>,
}

impl oasis7_proto::distributed_net::DistributedNetwork<WorldError>
    for Testnet250ConnectedOnlyNetwork
{
    fn publish(&self, topic: &str, payload: &[u8]) -> Result<(), WorldError> {
        self.inner.publish(topic, payload)
    }

    fn subscribe(&self, topic: &str) -> Result<NetworkSubscription, WorldError> {
        self.inner.subscribe(topic)
    }

    fn request(&self, protocol: &str, payload: &[u8]) -> Result<Vec<u8>, WorldError> {
        self.inner.request(protocol, payload)
    }

    fn connected_peer_ids(&self) -> Vec<String> {
        self.peers.clone()
    }

    fn known_peer_ids(&self) -> Vec<String> {
        self.peers.clone()
    }

    fn register_handler(
        &self,
        protocol: &str,
        handler: Box<dyn Fn(&[u8]) -> Result<Vec<u8>, WorldError> + Send + Sync>,
    ) -> Result<(), WorldError> {
        self.inner.register_handler(protocol, handler)
    }
}

#[test]
fn testnet_250_connected_quorum_without_commit_publication_does_not_create_authority() {
    let world_id = "world-testnet-250-connected-without-publication";
    let network: Arc<
        dyn oasis7_proto::distributed_net::DistributedNetwork<WorldError> + Send + Sync,
    > = Arc::new(Testnet250ConnectedOnlyNetwork {
        inner: Arc::new(TestInMemoryNetwork::default()),
        peers: vec!["node-a".to_string(), "node-c".to_string()],
    });
    let pos_config = signed_pos_config_with_signer_seeds(
        vec![
            PosValidator {
                validator_id: "node-a".to_string(),
                stake: 50,
            },
            PosValidator {
                validator_id: "node-c".to_string(),
                stake: 50,
            },
        ],
        &[("node-a", 250), ("node-c", 251)],
    );
    let config = NodeConfig::new("observer", world_id, NodeRole::Observer)
        .expect("observer config")
        .with_tick_interval(Duration::from_millis(10))
        .expect("observer tick")
        .with_pos_config(pos_config)
        .expect("observer validators")
        .with_replication(signed_replication_config(
            temp_dir("testnet-250-no-publication"),
            252,
        ));
    let mut runtime = NodeRuntime::new(config)
        .with_replication_network(NodeReplicationNetworkHandle::new(network))
        .with_replication_network_consensus_enabled(true);
    runtime.start().expect("start observer runtime");
    thread::sleep(Duration::from_millis(300));
    let snapshot = runtime.snapshot();
    runtime.stop().expect("stop observer runtime");
    assert_eq!(snapshot.consensus.known_peer_heads, 0);
    assert_eq!(snapshot.consensus.network_committed_height, 0);
    assert_eq!(snapshot.consensus.committed_height, 0);
}

#[test]
fn delayed_checkpoint_lineage_vote_is_ingested_for_later_head_quorum() {
    // C is retained before H arrives.  Once the authenticated H is known,
    // validator votes must have a typed gossip lane; a provider/route must not
    // synthesize the envelope from the checkpoint manifest.
    let world_id = "world-lineage-vote-delayed-head";
    let socket_a = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind vote sender");
    let socket_b = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind vote receiver");
    let addr_a = socket_a.local_addr().expect("sender address");
    let addr_b = socket_b.local_addr().expect("receiver address");
    drop(socket_a);
    drop(socket_b);
    let receiver = GossipEndpoint::bind(&NodeGossipConfig {
        bind_addr: addr_b,
        peers: Vec::new(),
        max_dynamic_peers: 8,
        dynamic_peer_ttl_ms: 60_000,
    })
    .expect("lineage vote receiver");
    let sender = std::net::UdpSocket::bind(addr_a).expect("lineage vote sender socket");
    let vote = serde_json::json!({
        "kind": "checkpoint_lineage_vote",
        "version": 1,
        "world_id": world_id,
        "round_id": "checkpoint-lineage-round-52032",
        "checkpoint": {
            "height": 52032,
            "block_hash": "checkpoint-block-52032",
            "state_root": "execution-state-52032",
            "execution_block_hash": "execution-block-52032",
            "execution_state_root": "execution-state-52032",
            "descriptor_digest": "descriptor-52032",
            "manifest_size": 128,
        },
        "head": {
            "height": 52079,
            "block_hash": "head-block-52079",
            "state_root": "head-execution-state-52079",
            "execution_block_hash": "head-execution-block-52079",
            "execution_state_root": "head-execution-state-52079",
        },
        "validator_set_hash": "validator-set-252",
        "total_stake": 100,
        "required_stake": 67,
        "vote": {
            "validator_id": "node-a",
            "signature_scheme": "ed25519",
            "signature_evidence_hash": "evidence-52032-52079-node-a",
            "signature_hex": "signed-vote-node-a",
        },
    });
    sender
        .send_to(
            serde_json::to_vec(&vote)
                .expect("encode delayed lineage vote")
                .as_slice(),
            addr_b,
        )
        .expect("send delayed lineage vote");
    thread::sleep(Duration::from_millis(20));
    let received = receiver
        .drain_messages()
        .expect("drain delayed lineage votes");
    assert_eq!(
        received.len(),
        1,
        "typed validator lineage vote must reach ingestion before H→C quorum aggregation; received={received:?}"
    );
}
