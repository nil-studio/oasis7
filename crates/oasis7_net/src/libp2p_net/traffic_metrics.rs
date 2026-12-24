use std::sync::{Arc, Mutex};

use libp2p::kad;
use libp2p::relay;
use libp2p::rendezvous;
use libp2p::request_response;
use libp2p::swarm::SwarmEvent;

use super::swarm_behaviour::BehaviourEvent;
use super::wire_bytes::{
    Libp2pWireByteSnapshot, SharedLibp2pWireByteCounters, snapshot_wire_byte_counters,
};

pub(super) use oasis7_net_core::diagnostics::Libp2pTrafficMetricsSnapshot;
use oasis7_net_core::diagnostics::{
    TrafficLaneMetricsSnapshot, WireByteDirectionMetricsSnapshot, WireByteLaneMetricsSnapshot,
};

pub(crate) type SharedLibp2pTrafficMetrics = Arc<Mutex<Libp2pTrafficMetricsSnapshot>>;

pub(crate) fn init_shared_traffic_metrics() -> SharedLibp2pTrafficMetrics {
    Arc::new(Mutex::new(Libp2pTrafficMetricsSnapshot::default()))
}

pub(crate) fn snapshot_traffic_metrics(
    metrics: &SharedLibp2pTrafficMetrics,
    wire_byte_counters: &SharedLibp2pWireByteCounters,
) -> Libp2pTrafficMetricsSnapshot {
    let mut snapshot = metrics
        .lock()
        .map(|locked| locked.clone())
        .unwrap_or_else(|_| Libp2pTrafficMetricsSnapshot {
            scope: "application_payload_with_substream_wire_bytes_degraded".to_string(),
            ..Libp2pTrafficMetricsSnapshot::default()
        });
    let wire_snapshot = snapshot_wire_byte_counters(wire_byte_counters);
    snapshot.wire_totals = wire_lane_from_snapshot(wire_snapshot);
    snapshot.control_plane.wire_bytes =
        subtract_payload_from_wire(&snapshot.wire_totals, &snapshot.totals);
    snapshot
}

pub(crate) fn record_gossip_outbound(
    metrics: &SharedLibp2pTrafficMetrics,
    topic: &str,
    payload_bytes: usize,
) {
    record_traffic(
        metrics,
        TrafficFamily::Gossip,
        TrafficDirection::Outbound,
        Some(topic),
        None,
        payload_bytes,
    );
}

pub(crate) fn record_gossip_inbound(
    metrics: &SharedLibp2pTrafficMetrics,
    topic: &str,
    payload_bytes: usize,
) {
    record_traffic(
        metrics,
        TrafficFamily::Gossip,
        TrafficDirection::Inbound,
        Some(topic),
        None,
        payload_bytes,
    );
}

pub(crate) fn record_request_outbound(
    metrics: &SharedLibp2pTrafficMetrics,
    protocol: &str,
    payload_bytes: usize,
) {
    record_traffic(
        metrics,
        TrafficFamily::Request,
        TrafficDirection::Outbound,
        None,
        Some(protocol),
        payload_bytes,
    );
}

pub(crate) fn record_request_inbound(
    metrics: &SharedLibp2pTrafficMetrics,
    protocol: &str,
    payload_bytes: usize,
) {
    record_traffic(
        metrics,
        TrafficFamily::Request,
        TrafficDirection::Inbound,
        None,
        Some(protocol),
        payload_bytes,
    );
}

pub(crate) fn record_response_outbound(
    metrics: &SharedLibp2pTrafficMetrics,
    protocol: &str,
    payload_bytes: usize,
) {
    record_traffic(
        metrics,
        TrafficFamily::Response,
        TrafficDirection::Outbound,
        None,
        Some(protocol),
        payload_bytes,
    );
}

pub(crate) fn record_response_inbound(
    metrics: &SharedLibp2pTrafficMetrics,
    protocol: &str,
    payload_bytes: usize,
) {
    record_traffic(
        metrics,
        TrafficFamily::Response,
        TrafficDirection::Inbound,
        None,
        Some(protocol),
        payload_bytes,
    );
}

pub(crate) fn record_control_plane_event(metrics: &SharedLibp2pTrafficMetrics, kind: &str) {
    let Ok(mut snapshot) = metrics.lock() else {
        return;
    };
    snapshot.control_plane.total_events = snapshot.control_plane.total_events.saturating_add(1);
    let entry = snapshot
        .control_plane
        .by_kind
        .entry(kind.to_string())
        .or_insert(0);
    *entry = entry.saturating_add(1);
}

pub(crate) fn classify_control_plane_event(
    event: &SwarmEvent<BehaviourEvent>,
) -> Option<&'static str> {
    match event {
        SwarmEvent::Behaviour(BehaviourEvent::RequestResponse(
            request_response::Event::OutboundFailure { .. },
        )) => Some("request_response.outbound_failure"),
        SwarmEvent::Behaviour(BehaviourEvent::RequestResponse(
            request_response::Event::InboundFailure { .. },
        )) => Some("request_response.inbound_failure"),
        SwarmEvent::Behaviour(BehaviourEvent::Kademlia(kad::Event::OutboundQueryProgressed {
            ..
        })) => Some("kademlia.outbound_query_progressed"),
        SwarmEvent::Behaviour(BehaviourEvent::Kademlia(kad::Event::RoutingUpdated { .. })) => {
            Some("kademlia.routing_updated")
        }
        SwarmEvent::Behaviour(BehaviourEvent::Autonat(_)) => Some("autonat.event"),
        SwarmEvent::Behaviour(BehaviourEvent::RelayClient(
            relay::client::Event::ReservationReqAccepted { .. },
        )) => Some("relay_client.reservation_accepted"),
        SwarmEvent::Behaviour(BehaviourEvent::RelayClient(
            relay::client::Event::OutboundCircuitEstablished { .. },
        )) => Some("relay_client.outbound_circuit_established"),
        SwarmEvent::Behaviour(BehaviourEvent::RelayClient(
            relay::client::Event::InboundCircuitEstablished { .. },
        )) => Some("relay_client.inbound_circuit_established"),
        SwarmEvent::Behaviour(BehaviourEvent::Dcutr(_)) => Some("dcutr.event"),
        SwarmEvent::Behaviour(BehaviourEvent::RendezvousClient(
            super::rendezvous_client::Event::Registered { .. },
        )) => Some("rendezvous_client.registered"),
        SwarmEvent::Behaviour(BehaviourEvent::RendezvousClient(
            super::rendezvous_client::Event::RegisterFailed { .. },
        )) => Some("rendezvous_client.register_failed"),
        SwarmEvent::Behaviour(BehaviourEvent::RendezvousClient(
            super::rendezvous_client::Event::Discovered { .. },
        )) => Some("rendezvous_client.discovered"),
        SwarmEvent::Behaviour(BehaviourEvent::RendezvousClient(
            super::rendezvous_client::Event::DiscoverFailed { .. },
        )) => Some("rendezvous_client.discover_failed"),
        SwarmEvent::Behaviour(BehaviourEvent::RendezvousClient(
            super::rendezvous_client::Event::Expired { .. },
        )) => Some("rendezvous_client.expired"),
        SwarmEvent::Behaviour(BehaviourEvent::RendezvousServer(
            rendezvous::server::Event::PeerNotRegistered { .. },
        )) => Some("rendezvous_server.peer_not_registered"),
        SwarmEvent::NewExternalAddrCandidate { .. } => {
            Some("transport.new_external_addr_candidate")
        }
        SwarmEvent::ExternalAddrConfirmed { .. } => Some("transport.external_addr_confirmed"),
        SwarmEvent::ExternalAddrExpired { .. } => Some("transport.external_addr_expired"),
        SwarmEvent::NewListenAddr { .. } => Some("transport.new_listen_addr"),
        SwarmEvent::ExpiredListenAddr { .. } => Some("transport.expired_listen_addr"),
        SwarmEvent::ListenerClosed { .. } => Some("transport.listener_closed"),
        SwarmEvent::ConnectionEstablished { .. } => Some("transport.connection_established"),
        SwarmEvent::ConnectionClosed { .. } => Some("transport.connection_closed"),
        SwarmEvent::OutgoingConnectionError { .. } => Some("transport.outgoing_connection_error"),
        SwarmEvent::IncomingConnectionError { .. } => Some("transport.incoming_connection_error"),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum TrafficFamily {
    Gossip,
    Request,
    Response,
}

#[derive(Clone, Copy)]
enum TrafficDirection {
    Inbound,
    Outbound,
}

fn record_traffic(
    metrics: &SharedLibp2pTrafficMetrics,
    family: TrafficFamily,
    direction: TrafficDirection,
    topic: Option<&str>,
    protocol: Option<&str>,
    payload_bytes: usize,
) {
    let Ok(mut snapshot) = metrics.lock() else {
        return;
    };
    let payload_bytes = payload_bytes as u64;
    bump_lane(&mut snapshot.totals, direction, payload_bytes);
    match family {
        TrafficFamily::Gossip => bump_lane(&mut snapshot.gossip, direction, payload_bytes),
        TrafficFamily::Request => bump_lane(&mut snapshot.request, direction, payload_bytes),
        TrafficFamily::Response => bump_lane(&mut snapshot.response, direction, payload_bytes),
    }
    if let Some(topic) = topic {
        bump_lane(
            snapshot.by_topic.entry(topic.to_string()).or_default(),
            direction,
            payload_bytes,
        );
    }
    if let Some(protocol) = protocol {
        bump_lane(
            snapshot
                .by_protocol
                .entry(protocol.to_string())
                .or_default(),
            direction,
            payload_bytes,
        );
    }
}

fn bump_lane(
    lane: &mut TrafficLaneMetricsSnapshot,
    direction: TrafficDirection,
    payload_bytes: u64,
) {
    let counters = match direction {
        TrafficDirection::Inbound => &mut lane.inbound,
        TrafficDirection::Outbound => &mut lane.outbound,
    };
    counters.messages = counters.messages.saturating_add(1);
    counters.payload_bytes = counters.payload_bytes.saturating_add(payload_bytes);
}

fn wire_lane_from_snapshot(snapshot: Libp2pWireByteSnapshot) -> WireByteLaneMetricsSnapshot {
    WireByteLaneMetricsSnapshot {
        inbound: WireByteDirectionMetricsSnapshot {
            bytes: snapshot.inbound_bytes,
        },
        outbound: WireByteDirectionMetricsSnapshot {
            bytes: snapshot.outbound_bytes,
        },
    }
}

fn subtract_payload_from_wire(
    wire: &WireByteLaneMetricsSnapshot,
    payload: &TrafficLaneMetricsSnapshot,
) -> WireByteLaneMetricsSnapshot {
    WireByteLaneMetricsSnapshot {
        inbound: WireByteDirectionMetricsSnapshot {
            bytes: wire
                .inbound
                .bytes
                .saturating_sub(payload.inbound.payload_bytes),
        },
        outbound: WireByteDirectionMetricsSnapshot {
            bytes: wire
                .outbound
                .bytes
                .saturating_sub(payload.outbound.payload_bytes),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::libp2p_net::wire_bytes::{
        init_shared_wire_byte_counters, record_inbound_wire_bytes, record_outbound_wire_bytes,
    };

    #[test]
    fn recorders_accumulate_totals_and_breakdowns() {
        let metrics = init_shared_traffic_metrics();
        let wire_byte_counters = init_shared_wire_byte_counters();
        record_gossip_outbound(&metrics, "aw.smoke", 5);
        record_gossip_inbound(&metrics, "aw.smoke", 7);
        record_request_outbound(&metrics, "/aw/rr/1.0.0/ping", 11);
        record_response_inbound(&metrics, "/aw/rr/1.0.0/ping", 13);
        record_control_plane_event(&metrics, "transport.connection_established");
        record_control_plane_event(&metrics, "transport.connection_established");
        record_control_plane_event(&metrics, "kademlia.routing_updated");
        record_outbound_wire_bytes(&wire_byte_counters, 27);
        record_inbound_wire_bytes(&wire_byte_counters, 31);

        let snapshot = snapshot_traffic_metrics(&metrics, &wire_byte_counters);
        assert_eq!(
            snapshot.scope,
            "application_payload_with_substream_wire_bytes"
        );
        assert!(snapshot.excludes_transport_overhead);
        assert!(snapshot.excludes_kademlia_control_plane);
        assert!(snapshot.excludes_gossipsub_mesh_fanout);
        assert_eq!(snapshot.totals.outbound.messages, 2);
        assert_eq!(snapshot.totals.outbound.payload_bytes, 16);
        assert_eq!(snapshot.totals.inbound.messages, 2);
        assert_eq!(snapshot.totals.inbound.payload_bytes, 20);
        assert_eq!(snapshot.wire_totals.outbound.bytes, 27);
        assert_eq!(snapshot.wire_totals.inbound.bytes, 31);
        assert_eq!(
            snapshot
                .by_topic
                .get("aw.smoke")
                .map(|lane| lane.outbound.payload_bytes),
            Some(5)
        );
        assert_eq!(
            snapshot
                .by_protocol
                .get("/aw/rr/1.0.0/ping")
                .map(|lane| lane.inbound.payload_bytes),
            Some(13)
        );
        assert_eq!(snapshot.control_plane.units, "events");
        assert_eq!(snapshot.control_plane.total_events, 3);
        assert_eq!(
            snapshot.control_plane.wire_scope,
            "substream_wire_bytes_minus_application_payload"
        );
        assert!(snapshot.control_plane.excludes_transport_overhead);
        assert_eq!(snapshot.control_plane.wire_bytes.outbound.bytes, 11);
        assert_eq!(snapshot.control_plane.wire_bytes.inbound.bytes, 11);
        assert_eq!(
            snapshot
                .control_plane
                .by_kind
                .get("transport.connection_established"),
            Some(&2)
        );
        assert_eq!(
            snapshot
                .control_plane
                .by_kind
                .get("kademlia.routing_updated"),
            Some(&1)
        );
    }
}
