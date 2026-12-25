//! Shared validation and streaming JSON byte-budget helpers for formal BFT read contracts.
use super::{ContractError, FormalReadAnchorRefV1, WorldIdentity};
use serde::Serialize;

/// Count encoded bytes without constructing another potentially oversized
/// response allocation. `serde_json` stops as soon as this budget is exhausted.
pub(super) struct JsonByteBudget(pub(super) usize);

impl std::io::Write for JsonByteBudget {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(bytes.len())
            .ok_or_else(|| std::io::Error::other("formal BFT prefix JSON byte capacity"))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(super) fn enforce_streaming_json_budget<T: Serialize>(
    value: &T,
    max_bytes: usize,
    error_message: &'static str,
) -> Result<(), ContractError> {
    let mut counter = JsonByteBudget(max_bytes);
    serde_json::to_writer(&mut counter, value).map_err(|_| ContractError(error_message))
}

pub(super) fn valid_hex_bytes(value: &str, maximum: usize) -> bool {
    !value.is_empty()
        && value.len().is_multiple_of(2)
        && value.len() <= maximum.saturating_mul(2)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn valid_bft_scope_id(scope_id: &str) -> bool {
    scope_id == "public"
        || scope_id
            .strip_prefix("agent:")
            .is_some_and(|id| !id.trim().is_empty() && id.len() <= 256)
}

pub(super) fn validate_exact_cut_pin(height: u64, id: &str) -> Result<(), ContractError> {
    if height == 0 || !is_digest(id) {
        return Err(ContractError("formal BFT exact cut pin"));
    }
    Ok(())
}

pub(super) struct BftRequestEnvelopeRef<'a> {
    pub(super) schema_version: u32,
    pub(super) expected_schema_version: u32,
    pub(super) contract_version: u32,
    pub(super) expected_contract_version: u32,
    pub(super) world: &'a WorldIdentity,
    pub(super) scope_id: &'a str,
    pub(super) observation_nonce: &'a str,
    pub(super) handoff_anchor: &'a FormalReadAnchorRefV1,
    pub(super) target_config_digest: &'a str,
    pub(super) activation_digest: &'a str,
}

pub(super) fn validate_bft_request_envelope(
    envelope: BftRequestEnvelopeRef<'_>,
) -> Result<(), ContractError> {
    if envelope.schema_version != envelope.expected_schema_version
        || envelope.contract_version != envelope.expected_contract_version
        || envelope.observation_nonce.len() != 64
        || !is_digest(envelope.observation_nonce)
        || !is_digest(envelope.target_config_digest)
        || !is_digest(envelope.activation_digest)
        || !valid_bft_scope_id(envelope.scope_id)
    {
        return Err(ContractError("formal BFT read request schema/binding"));
    }
    envelope.world.validate()?;
    envelope.handoff_anchor.validate()
}

pub(super) fn validate_h_anchored_prefix_distance(
    target_height: u64,
    anchor_position: u64,
    max_heights: u64,
) -> Result<(), ContractError> {
    let distance = target_height
        .checked_sub(anchor_position)
        .ok_or(ContractError("formal BFT prefix target precedes H"))?;
    if distance == 0 || distance > max_heights {
        return Err(ContractError(
            "formal BFT prefix target exceeds H-anchored capacity",
        ));
    }
    Ok(())
}

pub(super) fn validate_bft_head_digests(
    height: u64,
    primary_id: &str,
    secondary_digest: &str,
    state_root: &str,
    post_manifest_hash: &str,
    projection_root: &str,
) -> Result<(), ContractError> {
    if height == 0
        || !is_digest(primary_id)
        || !is_digest(secondary_digest)
        || !is_digest(state_root)
        || !is_digest(post_manifest_hash)
        || !is_digest(projection_root)
    {
        return Err(ContractError("formal BFT read head"));
    }
    Ok(())
}

pub(super) struct BftResponseEchoCheck<'a, Target> {
    pub(super) schema_version: u32,
    pub(super) expected_schema_version: u32,
    pub(super) contract_version: u32,
    pub(super) expected_contract_version: u32,
    pub(super) world: &'a WorldIdentity,
    pub(super) request_world: &'a WorldIdentity,
    pub(super) scope_id: &'a str,
    pub(super) request_scope_id: &'a str,
    pub(super) observation_nonce: &'a str,
    pub(super) request_observation_nonce: &'a str,
    pub(super) handoff_anchor: &'a FormalReadAnchorRefV1,
    pub(super) request_handoff_anchor: &'a FormalReadAnchorRefV1,
    pub(super) target_config_digest: &'a str,
    pub(super) request_target_config_digest: &'a str,
    pub(super) activation_digest: &'a str,
    pub(super) request_activation_digest: &'a str,
    pub(super) exact_target: &'a Target,
    pub(super) request_exact_target: &'a Target,
    pub(super) head_height: u64,
    pub(super) target_height: u64,
    pub(super) head_id: &'a str,
    pub(super) target_id: &'a str,
    pub(super) projection_schema_version: u32,
}

impl<Target: PartialEq> BftResponseEchoCheck<'_, Target> {
    pub(super) fn matches(&self) -> bool {
        self.schema_version == self.expected_schema_version
            && self.contract_version == self.expected_contract_version
            && self.world == self.request_world
            && self.scope_id == self.request_scope_id
            && self.observation_nonce == self.request_observation_nonce
            && self.handoff_anchor == self.request_handoff_anchor
            && self.target_config_digest == self.request_target_config_digest
            && self.activation_digest == self.request_activation_digest
            && self.exact_target == self.request_exact_target
            && self.head_height == self.target_height
            && self.head_id == self.target_id
            && self.projection_schema_version == 1
    }
}
