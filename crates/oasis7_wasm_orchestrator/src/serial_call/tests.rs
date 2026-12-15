use super::*;
use crate::rule_plan::{RuleDescriptorRefV1, RuleInputRefV1};
use oasis7_wasm_abi::{CanonicalCborWorkV1, ModuleEmit, ModuleOutput, encode_canonical_cbor};

struct Scratch;

impl CanonicalCborAllocator for Scratch {
    type Charge = ();

    fn reserve(&self, bytes: usize) -> Result<(), CanonicalCborStreamError> {
        if bytes > 65_536 {
            return Err(CanonicalCborStreamError::ResourceLimited("test scratch"));
        }
        Ok(())
    }
}

struct Checks(usize);

impl CancellationPort for Checks {
    fn check(&mut self) -> Result<(), PortError> {
        self.0 = self.0.checked_sub(1).ok_or(PortError::Cancelled)?;
        Ok(())
    }
}

const BATCH: BatchRange = BatchRange { first: 7, rows: 2 };
const INPUTS: &[&[u64]] = &[&[23, 24], &[256, 17]];
const LIMITS: RuleBatchLimitsV1 = RuleBatchLimitsV1 {
    rows: 2,
    input_bytes: 4096,
    request_bytes: 8192,
    output_bytes: 1024,
    batches: 3,
};

fn node() -> RuleNodeV1 {
    RuleNodeV1 {
        node_id: "n".into(),
        system_id: "s".into(),
        instance_id: "i".into(),
        module_id: "m".into(),
        module_version: "1".into(),
        module_manifest_hash: [1; 32],
        wasm_hash: [2; 32],
        interface_version: "wasm-1".into(),
        metering_schedule_hash: [3; 32],
        schema: RuleDescriptorRefV1 {
            id: "schema".into(),
            version: "1".into(),
            hash: [4; 32],
        },
        inputs: vec![RuleInputRefV1::Source(1), RuleInputRefV1::Source(0)],
        batch_limits: LIMITS,
    }
}

fn site(node: &RuleNodeV1) -> SerialCallSite<'_> {
    SerialCallSite {
        binding: ExecutionBinding {
            execution: [5; 32],
            plan: [6; 32],
            candidate_read_point: [7; 32],
        },
        group_id: "g",
        node,
        time: 123,
        journal_height: 44,
        world_config_hash: [8; 32],
        wasm: vec![0, 23, 24, 255].into(),
        module_limits: &ModuleLimits {
            max_mem_bytes: 65536,
            max_gas: 1000,
            max_call_rate: 4,
            max_output_bytes: 1024,
            max_effects: 0,
            max_emits: 1,
        },
        effective: &LIMITS,
        outputs: &[(0, 100), (10, 20)],
        bounds: RuleWireBoundsV1 {
            max_bytes: 8192,
            max_items: 512,
        },
    }
}

fn prepare<'a>(
    site: &SerialCallSite<'a>,
    batch: BatchRange,
    inputs: &[&[u64]],
    checks: usize,
) -> Result<PreparedSerialCall<'a>, PortError> {
    let mut context = CanonicalCborStreamContextV1::new(
        &Scratch,
        CanonicalCborWorkV1 {
            visits_remaining: 1_000_000,
            bytes_remaining: 1_000_000,
            max_depth: 64,
            max_map_keys: 128,
            max_key_bytes: 1024,
        },
        || false,
    );
    site.prepare(batch, inputs, &mut context, &mut Checks(checks))
}

fn output(trace: &str, rows: &str) -> Vec<u8> {
    encode_canonical_cbor(&ModuleOutput {
        new_state: None,
        effects: vec![],
        emits: vec![ModuleEmit {
            kind: "runtime.rule_result.v1".into(),
            payload: format!("[1,\"{trace}\",{rows}]").parse().unwrap(),
        }],
        tick_lifecycle: None,
        output_bytes: 0,
    })
    .unwrap()
}

#[test]
fn request_matches_canonical_system_envelope_and_ordered_columns() {
    let node = node();
    let site = site(&node);
    let call = prepare(&site, BATCH, INPUTS, 4).unwrap();
    let request = call.request();
    let action = encode_rule_batch_input_v1(
        &RuleBatchInputV1 {
            group_id: "g".into(),
            node_id: "n".into(),
            first: 7,
            rows: vec![vec![23, 256], vec![24, 17]],
        },
        site.bounds,
    )
    .unwrap();
    let digest = rule_call_hash_v1([5; 32], [6; 32], 123, 44, &action, site.bounds).unwrap();
    let expected = ModuleCallInput {
        ctx: ModuleContext {
            v: "wasm-1".into(),
            module_id: "m".into(),
            trace_id: rule_hash_hex_v1(&digest),
            time: 123,
            origin: ModuleCallOrigin {
                kind: "system".into(),
                id: "s".into(),
            },
            caller: ModuleCallCaller::System {
                system_id: "s".into(),
            },
            limits: site.module_limits.clone(),
            stage: Some("rule_plan_v1".into()),
            world_config_hash: Some("08".repeat(32)),
            manifest_hash: Some("01".repeat(32)),
            journal_height: Some(44),
            module_version: Some("1".into()),
            module_kind: Some("pure".into()),
            module_role: Some("domain".into()),
        },
        event: None,
        action: Some(action),
        state: None,
    };
    assert_eq!(request.input, encode_canonical_cbor(&expected).unwrap());
    assert_eq!(request.module_id, expected.ctx.module_id);
    assert_eq!(request.trace_id, expected.ctx.trace_id);
    assert_eq!(request.limits, expected.ctx.limits);
    assert_eq!(request.wasm_hash, "02".repeat(32));
    assert_eq!(request.entrypoint, "call");
    assert!(Arc::ptr_eq(&request.wasm_bytes, &site.wasm));
    assert_eq!(
        call.request_bytes(),
        encode_canonical_cbor(request).unwrap().len() as u64
    );
    let raw = output(&request.trace_id, "[[7,[0,20]],[8,[100,10]]]");
    let rows = call.into_columns(&raw, &mut Checks(6)).unwrap();
    assert_eq!(rows.column(0), Some(&[0, 100][..]));
    assert_eq!(rows.column(1), Some(&[20, 10][..]));
}

// SDK wire::encode_output for [[7,[0,20]],[8,[value,10]]]. Unlike the
// host ABI serializer the SDK emits an explicit null tick_lifecycle.
fn sdk_output(trace: &str, value: u8) -> Vec<u8> {
    let mut raw = b"\xa5inew_state\xf6geffects\x80eemits\x81\xa2dkind".to_vec();
    raw.extend_from_slice(b"vruntime.rule_result.v1gpayload\x83\x01\x78\x40");
    raw.extend_from_slice(trace.as_bytes());
    raw.extend_from_slice(b"\x82\x82\x07\x82\x00\x14\x82\x08\x82");
    if value >= 24 {
        raw.push(0x18);
    }
    raw.push(value);
    raw.extend_from_slice(b"\x0antick_lifecycle\xf6loutput_bytes\x00");
    raw
}

#[test]
fn rejects_cross_position_bad_rows_limits_and_last_cancellation() {
    let node = node();
    let mut site = site(&node);
    let trace = prepare(&site, BATCH, INPUTS, 4).unwrap().request.trace_id;
    let raw = sdk_output(&trace, 100);
    assert_eq!(raw.len(), 175);
    for rows in [
        "[[8,[0,20]],[7,[100,10]]]",
        "[[7,[0,20]],[7,[100,10]]]",
        "[[7,[0,20]],[8,[101,10]]]",
        "[[7,[0,20]],[8,[100]]]",
        "[[7,[0,20]]]",
    ] {
        let call = prepare(&site, BATCH, INPUTS, 4).unwrap();
        assert!(
            call.into_columns(&output(&trace, rows), &mut Checks(6))
                .is_err()
        );
    }
    let decode = |site: &SerialCallSite<'_>, checks| {
        prepare(site, BATCH, INPUTS, 4)
            .unwrap()
            .into_columns(&raw, &mut Checks(checks))
    };
    assert_eq!(decode(&site, 5), Err(PortError::Cancelled));
    site.journal_height += 1;
    assert_eq!(decode(&site, 6), Err(PortError::InvalidData));
    site.journal_height -= 1;
    site.binding.plan[0] ^= 1;
    assert_eq!(decode(&site, 6), Err(PortError::InvalidData));
    site.binding.plan[0] ^= 1;
    site.binding.execution[0] ^= 1;
    assert_eq!(decode(&site, 6), Err(PortError::InvalidData));
    site.binding.execution[0] ^= 1;
    let shifted = BatchRange { first: 8, rows: 2 };
    let call = prepare(&site, shifted, INPUTS, 4).unwrap();
    assert_ne!(call.request().trace_id, trace);
    let stale = output(&trace, "[[8,[0,20]],[9,[100,10]]]");
    assert_eq!(
        call.into_columns(&stale, &mut Checks(6)),
        Err(PortError::InvalidData)
    );
    let tight = RuleBatchLimitsV1 {
        output_bytes: raw.len() as u64 - 1,
        ..LIMITS
    };
    site.effective = &tight;
    assert_eq!(decode(&site, 6), Err(PortError::Limit));
}

#[test]
fn refuses_invalid_shapes_and_enforces_effective_limits_before_handoff() {
    let node = node();
    let mut site = site(&node);
    let error =
        |batch, inputs: &[&[u64]], checks| prepare(&site, batch, inputs, checks).err().unwrap();
    assert_eq!(error(BATCH, INPUTS, 3), PortError::Cancelled);
    assert_eq!(error(BATCH, &INPUTS[..1], 4), PortError::InvalidData);
    assert_eq!(error(BATCH, &[&[3], &[2, 1]], 4), PortError::InvalidData);
    let overflow = BatchRange {
        first: u64::MAX,
        rows: 2,
    };
    assert_eq!(error(overflow, INPUTS, 4), PortError::Limit);
    let call = prepare(&site, BATCH, INPUTS, 4).unwrap();
    let exact = RuleBatchLimitsV1 {
        input_bytes: call.request().input.len() as u64,
        request_bytes: call.request_bytes(),
        ..LIMITS
    };
    site.effective = &exact;
    let bounded = prepare(&site, BATCH, INPUTS, 4).unwrap();
    assert_eq!(bounded.request().input, call.request().input);
    assert_eq!(bounded.request_bytes(), call.request_bytes());
    assert_eq!(bounded.request().input.capacity() as u64, exact.input_bytes);
    for tight in [
        RuleBatchLimitsV1 {
            input_bytes: exact.input_bytes - 1,
            ..exact.clone()
        },
        RuleBatchLimitsV1 {
            request_bytes: exact.request_bytes - 1,
            ..exact.clone()
        },
    ] {
        let limited = SerialCallSite {
            effective: &tight,
            wasm: site.wasm.clone(),
            ..site
        };
        assert_eq!(
            prepare(&limited, BATCH, INPUTS, 4).err(),
            Some(PortError::Limit)
        );
    }
    site.bounds.max_items = 5;
    assert_eq!(
        prepare(&site, BATCH, INPUTS, 4).err(),
        Some(PortError::Limit)
    );
}

#[test]
fn budgets_the_complete_sdk_output_before_preparing_the_request() {
    let node = node();
    let mut site = site(&node);
    for items in [14, 27, 28] {
        site.bounds.max_items = items;
        assert_eq!(
            prepare(&site, BATCH, INPUTS, 4).err(),
            Some(PortError::Limit)
        );
    }
    site.bounds.max_items = 29;
    let short = RuleBatchLimitsV1 {
        output_bytes: 173,
        ..LIMITS
    };
    site.effective = &short;
    assert_eq!(
        prepare(&site, BATCH, INPUTS, 4).err(),
        Some(PortError::Limit)
    );
    let exact = RuleBatchLimitsV1 {
        output_bytes: 174,
        ..LIMITS
    };
    site.effective = &exact;
    let call = prepare(&site, BATCH, INPUTS, 4).unwrap();
    let raw = sdk_output(&call.request().trace_id, 1);
    assert_eq!(raw.len(), 174);
    assert!(call.into_columns(&raw, &mut Checks(6)).is_ok());
}

#[test]
fn serial_input_writer_caps_fragmented_growth_before_handoff() {
    use std::io::Write;
    for limit in [0, 1, 7, 8, 9, 23, 63, 65, 513, 1025] {
        let mut writer = InputWriter {
            bytes: Vec::new(),
            limit,
        };
        assert_eq!(writer.write(&[]).unwrap(), 0);
        assert_eq!(writer.bytes.capacity(), 0);
        for i in 0..limit {
            writer.write_all(&[i as u8]).unwrap();
            assert!(writer.bytes.capacity() <= limit);
        }
        assert_eq!(writer.write(&[]).unwrap(), 0);
        assert_eq!(
            writer.write(&[1]).unwrap_err().kind(),
            io::ErrorKind::WriteZero
        );
        assert_eq!(writer.bytes.len(), limit);
        assert!(writer.bytes.iter().enumerate().all(|(i, b)| *b == i as u8));
    }
}

#[test]
fn serial_input_writer_checks_whole_chunks_and_allocates_on_demand() {
    use std::io::Write;
    let mut writer = InputWriter {
        bytes: Vec::new(),
        limit: usize::MAX,
    };
    writer.write_all(&[7; 13]).unwrap();
    assert!(writer.bytes.capacity() < 31);
    writer.limit = 31;
    let before = writer.bytes.capacity();
    assert_eq!(
        writer.write(&[8; 19]).unwrap_err().kind(),
        io::ErrorKind::WriteZero
    );
    assert_eq!(writer.bytes.capacity(), before);
    assert_eq!(writer.bytes, [7; 13]);
    writer.write_all(&[9; 18]).unwrap();
    assert_eq!(&writer.bytes[13..], &[9; 18]);
    assert_eq!(writer.bytes.capacity(), 31);
}
