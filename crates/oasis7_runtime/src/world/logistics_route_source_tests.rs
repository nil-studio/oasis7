use std::collections::BTreeMap;

use super::*;

#[derive(Default)]
struct Graph {
    rows: BTreeMap<String, LogisticsRouteV1>,
    latest_capacity: BTreeMap<String, i64>,
}

impl Graph {
    fn add(&mut self, id: &str, from: &str, to: &str, distance_km: i64, tariff: i64) {
        self.rows.insert(
            id.to_owned(),
            LogisticsRouteV1 {
                route_id: format!("embedded-id-{id}"),
                from_ledger: MaterialLedgerId::site(from),
                to_ledger: MaterialLedgerId::site(to),
                kind: "ingot".into(),
                distance_km,
                priority: MaterialTransitPriority::Standard,
                owner_agent_id: "operator".into(),
                available: true,
                capacity_units: 10,
                reserved_capacity_units: 0,
                tariff_electricity_per_unit: tariff,
            },
        );
    }

    fn latest<'a>(&self, (id, row): (&'a String, &'a LogisticsRouteV1)) -> Route<'a> {
        Route {
            id,
            row,
            reserved_capacity: self
                .latest_capacity
                .get(id)
                .copied()
                .unwrap_or(row.reserved_capacity_units),
            available: row.available,
        }
    }
}

impl RouteSource for Graph {
    fn route_count(&self) -> usize {
        self.rows.len()
    }

    fn route(&self, id: &str) -> Option<Route<'_>> {
        self.rows.get_key_value(id).map(|row| self.latest(row))
    }

    fn routes(&self) -> impl Iterator<Item = Route<'_>> {
        self.rows.iter().map(|row| self.latest(row))
    }

    fn profile_count(&self) -> usize {
        0
    }

    fn loss_bps(&self, _: &str) -> i64 {
        5
    }
}

fn transfer<'a>(from: &'a MaterialLedgerId, to: &'a MaterialLedgerId) -> PathInput<'a> {
    PathInput {
        from,
        to,
        kind: " InGot ",
        amount: 4,
        distance_km: 0,
        priority: None,
        legacy_id: None,
        route_ids: &[],
        auto_reroute: true,
    }
}

fn plan<'a>(
    graph: &'a Graph,
    request: &PathInput<'a>,
) -> Result<BorrowedPathPlan<'a>, RejectReason> {
    unmetered(resolve(graph, request, |_, _| Ok(()))).map_err(RejectReason::from)
}

#[test]
fn routing_uses_outer_keys_and_latest_capacity_after_explicit_preference() {
    let from = MaterialLedgerId::site("start");
    let to = MaterialLedgerId::site("end");
    let mut graph = Graph::default();
    graph.add("a-first", "start", "mid-a", 100, 1);
    graph.add("a-last", "mid-a", "end", 100, 1);
    graph.add("b-first", "start", "mid-b", 100, 1);
    graph.add("b-last", "mid-b", "end", 100, 1);
    let mut request = transfer(&from, &to);
    let initial = plan(&graph, &request).ok().unwrap();
    assert_eq!(
        initial.route_ids().collect::<Vec<_>>(),
        ["a-first", "a-last"]
    );
    assert_eq!(initial.kind, "ingot");
    assert_eq!(initial.distance_km, 200);
    assert_eq!(initial.tariff, 8);

    let requested = ["b-first".into(), "b-last".into()];
    request.route_ids = &requested;
    let explicit = plan(&graph, &request).ok().unwrap();
    assert_eq!(
        explicit.route_ids().collect::<Vec<_>>(),
        ["b-first", "b-last"]
    );
    assert_eq!(explicit.reroute_count, 0);
    graph.latest_capacity.insert("b-last".into(), 9);
    let rerouted = plan(&graph, &request).ok().unwrap();
    assert_eq!(
        rerouted.route_ids().collect::<Vec<_>>(),
        ["a-first", "a-last"]
    );
    assert_eq!(rerouted.reroute_count, 1);
    assert_eq!(graph.rows["b-last"].reserved_capacity_units, 0);

    request.auto_reroute = false;
    assert!(
        matches!(plan(&graph, &request), Err(RejectReason::RuleDenied { notes })
        if notes == ["requested logistics path is unavailable or at capacity"])
    );
    request.legacy_id = Some("missing-route");
    assert!(
        matches!(plan(&graph, &request), Err(RejectReason::RuleDenied { notes })
        if notes == ["logistics route not found: route_id=missing-route"])
    );
}

#[test]
fn admitted_frame_can_accept_a_later_arrival_after_the_search_cap() {
    let from = MaterialLedgerId::site("start");
    let to = MaterialLedgerId::site("end");
    let mut graph = Graph::default();
    graph.add("a-enter", "start", "mid", 0, 0);
    graph.add("a-leave", "mid", "end", 0, 0);
    graph.add("b-direct", "start", "end", 100, 0);
    let input = transfer(&from, &to);
    let mut search = Search {
        input: &input,
        kind: input.kind.trim(),
        rejected_path: None,
        searches: MAX_PATH_SEARCHES - 1,
        best: None,
    };
    unmetered(search.explore(&graph, &from, &mut RoutePath::empty(), &mut |_, _| Ok(())));
    let (path, cost) = search.best.unwrap();
    assert_eq!(search.searches, MAX_PATH_SEARCHES + 1);
    assert_eq!(path.first().unwrap().id, "b-direct");
    assert_eq!(cost.distance_km, 100);
}

#[test]
fn routing_keeps_cost_overflow_precedence_and_the_selected_distance() {
    let from = MaterialLedgerId::site("start");
    let to = MaterialLedgerId::site("end");
    let mut graph = Graph::default();
    graph.add("a-overflow", "start", "end", 0, i64::MAX);
    graph.add("b-shorter", "start", "end", 10_001, 0);
    graph.add("c-longer", "start", "end", 10_201, 0);
    let mut input = transfer(&from, &to);
    assert!(matches!(
        plan(&graph, &input),
        Err(RejectReason::MaterialTransferDistanceExceeded {
            distance_km: 10_001,
            max_distance_km: 10_000
        })
    ));

    let overflowing = ["a-overflow".into()];
    input.route_ids = &overflowing;
    assert!(
        matches!(plan(&graph, &input), Err(RejectReason::RuleDenied { notes })
        if notes == ["no available logistics path to destination"])
    );

    graph.add("zero", "start", "end", 0, 2);
    input.route_ids = &[];
    input.legacy_id = Some("zero");
    let zero = plan(&graph, &input).ok().unwrap();
    assert_eq!(zero.route_ids().collect::<Vec<_>>(), ["zero"]);
    assert_eq!((zero.distance_km, zero.tariff), (0, 8));

    input.legacy_id = None;
    input.auto_reroute = false;
    let direct = plan(&graph, &input).ok().unwrap();
    assert_eq!(direct.kind, " InGot ");
    assert_eq!(direct.route_ids().count(), 0);
    assert_eq!(direct.tariff, 0);
}

#[test]
fn route_search_meters_repeated_scans_and_propagates_cancellation() {
    let from = MaterialLedgerId::site("start");
    let to = MaterialLedgerId::site("end");
    let mut graph = Graph::default();
    graph.add("a-direct", "start", "end", 100, 1);
    graph.add("b-enter", "start", "mid", 0, 0);
    graph.add("c-leave", "mid", "end", 0, 0);
    let input = transfer(&from, &to);
    let mut signals = 0;
    let success = unmetered(resolve(&graph, &input, |_, _| {
        signals += 1;
        Ok(())
    }));
    let selected = success.ok().unwrap();
    assert_eq!(
        selected.route_ids().collect::<Vec<_>>(),
        ["b-enter", "c-leave"]
    );
    assert!(signals > graph.rows.len());

    #[derive(Debug, PartialEq, Eq)]
    struct Cancelled;
    let mut remaining = signals - 1;
    let stopped = resolve(&graph, &input, |_, _| {
        remaining = remaining.checked_sub(1).ok_or(Cancelled)?;
        Ok(())
    });
    assert!(matches!(stopped, Err(Cancelled)));
    assert_eq!(graph.rows["a-direct"].reserved_capacity_units, 0);
}
