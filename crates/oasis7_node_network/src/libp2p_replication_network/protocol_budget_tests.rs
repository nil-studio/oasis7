use super::*;
use std::time::Duration;

#[test]
fn libp2p_replication_network_selects_timeout_and_retry_budgets_by_protocol() {
    let network = Libp2pReplicationNetwork::new(Libp2pReplicationNetworkConfig {
        request_timeout: Duration::from_millis(11),
        request_retry_budget: Duration::from_millis(22),
        fetch_blob_request_timeout: Duration::from_millis(333),
        fetch_blob_request_retry_budget: Duration::from_millis(444),
        ..Libp2pReplicationNetworkConfig::default()
    });

    for (protocol, expected_timeout_ms, expected_retry_budget_ms) in [
        ("/aw/node/replication/fetch-blob/1.0.0", 333, 444),
        ("/aw/node/replication/fetch-commit/1.0.0", 30_000, 120_000),
        ("/aw/node/replication/ping", 11, 22),
    ] {
        assert_eq!(
            network.request_timeout_for_protocol(protocol),
            Duration::from_millis(expected_timeout_ms),
            "unexpected request timeout for {protocol}"
        );
        assert_eq!(
            network.request_retry_budget_for_protocol(protocol),
            Duration::from_millis(expected_retry_budget_ms),
            "unexpected retry budget for {protocol}"
        );
    }
}

#[test]
fn libp2p_replication_network_inner_timeout_covers_long_transfer_budgets() {
    assert_eq!(
        request_response_timeout_for_config(&Libp2pReplicationNetworkConfig::default()),
        Duration::from_millis(180_000)
    );

    assert_eq!(
        request_response_timeout_for_config(&Libp2pReplicationNetworkConfig {
            request_retry_budget: Duration::from_millis(22),
            fetch_blob_request_retry_budget: Duration::from_millis(444),
            ..Libp2pReplicationNetworkConfig::default()
        }),
        Duration::from_millis(120_000)
    );

    assert_eq!(
        request_response_timeout_for_config(&Libp2pReplicationNetworkConfig {
            request_retry_budget: Duration::from_millis(22),
            fetch_blob_request_retry_budget: Duration::from_millis(240_000),
            ..Libp2pReplicationNetworkConfig::default()
        }),
        Duration::from_millis(240_000)
    );
}
