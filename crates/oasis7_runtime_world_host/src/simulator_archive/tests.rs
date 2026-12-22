use super::{archive::WorldEvent, kernel_host::WorldKernel};
use oasis7_runtime::World as RuntimeWorld;
use oasis7_simulator::WorldEventKind;

#[test]
fn original_composite_snapshot_extensions_survive_exact_native_split_rejoin() {
    let mut snapshot = WorldKernel::new().snapshot();
    snapshot.runtime_snapshot = Some(RuntimeWorld::new().snapshot());
    snapshot.chain_resource_manifest.world_id = "native-archive-owner".to_string();
    snapshot.chain_resource_manifest.refresh_hashes();
    let json_before = serde_json::to_vec(&snapshot).unwrap();
    let original = snapshot.clone();
    let (pure, extensions) = snapshot.into_kernel_parts();
    let rebuilt = super::persist::WorldSnapshot::from_kernel_parts(pure, extensions);
    assert_eq!(original, rebuilt);
    assert_eq!(serde_json::to_vec(&rebuilt).unwrap(), json_before);
}

#[test]
fn native_composite_event_roundtrip_keeps_rejection_and_host_field() {
    let event = WorldEvent {
        id: 7,
        time: 4,
        kind: WorldEventKind::ActionRejected {
            reason: oasis7_simulator::RejectReason::RuleDenied {
                notes: vec!["native-owner-rejection".to_string()],
            },
        },
        runtime_event: None,
    };
    let json = serde_json::to_vec(&event).unwrap();
    let copy: WorldEvent = serde_json::from_slice(&json).unwrap();
    assert_eq!(event, copy);
    assert_eq!(json, serde_json::to_vec(&copy).unwrap());
}

use super::persist::{PersistError, WorldJournal, WorldSnapshot};
use oasis7_agent_api::world_resource::ChainResourceDelta;
use oasis7_runtime::{Action, World, WorldState};
use oasis7_simulator::GeoPos;

fn runtime_fixture() -> World {
    let mut world = crate::world::new_with_state(WorldState::default());
    world.submit_action(Action::RegisterAgent {
        agent_id: "archive-agent".into(),
        pos: GeoPos::new(10, 20, 30),
    });
    world.step().unwrap();
    world
}

#[test]
fn snapshot_split_rejoin_preserves_nonempty_host_extensions_and_exact_codecs() {
    let mut original = WorldKernel::new().snapshot();
    original.runtime_snapshot = Some(runtime_fixture().snapshot());
    original.player_gameplay = Some(
        serde_json::from_value(serde_json::json!({
            "stage_id": "first_session_loop", "stage_status": "active",
            "execution_state": "accepted", "goal_id": "archive-goal",
            "goal_kind": "create_first_world_feedback", "goal_title": "Goal",
            "objective": "Keep this objective", "progress_detail": "Recorded progress",
            "next_step_hint": "Resume original goal"
        }))
        .unwrap(),
    );
    original.chain_resource_manifest.world_id = "archive-world".into();
    original.chain_resource_manifest.genesis_ref = Some("archive-genesis".into());
    original.chain_resource_manifest.refresh_hashes();
    original.latest_chain_resource_delta = ChainResourceDelta::empty_for_manifest(
        "archive-world",
        original.chain_resource_manifest.manifest_hash.clone(),
        7,
        9,
    );
    let json = serde_json::to_vec(&original).unwrap();
    let cbor = serde_cbor::to_vec(&original).unwrap();
    let (kernel, extensions) = original.clone().into_kernel_parts();
    let native = serde_json::to_value(&kernel).unwrap();
    for key in [
        "runtime_snapshot",
        "player_gameplay",
        "chain_resource_manifest",
        "latest_chain_resource_delta",
    ] {
        assert!(
            native.get(key).is_none(),
            "native kernel must not own {key}"
        );
    }
    assert!(extensions.runtime_snapshot.is_some());
    assert!(extensions.player_gameplay.is_some());
    let restored = WorldSnapshot::from_kernel_parts(kernel, extensions);
    assert_eq!(restored, original);
    assert_eq!(serde_json::to_vec(&restored).unwrap(), json);
    assert_eq!(serde_cbor::to_vec(&restored).unwrap(), cbor);
}

#[test]
fn event_split_rejoin_preserves_original_runtime_event_and_exact_codecs() {
    let world = runtime_fixture();
    let original = WorldEvent {
        id: 7,
        time: 9,
        kind: WorldEventKind::AgentRegistered {
            agent_id: "archive-agent".into(),
            location_id: "origin".into(),
            pos: GeoPos::new(10, 20, 30),
        },
        runtime_event: Some(world.journal().events.last().unwrap().clone()),
    };
    let json = serde_json::to_vec(&original).unwrap();
    let cbor = serde_cbor::to_vec(&original).unwrap();
    let (kernel, runtime) = original.clone().into_kernel_parts();
    assert!(
        serde_json::to_value(&kernel)
            .unwrap()
            .get("runtime_event")
            .is_none()
    );
    assert!(runtime.is_some());
    let restored = WorldEvent::from_kernel_parts(kernel, runtime);
    assert_eq!(restored, original);
    assert_eq!(serde_json::to_vec(&restored).unwrap(), json);
    assert_eq!(serde_cbor::to_vec(&restored).unwrap(), cbor);
}

#[test]
fn native_exports_match_the_kernel_portion_of_the_legacy_archive() {
    let kernel = WorldKernel::new();
    let native = kernel.kernel_snapshot();
    let (archived, _) = kernel.snapshot().into_kernel_parts();
    assert_eq!(native, archived);
    let native_journal = kernel.kernel_journal_snapshot();
    assert_eq!(native_journal.version, kernel.journal_snapshot().version);
    assert_eq!(native_journal.events.len(), kernel.journal().len());
}

#[test]
fn chunk_generation_inputs_are_required_even_when_the_world_uses_defaults() {
    fn check<T>(value: &T)
    where
        T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        let mut current = serde_json::to_value(value).unwrap();
        assert_eq!(
            current["chunk_runtime"],
            serde_json::json!({
                "world_seed": 0,
                "asteroid_fragment_enabled": false,
                "asteroid_fragment_seed_offset": 1,
                "min_fragment_spacing_cm": null
            })
        );
        current["chunk_runtime"]
            .as_object_mut()
            .unwrap()
            .remove("min_fragment_spacing_cm");
        assert_eq!(
            &serde_json::from_value::<T>(current.clone()).unwrap(),
            value
        );
        let cbor = serde_cbor::to_vec(&current).unwrap();
        assert_eq!(&serde_cbor::from_slice::<T>(&cbor).unwrap(), value);

        for field in [
            "world_seed",
            "asteroid_fragment_enabled",
            "asteroid_fragment_seed_offset",
        ] {
            let mut missing = current.clone();
            missing["chunk_runtime"]
                .as_object_mut()
                .unwrap()
                .remove(field)
                .unwrap();
            let cbor = serde_cbor::to_vec(&missing).unwrap();
            let json_error = serde_json::from_value::<T>(missing).unwrap_err();
            let cbor_error = serde_cbor::from_slice::<T>(&cbor).unwrap_err();
            assert!(json_error.to_string().contains(field), "{json_error}");
            assert!(cbor_error.to_string().contains(field), "{cbor_error}");
        }
    }

    let host = WorldKernel::new();
    check(&host.snapshot());
    check(&host.kernel_snapshot());
    check(&host);
    check(&host.state());
    check(&oasis7_simulator::WorldKernel::new());
}

#[test]
fn explicit_zero_offset_and_spacing_survive_chunk_restoration() {
    let settings = oasis7_simulator::ChunkRuntimeConfig {
        world_seed: 37,
        asteroid_fragment_enabled: true,
        asteroid_fragment_seed_offset: 0,
        min_fragment_spacing_cm: Some(0),
    };
    let host = WorldKernel::with_model_and_chunk_runtime(
        Default::default(),
        Default::default(),
        settings.clone(),
    );
    let json = host.snapshot().to_json().unwrap();
    let snapshot = WorldSnapshot::from_json(&json).unwrap();
    let restored = WorldKernel::from_snapshot(snapshot, host.journal_snapshot()).unwrap();
    assert_eq!(restored.kernel_snapshot().chunk_runtime, settings);
    let cbor = serde_cbor::to_vec(&restored).unwrap();
    let direct: WorldKernel = serde_cbor::from_slice(&cbor).unwrap();
    assert_eq!(direct.kernel_snapshot().chunk_runtime, settings);
}

#[test]
fn direct_state_requires_explicit_chunk_and_ttl_in_all_readers() {
    use oasis7_simulator::{KernelState, WorldKernel as NativeKernel};

    let host = WorldKernel::new();
    let state = host.state();
    let native = NativeKernel::from_state(state.clone());
    let json = serde_json::to_vec(&host).unwrap();
    let cbor = serde_cbor::to_vec(&host).unwrap();
    assert_eq!(json, serde_json::to_vec(&state).unwrap());
    assert_eq!(json, serde_json::to_vec(&native).unwrap());
    assert_eq!(cbor, serde_cbor::to_vec(&state).unwrap());
    assert_eq!(cbor, serde_cbor::to_vec(&native).unwrap());
    assert_eq!(state.intel_ttl_ticks, 0);
    assert_eq!(serde_json::from_slice::<WorldKernel>(&json).unwrap(), host);
    assert_eq!(
        serde_cbor::from_slice::<NativeKernel>(&cbor).unwrap(),
        native
    );

    let mut current = serde_json::to_value(&host).unwrap();
    current["chunk_runtime"]
        .as_object_mut()
        .unwrap()
        .remove("min_fragment_spacing_cm");
    assert_eq!(
        serde_json::from_value::<KernelState>(current.clone()).unwrap(),
        state
    );
    let cbor = serde_cbor::to_vec(&current).unwrap();
    assert_eq!(serde_cbor::from_slice::<WorldKernel>(&cbor).unwrap(), host);
    assert_eq!(
        serde_cbor::from_slice::<NativeKernel>(&cbor).unwrap(),
        native
    );
    for field in ["chunk_runtime", "intel_ttl_ticks"] {
        let mut missing = current.clone();
        missing.as_object_mut().unwrap().remove(field).unwrap();
        let cbor = serde_cbor::to_vec(&missing).unwrap();
        assert_simulator_archive_err(
            &serde_json::from_value::<KernelState>(missing.clone()),
            "serde_json::from_value::<KernelState>(missing.clone())",
        );
        assert_simulator_archive_err(
            &serde_json::from_value::<NativeKernel>(missing.clone()),
            "serde_json::from_value::<NativeKernel>(missing.clone())",
        );
        assert_simulator_archive_err(
            &serde_json::from_value::<WorldKernel>(missing),
            "serde_json::from_value::<WorldKernel>(missing)",
        );
        assert_simulator_archive_err(
            &serde_cbor::from_slice::<KernelState>(&cbor),
            "serde_cbor::from_slice::<KernelState>(&cbor)",
        );
        assert_simulator_archive_err(
            &serde_cbor::from_slice::<NativeKernel>(&cbor),
            "serde_cbor::from_slice::<NativeKernel>(&cbor)",
        );
        assert_simulator_archive_err(
            &serde_cbor::from_slice::<WorldKernel>(&cbor),
            "serde_cbor::from_slice::<WorldKernel>(&cbor)",
        );
    }
}

#[test]
fn direct_state_restores_pending_work_and_replays_with_original_sidecar_bytes() {
    let mut base = WorldKernel::new().snapshot();
    base.chunk_runtime.world_seed = 37;
    base.intel_ttl_ticks = 19;
    let world = runtime_fixture();
    let journal = WorldJournal {
        version: oasis7_simulator::JOURNAL_VERSION,
        events: vec![WorldEvent {
            id: 0,
            time: 9,
            kind: WorldEventKind::RuntimeEvent {
                kind: "runtime.fixture".into(),
                domain_kind: Some("original-domain".into()),
            },
            runtime_event: Some(world.journal().events.last().unwrap().clone()),
        }],
    };
    let mut host = WorldKernel::replay_from_snapshot(base, journal.clone()).unwrap();
    host.submit_action(oasis7_simulator::Action::RegisterLocation {
        location_id: "persist".into(),
        name: "Pending location".into(),
        pos: GeoPos::new(1, 2, 3),
        profile: Default::default(),
    });

    // Compare the borrowed writer against the complete owned event layout.
    let native = host.state();
    let complete = oasis7_simulator::KernelState {
        time: native.time,
        config: native.config,
        next_event_id: native.next_event_id,
        next_action_id: native.next_action_id,
        pending_actions: native.pending_actions,
        journal: journal.events,
        model: native.model,
        chunk_runtime: native.chunk_runtime,
        intel_ttl_ticks: native.intel_ttl_ticks,
    };
    let json = serde_json::to_vec(&host).unwrap();
    let cbor = serde_cbor::to_vec(&host).unwrap();
    assert_eq!(json, serde_json::to_vec(&complete).unwrap());
    assert_eq!(cbor, serde_cbor::to_vec(&complete).unwrap());
    let mut restored: WorldKernel = serde_cbor::from_slice(&cbor).unwrap();
    assert_eq!(
        restored,
        serde_json::from_slice::<WorldKernel>(&json).unwrap()
    );
    assert_eq!(restored, host);
    assert_eq!(restored.kernel_snapshot().chunk_runtime.world_seed, 37);
    assert_eq!(restored.intel_ttl_ticks(), 19);
    assert_eq!(restored.pending_actions(), 1);
    host.step().unwrap();
    restored.step().unwrap();
    assert_eq!(restored, host);
    assert_eq!(
        serde_cbor::to_vec(&restored.journal().get(0).unwrap()).unwrap(),
        serde_cbor::to_vec(&complete.journal[0]).unwrap()
    );
}

#[test]
fn native_replay_keeps_original_host_event_bytes_on_archive_rewrite() {
    let world = runtime_fixture();
    let snapshot = WorldKernel::new().snapshot();
    let journal = WorldJournal {
        version: oasis7_simulator::JOURNAL_VERSION,
        events: vec![WorldEvent {
            id: 0,
            time: 9,
            kind: WorldEventKind::RuntimeEvent {
                kind: "runtime.fixture".into(),
                domain_kind: Some("original-domain".into()),
            },
            runtime_event: Some(world.journal().events.last().unwrap().clone()),
        }],
    };
    let json = serde_json::to_vec(&journal).unwrap();
    let cbor = serde_cbor::to_vec(&journal).unwrap();
    let replayed = WorldKernel::replay_from_snapshot(snapshot, journal.clone()).unwrap();
    assert_eq!(replayed.kernel_snapshot().time, 9);
    assert_eq!(
        replayed.kernel_journal_snapshot().events[0].kind,
        journal.events[0].kind
    );
    let restored =
        WorldKernel::from_snapshot(replayed.snapshot(), replayed.journal_snapshot()).unwrap();
    assert_eq!(
        serde_json::to_vec(&restored.journal_snapshot()).unwrap(),
        json
    );
    assert_eq!(
        serde_cbor::to_vec(&restored.journal().archive()).unwrap(),
        cbor
    );
    assert_eq!(
        serde_cbor::to_vec(&restored.journal_snapshot()).unwrap(),
        cbor
    );
}

#[test]
fn host_archive_extensions_survive_pending_actions_and_pre_action_hooks() {
    let world = runtime_fixture();
    let mut snapshot = WorldKernel::new().snapshot();
    snapshot.runtime_snapshot = Some(world.snapshot());
    snapshot.chain_resource_manifest.world_id = "committed-world".into();
    snapshot.chain_resource_manifest.chain_id = "committed-chain".into();
    snapshot.chain_resource_manifest.genesis_ref = Some("original-genesis".into());
    snapshot.chain_resource_manifest.created_at_block_hash = Some("original-block".into());
    snapshot.chain_resource_manifest.refresh_hashes();
    snapshot.latest_chain_resource_delta.commit_block_hash = Some("original-block".into());
    let expected_extensions = snapshot.clone().into_kernel_parts().1;
    let journal = WorldJournal {
        version: oasis7_simulator::JOURNAL_VERSION,
        events: vec![WorldEvent {
            id: 0,
            time: 9,
            kind: WorldEventKind::RuntimeEvent {
                kind: "original-runtime-event".into(),
                domain_kind: None,
            },
            runtime_event: Some(world.journal().events.last().unwrap().clone()),
        }],
    };
    let original_runtime = journal.events[0].runtime_event.clone();
    let mut kernel = WorldKernel::replay_from_snapshot(snapshot, journal).unwrap();
    let hook_called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = hook_called.clone();
    kernel.add_pre_action_rule_hook(move |id, _, view: &WorldKernel| {
        assert_eq!(
            view.journal().get(0).unwrap().runtime_event.cloned(),
            original_runtime
        );
        observed.store(true, std::sync::atomic::Ordering::SeqCst);
        oasis7_simulator::KernelRuleDecision::allow(id)
    });
    kernel.submit_action(oasis7_simulator::Action::RegisterLocation {
        location_id: "host-boundary".into(),
        name: "Host boundary".into(),
        pos: GeoPos::new(0, 0, 0),
        profile: Default::default(),
    });
    assert_eq!(kernel.snapshot().into_kernel_parts().1, expected_extensions);
    kernel.step().unwrap();
    assert!(hook_called.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(kernel.snapshot().into_kernel_parts().1, expected_extensions);
    assert_eq!(
        kernel.journal().len(),
        kernel.kernel_journal_snapshot().events.len()
    );
    assert!(kernel.journal().get(0).unwrap().runtime_event.is_some());
    assert!(kernel.journal().last().unwrap().runtime_event.is_none());
    let encoded = serde_json::to_vec(&kernel).unwrap();
    let restored: WorldKernel = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(serde_json::to_vec(&restored).unwrap(), encoded);
    assert_eq!(restored.journal(), kernel.journal());
    let cbor = serde_cbor::to_vec(&kernel).unwrap();
    let restored: WorldKernel = serde_cbor::from_slice(&cbor).unwrap();
    assert_eq!(serde_cbor::to_vec(&restored).unwrap(), cbor);
}

#[test]
fn restored_snapshot_keeps_external_cut_exactly_through_no_journal_mutations() {
    let mut snapshot = WorldKernel::new().snapshot();
    snapshot.runtime_snapshot = Some(runtime_fixture().snapshot());
    snapshot.player_gameplay = Some(serde_json::from_value(serde_json::json!({
        "stage_id":"first_session_loop", "stage_status":"active", "execution_state":"accepted",
        "goal_id":"retained-goal", "goal_kind":"create_first_world_feedback", "goal_title":"Goal",
        "objective":"Original objective", "progress_detail":"Historical progress", "next_step_hint":"Resume"
    })).unwrap());
    snapshot.chain_resource_manifest.world_id = "external-cut".into();
    snapshot.chain_resource_manifest.created_at_block_hash = Some("original-block".into());
    snapshot.chain_resource_manifest.refresh_hashes();
    let json = serde_json::to_vec(&snapshot).unwrap();
    let cbor = serde_cbor::to_vec(&snapshot).unwrap();
    let mut host =
        WorldKernel::from_snapshot(snapshot, WorldKernel::new().journal_snapshot()).unwrap();
    assert_eq!(serde_json::to_vec(&host.snapshot()).unwrap(), json);
    assert_eq!(serde_cbor::to_vec(&host.snapshot()).unwrap(), cbor);
    let explicit = host.snapshot_with_chain_resource_context(
        oasis7_agent_api::world_resource::ChainResourceDerivationContext::simulator_default(
            host.time(),
        ),
    );
    assert_ne!(explicit.chain_resource_manifest.world_id, "external-cut");
    assert_eq!(explicit.runtime_snapshot, host.snapshot().runtime_snapshot);
    assert_eq!(explicit.player_gameplay, host.snapshot().player_gameplay);
    let ttl = host.kernel_snapshot().intel_ttl_ticks;
    host.set_intel_ttl_ticks(ttl + 1);
    assert_eq!(host.journal().len(), 0);
    host.set_intel_ttl_ticks(ttl);
    assert_eq!(serde_json::to_vec(&host.snapshot()).unwrap(), json);
    assert_eq!(serde_cbor::to_vec(&host.snapshot()).unwrap(), cbor);
}

#[test]
fn default_chain_evidence_refreshes_after_restore_and_replay() {
    let origin = WorldKernel::new().snapshot();
    let journal = WorldKernel::new().journal_snapshot();
    let mut original = WorldKernel::from_snapshot(origin.clone(), journal.clone()).unwrap();
    original.submit_action(oasis7_simulator::Action::RegisterLocation {
        location_id: "new-location".into(),
        name: "New location".into(),
        pos: GeoPos::new(0, 0, 0),
        profile: Default::default(),
    });
    original.step().unwrap();
    let default = original.snapshot_with_chain_resource_context(
        oasis7_agent_api::world_resource::ChainResourceDerivationContext::simulator_default(
            original.time(),
        ),
    );
    assert_eq!(original.snapshot(), default);
    let replay = WorldKernel::replay_from_snapshot(origin, original.journal_snapshot()).unwrap();
    assert_eq!(replay.snapshot(), default);
    let restored =
        WorldKernel::from_snapshot(default.clone(), original.journal_snapshot()).unwrap();
    assert_eq!(restored.snapshot(), default);
}

#[test]
fn journal_view_borrows_native_payload_and_survives_sidecar_tail_append() {
    let original = runtime_fixture();
    let mut host = WorldKernel::new();
    host.submit_action(oasis7_simulator::Action::RegisterLocation {
        location_id: "origin".into(),
        name: "Origin".into(),
        pos: GeoPos::new(0, 0, 0),
        profile: Default::default(),
    });
    host.step().unwrap();
    host.submit_action(oasis7_simulator::Action::RegisterAgent {
        agent_id: "before-restore".into(),
        location_id: "origin".into(),
    });
    host.step().unwrap();
    let mut journal = host.journal_snapshot();
    journal.events[1].runtime_event = Some(original.journal().events.last().unwrap().clone());
    let mut host = WorldKernel::from_snapshot(host.snapshot(), journal.clone()).unwrap();
    let native: &oasis7_simulator::WorldKernel = &host;
    assert!(std::ptr::eq(
        host.journal().get(0).unwrap().kind,
        &native.journal()[0].kind
    ));
    for i in 0..8 {
        host.submit_action(oasis7_simulator::Action::RegisterAgent {
            agent_id: format!("agent-{i}"),
            location_id: "origin".into(),
        });
        host.step().unwrap();
    }
    assert_eq!(host.journal().get(0).unwrap().to_owned(), journal.events[0]);
    assert_eq!(host.journal().get(1).unwrap().to_owned(), journal.events[1]);
    assert!(host.journal().get(0).unwrap().runtime_event.is_none());
    assert!(host.journal().get(1).unwrap().runtime_event.is_some());
    assert!(
        host.journal()
            .iter()
            .skip(2)
            .all(|event| event.runtime_event.is_none())
    );
    let owned = host.journal_snapshot();
    assert_eq!(
        serde_json::to_vec(&host.journal()).unwrap(),
        serde_json::to_vec(&owned.events).unwrap()
    );
    assert_eq!(
        serde_cbor::to_vec(&host.journal()).unwrap(),
        serde_cbor::to_vec(&owned.events).unwrap()
    );
    assert_eq!(
        host.journal()
            .iter()
            .map(|e| e.to_owned())
            .collect::<Vec<_>>(),
        owned.events
    );
}

#[test]
fn invalid_journal_version_precedes_short_prefix_error_in_restore_and_replay() {
    let mut snapshot = WorldKernel::new().snapshot();
    snapshot.journal_len = 1;
    let mut journal = WorldKernel::new().journal_snapshot();
    journal.version = u32::MAX;
    for result in [
        WorldKernel::from_snapshot(snapshot.clone(), journal.clone()),
        WorldKernel::replay_from_snapshot(snapshot.clone(), journal.clone()),
    ] {
        assert!(
            matches!(result, Err(PersistError::UnsupportedVersion { kind, version: u32::MAX, .. }) if kind == "journal")
        );
    }
}

fn assert_simulator_archive_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: &str,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
