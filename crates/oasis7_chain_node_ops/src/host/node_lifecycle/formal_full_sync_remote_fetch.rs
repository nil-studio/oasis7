use super::*;

impl FormalFullSyncSession {
    pub fn fetch_retained_tree(
        &self,
        cut: &FormalFullSyncCutV1,
        retained_root_digest: &str,
        root: &BusinessIndexRootV1,
        budget: &mut CasBudget,
    ) -> Result<u64, String> {
        root.validate()?;
        let empty = BusinessIndexRootV1::empty_subtree_hash(0)?;
        if root.node_root == empty {
            if root.leaf_count != 0 {
                return Err("empty full-sync retained tree has nonzero leaf count".into());
            }
            return Ok(0);
        }
        let mut prefix = Vec::with_capacity(256);
        let mut path = Vec::with_capacity(257);
        let mut leaves = 0u64;
        self.walk_retained_node(
            cut,
            retained_root_digest,
            root.node_root.as_str(),
            0,
            &mut prefix,
            &mut path,
            budget,
            &mut leaves,
        )?;
        Ok(leaves)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Merkle traversal carries its bounded proof state explicitly"
    )]
    pub fn walk_retained_node(
        &self,
        cut: &FormalFullSyncCutV1,
        retained_root_digest: &str,
        digest: &str,
        depth: usize,
        prefix: &mut Vec<bool>,
        path: &mut Vec<String>,
        budget: &mut CasBudget,
        leaves: &mut u64,
    ) -> Result<(), String> {
        if digest == BusinessIndexRootV1::empty_subtree_hash(depth)? {
            return Ok(());
        }
        if depth > 256 || budget.visited_paths >= cas_lifecycle::MAX_RETAINED_TREE_NODES {
            return Err("full-sync retained tree node/path bound".into());
        }
        budget.visited_paths += 1;
        path.push(digest.to_owned());
        let bytes = if let Some(existing) = self.read_cached_object(digest)? {
            existing
        } else {
            self.fetch_object(
                cut,
                digest,
                Some(retained_root_digest),
                Some(path.clone()),
                None,
            )?
        };
        if blake3::hash(&bytes).to_hex().as_str() != digest {
            path.pop();
            return Err("full-sync retained node digest mismatch".into());
        }
        budget.add(digest, bytes.len() as u64)?;
        let node = BusinessIndexNodeV1::decode(&bytes)?;
        match node.kind {
            BusinessIndexNodeKindV1::Branch {
                depth: node_depth,
                left_hash,
                right_hash,
            } if depth < 256 && node_depth as usize == depth => {
                let next_depth = depth + 1;
                for (right, child) in [(false, left_hash), (true, right_hash)] {
                    if child == BusinessIndexRootV1::empty_subtree_hash(next_depth)? {
                        continue;
                    }
                    prefix.push(right);
                    self.walk_retained_node(
                        cut,
                        retained_root_digest,
                        &child,
                        next_depth,
                        prefix,
                        path,
                        budget,
                        leaves,
                    )?;
                    prefix.pop();
                }
            }
            BusinessIndexNodeKindV1::Leaf(leaf) if depth == 256 && prefix.len() == 256 => {
                let key = hex::decode(&leaf.key_digest).map_err(|error| error.to_string())?;
                if key.len() != 32
                    || prefix.iter().enumerate().any(|(index, right)| {
                        (key[index / 8] & (0x80 >> (index % 8)) != 0) != *right
                    })
                {
                    path.pop();
                    return Err(
                        "full-sync retained leaf does not match authenticated tree path".into(),
                    );
                }
                *leaves = leaves
                    .checked_add(1)
                    .ok_or("full-sync retained leaf overflow")?;
            }
            _ => {
                path.pop();
                return Err("full-sync retained tree node has invalid depth or shape".into());
            }
        }
        self.persist_cas_object(digest, &bytes)
            .map_err(|error| format!("persist full-sync retained node: {error}"))?;
        path.pop();
        Ok(())
    }

    pub fn fetch_object(
        &self,
        cut: &FormalFullSyncCutV1,
        content_hash: &str,
        retained_root_digest: Option<&str>,
        business_path: Option<Vec<String>>,
        expected_size: Option<u64>,
    ) -> Result<Vec<u8>, String> {
        if expected_size.is_some_and(|size| size == 0 || size > MAX_FULL_SYNC_RECORD_BYTES as u64) {
            return Err("full-sync object exceeds protocol size bound".into());
        }
        let chunk_limit =
            FormalFullSyncObjectChunkV1::bounded_payload_bytes(cut, content_hash)? as u64;
        let mut total_bytes = expected_size;
        let mut output = Vec::with_capacity(expected_size.unwrap_or(0) as usize);
        let mut offset = 0u64;
        loop {
            if total_bytes.is_some_and(|total| offset == total) {
                break;
            }
            let max_bytes =
                total_bytes.map_or(chunk_limit, |total| (total - offset).min(chunk_limit)) as u32;
            let request = FormalFullSyncObjectRequestV1 {
                schema_version: 1,
                grant: self
                    .config
                    .grant
                    .clone()
                    .ok_or("full-sync issuer grant missing")?,
                cut: cut.clone(),
                content_hash: content_hash.to_owned(),
                offset,
                max_bytes,
                retained_history_root_digest: retained_root_digest.map(str::to_owned),
                business_path: business_path.clone(),
            };
            request.validate()?;
            let chunk: FormalFullSyncObjectChunkV1 = self.post_signed(
                FORMAL_FULL_SYNC_OBJECT_PATH,
                request.clone(),
                MAX_FULL_SYNC_OBJECT_RESPONSE_BYTES,
            )?;
            chunk.validate_for(&request)?;
            if chunk.total_bytes == 0 || chunk.total_bytes > MAX_FULL_SYNC_RECORD_BYTES as u64 {
                return Err("full-sync object chunk total size outside protocol bound".into());
            }
            if total_bytes
                .replace(chunk.total_bytes)
                .is_some_and(|old| old != chunk.total_bytes)
                || expected_size.is_some_and(|expected| expected != chunk.total_bytes)
                || chunk.bytes.is_empty()
            {
                return Err("full-sync object chunk has inconsistent total size".into());
            }
            offset = offset
                .checked_add(chunk.bytes.len() as u64)
                .ok_or("full-sync object offset overflow")?;
            if offset > chunk.total_bytes {
                return Err("full-sync object transfer exceeded declared size".into());
            }
            output.extend_from_slice(&chunk.bytes);
        }
        let expected = total_bytes.ok_or("full-sync object response omitted total size")?;
        if output.len() as u64 != expected
            || blake3::hash(&output).to_hex().as_str() != content_hash
        {
            return Err("full-sync object transfer hash/size mismatch".into());
        }
        Ok(output)
    }

    pub(super) fn post_signed<Q, P>(
        &self,
        path: &str,
        request: Q,
        response_bound: usize,
    ) -> Result<P, String>
    where
        Q: Serialize,
        P: DeserializeOwned + Serialize,
    {
        if self.local_recovery_deadline.is_some() {
            return Err(
                "operation_recovery_required: local installation recovery cannot issue network I/O"
                    .into(),
            );
        }
        self.require_operation_active()?;
        let signed = authority::sign_read_request(path, request, &self.node_private_key_hex)?;
        if signed.subject_public_key != self.node_public_key_hex {
            return Err("full-sync request signer identity changed".into());
        }
        let request_digest = authority::request_digest(path, &signed)?;
        let provider = self
            .config
            .providers()
            .get(self.active_provider_index)
            .cloned()
            .ok_or("active full-sync provider is missing")?;
        let (status, bytes) = if let Some(exchange) = &self.shared_exchange {
            let body = serde_json::to_vec(&signed).map_err(|e| e.to_string())?;
            if body.len() > 256 * 1024 {
                return Err("full-sync request exceeds encoded body bound".into());
            }
            let response = exchange
                .exchange(
                    oasis7_game_client_formal::formal_sync_exchange::EncodedFullSyncExchange {
                        endpoint: &provider.endpoint,
                        path,
                        signed_body: &body,
                        response_bound,
                        request_timeout: Duration::from_millis(self.config.request_timeout_ms),
                    },
                )
                .map_err(|e| e.to_string())?;
            (response.status, response.body)
        } else {
            let url = format!("{}{}", provider.endpoint.trim_end_matches('/'), path);
            let response = self
                .http
                .post(url)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .json(&signed)
                .send()
                .map_err(|error| format!("full-sync transport: {error}"))?;
            let status = response.status().as_u16();
            let mut bytes = Vec::new();
            response
                .take(response_bound as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|error| error.to_string())?;
            (status, bytes)
        };
        if bytes.len() > response_bound {
            return Err("full-sync response exceeds endpoint-specific bound".into());
        }
        if !(200..300).contains(&status) {
            let envelope: StrictServiceEnvelope<FormalFullSyncServiceErrorV1> =
                serde_json::from_slice(&bytes)
                    .map_err(|_| format!("full-sync service HTTP {}", status))?;
            let response = envelope.into_signed();
            authority::verify_service_response(
                path,
                &request_digest,
                &response,
                &provider.trusted_service_public_key,
            )?;
            if response.payload.api_version != "oasis7.formal-live-error/v1" {
                return Err("full-sync service error schema mismatch".into());
            }
            return Err(format!(
                "full-sync service {} (HTTP {}): {}",
                response.payload.code,
                status,
                response
                    .payload
                    .message
                    .chars()
                    .take(512)
                    .collect::<String>()
            ));
        }
        let envelope: StrictServiceEnvelope<P> = serde_json::from_slice(&bytes)
            .map_err(|error| format!("full-sync response JSON: {error}"))?;
        let response = envelope.into_signed();
        authority::verify_service_response(
            path,
            &request_digest,
            &response,
            &provider.trusted_service_public_key,
        )?;
        Ok(response.payload)
    }
}
