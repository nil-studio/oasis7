//! Network-focused facade for distributed runtime capabilities (`P4-F` core contracts in `oasis7_net_core`).

#[cfg(all(feature = "libp2p", not(target_arch = "wasm32")))]
mod libp2p_net;

#[cfg(all(feature = "libp2p", not(target_arch = "wasm32"), test))]
pub(crate) use oasis7_net_core::dht;
#[cfg(all(feature = "libp2p", not(target_arch = "wasm32")))]
pub(crate) use oasis7_net_core::peer_manager_policy_reexport as peer_manager_policy;
#[cfg(all(feature = "libp2p", not(target_arch = "wasm32")))]
pub(crate) use oasis7_net_core::util;

pub use oasis7_net_core::{
    ActionGateway, CachedDht, ConnectionBudgetSnapshot, DhtCacheConfig,
    DiscoveryWorkMetricsSnapshot, DistributedClient, DistributedDht, DistributedIndexStore,
    DistributedNetwork, EncodedExchangeBudget, EncodedIoDirection, EncodedIoReservation,
    ExecutionWriteConfig, ExecutionWriteResult, HeadIndexRecord, HeadTracker, HeadUpdateDecision,
    InMemoryDht, InMemoryIndexStore, InMemoryNetwork, IndexPublishResult, Libp2pAvailabilityClass,
    Libp2pControlPlaneMetricsSnapshot, Libp2pReachabilitySnapshot, Libp2pTrafficMetricsSnapshot,
    LiveAutoNatStatus, LiveHolePunchState, LivePublicPortReachability, LiveTransportKind,
    LiveTransportTransition, LiveTransportTransitionCounters, MembershipDirectorySnapshot,
    ModuleArtifact, ModuleManifest, NetworkGateway, NetworkMessage, NetworkRequest,
    NetworkResponse, NetworkSubscription, PeerManagerBlockArtifact, PeerManagerHealthIssue,
    PeerManagerHealthStatus, PeerManagerPeerHealth, PeerManagerPolicy,
    PeerRecordPublicationTransition, PeerRecordReceiverConfig, PeerRecordReceiverMode,
    ProviderCache, ProviderCacheConfig, ProviderDistributionAudit, ProviderDistributionPolicy,
    ProviderRecord, ProviderSelectionPolicy, ReplicaMaintenanceFailedTask, ReplicaMaintenancePlan,
    ReplicaMaintenancePolicy, ReplicaMaintenancePollingPolicy, ReplicaMaintenancePollingState,
    ReplicaMaintenanceReport, ReplicaMaintenanceRoundResult, ReplicaTransferExecutor,
    ReplicaTransferKind, ReplicaTransferTask, ResourceBudgetRejection, ResourceBudgetSnapshot,
    ResourceByteBudgetSnapshot, ResourceByteCounts, SubmitActionReceipt,
    TrafficDirectionMetricsSnapshot, TrafficLaneMetricsSnapshot, TrafficMetricsSource,
    WireByteDirectionMetricsSnapshot, WireByteLaneMetricsSnapshot, WorldError,
    audit_provider_distribution, classify_world_error_availability, derive_ed25519_libp2p_peer_id,
    distributed, distributed_client, distributed_dht, distributed_index_store, distributed_net,
    distributed_provider_cache, distributed_provider_distribution, distributed_replica_maintenance,
    distributed_storage, encoded_exchange, error, execute_replica_maintenance_plan, modules,
    observer_flow, observer_replay_flow, plan_replica_maintenance, proto_dht, proto_net,
    publish_execution_providers, publish_execution_providers_cached, publish_world_head,
    query_providers, run_replica_maintenance_poll, world_error_is_missing_handler,
    world_error_is_publish_failure, world_error_is_retryable_connection_gap,
};

#[cfg(all(feature = "libp2p", not(target_arch = "wasm32")))]
pub use libp2p_net::{
    AUTHENTICATED_REQUEST_MAX_BYTES, AUTHENTICATED_RESPONSE_MAX_BYTES,
    AuthenticatedHandlerRegistration, AuthenticatedPeerAdmission, AuthenticatedPeerHandler,
    AuthenticatedPeerRequestContext, HeldBytes, Libp2pNetwork, Libp2pNetworkConfig,
    TRANSPORT_MEMORY_DIRECTION_BYTES, TransportMemoryDirection, TransportMemoryHold,
};

#[cfg(test)]
mod tests;

#[cfg(all(feature = "libp2p", not(target_arch = "wasm32"), test))]
#[track_caller]
pub(crate) fn assert_nonempty_err<T, E: std::fmt::Debug>(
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
