//! In-memory protocol state only; the browser provider owns durable publication.
use oasis7_client_api::orthogonal_response::{
    ControlKind, ExpectedResponse, VerifiedResponse, verify_response,
};
use oasis7_client_storage::operation_store::orthogonal_outbox::{
    OutboxError, OutboxPartition, OutboxState,
};
use wasm_bindgen::prelude::*;

#[allow(clippy::needless_pass_by_value)] // Result::map_err consumes its error.
fn error(value: OutboxError) -> JsValue {
    JsValue::from_str(match value {
        OutboxError::Conflict => "outbox_conflict",
        OutboxError::Backpressure => "outbox_backpressure",
        OutboxError::RecoveryRequired => "outbox_recovery_required",
        _ => "outbox_invalid",
    })
}

#[cfg(test)]
#[path = "orthogonal_outbox_tests.rs"]
mod tests;
pub(crate) fn partition(json: &str) -> Result<OutboxPartition, String> {
    let value: serde_json::Value =
        oasis7_agent_api::game::parse_bounded_json(json.as_bytes(), 8192)
            .map_err(|_| "outbox_partition_invalid")?;
    let world = value
        .get("world")
        .and_then(serde_json::Value::as_object)
        .ok_or("outbox_partition_invalid")?;
    if world.len() != 2 || !world.contains_key("world_id") || !world.contains_key("genesis_digest")
    {
        return Err("outbox_partition_invalid".into());
    }
    let parsed: OutboxPartition =
        serde_json::from_value(value).map_err(|_| "outbox_partition_invalid")?;
    OutboxPartition::new(
        parsed.world().clone(),
        parsed.service().into(),
        parsed.actor(),
    )
    .map_err(|_| "outbox_partition_invalid".into())
}
fn epoch(value: &str) -> Result<u32, String> {
    let parsed = value.parse::<u32>().map_err(|_| "outbox_epoch_invalid")?;
    if parsed.to_string() != value {
        return Err("outbox_epoch_invalid".into());
    }
    Ok(parsed)
}
fn verified(
    part: &OutboxPartition,
    kind: ControlKind,
    request: &[u8],
    response: &[u8],
) -> Result<VerifiedResponse, String> {
    let expected =
        ExpectedResponse::new(kind, part.world().clone(), part.service().into(), request)?;
    verify_response(&expected, response)
}

/// A bounded, non-durable codec handle. It never produces a sendable capability.
#[wasm_bindgen]
pub struct BrowserOrthogonalOutbox {
    state: OutboxState,
}
#[wasm_bindgen]
impl BrowserOrthogonalOutbox {
    /// # Errors
    /// Rejects unknown, duplicate or unbounded partition metadata.
    pub fn canonical_partition(partition_json: &str) -> Result<String, JsValue> {
        let part = partition(partition_json).map_err(|e| JsValue::from_str(&e))?;
        serde_json::to_string(&part).map_err(|_| JsValue::from_str("outbox_encoding_failed"))
    }
    /// # Errors
    /// Rejects malformed partition or unauthenticated-backend plaintext structure.
    #[wasm_bindgen(constructor)]
    pub fn new(partition_json: &str, plaintext: &[u8]) -> Result<Self, JsValue> {
        let part = partition(partition_json).map_err(|e| JsValue::from_str(&e))?;
        Ok(Self {
            state: OutboxState::decode(&part, plaintext).map_err(error)?,
        })
    }
    /// # Errors
    /// Requires a strict service proof bound to this exact request and epoch.
    pub fn initialize(
        partition_json: &str,
        requested_epoch: &str,
        request: &[u8],
        response: &[u8],
    ) -> Result<Self, JsValue> {
        let part = partition(partition_json).map_err(|e| JsValue::from_str(&e))?;
        let requested_epoch = epoch(requested_epoch).map_err(|e| JsValue::from_str(&e))?;
        let proof = verified(&part, ControlKind::Resume, request, response)
            .and_then(|p| p.into_resume(part.actor(), requested_epoch))
            .map_err(|e| JsValue::from_str(&e))?;
        Ok(Self {
            state: OutboxState::initialize(part, &proof).map_err(error)?,
        })
    }
    /// # Errors
    /// Returns the shared bounded codec error, never a persistence acknowledgment.
    pub fn encode(&self) -> Result<Vec<u8>, JsValue> {
        Ok(self.state.encode().map_err(error)?.to_vec())
    }
    /// # Errors
    /// Fails only if validated metadata cannot be encoded.
    pub fn partition_json(&self) -> Result<String, JsValue> {
        serde_json::to_string(self.state.partition())
            .map_err(|_| JsValue::from_str("outbox_encoding_failed"))
    }
    /// # Errors
    /// Rejects an invalid epoch or one without a verified sequence baseline.
    pub fn next_sequence(&self, requested_epoch: &str) -> Result<Option<String>, JsValue> {
        let requested_epoch = epoch(requested_epoch).map_err(|e| JsValue::from_str(&e))?;
        Ok(self
            .state
            .next_sequence(requested_epoch)
            .map_err(error)?
            .map(|v| v.to_string()))
    }
    /// # Errors
    /// Requires the exact signed authority and immutable certificate/intent.
    pub fn enqueue(
        &mut self,
        request: &[u8],
        response: &[u8],
        certificate: &[u8],
        original: &[u8],
    ) -> Result<usize, JsValue> {
        let part = self.state.partition();
        let proof = verified(part, ControlKind::Authority, request, response)
            .and_then(|p| p.into_authority(part.actor()))
            .map_err(|e| JsValue::from_str(&e))?;
        self.state
            .enqueue(&proof, certificate, original)
            .map_err(error)?;
        self.state
            .pending()
            .iter()
            .position(|p| p.original() == original && p.certificate() == certificate)
            .ok_or_else(|| JsValue::from_str("outbox_invalid"))
    }
    /// # Errors
    /// Rejects a certificate that does not match current verified authority.
    pub fn remember_certificate(
        &mut self,
        request: &[u8],
        response: &[u8],
        certificate: &[u8],
    ) -> Result<(), JsValue> {
        let part = self.state.partition();
        let proof = verified(part, ControlKind::Authority, request, response)
            .and_then(|p| p.into_authority(part.actor()))
            .map_err(|e| JsValue::from_str(&e))?;
        self.state
            .remember_certificate(&proof, certificate)
            .map_err(error)
    }
    /// # Errors
    /// Rejects wrong/stale proof; a bare watermark never removes an original.
    pub fn reconcile(
        &mut self,
        requested_epoch: &str,
        request: &[u8],
        response: &[u8],
    ) -> Result<usize, JsValue> {
        let part = self.state.partition();
        let requested_epoch = epoch(requested_epoch).map_err(|e| JsValue::from_str(&e))?;
        let proof = verified(part, ControlKind::Resume, request, response)
            .and_then(|p| p.into_resume(part.actor(), requested_epoch))
            .map_err(|e| JsValue::from_str(&e))?;
        self.state.reconcile(&proof).map_err(error)
    }
    /// # Errors
    /// Fails only if bounded, validated metadata cannot be encoded.
    pub fn pending_json(&self) -> Result<String, JsValue> {
        let rows: Vec<_> = self
            .state
            .pending()
            .iter()
            .map(
                |p| serde_json::json!({ "epoch": p.epoch(), "sequence": p.sequence().to_string() }),
            )
            .collect();
        serde_json::to_string(&rows).map_err(|_| JsValue::from_str("outbox_encoding_failed"))
    }
    /// # Errors
    /// Rejects an out-of-range index. The returned bytes are not a durable token.
    pub fn original(&self, index: usize) -> Result<Vec<u8>, JsValue> {
        self.state
            .pending()
            .get(index)
            .map(|p| p.original().to_vec())
            .ok_or_else(|| JsValue::from_str("outbox_index_invalid"))
    }
    /// # Errors
    /// Rejects an out-of-range index.
    pub fn packet_certificate(&self, index: usize) -> Result<Vec<u8>, JsValue> {
        self.state
            .pending()
            .get(index)
            .map(|p| p.certificate().to_vec())
            .ok_or_else(|| JsValue::from_str("outbox_index_invalid"))
    }
    pub fn certificate(&self) -> Option<Vec<u8>> {
        self.state.certificate().map(<[u8]>::to_vec)
    }
    #[must_use]
    pub fn last_service_tick(&self) -> String {
        self.state.last_service_tick().to_string()
    }
    pub fn cursor(&self) -> Option<String> {
        self.state.cursor().map(str::to_owned)
    }
    /// # Errors
    /// Rejects an oversized projection cursor.
    pub fn set_cursor(&mut self, value: Option<String>) -> Result<(), JsValue> {
        self.state.set_cursor(value).map_err(error)
    }
}
