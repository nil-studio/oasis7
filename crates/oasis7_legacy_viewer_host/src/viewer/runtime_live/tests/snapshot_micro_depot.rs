use super::*;

const SNAPSHOT_PLAYER_ID: &str = "player-snapshot";

#[test]
fn compat_snapshot_exposes_micro_depot_facility_state_and_evidence() {
    let _guard = runtime_provider_env_lock().lock().expect("env lock");
    let mut server =
        ViewerRuntimeLiveServer::new(ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal))
            .expect("runtime server");
    let mut model = WorldModel::default();
    model.regional_infrastructure.insert(
        "depot-compat".to_string(),
        oasis7_simulator::RegionalInfrastructure {
            facility_id: "depot-compat".to_string(),
            kind: "micro_depot".to_string(),
            location_id: "loc-compat".to_string(),
            owner: oasis7_simulator::ResourceOwner::Agent {
                agent_id: "agent-0".to_string(),
            },
            owner_claim_id: "claim-compat".to_string(),
            regional_blocker_receipt_id: "blocker-compat".to_string(),
            status: "active".to_string(),
            module_id: "regional.micro_depot".to_string(),
            module_version: "0.2.0".to_string(),
            wasm_hash: "sha256:micro-depot-compat".to_string(),
            entrypoint: "evaluate_quote".to_string(),
            service_radius_cm: 250_000,
            supported_resource_kinds: vec!["data".to_string()],
            measured_supply_schema_version: 2,
            inventory_revision: 7,
            available_units_by_kind: [("data".to_string(), 5)].into_iter().collect(),
            throughput_limit_units_per_epoch: 16,
            throughput_epoch: 11,
            throughput_remaining_units: 13,
            upkeep_paid: true,
            last_proposal_hash: Some("sha256:proposal-compat".to_string()),
            last_receipt_id: Some("receipt-compat".to_string()),
            last_serviced_target_id: None,
        },
    );
    let active = &model.regional_infrastructure["depot-compat"];
    let mut suspended = active.clone();
    suspended.facility_id = "depot-suspended".into();
    suspended.status = "suspended".into();
    suspended.upkeep_paid = false;
    let mut depleted = active.clone();
    depleted.facility_id = "depot-depleted".into();
    depleted.available_units_by_kind.insert("data".into(), 0);
    let mut unrelated = active.clone();
    unrelated.facility_id = "another-facility".into();
    unrelated.kind = "warehouse".into();
    for entry in [suspended, depleted, unrelated] {
        model
            .regional_infrastructure
            .insert(entry.facility_id.clone(), entry);
    }
    let original = model.regional_infrastructure.clone();
    server.seed_model = Some(model.into());

    let snapshot = server.compat_snapshot(Some(SNAPSHOT_PLAYER_ID));
    assert_eq!(snapshot.model.regional_infrastructure, original);
    let gameplay = snapshot
        .player_gameplay
        .as_ref()
        .expect("player gameplay snapshot");
    let facilities = &gameplay.micro_depot_facilities;
    let [facility, depleted, suspended] = facilities.as_slice() else {
        panic!("expected only three micro-depots in facility ID order");
    };
    assert_eq!(depleted.facility_id, "depot-depleted");
    assert_eq!(depleted.status, "depleted");
    assert_eq!(depleted.available_actions, ["reclaim_micro_depot"]);
    assert_eq!(suspended.facility_id, "depot-suspended");
    assert_eq!(suspended.status, "suspended");
    assert_eq!(
        suspended.available_actions,
        ["pay_micro_depot_upkeep", "reclaim_micro_depot"]
    );
    assert_eq!(facility.status, "active");
    assert_eq!(facility.owner_claim_id, "claim-compat");
    assert_eq!(
        facility.available_actions,
        [
            "evaluate_micro_depot_quote",
            "service_micro_depot_repair",
            "service_micro_depot_logistics",
            "suspend_micro_depot",
        ]
    );
    assert_eq!(facility.facility_id, "depot-compat");
    assert_eq!(facility.available_units_by_kind.get("data"), Some(&5));
    assert_eq!(facility.module_id, "regional.micro_depot");
    assert_eq!(facility.module_version, "0.2.0");
    assert_eq!(facility.wasm_hash, "sha256:micro-depot-compat");
    assert_eq!(facility.last_receipt_id.as_deref(), Some("receipt-compat"));
    assert_eq!(
        facility.last_proposal_hash.as_deref(),
        Some("sha256:proposal-compat")
    );

    let kernel =
        crate::simulator::WorldKernel::with_model(server.snapshot_config.clone(), snapshot.model);
    assert_eq!(&kernel.micro_depot_player_facility_snapshots(), facilities);
    let json: crate::simulator::PlayerGameplaySnapshot =
        serde_json::from_slice(&serde_json::to_vec(gameplay).unwrap()).unwrap();
    let cbor: crate::simulator::PlayerGameplaySnapshot =
        serde_cbor::from_slice(&serde_cbor::to_vec(gameplay).unwrap()).unwrap();
    assert_eq!(&json.micro_depot_facilities, facilities);
    assert_eq!(&cbor.micro_depot_facilities, facilities);
}

#[test]
fn empty_model_projects_no_micro_depots() {
    assert!(
        WorldModel::default()
            .micro_depot_player_facility_snapshots()
            .is_empty()
    );
}
