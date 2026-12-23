//! Original plain WorldState codec is the independent clone/apply oracle.
use super::*;
use crate::agent_state::AgentState;
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};

fn instance(id: &str, version: &str) -> ModuleInstanceState {
    ModuleInstanceState {
        instance_id: id.into(),
        module_id: "module".into(),
        module_version: version.into(),
        wasm_hash: "hash".into(),
        owner_agent_id: "owner".into(),
        install_target: ModuleInstallTarget::LocationInfrastructure {
            location_id: "site".into(),
        },
        active: true,
        installed_at: 17,
    }
}
fn freeze(version: &str) -> ModuleAdmissionFreeze {
    ModuleAdmissionFreeze {
        module_id: "module".into(),
        module_version: version.into(),
        wasm_hash: "hash".into(),
        rollback_proposal_id: 23,
        source_release_request_id: Some(29),
        reason: "rollback_stop_new_admission".into(),
    }
}
fn fields<'a>(
    instances: &'a [(&'a str, &'a ModuleInstanceState)],
    targets: &'a [(&'a str, &'a ModuleInstallTarget)],
    owners: &'a [(&'a str, &'a str)],
    freezes: &'a [(&'a str, &'a ModuleAdmissionFreeze)],
) -> TickModuleStateFields<'a> {
    TickModuleStateFields {
        review: None,
        market: None,
        instances,
        targets,
        artifact_owners: owners,
        admission_freezes: freezes,
        next_instance_id: u64::MAX,
    }
}
fn codecs_match(projection: &WorldStateProjection<'_>, expected: &WorldState) {
    assert_eq!(
        serde_json::to_vec(projection).unwrap(),
        serde_json::to_vec(expected).unwrap()
    );
    let actual = serde_cbor::to_vec(projection).unwrap();
    assert_eq!(actual, serde_cbor::to_vec(expected).unwrap());
    let decoded: WorldState = serde_cbor::from_slice(&actual).unwrap();
    assert_eq!(
        &decoded, expected,
        "declared CBOR field count must equal actual fields"
    );
}

#[test]
fn complete_module_projection_matches_clone_apply_with_outer_keys_and_metadata() {
    let mut base = WorldState::default();
    base.module_instances
        .insert("removed".into(), instance("old-embedded", "v1"));
    base.installed_module_targets
        .insert("old-target".into(), ModuleInstallTarget::SelfAgent);
    base.module_artifact_owners
        .insert("old-hash".into(), "old-owner".into());
    base.module_admission_freezes
        .insert("old-freeze".into(), freeze("v1"));
    base.next_module_instance_id = 7;
    let original = serde_cbor::to_vec(&base).unwrap();
    let mut expected = base.clone();
    expected.module_instances.clear();
    expected
        .module_instances
        .insert("outer-a".into(), instance("embedded-z", "v2"));
    expected
        .module_instances
        .insert("outer-z".into(), instance("embedded-a", "v3"));
    expected.installed_module_targets.clear();
    expected.installed_module_targets.insert(
        "module".into(),
        ModuleInstallTarget::LocationInfrastructure {
            location_id: "new-site".into(),
        },
    );
    expected.module_artifact_owners.clear();
    expected
        .module_artifact_owners
        .insert("hash-α".into(), "owner\n\"".into());
    expected.module_admission_freezes.clear();
    expected
        .module_admission_freezes
        .insert("new-freeze".into(), freeze("v2"));
    expected.next_module_instance_id = u64::MAX;
    let instances: Vec<_> = expected
        .module_instances
        .iter()
        .map(|(key, value)| (key.as_str(), value))
        .collect();
    let targets: Vec<_> = expected
        .installed_module_targets
        .iter()
        .map(|(key, value)| (key.as_str(), value))
        .collect();
    let owners: Vec<_> = expected
        .module_artifact_owners
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let freezes: Vec<_> = expected
        .module_admission_freezes
        .iter()
        .map(|(key, value)| (key.as_str(), value))
        .collect();
    let projection = WorldStateProjection::borrowed(&base)
        .with_tick_module_fields(fields(&instances, &targets, &owners, &freezes));
    codecs_match(&projection, &expected);
    assert_eq!(serde_cbor::to_vec(&base).unwrap(), original);
}

#[test]
fn first_freeze_and_removal_of_last_freeze_replace_the_original_presence_bit() {
    let initial_state = WorldState::default();
    for had_freeze in [false, true] {
        let mut base = initial_state.clone();
        if had_freeze {
            base.module_admission_freezes
                .insert("old".into(), freeze("v1"));
        }
        let mut expected = base.clone();
        expected.module_admission_freezes.clear();
        if !had_freeze {
            expected
                .module_admission_freezes
                .insert("first".into(), freeze("v2"));
        }
        expected.next_module_instance_id = u64::MAX;
        let freezes: Vec<_> = expected
            .module_admission_freezes
            .iter()
            .map(|(key, value)| (key.as_str(), value))
            .collect();
        let projection = WorldStateProjection::borrowed(&base).with_tick_module_fields(fields(
            &[],
            &[],
            &[],
            &freezes,
        ));
        codecs_match(&projection, &expected);
        let json = serde_json::to_value(&projection).unwrap();
        assert_eq!(json.get("module_admission_freezes").is_some(), !had_freeze);
    }
}

#[test]
fn empty_selected_maps_remove_base_entries_without_fallback() {
    let mut base = WorldState::default();
    base.module_instances
        .insert("base".into(), instance("id", "v1"));
    base.installed_module_targets
        .insert("base".into(), ModuleInstallTarget::SelfAgent);
    base.module_artifact_owners
        .insert("base".into(), "owner".into());
    base.module_admission_freezes
        .insert("base".into(), freeze("v1"));
    let mut expected = base.clone();
    expected.module_instances.clear();
    expected.installed_module_targets.clear();
    expected.module_artifact_owners.clear();
    expected.module_admission_freezes.clear();
    expected.next_module_instance_id = u64::MAX;
    let projection =
        WorldStateProjection::borrowed(&base).with_tick_module_fields(fields(&[], &[], &[], &[]));
    codecs_match(&projection, &expected);
}

#[test]
fn each_module_map_rejects_unsorted_and_duplicate_outer_keys_before_serializing() {
    let state = WorldState::default();
    let instance = instance("embedded", "v1");
    let target = ModuleInstallTarget::SelfAgent;
    let freeze = freeze("v1");
    for duplicate in [false, true] {
        let keys = if duplicate {
            ["same", "same"]
        } else {
            ["z", "a"]
        };
        let instances = [(keys[0], &instance), (keys[1], &instance)];
        let targets = [(keys[0], &target), (keys[1], &target)];
        let owners = [(keys[0], "owner"), (keys[1], "owner")];
        let freezes = [(keys[0], &freeze), (keys[1], &freeze)];
        for index in 0..4 {
            let mut fields = fields(&[], &[], &[], &[]);
            match index {
                0 => fields.instances = &instances,
                1 => fields.targets = &targets,
                2 => fields.artifact_owners = &owners,
                _ => fields.admission_freezes = &freezes,
            }
            let projection = WorldStateProjection::borrowed(&state).with_tick_module_fields(fields);
            assert!(
                serde_json::to_vec(&projection)
                    .unwrap_err()
                    .to_string()
                    .contains("tick module field keys must be strictly ordered")
            );
            assert!(serde_cbor::to_vec(&projection).is_err());
        }
    }
}

#[test]
fn module_fields_reject_both_legacy_overlays_and_compose_with_existing_tick_fields() {
    let mut state = WorldState::default();
    state.agents.insert(
        "actor".into(),
        AgentCell::new(AgentState::new("actor", GeoPos::new(1, 2, 3)), 0),
    );
    let event = DomainEvent::ModuleInstalled {
        installer_agent_id: "actor".into(),
        instance_id: "installed".into(),
        module_id: "module".into(),
        module_version: "v1".into(),
        wasm_hash: "hash".into(),
        install_target: ModuleInstallTarget::SelfAgent,
        active: true,
        proposal_id: 1,
        manifest_hash: "manifest".into(),
        fee_kind: ResourceKind::Electricity,
        fee_amount: 0,
    };
    let legacy = state.prepare_module_instance_event(&event, 1).unwrap();
    let fields = fields(&[], &[], &[], &[]);
    let projection = WorldStateProjection::borrowed(&state)
        .with_module_instance_overlay(&legacy)
        .with_tick_module_fields(fields);
    assert!(
        serde_json::to_vec(&projection)
            .unwrap_err()
            .to_string()
            .contains("conflicting tick module field projections")
    );
    let market_event = DomainEvent::ModuleArtifactBidCancelled {
        bidder_agent_id: "actor".into(),
        wasm_hash: "hash".into(),
        order_id: 1,
        reason: "cancelled".into(),
    };
    let market =
        module_marketplace_transition::PreparedModuleMarketplace::new(&state, &market_event);
    let projection = WorldStateProjection::borrowed(&state)
        .with_module_marketplace_overlay(&market)
        .with_tick_module_fields(fields);
    assert!(
        serde_cbor::to_vec(&projection)
            .unwrap_err()
            .to_string()
            .contains("conflicting tick module field projections")
    );
    let state = WorldState::default();
    let mut expected = state.clone();
    expected.time = 9;
    expected.next_module_instance_id = u64::MAX;
    let projection = WorldStateProjection::borrowed(&state)
        .with_tick_overlay(TickStateOverlay {
            time: 9,
            agents: &[],
            materials: None,
            factories: None,
        })
        .with_tick_module_fields(fields);
    codecs_match(&projection, &expected);
}

#[test]
fn tick_review_rejects_a_second_release_projection() {
    let state = WorldState::default();
    let review = module_release_transition::TickReview::default();
    let mut input = fields(&[], &[], &[], &[]);
    input.review = Some(&review);
    let hot = module_release_transition::PreparedModuleRelease::new(&state, Default::default());
    let projection = WorldStateProjection::borrowed(&state)
        .with_module_release_overlay(&hot)
        .with_tick_module_fields(input);
    assert!(serde_cbor::to_vec(&projection).is_err());
    assert!(serde_json::to_vec(&projection).is_err());
}
