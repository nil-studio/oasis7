#[cfg(test)]
use std::collections::HashSet;
use std::time::Duration;

use libp2p::PeerId;
#[cfg(test)]
use oasis7_net::{PeerManagerHealthIssue, PeerManagerHealthStatus, PeerManagerPeerHealth};
use oasis7_net::{world_error_is_missing_handler, world_error_is_retryable_connection_gap};
use oasis7_proto::distributed::{DistributedErrorCode, ErrorResponse};
use oasis7_proto::distributed_dht::PeerDiscoverySource;
use oasis7_proto::network_failure::{FailureCause, FailureOrigin, NetworkFailure};
use oasis7_proto::world_error::WorldError;

use crate::replication::REPLICATION_FETCH_COMMIT_PROTOCOL;

pub(super) fn decode_error_response(payload: &[u8]) -> Option<ErrorResponse> {
    serde_cbor::from_slice(payload).ok()
}

pub(super) fn replication_discovery_source_label(source: PeerDiscoverySource) -> String {
    match source {
        PeerDiscoverySource::StaticBootstrap => "static_bootstrap".to_string(),
        PeerDiscoverySource::Dht => "dht".to_string(),
        PeerDiscoverySource::Rendezvous => "rendezvous".to_string(),
        PeerDiscoverySource::PeerExchange => "peer_exchange".to_string(),
        PeerDiscoverySource::Manual => "manual".to_string(),
    }
}

pub(super) fn replication_peer_health_status_label(
    status: oasis7_net::PeerManagerHealthStatus,
) -> String {
    match status {
        oasis7_net::PeerManagerHealthStatus::Active => "active".to_string(),
        oasis7_net::PeerManagerHealthStatus::Candidate => "candidate".to_string(),
        oasis7_net::PeerManagerHealthStatus::Suspect => "suspect".to_string(),
        oasis7_net::PeerManagerHealthStatus::Blocked => "blocked".to_string(),
    }
}

pub(super) fn replication_peer_health_issue_label(
    issue: oasis7_net::PeerManagerHealthIssue,
) -> String {
    match issue {
        oasis7_net::PeerManagerHealthIssue::DiscoveryIndependenceUnverified => {
            "discovery_independence_unverified".to_string()
        }
        oasis7_net::PeerManagerHealthIssue::MissingPeerRecord => "missing_peer_record".to_string(),
        oasis7_net::PeerManagerHealthIssue::SingleSourceDiscovery {
            observed_sources,
            required_sources,
        } => format!(
            "single_source_discovery observed={observed_sources} required={required_sources}"
        ),
        oasis7_net::PeerManagerHealthIssue::InsufficientActiveDiscoverySources {
            observed_sources,
            required_sources,
        } => format!(
            "insufficient_active_discovery_sources observed={observed_sources} required={required_sources}"
        ),
        oasis7_net::PeerManagerHealthIssue::Ipv4SubnetConcentration {
            subnet,
            peers_in_bucket,
            active_peer_count,
            limit_per_mille,
        } => format!(
            "ipv4_subnet_concentration subnet={subnet} peers_in_bucket={peers_in_bucket} active_peer_count={active_peer_count} limit_per_mille={limit_per_mille}"
        ),
        oasis7_net::PeerManagerHealthIssue::Ipv4SubnetActivePeerLimit {
            subnet,
            peers_in_bucket,
            active_peer_count,
            max_active_peers,
        } => format!(
            "ipv4_subnet_active_peer_limit subnet={subnet} peers_in_bucket={peers_in_bucket} active_peer_count={active_peer_count} max_active_peers={max_active_peers}"
        ),
        oasis7_net::PeerManagerHealthIssue::RelayDomainConcentration {
            relay_domain,
            peers_in_bucket,
            active_peer_count,
            limit_per_mille,
        } => format!(
            "relay_domain_concentration relay_domain={relay_domain} peers_in_bucket={peers_in_bucket} active_peer_count={active_peer_count} limit_per_mille={limit_per_mille}"
        ),
        oasis7_net::PeerManagerHealthIssue::OperatorConcentration {
            source_operator,
            peers_in_bucket,
            active_peer_count,
            limit_per_mille,
        } => format!(
            "operator_concentration source_operator={source_operator} peers_in_bucket={peers_in_bucket} active_peer_count={active_peer_count} limit_per_mille={limit_per_mille}"
        ),
        oasis7_net::PeerManagerHealthIssue::AsnConcentration {
            source_asn,
            peers_in_bucket,
            active_peer_count,
            limit_per_mille,
        } => format!(
            "asn_concentration source_asn={source_asn} peers_in_bucket={peers_in_bucket} active_peer_count={active_peer_count} limit_per_mille={limit_per_mille}"
        ),
        oasis7_net::PeerManagerHealthIssue::RelayBudgetExceeded {
            relayed_active_peers,
            active_peer_count,
            limit_per_mille,
        } => format!(
            "relay_budget_exceeded relayed_active_peers={relayed_active_peers} active_peer_count={active_peer_count} limit_per_mille={limit_per_mille}"
        ),
    }
}

pub(super) fn peer_error_indicates_unsupported_protocol(err: &WorldError) -> bool {
    world_error_is_missing_handler(err) && !world_error_is_retryable_connection_gap(err)
}

pub(super) fn peer_error_indicates_protocol_retry_cooldown(
    protocol: &str,
    err: &WorldError,
) -> bool {
    peer_error_indicates_unsupported_protocol(err)
        || peer_error_indicates_fetch_commit_not_found_retry_cooldown(protocol, err)
}

pub(super) fn peer_error_indicates_transport_retry_cooldown(err: &WorldError) -> bool {
    peer_error_indicates_retryable_connection_gap(err)
}

pub(super) fn peer_error_indicates_fetch_commit_not_found_retry_cooldown(
    protocol: &str,
    err: &WorldError,
) -> bool {
    if protocol != REPLICATION_FETCH_COMMIT_PROTOCOL {
        return false;
    }

    match err.diagnostic_source() {
        WorldError::NetworkRequestFailed { code, .. } => {
            matches!(code, DistributedErrorCode::ErrNotFound)
        }
        _ => false,
    }
}

pub(super) fn peer_error_indicates_retryable_connection_gap(err: &WorldError) -> bool {
    world_error_is_retryable_connection_gap(err)
}

pub(super) fn replication_request_budget_exhausted(
    protocol: &str,
    budget: Duration,
    last_error: Option<WorldError>,
) -> WorldError {
    let mut facts = last_error
        .as_ref()
        .map(|err| err.network_failure(Some(protocol)))
        .unwrap_or_else(|| {
            NetworkFailure::observed(
                FailureOrigin::ProviderRouting,
                FailureCause::Unknown,
                Some(protocol),
            )
        });
    // The cumulative deadline must not erase the last typed timeout/denial.
    facts.requested_protocol = Some(protocol.to_owned());
    WorldError::NetworkProtocolUnavailable {
        protocol: format!(
            "libp2p-replication request budget exhausted protocol={} budget_ms={} last_error={:?}",
            protocol,
            budget.as_millis(),
            last_error
        ),
    }
    .with_network_failure(facts)
}

pub(super) fn rotated_peers(peers: &[PeerId], cursor: usize) -> Vec<PeerId> {
    if peers.is_empty() {
        return Vec::new();
    }
    let start = cursor % peers.len();
    peers[start..]
        .iter()
        .chain(peers[..start].iter())
        .copied()
        .collect()
}

#[cfg(test)]
pub(super) fn dedup_sorted_peers(mut peers: Vec<PeerId>) -> Vec<PeerId> {
    peers.sort_by_key(|peer| peer.to_string());
    peers.dedup();
    peers
}

#[cfg(test)]
pub(super) fn blocked_peers_from_healths(healths: &[PeerManagerPeerHealth]) -> HashSet<PeerId> {
    healths
        .iter()
        .filter(|health| peer_is_request_blocked(health))
        .filter_map(|health| health.peer_id.parse::<PeerId>().ok())
        .collect()
}

#[cfg(test)]
pub(super) fn soft_deprioritized_peers_from_healths(
    healths: &[PeerManagerPeerHealth],
) -> HashSet<PeerId> {
    healths
        .iter()
        .filter(|health| peer_is_soft_deprioritized_for_requests(health))
        .filter_map(|health| health.peer_id.parse::<PeerId>().ok())
        .collect()
}

#[cfg(test)]
pub(super) fn peer_is_request_blocked(health: &PeerManagerPeerHealth) -> bool {
    matches!(health.status, PeerManagerHealthStatus::Blocked)
        && !health.issues.is_empty()
        && !health.issues.iter().all(issue_is_soft_bootstrap_constraint)
}

#[cfg(test)]
pub(super) fn peer_is_soft_deprioritized_for_requests(health: &PeerManagerPeerHealth) -> bool {
    matches!(health.status, PeerManagerHealthStatus::Blocked)
        && !health.issues.is_empty()
        && health.issues.iter().all(issue_is_soft_bootstrap_constraint)
        && health
            .issues
            .iter()
            .any(|issue| matches!(issue, PeerManagerHealthIssue::MissingPeerRecord))
}

#[cfg(test)]
pub(super) fn issue_is_soft_bootstrap_constraint(issue: &PeerManagerHealthIssue) -> bool {
    matches!(
        issue,
        PeerManagerHealthIssue::MissingPeerRecord
            | PeerManagerHealthIssue::DiscoveryIndependenceUnverified
            | PeerManagerHealthIssue::InsufficientActiveDiscoverySources { .. }
            | PeerManagerHealthIssue::SingleSourceDiscovery { .. }
    )
}

#[cfg(test)]
pub(super) fn request_candidate_peers(
    peers: Vec<PeerId>,
    healths: &[PeerManagerPeerHealth],
) -> Vec<PeerId> {
    let blocked_peers = blocked_peers_from_healths(healths);
    let soft_deprioritized_peers = soft_deprioritized_peers_from_healths(healths);
    let preferred = peers
        .iter()
        .copied()
        .filter(|peer_id| {
            !blocked_peers.contains(peer_id) && !soft_deprioritized_peers.contains(peer_id)
        })
        .collect::<Vec<_>>();
    if !preferred.is_empty() {
        return preferred;
    }
    peers
        .into_iter()
        .filter(|peer_id| !blocked_peers.contains(peer_id))
        .collect()
}

#[cfg(test)]
pub(super) fn active_transport_peers_from_healths(
    healths: &[PeerManagerPeerHealth],
) -> Vec<PeerId> {
    let peers = healths
        .iter()
        .filter(|health| health.active_path_kind.is_some())
        .filter_map(|health| health.peer_id.parse::<PeerId>().ok())
        .collect();
    let peers = dedup_sorted_peers(peers);
    request_candidate_peers(peers, healths)
}

#[cfg(test)]
pub(super) fn connected_or_active_transport_peers(
    connected_peers: Vec<PeerId>,
    healths: &[PeerManagerPeerHealth],
) -> Vec<PeerId> {
    let connected_peers = dedup_sorted_peers(connected_peers);
    let admissible_connected_peers = request_candidate_peers(connected_peers.clone(), healths);
    if !admissible_connected_peers.is_empty() {
        return admissible_connected_peers;
    }
    if !connected_peers.is_empty() {
        return Vec::new();
    }
    active_transport_peers_from_healths(healths)
}
