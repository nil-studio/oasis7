//! V3 private reads use current World authorization, separately from the
//! historical World whose projection is published.
use super::header_certificate_v3_tests::header_read_private_tests::{
    PRIVATE_SCOPE, PrivateAuthKeys, PrivateReadClient, run_private_auth_thread,
    verify_private_delegation_hold_and_revocation,
};
use super::prefix_ledger_tests::{actual_prefix, open_prefix};
use super::*;
use oasis7_client_api::world_service::FormalBftReadTargetV3;
use oasis7_game_client_formal::{
    FormalBftReadClientConfigV3, FormalBftReadClientV3, WorldServiceClientError,
};
use std::{net::SocketAddr, time::Duration};

impl PrivateReadClient for FormalBftReadClientV3 {
    fn read_scope_and_height(self) -> Result<(String, u64), WorldServiceClientError> {
        self.read::<serde_json::Value>().map(|page| {
            (
                page.response().scope_id.clone(),
                page.response().head.height,
            )
        })
    }
}

#[test]
#[cfg(unix)]
fn v3_private_read_holds_and_rechecks_the_current_delegation() {
    run_private_auth_thread(private_auth_case);
}

fn private_auth_case() {
    let keys = PrivateAuthKeys::new();
    let h = qualified_handoff_with_setup(102, keys.setup_fn());
    assert_eq!(h.world.state().time, 1);

    // The published data is a real durable, three-height cut with empty BFT
    // action lists. Authorization is read from the distinct current World.
    let build = Scratch::new();
    let prefix = actual_prefix(&h, &build);
    assert_eq!(prefix.entries.len(), 3);
    assert!(
        prefix
            .entries
            .iter()
            .all(|entry| { entry.certificate.proposal.block.actions_cbor == [0x80] })
    );
    let tip = prefix.entries.last().unwrap();
    let height = tip.certificate.proposal.block.height;
    let exact_target = FormalBftReadTargetV3 {
        height,
        block_id: tip.certificate.proposal.block.block_id().unwrap(),
    };
    let durable = Scratch::new();
    let cut = open_prefix(&h, &durable, h.reader.clone(), true)
        .unwrap()
        .install_prefix(&prefix, exact_target.height, &exact_target.block_id)
        .unwrap();
    assert_eq!(cut.world().state().time, exact_target.height);
    let publication =
        oasis7_world_service::formal_bft_prefix_read_service::FormalBftReadPublicationV3::new(
            oasis7_world_service::formal_bft_prefix_read_service::FormalBftReadPublicationInputV3 {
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

fn private_client(
    h: &QualifiedH,
    bind: SocketAddr,
    service_public_key: &str,
    reader_private_key: &str,
    exact_target: FormalBftReadTargetV3,
    scope_id: &str,
) -> FormalBftReadClientV3 {
    FormalBftReadClientV3::new(
        FormalBftReadClientConfigV3 {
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
