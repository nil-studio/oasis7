use super::*;
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_runtime::{GovernedActivationLimits, GovernedRuleScope};

const EXECUTION_VERSION_NATIVE_V0: &str = "v0";
use oasis7_wasm_abi::{
    CanonicalCborWorkV1, encode_canonical_cbor,
    rule_plan::{RuleHashV1, RuleWireBoundsV1},
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use rule_history::{
    active_plan::{ActiveRuleBindingQuery, StepActivationMaterial},
    series::Inventory,
};
use serde::Serialize;
use sha2::{Digest, Sha256};

fn control_context<'a>(
    memory: &'a MemoryBudget,
    io: &'a mut ValueIoBudget,
) -> ControlPageContext<'a, fn() -> bool> {
    let never: fn() -> bool = || false;
    ControlPageContext::new(
        memory,
        io,
        CanonicalCborWorkV1 {
            visits_remaining: 1 << 24,
            bytes_remaining: 256 << 20,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        },
        1_000_000,
        never,
    )
    .unwrap()
}

fn activation_limits() -> GovernedActivationLimits {
    GovernedActivationLimits {
        core_bytes: 64 << 10,
        receipt_bytes: 64 << 10,
        total_manifest_bytes: 8 << 20,
        total_wasm_bytes: 8 << 20,
        wire_bounds: RuleWireBoundsV1 {
            max_bytes: 64 << 10,
            max_items: 16_384,
        },
        max_transitions: 4,
    }
}

#[derive(Clone, Copy)]
struct Bytes32(RuleHashV1);

impl Serialize for Bytes32 {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_bytes(&self.0)
    }
}

#[derive(Serialize)]
struct CoreScopeWire<'a> {
    world_id: &'a str,
    branch_id: &'a str,
}

#[derive(Serialize)]
struct CoreRefWire {
    digest: Bytes32,
    byte_length: u64,
}

#[derive(Serialize)]
struct NativeActivationCoreWire<'a> {
    schema_version: &'a str,
    scope: CoreScopeWire<'a>,
    proposal_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    prior_activation_id: Option<Bytes32>,
    base_manifest_hash: Bytes32,
    new_manifest_hash: Bytes32,
    from_execution_version: &'a str,
    to_execution_version: &'a str,
    effective_canonical_height: u64,
    metering_schedule_version: &'a str,
    metering_schedule_hash: Bytes32,
    artifact_identities: [(); 0],
    compatibility_declaration_hash: Bytes32,
    migrations: [(); 0],
    governance_receipt_ref: CoreRefWire,
}

// Signed publication fixtures hold several Worlds while the strict reader
// restores another snapshot. Keep this stack local to the archive tests.
fn run_archive_case(case: fn()) {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(case)
        .unwrap()
        .join()
        .unwrap_or_else(|payload| std::panic::resume_unwind(payload));
}

#[test]
fn active_rule_binding_joins_strict_archive_series_and_rejects_state_or_budget_drift() {
    run_archive_case(check_empty_publication_interval);
}

fn check_empty_publication_interval() {
    let (archive, first) = initial();
    let second = successor(&archive, &first, Change::EmptyOriginal);
    let target = requested(&second);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let q = Query {
        expected: None,
        actions: 16,
        per_payload: 64 << 10,
        total_payload: 256 << 10,
        certificate_bytes: 64 << 10,
        scan_bytes: 1 << 20,
        memory: &memory,
    };

    let def = first.anchor.authority().definition();
    let expected_scope = GovernedRuleScope {
        world_id: &def.world.world_id,
        branch_id: &def.world.chain_id,
        profile_id: &def.profile,
    };

    // 1a. Fail-closed carrier gate: capability minting (`resolve_active_rule_binding`) on
    // existing profile-2 carrier schemas (`1/3/4/5/6`) MUST fail closed rather than minting
    // an executable `ActiveRuleBinding` from formal archive positions.
    {
        let mut io = ValueIoBudget {
            nodes_remaining: 65_536,
            read_bytes_remaining: 64 << 20,
            write_bytes_remaining: 64 << 20,
        };
        let mut ctx = control_context(&memory, &mut io);
        let err = archive
            .resolver
            .resolve_active_rule_binding(
                ActiveRuleBindingQuery {
                    target: &target,
                    history_limits: LIMITS,
                    inventory: Inventory {
                        receipts: &[],
                        submissions: &[],
                    },
                    input_query: q,
                    publications: &[],
                    target_world: &second.world,
                    activation_limits: activation_limits(),
                    compile: None,
                },
                deadline(),
                || false,
                &mut ctx,
            )
            .unwrap_err();
        assert!(
            err.to_string().contains(
                "profile 2 carrier schema lacks activation-core and canonical-block inclusion commitments"
            ),
            "{err}"
        );
    }
    assert_eq!(memory.used(), 0);

    let retained = read(&archive, &second).unwrap();
    // 1b. Positive candidate-only cross-check: zero-publication strict archive interval
    // verifies origin/target manifest continuity and returns non-capability `CandidateRuleSeriesReport`.
    {
        let mut io = ValueIoBudget {
            nodes_remaining: 65_536,
            read_bytes_remaining: 64 << 20,
            write_bytes_remaining: 64 << 20,
        };
        let mut ctx = control_context(&memory, &mut io);
        let origin_manifest = first.world.paid_manifest_hash32(&mut ctx).unwrap();
        let expected_manifest = second.world.paid_manifest_hash32(&mut ctx).unwrap();
        let report = archive
            .resolver
            .inspect_candidate_rule_series(
                &retained.steps,
                ActiveRuleBindingQuery {
                    target: &target,
                    history_limits: LIMITS,
                    inventory: Inventory {
                        receipts: &[],
                        submissions: &[],
                    },
                    input_query: q,
                    publications: &[],
                    target_world: &second.world,
                    activation_limits: activation_limits(),
                    compile: None,
                },
                deadline(),
                || false,
                &mut ctx,
            )
            .unwrap();
        assert_eq!(report.world_id, expected_scope.world_id);
        assert_eq!(report.chain_id, expected_scope.branch_id);
        assert_eq!(report.profile_id, expected_scope.profile_id);
        assert_eq!(report.origin_manifest_hash, origin_manifest);
        assert_eq!(report.target_manifest_hash, expected_manifest);
        assert_eq!(report.publications_verified, 0);
        assert_eq!(
            report.publication_report.governing_manifest_hash,
            expected_manifest
        );
        assert_eq!(
            report.publication_report.candidate_execution_version,
            EXECUTION_VERSION_NATIVE_V0
        );
        assert_eq!(report.publication_report.candidate_activation_id, None);
    }
    assert_eq!(memory.used(), 0);

    // 2. Negative: split MemoryBudget pool between input_query and ControlPageContext fails closed.
    {
        let other_memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let mut io = ValueIoBudget {
            nodes_remaining: 65_536,
            read_bytes_remaining: 64 << 20,
            write_bytes_remaining: 64 << 20,
        };
        let mut ctx = control_context(&memory, &mut io);
        let err = archive
            .resolver
            .inspect_candidate_rule_series(
                &retained.steps,
                ActiveRuleBindingQuery {
                    target: &target,
                    history_limits: LIMITS,
                    inventory: Inventory {
                        receipts: &[],
                        submissions: &[],
                    },
                    input_query: Query {
                        memory: &other_memory,
                        ..q
                    },
                    publications: &[],
                    target_world: &second.world,
                    activation_limits: activation_limits(),
                    compile: None,
                },
                deadline(),
                || false,
                &mut ctx,
            )
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("control memory budget pool mismatch"),
            "{err}"
        );
        assert_eq!(other_memory.used(), 0);
    }
    assert_eq!(memory.used(), 0);

    // 3. Negative: both manifest drift AND non-manifest World state tampering fail closed
    // against the archive step's verified after_state_root + release policy.
    let mut manifest_tampered = second.world.clone();
    governance::begin(&mut manifest_tampered);
    governance::execute(&mut manifest_tampered).unwrap();
    let _ = publish(&mut manifest_tampered);

    let mut non_manifest_tampered = second.world.clone();
    let mut altered_exec_policy = non_manifest_tampered.governance_execution_policy().clone();
    altered_exec_policy.timelock_ticks += 1;
    non_manifest_tampered
        .set_governance_execution_policy(altered_exec_policy)
        .unwrap();
    assert_eq!(non_manifest_tampered.manifest(), second.world.manifest());

    let mut policy_tampered = second.world.clone();
    let mut altered_release = policy_tampered.release_security_policy().clone();
    altered_release.allow_runtime_source_compile = !altered_release.allow_runtime_source_compile;
    policy_tampered.set_release_security_policy(altered_release);

    for candidate_world in [&manifest_tampered, &non_manifest_tampered, &policy_tampered] {
        let mut io = ValueIoBudget {
            nodes_remaining: 65_536,
            read_bytes_remaining: 64 << 20,
            write_bytes_remaining: 64 << 20,
        };
        let mut ctx = control_context(&memory, &mut io);
        let err = archive
            .resolver
            .inspect_candidate_rule_series(
                &retained.steps,
                ActiveRuleBindingQuery {
                    target: &target,
                    history_limits: LIMITS,
                    inventory: Inventory {
                        receipts: &[],
                        submissions: &[],
                    },
                    input_query: q,
                    publications: &[],
                    target_world: candidate_world,
                    activation_limits: activation_limits(),
                    compile: None,
                },
                deadline(),
                || false,
                &mut ctx,
            )
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("target world state root or release policy differs from archive target"),
            "{err}"
        );
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn signed_archive_rule_binding_rejects_predecessor_and_authority_drift() {
    run_archive_case(check_signed_publication);
}

fn check_signed_publication() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let (pub_archive, pub_first) = initial();
    let def = pub_first.anchor.authority().definition();
    let expected_scope = GovernedRuleScope {
        world_id: &def.world.world_id,
        branch_id: &def.world.chain_id,
        profile_id: &def.profile,
    };
    let (approved_point, pre_publication_world, published_point, cert) = {
        use ed25519_dalek::{Signer, SigningKey};
        use oasis7_runtime::{GovernanceFinalitySignerRegistry, ProposalDecision};
        use std::collections::BTreeMap;

        let signer_key = SigningKey::from_bytes(&[42; 32]);
        let signer_node = "historical-signer";
        let mut before_world = pub_first.world.clone();
        governance::begin(&mut before_world);
        governance::execute(&mut before_world).unwrap();
        before_world
            .set_governance_finality_signer_registry(GovernanceFinalitySignerRegistry {
                slot_id: "activation".into(),
                threshold: 1,
                threshold_bps: 10_000,
                signer_bindings: BTreeMap::from([(
                    signer_node.into(),
                    hex::encode(signer_key.verifying_key().to_bytes()),
                )]),
                validator_stakes: BTreeMap::from([(signer_node.into(), 100)]),
            })
            .unwrap();
        let epoch = before_world.state().time
            / before_world
                .governance_execution_policy()
                .epoch_length_ticks
                .max(1);
        let finality_snapshot = before_world.governance_effective_finality_epoch_snapshot(epoch);
        before_world
            .set_governance_finality_epoch_snapshot(finality_snapshot.clone())
            .unwrap();

        let mut next_manifest = before_world.manifest().clone();
        next_manifest.content["module_changes"] = serde_json::json!({});
        let proposal_id = before_world
            .propose_manifest_update(next_manifest, "author")
            .unwrap();
        let approved_hash = before_world.shadow_proposal(proposal_id).unwrap();
        before_world
            .approve_proposal(proposal_id, "reviewer", ProposalDecision::Approve)
            .unwrap();
        let approved_point = sign_successor(
            &pub_archive,
            &pub_first,
            Change::EmptyOriginal,
            vec![],
            before_world,
        );

        let payload = GovernanceFinalityCertificate::signing_payload_v1(
            proposal_id,
            &approved_hash,
            7,
            epoch,
            &finality_snapshot.validator_set_hash,
            &finality_snapshot.stake_root,
            finality_snapshot.threshold_bps,
            finality_snapshot.effective_min_unique_signers(),
            signer_node,
        );
        let signature = format!(
            "{}{}",
            GovernanceFinalityCertificate::SIGNATURE_PREFIX_ED25519_V1,
            hex::encode(signer_key.sign(&payload).to_bytes())
        );
        let cert = GovernanceFinalityCertificate {
            proposal_id,
            manifest_hash: approved_hash,
            consensus_height: 7,
            epoch_id: epoch,
            min_unique_signers: finality_snapshot.effective_min_unique_signers(),
            threshold: finality_snapshot.threshold,
            validator_set_hash: finality_snapshot.validator_set_hash,
            stake_root: finality_snapshot.stake_root,
            threshold_bps: finality_snapshot.threshold_bps,
            signatures: BTreeMap::from([(signer_node.into(), signature)]),
        };
        let mut after_world = approved_point.world.clone();
        governance::begin(&mut after_world);
        governance::execute(&mut after_world).unwrap();
        let pre_publication_world = after_world.clone();
        after_world
            .apply_proposal_with_finality(proposal_id, &cert)
            .unwrap();
        let published_point = sign_successor(
            &pub_archive,
            &approved_point,
            Change::None,
            vec![action(41, &cert)],
            after_world,
        );
        (approved_point, pre_publication_world, published_point, cert)
    };
    let pub_target = requested(&published_point);
    let published = read(&pub_archive, &published_point).unwrap();
    let pin = receipt(&pub_target, &cert, &memory);
    let orig = action(41, &cert);
    let sub = submission(pin, 0, &orig);
    let pub_q = Query {
        expected: None,
        scan_bytes: 1 << 20,
        ..query(&cert, &memory)
    };
    {
        let mut io = ValueIoBudget {
            nodes_remaining: 65_536,
            read_bytes_remaining: 64 << 20,
            write_bytes_remaining: 64 << 20,
        };
        let mut ctx = control_context(&memory, &mut io);
        let err = pub_archive
            .resolver
            .inspect_candidate_rule_series(
                &published.steps,
                ActiveRuleBindingQuery {
                    target: &pub_target,
                    history_limits: LIMITS,
                    inventory: Inventory {
                        receipts: &[pin],
                        submissions: &[sub],
                    },
                    input_query: pub_q,
                    publications: &[],
                    target_world: &published_point.world,
                    activation_limits: activation_limits(),
                    compile: None,
                },
                deadline(),
                || false,
                &mut ctx,
            )
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("activation material count differs from verified publications"),
            "{err}"
        );
    }
    assert_eq!(memory.used(), 0);

    {
        let mut io = ValueIoBudget {
            nodes_remaining: 65_536,
            read_bytes_remaining: 64 << 20,
            write_bytes_remaining: 64 << 20,
        };
        let mut ctx = control_context(&memory, &mut io);
        let bad_step = [StepActivationMaterial {
            core_bytes: b"not-valid-activation-cbor",
            activation_id: [0x33; 32],
            predecessor: &approved_point.world,
            before: &pre_publication_world,
            after: &published_point.world,
            plan_bytes: None,
        }];
        let err = pub_archive
            .resolver
            .inspect_candidate_rule_series(
                &published.steps,
                ActiveRuleBindingQuery {
                    target: &pub_target,
                    history_limits: LIMITS,
                    inventory: Inventory {
                        receipts: &[pin],
                        submissions: &[sub],
                    },
                    input_query: pub_q,
                    publications: &bad_step,
                    target_world: &published_point.world,
                    activation_limits: activation_limits(),
                    compile: None,
                },
                deadline(),
                || false,
                &mut ctx,
            )
            .unwrap_err();
        assert!(
            err.to_string().contains("governed rule binding rejected"),
            "{err}"
        );
    }
    assert_eq!(memory.used(), 0);

    let cert_bytes = encode_canonical_cbor(&cert).unwrap();
    let rotated_metering: RuleHashV1 = [0x44; 32];
    let (pub_origin_manifest, base_manifest, new_manifest) = {
        let mut io = ValueIoBudget {
            nodes_remaining: 65_536,
            read_bytes_remaining: 64 << 20,
            write_bytes_remaining: 64 << 20,
        };
        let mut ctx = control_context(&memory, &mut io);
        (
            pub_first.world.paid_manifest_hash32(&mut ctx).unwrap(),
            approved_point.world.paid_manifest_hash32(&mut ctx).unwrap(),
            published_point
                .world
                .paid_manifest_hash32(&mut ctx)
                .unwrap(),
        )
    };
    let core_bytes = encode_canonical_cbor(&NativeActivationCoreWire {
        schema_version: "VersionActivationV1",
        scope: CoreScopeWire {
            world_id: expected_scope.world_id,
            branch_id: expected_scope.branch_id,
        },
        proposal_id: cert.proposal_id.to_string(),
        prior_activation_id: None,
        base_manifest_hash: Bytes32(base_manifest),
        new_manifest_hash: Bytes32(new_manifest),
        from_execution_version: EXECUTION_VERSION_NATIVE_V0,
        to_execution_version: EXECUTION_VERSION_NATIVE_V0,
        effective_canonical_height: 100,
        metering_schedule_version: "schedule-v0-2",
        metering_schedule_hash: Bytes32(rotated_metering),
        artifact_identities: [],
        compatibility_declaration_hash: Bytes32([0x55; 32]),
        migrations: [],
        governance_receipt_ref: CoreRefWire {
            digest: Bytes32(Sha256::digest(&cert_bytes).into()),
            byte_length: cert_bytes.len() as u64,
        },
    })
    .unwrap();
    let step_activation_id: RuleHashV1 = Sha256::new()
        .chain_update(b"oasis7/version-activation/v1")
        .chain_update([0u8])
        .chain_update(&core_bytes)
        .finalize()
        .into();

    // Historical `predecessor` World state-root tamper fails closed before runtime inspection.
    {
        let mut tampered_pred = approved_point.world.clone();
        let mut altered_pred_policy = tampered_pred.governance_execution_policy().clone();
        altered_pred_policy.timelock_ticks += 1;
        tampered_pred
            .set_governance_execution_policy(altered_pred_policy)
            .unwrap();
        let mut io = ValueIoBudget {
            nodes_remaining: 65_536,
            read_bytes_remaining: 64 << 20,
            write_bytes_remaining: 64 << 20,
        };
        let mut ctx = control_context(&memory, &mut io);
        let tampered_step = [StepActivationMaterial {
            core_bytes: &core_bytes,
            activation_id: step_activation_id,
            predecessor: &tampered_pred,
            before: &pre_publication_world,
            after: &published_point.world,
            plan_bytes: None,
        }];
        let err = pub_archive
            .resolver
            .inspect_candidate_rule_series(
                &published.steps,
                ActiveRuleBindingQuery {
                    target: &pub_target,
                    history_limits: LIMITS,
                    inventory: Inventory {
                        receipts: &[pin],
                        submissions: &[sub],
                    },
                    input_query: pub_q,
                    publications: &tampered_step,
                    target_world: &published_point.world,
                    activation_limits: activation_limits(),
                    compile: None,
                },
                deadline(),
                || false,
                &mut ctx,
            )
            .unwrap_err();
        assert!(
            err.to_string().contains(
                "transition before world state root or release policy differs from archive predecessor"
            ),
            "{err}"
        );
    }
    assert_eq!(memory.used(), 0);

    // Pre-publication `before` World authority or artifact drift (with valid `predecessor`)
    // fails closed across policy, emergency brake, finality admissions/rotations, and WASM artifacts.
    {
        let mut policy_drift = pre_publication_world.clone();
        let mut altered_before_policy = policy_drift.governance_execution_policy().clone();
        altered_before_policy.timelock_ticks += 1;
        policy_drift
            .set_governance_execution_policy(altered_before_policy)
            .unwrap();

        let mut snap = pre_publication_world.snapshot();
        snap.governance_emergency_brake_until_tick = Some(999);
        let brake_drift = World::from_snapshot_with_release_security_policy(
            snap,
            pre_publication_world.journal().clone(),
            pre_publication_world.release_security_policy().clone(),
        )
        .unwrap();

        let mut raw_world = serde_json::to_value(&pre_publication_world).unwrap();
        raw_world["state"]["governance_validator_admissions"]["forged-signer"] =
            serde_json::json!({});
        let admission_drift: World = serde_json::from_value(raw_world).unwrap();

        let mut artifact_drift = pre_publication_world.clone();
        let fake_wasm = b"\0asm\x01\0\0\0";
        artifact_drift
            .register_module_artifact(hex::encode(Sha256::digest(fake_wasm)), fake_wasm)
            .unwrap();

        for tampered_before in [policy_drift, brake_drift, admission_drift, artifact_drift] {
            let mut io = ValueIoBudget {
                nodes_remaining: 65_536,
                read_bytes_remaining: 64 << 20,
                write_bytes_remaining: 64 << 20,
            };
            let mut ctx = control_context(&memory, &mut io);
            let tampered_step = [StepActivationMaterial {
                core_bytes: &core_bytes,
                activation_id: step_activation_id,
                predecessor: &approved_point.world,
                before: &tampered_before,
                after: &published_point.world,
                plan_bytes: None,
            }];
            let err = pub_archive
                .resolver
                .inspect_candidate_rule_series(
                    &published.steps,
                    ActiveRuleBindingQuery {
                        target: &pub_target,
                        history_limits: LIMITS,
                        inventory: Inventory {
                            receipts: &[pin],
                            submissions: &[sub],
                        },
                        input_query: pub_q,
                        publications: &tampered_step,
                        target_world: &published_point.world,
                        activation_limits: activation_limits(),
                        compile: None,
                    },
                    deadline(),
                    || false,
                    &mut ctx,
                )
                .unwrap_err();
            assert!(
                err.to_string().contains(
                    "transition pre-publication world drifts from archive predecessor governance authority"
                ),
                "{err}"
            );
        }
    }
    assert_eq!(memory.used(), 0);

    // Authentic signed-archive publication transition succeeds in candidate-only inspection,
    // while capability minting (`resolve_active_rule_binding`) STILL fails closed on profile-2 v1/v3..v6!
    {
        let mut io = ValueIoBudget {
            nodes_remaining: 65_536,
            read_bytes_remaining: 64 << 20,
            write_bytes_remaining: 64 << 20,
        };
        let mut ctx = control_context(&memory, &mut io);
        let valid_step = [StepActivationMaterial {
            core_bytes: &core_bytes,
            activation_id: step_activation_id,
            predecessor: &approved_point.world,
            before: &pre_publication_world,
            after: &published_point.world,
            plan_bytes: None,
        }];
        let report = pub_archive
            .resolver
            .inspect_candidate_rule_series(
                &published.steps,
                ActiveRuleBindingQuery {
                    target: &pub_target,
                    history_limits: LIMITS,
                    inventory: Inventory {
                        receipts: &[pin],
                        submissions: &[sub],
                    },
                    input_query: pub_q,
                    publications: &valid_step,
                    target_world: &published_point.world,
                    activation_limits: activation_limits(),
                    compile: None,
                },
                deadline(),
                || false,
                &mut ctx,
            )
            .unwrap();
        assert_eq!(report.origin_manifest_hash, pub_origin_manifest);
        assert_eq!(report.target_manifest_hash, new_manifest);
        assert_eq!(report.publications_verified, 1);
        assert_eq!(
            report.publication_report.candidate_activation_id,
            Some(step_activation_id)
        );
        assert_eq!(
            report.publication_report.candidate_metering_schedule_hash,
            Some(rotated_metering)
        );

        let cap_err = pub_archive
            .resolver
            .resolve_active_rule_binding(
                ActiveRuleBindingQuery {
                    target: &pub_target,
                    history_limits: LIMITS,
                    inventory: Inventory {
                        receipts: &[pin],
                        submissions: &[sub],
                    },
                    input_query: pub_q,
                    publications: &valid_step,
                    target_world: &published_point.world,
                    activation_limits: activation_limits(),
                    compile: None,
                },
                deadline(),
                || false,
                &mut ctx,
            )
            .unwrap_err();
        assert!(
            cap_err.to_string().contains(
                "profile 2 carrier schema lacks activation-core and canonical-block inclusion commitments"
            ),
            "{cap_err}"
        );
    }
    assert_eq!(memory.used(), 0);
}

#[test]
fn candidate_rechecks_the_retained_middle_even_without_publications() {
    run_archive_case(check_retained_middle);
}

fn check_retained_middle() {
    let (archive, first) = initial();
    let middle = successor(&archive, &first, Change::EmptyOriginal);
    let last = successor(&archive, &middle, Change::EmptyOriginal);
    let target = requested(&last);
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let mut retained = read(&archive, &last).unwrap();
    assert_eq!(retained.steps.len(), 3);
    let run = |steps: &[rule_history::Step], visits: u64| {
        let mut io = ValueIoBudget {
            nodes_remaining: 65_536,
            read_bytes_remaining: 64 << 20,
            write_bytes_remaining: 64 << 20,
        };
        let mut ctx = control_context(&memory, &mut io);
        ctx.charge_work((1u64 << 24) - visits, 0).unwrap();
        let report = archive.resolver.inspect_candidate_rule_series(
            steps,
            ActiveRuleBindingQuery {
                target: &target,
                history_limits: LIMITS,
                inventory: Inventory {
                    receipts: &[],
                    submissions: &[],
                },
                input_query: Query {
                    expected: None,
                    actions: 16,
                    per_payload: 64 << 10,
                    total_payload: 256 << 10,
                    certificate_bytes: 64 << 10,
                    scan_bytes: 1 << 20,
                    memory: &memory,
                },
                publications: &[],
                target_world: &last.world,
                activation_limits: activation_limits(),
                compile: None,
            },
            deadline(),
            || false,
            &mut ctx,
        );
        drop(ctx);
        assert_eq!(memory.used(), 0);
        report
    };
    let budget = 1u64 << 24;
    let accepted = run(&retained.steps, budget).unwrap();
    assert_eq!(accepted.publications_verified, 0);
    assert_eq!(accepted.origin_manifest_hash, accepted.target_manifest_hash);
    assert_unavailable(run(&retained.steps, 15));

    // Keep both checkpoint identities and their manifests unchanged.
    let pin = retained.steps.remove(1);
    let error = run(&retained.steps, budget).unwrap_err().to_string();
    assert!(error.contains("retained rule interval length mismatch"));
    retained.steps.insert(1, pin);
    let original = retained.steps[1].wasm_root.clone();
    let digit = if original.starts_with('0') { "1" } else { "0" };
    retained.steps[1].wasm_root.replace_range(..1, digit);
    let error = run(&retained.steps, budget).unwrap_err().to_string();
    assert!(error.contains("retained rule step mismatch"));
    retained.steps[1].wasm_root = original;
    let changes = retained.steps[1].publications.take().unwrap();
    assert!(changes.changes.is_empty());
    let error = run(&retained.steps, budget).unwrap_err().to_string();
    assert!(error.contains("retained rule publications mismatch"));
    retained.steps[1].publications = Some(changes);

    // The retained result cannot supply a missing authenticated record.
    let path = published_path(&archive, &middle);
    std::fs::rename(path, archive.root.join("unavailable")).unwrap();
    assert_internal(run(&retained.steps, budget));
    archive.save(&middle.candidate, &middle.proof);
    assert_eq!(run(&retained.steps, budget).unwrap(), accepted);
}
