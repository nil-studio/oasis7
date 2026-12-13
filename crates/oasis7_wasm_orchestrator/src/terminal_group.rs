//! Joint logical reservation for all terminal staging in a group.
//! SinkPort stages only into a private host candidate. A sink failure must
//! abort that candidate; this module never publishes or commits world state.

use crate::{
    BatchRange, CancellationPort, ExecutionBinding, LogicalBudgetPort, LogicalUsage, PortError,
    SinkPort, TerminalColumn, TerminalStaging, rule_plan::RuleDescriptorRefV1,
};

pub struct TerminalSpec<'a> {
    pub descriptor: &'a RuleDescriptorRefV1,
    pub columns: &'a [TerminalColumn],
}

#[derive(Debug, Clone, Copy)]
pub struct TerminalGroupLimits {
    pub max_rows: usize,
    pub max_terminals: usize,
    pub max_columns: usize,
    pub live_bytes: u64,
}

// Stable logical metadata charge for each terminal staging entry.
const TERMINAL_BYTES: u64 = 32;

fn terminal_bytes(rows: usize, columns: usize) -> Result<u64, PortError> {
    let rows = u64::try_from(rows).map_err(|_| PortError::Limit)?;
    let columns = u64::try_from(columns).map_err(|_| PortError::Limit)?;
    rows.checked_mul(columns)
        .and_then(|cells| cells.checked_mul(8))
        .and_then(|bytes| {
            columns
                .checked_mul(16)
                .and_then(|meta| bytes.checked_add(meta))
        })
        .ok_or(PortError::Limit)
}

/// Holds the host live-memory reservation until all staging buffers have
/// been dropped, including on cancellation, allocation failure or sink error.
/// The host must separately account for work, source, invocation and arena
/// charges; those may coexist with this reservation.
pub struct ReservedTerminalGroup<'a, B: LogicalBudgetPort> {
    budget: &'a mut B,
    reservation: Option<B::Reservation>,
    binding: ExecutionBinding,
    specs: &'a [TerminalSpec<'a>],
    terminals: Vec<TerminalStaging<'a>>,
    total_rows: usize,
    reserved_bytes: u64,
    failed: bool,
}

impl<'a, B: LogicalBudgetPort> ReservedTerminalGroup<'a, B> {
    pub fn new(
        budget: &'a mut B,
        binding: ExecutionBinding,
        specs: &'a [TerminalSpec<'a>],
        total_rows: usize,
        limits: TerminalGroupLimits,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<Self, PortError> {
        cancellation.check()?;
        if total_rows > limits.max_rows || specs.len() > limits.max_terminals {
            return Err(PortError::Limit);
        }
        if specs.is_empty() {
            return Err(PortError::InvalidData);
        }
        let mut count = 0_usize;
        let mut reserved_bytes = u64::try_from(specs.len())
            .map_err(|_| PortError::Limit)?
            .checked_mul(TERMINAL_BYTES)
            .ok_or(PortError::Limit)?;
        for spec in specs {
            cancellation.check()?;
            count = count
                .checked_add(spec.columns.len())
                .ok_or(PortError::Limit)?;
            if count > limits.max_columns {
                return Err(PortError::Limit);
            }
            if spec.columns.iter().any(|column| column.min > column.max) {
                return Err(PortError::InvalidData);
            }
            reserved_bytes = reserved_bytes
                .checked_add(terminal_bytes(total_rows, spec.columns.len())?)
                .ok_or(PortError::Limit)?;
        }
        if reserved_bytes > limits.live_bytes {
            return Err(PortError::Limit);
        }
        let reservation = budget.reserve(LogicalUsage {
            live_bytes: reserved_bytes,
            ..Default::default()
        })?;
        // Build the RAII owner before any staging allocation.
        let mut group = Self {
            budget,
            reservation: Some(reservation),
            binding,
            specs,
            terminals: Vec::new(),
            total_rows,
            reserved_bytes,
            failed: false,
        };
        group
            .terminals
            .try_reserve_exact(specs.len())
            .map_err(|_| PortError::Limit)?;
        for spec in specs {
            cancellation.check()?;
            group.terminals.push(TerminalStaging::new(
                total_rows,
                spec.columns,
                limits.max_rows,
                limits.max_columns,
                terminal_bytes(total_rows, spec.columns.len())?,
            )?);
        }
        cancellation.check()?;
        Ok(group)
    }

    pub fn reserved_logical_bytes(&self) -> u64 {
        self.reserved_bytes
    }

    /// Temporarily reborrow the same host ledger while the terminal live
    /// reservation remains held. The caller can admit and settle a batch's
    /// other work without accidentally using a second independent ledger.
    /// A failed operation must abort the enclosing candidate.
    pub fn with_budget<R>(
        &mut self,
        operation: impl FnOnce(&mut B) -> Result<R, PortError>,
    ) -> Result<R, PortError> {
        if self.failed {
            return Err(PortError::Refused);
        }
        let result = operation(&mut *self.budget);
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    pub fn append(
        &mut self,
        terminal: usize,
        batch: BatchRange,
        columns: &[&[u64]],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(), PortError> {
        if self.failed {
            return Err(PortError::Refused);
        }
        let result = self
            .terminals
            .get_mut(terminal)
            .ok_or(PortError::InvalidData)
            .and_then(|staging| staging.append(batch, columns, cancellation));
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    /// Check every terminal's completeness before the first SinkPort call.
    /// On error the caller must discard the enclosing private candidate.
    /// An empty group has no domain contribution.
    pub fn stage_all(
        mut self,
        sink: &mut dyn SinkPort,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(), PortError> {
        cancellation.check()?;
        if self.failed
            || self
                .terminals
                .iter()
                .any(|terminal| !terminal.is_complete())
        {
            return Err(PortError::InvalidData);
        }
        if self.total_rows == 0 {
            return Ok(());
        }
        let terminals = std::mem::take(&mut self.terminals);
        for (terminal, spec) in terminals.into_iter().zip(self.specs) {
            let rows = terminal.finish(cancellation)?;
            sink.stage(&self.binding, spec.descriptor, &rows)?;
            cancellation.check()?;
        }
        Ok(())
    }
}

impl<B: LogicalBudgetPort> Drop for ReservedTerminalGroup<'_, B> {
    fn drop(&mut self) {
        self.terminals.clear();
        // Drop the allocation as well, not only the column values.
        self.terminals = Vec::new();
        if let Some(reservation) = self.reservation.take() {
            self.budget.release(reservation);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FrozenRows;

    #[derive(Default)]
    struct Budget {
        live: u64,
        max: u64,
        reserves: usize,
        releases: usize,
    }
    impl LogicalBudgetPort for Budget {
        type Reservation = u64;
        fn reserve(&mut self, upper: LogicalUsage) -> Result<u64, PortError> {
            let next = self
                .live
                .checked_add(upper.live_bytes)
                .ok_or(PortError::Limit)?;
            if next > self.max {
                return Err(PortError::Limit);
            }
            self.live = next;
            self.reserves += 1;
            Ok(upper.live_bytes)
        }
        fn settle(&mut self, _: u64, _: LogicalUsage) -> Result<(), PortError> {
            panic!("live reservation must be released after staging drops");
        }
        fn release(&mut self, reservation: u64) {
            self.live = self.live.checked_sub(reservation).unwrap();
            self.releases += 1;
        }
    }

    struct NeverCancel;
    impl CancellationPort for NeverCancel {
        fn check(&mut self) -> Result<(), PortError> {
            Ok(())
        }
    }

    #[derive(Default)]
    struct Sink {
        order: Vec<String>,
        fail_at: Option<usize>,
    }
    impl SinkPort for Sink {
        fn stage(
            &mut self,
            binding: &ExecutionBinding,
            desc: &RuleDescriptorRefV1,
            rows: &FrozenRows,
        ) -> Result<(), PortError> {
            assert_eq!(binding.plan, [2; 32]);
            assert_eq!(rows.column(0), Some(&[7][..]));
            self.order.push(desc.id.clone());
            if self.fail_at == Some(self.order.len()) {
                return Err(PortError::Refused);
            }
            Ok(())
        }
    }

    #[test]
    fn joint_reservation_and_no_sink_until_every_terminal_complete() {
        let a = RuleDescriptorRefV1 {
            id: "a".into(),
            version: "1".into(),
            hash: [3; 32],
        };
        let b = RuleDescriptorRefV1 {
            id: "b".into(),
            version: "1".into(),
            hash: [4; 32],
        };
        let columns = [TerminalColumn { min: 0, max: 10 }];
        let specs = [
            TerminalSpec {
                descriptor: &a,
                columns: &columns,
            },
            TerminalSpec {
                descriptor: &b,
                columns: &columns,
            },
        ];
        let binding = ExecutionBinding {
            execution: [1; 32],
            plan: [2; 32],
            candidate_read_point: [3; 32],
        };
        let limits = TerminalGroupLimits {
            max_rows: 1,
            max_terminals: 2,
            max_columns: 2,
            live_bytes: 112,
        };
        let mut budget = Budget {
            max: 111,
            ..Default::default()
        };
        let mut cancel = NeverCancel;
        assert!(matches!(
            ReservedTerminalGroup::new(&mut budget, binding, &specs, 1, limits, &mut cancel,),
            Err(PortError::Limit)
        ));
        assert_eq!(budget.reserves, 0);
        budget.max = 112;
        let batch = BatchRange { first: 0, rows: 1 };
        let mut group =
            ReservedTerminalGroup::new(&mut budget, binding, &specs, 1, limits, &mut cancel)
                .unwrap();
        assert_eq!(group.reserved_logical_bytes(), 112);
        group.append(0, batch, &[&[7]], &mut cancel).unwrap();
        let mut sink = Sink::default();
        assert_eq!(
            group.stage_all(&mut sink, &mut cancel),
            Err(PortError::InvalidData)
        );
        assert!(sink.order.is_empty());
        assert_eq!((budget.live, budget.reserves, budget.releases), (0, 1, 1));

        for fail_at in [None, Some(1)] {
            let mut group =
                ReservedTerminalGroup::new(&mut budget, binding, &specs, 1, limits, &mut cancel)
                    .unwrap();
            group.append(1, batch, &[&[7]], &mut cancel).unwrap();
            group.append(0, batch, &[&[7]], &mut cancel).unwrap();
            let mut sink = Sink {
                fail_at,
                ..Default::default()
            };
            let result = group.stage_all(&mut sink, &mut cancel);
            if fail_at.is_some() {
                assert_eq!(result, Err(PortError::Refused));
                assert_eq!(sink.order, vec!["a"]);
            } else {
                assert_eq!(result, Ok(()));
                assert_eq!(sink.order, vec!["a", "b"]);
            }
            assert_eq!(budget.live, 0);
        }
        assert_eq!((budget.reserves, budget.releases), (3, 3));
        // Other live work must fit on the same ledger while terminal
        // staging stays reserved. Reborrowing cannot reset that charge.
        budget.max = 128;
        let mut group =
            ReservedTerminalGroup::new(&mut budget, binding, &specs, 1, limits, &mut cancel)
                .unwrap();
        group
            .with_budget(|ledger| {
                assert_eq!(ledger.live, 112);
                assert_eq!(
                    ledger.reserve(LogicalUsage {
                        live_bytes: 17,
                        ..Default::default()
                    }),
                    Err(PortError::Limit)
                );
                let extra = ledger.reserve(LogicalUsage {
                    live_bytes: 16,
                    ..Default::default()
                })?;
                assert_eq!(ledger.live, 128);
                ledger.release(extra);
                assert_eq!(ledger.live, 112);
                Ok(())
            })
            .unwrap();
        drop(group);
        assert_eq!(budget.live, 0);
        assert_eq!((budget.reserves, budget.releases), (5, 5));

        let mut group =
            ReservedTerminalGroup::new(&mut budget, binding, &specs, 1, limits, &mut cancel)
                .unwrap();
        group.append(0, batch, &[&[7]], &mut cancel).unwrap();
        assert_eq!(
            group.append(1, batch, &[&[11]], &mut cancel),
            Err(PortError::InvalidData)
        );
        assert_eq!(
            group.append(1, batch, &[&[7]], &mut cancel),
            Err(PortError::Refused)
        );
        assert_eq!(group.with_budget(|_| Ok(())), Err(PortError::Refused));
        let mut sink = Sink::default();
        assert_eq!(
            group.stage_all(&mut sink, &mut cancel),
            Err(PortError::InvalidData)
        );
        assert!(sink.order.is_empty());
        assert_eq!((budget.live, budget.reserves, budget.releases), (0, 6, 6));

        let mut group =
            ReservedTerminalGroup::new(&mut budget, binding, &specs, 1, limits, &mut cancel)
                .unwrap();
        assert_eq!(
            group.with_budget(|_| Err::<(), _>(PortError::Cancelled)),
            Err(PortError::Cancelled)
        );
        assert_eq!(
            group.append(0, batch, &[&[7]], &mut cancel),
            Err(PortError::Refused)
        );
        drop(group);
        assert_eq!((budget.live, budget.reserves, budget.releases), (0, 7, 7));
    }
}
