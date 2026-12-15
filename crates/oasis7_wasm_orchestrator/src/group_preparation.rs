//! Freeze a group once and keep its original row ordinals through planning.
//! Entity identity and actual candidate ownership remain with the host.

use crate::{
    BatchRange, CancellationPort, ColumnArena, ColumnSpec, ExecutionBinding, FrozenRows, PortError,
    SourcePort, WireBatchPlan, WireNode, WirePlanningLimits, plan_wire_batches,
    rule_plan::RuleDescriptorRefV1,
};

/// Logical source admission, excluding host-owned world state and source
/// preparation scratch. The caller must reserve the combined upper bound
/// before invoking this helper. These numbers do not describe allocator RSS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupPreparationLimits {
    pub max_rows: usize,
    pub columns: usize,
    pub live_bytes: u64,
    pub planning_work: u64,
    pub max_batches: u64,
}

#[derive(Debug)]
pub struct PreparedGroup {
    binding: ExecutionBinding,
    source: FrozenRows,
    plan: WireBatchPlan,
    source_logical_bytes: u64,
}

fn source_bytes(rows: usize, columns: usize) -> Result<u64, PortError> {
    let rows = u64::try_from(rows).map_err(|_| PortError::Limit)?;
    let columns = u64::try_from(columns).map_err(|_| PortError::Limit)?;
    // 8 bytes per logical row ordinal and U64 cell, plus 16 bytes per column.
    // The host must separately charge any entity mapping larger than this.
    rows.checked_mul(columns.checked_add(1).ok_or(PortError::Limit)?)
        .and_then(|cells| cells.checked_mul(8))
        .and_then(|bytes| {
            columns
                .checked_mul(16)
                .and_then(|meta| bytes.checked_add(meta))
        })
        .ok_or(PortError::Limit)
}

impl PreparedGroup {
    pub fn binding(&self) -> &ExecutionBinding {
        &self.binding
    }

    pub fn source(&self) -> &FrozenRows {
        &self.source
    }

    pub fn ranges(&self) -> &[BatchRange] {
        &self.plan.ranges
    }

    pub fn planning_work(&self) -> u64 {
        self.plan.work
    }

    pub fn peak_logical_bytes(&self) -> u64 {
        // The sum was checked against the caller's bound during preparation.
        self.source_logical_bytes + self.plan.peak_logical_bytes
    }

    /// Build a fresh batch-local arena and publish frozen source columns in
    /// declaration order. The caller supplies compiler-bound specs (source
    /// columns first), and must admit this arena's live bound and preparation
    /// work alongside the group and terminal reservations. No guest is called.
    /// On any error the partially prepared arena is dropped, never returned.
    pub fn prepare_batch_arena<'a>(
        &self,
        batch_index: usize,
        specs: &'a [ColumnSpec<'a>],
        max_columns: usize,
        max_consumers: u64,
        live_limit: u64,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<ColumnArena<'a>, PortError> {
        cancellation.check()?;
        let range = *self
            .ranges()
            .get(batch_index)
            .ok_or(PortError::InvalidData)?;
        let first = usize::try_from(range.first).map_err(|_| PortError::Limit)?;
        let rows = usize::try_from(range.rows).map_err(|_| PortError::Limit)?;
        let end = first.checked_add(rows).ok_or(PortError::Limit)?;
        if end > self.source.row_count() || specs.len() < self.source.column_count() {
            return Err(PortError::InvalidData);
        }
        let mut arena = ColumnArena::new(range, specs, max_columns, max_consumers, live_limit)?;
        for column in 0..self.source.column_count() {
            cancellation.check()?;
            let values = self
                .source
                .column(column)
                .and_then(|values| values.get(first..end))
                .ok_or(PortError::InvalidData)?;
            arena.publish(range, column, values)?;
        }
        cancellation.check()?;
        Ok(arena)
    }

    /// Retain the group-global row ordinal, never deduplicate equal rows.
    pub fn global_row(&self, batch: usize, local: u64) -> Option<u64> {
        let range = self.plan.ranges.get(batch)?;
        if local >= range.rows {
            return None;
        }
        range.first.checked_add(local)
    }
}

/// SourcePort is called at most once. Reject even a trusted port returning
/// the wrong shape; never reread source data when advancing to another batch.
/// This is a dark helper; the host still owns budget reservation, cumulative
/// settlement, and source preparation work/identity mapping.
pub fn prepare_group(
    source_port: &mut dyn SourcePort,
    binding: &ExecutionBinding,
    descriptor: &RuleDescriptorRefV1,
    group_id: &str,
    nodes: &[WireNode<'_>],
    limits: GroupPreparationLimits,
    cancellation: &mut dyn CancellationPort,
) -> Result<PreparedGroup, PortError> {
    cancellation.check()?;
    if source_bytes(limits.max_rows, limits.columns)? > limits.live_bytes {
        return Err(PortError::Limit);
    }
    let source = source_port.freeze(binding, descriptor, limits.max_rows, limits.columns)?;
    cancellation.check()?;
    if source.row_count() > limits.max_rows || source.column_count() != limits.columns {
        return Err(PortError::InvalidData);
    }
    let source_logical_bytes = source_bytes(source.row_count(), source.column_count())?;
    let planning_bytes = limits
        .live_bytes
        .checked_sub(source_logical_bytes)
        .ok_or(PortError::Limit)?;
    let plan = plan_wire_batches(
        &source,
        group_id,
        nodes,
        WirePlanningLimits {
            batches: limits.max_batches,
            work: limits.planning_work,
            live_bytes: planning_bytes,
        },
        cancellation,
    )?;
    cancellation.check()?;
    Ok(PreparedGroup {
        binding: *binding,
        source,
        plan,
        source_logical_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ColumnWidth, WireEnvelopeFixed, rule_plan::RuleBatchLimitsV1};

    struct NeverCancel;
    impl CancellationPort for NeverCancel {
        fn check(&mut self) -> Result<(), PortError> {
            Ok(())
        }
    }

    struct FakeSource {
        calls: usize,
        values: Option<FrozenRows>,
    }
    impl SourcePort for FakeSource {
        fn freeze(
            &mut self,
            binding: &ExecutionBinding,
            source: &RuleDescriptorRefV1,
            _max_rows: usize,
            _max_columns: usize,
        ) -> Result<FrozenRows, PortError> {
            self.calls += 1;
            assert_eq!(binding.candidate_read_point, [3; 32]);
            assert_eq!(source.id, "fixture");
            self.values.take().ok_or(PortError::InvalidData)
        }
    }

    fn binding() -> ExecutionBinding {
        ExecutionBinding {
            execution: [1; 32],
            plan: [2; 32],
            candidate_read_point: [3; 32],
        }
    }
    fn descriptor() -> RuleDescriptorRefV1 {
        RuleDescriptorRefV1 {
            id: "fixture".into(),
            version: "1".into(),
            hash: [4; 32],
        }
    }

    #[test]
    fn one_source_freeze_and_global_rows_across_batches() {
        let mut source = FakeSource {
            calls: 0,
            values: Some(FrozenRows::try_new(3, vec![vec![9, 9, 8]], 3, 1).unwrap()),
        };
        let batch_limits = RuleBatchLimitsV1 {
            rows: 2,
            input_bytes: 100,
            request_bytes: 1000,
            output_bytes: 100,
            batches: 2,
        };
        let nodes = [WireNode {
            node_id: "n",
            input_columns: &[ColumnWidth::Source(0)],
            output_values_bytes: 2,
            fixed: WireEnvelopeFixed {
                input: 0,
                request: 0,
                output: 0,
            },
            limits: &batch_limits,
        }];
        // 64 source bytes + 16 scratch bytes + 32 range bytes.
        let limits = GroupPreparationLimits {
            max_rows: 3,
            columns: 1,
            live_bytes: 112,
            planning_work: 100,
            max_batches: 2,
        };
        let result = prepare_group(
            &mut source,
            &binding(),
            &descriptor(),
            "g",
            &nodes,
            limits,
            &mut NeverCancel,
        )
        .unwrap();
        assert_eq!(source.calls, 1);
        assert_eq!(result.binding(), &binding());
        assert_eq!(result.source().column(0), Some(&[9, 9, 8][..]));
        assert_eq!(
            result.ranges(),
            &[
                BatchRange { first: 0, rows: 2 },
                BatchRange { first: 2, rows: 1 }
            ]
        );
        assert_eq!(result.global_row(0, 1), Some(1));
        assert_eq!(result.global_row(1, 0), Some(2));
        assert_eq!(result.global_row(1, 1), None);
        assert_eq!(result.peak_logical_bytes(), 112);

        let specs = [ColumnSpec {
            consumers: &[0],
            min: 0,
            max: 10,
        }];
        for (batch_index, expected) in [(0, &[9, 9][..]), (1, &[8][..])] {
            let mut arena = result
                .prepare_batch_arena(batch_index, &specs, 1, 1, 56, &mut NeverCancel)
                .unwrap();
            let range = result.ranges()[batch_index];
            arena
                .consume(range, 0, 0, |values| {
                    assert_eq!(values, expected);
                    Ok(())
                })
                .unwrap();
            arena.finish().unwrap();
        }
        assert_eq!(source.calls, 1);
        assert!(matches!(
            result.prepare_batch_arena(2, &specs, 1, 1, 56, &mut NeverCancel),
            Err(PortError::InvalidData)
        ));
        assert!(matches!(
            result.prepare_batch_arena(0, &specs, 1, 1, 55, &mut NeverCancel),
            Err(PortError::Limit)
        ));
        assert!(matches!(
            result.prepare_batch_arena(0, &[], 1, 1, 56, &mut NeverCancel),
            Err(PortError::InvalidData)
        ));
        let bad_specs = [ColumnSpec {
            max: 8,
            ..specs[0]
        }];
        assert!(matches!(
            result.prepare_batch_arena(0, &bad_specs, 1, 1, 56, &mut NeverCancel),
            Err(PortError::InvalidData)
        ));
    }

    #[test]
    fn admission_precedes_freeze_and_shape_is_rechecked() {
        let mut source = FakeSource {
            calls: 0,
            values: Some(FrozenRows::try_new(1, vec![vec![7]], 1, 1).unwrap()),
        };
        let limits = GroupPreparationLimits {
            max_rows: 1,
            columns: 1,
            live_bytes: 31,
            planning_work: 10,
            max_batches: 1,
        };
        assert!(matches!(
            prepare_group(
                &mut source,
                &binding(),
                &descriptor(),
                "g",
                &[],
                limits,
                &mut NeverCancel,
            ),
            Err(PortError::Limit)
        ));
        assert_eq!(source.calls, 0);
        assert!(matches!(
            prepare_group(
                &mut source,
                &binding(),
                &descriptor(),
                "g",
                &[],
                GroupPreparationLimits {
                    columns: 2,
                    live_bytes: 100,
                    ..limits
                },
                &mut NeverCancel,
            ),
            Err(PortError::InvalidData)
        ));
        assert_eq!(source.calls, 1);
    }
}
