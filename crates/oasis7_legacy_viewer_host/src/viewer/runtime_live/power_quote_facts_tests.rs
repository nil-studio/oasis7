use super::super::mapping::runtime_state_to_simulator_model;
use super::*;
use crate::models::AgentState;
use crate::runtime::{AgentCell, WorldState};
use oasis7_simulator::{RejectReason, WorldKernel as NativeKernel};

fn state() -> WorldState {
    let mut state = WorldState::default();
    for (id, x, level) in [("buyer", 0, 1), ("seller", 0, 15), ("remote", 5, 2)] {
        let mut agent = AgentState::new(id, GeoPos::new(x, 0, 0));
        agent
            .resources
            .set(ResourceKind::Electricity, level)
            .unwrap();
        state.agents.insert(id.into(), AgentCell::new(agent, 0));
    }
    state
}

fn owner(id: &str) -> ResourceOwner {
    ResourceOwner::Agent {
        agent_id: id.into(),
    }
}

#[test]
fn trade_projects_only_the_pair_and_preserves_rejection_order() {
    let state = state();
    let before = state.clone();
    let sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Script);
    let mut config = WorldConfig::default();
    config.power.dynamic_price_enabled = false;
    let model = runtime_state_to_simulator_model(&state, &sidecar, None);
    let kernel = NativeKernel::with_model(config.clone(), model);
    let seller = owner("seller");
    for (id, amount, price) in [
        ("buyer", 10, 3),
        ("buyer", 16, 3),
        ("remote", 16, 3),
        ("missing", 0, 3),
        ("missing", 1, 3),
        ("missing", 1, -2),
    ] {
        let buyer = owner(id);
        let facts = RuntimePowerFacts::new(&state, &sidecar, None, &config, "seller", Some(id));
        assert!(facts.locations.is_empty());
        assert_eq!(facts.agents.len(), if id == "missing" { 1 } else { 2 });
        let view = facts.view();
        let sale = view.quote_power_sale(&seller, &buyer, amount, price);
        let purchase = view.quote_power_survival(&buyer, &seller, amount, price);
        assert_eq!(
            sale,
            kernel.quote_power_sale(&seller, &buyer, amount, price)
        );
        assert_eq!(
            purchase,
            kernel.quote_power_survival(&buyer, &seller, amount, price)
        );
        match (id, amount, price) {
            ("buyer", 10, _) => {
                assert_eq!(sale.unwrap().expected_revenue, 30);
                assert_eq!(purchase.unwrap().price_or_time_cost, 30);
            }
            ("buyer", 16, _) => assert!(matches!(
                sale,
                Err(RejectReason::InsufficientResource { available: 15, .. })
            )),
            ("remote", _, _) => assert!(matches!(
                purchase,
                Err(RejectReason::AgentsNotCoLocated { .. })
            )),
            ("missing", 0, _) => {
                assert_eq!(sale, Err(RejectReason::InvalidAmount { amount: 0 }));
                assert!(matches!(purchase, Err(RejectReason::AgentNotFound { .. })));
            }
            ("missing", _, -2) => {
                assert_eq!(purchase, Err(RejectReason::InvalidAmount { amount: -2 }))
            }
            _ => assert!(matches!(sale, Err(RejectReason::AgentNotFound { .. }))),
        }
    }
    assert_eq!(state, before);
}

#[test]
fn dynamic_quotes_use_the_sanitized_market_band() {
    let state = state();
    let sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Script);
    let mut config = WorldConfig::default();
    config.power.dynamic_price_enabled = true;
    config.power.market_price_min_per_pu = 4;
    config.power.market_price_max_per_pu = 1;
    config.power.market_price_band_bps = 0;
    let facts = RuntimePowerFacts::new(&state, &sidecar, None, &config, "buyer", Some("seller"));
    let view = facts.view();
    let buyer = owner("buyer");
    let seller = owner("seller");
    let purchase = view.quote_power_survival(&buyer, &seller, 2, 0).unwrap();
    assert_eq!(purchase.price_per_pu, 4);
    assert!(matches!(
        view.quote_power_sale(&seller, &buyer, 2, 9),
        Err(RejectReason::RuleDenied { .. })
    ));
}

#[test]
fn harvest_borrows_seed_and_includes_runtime_only_sources_without_writes() {
    let state = state();
    let mut config = WorldConfig::default();
    config.physics.radiation_floor = 0;
    config.physics.max_harvest_per_tick = 3;
    let mut seed = WorldModel::default();
    let pos = GeoPos::new(0, 0, 0);
    seed.agents
        .insert("buyer".into(), Agent::new("buyer", "home", pos));
    seed.locations
        .insert("home".into(), Location::new("home", "Home", pos));
    let mut runtime_seed = WorldModel::default();
    let mut source = Location::new("source", "Source", GeoPos::new(5, 0, 0));
    source.profile.radiation_emission_per_tick = 7;
    source.profile.radius_cm = 10;
    runtime_seed.locations.insert("source".into(), source);
    let before = (state.clone(), seed.clone());
    let buyer = owner("buyer");
    for with_source in [false, true] {
        let mut sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Script);
        if with_source {
            sidecar = sidecar.with_runtime_seed_model(runtime_seed.clone().into());
        }
        let model = runtime_state_to_simulator_model(&state, &sidecar, Some(&seed));
        let kernel = NativeKernel::with_model(config.clone(), model);
        let facts = RuntimePowerFacts::new(&state, &sidecar, Some(&seed), &config, "buyer", None);
        assert_eq!(facts.agents.len(), 1);
        assert!(matches!(
            facts.locations.get("home"),
            Some(Cow::Borrowed(_))
        ));
        let view = facts.view();
        assert_eq!(
            view.quote_harvest_radiation_survival(&buyer, 0),
            Err(RejectReason::InvalidAmount { amount: 0 })
        );
        let harvest = view.quote_harvest_radiation_survival(&buyer, 9);
        assert_eq!(harvest, kernel.quote_harvest_radiation_survival(&buyer, 9));
        if with_source {
            assert_eq!(harvest.unwrap().power_gain_estimate, 3);
        } else {
            assert_eq!(
                harvest,
                Err(RejectReason::RadiationUnavailable {
                    location_id: "home".into()
                })
            );
        }
    }
    assert_eq!((state, seed), before);
}
