//! Frozen pre-8420 clone previews, used only as differential test oracles.
// Source: 6b3d0ebad3e0521bb5b94cec6afa0fe875714651; business rules below
// deliberately remain independent of the new borrowed validation entry.
use super::action_to_event_economy::ensure_profile_field_whitelist;
use super::*;

impl World {
    pub(super) fn legacy_profile_governance_event(
        &self,
        action_id: ActionId,
        action: &Action,
    ) -> Option<DomainEvent> {
        match action {
            Action::GovernMaterialProfile {
                operator_agent_id,
                proposal_id,
                profile,
            } => Some(self.legacy_evaluate_govern_material_profile_action(
                action_id,
                operator_agent_id.as_str(),
                *proposal_id,
                profile,
            )),
            Action::GovernProductProfile {
                operator_agent_id,
                proposal_id,
                profile,
            } => Some(self.legacy_evaluate_govern_product_profile_action(
                action_id,
                operator_agent_id.as_str(),
                *proposal_id,
                profile,
            )),
            Action::GovernRecipeProfile {
                operator_agent_id,
                proposal_id,
                profile,
            } => Some(self.legacy_evaluate_govern_recipe_profile_action(
                action_id,
                operator_agent_id.as_str(),
                *proposal_id,
                profile,
            )),
            Action::GovernFactoryProfile {
                operator_agent_id,
                proposal_id,
                profile,
            } => Some(self.legacy_evaluate_govern_factory_profile_action(
                action_id,
                operator_agent_id.as_str(),
                *proposal_id,
                profile,
            )),
            _ => None,
        }
    }

    pub(super) fn legacy_evaluate_govern_material_profile_action(
        &self,
        action_id: ActionId,
        operator_agent_id: &str,
        proposal_id: ProposalId,
        profile: &crate::MaterialProfileV1,
    ) -> DomainEvent {
        if let Some(rejected) = self.legacy_evaluate_profile_governance_gate(
            action_id,
            operator_agent_id,
            proposal_id,
            "govern material profile",
        ) {
            return rejected;
        }
        let allowed_fields = [
            "kind",
            "tier",
            "category",
            "stack_limit",
            "transport_loss_class",
            "decay_bps_per_tick",
            "default_priority",
        ];
        if let Err(reason) =
            ensure_profile_field_whitelist(profile, allowed_fields.as_slice(), "material profile")
        {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![reason],
                },
            };
        }
        let event = DomainEvent::MaterialProfileGoverned {
            operator_agent_id: operator_agent_id.to_string(),
            proposal_id,
            profile: profile.clone(),
        };
        let preview_state = self.state.clone();
        if let Err(err) = frozen_profile_validation(&preview_state, &event) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("govern material profile rejected: {err:?}")],
                },
            };
        }
        event
    }

    pub(super) fn legacy_evaluate_govern_product_profile_action(
        &self,
        action_id: ActionId,
        operator_agent_id: &str,
        proposal_id: ProposalId,
        profile: &crate::ProductProfileV1,
    ) -> DomainEvent {
        if let Some(rejected) = self.legacy_evaluate_profile_governance_gate(
            action_id,
            operator_agent_id,
            proposal_id,
            "govern product profile",
        ) {
            return rejected;
        }
        let allowed_fields = [
            "product_id",
            "role_tag",
            "maintenance_sink",
            "tradable",
            "unlock_stage",
        ];
        if let Err(reason) =
            ensure_profile_field_whitelist(profile, allowed_fields.as_slice(), "product profile")
        {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![reason],
                },
            };
        }
        let event = DomainEvent::ProductProfileGoverned {
            operator_agent_id: operator_agent_id.to_string(),
            proposal_id,
            profile: profile.clone(),
        };
        let preview_state = self.state.clone();
        if let Err(err) = frozen_profile_validation(&preview_state, &event) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("govern product profile rejected: {err:?}")],
                },
            };
        }
        event
    }

    pub(super) fn legacy_evaluate_govern_recipe_profile_action(
        &self,
        action_id: ActionId,
        operator_agent_id: &str,
        proposal_id: ProposalId,
        profile: &crate::RecipeProfileV1,
    ) -> DomainEvent {
        if let Some(rejected) = self.legacy_evaluate_profile_governance_gate(
            action_id,
            operator_agent_id,
            proposal_id,
            "govern recipe profile",
        ) {
            return rejected;
        }
        let allowed_fields = [
            "recipe_id",
            "bottleneck_tags",
            "stage_gate",
            "preferred_factory_tags",
            "substitution_rules",
        ];
        if let Err(reason) =
            ensure_profile_field_whitelist(profile, allowed_fields.as_slice(), "recipe profile")
        {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![reason],
                },
            };
        }
        let event = DomainEvent::RecipeProfileGoverned {
            operator_agent_id: operator_agent_id.to_string(),
            proposal_id,
            profile: profile.clone(),
        };
        let preview_state = self.state.clone();
        if let Err(err) = frozen_profile_validation(&preview_state, &event) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("govern recipe profile rejected: {err:?}")],
                },
            };
        }
        event
    }

    pub(super) fn legacy_evaluate_govern_factory_profile_action(
        &self,
        action_id: ActionId,
        operator_agent_id: &str,
        proposal_id: ProposalId,
        profile: &crate::FactoryProfileV1,
    ) -> DomainEvent {
        if let Some(rejected) = self.legacy_evaluate_profile_governance_gate(
            action_id,
            operator_agent_id,
            proposal_id,
            "govern factory profile",
        ) {
            return rejected;
        }
        let allowed_fields = ["factory_id", "tier", "recipe_slots", "tags"];
        if let Err(reason) =
            ensure_profile_field_whitelist(profile, allowed_fields.as_slice(), "factory profile")
        {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![reason],
                },
            };
        }
        let event = DomainEvent::FactoryProfileGoverned {
            operator_agent_id: operator_agent_id.to_string(),
            proposal_id,
            profile: profile.clone(),
        };
        let preview_state = self.state.clone();
        if let Err(err) = frozen_profile_validation(&preview_state, &event) {
            return DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("govern factory profile rejected: {err:?}")],
                },
            };
        }
        event
    }

    pub(super) fn legacy_evaluate_profile_governance_gate(
        &self,
        action_id: ActionId,
        operator_agent_id: &str,
        proposal_id: ProposalId,
        action_label: &str,
    ) -> Option<DomainEvent> {
        if !self.state.agents.contains_key(operator_agent_id) {
            return Some(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::AgentNotFound {
                    agent_id: operator_agent_id.to_string(),
                },
            });
        }
        if proposal_id == 0 {
            return Some(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("{action_label} rejected: proposal_id must be > 0")],
                },
            });
        }
        let Some(proposal) = self.proposals.get(&proposal_id) else {
            return Some(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "{action_label} rejected: governance proposal not found ({proposal_id})"
                    )],
                },
            });
        };
        match proposal.status {
            ProposalStatus::Approved { .. } | ProposalStatus::Applied { .. } => None,
            _ => Some(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!(
                        "{action_label} rejected: governance proposal must be approved or applied ({proposal_id})"
                    )],
                },
            }),
        }
    }
}

impl World {
    #[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
    pub(super) fn legacy_essential_preview(
        &self,
        envelope: &ActionEnvelope,
    ) -> Result<WorldEventBody, WorldError> {
        self.validate_governance_action_authorization(envelope)?;
        let action_id = envelope.id;
        if let Err(reason) = self.safe_alternative_action_guard(envelope) {
            return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![reason],
                },
            }));
        }
        if let Err(error) = self.delegation_action_admission(&envelope.action) {
            return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec![format!("{error:?}")],
                },
            }));
        }
        if let Action::DeclareWar {
            aggressor_alliance_id,
            defender_alliance_id,
            ..
        } = &envelope.action
            && (self.state.organization_risk_frozen(aggressor_alliance_id)
                || self.state.organization_risk_frozen(defender_alliance_id))
        {
            return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["organization_dissolution_risk_frozen".into()],
                },
            }));
        }
        let organization = match &envelope.action {
            Action::DissolveAlliance { alliance_id, .. }
            | Action::JoinAlliance { alliance_id, .. }
            | Action::LeaveAlliance { alliance_id, .. } => Some(alliance_id),
            _ => None,
        };
        if organization.is_some_and(|id| {
            self.state.world_rules.as_ref().is_some_and(|r| {
                (matches!(&envelope.action, Action::DissolveAlliance { .. })
                    && r.organization_continuity.registrations.contains_key(id))
                    || self.state.organization_risk_frozen(id)
                    || r.organization_cases.values().any(|c| {
                        &c.organization_id == id
                            && c.phase
                                != crate::world_rules::OrganizationProtectionPhaseV1::Resolved
                    })
                    || matches!(&envelope.action, Action::DissolveAlliance { .. })
                        && r.organization_estate
                            .values()
                            .any(|d| &d.organization_id == id && !d.disposed)
            })
        }) {
            return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["organization_estate_requires_case_disposition".into()],
                },
            }));
        }
        let reserved_factory = match &envelope.action {
            Action::ScheduleRecipe { factory_id, .. }
            | Action::ScheduleRecipeWithModule { factory_id, .. }
            | Action::RecycleFactory { factory_id, .. } => Some(factory_id),
            _ => None,
        };
        if reserved_factory.is_some_and(|id| {
            let reserved =
                crate::world_rules::manufacturing_reserved_slots(&self.state, id) as usize;
            let jobs = self
                .state
                .pending_recipe_jobs
                .values()
                .filter(|j| &j.factory_id == id)
                .count();
            reserved > 0
                && (matches!(&envelope.action, Action::RecycleFactory { .. })
                    || self.state.factories.get(id).is_none_or(|f| {
                        jobs + reserved
                            >= self.state.effective_factory_concurrent_job_slots_for_base(
                                id,
                                f.spec.recipe_slots,
                            ) as usize
                    }))
        }) {
            return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["factory_capacity_reserved_by_agent_order".into()],
                },
            }));
        }
        if matches!(&envelope.action, Action::RegisterAgent {agent_id,..} if agent_id.starts_with("industrial:"))
        {
            return Ok(WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::RuleDenied {
                    notes: vec!["industrial_identity_requires_delivery".into()],
                },
            }));
        }
        if let Action::ScheduleEssentialRecipe {
            requester_agent_id,
            factory_id,
            recipe_id,
            batches,
            obligation_id,
        } = &envelope.action
        {
            let prepare = || -> Result<WorldEventBody, WorldError> {
                let plan = crate::builtin_recipe_plan(recipe_id, *batches)
                    .ok_or_else(|| crate::world_rules::invalid("unsupported_essential_recipe"))?;
                let rules = self
                    .state
                    .world_rules
                    .as_ref()
                    .ok_or_else(|| crate::world_rules::invalid("resource_blocked"))?;
                if self.world_rule_binding().is_none()
                    || self.world_rule_binding() != rules.emergency_supply.world_id
                {
                    return Err(crate::world_rules::invalid(
                        "emergency_supply_world_binding_mismatch",
                    ));
                }
                rules.emergency_supply.prepare_consumption_for_world(
                    &self.state,
                    requester_agent_id,
                    obligation_id,
                    recipe_id,
                    self.state.time,
                    plan.power_required,
                )?;
                let mut preview = self.clone();
                let agent = preview
                    .state
                    .agents
                    .get_mut(requester_agent_id)
                    .ok_or_else(|| crate::world_rules::invalid("actor_not_found"))?;
                let available = agent
                    .state
                    .resources
                    .get(oasis7_agent_api::world_action::ResourceKind::Electricity);
                agent
                    .state
                    .resources
                    .set(
                        oasis7_agent_api::world_action::ResourceKind::Electricity,
                        available.max(plan.power_required),
                    )
                    .map_err(|_| crate::world_rules::invalid("power_preview_invalid"))?;
                let mut body = preview.action_to_event(&ActionEnvelope {
                    id: action_id,
                    action: Action::ScheduleRecipe {
                        requester_agent_id: requester_agent_id.clone(),
                        factory_id: factory_id.clone(),
                        recipe_id: recipe_id.clone(),
                        plan,
                        logistics_route_ids: vec![],
                        logistics_path_ids: vec![],
                    },
                    governance_authorization: None,
                    committed_recipe_origin: envelope.committed_recipe_origin.clone(),
                })?;
                if let WorldEventBody::Domain(DomainEvent::RecipeStarted {
                    emergency_power_obligation,
                    ..
                }) = &mut body
                {
                    *emergency_power_obligation = Some(obligation_id.clone());
                }
                Ok(body)
            };
            return Ok(match prepare() {
                Ok(body) => body,
                Err(error) => WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::RuleDenied {
                        notes: vec![format!("{error:?}")],
                    },
                }),
            });
        }
        unreachable!("oracle called only for EssentialRecipe")
    }
}

#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
fn check_essential(world: &World, action: Action) -> WorldEventBody {
    let before = world.snapshot();
    let envelope = ActionEnvelope {
        id: 77,
        action,
        governance_authorization: None,
        committed_recipe_origin: None,
    };
    let expected = world.legacy_essential_preview(&envelope);
    let actual = world.action_to_event(&envelope);
    assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
    assert_eq!(
        world.snapshot(),
        before,
        "preparation must not modify its source"
    );
    actual.unwrap()
}

#[test]
#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
fn action_preview_essential_matches_frozen_world_clone_for_success_and_failures() {
    let mut rejected = 0;
    for case in 0..8 {
        let (mut world, mut action) = crate::world_rules::essential_recipe_fixture();
        // The production fixture enters through step(), which advances 959 to 960.
        world.state.time = world.state.time.saturating_add(1);
        match case {
            0 => {}
            1 => {
                world.state.agents.remove("primary");
            }
            2 => {
                world.state.factories.remove("assembly");
            }
            3 => {
                world
                    .state
                    .factories
                    .get_mut("assembly")
                    .unwrap()
                    .builder_agent_id = "owner".into();
            }
            4 => {
                world
                    .state
                    .factories
                    .get_mut("assembly")
                    .unwrap()
                    .spec
                    .recipe_slots = 0;
            }
            5 => {
                world
                    .state
                    .world_rules
                    .as_mut()
                    .unwrap()
                    .emergency_supply
                    .world_id = Some("foreign-world".into());
            }
            6 => {
                let Action::ScheduleEssentialRecipe { obligation_id, .. } = &mut action else {
                    unreachable!()
                };
                *obligation_id = "missing-obligation".into();
            }
            7 => {
                let Action::ScheduleEssentialRecipe { recipe_id, .. } = &mut action else {
                    unreachable!()
                };
                *recipe_id = "missing-recipe".into();
            }
            _ => unreachable!(),
        }
        let body = check_essential(&world, action);
        if case == 0 {
            assert!(
                matches!(
                    body,
                    WorldEventBody::Domain(DomainEvent::RecipeStarted {
                        emergency_power_obligation: Some(_),
                        ..
                    })
                ),
                "case {case}: {body:?}"
            );
        } else {
            assert!(
                matches!(
                    body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                ),
                "case {case}: {body:?}"
            );
            rejected += 1;
        }
    }
    assert_eq!(rejected, 7);
}

fn profile_world() -> (World, u64) {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "operator".into(),
        pos: oasis7_domain_types::geometry::GeoPos {
            x_cm: 0,
            y_cm: 0,
            z_cm: 0,
        },
    });
    world.step().unwrap();
    let mut manifest = world.manifest().clone();
    manifest.version += 1;
    let proposal = world.propose_manifest_update(manifest, "operator").unwrap();
    world.shadow_proposal(proposal).unwrap();
    world
        .approve_proposal(proposal, "operator", crate::ProposalDecision::Approve)
        .unwrap();
    (world, proposal)
}

fn profile_actions(proposal_id: u64) -> Vec<Action> {
    use oasis7_agent_api::{
        FactoryProfileV1, MaterialDefaultPriority, MaterialProfileV1, MaterialTransportLossClass,
        ProductProfileV1, RecipeProfileV1,
    };
    vec![
        Action::GovernMaterialProfile {
            operator_agent_id: "operator".into(),
            proposal_id,
            profile: MaterialProfileV1 {
                kind: "test-wire".into(),
                tier: 1,
                category: "intermediate".into(),
                stack_limit: 100,
                transport_loss_class: MaterialTransportLossClass::Low,
                decay_bps_per_tick: 0,
                default_priority: MaterialDefaultPriority::Standard,
            },
        },
        Action::GovernProductProfile {
            operator_agent_id: "operator".into(),
            proposal_id,
            profile: ProductProfileV1 {
                product_id: "test-product".into(),
                role_tag: "assembly".into(),
                maintenance_sink: vec![],
                tradable: true,
                unlock_stage: "bootstrap".into(),
            },
        },
        Action::GovernRecipeProfile {
            operator_agent_id: "operator".into(),
            proposal_id,
            profile: RecipeProfileV1 {
                recipe_id: "test-recipe".into(),
                substitution_rules: vec![],
                bottleneck_tags: vec![],
                stage_gate: "bootstrap".into(),
                preferred_factory_tags: vec![],
            },
        },
        Action::GovernFactoryProfile {
            operator_agent_id: "operator".into(),
            proposal_id,
            profile: FactoryProfileV1 {
                factory_id: "test-factory".into(),
                tier: 1,
                recipe_slots: 1,
                tags: vec![],
            },
        },
    ]
}

fn check_profile(world: &World, action: &Action) -> DomainEvent {
    let before = world.snapshot();
    let expected = world.legacy_profile_governance_event(91, action).unwrap();
    let WorldEventBody::Domain(actual) = world.action_to_event_economy(91, action, None).unwrap()
    else {
        panic!("profile event must be Domain")
    };
    assert_eq!(actual, expected);
    assert_eq!(world.snapshot(), before);
    actual
}

#[test]
fn action_preview_profiles_match_frozen_state_clone_and_original_gate_order() {
    let (world, proposal) = profile_world();
    let mut cases = 0;
    for action in profile_actions(proposal) {
        let base_data = serde_json::to_value(&action).unwrap();
        for case in 0..6 {
            let mut data = base_data.clone();
            let fields = data.get_mut("data").unwrap();
            match case {
                0 => {}
                1 => {
                    fields["operator_agent_id"] = serde_json::json!("missing");
                    fields["proposal_id"] = serde_json::json!(0);
                }
                2 => {
                    fields["proposal_id"] = serde_json::json!(0);
                }
                3 => {
                    fields["proposal_id"] = serde_json::json!(u64::MAX);
                }
                4 => {
                    let profile = fields.get_mut("profile").unwrap().as_object_mut().unwrap();
                    for name in ["kind", "product_id", "recipe_id", "factory_id"] {
                        if let Some(value) = profile.get_mut(name) {
                            *value = serde_json::json!("");
                        }
                    }
                }
                5 => {
                    let profile = fields.get_mut("profile").unwrap().as_object_mut().unwrap();
                    for name in ["tier", "recipe_slots", "stack_limit"] {
                        if let Some(value) = profile.get_mut(name) {
                            *value = serde_json::json!(0);
                        }
                    }
                    if let Some(value) = profile.get_mut("role_tag") {
                        *value = serde_json::json!("");
                    }
                    if let Some(value) = profile.get_mut("recipe_id") {
                        *value = serde_json::json!("");
                    }
                }
                _ => unreachable!(),
            }
            let changed: Action = serde_json::from_value(data).unwrap();
            let actual = check_profile(&world, &changed);
            assert_eq!(
                matches!(actual, DomainEvent::ActionRejected { .. }),
                case != 0
            );
            cases += 1;
        }
    }
    assert_eq!(cases, 24);
}

#[test]
fn action_preview_factory_profile_preserves_same_value_and_conflict_semantics() {
    let (mut world, proposal) = profile_world();
    let action = profile_actions(proposal).pop().unwrap();
    let Action::GovernFactoryProfile { profile, .. } = &action else {
        unreachable!()
    };
    world
        .state
        .factory_profiles
        .insert(profile.factory_id.clone(), profile.clone());
    assert!(matches!(
        check_profile(&world, &action),
        DomainEvent::FactoryProfileGoverned { .. }
    ));
    world
        .state
        .factory_profiles
        .get_mut(&profile.factory_id)
        .unwrap()
        .tier += 1;
    assert!(matches!(
        check_profile(&world, &action),
        DomainEvent::ActionRejected { .. }
    ));
}

#[test]
fn action_preview_profile_proposed_and_applied_gates_match_frozen_state_clone() {
    let (mut world, approved) = profile_world();
    let mut manifest = world.manifest().clone();
    manifest.version += 1;
    let proposed = world.propose_manifest_update(manifest, "operator").unwrap();
    for action in profile_actions(proposed) {
        assert!(matches!(
            check_profile(&world, &action),
            DomainEvent::ActionRejected { .. }
        ));
    }
    world.apply_proposal(approved).unwrap();
    for action in profile_actions(approved) {
        assert!(!matches!(
            check_profile(&world, &action),
            DomainEvent::ActionRejected { .. }
        ));
    }
}

use oasis7_agent_api::{
    MaterialProfileV1, SubstitutionConversionV1, SubstitutionImpactV1, SubstitutionProfileRefV1,
    SubstitutionResidualV1, SubstitutionRoundingV1, SubstitutionRuleV1,
};
fn substitution_profile(id: &str) -> SubstitutionProfileRefV1 {
    SubstitutionProfileRefV1 {
        id: id.into(),
        version: "1".into(),
        digest: "a".repeat(64),
    }
}
fn substitution_rule() -> SubstitutionRuleV1 {
    SubstitutionRuleV1 {
        rule: substitution_profile("rule"),
        recipe: substitution_profile("recipe"),
        input_edge: "input".into(),
        required_material: substitution_profile("standard"),
        allowed_materials: vec![substitution_profile("alternate")],
        accepted_specs: vec!["spec".into()],
        accepted_quality: vec!["quality".into()],
        accepted_custody: vec!["custody".into()],
        owner_ledger_path_policy: substitution_profile("path"),
        source_unit: "source-unit".into(),
        target_unit: "target-unit".into(),
        ratio_numerator: 3,
        ratio_denominator: 2,
        executable_target_quantum: 1,
        rounding: SubstitutionRoundingV1::Ceil,
        residual: SubstitutionResidualV1::Retain,
        aggregation_domain: substitution_profile("cycle"),
        source_loss_numerator: 0,
        source_loss_denominator: 1,
        impacts: SubstitutionImpactV1 {
            outputs: substitution_profile("outputs"),
            quality: substitution_profile("quality"),
            power: substitution_profile("power"),
            time: substitution_profile("time"),
            byproducts: substitution_profile("byproducts"),
            terminal: substitution_profile("terminal"),
            value_class: substitution_profile("value"),
            logistics: substitution_profile("logistics"),
            buffer: substitution_profile("buffer"),
        },
        conversion: SubstitutionConversionV1::Required {
            converter: substitution_profile("converter"),
        },
        applicable_input_states: vec!["unconsumed".into()],
        disposition_policy: substitution_profile("disposition"),
        recheck_policy: substitution_profile("recheck"),
    }
}

#[test]
fn action_preview_recipe_substitution_error_precedes_empty_recipe_id() {
    let (world, proposal) = profile_world();
    let mut action = profile_actions(proposal).remove(2);
    let Action::GovernRecipeProfile { profile, .. } = &mut action else {
        unreachable!()
    };
    profile.recipe_id.clear();
    let mut rule = substitution_rule();
    rule.ratio_denominator = 0;
    profile.substitution_rules.push(rule);
    let event = check_profile(&world, &action);
    assert!(format!("{event:?}").contains("invalid recipe substitution profile"));
}

// Frozen pre-8420 reducer rejection rules, rather than calling the newly
// extracted production validator from the old clone oracle. Original inserts
// occur only after these checks and cannot affect the discarded preview result.
fn frozen_invalid(reason: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.into(),
    }
}
fn frozen_validate_material_profile(
    proposal_id: ProposalId,
    profile: &MaterialProfileV1,
) -> Result<(), WorldError> {
    if proposal_id == 0 {
        return Err(frozen_invalid(
            "material profile governed proposal_id must be > 0",
        ));
    }
    if profile.kind.trim().is_empty() {
        return Err(frozen_invalid("material profile kind cannot be empty"));
    }
    if profile.tier == 0 {
        return Err(frozen_invalid(format!(
            "material profile tier must be >= 1: {}",
            profile.kind
        )));
    }
    if profile.category.trim().is_empty() {
        return Err(frozen_invalid(format!(
            "material profile category cannot be empty: {}",
            profile.kind
        )));
    }
    if profile.stack_limit <= 0 {
        return Err(frozen_invalid(format!(
            "material profile stack_limit must be > 0: {}",
            profile.kind
        )));
    }
    Ok(())
}

fn frozen_profile_validation(
    state: &oasis7_world_state::state::WorldState,
    event: &DomainEvent,
) -> Result<(), WorldError> {
    let (operator, proposal, kind) = match event {
        DomainEvent::MaterialProfileGoverned {
            operator_agent_id,
            proposal_id,
            ..
        } => (operator_agent_id, *proposal_id, "material"),
        DomainEvent::ProductProfileGoverned {
            operator_agent_id,
            proposal_id,
            ..
        } => (operator_agent_id, *proposal_id, "product"),
        DomainEvent::RecipeProfileGoverned {
            operator_agent_id,
            proposal_id,
            ..
        } => (operator_agent_id, *proposal_id, "recipe"),
        DomainEvent::FactoryProfileGoverned {
            operator_agent_id,
            proposal_id,
            ..
        } => (operator_agent_id, *proposal_id, "factory"),
        _ => unreachable!(),
    };
    if !state.agents.contains_key(operator) {
        return Err(WorldError::AgentNotFound {
            agent_id: operator.clone(),
        });
    }
    if proposal == 0 {
        return Err(frozen_invalid(format!(
            "{kind} profile governed proposal_id must be > 0"
        )));
    }
    match event {
        DomainEvent::MaterialProfileGoverned { profile, .. } => {
            frozen_validate_material_profile(proposal, profile)?
        }
        DomainEvent::ProductProfileGoverned { profile, .. } => {
            if profile.product_id.trim().is_empty() {
                return Err(frozen_invalid("product profile product_id cannot be empty"));
            }
            if profile.role_tag.trim().is_empty() {
                return Err(frozen_invalid(format!(
                    "product profile role_tag cannot be empty: {}",
                    profile.product_id
                )));
            }
        }
        DomainEvent::RecipeProfileGoverned { profile, .. } => {
            profile.validate_substitution_rules().map_err(|error| {
                frozen_invalid(format!("invalid recipe substitution profile: {error}"))
            })?;
            if profile.recipe_id.trim().is_empty() {
                return Err(frozen_invalid("recipe profile recipe_id cannot be empty"));
            }
        }
        DomainEvent::FactoryProfileGoverned { profile, .. } => {
            if profile.factory_id.trim().is_empty() {
                return Err(frozen_invalid("factory profile factory_id cannot be empty"));
            }
            if profile.tier == 0 {
                return Err(frozen_invalid(format!(
                    "factory profile tier must be >= 1: {}",
                    profile.factory_id
                )));
            }
            if profile.recipe_slots == 0 {
                return Err(frozen_invalid(format!(
                    "factory profile recipe_slots must be > 0: {}",
                    profile.factory_id
                )));
            }
            if let Some(existing) = state.factory_profiles.get(&profile.factory_id)
                && existing != profile
            {
                return Err(frozen_invalid(format!(
                    "factory profile id is immutable and conflicts with persisted profile: factory_id={}",
                    profile.factory_id
                )));
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}
