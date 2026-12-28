//! Pure verification for the fixed executor gateway's inner world response.
//! The caller remains responsible for current authentication and complete fence
//! validation. This module performs no network, clock or storage operations.
use super::{
    SignedResponseDecodeError, SignedServiceResponse, decode_closed_service_response, private_goal,
    request_digest, verify_service_response,
};
use serde::{Serialize, de::DeserializeOwned};

/// Verify the original typed world domain, never the transport gateway domain.
/// Unknown fields fail closed; the response is bounded before deserialization.
pub fn verify_world_reply<Q: Serialize, R: Serialize + DeserializeOwned>(
    path: &str,
    request: &Q,
    bytes: &[u8],
    bound: usize,
    trusted_key: &str,
) -> Result<SignedServiceResponse<R>, String> {
    if bound == 0 || bound > 2 * 1024 * 1024 {
        return Err("invalid executor response bound".into());
    }
    let value: serde_json::Value = oasis7_agent_api::game::parse_bounded_json(bytes, bound)
        .map_err(|_| "executor gateway signed response malformed")?;
    let signed = decode_closed_service_response::<R>(value).map_err(|error| match error {
        SignedResponseDecodeError::Malformed => "executor gateway signed response malformed",
        SignedResponseDecodeError::UnknownField => "unsupported executor gateway response field",
    })?;
    verify_service_response(path, &request_digest(path, request)?, &signed, trusted_key)?;
    private_goal::verify_owner_signature_strict(
        path,
        &(&signed.request_digest, &signed.payload),
        trusted_key,
        &signed.signature_hex,
    )?;
    Ok(signed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_reply_is_bound_to_original_domain_request_key_and_payload() {
        #[derive(Serialize, serde::Deserialize, Debug)]
        struct Payload {
            value: u64,
        }
        let seed = "11".repeat(32);
        let key = ed25519_dalek::SigningKey::from_bytes(&[0x11; 32]);
        let public = hex::encode(key.verifying_key().to_bytes());
        let domain = "/v1/world/view-json";
        let request = serde_json::json!({"nonce":"original"});
        let signed = super::super::sign_service_response(
            domain,
            request_digest(domain, &request).unwrap(),
            Payload { value: 7 },
            &seed,
        )
        .unwrap();
        let bytes = serde_json::to_vec(&signed).unwrap();
        assert_eq!(
            verify_world_reply::<_, Payload>(domain, &request, &bytes, 4096, &public)
                .unwrap()
                .payload
                .value,
            7
        );
        assert!(
            verify_world_reply::<_, Payload>(
                "/entry-executor/control",
                &request,
                &bytes,
                4096,
                &public
            )
            .is_err()
        );
        assert!(
            verify_world_reply::<_, Payload>(
                domain,
                &serde_json::json!({"nonce":"other"}),
                &bytes,
                4096,
                &public
            )
            .is_err()
        );
        let mut changed = serde_json::to_value(&signed).unwrap();
        changed["payload"]["value"] = 8.into();
        assert!(
            verify_world_reply::<_, Payload>(
                domain,
                &request,
                &serde_json::to_vec(&changed).unwrap(),
                4096,
                &public
            )
            .is_err()
        );
        changed = serde_json::to_value(&signed).unwrap();
        changed["payload"]["extra"] = true.into();
        let verify = |reply: &serde_json::Value| {
            verify_world_reply::<_, Payload>(
                domain,
                &request,
                &serde_json::to_vec(reply).unwrap(),
                4096,
                &public,
            )
        };
        assert_eq!(
            verify(&changed).unwrap_err(),
            "unsupported executor gateway response field"
        );
        changed["payload"]["value"] = false.into();
        assert_eq!(
            verify(&changed).unwrap_err(),
            "executor gateway signed response malformed"
        );
        assert!(verify(&serde_json::to_value(&signed).unwrap()).is_ok());
    }
    #[test]
    fn malformed_oversized_and_unknown_fields_fail_closed() {
        for bytes in [
            b"not json".as_slice(),
            br#"{"request_digest":"x","payload":{},"signature_hex":"00","unexpected":true}"#
                .as_slice(),
        ] {
            assert!(
                verify_world_reply::<_, serde_json::Value>(
                    "/v1/world/view-json",
                    &(),
                    bytes,
                    1024,
                    "invalid"
                )
                .is_err()
            );
        }
        assert!(
            verify_world_reply::<_, serde_json::Value>(
                "/v1/world/view-json",
                &(),
                b"{}",
                1,
                "invalid"
            )
            .is_err()
        );
        assert!(
            verify_world_reply::<_, serde_json::Value>(
                "/v1/world/view-json",
                &(),
                b"{}",
                0,
                "invalid"
            )
            .is_err()
        );
    }
}
