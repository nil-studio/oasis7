use super::*;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{ModuleActivation, ModuleChangeSet, ModuleKind};

fn module() -> ModuleManifest {
    ModuleManifest {
        module_id: "module".into(),
        name: "Module".into(),
        version: "1".into(),
        kind: ModuleKind::Pure,
        role: Default::default(),
        wasm_hash: "hash".into(),
        interface_version: "wasm-1".into(),
        exports: vec!["run".into()],
        subscriptions: vec![],
        required_caps: vec!["read".into()],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: Default::default(),
    }
}

#[test]
fn install_manifest_is_exact_original_json_dom_for_all_change_flags() {
    for register in [false, true] {
        for activate in [false, true] {
            for replace in [false, true] {
                let original = Manifest {
                    version: u64::MAX,
                    content: if replace {
                        serde_json::json!({"module_changes": ["stale"], "settings": {"原始": [null, true, 1.5, u64::MAX]}})
                    } else {
                        serde_json::json!({"settings": {"原始": [null, true, 1.5, u64::MAX]}})
                    },
                };
                let mut module = module();
                module
                    .abi_contract
                    .cap_slots
                    .insert("slot".into(), "cap".into());
                let changes = ModuleChangeSet {
                    register: if register {
                        vec![module.clone()]
                    } else {
                        vec![]
                    },
                    activate: if activate {
                        vec![ModuleActivation {
                            module_id: module.module_id.clone(),
                            version: module.version.clone(),
                        }]
                    } else {
                        vec![]
                    },
                    deactivate: vec![],
                    upgrade: vec![],
                };
                let mut expected = original.clone();
                expected.version = expected.version.saturating_add(1);
                expected.content.as_object_mut().unwrap().insert(
                    "module_changes".into(),
                    serde_json::to_value(&changes).unwrap(),
                );
                let memory = MemoryBudget::new(16 << 20, 0).unwrap();
                let mut io = quota();
                let mut ctx =
                    ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
                let owned = prepare(&original, &module, register, activate, 1 << 20, &mut ctx)
                    .unwrap()
                    .unwrap();
                assert_eq!(owned.value(), &expected);
                assert!(owned.uses_budget(&memory));
                drop(ctx);
                assert!(memory.used() > 0);
                drop(owned);
                assert_eq!(memory.used(), 0);
            }
        }
    }
}

#[test]
fn non_object_manifest_is_business_failure_without_poison_or_retained_candidate() {
    let memory = MemoryBudget::new(2 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let before = memory.used();
    let original = Manifest {
        version: 3,
        content: serde_json::Value::Null,
    };
    let Err(failure) = prepare(&original, &module(), true, true, 1 << 20, &mut ctx).unwrap() else {
        panic!("non-object manifest must be rejected");
    };
    assert_eq!(failure, InstallManifestFailure::ContentMustBeObject);
    assert_eq!(memory.used(), before);
    assert!(!ctx.is_poisoned());
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn bounded_projection_failure_refunds_all_intermediate_bytes_and_values() {
    let memory = MemoryBudget::new(2 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let before = memory.used();
    let original = Manifest {
        version: 3,
        content: serde_json::json!({"settings": "kept"}),
    };
    assert!(prepare(&original, &module(), true, true, 1, &mut ctx).is_err());
    assert_eq!(memory.used(), before);
    assert!(ctx.is_poisoned());
    drop(ctx);
    assert_eq!(memory.used(), 0);
}
