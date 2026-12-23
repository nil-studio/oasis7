use super::*;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use std::cell::Cell;

const BUILDER: &str = "builder";
const FACTORY: &str = "factory";
const SITE: &str = "site";
const PLACE: &str = "place";
const JOB: ActionId = 10;
const NOW: WorldTime = 7;

fn state() -> WorldState {
    let mut state = WorldState::default();
    state.agents.insert(
        BUILDER.into(),
        AgentCell::new(AgentState::new(BUILDER, GeoPos::new(0, 0, 0)), 2),
    );
    state.factory_site_authorities.insert(
        SITE.into(),
        FactorySiteAuthorityV1 {
            site_id: SITE.into(),
            location_id: PLACE.into(),
            owner_agent_id: "other".into(),
            authorized_agent_ids: vec![BUILDER.into()],
            chunk_ready: true,
            active: true,
            authority_revision: 3,
            registered_at: 0,
        },
    );
    state.agent_location_authorities.insert(
        BUILDER.into(),
        AgentLocationAuthorityV1 {
            agent_id: BUILDER.into(),
            location_id: PLACE.into(),
            active: true,
            authority_revision: 4,
            effective_at: 0,
        },
    );
    state.location_anchors.insert(
        PLACE.into(),
        LocationAnchorV1 {
            location_id: PLACE.into(),
            active: true,
            authority_revision: 5,
            effective_at: 0,
        },
    );
    state.factory_profiles.insert(
        FACTORY.into(),
        FactoryProfileV1 {
            factory_id: FACTORY.into(),
            tier: 1,
            recipe_slots: 2,
            tags: vec!["metal".into()],
        },
    );
    state.factory_construction_power_profiles.insert(
        FACTORY.into(),
        FactoryConstructionPowerProfileV1 {
            factory_id: FACTORY.into(),
            factory_kind: "test".into(),
            source_module_id: None,
            electricity_amount: 3,
            mode: FactoryConstructionPowerMode::StartOnlySink,
            authority_revision: 6,
            active: true,
        },
    );
    state
}

fn event(ledger: MaterialLedgerId, modern: bool) -> DomainEvent {
    DomainEvent::FactoryBuildStarted {
        job_id: JOB,
        builder_agent_id: BUILDER.into(),
        site_id: SITE.into(),
        spec: FactoryModuleSpec {
            factory_id: FACTORY.into(),
            display_name: "Factory".into(),
            tier: 1,
            tags: vec![" METAL ".into(), "metal".into(), " ".into()],
            build_cost: vec![MaterialStack::new("ore", 2), MaterialStack::new("ore", 3)],
            build_time_ticks: 3,
            base_power_draw: 1,
            recipe_slots: 2,
            throughput_bps: 10_000,
            maintenance_per_tick: 0,
        },
        ready_at: 10,
        contract_version: modern.then_some(FACTORY_BUILD_STARTED_MODERN_VERSION),
        site_authority_revision: modern.then_some(3),
        site_location_id: modern.then(|| PLACE.into()),
        location_anchor_revision: modern.then_some(5),
        construction_power_obligation: modern.then(|| FactoryBuildPowerObligationV1 {
            payer_agent_id: BUILDER.into(),
            profile_key: FACTORY.into(),
            profile_revision: 6,
            electricity_amount: 3,
            mode: FactoryConstructionPowerMode::StartOnlySink,
            material_ledger: Some(ledger.clone()),
            electricity_before: Some(99),
            electricity_after: Some(97),
            material_balances_before: Some(BTreeMap::new()),
            material_balances_after: None,
        }),
        consume_ledger: ledger,
    }
}

fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 1 << 22,
        write_bytes_remaining: 1 << 22,
    }
}

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000,
        bytes_remaining: 1 << 22,
        max_depth: 64,
        max_map_keys: 1024,
        max_key_bytes: 1024,
    }
}

struct FundedSource<'a, 'c, 'io, C> {
    base: HotFactoryBuildSource<'a>,
    ctx: &'c mut ControlPageContext<'io, C>,
    latest: Option<(&'a MaterialLedgerId, &'a BTreeMap<String, i64>, i64)>,
    power_reads: usize,
}

impl<C: FnMut() -> bool> FactoryBuildStartSource for FundedSource<'_, '_, '_, C> {
    type Error = ControlPageError;
    type Reservation = MemoryReservation;

    fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error> {
        self.ctx.charge_work(visits, bytes)
    }
    fn reserve(&mut self, bytes: usize) -> Result<MemoryReservation, Self::Error> {
        Ok(self
            .ctx
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)?)
    }
    fn job_exists(&mut self, id: ActionId) -> Result<bool, Self::Error> {
        self.charge_work(1, 8)?;
        Ok(self.base.job_exists(id).unwrap())
    }
    fn builder_exists(&mut self, id: &str) -> Result<bool, Self::Error> {
        self.charge_work(1, id.len() as u64)?;
        Ok(self.base.builder_exists(id).unwrap())
    }
    fn retired_factory(&mut self, id: &str) -> Result<bool, Self::Error> {
        self.charge_work(1, id.len() as u64)?;
        Ok(self.base.retired_factory(id).unwrap())
    }
    fn active_or_pending_factory(&mut self, id: &str) -> Result<bool, Self::Error> {
        self.charge_work(1, id.len() as u64)?;
        Ok(self.base.active_or_pending_factory(id).unwrap())
    }
    fn material_balance(
        &mut self,
        ledger: &MaterialLedgerId,
        kind: &str,
    ) -> Result<i64, Self::Error> {
        self.charge_work(1, kind.len() as u64)?;
        if let Some((latest_ledger, balances, _)) = self.latest
            && ledger == latest_ledger
        {
            return Ok(balances.get(kind).copied().unwrap_or(0));
        }
        Ok(self.base.material_balance(ledger, kind).unwrap())
    }
    fn electricity(&mut self, id: &str) -> Result<i64, Self::Error> {
        self.charge_work(1, id.len() as u64)?;
        self.power_reads += 1;
        Ok(self
            .latest
            .map_or_else(|| self.base.electricity(id).unwrap(), |(_, _, power)| power))
    }
}

#[test]
fn latest_site_and_electricity_yield_same_funded_writes_as_hot() {
    let mut base = state();
    base.materials.insert("legacy".into(), 9);
    let ledger = MaterialLedgerId::site(SITE);
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let latest_fee = memory
        .reserve(
            requested_btree_bytes::<String, i64>(1).unwrap() + "ore".len(),
            MemoryClass::Ordinary,
        )
        .unwrap();
    let balances = BTreeMap::from([("ore".into(), 5)]);
    let event = event(ledger.clone(), true);
    let input = FactoryBuildStart::from_event(&event).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10_000, || false).unwrap();
    let mut source = FundedSource {
        base: HotFactoryBuildSource(&base),
        ctx: &mut ctx,
        latest: Some((&ledger, &balances, 3)),
        power_reads: 0,
    };
    let plan = plan_factory_build_start(&base, input, NOW, &mut source).unwrap();
    assert_eq!(source.power_reads, 1);
    assert_eq!(
        plan.material_updates().collect::<Vec<_>>(),
        vec![("ore", 0)]
    );
    assert_eq!(plan.electricity, Some(0));
    let funded_job = ctx
        .construct_tick_factory_build_job(plan.job, 1 << 19)
        .unwrap();
    assert!(funded_job.uses_budget(&memory));
    assert!(base.pending_factory_builds.is_empty());
    assert!(!base.material_ledgers.contains_key(&ledger));
    assert_eq!(base.agents[BUILDER].last_active, 2);

    let mut hot = base.clone();
    hot.material_ledgers.insert(ledger.clone(), balances);
    hot.agents
        .get_mut(BUILDER)
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, 3)
        .unwrap();
    let prepared = PreparedIndustryEvent::prepare(&hot, &event, NOW).unwrap();
    assert!(prepared.matches(&event));
    prepared.install(&mut hot);
    assert_eq!(*funded_job, hot.pending_factory_builds[&JOB]);
    assert_eq!(hot.material_ledgers[&ledger], BTreeMap::new());
    assert_eq!(hot.agents[BUILDER].last_active, NOW);
    assert_eq!(
        hot.agents[BUILDER]
            .state
            .resources
            .amounts
            .get(&ResourceKind::Electricity),
        None
    );
    assert_eq!(hot.materials, base.materials);
    assert_eq!(
        hot.material_ledgers[&MaterialLedgerId::World],
        base.materials
    );
    drop(funded_job);
    drop(plan);
    drop(ctx);
    drop(hot);
    drop(latest_fee);
    assert_eq!(memory.used(), 0);
}

#[test]
fn replay_legacy_world_normalizes_before_debits_without_touching_power() {
    let initial_state = state();
    for world_stock in [None, Some(6)] {
        let mut base = initial_state.clone();
        let world = MaterialLedgerId::World;
        base.materials.insert("ore".into(), 7);
        base.material_ledgers.insert(
            world.clone(),
            world_stock.map(|n| ("ore".into(), n)).into_iter().collect(),
        );
        base.agents
            .get_mut(BUILDER)
            .unwrap()
            .state
            .resources
            .amounts
            .insert(ResourceKind::Electricity, 0);
        let event = event(world.clone(), false);
        PreparedIndustryEvent::prepare(&base, &event, NOW)
            .unwrap()
            .install(&mut base);
        assert_eq!(
            base.materials,
            BTreeMap::from([("ore".into(), world_stock.unwrap_or(7) - 5)])
        );
        assert_eq!(base.material_ledgers[&world], base.materials);
        assert_eq!(
            base.agents[BUILDER]
                .state
                .resources
                .amounts
                .get(&ResourceKind::Electricity),
            Some(&0)
        );
        assert_eq!(base.pending_factory_builds[&JOB].contract_version, 0);
    }
}

#[test]
fn funded_replay_preserves_hot_rejection_order_and_messages() {
    let ledger = MaterialLedgerId::site(SITE);
    let event = event(ledger.clone(), true);
    let input = FactoryBuildStart::from_event(&event).unwrap();
    let mut duplicate = state();
    duplicate.settled_factory_build_ids.insert(JOB);
    duplicate.agents.clear();
    let mut authority = state();
    authority.location_anchors.get_mut(PLACE).unwrap().active = false;
    let mut profile = state();
    profile.factory_profiles.get_mut(FACTORY).unwrap().tags = vec!["other".into()];
    let mut retired = state();
    retired.retired_factory_ids.insert(FACTORY.into());
    let mut pending = state();
    let mut other_job = input.build_job();
    other_job.job_id = JOB + 1;
    pending
        .pending_factory_builds
        .insert(other_job.job_id, other_job);
    let low_material = state();
    let mut low_power = state();
    low_power
        .material_ledgers
        .insert(ledger, BTreeMap::from([("ore".into(), 5)]));
    for (base, reason, power_reads) in [
        (
            duplicate,
            "factory build job already settled or pending: job_id=10",
            0,
        ),
        (
            retired,
            "factory build started for retired identity: factory_id=factory",
            0,
        ),
        (
            pending,
            "factory build identity is already active: factory_id=factory",
            0,
        ),
        (
            authority,
            "factory build authority changed or is unavailable: site_id=site builder_agent_id=builder",
            0,
        ),
        (
            profile,
            "modern factory build canonical profile tags mismatch: factory_id=factory",
            0,
        ),
        (
            low_material,
            "factory build consume failed: insufficient material ore: requested=5 available=0",
            0,
        ),
        (
            low_power,
            "factory build consume failed: Insufficient { kind: Electricity, requested: 3, available: 0 }",
            1,
        ),
    ] {
        let Err(WorldError::ResourceBalanceInvalid { reason: hot }) =
            PreparedIndustryEvent::prepare(&base, &event, NOW)
        else {
            panic!("expected replay rejection");
        };
        assert_eq!(hot, reason);
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10_000, || false).unwrap();
        let baseline = memory.used();
        let mut source = FundedSource {
            base: HotFactoryBuildSource(&base),
            ctx: &mut ctx,
            latest: None,
            power_reads: 0,
        };
        let Err(FactoryBuildStartError::Rejected(rejected)) =
            plan_factory_build_start(&base, input, NOW, &mut source)
        else {
            panic!("expected funded business rejection");
        };
        assert_eq!(rejected.to_string(), hot);
        assert_eq!(source.power_reads, power_reads);
        assert_eq!(memory.used(), baseline);
        assert!(!base.pending_factory_builds.contains_key(&JOB));
    }
}

#[test]
fn exact_memory_and_last_cancellation_leave_no_partial_writes() {
    let mut base = state();
    base.materials.insert("ore".into(), 5);
    let event = event(MaterialLedgerId::World, false);
    let input = FactoryBuildStart::from_event(&event).unwrap();
    let run = |available: usize, cancel_at: Option<usize>| {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let polls = Cell::new(0);
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10_000, || {
            polls.set(polls.get() + 1);
            cancel_at == Some(polls.get())
        })
        .unwrap();
        let filler = memory
            .reserve((1 << 20) - memory.used() - available, MemoryClass::Ordinary)
            .unwrap();
        let baseline = memory.used();
        let mut source = FundedSource {
            base: HotFactoryBuildSource(&base),
            ctx: &mut ctx,
            latest: None,
            power_reads: 0,
        };
        let prepared = plan_factory_build_start(&base, input, NOW, &mut source).and_then(|plan| {
            let job = ctx
                .construct_tick_factory_build_job(plan.job, 1 << 19)
                .map_err(FactoryBuildStartError::Source)?;
            Ok((plan, job))
        });
        let used = memory.used() - baseline;
        assert_eq!(base.materials["ore"], 5);
        assert!(base.pending_factory_builds.is_empty());
        let success = prepared.is_ok();
        drop(prepared);
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        drop(filler);
        assert_eq!(memory.used(), 0);
        (success, used, polls.get())
    };
    let (success, exact, polls) = run(1 << 19, None);
    assert!(success);
    assert!(exact > 1);
    assert_eq!(run(exact, None), (true, exact, polls));
    assert!(!run(exact - 1, None).0);
    assert_eq!(run(exact, Some(polls)), (false, 0, polls));
}
