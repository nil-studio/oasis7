use super::*;

#[test]
fn rejected_outcome_rejection_code_wire_compatibility_and_anti_oracle_allowlist() {
    let legacy_json = json!({
        "contract_version": 1,
        "correlation": correlation(),
        "outcome": {
            "status": "rejected",
            "reason": "conflict"
        }
    });
    let legacy: IntentResponse<Value> = serde_json::from_value(legacy_json.clone()).unwrap();
    assert_eq!(
        legacy.outcome,
        IntentOutcome::Rejected {
            reason: WorldServiceErrorKind::Conflict,
            rejection_code: None,
        }
    );
    legacy.validate(&correlation()).unwrap();
    assert_eq!(serde_json::to_value(&legacy).unwrap(), legacy_json);

    let service_secret = hex::encode([55u8; 32]);
    let service_pub = sign_read_request("svc", (), &service_secret)
        .unwrap()
        .subject_public_key;
    for &code in INTENT_REJECTION_CODE_ALLOWLIST {
        let with_code = IntentResponse::<Value> {
            gameplay_submit_tick: None,
            terminal_recovery_authority: None,
            formal_profile: None,
            execution_evidence_scope: None,
            contract_version: 1,
            correlation: correlation(),
            outcome: IntentOutcome::Rejected {
                reason: WorldServiceErrorKind::Conflict,
                rejection_code: Some(code.into()),
            },
        };
        with_code.validate(&correlation()).unwrap();
        let digest = request_digest("lookup", &"req").unwrap();
        let signed =
            sign_service_response("lookup", digest.clone(), with_code, &service_secret).unwrap();
        let closed: oasis7_client_api::world_service::SignedServiceResponse<IntentResponse<Value>> =
            decode_closed_service_response(serde_json::to_value(&signed).unwrap()).unwrap();
        verify_service_response("lookup", &digest, &closed, &service_pub).unwrap();
        assert_eq!(
            closed.payload.outcome,
            IntentOutcome::Rejected {
                reason: WorldServiceErrorKind::Conflict,
                rejection_code: Some(code.into()),
            }
        );
    }

    let oracle_leak = IntentResponse::<Value> {
        gameplay_submit_tick: None,
        terminal_recovery_authority: None,
        formal_profile: None,
        execution_evidence_scope: None,
        contract_version: 1,
        correlation: correlation(),
        outcome: IntentOutcome::Rejected {
            reason: WorldServiceErrorKind::Conflict,
            rejection_code: Some("factory:alice-private-smelter not found".into()),
        },
    };
    assert_eq!(
        oracle_leak.validate(&correlation()),
        Err(ContractError("unsupported intent rejection code"))
    );

    assert_eq!(classify_intent_rejection_code(None), None);
    for (raw, expected) in [
        (
            "DistributedValidationFailed { reason: \"stale_base\" }",
            "stale_base",
        ),
        (
            "ResourceBalanceInvalid { reason: \"agent_delegation:grant_scope_mismatch\" }",
            "grant_required",
        ),
        (
            "ResourceBalanceInvalid { reason: \"agent_delegation:budget_exhausted\" }",
            "grant_required",
        ),
        (
            "ResourceBalanceInvalid { reason: \"agent_delegation:asset_source_unsupported\" }",
            "asset_source_unauthorized",
        ),
        (
            "InsufficientMaterial { material_kind: \"iron_ore\", requested: 8, available: 0 }",
            "insufficient_material",
        ),
        (
            "InsufficientResource { agent_id: \"a\", kind: Electricity, requested: 8, available: 2 }",
            "insufficient_electricity",
        ),
        (
            "MaterialTransferDistanceExceeded { distance_km: 50, max_distance_km: 10 }",
            "route_unavailable",
        ),
        (
            "FactoryBusy { factory_id: \"f\", active_jobs: 2, recipe_slots: 2 }",
            "capacity_exceeded",
        ),
        ("lease_not_found", "task_fenced"),
        (
            "FactoryNotFound { factory_id: \"alice-private-factory\" }",
            "action_rejected",
        ),
    ] {
        assert_eq!(classify_intent_rejection_code(Some(raw)), Some(expected));
    }
}
