use super::*;
use crate::world::effect_event_stage::StageError;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};

fn fixture() -> World {
    crate::tests::capability_command_raw_publication_transaction_regressions::captured_command().0
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000_000,
        bytes_remaining: 1 << 34,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 65536,
    }
}
fn io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}
fn inputs(
    world: &World,
) -> (
    &crate::CapabilityAuthorityRecord,
    &crate::CapabilityAuthorityFinalityProof,
) {
    let (id, record) = world
        .capability_revocation_state
        .authority_records
        .iter()
        .next()
        .unwrap();
    (
        record,
        world
            .capability_revocation_state
            .authority_finality_proofs
            .get(id)
            .unwrap(),
    )
}
#[test]
fn paid_finality_preserves_real_hot_proof_and_releases_all_temporaries() {
    let world = fixture();
    let (record, proof) = inputs(&world);
    world
        .verify_capability_authority_finality_proof(record, proof)
        .unwrap();
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let mut io = io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
    let baseline = memory.used();
    world
        .verify_indexed_capability_authority_finality_proof(record, proof, &mut ctx)
        .unwrap();
    assert!(!ctx.is_poisoned());
    assert_eq!(memory.used(), baseline);
    drop(ctx);
    assert_eq!(memory.used(), 0);
    assert_eq!(io.nodes_remaining, 0);
    assert_eq!(io.read_bytes_remaining, 0);
    assert_eq!(io.write_bytes_remaining, 0);
}
#[test]
fn paid_finality_work_and_cancel_fail_closed_without_an_io_allowance() {
    let world = fixture();
    let (record, proof) = inputs(&world);
    for cancelled in [false, true] {
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let mut io = io();
        let mut quota = work();
        if !cancelled {
            quota.visits_remaining = 0;
        }
        let mut ctx = ControlPageContext::new(&memory, &mut io, quota, 1000, || cancelled).unwrap();
        let error = world
            .verify_indexed_capability_authority_finality_proof(record, proof, &mut ctx)
            .unwrap_err();
        if cancelled {
            assert!(matches!(
                error,
                StageError::Control(ControlPageError::Value(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled
                ))
            ));
        } else {
            assert!(matches!(error, StageError::Control(_)), "{error:?}");
        }
        assert!(ctx.is_poisoned());
        drop(error);
        drop(ctx);
        assert_eq!(memory.used(), 0);
        assert_eq!(io.nodes_remaining, 0);
    }
}
#[test]
fn paid_finality_error_owns_its_text_after_the_context_has_gone() {
    let world = fixture();
    let (record, original) = inputs(&world);
    let mut proof = original.clone();
    proof.binding.issuer_id.push_str("-wrong");
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let mut io = io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
    let error = world
        .verify_indexed_capability_authority_finality_proof(record, &proof, &mut ctx)
        .unwrap_err();
    assert!(ctx.is_poisoned());
    drop(ctx);
    match &error {
        StageError::PaidWorld {
            error: WorldError::CapabilityAuthorizationDenied { reason },
            _fee,
        } => {
            assert_eq!(
                reason,
                "capability authority finality proof does not match authority record"
            );
            assert_eq!(memory.used(), _fee.bytes());
            assert!(memory.used() >= reason.len());
        }
        other => panic!("expected retained original denial, got {other:?}"),
    }
    drop(error);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_finality_accepts_nonempty_long_prefix_history_with_logarithmic_lookup_work() {
    use std::cell::Cell;
    let mut world = fixture();
    let (_, proof) = inputs(&world);
    let keys: Vec<_> = proof.certificate.signatures.keys().cloned().collect();
    world.state.governance_finality_signer_registry =
        Some(crate::GovernanceFinalitySignerRegistry {
            slot_id: "paid-history".into(),
            threshold: 2,
            threshold_bps: 10000,
            signer_bindings: keys
                .iter()
                .map(|id| {
                    (
                        id.clone(),
                        world.node_identity_public_key(id).unwrap().to_owned(),
                    )
                })
                .collect(),
            validator_stakes: keys.iter().map(|id| (id.clone(), 100)).collect(),
        });
    for i in 0u64..512 {
        let id = format!("pending-{i:04}");
        let mut seed = [0u8; 32];
        seed[..8].copy_from_slice(&i.to_le_bytes());
        let record = crate::GovernanceValidatorAdmissionRecord {
            candidate_id: id.clone(),
            node_id: format!("{}-{i:04}", "n".repeat(200)),
            finality_signer_public_key: hex::encode(
                ed25519_dalek::SigningKey::from_bytes(&seed)
                    .verifying_key()
                    .to_bytes(),
            ),
            stake: 100,
            operator_owner: "o".repeat(128),
            public_manifest_hash: "a".repeat(64),
            requested_at_epoch: 5,
            last_transition_tick: 0,
            approved_at_epoch: None,
            activation_epoch: None,
            status: crate::GovernanceValidatorAdmissionStatus::Applied,
            revoked_at_epoch: None,
            revocation_reason: None,
        };
        world
            .state
            .governance_validator_admissions
            .insert(id, record);
    }
    // Applied applications do not become authority. The original validator
    // must still verify the exact two historical certificate signatures.
    let (record, proof) = inputs(&world);
    world
        .verify_capability_authority_finality_proof(record, proof)
        .unwrap();
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let peak = Cell::new(0);
    let mut io = io();
    let mut quota = work();
    quota.visits_remaining = 1_000_000;
    let mut ctx = ControlPageContext::new(&memory, &mut io, quota, 1000, || {
        peak.set(peak.get().max(memory.used()));
        false
    })
    .unwrap();
    world
        .verify_indexed_capability_authority_finality_proof(record, proof, &mut ctx)
        .unwrap();
    assert!(!ctx.is_poisoned());
    assert!(peak.get() > 0 && peak.get() < 64 << 20);
    drop(ctx);
    assert_eq!(memory.used(), 0);
    assert_eq!(io.nodes_remaining, 0);
}

#[test]
fn paid_finality_rotated_history_and_original_preimages_match_hot() {
    use oasis7_agent_api::world_action::{
        Action, FINALITY_KEY_ROTATION_MAX_BYTES_V1, FinalityKeyRotationRoleV1,
    };
    let (world, old, new) = super::certificate_rotation_tests::fixture();
    for (epoch, signing_key) in [(1, &old), (2, &new)] {
        let certificate =
            super::certificate_rotation_tests::certificate(&world, epoch, signing_key);
        // Preserve the original public Hot fallback: this fixture has no
        // preinstalled snapshot for the certificate epoch.
        assert!(
            !world
                .governance_finality_epoch_snapshots
                .contains_key(&epoch)
        );
        world
            .validate_governance_finality_certificate(71, "manifest", epoch, &certificate)
            .unwrap();
        let snapshot = world.governance_finality_epoch_snapshot_for_epoch(epoch);
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let mut io = io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        ctx.contribute(|ctx| {
            let mut admission = FinalityAdmission::paid(ctx)?;
            let result = world.validate_finality_certificate_with_admission(
                71,
                "manifest",
                epoch,
                &certificate,
                &snapshot,
                &mut admission,
            );
            admission.finish(result)
        })
        .unwrap();
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
    let record = world
        .state
        .governance_finality_key_rotations
        .get("rotation")
        .unwrap();
    let Action::RotateGovernanceValidatorFinalityKeyV1 { body, .. } =
        record.authorized_action.action.as_ref()
    else {
        panic!("real rotation");
    };
    for role in [
        FinalityKeyRotationRoleV1::OldKeyAuthorization,
        FinalityKeyRotationRoleV1::NewKeyPossession,
    ] {
        let expected = body.signing_bytes(role).unwrap();
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let mut io = io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        ctx.contribute(|ctx| {
            let mut admission = FinalityAdmission::paid(ctx)?;
            let result = (|| {
                admission.admitted_body(body)?;
                let value =
                    admission.framed(body, role.domain(), FINALITY_KEY_ROTATION_MAX_BYTES_V1)?;
                assert_eq!(value.as_ref(), expected);
                Ok(())
            })();
            admission.finish(result)
        })
        .unwrap();
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
#[test]
fn paid_finality_raw_rotation_checks_the_callers_depth_before_encoding() {
    use oasis7_agent_api::world_action::Action;
    let (world, _, _) = super::certificate_rotation_tests::fixture();
    let record = world
        .state
        .governance_finality_key_rotations
        .get("rotation")
        .unwrap();
    let Action::RotateGovernanceValidatorFinalityKeyV1 { body, .. } =
        record.authorized_action.action.as_ref()
    else {
        panic!("real rotation");
    };
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let mut io = io();
    let mut quota = work();
    quota.max_depth = 1;
    let mut ctx = ControlPageContext::new(&memory, &mut io, quota, 1000, || false).unwrap();
    let error = ctx
        .contribute(|ctx| {
            let mut admission = FinalityAdmission::paid(ctx)?;
            let result = admission.admitted_body(body);
            admission.finish(result)
        })
        .unwrap_err();
    assert!(matches!(
        error,
        StageError::Control(ControlPageError::Value(
            oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                "control consumer depth"
            )
        ))
    ));
    assert!(ctx.is_poisoned());
    drop(error);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_finality_bad_rotation_hex_and_lengths_keep_the_original_shape_error_order() {
    use oasis7_agent_api::world_action::{Action, FinalityKeyRotationRoleV1};
    let (base_world, _, new) = super::certificate_rotation_tests::fixture();
    for case in 0..4 {
        let mut world = base_world.clone();
        let certificate = super::certificate_rotation_tests::certificate(&world, 2, &new);
        let snapshot = world.governance_finality_epoch_snapshot_for_epoch(2);
        let record = world
            .state
            .governance_finality_key_rotations
            .get_mut("rotation")
            .unwrap();
        let Action::RotateGovernanceValidatorFinalityKeyV1 {
            body,
            old_key_proof,
            ..
        } = record.authorized_action.action.as_mut()
        else {
            panic!("real rotation");
        };
        match case {
            0 => body.old_public_key_hex.push('0'),
            1 => body.old_public_key_hex.replace_range(..1, "g"),
            2 => old_key_proof.signature_hex.push('0'),
            _ => old_key_proof.signature_hex.replace_range(..1, "g"),
        }
        // The unchanged public ABI's first predicate rejects exact key/signature
        // shape before the original decode->length pipeline could execute.
        let expected = old_key_proof
            .validate_for(body, FinalityKeyRotationRoleV1::OldKeyAuthorization)
            .unwrap_err();
        let hot = world
            .validate_governance_finality_certificate(71, "manifest", 2, &certificate)
            .unwrap_err();
        assert!(
            matches!(&hot, WorldError::GovernancePolicyInvalid { reason } if reason == &expected),
            "case {case}: {hot:?}"
        );
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let mut io = io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let error = ctx
            .contribute(|ctx| {
                let mut admission = FinalityAdmission::paid(ctx)?;
                let result = world.validate_finality_certificate_with_admission(
                    71,
                    "manifest",
                    2,
                    &certificate,
                    &snapshot,
                    &mut admission,
                );
                admission.finish(result)
            })
            .unwrap_err();
        assert!(
            matches!(&error, StageError::PaidWorld { error: WorldError::GovernancePolicyInvalid { reason }, .. } if reason == &expected),
            "case {case}: {error:?}"
        );
        assert!(ctx.is_poisoned());
        drop(error);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn rotation_serialization_admission_covers_three_real_hash_passes_and_releases() {
    let (mut world, _, _) = super::certificate_rotation_tests::fixture();
    let bootstrap = crate::world::governance_bootstrap_finality_key_rotation::tests::world();
    let row = crate::world::governance_bootstrap_finality_key_rotation::tests::record(
        &bootstrap,
        "bootstrap-rotation",
        0,
        1,
        2,
        118,
    );
    row.validate().unwrap();
    world
        .state
        .governance_bootstrap_finality_key_rotations
        .insert("bootstrap-rotation".into(), row);
    let expected = crate::util::hash_json(&world.state).unwrap();
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let mut io = io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
    let baseline = memory.used();
    ctx.contribute(|ctx| {
        let admission = World::admit_state_rotation_validation(&world.state, ctx, 3, 0)?;
        assert!(memory.used() > baseline);
        let result = (|| {
            for _ in 0..3 {
                let value = oasis7_world_state::util::hash_json_with_work_v1(
                    admission.state(),
                    &mut |visits, bytes| ctx.charge_work(visits, bytes),
                )
                .map_err(|error| match error {
                    oasis7_world_state::util::JsonHashWorkErrorV1::Work(error) => {
                        StageError::Control(error)
                    }
                    oasis7_world_state::util::JsonHashWorkErrorV1::Codec(error) => {
                        StageError::World(error.into())
                    }
                })?;
                assert_eq!(value, expected);
            }
            Ok(())
        })();
        admission.finish(result)
    })
    .unwrap();
    assert_eq!(memory.used(), baseline);
    drop(ctx);
    assert_eq!(memory.used(), 0);
    assert_eq!(io.nodes_remaining, 0);
}

#[test]
fn rotation_serialization_late_original_error_keeps_its_fee_after_context_drop() {
    use oasis7_agent_api::world_action::Action;
    let (mut world, _, _) = super::certificate_rotation_tests::fixture();
    let row = world
        .state
        .governance_finality_key_rotations
        .get_mut("rotation")
        .unwrap();
    let Action::RotateGovernanceValidatorFinalityKeyV1 { new_key_proof, .. } =
        row.authorized_action.action.as_mut()
    else {
        panic!("real rotation")
    };
    new_key_proof.signature_hex.replace_range(127..128, "x");
    let expected = crate::util::hash_json(&world.state).unwrap_err();
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let mut io = io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
    let error = ctx
        .contribute(|ctx| {
            let admission = World::admit_state_rotation_validation(&world.state, ctx, 1, 0)?;
            let result =
                oasis7_world_state::util::hash_json_with_work_v1(&world.state, &mut |v, b| {
                    ctx.charge_work(v, b)
                })
                .map_err(|error| match error {
                    oasis7_world_state::util::JsonHashWorkErrorV1::Work(error) => {
                        StageError::Control(error)
                    }
                    oasis7_world_state::util::JsonHashWorkErrorV1::Codec(error) => {
                        StageError::World(error.into())
                    }
                });
            admission.finish(result)
        })
        .unwrap_err();
    let StageError::PaidWorld { error: actual, .. } = &error else {
        panic!("{error:?}")
    };
    assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
    assert!(ctx.is_poisoned());
    drop(ctx);
    assert!(memory.used() > 0);
    drop(error);
    assert_eq!(memory.used(), 0);
}

#[test]
fn rotation_serialization_work_depth_cancel_and_panic_never_escape_unpaid() {
    use std::cell::Cell;
    let (world, _, _) = super::certificate_rotation_tests::fixture();
    for low_depth in [false, true] {
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let mut io = io();
        let mut quota = work();
        if low_depth {
            quota.max_depth = 3;
        } else {
            quota.visits_remaining = 0;
        }
        let mut ctx = ControlPageContext::new(&memory, &mut io, quota, 1000, || false).unwrap();
        assert_paid_finality_err(
            &World::admit_state_rotation_validation(&world.state, &mut ctx, 1, 0),
            "World::admit_state_rotation_validation(&world.state, &mut ctx, 1, 0)",
        );
        assert!(ctx.is_poisoned());
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
    for panic in [false, true] {
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let mut io = io();
        let armed = Cell::new(false);
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || {
            if armed.get() && panic {
                panic!("rotation serialization callback")
            }
            armed.get()
        })
        .unwrap();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ctx.contribute(|ctx| {
                let admission = World::admit_state_rotation_validation(&world.state, ctx, 1, 0)?;
                armed.set(true);
                let result =
                    oasis7_world_state::util::hash_json_with_work_v1(&world.state, &mut |v, b| {
                        ctx.charge_work(v, b)
                    })
                    .map_err(|error| match error {
                        oasis7_world_state::util::JsonHashWorkErrorV1::Work(error) => {
                            StageError::Control(error)
                        }
                        oasis7_world_state::util::JsonHashWorkErrorV1::Codec(error) => {
                            StageError::World(error.into())
                        }
                    });
                admission.finish(result)
            })
        }));
        if panic {
            assert_paid_finality_err(&outcome, "outcome");
        } else {
            assert_paid_finality_err(&outcome.unwrap(), "outcome.unwrap()");
        }
        assert!(ctx.is_poisoned());
        drop(ctx);
        assert_eq!(memory.used(), 0);
        assert_eq!(io.nodes_remaining, 0);
    }
}

#[test]
fn rotation_serialization_signed_inner_context_checks_depth_before_its_text() {
    use oasis7_agent_api::world_action::Action;
    let (base_world, _, _) = super::certificate_rotation_tests::fixture();
    for bootstrap in [false, true] {
        let mut world = base_world.clone();
        if bootstrap {
            let input = crate::world::governance_bootstrap_finality_key_rotation::tests::world();
            let row = crate::world::governance_bootstrap_finality_key_rotation::tests::record(
                &input,
                "bootstrap-rotation",
                0,
                1,
                2,
                118,
            );
            world.state.governance_finality_key_rotations.clear();
            world
                .state
                .governance_bootstrap_finality_key_rotations
                .insert("bootstrap-rotation".into(), row);
        }
        let action = if bootstrap {
            world
                .state
                .governance_bootstrap_finality_key_rotations
                .get_mut("bootstrap-rotation")
                .unwrap()
                .authorized_action
                .action
                .as_mut()
        } else {
            world
                .state
                .governance_finality_key_rotations
                .get_mut("rotation")
                .unwrap()
                .authorized_action
                .action
                .as_mut()
        };
        let signatures = match action {
            Action::RotateGovernanceValidatorFinalityKeyV1 { body, .. } => {
                &mut body.authorization.signatures
            }
            Action::RotateGovernanceBootstrapFinalityKeyV1 { body, .. } => {
                &mut body.authorization.signatures
            }
            _ => panic!("real rotation"),
        };
        signatures.insert("a".repeat(64), "b".repeat(128));
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let mut io = io();
        let mut quota = work();
        quota.max_depth = 8;
        // Any text scan admitted ahead of the inner-container depth would
        // instead fail bytes. The exact depth cause proves the order here.
        quota.bytes_remaining = 0;
        let mut ctx = ControlPageContext::new(&memory, &mut io, quota, 1000, || false).unwrap();
        let error = World::admit_state_rotation_validation(&world.state, &mut ctx, 1, 0)
            .err()
            .expect("signed inner context exceeds caller depth");
        assert!(
            matches!(
                error,
                StageError::Control(ControlPageError::Value(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                        "control consumer depth"
                    )
                ))
            ),
            "{error:?}"
        );
        assert!(ctx.is_poisoned());
        drop(error);
        drop(ctx);
        assert_eq!(memory.used(), 0);
        assert_eq!(io.nodes_remaining, 0);
    }
}

#[test]
fn budget_key_preimage_keeps_three_subjects_original_bytes_and_whitespace_rules() {
    use crate::world::capability_authorization_state::{
        capability_budget_key, capability_budget_key_input,
    };
    use oasis7_wasm_abi::{CapabilitySubject, canonical_hash};
    // The pre-extraction grammar is an independent local old-wire oracle.
    #[derive(serde::Serialize)]
    struct Original<'a> {
        subject: &'a CapabilitySubject,
        grant_id: &'a str,
    }
    let subjects = [
        CapabilitySubject::Agent {
            agent_id: "Agent/世界".repeat(128),
            owner_binding: "保留绑定".repeat(128),
            generation: 7,
        },
        CapabilitySubject::Module {
            module_id: "µ".repeat(200),
            module_version: "1.2.3".into(),
            instance_id: "起点".into(),
        },
        CapabilitySubject::System {
            system_id: "system/世界".repeat(128),
            epoch: 11,
        },
    ];
    for subject in &subjects {
        for id in ["id", " id ", "\t世界/id\n"] {
            let expected = canonical_hash(&Original {
                subject,
                grant_id: id,
            })
            .unwrap();
            assert_eq!(capability_budget_key(subject, id).unwrap(), expected);
            let memory = MemoryBudget::new(64 << 20, 0).unwrap();
            let mut io = io();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
            let actual = ctx
                .canonical_sha256(&capability_budget_key_input(subject, id))
                .unwrap();
            assert_eq!(actual.as_str(), expected);
            if id != id.trim() {
                assert_ne!(
                    expected,
                    canonical_hash(&Original {
                        subject,
                        grant_id: id.trim()
                    })
                    .unwrap()
                );
            }
            drop(ctx);
            assert!(memory.used() > 0);
            drop(actual);
            assert_eq!(memory.used(), 0);
        }
        for id in ["", " ", "\t\n"] {
            let error = capability_budget_key(subject, id).unwrap_err();
            assert!(
                matches!(error, WorldError::CapabilityAuthorizationDenied { reason }
                if reason == "capability budget grant id is required")
            );
        }
    }
}

fn assert_paid_finality_err<T, E: std::fmt::Debug>(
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
