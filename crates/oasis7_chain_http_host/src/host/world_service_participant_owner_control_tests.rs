use super::*;
use oasis7_client_api::world_service::participant_discovery::ParticipantOwnerViewProfileV1;

#[test]
fn guarded_actual_compact_read_rejects_before_any_world_read() {
    let root = std::env::temp_dir().join(format!(
        "oasis7-guarded-owner-no-read-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    assert!(!root.exists());
    let runtime = Arc::new(Mutex::new(NodeRuntime::new(
        oasis7_node::NodeConfig::new("node", "world", oasis7_node::NodeRole::Sequencer).unwrap(),
    )));
    let signer = FeedbackSubmitSigner {
        private_key_hex: "09".repeat(32),
        public_key_hex: "ab".repeat(32),
    };
    let guarded = crate::controlled_live_config::GuardedReadAuthority::from_verified(
        oasis7_distfs::controlled_authority::replicated_protocol::HeadAnchor {
            position: 0,
            decision_hash: "test-anchor".into(),
            qualified: false,
        },
        "test-configuration".into(),
    );
    let service = Service {
        restore_context: world_service_read::RestoreContext::default(),
        records: &root,
        storage: &root,
        identity: WorldIdentity {
            world_id: "world".into(),
            genesis_digest: "genesis".into(),
        },
        signer: &signer,
        runtime: &runtime,
        guarded: Some((&root, &guarded)),
    };
    let mut req = crate::world_service_api::owner_view_sample();
    req.response_profile = Some(ParticipantOwnerViewProfileV1::OwnerControlV1);
    assert_eq!(
        read(&service, &req).unwrap_err(),
        "bounded owner control requires ordinary service profile"
    );
    assert!(!root.exists());
}
