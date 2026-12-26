//! Original receipt association over typed signed-result DATA. This performs
//! no admission and gives rejected operations no fabricated success receipt.
use super::*;
use crate::world_service::ServiceAuthorityWorkErrorV1 as Error;
use crate::world_service_correlation::work::Phase;
use oasis7_wasm_abi::CapabilityCanonicalWorkV1;
fn same_text<A: CapabilityCanonicalWorkV1>(
    phase: &Phase<'_, A>,
    value: &serde_json::Value,
    key: &str,
    expected: &str,
) -> Result<bool, Error<A::Charge>> {
    let actual = phase.get(value, key)?.and_then(serde_json::Value::as_str);
    phase.trace(&actual)?;
    phase.trace(expected)?;
    Ok(actual == Some(expected))
}
fn positive_u128_amount<A: CapabilityCanonicalWorkV1>(
    phase: &Phase<'_, A>,
    value: &serde_json::Value,
    key: &str,
) -> Result<bool, Error<A::Charge>> {
    let Some(actual) = phase.get(value, key)? else {
        return Ok(false);
    };
    if let Some(raw) = actual.as_str() {
        phase.trace(raw)?;
        if raw.is_empty()
            || !raw.bytes().all(|b| b.is_ascii_digit())
            || (raw.len() > 1 && raw.starts_with('0'))
        {
            return Ok(false);
        }
        return Ok(raw.parse::<u128>().is_ok_and(|v| v > 0));
    }
    let legacy = actual.as_u64();
    phase.trace(&legacy)?;
    Ok(legacy.is_some_and(|v| v > 0))
}
pub(crate) fn validate_result_with_work_v1<A: CapabilityCanonicalWorkV1>(
    result: &CanonicalIntentResultV1,
    source: &A,
) -> Result<(), Error<A::Charge>> {
    let mut phase = Phase::new(source)?;
    if let WorldServicePayloadV1::GameStarterClaim(signed) = &result.request.signed_payload {
        if result.rejected.is_some() {
            if !result.receipt.is_null() {
                return phase.fail("rejected starter action has success receipt");
            }
        } else {
            let Some(claim) = phase.get(&result.receipt, "claim")? else {
                return phase.fail("starter result missing actual claim");
            };
            if !same_text(&phase, claim, "agent_id", &signed.request.agent_id)?
                || !same_text(&phase, claim, "player_id", &signed.request.owner_binding)?
                || !same_text(&phase, claim, "public_key", &signed.subject_public_key)?
                || !positive_u128_amount(&phase, claim, "amount")?
            {
                return phase.fail("starter result scope invalid");
            }
        }
    }
    if let WorldServicePayloadV1::GameParticipantRegister { owner, .. } =
        &result.request.signed_payload
    {
        if result.rejected.is_some() {
            if !result.receipt.is_null() {
                return phase.fail("rejected participant operation has success receipt");
            }
        } else {
            let original = phase.clone_json(&result.receipt)?;
            let receipt: oasis7_agent_api::game::GameParticipantReceiptV1 =
                match serde_json::from_value(original) {
                    Ok(v) => v,
                    Err(error) => return Err(phase.owned_error(error.to_string())?),
                };
            let r = &owner.request;
            let account = phase.digest(
                "participant-account-world",
                &(
                    &r.identity_namespace.service_id,
                    &r.identity_namespace.environment_id,
                    &r.account_id,
                    &r.world_id,
                    &r.genesis_digest,
                ),
            )?;
            let agent = phase.prefixed(
                "participant:",
                account.strip_prefix("blake3:").unwrap_or(&account),
            )?;
            phase.trace(&receipt)?;
            phase.trace(r)?;
            if receipt.api_rev != 1
                || !receipt
                    .identity_namespace
                    .same_authority(&r.identity_namespace)
                || receipt.account_id != r.account_id
                || receipt.world_id != r.world_id
                || receipt.genesis_digest != r.genesis_digest
                || receipt.owner_public_key != r.owner_public_key
                || receipt.owner_generation.0 == 0
                || receipt.owner_binding.is_empty()
                || receipt.agent_id.is_empty()
                || (!receipt.imported
                    && (receipt.owner_generation.0 != 1
                        || receipt.owner_binding != account
                        || receipt.agent_id != agent))
                || receipt.client_operation_id.is_empty()
                || receipt.business_digest.is_empty()
            {
                return phase.fail("participant receipt scope invalid");
            }
        }
    }
    // Deliberately compute the original expected receipt before inspecting the
    // rejection flag. Verification/hash errors retain the original first cause.
    let expected = match &result.request.signed_payload {
        WorldServicePayloadV1::GameTaskCreate(_) => {
            let value = create_control_with_work_v1(&result.request, source)?;
            Some(phase.json_value(value.control())?)
        }
        WorldServicePayloadV1::GameExecutorControl(_) => {
            let value = executor_receipt_with_work_v1(&result.request, source)?;
            Some(phase.json_value(value.receipt())?)
        }
        WorldServicePayloadV1::GameGoalPublish(_) => {
            let value =
                publish_receipt_with_work_v1(&result.request, result.committed_height, source)?;
            Some(phase.json_value(value.receipt())?)
        }
        _ => None,
    };
    if let Some(expected) = expected {
        if result.rejected.is_some() {
            if !result.receipt.is_null() {
                return phase.fail("rejected task operation contains success receipt");
            }
        } else {
            phase.trace(&result.receipt)?;
            phase.trace(&expected)?;
            if result.receipt != expected {
                return phase.fail("invalid canonical task operation receipt");
            }
        }
    }
    source.charge_work(0, 0).map_err(Error::Work)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::legacy_world_service::{derive_correlation, validate_canonical_result_fields};
    use crate::world_service::{SubmitIntentRequest, WorldIdentity, sign_read_request};
    use oasis7_agent_api::game::{DecimalU64, GAME_STARTER_CLAIM_DOMAIN, GameStarterClaimV1};
    use serde_json::json;

    #[test]
    fn starter_result_validation_accepts_canonical_decimal_u128_and_legacy_u64_amounts() {
        let world = WorldIdentity {
            world_id: "world".into(),
            genesis_digest: "genesis".into(),
        };
        let signed = sign_read_request(
            GAME_STARTER_CLAIM_DOMAIN,
            GameStarterClaimV1 {
                api_rev: 1,
                client_operation_id: "starter-op".into(),
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
                branch_id: "main".into(),
                reorg_epoch: DecimalU64(0),
                agent_id: "agent".into(),
                owner_binding: "owner".into(),
                owner_generation: DecimalU64(1),
            },
            &hex::encode([21u8; 32]),
        )
        .unwrap();
        let pubkey = signed.subject_public_key.clone();
        let payload = WorldServicePayloadV1::GameStarterClaim(signed);
        let correlation = derive_correlation(world, &payload).unwrap();
        let key = crate::world_service::request_digest("request-key", &correlation.key).unwrap();
        let request = SubmitIntentRequest {
            contract_version: 1,
            correlation,
            deadline_unix_ms: None,
            signed_payload: payload,
        };
        for valid_amount in [
            json!("1"),
            json!("100000000000"),
            json!("10000000000000000000"),
            json!("340282366920938463463374607431768211455"),
            json!(100),
        ] {
            let result = CanonicalIntentResultV1 {
                action_id: 1,
                request: request.clone(),
                committed_height: 1,
                rejected: None,
                receipt: json!({
                    "claim": {
                        "agent_id": "agent",
                        "player_id": "owner",
                        "public_key": pubkey,
                        "amount": valid_amount,
                        "claimed_at": 0,
                    }
                }),
            };
            validate_canonical_result_fields(&key, &result).unwrap();
        }
        for invalid_amount in [
            json!("0"),
            json!("01"),
            json!(""),
            json!("-1"),
            json!("340282366920938463463374607431768211456"),
            json!(0),
            json!(null),
        ] {
            let result = CanonicalIntentResultV1 {
                action_id: 1,
                request: request.clone(),
                committed_height: 1,
                rejected: None,
                receipt: json!({
                    "claim": {
                        "agent_id": "agent",
                        "player_id": "owner",
                        "public_key": pubkey,
                        "amount": invalid_amount,
                        "claimed_at": 0,
                    }
                }),
            };
            assert_eq!(
                validate_canonical_result_fields(&key, &result).unwrap_err(),
                "starter result scope invalid"
            );
        }
    }
}
