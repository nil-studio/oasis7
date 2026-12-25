use super::*;

#[test]
fn only_relay_addrs_allow_immediate_relay_hops_and_owner_destination() {
    let owner = PeerId::random();
    let relay = PeerId::random();
    let wrong_owner = PeerId::random();
    let relay_prefix = format!("/dns4/relay.example/tcp/443/p2p/{relay}");

    assert!(
        validate_record_path(
            &format!("{relay_prefix}/p2p-circuit/p2p/{owner}"),
            owner,
            true,
        )
        .is_ok()
    );
    assert!(validate_record_path(&format!("{relay_prefix}/p2p-circuit"), owner, true).is_ok());
    assert_receiver_floor_path_err(
        &validate_record_path(
            &format!("{relay_prefix}/p2p-circuit/p2p/{wrong_owner}"),
            owner,
            true,
        ),
        "validate_record_path( &format!(\"{relay_prefix}/p2p-circuit/p2p/{wrong...",
    );
    assert_receiver_floor_path_err(
        &validate_record_path(&format!("{relay_prefix}/udp/443"), owner, true),
        "validate_record_path(&format!(\"{relay_prefix}/udp/443\"), owner, true,)",
    );
    assert_receiver_floor_path_err(
        &validate_record_path(
            &format!("/ip4/192.0.2.1/tcp/443/p2p/{wrong_owner}"),
            owner,
            false,
        ),
        "validate_record_path( &format!(\"/ip4/192.0.2.1/tcp/443/p2p/{wrong_own...",
    );
    assert_receiver_floor_path_err(
        &validate_record_path(
            &format!("{relay_prefix}/p2p-circuit/p2p/{owner}"),
            owner,
            false,
        ),
        "validate_record_path( &format!(\"{relay_prefix}/p2p-circuit/p2p/{owner...",
    );
}

fn assert_receiver_floor_path_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
