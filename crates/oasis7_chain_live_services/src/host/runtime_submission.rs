//! Runtime submissions only. Signed WorldService intent bytes bypass this module.
pub use oasis7_chain_host_services::runtime_submission::{
    encode_action, encode_token, next_submit_action_id,
};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChainActionSubmitResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub submitted_at_unix_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ChainActionSubmitResponse {
    pub fn success(action_id: u64, submitted_at_unix_ms: i64) -> Self {
        Self {
            ok: true,
            action_id: Some(action_id),
            submitted_at_unix_ms: Some(submitted_at_unix_ms),
            error_code: None,
            error: None,
        }
    }

    pub fn error(error_code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            action_id: None,
            submitted_at_unix_ms: None,
            error_code: Some(error_code.into()),
            error: Some(message.into()),
        }
    }
}

pub fn write_action_submit_error(
    stream: &mut std::net::TcpStream,
    status_code: u16,
    error_code: &str,
    error: &str,
    label: &str,
) -> Result<(), String> {
    let payload = ChainActionSubmitResponse::error(error_code, error);
    write_submit_json_response(stream, status_code, &payload, label, false)
}

pub fn write_submit_json_response<T: serde::Serialize>(
    stream: &mut std::net::TcpStream,
    status_code: u16,
    payload: &T,
    label: &str,
    head_only: bool,
) -> Result<(), String> {
    let body = serde_json::to_vec_pretty(payload)
        .map_err(|err| format!("failed to encode {label}: {err}"))?;
    super::write_json_response(stream, status_code, body.as_slice(), head_only)
        .map_err(|err| format!("failed to write {label}: {err}"))
}
