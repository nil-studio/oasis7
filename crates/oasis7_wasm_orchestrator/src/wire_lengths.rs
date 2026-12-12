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
    Ok(WireLengths { input, request, output })
}

pub struct WireNode<'a> {
    pub node_id: &'a str,
    pub input_columns: &'a [ColumnWidth],
    /// Includes the per-row values-array header and widest output columns.
    pub output_values_bytes: u64,
    pub fixed: WireEnvelopeFixed,
    pub limits: &'a RuleBatchLimitsV1,
}

/// Greedily select the longest common prefix under all supplied wire bounds.
/// Work is counted for each attempted node/row; the caller must additionally
/// account for source/descriptor preparation and all concurrently live memory.
/// Incomplete or rejected planning returns no partial range list.
pub fn plan_wire_batches(
    source: &FrozenRows,
    group_id: &str,
    nodes: &[WireNode<'_>],
    max_batches: u64,
    max_row_checks: u64,
) -> Result<Vec<BatchRange>, PortError> {
    text_len(group_id)?;
    if nodes.is_empty() || max_batches == 0 {
        return Err(PortError::InvalidData);
    }
    let mut row_cap = u64::MAX;
    let mut batch_cap = max_batches;
    for node in nodes {
        text_len(node.node_id)?;
        let limits = node.limits;
        if limits.rows == 0
            || limits.batches == 0
            || limits.input_bytes == 0
            || limits.request_bytes == 0
            || limits.output_bytes == 0
        {
            return Err(PortError::InvalidData);
        }
        row_cap = row_cap.min(limits.rows);
        batch_cap = batch_cap.min(limits.batches);
    }
    let total = source.row_count() as u64;
    let mut batches = Vec::new();
    if total == 0 {
        return Ok(batches);
    }
    let mut sums = Vec::new();
    sums.try_reserve_exact(nodes.len()).map_err(|_| PortError::Limit)?;
    sums.resize(nodes.len(), (0_u64, 0_u64));
    let mut first = 0;
    let mut checks = 0_u64;
    while first < total {
        if batches.len() as u64 >= batch_cap {
            return Err(PortError::Limit);
        }
        sums.fill((0, 0));
        let mut accepted = 0;
        let width = row_cap.min(total - first);
        for offset in 0..width {
            let ordinal = add(first, offset)?;
            let count = add(offset, 1)?;
            let mut fits = true;
            for (node, (input_sum, output_sum)) in nodes.iter().zip(sums.iter_mut()) {
                checks = add(checks, 1)?;
                if checks > max_row_checks {
                    return Err(PortError::Limit);
                }
                let row = usize::try_from(ordinal).map_err(|_| PortError::Limit)?;
                *input_sum = add(*input_sum, row_wire_len(source, row, node.input_columns)?)?;
                let record = add(add(1, canonical_head_len(ordinal))?, node.output_values_bytes)?;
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
        batches.try_reserve(1).map_err(|_| PortError::Limit)?;
        batches.push(BatchRange { first, rows: accepted });
        first = add(first, accepted)?;
    }
    Ok(batches)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rule_plan::{RuleBatchInputV1, RuleWireBoundsV1, encode_rule_batch_input_v1};

    #[test]
    fn action_length_matches_real_abi_at_header_boundaries() {
        let bounds = RuleWireBoundsV1 { max_bytes: 65536, max_items: 65536 };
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
                rule_action_len(&value.group_id, &value.node_id, 255, count as u64,
                    count as u64 * row_size).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn nested_unknown_arrays_are_bounded_at_each_layer() {
        let fixed = WireEnvelopeFixed { input: 10, request: 20, output: 30 };
        let lengths = wire_lengths(fixed, 24, 24, 100).unwrap();
        assert_eq!(lengths.input, 60);
        assert_eq!(lengths.request, 142);
        assert_eq!(lengths.output, 132);
        assert_eq!(byte_array_upper_len(u64::MAX), Err(PortError::Limit));
    }

    #[test]
    fn actual_source_and_unknown_upper_values_determine_common_prefix() {
        let source = FrozenRows::try_new(4, vec![vec![23, 24, 255, 256]], 4, 1).unwrap();
        let columns = [ColumnWidth::Source(0), ColumnWidth::UpstreamMax(256)];
        assert_eq!(row_wire_len(&source, 0, &columns), Ok(5));
        assert_eq!(row_wire_len(&source, 3, &columns), Ok(7));
        let limits = RuleBatchLimitsV1 {
            rows: 4, input_bytes: 52, request_bytes: 200, output_bytes: 200, batches: 4,
        };
        let node = WireNode {
            node_id: "n", input_columns: &columns, output_values_bytes: 4,
            fixed: WireEnvelopeFixed { input: 0, request: 0, output: 0 },
            limits: &limits,
        };
        assert_eq!(
            plan_wire_batches(&source, "g", &[node], 4, 10).unwrap(),
            vec![BatchRange { first: 0, rows: 3 }, BatchRange { first: 3, rows: 1 }]
        );
        let bad = WireNode {
            node_id: "n", input_columns: &columns, output_values_bytes: 4,
            fixed: WireEnvelopeFixed { input: 0, request: 0, output: 0 },
            limits: &limits,
        };
        assert_eq!(plan_wire_batches(&source, "g", &[bad], 4, 1), Err(PortError::Limit));
    }
}
