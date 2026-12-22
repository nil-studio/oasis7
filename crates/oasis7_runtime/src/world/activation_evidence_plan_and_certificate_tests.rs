use super::*;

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
        assert_eq!(!ctx.is_poisoned(), result.is_ok());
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
