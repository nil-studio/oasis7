#![allow(unused_imports)]
use super::*;

#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
#[test]
fn emergency_authorization_replay_debits_once_and_reserves_the_current_need() {
    use oasis7_agent_api::world_action::{
        EmergencyNeedV1, EmergencySupplyCommandV1 as Op, WorldRuleCommandV1 as Rule,
    };
    use oasis7_world_state::world_rules::{need_key, request_key};
    let (mut source, action) = crate::world_rules::emergency_authorize_fixture();
    source.state.time = 899;
    let before = source
        .agent_resource_balance("owner", ResourceKind::Electricity)
        .unwrap();
    let transfer = |from: &str, to: &str| Action::TransferResource {
        from_agent_id: from.into(),
        to_agent_id: to.into(),
        kind: ResourceKind::Electricity,
        amount: 1,
    };
    source.submit_action(transfer("owner", "recipient"));
    source.submit_action(action.clone());
    source.submit_action(action.clone());
    let mut rebound = action;
    let Action::WorldRule { request_id, .. } = &mut rebound else {
        unreachable!()
    };
    *request_id = "reuse-approval".into();
    let rejected = source.submit_action(rebound);
    source.submit_action(transfer("recipient", "owner"));
    let id = request_key("owner", "fixture-auth");
    let last = source.submit_action(Action::WorldRule {
        actor_id: "primary".into(),
        request_id: "latest-need".into(),
        command: Rule::EmergencySupply {
            command: Op::Request {
                authorization_id: id.clone(),
                needs: vec![EmergencyNeedV1 {
                    obligation_id: "minimum-primary".into(),
                    interval_start: 960,
                }],
            },
        },
    });
    industry_fifo::compare(source, last, |prefix, events| {
        let rules = prefix.state.world_rules.as_ref().unwrap();
        assert_eq!(
            prefix
                .agent_resource_balance("owner", ResourceKind::Electricity)
                .unwrap(),
            before - 9
        );
        assert_eq!(rules.governance_effects["fixture-auth"], id);
        assert!(
            rules.emergency_supply.authorizations[&id]
                .requested
                .contains(&need_key("minimum-primary", 960))
        );
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==rejected)));
    });
}
#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
#[test]
fn emergency_freeze_allocate_partial_delivery_and_overdraw_share_the_successor() {
    use oasis7_agent_api::world_action::{
        EmergencySupplyCommandV1 as Op, WorldRuleCommandV1 as Rule,
    };
    use oasis7_world_state::world_rules::{need_key, request_key};
    let mut source = crate::world_rules::tests::freeze_fixture();
    let mut submit = |id: &str, command| {
        source.submit_action(Action::WorldRule {
            actor_id: "owner".into(),
            request_id: id.into(),
            command: Rule::EmergencySupply { command },
        })
    };
    submit(
        "fixture-freeze",
        Op::Freeze {
            authorization_id: request_key("owner", "fixture-auth"),
        },
    );
    let batch_id = request_key("owner", "fixture-freeze");
    submit(
        "allocate",
        Op::Allocate {
            batch_id: batch_id.clone(),
        },
    );
    let need_id = need_key("minimum-primary", 960);
    let mut deliver = |id: &str, quantity| {
        submit(
            id,
            Op::Deliver {
                batch_id: batch_id.clone(),
                need_id: need_id.clone(),
                quantity,
            },
        )
    };
    deliver("part", 4);
    deliver("part", 4);
    deliver("rest", 5);
    let last = deliver("overdraw", 1);
    industry_fifo::compare(source, last, |prefix, events| {
        let supply = &prefix.state.world_rules.as_ref().unwrap().emergency_supply;
        assert_eq!(supply.restricted_power[&need_id].remaining, 9);
        assert_eq!(
            supply.authorizations[&request_key("owner", "fixture-auth")].remaining,
            0
        );
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==last)));
    });
}

#[test]
fn certified_lot_escrow_and_release_share_one_material_cell_and_authority() {
    compare_lot(false);
    if cfg!(feature = "test_tier_full") {
        compare_lot(true);
    }
}
fn compare_lot(worn: bool) {
    use crate::world_rules::industrial_work_admission::tests::{certificate, facts, root_fixture};
    use oasis7_agent_api::world_action::{
        IndustrialWorkCommandV1 as Op, MaterialLedgerId, WorldRuleCommandV1 as Rule,
    };
    use oasis7_world_state::world_rules::{
        industrial_work::industrial_ref, industrial_work_admission::industrial_import_manifest,
        request_key,
    };
    let (mut state, key, _) = root_fixture();
    let mut facts = facts(&state);
    if worn {
        let factory = state.factories.get_mut("smelter").unwrap();
        factory.durability_ppm = 1000;
        factory.spec.maintenance_per_tick = 1;
        factory.built_at = 0;
        state.factory_site_authorities.insert(
            "site".into(),
            FactorySiteAuthorityV1 {
                site_id: "site".into(),
                location_id: "yard".into(),
                owner_agent_id: "owner".into(),
                authorized_agent_ids: vec![],
                chunk_ready: true,
                active: true,
                authority_revision: 1,
                registered_at: 0,
            },
        );
        facts.source_ledger = MaterialLedgerId::Factory("smelter".into());
        state.material_ledgers.insert(
            facts.source_ledger.clone(),
            [("iron_ore".into(), 20)].into(),
        );
    }
    let mut source = World::new_with_state(state);
    source.chain_resource_manifest.world_id = "lot-world".into();
    source.chain_resource_manifest.chain_id = "lot-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("genesis".into());
    let world = source.world_rule_binding().unwrap();
    facts.world_binding = world.clone();
    facts.provenance_ref = industrial_ref(
        &world,
        "material",
        "qualification/v1",
        "source-lot",
        1,
        &"qualified",
    )
    .unwrap();
    let request = request_key("owner", "lot");
    let manifest = industrial_import_manifest(&world, "owner", &request, &facts).unwrap();
    let lot_id = format!(
        "lot:{}",
        crate::util::hash_json(&(&request, &facts)).unwrap()
    );
    let lot_ref = industrial_ref(
        &world,
        "industrial",
        "industrial-lot/v1",
        &lot_id,
        1,
        &facts,
    )
    .unwrap();
    let import = Op::ImportQualifiedLot {
        facts: Box::new(facts),
        certificate: certificate(manifest, &key),
    };
    let mut submit = |request: &str, command| {
        source.submit_action(Action::WorldRule {
            actor_id: "owner".into(),
            request_id: request.into(),
            command: Rule::IndustrialWork {
                command: Box::new(command),
            },
        })
    };
    let bad = submit("wrong-key", import.clone());
    let first = submit("lot", import.clone());
    if worn {
        industry_fifo::compare(source, first, |prefix, events| {
            assert_eq!(prefix.state.factories["smelter"].durability_ppm, 0);
            assert_eq!(
                prefix.state.material_ledgers[&MaterialLedgerId::Factory("smelter".into())]["iron_ore"],
                20
            );
            assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==first)));
        });
        return;
    }
    submit("lot", import);
    let release = Op::ReleaseLot { lot_ref };
    submit("release", release.clone());
    let last = submit("empty", release);
    industry_fifo::compare(source, last, |prefix, events| {
        let rules = prefix.state.world_rules.as_ref().unwrap();
        assert_eq!(rules.industrial_work.lots[&lot_id].remaining, 0);
        assert_eq!(rules.requests.len(), 2);
        assert_eq!(
            prefix.state.material_ledgers[&MaterialLedgerId::agent("owner")]["iron_ore"],
            20
        );
        for rejected in [bad, last] {
            assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==rejected)));
        }
    });
}

#[test]
fn certified_root_reads_the_paid_world_digest_before_each_distinct_request() {
    use crate::world_rules::industrial_work_admission::{
        industrial_root_manifest,
        tests::{certificate, root_fixture},
    };
    use oasis7_agent_api::world_action::{
        IndustrialWorkCommandV1 as Op, WorldRuleCommandV1 as Rule,
    };
    let (mut state, key, mut op) = root_fixture();
    // The first accepted root must initialize rules before the next digest.
    state.world_rules = None;
    let mut source = World::new_with_state(state);
    source.chain_resource_manifest.world_id = "root-world".into();
    source.chain_resource_manifest.chain_id = "root-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("genesis".into());
    let world = source.world_rule_binding().unwrap();
    let mut prologue = source.clone();
    prologue.state.time += 1;
    prologue.process_factory_depreciation().unwrap();
    let initial = prologue.state;
    let Op::AcceptRoot { authority, .. } = &mut op else {
        unreachable!()
    };
    authority.world_binding = world.clone();
    authority.quoted_at = initial.time;
    authority.expires_at = initial.time + 2;
    authority.state_digest = crate::util::hash_json(&initial).unwrap();
    let signed = |request: &str| {
        let mut cmd = op.clone();
        let k = oasis7_world_state::world_rules::request_key("owner", request);
        let manifest = industrial_root_manifest(&world, "owner", &k, &cmd, &initial).unwrap();
        let Op::AcceptRoot {
            certificate: proof, ..
        } = &mut cmd
        else {
            unreachable!()
        };
        *proof = certificate(manifest, &key);
        Action::WorldRule {
            actor_id: "owner".into(),
            request_id: request.into(),
            command: Rule::IndustrialWork {
                command: Box::new(cmd),
            },
        }
    };
    source.submit_action(signed("root"));
    source.submit_action(signed("root"));
    let last = source.submit_action(signed("stale"));
    industry_fifo::compare(source, last, |prefix, events| {
        let rules = prefix.state.world_rules.as_ref().unwrap();
        assert_eq!(rules.industrial_work.roots.len(), 1);
        assert_eq!(rules.requests.len(), 1);
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==last)));
    });
}

#[test]
fn substitution_publication_binds_one_signed_authority_without_spending_its_costs() {
    use crate::world_rules::industrial_work_admission::tests::{certificate, root_fixture};
    use oasis7_agent_api::world_action::{
        IndustrialWorkCommandV1, RecipeSubstitutionCommandV1 as Op,
        SubstitutionExecutionAuthorityV1, SubstitutionSelectionV1, SubstitutionValuationV1,
        WorldRuleCommandV1 as Rule,
    };
    use oasis7_world_state::world_rules::industrial_work::industrial_ref;
    let (state, key, op) = root_fixture();
    let mut source = World::new_with_state(state);
    source.chain_resource_manifest.world_id = "sub-world".into();
    source.chain_resource_manifest.chain_id = "sub-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("genesis".into());
    let world = source.world_rule_binding().unwrap();
    let IndustrialWorkCommandV1::AcceptRoot { authority, .. } = op else {
        unreachable!()
    };
    let reference = |id: &str| {
        industrial_ref(&world, "industrial", "recipe-substitution/v1", id, 1, &id).unwrap()
    };
    let profile = authority.baseline_impacts.outputs.clone();
    let mut row = SubstitutionExecutionAuthorityV1 {
        authority_ref: reference("approved"),
        owner_id: "owner".into(),
        owner_binding_digest: authority.owner_binding_digest,
        factory_digest: crate::util::hash_json(&source.state.factories["smelter"]).unwrap(),
        root_ref: reference("root"),
        slot_id: "iron_ore".into(),
        expected_binding_revision: 1,
        profile_digest: authority.profile_digest,
        selection: SubstitutionSelectionV1::SameMaterialSource {
            source_lot: reference("lot"),
            source_material: profile.clone(),
        },
        target_recipe: "recipe.smelter.iron_ingot".into(),
        baseline_impacts: authority.baseline_impacts.clone(),
        candidate_impacts: authority.baseline_impacts,
        output_material: "iron_ore".into(),
        output_unit: "mass".into(),
        output_spec: "qualified".into(),
        output_quality: "qualified".into(),
        output_custody: "owner".into(),
        owner_ledger_path_policy: profile,
        input_state: "unused".into(),
        costs: [("iron_ore".into(), 2)].into(),
        power_cost: 4,
        duration_ticks: 1,
        terminal_capacity: 100,
        valid_until: 100,
        valuation: SubstitutionValuationV1 {
            unit: "material".into(),
            held: 2,
            consumed: 0,
            expected_output: 1,
        },
        risks: vec!["recheck site".into()],
        next_recheck: 10,
    };
    let materials = source.state.material_ledgers.clone();
    let mut publish = |id: &str, row: &SubstitutionExecutionAuthorityV1| {
        let digest =
            crate::util::hash_json(&("recipe-substitution-authority/v1", &world, row)).unwrap();
        let command = Op::PublishAuthority {
            authority: Box::new(row.clone()),
            consensus_height: 1,
            finality_certificate: certificate(digest, &key),
        };
        source.submit_action(Action::WorldRule {
            actor_id: "owner".into(),
            request_id: id.into(),
            command: Rule::RecipeSubstitution {
                command: Box::new(command),
            },
        })
    };
    publish("first", &row);
    publish("first", &row);
    publish("same", &row);
    row.power_cost += 1;
    let last = publish("conflict", &row);
    industry_fifo::compare(source, last, |prefix, events| {
        let rules = prefix.state.world_rules.as_ref().unwrap();
        assert_eq!(rules.substitution.authorities["approved"].power_cost, 4);
        assert_eq!(rules.requests.len(), 2);
        assert_eq!(prefix.state.material_ledgers, materials);
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==last)));
    });
}

const _: fn(&mut World, &str) -> Action = crate::world_rules::tests::starter_minimum;

#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
#[test]
fn starter_claim_uses_live_participant_and_spends_the_published_package_once() {
    use crate::agent_cell::AgentCell;
    use crate::world::participant_tests::{fixture as participant_world, policy, request};
    use oasis7_agent_api::world_action::{
        ORDINARY_STARTER_FACTORY_KIND as KIND, OrdinaryStarterCommandV1 as Op,
        OrdinaryStarterSlotInputV1, WorldRuleCommandV1 as Rule,
    };
    use oasis7_world_state::agent_state::AgentState;
    let mut world = participant_world();
    world
        .install_private_participant_fixture_policy(policy())
        .unwrap();
    let (owner, registration) = request("ordinary-account", "participant-registration");
    let member = world
        .apply_participant_registration(&owner, &registration, "main", 0)
        .unwrap();
    let actor = member.agent_id.clone();
    world.state.starter_oc_claims.insert(
        actor.clone(),
        crate::gameplay_state::StarterOcClaimState {
            agent_id: actor.clone(),
            player_id: member.owner_binding.clone(),
            public_key: Some(member.owner_public_key.clone()),
            claimed_at: 0,
            ..Default::default()
        },
    );
    let supplier = "public-supplier";
    let factory = "smelter-0";
    let site = "site-0";
    world.state.agents.insert(
        supplier.into(),
        AgentCell::new(AgentState::new(supplier, GeoPos::new(0, 0, 0)), 0),
    );
    world.state.location_anchors.insert(
        "yard".into(),
        LocationAnchorV1 {
            location_id: "yard".into(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        },
    );
    let spec = crate::builtin_factory_spec(KIND, factory).unwrap();
    world.state.factory_profiles.insert(
        factory.into(),
        FactoryProfileV1 {
            factory_id: factory.into(),
            tier: spec.tier,
            recipe_slots: spec.recipe_slots,
            tags: spec.tags,
        },
    );
    world.state.factory_construction_power_profiles.insert(
        factory.into(),
        FactoryConstructionPowerProfileV1 {
            factory_id: factory.into(),
            factory_kind: KIND.into(),
            electricity_amount: 10,
            authority_revision: 1,
            active: true,
            ..Default::default()
        },
    );
    world.state.factory_site_authorities.insert(
        site.into(),
        FactorySiteAuthorityV1 {
            site_id: site.into(),
            location_id: "yard".into(),
            owner_agent_id: supplier.into(),
            authorized_agent_ids: vec![supplier.into()],
            chunk_ready: true,
            active: true,
            authority_revision: 1,
            registered_at: 0,
        },
    );
    let (materials, power, _) = world.state.ordinary_starter_package().unwrap();
    world
        .state
        .material_ledgers
        .insert(MaterialLedgerId::agent(supplier), materials.clone());
    world
        .set_agent_resource_balance(supplier, ResourceKind::Electricity, power + 11)
        .unwrap();
    let before = world
        .agent_resource_balance(&actor, ResourceKind::Electricity)
        .unwrap();
    let offer = world
        .state
        .ordinary_starter_offer(
            "starter-v1",
            supplier,
            &world.world_rule_binding().unwrap(),
            &[OrdinaryStarterSlotInputV1 {
                slot_id: "slot".into(),
                site_id: site.into(),
                factory_id: factory.into(),
            }],
            world.state.time,
        )
        .unwrap();
    let digest = oasis7_world_state::world_rules::ordinary_starter_offer_digest(&offer).unwrap();
    world.publish_ordinary_starter_offer(offer.clone()).unwrap();
    let transfer = |from: &str, to: &str| Action::TransferResource {
        from_agent_id: from.into(),
        to_agent_id: to.into(),
        kind: ResourceKind::Electricity,
        amount: 1,
    };
    world.submit_action(transfer(supplier, &actor));
    let mut submit = |id: &str, op| {
        world.submit_action(Action::WorldRule {
            actor_id: actor.clone(),
            request_id: id.into(),
            command: Rule::OrdinaryStarter {
                command: Box::new(op),
            },
        })
    };
    let claim = |generation| Op::Claim {
        offer_id: offer.offer_id.clone(),
        offer_revision: offer.revision,
        slot_id: "slot".into(),
        offer_digest: digest.clone(),
        owner_binding: member.owner_binding.clone(),
        owner_generation: generation,
    };
    let forged = submit("forged", claim(member.owner_generation.0 + 1));
    submit("claim", claim(member.owner_generation.0));
    submit("claim", claim(member.owner_generation.0));
    let duplicate = submit("again", claim(member.owner_generation.0));
    world.submit_action(transfer(&actor, supplier));
    let register = crate::world_rules::tests::starter_minimum(&mut world, &actor);
    let last = world.submit_action(register);
    industry_fifo::compare(world, last, |prefix, events| {
        let rules = prefix.state.world_rules.as_ref().unwrap();
        assert_eq!(rules.ordinary_starter.claims.len(), 1);
        assert_eq!(
            prefix.state.factory_site_authorities[site].owner_agent_id,
            actor
        );
        assert_eq!(
            prefix.state.agent_location_authorities[&actor].location_id,
            "yard"
        );
        assert_eq!(
            prefix
                .agent_resource_balance(&actor, ResourceKind::Electricity)
                .unwrap(),
            before + power + 10
        );
        assert_eq!(
            prefix
                .agent_resource_balance(supplier, ResourceKind::Electricity)
                .unwrap(),
            1
        );
        for (kind, amount) in &materials {
            assert_eq!(
                prefix.state.material_ledgers[&MaterialLedgerId::agent(supplier)][kind],
                0
            );
            assert_eq!(
                prefix.state.material_ledgers[&MaterialLedgerId::agent(&actor)][kind],
                *amount
            );
        }
        assert!(prefix.state.has_unbuilt_pioneer_lease(&actor));
        assert!(
            !rules
                .emergency_supply
                .minimum_services
                .contains_key("starter-service")
        );
        for rejected in [forged, duplicate, last] {
            assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==rejected)));
        }
    });
}
