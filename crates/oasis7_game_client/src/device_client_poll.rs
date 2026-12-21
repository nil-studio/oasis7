//! Bounded read recovery of one immutable submitted intent. This module never
//! signs a request, allocates a replacement operation, or replays a submission.
use super::*;
use crate::WorldServiceClientError;
use std::time::Instant;
pub(super) const POLL_ATTEMPTS: usize = 40;
const POLL_INTERVAL: Duration = Duration::from_millis(200);
pub(super) const POLL_WINDOW: Duration = Duration::from_secs(24);
const POLL_BACKOFF_SCHEDULE_MS: [u64; 4] = [250, 500, 1000, 1500];

pub(super) fn poll_backoff_delay(attempt: usize) -> Duration {
    let idx = attempt.min(POLL_BACKOFF_SCHEDULE_MS.len() - 1);
    Duration::from_millis(POLL_BACKOFF_SCHEDULE_MS[idx])
}

fn effective_poll_delay(attempt: usize) -> Duration {
    if cfg!(test) {
        POLL_INTERVAL
    } else {
        poll_backoff_delay(attempt)
    }
}

pub(super) fn resolve_poll_deadline(now: Instant, deadline: Option<Instant>) -> Instant {
    deadline.unwrap_or_else(|| now + POLL_WINDOW)
}
/// Emit only a bounded public category/status, never response text or proofs.
pub(super) fn failure_tag(error: &crate::WorldServiceClientError) -> String {
    use crate::WorldServiceClientError;
    match error {
        WorldServiceClientError::Configuration(_) => "configuration rejected".into(),
        WorldServiceClientError::Transport(_) => "transport unavailable".into(),
        WorldServiceClientError::Assurance(_) => "response not verified".into(),
        WorldServiceClientError::Rejected { status, .. } => format!("rejected HTTP {status}"),
        WorldServiceClientError::Cooldown { status, .. } => format!("cooldown HTTP {status}"),
    }
}

fn query_error(error: &WorldServiceClientError) -> String {
    format!(
        "original result query {}; retain original operation",
        failure_tag(error)
    )
}
pub(super) fn retry_delay_with_base(
    error: &WorldServiceClientError,
    base_delay: Duration,
) -> Option<Duration> {
    match error {
        WorldServiceClientError::Transport(_)
        | WorldServiceClientError::Rejected { status: 503, .. } => Some(base_delay),
        WorldServiceClientError::Cooldown { retry_after, .. } => {
            Some((*retry_after).max(base_delay))
        }
        _ => None,
    }
}
pub(super) fn retry_delay(error: &WorldServiceClientError) -> Option<Duration> {
    retry_delay_with_base(error, POLL_INTERVAL)
}
impl Client {
    /// Preserve transport versus assurance/configuration failures for bounded
    /// retry decisions. Callers must not log private response/error bodies.
    pub fn lookup_typed(
        &self,
        request: &SubmitIntentRequest<WorldServicePayloadV1>,
    ) -> Result<IntentResponse<Value>, WorldServiceClientError> {
        self.remote.lookup(
            LookupIntentRequest {
                contract_version: 1,
                key: request.correlation.key.clone(),
            },
            request.signed_payload.clone(),
        )
    }
    pub fn lookup(
        &self,
        request: &SubmitIntentRequest<WorldServicePayloadV1>,
    ) -> Result<IntentResponse<Value>, String> {
        self.lookup_typed(request)
            .map_err(|error| query_error(&error))
    }
    pub fn lookup_until(
        &self,
        request: &SubmitIntentRequest<WorldServicePayloadV1>,
        deadline: Instant,
    ) -> Result<IntentResponse<Value>, String> {
        let _scope = crate::request_deadline::Scope::enter(deadline);
        Client::check_tool_deadline(Some(deadline))?;
        self.lookup(request)
    }
    pub fn submit_and_poll(
        &self,
        request: &SubmitIntentRequest<WorldServicePayloadV1>,
    ) -> Result<IntentResponse<Value>, String> {
        self.submit_and_poll_bounded(request, None, true)
    }
    pub fn submit_and_poll_until(
        &self,
        request: &SubmitIntentRequest<WorldServicePayloadV1>,
        deadline: Instant,
    ) -> Result<IntentResponse<Value>, String> {
        self.submit_and_poll_bounded(request, Some(deadline), true)
    }
    /// Only a newly cached first attempt may skip recovery before its single send.
    /// A retry must use lookup/poll instead; this is not a consumer-controlled mode.
    #[cfg(all(unix, any(feature = "hosted-custody", test)))]
    pub(crate) fn submit_new_and_poll_until(
        &self,
        request: &SubmitIntentRequest<WorldServicePayloadV1>,
        deadline: Instant,
    ) -> Result<IntentResponse<Value>, String> {
        self.submit_and_poll_bounded(request, Some(deadline), false)
    }
    fn submit_and_poll_bounded(
        &self,
        request: &SubmitIntentRequest<WorldServicePayloadV1>,
        deadline: Option<Instant>,
        lookup_before_send: bool,
    ) -> Result<IntentResponse<Value>, String> {
        let _deadline_scope = deadline.map(crate::request_deadline::Scope::enter);
        Client::check_tool_deadline(deadline)?;
        #[cfg(not(unix))]
        let _ = lookup_before_send;
        #[cfg(unix)]
        if lookup_before_send && self.gateway.is_some() {
            let response = self
                .lookup_typed(request)
                .map_err(|error| query_error(&error))?;
            match response.outcome {
                IntentOutcome::Unknown => {}
                IntentOutcome::Received { .. } | IntentOutcome::Pending => {
                    return self.poll_original_bounded(request, deadline);
                }
                _ => return Ok(response),
            }
        }
        // The original signed payload is durable before this single send. Lost
        // delivery can only lead to queries of this exact correlation/payload.
        Client::check_tool_deadline(deadline)?;
        let submission = self.remote.submit(request.clone());
        if let Ok(SubmitObservation::Response(response)) = submission
            && matches!(
                response.outcome,
                IntentOutcome::Committed { .. }
                    | IntentOutcome::Rejected { .. }
                    | IntentOutcome::Expired
            )
        {
            return Ok(*response);
        }
        self.poll_original_bounded(request, deadline)
    }
    /// Query only the exact original signed intent within the existing bounded
    /// recovery window. Never submits, signs, or creates an operation identity.
    pub fn poll_original(
        &self,
        request: &SubmitIntentRequest<WorldServicePayloadV1>,
    ) -> Result<IntentResponse<Value>, String> {
        self.poll_original_bounded(request, None)
    }
    fn poll_original_bounded(
        &self,
        request: &SubmitIntentRequest<WorldServicePayloadV1>,
        deadline: Option<Instant>,
    ) -> Result<IntentResponse<Value>, String> {
        // Allow up to 24s by default so multi-tick WAN BFT commits confirm on
        // the first call, while honoring caller-supplied deadlines and bounding
        // total queries via POLL_ATTEMPTS and progressive backoff.
        let deadline = resolve_poll_deadline(crate::request_deadline::now(), deadline);
        let mut last_response = None;
        let mut last_error = None;
        for attempt in 0..POLL_ATTEMPTS {
            if crate::request_deadline::now() >= deadline {
                break;
            }
            let delay = match self.lookup_typed(request) {
                Ok(response) => {
                    if !matches!(
                        response.outcome,
                        IntentOutcome::Received { .. }
                            | IntentOutcome::Pending
                            | IntentOutcome::Unknown
                    ) {
                        return Ok(response);
                    }
                    last_response = Some(response);
                    last_error = None;
                    effective_poll_delay(attempt)
                }
                Err(error) => {
                    let Some(delay) = retry_delay_with_base(&error, effective_poll_delay(attempt))
                    else {
                        return Err(query_error(&error));
                    };
                    last_error = Some(error);
                    delay
                }
            };
            let Some(remaining) = deadline.checked_duration_since(crate::request_deadline::now())
            else {
                break;
            };
            // If Retry-After exceeds the remaining window, stop at the deadline
            // without querying early or extending the original context lifetime.
            std::thread::sleep(delay.min(remaining));
        }
        if let Some(error) = last_error {
            return Err(query_error(&error));
        }
        last_response.ok_or_else(|| {
            "original result query window exhausted; retain original operation".into()
        })
    }
}
#[cfg(all(test, any(unix, windows)))]
#[path = "device_client_poll_tests.rs"]
mod tests;
