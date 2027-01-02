use super::*;

const BOUNDS: RuleWireBoundsV1 = RuleWireBoundsV1 {
    max_bytes: 4096,
    max_items: 4096,
};

fn assert_bounds_rejected<T: PartialEq + fmt::Debug>(
    exact: RuleWireBoundsV1,
    run: impl Fn(RuleWireBoundsV1) -> Result<T>,
) {
    for short in [
        RuleWireBoundsV1 {
            max_bytes: exact.max_bytes - 1,
            ..exact
        },
        RuleWireBoundsV1 {
            max_items: exact.max_items - 1,
            ..exact
        },
    ] {
        assert_eq!(run(short), Err(RuleWireErrorV1::Bounds));
    }
}

#[test]
fn batch_fixed_vector_and_strict_bounds() {
    let bytes = [
        0x85, 1, 0x61, b'g', 0x61, b'n', 0, 0x82, 0x81, 23, 0x81, 0x18, 24,
    ];
    let input = decode_rule_batch_input_v1(&bytes, BOUNDS).unwrap();
    assert_eq!(input.rows, vec![vec![23], vec![24]]);
    assert_eq!(input.first, 0);
    assert_eq!(encode_rule_batch_input_v1(&input, BOUNDS).unwrap(), bytes);
    for end in 0..bytes.len() {
        assert!(decode_rule_batch_input_v1(&bytes[..end], BOUNDS).is_err());
    }
    assert_bounds_rejected(
        RuleWireBoundsV1 {
            max_bytes: bytes.len(),
            max_items: 3,
        },
        |bounds| decode_rule_batch_input_v1(&bytes, bounds),
    );
    let mut overlong = bytes.to_vec();
    overlong.splice(9..10, [0x18, 23]);
    assert_eq!(
        decode_rule_batch_input_v1(&overlong, BOUNDS),
        Err(RuleWireErrorV1::NonCanonical)
    );
    let mut negative = bytes;
    negative[9] = 0x20;
    assert!(decode_rule_batch_input_v1(&negative, BOUNDS).is_err());
    let mut trailing = bytes.to_vec();
    trailing.push(0);
    assert_eq!(
        decode_rule_batch_input_v1(&trailing, BOUNDS),
        Err(RuleWireErrorV1::Trailing)
    );
}

fn fixture_descriptor(id: &str) -> RuleDescriptorRefV1 {
    RuleDescriptorRefV1 {
        id: id.into(),
        version: "1".into(),
        hash: [0; 32],
    }
}

fn fixture_plan() -> RulePlanV1 {
    RulePlanV1 {
        limits: RulePlanLimitsV1 {
            groups: 1,
            nodes: 1,
            edges: 2,
            chain: 1,
            fanout: 1,
            rows: 1,
            calls: 1,
            input_bytes: 512,
            request_bytes: 512,
            output_bytes: 512,
            fuel: 1000,
            work: 1000,
            live_bytes: 1024,
            original_events: 1,
        },
        groups: vec![RuleGroupV1 {
            group_id: "g".into(),
            source: fixture_descriptor("s"),
            max_rows: 1,
            nodes: vec![RuleNodeV1 {
                node_id: "n".into(),
                system_id: "sys".into(),
                instance_id: "i".into(),
                module_id: "m".into(),
                module_version: "1".into(),
                module_manifest_hash: [1; 32],
                wasm_hash: [2; 32],
                interface_version: "wasm-1".into(),
                metering_schedule_hash: [3; 32],
                schema: fixture_descriptor("c"),
                inputs: vec![RuleInputRefV1::Source(0)],
                batch_limits: RuleBatchLimitsV1 {
                    rows: 1,
                    input_bytes: 512,
                    request_bytes: 512,
                    output_bytes: 512,
                    batches: 1,
                },
            }],
            sinks: vec![RuleSinkV1 {
                adapter: fixture_descriptor("a"),
                inputs: vec![RuleInputRefV1::EarlierNode { node: 0, column: 0 }],
            }],
        }],
    }
}

#[test]
fn plan_admission_stops_at_each_typed_request() {
    let plan = fixture_plan();
    let bytes = encode_rule_plan_v1(&plan, BOUNDS).unwrap();
    let mut requests = Vec::new();
    let actual = decode_rule_plan_with_admission_v1(&bytes, BOUNDS, |n| {
        requests.push(n);
        true
    })
    .unwrap();
    assert_eq!(actual, plan);
    assert_eq!(requests[0], "pre_fifo".len());
    assert_eq!(requests[1], size_of::<RuleGroupV1>());
    assert!(requests.contains(&size_of::<RuleNodeV1>()));
    assert!(requests.contains(&size_of::<RuleSinkV1>()));
    assert!(requests.contains(&size_of::<RuleInputRefV1>()));
    for stop in 1..=requests.len() {
        let mut seen = 0;
        let result = decode_rule_plan_with_admission_v1(&bytes, BOUNDS, |n| {
            assert_eq!(n, requests[seen]);
            seen += 1;
            seen < stop
        });
        assert_eq!(result, Err(RuleWireErrorV1::Bounds));
        assert_eq!(seen, stop);
    }
    for end in 0..=bytes.len() {
        let prefix = &bytes[..end];
        assert_eq!(
            decode_rule_plan_v1(prefix, BOUNDS),
            decode_rule_plan_with_admission_v1(prefix, BOUNDS, |_| true)
        );
    }
}

#[test]
fn plan_admission_polls_inside_lists_without_owned_children() {
    let mut plan = fixture_plan();
    let bounds = RuleWireBoundsV1 {
        max_items: 4096,
        max_bytes: 16384,
    };
    for (count, polls) in [(64, 0), (65, 1), (129, 2)] {
        plan.groups[0].nodes[0].inputs = vec![RuleInputRefV1::Source(1); count];
        let wire = encode_rule_plan_v1(&plan, bounds).unwrap();
        let mut seen = 0;
        assert_eq!(
            decode_rule_plan_with_admission_v1(&wire, bounds, |bytes| {
                seen += usize::from(bytes == 0);
                true
            })
            .unwrap(),
            plan
        );
        assert_eq!(seen, polls);
        if polls != 0 {
            assert_eq!(
                decode_rule_plan_with_admission_v1(&wire, bounds, |bytes| bytes != 0),
                Err(RuleWireErrorV1::Bounds)
            );
        }
    }
}

#[test]
fn plan_admission_checks_group_storage_before_invalid_elements() {
    let mut bytes = encode_rule_plan_v1(&fixture_plan(), BOUNDS).unwrap();
    let mut reader = Reader::new(&bytes, BOUNDS).unwrap();
    reader.array(4).unwrap();
    reader.uint().unwrap();
    reader.id().unwrap();
    limits(&mut reader).unwrap();
    let prefix = bytes.len() - reader.rest.len();
    bytes.truncate(prefix);
    bytes.extend([0x99, 0x03, 0xc0]);
    bytes.resize(bytes.len() + 960, 0);
    let bounds = RuleWireBoundsV1 {
        max_items: 1024,
        max_bytes: 4096,
    };
    assert_eq!(
        decode_rule_plan_v1(&bytes, bounds),
        Err(RuleWireErrorV1::Shape)
    );
    let mut requests = Vec::new();
    assert_eq!(
        decode_rule_plan_with_admission_v1(&bytes, bounds, |n| {
            requests.push(n);
            n <= 8
        }),
        Err(RuleWireErrorV1::Bounds)
    );
    assert_eq!(requests, [8, 960 * size_of::<RuleGroupV1>()]);
}

#[test]
fn canonical_plan_comparison_requires_the_exact_body() {
    let plan = fixture_plan();
    let mut bytes = encode_rule_plan_v1(&plan, BOUNDS).unwrap();
    let exact = RuleWireBoundsV1 {
        max_bytes: bytes.len(),
        max_items: 62,
    };
    let matches = |body: &[u8]| rule_plan_encoding_matches_v1(&plan, body, exact);
    assert_eq!(matches(&bytes), Ok(true));
    for index in 0..bytes.len() {
        assert_eq!(matches(&bytes[..index]), Ok(false));
        bytes[index] ^= 1;
        assert_eq!(matches(&bytes), Ok(false));
        bytes[index] ^= 1;
    }
    bytes.push(0);
    assert_eq!(matches(&bytes), Ok(false));
}

#[test]
fn canonical_plan_comparison_preserves_errors_after_mismatch() {
    let mut plan = fixture_plan();
    let body = encode_rule_plan_v1(&plan, BOUNDS).unwrap();
    let exact = RuleWireBoundsV1 {
        max_bytes: body.len(),
        max_items: 62,
    };
    for expected in [&body[..], &[]] {
        assert_bounds_rejected(exact, |short| {
            rule_plan_encoding_matches_v1(&plan, expected, short)
        });
    }
    plan.groups[0].sinks[0].adapter.id.clear();
    assert_eq!(
        rule_plan_encoding_matches_v1(&plan, &[], BOUNDS),
        Err(RuleWireErrorV1::Shape)
    );
}

#[test]
fn plan_roundtrip_and_hash_vectors() {
    let plan = fixture_plan();
    let bytes = encode_rule_plan_v1(&plan, BOUNDS).unwrap();
    assert_eq!(decode_rule_plan_v1(&bytes, BOUNDS).unwrap(), plan);
    assert_eq!(&bytes[..11], b"\x84\x01\x68pre_fifo");
    for end in 0..bytes.len() {
        assert!(decode_rule_plan_v1(&bytes[..end], BOUNDS).is_err());
    }
    let mut invalid = plan.clone();
    invalid.limits.groups = 0;
    assert_eq!(
        encode_rule_plan_v1(&invalid, BOUNDS),
        Err(RuleWireErrorV1::Shape)
    );
    let execution = rule_execution_hash_v1(
        &RuleExecutionBindingV1 {
            world_id: "w",
            branch_id: "b",
            authority_profile: "p",
            position: [1, 2],
            parent_root: [0; 32],
            ordered_input_hash: [1; 32],
        },
        BOUNDS,
    )
    .unwrap();
    assert_eq!(
        rule_hash_hex_v1(&execution),
        "4f55e1c5aef1520915e82f145c88787d1b3e8e3d758990ec843a7bbe3c4ce3ed"
    );
    let call = rule_call_hash_v1([0; 32], [1; 32], 3, 4, &[0x80], BOUNDS).unwrap();
    assert_eq!(
        rule_hash_hex_v1(&call),
        "917ccf5f0ebf5883966839be116cf18447a5650f6997dd09b3f7956c7c54cb21"
    );
    assert_eq!(bytes.len(), 306);
    let digest = rule_plan_hash_v1("v", [4; 32], [5; 32], &plan, BOUNDS).unwrap();
    assert_eq!(
        rule_hash_hex_v1(&digest),
        "130f1c0a67ee1d926d4baf2cf3db81104152fb4601ad6accc8744ac7e7ecb88c"
    );
    assert_ne!(
        digest,
        rule_plan_hash_v1("v", [4; 32], [6; 32], &plan, BOUNDS).unwrap()
    );
}

fn check_binding_hash(
    domain: &[u8],
    preimage: &[u8],
    items: usize,
    hash: impl Fn(RuleWireBoundsV1) -> Result<RuleHashV1>,
) {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(domain);
    digest.update(preimage);
    let expected: RuleHashV1 = digest.finalize().into();
    let exact = RuleWireBoundsV1 {
        max_bytes: preimage.len(),
        max_items: items,
    };
    assert_eq!(hash(exact), Ok(expected));
    assert_bounds_rejected(exact, &hash);
}

#[test]
fn execution_hash_preserves_position_and_bounded_identifiers() {
    let mut binding = RuleExecutionBindingV1 {
        world_id: "w",
        branch_id: "br",
        authority_profile: "profile",
        position: [23, 256],
        parent_root: [0x42; 32],
        ordered_input_hash: [0x24; 32],
    };
    let mut body = b"\x86\x61w\x62br\x67profile\x82\x17\x19\x01\x00".to_vec();
    body.extend_from_slice(&[0x58, 32]);
    body.extend_from_slice(&binding.parent_root);
    body.extend_from_slice(&[0x58, 32]);
    body.extend_from_slice(&binding.ordered_input_hash);
    // Six fields including a two-element position, plus the outer array.
    check_binding_hash(b"oasis7/rule-execution/v1\0", &body, 9, |bounds| {
        rule_execution_hash_v1(&binding, bounds)
    });
    for invalid in ["", &"p".repeat(257)] {
        binding.authority_profile = invalid;
        assert_eq!(
            rule_execution_hash_v1(&binding, BOUNDS),
            Err(RuleWireErrorV1::Shape)
        );
    }
}

#[test]
fn call_hash_preserves_action_byte_string_boundaries() {
    for (len, header) in [
        (0, &[0x40][..]),
        (23, &[0x57]),
        (24, &[0x58, 24]),
        (255, &[0x58, 255]),
        (256, &[0x59, 1, 0]),
        (65536, &[0x5a, 0, 1, 0, 0]),
    ] {
        let action = vec![0xa5; len];
        let mut body = vec![0x85, 0x58, 32];
        body.extend_from_slice(&[1; 32]);
        body.extend_from_slice(&[0x58, 32]);
        body.extend_from_slice(&[2; 32]);
        body.extend_from_slice(&[0x18, 24, 0x1b]);
        body.extend_from_slice(&u64::MAX.to_be_bytes());
        body.extend_from_slice(header);
        body.extend_from_slice(&action);
        check_binding_hash(b"oasis7/rule-call/v1\0", &body, 6, |bounds| {
            rule_call_hash_v1([1; 32], [2; 32], 24, u64::MAX, &action, bounds)
        });
    }
}

#[test]
fn plan_hash_covers_the_complete_bounded_preimage() {
    let plan = fixture_plan();
    let body = encode_rule_plan_v1(&plan, BOUNDS).unwrap();
    // The fixture consumes 62 items. The outer array, version and two
    // digests add four more, independent of the version's CBOR width.
    for (len, header) in [
        (1, &[0x61][..]),
        (23, &[0x77]),
        (24, &[0x78, 24]),
        (255, &[0x78, 255]),
        (256, &[0x79, 1, 0]),
    ] {
        let version = "v".repeat(len);
        let mut preimage = vec![0x84];
        preimage.extend_from_slice(header);
        preimage.extend_from_slice(version.as_bytes());
        for digest in [[4; 32], [5; 32]] {
            preimage.extend_from_slice(&[0x58, 32]);
            preimage.extend_from_slice(&digest);
        }
        preimage.extend_from_slice(&body);
        check_binding_hash(b"oasis7/rule-plan/v1\0", &preimage, 66, |bounds| {
            rule_plan_hash_v1(&version, [4; 32], [5; 32], &plan, bounds)
        });
    }
}

#[test]
fn plan_hash_rejects_invalid_version_and_late_encoding_errors() {
    let mut plan = fixture_plan();
    for version in ["", &"v".repeat(257)] {
        assert_eq!(
            rule_plan_hash_v1(version, [4; 32], [5; 32], &plan, BOUNDS),
            Err(RuleWireErrorV1::Shape)
        );
    }
    plan.groups[0].sinks[0].adapter.id.clear();
    assert_eq!(
        rule_plan_hash_v1("v", [4; 32], [5; 32], &plan, BOUNDS),
        Err(RuleWireErrorV1::Shape)
    );
}

#[test]
fn raw_result_checks_trace_row_types_and_actual_bytes() {
    use crate::{ModuleCallRequest, ModuleEmit, ModuleLimits, ModuleOutput};
    let request = ModuleCallRequest {
        module_id: "m".into(),
        wasm_hash: "hash".into(),
        trace_id: "a".repeat(64),
        entrypoint: "call".into(),
        input: Vec::new(),
        wasm_bytes: Default::default(),
        limits: ModuleLimits {
            max_output_bytes: 4096,
            max_emits: 1,
            ..Default::default()
        },
    };
    let expected = RuleResultExpectationV1 {
        first: 7,
        rows: 2,
        columns: &[(0, 100)],
    };
    let encode = |payload| {
        crate::encode_canonical_cbor(&ModuleOutput {
            new_state: None,
            effects: vec![],
            emits: vec![ModuleEmit {
                kind: "runtime.rule_result.v1".into(),
                payload,
            }],
            tick_lifecycle: None,
            output_bytes: 0,
        })
        .unwrap()
    };
    let good = encode(serde_json::json!([
        1,
        request.trace_id,
        [[7, [23]], [8, [24]]]
    ]));
    let result = decode_rule_result_v1(&good, &request, expected, BOUNDS).unwrap();
    assert_eq!(result.rows, vec![vec![23], vec![24]]);
    assert_eq!(result.actual_output_bytes, good.len() as u64);
    for bad in [
        serde_json::json!([1, "b".repeat(64), [[7, [23]], [8, [24]]]]),
        serde_json::json!([1, request.trace_id, [[7, [23]], [7, [24]]]]),
        serde_json::json!([1, request.trace_id, [[7, [23]]]]),
        serde_json::json!([1, request.trace_id, [[7, [-1]], [8, [24]]]]),
        serde_json::json!([1, request.trace_id, [[7, [23.5]], [8, [24]]]]),
        serde_json::json!([1, request.trace_id, [[7, [101]], [8, [24]]]]),
    ] {
        assert!(decode_rule_result_v1(&encode(bad), &request, expected, BOUNDS).is_err());
    }
    let mut short = request.clone();
    short.limits.max_output_bytes = good.len() as u64 - 1;
    assert_eq!(
        decode_rule_result_v1(&good, &short, expected, BOUNDS),
        Err(RuleWireErrorV1::Bounds)
    );
}
