use super::*;

impl NodeReplicationConfig {
    pub fn new(root_dir: impl Into<PathBuf>) -> Result<Self, NodeError> {
        let root_dir = root_dir.into();
        if root_dir.as_os_str().is_empty() {
            return Err(NodeError::InvalidConfig {
                reason: "replication root_dir cannot be empty".to_string(),
            });
        }
        Ok(Self {
            root_dir,
            signing_private_key_hex: None,
            signing_public_key_hex: None,
            enforce_signature: false,
            remote_writer_allowlist: BTreeSet::new(),
            fetch_requester_allowlist: BTreeSet::new(),
            allow_any_signed_fetch_requester: false,
            max_hot_commit_messages: DEFAULT_MAX_HOT_COMMIT_MESSAGES,
        })
    }

    pub fn with_signing_keypair(
        mut self,
        private_key_hex: impl Into<String>,
        public_key_hex: impl Into<String>,
    ) -> Result<Self, NodeError> {
        let private_key_hex = private_key_hex.into();
        let public_key_hex = public_key_hex.into();
        let signing_key = signing_key_from_hex(private_key_hex.as_str())?;
        let expected_public = hex::encode(signing_key.verifying_key().to_bytes());
        if expected_public != public_key_hex {
            return Err(NodeError::InvalidConfig {
                reason: "replication signing public key does not match private key".to_string(),
            });
        }
        self.signing_private_key_hex = Some(private_key_hex);
        self.signing_public_key_hex = Some(public_key_hex);
        self.enforce_signature = true;
        Ok(self)
    }

    pub fn with_remote_writer_allowlist(
        mut self,
        remote_writer_allowlist: Vec<String>,
    ) -> Result<Self, NodeError> {
        let mut normalized = BTreeSet::new();
        for writer_id in remote_writer_allowlist {
            let normalized_writer_id = normalize_replication_public_key_hex_for_config(
                writer_id.as_str(),
                "replication remote_writer_allowlist entry",
            )?;
            normalized.insert(normalized_writer_id);
        }
        self.remote_writer_allowlist = normalized;
        Ok(self)
    }

    pub fn with_fetch_requester_allowlist(
        mut self,
        fetch_requester_allowlist: Vec<String>,
    ) -> Result<Self, NodeError> {
        let mut normalized = BTreeSet::new();
        for requester_id in fetch_requester_allowlist {
            let normalized_requester_id = normalize_replication_public_key_hex_for_config(
                requester_id.as_str(),
                "replication fetch_requester_allowlist entry",
            )?;
            normalized.insert(normalized_requester_id);
        }
        self.fetch_requester_allowlist = normalized;
        Ok(self)
    }

    pub fn with_any_signed_fetch_requester_allowed(mut self, allowed: bool) -> Self {
        self.allow_any_signed_fetch_requester = allowed;
        self
    }

    pub fn with_max_hot_commit_messages(
        mut self,
        max_hot_commit_messages: usize,
    ) -> Result<Self, NodeError> {
        if max_hot_commit_messages == 0 {
            return Err(NodeError::InvalidConfig {
                reason: "replication max_hot_commit_messages must be positive".to_string(),
            });
        }
        self.max_hot_commit_messages = max_hot_commit_messages;
        Ok(self)
    }

    pub fn max_hot_commit_messages(&self) -> usize {
        self.max_hot_commit_messages
    }

    pub fn with_default_remote_writer_allowlist(
        mut self,
        defaults: impl IntoIterator<Item = String>,
    ) -> Result<Self, NodeError> {
        if !self.remote_writer_allowlist.is_empty() {
            return Ok(self);
        }
        let mut normalized = BTreeSet::new();
        for writer_id in defaults {
            let normalized_writer_id = normalize_replication_public_key_hex_for_config(
                writer_id.as_str(),
                "replication remote writer default",
            )?;
            normalized.insert(normalized_writer_id);
        }
        self.remote_writer_allowlist = normalized;
        Ok(self)
    }

    pub fn with_default_fetch_requester_allowlist(
        mut self,
        defaults: impl IntoIterator<Item = String>,
    ) -> Result<Self, NodeError> {
        if !self.fetch_requester_allowlist.is_empty() {
            return Ok(self);
        }
        let mut normalized = BTreeSet::new();
        for requester_id in defaults {
            let normalized_requester_id = normalize_replication_public_key_hex_for_config(
                requester_id.as_str(),
                "replication fetch requester default",
            )?;
            normalized.insert(normalized_requester_id);
        }
        self.fetch_requester_allowlist = normalized;
        Ok(self)
    }

    pub(super) fn signing_keypair(&self) -> Result<Option<ReplicationSigningKey>, NodeError> {
        match (
            self.signing_private_key_hex.as_deref(),
            self.signing_public_key_hex.as_deref(),
        ) {
            (Some(private_key_hex), Some(public_key_hex)) => {
                let signing_key = signing_key_from_hex(private_key_hex)?;
                let expected_public = hex::encode(signing_key.verifying_key().to_bytes());
                if expected_public != public_key_hex {
                    return Err(NodeError::InvalidConfig {
                        reason: "replication signing public key does not match private key"
                            .to_string(),
                    });
                }
                Ok(Some(ReplicationSigningKey {
                    signing_key,
                    public_key_hex: public_key_hex.to_string(),
                }))
            }
            (None, None) => Ok(None),
            _ => Err(NodeError::InvalidConfig {
                reason: "replication signing keypair must include both private/public".to_string(),
            }),
        }
    }

    pub fn consensus_signer(&self) -> Result<Option<(SigningKey, String)>, NodeError> {
        Ok(self
            .signing_keypair()?
            .map(|key| (key.signing_key, key.public_key_hex)))
    }

    pub fn enforce_consensus_signature(&self) -> bool {
        self.enforce_signature || self.signing_private_key_hex.is_some()
    }

    pub fn remote_writer_allowlist(&self) -> &BTreeSet<String> {
        &self.remote_writer_allowlist
    }

    pub fn authorize_fetch_commit_request(
        &self,
        request: &FetchCommitRequest,
    ) -> Result<(), NodeError> {
        let signing_payload = fetch_commit_request_signing_bytes(request)?;
        self.authorize_fetch_request(
            request.requester_public_key_hex.as_deref(),
            request.requester_signature_hex.as_deref(),
            signing_payload.as_slice(),
            "fetch-commit request",
        )
    }

    pub fn authorize_fetch_blob_request(
        &self,
        request: &FetchBlobRequest,
    ) -> Result<(), NodeError> {
        let signing_payload = fetch_blob_request_signing_bytes(request)?;
        self.authorize_fetch_request(
            request.requester_public_key_hex.as_deref(),
            request.requester_signature_hex.as_deref(),
            signing_payload.as_slice(),
            "fetch-blob request",
        )
    }

    fn authorize_fetch_request(
        &self,
        requester_public_key_hex: Option<&str>,
        requester_signature_hex: Option<&str>,
        signing_payload: &[u8],
        request_label: &str,
    ) -> Result<(), NodeError> {
        let require_auth = self.enforce_consensus_signature()
            || !self.fetch_requester_allowlist.is_empty()
            || self.allow_any_signed_fetch_requester
            || requester_public_key_hex.is_some()
            || requester_signature_hex.is_some();
        if !require_auth {
            return Ok(());
        }
        if self.fetch_requester_allowlist.is_empty() && !self.allow_any_signed_fetch_requester {
            return Err(NodeError::Replication {
                reason: format!(
                    "{request_label} authorization failed: replication fetch requester allowlist is empty while signature enforcement is enabled"
                ),
            });
        }
        let requester_public_key_hex =
            requester_public_key_hex.ok_or_else(|| NodeError::Replication {
                reason: format!(
                    "{request_label} authorization failed: missing requester_public_key_hex"
                ),
            })?;
        let requester_signature_hex =
            requester_signature_hex.ok_or_else(|| NodeError::Replication {
                reason: format!(
                    "{request_label} authorization failed: missing requester_signature_hex"
                ),
            })?;
        let normalized_requester_public_key_hex = normalize_replication_public_key_hex_for_request(
            requester_public_key_hex,
            &format!("{request_label} requester public key"),
        )?;
        verify_signed_fetch_request(
            normalized_requester_public_key_hex.as_str(),
            requester_signature_hex,
            signing_payload,
            request_label,
        )?;
        if self.allow_any_signed_fetch_requester {
            return Ok(());
        }
        if !self
            .fetch_requester_allowlist
            .contains(normalized_requester_public_key_hex.as_str())
        {
            return Err(NodeError::Replication {
                reason: format!(
                    "{request_label} requester is not authorized: requester_public_key_hex={normalized_requester_public_key_hex} authorized_fetch_requester_count={} authorized_fetch_requester_fingerprint={}",
                    self.fetch_requester_allowlist.len(),
                    allowlist_fingerprint(&self.fetch_requester_allowlist),
                ),
            });
        }
        Ok(())
    }

    pub(super) fn store_root(&self) -> PathBuf {
        self.root_dir.join("store")
    }
    pub(super) fn guard_state_path(&self) -> PathBuf {
        self.root_dir.join("replication_guard.json")
    }
    pub(super) fn remote_guard_state_path(&self) -> PathBuf {
        self.root_dir.join("replication_remote_guards.json")
    }
    pub(super) fn writer_state_path(&self, node_id: &str) -> PathBuf {
        self.root_dir
            .join(format!("replication_writer_state_{node_id}.json"))
    }
    pub(super) fn checked_writer_state_path(&self, node_id: &str) -> Result<PathBuf, NodeError> {
        let validated = support::validate_replication_node_id_path_component(node_id)?;
        Ok(self.writer_state_path(validated))
    }

    #[doc(hidden)]
    pub fn commit_message_path(&self, height: u64) -> PathBuf {
        self.root_dir
            .join(COMMIT_MESSAGE_DIR)
            .join(format!("{:020}.json", height))
    }
}

fn allowlist_fingerprint(allowlist: &BTreeSet<String>) -> String {
    blake3_hex(
        allowlist
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
            .as_bytes(),
    )
}
