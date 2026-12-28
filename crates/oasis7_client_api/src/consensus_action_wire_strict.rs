//! Strict native candidate for complete runtime envelopes. Side bodies are
//! rejected, never projected away before the whole-original comparison.
use super::*;
use crate::{
    MainTokenActionAuthScheme, MainTokenActionParticipantSignature, action_seed::ActionSeedDecode,
};
use oasis7_proto::{
    budgeted_cbor::{CborSpan, DecodeError, DecodeFrame, DecodeResult, decode_budgeted_cbor_root},
    memory_budget::{MemoryBudget, PaidValue},
};
use oasis7_wasm_abi::CanonicalCborWorkV1;

fn required<T: ActionSeedDecode>(
    frame: &mut DecodeFrame<'_, '_>,
    span: Option<CborSpan>,
    depth: usize,
) -> DecodeResult<T> {
    T::read_in_frame(frame, span.ok_or(DecodeError::Invalid)?, depth)
}

fn optional<T: ActionSeedDecode + Default>(
    frame: &mut DecodeFrame<'_, '_>,
    span: Option<CborSpan>,
    depth: usize,
) -> DecodeResult<T> {
    match span {
        Some(span) => T::read_in_frame(frame, span, depth),
        None => {
            frame.work(0, depth)?;
            Ok(T::default())
        }
    }
}

fn participant(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
    depth: usize,
) -> DecodeResult<MainTokenActionParticipantSignature> {
    let [public_key, signature] = frame.fields(span, ["public_key", "signature"], None, depth)?;
    Ok(MainTokenActionParticipantSignature {
        public_key: required(frame, public_key, depth + 1)?,
        signature: required(frame, signature, depth + 1)?,
    })
}

fn main_token(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
    depth: usize,
) -> DecodeResult<MainTokenActionAuthProof> {
    let [
        scheme,
        account_id,
        chain_id,
        controller_nonce,
        public_key,
        signature,
        threshold,
        participants,
    ] = frame.fields(
        span,
        [
            "scheme",
            "account_id",
            "chain_id",
            "controller_nonce",
            "public_key",
            "signature",
            "threshold",
            "participant_signatures",
        ],
        None,
        depth,
    )?;
    let scheme = frame.text(scheme.ok_or(DecodeError::Invalid)?, depth + 1)?;
    frame.comparisons(2, scheme.len())?;
    let scheme = match scheme {
        "ed25519" => MainTokenActionAuthScheme::Ed25519,
        "threshold_ed25519" => MainTokenActionAuthScheme::ThresholdEd25519,
        _ => return Err(DecodeError::Invalid),
    };
    let participant_signatures = match participants {
        Some(span) => frame.sequence(span, depth + 1, participant)?,
        None => Vec::new(),
    };
    Ok(MainTokenActionAuthProof {
        scheme,
        account_id: required(frame, account_id, depth + 1)?,
        chain_id: optional(frame, chain_id, depth + 1)?,
        controller_nonce: optional(frame, controller_nonce, depth + 1)?,
        public_key: optional(frame, public_key, depth + 1)?,
        signature: optional(frame, signature, depth + 1)?,
        threshold: optional(frame, threshold, depth + 1)?,
        participant_signatures,
    })
}

fn authorization(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
    depth: usize,
) -> DecodeResult<ConsensusActionAuthEnvelope> {
    let (tag, payload, child_depth) = frame.tag(span, "adjacent", "type", "data", depth, None)?;
    frame.comparisons(2, tag.0.len())?;
    let payload = payload.ok_or(DecodeError::Invalid)?;
    match tag.0 {
        "main_token_action" => main_token(frame, payload, child_depth)
            .map(ConsensusActionAuthEnvelope::MainTokenAction),
        "governance_action" => {
            GovernanceAuthorizationV1::read_in_frame(frame, payload, child_depth)
                .map(ConsensusActionAuthEnvelope::GovernanceAction)
        }
        _ => Err(DecodeError::Invalid),
    }
}

/// Reviewed in-frame composition seam for the concrete WorldService root (#8337).
/// The caller must keep the value inside its charged root construction; this
/// child alone has neither a paid owner nor canonical verification.
#[doc(hidden)]
pub fn read_runtime_envelope_in_frame_v1(
    frame: &mut DecodeFrame<'_, '_>,
    span: CborSpan,
) -> DecodeResult<RuntimePayloadProjectionV1> {
    let [version, origin, auth, body] = frame.fields(
        span,
        ["version", "gameplay_submission_origin", "auth", "body"],
        None,
        0,
    )?;
    let version = required::<u8>(frame, version, 1)?;
    let gameplay_submission_origin = match origin {
        Some(span) => Some(GameplaySubmissionOrigin::read_in_frame(frame, span, 1)?),
        None => None,
    };
    if !matches!(
        (version, gameplay_submission_origin.is_some()),
        (1, false) | (2, true)
    ) {
        return Err(DecodeError::Invalid);
    }
    let auth = match auth {
        Some(span) => Some(authorization(frame, span, 1)?),
        None => None,
    };
    let (tag, body, depth) = frame.tag(
        body.ok_or(DecodeError::Invalid)?,
        "adjacent",
        "type",
        "data",
        1,
        None,
    )?;
    frame.comparisons(1, tag.0.len())?;
    if tag.0 != "runtime_action" {
        return Err(DecodeError::Invalid);
    }
    let [action] = frame.fields(body.ok_or(DecodeError::Invalid)?, ["action"], None, depth)?;
    let action = required::<Action>(frame, action, depth + 1)?;
    if let Some(origin) = &gameplay_submission_origin {
        let Action::ScheduleRecipe {
            requester_agent_id,
            factory_id,
            recipe_id,
            ..
        } = &action
        else {
            return Err(DecodeError::Invalid);
        };
        // Charge the existing origin predicate's bounded string inspection
        // and comparisons before invoking it. No business authority here.
        for value in [
            origin.verified_player_id.as_str(),
            origin.public_key.as_str(),
            origin.hosted_registration_nonce.as_deref().unwrap_or(""),
            origin.requester_agent_id.as_str(),
            origin.factory_id.as_str(),
            origin.recipe_id.as_str(),
            requester_agent_id.as_str(),
            factory_id.as_str(),
            recipe_id.as_str(),
        ] {
            frame.work(value.len(), depth + 1)?;
        }
        if !origin.matches_recipe(requester_agent_id, factory_id, recipe_id) {
            return Err(DecodeError::Invalid);
        }
    }
    Ok(ConsensusActionPayloadEnvelope {
        version,
        gameplay_submission_origin,
        auth,
        body: ConsensusActionPayloadBody::RuntimeAction { action },
    })
}

/// Dark candidate (#8337: wire into the complete owner or retire): caller retains the original input's reservation in the
/// same pool throughout construction and comparison. Only complete runtime
/// bodies can succeed; the returned value is not authorization or acceptance.
/// No side payload, legacy fallback, or uncharged conversion is performed.
pub fn decode_strict_runtime_envelope_v1(
    bytes: &[u8],
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> DecodeResult<PaidValue<RuntimePayloadProjectionV1>> {
    decode_budgeted_cbor_root(
        bytes,
        memory,
        work,
        cancelled,
        maximum,
        read_runtime_envelope_in_frame_v1,
    )
}

#[cfg(test)]
#[path = "consensus_action_wire_strict_tests.rs"]
mod tests;
