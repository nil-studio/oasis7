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
            "ResourceBalanceInvalid { reason: \"agent_delegation:action_unsupported\" }",
            "grant_required",
        ),
        (
            "ResourceBalanceInvalid { reason: \"agent_delegation:quote_units_mismatch\" }",
            "grant_required",
        ),
        (
            "ResourceBalanceInvalid { reason: \"agent_delegation:owner_source_unavailable\" }",
            "grant_required",
        ),
        (
            "colocated direct handoff denied: source ledger outside requester owner scope",
            "asset_source_unauthorized",
        ),
        (
            "colocated direct handoff denied: target ledger outside requester owner scope",
            "asset_source_unauthorized",
        ),
        (
            "maker `agent-a` lacks authority on site `site-private`",
            "asset_source_unauthorized",
        ),
        (
            "agent `agent-a` lacks write authority on ledger Site(\"site-private\")",
            "asset_source_unauthorized",
        ),
        (
            "pioneer_lease_escrow_requires_starter_factory_built",
            "asset_source_unauthorized",
        ),
        (
            "cross-location material transfer cannot use zero-distance direct handoff",
            "route_unavailable",
        ),
        (
            "colocated direct handoff denied: source spatial authority inactive or unready",
            "route_unavailable",
        ),
        (
            "colocated direct handoff denied: target spatial authority inactive or unready",
            "route_unavailable",
        ),
        (
            "site `site-a` spatial authority inactive: location_anchor_inactive",
            "route_unavailable",
        ),
        (
            "site `site-a` has no active spatial authority configured",
            "route_unavailable",
        ),
        (
            "agent `agent-a` is not co-located at `loc-depot`",
            "route_unavailable",
        ),
        (
            "target material ledger stack_limit exceeded",
            "capacity_exceeded",
        ),
        (
            "site `depot-0` active escrow beacon cap reached (4/4)",
            "capacity_exceeded",
        ),
        (
            "AgentAlreadyExists { agent_id: \"starter-agent-0\" }",
            "agent_already_exists",
        ),
        ("agent_already_exists", "agent_already_exists"),
        (
            "InsufficientResource { agent_id: \"a\", kind: Data, requested: 8, available: 2 }",
            "insufficient_resource",
        ),
        (
            "InsufficientResources { agent_id: \"a\", kind: Compute, requested: 5, available: 1 }",
            "insufficient_resource",
        ),
        ("insufficient_resource", "insufficient_resource"),
        (
            "FactoryNotFound { factory_id: \"alice-private-factory\" }",
            "factory_not_found",
        ),
        ("factory_not_found", "factory_not_found"),
        ("InvalidAmount { amount: 0 }", "invalid_amount"),
        ("invalid_amount", "invalid_amount"),
        (
            "AgentNotFound { agent_id: \"alice-private-agent\" }",
            "action_rejected",
        ),
    ] {
        let code = classify_intent_rejection_code(Some(raw));
        assert_eq!(code, Some(expected), "raw diagnostic: {raw}");
        assert!(INTENT_REJECTION_CODE_ALLOWLIST.contains(&code.unwrap()));
    }
}
