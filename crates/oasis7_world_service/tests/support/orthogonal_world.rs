//! Shared real registered World fixture for unit and external socket consumers.
use ed25519_dalek::SigningKey;
use oasis7_proto::orthogonal_intent::*;
use oasis7_runtime::{Action, CapabilityAuthorizationEvent, ChainResourceDerivationContext, World};
pub(crate) fn replay(world: &mut World, event: CapabilityAuthorizationEvent) {
    let snapshot = world.snapshot();
    let mut journal = world.journal().clone();
    journal.append(oasis7_runtime::WorldEvent {
        id: snapshot.last_event_id + 1,
        time: snapshot.state.time,
        caused_by: None,
        body: oasis7_runtime::WorldEventBody::CapabilityAuthorization(event),
    });
    *world = World::from_snapshot(snapshot, journal).unwrap();
}
pub(crate) fn registered_world(scope: u64, expiry: u64) -> (World, SessionDelegationCert) {
    let master = SigningKey::from_bytes(&[7; 32]);
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "owner".into(),
        pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
    });
    world.step().unwrap();
    let mut state = world.state().clone();
    state.starter_oc_claims.insert(
        "owner".into(),
        oasis7_world_state::gameplay_state::StarterOcClaimState {
            agent_id: "owner".into(),
            player_id: "player".into(),
            public_key: Some(hex::encode(master.verifying_key().to_bytes())),
            ..Default::default()
        },
    );
    let world = World::new_with_state(state);
    let snapshot = world.snapshot_with_chain_resource_context(
        ChainResourceDerivationContext {
            world_id: "world",
            chain_id: "test",
            genesis_ref: Some("genesis"),
            created_at_height: 0,
            manifest_height: 0,
            commit_block_hash: None,
            tick: 0,
        },
        "fixture",
        "fixture",
    );
    let mut world = World::from_snapshot(snapshot, world.journal().clone()).unwrap();
    world
        .install_capability_agent_identity("owner", "player", 1)
        .unwrap();
    let mut cert = SessionDelegationCert {
        world_id: world_wire_id("world", "genesis"),
        actor_id: master.verifying_key().to_bytes(),
        session_pubkey: SigningKey::from_bytes(&[8; 32]).verifying_key().to_bytes(),
        session_epoch: 0,
        issued_at_tick: 0,
        expires_at_tick: expiry,
        allowed_scope_mask: scope,
        max_quota_spend: 10,
        master_signature: [0; 64],
    };
    cert.sign(&master).unwrap();
    replay(
        &mut world,
        CapabilityAuthorizationEvent::SessionDelegationRegistered {
            certificate_bytes: cert.encode(),
            host_tick: 1,
        },
    );
    (world, cert)
}
