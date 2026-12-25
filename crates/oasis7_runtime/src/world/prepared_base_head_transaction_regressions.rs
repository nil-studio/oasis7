use super::super::{WorldEvent, WorldEventBody};
use super::capability_authorization_command_stage::TrustedCommandStage;
use super::{World, WorldError};
use crate::{CapabilityEffectReceiptLink, CapabilityGrant};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_wasm_abi::{ModuleArtifact, ModuleStateUpdate};
use std::sync::Arc;

fn cache_artifact(wasm_hash: &str, bytes: &'static [u8]) -> ModuleArtifact {
    ModuleArtifact {
        wasm_hash: wasm_hash.to_string(),
        bytes: Arc::from(bytes),
    }
}

fn prepare_empty(
    world: &World,
) -> super::capability_authorization_command_stage::PreparedTrustedCommand {
    let staged = TrustedCommandStage::new(world).expect("stage");
    let state_root = world.current_state_root_hash().expect("state root");
    staged.prepare(state_root).expect("prepare")
}

fn assert_stale_after(label: &str, world: &mut World, mutate: impl FnOnce(&mut World)) {
    let prepared = prepare_empty(world);
    mutate(world);
    let result = prepared.install(world);
    assert!(
        matches!(
            &result,
            Err(WorldError::DistributedValidationFailed { reason })
                if reason == "prepared trusted command base head is stale"
        ),
        "{label}: unexpected install result: {result:?}"
    );
}

#[test]
fn stale_prepared_install_preserves_live_sidecars_and_local_telemetry() {
    let mut world = World::new();
    world
        .module_tick_schedule
        .insert("live-base".to_string(), 3);
    world.capability_authorization_root = "authority-base".to_string();
    world
        .module_cache
        .insert(cache_artifact("cache-base", b"cache-base"));
    world.module_tick_routing_metrics.last_route_duration_ms = 11;
    world.module_tick_routing_metrics.max_route_duration_ms = 17;
    world
        .module_tick_routing_metrics
        .cumulative_route_duration_ms = 29;

    let mut staged = TrustedCommandStage::new(&world).expect("stage");
    staged.schedule_tick("staged-only".to_string(), 7);
    let state_root = world.current_state_root_hash().expect("state root");
    let prepared = staged.prepare(state_root).expect("prepare staged command");

    world
        .module_tick_schedule
        .insert("live-after-prepare".to_string(), 19);
    world.capability_authorization_root = "authority-after-prepare".to_string();
    world
        .module_cache
        .insert(cache_artifact("cache-live", b"cache-live"));
    world.module_tick_routing_metrics.last_route_duration_ms = 101;
    world.module_tick_routing_metrics.max_route_duration_ms = 107;
    world
        .module_tick_routing_metrics
        .cumulative_route_duration_ms = 129;

    let snapshot_before_install = world.snapshot();
    let journal_before_install = world.journal().clone();
    let schedule_before_install = world.module_tick_schedule.clone();
    let authority_before_install = world.capability_authorization_root.clone();
    let cache_before_install = world.module_cache.clone();
    let metrics_before_install = world.module_tick_routing_metrics.clone();

    assert!(matches!(
        prepared.install(&mut world),
        Err(WorldError::DistributedValidationFailed { .. })
    ));

    assert_eq!(world.snapshot(), snapshot_before_install);
    assert_eq!(world.journal(), &journal_before_install);
    assert_eq!(world.module_tick_schedule, schedule_before_install);
    assert_eq!(
        world.capability_authorization_root,
        authority_before_install
    );
    assert_eq!(world.module_cache, cache_before_install);
    assert_eq!(world.module_tick_routing_metrics, metrics_before_install);
}

#[test]
fn stale_head_covers_each_durable_projection_group() {
    let base_world = World::new();
    assert_stale_after("journal", &mut base_world.clone(), |world| {
        world.journal.events.push(WorldEvent {
            id: 1,
            time: world.state.time,
            caused_by: None,
            body: WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                module_id: "journal-drift".to_string(),
                trace_id: "journal-drift-trace".to_string(),
                state: vec![1],
            }),
        });
    });
    assert_stale_after("authorization-root", &mut base_world.clone(), |world| {
        world.capability_authorization_root.push_str("-drift");
    });
    assert_stale_after("legacy-capability", &mut base_world.clone(), |world| {
        world.capabilities.insert(
            "legacy-drift".to_string(),
            CapabilityGrant::allow_all("legacy-drift"),
        );
    });
    assert_stale_after("v2-grant", &mut base_world.clone(), |world| {
        world
            .capability_grants_v2
            .insert("v2-drift".to_string(), serde_json::json!({"v": 1}));
    });
    assert_stale_after("authority", &mut base_world.clone(), |world| {
        world.capability_revocation_state.epoch =
            world.capability_revocation_state.epoch.saturating_add(1);
    });
    assert_stale_after("receipt-link", &mut base_world.clone(), |world| {
        world.capability_effect_receipt_links.insert(
            "link-drift".to_string(),
            CapabilityEffectReceiptLink {
                authorization_receipt_id: "receipt-drift".to_string(),
            },
        );
    });
    assert_stale_after("policy", &mut base_world.clone(), |world| {
        world.scheduler_cursor = Some("policy-drift".to_string());
    });
    assert_stale_after("artifacts", &mut base_world.clone(), |world| {
        world.module_artifacts.insert("artifact-drift".to_string());
    });
    assert_stale_after("artifact-bytes", &mut base_world.clone(), |world| {
        world.module_artifact_bytes.insert(
            "artifact-bytes-drift".to_string(),
            Arc::from(b"artifact-bytes-drift".as_slice()),
        );
    });
    assert_stale_after("state", &mut base_world.clone(), |world| {
        world.state.time = world.state.time.saturating_add(1);
    });
    assert_stale_after("resources", &mut base_world.clone(), |world| {
        world.state.resources.insert(ResourceKind::Data, 1);
    });
    assert_stale_after("allocator", &mut base_world.clone(), |world| {
        world.next_event_id = world.next_event_id.saturating_add(1);
    });
    assert_stale_after("config", &mut base_world.clone(), |world| {
        world.module_limits_max.max_gas ^= 1;
    });
    assert_stale_after("consensus", &mut base_world.clone(), |world| {
        world
            .tick_consensus_authority_source
            .push_str("-consensus-drift");
    });
    assert_stale_after("durable-outbox", &mut base_world.clone(), |world| {
        let hex_digest = "a".repeat(64);
        let record =
            crate::DurableEffectOutboxRecordV1::from_spec(crate::DurableEffectOutboxSpecV1 {
                world_id: "world-drift".to_string(),
                execution_receipt_id: "rcpt-drift".to_string(),
                effect_ordinal: 0,
                effect_kind: "notice.v1".to_string(),
                descriptor_hash: hex_digest.clone(),
                pre_state_root: hex_digest.clone(),
                post_state_root: hex_digest.clone(),
                intent_hash: hex_digest,
                canonical_payload: b"drift".to_vec(),
            })
            .expect("valid outbox record");
        world.durable_effect_outbox.insert(record.key(), record);
    });
    assert_stale_after("escrow-holds", &mut base_world.clone(), |world| {
        let slot = crate::EscrowSlotRecordV1 {
            instance_id: "inst-drift".to_string(),
            escrow_slot_id: "slot-drift".to_string(),
            locked_resources: std::collections::BTreeMap::new(),
            authorized_parties: std::collections::BTreeSet::from(["alice".to_string()]),
            created_at_tick: 1,
            updated_at_tick: 1,
            settled_operation_count: 1,
        };
        world.escrow_holds.insert(slot.key(), slot);
    });
}

#[test]
fn same_head_install_merges_cache_and_preserves_local_telemetry() {
    let mut world = World::new();
    let prepared = prepare_empty(&world);
    world
        .module_cache
        .insert(cache_artifact("live-cache", b"live-cache"));
    world.module_tick_routing_metrics.last_route_duration_ms = 77;
    world.module_tick_routing_metrics.max_route_duration_ms = 88;
    world
        .module_tick_routing_metrics
        .cumulative_route_duration_ms = 99;
    let cache_before = world.module_cache.clone();
    assert!(prepared.install(&mut world).is_ok());
    assert_eq!(world.module_cache, cache_before);
    assert_eq!(world.module_tick_routing_metrics.last_route_duration_ms, 77);
    assert_eq!(world.module_tick_routing_metrics.max_route_duration_ms, 88);
    assert_eq!(
        world
            .module_tick_routing_metrics
            .cumulative_route_duration_ms,
        99
    );
}
