//! Strict CLI JSON and private wallet-file adapter for the durable SDK.
use super::orthogonal_native_client::{
    NativeIntentRequest, NativeViewRequest, execute_native_intent, read_native_session_view,
};
use ed25519_dalek::SigningKey;
use serde::{
    Deserialize,
    de::{DeserializeOwned, IntoDeserializer},
};
use serde_json::Value;
use std::{fs::OpenOptions, io::Read, path::PathBuf};

const MAX_REQUEST_BYTES: usize = 16_384;
pub(super) const CONTINUE_HELP: &str =
    "oasis7_game_client orthogonal-continue --request <request.json>";
pub(super) const VIEW_HELP: &str = "oasis7_game_client orthogonal-view --request <request.json>";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ViewRequest {
    request: NativeViewRequest,
    session_key_file: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CliRequest {
    request: NativeIntentRequest,
    master_key_file: PathBuf,
    session_key_file: PathBuf,
}
pub fn run_native_intent_cli(raw: &str) -> Result<Value, String> {
    execute(parse(raw)?)
}

fn read_request<T: DeserializeOwned>(args: &[String], help: &str) -> Result<T, String> {
    let [_, flag, path] = args else {
        return Err(help.into());
    };
    if flag != "--request" {
        return Err(help.into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|_| "orthogonal request could not be opened")?;
    if !file
        .metadata()
        .map_err(|_| "orthogonal request metadata unavailable")?
        .is_file()
    {
        return Err("orthogonal command requires a regular request file".into());
    }
    let mut raw = String::new();
    file.take(MAX_REQUEST_BYTES as u64 + 1)
        .read_to_string(&mut raw)
        .map_err(|_| "orthogonal request could not be read")?;
    parse(&raw)
}

pub(super) fn run_view(args: &[String]) -> Result<(), String> {
    let ViewRequest {
        request,
        session_key_file,
    } = read_request(args, VIEW_HELP)?;
    let session = crate::private_key_file::read_private_key_file(&session_key_file)?;
    let view = read_native_session_view(&request, &SigningKey::from_bytes(&session))?;
    crate::device_client::print(&view)
}

pub(super) fn run_continue(args: &[String]) -> Result<(), String> {
    let request: CliRequest = read_request(args, CONTINUE_HELP)?;
    if request.request.create_new
        || request.request.action.is_some()
        || request.request.max_tick_expiry.is_some()
    {
        return Err(
            "orthogonal Continue requires an existing outbox and cannot create an intent".into(),
        );
    }
    crate::device_client::print(&execute(request)?)
}

fn parse<T: DeserializeOwned>(raw: &str) -> Result<T, String> {
    let value: Value =
        oasis7_agent_api::game::parse_bounded_json(raw.as_bytes(), MAX_REQUEST_BYTES)
            .map_err(|_| "native request JSON invalid")?;
    let mut ignored = false;
    let request: T = serde_ignored::deserialize(value.into_deserializer(), |_| ignored = true)
        .map_err(|_| "native request fields invalid")?;
    if ignored {
        return Err("unknown native request field".into());
    }
    Ok(request)
}

fn execute(request: CliRequest) -> Result<Value, String> {
    let master = crate::private_key_file::read_private_key_file(&request.master_key_file)?;
    let session = crate::private_key_file::read_private_key_file(&request.session_key_file)?;
    execute_native_intent(
        request.request,
        &SigningKey::from_bytes(&master),
        &SigningKey::from_bytes(&session),
    )
}
