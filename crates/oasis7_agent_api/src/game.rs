//! External Game API revision 1 wire contracts. Parsing never admits a world
//! operation: authentication, context validation and durable admission belong
//! to the host and Runtime.
//!
//! Implements the initial codec portion of the external-agent Game API design
//! (#4521, following product #4493). Hosts must call [`parse_request`] on raw
//! bytes, then [`ActionSubmissionV1::validate`], before verifying the actor proof
//! and checking the Runtime context. Deserializing a prebuilt JSON value cannot
//! detect duplicate keys that were already discarded. Action arguments remain
//! dynamic and must subsequently be checked against the Runtime action schema.
//!
//! HTTP routing, pairing, proof preparation, signed World Service reads and
//! durable operation admission are not implemented by this module. In
//! particular, an operation status is a wire value, never a finality proof.

mod participant;
pub use participant::*;
mod executor;
mod native_delegation;
pub use native_delegation::*;
mod goal;
mod goal_prepare;
mod goal_publish;
pub use executor::*;
mod json;
mod task;
mod task_cleanup_v2;
pub use goal::*;
pub use goal_prepare::*;
pub use goal_publish::*;
pub use json::{parse_bounded_json, parse_request};
pub use task::*;
pub use task_cleanup_v2::*;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

pub const API_REVISION: u32 = 1;
pub const MAX_REQUEST_BYTES: usize = 256 * 1024;
pub const MAX_JSON_DEPTH: usize = 16;

pub const READ_SCHEMA_REVISION: u32 = 5;
pub const READ_OPENAPI_PATH: &str = "/v1/game/openapi.json";
pub const MAX_READ_PROOF_HEADER_BYTES: usize = 8192;
pub const MAX_READ_HTTP_HEADER_BYTES: usize = 16384;
pub const MAX_ACTIVE_READS: usize = 8;
pub const MAX_READ_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

/// Machine-readable contract for the implemented signed-read bootstrap only.
/// Publishing this document grants no authority or action capability.
pub fn read_bootstrap_openapi() -> serde_json::Value {
    let mut document: serde_json::Value =
        serde_json::from_str(include_str!("game/read_bootstrap.openapi.json"))
            .expect("bundled Game API OpenAPI document must be valid JSON");
    let read_error: serde_json::Value = serde_json::from_str(include_str!(
        "../protocol_codegen/rust_components/ReadError.schema.json"
    ))
    .expect("bundled Rust-exported ReadError component schema must be valid JSON");
    let schemas = document["components"]["schemas"]
        .as_object_mut()
        .expect("OpenAPI document must contain components.schemas");
    assert!(
        schemas.insert("ReadError".to_owned(), read_error).is_none(),
        "ReadError must be sourced exclusively from rust_components/ReadError.schema.json"
    );
    document
}

pub fn read_bootstrap_limits() -> serde_json::Value {
    serde_json::json!({
        "max_proof_header_bytes": MAX_READ_PROOF_HEADER_BYTES,
        "max_http_header_bytes": MAX_READ_HTTP_HEADER_BYTES,
        "max_json_depth": MAX_JSON_DEPTH,
        "max_active_reads": MAX_ACTIVE_READS,
        "max_response_bytes": MAX_READ_RESPONSE_BYTES,
    })
}

/// Typed wire envelope for signed-read bootstrap HTTP errors (`ReadError` in
/// `read_bootstrap.openapi.json`). The caller supplies `code` and `retryable`
/// explicitly; this DTO does not infer retryability from HTTP status codes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadBootstrapError {
    pub code: String,
    pub retryable: bool,
}

impl ReadBootstrapError {
    pub fn new(code: impl Into<String>, retryable: bool) -> Self {
        Self {
            code: code.into(),
            retryable,
        }
    }
}

/// Wire state registry. Unknown states fail deserialization and cannot be
/// mistaken for success by an executor. This value alone proves no settlement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationStatusV1 {
    Pending,
    RecoveryRequired,
    Committed,
    Rejected,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryAdviceV1 {
    LookupOriginal,
    Wait,
    None,
}

impl OperationStatusV1 {
    /// A network timeout must never authorize a new client operation ID.
    pub fn retry_advice(self) -> RetryAdviceV1 {
        match self {
            Self::Pending => RetryAdviceV1::Wait,
            Self::RecoveryRequired => RetryAdviceV1::LookupOriginal,
            Self::Committed | Self::Rejected | Self::Failed => RetryAdviceV1::None,
        }
    }
}

/// Lossless JSON representation for revisions, ticks and executor epochs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecimalU64(pub u64);

impl Serialize for DecimalU64 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut digits = [0u8; 20];
        let mut start = digits.len();
        let mut value = self.0;
        loop {
            start -= 1;
            digits[start] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        serializer.serialize_str(std::str::from_utf8(&digits[start..]).expect("decimal digits"))
    }
}

impl<'de> Deserialize<'de> for DecimalU64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        let number = value.parse::<u64>().map_err(de::Error::custom)?;
        if number.to_string() != value {
            return Err(de::Error::custom("expected canonical decimal u64 string"));
        }
        Ok(Self(number))
    }
}

/// Lossless JSON and CBOR decimal representation for 128-bit token amounts (`decimals = 9`).
// dark: #10865
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DecimalU128(pub u128);

impl DecimalU128 {
    // dark: #10865
    pub const fn get(self) -> u128 {
        self.0
    }
}

impl Serialize for DecimalU128 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut digits = [0u8; 39];
        let mut start = digits.len();
        let mut value = self.0;
        loop {
            start -= 1;
            digits[start] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        serializer.serialize_str(std::str::from_utf8(&digits[start..]).expect("decimal digits"))
    }
}

impl<'de> Deserialize<'de> for DecimalU128 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        let number = value.parse::<u128>().map_err(de::Error::custom)?;
        if number.to_string() != value {
            return Err(de::Error::custom("expected canonical decimal u128 string"));
        }
        Ok(Self(number))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActorProofV1 {
    pub challenge_id: String,
    pub subject_public_key: String,
    pub signature_hex: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionSubmissionV1 {
    pub api_revision: u32,
    pub client_operation_id: String,
    pub task_id: String,
    pub executor_epoch: DecimalU64,
    pub context_id: String,
    pub action_ref: String,
    pub arguments: serde_json::Value,
    pub actor_proof: ActorProofV1,
}

impl ActionSubmissionV1 {
    /// Structural checks only; this is neither proof verification nor authority.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.api_revision != API_REVISION {
            return Err("unsupported API revision");
        }
        for id in [
            &self.client_operation_id,
            &self.task_id,
            &self.context_id,
            &self.action_ref,
            &self.actor_proof.challenge_id,
        ] {
            if id.trim().is_empty() || id.len() > 256 {
                return Err("invalid request identity");
            }
        }
        if !self.arguments.is_object() {
            return Err("action arguments must be an object");
        }
        Ok(())
    }
}

mod starter;
pub use starter::*;

#[cfg(test)]
mod decimal_stack_serialization_tests {
    use super::DecimalU64;
    #[test]
    fn decimal_stack_preserves_original_json_and_cbor_string_wire() {
        for value in [
            0,
            1,
            9,
            10,
            99,
            100,
            999_999_999,
            10_000_000_000_000_000_000,
            u64::MAX,
        ] {
            let original = value.to_string();
            assert_eq!(
                serde_json::to_vec(&DecimalU64(value)).unwrap(),
                serde_json::to_vec(&original).unwrap()
            );
            assert_eq!(
                serde_cbor::to_vec(&DecimalU64(value)).unwrap(),
                serde_cbor::to_vec(&original).unwrap()
            );
        }
    }
}

#[cfg(test)]
mod decimal_u128_tests {
    use super::DecimalU128;

    #[test]
    fn decimal_u128_roundtrips_json_and_cbor_and_rejects_noncanonical() {
        for value in [
            0_u128,
            u128::from(u64::MAX),
            10_000_000_000_000_000_000_u128,
            u128::MAX,
        ] {
            let wrapped = DecimalU128(value);
            assert_eq!(wrapped.get(), value);
            let json = serde_json::to_vec(&wrapped).unwrap();
            assert_eq!(
                serde_json::from_slice::<DecimalU128>(&json).unwrap(),
                wrapped
            );
            let cbor = serde_cbor::to_vec(&wrapped).unwrap();
            assert_eq!(
                serde_cbor::from_slice::<DecimalU128>(&cbor).unwrap(),
                wrapped
            );
        }
        for invalid in [
            r#""""#,
            r#""00""#,
            r#""01""#,
            r#""+1""#,
            r#""-1""#,
            r#""340282366920938463463374607431768211456""#,
        ] {
            assert!(serde_json::from_str::<DecimalU128>(invalid).is_err());
        }
    }
}
