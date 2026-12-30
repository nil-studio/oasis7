//! V4 private reads use current World authorization, separately from the
//! historical World whose projection is published.
#[cfg(unix)]
use super::ledger_tests::{cas, fixture, open};
#[cfg(unix)]
use super::*;
#[cfg(unix)]
use crate::formal_bft_fixed_read_http::{
    FormalBftFixedReadHttpService, FormalBftFixedReadPublication,
};
#[cfg(unix)]
use oasis7_client_api::{
    world_service::{FormalBftHeaderReadTargetV4, SignedReadRequest},
    world_service_wire::AgentSignerDelegationChangeV1,
};
#[cfg(unix)]
use oasis7_game_client_formal::{
    FormalBftHeaderReadClientConfigV4, FormalBftHeaderReadClientV4, WorldServiceClientError,
};
#[cfg(unix)]
use std::{
    net::{SocketAddr, TcpListener},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

#[cfg(unix)]
pub(in super::super) const AGENT_ID: &str = "agent-private";
#[cfg(unix)]
pub(in super::super) const OWNER_BINDING: &str = "owner-private";
#[cfg(unix)]
pub(in super::super) const PRIVATE_SCOPE: &str = "agent:agent-private";

#[cfg(unix)]
pub(in super::super) trait PrivateReadClient: Send + 'static {
    fn read_scope_and_height(self) -> Result<(String, u64), WorldServiceClientError>;
}

#[cfg(unix)]
impl PrivateReadClient for FormalBftHeaderReadClientV4 {
    fn read_scope_and_height(self) -> Result<(String, u64), WorldServiceClientError> {
        self.read::<serde_json::Value>().map(|page| {
            (
                page.response().scope_id.clone(),
                page.response().head.height,
            )
        })
    }
}

#[cfg(unix)]
pub(in super::super) struct PrivateAuthKeys {
    pub(in super::super) owner_private_hex: String,
    pub(in super::super) delegate_private_hex: String,
    pub(in super::super) owner_public: String,
    pub(in super::super) delegate_public: String,
}

#[cfg(unix)]
impl PrivateAuthKeys {
    pub(in super::super) fn new() -> Self {
        let owner_private = fixtures::key(120);
        let delegate_private = fixtures::key(121);
        Self {
            owner_private_hex: hex::encode(owner_private.to_bytes()),
            delegate_private_hex: hex::encode(delegate_private.to_bytes()),
            owner_public: hex::encode(owner_private.verifying_key().to_bytes()),
            delegate_public: hex::encode(delegate_private.verifying_key().to_bytes()),
        }
    }

    pub(in super::super) fn setup_fn(&self) -> impl FnOnce(&mut RuntimeWorld) {
        let setup_owner_private = self.owner_private_hex.clone();
        let setup_owner_public = self.owner_public.clone();
        let setup_delegate_public = self.delegate_public.clone();
        move |world| {
            world.submit_action(Action::RegisterAgent {
                agent_id: AGENT_ID.into(),
                pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
            });
            world.submit_action(Action::ClaimStarterOc {
                agent_id: AGENT_ID.into(),
                player_id: OWNER_BINDING.into(),
                public_key: Some(setup_owner_public.clone()),
            });
            world
                .step()
                .expect("execute real agent registration and owner claim");
            assert!(world.state().agents.contains_key(AGENT_ID));
            assert_eq!(
                world
                    .current_agent_owner(AGENT_ID)
                    .and_then(|owner| owner.public_key),
                Some(setup_owner_public)
            );
            world
                .install_capability_agent_identity(AGENT_ID, OWNER_BINDING, 1)
                .expect("journal the canonical agent owner identity");
            let delegation = signed_delegation(
                world,
                &setup_owner_private,
                &setup_delegate_public,
                1,
                1,
                false,
            );
            world
                .apply_agent_signer_delegation(&delegation)
                .expect("journal the owner-authorized delegate");
        }
    }
}

#[cfg(unix)]
pub(in super::super) fn run_private_auth_thread(case: fn()) {
    thread::Builder::new()
        .name("formal-bft-private-auth".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(case)
        .unwrap()
        .join()
        .unwrap();
}

#[cfg(unix)]
pub(in super::super) fn verify_private_delegation_hold_and_revocation<P, C>(
    publication: P,
    committed_world: &RuntimeWorld,
    expected_height: u64,
    keys: &PrivateAuthKeys,
    make_client: impl Fn(SocketAddr, &str, &str) -> C,
) where
    P: FormalBftFixedReadPublication,
    C: PrivateReadClient,
{
    let service_key = fixtures::key(122);
    let service_public = hex::encode(service_key.verifying_key().to_bytes());
    let current_authorization = Arc::new(Mutex::new(committed_world.clone()));
    let (entered_tx, entered_rx) = mpsc::sync_channel(1);
    let (resume_tx, resume_rx) = mpsc::channel();
    let service = Arc::new(
        FormalBftFixedReadHttpService::new(
            publication,
            service_key,
            Some(Arc::clone(&current_authorization)),
        )
        .with_private_release_pause(entered_tx, resume_rx),
    );
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let bind = reservation.local_addr().unwrap();
    drop(reservation);
    let mut server = service.serve_loopback(bind).unwrap();

    let paused_client = make_client(bind, &service_public, &keys.delegate_private_hex);
    let first_read = thread::spawn(move || paused_client.read_scope_and_height());
    entered_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("private response was signed before the authorization lock was released");
    assert!(
        current_authorization.try_lock().is_err(),
        "the current authorization World must remain locked through response release"
    );
    assert!(
        !first_read.is_finished(),
        "the private response must not reach the client before the auth lock is released"
    );
    resume_tx.send(()).unwrap();
    let (scope_id, head_height) = first_read
        .join()
        .expect("private read thread must return")
        .expect("the currently delegated reader receives the fixed cut");
    assert_eq!(scope_id, PRIVATE_SCOPE);
    assert_eq!(head_height, expected_height);

    // Contention is fail-closed and visible as an authenticated 503.
    let busy_client = make_client(bind, &service_public, &keys.delegate_private_hex);
    let held = current_authorization.lock().unwrap();
    assert_http_status(busy_client.read_scope_and_height(), 503);
    drop(held);

    // Revoke the delegation in the actual current World. The historical
    // publication remains readable by the owner, but cannot revive the
    // delegate that was authorized when that history was produced.
    let revoked = signed_delegation(
        &current_authorization.lock().unwrap(),
        &keys.owner_private_hex,
        &keys.delegate_public,
        2,
        2,
        true,
    );
    current_authorization
        .lock()
        .unwrap()
        .apply_agent_signer_delegation(&revoked)
        .expect("journal current delegation revocation");
    let revoked_client = make_client(bind, &service_public, &keys.delegate_private_hex);
    assert_http_status(revoked_client.read_scope_and_height(), 403);

    let owner_client = make_client(bind, &service_public, &keys.owner_private_hex);
    let (owner_scope, _) = owner_client.read_scope_and_height().unwrap();
    assert_eq!(owner_scope, PRIVATE_SCOPE);
    server.stop().unwrap();
}

#[test]
#[cfg(unix)]
fn wire3_formal_read_v4_private_read_holds_and_rechecks_the_current_delegation() {
    run_private_auth_thread(private_auth_case);
}

#[cfg(unix)]
fn private_auth_case() {
    let keys = PrivateAuthKeys::new();
    let h = qualified_handoff_v3_with_setup(keys.setup_fn());
    assert_eq!(h.world.state().time, 1);

    // Actual ordinary private input is retained by the distinct durable ledger.
    let prefix = fixture(&h);
    let tip = prefix.entries().last().unwrap();
    let exact_target = FormalBftHeaderReadTargetV4 {
        height: tip.certificate.execution_commitment.height,
        header_id: tip.certificate.header.block_id().unwrap(),
    };
    let durable = Scratch::new();
    let store = cas(durable.path());
    let cut = open(&h, durable.path(), &store, true)
        .unwrap()
        .install_prefix(&prefix, exact_target.height, &exact_target.header_id)
        .unwrap();
    assert_eq!(cut.world().state().time, exact_target.height);
    let publication =
        oasis7_world_service::formal_bft_header_read_service::FormalBftHeaderReadPublicationV4::new(
            oasis7_world_service::formal_bft_header_read_service::FormalBftHeaderReadPublicationInputV4 {
                handoff_anchor: h.anchor.clone(),
                target_config: h.target.clone(),
                exact_target: exact_target.clone(),
                certified_prefix: cut.certified_prefix(),
                committed_world: cut.world(),
                result_tree: cut.result_tree(),
            },
        )
        .expect("publish the independently replayed durable cut");

    verify_private_delegation_hold_and_revocation(
        publication,
        cut.world(),
        exact_target.height,
        &keys,
        |bind, service_public, reader_private| {
            private_client(
                &h,
                bind,
                service_public,
                reader_private,
                exact_target.clone(),
                PRIVATE_SCOPE,
            )
        },
    );
}

#[cfg(unix)]
fn private_client(
    h: &QualifiedH<BftProfileTargetV2>,
    bind: SocketAddr,
    service_public_key: &str,
    reader_private_key: &str,
    exact_target: FormalBftHeaderReadTargetV4,
    scope_id: &str,
) -> FormalBftHeaderReadClientV4 {
    FormalBftHeaderReadClientV4::new(
        FormalBftHeaderReadClientConfigV4 {
            endpoint: format!("http://{bind}"),
            trusted_service_public_key: service_public_key.into(),
            read_private_key_hex: reader_private_key.into(),
            timeout: Duration::from_secs(3),
            scope_id: scope_id.into(),
            exact_target,
        },
        h.anchor.clone(),
        h.target.clone(),
    )
    .unwrap()
}

#[cfg(unix)]
fn signed_delegation(
    world: &RuntimeWorld,
    owner_private_key: &str,
    delegate_public_key: &str,
    generation: u64,
    nonce: u64,
    revoked: bool,
) -> SignedReadRequest<AgentSignerDelegationChangeV1> {
    let binding = world.current_cognition_runtime_binding().unwrap();
    oasis7_world_service::authority::sign_read_request(
        "delegation",
        AgentSignerDelegationChangeV1 {
            world_id: binding.world_id,
            branch_id: binding.branch_id,
            agent_id: AGENT_ID.into(),
            owner_binding: OWNER_BINDING.into(),
            agent_identity_generation: 1,
            generation,
            delegate_public_key: delegate_public_key.into(),
            revoked,
            nonce,
        },
        owner_private_key,
    )
    .unwrap()
}

#[cfg(unix)]
fn assert_http_status<T>(result: Result<T, WorldServiceClientError>, expected: u16) {
    match result {
        Err(WorldServiceClientError::Rejected { status, .. }) => assert_eq!(status, expected),
        Err(error) => panic!("expected HTTP {expected}, got {error}"),
        Ok(_) => panic!("unexpected successful private read; expected HTTP {expected}"),
    }
}
