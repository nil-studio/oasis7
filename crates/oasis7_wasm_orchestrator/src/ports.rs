//! Narrow in-process contracts. These types are not new wire records.
//! A caller must authenticate the plan and candidate before implementing ports.

use oasis7_wasm_abi::{
    ModuleCallRequest,
    rule_plan::{RuleDescriptorRefV1, RuleHashV1},
};

/// Opaque bindings are supplied by the authoritative host. Possession of
/// these bytes is not authorization to run or publish a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecutionBinding {
    pub execution: RuleHashV1,
    pub plan: RuleHashV1,
    pub candidate_read_point: RuleHashV1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortError {
    Refused,
    InvalidData,
    Limit,
    Cancelled,
    Unavailable,
}

/// Row ordinals are local to a group; entity identity stays in the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrozenRows {
    rows: usize,
    columns: Vec<Vec<u64>>,
}

impl FrozenRows {
    pub fn try_new(
        rows: usize,
        columns: Vec<Vec<u64>>,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<Self, PortError> {
        if rows > max_rows || columns.len() > max_columns {
            return Err(PortError::Limit);
        }
        if columns.iter().any(|column| column.len() != rows) {
            return Err(PortError::InvalidData);
        }
        Ok(Self { rows, columns })
    }

    pub fn row_count(&self) -> usize {
        self.rows
    }

    pub fn column_count(&self) -> usize {
        self.columns.len()
    }

    pub fn column(&self, index: usize) -> Option<&[u64]> {
        self.columns.get(index).map(Vec::as_slice)
    }
}

/// These counters are logical, not a machine RSS or wall-clock report.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LogicalUsage {
    pub calls: u64,
    pub fuel: u64,
    pub work: u64,
    pub input_bytes: u64,
    pub request_bytes: u64,
    pub output_bytes: u64,
    pub live_bytes: u64,
    pub original_events: u64,
}

impl LogicalUsage {
    /// Reservation and settlement are separately owned by the host. This
    /// checks a componentwise bound; no counter can borrow another's quota.
    pub fn fits(self, limit: Self) -> bool {
        self.calls <= limit.calls
            && self.fuel <= limit.fuel
            && self.work <= limit.work
            && self.input_bytes <= limit.input_bytes
            && self.request_bytes <= limit.request_bytes
            && self.output_bytes <= limit.output_bytes
            && self.live_bytes <= limit.live_bytes
            && self.original_events <= limit.original_events
    }
}

/// The host owns the lifetime of its candidate and the stable row mapping.
pub trait SourcePort {
    fn freeze(
        &mut self,
        binding: &ExecutionBinding,
        source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError>;
}

/// A one-use reservation is consumed by settlement or release. The caller
/// cannot mint authority from an arithmetic bound. Host implementations must
/// maintain cumulative group/node/instance accounting across calls.
pub trait LogicalBudgetPort {
    type Reservation;

    fn reserve(&mut self, upper: LogicalUsage) -> Result<Self::Reservation, PortError>;

    fn settle(
        &mut self,
        reservation: Self::Reservation,
        actual: LogicalUsage,
    ) -> Result<(), PortError>;

    fn release(&mut self, reservation: Self::Reservation);
}

pub trait CancellationPort {
    fn check(&mut self) -> Result<(), PortError>;
}

/// Only the trusted invocation adapter supplies actual fuel and raw bytes.
/// Guest-declared output size or an upper bound is not actual measurement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvocationResult {
    pub raw_output: Vec<u8>,
    pub actual_fuel: u64,
}

pub trait InvocationPort {
    fn invoke(
        &mut self,
        binding: &ExecutionBinding,
        request: &ModuleCallRequest,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<InvocationResult, PortError>;
}

/// Terminal rows are validated and ordered before the host is called.
/// The host applies them to its private candidate; this is not a commit.
pub trait SinkPort {
    fn stage(
        &mut self,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
    ) -> Result<(), PortError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frozen_rows_preserve_order_and_reject_ragged_columns() {
        let values = FrozenRows::try_new(2, vec![vec![9, 7], vec![3, 1]], 2, 2).unwrap();
        assert_eq!(values.row_count(), 2);
        assert_eq!(values.column_count(), 2);
        assert_eq!(values.column(0), Some(&[9, 7][..]));
        assert_eq!(values.column(2), None);
        assert_eq!(
            FrozenRows::try_new(2, vec![vec![9]], 2, 2),
            Err(PortError::InvalidData)
        );
        assert_eq!(FrozenRows::try_new(3, vec![], 2, 2), Err(PortError::Limit));
        assert_eq!(
            FrozenRows::try_new(0, vec![vec![]], 0, 1)
                .unwrap()
                .row_count(),
            0
        );
    }

    #[test]
    fn counters_never_borrow_other_quota() {
        let limit = LogicalUsage {
            calls: 2,
            fuel: 10,
            ..Default::default()
        };
        assert!(
            LogicalUsage {
                fuel: 10,
                ..Default::default()
            }
            .fits(limit)
        );
        assert!(
            !LogicalUsage {
                fuel: 11,
                ..Default::default()
            }
            .fits(limit)
        );
        assert!(
            !LogicalUsage {
                live_bytes: 1,
                ..Default::default()
            }
            .fits(limit)
        );
    }
}
