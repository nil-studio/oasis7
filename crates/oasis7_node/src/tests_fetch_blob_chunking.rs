use super::*;
use crate::replication_probe_gate::should_fallback_provider_aware_replication_request;
use oasis7_proto::distributed::DistributedErrorCode;
use oasis7_proto::distributed_net::{
    FETCH_BLOB_MAX_RAW_CHUNK_BYTES, NetworkSubscription, fetch_blob_legacy_json_encoded_upper_bound,
};
use oasis7_proto::world_error::WorldError;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const REQUEST_CHUNK_BYTES: usize = FETCH_BLOB_MAX_RAW_CHUNK_BYTES / 2;

#[derive(Clone)]
struct LegacyExactChunkBlobNetwork {
    attempts: Arc<Mutex<usize>>,
}

#[derive(Clone)]
struct WorstCaseLegacyChunkBlobNetwork {
    attempts: Arc<Mutex<Vec<(u64, u64)>>>,
}

#[derive(Clone)]
struct ChunkProgressRateLimitNetwork {
    attempts: Arc<Mutex<Vec<(String, u64)>>>,
    connected_peer_serves_final_chunk: bool,
    rate_limit_active: Arc<Mutex<bool>>,
    provider_a_not_found_at_or_after: Arc<Mutex<Option<u64>>>,
    oversized_chunk_at_offset: Option<u64>,
}

#[derive(Clone)]
struct ConnectedPeerBlobFallbackNetwork {
    blob_provider_id: String,
    blob: Vec<u8>,
    generic_attempts: Arc<Mutex<usize>>,
    provider_attempts: Arc<Mutex<Vec<Vec<String>>>>,
    connected_peer_ids: Vec<String>,
    unsupported_provider_ids: Vec<String>,
}

impl oasis7_proto::distributed_net::DistributedNetwork<WorldError> for LegacyExactChunkBlobNetwork {
    fn publish(&self, _topic: &str, _payload: &[u8]) -> Result<(), WorldError> {
        Ok(())
    }

    fn subscribe(&self, topic: &str) -> Result<NetworkSubscription, WorldError> {
        Ok(NetworkSubscription::new(
            topic.to_string(),
            Arc::new(Mutex::new(HashMap::new())),
        ))
    }

    fn request(&self, protocol: &str, payload: &[u8]) -> Result<Vec<u8>, WorldError> {
        *self.attempts.lock().expect("lock attempts") += 1;
        assert_eq!(
            protocol,
            super::replication::REPLICATION_FETCH_BLOB_PROTOCOL
        );
        let request: super::replication::FetchBlobRequest =
            serde_json::from_slice(payload).expect("decode fetch blob request");
        assert_eq!(request.offset_bytes, Some(0));
        assert_eq!(request.limit_bytes, Some(REQUEST_CHUNK_BYTES as u64));
        serde_json::to_vec(&super::replication::FetchBlobResponse {
            found: true,
            range_offset_bytes: None,
            range_complete: None,
            blob: Some(vec![u8::MAX; FETCH_BLOB_MAX_RAW_CHUNK_BYTES]),
        })
        .map_err(|err| WorldError::DistributedValidationFailed {
            reason: format!("encode legacy blob response failed: {err}"),
        })
    }

    fn register_handler(
        &self,
        _protocol: &str,
        _handler: Box<dyn Fn(&[u8]) -> Result<Vec<u8>, WorldError> + Send + Sync>,
    ) -> Result<(), WorldError> {
        Ok(())
    }
}

impl oasis7_proto::distributed_net::DistributedNetwork<WorldError>
    for WorstCaseLegacyChunkBlobNetwork
{
    fn publish(&self, _topic: &str, _payload: &[u8]) -> Result<(), WorldError> {
        Ok(())
    }

    fn subscribe(&self, topic: &str) -> Result<NetworkSubscription, WorldError> {
        Ok(NetworkSubscription::new(
            topic.to_string(),
            Arc::new(Mutex::new(HashMap::new())),
        ))
    }

    fn request(&self, protocol: &str, payload: &[u8]) -> Result<Vec<u8>, WorldError> {
        assert_eq!(
            protocol,
            super::replication::REPLICATION_FETCH_BLOB_PROTOCOL
        );
        let request: super::replication::FetchBlobRequest =
            serde_json::from_slice(payload).expect("decode fetch blob request");
        let offset = request.offset_bytes.expect("range offset");
        let limit = request.limit_bytes.expect("range limit");
        self.attempts
            .lock()
            .expect("lock attempts")
            .push((offset, limit));
        assert_eq!(limit, REQUEST_CHUNK_BYTES as u64);
        let total = FETCH_BLOB_MAX_RAW_CHUNK_BYTES.saturating_add(17) as u64;
        let length = (total.saturating_sub(offset)).min(limit) as usize;
        let response = super::replication::FetchBlobResponse {
            found: true,
            range_offset_bytes: Some(offset),
            range_complete: Some(offset.saturating_add(length as u64) == total),
            blob: Some(vec![u8::MAX; length]),
        };
        let encoded = serde_json::to_vec(&response).expect("encode legacy response");
        assert!(
            encoded.len() <= fetch_blob_legacy_json_encoded_upper_bound(length),
            "legacy JSON response must fit its centralized budget bound"
        );
        Ok(encoded)
    }

    fn register_handler(
        &self,
        _protocol: &str,
        _handler: Box<dyn Fn(&[u8]) -> Result<Vec<u8>, WorldError> + Send + Sync>,
    ) -> Result<(), WorldError> {
        Ok(())
    }
}

impl oasis7_proto::distributed_net::DistributedNetwork<WorldError>
    for ChunkProgressRateLimitNetwork
{
    fn publish(&self, _topic: &str, _payload: &[u8]) -> Result<(), WorldError> {
        Ok(())
    }

    fn subscribe(&self, topic: &str) -> Result<NetworkSubscription, WorldError> {
        Ok(NetworkSubscription::new(
            topic.to_string(),
            Arc::new(Mutex::new(HashMap::new())),
        ))
    }

    fn request(&self, _protocol: &str, _payload: &[u8]) -> Result<Vec<u8>, WorldError> {
        serde_json::to_vec(&super::replication::FetchBlobResponse {
            found: false,
            range_offset_bytes: None,
            range_complete: None,
            blob: None,
        })
        .map_err(|err| WorldError::DistributedValidationFailed {
            reason: format!("encode generic blob miss failed: {err}"),
        })
    }

    fn connected_peer_ids(&self) -> Vec<String> {
        vec!["provider-b".to_string()]
    }

    fn request_with_providers(
        &self,
        protocol: &str,
        payload: &[u8],
        providers: &[String],
    ) -> Result<Vec<u8>, WorldError> {
        assert_eq!(
            protocol,
            super::replication::REPLICATION_FETCH_BLOB_PROTOCOL
        );
        let request: super::replication::FetchBlobRequest =
            serde_json::from_slice(payload).expect("decode fetch blob request");
        let offset = request.offset_bytes.expect("range offset");
        assert_eq!(request.limit_bytes, Some(REQUEST_CHUNK_BYTES as u64));
        let provider = providers
            .first()
            .expect("single provider route")
            .to_string();
        self.attempts
            .lock()
            .expect("lock attempts")
            .push((provider.clone(), offset));

        if provider == "provider-a"
            && self
                .provider_a_not_found_at_or_after
                .lock()
                .expect("lock provider-a not-found phase")
                .is_some_and(|threshold| offset >= threshold)
        {
            return serde_json::to_vec(&super::replication::FetchBlobResponse {
                found: false,
                range_offset_bytes: None,
                range_complete: None,
                blob: None,
            })
            .map_err(|err| WorldError::DistributedValidationFailed {
                reason: format!("encode provider-a blob miss failed: {err}"),
            });
        }
        if provider == "provider-a"
            && *self
                .rate_limit_active
                .lock()
                .expect("lock rate-limit phase")
            && offset >= (REQUEST_CHUNK_BYTES * 2) as u64
        {
            return Err(WorldError::NetworkRequestFailed {
                code: DistributedErrorCode::ErrRateLimited,
                message: super::replication::REPLICATION_FETCH_BLOB_PROTOCOL.to_string(),
                retryable: true,
            });
        }
        if provider == "provider-b" && !self.connected_peer_serves_final_chunk {
            return serde_json::to_vec(&super::replication::FetchBlobResponse {
                found: false,
                range_offset_bytes: None,
                range_complete: None,
                blob: None,
            })
            .map_err(|err| WorldError::DistributedValidationFailed {
                reason: format!("encode connected blob miss failed: {err}"),
            });
        }

        let total = FETCH_BLOB_MAX_RAW_CHUNK_BYTES.saturating_add(17) as u64;
        let length = if self.oversized_chunk_at_offset == Some(offset) {
            REQUEST_CHUNK_BYTES
        } else {
            (total.saturating_sub(offset)).min(REQUEST_CHUNK_BYTES as u64) as usize
        };
        serde_json::to_vec(&super::replication::FetchBlobResponse {
            found: true,
            range_offset_bytes: Some(offset),
            range_complete: Some(offset.saturating_add(length as u64) == total),
            blob: Some(vec![u8::MAX; length]),
        })
        .map_err(|err| WorldError::DistributedValidationFailed {
            reason: format!("encode chunk response failed: {err}"),
        })
    }

    fn register_handler(
        &self,
        _protocol: &str,
        _handler: Box<dyn Fn(&[u8]) -> Result<Vec<u8>, WorldError> + Send + Sync>,
    ) -> Result<(), WorldError> {
        Ok(())
    }
}

impl oasis7_proto::distributed_net::DistributedNetwork<WorldError>
    for ConnectedPeerBlobFallbackNetwork
{
    fn publish(&self, _topic: &str, _payload: &[u8]) -> Result<(), WorldError> {
        Ok(())
    }

    fn subscribe(&self, topic: &str) -> Result<NetworkSubscription, WorldError> {
        Ok(NetworkSubscription::new(
            topic.to_string(),
            Arc::new(Mutex::new(HashMap::new())),
        ))
    }

    fn request(&self, protocol: &str, _payload: &[u8]) -> Result<Vec<u8>, WorldError> {
        *self.generic_attempts.lock().expect("lock generic attempts") += 1;
        assert_eq!(
            protocol,
            super::replication::REPLICATION_FETCH_BLOB_PROTOCOL
        );
        serde_json::to_vec(&super::replication::FetchBlobResponse {
            found: false,
            range_offset_bytes: None,
            range_complete: None,
            blob: None,
        })
        .map_err(|err| WorldError::DistributedValidationFailed {
            reason: format!("encode generic blob response failed: {err}"),
        })
    }

    fn connected_peer_ids(&self) -> Vec<String> {
        self.connected_peer_ids.clone()
    }

    fn request_with_providers(
        &self,
        protocol: &str,
        payload: &[u8],
        providers: &[String],
    ) -> Result<Vec<u8>, WorldError> {
        self.provider_attempts
            .lock()
            .expect("lock provider attempts")
            .push(providers.to_vec());
        assert_eq!(
            protocol,
            super::replication::REPLICATION_FETCH_BLOB_PROTOCOL
        );
        let request: super::replication::FetchBlobRequest =
            serde_json::from_slice(payload).expect("decode fetch blob request");
        assert_eq!(request.offset_bytes, Some(0));
        assert_eq!(request.limit_bytes, Some(REQUEST_CHUNK_BYTES as u64));
        if providers.iter().any(|provider_id| {
            self.unsupported_provider_ids
                .iter()
                .any(|unsupported| unsupported == provider_id)
        }) {
            return Err(WorldError::NetworkRequestFailed {
                code: DistributedErrorCode::ErrUnsupported,
                message: super::replication::REPLICATION_FETCH_BLOB_PROTOCOL.to_string(),
                retryable: false,
            });
        }
        if providers
            .iter()
            .any(|provider_id| provider_id == &self.blob_provider_id)
        {
            return serde_json::to_vec(&super::replication::FetchBlobResponse {
                found: true,
                range_offset_bytes: Some(0),
                range_complete: Some(true),
                blob: Some(self.blob.clone()),
            })
            .map_err(|err| WorldError::DistributedValidationFailed {
                reason: format!("encode provider blob response failed: {err}"),
            });
        }
        serde_json::to_vec(&super::replication::FetchBlobResponse {
            found: false,
            range_offset_bytes: None,
            range_complete: None,
            blob: None,
        })
        .map_err(|err| WorldError::DistributedValidationFailed {
            reason: format!("encode provider blob miss failed: {err}"),
        })
    }

    fn register_handler(
        &self,
        _protocol: &str,
        _handler: Box<dyn Fn(&[u8]) -> Result<Vec<u8>, WorldError> + Send + Sync>,
    ) -> Result<(), WorldError> {
        Ok(())
    }
}

#[test]
fn fetch_blob_chunking_accepts_exact_chunk_legacy_full_response_without_looping() {
    let world_id = "world-legacy-exact-chunk";
    let dir = temp_dir("legacy-exact-chunk-endpoint");
    let attempts = Arc::new(Mutex::new(0usize));
    let network = Arc::new(LegacyExactChunkBlobNetwork {
        attempts: Arc::clone(&attempts),
    });
    let config = NodeConfig::new("node-b", world_id, NodeRole::Observer)
        .expect("config")
        .with_replication(signed_replication_config(dir, 41));
    let handle = NodeReplicationNetworkHandle::new(network);
    let endpoint =
        ReplicationNetworkEndpoint::new(&handle, world_id, false, &config.network_policy)
            .expect("endpoint");
    let request = super::replication::FetchBlobRequest {
        content_hash: "legacy-exact-chunk".to_string(),
        offset_bytes: None,
        limit_bytes: None,
        requester_public_key_hex: None,
        requester_signature_hex: None,
    };

    let response = super::request_fetch_blob_with_route_fallback(
        &endpoint,
        world_id,
        "legacy-exact-chunk",
        &request,
        None,
    )
    .expect("fetch blob");

    assert!(response.found);
    assert_eq!(
        response.blob.as_ref().map(Vec::len),
        Some(FETCH_BLOB_MAX_RAW_CHUNK_BYTES)
    );
    assert_eq!(*attempts.lock().expect("lock attempts"), 1);
}

#[test]
fn fetch_blob_worst_case_legacy_json_multichunk_response_stays_within_budget() {
    let world_id = "world-worst-case-legacy-chunks";
    let dir = temp_dir("worst-case-legacy-chunks");
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let network = Arc::new(WorstCaseLegacyChunkBlobNetwork {
        attempts: Arc::clone(&attempts),
    });
    let config = NodeConfig::new("node-b", world_id, NodeRole::Observer)
        .expect("config")
        .with_replication(signed_replication_config(dir, 43));
    let endpoint = ReplicationNetworkEndpoint::new(
        &NodeReplicationNetworkHandle::new(network),
        world_id,
        false,
        &config.network_policy,
    )
    .expect("endpoint");
    let response = super::request_fetch_blob_with_route_fallback(
        &endpoint,
        world_id,
        "worst-case-legacy",
        &super::replication::FetchBlobRequest {
            content_hash: "worst-case-legacy".to_string(),
            offset_bytes: None,
            limit_bytes: None,
            requester_public_key_hex: None,
            requester_signature_hex: None,
        },
        None,
    )
    .expect("chunked fetch");
    assert_eq!(
        response.blob.as_ref().map(Vec::len),
        Some(FETCH_BLOB_MAX_RAW_CHUNK_BYTES + 17)
    );
    assert_eq!(
        attempts.lock().expect("lock attempts").as_slice(),
        &[
            (0, REQUEST_CHUNK_BYTES as u64),
            (REQUEST_CHUNK_BYTES as u64, REQUEST_CHUNK_BYTES as u64),
            ((REQUEST_CHUNK_BYTES * 2) as u64, REQUEST_CHUNK_BYTES as u64),
        ]
    );
}

#[test]
fn fetch_blob_chunking_preserves_nonzero_progress_when_connected_peer_finishes_after_rate_limit() {
    let world_id = "world-chunk-progress-rate-limit-connected-recovery";
    let dir = temp_dir("chunk-progress-rate-limit-connected-recovery");
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let network = Arc::new(ChunkProgressRateLimitNetwork {
        attempts: Arc::clone(&attempts),
        connected_peer_serves_final_chunk: true,
        rate_limit_active: Arc::new(Mutex::new(true)),
        provider_a_not_found_at_or_after: Arc::new(Mutex::new(None)),
        oversized_chunk_at_offset: None,
    });
    let config = NodeConfig::new("node-b", world_id, NodeRole::Observer)
        .expect("config")
        .with_replication(signed_replication_config(dir, 48));
    let endpoint = ReplicationNetworkEndpoint::new(
        &NodeReplicationNetworkHandle::new(network),
        world_id,
        false,
        &config.network_policy,
    )
    .expect("endpoint");
    let response = super::request_fetch_blob_with_route_fallback(
        &endpoint,
        world_id,
        "checkpoint-payload",
        &super::replication::FetchBlobRequest {
            content_hash: "checkpoint-payload".to_string(),
            offset_bytes: None,
            limit_bytes: None,
            requester_public_key_hex: None,
            requester_signature_hex: None,
        },
        Some(&["provider-a".to_string()]),
    )
    .expect("connected peer should finish the in-progress chunked blob");

    assert_eq!(
        response.blob.as_ref().map(Vec::len),
        Some(FETCH_BLOB_MAX_RAW_CHUNK_BYTES + 17)
    );
    assert_eq!(
        attempts.lock().expect("lock attempts").as_slice(),
        &[
            ("provider-a".to_string(), 0),
            ("provider-a".to_string(), REQUEST_CHUNK_BYTES as u64),
            ("provider-a".to_string(), (REQUEST_CHUNK_BYTES * 2) as u64),
            ("provider-b".to_string(), (REQUEST_CHUNK_BYTES * 2) as u64),
        ],
        "fallback must retain the assembled offset instead of restarting from zero",
    );
}

#[test]
fn fetch_blob_chunk_rate_limit_after_progress_wins_over_connected_not_found() {
    let world_id = "world-chunk-progress-rate-limit-error-precedence";
    let dir = temp_dir("chunk-progress-rate-limit-error-precedence");
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let network = Arc::new(ChunkProgressRateLimitNetwork {
        attempts: Arc::clone(&attempts),
        connected_peer_serves_final_chunk: false,
        rate_limit_active: Arc::new(Mutex::new(true)),
        provider_a_not_found_at_or_after: Arc::new(Mutex::new(None)),
        oversized_chunk_at_offset: None,
    });
    let config = NodeConfig::new("node-b", world_id, NodeRole::Observer)
        .expect("config")
        .with_replication(signed_replication_config(dir, 49));
    let endpoint = ReplicationNetworkEndpoint::new(
        &NodeReplicationNetworkHandle::new(network),
        world_id,
        false,
        &config.network_policy,
    )
    .expect("endpoint");
    let err = super::request_fetch_blob_with_route_fallback(
        &endpoint,
        world_id,
        "checkpoint-payload",
        &super::replication::FetchBlobRequest {
            content_hash: "checkpoint-payload".to_string(),
            offset_bytes: None,
            limit_bytes: None,
            requester_public_key_hex: None,
            requester_signature_hex: None,
        },
        Some(&["provider-a".to_string()]),
    )
    .expect_err(
        "a rate limit after prior chunks must remain retryable despite connected not-found",
    );

    assert!(
        crate::network_bridge::replication_network_error_is_rate_limited_protocol(
            &err,
            super::replication::REPLICATION_FETCH_BLOB_PROTOCOL,
        ),
        "rate-limit error must retain precedence over connected not-found: {err:?}",
    );
    assert_eq!(
        attempts.lock().expect("lock attempts").as_slice(),
        &[
            ("provider-a".to_string(), 0),
            ("provider-a".to_string(), REQUEST_CHUNK_BYTES as u64),
            ("provider-a".to_string(), (REQUEST_CHUNK_BYTES * 2) as u64),
            ("provider-b".to_string(), (REQUEST_CHUNK_BYTES * 2) as u64),
        ],
        "the retryable terminal chunk must retain its nonzero offset",
    );
}

#[path = "tests_fetch_blob_chunking_tail.rs"]
mod tail;
