use super::*;

#[derive(Clone)]
pub struct NodeReplicationNetworkHandle {
    pub(super) network: Arc<dyn DistributedNetwork<WorldError> + Send + Sync>,
    pub(super) dht: Option<Arc<dyn proto_dht::DistributedDht<WorldError> + Send + Sync>>,
    pub(super) local_provider_id: Option<String>,
    pub(super) topic: Option<String>,
}

impl fmt::Debug for NodeReplicationNetworkHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeReplicationNetworkHandle")
            .field("topic", &self.topic)
            .finish()
    }
}

impl NodeReplicationNetworkHandle {
    pub fn new(network: Arc<dyn DistributedNetwork<WorldError> + Send + Sync>) -> Self {
        Self {
            network,
            dht: None,
            local_provider_id: None,
            topic: None,
        }
    }

    pub fn with_dht(
        mut self,
        dht: Arc<dyn proto_dht::DistributedDht<WorldError> + Send + Sync>,
    ) -> Self {
        self.dht = Some(dht);
        self
    }

    pub fn with_local_provider_id(mut self, provider_id: impl Into<String>) -> Self {
        let provider_id = provider_id.into();
        let provider_id = provider_id.trim();
        if !provider_id.is_empty() {
            self.local_provider_id = Some(provider_id.to_string());
        }
        self
    }

    pub fn with_topic(mut self, topic: impl Into<String>) -> Result<Self, NodeError> {
        let topic = topic.into();
        if topic.trim().is_empty() {
            return Err(NodeError::InvalidConfig {
                reason: "replication network topic cannot be empty".to_string(),
            });
        }
        self.topic = Some(topic);
        Ok(self)
    }

    pub fn clone_network(&self) -> Arc<dyn DistributedNetwork<WorldError> + Send + Sync> {
        Arc::clone(&self.network)
    }

    pub fn publish_local_content_provider(
        &self,
        network_policy: &NodeNetworkPolicy,
        world_id: &str,
        content_hash: &str,
    ) -> Result<(), NodeError> {
        let Some(dht) = self.dht.as_ref() else {
            return Ok(());
        };
        let Some(local_provider_id) = self.local_provider_id.as_deref() else {
            return Ok(());
        };
        if !network_policy
            .allows_lane_operation(NetworkLane::BlobState, NetworkLaneOperation::Serve)
        {
            return Ok(());
        }
        dht.publish_provider(world_id, content_hash, local_provider_id)
            .map_err(network_err)
    }

    pub fn publish_commit_and_checkpoint_descriptor_providers_from_root(
        &self,
        network_policy: &NodeNetworkPolicy,
        root_dir: &Path,
        world_id: &str,
        commit_hash: &str,
        descriptor: Option<&NodeExecutionCheckpointDescriptor>,
    ) -> Result<(), NodeError> {
        // Validate the complete checkpoint closure before publishing the
        // commit payload. A descriptor member can be present at its expected
        // CAS path while containing same-size corrupt bytes; publishing the
        // commit first would advertise a partial/invalid closure.
        let validated_hashes = descriptor
            .map(|descriptor| self.validate_checkpoint_descriptor_from_root(root_dir, descriptor))
            .transpose()?;
        self.publish_local_content_provider(network_policy, world_id, commit_hash)?;
        if let Some(validated_hashes) = validated_hashes {
            self.publish_validated_checkpoint_descriptor_providers(
                network_policy,
                world_id,
                validated_hashes.as_slice(),
            )?;
        }
        Ok(())
    }

    fn publish_validated_checkpoint_descriptor_providers(
        &self,
        network_policy: &NodeNetworkPolicy,
        world_id: &str,
        validated_hashes: &[String],
    ) -> Result<(), NodeError> {
        for content_hash in validated_hashes {
            self.publish_local_content_provider(network_policy, world_id, content_hash)?;
        }
        Ok(())
    }

    fn validate_checkpoint_blob_from_root(
        &self,
        root_dir: &Path,
        content_hash: &str,
        expected_size_bytes: u64,
    ) -> Result<(), NodeError> {
        let Some(bytes) = load_blob_from_root(root_dir, content_hash)? else {
            return Err(NodeError::Replication {
                reason: format!(
                    "checkpoint provider publication closure incomplete hash={content_hash}"
                ),
            });
        };
        if bytes.len() as u64 != expected_size_bytes {
            return Err(NodeError::Replication {
                reason: format!(
                    concat!(
                        "checkpoint provider publish local blob size mismatch ",
                        "hash={} expected={} actual={}"
                    ),
                    content_hash,
                    expected_size_bytes,
                    bytes.len()
                ),
            });
        }
        let actual_hash = oasis7_cas::blake3_hex(bytes.as_slice());
        if actual_hash != content_hash {
            return Err(NodeError::Replication {
                reason: format!(
                    "checkpoint provider publish local blob hash mismatch expected={} actual={}",
                    content_hash, actual_hash
                ),
            });
        }
        Ok(())
    }

    fn validate_checkpoint_descriptor_from_root(
        &self,
        root_dir: &Path,
        descriptor: &NodeExecutionCheckpointDescriptor,
    ) -> Result<Vec<String>, NodeError> {
        let mut validated_hashes = Vec::with_capacity(1 + descriptor.blobs.len());
        self.validate_checkpoint_blob_from_root(
            root_dir,
            descriptor.manifest_ref.as_str(),
            descriptor.manifest_size_bytes,
        )?;
        validated_hashes.push(descriptor.manifest_ref.clone());
        for blob_ref in &descriptor.blobs {
            self.validate_checkpoint_blob_from_root(
                root_dir,
                blob_ref.content_hash.as_str(),
                blob_ref.size_bytes,
            )?;
            validated_hashes.push(blob_ref.content_hash.clone());
        }
        Ok(validated_hashes)
    }

    #[cfg(test)]
    pub fn publish_local_content_provider_best_effort_result(
        &self,
        network_policy: &NodeNetworkPolicy,
        world_id: &str,
        content_hash: &str,
    ) -> Result<(), NodeError> {
        let Some(dht) = self.dht.as_ref() else {
            return Ok(());
        };
        let Some(local_provider_id) = self.local_provider_id.as_deref() else {
            return Ok(());
        };
        if !network_policy
            .allows_lane_operation(NetworkLane::BlobState, NetworkLaneOperation::Serve)
        {
            return Ok(());
        }
        dht.publish_provider_best_effort(world_id, content_hash, local_provider_id)
            .map_err(network_err)
    }

    pub(super) fn resolved_topic(&self, world_id: &str) -> String {
        self.topic
            .clone()
            .unwrap_or_else(|| default_replication_topic(world_id))
    }

    pub fn uses_default_topic(&self, world_id: &str) -> bool {
        self.resolved_topic(world_id) == default_replication_topic(world_id)
    }

    pub(super) fn resolved_lane_registry(&self, world_id: &str) -> TrafficLaneRegistry {
        TrafficLaneRegistry::for_handle(self, world_id)
    }
}
