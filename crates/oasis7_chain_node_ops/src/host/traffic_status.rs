use oasis7_net::Libp2pTrafficMetricsSnapshot;
use oasis7_node::GossipTrafficMetricsSnapshot;
use oasis7_node_network::Libp2pReplicationNetwork;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct ChainTrafficStatus {
    pub udp_gossip: Option<GossipTrafficMetricsSnapshot>,
    pub libp2p_replication: Libp2pTrafficMetricsSnapshot,
}

pub fn build_chain_traffic_status(
    replication_network: &Libp2pReplicationNetwork,
    udp_gossip: Option<GossipTrafficMetricsSnapshot>,
) -> ChainTrafficStatus {
    ChainTrafficStatus {
        udp_gossip,
        libp2p_replication: replication_network.traffic_metrics_snapshot(),
    }
}
