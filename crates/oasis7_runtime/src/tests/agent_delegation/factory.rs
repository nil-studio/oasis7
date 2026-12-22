use super::*;
use oasis7_agent_api::world_action::ResourceKind;
const KIND: &str = "factory.smelter.mk1";
const FACTORY: &str = "registered.factory";
#[path = "resource_basis.rs"]
mod resource_basis;

fn build_fixture() -> World {
    let mut world = fixture();
    super::super::economy_factory_lifecycle::install_factory_authority(
        &mut world, AGENT_ID, "site", FACTORY, 7,
    );
    let spec = builtin_factory_spec(KIND, FACTORY).unwrap();
    world
        .upsert_factory_profile(FactoryProfileV1 {
            factory_id: FACTORY.into(),
            tier: spec.tier,
            recipe_slots: spec.recipe_slots,
            tags: spec.tags.clone(),
        })
        .unwrap();
    let mut profile = world.state().factory_construction_power_profiles[FACTORY].clone();
    profile.factory_kind = KIND.into();
    profile.authority_revision = 2;
    world
        .set_factory_construction_power_profile(profile)
        .unwrap();
    world
        .set_agent_resource_balance(AGENT_ID, ResourceKind::Electricity, 100)
        .unwrap();
    for material in &spec.build_cost {
        world
            .set_ledger_material_balance(
                MaterialLedgerId::agent(AGENT_ID),
                &material.kind,
                material.amount,
            )
            .unwrap();
    }
    world
}
fn allowance() -> AgentDelegationGrantV1 {
    let mut g = grant();
    g.object_id = FACTORY.into();
    g.action_kinds = vec!["BuildFactory".into()];
    g.limit_units = 14;
    g
}
fn quote(world: &World) -> Result<NativeBuiltinFactoryQuote, WorldError> {
    world.builtin_factory_quote(AGENT_ID, "site", KIND, FACTORY)
}
#[test]
fn builtin_factory_quote_matches_real_build_and_debits_once() {
    let mut world = build_fixture();
    world.install_agent_delegation_grant(allowance()).unwrap();
    let before = serde_json::to_value(world.snapshot()).unwrap();
    let journal = world.journal().clone();
    let q = quote(&world).unwrap();
    assert_eq!(quote(&world).unwrap(), q);
    assert_eq!(serde_json::to_value(world.snapshot()).unwrap(), before);
    assert_eq!(world.journal(), &journal);
    assert_eq!(q.authorization.cost_units, 7); // construction profile, not base draw 20
    assert_eq!(q.electricity_after, Some(93));
    let p = q.preview.as_ref().unwrap();
    assert_eq!(p.duration_ticks, 1);
    let prepared = prepare(&mut world, "factory-build", q.action, 7, Default::default());
    world
        .finalize_cognition_commit(&prepared.commit_id)
        .unwrap();
    world
        .finalize_cognition_commit(&prepared.commit_id)
        .unwrap();
    assert_eq!(
        world.agent_delegation_authorizations(AGENT_ID).unwrap()[0].spent_units,
        7
    );
    let receipts = world.agent_causal_receipts(AGENT_ID).unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].disposition, "applied");
    assert_eq!(receipts[0].domain_event_refs.len(), 1);
}
#[test]
fn builtin_factory_quote_denies_missing_revoked_ambiguous_grants() {
    let base_world = build_fixture();
    let mut world = base_world.clone();
    assert_delegation_factory_err(&quote(&world), "quote(&world)");
    let mut g = allowance();
    g.revoked = true;
    world.install_agent_delegation_grant(g).unwrap();
    assert_delegation_factory_err(&quote(&world), "quote(&world)");
    let mut world = base_world;
    world.install_agent_delegation_grant(allowance()).unwrap();
    let mut g = allowance();
    g.grant_id = "second".into();
    world.install_agent_delegation_grant(g).unwrap();
    assert_delegation_factory_err(&quote(&world), "quote(&world)");
}
#[test]
fn builtin_factory_quote_denies_each_mutated_spec_field() {
    let mut base_world = build_fixture();
    base_world
        .install_agent_delegation_grant(allowance())
        .unwrap();
    let base_spec = serde_json::to_value(builtin_factory_spec(KIND, FACTORY).unwrap()).unwrap();
    for field in [
        "factory_id",
        "display_name",
        "tier",
        "tags",
        "build_cost",
        "build_time_ticks",
        "base_power_draw",
        "recipe_slots",
        "throughput_bps",
        "maintenance_per_tick",
    ] {
        let mut world = base_world.clone();
        let mut value = base_spec.clone();
        match field {
            "factory_id" | "display_name" => value[field] = json!("forged"),
            "tags" => value[field] = json!([]),
            "build_cost" => value[field] = json!([]),
            "tier" | "recipe_slots" => value[field] = json!(3),
            "build_time_ticks" | "maintenance_per_tick" => value[field] = json!(2),
            "base_power_draw" => value[field] = json!(21),
            "throughput_bps" => value[field] = json!(9999),
            _ => unreachable!(),
        }
        let action = Action::BuildFactory {
            builder_agent_id: AGENT_ID.into(),
            site_id: "site".into(),
            spec: serde_json::from_value(value).unwrap(),
        };
        assert_delegation_factory_err(
            &world.bind_agent_causal_decision("forged", AGENT_ID, &action, Default::default()),
            field,
        );
    }
}
#[test]
fn builtin_factory_quote_reports_real_domain_denials_without_mutation() {
    let base_world = build_fixture();
    for failure in [
        "materials",
        "electricity",
        "site",
        "anchor",
        "power",
        "kind",
    ] {
        let mut world = base_world.clone();
        match failure {
            "materials" => world
                .set_ledger_material_balance(
                    MaterialLedgerId::agent(AGENT_ID),
                    "structural_frame",
                    0,
                )
                .unwrap(),
            "electricity" => world
                .set_agent_resource_balance(AGENT_ID, ResourceKind::Electricity, 0)
                .unwrap(),
            _ => {
                let mut state = world.state().clone();
                match failure {
                    "site" => {
                        state
                            .factory_site_authorities
                            .get_mut("site")
                            .unwrap()
                            .active = false
                    }
                    "anchor" => {
                        state
                            .location_anchors
                            .get_mut("location-site")
                            .unwrap()
                            .active = false
                    }
                    "power" => {
                        state
                            .factory_construction_power_profiles
                            .get_mut(FACTORY)
                            .unwrap()
                            .active = false
                    }
                    "kind" => {
                        state
                            .factory_construction_power_profiles
                            .get_mut(FACTORY)
                            .unwrap()
                            .factory_kind = "custom".into()
                    }
                    _ => unreachable!(),
                }
                world = World::new_with_state(state);
            }
        }
        world.install_agent_delegation_grant(allowance()).unwrap();
        let before = serde_json::to_value(world.snapshot()).unwrap();
        let result = quote(&world);
        if matches!(failure, "power" | "kind") {
            assert_delegation_factory_err(&result, "result");
        } else {
            assert!(result.unwrap().rejection.is_some(), "{failure}");
        }
        assert_eq!(
            serde_json::to_value(world.snapshot()).unwrap(),
            before,
            "{failure}"
        );
    }
}

#[test]
fn builtin_factory_quote_rejects_tampered_admission_facts() {
    let mut world = build_fixture();
    world.install_agent_delegation_grant(allowance()).unwrap();
    let original = quote(&world).unwrap();
    for field in [
        "electricity",
        "materials",
        "ledger",
        "duration",
        "site",
        "profile",
    ] {
        let mut q = original.clone();
        let p = q.preview.as_mut().unwrap();
        match field {
            "electricity" => q.electricity_after = Some(100),
            "materials" => {
                p.construction_power_obligation
                    .material_balances_after
                    .as_mut()
                    .unwrap()
                    .insert("structural_frame".into(), 99);
            }
            "ledger" => p.consume_ledger = MaterialLedgerId::agent("other"),
            "duration" => p.duration_ticks += 1,
            "site" => p.site_authority_revision = 0,
            "profile" => p.construction_power_obligation.profile_key = "other".into(),
            _ => unreachable!(),
        }
        assert_delegation_factory_err(
            &q.validate_selection(AGENT_ID, "site", KIND, FACTORY),
            field,
        );
    }
}
#[test]
fn trusted_custom_factory_keeps_legacy_admission_without_native_grant() {
    let mut world = fixture();
    super::super::economy_factory_lifecycle::install_factory_authority(
        &mut world, AGENT_ID, "site", "custom", 0,
    );
    let spec = super::super::economy_factory_lifecycle::factory_spec("custom", 1, 1, 0);
    for material in &spec.build_cost {
        world
            .set_ledger_material_balance(
                MaterialLedgerId::agent(AGENT_ID),
                &material.kind,
                material.amount,
            )
            .unwrap();
    }
    world.submit_action(Action::BuildFactory {
        builder_agent_id: AGENT_ID.into(),
        site_id: "site".into(),
        spec,
    });
    world.step().unwrap();
    world.step().unwrap();
    assert!(world.state().factories.contains_key("custom"));
}

#[test]
fn builtin_factory_quote_ignores_revoked_history_and_uses_replacement() {
    let mut world = build_fixture();
    let mut old = allowance();
    old.revoked = true;
    old.revision = 2;
    world.install_agent_delegation_grant(old).unwrap();
    let mut current = allowance();
    current.grant_id = "replacement".into();
    world.install_agent_delegation_grant(current).unwrap();
    let q = quote(&world).unwrap();
    assert_eq!(q.authorization.grant.grant_id, "replacement");
    let prepared = prepare(
        &mut world,
        "replacement-build",
        q.action,
        7,
        Default::default(),
    );
    world
        .finalize_cognition_commit(&prepared.commit_id)
        .unwrap();
    let rows = world.agent_delegation_authorizations(AGENT_ID).unwrap();
    assert!(rows[0].grant.revoked);
    assert_eq!(rows[0].spent_units, 0);
    assert_eq!(rows[1].spent_units, 7);
}

fn assert_delegation_factory_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
