//! Verified access to the separately rooted, compacted formal runtime history.
//!
//! The index root is carried by the canonical Snapshot and is signed indirectly
//! by the qualified record's `after_state_root`. It is deliberately independent
//! of that snapshot root: retention leaves never contain the current snapshot
//! hash, so an execution can build a new retention root without a hash cycle.
//!
//! This module is a storage/query boundary only. It does not authorize a caller
//! to read an owner-scoped result; the owning service must apply its existing
//! caller and privacy checks before returning a decoded value.

use crate::service_admission::{CanonicalIntentResultV1, FeedbackAckIntentV1};
use crate::world_event::WorldEvent;
use crate::{
    AgentIntentV2, CapabilityAuthorizationAuditReceipt, CapabilityAuthorizationNonceRecord,
    CapabilityInvocationContext,
};
use oasis7_formal_protocol::controlled_authority::formal::business_index::{
    BusinessIndexLeafKindV1, BusinessIndexLeafV1, BusinessIndexNodeReader, BusinessIndexRootV1,
};
use serde::{
    Deserialize, Serialize,
    de::{Error as DeError, SeqAccess, Visitor},
};
use std::fmt;

pub const FORMAL_RETAINED_HISTORY_SCHEMA_V1: u32 = 1;
const FORMAL_RETAINED_HISTORY_ROOT_DOMAIN: &str = "oasis7.formal.retained-history.root.v1";
const FORMAL_RETAINED_HISTORY_KEY_DOMAIN: &str = "oasis7.formal.retained-history.key.v1";

/// Snapshot field committed by the qualified `after_state_root`.
///
/// Keep this descriptor separate from the business-result tree. A caller must
/// not substitute an untrusted digest for this value and treat it as an anchor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormalRetainedHistoryRootV1 {
    pub schema_version: u32,
    pub index_root: BusinessIndexRootV1,
    pub root_digest: String,
}

impl FormalRetainedHistoryRootV1 {
    pub fn from_index_root(index_root: BusinessIndexRootV1) -> Result<Self, String> {
        index_root.validate()?;
        let mut value = Self {
            schema_version: FORMAL_RETAINED_HISTORY_SCHEMA_V1,
            index_root,
            root_digest: String::new(),
        };
        value.root_digest = value.compute_digest()?;
        Ok(value)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != FORMAL_RETAINED_HISTORY_SCHEMA_V1 {
            return Err("unsupported formal retained-history root schema".into());
        }
        self.index_root.validate()?;
        if self.root_digest.len() != 64
            || !self
                .root_digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
            || self.root_digest != self.compute_digest()?
        {
            return Err("formal retained-history root digest mismatch".into());
        }
        Ok(())
    }

    fn compute_digest(&self) -> Result<String, String> {
        let encoded = oasis7_wasm_abi::encode_canonical_cbor(&(
            FORMAL_RETAINED_HISTORY_ROOT_DOMAIN,
            self.schema_version,
            &self.index_root,
        ))
        .map_err(|error| error.to_string())?;
        Ok(blake3::hash(&encoded).to_hex().to_string())
    }
}

#[path = "formal_retained_history_snapshot.rs"]
mod snapshot_parent;
#[path = "formal_retained_history_tick.rs"]
mod tick_archive;
pub use snapshot_parent::VerifiedFormalRetainedHistoryParentV1;
pub use tick_archive::{
    PaidRetainedTickOriginalV1, PaidRetainedTickReadErrorV1, retained_tick_consensus_leaves,
};
#[path = "formal_retained_history_task_control.rs"]
mod task_control;
pub use task_control::{
    GameTaskControlLookupV1, game_task_result_lookup, game_task_result_matches,
};

#[path = "formal_retained_history_index_view.rs"]
mod index_view;
pub use index_view::FormalRetainedHistoryIndexViewV1;

/// Cardinality summary for the one remaining historical AgentIntent query.
/// The legacy behavior only needs zero/one/multiple, so archived epochs do not
/// need an unbounded set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "epoch", rename_all = "snake_case")]
pub enum DistinctReorgEpochSummaryV1 {
    Empty,
    Single(u64),
    Multiple { max_epoch: u64 },
}

impl DistinctReorgEpochSummaryV1 {
    pub fn merge_hot<'a>(
        current: &Self,
        epochs: impl IntoIterator<Item = &'a Option<u64>>,
    ) -> Self {
        let mut next = current.clone();
        for epoch in epochs.into_iter().flatten() {
            next = match next {
                Self::Empty => Self::Single(*epoch),
                Self::Single(existing) if existing == *epoch => Self::Single(existing),
                Self::Single(existing) => Self::Multiple {
                    max_epoch: existing.max(*epoch),
                },
                Self::Multiple { max_epoch } => Self::Multiple {
                    max_epoch: max_epoch.max(*epoch),
                },
            };
        }
        next
    }

    #[cfg(test)]
    pub fn from_hot<'a>(epochs: impl IntoIterator<Item = &'a Option<u64>>) -> Self {
        Self::merge_hot(&Self::Empty, epochs)
    }

    pub fn has_multiple(&self) -> bool {
        matches!(self, Self::Multiple { .. })
    }

    pub fn single_epoch(&self) -> Option<u64> {
        match self {
            Self::Single(epoch) => Some(*epoch),
            Self::Empty | Self::Multiple { .. } => None,
        }
    }

    pub fn max_epoch(&self) -> Option<u64> {
        match self {
            Self::Empty => None,
            Self::Single(epoch) => Some(*epoch),
            Self::Multiple { max_epoch } => Some(*max_epoch),
        }
    }
}

pub use oasis7_world_state_control::error::RetainedHistoryReadError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentChatIntentLookupV1 {
    pub agent_id: String,
    pub intent_id: String,
    pub owner_public_key_digest: String,
    pub player_id: String,
    pub world_id: String,
    pub branch_id: String,
    pub identity_generation: u64,
    pub reorg_epoch: u64,
    pub authority_scope: String,
}

impl AgentChatIntentLookupV1 {
    fn canonicalized(&self) -> Result<Self, RetainedHistoryReadError> {
        if [
            &self.agent_id,
            &self.intent_id,
            &self.owner_public_key_digest,
            &self.player_id,
            &self.world_id,
            &self.branch_id,
            &self.authority_scope,
        ]
        .iter()
        .any(|value| value.trim().is_empty())
            || self.identity_generation == 0
            || !is_digest(&self.owner_public_key_digest)
        {
            return Err(RetainedHistoryReadError::Invalid(
                "AgentChat retained lookup identity".into(),
            ));
        }
        Ok(self.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeedbackPublicationLookupV1 {
    pub agent_id: String,
    pub agent_session_id: String,
    pub agent_turn_id: String,
    pub decision_request_id: String,
    pub request_digest: String,
    pub feedback_id: String,
    pub runtime_receipt_id: Option<String>,
}

impl From<&FeedbackAckIntentV1> for FeedbackPublicationLookupV1 {
    fn from(value: &FeedbackAckIntentV1) -> Self {
        Self {
            agent_id: value.agent_id.clone(),
            agent_session_id: value.agent_session_id.clone(),
            agent_turn_id: value.agent_turn_id.clone(),
            decision_request_id: value.decision_request_id.clone(),
            request_digest: value.request_digest.clone(),
            feedback_id: value.feedback_id.clone(),
            runtime_receipt_id: value.runtime_receipt_id.clone(),
        }
    }
}

impl FeedbackPublicationLookupV1 {
    fn validate(&self) -> Result<(), RetainedHistoryReadError> {
        if [
            &self.agent_id,
            &self.agent_session_id,
            &self.agent_turn_id,
            &self.decision_request_id,
            &self.feedback_id,
        ]
        .iter()
        .any(|value| value.trim().is_empty() || value.len() > 256)
            || !is_correlation_key_digest(&self.request_digest)
            || self
                .runtime_receipt_id
                .as_deref()
                .is_some_and(|value| value.trim().is_empty() || value.len() > 256)
        {
            return Err(RetainedHistoryReadError::Invalid(
                "feedback publication retained lookup identity".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetainedCapabilityNonceV1 {
    pub nonce_key: String,
    pub record: CapabilityAuthorizationNonceRecord,
    pub receipt: CapabilityAuthorizationAuditReceipt,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub invocation_contexts: Vec<RetainedCapabilityInvocationContextV1>,
}

impl RetainedCapabilityNonceV1 {
    pub fn validate(&self) -> Result<(), String> {
        let receipt_id = self
            .record
            .committed_receipt_id
            .as_deref()
            .ok_or("retained capability nonce lacks committed receipt id")?;
        if self.nonce_key.trim().is_empty()
            || !is_digest(&self.nonce_key)
            || self.record.state != "committed"
            || self.receipt.receipt_id != receipt_id
            || !matches!(self.receipt.decision.as_str(), "accepted" | "denied")
            || self
                .receipt
                .world_head_after
                .is_none_or(|head| head <= self.receipt.world_head_before)
            || self.receipt.authorization_nonce_key_hash.as_deref() != Some(self.nonce_key.as_str())
            || self.record.request_hash != self.receipt.canonical_request_hash
            || self.record.outcome_hash != self.receipt.canonical_result_hash
        {
            return Err("retained capability nonce/receipt mismatch".into());
        }
        let (Some(grant_id), Some(response_nonce)) = (
            self.receipt.grant_id.as_deref(),
            self.receipt.response_nonce.as_deref(),
        ) else {
            if self.invocation_contexts.is_empty() {
                return Ok(());
            }
            return Err("retained capability nonce context has no receipt identity".into());
        };
        let canonical_context_key = capability_invocation_context_key(grant_id, response_nonce)?;
        let receipt_requires_context = self.receipt.presenter.is_some()
            && self.receipt.module_id.is_some()
            && self.receipt.module_version.is_some()
            && self.receipt.catalog_snapshot_id.is_some();
        if receipt_requires_context && self.invocation_contexts.is_empty() {
            return Err("retained capability nonce omitted its invocation context".into());
        }
        let mut seen_context_keys = std::collections::BTreeSet::new();
        for stored in &self.invocation_contexts {
            if !seen_context_keys.insert(stored.map_key.as_str())
                || stored.context.grant_id != grant_id
                || stored.context.response_nonce != response_nonce
                || (stored.map_key != canonical_context_key && stored.map_key != grant_id)
                || !invocation_context_matches_receipt(&stored.context, &self.receipt)?
            {
                return Err("retained capability invocation context mismatch".into());
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetainedCapabilityInvocationContextV1 {
    pub map_key: String,
    pub context: CapabilityInvocationContext,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetainedAgentIntentV1 {
    pub intent: AgentIntentV2,
    pub replay_identity_digest: String,
}

impl RetainedAgentIntentV1 {
    pub fn new(intent: AgentIntentV2) -> Result<Self, String> {
        let replay_identity_digest = agent_intent_replay_identity_digest(&intent)?;
        let value = Self {
            intent,
            replay_identity_digest,
        };
        value.validate()?;
        Ok(value)
    }

    pub fn validate(&self) -> Result<(), String> {
        if !is_terminal_agent_intent(&self.intent.status)
            || self.intent.intent_id.trim().is_empty()
            || self.replay_identity_digest != agent_intent_replay_identity_digest(&self.intent)?
        {
            return Err("retained AgentIntent terminal replay identity mismatch".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetainedWorldServiceResultV1 {
    pub correlation_key_digest: String,
    #[serde(
        serialize_with = "serialize_bytes",
        deserialize_with = "deserialize_bytes"
    )]
    pub canonical_result_cbor: Vec<u8>,
    pub canonical_result_digest: String,
}

#[path = "formal_retained_history_journal.rs"]
mod journal_history;
pub use journal_history::{
    RetainedJournalEventV1, RetainedJournalTickLocatorV1, retained_tick_journal_leaf,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetainedOwnerChatNonceHighWaterV1 {
    pub owner_public_key_digest: String,
    pub high_water_nonce: u64,
    pub witness_result_key_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetainedResultRefsV1 {
    /// Two authenticated references suffice to preserve the existing
    /// zero/one/ambiguous result semantics without a growing hot-world list.
    pub result_key_digests: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetainedTaskChainV1 {
    pub head: String,
    pub count: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetainedTaskChainLinkV1 {
    pub result_key_digest: String,
    pub previous: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(
    clippy::large_enum_variant,
    reason = "Preserve the typed retained-leaf schema and APIs; archive IO owns only one decoded leaf at a time."
)]
pub enum RetainedHistoryLeafV1 {
    WorldServiceResult(RetainedWorldServiceResultV1),
    JournalEvent(RetainedJournalEventV1),
    JournalTickLocator(RetainedJournalTickLocatorV1),
    TickConsensusRecord(tick_archive::RetainedTickConsensusRecordV1),
    TickConsensusHeight(tick_archive::RetainedTickConsensusHeightV1),
    OwnerChatNonceHighWater(RetainedOwnerChatNonceHighWaterV1),
    AgentChatIntentIndex(RetainedResultRefsV1),
    FeedbackPublicationIndex(RetainedResultRefsV1),
    GameTaskControlIndex(RetainedResultRefsV1),
    GameTaskControlChainIndex(RetainedTaskChainV1),
    GameTaskControlLink(RetainedTaskChainLinkV1),
    CapabilityNonce(RetainedCapabilityNonceV1),
    AgentIntent(RetainedAgentIntentV1),
    AgentIntentReorgEpochs(DistinctReorgEpochSummaryV1),
}

#[derive(Serialize)]
struct CapabilityInvocationContextKeyV1<'a> {
    grant_id: &'a str,
    response_nonce: &'a str,
}

pub fn capability_invocation_context_key(
    grant_id: &str,
    response_nonce: &str,
) -> Result<String, String> {
    if grant_id.trim().is_empty() || response_nonce.trim().is_empty() {
        return Err("retained capability invocation context identity is empty".into());
    }
    oasis7_wasm_abi::canonical_hash(&CapabilityInvocationContextKeyV1 {
        grant_id,
        response_nonce,
    })
    .map_err(|error| error.to_string())
}

pub fn invocation_context_matches_receipt(
    context: &CapabilityInvocationContext,
    receipt: &CapabilityAuthorizationAuditReceipt,
) -> Result<bool, String> {
    Ok(
        serde_json::to_value(&context.subject).map_err(|error| error.to_string())?
            == receipt.subject
            && serde_json::to_value(&context.presenter).map_err(|error| error.to_string())?
                == receipt.presenter.clone().unwrap_or_default()
            && serde_json::to_value(&context.audience).map_err(|error| error.to_string())?
                == receipt.audience
            && Some(context.module_id.as_str()) == receipt.module_id.as_deref()
            && Some(context.module_version.as_str()) == receipt.module_version.as_deref()
            && Some(context.catalog_snapshot_id.as_str()) == receipt.catalog_snapshot_id.as_deref(),
    )
}

pub fn retained_key_digest<T: Serialize>(
    namespace: &str,
    key: &T,
) -> Result<String, RetainedHistoryReadError> {
    let encoded = oasis7_wasm_abi::encode_canonical_cbor(&(
        FORMAL_RETAINED_HISTORY_KEY_DOMAIN,
        namespace,
        key,
    ))
    .map_err(|error| RetainedHistoryReadError::Invalid(error.to_string()))?;
    Ok(blake3::hash(&encoded).to_hex().to_string())
}

pub fn encode_retained_leaf(value: &RetainedHistoryLeafV1) -> Result<Vec<u8>, String> {
    oasis7_wasm_abi::encode_canonical_cbor(value).map_err(|error| error.to_string())
}

pub fn retained_leaf(
    key_digest: String,
    value: &RetainedHistoryLeafV1,
) -> Result<BusinessIndexLeafV1, String> {
    Ok(BusinessIndexLeafV1 {
        key_digest,
        kind: retained_leaf_kind(value),
        canonical_value: encode_retained_leaf(value)?,
    })
}

fn retained_leaf_kind(value: &RetainedHistoryLeafV1) -> BusinessIndexLeafKindV1 {
    match value {
        RetainedHistoryLeafV1::WorldServiceResult(_)
        | RetainedHistoryLeafV1::JournalEvent(_)
        | RetainedHistoryLeafV1::JournalTickLocator(_)
        | RetainedHistoryLeafV1::TickConsensusRecord(_)
        | RetainedHistoryLeafV1::TickConsensusHeight(_)
        | RetainedHistoryLeafV1::CapabilityNonce(_)
        | RetainedHistoryLeafV1::AgentIntent(_) => BusinessIndexLeafKindV1::Outcome,
        RetainedHistoryLeafV1::OwnerChatNonceHighWater(_)
        | RetainedHistoryLeafV1::AgentChatIntentIndex(_)
        | RetainedHistoryLeafV1::FeedbackPublicationIndex(_)
        | RetainedHistoryLeafV1::GameTaskControlIndex(_)
        | RetainedHistoryLeafV1::GameTaskControlChainIndex(_)
        | RetainedHistoryLeafV1::GameTaskControlLink(_)
        | RetainedHistoryLeafV1::AgentIntentReorgEpochs(_) => {
            BusinessIndexLeafKindV1::CommitMetadata
        }
    }
}

pub fn digest_text(namespace: &str, value: &str) -> Result<String, String> {
    let encoded = oasis7_wasm_abi::encode_canonical_cbor(&(namespace, value))
        .map_err(|error| error.to_string())?;
    Ok(blake3::hash(&encoded).to_hex().to_string())
}

pub fn agent_intent_replay_identity_digest(intent: &AgentIntentV2) -> Result<String, String> {
    let encoded = oasis7_wasm_abi::encode_canonical_cbor(&(
        "oasis7.agent-intent.retained-replay-identity.v1",
        &intent.actor_id,
        &intent.agent_id,
        &intent.intent_id,
        &intent.kind,
        &intent.source,
        &intent.request_digest,
        intent.intent_tick,
        &intent.world_id,
        intent.reorg_epoch,
        &intent.authority_scope,
    ))
    .map_err(|error| error.to_string())?;
    Ok(blake3::hash(&encoded).to_hex().to_string())
}

pub fn is_terminal_agent_intent(status: &str) -> bool {
    matches!(
        status,
        "completed" | "rejected" | "expired" | "cancelled" | "superseded"
    )
}

pub fn validate_result_refs(refs: &[String]) -> Result<(), RetainedHistoryReadError> {
    if refs.is_empty()
        || refs.len() > 2
        || refs.windows(2).any(|pair| pair[0] >= pair[1])
        || refs.iter().any(|value| !is_correlation_key_digest(value))
    {
        return Err(RetainedHistoryReadError::Invalid(
            "retained result index references are malformed".into(),
        ));
    }
    Ok(())
}

pub fn is_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn is_correlation_key_digest(value: &str) -> bool {
    value.strip_prefix("blake3:").is_some_and(|digest| {
        is_digest(digest) && digest.bytes().all(|byte| !byte.is_ascii_uppercase())
    })
}

pub fn chat_result_matches(
    result: &CanonicalIntentResultV1,
    lookup: &AgentChatIntentLookupV1,
) -> Result<bool, RetainedHistoryReadError> {
    if result.rejected.is_some()
        || result
            .receipt
            .get("intent_id")
            .and_then(serde_json::Value::as_str)
            != Some(lookup.intent_id.as_str())
    {
        return Ok(false);
    }
    let crate::service_admission::WorldServicePayloadV1::AgentChat(request) =
        &result.request.signed_payload
    else {
        return Ok(false);
    };
    let Some(auth) = request.auth.as_ref() else {
        return Ok(false);
    };
    let Some(authority) = request.canonical_authority.as_ref() else {
        return Ok(false);
    };
    let public_key_digest = digest_text("owner-public-key", &auth.public_key)
        .map_err(RetainedHistoryReadError::Invalid)?;
    Ok(request.agent_id == lookup.agent_id
        && public_key_digest == lookup.owner_public_key_digest
        && auth.player_id == lookup.player_id
        && request.world_id.as_deref() == Some(lookup.world_id.as_str())
        && request.reorg_epoch == Some(lookup.reorg_epoch)
        && request.authority_scope.as_deref() == Some(lookup.authority_scope.as_str())
        && authority.branch_id == lookup.branch_id
        && authority.agent_identity_generation == lookup.identity_generation)
}

pub fn feedback_result_matches(
    result: &CanonicalIntentResultV1,
    lookup: &FeedbackPublicationLookupV1,
) -> bool {
    result.rejected.is_none()
        && matches!(&result.request.signed_payload,
            crate::service_admission::WorldServicePayloadV1::Cognition(signed)
                if signed.request.request.agent_id == lookup.agent_id
                    && signed.request.request.agent_session_id == lookup.agent_session_id
                    && signed.request.request.agent_turn_id == lookup.agent_turn_id
                    && signed.request.request.decision_request_id == lookup.decision_request_id
                    && signed.request.request.request_digest == lookup.request_digest)
        && result
            .receipt
            .get("lineage")
            .and_then(|value| value.get("feedback_id"))
            .and_then(serde_json::Value::as_str)
            == Some(lookup.feedback_id.as_str())
        && result
            .receipt
            .get("lineage")
            .and_then(|value| value.get("receipt_id"))
            .and_then(serde_json::Value::as_str)
            == lookup.runtime_receipt_id.as_deref()
}

fn serialize_bytes<S>(value: &[u8], serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    serializer.serialize_bytes(value)
}

fn deserialize_bytes<'de, D>(deserializer: D) -> Result<Vec<u8>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct BytesVisitor;
    impl<'de> Visitor<'de> for BytesVisitor {
        type Value = Vec<u8>;
        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a byte string")
        }
        fn visit_bytes<E>(self, value: &[u8]) -> Result<Self::Value, E>
        where
            E: DeError,
        {
            Ok(value.to_vec())
        }
        fn visit_byte_buf<E>(self, value: Vec<u8>) -> Result<Self::Value, E>
        where
            E: DeError,
        {
            Ok(value)
        }
        fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
        where
            A: SeqAccess<'de>,
        {
            let mut value = Vec::new();
            while let Some(byte) = sequence.next_element()? {
                value.push(byte);
            }
            Ok(value)
        }
    }
    deserializer.deserialize_bytes(BytesVisitor)
}

#[cfg(test)]
#[path = "formal_retained_history_tests.rs"]
mod tests;
