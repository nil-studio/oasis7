use super::*;

#[test]
fn ordinary_starter_zero_injection_flywheel_closes_silicate_construction_assembler_and_hardware_part()
 {
    use oasis7_agent_api::phase3_midgame_economy::RECIPE_ASSEMBLER_HARDWARE_PART as R_HW;
    use oasis7_agent_api::world_quote::{
        RECIPE_MINER_EXTRACT_COPPER_ORE as R_CU, RECIPE_MINER_EXTRACT_IRON_ORE as R_FE,
        RECIPE_MINER_EXTRACT_SILICATE_ORE as R_SI, RECIPE_SMELTER_HEAT_COIL as R_COIL,
        RECIPE_SMELTER_RECLAIM_SLAG as R_SLAG, RECIPE_SMELTER_REFRACTORY_BRICK as R_BRICK,
        RECIPE_SMELTER_STRUCTURAL_FRAME as R_FRAME,
    };
    use oasis7_runtime::{
        AgentLocationAuthorityV1, ChainResourceDerivationContext, IndustryStage, ProductProfileV1,
    };
    use oasis7_world_state::MaterialStack;
    use oasis7_world_state::state::industry_transition::batch_durability::build_world_paced_builtin_recipe_plan as paced_plan;

    let mut world = World::new();
    let pool = initialize(&mut world).unwrap();
    let (height, hash) = (world.state().time, world.current_manifest_hash().unwrap());
    let snap = world.snapshot_with_chain_resource_context(
        ChainResourceDerivationContext {
            world_id: "world-supply-chain-e2e",
            chain_id: "world-supply-chain-e2e",
            genesis_ref: Some("blake3:11829"),
            created_at_height: height,
            manifest_height: height,
            commit_block_hash: None,
            tick: height,
        },
        hash,
        "supply-chain-e2e-v1",
    );
    world = World::from_snapshot(snap, world.journal().clone()).unwrap();
    let mut published = world.clone();
    publish(&mut published, &pool).unwrap();

    for (pid, maintenance_sink) in [
        ("alloy_plate", Vec::new()),
        ("control_chip", vec![MaterialStack::new("hardware_part", 1)]),
    ] {
        world
            .upsert_product_profile(ProductProfileV1 {
                product_id: pid.into(),
                role_tag: "scale".into(),
                maintenance_sink,
                tradable: true,
                unlock_stage: "scale_out".into(),
            })
            .unwrap();
    }
    let (b, s, sm, am) = ("bootstrap", "scale_out", "smelter", "assembler");
    for (rid, tags, stage, ftag) in [
        ("recipe.smelter.copper_wire", &["copper_ore"][..], b, sm),
        (
            "recipe.smelter.polymer_resin",
            &["carbon_fuel", "silicate_ore"][..],
            b,
            sm,
        ),
        (
            "recipe.smelter.alloy_plate",
            &["iron_ingot", "copper_wire"][..],
            s,
            sm,
        ),
        ("recipe.assembler.gear", &["iron_ingot"][..], b, am),
        ("recipe.assembler.control_chip", &["copper_wire"][..], s, am),
    ] {
        world
            .upsert_recipe_profile(oasis7_runtime::RecipeProfileV1 {
                substitution_rules: Vec::new(),
                recipe_id: rid.into(),
                bottleneck_tags: tags.iter().map(|t| (*t).to_string()).collect(),
                stage_gate: stage.into(),
                preferred_factory_tags: vec![ftag.to_string()],
            })
            .unwrap();
    }

    let actor = "pioneer-3";
    world.submit_action(Action::RegisterAgent {
        agent_id: actor.into(),
        pos: GeoPos::new(0, 0, 0),
    });
    world.step().unwrap();

    let ov = published
        .ordinary_starter_status(None)
        .offers
        .into_values()
        .next()
        .unwrap();
    let (slot_idx, site_id) = (3usize, "ordinary-starter-site-3".to_string());
    let (smelter_id, rad_id, miner_id, assembler_id) = (
        parcel_facility_id("smelter", slot_idx),
        parcel_facility_id("rad-power", slot_idx),
        parcel_facility_id("miner", slot_idx),
        parcel_facility_id("assembler", slot_idx),
    );
    let (site_l, agent_l, sup_l) = (
        MaterialLedgerId::site(&site_id),
        MaterialLedgerId::agent(actor),
        MaterialLedgerId::agent(SUPPLIER_ID),
    );
    assert_eq!(world.ledger_material_balance(&site_l, SV), 220);

    for (kind, amount) in &ov.offer.materials {
        let sup_bal = world.ledger_material_balance(&sup_l, kind);
        world
            .set_ledger_material_balance(sup_l.clone(), kind, sup_bal - *amount)
            .unwrap();
        world
            .set_ledger_material_balance(agent_l.clone(), kind, *amount)
            .unwrap();
    }
    let slot_pwr = ov.offer.recipe_electricity
        + ov.offer.slots["ordinary-starter-slot-3"].construction_electricity;
    let rem_pwr = pool.supplier_electricity - slot_pwr;
    world
        .set_agent_resource_balance(SUPPLIER_ID, ResourceKind::Electricity, rem_pwr)
        .unwrap();
    world
        .set_agent_resource_balance(actor, ResourceKind::Electricity, slot_pwr)
        .unwrap();
    let now = world.state().time;
    world
        .set_agent_location_authority(AgentLocationAuthorityV1 {
            agent_id: actor.into(),
            location_id: LOCATION_ID.into(),
            active: true,
            authority_revision: 1,
            effective_at: now,
        })
        .unwrap();
    world
        .set_factory_site_authority(FactorySiteAuthorityV1 {
            site_id: site_id.clone(),
            location_id: LOCATION_ID.into(),
            owner_agent_id: actor.into(),
            authorized_agent_ids: vec![actor.into()],
            chunk_ready: true,
            active: true,
            authority_revision: 2,
            registered_at: now,
        })
        .unwrap();

    let step_ok = |w: &mut World| {
        let start = w.journal().events.len();
        w.step().unwrap();
        for ev in &w.journal().events[start..] {
            assert!(
                !matches!(
                    &ev.body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                ),
                "unexpected ActionRejected: {ev:?}"
            );
        }
    };
    step_ok(&mut world);

    let ensure_pwr = |w: &mut World, need: i64| {
        while w
            .agent_resource_balance(actor, ResourceKind::Electricity)
            .unwrap()
            < need
        {
            step_ok(w);
        }
    };
    let build_f = |w: &mut World, kind: &str, fid: &str, pwr: i64| {
        ensure_pwr(w, pwr);
        w.submit_action(Action::BuildFactory {
            builder_agent_id: actor.into(),
            site_id: site_id.clone(),
            spec: builtin_or_progression_factory_spec(kind, fid).unwrap(),
        });
        while !w.state().factories.contains_key(fid) {
            step_ok(w);
        }
    };
    let xfer = |w: &mut World, from: &MaterialLedgerId, to: &MaterialLedgerId, k: &str, q: i64| {
        w.submit_action(Action::TransferMaterial {
            requester_agent_id: actor.into(),
            from_ledger: from.clone(),
            to_ledger: to.clone(),
            kind: k.into(),
            amount: q,
            distance_km: 0,
            priority: None,
            route_id: None,
            route_ids: vec![],
            auto_reroute: false,
        });
        step_ok(w);
    };
    let sched = |w: &mut World, fid: &str, rid: &str, batches: u32| {
        let plan = paced_plan(w.state(), fid, rid, batches).unwrap();
        ensure_pwr(w, plan.power_required);
        w.submit_action(Action::ScheduleRecipe {
            requester_agent_id: actor.into(),
            factory_id: fid.into(),
            recipe_id: rid.into(),
            plan,
            logistics_route_ids: vec![],
            logistics_path_ids: vec![],
        });
        step_ok(w);
        while w
            .state()
            .pending_recipe_jobs
            .values()
            .any(|j| j.factory_id == fid)
        {
            step_ok(w);
        }
    };

    build_f(&mut world, SMELTER_KIND, &smelter_id, 10);
    xfer(&mut world, &agent_l, &site_l, "iron_ore", 20);
    xfer(&mut world, &agent_l, &site_l, "carbon_fuel", 5);
    sched(&mut world, &smelter_id, "recipe.smelter.iron_ingot", 1);
    sched(&mut world, &smelter_id, "recipe.smelter.iron_ingot", 4);
    assert_eq!(world.ledger_material_balance(&site_l, "iron_ingot"), 15);
    assert_eq!(world.ledger_material_balance(&site_l, "slag"), 5);

    xfer(&mut world, &site_l, &agent_l, "iron_ingot", 14);
    build_f(&mut world, RAD_KIND, &rad_id, 0);
    build_f(&mut world, MINER_KIND, &miner_id, 4);

    let r_cf = "recipe.miner.extract_carbon_fuel";
    for (rid, batches) in [
        (R_SI, 4),
        (R_CU, 8),
        (R_FE, 10),
        (r_cf, 3),
        (r_cf, 3),
        (r_cf, 3),
    ] {
        sched(&mut world, &miner_id, rid, batches);
    }
    assert_eq!(world.ledger_material_balance(&site_l, SV), 216);
    assert!(world.ledger_material_balance(&site_l, "silicate_ore") >= 8);
    assert!(world.state().industry_progress.stage >= IndustryStage::ScaleOut);

    for (rid, batches) in [
        ("recipe.smelter.iron_ingot", 6),
        ("recipe.smelter.iron_ingot", 5),
        ("recipe.smelter.copper_wire", 6),
        (R_FRAME, 4),
        (R_BRICK, 2),
        (R_COIL, 1),
        (R_SLAG, 1),
        ("recipe.smelter.polymer_resin", 2),
    ] {
        sched(&mut world, &smelter_id, rid, batches);
    }
    assert_eq!(
        world.ledger_material_balance(&site_l, "structural_frame"),
        8
    );
    assert_eq!(
        world.ledger_material_balance(&site_l, "refractory_brick"),
        4
    );
    assert_eq!(world.ledger_material_balance(&site_l, "heat_coil"), 2);

    for (k, q) in [
        ("structural_frame", 8),
        ("iron_ingot", 10),
        ("copper_wire", 8),
    ] {
        xfer(&mut world, &site_l, &agent_l, k, q);
    }
    build_f(&mut world, ASSEMBLER_KIND, &assembler_id, 10);
    assert!(world.state().factories.contains_key(&assembler_id));

    sched(&mut world, &assembler_id, "recipe.assembler.gear", 3);
    sched(&mut world, &smelter_id, "recipe.smelter.alloy_plate", 1);
    sched(&mut world, &assembler_id, R_HW, 1);
    assert_eq!(world.ledger_material_balance(&site_l, "hardware_part"), 2);

    sched(
        &mut world,
        &assembler_id,
        "recipe.assembler.control_chip",
        1,
    );
    assert_eq!(world.ledger_material_balance(&site_l, "control_chip"), 1);
    assert_eq!(world.ledger_material_balance(&site_l, "hardware_part"), 1);
    World::from_snapshot(world.snapshot(), world.journal().clone()).unwrap();
}
