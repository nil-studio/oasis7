use super::*;

#[cfg(test)]
pub(super) fn register_replication_fetch_handlers(
    handle: &NodeReplicationNetworkHandle,
    replication: &NodeReplicationConfig,
    world_id: &str,
    network_policy: &NodeNetworkPolicy,
) -> Result<(), NodeError> {
    register_replication_fetch_handlers_with_checkpoint_export(
        handle,
        replication,
        "replication-fetch-handler",
        world_id,
        network_policy,
        None,
    )
}

pub(super) fn register_replication_fetch_handlers_with_checkpoint_export(
    handle: &NodeReplicationNetworkHandle,
    replication: &NodeReplicationConfig,
    node_id: &str,
    world_id: &str,
    network_policy: &NodeNetworkPolicy,
    execution_hook: Option<Arc<Mutex<Box<dyn NodeExecutionHook>>>>,
) -> Result<(), NodeError> {
    let network = handle.clone_network();
    if network_policy.allows_lane_operation(
        oasis7_proto::distributed_net::NetworkLane::Sync,
        oasis7_proto::distributed_net::NetworkLaneOperation::Serve,
    ) {
        let commit_root_dir = replication.root_dir.clone();
        let commit_node_id = node_id.to_string();
        let commit_world_id = world_id.to_string();
        let commit_replication_config = replication.clone();
        let commit_execution_hook = execution_hook.clone();
        let commit_handle = handle.clone();
        let commit_network_policy = network_policy.clone();
        let commit_admission_world_id = commit_world_id.clone();
        let commit_admission_config = commit_replication_config.clone();
        let provider_publications = std::sync::OnceLock::<ProviderPublicationQueue>::new();
        network
            .register_context_handler_with_admission(
                REPLICATION_FETCH_COMMIT_PROTOCOL,
                Box::new(move |payload| {
                    admit_fetch_commit_request(
                        payload,
                        commit_admission_world_id.as_str(),
                        &commit_admission_config,
                    )
                    .map(|_| ())
                }),
                Box::new(move |context, payload| {
                    context.check_cancelled(|| network_timeout_error("fetch-commit cancelled"))?;
                    // Keep the same check at execution time: admission protects scarce
                    // workers, while this closes any adapter or scheduling gap.
                    let request = admit_fetch_commit_request(
                        payload,
                        commit_world_id.as_str(),
                        &commit_replication_config,
                    )?;
                    let message = load_commit_message_from_root(
                        commit_root_dir.as_path(),
                        commit_world_id.as_str(),
                        request.height,
                    )
                    .map_err(network_internal_error)?;
                    context.check_cancelled(|| network_timeout_error("fetch-commit cancelled"))?;
                    let message = attach_checkpoint_for_fetch_commit_if_boundary(
                        message,
                        commit_execution_hook.as_ref(),
                        commit_root_dir.as_path(),
                        commit_world_id.as_str(),
                        commit_node_id.as_str(),
                        &commit_replication_config,
                        request.height,
                    )
                    .map_err(network_internal_error)?;
                    context.check_cancelled(|| network_timeout_error("fetch-commit cancelled"))?;
                    if let Some(message) = message.as_ref() {
                        let payload_content_hash = message.record.content_hash.clone();
                        if let Some(payload) =
                            parse_replication_commit_payload(message.payload.as_slice())
                        {
                            let descriptor = payload.execution_checkpoint;
                            let publish_handle = commit_handle.clone();
                            let publish_network_policy = commit_network_policy.clone();
                            let publish_root_dir = commit_root_dir.clone();
                            let publish_world_id = commit_world_id.clone();
                            let publication_key = format!(
                                "{}:{}:{}",
                                publish_world_id, payload_content_hash, request.height
                            );
                            let queue =
                                provider_publications.get_or_init(ProviderPublicationQueue::new);
                            let enqueue_result = queue.enqueue(publication_key, move || {
                                publish_handle
                                    .publish_commit_and_checkpoint_descriptor_providers_from_root(
                                        &publish_network_policy,
                                        publish_root_dir.as_path(),
                                        publish_world_id.as_str(),
                                        payload_content_hash.as_str(),
                                        descriptor.as_ref(),
                                    )
                                    .map_err(|err| err.to_string())?;
                                Ok(())
                            });
                            if matches!(
                                enqueue_result,
                                ProviderPublicationEnqueueResult::Saturated
                                    | ProviderPublicationEnqueueResult::Disconnected
                            ) {
                                let snapshot = queue.snapshot();
                                eprintln!(
                                    concat!(
                                        "provider publication enqueue loss ",
                                        "result={:?} depth={} coalesced={} ",
                                        "dropped={} completed={} failed={} retries={}"
                                    ),
                                    enqueue_result,
                                    snapshot.depth,
                                    snapshot.coalesced,
                                    snapshot.dropped,
                                    snapshot.completed,
                                    snapshot.failed,
                                    snapshot.retries
                                );
                            }
                        }
                    }
                    let lineage_envelope = message
                        .as_ref()
                        .map(|message| {
                            replication_checkpoint_lineage::lineage_envelope_from_payload(
                                message.payload.as_slice(),
                            )
                        })
                        .transpose()
                        .map_err(network_internal_error)?
                        .flatten();
                    let response = FetchCommitResponse {
                        found: message.is_some(),
                        message,
                        lineage_envelope,
                    };
                    serde_json::to_vec(&response).map_err(|err| {
                        network_internal_error(NodeError::Replication {
                            reason: format!("encode fetch-commit response failed: {}", err),
                        })
                    })
                }),
            )
            .map_err(network_replication_error)?;
    }

    if network_policy.allows_lane_operation(
        oasis7_proto::distributed_net::NetworkLane::Sync,
        oasis7_proto::distributed_net::NetworkLaneOperation::Serve,
    ) {
        let head_root_dir = replication.root_dir.clone();
        let head_world_id = world_id.to_string();
        let max_hot_commit_messages = replication.max_hot_commit_messages();
        network
            .register_handler(
                REPLICATION_GET_HEAD_PROTOCOL,
                Box::new(move |payload| {
                    let request =
                        serde_json::from_slice::<FetchHeadRequest>(payload).map_err(|err| {
                            network_bad_request(format!(
                                "decode fetch-head request failed: {}",
                                err
                            ))
                        })?;
                    if request.world_id != head_world_id {
                        return Err(network_bad_request(format!(
                            "fetch-head world mismatch: expected={}, got={}",
                            head_world_id, request.world_id
                        )));
                    }
                    let Some(message) = load_latest_commit_message_from_root(
                        head_root_dir.as_path(),
                        head_world_id.as_str(),
                        max_hot_commit_messages,
                    )
                    .map_err(network_internal_error)?
                    else {
                        let response = FetchHeadResponse {
                            found: false,
                            head: None,
                        };
                        return serde_json::to_vec(&response).map_err(|err| {
                            network_internal_error(NodeError::Replication {
                                reason: format!("encode fetch-head response failed: {}", err),
                            })
                        });
                    };
                    let payload = parse_replication_commit_payload(message.payload.as_slice())
                        .ok_or_else(|| {
                            network_internal_error(NodeError::Replication {
                                reason: format!(
                                    "decode latest replication commit payload failed world={}",
                                    head_world_id
                                ),
                            })
                        })?;
                    let response = FetchHeadResponse {
                        found: true,
                        head: Some(ReplicationHeadSummary {
                            world_id: payload.world_id,
                            height: payload.height,
                            block_hash: payload.block_hash,
                            state_root: payload.execution_state_root.unwrap_or_default(),
                            timestamp_ms: payload.committed_at_ms,
                        }),
                    };
                    serde_json::to_vec(&response).map_err(|err| {
                        network_internal_error(NodeError::Replication {
                            reason: format!("encode fetch-head response failed: {}", err),
                        })
                    })
                }),
            )
            .map_err(network_replication_error)?;
    }

    if network_policy.allows_lane_operation(
        oasis7_proto::distributed_net::NetworkLane::BlobState,
        oasis7_proto::distributed_net::NetworkLaneOperation::Serve,
    ) {
        register_fetch_blob_handler(network, replication).map_err(network_replication_error)?;
    }

    Ok(())
}

use oasis7_node_replication::{network_bad_request, network_internal_error};
#[cfg(test)]
pub(super) fn slice_fetch_blob_response(
    bytes: Vec<u8>,
    offset_bytes: Option<u64>,
    limit_bytes: Option<u64>,
) -> (Vec<u8>, Option<bool>) {
    let Some(offset_bytes) = offset_bytes else {
        return (bytes, None);
    };
    let offset = usize::try_from(offset_bytes).unwrap_or(usize::MAX);
    if offset >= bytes.len() {
        return (Vec::new(), Some(true));
    }
    let limit = limit_bytes
        .and_then(|value| usize::try_from(value).ok())
        .filter(|value| *value > 0)
        .unwrap_or_else(|| bytes.len().saturating_sub(offset));
    let end = offset.saturating_add(limit).min(bytes.len());
    (bytes[offset..end].to_vec(), Some(end >= bytes.len()))
}

fn network_timeout_error(message: impl Into<String>) -> ProtoWorldError {
    ProtoWorldError::NetworkRequestFailed {
        code: DistributedErrorCode::ErrTimeout,
        message: message.into(),
        retryable: true,
    }
}

fn network_replication_error(err: ProtoWorldError) -> NodeError {
    NodeError::Replication {
        reason: format!("replication network error: {err:?}"),
    }
}
