use super::*;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use crate::state::{
    TickAgentFields, TickMaterialCellEdit, TickMaterialReplayFields, TickStateOverlay,
};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_wasm_abi::CanonicalCborWorkV1;

const LIMIT: usize = 1 << 23;
const NOW: WorldTime = 9;

type PaidResult<T> = Result<T, ControlPageError>;
struct Paid<'view, 'ctx, 'pool, C> {
    base: HotMaterialReplay<'view>,
    latest: Option<TickMaterialReplayFields<'view>>,
    current_energy: Option<i64>,
    max_routes: usize,
    ctx: &'ctx mut ControlPageContext<'pool, C>,
}
impl<'view, C: FnMut() -> bool> MaterialReplaySource<'view> for Paid<'view, '_, '_, C> {
    type Error = ControlPageError;
    type Reservation = MemoryReservation;

    fn charge(&mut self, visits: usize, bytes: usize) -> PaidResult<()> {
        self.ctx.charge_work(visits as u64, bytes as u64)
    }

    fn reserve_routes(&mut self, bytes: usize) -> PaidResult<MemoryReservation> {
        if bytes > self.max_routes {
            return Err(ControlPageError::Invalid("material replay route cap"));
        }
        Ok(self
            .ctx
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)?)
    }

    fn receipt(&mut self, id: ActionId) -> PaidResult<Option<&'view MaterialTransferReceiptV1>> {
        self.charge(1, size_of::<ActionId>())?;
        Ok(self
            .latest
            .and_then(|rows| rows.direct_receipts.get(&id))
            .or_else(|| self.base.receipt(id).unwrap()))
    }

    fn balance(&mut self, ledger: &MaterialLedgerId, kind: &str) -> PaidResult<i64> {
        self.charge(1, ledger_text(ledger).saturating_add(kind.len()))?;
        Ok(self
            .latest
            .and_then(|rows| rows.material_balances.get(ledger))
            .and_then(|row| row.get(kind))
            .copied()
            .map_or_else(
                || self.base.balance(ledger, kind).unwrap(),
                |edit| edit.value().unwrap_or(0),
            ))
    }

    fn has_transit(&mut self, id: ActionId) -> PaidResult<bool> {
        self.charge(1, size_of::<ActionId>())?;
        Ok(self
            .latest
            .is_some_and(|rows| rows.pending_transits.contains_key(&id))
            || self.base.has_transit(id).unwrap())
    }

    fn route(&mut self, key: &str) -> PaidResult<Option<MaterialReplayRoute>> {
        self.charge(1, key.len())?;
        Ok(self.base.route(key).unwrap().map(|mut row| {
            if let Some(capacity) = self
                .latest
                .and_then(|rows| rows.route_reservations.get(key))
            {
                row.reserved = *capacity;
            }
            row
        }))
    }

    fn electricity(&mut self, actor: &str) -> PaidResult<Option<i64>> {
        self.charge(1, actor.len())?;
        Ok(self
            .current_energy
            .or_else(|| self.base.electricity(actor).unwrap()))
    }
}

fn io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: LIMIT as u64,
        bytes_remaining: LIMIT as u64,
        max_depth: 64,
        max_map_keys: 1024,
        max_key_bytes: 1024,
    }
}

fn transfer(
    id: Option<u64>,
    from: MaterialLedgerId,
    to: MaterialLedgerId,
    amount: i64,
) -> DomainEvent {
    DomainEvent::MaterialTransferred {
        transfer_id: id,
        requester_agent_id: "actor".into(),
        from_ledger: from,
        to_ledger: to,
        kind: "ore".into(),
        amount,
        distance_km: 0,
        priority: MaterialTransitPriority::Standard,
        route_id: Some("a-route".into()),
    }
}

fn started(id: u64, tariff: i64, keys: &[&str]) -> DomainEvent {
    DomainEvent::MaterialTransitStarted {
        job_id: id,
        requester_agent_id: "actor".into(),
        from_ledger: MaterialLedgerId::World,
        to_ledger: MaterialLedgerId::factory("target"),
        kind: "ore".into(),
        amount: 2,
        distance_km: 2,
        loss_bps: 0,
        priority: MaterialTransitPriority::Standard,
        route_id: None,
        path_id: Some("path".into()),
        route_ids: keys.iter().map(|key| (*key).into()).collect(),
        tariff_electricity_total: tariff,
        reroute_count: 0,
        ready_at: 11,
    }
}

fn route(capacity: i64, reserved: i64) -> LogisticsRouteV1 {
    LogisticsRouteV1 {
        route_id: "embedded-id".into(),
        from_ledger: MaterialLedgerId::World,
        to_ledger: MaterialLedgerId::factory("target"),
        kind: "ore".into(),
        distance_km: 2,
        priority: MaterialTransitPriority::Standard,
        owner_agent_id: "owner".into(),
        available: true,
        capacity_units: capacity,
        reserved_capacity_units: reserved,
        tariff_electricity_per_unit: 1,
    }
}

fn with_actor() -> WorldState {
    let mut state = WorldState::default();
    let mut cell = AgentCell::new(
        crate::agent_state::AgentState::new("actor", GeoPos::new(0, 0, 0)),
        2,
    );
    cell.state
        .resources
        .set(ResourceKind::Electricity, 4)
        .unwrap();
    state.agents.insert("actor".into(), cell);
    state
}

fn compare(projection: WorldStateProjection<'_>, installed: &WorldState) {
    assert_eq!(
        serde_json::to_vec(&projection).unwrap(),
        serde_json::to_vec(installed).unwrap()
    );
    assert_eq!(
        serde_cbor::to_vec(&projection).unwrap(),
        serde_cbor::to_vec(installed).unwrap()
    );
    assert_eq!(
        crate::util::to_canonical_cbor(&projection).unwrap(),
        crate::util::to_canonical_cbor(installed).unwrap()
    );
}

fn reason(error: WorldError) -> String {
    match error {
        WorldError::ResourceBalanceInvalid { reason } => reason,
        other => panic!("expected material rule rejection, got {other:?}"),
    }
}

#[test]
fn direct_receipt_replay_and_sparse_projection_keep_legacy_order() {
    let mut base = WorldState::default();
    let from = MaterialLedgerId::agent("source");
    let to = MaterialLedgerId::factory("destination");
    base.materials.insert("legacy".into(), 8);
    base.material_ledgers
        .insert(from.clone(), BTreeMap::from([("ore".into(), 4)]));
    base.material_ledgers.insert(
        MaterialLedgerId::factory("untouched"),
        BTreeMap::from([("old".into(), 42)]),
    );
    base.completed_logistics_route_ids.insert("z-route".into());
    let old = transfer(Some(90), from.clone(), to.clone(), 1);
    base.direct_material_transfer_receipts.insert(
        90,
        DirectTransferReplay::from_event(&old)
            .unwrap()
            .receipt()
            .unwrap(),
    );

    let event = transfer(Some(7), from.clone(), to.clone(), 4);
    let request = DirectTransferReplay::from_event(&event).unwrap();
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx =
        ControlPageContext::new(&memory, &mut quota, work(), LIMIT as u64, || false).unwrap();
    let mut paid = Paid {
        base: HotMaterialReplay(&base),
        latest: None,
        current_energy: None,
        max_routes: 0,
        ctx: &mut ctx,
    };
    let DirectTransferPlan::Apply {
        source,
        destination,
    } = plan_direct_material_transfer(&mut paid, request).unwrap()
    else {
        panic!("new transfer")
    };
    assert_eq!((source, destination), (0, 4));
    let balances = BTreeMap::from([
        (
            from.clone(),
            BTreeMap::from([("ore".into(), TickMaterialCellEdit::normalized(source))]),
        ),
        (
            to.clone(),
            BTreeMap::from([("ore".into(), TickMaterialCellEdit::normalized(destination))]),
        ),
    ]);
    let changes = TickMaterialReplayFields {
        industry: &Default::default(),
        normalized_world: Some(&base.materials),
        material_balances: &balances,
        route_reservations: &BTreeMap::new(),
        route_availability: &BTreeMap::new(),
        completed_routes: &BTreeSet::from(["a-route".into()]),
        direct_receipts: &BTreeMap::from([(7, request.receipt().unwrap())]),
        pending_transits: &BTreeMap::new(),
    };
    let mut expected = base.clone();
    expected.apply_domain_event_industry(&event, NOW).unwrap();
    compare(
        WorldStateProjection::borrowed(&base).with_tick_material_replay(changes),
        &expected,
    );

    paid.latest = Some(changes);
    assert_eq!(
        plan_direct_material_transfer(&mut paid, request).unwrap(),
        DirectTransferPlan::Replay
    );
    expected
        .apply_domain_event_industry(&event, NOW + 1)
        .unwrap();
    compare(
        WorldStateProjection::borrowed(&base).with_tick_material_replay(changes),
        &expected,
    );
    let conflict = transfer(Some(7), from.clone(), to.clone(), -1);
    let error = plan_direct_material_transfer(
        &mut paid,
        DirectTransferReplay::from_event(&conflict).unwrap(),
    )
    .unwrap_err();
    assert!(matches!(error, MaterialReplayError::Rejected(error)
        if error.to_string() == "direct material transfer receipt mismatch: transfer_id=7"));
    let legacy = transfer(None, from, to, -1);
    assert_eq!(
        reason(PreparedMaterialTransfer::prepare(&expected, &legacy, NOW).unwrap_err()),
        "material transfer add preflight failed: negative material amount not allowed: -1"
    );
}

#[test]
fn direct_destination_preflight_precedes_source_and_same_ledger_debit() {
    let mut state = WorldState::default();
    let missing = MaterialLedgerId::agent("missing");
    let world = MaterialLedgerId::World;
    state.materials.insert("ore".into(), 3);
    state
        .material_ledgers
        .insert(world.clone(), BTreeMap::from([("ore".into(), i64::MAX)]));
    for from in [missing, world.clone()] {
        let event = transfer(None, from, world.clone(), 1);
        assert_eq!(
            reason(PreparedMaterialTransfer::prepare(&state, &event, NOW).unwrap_err()),
            "material transfer add preflight failed: material balance overflow: kind=ore current=9223372036854775807 amount=1",
        );
    }
    state
        .material_ledgers
        .get_mut(&world)
        .unwrap()
        .insert("ore".into(), 3);
    state
        .apply_domain_event_industry(&transfer(None, world.clone(), world.clone(), 3), NOW)
        .unwrap();
    assert_eq!(state.materials["ore"], 3);
    assert!(state.direct_material_transfer_receipts.is_empty());
}

#[test]
fn started_replay_uses_latest_route_capacity_escrow_and_job_rows() {
    let mut base = with_actor();
    base.materials.insert("ore".into(), 8);
    base.logistics_routes.insert("edge".into(), route(5, 1));
    base.logistics_routes.insert("other".into(), route(10, 0));
    base.pending_material_transits.insert(
        90,
        TransitStartReplay::from_event(&started(90, 0, &[]))
            .unwrap()
            .pending(),
    );
    let event = started(7, 3, &["edge", "edge"]);
    let request = TransitStartReplay::from_event(&event).unwrap();
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut quota = io();
    let mut ctx =
        ControlPageContext::new(&memory, &mut quota, work(), LIMIT as u64, || false).unwrap();
    let mut paid = Paid {
        base: HotMaterialReplay(&base),
        latest: None,
        current_energy: None,
        max_routes: LIMIT,
        ctx: &mut ctx,
    };
    let plan = plan_material_transit_start(&mut paid, request, false).unwrap();
    assert_eq!(plan.source, Some(6));
    assert_eq!(plan.electricity, Some(1));
    assert_eq!(plan.route_updates().collect::<Vec<_>>(), [("edge", 5)]);
    let balances = BTreeMap::from([(
        MaterialLedgerId::World,
        BTreeMap::from([(
            "ore".into(),
            TickMaterialCellEdit::normalized(plan.source.unwrap()),
        )]),
    )]);
    let changes = TickMaterialReplayFields {
        industry: &Default::default(),
        normalized_world: Some(&base.materials),
        material_balances: &balances,
        route_reservations: &plan
            .route_updates()
            .map(|(key, value)| (key.into(), value))
            .collect(),
        route_availability: &BTreeMap::new(),
        completed_routes: &BTreeSet::new(),
        direct_receipts: &BTreeMap::new(),
        pending_transits: &BTreeMap::from([(7, request.pending())]),
    };

    let mut expected = base.clone();
    expected.apply_domain_event_industry(&event, NOW).unwrap();
    let cell = &base.agents["actor"];
    let mut resources = cell.state.resources.clone();
    resources
        .set(ResourceKind::Electricity, plan.electricity.unwrap())
        .unwrap();
    compare(
        WorldStateProjection::borrowed(&base)
            .with_tick_material_replay(changes)
            .with_tick_overlay(TickStateOverlay {
                time: base.time,
                agents: &[TickAgentFields {
                    id: "actor",
                    cell,
                    pos: cell.state.pos,
                    last_active: NOW,
                    activity: cell.activity.as_ref(),
                    resources: &resources,
                    resource_edits: Default::default(),
                    body_view: &cell.state.body_view,
                    body_state: &cell.state.body_state,
                    mailbox: &cell.mailbox,
                    appended: (&[], &[]),
                }],
                materials: None,
                factories: None,
            }),
        &expected,
    );
    assert!(plan.touch_actor);
    paid.latest = Some(changes);
    paid.current_energy = plan.electricity;

    for (event, text) in [
        (
            event.clone(),
            "material transit job already settled or pending: job_id=7",
        ),
        (
            started(8, 3, &["edge", "missing"]),
            "logistics route capacity unavailable for transit: route_id=edge",
        ),
        (
            started(8, 3, &["missing", "edge"]),
            "logistics route not found for transit: route_id=missing",
        ),
        (
            started(8, 3, &["other"]),
            "logistics tariff escrow insufficient: requested=3 available=1 agent=actor",
        ),
    ] {
        let paid_error = plan_material_transit_start(
            &mut paid,
            TransitStartReplay::from_event(&event).unwrap(),
            false,
        )
        .unwrap_err();
        assert!(
            matches!(paid_error, MaterialReplayError::Rejected(error) if error.to_string() == text)
        );
        assert_eq!(
            reason(PreparedMaterialTransit::prepare(&expected, &event, NOW).unwrap_err()),
            text
        );
    }
}

#[test]
fn started_reserved_path_and_paid_route_short_or_cancel_are_atomic() {
    let mut base = WorldState::default();
    base.logistics_routes.insert("edge".into(), route(5, 1));
    let event = started(5, 0, &["edge"]);
    let request = TransitStartReplay::from_event(&event).unwrap();
    assert_eq!(
        reason(PreparedMaterialTransit::prepare(&base, &event, NOW).unwrap_err()),
        "material transit reserve failed: insufficient material ore: requested=2 available=0"
    );
    let with_tariff = started(5, 1, &["edge"]);
    assert!(
        matches!(PreparedMaterialTransit::prepare(&base, &with_tariff, NOW),
        Err(WorldError::AgentNotFound { agent_id }) if agent_id == "actor")
    );
    let mut native = base.clone();
    PreparedMaterialTransit::prepare_started_with_reservation(&base, &event, NOW, true)
        .unwrap()
        .install(&mut native);
    assert_eq!(native.pending_material_transits[&5], request.pending());
    assert_eq!(native.logistics_routes["edge"].reserved_capacity_units, 3);
    assert!(native.agents.is_empty());
    assert!(native.materials.is_empty());

    let original = serde_cbor::to_vec(&base).unwrap();
    let exact = requested_btree_bytes::<&str, i64>(1).unwrap();
    for mode in 0..3 {
        let pool = MemoryBudget::new(LIMIT, 0).unwrap();
        let mut quota = io();
        let mut checks = 0;
        let mut ctx = ControlPageContext::new(&pool, &mut quota, work(), LIMIT as u64, || {
            checks += 1;
            mode == 2 && checks >= 3
        })
        .unwrap();
        let mut paid = Paid {
            base: HotMaterialReplay(&base),
            latest: None,
            current_energy: None,
            max_routes: if mode == 1 { exact - 1 } else { exact },
            ctx: &mut ctx,
        };
        let result = plan_material_transit_start(&mut paid, request, true);
        if mode == 0 {
            let plan = result.unwrap();
            assert_eq!(plan._fee.as_ref().unwrap().bytes(), exact);
            assert_eq!(plan.route_updates().collect::<Vec<_>>(), [("edge", 3)]);
            assert_eq!(plan.source, None);
            assert!(!plan.touch_actor);
        } else {
            assert!(matches!(result, Err(MaterialReplayError::Source(_))));
        }
        drop(ctx);
        assert_eq!(pool.used(), 0);
        assert_eq!(serde_cbor::to_vec(&base).unwrap(), original);
    }
}
