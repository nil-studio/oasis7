//! Actual original routing/error oracle; not a full tick or worker-success claim.
use super::*;
use crate::world::capability_authorization_command_stage::ModuleBusinessFailureView;
use crate::world::paged_actions::tests::{bootstrap, limits, pages, parent, quota, work};
use crate::{DomainEvent, World, WorldEvent, WorldEventBody};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleCallFailure, ModuleCallRequest, ModuleKind, ModuleLimits, ModuleManifest, ModuleOutput,
    ModuleRecord, ModuleRegistry, ModuleRole, ModuleSandbox, ModuleSubscription,
};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{path::Path, sync::atomic::AtomicBool};
struct MustNotCall;
impl ModuleSandbox for MustNotCall {
    fn call(&mut self, _: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        panic!("no artifact or matching invocation may call provider");
    }
}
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

#[test]
fn event_route_matches_original_empty_prepare_failure_and_missing_artifact_failure_audit() {
    for case in 0..4 {
        let mut world = World::new();
        world.state.time = 99;
        world.next_event_id = u64::MAX;
        if case != 0 {
            let mut manifest = manifest();
            manifest.subscriptions = vec![ModuleSubscription {
                event_kinds: vec![if case == 3 { "not.this.event" } else { "*" }.into()],
                action_kinds: Vec::new(),
                stage: None,
                filters: (case == 2).then(|| serde_json::json!({"unknown-filter-shape":true})),
            }];
            world
                .module_registry
                .active
                .insert(manifest.module_id.clone(), manifest.version.clone());
            world.module_registry.records.insert(
                ModuleRegistry::record_key(&manifest.module_id, &manifest.version),
                ModuleRecord {
                    manifest,
                    registered_at: 0,
                    registered_by: "root".into(),
                    audit_event_id: None,
                },
            );
        }
        let source = WorldEvent {
            id: 7,
            time: 13,
            caused_by: None,
            body: WorldEventBody::Domain(DomainEvent::FactoryDurabilityChanged {
                factory_id: "factory".into(),
                previous_durability_ppm: 700_000,
                durability_ppm: 699_000,
                reason: "depreciation_tick".into(),
            }),
        };
        let mut hot = world.clone();
        let expected = hot.route_event_to_modules(&source, &mut MustNotCall);
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let p = pages(&memory);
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
            IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
        let base = &owner.state().world;
        let mut stage = TrustedCommandStage::new_indexed(base, &control).unwrap();
        let read_stock = |_: &str| -> Result<
            Option<&oasis7_agent_api::world_resource::ResourceStock>,
            PagedActionError,
        > {
            panic!("artifact/prepare/selection must precede stock access");
        };
        let sources = EventRouteSources {
            selection: ModuleSelectionSources {
                registry: &base.module_registry,
                instances: &base.state.module_instances,
                installed_targets: &base.state.installed_module_targets,
            },
            modules: PaidModuleSources {
                registry: &base.module_registry,
                world_manifest: &base.manifest,
                artifacts: &base.module_artifact_bytes,
                artifact_owners: &base.state.module_artifact_owners,
                capabilities: base.capabilities(),
                policies: base.policies(),
                treasury: &base.state.resources,
                read_stock: &read_stock,
            },
        };
        let paid = control
            .with_io(|_, _, _, ctx| ctx.clone_tick_event_graph(&source, 8 << 20))
            .unwrap();
        let cancelled = AtomicBool::new(false);
        let mut worker = RawCommandWorker {
            executable: WorkerExecutableV1::FixturePath(Path::new("not-called-event-route-worker")),
            limits: WorkerLimitsV1 {
                address_space_bytes: 1 << 20,
                max_request_bytes: 1 << 20,
                max_output_bytes: 1 << 20,
                wall_time_ms: 1000,
            },
            cancelled: &cancelled,
            maximum_owned: 8 << 20,
        };
        let result = run_event_route(
            &mut stage,
            &control,
            &sources,
            EventRouteRequest {
                source: paid,
                product_validation_event_id_era: None,
                maximum: 8 << 20,
            },
            &mut worker,
        );
        match (expected, result) {
            (Ok(expected), Ok(actual)) => {
                assert_eq!(actual, expected);
                assert_eq!(actual, 0);
            }
            (
                Err(expected @ crate::WorldError::ModuleChangeInvalid { .. }),
                Err(EventRouteFailure::Business(actual)),
            ) => {
                assert_eq!(actual.world_error(), &expected);
                assert!(hot.journal.events.is_empty());
            }
            (
                Err(crate::WorldError::ModuleCallFailed { .. }),
                Err(EventRouteFailure::Vm(actual)),
            ) => {
                let expected = hot.journal.events.last().expect("Hot outer failure audit");
                assert_eq!(actual.audit.value(), expected);
                assert_eq!(actual.audit.value().time, 99);
                assert_ne!(actual.audit.value().time, source.time);
                let WorldEventBody::ModuleCallFailed(failure) = &expected.body else {
                    panic!("failure body");
                };
                assert_eq!(actual.error.failure(), failure);
                assert!(actual.audit.uses_budget(&memory));
            }
            _ => panic!(
                "paid post-event route differs from original error/success domain case {case}"
            ),
        }
        if case == 1 || case == 2 {
            control.with_io(|tx, _, _, ctx| {
                assert!(ctx.is_poisoned());
                assert!(tx.contribute(|_| Ok::<_, PagedActionError>(())).is_err());
            });
        }
        assert!(owner.state().world.journal.events.is_empty());
    }
}
