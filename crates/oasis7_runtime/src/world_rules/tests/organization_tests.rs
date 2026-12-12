use super::*;

#[test]
fn protected_alliance_policy_preserves_original_dissolve_refusal() {
    use crate::{CausedBy, DomainEvent, RejectReason, WorldEventBody};
    use oasis7_world_state::world_rules::{
        OrganizationCaseV1, OrganizationDispositionPhaseV1, OrganizationProtectionPhaseV1,
    };

    let state = organization_fixture();
    let original = state.alliances["org"].members.clone();
    for phase in [
        OrganizationProtectionPhaseV1::Active,
        OrganizationProtectionPhaseV1::Notice,
        OrganizationProtectionPhaseV1::Protected,
        OrganizationProtectionPhaseV1::Resolved,
    ] {
        let terminal = phase == OrganizationProtectionPhaseV1::Resolved;
        let case = OrganizationCaseV1 {
            id: "org-protection".into(),
            organization_id: "org".into(),
            founder_id: "owner".into(),
            members: original.iter().cloned().collect(),
            policy_version: 1,
            revision: 1,
            phase,
            disposition: if terminal {
                OrganizationDispositionPhaseV1::Complete
            } else {
                OrganizationDispositionPhaseV1::None
            },
            notified_at: (phase != OrganizationProtectionPhaseV1::Active).then_some(1),
            protected_at: matches!(
                phase,
                OrganizationProtectionPhaseV1::Protected | OrganizationProtectionPhaseV1::Resolved
            )
            .then_some(2),
            grants: Default::default(),
            requests: Default::default(),
            stage_receipts: Vec::new(),
        };
        let mut candidate = state.clone();
        let mut rules = WorldRulesStateV1::default();
        rules.organization_cases.insert(case.id.clone(), case);
        candidate.world_rules = Some(rules);
        let mut world = World::new_with_state(candidate);
        let action_id = world.submit_action(Action::DissolveAlliance {
            operator_agent_id: "owner".into(),
            alliance_id: " org ".into(),
            reason: "end ordinary alliance".into(),
        });
        world.step().unwrap();
        if terminal {
            assert!(world.journal().events.iter().any(|event| {
                event.caused_by == Some(CausedBy::Action(action_id))
                    && match &event.body {
                        WorldEventBody::Domain(DomainEvent::AllianceDissolved {
                            alliance_id,
                            former_members,
                            ..
                        }) => alliance_id == "org" && former_members == &original,
                        _ => false,
                    }
            }));
            assert!(!world.state().alliances.contains_key("org"));
            continue;
        }
        assert!(world.journal().events.iter().any(|event| {
            event.caused_by == Some(CausedBy::Action(action_id))
                && matches!(
                    &event.body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id: rejected,
                        reason: RejectReason::RuleDenied { notes },
                    }) if *rejected == action_id
                        && notes == &["organization_estate_requires_case_disposition"]
                )
        }));
        assert_eq!(world.state().alliances["org"].members, original);
    }
}

#[test]
fn legacy_organization_mutation_routes_require_continuity_upgrade() {
    use oasis7_agent_api::world_action::{
        OrganizationEstateRightV1 as Right, OrganizationEstateScopeV1 as Scope,
    };

    let state = organization_fixture();
    let scope = Scope {
        object_id: "estate".into(),
        right: Right::ReturnTrust,
    };
    let commands = [
        WorldRuleCommandV1::OpenOrganizationProtection {
            organization_id: "org".into(),
        },
        WorldRuleCommandV1::BeginOrganizationDissolution {
            organization_id: "org".into(),
        },
        WorldRuleCommandV1::AdvanceOrganization {
            case_id: "case".into(),
            expected_revision: 1,
        },
        WorldRuleCommandV1::GrantOrganizationScope {
            case_id: "case".into(),
            expected_revision: 1,
            proposal_key: "grant".into(),
            delegate_id: "recipient".into(),
            scopes: [scope].into_iter().collect(),
            expires_at: 100,
            replace_grant_id: None,
        },
        WorldRuleCommandV1::RevokeOrganizationScope {
            case_id: "case".into(),
            expected_revision: 1,
            grant_id: "grant".into(),
            proposal_key: "revoke".into(),
        },
        WorldRuleCommandV1::RequestOrganizationRecovery {
            case_id: "case".into(),
            expected_revision: 1,
            appeal: true,
        },
        WorldRuleCommandV1::ResolveOrganizationRecovery {
            case_id: "case".into(),
            expected_revision: 1,
            recovery_request_id: "request".into(),
            approved: true,
            proposal_key: "resolve".into(),
        },
        WorldRuleCommandV1::DisposeOrganizationEstate {
            case_id: "case".into(),
            expected_revision: 1,
            grant_id: "grant".into(),
            grant_revision: 1,
            deposit_id: "estate".into(),
        },
    ];

    for (index, command) in commands.into_iter().enumerate() {
        let request = format!("legacy-{index}");
        let error = PreparedWorldRule::prepare(&state, &event("owner", &request, command), 10)
            .expect_err("legacy mutation routes must not create a second policy path");
        assert!(
            format!("{error:?}").contains("organization_continuity_upgrade_required"),
            "legacy request {index} failed for the wrong reason: {error:?}"
        );
    }
}

#[test]
fn exact_legacy_receipt_replay_remains_idempotent() {
    let command = WorldRuleCommandV1::OpenOrganizationProtection {
        organization_id: "org".into(),
    };
    let mut state = organization_fixture();
    let request_id = "legacy-replay";
    let key = request_key("owner", request_id);
    let mut rules = WorldRulesStateV1::default();
    rules.requests.insert(
        key.clone(),
        WorldRuleReceiptV1 {
            request_id: key.clone(),
            actor_id: "owner".into(),
            command: command.clone(),
            committed_at: 1,
            result_id: key,
        },
    );
    state.world_rules = Some(rules);

    assert!(PreparedWorldRule::prepare(&state, &event("owner", request_id, command), 10).is_ok());
}
