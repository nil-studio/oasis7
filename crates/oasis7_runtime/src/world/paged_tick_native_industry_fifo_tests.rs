#[inline]
fn into_u128<T: Into<u128>>(v: T) -> u128 {
    v.into()
}
use super::*;
use oasis7_agent_api::{MaterialProfileV1, ProductProfileV1, RecipeProfileV1};

pub(super) fn compare(
    source: World,
    last: crate::ActionId,
    check: impl FnOnce(&World, &[crate::WorldEvent]),
) {
    let mut hot = source.clone();
    let before = hot.journal.events.len();
    hot.step_with_modules(&mut NoModule).unwrap();
    let events = &hot.journal.events[before..];
    let end = events
        .iter()
        .rposition(|e| e.caused_by == Some(CausedBy::Action(last)))
        .unwrap()
        + 1;
    let events = &events[..end];
    let mut prefix = source.clone();
    prefix.state.time = events[0].time;
    for event in events {
        let id = prefix
            .append_event(event.body.clone(), event.caused_by.clone())
            .unwrap();
        assert_eq!(id, event.id);
    }
    check(&prefix, events);
    let root = prefix.current_state_root_hash().unwrap();
    with_phase(source, no_stop, |phase, worker| {
        let mut drained = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|failure| match failure {
                NativeBuildFifoFailure::Control(error)
                | NativeBuildFifoFailure::Rule(RulePhaseFailure::Fatal(error))
                | NativeBuildFifoFailure::Event(EventRouteFailure::Fatal(error)) => {
                    panic!("industry FIFO ending at {last}: {error:?}")
                }
                NativeBuildFifoFailure::Rule(_) => panic!("industry FIFO rule ending at {last}"),
                NativeBuildFifoFailure::Event(_) => panic!("industry FIFO event ending at {last}"),
            });
        let frame = &mut drained.frame;
        let stage = frame.commands.stage.as_ref().unwrap();
        assert_eq!(stage.private_event_count(), events.len());
        for (index, event) in events.iter().enumerate() {
            let actual = stage
                .clone_private_tick_event(frame.control, index, MAX)
                .unwrap();
            assert_eq!(actual.value(), event);
        }
        super::super::super::super::state_root::EXPECTED_PREFIX.with(|v| {
            v.replace(Some(serde_json::to_vec(&prefix.state).unwrap()));
        });
        assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &root);
    });
}

#[test]
fn governed_profiles_survive_conflict_and_authorize_later_build() {
    let (mut source, build) = funded_build();
    approve(&mut source);
    let profile = source.state.factory_profiles.remove(FACTORY).unwrap();
    let govern = |profile| Action::GovernFactoryProfile {
        operator_agent_id: BUILDER.into(),
        proposal_id: 17,
        profile,
    };
    source.submit_action(govern(profile.clone()));
    let mut conflict = profile.clone();
    conflict.tier += 1;
    let denied = source.submit_action(govern(conflict));
    source.submit_action(material());
    source.submit_action(Action::GovernProductProfile {
        operator_agent_id: BUILDER.into(),
        proposal_id: 17,
        profile: ProductProfileV1 {
            product_id: "plate".into(),
            role_tag: "metal".into(),
            maintenance_sink: vec![],
            tradable: true,
            unlock_stage: String::new(),
        },
    });
    for proposal_id in [0, 17] {
        source.submit_action(Action::GovernRecipeProfile {
            operator_agent_id: BUILDER.into(),
            proposal_id,
            profile: RecipeProfileV1 {
                recipe_id: "smelt".into(),
                substitution_rules: vec![],
                bottleneck_tags: vec![],
                stage_gate: String::new(),
                preferred_factory_tags: vec![],
            },
        });
    }
    let last = source.submit_action(build);
    compare(source, last, |world, events| {
        assert_eq!(world.state.factory_profiles[FACTORY], profile);
        assert!(world.state.material_profiles.contains_key("ore"));
        assert!(world.state.product_profiles.contains_key("plate"));
        assert!(world.state.recipe_profiles.contains_key("smelt"));
        assert!(
            events
                .iter()
                .any(|e| e.caused_by == Some(CausedBy::Action(denied))
                    && matches!(
                        e.body,
                        WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                    ))
        );
        assert!(events.iter().any(|e| matches!(
            e.body,
            WorldEventBody::Domain(DomainEvent::FactoryBuildStarted { .. })
        )));
    });
}

#[test]
fn newly_registered_route_can_toggle_and_reserve_in_one_tick() {
    use super::super::super::super::material_transit::tests::{OPERATOR, fixture, transfer};
    let mut source = fixture();
    source.state.logistics_routes.clear();
    let from = MaterialLedgerId::site("source");
    let to = MaterialLedgerId::site("target");
    let priority = crate::MaterialTransitPriority::Standard;
    let id = crate::world::logistics::logistics_route_id(&from, &to, "ore", 100, priority);
    let register = Action::RegisterLogisticsRoute {
        requester_agent_id: OPERATOR.into(),
        from_ledger: from,
        to_ledger: to.clone(),
        kind: " Ore ".into(),
        distance_km: 100,
        priority,
        capacity_units: 10,
        tariff_electricity_per_unit: 1,
    };
    source.submit_action(register.clone());
    let duplicate = source.submit_action(register);
    for available in [false, true] {
        source.submit_action(Action::SetLogisticsRouteAvailability {
            requester_agent_id: OPERATOR.into(),
            route_id: id.clone(),
            available,
        });
    }
    let last = source.submit_action(transfer(to, 100, Some(&id), false));
    compare(source, last, |world, events| {
        assert!(
            events
                .iter()
                .any(|e| e.caused_by == Some(CausedBy::Action(duplicate))
                    && matches!(
                        e.body,
                        WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                    ))
        );
        assert_eq!(world.state.logistics_routes[&id].reserved_capacity_units, 6);
    });
}

#[test]
fn validation_funds_variable_text_even_with_a_short_key() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    for size in [8, 8192] {
        let mut q = quota();
        let q_before = (
            q.nodes_remaining,
            q.read_bytes_remaining,
            q.write_bytes_remaining,
        );
        let mut allowance = work();
        allowance.bytes_remaining = 4096;
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, allowance, 1_000_000, no_stop).unwrap();
        let event = DomainEvent::ProductProfileGoverned {
            operator_agent_id: BUILDER.into(),
            proposal_id: 17,
            profile: ProductProfileV1 {
                product_id: "x".into(),
                role_tag: "t".repeat(size),
                maintenance_sink: vec![],
                tradable: true,
                unlock_stage: String::new(),
            },
        };
        let outcome = ctx.charge_tick_profile_validation(&event);
        if size == 8 {
            outcome.expect("short variable text must fit within 4096-byte validation budget");
            assert!(!ctx.is_poisoned());
            ctx.charge_work(0, 3072)
                .expect("short profile validation must leave >3 KiB of the 4 KiB work budget");
            assert!(
                ctx.charge_work(0, 1024).is_err(),
                "profile validation must debit non-zero variable text bytes from the 4 KiB budget"
            );
            assert!(ctx.is_poisoned());
        } else {
            let err = outcome.expect_err("8192-byte role_tag must exceed 4096-byte work budget");
            let rendered = format!("{err:?}");
            assert!(
                !rendered.is_empty() && ctx.is_poisoned(),
                "exhausted profile validation context must fail closed and poison context: {rendered}"
            );
        }
        assert_eq!(
            (
                q.nodes_remaining,
                q.read_bytes_remaining,
                q.write_bytes_remaining,
            ),
            q_before,
            "pure work validation must not consume page I/O quota"
        );
    }
}
pub(super) fn approve(source: &mut World) {
    source.proposals.insert(
        17,
        crate::Proposal {
            id: 17,
            author: "alice".into(),
            base_manifest_hash: "base-hash".into(),
            manifest: oasis7_world_state::manifest::Manifest::default(),
            patch: None,
            queued_at_tick: None,
            not_before_tick: None,
            activate_epoch: None,
            timelock_ticks: 4,
            status: crate::ProposalStatus::Approved {
                manifest_hash: "approved-hash".into(),
                approver: "board".into(),
            },
        },
    );
    source.next_proposal_id = 18;
}

fn material() -> Action {
    Action::GovernMaterialProfile {
        operator_agent_id: BUILDER.into(),
        proposal_id: 17,
        profile: MaterialProfileV1 {
            kind: "ore".into(),
            tier: 1,
            category: "ore".into(),
            stack_limit: 100,
            transport_loss_class: Default::default(),
            decay_bps_per_tick: 0,
            default_priority: Default::default(),
        },
    }
}

#[test]
fn material_profile_alone_normalizes_legacy_balances() {
    let (mut source, _) = funded_build();
    approve(&mut source);
    source
        .state
        .material_ledgers
        .remove(&MaterialLedgerId::world());
    source.state.materials.insert("legacy".into(), 12);
    let last = source.submit_action(material());
    compare(source, last, |world, _| {
        assert!(world.state.material_profiles.contains_key("ore"));
        assert_eq!(
            world.state.material_ledgers[&MaterialLedgerId::world()]["legacy"],
            12
        );
    });
}

#[test]
fn industrial_decisions_convert_once_and_feed_both_input_bindings() {
    let mut shell = World::new();
    shell.chain_resource_manifest.world_id = "manufacture".into();
    shell.chain_resource_manifest.chain_id = "industrial".into();
    shell.chain_resource_manifest.genesis_ref = Some("genesis".into());
    let binding = shell.world_rule_binding().unwrap();
    crate::world_rules::recipe_substitution::tests::industrial_fifo(&binding, |state, events| {
        let mut source = World::new_with_state(state);
        source.chain_resource_manifest = shell.chain_resource_manifest.clone();
        let mut replay = None;
        for event in events {
            let DomainEvent::WorldRuleCommitted {
                actor_id,
                request_id,
                command,
                ..
            } = event
            else {
                unreachable!()
            };
            if let oasis7_agent_api::world_action::WorldRuleCommandV1::RecipeSubstitution {
                command: op,
            } = &command
                && matches!(
                    op.as_ref(),
                    oasis7_agent_api::world_action::RecipeSubstitutionCommandV1::Convert { .. }
                )
            {
                replay = Some(command.clone());
            }
            source.submit_action(Action::WorldRule {
                actor_id,
                request_id,
                command,
            });
        }
        let root = source
            .state
            .world_rules
            .as_ref()
            .unwrap()
            .industrial_work
            .roots
            .values()
            .next()
            .unwrap();
        let root_ref = root.root_ref.clone();
        let start = oasis7_agent_api::world_action::IndustrialWorkCommandV1::StartRoot {
            root_ref: root.root_ref.clone(),
            expected_profile_digest: root.pinned_profile_digest.clone(),
            logistics_route_ids: vec![],
            logistics_path_ids: vec![],
        };
        let mut stale = source.clone();
        approve(&mut stale);
        let mut profile = stale.state.recipe_profiles["recipe.smelter.iron_ingot"].clone();
        profile.bottleneck_tags = vec!["changed".into()];
        stale.submit_action(Action::GovernRecipeProfile {
            operator_agent_id: "owner".into(),
            proposal_id: 17,
            profile: profile.clone(),
        });
        let invalidated = stale.submit_action(Action::WorldRule {
            actor_id: "owner".into(),
            request_id: "stale".into(),
            command: oasis7_agent_api::world_action::WorldRuleCommandV1::IndustrialWork {
                command: Box::new(start.clone()),
            },
        });
        compare(stale, invalidated, |prefix, _| {
            assert_eq!(prefix.state.recipe_profiles[&profile.recipe_id], profile);
            assert!(!prefix.state.pending_recipe_jobs.contains_key(&invalidated));
        });
        let last = source.submit_action(Action::WorldRule {
            actor_id: "owner".into(),
            request_id: "start".into(),
            command: oasis7_agent_api::world_action::WorldRuleCommandV1::IndustrialWork {
                command: Box::new(start),
            },
        });
        let mut halted = source.clone();
        let stop = Action::WorldRule {
            actor_id: "owner".into(),
            request_id: "stop".into(),
            command: oasis7_agent_api::world_action::WorldRuleCommandV1::IndustrialWork {
                command: Box::new(
                    oasis7_agent_api::world_action::IndustrialWorkCommandV1::TerminateRoot {
                        root_ref,
                    },
                ),
            },
        };
        halted.submit_action(stop.clone());
        let again = halted.submit_action(stop);
        compare(halted, again, |prefix, _| {
            assert!(!prefix.state.pending_recipe_jobs.contains_key(&last));
            assert!(prefix.state.settled_recipe_job_ids.contains(&last));
            assert_eq!(
                prefix.state.factory_production_failure_dispositions[&last].blocker_kind,
                "industrial_termination"
            );
            assert_eq!(prefix.state.factories["smelter"].production.active_jobs, 0);
            assert_eq!(prefix.state.industry_settlement_orders.len(), 1);
        });
        let mut retry = None;
        compare(source, last, |prefix, events| {
            assert!(
                prefix.state.pending_recipe_jobs[&last]
                    .industrial_root_ref
                    .is_some()
            );
            retry = Some(prefix.clone());
            let rules = prefix.state.world_rules.as_ref().unwrap();
            assert_eq!(rules.substitution.settlements.len(), 1);
            assert_eq!(rules.substitution.decisions.len(), 2);
            assert_eq!(rules.industrial_work.bindings.len(), 2);
            assert!(!events.iter().any(|e| matches!(
                e.body,
                WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
            )));
        });
        let mut restored = World::new_with_state(retry.unwrap().state);
        restored.chain_resource_manifest = shell.chain_resource_manifest.clone();
        let actor = restored.state.agents.get_mut("owner").unwrap();
        actor.state.resources.amounts.insert(
            oasis7_agent_api::world_action::ResourceKind::Electricity,
            -1,
        );
        let last = restored.submit_action(Action::WorldRule {
            actor_id: "owner".into(),
            request_id: "conversion-replay".into(),
            command: replay.unwrap(),
        });
        compare(restored, last, |world, _| {
            let r = world.state.world_rules.as_ref().unwrap();
            let settled = r.substitution.settlements.values().next().unwrap();
            let request =
                oasis7_world_state::world_rules::request_key("owner", "conversion-replay");
            assert_eq!(r.requests[&request].result_id, settled.receipt_ref.id);
            assert_eq!(
                world.state.agents["owner"]
                    .state
                    .resources
                    .get(oasis7_agent_api::world_action::ResourceKind::Electricity),
                -1
            );
        });
    });
}

#[test]
fn manufacturing_reservations_refunds_and_delivery_match_native_prefixes() {
    use crate::world_rules::tests::industrial_fixture::{
        INDUSTRIAL_OWNER_ACCT, industrial_fixture, order,
    };
    use oasis7_agent_api::world_action::WorldRuleCommandV1 as Cmd;
    use oasis7_world_state::world_rules::{AgentIndustrialPhaseV1 as Phase, request_key};
    let mut source = World::new_with_state(industrial_fixture());
    source.chain_resource_manifest.world_id = "assembly".into();
    source.chain_resource_manifest.chain_id = "native".into();
    source.chain_resource_manifest.genesis_ref = Some("genesis".into());
    source.state.time = 9;
    let binding = source.world_rule_binding().unwrap();
    let q = source
        .state
        .agent_manufacturing_quote_with_binding("owner", "assembly", 10, Some(&binding))
        .unwrap();
    let confirm = Cmd::ConfirmAgentOrder {
        factory_id: "assembly".into(),
        quoted_at: 10,
        quote_digest: q.quote_digest,
    };
    let action = |request: &str, command| Action::WorldRule {
        actor_id: "owner".into(),
        request_id: request.into(),
        command,
    };
    let id = request_key("owner", "reserve");
    let mut reserved = source.clone();
    reserved.submit_action(action("reserve", confirm.clone()));
    let repeated = reserved.submit_action(action("reserve", confirm.clone()));
    compare(reserved.clone(), repeated, |w, _| {
        assert_eq!(order(&w.state, &id).phase, Phase::Reserved);
        assert_eq!(
            w.state.main_token_balances[INDUSTRIAL_OWNER_ACCT].liquid_balance,
            into_u128(q.liquid_after_reservation)
        );
    });
    with_phase(reserved.clone(), no_stop, |phase, worker| {
        let drained = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|_| panic!("reserved FIFO"));
        assert_eq!(
            drained
                .frame
                .claim_occupancy_for_test("owner", "recipient")
                .unwrap(),
            (2, 3, true)
        );
    });
    let cancel = Cmd::CancelAgentOrder {
        order_id: id.clone(),
    };
    reserved.submit_action(action("cancel", cancel.clone()));
    reserved.submit_action(action("cancel", cancel));
    let spent = reserved.submit_action(action("spent", confirm.clone()));
    compare(reserved, spent, |w, _| {
        assert_eq!(order(&w.state, &id).phase, Phase::Cancelled);
        assert_eq!(
            w.state.main_token_balances[INDUSTRIAL_OWNER_ACCT],
            source.state.main_token_balances[INDUSTRIAL_OWNER_ACCT]
        );
        assert_eq!(w.state.material_ledgers, source.state.material_ledgers);
        assert_eq!(w.state.world_rules.as_ref().unwrap().agent_orders.len(), 1);
    });

    let seed = |world: &mut World, now, request: &str, command| {
        world.state.time = now;
        let event = DomainEvent::WorldRuleCommitted {
            action_id: 1,
            actor_id: "owner".into(),
            request_id: request.into(),
            command,
            governance_epoch: world.current_governance_epoch(),
            world_binding: Some(binding.clone()),
        };
        world.state.apply_domain_event(&event, now).unwrap();
        world.state.route_domain_event(&event);
    };
    seed(&mut source, 10, "reserve", confirm);
    let advance = Cmd::AdvanceAgentOrder {
        order_id: id.clone(),
    };
    let mut start = source.clone();
    let first = start.submit_action(action("begin", advance.clone()));
    compare(start.clone(), first, |w, _| {
        assert_eq!(order(&w.state, &id).phase, Phase::Producing)
    });
    let dispose = start.submit_action(action(
        "stop",
        Cmd::DisposeAgentOrder {
            order_id: id.clone(),
        },
    ));
    compare(start, dispose, |w, _| {
        assert_eq!(order(&w.state, &id).phase, Phase::Disposed)
    });
    for now in 11..=23 {
        seed(&mut source, now, &format!("advance-{now}"), advance.clone());
    }
    let target = order(&source.state, &id).target_agent_id.clone();
    let liveops = crate::MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL;
    source.state.main_token_treasury_balances.remove(liveops);
    source
        .state
        .material_ledgers
        .remove(&MaterialLedgerId::World);
    source.state.materials.insert("legacy".into(), 7);
    let deliver = Cmd::DeliverAgentOrder {
        order_id: id.clone(),
    };
    source.submit_action(action("deliver", deliver.clone()));
    source.submit_action(action("deliver", deliver.clone()));
    let last = source.submit_action(action("duplicate", deliver));
    compare(source, last, |w, _| {
        assert_eq!(order(&w.state, &id).phase, Phase::Delivered);
        assert!(!w.state.main_token_treasury_balances.contains_key(liveops));
        assert_eq!(
            w.state.material_ledgers[&MaterialLedgerId::World]["legacy"],
            7
        );
        assert_eq!(w.state.agent_claims[&target].claim_owner_id, "owner");
        assert_eq!(
            w.state.agent_location_authorities[&target].location_id,
            "assembly-location"
        );
        assert_eq!(w.state.agents[&target].state.resources, Default::default());
    });
}

#[test]
fn source_registration_then_two_observations_use_fifo_position_not_key_order() {
    use super::super::super::super::economic_contracts::tests::organization_tests::paired_registration;
    let (mut world, register, first, second) = paired_registration();
    world.submit_action(register);
    world.submit_action(first);
    let end = world.submit_action(second);
    compare(world, end, |w, _| {
        let receipts = &w
            .state
            .world_rules
            .as_ref()
            .unwrap()
            .organization_continuity
            .activity_receipts["seller-alliance"];
        for key in ["contract.fixture", "a-lexically-earlier-contract"] {
            assert!(receipts.contains_key(&format!("economic-contract-settlement:{key}")));
        }
    });
}

#[test]
fn contract_observations_surround_the_intervening_registration() {
    use super::super::super::super::economic_contracts::tests::organization_tests::paired_registration;
    let (mut world, register, first, second) = paired_registration();
    world.submit_action(second);
    world.submit_action(register);
    let end = world.submit_action(first);
    compare(world.clone(), end, |w, _| {
        assert_eq!(
            w.state
                .world_rules
                .as_ref()
                .unwrap()
                .organization_continuity
                .activity_receipts["seller-alliance"]
                .len(),
            2
        )
    });
    with_phase(world, no_stop, |phase, worker| {
        let drained = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|_| panic!("ordered observations"));
        let frame = &drained.frame;
        frame
            .contribute(|ctx| {
                let prior = frame.contracts.prior_observations(MAX, ctx)?;
                let view = frame.organization.contract_views(
                    &frame.base.state,
                    &frame.agents,
                    &prior,
                    MAX,
                    ctx,
                )?;
                assert_eq!(
                    view.settlement_order_for_test(),
                    ["settlement", "registration", "settlement"]
                );
                Ok(())
            })
            .unwrap();
    });
}

#[test]
fn colocated_direct_handoff_matches_hot_under_saturated_transits_and_stack_limit() {
    let (mut world, _build) = funded_build();
    let smelter = MaterialLedgerId::site("site-smelter");
    let assembler = MaterialLedgerId::site("site-assembler");
    let remote = MaterialLedgerId::site("site-remote");
    world.state.location_anchors.insert(
        "loc-remote".into(),
        crate::LocationAnchorV1 {
            location_id: "loc-remote".into(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        },
    );
    let starter_loc = world.state.agent_location_authorities[BUILDER]
        .location_id
        .clone();
    for (site_id, loc_id) in [
        ("site-smelter", starter_loc.as_str()),
        ("site-assembler", starter_loc.as_str()),
        ("site-remote", "loc-remote"),
    ] {
        world.state.factory_site_authorities.insert(
            site_id.into(),
            crate::FactorySiteAuthorityV1 {
                site_id: site_id.into(),
                location_id: loc_id.into(),
                owner_agent_id: BUILDER.into(),
                authorized_agent_ids: vec![],
                chunk_ready: true,
                active: true,
                authority_revision: 1,
                registered_at: 0,
            },
        );
    }
    world
        .upsert_material_profile(MaterialProfileV1 {
            kind: "iron_ingot".into(),
            tier: 2,
            category: "intermediate".into(),
            stack_limit: 20,
            transport_loss_class: Default::default(),
            decay_bps_per_tick: 0,
            default_priority: Default::default(),
        })
        .unwrap();
    world
        .set_ledger_material_balance(smelter.clone(), "iron_ingot", 30)
        .unwrap();
    world
        .set_ledger_material_balance(assembler.clone(), "iron_ingot", 12)
        .unwrap();

    // Saturate 2/2 pending transits first, then run colocated handoff + stack overflow + blocked 3rd transit in one tick.
    for _ in 0..2 {
        world.submit_action(Action::TransferMaterial {
            requester_agent_id: BUILDER.into(),
            from_ledger: smelter.clone(),
            to_ledger: remote.clone(),
            kind: "iron_ingot".into(),
            amount: 4,
            distance_km: 1_000,
            priority: None,
            route_id: None,
            route_ids: vec![],
            auto_reroute: false,
        });
    }
    let colocated = world.submit_action(Action::TransferMaterial {
        requester_agent_id: BUILDER.into(),
        from_ledger: smelter.clone(),
        to_ledger: assembler.clone(),
        kind: "iron_ingot".into(),
        amount: 6,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: vec![],
        auto_reroute: false,
    });
    let stack_overflow = world.submit_action(Action::TransferMaterial {
        requester_agent_id: BUILDER.into(),
        from_ledger: smelter.clone(),
        to_ledger: assembler.clone(),
        kind: "iron_ingot".into(),
        amount: 3,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: vec![],
        auto_reroute: false,
    });
    let third_transit = world.submit_action(Action::TransferMaterial {
        requester_agent_id: BUILDER.into(),
        from_ledger: smelter.clone(),
        to_ledger: remote,
        kind: "iron_ingot".into(),
        amount: 2,
        distance_km: 500,
        priority: None,
        route_id: None,
        route_ids: vec![],
        auto_reroute: false,
    });

    compare(world, third_transit, |w, events| {
        assert_eq!(w.state.pending_material_transits.len(), 2);
        assert_eq!(w.ledger_material_balance(&smelter, "iron_ingot"), 16);
        assert_eq!(w.ledger_material_balance(&assembler, "iron_ingot"), 18);
        assert!(w.state.completed_logistics_route_ids.is_empty());
        let receipt = w
            .state
            .colocated_transfer_receipt(colocated)
            .expect("colocated receipt");
        assert_eq!(receipt.handoff_mode, crate::HandoffMode::DirectColocated);
        assert_eq!(receipt.target_site_id.as_deref(), Some("site-assembler"));
        for denied_id in [stack_overflow, third_transit] {
            assert!(events.iter().any(|e| {
                e.caused_by == Some(CausedBy::Action(denied_id))
                    && matches!(
                        e.body,
                        WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                    )
            }));
        }
    });
}
