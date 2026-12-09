//! Original complete context/payload bytes for real event-route input owners.
use super::*;
use crate::world::paged_actions::tests::{
    bootstrap, limits, owner_world, pages, parent, quota, work,
};
use crate::{DomainEvent, World, WorldEvent, WorldEventBody};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleCallCaller, ModuleCallInput, ModuleCallOrigin, ModuleContext, ModuleKind, ModuleLimits,
    ModuleRole,
};
use oasis7_world_state::control_page_cbor::{ModuleStateUpdateParts, WorldEventBodyParts};
use oasis7_world_state::util::{hash_json, to_canonical_cbor};
fn manifest() -> ModuleManifest {
    ModuleManifest {
        module_id: "rule-module".into(),
        name: "rule-module".into(),
        version: "rule-version".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Rule,
        wasm_hash: "missing-rule-artifact".into(),
        interface_version: "wasm-1".into(),
        exports: vec!["run".into()],
        subscriptions: vec![],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: ModuleLimits::default(),
    }
}

fn expected(
    world: &World,
    manifest: &ModuleManifest,
    source: &WorldEvent,
    era: Option<u64>,
    state: Option<Vec<u8>>,
) -> Vec<u8> {
    let trace = match era {
        Some(era) if era != 0 => format!("event-era-{era}-{}-instance-界", source.id),
        _ => format!("event-{}-instance-界", source.id),
    };
    to_canonical_cbor(&ModuleCallInput {
        ctx: ModuleContext {
            v: "wasm-1".into(),
            module_id: manifest.module_id.clone(),
            trace_id: trace,
            time: source.time,
            origin: ModuleCallOrigin {
                kind: "event".into(),
                id: source.id.to_string(),
            },
            caller: ModuleCallCaller::LegacyUnspecified,
            limits: manifest.limits.clone(),
            stage: Some("post_event".into()),
            world_config_hash: Some(world.current_manifest_hash().unwrap()),
            manifest_hash: Some(hash_json(manifest).unwrap()),
            journal_height: Some(source.id),
            module_version: Some(manifest.version.clone()),
            module_kind: Some(
                if manifest.kind == ModuleKind::Reducer {
                    "reducer"
                } else {
                    "pure"
                }
                .into(),
            ),
            module_role: Some("rule".into()),
        },
        event: Some(to_canonical_cbor(source).unwrap()),
        action: None,
        state,
    })
    .unwrap()
}
#[test]
fn event_input_preserves_event_clock_id_era_trace_and_latest_reducer_state() {
    for kind in [ModuleKind::Pure, ModuleKind::Reducer] {
        for era in [None, Some(0), Some(u64::MAX)] {
            let memory = MemoryBudget::new(128 << 20, 0).unwrap();
            let p = pages(&memory);
            let mut world = World::new();
            world.state.time = 88;
            world
                .state
                .module_states
                .insert("instance-界".into(), vec![1, 2, 3]);
            let owner = bootstrap(world, &p);
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
            let owner = owner
                .bootstrap_effects(&mut p.clone(), &mut ctx)
                .map_err(|(_, error)| error)
                .unwrap();
            drop(ctx);
            let mut q = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
            let mut tx = ExecutionTransaction::begin(
                parent(owner.roots().clone()),
                [8; 32],
                &p,
                &memory,
                limits(),
            )
            .unwrap();
            let mut sink = p.clone();
            let control =
                IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20)
                    .unwrap();
            let mut stage =
                TrustedCommandStage::new_indexed(owner_world(&owner), &control).unwrap();
            let source = WorldEvent {
                id: u64::MAX,
                time: 77,
                caused_by: None,
                body: WorldEventBody::Domain(DomainEvent::MaterialTransferred {
                    transfer_id: None,
                    requester_agent_id: "actor".into(),
                    from_ledger: crate::MaterialLedgerId::world(),
                    to_ledger: crate::MaterialLedgerId::agent("界"),
                    kind: "ore".into(),
                    amount: 3,
                    distance_km: 1,
                    priority: Default::default(),
                    route_id: None,
                }),
            };
            let paid = control
                .with_io(|_, _, _, ctx| ctx.clone_tick_event_graph(&source, 8 << 20))
                .unwrap();
            let mut cache = EventInputCache::new(&paid, &owner_world(&owner).manifest);
            let mut manifest = manifest();
            manifest.kind = kind.clone();
            let input = cache
                .prepare(
                    &stage,
                    &control,
                    EventInputRequest {
                        module_id: &manifest.module_id,
                        instance_id: "instance-界",
                        manifest: &manifest,
                        product_validation_event_id_era: era,
                    },
                    |id, ctx| {
                        ctx.charge_work(1, id.len() as u64)?;
                        Ok(owner_world(&owner)
                            .state
                            .module_states
                            .get(id)
                            .map(Vec::as_slice))
                    },
                    8 << 20,
                )
                .unwrap();
            assert_eq!(
                input.1.as_slice(),
                expected(
                    owner_world(&owner),
                    &manifest,
                    &source,
                    era,
                    (manifest.kind == ModuleKind::Reducer).then(|| vec![1, 2, 3])
                )
                .as_slice()
            );
            drop(input);
            let event_meta = stage.module_event_metadata();
            let update = control
                .with_io(|_, _, _, ctx| {
                    ctx.construct_tick_event_parts(
                        event_meta,
                        WorldEventBodyParts::ModuleStateUpdated(ModuleStateUpdateParts {
                            module_id: "instance-界",
                            trace_id: "updated",
                            state: &[9, 8],
                        }),
                        8 << 20,
                    )
                })
                .unwrap();
            stage.append_indexed_module_event(&control, update).unwrap();
            let cached_event = cache.event_bytes.as_ref().unwrap().as_ptr();
            let input = cache
                .prepare(
                    &stage,
                    &control,
                    EventInputRequest {
                        module_id: &manifest.module_id,
                        instance_id: "instance-界",
                        manifest: &manifest,
                        product_validation_event_id_era: era,
                    },
                    |id, ctx| {
                        ctx.charge_work(1, id.len() as u64)?;
                        Ok(owner_world(&owner)
                            .state
                            .module_states
                            .get(id)
                            .map(Vec::as_slice))
                    },
                    8 << 20,
                )
                .unwrap();
            assert_eq!(cache.event_bytes.as_ref().unwrap().as_ptr(), cached_event);
            assert_eq!(
                input.1.as_slice(),
                expected(
                    owner_world(&owner),
                    &manifest,
                    &source,
                    era,
                    (manifest.kind == ModuleKind::Reducer).then(|| vec![9, 8])
                )
                .as_slice()
            );
        }
    }
}
