//! Runtime submissions only. Signed WorldService intent bytes bypass this module.
pub use oasis7_chain_host_services::runtime_submission::{
    encode_action, encode_token, next_submit_action_id,
};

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
