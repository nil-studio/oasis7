//! Deterministic group-wide batch boundaries, independent of actual row values.
//! The compiler must supply conservative, descriptor-derived envelope bounds.

use crate::{FrozenRows, PortError, rule_plan::RuleBatchLimitsV1};

/// An already validated upper bound: fixed envelope bytes plus a per-row bound.
/// The variable outer array header and first ordinal must be accounted for by
/// the caller when deriving these bounds. No runtime measurements are inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteBound {
    pub fixed: u64,
    pub per_row: u64,
}

impl ByteBound {
    fn at(self, rows: u64) -> Result<u64, PortError> {
        self.per_row
            .checked_mul(rows)
            .and_then(|n| self.fixed.checked_add(n))
            .ok_or(PortError::Limit)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeBatchBudget {
    pub limits: RuleBatchLimitsV1,
    pub input: ByteBound,
    pub request: ByteBound,
    pub output: ByteBound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchRange {
    pub first: u64,
    pub rows: u64,
}

/// Length of a canonical CBOR unsigned value or definite-length header.
pub const fn canonical_head_len(value: u64) -> u64 {
    match value {
        0..=23 => 1,
        24..=255 => 2,
        256..=65_535 => 3,
        65_536..=4_294_967_295 => 5,
        _ => 9,
    }
}

/// Largest common prefix under the supplied conservative envelopes. The
/// caller must bind these envelopes to the compiled plan and reserve the
/// returned ranges' live storage before materializing any projected rows.
pub fn plan_group_batches(
    rows: u64,
    nodes: &[NodeBatchBudget],
    max_batches: u64,
) -> Result<Vec<BatchRange>, PortError> {
    if nodes.is_empty() || max_batches == 0 {
        return Err(PortError::InvalidData);
    }
    let mut width = u64::MAX;
    let mut count_limit = max_batches;
    for node in nodes {
        let limits = &node.limits;
        if limits.rows == 0
            || limits.input_bytes == 0
            || limits.request_bytes == 0
            || limits.output_bytes == 0
            || limits.batches == 0
        {
            return Err(PortError::InvalidData);
        }
        width = width.min(limits.rows);
        count_limit = count_limit.min(limits.batches);
    }
    if rows == 0 {
        return Ok(Vec::new());
    }
    width = width.min(rows);
    for node in nodes {
        for (bound, limit) in [
            (node.input, node.limits.input_bytes),
            (node.request, node.limits.request_bytes),
            (node.output, node.limits.output_bytes),
        ] {
            let available = limit.checked_sub(bound.fixed).ok_or(PortError::Limit)?;
            if bound.per_row != 0 {
                width = width.min(available / bound.per_row);
            }
        }
    }
    if width == 0 {
        return Err(PortError::Limit);
    }
    // Check the chosen width using checked arithmetic as well.
    for node in nodes {
        node.input.at(width)?;
        node.request.at(width)?;
        node.output.at(width)?;
    }
    let count = rows.div_ceil(width);
    if count > count_limit {
        return Err(PortError::Limit);
    }
    let count = usize::try_from(count).map_err(|_| PortError::Limit)?;
    let mut batches = Vec::new();
    batches.try_reserve_exact(count).map_err(|_| PortError::Limit)?;
    let mut first = 0;
    while first < rows {
        let size = width.min(rows - first);
        batches.push(BatchRange { first, rows: size });
        first = first.checked_add(size).ok_or(PortError::Limit)?;
    }
    Ok(batches)
}

/// Project columns in the declared order while retaining original row order.
/// This is a dark component helper, not the authoritative source/sink or
/// cumulative live-memory accounting implementation.
pub fn project_frozen_rows(
    source: &FrozenRows,
    columns: &[usize],
    batch: BatchRange,
    max_cells: usize,
) -> Result<FrozenRows, PortError> {
    let first = usize::try_from(batch.first).map_err(|_| PortError::Limit)?;
    let rows = usize::try_from(batch.rows).map_err(|_| PortError::Limit)?;
    let end = first.checked_add(rows).ok_or(PortError::Limit)?;
    if end > source.row_count() {
        return Err(PortError::InvalidData);
    }
    let cells = rows.checked_mul(columns.len()).ok_or(PortError::Limit)?;
    if cells > max_cells || columns.len() > max_cells {
        return Err(PortError::Limit);
    }
    if columns.iter().any(|&column| source.column(column).is_none()) {
        return Err(PortError::InvalidData);
    }
    let mut output = Vec::new();
    output.try_reserve_exact(columns.len()).map_err(|_| PortError::Limit)?;
    for &column in columns {
        let values = source.column(column).ok_or(PortError::InvalidData)?;
        let mut projected = Vec::new();
        projected.try_reserve_exact(rows).map_err(|_| PortError::Limit)?;
        projected.extend_from_slice(&values[first..end]);
        output.push(projected);
    }
    FrozenRows::try_new(rows, output, rows, columns.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node() -> NodeBatchBudget {
        NodeBatchBudget {
            limits: RuleBatchLimitsV1 {
                rows: 8,
                input_bytes: 20,
                request_bytes: 100,
                output_bytes: 100,
                batches: 4,
            },
            input: ByteBound { fixed: 4, per_row: 4 },
            request: ByteBound { fixed: 10, per_row: 4 },
            output: ByteBound { fixed: 10, per_row: 4 },
        }
    }

    #[test]
    fn every_node_constrains_common_ranges() {
        let a = node();
        let mut b = node();
        b.limits.output_bytes = 22;
        let ranges = plan_group_batches(8, &[a, b], 4).unwrap();
        assert_eq!(ranges, vec![
            BatchRange { first: 0, rows: 3 },
            BatchRange { first: 3, rows: 3 },
            BatchRange { first: 6, rows: 2 },
        ]);
    }

    #[test]
    fn empty_exact_and_insufficient_budgets() {
        let mut n = node();
        assert!(plan_group_batches(0, &[n.clone()], 1).unwrap().is_empty());
        assert_eq!(plan_group_batches(4, &[n.clone()], 1).unwrap().len(), 1);
        assert_eq!(plan_group_batches(5, &[n.clone()], 1), Err(PortError::Limit));
        n.limits.input_bytes = 7;
        assert_eq!(plan_group_batches(1, &[n], 1), Err(PortError::Limit));
    }

    #[test]
    fn canonical_width_transitions() {
        for (value, len) in [(23, 1), (24, 2), (255, 2), (256, 3), (65_535, 3),
            (65_536, 5), (4_294_967_296, 9), (u64::MAX, 9)] {
            assert_eq!(canonical_head_len(value), len);
        }
    }

    #[test]
    fn projection_preserves_duplicates_and_order() {
        let rows = FrozenRows::try_new(3, vec![vec![9, 9, 8], vec![1, 2, 3]], 3, 2).unwrap();
        let batch = BatchRange { first: 1, rows: 2 };
        let result = project_frozen_rows(&rows, &[1, 0, 1], batch, 6).unwrap();
        assert_eq!(result.column(0), Some(&[2, 3][..]));
        assert_eq!(result.column(1), Some(&[9, 8][..]));
        assert_eq!(result.column(2), Some(&[2, 3][..]));
        assert_eq!(project_frozen_rows(&rows, &[1, 0, 1], batch, 5), Err(PortError::Limit));
        assert_eq!(project_frozen_rows(&rows, &[2], batch, 2), Err(PortError::InvalidData));
        assert_eq!(project_frozen_rows(&rows, &[0], BatchRange { first: u64::MAX, rows: 1 }, 1), Err(PortError::Limit));
    }
}
