//! Checked canonical wire length arithmetic for the dark batch planner.
//! Fixed outer envelope sizes must be derived from authenticated ABI templates.
//! This module does not grant budget, authenticate descriptors, or invoke WASM.

use crate::{BatchRange, FrozenRows, PortError, canonical_head_len, rule_plan::RuleBatchLimitsV1};

fn add(a: u64, b: u64) -> Result<u64, PortError> {
    a.checked_add(b).ok_or(PortError::Limit)
}

fn mul(a: u64, b: u64) -> Result<u64, PortError> {
    a.checked_mul(b).ok_or(PortError::Limit)
}

fn text_len(text: &str) -> Result<u64, PortError> {
    if !(1..=256).contains(&text.len()) {
        return Err(PortError::InvalidData);
    }
    let len = text.len() as u64;
    add(canonical_head_len(len), len)
}

/// Vec<u8> is encoded as a definite CBOR array, not a byte string.
/// Unknown bytes can each require two bytes of CBOR encoding.
pub fn byte_array_upper_len(len: u64) -> Result<u64, PortError> {
    add(canonical_head_len(len), mul(len, 2)?)
}

/// A row column is either frozen source data or a verified upstream
/// descriptor's inclusive maximum. No actual upstream result is inspected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnWidth {
    Source(usize),
    UpstreamMax(u64),
}

pub fn row_wire_len(
    source: &FrozenRows,
    row: usize,
    columns: &[ColumnWidth],
) -> Result<u64, PortError> {
    if row >= source.row_count() {
        return Err(PortError::InvalidData);
    }
    let mut bytes = canonical_head_len(columns.len() as u64);
    for column in columns {
        let value = match *column {
            ColumnWidth::Source(index) => *source
                .column(index)
                .and_then(|values| values.get(row))
                .ok_or(PortError::InvalidData)?,
            ColumnWidth::UpstreamMax(max) => max,
        };
        bytes = add(bytes, canonical_head_len(value))?;
    }
    Ok(bytes)
}

/// Exact action length for already-computed row encodings (or their upper
/// bounds), including variable first-ordinal and outer rows array headers.
pub fn rule_action_len(
    group: &str,
    node: &str,
    first: u64,
    rows: u64,
    row_bytes: u64,
) -> Result<u64, PortError> {
    if rows == 0 {
        return Err(PortError::InvalidData);
    }
    add(first, rows - 1)?;
    let mut len = add(2, text_len(group)?)?; // array(5), version(1), group
    len = add(len, text_len(node)?)?;
    len = add(len, canonical_head_len(first))?;
    len = add(len, canonical_head_len(rows))?;
    add(len, row_bytes)
}

/// Measure authenticated zero-row ABI templates through the bounded
/// streaming encoder. The caller supplies its allocator, work/cancellation
/// context and authenticates the complete request artifact. These lengths
/// confer no execution authority.
pub fn measure_wire_envelope<A, C>(
    input: &oasis7_wasm_abi::ModuleCallInput,
    request: &oasis7_wasm_abi::ModuleCallRequest,
    output: &oasis7_wasm_abi::ModuleOutput,
    context: &mut oasis7_wasm_abi::CanonicalCborStreamContextV1<'_, A, C>,
) -> Result<WireEnvelopeFixed, PortError>
where
    A: oasis7_wasm_abi::CanonicalCborAllocator,
    C: FnMut() -> bool,
{
    use oasis7_wasm_abi::{CanonicalCborStreamError, stream_canonical_cbor_v1};

    fn map_error(error: CanonicalCborStreamError) -> PortError {
        match error {
            CanonicalCborStreamError::ResourceLimited(_) => PortError::Limit,
            CanonicalCborStreamError::Cancelled => PortError::Cancelled,
            _ => PortError::InvalidData,
        }
    }

    // Subtract precisely the one-byte header of each empty variable array.
    if input.ctx.stage.as_deref() != Some("rule_plan_v1")
        || input.ctx.trace_id.len() != 64
        || !input
            .ctx
            .trace_id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || input.ctx.module_id != request.module_id
        || input.ctx.trace_id != request.trace_id
        || input.ctx.limits != request.limits
        || input.event.is_some()
        || input.state.is_some()
        || !input.action.as_ref().is_some_and(Vec::is_empty)
        || !request.input.is_empty()
        || request.wasm_bytes.is_empty()
        || request.entrypoint != "call"
        || output.new_state.is_some()
        || !output.effects.is_empty()
        || output.tick_lifecycle.is_some()
        || output.output_bytes != u64::MAX
    {
        return Err(PortError::InvalidData);
    }
    let [emit] = output.emits.as_slice() else {
        return Err(PortError::InvalidData);
    };
    let payload = emit.payload.as_array().ok_or(PortError::InvalidData)?;
    if emit.kind != "runtime.rule_result.v1"
        || payload.len() != 3
        || payload[0].as_u64() != Some(1)
        || payload[1].as_str() != Some(request.trace_id.as_str())
        || !payload[2].as_array().is_some_and(Vec::is_empty)
    {
        return Err(PortError::InvalidData);
    }

    // Streaming avoids materializing a second copy of the full artifact.
    let mut sink = std::io::sink();
    let input_len = stream_canonical_cbor_v1(input, context, &mut sink)
        .map_err(map_error)?
        .encoded_bytes;
    let request_len = stream_canonical_cbor_v1(request, context, &mut sink)
        .map_err(map_error)?
        .encoded_bytes;
    let output_len = stream_canonical_cbor_v1(output, context, &mut sink)
        .map_err(map_error)?
        .encoded_bytes;
    // The host ABI omits an absent lifecycle. The guest SDK encodes its
    // key and null value. Both four- and five-entry maps have a one-byte head.
    let sdk_output_len = add(output_len, add(text_len("tick_lifecycle")?, 1)?)?;
    Ok(WireEnvelopeFixed {
        input: input_len.checked_sub(1).ok_or(PortError::InvalidData)?,
        request: request_len.checked_sub(1).ok_or(PortError::InvalidData)?,
        output: sdk_output_len
            .checked_sub(1)
            .ok_or(PortError::InvalidData)?,
    })
}

/// Fixed lengths exclude precisely the variable array (including its head).
/// Input excludes action, request excludes input (but includes the full
/// artifact), and output excludes the result rows array. Output's fixed part
/// must include the maximal output_bytes field and trace binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WireEnvelopeFixed {
    pub input: u64,
    pub request: u64,
    pub output: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WireLengths {
    pub input: u64,
    pub request: u64,
    pub output: u64,
}

/// output_rows_bytes includes each [ordinal, values] record, but not the
/// outer rows header. The action and input arrays are bounded independently.
pub fn wire_lengths(
    fixed: WireEnvelopeFixed,
    action: u64,
    rows: u64,
    output_rows_bytes: u64,
) -> Result<WireLengths, PortError> {
    let input = add(fixed.input, byte_array_upper_len(action)?)?;
    let request = add(fixed.request, byte_array_upper_len(input)?)?;
    let output = add(
        add(fixed.output, canonical_head_len(rows))?,
        output_rows_bytes,
    )?;
    Ok(WireLengths {
        input,
        request,
        output,
    })
}

pub struct WireNode<'a> {
    pub node_id: &'a str,
    pub input_columns: &'a [ColumnWidth],
    /// Includes the per-row values-array header and widest output columns.
    pub output_values_bytes: u64,
    pub fixed: WireEnvelopeFixed,
    pub limits: &'a RuleBatchLimitsV1,
}

/// Host-supplied logical budget for planning only. Source rows, descriptor
/// preparation and execution buffers have their own simultaneous charges.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WirePlanningLimits {
    pub batches: u64,
    pub work: u64,
    pub live_bytes: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct WireBatchPlan {
    pub ranges: Vec<BatchRange>,
    pub work: u64,
    pub peak_logical_bytes: u64,
}

// Two U64s per range or node scratch entry, independent of host usize width.
// These are logical charges; allocator capacity and RSS need separate limits.
const PLANNING_ENTRY_BYTES: u64 = 16;

fn charge_work(used: &mut u64, units: u64, limit: u64) -> Result<(), PortError> {
    let next = add(*used, units)?;
    if next > limit {
        return Err(PortError::Limit);
    }
    *used = next;
    Ok(())
}

/// Greedily select the longest common prefix under all supplied wire bounds.
/// Count metadata and attempted row/column checks, including a rejected
/// extension. Admit scratch and range storage before allocation. Cancellation
/// and any rejected bound return no partial range list. The caller must
/// account for these charges with the rest of the candidate's live state.
pub fn plan_wire_batches(
    source: &FrozenRows,
    group_id: &str,
    nodes: &[WireNode<'_>],
    budget: WirePlanningLimits,
    cancellation: &mut dyn crate::CancellationPort,
) -> Result<WireBatchPlan, PortError> {
    cancellation.check()?;
    text_len(group_id)?;
    if nodes.is_empty() || budget.batches == 0 {
        return Err(PortError::InvalidData);
    }
    let mut work = 0;
    let mut row_cap = u64::MAX;
    let mut batch_cap = budget.batches;
    for node in nodes {
        cancellation.check()?;
        charge_work(
            &mut work,
            add(1, node.input_columns.len() as u64)?,
            budget.work,
        )?;
        text_len(node.node_id)?;
        let limits = node.limits;
        if limits.rows == 0
            || limits.batches == 0
            || limits.input_bytes == 0
            || limits.request_bytes == 0
            || limits.output_bytes == 0
            || node.output_values_bytes == 0
            || node.input_columns.iter().any(|column| {
                matches!(column, ColumnWidth::Source(index) if source.column(*index).is_none())
            })
        {
            return Err(PortError::InvalidData);
        }
        row_cap = row_cap.min(limits.rows);
        batch_cap = batch_cap.min(limits.batches);
    }
    let total = source.row_count() as u64;
    if total == 0 {
        cancellation.check()?;
        return Ok(WireBatchPlan {
            ranges: Vec::new(),
            work,
            peak_logical_bytes: 0,
        });
    }

    let scratch_bytes = mul(nodes.len() as u64, PLANNING_ENTRY_BYTES)?;
    if scratch_bytes > budget.live_bytes {
        return Err(PortError::Limit);
    }
    let mut peak_logical_bytes = scratch_bytes;
    let mut batches = Vec::new();
    let mut sums = Vec::new();
    sums.try_reserve_exact(nodes.len())
        .map_err(|_| PortError::Limit)?;
    sums.resize(nodes.len(), (0_u64, 0_u64));
    let mut first = 0;
    while first < total {
        cancellation.check()?;
        if batches.len() as u64 >= batch_cap {
            return Err(PortError::Limit);
        }
        sums.fill((0, 0));
        let mut accepted = 0;
        let width = row_cap.min(total - first);
        for offset in 0..width {
            cancellation.check()?;
            let ordinal = add(first, offset)?;
            let count = add(offset, 1)?;
            let mut fits = true;
            for (node, (input_sum, output_sum)) in nodes.iter().zip(sums.iter_mut()) {
                charge_work(
                    &mut work,
                    add(1, node.input_columns.len() as u64)?,
                    budget.work,
                )?;
                let row = usize::try_from(ordinal).map_err(|_| PortError::Limit)?;
                *input_sum = add(*input_sum, row_wire_len(source, row, node.input_columns)?)?;
                let record = add(
                    add(1, canonical_head_len(ordinal))?,
                    node.output_values_bytes,
                )?;
                *output_sum = add(*output_sum, record)?;
                let action = rule_action_len(group_id, node.node_id, first, count, *input_sum)?;
                let lengths = wire_lengths(node.fixed, action, count, *output_sum)?;
                fits &= lengths.input <= node.limits.input_bytes
                    && lengths.request <= node.limits.request_bytes
                    && lengths.output <= node.limits.output_bytes;
            }
            if !fits {
                break;
            }
            accepted = count;
        }
        if accepted == 0 {
            return Err(PortError::Limit);
        }
        let next_count = add(batches.len() as u64, 1)?;
        let live = add(scratch_bytes, mul(next_count, PLANNING_ENTRY_BYTES)?)?;
        if live > budget.live_bytes {
            return Err(PortError::Limit);
        }
        peak_logical_bytes = peak_logical_bytes.max(live);
        batches.try_reserve_exact(1).map_err(|_| PortError::Limit)?;
        batches.push(BatchRange {
            first,
            rows: accepted,
        });
        first = add(first, accepted)?;
    }
    cancellation.check()?;
    Ok(WireBatchPlan {
        ranges: batches,
        work,
        peak_logical_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rule_plan::{RuleBatchInputV1, RuleWireBoundsV1, encode_rule_batch_input_v1};

    #[test]
    fn envelope_templates_match_canonical_encoding_and_reject_mismatch() {
        use oasis7_wasm_abi::{
            CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
            CanonicalCborWorkV1, ModuleCallCaller, ModuleCallInput, ModuleCallOrigin,
            ModuleCallRequest, ModuleContext, ModuleEmit, ModuleLimits, ModuleOutput,
            encode_canonical_cbor,
        };

        struct TestAllocator;
        impl CanonicalCborAllocator for TestAllocator {
            type Charge = ();
            fn reserve(&self, bytes: usize) -> Result<(), CanonicalCborStreamError> {
                if bytes > 65_536 {
                    return Err(CanonicalCborStreamError::ResourceLimited("test scratch"));
                }
                Ok(())
            }
        }

        let trace = "a".repeat(64);
        let limits = ModuleLimits::default();
        let input = ModuleCallInput {
            ctx: ModuleContext {
                v: "wasm-1".into(),
                module_id: "m".into(),
                trace_id: trace.clone(),
                time: 24,
                origin: ModuleCallOrigin {
                    kind: "system".into(),
                    id: "s".into(),
                },
                caller: ModuleCallCaller::System {
                    system_id: "s".into(),
                },
                limits: limits.clone(),
                stage: Some("rule_plan_v1".into()),
                world_config_hash: None,
                manifest_hash: None,
                journal_height: None,
                module_version: None,
                module_kind: None,
                module_role: None,
            },
            event: None,
            action: Some(vec![]),
            state: None,
        };
        let mut request = ModuleCallRequest {
            module_id: "m".into(),
            wasm_hash: "fixture".into(),
            trace_id: trace.clone(),
            entrypoint: "call".into(),
            input: vec![],
            limits,
            wasm_bytes: vec![0, 23, 24, 255].into(),
        };
        let output = ModuleOutput {
            new_state: None,
            effects: vec![],
            emits: vec![ModuleEmit {
                kind: "runtime.rule_result.v1".into(),
                payload: format!("[1,\"{trace}\",[]]").parse().unwrap(),
            }],
            tick_lifecycle: None,
            output_bytes: u64::MAX,
        };
        let allocator = TestAllocator;
        let mut ctx = CanonicalCborStreamContextV1::new(
            &allocator,
            CanonicalCborWorkV1 {
                visits_remaining: 1_000_000,
                bytes_remaining: 1_000_000,
                max_depth: 64,
                max_map_keys: 128,
                max_key_bytes: 1024,
            },
            || false,
        );
        let fixed = measure_wire_envelope(&input, &request, &output, &mut ctx).unwrap();
        assert_eq!(
            fixed.input + 1,
            encode_canonical_cbor(&input).unwrap().len() as u64
        );
        assert_eq!(
            fixed.request + 1,
            encode_canonical_cbor(&request).unwrap().len() as u64
        );
        // Five SDK keys, 64-byte trace, maximal output_bytes, excluding the rows head.
        assert_eq!(fixed.output, 171);
        request.trace_id = "b".repeat(64);
        assert_eq!(
            measure_wire_envelope(&input, &request, &output, &mut ctx),
            Err(PortError::InvalidData),
        );
    }

    #[test]
    fn action_length_matches_real_abi_at_header_boundaries() {
        let bounds = RuleWireBoundsV1 {
            max_bytes: 65536,
            max_items: 65536,
        };
        for count in [1, 23, 24, 255, 256] {
            let rows = vec![vec![23, 24, 255, 256, u64::MAX]; count];
            let row_size = 1 + 1 + 2 + 2 + 3 + 9;
            let value = RuleBatchInputV1 {
                group_id: "g".repeat(24),
                node_id: "n".into(),
                first: 255,
                rows,
            };
            let expected = encode_rule_batch_input_v1(&value, bounds).unwrap().len() as u64;
            assert_eq!(
                rule_action_len(
                    &value.group_id,
                    &value.node_id,
                    255,
                    count as u64,
                    count as u64 * row_size
                )
                .unwrap(),
                expected
            );
        }
    }

    #[test]
    fn nested_unknown_arrays_are_bounded_at_each_layer() {
        let fixed = WireEnvelopeFixed {
            input: 10,
            request: 20,
            output: 30,
        };
        let lengths = wire_lengths(fixed, 24, 24, 100).unwrap();
        assert_eq!(lengths.input, 60);
        assert_eq!(lengths.request, 142);
        assert_eq!(lengths.output, 132);
        assert_eq!(byte_array_upper_len(u64::MAX), Err(PortError::Limit));
    }

    struct CheckCancel {
        checks_left: usize,
    }

    impl crate::CancellationPort for CheckCancel {
        fn check(&mut self) -> Result<(), PortError> {
            self.checks_left = self
                .checks_left
                .checked_sub(1)
                .ok_or(PortError::Cancelled)?;
            Ok(())
        }
    }

    #[test]
    fn actual_source_and_unknown_upper_values_determine_common_prefix() {
        let source = FrozenRows::try_new(4, vec![vec![23, 24, 255, 256]], 4, 1).unwrap();
        let columns = [ColumnWidth::Source(0), ColumnWidth::UpstreamMax(256)];
        assert_eq!(row_wire_len(&source, 0, &columns), Ok(5));
        assert_eq!(row_wire_len(&source, 3, &columns), Ok(7));
        let limits = RuleBatchLimitsV1 {
            rows: 4,
            input_bytes: 52,
            request_bytes: 200,
            output_bytes: 200,
            batches: 4,
        };
        let nodes = [WireNode {
            node_id: "n",
            input_columns: &columns,
            output_values_bytes: 4,
            fixed: WireEnvelopeFixed {
                input: 0,
                request: 0,
                output: 0,
            },
            limits: &limits,
        }];
        // Metadata (3) plus five attempts (15), including the rejected
        // fourth row of the first batch; scratch + two ranges = 48 bytes.
        let budget = WirePlanningLimits {
            batches: 4,
            work: 18,
            live_bytes: 48,
        };
        let mut cancel = CheckCancel { checks_left: 100 };
        let plan = plan_wire_batches(&source, "g", &nodes, budget, &mut cancel).unwrap();
        assert_eq!(
            plan.ranges,
            vec![
                BatchRange { first: 0, rows: 3 },
                BatchRange { first: 3, rows: 1 },
            ]
        );
        assert_eq!(plan.work, 18);
        assert_eq!(plan.peak_logical_bytes, 48);
        for insufficient in [
            WirePlanningLimits { work: 17, ..budget },
            WirePlanningLimits {
                live_bytes: 47,
                ..budget
            },
            WirePlanningLimits {
                batches: 1,
                ..budget
            },
        ] {
            let mut cancel = CheckCancel { checks_left: 100 };
            assert_eq!(
                plan_wire_batches(&source, "g", &nodes, insufficient, &mut cancel),
                Err(PortError::Limit)
            );
        }
        let mut cancel = CheckCancel { checks_left: 9 };
        assert_eq!(
            plan_wire_batches(&source, "g", &nodes, budget, &mut cancel),
            Err(PortError::Cancelled)
        );
    }
}
