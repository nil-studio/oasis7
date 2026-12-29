//! Single source of truth for mapping [`oasis7_client_api::world_service::IntentOutcome`]
//! into public-safe, anti-oracle Viewer stage, rejection code, reason, and hint fields.

pub(in super::super) fn world_service_error_kind_label(
    kind: &oasis7_client_api::world_service::WorldServiceErrorKind,
) -> &'static str {
    use oasis7_client_api::world_service::WorldServiceErrorKind;
    match kind {
        WorldServiceErrorKind::UnsupportedContract => "unsupported_contract",
        WorldServiceErrorKind::UnsupportedCapability => "unsupported_capability",
        WorldServiceErrorKind::Unauthorized => "unauthorized",
        WorldServiceErrorKind::Conflict => "conflict",
        WorldServiceErrorKind::Unavailable => "unavailable",
        WorldServiceErrorKind::AssuranceUnavailable => "assurance_unavailable",
        WorldServiceErrorKind::ReadNotCaughtUp => "read_not_caught_up",
        WorldServiceErrorKind::HistoryUnavailable => "history_unavailable",
        WorldServiceErrorKind::CursorExpired => "cursor_expired",
        WorldServiceErrorKind::ResyncRequired => "resync_required",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) struct PublicIntentDisposition {
    pub(in super::super) stage: &'static str,
    pub(in super::super) rejection_code: Option<&'static str>,
    pub(in super::super) public_reason: Option<&'static str>,
    pub(in super::super) hint: &'static str,
}

fn canonical_allowlisted_rejection_code(code: Option<&str>) -> Option<&'static str> {
    use oasis7_client_api::world_service::{
        INTENT_REJECTION_CODE_ALLOWLIST, is_valid_intent_rejection_code,
    };
    let code = code?;
    if !is_valid_intent_rejection_code(code) {
        return None;
    }
    INTENT_REJECTION_CODE_ALLOWLIST
        .iter()
        .copied()
        .find(|allowed| *allowed == code)
}

pub(in super::super) fn classify_public_intent_outcome<T>(
    outcome: &oasis7_client_api::world_service::IntentOutcome<T>,
) -> PublicIntentDisposition {
    use oasis7_client_api::world_service::IntentOutcome;
    match outcome {
        IntentOutcome::Committed { .. } => PublicIntentDisposition {
            stage: "committed",
            rejection_code: None,
            public_reason: None,
            hint: "inspect the committed view and receipt for actual effects",
        },
        IntentOutcome::Rejected {
            reason,
            rejection_code,
        } => {
            let allowlisted = canonical_allowlisted_rejection_code(rejection_code.as_deref());
            let public_reason =
                allowlisted.unwrap_or_else(|| world_service_error_kind_label(reason));
            let hint = match public_reason {
                "agent_already_exists" => {
                    "target agent already exists; refresh the world view or enter via canonical participant admission"
                }
                "stale_base" => "refresh the world view and retry with the latest state",
                _ => "inspect the rejection code and refresh the world view before retrying",
            };
            PublicIntentDisposition {
                stage: "rejected",
                rejection_code: allowlisted,
                public_reason: Some(public_reason),
                hint,
            }
        }
        IntentOutcome::Expired => PublicIntentDisposition {
            stage: "expired",
            rejection_code: None,
            public_reason: Some("world_service_intent_expired"),
            hint: "refresh the world view and submit a fresh signed request if still needed",
        },
        IntentOutcome::Received { .. } => PublicIntentDisposition {
            stage: "received",
            rejection_code: None,
            public_reason: None,
            hint: "wait for the original request outcome",
        },
        IntentOutcome::Pending => PublicIntentDisposition {
            stage: "pending",
            rejection_code: None,
            public_reason: None,
            hint: "wait for the original request outcome",
        },
        IntentOutcome::Unknown => PublicIntentDisposition {
            stage: "unknown",
            rejection_code: None,
            public_reason: None,
            hint: "original request outcome is unavailable; retain its signed correlation for reconciliation",
        },
        IntentOutcome::HistoryUnavailable => PublicIntentDisposition {
            stage: "history_unavailable",
            rejection_code: None,
            public_reason: None,
            hint: "history is unavailable for this request",
        },
    }
}
