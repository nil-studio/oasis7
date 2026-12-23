use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn refine_compound_quote_previews_net_value_without_mutating_state() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_hardware_cost = 5;
    config.economy.refine_electricity_cost_per_kg = 3;
    config.economy.refine_hardware_yield_ppm = 2_000;
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-refine".to_string(),
        name: "refine-site".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-refiner".to_string(),
        location_id: "loc-refine".to_string(),
    });
    kernel.step_until_empty();

    let owner = ResourceOwner::Agent {
        agent_id: "agent-refiner".to_string(),
    };
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Electricity, 50);
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Data, 2_500);

    let journal_len_before_quote = kernel.journal().len();
    let resources_before_quote = kernel
        .model()
        .agents
        .get("agent-refiner")
        .expect("agent exists")
        .resources
        .clone();
    let quote = kernel
        .quote_refine_compound(&owner, 2_500)
        .expect("refine quote");

    assert_eq!(kernel.journal().len(), journal_len_before_quote);
    assert_eq!(
        kernel
            .model()
            .agents
            .get("agent-refiner")
            .expect("agent exists")
            .resources,
        resources_before_quote
    );
    assert_eq!(quote.owner, owner);
    assert_eq!(quote.compound_mass_g, 2_500);
    assert_eq!(quote.electricity_cost, 9);
    assert_eq!(quote.hardware_output, 5);
    assert_eq!(quote.electricity_after, 41);
    assert_eq!(quote.hardware_shortfall_before, 5);
    assert_eq!(quote.hardware_shortfall_after, 0);
    assert_eq!(
        quote.first_goal_relevance,
        "enables_factory_build_hardware_goal"
    );
    assert_eq!(quote.recommended_refine_amount, 2_500);
    assert_eq!(quote.refine_value_class, "enough_to_advance");
}

#[test]
fn refine_compound_quote_rejects_zero_output_like_execution() {
    let mut config = WorldConfig::default();
    config.economy.refine_electricity_cost_per_kg = 1;
    config.economy.refine_hardware_yield_ppm = 1_000;
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-refine".to_string(),
        name: "refine-site".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-refiner".to_string(),
        location_id: "loc-refine".to_string(),
    });
    kernel.step_until_empty();

    let owner = ResourceOwner::Agent {
        agent_id: "agent-refiner".to_string(),
    };
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Electricity, 10);
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Data, 999);

    let journal_len_before_quote = kernel.journal().len();
    let resources_before_quote = kernel
        .model()
        .agents
        .get("agent-refiner")
        .expect("agent exists")
        .resources
        .clone();
    let reason = kernel
        .quote_refine_compound(&owner, 999)
        .expect_err("zero hardware output should reject");

    assert_eq!(kernel.journal().len(), journal_len_before_quote);
    assert_eq!(
        kernel
            .model()
            .agents
            .get("agent-refiner")
            .expect("agent exists")
            .resources,
        resources_before_quote
    );
    assert_eq!(reason, RejectReason::InvalidAmount { amount: 999 });
}

#[test]
fn refine_compound_quote_marks_partial_progress_when_output_does_not_cover_goal() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_hardware_cost = 5;
    config.economy.refine_electricity_cost_per_kg = 1;
    config.economy.refine_hardware_yield_ppm = 1_000;
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-refine".to_string(),
        name: "refine-site".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-refiner".to_string(),
        location_id: "loc-refine".to_string(),
    });
    kernel.step_until_empty();

    let owner = ResourceOwner::Agent {
        agent_id: "agent-refiner".to_string(),
    };
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Electricity, 10);
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Data, 2_500);

    let quote = kernel
        .quote_refine_compound(&owner, 2_500)
        .expect("partial refine quote");

    assert_eq!(quote.hardware_output, 2);
    assert_eq!(quote.hardware_shortfall_before, 5);
    assert_eq!(quote.hardware_shortfall_after, 3);
    assert_eq!(
        quote.first_goal_relevance,
        "reduces_factory_build_hardware_shortfall"
    );
    assert_eq!(quote.recommended_refine_amount, 2_500);
    assert_eq!(quote.refine_value_class, "partial_progress");
}

#[test]
fn refine_compound_quote_uses_existing_goal_progress_for_recommendation() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_hardware_cost = 5;
    config.economy.refine_electricity_cost_per_kg = 1;
    config.economy.refine_hardware_yield_ppm = 1_000;
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-refine".to_string(),
        name: "refine-site".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-refiner".to_string(),
        location_id: "loc-refine".to_string(),
    });
    kernel.step_until_empty();

    let owner = ResourceOwner::Agent {
        agent_id: "agent-refiner".to_string(),
    };
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Electricity, 10);
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Data, 6_002);

    let quote = kernel
        .quote_refine_compound(&owner, 6_000)
        .expect("existing progress refine quote");

    assert_eq!(quote.hardware_output, 6);
    assert_eq!(quote.hardware_shortfall_before, 3);
    assert_eq!(quote.hardware_shortfall_after, 0);
    assert_eq!(quote.recommended_refine_amount, 3_000);
    assert_eq!(quote.refine_value_class, "enough_to_advance");
}

#[test]
fn refine_compound_quote_marks_poor_tradeoff_when_goal_already_met() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_hardware_cost = 5;
    config.economy.refine_electricity_cost_per_kg = 1;
    config.economy.refine_hardware_yield_ppm = 1_000;
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-refine".to_string(),
        name: "refine-site".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-refiner".to_string(),
        location_id: "loc-refine".to_string(),
    });
    kernel.step_until_empty();

    let owner = ResourceOwner::Agent {
        agent_id: "agent-refiner".to_string(),
    };
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Electricity, 10);
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Data, 6_005);

    let quote = kernel
        .quote_refine_compound(&owner, 1_000)
        .expect("poor tradeoff refine quote");

    assert_eq!(quote.hardware_output, 1);
    assert_eq!(quote.hardware_shortfall_before, 0);
    assert_eq!(quote.hardware_shortfall_after, 0);
    assert_eq!(
        quote.first_goal_relevance,
        "does_not_reduce_factory_build_hardware_shortfall"
    );
    assert_eq!(quote.recommended_refine_amount, 0);
    assert_eq!(quote.refine_value_class, "poor_power_tradeoff");
}

#[test]
fn schedule_recipe_rejects_incompatible_factory_kind() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_electricity_cost = 0;
    config.economy.factory_build_hardware_cost = 0;
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-factory".to_string(),
        name: "factory-site".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-builder".to_string(),
        location_id: "loc-factory".to_string(),
    });
    kernel.step_until_empty();

    kernel.submit_action(Action::BuildFactory {
        owner: ResourceOwner::Agent {
            agent_id: "agent-builder".to_string(),
        },
        location_id: "loc-factory".to_string(),
        factory_id: "factory.power.alpha".to_string(),
        factory_kind: "factory.power.radiation.mk1".to_string(),
    });
    kernel.step().expect("build power factory");

    kernel.submit_action(Action::ScheduleRecipe {
        owner: ResourceOwner::Agent {
            agent_id: "agent-builder".to_string(),
        },
        factory_id: "factory.power.alpha".to_string(),
        recipe_id: "recipe.assembler.control_chip".to_string(),
        batches: 1,
    });
    let event = kernel.step().expect("schedule incompatible recipe");
    match event.kind {
        WorldEventKind::ActionRejected { reason } => match reason {
            RejectReason::RuleDenied { notes } => {
                assert_eq!(notes.len(), 1);
                assert!(
                    notes[0].contains("requires factory kind factory.assembler.mk1"),
                    "unexpected note: {}",
                    notes[0]
                );
                assert!(
                    notes[0].contains("factory.power.radiation.mk1"),
                    "unexpected note: {}",
                    notes[0]
                );
            }
            other => panic!("unexpected reject reason: {other:?}"),
        },
        other => panic!("unexpected event: {other:?}"),
    }
}

fn collect_basic_action_sequence(kernel: &mut WorldKernel) -> Vec<WorldEventKind> {
    let mut kinds = Vec::new();

    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-seq".to_string(),
        name: "seq".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kinds.push(kernel.step().expect("register location").kind);

    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-seq".to_string(),
        location_id: "loc-seq".to_string(),
    });
    kinds.push(kernel.step().expect("register agent").kind);

    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-seq".to_string(),
        location_id: "loc-seq".to_string(),
    });
    kinds.push(kernel.step().expect("reject duplicate agent").kind);

    kinds
}

#[test]
fn kernel_rule_hooks_default_path_keeps_action_behavior() {
    let mut baseline = WorldKernel::new();
    let baseline_kinds = collect_basic_action_sequence(&mut baseline);

    let mut with_noop_hooks = WorldKernel::new();
    with_noop_hooks
        .add_pre_action_rule_hook(|action_id, _, _| KernelRuleDecision::allow(action_id));
    with_noop_hooks.add_post_action_rule_hook(|_, _, _| {});
    let hook_kinds = collect_basic_action_sequence(&mut with_noop_hooks);

    assert_eq!(baseline_kinds, hook_kinds);
}

#[test]
fn kernel_rule_hooks_run_in_registration_order() {
    let mut kernel = WorldKernel::new();
    let trace = Arc::new(Mutex::new(Vec::new()));

    let trace_pre_1 = Arc::clone(&trace);
    kernel.add_pre_action_rule_hook(move |action_id, _, _| {
        trace_pre_1.lock().expect("lock trace").push("pre-1");
        KernelRuleDecision::allow(action_id)
    });

    let trace_pre_2 = Arc::clone(&trace);
    kernel.add_pre_action_rule_hook(move |action_id, _, _| {
        trace_pre_2.lock().expect("lock trace").push("pre-2");
        KernelRuleDecision::allow(action_id)
    });

    let trace_post_1 = Arc::clone(&trace);
    kernel.add_post_action_rule_hook(move |_, _, _| {
        trace_post_1.lock().expect("lock trace").push("post-1");
    });

    let trace_post_2 = Arc::clone(&trace);
    kernel.add_post_action_rule_hook(move |_, _, _| {
        trace_post_2.lock().expect("lock trace").push("post-2");
    });

    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-hook-order".to_string(),
        name: "hook-order".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.step().expect("step with hooks");

    let trace = trace.lock().expect("lock trace");
    assert_eq!(*trace, vec!["pre-1", "pre-2", "post-1", "post-2"]);
}

#[test]
fn kernel_post_action_hook_receives_emitted_event() {
    let mut kernel = WorldKernel::new();
    let captured = Arc::new(Mutex::new(None::<(ActionId, Action, WorldEvent)>));
    let captured_hook = Arc::clone(&captured);

    kernel.add_post_action_rule_hook(move |action_id, action, event| {
        *captured_hook.lock().expect("lock captured") =
            Some((action_id, action.clone(), event.clone()));
    });

    let action = Action::RegisterLocation {
        location_id: "loc-hook-post".to_string(),
        name: "hook-post".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    };
    let submitted_action_id = kernel.submit_action(action.clone());
    let emitted_event = kernel.step().expect("step with post hook");

    let (hook_action_id, hook_action, hook_event) = captured
        .lock()
        .expect("lock captured")
        .take()
        .expect("captured event");
    assert_eq!(hook_action_id, submitted_action_id);
    assert_eq!(hook_action, action);
    assert_eq!(hook_event, emitted_event);

    let duplicate_id = kernel.submit_action(action.clone());
    assert_eq!(kernel.step_and_check_rejection(), Some(true));
    let (id, original, rejected) = captured
        .lock()
        .expect("lock captured")
        .take()
        .expect("captured rejection");
    assert_eq!(id, duplicate_id);
    assert_eq!(original, action);
    assert_eq!(kernel.journal().last(), Some(&rejected));
}

#[test]
fn kernel_classify_owner_handoff_mode_distinguishes_colocated_and_cross_location() {
    let mut kernel = WorldKernel::new();
    for (location_id, x) in [("loc-alpha", 0), ("loc-beta", 500_000)] {
        kernel.submit_action(Action::RegisterLocation {
            location_id: location_id.to_string(),
            name: location_id.to_string(),
            pos: pos(x, 0),
            profile: LocationProfile::default(),
        });
    }
    for (agent_id, location_id) in [
        ("agent-a1", "loc-alpha"),
        ("agent-a2", "loc-alpha"),
        ("agent-b1", "loc-beta"),
    ] {
        kernel.submit_action(Action::RegisterAgent {
            agent_id: agent_id.to_string(),
            location_id: location_id.to_string(),
        });
    }
    kernel.step_until_empty();

    let a1 = ResourceOwner::Agent {
        agent_id: "agent-a1".to_string(),
    };
    let a2 = ResourceOwner::Agent {
        agent_id: "agent-a2".to_string(),
    };
    let b1 = ResourceOwner::Agent {
        agent_id: "agent-b1".to_string(),
    };
    let loc_alpha = ResourceOwner::Location {
        location_id: "loc-alpha".to_string(),
    };
    let loc_beta = ResourceOwner::Location {
        location_id: "loc-beta".to_string(),
    };

    assert_eq!(
        kernel.classify_owner_handoff_mode(&a1, &a2),
        Ok(crate::HandoffMode::DirectColocated)
    );
    assert_eq!(
        kernel.classify_owner_handoff_mode(&a1, &loc_alpha),
        Ok(crate::HandoffMode::DirectColocated)
    );
    assert_eq!(
        kernel.classify_owner_handoff_mode(&a1, &b1),
        Ok(crate::HandoffMode::TransitLogistics)
    );
    assert_eq!(
        kernel.classify_owner_handoff_mode(&loc_alpha, &loc_beta),
        Ok(crate::HandoffMode::TransitLogistics)
    );
    assert!(matches!(
        kernel.classify_owner_handoff_mode(&loc_alpha, &loc_alpha),
        Err(RejectReason::LocationTransferNotAllowed { .. })
    ));
}

#[test]
fn kernel_location_fragment_material_yield_and_radiation_decay_table_differentiates_five_kinds() {
    use MaterialKind::{Carbon, Composite, Ice, Metal, Silicate};
    let mut k = WorldKernel::new();
    for (i, (id, material)) in [
        ("f-sil", Silicate),
        ("f-met", Metal),
        ("f-ice", Ice),
        ("f-car", Carbon),
        ("f-cmp", Composite),
    ]
    .into_iter()
    .enumerate()
    {
        let profile = LocationProfile {
            material,
            radius_cm: 250,
            radiation_emission_per_tick: 0,
        };
        k.submit_action(Action::RegisterLocation {
            location_id: id.into(),
            name: id.into(),
            pos: pos(i as i64 * 100_000, 0),
            profile,
        });
    }
    k.step_until_empty();
    let [sil, met, ice, car, cmp] = ["f-sil", "f-met", "f-ice", "f-car", "f-cmp"]
        .map(|id| k.location_fragment_industrial_profile(id).unwrap());
    assert!(sil.ambient_decay_multiplier_m == 1 && met.ambient_decay_multiplier_m > 1);
    assert!(met.ore_yield_bps_by_kind["iron_ore"] > sil.ore_yield_bps_by_kind["iron_ore"]);
    assert!(met.ore_yield_bps_by_kind["copper_ore"] > sil.ore_yield_bps_by_kind["copper_ore"]);
    assert!(car.ore_yield_bps_by_kind["carbon_fuel"] > ice.ore_yield_bps_by_kind["carbon_fuel"]);
    assert!(ice.ore_yield_bps_by_kind["carbon_fuel"] > met.ore_yield_bps_by_kind["carbon_fuel"]);
    let rp = "resin_precursor";
    assert!(cmp.ore_yield_bps_by_kind[rp] > sil.ore_yield_bps_by_kind[rp]);
    let (ds, dm) = (
        k.location_periodic_ambient_decay_ppm("f-sil"),
        k.location_periodic_ambient_decay_ppm("f-met"),
    );
    assert_eq!((ds, dm), (Some(1_000), Some(3_000)));
    assert!(
        crate::scale_miner_output_for_material(Metal, "iron_ore", 10)
            > crate::scale_miner_output_for_material(Silicate, "iron_ore", 10)
    );
}
