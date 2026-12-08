use super::*;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use std::cell::Cell;

const NOW: WorldTime = 20;
const JOB: ActionId = 50;
const OWNER: &str = "owner";
const FACTORY: &str = "factory";
const MAX: usize = 1 << 20;

fn state() -> WorldState {
    let mut state = WorldState::default();
    let mut agent = AgentCell::new(AgentState::new(OWNER, GeoPos::new(0, 0, 0)), 3);
    agent
        .state
        .resources
        .set(ResourceKind::Electricity, 4)
        .unwrap();
    state.agents.insert(OWNER.into(), agent);
    let input = MaterialLedgerId::site("in");
    state.factories.insert(
        FACTORY.into(),
        FactoryState {
            factory_id: FACTORY.into(),
            site_id: "site".into(),
            builder_agent_id: OWNER.into(),
            spec: FactoryModuleSpec {
                factory_id: FACTORY.into(),
                display_name: "Recipe fixture".into(),
                tier: 1,
                tags: Vec::new(),
                build_cost: Vec::new(),
                build_time_ticks: 2,
                base_power_draw: 1,
                recipe_slots: 2,
                throughput_bps: 10_000,
                maintenance_per_tick: 0,
            },
            input_ledger: input.clone(),
            output_ledger: MaterialLedgerId::site("out"),
            durability_ppm: 1_000_000,
            production: FactoryProductionState::default(),
            site_authority_revision: None,
            site_location_id: None,
            location_anchor_revision: None,
            construction_power_profile_key: None,
            construction_power_profile_revision: None,
            built_at: 1,
        },
    );
    state.industry_progress.stage = IndustryStage::ScaleOut;
    state.materials.insert("legacy".into(), 5);
    state.material_ledgers.insert(
        input.clone(),
        BTreeMap::from([("Raw Ore".into(), 9), ("water".into(), 2)]),
    );
    for (id, route, available) in [("a", "route-a", 2), ("b", "route-b", 8)] {
        state.completed_logistics_paths.insert(
            id.into(),
            LogisticsPathAuthorityV1 {
                path_id: id.into(),
                route_ids: vec![route.into()],
                from_ledger: MaterialLedgerId::World,
                to_ledger: input.clone(),
                kind: "  raw ORE ".into(),
                settled_amount: available,
                remaining_recipe_amount: available,
            },
        );
    }
    state
}

fn origin() -> CommittedRecipeOrigin {
    use crate::events::GameplaySubmissionOrigin;
    CommittedRecipeOrigin {
        submission: GameplaySubmissionOrigin {
            verified_player_id: "player".into(),
            public_key: "1".repeat(64),
            auth_nonce: 1,
            hosted_registration_nonce: Some("browser".into()),
            requester_agent_id: OWNER.into(),
            factory_id: FACTORY.into(),
            recipe_id: "refine".into(),
        },
        consensus_action_id: 4,
        consensus_submitter_player_id: "player".into(),
        action_payload_hash: "2".repeat(64),
        committed_height: 5,
        action_root: "3".repeat(64),
    }
}

fn event() -> DomainEvent {
    DomainEvent::RecipeStarted {
        emergency_power_obligation: None,
        committed_recipe_origin: Some(origin()),
        job_id: JOB,
        requester_agent_id: OWNER.into(),
        factory_id: FACTORY.into(),
        recipe_id: "refine".into(),
        accepted_batches: 2,
        consume: vec![
            MaterialStack::new("Raw Ore", 2),
            MaterialStack::new("water", 2),
            MaterialStack::new("Raw Ore", 3),
        ],
        produce: vec![MaterialStack::new("plate", 2)],
        byproducts: vec![MaterialStack::new("slag", 1)],
        power_required: 4,
        power_owner_agent_id: Some(OWNER.into()),
        duration_ticks: 4,
        consume_ledger: MaterialLedgerId::site("in"),
        output_ledger: MaterialLedgerId::site("out"),
        bottleneck_tags: vec!["ore".into()],
        market_quotes: vec![MaterialMarketQuote {
            kind: "Raw Ore".into(),
            requested_amount: 5,
            local_available_amount: 9,
            world_available_amount: 0,
            local_deficit_amount: 0,
            transit_loss_bps: 0,
            governance_tax_bps: 0,
            effective_cost_index_ppm: 1_000_000,
        }],
        logistics_route_ids: vec!["route-b".into(), "route-a".into()],
        logistics_path_ids: vec!["b".into(), "a".into()],
        ready_at: 24,
    }
}

struct Paid<'a, 'ctx, 'io, C> {
    hot: HotRecipeSource<'a>,
    latest: [Option<(&'static str, i64)>; 2],
    ctx: &'ctx mut ControlPageContext<'io, C>,
}

impl<'a, C: FnMut() -> bool> RecipePathSource<'a> for Paid<'a, '_, '_, C> {
    type Error = ControlPageError;
    type Reservation = MemoryReservation;

    fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error> {
        self.ctx.charge_work(visits, bytes)
    }
    fn reserve(&mut self, bytes: usize) -> Result<Self::Reservation, Self::Error> {
        Ok(self
            .ctx
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)?)
    }
    fn path(&mut self, id: &str) -> Result<Option<&'a LogisticsPathAuthorityV1>, Self::Error> {
        self.charge_work(1, id.len() as u64)?;
        Ok(self.hot.path(id).unwrap())
    }
    fn remaining(&mut self, id: &str, committed: i64) -> Result<i64, Self::Error> {
        for (key, amount) in self.latest.into_iter().flatten() {
            self.charge_work(1, id.len().saturating_add(size_of::<i64>()) as u64)?;
            if key == id {
                return Ok(amount);
            }
        }
        Ok(committed)
    }
}

impl<'a, C: FnMut() -> bool> RecipeStartSource<'a> for Paid<'a, '_, '_, C> {
    fn pending_job(&mut self, id: ActionId) -> Result<bool, Self::Error> {
        self.charge_work(1, 8)?;
        Ok(self.hot.pending_job(id).unwrap())
    }
    fn settled_job(&mut self, id: ActionId) -> Result<bool, Self::Error> {
        self.charge_work(1, 8)?;
        Ok(self.hot.settled_job(id).unwrap())
    }
    fn retired_factory(&mut self, id: &str) -> Result<bool, Self::Error> {
        self.charge_work(1, id.len() as u64)?;
        Ok(self.hot.retired_factory(id).unwrap())
    }
    fn factory(&mut self, id: &str) -> Result<Option<RecipeStartFactory<'a>>, Self::Error> {
        self.charge_work(1, id.len() as u64)?;
        Ok(self.hot.factory(id).unwrap())
    }
    fn pending_factory_jobs(&mut self, id: &str) -> Result<usize, Self::Error> {
        self.charge_work(1, id.len() as u64)?;
        Ok(self.hot.pending_factory_jobs(id).unwrap())
    }
    fn payer_exists(&mut self, id: &str) -> Result<bool, Self::Error> {
        self.charge_work(1, id.len() as u64)?;
        Ok(self.hot.payer_exists(id).unwrap())
    }
    fn electricity(&mut self, id: &str) -> Result<Option<i64>, Self::Error> {
        self.charge_work(1, id.len() as u64)?;
        Ok(self.hot.electricity(id).unwrap())
    }
    fn material_balance(
        &mut self,
        ledger: &MaterialLedgerId,
        kind: &str,
    ) -> Result<i64, Self::Error> {
        self.charge_work(1, kind.len() as u64)?;
        Ok(self.hot.material_balance(ledger, kind).unwrap())
    }
}

fn with_paid<C: FnMut() -> bool, T>(
    state: &WorldState,
    memory: &MemoryBudget,
    cancel: C,
    run: impl FnOnce(&mut Paid<'_, '_, '_, C>) -> T,
) -> T {
    let mut io = ValueIoBudget {
        nodes_remaining: 10_000,
        read_bytes_remaining: 1 << 20,
        write_bytes_remaining: 1 << 20,
    };
    let work = CanonicalCborWorkV1 {
        visits_remaining: 100_000,
        bytes_remaining: 1 << 22,
        max_depth: 64,
        max_map_keys: 1024,
        max_key_bytes: 1024,
    };
    let mut ctx = ControlPageContext::new(memory, &mut io, work, 1_000_000, cancel).unwrap();
    ctx.qualify_owned_control_allocations().unwrap();
    run(&mut Paid {
        hot: HotRecipeSource(state),
        latest: [None; 2],
        ctx: &mut ctx,
    })
}

#[test]
fn borrowed_recipe_start_matches_actual_hot_job_paths_and_projection() {
    let base = state();
    let event = event();
    let memory = MemoryBudget::new(MAX, 0).unwrap();
    let mut hot = base.clone();
    let prepared = PreparedIndustryEvent::prepare(&base, &event, NOW).unwrap();
    let projected = serde_json::to_value(
        WorldStateProjection::borrowed(&base).with_industry_overlay(&prepared),
    )
    .unwrap();
    prepared.install(&mut hot);
    hot.route_domain_event(&event);
    assert_eq!(projected, serde_json::to_value(&hot).unwrap());
    with_paid(
        &base,
        &memory,
        || false,
        |source| {
            let input = RecipeStart::from_event(&event).unwrap();
            let plan = plan_recipe_start(input, NOW, source).unwrap();
            assert_eq!(
                plan.material_updates().collect::<Vec<_>>(),
                [("Raw Ore", 4), ("water", 0)]
            );
            assert_eq!(
                plan.path_updates().collect::<Vec<_>>(),
                [("a", 0), ("b", 5)]
            );
            assert_eq!(plan.electricity, 0);
            assert_eq!(
                plan.active_jobs,
                hot.factories[FACTORY].production.active_jobs
            );
            assert_eq!(plan.started_at, hot.agents[OWNER].last_active);
            let job = source
                .ctx
                .construct_tick_recipe_start_job(&plan, MAX)
                .unwrap();
            assert!(job.uses_budget(&memory));
            assert_eq!(*job, hot.pending_recipe_jobs[&JOB]);
            assert_eq!(
                hot.completed_logistics_paths["a"].remaining_recipe_amount,
                0
            );
            assert_eq!(
                hot.completed_logistics_paths["b"].remaining_recipe_amount,
                5
            );
            assert_eq!(
                hot.agents[OWNER]
                    .state
                    .resources
                    .get(ResourceKind::Electricity),
                0
            );
            assert_eq!(
                hot.industry_progress.latest_market_quotes["Raw Ore"],
                input.market_quotes[0]
            );
            assert_eq!(hot.industry_progress.stage, IndustryStage::ScaleOut);
            assert_eq!(
                hot.material_ledgers[&MaterialLedgerId::World],
                hot.materials
            );
        },
    );
    assert_eq!(memory.used(), 0);
}

#[test]
fn historical_world_ledger_keeps_compatibility_and_raw_recipe_replay() {
    let mut world = state();
    world.materials.insert("Raw Ore".into(), 5);
    world.materials.insert("water".into(), 4);
    world
        .material_ledgers
        .insert(MaterialLedgerId::World, BTreeMap::new());
    let mut event = event();
    let DomainEvent::RecipeStarted {
        consume_ledger,
        output_ledger,
        logistics_route_ids,
        logistics_path_ids,
        ..
    } = &mut event
    else {
        unreachable!()
    };
    *consume_ledger = MaterialLedgerId::World;
    *output_ledger = MaterialLedgerId::World;
    logistics_route_ids.clear();
    logistics_path_ids.clear();
    world.apply_domain_event(&event, NOW).unwrap();
    assert_eq!(
        world.materials,
        BTreeMap::from([("legacy".into(), 5), ("water".into(), 2)])
    );
    assert_eq!(
        world.material_ledgers[&MaterialLedgerId::World],
        world.materials
    );
    assert_eq!(
        world.pending_recipe_jobs[&JOB].consume_ledger,
        MaterialLedgerId::World
    );
    assert_eq!(
        world.pending_recipe_jobs[&JOB].output_ledger,
        MaterialLedgerId::World
    );
}

#[test]
fn replay_errors_keep_identity_path_material_and_power_priority() {
    let pending_event = event();
    let mut world = state();
    world.apply_domain_event(&pending_event, NOW).unwrap();
    world.settled_recipe_job_ids.insert(JOB);
    world.retired_factory_ids.insert(FACTORY.into());
    world.factories.remove(FACTORY);
    let reason = |world: &WorldState, event: &DomainEvent, expected: &str| {
        let Err(WorldError::ResourceBalanceInvalid { reason }) =
            PreparedIndustryEvent::prepare(world, event, NOW)
        else {
            panic!("expected rejection")
        };
        assert_eq!(reason, expected);
        let memory = MemoryBudget::new(MAX, 0).unwrap();
        with_paid(
            world,
            &memory,
            || false,
            |source| {
                let Err(error) =
                    plan_recipe_start(RecipeStart::from_event(event).unwrap(), NOW, source)
                else {
                    panic!("expected borrowed rejection")
                };
                assert_eq!(error.to_string(), expected);
            },
        );
        assert_eq!(memory.used(), 0);
    };
    let mut wrong_origin = pending_event.clone();
    if let DomainEvent::RecipeStarted {
        committed_recipe_origin,
        ..
    } = &mut wrong_origin
    {
        committed_recipe_origin
            .as_mut()
            .unwrap()
            .submission
            .recipe_id = "other".into();
    }
    reason(
        &world,
        &wrong_origin,
        "recipe start committed origin mismatch",
    );
    reason(
        &world,
        &pending_event,
        "recipe start job is already pending: job_id=50",
    );
    world.pending_recipe_jobs.clear();
    reason(
        &world,
        &pending_event,
        "recipe start job identity is already settled: job_id=50",
    );
    world.settled_recipe_job_ids.clear();
    reason(
        &world,
        &pending_event,
        "recipe scheduled for retired factory: factory_id=factory",
    );
    let mut world = state();
    world.material_ledgers.clear();
    world
        .agents
        .get_mut(OWNER)
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, 1)
        .unwrap();
    world
        .completed_logistics_paths
        .get_mut("a")
        .unwrap()
        .remaining_recipe_amount = 0;
    reason(
        &world,
        &pending_event,
        "recipe logistics path authority failed: logistics path recipe authority is exhausted: path_id=a",
    );
    world
        .completed_logistics_paths
        .get_mut("a")
        .unwrap()
        .remaining_recipe_amount = 1;
    reason(
        &world,
        &pending_event,
        "recipe consume failed: insufficient material Raw Ore: requested=5 available=0",
    );
    world.material_ledgers = state().material_ledgers;
    reason(&world, &pending_event, "insufficient electricity");
}

#[test]
fn funded_scratch_and_pending_graph_cancel_and_retry_at_exact_capacity() {
    let base = state();
    let event = event();
    let memory = MemoryBudget::new(MAX, 0).unwrap();
    let input = RecipeStart::from_event(&event).unwrap();
    let polls = Cell::new(0);
    let run = |limit, stop| {
        let reserve = memory.reserve(MAX - limit, MemoryClass::Ordinary).unwrap();
        polls.set(0);
        let result = with_paid(
            &base,
            &memory,
            || {
                polls.set(polls.get() + 1);
                stop == Some(polls.get())
            },
            |source| -> Result<usize, String> {
                let plan =
                    plan_recipe_start(input, NOW, source).map_err(|error| error.to_string())?;
                let job = source
                    .ctx
                    .construct_tick_recipe_start_job(&plan, MAX)
                    .map_err(|error| format!("{error:?}"))?;
                assert_eq!(job.job_id, JOB);
                Ok(memory.used() - (MAX - limit))
            },
        );
        assert_eq!(memory.used(), MAX - limit);
        drop(reserve);
        assert_eq!(memory.used(), 0);
        result
    };
    let needed = run(MAX, None).unwrap();
    let last_poll = polls.get();
    assert!(run(needed - 1, None).is_err());
    assert!(
        run(needed, Some(last_poll / 2))
            .unwrap_err()
            .to_ascii_lowercase()
            .contains("cancel")
    );
    assert_eq!(run(needed, None), Ok(needed));
    assert!(base.pending_recipe_jobs.is_empty());
    assert_eq!(
        base.completed_logistics_paths["a"].remaining_recipe_amount,
        2
    );
}

#[test]
fn path_authority_keeps_sorted_validation_and_route_set_semantics() {
    let world = state();
    let event = event();
    let input = RecipeStart::from_event(&event).unwrap();
    let allocate = |paths: &[String], routes: &[String]| {
        world.allocate_recipe_path_amounts(input.consume_ledger, routes, paths, input.consume)
    };
    assert_eq!(
        allocate(
            &["b".into(), "a".into()],
            &["route-b".into(), "route-a".into(), "route-b".into()]
        ),
        Ok(BTreeMap::from([("a".into(), 2), ("b".into(), 3)]))
    );
    assert_eq!(
        allocate(
            &["missing".into(), "a".into(), "a".into()],
            &["unknown".into()]
        ),
        Err("duplicate logistics path binding: path_id=a".into())
    );
    assert_eq!(
        allocate(&["a".into()], &["route-b".into()]),
        Err("logistics route binding does not match completed path authority".into())
    );
    assert_eq!(
        allocate(&["a".into()], &[]),
        Err("logistics path quantity insufficient: kind=raw ore requested=5 available=2".into())
    );
}

#[test]
fn latest_path_residual_is_consumed_before_the_immutable_base_value() {
    use crate::state::{RecipePathError, plan_recipe_path_amounts};

    let world = state();
    let event = event();
    let input = RecipeStart::from_event(&event).unwrap();
    let b = ["b".into()];
    let route_b = ["route-b".into()];
    let memory = MemoryBudget::new(MAX, 0).unwrap();
    with_paid(
        &world,
        &memory,
        || false,
        |paid| {
            let first = plan_recipe_path_amounts(
                paid,
                input.consume_ledger,
                input.logistics_route_ids,
                input.logistics_path_ids,
                input.consume,
            )
            .unwrap();
            let amounts = first.remaining_amounts().collect::<Vec<_>>();
            assert_eq!(amounts, [("a", 0), ("b", 5)]);
            paid.latest = [Some(("a", amounts[0].1)), Some(("b", amounts[1].1))];
            let second =
                plan_recipe_path_amounts(paid, input.consume_ledger, &route_b, &b, input.consume)
                    .unwrap();
            assert_eq!(second.remaining_amounts().collect::<Vec<_>>(), [("b", 0)]);
            for (latest, note) in [
                (0, "logistics path recipe authority is exhausted: path_id=b"),
                (9, "logistics path quantity authority is invalid: path_id=b"),
                (
                    1,
                    "logistics path quantity insufficient: kind=raw ore requested=5 available=1",
                ),
            ] {
                paid.latest[1] = Some(("b", latest));
                let request = plan_recipe_path_amounts(
                    paid,
                    input.consume_ledger,
                    &route_b,
                    &b,
                    input.consume,
                );
                let Err(RecipePathError::Rejected(reason)) = request else {
                    panic!("expected path policy rejection");
                };
                assert_eq!(reason.to_string(), note);
            }
        },
    );
    assert_eq!(
        world.completed_logistics_paths["b"].remaining_recipe_amount,
        8
    );
    assert_eq!(memory.used(), 0);
}
