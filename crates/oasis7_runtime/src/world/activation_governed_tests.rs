use super::*;
use crate::state::ModuleAdmissionFreeze;
use oasis7_wasm_abi::{
    ModuleKind, ModuleLimits, ModuleManifest, ModuleRole,
    rule_plan::{
        EXECUTION_VERSION_RULE_PLAN_V1, MANIFEST_FIELD_RULE_PLAN_V1, RULE_PLAN_V1_EXECUTION_SPEC,
    },
};
use serde_json::json;

fn run_governed(input: Evidence<'_>) -> Result<GovernedCandidate> {
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let result = inspect_governed(input, LIMITS, &mut ctx);
    assert_eq!(ctx.is_poisoned(), result.is_err());
    drop(ctx);
    if let Ok(governed) = &result {
        assert!(governed.candidate.core.uses_budget(&memory));
        assert!(governed.candidate.plan.uses_budget(&memory));
        assert_eq!(
            memory.used(),
            governed.candidate.plan.reserved_bytes() + governed.candidate.core.reserved_bytes()
        );
    } else if !matches!(&result, Err(StageError::PaidWorld { .. })) {
        assert_eq!(memory.used(), 0);
    }
    result
}

#[test]
fn inspect_governed_admits_atomic_module_registration_activation_and_rule_plan_v1() {
    // Unregistered test version "fixture-v1" must fail closed under inspect_governed.
    let legacy_test_fixture = fixture(false);
    assert!(matches!(
        legacy_test_fixture.with(run_governed),
        Err(Invalid("unsupported plan reader"))
    ));

    // Atomic single-proposal register + activate + rule_plan_v1 succeeds and
    // binds the exact governed ExecutionVersionSpecV1 without leaking memory.
    let governed = fixture::governed_atomic_module_change_fixture();
    assert!(governed.before.module_registry.records.is_empty());
    assert_eq!(
        governed
            .after
            .module_registry
            .active
            .get("economy")
            .map(String::as_str),
        Some("1")
    );
    assert!(
        governed
            .after
            .manifest()
            .content
            .get("module_changes")
            .is_none()
    );
    assert!(
        governed
            .after
            .manifest()
            .content
            .get(MANIFEST_FIELD_RULE_PLAN_V1)
            .is_some()
    );

    let verified = governed.with(run_governed).unwrap();
    assert_eq!(verified.spec, &RULE_PLAN_V1_EXECUTION_SPEC);
    assert_ne!(
        verified.candidate.approved_hash,
        governed.core.new_manifest_hash.0
    );
    assert_eq!(
        verified.candidate.plan_hash,
        rule_plan_hash_v1(
            EXECUTION_VERSION_RULE_PLAN_V1,
            governed.core.new_manifest_hash.0,
            verified.candidate.activation_id,
            &verified.candidate.plan,
            LIMITS.plan,
        )
        .unwrap()
    );
}

#[test]
fn manifest_json_matches_typed_handles_sorted_keys_defaults_and_rejects_drift() {
    let memory = MemoryBudget::new(4 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();

    let typed = ModuleManifest {
        module_id: "economy".into(),
        name: "Economy".into(),
        version: "1".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Domain,
        wasm_hash: "22".repeat(32),
        interface_version: "wasm-1".into(),
        exports: vec!["reduce".into()],
        subscriptions: Vec::new(),
        required_caps: Vec::new(),
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: ModuleLimits::default(),
    };

    // Full serde_json::to_value (alphabetical BTreeMap key order) matches typed struct.
    let full_json = serde_json::to_value(&typed).unwrap();
    assert!(governance::manifest_json_matches_typed(&full_json, &typed, &mut ctx).unwrap());

    // Minimal JSON omitting #[serde(default)] fields matches default typed struct.
    let minimal_json = json!({
        "module_id": "economy",
        "name": "Economy",
        "version": "1",
        "kind": "reducer",
        "wasm_hash": "22".repeat(32),
        "interface_version": "wasm-1",
        "exports": ["reduce"],
    });
    assert!(governance::manifest_json_matches_typed(&minimal_json, &typed, &mut ctx).unwrap());

    // Non-gameplay roles ("rule", "body", "agent_internal") are admitted; "gameplay" is rejected.
    for (role_str, role_enum) in [
        ("rule", ModuleRole::Rule),
        ("body", ModuleRole::Body),
        ("agent_internal", ModuleRole::AgentInternal),
    ] {
        let mut with_role = typed.clone();
        with_role.role = role_enum;
        let role_json = serde_json::to_value(&with_role).unwrap();
        assert_eq!(role_json["role"], role_str);
        assert!(governance::manifest_json_matches_typed(&role_json, &with_role, &mut ctx).unwrap());
    }

    // Unknown nested field or limit drift fails closed.
    let bad_nested = json!({
        "module_id": "economy",
        "name": "Economy",
        "version": "1",
        "kind": "reducer",
        "wasm_hash": "22".repeat(32),
        "interface_version": "wasm-1",
        "exports": ["reduce"],
        "limits": { "max_gas": 999 },
    });
    assert!(!governance::manifest_json_matches_typed(&bad_nested, &typed, &mut ctx).unwrap());
}

#[test]
fn inspect_governed_rejects_tampered_publication_freezes_and_precondition_violations() {
    // Gameplay role module changes require an unbounded slot scan and must be rejected.
    let gameplay_manifest = crate::Manifest {
        content: json!({
            "module_changes": {
                "register": [{
                    "module_id": "combat",
                    "name": "Combat",
                    "version": "1",
                    "kind": "reducer",
                    "role": "gameplay",
                    "wasm_hash": "11".repeat(32),
                    "interface_version": "wasm-1",
                }]
            }
        }),
        ..Default::default()
    };
    assert!(governance::applied_projection(&gameplay_manifest).is_err());

    // Tampering with post-application active version fails closed.
    let mut bad_active = fixture::governed_atomic_module_change_fixture();
    bad_active.after.module_registry.active.clear();
    assert!(matches!(
        bad_active.with(run_governed),
        Err(Invalid("active version changed without approval"))
    ));

    // Tampering with post-application registered_by fails closed.
    let mut bad_author = fixture::governed_atomic_module_change_fixture();
    bad_author
        .after
        .module_registry
        .records
        .get_mut("economy@1")
        .unwrap()
        .registered_by = "forged".into();
    assert!(matches!(
        bad_author.with(run_governed),
        Err(Invalid("registration changed without approval"))
    ));

    // Tampering with post-application manifest limits fails closed via structural equivalence.
    let mut bad_manifest = fixture::governed_atomic_module_change_fixture();
    bad_manifest
        .after
        .module_registry
        .records
        .get_mut("economy@1")
        .unwrap()
        .manifest
        .limits
        .max_gas += 1;
    assert!(matches!(
        bad_manifest.with(run_governed),
        Err(Invalid("module changed without approval"))
    ));

    // Pre-application admission freeze created between approval and apply fails closed.
    let mut frozen = fixture::governed_atomic_module_change_fixture();
    let wasm_hash = frozen.after.module_registry.records["economy@1"]
        .manifest
        .wasm_hash
        .clone();
    let freeze_key = ModuleAdmissionFreeze::key("economy", "1", &wasm_hash);
    frozen.before.state.module_admission_freezes.insert(
        freeze_key,
        ModuleAdmissionFreeze {
            module_id: "economy".into(),
            module_version: "1".into(),
            wasm_hash,
            rollback_proposal_id: 99,
            source_release_request_id: None,
            reason: "rolled back".into(),
        },
    );
    assert!(matches!(
        frozen.with(run_governed),
        Err(Invalid("module admission frozen"))
    ));

    // Missing pre-application staged artifact bytes fails closed.
    let mut missing_before_bytes = fixture::governed_atomic_module_change_fixture();
    missing_before_bytes.before.module_artifact_bytes.clear();
    assert!(matches!(
        missing_before_bytes.with(run_governed),
        Err(Invalid("historical artifact unavailable"))
    ));

    // Dropping one published ModuleEvent from the journal tail fails closed.
    let mut missing_event = fixture::governed_atomic_module_change_fixture();
    let remove_at = missing_event.after.journal.events.len() - 3;
    missing_event.after.journal.events.remove(remove_at);
    assert!(missing_event.with(run_governed).is_err());
}

#[test]
fn module_changes_rejects_register_upgrade_collision_missing_upgrade_source_and_inactive_deactivate()
 {
    let base = fixture::governed_atomic_module_change_fixture();
    let run_parse = |manifest: &crate::Manifest, before: &World, after: &World| -> Result<()> {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = quota();
        let mut remaining = LIMITS.total_manifest_bytes;
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        ctx.contribute(|ctx| {
            governance::module_changes::parse_and_verify_bounded_module_changes(
                manifest,
                "operator",
                before,
                after,
                &mut remaining,
                ctx,
            )
            .map(|_| ())
        })
    };

    // 1. Cross-category register + upgrade on the same module_id fails closed.
    let entry_json = json!({
        "module_id": "economy",
        "name": "Economy",
        "version": "2",
        "kind": "reducer",
        "wasm_hash": "33".repeat(32),
        "interface_version": "wasm-1",
    });
    let collision_manifest = crate::Manifest {
        content: json!({
            "module_changes": {
                "register": [entry_json],
                "upgrade": [{
                    "module_id": "economy",
                    "from_version": "1",
                    "to_version": "2",
                    "wasm_hash": "33".repeat(32),
                    "manifest": entry_json,
                }],
            }
        }),
        ..Default::default()
    };
    assert!(matches!(
        run_parse(&collision_manifest, &base.before, &base.after),
        Err(Invalid("conflicting register and upgrade module change"))
    ));

    // 2. Upgrade with missing source record in `before` fails closed.
    let missing_src_manifest = crate::Manifest {
        content: json!({
            "module_changes": {
                "upgrade": [{
                    "module_id": "economy",
                    "from_version": "1",
                    "to_version": "2",
                    "wasm_hash": "33".repeat(32),
                    "manifest": entry_json,
                }],
            }
        }),
        ..Default::default()
    };
    assert!(matches!(
        run_parse(&missing_src_manifest, &base.before, &base.after),
        Err(Invalid("upgrade source module missing before proposal"))
    ));

    // 3. Upgrade when active version != from_version fails closed, and mutating
    // the retained from_version manifest in `after` fails closed.
    let mut wrong_active_before = base.after.clone();
    wrong_active_before
        .module_registry
        .active
        .insert("economy".into(), "9".into());
    assert!(matches!(
        run_parse(&missing_src_manifest, &wrong_active_before, &base.after),
        Err(Invalid("upgrade source version mismatch before proposal"))
    ));
    let mut mutated_from_after = base.after.clone();
    mutated_from_after
        .module_registry
        .records
        .get_mut("economy@1")
        .unwrap()
        .manifest
        .limits
        .max_effects += 1;
    assert!(matches!(
        run_parse(&missing_src_manifest, &base.after, &mutated_from_after),
        Err(Invalid("module changed without approval"))
    ));

    // 4. Pre-existing activate target rejects malformed/oversized prior wasm_hash
    // before freeze-key serialization and rejects post-application manifest drift.
    let pre_act_manifest = crate::Manifest {
        content: json!({
            "module_changes": {
                "activate": [{
                    "module_id": "economy",
                    "version": "1",
                }],
            }
        }),
        ..Default::default()
    };
    let mut pre_before = base.after.clone();
    pre_before.module_registry.active.clear();
    run_parse(&pre_act_manifest, &pre_before, &base.after).unwrap();

    let mut bad_prior_hash = pre_before.clone();
    bad_prior_hash
        .module_registry
        .records
        .get_mut("economy@1")
        .unwrap()
        .manifest
        .wasm_hash = "z".repeat(4096);
    assert!(matches!(
        run_parse(&pre_act_manifest, &bad_prior_hash, &base.after),
        Err(Invalid("incorrect module or artifact bytes"))
    ));
    assert!(matches!(
        run_parse(&pre_act_manifest, &pre_before, &mutated_from_after),
        Err(Invalid("module changed without approval"))
    ));

    // 5. Deactivating an inactive module not in `activate` fails closed, and
    // non-object module_changes fails closed directly.
    let deact_manifest = crate::Manifest {
        content: json!({
            "module_changes": {
                "deactivate": [{
                    "module_id": "economy",
                    "reason": "retire",
                }],
            }
        }),
        ..Default::default()
    };
    assert!(matches!(
        run_parse(&deact_manifest, &base.before, &base.after),
        Err(Invalid("deactivate target not active before proposal"))
    ));
    let scalar_changes = crate::Manifest {
        content: json!({ "module_changes": "invalid" }),
        ..Default::default()
    };
    assert!(matches!(
        run_parse(&scalar_changes, &base.before, &base.after),
        Err(Invalid(
            "module changes require a bounded publication projection"
        ))
    ));
}
