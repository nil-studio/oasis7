//! Strict CLI JSON and private wallet-file adapter for the durable SDK.
use super::orthogonal_native_client::{NativeIntentRequest, execute_native_intent};
use ed25519_dalek::SigningKey;
use serde::{Deserialize, de::IntoDeserializer};
use serde_json::Value;
use std::path::PathBuf;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CliRequest {
    request: NativeIntentRequest,
    master_key_file: PathBuf,
    session_key_file: PathBuf,
}
pub fn run_native_intent_cli(raw: &str) -> Result<Value, String> {
    let value: Value = oasis7_agent_api::game::parse_bounded_json(raw.as_bytes(), 16384)
        .map_err(|_| "native request JSON invalid")?;
    let mut ignored = false;
    let request: CliRequest =
        serde_ignored::deserialize(value.into_deserializer(), |_| ignored = true)
            .map_err(|_| "native request fields invalid")?;
    if ignored {
        return Err("unknown native request field".into());
    }
    let master = crate::private_key_file::read_private_key_file(&request.master_key_file)?;
    let session = crate::private_key_file::read_private_key_file(&request.session_key_file)?;
    execute_native_intent(
        request.request,
        &SigningKey::from_bytes(&master),
        &SigningKey::from_bytes(&session),
    )
}
