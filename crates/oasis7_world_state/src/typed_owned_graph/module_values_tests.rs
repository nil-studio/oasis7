use super::*;
use crate::state::ModuleInstanceState;
use oasis7_agent_api::world_action::ModuleInstallTarget;
use oasis7_proto::memory_budget::MemoryBudget;
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100000,
        bytes_remaining: 1 << 20,
        max_depth: 64,
        max_map_keys: 1024,
        max_key_bytes: 1 << 16,
    }
}
fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100000,
        read_bytes_remaining: 1 << 20,
        write_bytes_remaining: 1 << 20,
    }
}
fn instance() -> ModuleInstanceState {
    ModuleInstanceState {
        instance_id: "instance".into(),
        module_id: "module".into(),
        module_version: "v1".into(),
        wasm_hash: "hash".into(),
        owner_agent_id: "owner".into(),
        install_target: ModuleInstallTarget::LocationInfrastructure {
            location_id: "location".into(),
        },
        active: true,
        installed_at: 17,
    }
}
#[test]
fn instance_clone_exact_budget_and_source_drop_preserve_owner() {
    let n = size_of::<ModuleInstanceState>() + 8 + 6 + 2 + 4 + 5 + 8;
    for available in [0, n - 1, n] {
        let memory = MemoryBudget::new(1024 + available, 0).unwrap();
        let mut q = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 100000, || false).unwrap();
        let mut source = instance();
        source.instance_id.reserve(2048);
        let result = ctx.clone_tick_module_instance_graph(&source, n);
        if available < n {
            assert_module_values_err(&result, "result");
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), 1024);
        } else {
            let owned = result.unwrap();
            assert_eq!(owned.value(), &instance());
            drop(source);
            drop(ctx);
            assert_eq!(memory.used(), n);
            drop(owned);
            assert_eq!(memory.used(), 0);
        }
    }
}
#[test]
fn instance_parts_and_target_variants_move_only_to_empty_same_pool_slot() {
    let memory = MemoryBudget::new(4 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(4 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 100000, || false).unwrap();
    let source = instance();
    let owned = ctx
        .construct_tick_module_instance(ModuleInstanceStateParts::borrow_fields(&source), 1 << 20)
        .unwrap();
    assert_eq!(owned.value(), &source);
    ctx.visit_tick_module_instance_drop_source(owned.value(), 0)
        .unwrap();
    let mut slot = None;
    let mut wrong = foreign.reserve(0, MemoryClass::Ordinary).unwrap();
    assert_module_values_err(
        &owned.prepare_into_slot(&mut slot, &mut wrong),
        "owned.prepare_into_slot(&mut slot, &mut wrong)",
    );
    assert!(slot.is_none());
    for source in [
        ModuleInstallTarget::SelfAgent,
        ModuleInstallTarget::LocationInfrastructure {
            location_id: "site".into(),
        },
    ] {
        let owned = ctx
            .construct_tick_module_install_target(
                ModuleInstallTargetParts::borrow_fields(&source),
                1 << 20,
            )
            .unwrap();
        assert_eq!(owned.value(), &source);
        ctx.visit_tick_module_install_target_drop_source(owned.value(), 0)
            .unwrap();
        let mut fee = memory.reserve(0, MemoryClass::Ordinary).unwrap();
        let mut slot = None;
        owned.prepare_into_slot(&mut slot, &mut fee).unwrap();
        assert_eq!(slot.as_ref(), Some(&source));
        drop(slot);
        drop(fee);
    }
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn module_record_parts_preserve_complete_manifest_and_move_fee_lifetime() {
    use oasis7_wasm_abi::{ModuleKind, ModuleLimits, ModuleManifest, ModuleRecord, ModuleRole};
    let source = ModuleRecord {
        manifest: ModuleManifest {
            module_id: "module".into(),
            name: "Original name".into(),
            version: "v1".into(),
            kind: ModuleKind::Reducer,
            role: ModuleRole::Rule,
            wasm_hash: "hash".into(),
            interface_version: "wasm-1".into(),
            exports: vec!["reduce".into()],
            subscriptions: vec![],
            required_caps: vec!["original-cap".into()],
            abi_contract: Default::default(),
            artifact_identity: None,
            limits: ModuleLimits::default(),
        },
        registered_at: 27,
        registered_by: "registrar".into(),
        audit_event_id: Some(91),
    };
    let memory = MemoryBudget::new(4 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 100000, || false).unwrap();
    let clone = ctx
        .clone_tick_module_record_graph(&source, 1 << 20)
        .unwrap();
    let built = ctx
        .construct_tick_module_record(ModuleRecordParts::borrow_fields(&source), 1 << 20)
        .unwrap();
    assert_eq!(clone.value(), &source);
    assert_eq!(built.value(), &source);
    ctx.visit_tick_module_record_drop_source(clone.value(), 0)
        .unwrap();
    drop(source);
    drop(clone);
    let mut fee = memory.reserve(0, MemoryClass::Ordinary).unwrap();
    let mut slot = None;
    built.prepare_into_slot(&mut slot, &mut fee).unwrap();
    drop(ctx);
    assert_eq!(slot.as_ref().unwrap().audit_event_id, Some(91));
    assert_eq!(
        slot.as_ref().unwrap().manifest.required_caps,
        ["original-cap"]
    );
    assert!(memory.used() > 0);
    drop(slot);
    drop(fee);
    assert_eq!(memory.used(), 0);
}

fn freeze() -> crate::state::ModuleAdmissionFreeze {
    crate::state::ModuleAdmissionFreeze {
        module_id: "module".into(),
        module_version: "v2".into(),
        wasm_hash: "hash".into(),
        rollback_proposal_id: 7,
        source_release_request_id: Some(9),
        reason: "rollback".into(),
    }
}
#[test]
fn admission_freeze_exact_clone_budget_and_complete_parts_transfer() {
    use crate::state::ModuleAdmissionFreeze;
    let n = size_of::<ModuleAdmissionFreeze>() + 6 + 2 + 4 + 8;
    for available in [0, n - 1, n] {
        let memory = MemoryBudget::new(1024 + available, 0).unwrap();
        let mut q = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 100000, || false).unwrap();
        let mut source = freeze();
        source.reason.reserve(1024);
        let result = ctx.clone_tick_module_admission_freeze_graph(&source, n);
        if available < n {
            assert_module_values_err(&result, "result");
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), 1024);
        } else {
            let owner = result.unwrap();
            assert_eq!(owner.value(), &freeze());
            drop(source);
            drop(ctx);
            assert_eq!(memory.used(), n);
            drop(owner);
            assert_eq!(memory.used(), 0);
        }
    }
    let memory = MemoryBudget::new(4 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 100000, || false).unwrap();
    let source = freeze();
    let owner = ctx
        .construct_tick_module_admission_freeze(
            ModuleAdmissionFreezeParts::borrow_fields(&source),
            n,
        )
        .unwrap();
    ctx.visit_tick_module_admission_freeze_drop_source(owner.value(), 0)
        .unwrap();
    let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut wrong = foreign.reserve(0, MemoryClass::Ordinary).unwrap();
    let other = ctx
        .clone_tick_module_admission_freeze_graph(&source, n)
        .unwrap();
    let mut empty = None;
    assert_module_values_err(
        &other.prepare_into_slot(&mut empty, &mut wrong),
        "other.prepare_into_slot(&mut empty, &mut wrong)",
    );
    assert!(empty.is_none());
    let mut occupied = Some(freeze());
    let mut fee = memory.reserve(0, MemoryClass::Ordinary).unwrap();
    assert_module_values_err(
        &owner.prepare_into_slot(&mut occupied, &mut fee),
        "owner.prepare_into_slot(&mut occupied, &mut fee)",
    );
    assert_eq!(occupied, Some(freeze()));
    assert_eq!(fee.bytes(), 0);
    let owner = ctx
        .construct_tick_module_admission_freeze(
            ModuleAdmissionFreezeParts::borrow_fields(&source),
            n,
        )
        .unwrap();
    let mut slot = None;
    owner.prepare_into_slot(&mut slot, &mut fee).unwrap();
    drop(ctx);
    assert_eq!(slot, Some(source));
    assert_eq!(fee.bytes(), n);
    drop(slot);
    drop(fee);
    assert_eq!(memory.used(), 0);
}

fn assert_module_values_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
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
