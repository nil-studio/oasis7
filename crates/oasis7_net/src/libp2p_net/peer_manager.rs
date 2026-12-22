use super::peer_record_cache::PeerRecordCache;
use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;

use libp2p::PeerId;
use libp2p::multiaddr::Protocol;
use oasis7_proto::distributed_dht::PeerDiscoverySource;
#[cfg(test)]
use oasis7_proto::distributed_dht::SignedPeerRecord;

use super::peer_discovery_observations::DiscoveryObservations;
use super::peer_manager_active_set::ActivePeerSetStats;
use super::transport_paths::{TransportPath, TransportPathKind};

pub use crate::peer_manager_policy::PeerManagerPolicy;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PeerManagerHealthStatus {
    Active,
    Candidate,
    Suspect,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerManagerHealthIssue {
    MissingPeerRecord,
    DiscoveryIndependenceUnverified,
    SingleSourceDiscovery {
        observed_sources: usize,
        required_sources: usize,
    },
    InsufficientActiveDiscoverySources {
        observed_sources: usize,
        required_sources: usize,
    },
    Ipv4SubnetConcentration {
        subnet: String,
        peers_in_bucket: usize,
        active_peer_count: usize,
        limit_per_mille: u16,
    },
    Ipv4SubnetActivePeerLimit {
        subnet: String,
        peers_in_bucket: usize,
        active_peer_count: usize,
        max_active_peers: usize,
    },
    RelayDomainConcentration {
        relay_domain: String,
        peers_in_bucket: usize,
        active_peer_count: usize,
        limit_per_mille: u16,
    },
    OperatorConcentration {
        source_operator: String,
        peers_in_bucket: usize,
        active_peer_count: usize,
        limit_per_mille: u16,
    },
    AsnConcentration {
        source_asn: String,
        peers_in_bucket: usize,
        active_peer_count: usize,
        limit_per_mille: u16,
    },
    RelayBudgetExceeded {
        relayed_active_peers: usize,
        active_peer_count: usize,
        limit_per_mille: u16,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerManagerPeerHealth {
    pub peer_id: String,
    pub status: PeerManagerHealthStatus,
    pub issues: Vec<PeerManagerHealthIssue>,
    pub discovery_sources: Vec<PeerDiscoverySource>,
    pub active_path_kind: Option<String>,
    pub source_operator: Option<String>,
    pub source_asn: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerManagerBlockArtifact {
    pub peer_id: String,
    pub status: PeerManagerHealthStatus,
    pub issues: Vec<PeerManagerHealthIssue>,
    pub active_path_kind: Option<String>,
    pub source_operator: Option<String>,
    pub source_asn: Option<String>,
    pub first_blocked_at_ms: i64,
    pub last_blocked_at_ms: i64,
    pub last_cleared_at_ms: Option<i64>,
}

pub(super) fn recompute_peer_manager_healths(
    discovered_peer_records: &PeerRecordCache,
    observations: &DiscoveryObservations,
    active_transport_paths: &HashMap<PeerId, TransportPath>,
    policy: &PeerManagerPolicy,
) -> HashMap<PeerId, PeerManagerPeerHealth> {
    let active_set_stats = ActivePeerSetStats::new(
        discovered_peer_records,
        observations,
        active_transport_paths,
    );
    let insufficient_active_discovery_sources = active_set_stats.active_peer_count > 0
        && active_set_stats.active_discovery_sources.len() < policy.min_active_discovery_sources;
    let relay_budget_exceeded = exceeds_share_limit(
        active_set_stats.relayed_active_peers,
        active_set_stats.active_peer_count,
        policy.max_relayed_active_peer_share_per_mille,
    );

    let peer_ids: HashSet<PeerId> = discovered_peer_records
        .keys()
        .copied()
        .chain(active_transport_paths.keys().copied())
        .collect();
    let mut healths = HashMap::new();

    for peer_id in peer_ids {
        let record = discovered_peer_records.get(&peer_id);
        let active_path = active_transport_paths.get(&peer_id);
        let mut issues = Vec::new();
        let mut hard_block = false;
        let mut soft_block = false;
        let discovery_sources = record
            .map(|record| observations.observed_sources(record))
            .unwrap_or_default();
        // Claims remain available in the signed record, never as attributed topology.
        let source_operator = None;
        let source_asn = None;

        if record.is_none() {
            issues.push(PeerManagerHealthIssue::MissingPeerRecord);
            if active_path.is_some() {
                soft_block = true;
            } else {
                hard_block = true;
            }
        } else if record.is_some_and(|record| {
            observations.trusted_source_labels(record).len() < policy.min_peer_discovery_sources
        }) {
            issues.push(PeerManagerHealthIssue::SingleSourceDiscovery {
                observed_sources: record
                    .map(|record| observations.trusted_source_labels(record).len())
                    .unwrap_or(0),
                required_sources: policy.min_peer_discovery_sources,
            });
        }

        if record.is_some_and(|record| !observations.is_static_bootstrap(record)) {
            issues.push(PeerManagerHealthIssue::DiscoveryIndependenceUnverified);
        }

        if let Some(active_path) = active_path {
            if insufficient_active_discovery_sources {
                issues.push(PeerManagerHealthIssue::InsufficientActiveDiscoverySources {
                    observed_sources: active_set_stats.active_discovery_sources.len(),
                    required_sources: policy.min_active_discovery_sources,
                });
            }
            if let Some(bucket) = ipv4_subnet_bucket(active_path) {
                let bucket_count = active_set_stats
                    .ipv4_subnet_counts
                    .get(bucket.as_str())
                    .copied()
                    .unwrap_or(0);
                if let Some(limit) = policy.max_ipv4_subnet_active_peers {
                    if bucket_count > limit {
                        issues.push(PeerManagerHealthIssue::Ipv4SubnetActivePeerLimit {
                            subnet: bucket,
                            peers_in_bucket: bucket_count,
                            active_peer_count: active_set_stats.active_peer_count,
                            max_active_peers: limit,
                        });
                        hard_block = true;
                    }
                } else if policy.applies_share_limits(active_set_stats.active_peer_count)
                    && bucket_count >= 2
                    && meets_or_exceeds_share_limit(
                        bucket_count,
                        active_set_stats.active_peer_count,
                        policy.block_ipv4_subnet_share_per_mille,
                    )
                {
                    issues.push(PeerManagerHealthIssue::Ipv4SubnetConcentration {
                        subnet: bucket,
                        peers_in_bucket: bucket_count,
                        active_peer_count: active_set_stats.active_peer_count,
                        limit_per_mille: policy.block_ipv4_subnet_share_per_mille,
                    });
                    hard_block = true;
                } else if policy.applies_share_limits(active_set_stats.active_peer_count)
                    && bucket_count >= 2
                    && exceeds_share_limit(
                        bucket_count,
                        active_set_stats.active_peer_count,
                        policy.max_ipv4_subnet_share_per_mille,
                    )
                {
                    issues.push(PeerManagerHealthIssue::Ipv4SubnetConcentration {
                        subnet: bucket,
                        peers_in_bucket: bucket_count,
                        active_peer_count: active_set_stats.active_peer_count,
                        limit_per_mille: policy.max_ipv4_subnet_share_per_mille,
                    });
                }
            }
            if matches!(active_path.kind, TransportPathKind::RelayReserved) {
                if relay_budget_exceeded {
                    issues.push(PeerManagerHealthIssue::RelayBudgetExceeded {
                        relayed_active_peers: active_set_stats.relayed_active_peers,
                        active_peer_count: active_set_stats.active_peer_count,
                        limit_per_mille: policy.max_relayed_active_peer_share_per_mille,
                    });
                }
                if let Some(domain) = relay_domain(active_path) {
                    let bucket_count = active_set_stats
                        .relay_domain_counts
                        .get(domain.as_str())
                        .copied()
                        .unwrap_or(0);
                    if policy.applies_share_limits(active_set_stats.active_peer_count)
                        && bucket_count >= 2
                        && meets_or_exceeds_share_limit(
                            bucket_count,
                            active_set_stats.active_peer_count,
                            policy.block_relay_domain_share_per_mille,
                        )
                    {
                        issues.push(PeerManagerHealthIssue::RelayDomainConcentration {
                            relay_domain: domain,
                            peers_in_bucket: bucket_count,
                            active_peer_count: active_set_stats.active_peer_count,
                            limit_per_mille: policy.block_relay_domain_share_per_mille,
                        });
                        hard_block = true;
                    } else if policy.applies_share_limits(active_set_stats.active_peer_count)
                        && bucket_count >= 2
                        && exceeds_share_limit(
                            bucket_count,
                            active_set_stats.active_peer_count,
                            policy.max_relay_domain_share_per_mille,
                        )
                    {
                        issues.push(PeerManagerHealthIssue::RelayDomainConcentration {
                            relay_domain: domain,
                            peers_in_bucket: bucket_count,
                            active_peer_count: active_set_stats.active_peer_count,
                            limit_per_mille: policy.max_relay_domain_share_per_mille,
                        });
                    }
                }
            }
            {
                let source_operator = "unknown".to_string();
                let bucket_count = active_set_stats
                    .operator_counts
                    .get(source_operator.as_str())
                    .copied()
                    .unwrap_or(0);
                if policy.applies_share_limits(active_set_stats.active_peer_count)
                    && bucket_count >= 2
                    && meets_or_exceeds_share_limit(
                        bucket_count,
                        active_set_stats.active_peer_count,
                        policy.block_operator_share_per_mille,
                    )
                {
                    issues.push(PeerManagerHealthIssue::OperatorConcentration {
                        source_operator,
                        peers_in_bucket: bucket_count,
                        active_peer_count: active_set_stats.active_peer_count,
                        limit_per_mille: policy.block_operator_share_per_mille,
                    });
                    hard_block = true;
                } else if policy.applies_share_limits(active_set_stats.active_peer_count)
                    && bucket_count >= 2
                    && exceeds_share_limit(
                        bucket_count,
                        active_set_stats.active_peer_count,
                        policy.max_operator_share_per_mille,
                    )
                {
                    issues.push(PeerManagerHealthIssue::OperatorConcentration {
                        source_operator,
                        peers_in_bucket: bucket_count,
                        active_peer_count: active_set_stats.active_peer_count,
                        limit_per_mille: policy.max_operator_share_per_mille,
                    });
                }
            }
            {
                let source_asn = "unknown".to_string();
                let bucket_count = active_set_stats
                    .asn_counts
                    .get(source_asn.as_str())
                    .copied()
                    .unwrap_or(0);
                if policy.applies_share_limits(active_set_stats.active_peer_count)
                    && bucket_count >= 2
                    && meets_or_exceeds_share_limit(
                        bucket_count,
                        active_set_stats.active_peer_count,
                        policy.block_asn_share_per_mille,
                    )
                {
                    issues.push(PeerManagerHealthIssue::AsnConcentration {
                        source_asn,
                        peers_in_bucket: bucket_count,
                        active_peer_count: active_set_stats.active_peer_count,
                        limit_per_mille: policy.block_asn_share_per_mille,
                    });
                    hard_block = true;
                } else if policy.applies_share_limits(active_set_stats.active_peer_count)
                    && bucket_count >= 2
                    && exceeds_share_limit(
                        bucket_count,
                        active_set_stats.active_peer_count,
                        policy.max_asn_share_per_mille,
                    )
                {
                    issues.push(PeerManagerHealthIssue::AsnConcentration {
                        source_asn,
                        peers_in_bucket: bucket_count,
                        active_peer_count: active_set_stats.active_peer_count,
                        limit_per_mille: policy.max_asn_share_per_mille,
                    });
                }
            }
        }

        let status = if hard_block || soft_block {
            PeerManagerHealthStatus::Blocked
        } else if !issues.is_empty() {
            PeerManagerHealthStatus::Suspect
        } else if active_path.is_some() {
            PeerManagerHealthStatus::Active
        } else {
            PeerManagerHealthStatus::Candidate
        };

        healths.insert(
            peer_id,
            PeerManagerPeerHealth {
                peer_id: peer_id.to_string(),
                status,
                issues,
                discovery_sources,
                active_path_kind: active_path.map(|path| path.kind_label().to_string()),
                source_operator,
                source_asn,
            },
        );
    }

    healths
}

pub(super) fn peer_health_is_record_exchange_pending(health: &PeerManagerPeerHealth) -> bool {
    !health.issues.is_empty()
        && health
            .issues
            .iter()
            .all(peer_health_issue_is_record_exchange_pending)
}

pub(super) fn peer_health_issue_is_record_exchange_pending(issue: &PeerManagerHealthIssue) -> bool {
    matches!(
        issue,
        PeerManagerHealthIssue::MissingPeerRecord
            | PeerManagerHealthIssue::DiscoveryIndependenceUnverified
            | PeerManagerHealthIssue::InsufficientActiveDiscoverySources { .. }
            | PeerManagerHealthIssue::SingleSourceDiscovery { .. }
    )
}

pub(super) fn exceeds_share_limit(count: usize, total: usize, limit_per_mille: u16) -> bool {
    if total == 0 {
        return false;
    }
    count.saturating_mul(1000) > total.saturating_mul(limit_per_mille as usize)
}

pub(super) fn meets_or_exceeds_share_limit(
    count: usize,
    total: usize,
    limit_per_mille: u16,
) -> bool {
    if total == 0 {
        return false;
    }
    count.saturating_mul(1000) >= total.saturating_mul(limit_per_mille as usize)
}

pub(super) fn ipv4_subnet_bucket(path: &TransportPath) -> Option<String> {
    path.addr.iter().find_map(|protocol| match protocol {
        Protocol::Ip4(ip) if !ip.is_loopback() => Some(ipv4_bucket(ip)),
        _ => None,
    })
}

pub(super) fn relay_domain(path: &TransportPath) -> Option<String> {
    path.addr.iter().find_map(|protocol| match protocol {
        Protocol::Dns(domain) | Protocol::Dns4(domain) | Protocol::Dns6(domain) => {
            Some(domain.to_string())
        }
        Protocol::Ip4(ip) => Some(ip.to_string()),
        Protocol::Ip6(ip) => Some(ip.to_string()),
        _ => None,
    })
}

fn ipv4_bucket(ip: Ipv4Addr) -> String {
    let octets = ip.octets();
    format!("{}.{}.{}", octets[0], octets[1], octets[2])
}

#[cfg(test)]
pub(super) fn discovery_source_label(source: PeerDiscoverySource) -> &'static str {
    match source {
        PeerDiscoverySource::StaticBootstrap => "static_bootstrap",
        PeerDiscoverySource::Dht => "dht",
        PeerDiscoverySource::Rendezvous => "rendezvous",
        PeerDiscoverySource::PeerExchange => "peer_exchange",
        PeerDiscoverySource::Manual => "manual",
    }
}

#[cfg(test)]
#[path = "peer_manager_tests.rs"]
mod tests;
