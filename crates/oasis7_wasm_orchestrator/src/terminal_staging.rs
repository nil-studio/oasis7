//! Private terminal staging across consecutive batches of one group.
//! Completion yields data for domain validation, never a world commit.

use crate::{BatchRange, CancellationPort, FrozenRows, PortError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalColumn {
    pub min: u64,
    pub max: u64,
}

/// A single terminal's complete group-row projection. The caller reserves
/// its upper bound jointly with source, arena and invocation buffers.
pub struct TerminalStaging<'a> {
    specs: &'a [TerminalColumn],
    columns: Vec<Vec<u64>>,
    total_rows: usize,
    next_row: usize,
    logical_bytes: u64,
}

impl<'a> TerminalStaging<'a> {
    /// Logical accounting: 8 bytes per U64 cell and 16 per column.
    /// Host allocation and actual RSS have independent bounds.
    pub fn new(
        total_rows: usize,
        specs: &'a [TerminalColumn],
        max_rows: usize,
        max_columns: usize,
        live_limit: u64,
    ) -> Result<Self, PortError> {
        if total_rows > max_rows || specs.len() > max_columns {
            return Err(PortError::Limit);
        }
        if specs.iter().any(|spec| spec.min > spec.max) {
            return Err(PortError::InvalidData);
        }
        let rows = u64::try_from(total_rows).map_err(|_| PortError::Limit)?;
        let count = u64::try_from(specs.len()).map_err(|_| PortError::Limit)?;
        let logical_bytes = rows
            .checked_mul(count)
            .and_then(|cells| cells.checked_mul(8))
            .and_then(|bytes| {
                count
                    .checked_mul(16)
                    .and_then(|meta| bytes.checked_add(meta))
            })
            .ok_or(PortError::Limit)?;
        if logical_bytes > live_limit {
            return Err(PortError::Limit);
        }
        let mut columns = Vec::new();
        columns
            .try_reserve_exact(specs.len())
            .map_err(|_| PortError::Limit)?;
        for _ in specs {
            let mut column = Vec::new();
            column
                .try_reserve_exact(total_rows)
                .map_err(|_| PortError::Limit)?;
            columns.push(column);
        }
        Ok(Self {
            specs,
            columns,
            total_rows,
            next_row: 0,
            logical_bytes,
        })
    }

    pub(crate) fn is_complete(&self) -> bool {
        self.next_row == self.total_rows
    }

    pub fn logical_bytes(&self) -> u64 {
        self.logical_bytes
    }

    /// Validate the whole batch before mutating any staging column.
    /// No allocation after admission; only a complete consecutive prefix
    /// can advance. The host separately charges validation and copy work.
    pub fn append(
        &mut self,
        batch: BatchRange,
        columns: &[&[u64]],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(), PortError> {
        cancellation.check()?;
        let first = usize::try_from(batch.first).map_err(|_| PortError::Limit)?;
        let rows = usize::try_from(batch.rows).map_err(|_| PortError::Limit)?;
        let end = first.checked_add(rows).ok_or(PortError::Limit)?;
        if first != self.next_row
            || rows == 0
            || end > self.total_rows
            || columns.len() != self.specs.len()
        {
            return Err(PortError::InvalidData);
        }
        for (values, spec) in columns.iter().zip(self.specs) {
            cancellation.check()?;
            if values.len() != rows {
                return Err(PortError::InvalidData);
            }
            for &value in *values {
                cancellation.check()?;
                if value < spec.min || value > spec.max {
                    return Err(PortError::InvalidData);
                }
            }
        }
        cancellation.check()?;
        for (target, values) in self.columns.iter_mut().zip(columns) {
            target.extend_from_slice(values);
        }
        self.next_row = end;
        Ok(())
    }

    /// Consume staging only when every original row is present in order.
    /// Repeated values retain independent row positions.
    pub fn finish(self, cancellation: &mut dyn CancellationPort) -> Result<FrozenRows, PortError> {
        cancellation.check()?;
        if self.next_row != self.total_rows {
            return Err(PortError::InvalidData);
        }
        FrozenRows::try_new(
            self.total_rows,
            self.columns,
            self.total_rows,
            self.specs.len(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CancelAfter(usize);
    impl CancellationPort for CancelAfter {
        fn check(&mut self) -> Result<(), PortError> {
            self.0 = self.0.checked_sub(1).ok_or(PortError::Cancelled)?;
            Ok(())
        }
    }

    const SPECS: [TerminalColumn; 2] = [
        TerminalColumn { min: 0, max: 10 },
        TerminalColumn { min: 1, max: 20 },
    ];

    #[test]
    fn stages_complete_ordered_rows_without_deduplication() {
        let mut staging = TerminalStaging::new(3, &SPECS, 3, 2, 80).unwrap();
        assert_eq!(staging.logical_bytes(), 80);
        let mut cancel = CancelAfter(100);
        staging
            .append(
                BatchRange { first: 0, rows: 2 },
                &[&[7, 7], &[1, 2]],
                &mut cancel,
            )
            .unwrap();
        staging
            .append(BatchRange { first: 2, rows: 1 }, &[&[8], &[3]], &mut cancel)
            .unwrap();
        let output = staging.finish(&mut cancel).unwrap();
        assert_eq!(output.column(0), Some(&[7, 7, 8][..]));
        assert_eq!(output.column(1), Some(&[1, 2, 3][..]));
    }

    #[test]
    fn rejects_wrong_order_range_and_late_cancellation_without_partial_append() {
        assert!(matches!(
            TerminalStaging::new(3, &SPECS, 3, 2, 79),
            Err(PortError::Limit)
        ));
        let mut staging = TerminalStaging::new(2, &SPECS, 2, 2, 64).unwrap();
        let mut cancel = CancelAfter(100);
        assert_eq!(
            staging.append(BatchRange { first: 1, rows: 1 }, &[&[7], &[1]], &mut cancel),
            Err(PortError::InvalidData)
        );
        let batch = BatchRange { first: 0, rows: 1 };
        assert_eq!(
            staging.append(batch, &[&[7], &[0]], &mut cancel),
            Err(PortError::InvalidData)
        );
        assert_eq!(
            staging.append(batch, &[&[7], &[1]], &mut CancelAfter(5)),
            Err(PortError::Cancelled)
        );
        staging.append(batch, &[&[7], &[1]], &mut cancel).unwrap();
        assert_eq!(
            staging.append(batch, &[&[7], &[1]], &mut cancel),
            Err(PortError::InvalidData)
        );
        assert_eq!(staging.finish(&mut cancel), Err(PortError::InvalidData));
    }

    #[test]
    fn empty_group_completes_without_any_batch() {
        let staging = TerminalStaging::new(0, &SPECS, 0, 2, 32).unwrap();
        let rows = staging.finish(&mut CancelAfter(1)).unwrap();
        assert_eq!(rows.row_count(), 0);
        assert_eq!(rows.column_count(), 2);
    }
}
