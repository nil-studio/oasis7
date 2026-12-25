use oasis7_net_core::{Libp2pTrafficMetricsSnapshot, TrafficMetricsSource};
use oasis7_node_types::GossipTrafficMetricsSnapshot;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct ChainTrafficStatus {
    pub udp_gossip: Option<GossipTrafficMetricsSnapshot>,
    pub libp2p_replication: Libp2pTrafficMetricsSnapshot,
}

pub fn build_chain_traffic_status(
    replication_network: &impl TrafficMetricsSource,
    udp_gossip: Option<GossipTrafficMetricsSnapshot>,
) -> ChainTrafficStatus {
    ChainTrafficStatus {
        udp_gossip,
        libp2p_replication: replication_network.traffic_metrics_snapshot(),
    }
}
