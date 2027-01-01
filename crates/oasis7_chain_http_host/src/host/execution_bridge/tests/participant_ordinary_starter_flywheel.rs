//! Homestead survival flywheel continuation on the live HTTP + NodeRuntime session.
use super::*;
use oasis7_agent_api::RecipeExecutionPlan;
use oasis7_agent_api::spatial_beacon::FragmentMaterialKind::Metal;
use oasis7_agent_api::world_action::{OrdinaryStarterSlotV1, ResourceKind::Electricity};
use oasis7_agent_api::world_geometry::ChunkCoord;
use oasis7_agent_api::world_quote::{
    FACTORY_KIND_MINER_MK1 as MINER_KIND, FACTORY_KIND_RADIATION_POWER_MK1 as RAD_KIND,
    MATERIAL_FRAGMENT_IRON_VEIN as IRON_VEIN, MATERIAL_FRAGMENT_SILICATE_VEIN as SILICATE_VEIN,
    RECIPE_MINER_EXTRACT_IRON_ORE as MINE_IRON, RECIPE_MINER_EXTRACT_SILICATE_ORE as MINE_SILICATE,
    RECIPE_SMELTER_REFRACTORY_BRICK as SMELT_BRICK, builtin_or_progression_factory_spec as f_spec,
};
use oasis7_runtime::World;
use oasis7_world_service::ordinary_starter::{LOCATION_ID, parcel_facility_id as pf};
use oasis7_world_state::state::industry_transition::batch_durability::build_world_paced_builtin_recipe_plan as paced_plan;

fn wait_until(stage: &'static str, secs: u64, ready: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(secs);
    while !ready() {
        assert!(
            Instant::now() < until,
            "starter flywheel wait timed out: stage={stage}, budget_secs={secs}"
        );
        std::thread::sleep(Duration::from_millis(250));
    }
}

struct Ops<'a, 'b> {
    e: &'a Execution<'b>,
    a: &'a str,
    s: &'a str,
    o: &'a mut Vec<SubmitIntentRequest<WorldServicePayloadV1>>,
}

impl Ops<'_, '_> {
    fn push(&mut self, tag: &str, act: Action) {
        self.o
            .push(self.e.action(&format!("{tag}-op"), move |_, _| act.clone()));
    }

    fn revoke_spent_grant(&mut self, op_id: &str, grant_id: &str, factory_id: &str) {
        let original = native_delegation::signed(
            self.e.identity,
            self.e.owner,
            self.e.fence,
            op_id,
            GameNativeDelegationOperationV1::Revoke {
                grant_id: grant_id.into(),
                expected_revision: DecimalU64(1),
            },
        );
        let receipt = settle(self.e.owner_client, &original);
        let authorization = &receipt["authorization"];
        let grant = &authorization["grant"];
        assert_eq!(grant["grant_id"], grant_id);
        assert_eq!(grant["object_id"], factory_id);
        assert_eq!(grant["revision"], 2);
        assert_eq!(grant["revoked"], true);
        assert_eq!(authorization["spent_units"], grant["limit_units"]);
        assert_eq!(authorization["remaining_units"], 0);
        assert_eq!(settle(self.e.owner_client, &original), receipt);
        self.o.push(original);
    }

    fn build(&mut self, tag: &str, kind: &str, fid: &str, limit: u64) {
        self.e.grant(tag, fid, "BuildFactory", limit);
        let spec = f_spec(kind, fid).unwrap();
        let act = Action::BuildFactory {
            builder_agent_id: self.a.into(),
            site_id: self.s.into(),
            spec,
        };
        self.push(tag, act);
    }

    fn recipe(&mut self, tag: &str, fid: &str, rid: &str, plan: RecipeExecutionPlan) {
        self.e
            .grant(tag, fid, "ScheduleRecipe", plan.power_required as u64);
        let act = Action::ScheduleRecipe {
            requester_agent_id: self.a.into(),
            factory_id: fid.into(),
            recipe_id: rid.into(),
            plan,
            logistics_route_ids: vec![],
            logistics_path_ids: vec![],
        };
        self.push(tag, act);
    }
}

pub(super) fn run(
    exec: &Execution<'_>,
    actor: &str,
    sel: &OrdinaryStarterSlotV1,
    out: &mut Vec<SubmitIntentRequest<WorldServicePayloadV1>>,
) {
    let idx: usize = sel.slot_id.rsplit('-').next().unwrap().parse().unwrap();
    let records_dir = exec.root.join("records");
    let cached: RefCell<Option<(u64, World)>> = RefCell::new(None);
    let observe = |check: &dyn Fn(&World) -> bool| -> bool {
        let latest = checkpoint::list_execution_bridge_record_heights(&records_dir)
            .ok()
            .and_then(|heights| heights.last().copied());
        if let Some(height) = latest
            && let Some((cached_height, world)) = cached.borrow().as_ref()
            && *cached_height == height
        {
            return check(world);
        }
        let pinned = pin(exec.root, exec.identity);
        let ok = check(&pinned.world);
        *cached.borrow_mut() = Some((pinned.commit.position, pinned.world));
        ok
    };
    let w = || {
        let pinned = pin(exec.root, exec.identity);
        *cached.borrow_mut() = Some((pinned.commit.position, pinned.world.clone()));
        pinned.world
    };
    let cur = w();
    let env = &cur
        .state()
        .spatial_beacon_registry()
        .unwrap()
        .site_environments[&sel.site_id];
    assert_eq!(env.location_id, LOCATION_ID);
    assert_eq!(env.material, Metal);
    assert_eq!(env.chunk_coord, ChunkCoord { x: 1, y: 1, z: 0 });
    let (sl, al) = (
        MaterialLedgerId::site(&sel.site_id),
        MaterialLedgerId::agent(actor),
    );
    assert_eq!(cur.ledger_material_balance(&sl, IRON_VEIN), 240);
    assert_eq!(cur.ledger_material_balance(&sl, SILICATE_VEIN), 20);
    for role in ["rad-power", "miner", "thermal-power", "assembler"] {
        assert!(cur.state().factory_profiles.contains_key(&pf(role, idx)));
    }

    let mut ops = Ops {
        e: exec,
        a: actor,
        s: &sel.site_id,
        o: out,
    };
    ops.revoke_spent_grant(
        "ordinary-first-recipe-revoke",
        "ordinary-recipe-grant",
        &sel.factory_id,
    );
    let smelt = paced_plan(w().state(), &sel.factory_id, ORDINARY_STARTER_RECIPE_ID, 4).unwrap();
    let r_smelt = ORDINARY_STARTER_RECIPE_ID;
    ops.recipe("fw-smelt", &sel.factory_id, r_smelt, smelt);
    wait_until("smelt_output", 120, || {
        observe(&|world| world.ledger_material_balance(&sl, "iron_ingot") >= 15)
    });
    let pwr = |world: &World| world.agent_resource_balance(actor, Electricity).unwrap();
    assert_eq!(pwr(&w()), 0);

    let xt = format!("{sl}->{al}:iron_ingot");
    ops.e.grant("fw-xfer", &xt, "TransferMaterial", 1);
    let xfer = Action::TransferMaterial {
        requester_agent_id: actor.into(),
        from_ledger: sl.clone(),
        to_ledger: al.clone(),
        kind: "iron_ingot".into(),
        amount: 15,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: vec![],
        auto_reroute: false,
    };
    ops.push("fw-xfer", xfer);
    let collected = w();
    assert_eq!(collected.ledger_material_balance(&sl, "iron_ingot"), 0);
    assert_eq!(collected.ledger_material_balance(&al, "iron_ingot"), 15);
    assert_eq!(pwr(&collected), 0);
    let (rad, min) = (pf("rad-power", idx), pf("miner", idx));
    ops.build("fw-rad", RAD_KIND, &rad, 1);
    wait_until("power_replenished", 120, || {
        observe(&|world| pwr(world) >= 12)
    });

    ops.build("fw-miner", MINER_KIND, &min, 4);
    wait_until("mine_factory_present", 120, || {
        observe(&|world| world.state().factories.contains_key(&min))
    });
    let built = w();
    assert_eq!(built.ledger_material_balance(&al, "iron_ingot"), 1);
    let loop_proj = built.state().owner_energy_loop_projection(actor);
    assert!(loop_proj.positive_net_self_sustaining);

    let mp = paced_plan(built.state(), &min, MINE_IRON, 1).unwrap();
    ops.recipe("fw-mine", &min, MINE_IRON, mp);
    wait_until("mine_output", 120, || {
        observe(&|world| world.ledger_material_balance(&sl, "iron_ore") > 0)
    });
    let mined = w();
    assert_eq!(mined.ledger_material_balance(&sl, IRON_VEIN), 236);
    assert_eq!(mined.ledger_material_balance(&sl, "iron_ore"), 12);

    // Zero-manual-injection baseline silicate extraction -> refractory_brick closure (#11829):
    wait_until("silicate_power_ready", 120, || {
        observe(&|world| pwr(world) >= 8)
    });
    ops.revoke_spent_grant("fw-mine-revoke", "fw-mine", &min);
    let sp = paced_plan(w().state(), &min, MINE_SILICATE, 2).unwrap();
    ops.recipe("fw-mine-silicate", &min, MINE_SILICATE, sp);
    wait_until("silicate_output", 120, || {
        observe(&|world| world.ledger_material_balance(&sl, "silicate_ore") >= 2)
    });
    let sil_mined = w();
    assert_eq!(sil_mined.ledger_material_balance(&sl, SILICATE_VEIN), 18);
    assert_eq!(sil_mined.ledger_material_balance(&sl, "silicate_ore"), 2);
    assert_eq!(sil_mined.ledger_material_balance(&sl, "slag"), 5);

    wait_until("brick_power_ready", 120, || {
        observe(&|world| pwr(world) >= 6)
    });
    ops.revoke_spent_grant("fw-smelt-revoke", "fw-smelt", &sel.factory_id);
    let bp = paced_plan(w().state(), &sel.factory_id, SMELT_BRICK, 1).unwrap();
    ops.recipe("fw-smelt-brick", &sel.factory_id, SMELT_BRICK, bp);
    wait_until("brick_output", 120, || {
        observe(&|world| world.ledger_material_balance(&sl, "refractory_brick") >= 2)
    });
    let closed = w();
    assert_eq!(closed.ledger_material_balance(&sl, "refractory_brick"), 2);
    assert_eq!(closed.ledger_material_balance(&sl, "silicate_ore"), 0);
    assert_eq!(closed.ledger_material_balance(&sl, "slag"), 3);
}
