use super::*;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    CapabilityAudience, CapabilityGrantV2, CapabilityPresenter, CapabilitySubject,
};
use serde_json::json;

fn check<T: Serialize>(
    value: &T,
    memory: &MemoryBudget,
    make: impl FnOnce(
        &mut ControlPageContext<'_, fn() -> bool>,
    ) -> Result<PaidCommandJson, PagedActionError>,
) {
    let mut q = quota();
    let cancel: fn() -> bool = || false;
    let mut ctx = ControlPageContext::new(memory, &mut q, work(), 1_000_000, cancel).unwrap();
    let baseline = memory.used();
    let expected = serde_json::to_value(value).unwrap();
    let actual = make(&mut ctx).unwrap();
    assert_eq!(actual.value(), &expected);
    assert_eq!(memory.used(), baseline + actual.fee.bytes());
    drop(actual);
    assert_eq!(memory.used(), baseline);
}

#[test]
fn closed_command_json_all_subjects_and_optional_shapes_match_original() {
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let text = "界🦀".repeat(1024);
    let subjects = [
        CapabilitySubject::Agent {
            agent_id: text.clone(),
            owner_binding: text.clone(),
            generation: 7,
        },
        CapabilitySubject::Module {
            module_id: text.clone(),
            module_version: "1".into(),
            instance_id: text.clone(),
        },
        CapabilitySubject::System {
            system_id: text.clone(),
            epoch: 2,
        },
    ];
    for subject in subjects {
        for some in [false, true] {
            let option = some.then_some(text.as_str());
            let grant: CapabilityGrantV2 = serde_json::from_value(json!({
                "grant_id":"grant", "grant_version":2, "subject":subject,
                "audience":{"world_id":"world","branch_id":"main","finality_epoch":0,"target_kind":"module","target_id":option},
                "issuer":{"issuer_id":"issuer","issuer_kind":"system","governance_epoch":0,"finalized_receipt_id":"receipt","key_id":"key","issuer_key_epoch":0,"authority_rotation_receipt_id":option,"signature":"sig"},
                "scope":{"module_id":"module","module_version":"1","namespace":"n","object_kind":"o","object_name":"name","operation":"op","entity_selector":if some {Some(vec![text.as_str();17])} else {None},"resource_selector":if some {Some(vec![text.as_str();3])} else {None},"max_payload_bytes":some.then_some(4096),"policy_class":option},
                "issued_at_tick":0,"expires_at_tick":some.then_some(2),"grant_nonce":"nonce","parent_grant_id":option,"delegation_depth":0,"revocation_epoch":0,"status":"verified","canonical_body_hash":"hash","issuance_signature":"sig"
            })).unwrap();
            check(&grant, &memory, |ctx| super::grant(&grant, ctx));
            check(&grant.subject, &memory, |ctx| {
                super::subject(&grant.subject, ctx)
            });
            check(&grant.audience, &memory, |ctx| {
                super::audience(&grant.audience, ctx)
            });
            let presenter = CapabilityPresenter {
                presenter_id: text.clone(),
                presenter_kind: "provider".into(),
                session_id: option.map(str::to_owned),
                attestation_ref: option.map(str::to_owned),
            };
            check(&presenter, &memory, |ctx| super::presenter(&presenter, ctx));
        }
    }
    assert_eq!(memory.used(), 0);
}

#[test]
fn closed_command_json_admission_rejects_before_constructing_output() {
    let value = CapabilityAudience {
        world_id: "界".repeat(4096),
        branch_id: "main".into(),
        finality_epoch: 0,
        target_kind: "module".into(),
        target_id: Some("x".repeat(8192)),
    };
    let memory = MemoryBudget::new(8192, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let baseline = memory.used();
    assert!(audience(&value, &mut ctx).is_err());
    assert_eq!(memory.used(), baseline);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}
