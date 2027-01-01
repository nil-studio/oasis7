//! Bounded non-200 upstream response mapping for `ParticipantEntry::forward_bounded`.
use super::*;
use oasis7_client_api::world_service::task_context_projection::*;
use oasis7_client_api::world_service::{
    task_context::*, task_factory_quote::*, task_recipe_quote::*,
};

pub(super) fn handle_non_200(
    path: &str,
    response: reqwest::blocking::Response,
    failure: impl Fn(&'static str) -> StoreError,
) -> Result<Value, StoreError> {
    let status = response.status().as_u16();
    let status_code = match status {
        400 => "upstream_invalid_request",
        403 => "upstream_forbidden",
        409 => "upstream_conflict",
        429 => "rate_limited",
        500..=599 => "upstream_unavailable",
        _ => "participant_read_http_status",
    };
    if status == 403
        && matches!(
            path,
            PARTICIPANT_OWNER_VIEW_PATH | SUBMIT_PATH | LOOKUP_PATH
        )
    {
        let mut error = Vec::new();
        response
            .take(4097)
            .read_to_end(&mut error)
            .map_err(|_| failure("participant_read_response_read"))?;
        if error.len() <= 4096
            && let Ok(value) = parse_request::<Value>(&error)
            && value["error"].as_str() == Some("participant_owner_mismatch")
        {
            return Err(reject("participant_owner_mismatch"));
        }
        return Err(failure(status_code));
    }
    if path == PARTICIPANT_OWNER_VIEW_PATH {
        return Err(failure(status_code));
    }
    if status == 409 {
        let mut error = Vec::new();
        response
            .take(4097)
            .read_to_end(&mut error)
            .map_err(|_| failure("participant_read_response_read"))?;
        if error.len() <= 4096
            && let Ok(value) = parse_request::<Value>(&error)
        {
            let code = value["error"].as_str().unwrap_or("");
            let quote = path == TASK_RECIPE_QUOTE_PATH || path == TASK_FACTORY_QUOTE_PATH;
            let allowed = (quote
                && ["task_quote_base_drift", "task_quote_delivery_drift"].contains(&code))
                || (matches!(path, TASK_CONTEXT_READ_PATH | TASK_CONTEXT_LIVE_READ_PATH)
                    && code == "task_context_read_delivery_drift");
            let projection = matches!(
                path,
                CONTEXT_PREPARE_ATTESTED_PATH_V2
                    | CONTEXT_READ_ATTESTED_PATH_V2
                    | CONTEXT_MOVE_PROJECTION_PATH_V2
            );
            let allowed = allowed
                || (projection
                    && matches!(
                        code,
                        "context_too_large" | "task_context_read_delivery_drift"
                    ));
            if allowed {
                return Ok(
                    json!({"api_version":2,"ok":true,"upstream_read_error":{"status":409,"code":code}}),
                );
            }
        }
    }
    Err(failure(status_code))
}
