//! Actual paid row contributions and borrowed latest source DATA.
use super::*;
use crate::world::paged_actions::tests::{quota, work};
struct Budget<'a, 'io, C> {
    ctx: &'a mut ControlPageContext<'io, C>,
}
impl<C: FnMut() -> bool> ReadBudget for Budget<'_, '_, C> {
    type Error = PagedActionError;
    fn work(&mut self, v: u64, b: u64) -> Result<(), Self::Error> {
        self.ctx
            .contribute(|ctx| ctx.charge_work(v, b))
            .map_err(Into::into)
    }
    fn invalid(&mut self, r: &'static str) -> Self::Error {
        PagedActionError::Invalid(r)
    }
    fn check_fee(
        &mut self,
        f: &oasis7_proto::memory_budget::MemoryReservation,
    ) -> Result<(), Self::Error> {
        if f.uses_budget(self.ctx.memory_budget()) {
            Ok(())
        } else {
            Err(self.invalid("test foreign fee"))
        }
    }
    fn memory_budget(&self) -> Option<&MemoryBudget> {
        Some(self.ctx.memory_budget())
    }
}
fn instance(id: &str, active: bool) -> ModuleInstanceState {
    ModuleInstanceState {
        instance_id: id.into(),
        module_id: "module".into(),
        module_version: "v1".into(),
        wasm_hash: "hash".into(),
        owner_agent_id: "owner".into(),
        install_target: ModuleInstallTarget::SelfAgent,
        active,
        installed_at: 7,
    }
}
fn record(version: &str) -> ModuleRecord {
    use oasis7_wasm_abi::{ModuleKind, ModuleLimits, ModuleManifest, ModuleRole};
    ModuleRecord {
        manifest: ModuleManifest {
            module_id: "module".into(),
            name: "Module".into(),
            version: version.into(),
            kind: ModuleKind::Reducer,
            role: ModuleRole::Rule,
            wasm_hash: "hash".into(),
            interface_version: "wasm-1".into(),
            exports: vec!["reduce".into()],
            subscriptions: vec![],
            required_caps: vec![],
            abi_contract: Default::default(),
            artifact_identity: None,
            limits: ModuleLimits::default(),
        },
        registered_at: 9,
        registered_by: "owner".into(),
        audit_event_id: Some(11),
    }
}
#[test]
fn module_sources_actual_contributions_match_base_clone_apply_and_borrow_artifacts() {
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1000000, || false).unwrap();
    let mut base = World::new();
    base.module_registry
        .records
        .insert("module@v1".into(), record("v1"));
    base.module_registry
        .active
        .insert("module".into(), "v1".into());
    base.state
        .module_instances
        .insert("outer-z".into(), instance("embedded-a", true));
    base.module_artifact_bytes
        .insert("hash".into(), Arc::from(&[1u8, 2][..]));
    {
        let mut b = Budget { ctx: &mut ctx };
        let bytes = ModuleReadView::base(&base)
            .artifact("hash", &mut b)
            .unwrap()
            .unwrap();
        assert_eq!(bytes.as_ptr(), base.module_artifact_bytes["hash"].as_ptr());
        assert_eq!(Arc::strong_count(&base.module_artifact_bytes["hash"]), 1);
        let Some(ModuleArtifactSource::Shared(shared)) = ModuleReadView::base(&base)
            .artifact_source("hash", &mut b)
            .unwrap()
        else {
            panic!("base must preserve actual Arc source");
        };
        assert!(std::ptr::eq(shared, &base.module_artifact_bytes["hash"]));
        assert_eq!(Arc::strong_count(shared), 1);
    }
    let mut expected = base.clone();
    let mut rows = ModuleRows::new(&base, &mut ctx).unwrap();
    let replacement = record("v2");
    let owned = ctx
        .clone_tick_module_record_graph(&replacement, 1 << 20)
        .unwrap();
    rows.contribute_record("module@v1", None, &mut ctx).unwrap();
    rows.contribute_record("module@v2", Some(owned), &mut ctx)
        .unwrap();
    rows.contribute_active("module", Some("v2"), 1 << 20, &mut ctx)
        .unwrap();
    let inactive = instance("embedded-b", false);
    let owned = ctx
        .clone_tick_module_instance_graph(&inactive, 1 << 20)
        .unwrap();
    rows.contribute_instance("outer-z", Some(owned), &mut ctx)
        .unwrap();
    let target = ModuleInstallTarget::LocationInfrastructure {
        location_id: "site".into(),
    };
    let owned = ctx
        .clone_tick_module_install_target_graph(&target, 1 << 20)
        .unwrap();
    rows.contribute_target("module", Some(owned), &mut ctx)
        .unwrap();
    rows.contribute_artifact("hash", Some(&[8, 9, 10]), 1 << 20, &mut ctx)
        .unwrap();
    rows.contribute_artifact_owner("hash", Some("new-owner"), 1 << 20, &mut ctx)
        .unwrap();
    rows.contribute_next_instance_id(41, &mut ctx).unwrap();
    expected.module_registry.records.remove("module@v1");
    expected
        .module_registry
        .records
        .insert("module@v2".into(), replacement);
    expected
        .module_registry
        .active
        .insert("module".into(), "v2".into());
    expected
        .state
        .module_instances
        .insert("outer-z".into(), inactive);
    expected
        .state
        .installed_module_targets
        .insert("module".into(), target);
    let view = rows.view();
    let mut b = Budget { ctx: &mut ctx };
    assert!(view.record("module@v1", &mut b).unwrap().is_none());
    assert_eq!(
        view.record("module@v2", &mut b).unwrap(),
        expected.module_registry.records.get("module@v2")
    );
    assert_eq!(
        view.instance("outer-z", &mut b).unwrap(),
        expected.state.module_instances.get("outer-z")
    );
    assert_eq!(
        view.target("module", &mut b).unwrap(),
        expected.state.installed_module_targets.get("module")
    );
    assert_eq!(view.active_version("module", &mut b).unwrap(), Some("v2"));
    assert_eq!(
        view.artifact_owner("hash", &mut b).unwrap(),
        Some("new-owner")
    );
    assert_eq!(view.next_instance_id(&mut b).unwrap(), 41);
    let bytes = view.artifact("hash", &mut b).unwrap().unwrap();
    assert_eq!(bytes, [8, 9, 10]);
    assert_eq!(
        bytes.as_ptr(),
        rows.artifacts["hash"].value.as_ref().unwrap().as_ptr()
    );
    let Some(ModuleArtifactSource::Pending(pending)) =
        view.artifact_source("hash", &mut b).unwrap()
    else {
        panic!("latest must preserve pending source");
    };
    assert_eq!(
        pending.as_ptr(),
        rows.artifacts["hash"].value.as_ref().unwrap().as_ptr()
    );
    let mut iter = view.iter_instances(&mut b).unwrap();
    let (key, value) = iter.next(&mut b).unwrap().unwrap();
    assert_eq!(key, "outer-z");
    assert_eq!(value.instance_id, "embedded-b");
    assert!(!value.active);
    assert!(iter.next(&mut b).unwrap().is_none());
    let mut active = view.iter_active(&mut b).unwrap();
    let pair = active.next(&mut b).unwrap().unwrap();
    assert_eq!(pair, ("module", "v2"));
    assert!(active.next(&mut b).unwrap().is_none());
    drop(b);
    rows.contribute_instance("outer-z", None, &mut ctx).unwrap();
    rows.contribute_active("module", None, 1 << 20, &mut ctx)
        .unwrap();
    rows.contribute_target("module", None, &mut ctx).unwrap();
    rows.contribute_artifact("hash", None, 1 << 20, &mut ctx)
        .unwrap();
    rows.contribute_artifact_owner("hash", None, 1 << 20, &mut ctx)
        .unwrap();
    let mut b = Budget { ctx: &mut ctx };
    let view = rows.view();
    assert!(view.instance("outer-z", &mut b).unwrap().is_none());
    assert!(view.active_version("module", &mut b).unwrap().is_none());
    assert!(view.target("module", &mut b).unwrap().is_none());
    assert!(view.artifact("hash", &mut b).unwrap().is_none());
    assert!(view.artifact_owner("hash", &mut b).unwrap().is_none());
    drop(b);
    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}
#[test]
fn module_sources_foreign_pool_and_zero_work_are_errors_not_absence() {
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(8 << 20, 0).unwrap();
    let base = World::new();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1000000, || false).unwrap();
    let rows = ModuleRows::new(&base, &mut ctx).unwrap();
    let mut fq = quota();
    let mut other = ControlPageContext::new(&foreign, &mut fq, work(), 1000000, || false).unwrap();
    assert!(matches!(
        rows.view()
            .instance("missing", &mut Budget { ctx: &mut other }),
        Err(PagedActionError::Invalid("module source owner pool"))
    ));
    assert!(matches!(
        rows.view()
            .artifact_source("missing", &mut Budget { ctx: &mut other }),
        Err(PagedActionError::Invalid("module source owner pool"))
    ));
    let mut limited = work();
    limited.visits_remaining = 0;
    let mut lq = quota();
    let mut low = ControlPageContext::new(&memory, &mut lq, limited, 1000000, || false).unwrap();
    let result = rows
        .view()
        .instance("missing", &mut Budget { ctx: &mut low });
    assert!(result.is_err());
    assert!(low.is_poisoned());
    drop(low);
    drop(other);
    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
    assert_eq!(foreign.used(), 0);
}

#[test]
fn actual_m1_predicate_reads_latest_active_and_inactive_instance_suppression() {
    use crate::world::bootstrap_power::{
        M1StorageMovementEraCheckFailure,
        validate_m1_storage_movement_event_era_from_sources as check,
    };
    use crate::world::module_runtime::ModuleSelectionSources;
    use crate::{M1_STORAGE_POWER_MODULE_ID as ID, M1_STORAGE_POWER_MODULE_VERSION as VERSION};
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let base = World::new();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1000000, || false).unwrap();
    let mut rows = ModuleRows::new(&base, &mut ctx).unwrap();
    rows.contribute_active(ID, Some(VERSION), 1 << 20, &mut ctx)
        .unwrap();
    assert!(matches!(
        check(
            1,
            ModuleSelectionSources {
                modules: rows.view()
            },
            &mut ctx
        ),
        Err(M1StorageMovementEraCheckFailure::RequiresEraZero)
    ));
    let mut inactive = instance("m1-instance", false);
    inactive.module_id = ID.into();
    inactive.module_version = VERSION.into();
    let owned = ctx
        .clone_tick_module_instance_graph(&inactive, 1 << 20)
        .unwrap();
    rows.contribute_instance("outer-m1", Some(owned), &mut ctx)
        .unwrap();
    assert!(
        check(
            1,
            ModuleSelectionSources {
                modules: rows.view()
            },
            &mut ctx
        )
        .is_ok()
    );
    rows.contribute_instance("outer-m1", None, &mut ctx)
        .unwrap();
    assert!(matches!(
        check(
            1,
            ModuleSelectionSources {
                modules: rows.view()
            },
            &mut ctx
        ),
        Err(M1StorageMovementEraCheckFailure::RequiresEraZero)
    ));
    // Era zero reads neither the foreign owner pool nor any cursor/Work.
    let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut fq = quota();
    let mut zero = work();
    zero.visits_remaining = 0;
    let mut exhausted =
        ControlPageContext::new(&foreign, &mut fq, zero, 1000000, || false).unwrap();
    assert!(
        check(
            0,
            ModuleSelectionSources {
                modules: rows.view()
            },
            &mut exhausted
        )
        .is_ok()
    );
    assert!(!exhausted.is_poisoned());
}

#[test]
fn latest_sources_feed_actual_paid_selector_with_hot_clone_apply_oracle() {
    use crate::world::module_runtime::{ModuleSelectionSources, collect_paid_module_invocations};
    use oasis7_wasm_abi::ModuleRegistry;
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1000000, || false).unwrap();
    let mut base = World::new();
    base.module_registry
        .records
        .insert(ModuleRegistry::record_key("module", "v1"), record("v1"));
    base.module_registry
        .active
        .insert("module".into(), "v1".into());
    base.state
        .module_instances
        .insert("outer-a".into(), instance("embedded-z", true));
    let mut suppressed_record = record("v1");
    suppressed_record.manifest.module_id = "suppressed".into();
    base.module_registry.records.insert(
        ModuleRegistry::record_key("suppressed", "v1"),
        suppressed_record,
    );
    base.module_registry
        .active
        .insert("suppressed".into(), "v1".into());
    let mut fallback = record("v1");
    fallback.manifest.module_id = "fallback".into();
    base.module_registry
        .records
        .insert(ModuleRegistry::record_key("fallback", "v1"), fallback);
    base.module_registry
        .active
        .insert("fallback".into(), "v1".into());
    let mut expected = base.clone();
    let mut rows = ModuleRows::new(&base, &mut ctx).unwrap();
    let mut next_record = record("v2");
    next_record.manifest.wasm_hash = "new-artifact-hash".into();
    let key = ModuleRegistry::record_key("module", "v2");
    let paid = ctx
        .clone_tick_module_record_graph(&next_record, 1 << 20)
        .unwrap();
    rows.contribute_record(&key, Some(paid), &mut ctx).unwrap();
    expected.module_registry.records.insert(key, next_record);
    rows.contribute_active("module", Some("v2"), 1 << 20, &mut ctx)
        .unwrap();
    expected
        .module_registry
        .active
        .insert("module".into(), "v2".into());
    let target = ModuleInstallTarget::LocationInfrastructure {
        location_id: "latest-site".into(),
    };
    let mut next = instance("embedded-a", true);
    next.module_version = "v2".into();
    next.wasm_hash = "new-artifact-hash".into();
    next.install_target = target.clone();
    let paid = ctx
        .clone_tick_module_instance_graph(&next, 1 << 20)
        .unwrap();
    rows.contribute_instance("outer-z", Some(paid), &mut ctx)
        .unwrap();
    expected
        .state
        .module_instances
        .insert("outer-z".into(), next);
    rows.contribute_instance("outer-a", None, &mut ctx).unwrap();
    expected.state.module_instances.remove("outer-a");
    let mut inactive = instance("inactive", false);
    inactive.module_id = "suppressed".into();
    let paid = ctx
        .clone_tick_module_instance_graph(&inactive, 1 << 20)
        .unwrap();
    rows.contribute_instance("inactive-outer", Some(paid), &mut ctx)
        .unwrap();
    expected
        .state
        .module_instances
        .insert("inactive-outer".into(), inactive);
    let paid = ctx
        .clone_tick_module_install_target_graph(&target, 1 << 20)
        .unwrap();
    rows.contribute_target("fallback", Some(paid), &mut ctx)
        .unwrap();
    expected
        .state
        .installed_module_targets
        .insert("fallback".into(), target);
    let hot = expected.collect_active_module_invocations().unwrap();
    let paid = collect_paid_module_invocations(
        ModuleSelectionSources {
            modules: rows.view(),
        },
        1 << 20,
        &mut ctx,
    )
    .unwrap_or_else(|_| panic!("latest paid selection"));
    assert_eq!(paid.invocations().len(), hot.len());
    for (actual, expected) in paid.invocations().zip(&hot) {
        assert_eq!(actual.instance_id, expected.instance_id);
        assert_eq!(actual.module_id, expected.module_id);
        assert_eq!(actual.install_target, &expected.install_target);
        assert_eq!(actual.manifest, &expected.manifest);
    }
    assert!(paid.invocations().all(|row| row.module_id != "suppressed"));
    assert!(paid.invocations().any(|row| row.instance_id == "embedded-a"
        && row.manifest.version == "v2"
        && row.manifest.wasm_hash == "new-artifact-hash"));
}

#[test]
fn pending_artifact_feeds_actual_raw_request_and_cache_hit_ignores_foreign_view() {
    use crate::world::capability_authorization_command_stage::{
        IndexedCommandControl, OrdinaryRawModuleInput, TrustedCommandStage,
    };
    use crate::world::paged_actions::tests::{bootstrap, limits, owner_world, pages, parent};
    use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let p = pages(&memory);
    let mut world = World::new();
    world
        .module_artifact_bytes
        .insert("hash".into(), Arc::from(&[1u8, 2][..]));
    let owner = bootstrap(world, &p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let owner = owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap();
    let mut rows = ModuleRows::new(owner_world(&owner), &mut ctx).unwrap();
    let expected = vec![7u8; 8193];
    rows.contribute_artifact("hash", Some(&expected), 8 << 20, &mut ctx)
        .unwrap();
    let source_pointer = rows.artifacts["hash"].value.as_ref().unwrap().as_ptr();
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
    let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &control).unwrap();
    let manifest = record("v1").manifest;
    stage
        .with_prepared_ordinary_raw_request_for_test(
            &control,
            OrdinaryRawModuleInput {
                module_id: "actual-instance",
                trace_id: "actual-trace",
                bytes: &[5, 6],
                manifest: &manifest,
            },
            rows.view(),
            |request| {
                let request = request.expect("actual latest artifact must produce a request");
                assert_eq!(request.module_id, "actual-instance");
                assert_eq!(request.wasm_hash, "hash");
                assert_eq!(request.input, [5, 6]);
                assert_eq!(request.wasm_bytes.as_ref(), expected.as_slice());
                assert_ne!(
                    request.wasm_bytes.as_ptr(),
                    source_pointer,
                    "Pending must own a new qualified Arc allocation"
                );
            },
        )
        .unwrap();
    assert_eq!(
        rows.artifacts["hash"].value.as_ref().unwrap().as_ptr(),
        source_pointer
    );
    assert_eq!(rows.artifacts["hash"].value.as_ref().unwrap(), &expected);
    // This real Latest view has a different pool. A cache hit must not even
    // attempt artifact lookup (which would be a typed pool failure).
    let foreign = MemoryBudget::new(4 << 20, 0).unwrap();
    let foreign_world = World::new();
    let mut fq = quota();
    let mut foreign_ctx =
        ControlPageContext::new(&foreign, &mut fq, work(), 1_000_000, || false).unwrap();
    let mut foreign_rows = ModuleRows::new(&foreign_world, &mut foreign_ctx).unwrap();
    foreign_rows
        .contribute_artifact("hash", Some(&[99]), 1 << 20, &mut foreign_ctx)
        .unwrap();
    stage
        .with_prepared_ordinary_raw_request_for_test(
            &control,
            OrdinaryRawModuleInput {
                module_id: "actual-instance",
                trace_id: "hit",
                bytes: &[],
                manifest: &manifest,
            },
            foreign_rows.view(),
            |request| {
                assert_eq!(request.unwrap().wasm_bytes.as_ref(), expected.as_slice());
            },
        )
        .unwrap();
    assert!(!control.has_failure());
    assert!(!control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    drop(foreign_rows);
    drop(foreign_ctx);
    assert_eq!(foreign.used(), 0);
    drop(rows); // source Vec and its actual fee may now retire; cache Arc is independent.
    stage
        .with_prepared_ordinary_raw_request_for_test(
            &control,
            OrdinaryRawModuleInput {
                module_id: "actual-instance",
                trace_id: "after-source-drop",
                bytes: &[],
                manifest: &manifest,
            },
            ModuleReadView::base(owner_world(&owner)),
            |request| {
                assert_eq!(request.unwrap().wasm_bytes.as_ref(), expected.as_slice());
            },
        )
        .unwrap();
    drop(stage);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(p);
    assert_eq!(memory.used(), 0);
}

#[test]
fn pending_artifact_raw_funding_and_copy_work_fail_as_typed_fatal_not_missing() {
    use crate::world::capability_authorization_command_stage::{
        IndexedCommandControl, ModuleCallFailureForTarget, OrdinaryRawModuleInput,
        RawCommandWorker, TrustedCommandStage,
    };
    use crate::world::paged_actions::tests::{bootstrap, limits, owner_world, pages, parent};
    use oasis7_formal_protocol::{
        incremental_execution::ExecutionTransaction, incremental_value::ValueTreeError,
    };
    use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
    use oasis7_world_state::control_page_cbor::ControlPageError;
    use std::{path::Path, sync::atomic::AtomicBool};
    const LIMIT: usize = 64 << 20;
    for mode in 0..2 {
        let memory = MemoryBudget::new(LIMIT, 0).unwrap();
        let p = pages(&memory);
        let owner = bootstrap(World::new(), &p);
        let mut q = quota();
        let mut staging =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let owner = owner
            .bootstrap_effects(&mut p.clone(), &mut staging)
            .map_err(|(_, error)| error)
            .unwrap();
        let mut rows = ModuleRows::new(owner_world(&owner), &mut staging).unwrap();
        rows.contribute_artifact("hash", Some(&vec![7u8; 64 << 10]), 8 << 20, &mut staging)
            .unwrap();
        drop(staging);
        // Source construction is complete. The test control's 32KiB byte
        // allowance exceeds all small-key/cache metadata but cannot copy this
        // actual 64KiB Pending payload into an Arc.
        let mut allowance = work();
        if mode == 1 {
            allowance.bytes_remaining = 32 << 10;
        }
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, allowance, 1_000_000, || false).unwrap();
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
        let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &control).unwrap();
        let filler = if mode == 0 {
            Some(
                memory
                    .reserve(LIMIT - memory.used() - 1, MemoryClass::Ordinary)
                    .unwrap(),
            )
        } else {
            None
        };
        let cancelled = AtomicBool::new(false);
        let worker = RawCommandWorker {
            executable: WorkerExecutableV1::FixturePath(Path::new(
                "not-called-before-artifact-admission",
            )),
            limits: WorkerLimitsV1 {
                address_space_bytes: 1 << 20,
                max_request_bytes: 1 << 20,
                max_output_bytes: 1 << 20,
                wall_time_ms: 1000,
            },
            cancelled: &cancelled,
            maximum_owned: 8 << 20,
        };
        let manifest = record("v1").manifest;
        let result = stage.call_indexed_ordinary_module_raw(
            &control,
            OrdinaryRawModuleInput {
                module_id: "actual-instance",
                trace_id: "failure",
                bytes: &[],
                manifest: &manifest,
            },
            rows.view(),
            &worker,
        );
        if mode == 0 {
            assert!(matches!(
                result,
                Err(ModuleCallFailureForTarget::Fatal(PagedActionError::Page(
                    ControlPageError::Value(ValueTreeError::Memory(_))
                )))
            ));
        } else {
            assert!(matches!(
                result,
                Err(ModuleCallFailureForTarget::Fatal(PagedActionError::Page(
                    ControlPageError::Value(ValueTreeError::ResourceLimited(
                        "control consumer bytes"
                    ))
                )))
            ));
        }
        assert_eq!(
            rows.artifacts["hash"].value.as_ref().unwrap().len(),
            64 << 10
        );
        control.with_io(|tx, _, _, ctx| {
            assert!(ctx.is_poisoned());
            assert!(tx.contribute(|_| Ok::<_, PagedActionError>(())).is_err());
        });
        drop(stage);
        drop(control);
        drop(ctx);
        drop(tx);
        drop(rows);
        drop(owner);
        drop(sink);
        drop(p);
        drop(filler);
        assert_eq!(memory.used(), 0);
    }
}
