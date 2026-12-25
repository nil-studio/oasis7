//! Read-only index view and typed leaf query accessors for formal retained history.

use super::*;

/// Read-only view of a retained index root. A view can be built from a
/// qualified parent or from a delta that was recomputed against that parent;
/// it does not itself represent a formal anchor or authorize installation.
#[derive(Debug, Clone)]
pub struct FormalRetainedHistoryIndexViewV1 {
    pub(super) root: FormalRetainedHistoryRootV1,
}

impl FormalRetainedHistoryIndexViewV1 {
    pub fn from_validated_root(root: FormalRetainedHistoryRootV1) -> Result<Self, String> {
        root.validate()?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &FormalRetainedHistoryRootV1 {
        &self.root
    }
}

macro_rules! impl_retained_history_read_methods {
    ($target:ty) => {
        impl $target {
            pub fn read_world_service_result(
                &self,
                correlation_key_digest: &str,
                reader: &impl BusinessIndexNodeReader,
            ) -> Result<Option<CanonicalIntentResultV1>, RetainedHistoryReadError> {
                if !is_correlation_key_digest(correlation_key_digest) {
                    return Err(RetainedHistoryReadError::Invalid(
                        "WorldService correlation key digest is malformed".into(),
                    ));
                }
                let key = retained_key_digest("world-service-result", &correlation_key_digest)?;
                let entry = match self.read_leaf(&key, reader)? {
                    None => return Ok(None),
                    Some(RetainedHistoryLeafV1::WorldServiceResult(entry)) => entry,
                    Some(_) => {
                        return Err(RetainedHistoryReadError::Invalid(
                            "retained WorldService result leaf kind mismatch".into(),
                        ));
                    }
                };
                if entry.correlation_key_digest != correlation_key_digest {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained WorldService result key mismatch".into(),
                    ));
                }
                let result: CanonicalIntentResultV1 =
                    serde_cbor::from_slice(&entry.canonical_result_cbor)
                        .map_err(|error| RetainedHistoryReadError::Invalid(error.to_string()))?;
                let exact = serde_cbor::to_vec(&result)
                    .map_err(|error| RetainedHistoryReadError::Invalid(error.to_string()))?;
                if exact != entry.canonical_result_cbor
                    || blake3::hash(&exact).to_hex().to_string() != entry.canonical_result_digest
                {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained WorldService result bytes are not canonical".into(),
                    ));
                }
                let recomputed = crate::service_admission::correlation::key_digest(
                    &result.request.correlation.key,
                )
                .map_err(RetainedHistoryReadError::Invalid)?;
                if recomputed != correlation_key_digest {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained WorldService result correlation mismatch".into(),
                    ));
                }
                let as_json = serde_json::to_value(&result)
                    .map_err(|error| RetainedHistoryReadError::Invalid(error.to_string()))?;
                crate::service_admission::correlation::validate_result(
                    correlation_key_digest,
                    &as_json,
                )
                .map_err(RetainedHistoryReadError::Invalid)?;
                Ok(Some(result))
            }

            pub fn read_journal_event(
                &self,
                event_id_era: u64,
                event_id: u64,
                reader: &impl BusinessIndexNodeReader,
            ) -> Result<Option<WorldEvent>, RetainedHistoryReadError> {
                if event_id == 0 {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained journal event id is zero".into(),
                    ));
                }
                let key = retained_key_digest("world-journal-event", &(event_id_era, event_id))?;
                let entry = match self.read_leaf(&key, reader)? {
                    None => return Ok(None),
                    Some(RetainedHistoryLeafV1::JournalEvent(entry)) => entry,
                    Some(_) => {
                        return Err(RetainedHistoryReadError::Invalid(
                            "retained journal event leaf kind mismatch".into(),
                        ));
                    }
                };
                if entry.event_id_era != event_id_era || entry.event_id != event_id {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained journal event key mismatch".into(),
                    ));
                }
                entry
                    .decode()
                    .map(Some)
                    .map_err(RetainedHistoryReadError::Invalid)
            }

            /// Authenticated lookup used by owner chat's nonce fence. A missing CAS
            /// node is returned as `Unavailable`; it can never be mistaken for no prior
            /// nonce record.
            pub fn owner_chat_nonce_high_water(
                &self,
                public_key: &str,
                reader: &impl BusinessIndexNodeReader,
            ) -> Result<Option<u64>, RetainedHistoryReadError> {
                if public_key.trim().is_empty() {
                    return Err(RetainedHistoryReadError::Invalid(
                        "owner public key is empty".into(),
                    ));
                }
                let public_key_digest = digest_text("owner-public-key", public_key)
                    .map_err(RetainedHistoryReadError::Invalid)?;
                let key = retained_key_digest("owner-chat-nonce-high-water", &public_key_digest)?;
                let entry = match self.read_leaf(&key, reader)? {
                    None => return Ok(None),
                    Some(RetainedHistoryLeafV1::OwnerChatNonceHighWater(entry)) => entry,
                    Some(_) => {
                        return Err(RetainedHistoryReadError::Invalid(
                            "retained owner nonce index leaf kind mismatch".into(),
                        ));
                    }
                };
                if entry.owner_public_key_digest != public_key_digest {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained owner nonce key mismatch".into(),
                    ));
                }
                let witness = self
                    .read_world_service_result(&entry.witness_result_key_digest, reader)?
                    .ok_or_else(|| {
                        RetainedHistoryReadError::Invalid(
                            "retained owner nonce high-water witness is absent".into(),
                        )
                    })?;
                let witnessed_nonce = match &witness.request.signed_payload {
                    crate::service_admission::WorldServicePayloadV1::AgentChat(request) => {
                        if let Some(auth) = request.auth.as_ref()
                            && digest_text("owner-public-key", &auth.public_key)
                                .map_err(RetainedHistoryReadError::Invalid)?
                                == public_key_digest
                        {
                            Some(auth.nonce)
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                if witnessed_nonce != Some(entry.high_water_nonce) {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained owner nonce high-water witness mismatch".into(),
                    ));
                }
                Ok(Some(entry.high_water_nonce))
            }

            pub fn agent_chat_intent_results(
                &self,
                lookup: &AgentChatIntentLookupV1,
                reader: &impl BusinessIndexNodeReader,
            ) -> Result<Vec<CanonicalIntentResultV1>, RetainedHistoryReadError> {
                let lookup = lookup.canonicalized()?;
                let key = retained_key_digest("agent-chat-intent", &lookup)?;
                let entry = match self.read_leaf(&key, reader)? {
                    None => return Ok(Vec::new()),
                    Some(RetainedHistoryLeafV1::AgentChatIntentIndex(entry)) => entry,
                    Some(_) => {
                        return Err(RetainedHistoryReadError::Invalid(
                            "retained AgentChat index leaf kind mismatch".into(),
                        ));
                    }
                };
                validate_result_refs(&entry.result_key_digests)?;
                let mut results = Vec::with_capacity(entry.result_key_digests.len());
                for result_key_digest in entry.result_key_digests {
                    let result = self
                        .read_world_service_result(&result_key_digest, reader)?
                        .ok_or_else(|| {
                            RetainedHistoryReadError::Invalid(
                                "retained chat index points to an absent result".into(),
                            )
                        })?;
                    if !chat_result_matches(&result, &lookup)? {
                        return Err(RetainedHistoryReadError::Invalid(
                            "retained chat index points to a nonmatching result".into(),
                        ));
                    }
                    results.push(result);
                }
                Ok(results)
            }

            pub fn feedback_publication_exists(
                &self,
                lookup: &FeedbackPublicationLookupV1,
                reader: &impl BusinessIndexNodeReader,
            ) -> Result<bool, RetainedHistoryReadError> {
                lookup.validate()?;
                let key = retained_key_digest("feedback-publication", lookup)?;
                let entry = match self.read_leaf(&key, reader)? {
                    None => return Ok(false),
                    Some(RetainedHistoryLeafV1::FeedbackPublicationIndex(entry)) => entry,
                    Some(_) => {
                        return Err(RetainedHistoryReadError::Invalid(
                            "retained feedback index leaf kind mismatch".into(),
                        ));
                    }
                };
                if entry.result_key_digests.is_empty() || entry.result_key_digests.len() > 1 {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained feedback index cardinality".into(),
                    ));
                }
                let result = self
                    .read_world_service_result(&entry.result_key_digests[0], reader)?
                    .ok_or_else(|| {
                        RetainedHistoryReadError::Invalid(
                            "retained feedback index points to an absent result".into(),
                        )
                    })?;
                if !feedback_result_matches(&result, lookup) {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained feedback index points to a nonmatching result".into(),
                    ));
                }
                Ok(true)
            }

            pub fn game_task_control_results(
                &self,
                lookup: &GameTaskControlLookupV1,
                reader: &impl BusinessIndexNodeReader,
            ) -> Result<Vec<CanonicalIntentResultV1>, RetainedHistoryReadError> {
                let lookup = lookup.canonicalized()?;
                // The old two-reference create/ambiguity index stays readable;
                // complete revision chains use a distinct namespace and leaf schema.
                let old_key = retained_key_digest("game-task-control", &lookup)?;
                let mut results = match self.read_leaf(&old_key, reader)? {
                    None => Vec::new(),
                    Some(RetainedHistoryLeafV1::GameTaskControlIndex(entry)) => {
                        validate_result_refs(&entry.result_key_digests)?;
                        let mut legacy = Vec::new();
                        for reference in entry.result_key_digests {
                            let result = self
                                .read_world_service_result(&reference, reader)?
                                .ok_or_else(|| {
                                    RetainedHistoryReadError::Invalid(
                                        "legacy task index result absent".into(),
                                    )
                                })?;
                            if !game_task_result_matches(&result, &lookup)? {
                                return Err(RetainedHistoryReadError::Invalid(
                                    "legacy task index scope mismatch".into(),
                                ));
                            }
                            legacy.push(result);
                        }
                        legacy
                    }
                    Some(_) => {
                        return Err(RetainedHistoryReadError::Invalid(
                            "legacy task index leaf type mismatch".into(),
                        ));
                    }
                };
                let key = retained_key_digest("game-task-control-chain-v1", &lookup)?;
                let entry = match self.read_leaf(&key, reader)? {
                    None => return Ok(results),
                    Some(RetainedHistoryLeafV1::GameTaskControlChainIndex(entry)) => entry,
                    Some(_) => {
                        return Err(RetainedHistoryReadError::Invalid(
                            "retained task chain head type mismatch".into(),
                        ));
                    }
                };
                if entry.count == 0 {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained task chain is empty".into(),
                    ));
                }
                if entry.count > 4096 {
                    return Err(RetainedHistoryReadError::Unavailable(
                        "retained task chain exceeds query budget".into(),
                    ));
                }
                let mut chain_count = 0usize;
                let mut cursor = Some(entry.head);
                let mut seen = std::collections::BTreeSet::new();
                while let Some(reference) = cursor {
                    if chain_count >= entry.count as usize
                        || !seen.insert(reference.clone())
                        || !is_correlation_key_digest(&reference)
                    {
                        return Err(RetainedHistoryReadError::Invalid(
                            "retained task chain count/cycle/reference mismatch".into(),
                        ));
                    }
                    let key = retained_key_digest("game-task-control-link", &reference)?;
                    let Some(RetainedHistoryLeafV1::GameTaskControlLink(link)) =
                        self.read_leaf(&key, reader)?
                    else {
                        return Err(RetainedHistoryReadError::Invalid(
                            "retained task chain link absent".into(),
                        ));
                    };
                    if link.result_key_digest != reference {
                        return Err(RetainedHistoryReadError::Invalid(
                            "retained task chain link identity mismatch".into(),
                        ));
                    }
                    let result = self
                        .read_world_service_result(&reference, reader)?
                        .ok_or_else(|| {
                            RetainedHistoryReadError::Invalid(
                                "retained task chain result absent".into(),
                            )
                        })?;
                    if !game_task_result_matches(&result, &lookup)? {
                        return Err(RetainedHistoryReadError::Invalid(
                            "retained task chain result scope mismatch".into(),
                        ));
                    }
                    cursor = link.previous;
                    results.push(result);
                    chain_count += 1;
                }
                if chain_count != entry.count as usize {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained task chain incomplete".into(),
                    ));
                }
                Ok(results)
            }

            pub fn capability_nonce_record(
                &self,
                nonce_key: &str,
                reader: &impl BusinessIndexNodeReader,
            ) -> Result<Option<RetainedCapabilityNonceV1>, RetainedHistoryReadError> {
                if !is_digest(nonce_key) {
                    return Err(RetainedHistoryReadError::Invalid(
                        "capability nonce key is malformed".into(),
                    ));
                }
                let key = retained_key_digest("capability-nonce", &nonce_key)?;
                let entry = match self.read_leaf(&key, reader)? {
                    None => return Ok(None),
                    Some(RetainedHistoryLeafV1::CapabilityNonce(entry)) => entry,
                    Some(_) => {
                        return Err(RetainedHistoryReadError::Invalid(
                            "retained capability nonce leaf kind mismatch".into(),
                        ));
                    }
                };
                if entry.nonce_key != nonce_key {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained capability nonce key mismatch".into(),
                    ));
                }
                entry
                    .validate()
                    .map_err(RetainedHistoryReadError::Invalid)?;
                Ok(Some(entry))
            }

            /// Restore the exact invocation context used by a previously committed
            /// command. Preserve the original lookup precedence: the canonical
            /// `(grant_id, response_nonce)` entry wins, followed by the legacy
            /// grant-id alias.
            pub fn capability_invocation_context_for_nonce(
                &self,
                nonce_key: &str,
                reader: &impl BusinessIndexNodeReader,
            ) -> Result<Option<CapabilityInvocationContext>, RetainedHistoryReadError> {
                let Some(entry) = self.capability_nonce_record(nonce_key, reader)? else {
                    return Ok(None);
                };
                let Some(grant_id) = entry.receipt.grant_id.as_deref() else {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained capability nonce lacks grant id".into(),
                    ));
                };
                let Some(response_nonce) = entry.receipt.response_nonce.as_deref() else {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained capability nonce lacks response nonce".into(),
                    ));
                };
                let canonical_key = capability_invocation_context_key(grant_id, response_nonce)
                    .map_err(RetainedHistoryReadError::Invalid)?;
                let selected = entry
                    .invocation_contexts
                    .iter()
                    .find(|stored| stored.map_key == canonical_key)
                    .or_else(|| {
                        entry
                            .invocation_contexts
                            .iter()
                            .find(|stored| stored.map_key == grant_id)
                    });
                Ok(selected.map(|stored| stored.context.clone()))
            }

            pub fn agent_intent(
                &self,
                intent_id: &str,
                reader: &impl BusinessIndexNodeReader,
            ) -> Result<Option<RetainedAgentIntentV1>, RetainedHistoryReadError> {
                if intent_id.trim().is_empty() {
                    return Err(RetainedHistoryReadError::Invalid(
                        "AgentIntent id is empty".into(),
                    ));
                }
                let key = retained_key_digest("agent-intent", &intent_id)?;
                let entry = match self.read_leaf(&key, reader)? {
                    None => return Ok(None),
                    Some(RetainedHistoryLeafV1::AgentIntent(entry)) => entry,
                    Some(_) => {
                        return Err(RetainedHistoryReadError::Invalid(
                            "retained AgentIntent leaf kind mismatch".into(),
                        ));
                    }
                };
                if entry.intent.intent_id != intent_id {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained AgentIntent key mismatch".into(),
                    ));
                }
                entry
                    .validate()
                    .map_err(RetainedHistoryReadError::Invalid)?;
                Ok(Some(entry))
            }

            pub fn archived_reorg_epoch_summary(
                &self,
                reader: &impl BusinessIndexNodeReader,
            ) -> Result<DistinctReorgEpochSummaryV1, RetainedHistoryReadError> {
                let key = retained_key_digest("agent-intent-reorg-epochs", &())?;
                match self.read_leaf(&key, reader)? {
                    Some(RetainedHistoryLeafV1::AgentIntentReorgEpochs(summary)) => Ok(summary),
                    Some(_) => Err(RetainedHistoryReadError::Invalid(
                        "retained AgentIntent epoch summary kind mismatch".into(),
                    )),
                    None => Ok(DistinctReorgEpochSummaryV1::Empty),
                }
            }

            pub fn read_leaf(
                &self,
                key_digest: &str,
                reader: &impl BusinessIndexNodeReader,
            ) -> Result<Option<RetainedHistoryLeafV1>, RetainedHistoryReadError> {
                let leaf = self
                    .root
                    .index_root
                    .get(key_digest, reader)
                    .map_err(RetainedHistoryReadError::Unavailable)?;
                let Some(leaf) = leaf else {
                    // BusinessIndexRoot::get traverses and authenticates the complete
                    // sparse path before returning absence.
                    return Ok(None);
                };
                if leaf.key_digest != key_digest {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained-history leaf key mismatch".into(),
                    ));
                }
                let decoded: RetainedHistoryLeafV1 = serde_cbor::from_slice(&leaf.canonical_value)
                    .map_err(|error| RetainedHistoryReadError::Invalid(error.to_string()))?;
                if leaf.kind != retained_leaf_kind(&decoded) {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained-history leaf kind does not match its value type".into(),
                    ));
                }
                let encoded =
                    encode_retained_leaf(&decoded).map_err(RetainedHistoryReadError::Invalid)?;
                if encoded != leaf.canonical_value {
                    return Err(RetainedHistoryReadError::Invalid(
                        "retained-history leaf is not canonical".into(),
                    ));
                }
                Ok(Some(decoded))
            }
        }
    };
}

impl VerifiedFormalRetainedHistoryParentV1 {
    /// Planner reads are rooted in the qualified parent, while general query
    /// methods are exposed only by the explicit index view.
    pub fn read_leaf(
        &self,
        key_digest: &str,
        reader: &impl BusinessIndexNodeReader,
    ) -> Result<Option<RetainedHistoryLeafV1>, RetainedHistoryReadError> {
        self.index_view().read_leaf(key_digest, reader)
    }
}

impl_retained_history_read_methods!(FormalRetainedHistoryIndexViewV1);
