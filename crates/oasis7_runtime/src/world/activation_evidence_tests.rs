use super::core::{Binding, Migration};
use super::*;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::rule_plan::decode_rule_plan_v1;
#[path = "activation_core_storage_tests.rs"]
mod core_storage;
#[path = "activation_evidence_fixture.rs"]
mod fixture;
use fixture::{Fixture, LIMITS, WASM, fixture, reference};

impl Fixture {
    fn with<T>(&self, f: impl FnOnce(Evidence<'_>) -> T) -> T {
        let bytes = encode_canonical_cbor(&self.core).unwrap();
        f(Evidence {
            scope: &self.core.scope,
            core_bytes: &bytes,
            activation_id: domain_hash(b"oasis7/version-activation/v1", &bytes),
            before: &self.before,
            governance_receipt: &self.receipt,
            after: &self.after,
            plan: Some(&self.body),
        })
    }

    fn applied_mut(&mut self) -> &mut GovernanceEvent {
        let crate::WorldEventBody::Governance(event) =
            &mut self.after.journal.events.last_mut().unwrap().body
        else {
            panic!("missing application")
        };
        event
    }

    fn check(&self) -> Result<Candidate> {
        self.with(run)
    }
}

fn bounded(input: Evidence<'_>, limits: Limits, cancel: impl FnMut() -> bool) -> Result<Candidate> {
    let memory = MemoryBudget::new(64 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, cancel).unwrap();
    let result = inspect(&fixture::READER, input, limits, &mut ctx);
    assert_eq!(ctx.is_poisoned(), result.is_err());
    drop(ctx);
    // A paid validation error can itself own an admitted diagnostic.
    if let Ok(candidate) = &result {
        assert!(candidate.core.uses_budget(&memory));
        assert!(candidate.plan.uses_budget(&memory));
        assert_eq!(
            memory.used(),
            candidate.plan.reserved_bytes() + candidate.core.reserved_bytes()
        );
    } else if !matches!(&result, Err(StageError::PaidWorld { .. })) {
        assert_eq!(memory.used(), 0);
    }
    result
}

fn run(input: Evidence<'_>) -> Result<Candidate> {
    bounded(input, LIMITS, || false)
}

#[test]
fn activation_preserves_distinct_approval_application_and_plan_digests() {
    for strip in [true, false] {
        let mut f = fixture(strip);
        let candidate = f.check().unwrap();
        let applied = f.core.new_manifest_hash.0;
        assert_eq!(candidate.approved_hash != applied, strip);
        assert_ne!(candidate.activation_id, candidate.plan_hash);
        assert_eq!(
            candidate.plan_hash,
            rule_plan_hash_v1(
                "fixture-v1",
                applied,
                candidate.activation_id,
                &candidate.plan,
                LIMITS.plan
            )
            .unwrap()
        );
        f.core.effective_canonical_height += 1;
        let later = f.check().unwrap();
        assert_eq!(*candidate.plan, *later.plan);
        assert_ne!(candidate.activation_id, later.activation_id);
        assert_ne!(candidate.plan_hash, later.plan_hash);
        assert_eq!(
            f.before.current_manifest_hash().unwrap(),
            hex::encode(f.core.base_manifest_hash.0)
        );
    }
}

#[test]
fn activation_plan_holds_one_pool_charge_and_refuses_a_second_short_candidate() {
    let f = fixture(false);
    let mut required = size_of::<RulePlanV1>();
    let expected =
        oasis7_wasm_abi::rule_plan::decode_rule_plan_with_admission_v1(&f.body, LIMITS.plan, |n| {
            required += n;
            true
        })
        .unwrap();
    const CAP: usize = 1 << 20;
    let memory = MemoryBudget::new(CAP, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let rival = memory
        .reserve_ordinary(CAP - memory.used() - 2 * required + 1)
        .unwrap();
    let base = memory.used();
    let first = plan_decode::decode(&f.body, LIMITS.plan, &mut ctx).unwrap();
    assert_eq!(*first, expected);
    assert_eq!(first.reserved_bytes(), required);
    assert!(first.uses_budget(&memory));
    assert_eq!(memory.used(), base + required);
    assert!(matches!(
        plan_decode::decode(&f.body, LIMITS.plan, &mut ctx),
        Err(StageError::Memory(_))
    ));
    assert!(ctx.is_poisoned());
    assert_eq!(memory.used(), base + required);
    drop(ctx);
    drop(rival);
    assert_eq!(memory.used(), required);
    drop(first);
    assert_eq!(memory.used(), 0);
}

#[test]
fn activation_plan_releases_partial_allocations_after_cancellation_or_bad_wire() {
    let f = fixture(true);
    for cancel in [true, false] {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = quota();
        let base = std::cell::Cell::new(usize::MAX);
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || {
            cancel && memory.used() > base.get()
        })
        .unwrap();
        base.set(memory.used() + size_of::<RulePlanV1>() + "pre_fifo".len());
        let end = f.body.len() - usize::from(!cancel);
        let result = plan_decode::decode(&f.body[..end], LIMITS.plan, &mut ctx);
        if cancel {
            assert!(matches!(result, Err(StageError::Control(_))));
        } else {
            assert!(matches!(result, Err(Invalid("unsupported rule plan body"))));
        }
        assert!(ctx.is_poisoned());
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn published_artifact_identity_vectors_are_encoding_only() {
    let mut identity = ModuleArtifactIdentity {
        source_hash: "00".repeat(32),
        build_manifest_hash: "01".repeat(32),
        signer_node_id: "node-a".into(),
        signature_scheme: "ed25519".into(),
        artifact_signature: format!("modsig:ed25519:v1:{}", "0".repeat(128)),
    };
    for (signer, expected) in [
        (
            "node-a",
            "d2ac879455edd85e838d75ac80f7ce1eac6bfe46115515bf1a6ee40ff74b2ea1",
        ),
        (
            "node-b",
            "0c5c1b9ace53ca878b74ea1c180d93ae54ac58c4623e64dc796541b86f87ed53",
        ),
    ] {
        identity.signer_node_id = signer.into();
        assert_eq!(
            material::identity_hash(&identity).unwrap(),
            Hash32::hex(expected).unwrap()
        );
    }
    identity.source_hash = "AA".repeat(32);
    assert!(material::identity_hash(&identity).is_err());
    identity.source_hash = "00".repeat(32);
    identity.signature_scheme = "identity_hash_v1".into();
    assert!(material::identity_hash(&identity).is_err());
}

#[test]
fn activation_rejects_wrong_domain_branch_extra_fields_and_noncanonical_input() {
    let mut f = fixture(true);
    f.with(|input| {
        let other = Scope {
            world_id: input.scope.world_id.clone(),
            branch_id: "fork".into(),
        };
        let wrong = domain_hash(b"oasis7/rule-plan/v1", input.core_bytes);
        assert!(
            run(Evidence {
                scope: &other,
                ..input
            })
            .is_err()
        );
        assert!(
            run(Evidence {
                activation_id: wrong,
                ..input
            })
            .is_err()
        );
        let mut value = serde_cbor::value::to_value(&f.core).unwrap();
        let serde_cbor::Value::Map(map) = &mut value else {
            unreachable!()
        };
        map.insert(
            serde_cbor::Value::Text("activation_id".into()),
            serde_cbor::Value::Bytes(vec![0; 32]),
        );
        let extra = encode_canonical_cbor(&value).unwrap();
        for bytes in [extra, serde_cbor::to_vec(&f.core).unwrap()] {
            assert_ne!(bytes, input.core_bytes);
            let activation_id = domain_hash(b"oasis7/version-activation/v1", &bytes);
            assert!(
                run(Evidence {
                    core_bytes: &bytes,
                    activation_id,
                    ..input
                })
                .is_err()
            );
        }
    });
    f.core.schema_version = "VersionActivationV0".into();
    assert!(f.check().is_err());
    f.core.schema_version = "VersionActivationV1".into();
    f.core.metering_schedule_version = "界".repeat(86);
    assert!(f.check().is_err());
}

#[test]
fn activation_sets_have_strict_complete_keys() {
    let mut f = fixture(true);
    f.core.prior_activation_id = None;
    let m = Migration {
        object_kind: "component".into(),
        namespace: "example".into(),
        name: "state".into(),
        from_schema_version: 1,
        to_schema_version: 2,
        from_schema_hash: Hash32([0; 32]),
        to_schema_hash: Hash32([1; 32]),
        migration_wasm_hash: Hash32([2; 32]),
        migration_manifest_hash: Hash32([3; 32]),
        instance_id: "inst".into(),
        entity_id: "entity".into(),
        output_limit_bytes: 1,
    };
    let mut other = m.clone();
    other.entity_id.push('2');
    f.core.migrations = vec![m.clone(), other];
    f.check().unwrap();
    f.core.migrations.reverse();
    assert!(matches!(
        f.check(),
        Err(Invalid("invalid activation migration set"))
    ));
    f.core.migrations = vec![m.clone(), m];
    f.core.migrations[1].output_limit_bytes = 2;
    assert!(matches!(
        f.check(),
        Err(Invalid("invalid activation migration set"))
    ));
    f.core.migrations.truncate(1);
    // Every call re-encodes the core and recomputes the activation ID.
    let forward = f.check().unwrap().activation_id;
    f.core.migrations[0].to_schema_version = 1;
    assert!(matches!(
        f.check(),
        Err(Invalid("invalid activation migration set"))
    ));
    f.core.migrations[0].from_schema_version = 2;
    assert_ne!(forward, f.check().unwrap().activation_id);
    f.core.migrations[0].output_limit_bytes = 0;
    assert!(f.check().is_err());
    f.core.migrations.clear();
    let mut duplicate = f.core.artifact_identities[0].clone();
    duplicate.artifact_identity_hash = Hash32([9; 32]);
    f.core.artifact_identities.push(duplicate);
    assert!(matches!(
        f.check(),
        Err(Invalid("invalid activation artifact set"))
    ));
    f.core.artifact_identities[1].module_id = "before".into();
    assert!(matches!(
        f.check(),
        Err(Invalid("invalid activation artifact set"))
    ));
    f.core
        .artifact_identities
        .resize(1025, f.core.artifact_identities[0].clone());
    f.with(|input| {
        assert!(matches!(
            bounded(
                input,
                Limits {
                    core_bytes: 1 << 20,
                    ..LIMITS
                },
                || false
            ),
            Err(Invalid("activation core shape"))
        ))
    });
}

#[test]
fn activation_rejects_nonminimal_certificate_even_with_rebound_reference() {
    let mut f = fixture(true);
    // Retain the exact map entries and signatures, but widen the map header.
    let count = f.receipt[0].checked_sub(0xa0).unwrap();
    assert!(count < 24);
    f.receipt.splice(..1, [0xb8, count]);
    let cert: GovernanceFinalityCertificate = serde_cbor::from_slice(&f.receipt).unwrap();
    assert_ne!(encode_canonical_cbor(&cert).unwrap(), f.receipt);
    f.core.governance_receipt_ref = reference(&f.receipt);
    assert!(matches!(
        f.check(),
        Err(Invalid("noncanonical governance certificate"))
    ));
}

#[test]
fn governance_requires_original_receipt_and_authorized_historical_key() {
    let mut f = fixture(true);
    let receipt = f.receipt.clone();
    f.core.governance_receipt_ref.byte_length += 1;
    assert!(f.check().is_err());
    f.core.governance_receipt_ref = reference(&receipt);
    let mut cert: GovernanceFinalityCertificate = serde_cbor::from_slice(&receipt).unwrap();
    cert.consensus_height += 1;
    f.receipt = encode_canonical_cbor(&cert).unwrap();
    assert!(matches!(
        f.check(),
        Err(Invalid("activation reference digest"))
    ));
    // Even a re-bound reference and matching Applied metadata cannot replace a signature.
    f.core.governance_receipt_ref = reference(&f.receipt);
    let GovernanceEvent::Applied {
        consensus_height, ..
    } = f.applied_mut()
    else {
        unreachable!()
    };
    *consensus_height = Some(cert.consensus_height);
    assert!(matches!(f.check(), Err(StageError::PaidWorld { .. })));
    let mut f = fixture(false);
    f.before.governance_finality_epoch_snapshots.clear();
    assert!(f.check().is_err());
    let mut f = fixture(false);
    f.before.state.governance_finality_signer_registry = None;
    assert!(f.check().is_err());
}

#[test]
fn governance_rejects_approval_drift_and_substitution_of_applied_signers() {
    let mut f = fixture(true);
    let id = f.core.proposal_id.parse::<u64>().unwrap();
    let proposal = f.before.proposals.get_mut(&id).unwrap();
    proposal.manifest = proposal.manifest.without_module_changes().unwrap();
    assert!(matches!(
        f.check(),
        Err(Invalid("governance approved or base manifest mismatch"))
    ));
    let mut f = fixture(true);
    let GovernanceEvent::Applied {
        signer_node_ids, ..
    } = f.applied_mut()
    else {
        unreachable!()
    };
    signer_node_ids.clear();
    assert!(matches!(
        f.check(),
        Err(Invalid("governance application mismatch"))
    ));
    let mut f = fixture(true);
    let approved = f.check().unwrap().approved_hash;
    f.core.new_manifest_hash = Hash32(approved);
    assert!(matches!(
        f.check(),
        Err(Invalid("governance application mismatch"))
    ));
    let mut f = fixture(true);
    f.core.proposal_id.insert(0, '0');
    assert!(f.check().is_err());
}

#[test]
fn artifact_evidence_requires_every_exact_binary_manifest_and_real_signature() {
    let mut f = fixture(true);
    f.after.module_artifact_bytes.clear();
    assert!(matches!(
        f.check(),
        Err(Invalid("historical artifact unavailable"))
    ));
    let mut f = fixture(true);
    let wasm_key = hex::encode(f.core.artifact_identities[0].wasm_hash.0);
    f.after
        .module_artifact_bytes
        .insert(wasm_key, std::sync::Arc::from(b"different".as_slice()));
    assert!(matches!(
        f.check(),
        Err(Invalid("incorrect module or artifact bytes"))
    ));
    let mut f = fixture(true);
    let key = ModuleRegistry::record_key("economy", "1");
    let identity = f
        .after
        .module_registry
        .records
        .get_mut(&key)
        .unwrap()
        .manifest
        .artifact_identity
        .as_mut()
        .unwrap();
    identity.source_hash = "ab".repeat(32);
    f.core.artifact_identities[0].artifact_identity_hash =
        material::identity_hash(identity).unwrap();
    f.before
        .module_registry
        .records
        .get_mut(&key)
        .unwrap()
        .manifest
        .artifact_identity = Some(identity.clone());
    assert!(matches!(
        f.check(),
        Err(Invalid("historical artifact signature mismatch"))
    ));
    let mut f = fixture(true);
    f.after
        .module_registry
        .records
        .get_mut(&key)
        .unwrap()
        .manifest
        .name
        .push('!');
    assert!(matches!(
        f.check(),
        Err(Invalid("module changed without approval"))
    ));
    f.before
        .module_registry
        .records
        .get_mut(&key)
        .unwrap()
        .manifest
        .name
        .push('!');
    assert!(matches!(
        f.check(),
        Err(Invalid("plan module or metering mismatch"))
    ));
    let mut f = fixture(true);
    f.core.artifact_identities[0].artifact_identity_hash = Hash32([8; 32]);
    assert!(matches!(
        f.check(),
        Err(Invalid("activation identity mismatch"))
    ));
}

#[test]
fn no_implicit_legacy_plan_or_caller_digest_substitution() {
    let mut f = fixture(false);
    f.with(|input| {
        assert!(
            run(Evidence {
                plan: None,
                ..input
            })
            .is_err()
        );
        // Another canonical body with exactly the same encoded length.
        let mut other = decode_rule_plan_v1(&f.body, LIMITS.plan).unwrap();
        other.groups[0].group_id = "two".into();
        let bytes = encode_rule_plan_v1(&other, LIMITS.plan).unwrap();
        assert_eq!(bytes.len(), f.body.len());
        assert_ne!(bytes, f.body);
        assert!(matches!(
            run(Evidence {
                plan: Some(&bytes),
                ..input
            }),
            Err(Invalid("activation reference digest"))
        ));
    });
    // A genuinely approved commitment still cannot bless malformed plan bytes.
    let bad = fixture::signed_fixture(false, |body, entry| {
        body[1] = 2;
        entry.as_mut().unwrap()["digest"] = hex::encode(Sha256::digest(body.as_slice())).into();
    });
    assert!(matches!(
        bad.check(),
        Err(Invalid("unsupported rule plan body"))
    ));
    f.core.to_execution_version = "legacy".into();
    assert!(matches!(f.check(), Err(Invalid("unsupported plan reader"))));
    f.core.to_execution_version = "fixture-v1".into();
    f.core.metering_schedule_hash = Hash32([0; 32]);
    assert!(f.check().is_err());
}

#[test]
fn evidence_checks_reject_budget_exhaustion_and_last_check_cancellation() {
    let f = fixture(true);
    f.with(|input| {
        for limits in [
            Limits {
                core_bytes: input.core_bytes.len() - 1,
                ..LIMITS
            },
            Limits {
                receipt_bytes: f.receipt.len() - 1,
                ..LIMITS
            },
            Limits {
                total_manifest_bytes: 1,
                ..LIMITS
            },
            Limits {
                total_wasm_bytes: WASM.len() - 1,
                ..LIMITS
            },
            Limits {
                plan: RuleWireBoundsV1 {
                    max_items: 1,
                    ..LIMITS.plan
                },
                ..LIMITS
            },
        ] {
            assert!(bounded(input, limits, || false).is_err());
        }
        let mut calls = 0;
        bounded(input, LIMITS, || {
            calls += 1;
            false
        })
        .unwrap();
        let mut remaining = calls;
        let failure = bounded(input, LIMITS, || {
            remaining -= 1;
            remaining == 0
        });
        assert!(matches!(failure, Err(StageError::Control(_))));
        assert_eq!(remaining, 0);
    });
}

#[test]
fn activation_disallows_module_changes_requiring_unbounded_world_scans() {
    use serde_json::json;
    let mut manifest = crate::Manifest::default();
    for value in [
        json!({"activate":[{"module_id":crate::M1_STORAGE_POWER_MODULE_ID,"version":crate::M1_STORAGE_POWER_MODULE_VERSION}]}),
        json!({"upgrade":[{"to_version":"0.2.0"}]}),
        json!({"register":[{}]}),
        json!({"deactivate":[{}]}),
        json!({"future":[]}),
        json!({"activate":null}),
    ] {
        manifest.content = json!({"module_changes":value});
        assert!(governance::applied_projection(&manifest).is_err());
    }
    manifest.content = json!({"module_changes":null});
    assert!(governance::applied_projection(&manifest).unwrap().is_none());
    manifest.content =
        json!({"module_changes":{"activate":[],"deactivate":[],"register":[],"upgrade":[]}});
    assert!(governance::applied_projection(&manifest).unwrap().is_some());
}

#[test]
fn activation_requires_bounded_preexisting_module_evidence() {
    let mut f = fixture(true);
    f.before.module_registry.records.clear();
    assert!(matches!(
        f.check(),
        Err(Invalid("historical module unavailable"))
    ));
    let mut f = fixture(true);
    let wasm_key = hex::encode(f.core.artifact_identities[0].wasm_hash.0);
    f.before.module_artifact_bytes.clear();
    assert!(matches!(
        f.check(),
        Err(Invalid("historical artifact unavailable"))
    ));
    for n in [WASM.len(), 1 << 20] {
        f.before
            .module_artifact_bytes
            .insert(wasm_key.clone(), std::sync::Arc::from(vec![0; n]));
        assert!(matches!(
            f.check(),
            Err(Invalid("incorrect module or artifact bytes"))
        ));
    }
    let f = fixture(true);
    f.with(|input| {
        let mut limits = Limits {
            total_wasm_bytes: 2 * WASM.len() - 1,
            ..LIMITS
        };
        assert!(matches!(
            bounded(input, limits, || false),
            Err(Invalid("cumulative module byte limit"))
        ));
        limits.total_wasm_bytes += 1;
        bounded(input, limits, || false).unwrap();
    });
}

#[path = "activation_publication_tests.rs"]
mod publication;

#[test]
fn plan_reference_requires_one_signed_commitment_without_alternate_body() {
    use serde_json::json;
    for strip in [false, true] {
        let missing = fixture::signed_fixture(strip, |_, entry| *entry = None);
        assert!(matches!(
            missing.check(),
            Err(Invalid("missing plan reference"))
        ));
        let ambiguous = fixture::signed_fixture(strip, |body, entry| {
            entry.as_mut().unwrap()["body"] = json!(body);
        });
        assert!(matches!(
            ambiguous.check(),
            Err(Invalid("plan reference shape"))
        ));
        let multiple = fixture::signed_fixture(strip, |_, entry| {
            let original = entry.take().unwrap();
            *entry = Some(json!([original, original]));
        });
        assert!(matches!(
            multiple.check(),
            Err(Invalid("plan reference shape"))
        ));
    }
}

#[test]
fn plan_reference_requires_canonical_decimal_length_in_signed_json() {
    use serde_json::json;
    for strip in [true, false] {
        let numeric = fixture::signed_fixture(strip, |body, entry| {
            entry.as_mut().unwrap()["byte_length"] = json!(body.len());
        });
        assert!(matches!(
            numeric.check(),
            Err(Invalid("plan reference length"))
        ));
        fixture(strip).check().unwrap();
    }
    for invalid in [
        json!(0),
        json!(-1),
        json!(1.5),
        json!(null),
        json!(""),
        json!("0"),
        json!("01"),
        json!("+1"),
        json!("-1"),
        json!("1 "),
        json!("1e0"),
        json!("１"),
        json!("18446744073709551616"),
        json!("1".repeat(21)),
    ] {
        let f = fixture::signed_fixture(true, |_, entry| {
            entry.as_mut().unwrap()["byte_length"] = invalid;
        });
        assert!(matches!(f.check(), Err(Invalid("plan reference length"))));
    }
    // Both ends of the nonzero range parse. Neither matches the actual plan.
    for length in [1, u64::MAX] {
        let wrong_length = fixture::signed_fixture(true, |_, entry| {
            entry.as_mut().unwrap()["byte_length"] = json!(length.to_string());
        });
        assert!(matches!(
            wrong_length.check(),
            Err(Invalid("activation reference length"))
        ));
    }
}

#[test]
fn signed_plan_reference_rejects_malformed_digest_before_body_comparison() {
    use serde_json::json;
    for strip in [true, false] {
        fixture(strip).check().unwrap();
        for (digest, expected) in [
            (json!(null), "plan reference digest"),
            (json!("a".repeat(63)), "noncanonical digest"),
            (json!("a".repeat(65)), "noncanonical digest"),
            (json!(format!("{}g", "a".repeat(63))), "invalid digest"),
        ] {
            let f = fixture::signed_fixture(strip, |_, entry| {
                entry.as_mut().unwrap()["digest"] = digest;
            });
            assert!(matches!(f.check(), Err(Invalid(reason)) if reason == expected));
        }
    }
}

#[test]
fn plan_reference_checks_signed_length_and_canonical_digest() {
    use serde_json::json;
    let wrong_length = fixture::signed_fixture(true, |body, entry| {
        entry.as_mut().unwrap()["byte_length"] = json!((body.len() + 1).to_string());
    });
    assert!(matches!(
        wrong_length.check(),
        Err(Invalid("activation reference length"))
    ));
    let uppercase = fixture::signed_fixture(false, |_, entry| {
        entry.as_mut().unwrap()["digest"] = json!("AB".repeat(32));
    });
    assert!(matches!(
        uppercase.check(),
        Err(Invalid("noncanonical digest"))
    ));
    let wrong_digest = fixture::signed_fixture(false, |_, entry| {
        entry.as_mut().unwrap()["digest"] = json!("00".repeat(32));
    });
    assert!(matches!(
        wrong_digest.check(),
        Err(Invalid("activation reference digest"))
    ));
}

#[test]
fn plan_reference_cannot_be_rebound_after_governance_approval() {
    let mut f = fixture(true);
    let id = f.core.proposal_id.parse::<u64>().unwrap();
    let mut plan = decode_rule_plan_v1(&f.body, LIMITS.plan).unwrap();
    plan.groups[0].group_id = "two".into();
    f.body = encode_rule_plan_v1(&plan, LIMITS.plan).unwrap();
    // Even a new digest matching the replacement bytes changes the approved
    // proposal. The original certificate cannot authenticate that change.
    let replacement = hex::encode(Sha256::digest(&f.body));
    let proposal = f.before.proposals.get_mut(&id).unwrap();
    proposal.manifest.content[fixture::READER.field]["digest"] = replacement.into();
    assert!(matches!(
        f.check(),
        Err(Invalid("governance approved or base manifest mismatch"))
    ));
}

#[test]
fn registration_continuity_rejects_rewritten_provenance() {
    let key = ModuleRegistry::record_key("economy", "1");
    for field in 0..3 {
        let mut f = fixture(true);
        let record = f.after.module_registry.records.get_mut(&key).unwrap();
        match field {
            0 => record.registered_at += 1,
            1 => record.registered_by.push('!'),
            _ => record.audit_event_id = Some(23),
        }
        assert!(matches!(
            f.check(),
            Err(Invalid("registration changed without approval"))
        ));
    }
    let mut f = fixture(false);
    let mut policy = f.after.release_security_policy().clone();
    policy.allow_local_finality_signing = !policy.allow_local_finality_signing;
    f.after.set_release_security_policy(policy);
    assert!(matches!(
        f.check(),
        Err(Invalid("release policy changed during publication"))
    ));
}

#[test]
fn registration_continuity_compares_active_mapping_without_selecting_it() {
    for (prior, current) in [
        (None, Some("1")),
        (Some("1"), None),
        (Some("1"), Some("2")),
        (Some("2"), Some("2")),
    ] {
        let mut f = fixture(false);
        for (world, version) in [(&mut f.before, prior), (&mut f.after, current)] {
            world.module_registry.active.remove("economy");
            if let Some(value) = version {
                world
                    .module_registry
                    .active
                    .insert("economy".into(), value.into());
            }
        }
        if prior == current {
            f.check().unwrap();
        } else {
            assert!(matches!(
                f.check(),
                Err(Invalid("active version changed without approval"))
            ));
        }
    }
}

#[test]
fn registration_continuity_checks_the_last_chunk() {
    let mut f = fixture(true);
    let key = ModuleRegistry::record_key("economy", "1");
    for world in [&mut f.before, &mut f.after] {
        world
            .module_registry
            .records
            .get_mut(&key)
            .unwrap()
            .registered_by = "x".repeat(8192) + "a";
    }
    f.check().unwrap();
    f.after
        .module_registry
        .records
        .get_mut(&key)
        .unwrap()
        .registered_by
        .replace_range(8192.., "b");
    assert!(matches!(
        f.check(),
        Err(Invalid("registration changed without approval"))
    ));
}

#[test]
fn applied_projection_preserves_manifest_bytes_and_hash_work() {
    use serde_json::json;
    fn trace(value: &impl Serialize) -> (String, Vec<(u64, u64)>) {
        let mut work = Vec::new();
        let hash = hash_json_with_work_v1(value, &mut |v, b| {
            work.push((v, b));
            Ok::<_, ()>(())
        })
        .unwrap();
        (hash, work)
    }
    for content in [
        json!({"module_changes":{}}),
        json!({"module_changes":{"activate":[]}, "z":null, "a":17, "x":1.25}),
        json!({"first":{"module_changes":[1]}, "module_changes":{"upgrade":[]}, "n":"界\n".repeat(3000), "z":[true,null]}),
    ] {
        let original = crate::Manifest {
            version: u64::MAX,
            content,
        };
        let applied = governance::applied_projection(&original).unwrap().unwrap();
        let expected = original.without_module_changes().unwrap();
        assert_eq!(
            serde_json::to_vec(&applied).unwrap(),
            serde_json::to_vec(&expected).unwrap()
        );
        assert_eq!(trace(&applied), trace(&expected));
        assert_ne!(trace(&applied).0, trace(&original).0);
    }
    for content in [json!({}), json!({"module_changes":null}), json!([42])] {
        let manifest = crate::Manifest {
            version: 1,
            content,
        };
        assert!(governance::applied_projection(&manifest).unwrap().is_none());
    }
}

#[test]
fn activation_manifest_digest_reserves_and_releases_ordinary_memory() {
    let manifest = crate::Manifest::default();
    let required = serde_json::to_vec(&manifest).unwrap().len() as u64 + 64;
    for (available, bytes, cancel) in [
        (64, required, false),
        (63, required, false),
        (64, required - 1, false),
        (64, required, true),
    ] {
        const CAP: usize = 1 << 20;
        let memory = MemoryBudget::new(CAP, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || {
            cancel && memory.used() == CAP
        })
        .unwrap();
        let rival = memory
            .reserve_ordinary(CAP - memory.used() - available)
            .unwrap();
        let mut left = bytes;
        let result = ctx.contribute(|ctx| manifest_hash(&manifest, &mut left, ctx));
        assert_eq!(ctx.is_poisoned(), result.is_err());
        assert_eq!(memory.used(), CAP - available);
        if available < 64 {
            assert!(matches!(result, Err(StageError::Memory(_))));
            assert_eq!(left, bytes);
        } else if cancel {
            assert!(matches!(result, Err(StageError::Control(_))));
        } else if bytes < required {
            assert!(matches!(result, Err(Invalid("manifest hash budget"))));
        } else {
            assert_eq!(left, 0);
            assert_eq!(
                hex::encode(result.unwrap()),
                oasis7_world_state::util::hash_json(&manifest).unwrap()
            );
        }
        drop(rival);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn activation_preflights_both_original_maps_before_canonical_comparison() {
    fn indefinite(bytes: &mut Vec<u8>) {
        assert!((0xa0..=0xb7).contains(&bytes[0]));
        bytes[0] = 0xbf;
        bytes.push(0xff);
    }
    let mut f = fixture(true);
    f.with(|input| {
        let mut bytes = input.core_bytes.to_vec();
        indefinite(&mut bytes);
        // The typed decoder accepts this equivalent map. Reject the wire
        // shape even when the enclosing commitment is recomputed.
        serde_cbor::from_slice::<Core>(&bytes).unwrap();
        assert!(matches!(
            run(Evidence {
                core_bytes: &bytes,
                activation_id: domain_hash(b"oasis7/version-activation/v1", &bytes),
                ..input
            }),
            Err(Invalid("activation core shape"))
        ));
    });
    indefinite(&mut f.receipt);
    serde_cbor::from_slice::<GovernanceFinalityCertificate>(&f.receipt).unwrap();
    f.core.governance_receipt_ref = reference(&f.receipt);
    assert!(matches!(
        f.check(),
        Err(Invalid("governance certificate shape"))
    ));
}

#[test]
fn activation_certificate_holds_the_typed_reservation_until_drop() {
    use oasis7_proto::memory_budget::requested_btree_bytes;
    let f = fixture(true);
    let expected: GovernanceFinalityCertificate = serde_cbor::from_slice(&f.receipt).unwrap();
    let bytes = size_of::<GovernanceFinalityCertificate>()
        + expected.manifest_hash.len()
        + expected.validator_set_hash.len()
        + expected.stake_root.len()
        + requested_btree_bytes::<String, String>(expected.signatures.len()).unwrap()
        + expected
            .signatures
            .iter()
            .map(|(k, v)| k.len() + v.len())
            .sum::<usize>();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let base = memory.used();
    let cert = ctx.decode_governance_certificate(&f.receipt).unwrap();
    assert_eq!(*cert, expected);
    assert!(cert.uses_budget(&memory));
    assert_eq!(cert.reserved_bytes(), bytes);
    assert_eq!(memory.used(), base + bytes);
    drop(cert);
    assert_eq!(memory.used(), base);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn activation_certificate_latches_exhaustion_and_mid_decode_cancellation() {
    use oasis7_formal_protocol::incremental_value::ValueTreeError;
    use oasis7_world_state::control_page_cbor::ControlPageError;
    let f = fixture(false);
    const CAP: usize = 1 << 20;
    for cancel in [false, true] {
        let memory = MemoryBudget::new(CAP, 0).unwrap();
        let mut io = quota();
        let baseline = std::cell::Cell::new(CAP);
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || {
            cancel && memory.used() > baseline.get()
        })
        .unwrap();
        let rival = (!cancel).then(|| {
            memory
                .reserve_ordinary(CAP - memory.used() - size_of::<GovernanceFinalityCertificate>())
                .unwrap()
        });
        baseline.set(memory.used());
        let result = ctx.decode_governance_certificate(&f.receipt);
        if cancel {
            assert!(matches!(
                result,
                Err(ControlPageError::Value(ValueTreeError::Cancelled))
            ));
        } else {
            assert!(matches!(
                result,
                Err(ControlPageError::Value(ValueTreeError::Memory(_)))
            ));
        }
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline.get());
        drop(rival);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn activation_rejects_duplicate_signer_with_rebound_reference() {
    let mut f = fixture(true);
    let expected: GovernanceFinalityCertificate = serde_cbor::from_slice(&f.receipt).unwrap();
    let map = encode_canonical_cbor(&expected.signatures).unwrap();
    assert_eq!(map[0], 0xa1);
    let start = f.receipt.windows(map.len()).position(|s| s == map).unwrap();
    f.receipt[start] = 0xa2;
    f.receipt.splice(
        start + map.len()..start + map.len(),
        map[1..].iter().copied(),
    );
    assert_eq!(
        serde_cbor::from_slice::<GovernanceFinalityCertificate>(&f.receipt).unwrap(),
        expected
    );
    f.core.governance_receipt_ref = reference(&f.receipt);
    assert!(matches!(
        f.check(),
        Err(Invalid("governance certificate shape"))
    ));
}

#[test]
fn activation_certificate_refusal_preserves_the_live_core_charge() {
    use oasis7_formal_protocol::incremental_value::ValueTreeError;
    use oasis7_world_state::control_page_cbor::ControlPageError;
    const CAP: usize = 1 << 20;

    fixture(false).with(|input| {
        for cancel in [false, true] {
            let memory = MemoryBudget::new(CAP, 0).unwrap();
            let mut io = quota();
            let baseline = std::cell::Cell::new(CAP);
            let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || {
                cancel && memory.used() > baseline.get()
            })
            .unwrap();
            let initial = memory.used();
            let core = core::decode(input.core_bytes, LIMITS.core_bytes, &mut ctx).unwrap();
            let held = initial + core.reserved_bytes();
            assert_eq!(memory.used(), held);
            // Leave room for the certificate root but not its owned fields.
            let rival = (!cancel).then(|| {
                memory
                    .reserve_ordinary(CAP - held - size_of::<GovernanceFinalityCertificate>())
                    .unwrap()
            });
            baseline.set(memory.used());
            let mut limits = LIMITS;
            let result = ctx.contribute(|ctx| {
                governance::check(&core, &input, &fixture::READER, &mut limits, ctx)
            });
            let Err(StageError::Control(ControlPageError::Value(error))) = result else {
                panic!("expected a paid certificate refusal");
            };
            if cancel {
                assert!(matches!(error, ValueTreeError::Cancelled));
            } else {
                assert!(matches!(error, ValueTreeError::Memory(_)));
            }
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), baseline.get());
            drop(rival);
            assert_eq!(memory.used(), held);
            drop(ctx);
            assert_eq!(memory.used(), core.reserved_bytes());
            drop(core);
            assert_eq!(memory.used(), 0);
        }
    });
}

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
    use oasis7_wasm_abi::rule_plan::{
        EXECUTION_VERSION_RULE_PLAN_V1, MANIFEST_FIELD_RULE_PLAN_V1, RULE_PLAN_V1_EXECUTION_SPEC,
    };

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
fn inspect_governed_rejects_tampered_module_publication_or_gameplay_role() {
    use serde_json::json;

    // Gameplay role module changes require an unbounded slot scan and must be rejected.
    let mut gameplay_manifest = crate::Manifest::default();
    gameplay_manifest.content = json!({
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
    });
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

    // Dropping one published ModuleEvent from the journal tail fails closed.
    let mut missing_event = fixture::governed_atomic_module_change_fixture();
    let remove_at = missing_event.after.journal.events.len() - 3;
    missing_event.after.journal.events.remove(remove_at);
    assert!(missing_event.with(run_governed).is_err());
}
